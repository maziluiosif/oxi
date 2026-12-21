//! Claude dictation: streams microphone audio to the speech-to-text endpoint Claude Code's
//! `/voice` uses, authenticated with Claude Code's subscription sign-in
//! ([`crate::claude_code_auth`]).
//!
//! The endpoint is not a public API, so it can change without notice; local Whisper stays the
//! default and the fallback. Protocol, as Claude Code speaks it:
//! - `wss://api.anthropic.com/api/ws/speech_to_text/voice_stream?encoding=linear16&sample_rate=16000&channels=1[&language=xx]&use_conversation_engine=true`
//!   with `Authorization: Bearer <oauth token>`.
//! - Client sends binary frames of 16 kHz mono s16le PCM, `{"type":"KeepAlive"}` when idle and
//!   `{"type":"CloseStream"}` to finish.
//! - Server sends `{"type":"TranscriptText","data":…}` with the whole transcript so far (it
//!   replaces, it doesn't append), `TranscriptEndpoint` at an utterance end, `TranscriptError`
//!   / `error`, and `TranscriptStreamEnd` once the final text was sent after `CloseStream`.
//!
//! A [`ClaudeStream`] runs on its own thread with a current-thread Tokio runtime. It reads the
//! shared capture buffer the voice engine's `cpal` callback fills (so audio captured before the
//! socket connects is sent as soon as it does) and reports live text through a callback.

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

const ENDPOINT: &str = "wss://api.anthropic.com/api/ws/speech_to_text/voice_stream";
const TARGET_SAMPLE_RATE: u32 = 16_000;
const SEND_EVERY: Duration = Duration::from_millis(100);
const KEEPALIVE_EVERY: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for the final transcript after `CloseStream`.
const FINAL_TIMEOUT: Duration = Duration::from_secs(8);

/// One dictation streamed to Claude. Dropping it without [`ClaudeStream::finish`] cancels it.
pub struct ClaudeStream {
    finish_tx: Option<tokio::sync::oneshot::Sender<()>>,
    done_rx: mpsc::Receiver<Result<String, String>>,
}

impl ClaudeStream {
    /// Connect and start streaming `samples` (interleaved f32 at `sample_rate`, appended to by
    /// the capture callback). `on_text` gets the whole transcript so far whenever it changes;
    /// `on_failed` gets the error if the stream fails before [`Self::finish`] is called.
    pub fn start(
        samples: Arc<Mutex<Vec<f32>>>,
        segment_start: usize,
        channels: usize,
        sample_rate: u32,
        language: String,
        on_text: impl Fn(String) + Send + 'static,
        on_failed: impl FnOnce(String) + Send + 'static,
    ) -> Self {
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let e = format!("Could not start Claude dictation: {e}");
                    on_failed(e.clone());
                    let _ = done_tx.send(Err(e));
                    return;
                }
            };
            let encoder = PcmEncoder::new(channels, sample_rate, segment_start);
            let session = Session {
                samples,
                encoder,
                transcript: Transcript::default(),
                on_text: Box::new(on_text),
            };
            let result = rt.block_on(session.run(language, finish_rx));
            if let Err(e) = &result
                && !e.finishing
            {
                on_failed(e.message.clone());
            }
            let _ = done_tx.send(result.map_err(|e| e.message));
        });
        Self {
            finish_tx: Some(finish_tx),
            done_rx,
        }
    }

    /// Stop after the audio captured so far and wait for the final transcript. Call after the
    /// microphone stream was dropped, so nothing is still being appended.
    pub fn finish(mut self) -> Result<String, String> {
        if let Some(tx) = self.finish_tx.take() {
            let _ = tx.send(());
        }
        self.done_rx
            .recv_timeout(
                crate::claude_code_auth::REFRESH_TIMEOUT
                    + CONNECT_TIMEOUT
                    + FINAL_TIMEOUT
                    + Duration::from_secs(2),
            )
            .unwrap_or_else(|_| Err("Claude dictation timed out".to_string()))
    }
}

struct StreamError {
    message: String,
    /// The failure happened after `finish` was requested (so it is reported only once, as
    /// the result).
    finishing: bool,
}

struct Session {
    samples: Arc<Mutex<Vec<f32>>>,
    encoder: PcmEncoder,
    transcript: Transcript,
    on_text: Box<dyn Fn(String) + Send>,
}

impl Session {
    async fn run(
        mut self,
        language: String,
        mut finish_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<String, StreamError> {
        let early = |message: String| StreamError {
            message,
            finishing: false,
        };
        let token = crate::claude_code_auth::fresh_access_token()
            .await
            .map_err(early)?;
        let mut request = stream_url(&language)
            .into_client_request()
            .map_err(|e| early(e.to_string()))?;
        let headers = request.headers_mut();
        headers.insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|e| early(e.to_string()))?,
        );
        headers.insert(
            "User-Agent",
            HeaderValue::from_str(&format!("oxi/{}", env!("CARGO_PKG_VERSION")))
                .map_err(|e| early(e.to_string()))?,
        );
        let connector = tls_connector().map_err(early)?;
        let connect =
            tokio_tungstenite::connect_async_tls_with_config(request, None, true, Some(connector));
        // The user may stop before the socket is up; keep waiting for it either way, the
        // captured audio is still worth transcribing.
        let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect)
            .await
            .map_err(|_| early("Could not reach Claude's voice service (timed out)".into()))?
            .map_err(|e| early(connect_error(e)))?;
        let (mut sink, mut stream) = ws.split();
        let send_err = |e: WsError, finishing| StreamError {
            message: format!("Claude dictation connection lost: {e}"),
            finishing,
        };
        sink.send(Message::text(r#"{"type":"KeepAlive"}"#))
            .await
            .map_err(|e| send_err(e, false))?;

        let mut ticker = tokio::time::interval(SEND_EVERY);
        let mut last_sent = tokio::time::Instant::now();
        let mut closing: Option<tokio::time::Instant> = None;
        loop {
            let deadline = closing.unwrap_or_else(|| tokio::time::Instant::now() + FINAL_TIMEOUT);
            tokio::select! {
                _ = ticker.tick(), if closing.is_none() => {
                    let pcm = self.take_pcm(false);
                    if !pcm.is_empty() {
                        sink.send(Message::binary(pcm)).await.map_err(|e| send_err(e, false))?;
                        last_sent = tokio::time::Instant::now();
                    } else if last_sent.elapsed() >= KEEPALIVE_EVERY {
                        sink.send(Message::text(r#"{"type":"KeepAlive"}"#))
                            .await
                            .map_err(|e| send_err(e, false))?;
                        last_sent = tokio::time::Instant::now();
                    }
                }
                finish = &mut finish_rx, if closing.is_none() => {
                    if finish.is_err() {
                        // Cancelled: the handle was dropped without finishing.
                        let _ = sink.close().await;
                        return Err(StreamError { message: "cancelled".into(), finishing: true });
                    }
                    let pcm = self.take_pcm(true);
                    if !pcm.is_empty() {
                        sink.send(Message::binary(pcm)).await.map_err(|e| send_err(e, true))?;
                    }
                    sink.send(Message::text(r#"{"type":"CloseStream"}"#))
                        .await
                        .map_err(|e| send_err(e, true))?;
                    closing = Some(tokio::time::Instant::now() + FINAL_TIMEOUT);
                }
                msg = stream.next() => {
                    let finishing = closing.is_some();
                    match msg {
                        Some(Ok(Message::Text(text))) => match self.on_server_message(&text) {
                            ServerEvent::Continue => {}
                            ServerEvent::End => return Ok(self.transcript.full()),
                            ServerEvent::Error(message) => {
                                return Err(StreamError { message, finishing });
                            }
                        },
                        Some(Ok(Message::Close(_))) | None => {
                            return if finishing {
                                Ok(self.transcript.full())
                            } else {
                                Err(StreamError {
                                    message: "Claude's voice service closed the connection".into(),
                                    finishing,
                                })
                            };
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => return Err(send_err(e, finishing)),
                    }
                }
                _ = tokio::time::sleep_until(deadline), if closing.is_some() => {
                    let text = self.transcript.full();
                    return if text.is_empty() {
                        Err(StreamError {
                            message: "Claude dictation timed out waiting for the transcript".into(),
                            finishing: true,
                        })
                    } else {
                        Ok(text)
                    };
                }
            }
        }
    }

    fn take_pcm(&mut self, flush: bool) -> Vec<u8> {
        let raw = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        self.encoder.encode(&raw, flush)
    }

    fn on_server_message(&mut self, text: &str) -> ServerEvent {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
            return ServerEvent::Continue;
        };
        match v["type"].as_str().unwrap_or_default() {
            "TranscriptText" | "TranscriptInterim" => {
                if let Some(data) = v["data"].as_str()
                    && self.transcript.update(data)
                {
                    (self.on_text)(self.transcript.full());
                }
                ServerEvent::Continue
            }
            "TranscriptEndpoint" => {
                self.transcript.endpoint();
                ServerEvent::Continue
            }
            "TranscriptStreamEnd" => ServerEvent::End,
            "TranscriptError" | "error" => {
                let detail = ["message", "error", "description", "data"]
                    .iter()
                    .find_map(|k| v[*k].as_str())
                    .unwrap_or("unknown error");
                ServerEvent::Error(format!("Claude dictation failed: {detail}"))
            }
            _ => ServerEvent::Continue,
        }
    }
}

enum ServerEvent {
    Continue,
    End,
    Error(String),
}

fn stream_url(language: &str) -> String {
    let mut url =
        format!("{ENDPOINT}?encoding=linear16&sample_rate={TARGET_SAMPLE_RATE}&channels=1");
    let lang = language.trim();
    if !lang.is_empty() && lang != "auto" {
        url.push_str("&language=");
        url.push_str(&url::form_urlencoded::byte_serialize(lang.as_bytes()).collect::<String>());
    }
    url.push_str("&use_conversation_engine=true");
    url
}

/// This build links rustls with two crypto providers, so it can't pick a process default:
/// name one explicitly and verify certificates with the OS, like reqwest does.
fn tls_connector() -> Result<tokio_tungstenite::Connector, String> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| e.to_string())?
    .with_platform_verifier()
    .map_err(|e| e.to_string())?
    .with_no_client_auth();
    Ok(tokio_tungstenite::Connector::Rustls(Arc::new(config)))
}

fn connect_error(e: WsError) -> String {
    match e {
        WsError::Http(resp) => match resp.status().as_u16() {
            401 | 403 => "Claude rejected Claude Code's sign-in. Run Claude Code once to refresh it, then try again.".to_string(),
            429 => "Claude's voice service is busy or over its limit. Try again shortly.".to_string(),
            code => format!("Claude's voice service refused the connection (HTTP {code})"),
        },
        other => format!("Could not reach Claude's voice service: {other}"),
    }
}

/// Assembles the live transcript. The server sends the whole text so far each time; after an
/// endpoint it may start a fresh segment, so committed text is kept and a repeated prefix is
/// dropped rather than doubled.
#[derive(Default)]
struct Transcript {
    committed: String,
    current: String,
}

impl Transcript {
    /// Returns true when the full text changed.
    fn update(&mut self, data: &str) -> bool {
        let data = data.trim();
        // An empty update (sent as a segment closes, or as the stream ends) carries no words:
        // taking it would wipe the segment the user still sees, and the final transcript with it.
        if data.is_empty() {
            return false;
        }
        if !self.committed.is_empty() && data.starts_with(self.committed.as_str()) {
            // Cumulative again: it carries the committed text itself.
            self.committed.clear();
        } else if data == self.current {
            return false;
        }
        self.current = data.to_string();
        true
    }

    fn endpoint(&mut self) {
        if !self.current.is_empty() {
            self.committed = self.full();
            self.current.clear();
        }
    }

    fn full(&self) -> String {
        match (self.committed.is_empty(), self.current.is_empty()) {
            (true, _) => self.current.clone(),
            (false, true) => self.committed.clone(),
            (false, false) => format!("{} {}", self.committed, self.current),
        }
    }
}

/// Incremental downmix + linear resample of the growing capture buffer to 16 kHz mono s16le.
struct PcmEncoder {
    channels: usize,
    /// Source samples per output sample.
    ratio: f64,
    raw_consumed: usize,
    mono: Vec<f32>,
    /// Absolute index of `mono[0]` in the mono source stream.
    mono_base: usize,
    next_out: u64,
}

impl PcmEncoder {
    fn new(channels: usize, sample_rate: u32, segment_start: usize) -> Self {
        Self {
            channels: channels.max(1),
            ratio: sample_rate.max(1) as f64 / TARGET_SAMPLE_RATE as f64,
            raw_consumed: segment_start,
            mono: Vec::new(),
            mono_base: 0,
            next_out: 0,
        }
    }

    /// Encode what `raw` gained since the last call. With `flush`, also emit the samples that
    /// would otherwise wait for one more source sample to interpolate against.
    fn encode(&mut self, raw: &[f32], flush: bool) -> Vec<u8> {
        let ch = self.channels;
        let frames = raw.len().saturating_sub(self.raw_consumed) / ch;
        for frame in raw[self.raw_consumed..self.raw_consumed + frames * ch].chunks_exact(ch) {
            self.mono.push(frame.iter().sum::<f32>() / ch as f32);
        }
        self.raw_consumed += frames * ch;

        let end = self.mono_base + self.mono.len();
        let mut out = Vec::new();
        loop {
            let src = self.next_out as f64 * self.ratio;
            let idx = src.floor() as usize;
            if idx >= end || (idx + 1 >= end && !flush) {
                break;
            }
            let a = self.mono[idx - self.mono_base];
            let b = self
                .mono
                .get(idx + 1 - self.mono_base)
                .copied()
                .unwrap_or(a);
            let v = a + (b - a) * (src - idx as f64) as f32;
            let s = (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            out.extend_from_slice(&s.to_le_bytes());
            self.next_out += 1;
        }
        let keep_from =
            ((self.next_out as f64 * self.ratio).floor() as usize).clamp(self.mono_base, end);
        self.mono.drain(..keep_from - self.mono_base);
        self.mono_base = keep_from;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live check against the real service with Claude Code's sign-in:
    /// `OXI_VOICE_WAV=/path/16k-mono-s16.wav cargo test --lib live_claude_stream -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_claude_stream() {
        let path = std::env::var("OXI_VOICE_WAV").expect("OXI_VOICE_WAV");
        let wav = std::fs::read(path).unwrap();
        let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let pcm: Vec<f32> = wav[data..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b) as f32 / i16::MAX as f32)
            .collect();
        let samples = Arc::new(Mutex::new(Vec::new()));
        let stream = ClaudeStream::start(
            samples.clone(),
            0,
            1,
            16_000,
            std::env::var("OXI_VOICE_LANG").unwrap_or_else(|_| "auto".into()),
            |t| println!("live: {t}"),
            |e| println!("failed: {e}"),
        );
        // Feed it like a microphone would, in real time.
        for chunk in pcm.chunks(1600) {
            samples.lock().unwrap().extend_from_slice(chunk);
            std::thread::sleep(Duration::from_millis(100));
        }
        let text = stream.finish();
        println!("final: {text:?}");
        assert!(!text.unwrap().is_empty());
    }

    #[test]
    fn url_omits_auto_language() {
        assert!(!stream_url("auto").contains("language="));
        assert!(!stream_url("").contains("language="));
        assert!(stream_url("ro").contains("&language=ro&"));
        assert!(stream_url("ro").ends_with("use_conversation_engine=true"));
    }

    #[test]
    fn transcript_replaces_and_survives_endpoints() {
        let mut t = Transcript::default();
        assert!(t.update("Hello"));
        assert!(t.update("Hello world"));
        assert!(!t.update("Hello world"));
        assert_eq!(t.full(), "Hello world");
        t.endpoint();
        // A fresh segment after the endpoint is appended…
        t.update("Second one");
        assert_eq!(t.full(), "Hello world Second one");
        t.endpoint();
        // …and a cumulative one isn't doubled.
        t.update("Hello world Second one. Third");
        assert_eq!(t.full(), "Hello world Second one. Third");
    }

    #[test]
    fn empty_updates_never_wipe_what_was_heard() {
        let mut t = Transcript::default();
        assert!(t.update("Trimite mesajul"));
        assert!(!t.update(""));
        assert!(!t.update("  "));
        assert_eq!(t.full(), "Trimite mesajul");
        t.endpoint();
        assert!(!t.update(""));
        assert_eq!(t.full(), "Trimite mesajul");
    }

    #[test]
    fn fresh_segment_skips_audio_before_manual_edit() {
        let mut raw = vec![0.9; 2400];
        let mut next = PcmEncoder::new(2, 48_000, raw.len());
        assert!(next.encode(&raw, false).is_empty());
        raw.extend([-0.5; 960]);
        let mut expected = PcmEncoder::new(2, 48_000, 0);
        assert_eq!(next.encode(&raw, true), expected.encode(&raw[2400..], true));
    }

    #[test]
    fn encoder_resamples_incrementally_like_one_shot() {
        let rate = 48_000;
        let raw: Vec<f32> = (0..rate)
            .flat_map(|i| {
                let s = (i as f32 * 0.01).sin() * 0.5;
                [s, s]
            })
            .collect();
        let mut whole = PcmEncoder::new(2, rate, 0);
        let one_shot = whole.encode(&raw, true);
        let mut inc = PcmEncoder::new(2, rate, 0);
        let mut chunked = Vec::new();
        let mut filled = 0;
        for step in [1001usize, 7, 4800, 30_000, 10_000] {
            filled = (filled + step).min(raw.len());
            chunked.extend(inc.encode(&raw[..filled], false));
        }
        chunked.extend(inc.encode(&raw, true));
        assert_eq!(one_shot.len(), 16_000 * 2);
        assert_eq!(chunked, one_shot);
        assert!(inc.mono.len() < 8, "consumed source is dropped");
    }
}
