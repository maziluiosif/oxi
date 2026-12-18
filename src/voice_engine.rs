//! Voice dictation: microphone capture (`cpal`) + transcription, either local Whisper
//! (`whisper-rs`, in-process bindings over whisper.cpp — see [`crate::voice_models`] for why
//! this isn't a downloaded subprocess like [`crate::local_models`]) or Claude, streamed live
//! while recording ([`crate::voice_stream`]). With Claude, a selected Whisper model is the
//! fallback when the stream fails.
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
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

const TARGET_SAMPLE_RATE: u32 = 16_000;

/// A downloaded Whisper model to transcribe with.
#[derive(Debug, Clone)]
pub struct LocalModel {
    pub path: PathBuf,
    pub keep_loaded: bool,
}

pub enum VoiceCmd {
    /// `claude_language`: stream to Claude while recording (with this language hint).
    StartRecording {
        claude_language: Option<String>,
    },
    /// `local`: the Whisper model to use (the fallback when the recording streams to Claude).
    StopAndTranscribe {
        local: Option<LocalModel>,
        language: String,
    },
    /// Drop the recording without transcribing.
    Cancel,
    Unload,
}

#[derive(Debug, Clone)]
pub enum VoiceMsg {
    RecordingStarted(Result<(), String>),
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
    /// Spawn the dedicated background thread. Call once at app startup; the returned handle
    /// and receiver are safe to share/move to the UI thread.
    pub fn spawn() -> (Self, mpsc::Receiver<VoiceMsg>) {
        let (tx, rx) = mpsc::channel::<VoiceCmd>();
        let (result_tx, result_rx) = mpsc::channel::<VoiceMsg>();
        std::thread::spawn(move || run(rx, result_tx));
        (Self { tx }, result_rx)
    }

    pub fn start_recording(&self, claude_language: Option<String>) {
        let _ = self.tx.send(VoiceCmd::StartRecording { claude_language });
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
    claude: Option<crate::voice_stream::ClaudeStream>,
}

fn run(rx: mpsc::Receiver<VoiceCmd>, result_tx: mpsc::Sender<VoiceMsg>) {
    let mut recording: Option<ActiveRecording> = None;
    let mut loaded: Option<(PathBuf, WhisperContext)> = None;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            VoiceCmd::StartRecording { claude_language } => {
                // A new recording replaces one that was never stopped.
                recording = None;
                let result = start_recording();
                match result {
                    Ok(mut active) => {
                        if let Some(language) = claude_language {
                            let live_tx = result_tx.clone();
                            let failed_tx = result_tx.clone();
                            active.claude = Some(crate::voice_stream::ClaudeStream::start(
                                active.samples.clone(),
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
                        recording = Some(active);
                        let _ = result_tx.send(VoiceMsg::RecordingStarted(Ok(())));
                    }
                    Err(e) => {
                        let _ = result_tx.send(VoiceMsg::RecordingStarted(Err(e)));
                    }
                }
            }
            VoiceCmd::StopAndTranscribe { local, language } => {
                let Some(mut active) = recording.take() else {
                    let _ = result_tx.send(VoiceMsg::TranscriptionDone(Err(
                        "not recording".to_string()
                    )));
                    continue;
                };
                // Stop the microphone first so the Claude stream sees the complete capture.
                drop(active.stream);
                let mut claude_error = None;
                if let Some(claude) = active.claude.take() {
                    match claude.finish() {
                        Ok(text) => {
                            let _ = result_tx.send(VoiceMsg::TranscriptionDone(Ok(text)));
                            continue;
                        }
                        Err(e) => {
                            log::warn!("Claude dictation failed: {e}");
                            claude_error = Some(e);
                        }
                    }
                }
                let Some(LocalModel {
                    path: model_path,
                    keep_loaded,
                }) = local
                else {
                    let e = claude_error.unwrap_or_else(|| "No Whisper model selected".into());
                    let _ = result_tx.send(VoiceMsg::TranscriptionDone(Err(e)));
                    continue;
                };
                let samples = resample_mono_16k(
                    &active.samples.lock().unwrap_or_else(|e| e.into_inner()),
                    active.channels,
                    active.sample_rate,
                );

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

fn start_recording() -> Result<ActiveRecording, String> {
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
        claude: None,
    })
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
