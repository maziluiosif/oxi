use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use serde_json::{Value, json};

use crate::hydrate;
use crate::model::{ChapterLink, ChatMessage, MsgRole, Session, SessionConfig, WireCache};

use super::dedupe::dedupe_trailing_duplicate_messages;
use super::format::{chat_message_to_json_entries, session_file_stem_or_generated};
use super::paths::session_file_path;

#[cfg(test)]
pub fn load_session_messages(session_file: &str) -> Option<Vec<ChatMessage>> {
    let (loaded, _wire) = load_session_messages_with_wire(session_file)?;
    Some(loaded.messages)
}

/// Authoritative session data loaded from disk, plus an optional derived provider wire cache.
pub struct LoadedSessionMessages {
    pub delegated: crate::model::delegated::DelegatedChats,
    pub messages: Vec<ChatMessage>,
    pub config: Option<SessionConfig>,
    pub previous_chapter: Option<ChapterLink>,
}

type SessionMessagesWithWire = (LoadedSessionMessages, Option<WireCache>);

/// Load chat messages plus any persisted provider wire history.
pub fn load_session_messages_with_wire(session_file: &str) -> Option<SessionMessagesWithWire> {
    let file = File::open(session_file).ok()?;
    let reader = BufReader::new(file);
    let mut delegated = Default::default();
    let mut saw_header = false;
    let mut legacy_scope = String::new();
    let mut messages = Vec::new();
    let mut config: Option<SessionConfig> = None;
    let mut previous_chapter: Option<ChapterLink> = None;
    let mut wire: Option<WireCache> = None;

    for (line_idx, line) in reader.lines().enumerate() {
        let line = match line {
            Ok(line) => line,
            Err(e) => {
                log::warn!(
                    "partially recovered session {session_file}: line {} could not be read: {e}",
                    line_idx + 1
                );
                keep_damaged_copy(session_file);
                break;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value = match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => value,
            Err(e) if saw_header => {
                log::warn!(
                    "partially recovered session {session_file}: invalid JSON on line {}: {e}",
                    line_idx + 1
                );
                keep_damaged_copy(session_file);
                break;
            }
            Err(_) => return None,
        };
        if !saw_header {
            let header_type = value.get("type").and_then(Value::as_str);
            let header_id = value.get("id").and_then(Value::as_str);
            if header_type != Some("session") || header_id.is_none() {
                return None;
            }
            legacy_scope = header_id.unwrap_or_default().into();
            saw_header = true;
            continue;
        }
        match value.get("type").and_then(Value::as_str) {
            Some("delegated_chats") => {
                delegated = serde_json::from_value(value["data"].clone()).unwrap_or_default();
            }
            Some("message") => {
                if let Some(message) = value.get("message") {
                    messages.push(message.clone());
                }
            }
            Some("session_config") => {
                config = serde_json::from_value(value.clone()).ok();
            }
            Some("chapter_link") => {
                previous_chapter = value
                    .get("previous_chapter")
                    .and_then(|v| serde_json::from_value(v.clone()).ok());
            }
            Some("wire_history") => {
                // Legacy numeric fingerprints deliberately never match the stable v1 key.
                let fingerprint = value.get("fingerprint").and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(format!("legacy:{n}")),
                    _ => None,
                });
                if let (Some(fingerprint), Some(Value::Array(arr))) =
                    (fingerprint, value.get("messages"))
                {
                    wire = Some(WireCache {
                        fingerprint,
                        messages: arr.clone(),
                    });
                }
            }
            _ => {}
        }
    }

    if !saw_header {
        return None;
    }

    let chat = hydrate::messages_from_get_messages(&json!({
        "messages": messages, "legacy_scope":legacy_scope,
    }));
    let previous_chapter =
        previous_chapter.or_else(|| infer_legacy_previous_chapter(session_file, &chat));
    Some((
        LoadedSessionMessages {
            delegated,
            messages: chat,
            config,
            previous_chapter,
        },
        wire,
    ))
}

/// Resolve a `ChapterLink` from the legacy index-0 handoff message written before
/// `chapter_link` JSONL records existed, matching `<parent>/<short_id>.jsonl` in the same
/// session directory.
fn infer_legacy_previous_chapter(
    session_file: &str,
    messages: &[ChatMessage],
) -> Option<ChapterLink> {
    let first = messages.first()?;
    if first.role != MsgRole::User || !first.is_summary {
        return None;
    }
    let text = first.text.trim_start();
    let rest = text.strip_prefix("Continued from previous chapter \u{201c}")?;
    let (title, after_title) = rest.split_once("\u{201d}")?;
    let marker = "(chat id `";
    let id_start = after_title.find(marker)? + marker.len();
    let short_id = after_title[id_start..].split('`').next()?.trim();
    if short_id.is_empty()
        || short_id.contains('/')
        || short_id.contains('\\')
        || short_id.contains("..")
    {
        return None;
    }
    let parent = Path::new(session_file).parent()?;
    let candidate = parent.join(format!("{short_id}.jsonl"));
    if !candidate.is_file() {
        return None;
    }
    let rotated_at = fs::metadata(&candidate)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);
    Some(ChapterLink {
        id: candidate.to_string_lossy().to_string(),
        title: title.trim().to_string(),
        rotated_at,
    })
}

/// A chat that loaded only up to a damaged line is rewritten without the rest on its next
/// save. Keep the original once as `<chat>.jsonl.damaged` (never listed as a chat) so the
/// turns past the damage can still be recovered by hand.
fn keep_damaged_copy(session_file: &str) {
    let mut name = std::ffi::OsString::from(session_file);
    name.push(".damaged");
    let backup = std::path::PathBuf::from(name);
    if backup.exists() {
        return;
    }
    match fs::copy(session_file, &backup) {
        Ok(_) => log::warn!("kept the damaged chat as {}", backup.display()),
        Err(e) => log::warn!("could not keep a copy of damaged chat {session_file}: {e}"),
    }
}

/// Before this save replaces `path`: when another process (the headless server, a second
/// window) wrote the chat since this copy was read, and its version holds more messages than
/// the one about to be written, keep it as `<chat>.jsonl.bak-<time>` instead of silently losing
/// its turns. The app re-reads changed chats before each prompt, so this only catches the
/// narrow window where both sides saved.
fn keep_newer_copy(path: &Path, session: &Session) {
    let Some(known) = session.disk_mtime else {
        return;
    };
    let Ok(on_disk) = fs::metadata(path).and_then(|m| m.modified()) else {
        return;
    };
    if on_disk == known {
        return;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let disk_messages = text
        .lines()
        .filter(|line| line.ends_with(r#""type":"message"}"#))
        .count();
    let ours: usize = session
        .messages
        .iter()
        .map(|m| chat_message_to_json_entries(m).len())
        .sum();
    if disk_messages <= ours {
        return;
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".bak-{stamp}"));
    let backup = path.with_file_name(name);
    match fs::copy(path, &backup) {
        Ok(_) => log::warn!(
            "chat {} changed elsewhere with {disk_messages} messages (this copy has {ours}); \
             kept it as {}",
            path.display(),
            backup.display()
        ),
        Err(e) => log::warn!("could not keep the newer copy of {}: {e}", path.display()),
    }
}

pub fn save_session_messages(root_path: &str, session: &mut Session) -> Result<(), String> {
    dedupe_trailing_duplicate_messages(&mut session.messages);
    // Any save counts as activity; keeps the sidebar age label in sync with file mtime.
    session.modified = std::time::SystemTime::now();

    let session_path = session_file_path(root_path, session)?;
    // A full disk raises the app's banner instead of only reaching the log.
    let io = |e: std::io::Error| crate::fsutil::note_write_error(&session_path, e).to_string();
    let js = |e: serde_json::Error| io(std::io::Error::from(e));
    if let Some(parent) = session_path.parent() {
        fs::create_dir_all(parent).map_err(io)?;
    }

    // A name of its own per save: the app and the headless daemon can save the same chat at
    // once, and a shared temporary file would interleave both writes into the renamed result.
    let tmp_path = crate::fsutil::unique_temp_path(
        session_path.parent().unwrap_or_else(|| Path::new(".")),
        ".oxi-session",
        "tmp",
    );
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    // Transcripts carry tool output (file contents, environment, pasted secrets): owner-only,
    // like settings.json, even where home directories are world-readable.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Removes the temporary file on every early return below; disarmed once it is installed.
    // Declared before the file so it drops after it (Windows can't delete an open file).
    let mut leftover = crate::fsutil::RemoveOnDrop::new(&tmp_path);
    let mut file = std::io::BufWriter::new(options.open(&tmp_path).map_err(io)?);

    let session_id = session_file_stem_or_generated(&session_path);
    writeln!(
        file,
        "{}",
        serde_json::to_string(&json!({
            "type": "session",
            "id": session_id,
        }))
        .map_err(|e| e.to_string())?
    )
    .map_err(io)?;

    if let Some(config) = session.config.as_ref() {
        let mut entry = serde_json::to_value(config).map_err(|e| e.to_string())?;
        entry["type"] = json!("session_config");
        writeln!(file, "{entry}").map_err(io)?;
    }

    if !session.title.trim().is_empty() {
        writeln!(
            file,
            "{}",
            serde_json::to_string(&json!({
                "type": "session_info",
                "name": session.title,
            }))
            .map_err(|e| e.to_string())?
        )
        .map_err(io)?;
    }

    if let Some(link) = session.previous_chapter.as_ref() {
        writeln!(
            file,
            "{}",
            serde_json::to_string(&json!({
                "type": "chapter_link",
                "previous_chapter": link,
            }))
            .map_err(|e| e.to_string())?
        )
        .map_err(io)?;
    }

    // Fields in the order `json!` sorts them, so lines stay byte-identical to earlier saves.
    // Serializing borrows straight into the file avoids cloning every message, and the
    // multi-megabyte wire history, into a `Value` and then a `String` first.
    #[derive(serde::Serialize)]
    struct MessageLine<'a> {
        message: &'a Value,
        #[serde(rename = "type")]
        kind: &'static str,
    }
    #[derive(serde::Serialize)]
    struct WireLine<'a> {
        fingerprint: &'a str,
        messages: &'a [Value],
        #[serde(rename = "type")]
        kind: &'static str,
    }

    if !session.delegated.chats.is_empty() {
        serde_json::to_writer(
            &mut file,
            &json!({"type": "delegated_chats", "data": session.delegated}),
        )
        .map_err(js)?;
        file.write_all(b"\n").map_err(io)?;
    }
    for message in &session.messages {
        for message_json in chat_message_to_json_entries(message) {
            let line = MessageLine {
                message: &message_json,
                kind: "message",
            };
            serde_json::to_writer(&mut file, &line).map_err(js)?;
            file.write_all(b"\n").map_err(io)?;
        }
    }

    if let Some(wire) = session.wire_cache.as_ref()
        && !wire.messages.is_empty()
    {
        let line = WireLine {
            fingerprint: &wire.fingerprint,
            messages: &wire.messages,
            kind: "wire_history",
        };
        serde_json::to_writer(&mut file, &line).map_err(js)?;
        file.write_all(b"\n").map_err(io)?;
    }

    let file = file.into_inner().map_err(|e| io(e.into_error()))?;
    crate::fsutil::sync(&file).map_err(io)?;
    drop(file);
    keep_newer_copy(&session_path, session);
    crate::fsutil::install(&tmp_path, &session_path)?;
    leftover.disarm();
    crate::fsutil::note_write_ok();

    session.disk_mtime = fs::metadata(&session_path).and_then(|m| m.modified()).ok();
    session.session_file = Some(session_path.to_string_lossy().to_string());
    session.messages_loaded = true;
    session.delegated.unsaved_since = None;
    Ok(())
}

/// What the sidebar needs from a session file, gathered in a single pass.
#[derive(Debug, Default)]
pub struct SessionSummary {
    pub name: Option<String>,
    pub first_user_message: Option<String>,
    pub config: Option<SessionConfig>,
}

/// Scan a session file for its title, first user message and model config.
///
/// Session files can be megabytes of tool output and images, and every one of them is
/// scanned at startup to build the chat list. Only a handful of lines matter, so lines are
/// matched as raw bytes first and JSON-parsed only when they can hold a wanted field.
/// Returns `None` when the file lacks a valid session header. A damaged line later in the
/// file does not hide the session: opening it recovers every intact entry.
pub fn scan_session_summary(path: &Path) -> Option<SessionSummary> {
    let mut reader = BufReader::with_capacity(64 * 1024, File::open(path).ok()?);
    let mut line = Vec::new();
    let mut saw_header = false;
    let mut summary = SessionSummary::default();

    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).ok()? == 0 {
            break;
        }
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        if !saw_header {
            let value = serde_json::from_slice::<Value>(trimmed).ok()?;
            let header_type = value.get("type").and_then(Value::as_str);
            let header_id = value.get("id").and_then(Value::as_str);
            if header_type != Some("session") || header_id.is_none() {
                return None;
            }
            saw_header = true;
            continue;
        }

        let wants_name = summary.name.is_none() && contains(trimmed, b"session_info");
        let wants_config = summary.config.is_none() && contains(trimmed, b"session_config");
        let wants_message =
            summary.first_user_message.is_none() && contains(trimmed, b"\"message\"");
        if !(wants_name || wants_config || wants_message) {
            if summary.name.is_some()
                && summary.config.is_some()
                && summary.first_user_message.is_some()
            {
                break;
            }
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(trimmed) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str) {
            Some("session_info") if summary.name.is_none() => {
                summary.name = value
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(ToOwned::to_owned);
            }
            Some("session_config") if summary.config.is_none() => {
                summary.config = serde_json::from_value(value).ok();
            }
            Some("message") if summary.first_user_message.is_none() => {
                if let Some(message) = value.get("message") {
                    summary.first_user_message = extract_first_user_message(message);
                }
            }
            _ => {}
        }
    }

    saw_header.then_some(summary)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    memchr::memmem::find(haystack, needle).is_some()
}

fn extract_first_user_message(message: &Value) -> Option<String> {
    let role = message.get("role").and_then(Value::as_str)?;
    if role != "user" || message["summary"].as_bool() == Some(true) {
        return None;
    }

    let content = message.get("content")?;
    let text = content
        .as_str()
        .or_else(|| {
            content
                .as_array()?
                .iter()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .find(|text| !text.trim().is_empty())
        })?
        .trim();
    (!text.is_empty() && !crate::delegation::is_report_message(text)).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    /// Writes `bytes` to a fresh temp file and returns its path. Session files on disk
    /// can be corrupted by a crash mid-write, manual editing, or a bug in an older
    /// version, so `load_session_messages`/`scan_session_summary` need to
    /// degrade gracefully rather than panic on any of these shapes.
    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_else(|_| Duration::from_secs(0))
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("oxi-session-io-test-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let mut f = File::create(&path).unwrap();
        f.write_all(bytes).unwrap();
        path
    }

    #[test]
    fn load_session_messages_empty_file_returns_none() {
        let path = temp_file("empty.jsonl", b"");
        assert!(load_session_messages(path.to_str().unwrap()).is_none());
    }

    #[test]
    fn load_session_messages_missing_file_returns_none() {
        assert!(load_session_messages("/nonexistent/path/session.jsonl").is_none());
    }

    #[test]
    fn a_damaged_chat_keeps_its_original_once() {
        let path = temp_file(
            "damaged.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\n\
              {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n\
              {not json\n\
              {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"later\"}}\n",
        );
        let file = path.to_str().unwrap();
        assert!(load_session_messages(file).is_some());
        let backup = format!("{file}.damaged");
        let original = fs::read(&path).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), original);
        // A second load leaves the first copy alone.
        fs::write(&backup, b"first copy").unwrap();
        assert!(load_session_messages(file).is_some());
        assert_eq!(fs::read(&backup).unwrap(), b"first copy");
    }

    #[test]
    fn load_session_messages_missing_header_returns_none() {
        let path = temp_file(
            "no-header.jsonl",
            b"{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
        );
        assert!(load_session_messages(path.to_str().unwrap()).is_none());
    }

    #[test]
    fn load_wire_cache_supports_stable_and_legacy_fingerprints() {
        let stable = temp_file(
            "wire-stable.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\n\
              {\"type\":\"wire_history\",\"fingerprint\":\"v1:sha256:abcd\",\"messages\":[{\"role\":\"system\",\"content\":\"s\"}]}\n",
        );
        let (_, wire) = load_session_messages_with_wire(stable.to_str().unwrap()).unwrap();
        let wire = wire.unwrap();
        assert_eq!(wire.fingerprint, "v1:sha256:abcd");
        assert_eq!(wire.messages.len(), 1);

        let legacy = temp_file(
            "wire-legacy.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\n\
              {\"type\":\"wire_history\",\"fingerprint\":42,\"messages\":[]}\n",
        );
        let (_, wire) = load_session_messages_with_wire(legacy.to_str().unwrap()).unwrap();
        assert_eq!(wire.unwrap().fingerprint, "legacy:42");
    }

    #[test]
    fn load_session_messages_wrong_header_type_returns_none() {
        let path = temp_file(
            "wrong-header.jsonl",
            b"{\"type\":\"not_session\",\"id\":\"abc\"}\n",
        );
        assert!(load_session_messages(path.to_str().unwrap()).is_none());
    }

    #[test]
    fn load_session_messages_header_missing_id_returns_none() {
        let path = temp_file("no-id.jsonl", b"{\"type\":\"session\"}\n");
        assert!(load_session_messages(path.to_str().unwrap()).is_none());
    }

    #[test]
    fn load_session_messages_invalid_json_after_header_recovers_prefix() {
        let path = temp_file(
            "bad-json.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\nnot json at all\n",
        );
        assert_eq!(
            load_session_messages(path.to_str().unwrap()).unwrap().len(),
            0
        );
    }

    #[test]
    fn load_session_messages_truncated_last_line_recovers_valid_prefix() {
        // Simulates a crash mid-`writeln!`: JSONL lets us retain every complete entry before it.
        let path = temp_file(
            "truncated.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\n\
              {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"kept\"}}\n\
              {\"type\":\"message\",\"message\":{\"rol",
        );
        let messages = load_session_messages(path.to_str().unwrap()).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "kept");
    }

    #[test]
    fn load_session_messages_non_utf8_line_is_silently_dropped_not_panicking() {
        // `BufReader::lines()` yields an `Err` for a non-UTF-8 line; the read loop uses
        // `.map_while(Result::ok)`, which stops iterating at that first `Err` rather than
        // propagating it. So a non-UTF-8 line doesn't fail the load the way a UTF-8-but-
        // invalid-JSON line does (see the truncated-line test above) — everything read
        // before the bad line is kept, and nothing after it is. Documented here as the
        // actual (silent-truncation) behavior, not a panic.
        let path = temp_file(
            "non-utf8.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\n\
              {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"kept\"}}\n\
              \xff\xfe\x00garbage\n\
              {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"dropped\"}}\n",
        );
        let messages = load_session_messages(path.to_str().unwrap()).expect("header was valid");
        assert_eq!(messages.len(), 1);
    }

    #[test]
    fn load_session_messages_valid_file_returns_messages() {
        let path = temp_file(
            "valid.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\n\
              {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
        );
        assert!(load_session_messages(path.to_str().unwrap()).is_some());
    }

    #[test]
    fn scan_session_summary_empty_file_returns_none() {
        let path = temp_file("empty2.jsonl", b"");
        assert!(scan_session_summary(&path).is_none());
    }

    #[test]
    fn scan_session_summary_missing_header_returns_none() {
        let path = temp_file(
            "no-header2.jsonl",
            b"{\"type\":\"session_info\",\"name\":\"Chat\"}\n",
        );
        assert!(scan_session_summary(&path).is_none());
    }

    #[test]
    fn scan_session_summary_keeps_session_with_damaged_line() {
        // A crash mid-write leaves a broken line; opening the chat recovers the intact
        // entries (see `load_session_messages_truncated_last_line_recovers_valid_prefix`),
        // so the chat must stay listed.
        let path = temp_file(
            "bad-json2.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\n\
              {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"kept\"}}\n\
              {\"type\":\"message\",\"message\":{\"rol",
        );
        let summary = scan_session_summary(&path).unwrap();
        assert_eq!(summary.first_user_message.as_deref(), Some("kept"));
    }

    #[test]
    fn scan_session_summary_header_only_returns_empty_fields() {
        let path = temp_file(
            "header-only.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\n",
        );
        let summary = scan_session_summary(&path).unwrap();
        assert_eq!(summary.name, None);
        assert_eq!(summary.first_user_message, None);
        assert!(summary.config.is_none());
    }

    #[test]
    fn scan_session_summary_extracts_name_first_user_message_and_config() {
        let path = temp_file(
            "full.jsonl",
            b"{\"type\":\"session\",\"id\":\"abc\"}\n\
              {\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":\"ignored\"}}\n\
              {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hello there\"}}\n\
              {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"later\"}}\n\
              {\"type\":\"session_info\",\"name\":\"My Chat\"}\n\
              {\"type\":\"session_info\",\"name\":\"Second\"}\n",
        );
        let summary = scan_session_summary(&path).unwrap();
        assert_eq!(summary.name.as_deref(), Some("My Chat"));
        assert_eq!(summary.first_user_message.as_deref(), Some("hello there"));
    }

    #[test]
    fn scan_session_summary_reads_session_config() {
        let mut entry = serde_json::to_value(SessionConfig {
            provider: crate::settings::LlmProviderKind::OpenRouter,
            model_id: "m".into(),
            effort: String::new(),
            context_window: Some(1234),
            lead: None,
            worker_access: Default::default(),
        })
        .unwrap();
        entry["type"] = json!("session_config");
        let path = temp_file(
            "config.jsonl",
            format!("{{\"type\":\"session\",\"id\":\"abc\"}}\n{entry}\n").as_bytes(),
        );
        let config = scan_session_summary(&path).unwrap().config.unwrap();
        assert_eq!(config.model_id, "m");
        assert_eq!(config.context_window, Some(1234));
    }

    #[test]
    fn chapter_link_round_trips_through_jsonl() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_else(|_| Duration::from_secs(0))
            .as_nanos();
        let root = std::env::temp_dir().join(format!("oxi-chapter-link-rt-{nanos}"));
        fs::create_dir_all(root.join(".pi")).unwrap();
        fs::write(
            root.join(".pi/settings.json"),
            r#"{"sessionDir": "sessions"}"#,
        )
        .unwrap();
        let link = ChapterLink {
            id: "/chats/prev.jsonl".into(),
            title: "Earlier chapter".into(),
            rotated_at: 1_766_300_000,
        };
        let mut session = Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: "New chapter".into(),
            messages: vec![ChatMessage::user("hi", &[])],
            config: None,
            session_file: None,
            messages_loaded: true,
            input_text: String::new(),
            pending_images: Vec::new(),
            pending_texts: Vec::new(),
            modified: SystemTime::now(),
            chars_per_token: None,
            agent_context: None,
            wire_cache: None,
            disk_mtime: None,
            previous_chapter: Some(link.clone()),
        };
        save_session_messages(root.to_str().unwrap(), &mut session).unwrap();
        let file = session.session_file.as_deref().unwrap();
        let (loaded, _) = load_session_messages_with_wire(file).unwrap();
        assert_eq!(loaded.previous_chapter, Some(link));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_handoff_message_infers_previous_chapter_in_same_dir() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_else(|_| Duration::from_secs(0))
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("oxi-chapter-link-legacy-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let prev_path = dir.join("old-123.jsonl");
        fs::write(
            &prev_path,
            "{\"type\":\"session\",\"id\":\"old-123\"}\n\
             {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"first\"}}\n",
        )
        .unwrap();
        let handoff = crate::assistant::context::chapter_handoff_message(
            "Old title",
            "old-123",
            "Summary body",
        );
        let cur_path = dir.join("new-456.jsonl");
        let cur_content = format!(
            "{}\n{}\n",
            json!({"type": "session", "id": "new-456"}),
            json!({"type": "message", "message": {"role": "user", "summary": true, "content": handoff}})
        );
        fs::write(&cur_path, cur_content).unwrap();

        let (loaded, _) = load_session_messages_with_wire(cur_path.to_str().unwrap()).unwrap();
        let inferred = loaded.previous_chapter.expect("legacy link inferred");
        assert_eq!(inferred.id, prev_path.to_string_lossy());
        assert_eq!(inferred.title, "Old title");

        // Missing or traversal ids are ignored safely.
        let bad_handoff =
            crate::assistant::context::chapter_handoff_message("Evil", "../secret", "Summary body");
        let bad_path = dir.join("bad-789.jsonl");
        let bad_content = format!(
            "{}\n{}\n",
            json!({"type": "session", "id": "bad-789"}),
            json!({"type": "message", "message": {"role": "user", "summary": true, "content": bad_handoff}})
        );
        fs::write(&bad_path, bad_content).unwrap();
        let (bad_loaded, _) = load_session_messages_with_wire(bad_path.to_str().unwrap()).unwrap();
        assert!(bad_loaded.previous_chapter.is_none());

        let _ = fs::remove_dir_all(dir);
    }
}
