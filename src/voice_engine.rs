//! Voice dictation: microphone capture (`cpal`) + transcription, either local Whisper
//! (`whisper-rs`, in-process bindings over whisper.cpp — see [`crate::voice_models`] for why
//! this isn't a downloaded subprocess like [`crate::local_models`]), Claude streamed live while
//! recording ([`crate::voice_stream`]), or Codex / ChatGPT uploaded on stop
//! ([`crate::voice_codex`]). With Claude or Codex, a selected Whisper model is the fallback
//! when the remote service fails.
//!
//! [`VoiceManager`] is cheap to clone; every clone talks to the same dedicated background
//! thread (mirrors [`crate::compute::TunnelManager`]). The thread is plain `std::thread`, not
//! Tokio, because both `cpal` streams and `whisper-rs` inference are synchronous/blocking and
//! a `cpal::Stream` is not `Send` — it has to be created and dropped on the same thread.
//!
//! The whisper model is loaded lazily: nothing is loaded at `spawn()` time, only on the first
//! [`VoiceCmd::StopAndTranscribe`]. When `keep_loaded` is false (the default), the model is
//! dropped again immediately after each transcription so idle dictation costs no memory.

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::settings::DictationBackend;

const TARGET_SAMPLE_RATE: u32 = 16_000;

/// A downloaded Whisper model to transcribe with.
#[derive(Debug, Clone)]
pub struct LocalModel {
    pub path: PathBuf,
    pub keep_loaded: bool,
}

pub enum VoiceCmd {
    StartRecording {
        backend: DictationBackend,
        language: String,
        result_tx: mpsc::Sender<VoiceMsg>,
    },
    /// `local`: the Whisper model to use (the fallback when recording with Claude or Codex).
    StopAndTranscribe {
        local: Option<LocalModel>,
        language: String,
    },
    /// Drop the recording without transcribing.
    Cancel,
    Unload,
}

/// Read only the most recent audio window. The UI never waits on the capture callback
/// or keeps the recording alive after the mic is closed.
#[derive(Debug, Clone, Default)]
pub struct InputMeter {
    samples: Weak<Mutex<Vec<f32>>>,
    window: usize,
    last_end: usize,
}

impl InputMeter {
    #[cfg(test)]
    pub(crate) fn simulated(samples: &Arc<Mutex<Vec<f32>>>) -> Self {
        Self {
            samples: Arc::downgrade(samples),
            window: 800,
            last_end: 0,
        }
    }

    pub fn level(&mut self) -> f32 {
        let Some(samples) = self.samples.upgrade() else {
            return 0.0;
        };
        let Ok(buf) = samples.try_lock() else {
            return 0.0;
        };
        let start = self.last_end.max(buf.len().saturating_sub(self.window));
        self.last_end = buf.len();
        let data = &buf[start..];
        if data.is_empty() {
            return 0.0;
        }
        let rms = (data.iter().map(|x| x * x).sum::<f32>() / data.len() as f32).sqrt();
        // Map quiet speech through loud speech onto the available bar height.
        ((rms.max(0.001).log10() + 3.0) / 2.2).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone)]
pub enum VoiceMsg {
    RecordingStarted(Result<InputMeter, String>),
    ModelLoading,
    /// Claude's live transcript of the recording so far (whole text, replaces the last one).
    LiveTranscript(String),
    /// The Claude stream failed while recording; the recording itself keeps going.
    StreamFailed(String),
    TranscriptionDone(Result<String, String>),
}

/// Cheap to clone; every clone talks to the same background voice-engine thread.
#[derive(Clone)]
pub struct VoiceManager {
    tx: mpsc::Sender<VoiceCmd>,
}

impl VoiceManager {
    #[cfg(test)]
    pub(crate) fn for_test() -> (Self, mpsc::Receiver<VoiceCmd>) {
        let (tx, rx) = mpsc::channel();
        (Self { tx }, rx)
    }

    /// Spawn the dedicated background thread once at app startup.
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || run(rx));
        Self { tx }
    }

    /// Each segment owns its results. Dropping its receiver discards even in-flight
    /// transcripts and errors without racing a subsequent recording.
    pub fn start_recording(
        &self,
        backend: DictationBackend,
        language: String,
    ) -> mpsc::Receiver<VoiceMsg> {
        let (result_tx, rx) = mpsc::channel();
        let _ = self.tx.send(VoiceCmd::StartRecording {
            backend,
            language,
            result_tx,
        });
        rx
    }

    pub fn stop_and_transcribe(&self, local: Option<LocalModel>, language: String) {
        let _ = self
            .tx
            .send(VoiceCmd::StopAndTranscribe { local, language });
    }

    pub fn cancel(&self) {
        let _ = self.tx.send(VoiceCmd::Cancel);
    }

    pub fn unload(&self) {
        let _ = self.tx.send(VoiceCmd::Unload);
    }
}

struct ActiveRecording {
    stream: cpal::Stream,
    samples: Arc<Mutex<Vec<f32>>>,
    channels: usize,
    sample_rate: u32,
    backend: DictationBackend,
    claude: Option<crate::voice_stream::ClaudeStream>,
    segment_start: usize,
}

fn run(rx: mpsc::Receiver<VoiceCmd>) {
    let mut recording: Option<(ActiveRecording, mpsc::Sender<VoiceMsg>)> = None;
    let mut loaded: Option<(PathBuf, WhisperContext)> = None;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            VoiceCmd::StartRecording {
                backend,
                language,
                result_tx,
            } => {
                // A manual edit starts a new transcript without reopening the audio device.
                // Neither the new stream nor its local fallback may replay pre-edit audio.
                let result = if let Some((mut active, _)) = recording.take() {
                    active.claude = None;
                    active.backend = backend;
                    active.segment_start = active
                        .samples
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .len();
                    Ok(active)
                } else {
                    start_recording(backend)
                };
                match result {
                    Ok(mut active) => {
                        let meter = InputMeter {
                            samples: Arc::downgrade(&active.samples),
                            window: active.sample_rate as usize * active.channels / 20,
                            last_end: active.segment_start,
                        };
                        let _ = result_tx.send(VoiceMsg::RecordingStarted(Ok(meter)));
                        match backend {
                            DictationBackend::Claude => {
                                let live_tx = result_tx.clone();
                                let failed_tx = result_tx.clone();
                                active.claude = Some(crate::voice_stream::ClaudeStream::start(
                                    active.samples.clone(),
                                    active.segment_start,
                                    active.channels,
                                    active.sample_rate,
                                    language,
                                    move |text| {
                                        let _ = live_tx.send(VoiceMsg::LiveTranscript(text));
                                    },
                                    move |e| {
                                        let _ = failed_tx.send(VoiceMsg::StreamFailed(e));
                                    },
                                ));
                            }
                            DictationBackend::Codex if !crate::voice_codex::has_credentials() => {
                                let _ = result_tx.send(VoiceMsg::StreamFailed(
                                    crate::voice_codex::NOT_SIGNED_IN_MSG.to_string(),
                                ));
                            }
                            DictationBackend::Local | DictationBackend::Codex => {}
                        }
                        recording = Some((active, result_tx));
                    }
                    Err(e) => {
                        log::warn!("microphone start failed: {e}");
                        let _ = result_tx.send(VoiceMsg::RecordingStarted(Err(e)));
                    }
                }
            }
            VoiceCmd::StopAndTranscribe { local, language } => {
                let Some((mut active, result_tx)) = recording.take() else {
                    // Start already reported the device error to this receiver.
                    continue;
                };
                // Stop the microphone first so the stream/upload sees the complete capture.
                drop(active.stream);
                let mut remote_error = None;
                if let Some(claude) = active.claude.take() {
                    match claude.finish() {
                        Ok(text) => {
                            let _ = result_tx.send(VoiceMsg::TranscriptionDone(Ok(text)));
                            continue;
                        }
                        Err(e) => {
                            log::warn!("Claude dictation failed: {e}");
                            remote_error = Some(e);
                        }
                    }
                }
                let mut resampled = None;
                if active.backend == DictationBackend::Codex {
                    let samples = resample_mono_16k(
                        &active.samples.lock().unwrap_or_else(|e| e.into_inner())
                            [active.segment_start..],
                        active.channels,
                        active.sample_rate,
                    );
                    match crate::voice_codex::transcribe(&samples) {
                        Ok(text) => {
                            let _ = result_tx.send(VoiceMsg::TranscriptionDone(Ok(text)));
                            continue;
                        }
                        Err(e) => {
                            log::warn!("Codex dictation failed: {e}");
                            remote_error = Some(e);
                        }
                    }
                    resampled = Some(samples);
                }
                let Some(LocalModel {
                    path: model_path,
                    keep_loaded,
                }) = local
                else {
                    let e = remote_error.unwrap_or_else(|| "No Whisper model selected".into());
                    let _ = result_tx.send(VoiceMsg::TranscriptionDone(Err(e)));
                    continue;
                };
                let samples = resampled.unwrap_or_else(|| {
                    resample_mono_16k(
                        &active.samples.lock().unwrap_or_else(|e| e.into_inner())
                            [active.segment_start..],
                        active.channels,
                        active.sample_rate,
                    )
                });

                if loaded.as_ref().map(|(p, _)| p) != Some(&model_path) {
                    loaded = None;
                    let _ = result_tx.send(VoiceMsg::ModelLoading);
                    match WhisperContext::new_with_params(
                        &model_path,
                        WhisperContextParameters::default(),
                    ) {
                        Ok(ctx) => loaded = Some((model_path.clone(), ctx)),
                        Err(e) => {
                            let _ = result_tx.send(VoiceMsg::TranscriptionDone(Err(format!(
                                "failed to load voice model: {e}"
                            ))));
                            continue;
                        }
                    }
                }

                let Some((_, ctx)) = loaded.as_ref() else {
                    continue;
                };
                let text = transcribe(ctx, &samples, &language);
                let _ = result_tx.send(VoiceMsg::TranscriptionDone(text));

                if !keep_loaded {
                    loaded = None;
                }
            }
            VoiceCmd::Cancel => {
                recording = None;
            }
            VoiceCmd::Unload => {
                loaded = None;
            }
        }
    }
}

fn start_recording(backend: DictationBackend) -> Result<ActiveRecording, String> {
    #[cfg(target_os = "macos")]
    macos_mic::ensure_permission()?;

    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or("No microphone input device found")?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("No usable microphone input config: {e}"))?;
    let sample_format = supported.sample_format();
    let channels = supported.channels() as usize;
    let sample_rate = supported.sample_rate();
    let config: cpal::StreamConfig = supported.into();

    let samples: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let err_fn = |err| log::warn!("microphone stream error: {err}");

    let stream = {
        let samples = samples.clone();
        match sample_format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                config,
                move |data: &[f32], _| {
                    if let Ok(mut buf) = samples.lock() {
                        buf.extend_from_slice(data);
                    }
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                config,
                move |data: &[i16], _| {
                    if let Ok(mut buf) = samples.lock() {
                        buf.extend(data.iter().map(|&s| s as f32 / i16::MAX as f32));
                    }
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_input_stream(
                config,
                move |data: &[u16], _| {
                    if let Ok(mut buf) = samples.lock() {
                        buf.extend(data.iter().map(|&s| (s as f32 - 32768.0) / 32768.0));
                    }
                },
                err_fn,
                None,
            ),
            other => return Err(format!("Unsupported microphone sample format: {other:?}")),
        }
        .map_err(|e| format!("Could not open microphone stream: {e}"))?
    };
    stream
        .play()
        .map_err(|e| format!("Could not start microphone stream: {e}"))?;

    Ok(ActiveRecording {
        stream,
        samples,
        channels,
        sample_rate,
        backend,
        claude: None,
        segment_start: 0,
    })
}

/// Load a local Whisper model file for a single transcription (used by the headless daemon's
/// phone dictation endpoint).
pub(crate) fn transcribe_local_file(
    model_path: &std::path::Path,
    samples_16k_mono: &[f32],
    language: &str,
) -> Result<String, String> {
    let ctx = WhisperContext::new_with_params(model_path, WhisperContextParameters::default())
        .map_err(|e| format!("failed to load voice model: {e}"))?;
    transcribe(&ctx, samples_16k_mono, language)
}

fn transcribe(ctx: &WhisperContext, samples: &[f32], language: &str) -> Result<String, String> {
    let mut state = ctx.create_state().map_err(|e| e.to_string())?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_print_progress(false);
    params.set_print_special(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    let lang = language.trim();
    if !lang.is_empty() && lang != "auto" {
        params.set_language(Some(lang));
    }
    state.full(params, samples).map_err(|e| e.to_string())?;
    let mut out = String::new();
    for segment in state.as_iter() {
        if let Ok(text) = segment.to_str() {
            out.push_str(text.trim());
            out.push(' ');
        }
    }
    Ok(out.trim().to_string())
}

/// Downmix to mono and linearly resample to the 16kHz whisper.cpp expects. Speech dictation
/// doesn't need a high-quality resampler; linear interpolation is more than good enough and
/// avoids pulling in another crate.
fn resample_mono_16k(samples: &[f32], channels: usize, sample_rate: u32) -> Vec<f32> {
    let mono: Vec<f32> = if channels <= 1 {
        samples.to_vec()
    } else {
        samples
            .chunks(channels)
            .map(|c| c.iter().sum::<f32>() / channels as f32)
            .collect()
    };
    if sample_rate == TARGET_SAMPLE_RATE || mono.is_empty() {
        return mono;
    }
    let ratio = sample_rate as f64 / TARGET_SAMPLE_RATE as f64;
    let out_len = (mono.len() as f64 / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - idx as f64) as f32;
        let a = mono.get(idx).copied().unwrap_or(0.0);
        let b = mono.get(idx + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
    }
    out
}

#[cfg(target_os = "macos")]
mod macos_mic {
    use std::sync::{Arc, Mutex, mpsc};

    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, Bool};
    use objc2_foundation::{NSBundle, NSString, ns_string};

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVMediaTypeAudio: *const NSString;
    }

    pub(super) const STATUS_NOT_DETERMINED: isize = 0;
    pub(super) const STATUS_RESTRICTED: isize = 1;
    pub(super) const STATUS_DENIED: isize = 2;
    pub(super) const STATUS_AUTHORIZED: isize = 3;

    const DENIED_MSG: &str = "Microphone access is denied. Enable oxi in System Settings → Privacy & Security → Microphone, then try again.";
    const RESTRICTED_MSG: &str = "Microphone access is restricted by macOS privacy settings.";
    const MISSING_PLIST_MSG: &str = "This oxi.app bundle is missing NSMicrophoneUsageDescription in Info.plist, so macOS blocks microphone access. Update or rebuild oxi.app.";

    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum Decision {
        Allow,
        Request,
        Deny(String),
    }

    pub(super) fn decide(status: isize, missing_usage_description: bool) -> Decision {
        match status {
            STATUS_AUTHORIZED => Decision::Allow,
            STATUS_RESTRICTED => Decision::Deny(RESTRICTED_MSG.into()),
            STATUS_DENIED => Decision::Deny(DENIED_MSG.into()),
            STATUS_NOT_DETERMINED if missing_usage_description => {
                Decision::Deny(MISSING_PLIST_MSG.into())
            }
            STATUS_NOT_DETERMINED => Decision::Request,
            _ => Decision::Allow,
        }
    }

    /// Check macOS microphone privacy permission before opening CoreAudio.
    ///
    /// CoreAudio (`cpal`) still opens a stream when TCC denies access and silently delivers
    /// all-zero samples, so dictation would look active while hearing nothing. Checking
    /// `AVCaptureDevice` first lets us prompt explicitly on first use and surface a clear
    /// error when access is denied or the `.app` bundle lacks `NSMicrophoneUsageDescription`.
    pub(super) fn ensure_permission() -> Result<(), String> {
        // SAFETY: `AVMediaTypeAudio` is a constant Foundation string exported by AVFoundation.
        let media_type = unsafe { AVMediaTypeAudio };
        if media_type.is_null() {
            return Ok(());
        }
        let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
            return Ok(());
        };
        // SAFETY: `authorizationStatusForMediaType:` takes a non-null `AVMediaType` (`NSString *`)
        // and returns `AVAuthorizationStatus` (`NSInteger`).
        let status: isize = unsafe { msg_send![cls, authorizationStatusForMediaType: media_type] };
        match decide(status, bundle_missing_usage_description()) {
            Decision::Allow => Ok(()),
            Decision::Deny(msg) => Err(msg),
            Decision::Request => request_access(cls, media_type),
        }
    }

    /// True when running from a `.app` bundle whose `Info.plist` lacks a non-empty
    /// `NSMicrophoneUsageDescription`. Calling `requestAccessForMediaType:` in that state
    /// triggers a TCC `SIGABRT`. Bare binaries launched from a terminal have no bundle ID and
    /// inherit the terminal's plist instead.
    fn bundle_missing_usage_description() -> bool {
        let bundle = NSBundle::mainBundle();
        if bundle.bundleIdentifier().is_none() {
            return false;
        }
        bundle
            .objectForInfoDictionaryKey(ns_string!("NSMicrophoneUsageDescription"))
            .and_then(|obj| obj.downcast::<NSString>().ok())
            .is_none_or(|s| s.to_string().trim().is_empty())
    }

    fn request_access(cls: &AnyClass, media_type: *const NSString) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let tx = Arc::new(Mutex::new(Some(tx)));
        let block = RcBlock::new(move |granted: Bool| {
            if let Some(tx) = tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(granted.as_bool());
            }
        });
        // SAFETY: `requestAccessForMediaType:completionHandler:` takes a valid `AVMediaType`
        // and a `void (^)(BOOL)` block, and may be called from a background thread.
        unsafe {
            let _: () = msg_send![
                cls,
                requestAccessForMediaType: media_type,
                completionHandler: &*block
            ];
        }
        match rx.recv() {
            Ok(true) => Ok(()),
            Ok(false) => Err(DENIED_MSG.into()),
            Err(_) => Err("Could not request microphone permission from macOS.".into()),
        }
    }

    #[cfg(test)]
    pub(super) fn audio_media_type_string() -> Option<String> {
        // SAFETY: `AVMediaTypeAudio` is a static `NSString *` exported by AVFoundation.
        let ptr = unsafe { AVMediaTypeAudio };
        (!ptr.is_null()).then(|| unsafe { (&*ptr).to_string() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_meter_tracks_only_new_audio_without_blocking() {
        let samples = Arc::new(Mutex::new(vec![0.9; 100]));
        let mut meter = InputMeter {
            samples: Arc::downgrade(&samples),
            window: 10,
            last_end: 100,
        };
        assert_eq!(meter.level(), 0.0);
        samples.lock().unwrap().extend([0.0; 10]);
        assert_eq!(meter.level(), 0.0);
        let mut guard = samples.lock().unwrap();
        guard.extend([0.01; 10]);
        assert_eq!(meter.level(), 0.0);
        drop(guard);
        let quiet = meter.level();
        samples.lock().unwrap().extend([0.4; 10]);
        assert!(quiet > 0.0 && meter.level() > quiet);
        assert_eq!(meter.level(), 0.0);
        drop(samples);
        assert_eq!(meter.level(), 0.0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_mic_permission_decisions_and_framework_linkage() {
        use macos_mic::*;
        assert_eq!(decide(STATUS_AUTHORIZED, false), Decision::Allow);
        assert_eq!(decide(STATUS_AUTHORIZED, true), Decision::Allow);
        assert_eq!(decide(STATUS_NOT_DETERMINED, false), Decision::Request);
        assert!(matches!(
            decide(STATUS_NOT_DETERMINED, true),
            Decision::Deny(msg) if msg.contains("NSMicrophoneUsageDescription")
        ));
        assert!(matches!(
            decide(STATUS_DENIED, false),
            Decision::Deny(msg) if msg.contains("System Settings")
        ));
        assert!(matches!(
            decide(STATUS_RESTRICTED, false),
            Decision::Deny(msg) if msg.contains("restricted")
        ));
        assert_eq!(audio_media_type_string().as_deref(), Some("soun"));
        assert!(objc2::runtime::AnyClass::get(c"AVCaptureDevice").is_some());
    }
}
