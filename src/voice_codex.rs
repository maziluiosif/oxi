//! OpenAI Codex / ChatGPT dictation: uploads captured microphone audio as WAV to the
//! transcription endpoint ChatGPT and Codex Desktop use, authenticated with oxi's ChatGPT
//! (Codex) OAuth ([`crate::oauth::ensure_codex_access_token`]) or Codex CLI's `~/.codex/auth.json`
//! ([`crate::router::quota::codex_cli_token`]).
//!
//! The endpoint is not a public API, so it can change without notice; local Whisper stays the
//! default and the fallback. Unlike Claude's WebSocket stream ([`crate::voice_stream`]), this
//! endpoint transcribes the whole recording once stopped:
//! - `POST https://chatgpt.com/backend-api/transcribe`
//! - `Authorization: Bearer <access token>` (+ `chatgpt-account-id` when available)
//! - `multipart/form-data` with a single `file` part (`audio.wav`, `audio/wav`). No `language`
//!   or `model` field is sent because the endpoint auto-detects language and can reject extra
//!   fields with HTTP 400.
//! - Response JSON: `{"text": "..."}`.

use std::time::Duration;

use rand::TryRng;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};

const ENDPOINT: &str = "https://chatgpt.com/backend-api/transcribe";
const TARGET_SAMPLE_RATE: u32 = 16_000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_WAV_BYTES: usize = 25 * 1024 * 1024;
pub(crate) const NOT_SIGNED_IN_MSG: &str = "Not signed in with ChatGPT (Codex). Sign in under Settings → Providers → GPT Codex or run `codex login` first.";

/// True when either oxi's ChatGPT (Codex) OAuth store or Codex CLI's `~/.codex/auth.json`
/// holds a sign-in token. Does not hit the network or refresh tokens.
pub fn has_credentials() -> bool {
    crate::oauth::load_oauth_store().openai_codex.is_some()
        || crate::router::quota::codex_cli_token().is_ok()
}

/// Transcribe 16 kHz mono `f32` PCM samples using the ChatGPT/Codex subscription endpoint.
/// Intended to be called from a plain background thread (blocks on [`crate::runtime::block_on`]).
pub fn transcribe(samples_16k_mono: &[f32]) -> Result<String, String> {
    if samples_16k_mono.is_empty() {
        return Ok(String::new());
    }
    let wav = encode_wav_16k_mono(samples_16k_mono);
    if wav.len() > MAX_WAV_BYTES {
        return Err("Recording is too long for Codex transcription (over 25 MB).".to_string());
    }
    crate::runtime::block_on(transcribe_wav(wav))?
}

async fn resolve_credentials(client: &reqwest::Client) -> Result<(String, String), String> {
    let mut store = crate::oauth::load_oauth_store();
    let oxi_err = if store.openai_codex.is_some() {
        match crate::oauth::ensure_codex_access_token(client, &mut store).await {
            Ok(creds) => return Ok(creds),
            Err(e) => Some(e),
        }
    } else {
        None
    };
    if let Ok(creds) = crate::router::quota::codex_cli_token() {
        return Ok(creds);
    }
    if let Some(e) = oxi_err {
        return Err(format!("{e}. You can also sign in with `codex login`."));
    }
    Err(NOT_SIGNED_IN_MSG.to_string())
}

async fn transcribe_wav(wav: Vec<u8>) -> Result<String, String> {
    let client = crate::runtime::http_client();
    let (token, account_id) = resolve_credentials(&client).await?;
    let boundary = random_boundary();
    let body = build_multipart(&wav, &boundary);

    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).map_err(|e| e.to_string())?,
    );
    headers.insert(
        reqwest::header::HeaderName::from_static("originator"),
        HeaderValue::from_static("oxi"),
    );
    headers.insert(
        USER_AGENT,
        HeaderValue::from_str(&format!("oxi/{}", env!("CARGO_PKG_VERSION")))
            .map_err(|e| e.to_string())?,
    );
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_str(&format!("multipart/form-data; boundary={boundary}"))
            .map_err(|e| e.to_string())?,
    );
    if !account_id.is_empty() {
        headers.insert(
            reqwest::header::HeaderName::from_static("chatgpt-account-id"),
            HeaderValue::from_str(&account_id).map_err(|e| e.to_string())?,
        );
    }

    let res = client
        .post(ENDPOINT)
        .timeout(REQUEST_TIMEOUT)
        .headers(headers)
        .body(body)
        .send()
        .await
        .map_err(|e| format!("Could not reach ChatGPT's voice service: {e}"))?;
    let status = res.status();
    let text = res
        .text()
        .await
        .map_err(|e| format!("Could not read ChatGPT's voice response: {e}"))?;
    if !status.is_success() {
        return Err(http_error(status.as_u16(), &text));
    }
    parse_transcript(&text)
}

fn http_error(code: u16, body: &str) -> String {
    match code {
        401 | 403 => "ChatGPT rejected the Codex sign-in. Sign in again in Settings → Providers → GPT Codex or run `codex login` to refresh it.".to_string(),
        429 => "ChatGPT's voice service is busy or over its limit. Try again shortly.".to_string(),
        _ => {
            let detail = snippet(body.trim());
            if detail.is_empty() {
                format!("ChatGPT's voice service failed (HTTP {code})")
            } else {
                format!("ChatGPT's voice service failed (HTTP {code}): {detail}")
            }
        }
    }
}

fn parse_transcript(body: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| format!("Unexpected response from ChatGPT's voice service: {e}"))?;
    let text = v["text"].as_str().ok_or_else(|| {
        format!(
            "ChatGPT's voice service returned no transcript: {}",
            snippet(body.trim())
        )
    })?;
    Ok(text.trim().to_string())
}

fn random_boundary() -> String {
    let mut b = [0u8; 16];
    let _ = rand::rng().try_fill_bytes(&mut b);
    let mut out = String::with_capacity(4 + b.len() * 2);
    out.push_str("oxi-");
    for byte in b {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn build_multipart(wav: &[u8], boundary: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(wav.len() + 256);
    out.extend_from_slice(b"--");
    out.extend_from_slice(boundary.as_bytes());
    out.extend_from_slice(
        b"\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n",
    );
    out.extend_from_slice(wav);
    out.extend_from_slice(b"\r\n--");
    out.extend_from_slice(boundary.as_bytes());
    out.extend_from_slice(b"--\r\n");
    out
}

/// Wrap 16 kHz mono `f32` PCM samples into a standard 44-byte RIFF/WAVE 16-bit PCM buffer.
fn encode_wav_16k_mono(samples: &[f32]) -> Vec<u8> {
    let data_len = samples.len().saturating_mul(2);
    let data_len_u32 = u32::try_from(data_len).unwrap_or(u32::MAX);
    let riff_len = 36u32.saturating_add(data_len_u32);
    let byte_rate = TARGET_SAMPLE_RATE * 2;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&TARGET_SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len_u32.to_le_bytes());
    for &sample in samples {
        let s = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn snippet(s: &str) -> String {
    let mut out: String = s.chars().take(240).collect();
    if s.chars().count() > 240 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live check against the real endpoint using oxi's Codex OAuth or `~/.codex/auth.json`:
    /// `OXI_VOICE_WAV=/path/16k-mono-s16.wav cargo test --lib live_codex_transcribe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_codex_transcribe() {
        let path = std::env::var("OXI_VOICE_WAV").expect("OXI_VOICE_WAV");
        let wav = std::fs::read(path).unwrap();
        let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let pcm: Vec<f32> = wav[data..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b) as f32 / i16::MAX as f32)
            .collect();
        let text = transcribe(&pcm);
        println!("final: {text:?}");
        assert!(!text.unwrap().is_empty());
    }

    #[test]
    fn encodes_valid_16k_mono_pcm_wav() {
        let wav = encode_wav_16k_mono(&[0.0, 0.5, -0.5, 1.5, -1.5]);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 10);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 10);
        assert_eq!(i16::from_le_bytes(wav[44..46].try_into().unwrap()), 0);
        assert_eq!(
            i16::from_le_bytes(wav[50..52].try_into().unwrap()),
            i16::MAX
        );
        assert_eq!(
            i16::from_le_bytes(wav[52..54].try_into().unwrap()),
            -i16::MAX
        );
    }

    #[test]
    fn builds_multipart_file_part() {
        let body = build_multipart(b"RIFFtest", "oxi-abc");
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with("--oxi-abc\r\n"));
        assert!(text.contains("name=\"file\"; filename=\"audio.wav\""));
        assert!(text.contains("Content-Type: audio/wav\r\n\r\nRIFFtest\r\n--oxi-abc--\r\n"));
    }

    #[test]
    fn parses_transcript_and_errors() {
        assert_eq!(
            parse_transcript(r#"{"text":" Salut lume "}"#).unwrap(),
            "Salut lume"
        );
        assert!(parse_transcript(r#"{"other":"x"}"#).is_err());
        assert!(parse_transcript("not json").is_err());
        assert!(http_error(401, "").contains("codex login"));
        assert!(http_error(429, "").contains("busy"));
        assert!(http_error(400, "bad audio").contains("HTTP 400): bad audio"));
    }
}
