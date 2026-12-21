//! Phone / remote dictation over the headless JSON-lines protocol.
//!
//! Clients stream 16 kHz mono signed 16-bit little-endian PCM chunks:
//! - `voice.status` -> `{ backend, language, available: ["claude", "codex", "local"] }`
//! - `voice.start` `{ backend?, language? }` -> `{ id, backend, sample_rate: 16000, channels: 1 }`
//! - `voice.chunk` `{ id, audio }` (`audio`: base64 s16le PCM) -> `{}`
//! - `voice.stop` `{ id }` -> `{ text, backend }`
//! - `voice.cancel` `{ id }` -> `{}`
//!
//! With Claude, the server forwards audio incrementally to [`crate::voice_stream::ClaudeStream`]
//! and pushes `voice.transcript` / `voice.error` notifications to the owning client only.
//! With Codex, chunks are buffered and uploaded once stopped through [`crate::voice_codex`].
//! A downloaded local Whisper model on the server serves both as a selectable backend and as a
//! fallback when a remote backend fails.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use serde_json::{Value, json};

use crate::settings::{AppSettings, DictationBackend};

pub(super) const SAMPLE_RATE: u32 = 16_000;
/// 10 minutes of 16 kHz mono audio (~19.2 MB s16le on the wire, ~38.4 MB f32 in memory;
/// safely under Codex's 25 MB WAV upload limit).
const MAX_SAMPLES: usize = SAMPLE_RATE as usize * 60 * 10;

#[derive(Default)]
pub(super) struct VoiceSessions {
    next_id: u64,
    active: HashMap<u64, ActiveVoice>,
}

struct ActiveVoice {
    client: u64,
    backend: DictationBackend,
    language: String,
    samples: Arc<Mutex<Vec<f32>>>,
    claude: Option<crate::voice_stream::ClaudeStream>,
    local_fallback: Option<PathBuf>,
}

/// What dictation backends are configured and ready on this server.
pub(super) fn info(settings: &AppSettings) -> Value {
    let claude = crate::claude_code_auth::check_signed_in().is_ok();
    let codex = crate::voice_codex::has_credentials();
    let local = local_model_path(settings).is_some();
    let available = available_slugs(claude, codex, local);
    json!({
        "backend": backend_slug(settings.dictation.backend),
        "language": settings.dictation.language,
        "available": available,
    })
}

fn available_slugs(claude: bool, codex: bool, local: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    if claude {
        out.push("claude");
    }
    if codex {
        out.push("codex");
    }
    if local {
        out.push("local");
    }
    out
}

pub(super) fn backend_slug(backend: DictationBackend) -> &'static str {
    match backend {
        DictationBackend::Local => "local",
        DictationBackend::Claude => "claude",
        DictationBackend::Codex => "codex",
    }
}

fn parse_backend(raw: &str) -> Result<DictationBackend, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "claude" => Ok(DictationBackend::Claude),
        "codex" => Ok(DictationBackend::Codex),
        "local" | "whisper" => Ok(DictationBackend::Local),
        other => Err(format!("Unknown dictation backend: {other}")),
    }
}

fn local_model_path(settings: &AppSettings) -> Option<PathBuf> {
    let id = settings.dictation.model_id.as_deref()?;
    let manifest = crate::voice_models::load_manifest();
    manifest
        .models
        .iter()
        .find(|m| m.id == id)
        .map(|m| PathBuf::from(&m.path))
        .filter(|p| p.exists())
}

fn decode_s16le_pcm(encoded: &str) -> Result<Vec<f32>, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|e| format!("Invalid audio chunk: {e}"))?;
    if !bytes.len().is_multiple_of(2) {
        return Err("Invalid audio chunk: odd byte length for s16le PCM".into());
    }
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let s = i16::from_le_bytes(*pair);
            s as f32 / i16::MAX as f32
        })
        .collect())
}

fn send_note(writer: &Sender<Arc<str>>, method: &str, params: Value) {
    let line = json!({ "method": method, "params": params }).to_string();
    let _ = writer.send(line.into());
}

impl VoiceSessions {
    pub(super) fn start(
        &mut self,
        client: u64,
        writer: Sender<Arc<str>>,
        settings: &AppSettings,
        params: &Value,
    ) -> Result<Value, String> {
        let backend = match params["backend"].as_str().filter(|s| !s.trim().is_empty()) {
            Some(raw) => parse_backend(raw)?,
            None => settings.dictation.backend,
        };
        let language = params["language"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&settings.dictation.language)
            .to_string();
        let local_fallback = local_model_path(settings);

        match backend {
            DictationBackend::Claude => {
                // The stream refreshes an expired token itself, off the server's main loop.
                crate::claude_code_auth::check_signed_in()?;
            }
            DictationBackend::Codex => {
                if !crate::voice_codex::has_credentials() {
                    return Err(crate::voice_codex::NOT_SIGNED_IN_MSG.to_string());
                }
            }
            DictationBackend::Local => {
                if local_fallback.is_none() {
                    return Err(
                        "No local Whisper model is downloaded on this server. Select Claude or Codex, or download a model in Settings → Voice."
                            .into(),
                    );
                }
            }
        }

        // One active recording per client keeps abandoned streams from piling up.
        self.remove_client(client);

        self.next_id += 1;
        let id = self.next_id;
        let samples = Arc::new(Mutex::new(Vec::new()));
        let claude = if backend == DictationBackend::Claude {
            let text_writer = writer.clone();
            let err_writer = writer;
            Some(crate::voice_stream::ClaudeStream::start(
                samples.clone(),
                0,
                1,
                SAMPLE_RATE,
                language.clone(),
                move |text| {
                    send_note(
                        &text_writer,
                        "voice.transcript",
                        json!({ "id": id, "text": text }),
                    );
                },
                move |error| {
                    send_note(
                        &err_writer,
                        "voice.error",
                        json!({ "id": id, "error": error }),
                    );
                },
            ))
        } else {
            None
        };

        self.active.insert(
            id,
            ActiveVoice {
                client,
                backend,
                language,
                samples,
                claude,
                local_fallback,
            },
        );
        Ok(json!({
            "id": id,
            "backend": backend_slug(backend),
            "sample_rate": SAMPLE_RATE,
            "channels": 1,
        }))
    }

    pub(super) fn chunk(&mut self, client: u64, params: &Value) -> Result<Value, String> {
        let id = params["id"]
            .as_u64()
            .ok_or_else(|| "missing parameter: id".to_string())?;
        let audio = params["audio"]
            .as_str()
            .ok_or_else(|| "missing parameter: audio".to_string())?;
        let session = self
            .active
            .get(&id)
            .filter(|s| s.client == client)
            .ok_or_else(|| "No active voice recording".to_string())?;
        let decoded = decode_s16le_pcm(audio)?;
        let mut buf = session.samples.lock().unwrap_or_else(|e| e.into_inner());
        if buf.len().saturating_add(decoded.len()) > MAX_SAMPLES {
            return Err("Recording reached the 10-minute limit.".into());
        }
        buf.extend_from_slice(&decoded);
        Ok(json!({}))
    }

    pub(super) fn stop(
        &mut self,
        client: u64,
        params: &Value,
        done: impl FnOnce(Result<Value, String>) + Send + 'static,
    ) -> Result<(), String> {
        let id = params["id"]
            .as_u64()
            .ok_or_else(|| "missing parameter: id".to_string())?;
        let owned = self.active.get(&id).is_some_and(|s| s.client == client);
        if !owned {
            return Err("No active voice recording".into());
        }
        let session = self.active.remove(&id).expect("checked above");
        let spawned = std::thread::Builder::new()
            .name("oxi-headless-voice".into())
            .spawn(move || {
                let result = finalize_session(session);
                done(result);
            });
        if let Err(e) = spawned {
            return Err(format!("Could not finish dictation: {e}"));
        }
        Ok(())
    }

    pub(super) fn cancel(&mut self, client: u64, params: &Value) -> Result<Value, String> {
        if let Some(id) = params["id"].as_u64()
            && self.active.get(&id).is_some_and(|s| s.client == client)
        {
            self.active.remove(&id);
        } else {
            self.remove_client(client);
        }
        Ok(json!({}))
    }

    pub(super) fn remove_client(&mut self, client: u64) {
        self.active.retain(|_, s| s.client != client);
    }
}

fn finalize_session(mut session: ActiveVoice) -> Result<Value, String> {
    let mut remote_error = None;
    if let Some(claude) = session.claude.take() {
        match claude.finish() {
            Ok(text) => {
                return Ok(json!({
                    "text": text,
                    "backend": "claude",
                }));
            }
            Err(e) => {
                log::warn!("headless voice: Claude dictation failed: {e}");
                remote_error = Some(e);
            }
        }
    }
    let samples = session
        .samples
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if samples.is_empty() {
        return Ok(json!({
            "text": "",
            "backend": backend_slug(session.backend),
        }));
    }
    if session.backend == DictationBackend::Codex {
        match crate::voice_codex::transcribe(&samples) {
            Ok(text) => {
                return Ok(json!({
                    "text": text,
                    "backend": "codex",
                }));
            }
            Err(e) => {
                log::warn!("headless voice: Codex dictation failed: {e}");
                remote_error = Some(e);
            }
        }
    }
    if let Some(path) = session.local_fallback {
        let text = crate::voice_engine::transcribe_local_file(&path, &samples, &session.language)?;
        return Ok(json!({
            "text": text,
            "backend": "local",
        }));
    }
    Err(remote_error.unwrap_or_else(|| "No dictation backend available.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_s16le_pcm_and_rejects_bad_input() {
        let raw: Vec<u8> = [0i16, i16::MAX, -i16::MAX]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
        let decoded = decode_s16le_pcm(&encoded).unwrap();
        assert_eq!(decoded.len(), 3);
        assert_eq!(decoded[0], 0.0);
        assert!((decoded[1] - 1.0).abs() < 1e-4);
        assert!((decoded[2] + 1.0).abs() < 1e-4);

        let odd = base64::engine::general_purpose::STANDARD.encode([0u8, 1u8, 2u8]);
        assert!(decode_s16le_pcm(&odd).is_err());
        assert!(decode_s16le_pcm("not base64!!!").is_err());
    }

    #[test]
    fn parses_backends_and_lists_available() {
        assert_eq!(parse_backend("claude").unwrap(), DictationBackend::Claude);
        assert_eq!(parse_backend("Codex").unwrap(), DictationBackend::Codex);
        assert_eq!(parse_backend("whisper").unwrap(), DictationBackend::Local);
        assert!(parse_backend("unknown").is_err());
        assert_eq!(available_slugs(true, true, false), vec!["claude", "codex"]);
        assert_eq!(available_slugs(false, true, true), vec!["codex", "local"]);
    }

    #[test]
    fn enforces_client_ownership_on_chunk_and_cancel() {
        let mut sessions = VoiceSessions::default();
        sessions.active.insert(
            7,
            ActiveVoice {
                client: 1,
                backend: DictationBackend::Codex,
                language: "auto".into(),
                samples: Arc::new(Mutex::new(Vec::new())),
                claude: None,
                local_fallback: None,
            },
        );
        let pcm = base64::engine::general_purpose::STANDARD.encode([0u8, 0u8, 0x00, 0x40]);
        assert!(
            sessions
                .chunk(2, &json!({ "id": 7, "audio": pcm }))
                .is_err()
        );
        sessions
            .chunk(1, &json!({ "id": 7, "audio": pcm }))
            .unwrap();
        assert_eq!(sessions.active[&7].samples.lock().unwrap().len(), 2);
        sessions.remove_client(2);
        assert!(sessions.active.contains_key(&7));
        sessions.remove_client(1);
        assert!(!sessions.active.contains_key(&7));
    }
}
