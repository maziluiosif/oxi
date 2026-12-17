use super::*;
use crate::agent::acp::import::import_title;

// ── External session listing & import from `~/.claude/projects/<slug>/*.jsonl` ──

pub(in crate::agent::acp) async fn list_sessions(
    req: &AcpImport,
) -> Result<Vec<ExternalSession>, String> {
    let cwd = req.cwd.clone();
    tokio::task::spawn_blocking(move || list_sessions_in_dir(&cwd))
        .await
        .map_err(|e| format!("Could not list Claude sessions: {e}"))?
}

pub(super) fn list_sessions_in_dir(cwd: &Path) -> Result<Vec<ExternalSession>, String> {
    let Some(dir) = workflows::claude_project_dir(cwd) else {
        return Ok(Vec::new());
    };
    list_sessions_from_project_dir(&dir, &sessions::known_ids())
}

pub(in crate::agent::acp) fn list_sessions_from_project_dir(
    dir: &Path,
    known: &std::collections::HashSet<String>,
) -> Result<Vec<ExternalSession>, String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    let mut rows: Vec<(std::time::SystemTime, ExternalSession)> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.starts_with("agent-") || known.contains(stem) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len() == 0 {
            continue;
        }
        let modified = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let Some(title) = extract_jsonl_title(&path) else {
            continue;
        };
        let updated_at = chrono::DateTime::<chrono::Utc>::from(modified).to_rfc3339();
        rows.push((
            modified,
            ExternalSession {
                session_id: stem.to_owned(),
                title,
                updated_at: Some(updated_at),
            },
        ));
    }
    rows.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    Ok(rows.into_iter().take(100).map(|(_, s)| s).collect())
}

pub(super) fn extract_jsonl_title(path: &Path) -> Option<String> {
    use std::io::{BufRead, Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let file_len = file.metadata().ok().map(|m| m.len()).unwrap_or(0);
    let mut first_user: Option<String> = None;
    let mut custom_title: Option<String> = None;
    let mut reached_eof = true;
    {
        let reader = std::io::BufReader::new(&file);
        for (idx, line) in reader.lines().enumerate() {
            if idx >= 200 {
                reached_eof = false;
                break;
            }
            let Ok(line) = line else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if v["type"].as_str() == Some("custom-title")
                && let Some(t) = v["customTitle"].as_str().and_then(import_title)
            {
                custom_title = Some(t.to_owned());
            }
            if first_user.is_none()
                && v["type"].as_str() == Some("user")
                && v["isMeta"].as_bool() != Some(true)
                && v["isSidechain"].as_bool() != Some(true)
            {
                let text = claude_message_text(&v["message"]["content"]);
                let clean = without_oxi_preamble(&text).trim().to_owned();
                if !clean.is_empty() {
                    first_user = Some(crate::model::make_session_title(&clean));
                }
            }
        }
    }
    // Long sessions can append a `custom-title` well past line 200; inspect the tail in O(1)
    // without linearly reading the entire transcript.
    if !reached_eof && file_len > 0 {
        const TAIL_BYTES: u64 = 64 * 1024;
        let offset = file_len.saturating_sub(TAIL_BYTES);
        if file.seek(SeekFrom::Start(offset)).is_ok() {
            let mut tail = Vec::new();
            if file.read_to_end(&mut tail).is_ok() {
                let text = String::from_utf8_lossy(&tail);
                // If we jumped mid-line, skip the partial first fragment.
                let lines = if offset > 0 {
                    text.split_once('\n').map_or("", |(_, rest)| rest).lines()
                } else {
                    text.lines()
                };
                for line in lines {
                    if !line.contains("custom-title") {
                        continue;
                    }
                    if let Ok(v) = serde_json::from_str::<Value>(line)
                        && v["type"].as_str() == Some("custom-title")
                        && let Some(t) = v["customTitle"].as_str().and_then(import_title)
                    {
                        custom_title = Some(t.to_owned());
                    }
                }
            }
        }
    }
    custom_title.or(first_user)
}

pub(in crate::agent::acp) async fn load_session(
    req: &AcpImport,
    session_id: &str,
) -> Result<Vec<ChatMessage>, String> {
    let cwd = req.cwd.clone();
    let sid = session_id.to_owned();
    tokio::task::spawn_blocking(move || {
        let dir = workflows::claude_project_dir(&cwd)
            .ok_or_else(|| "Could not locate Claude Code sessions directory.".to_string())?;
        let path = dir.join(format!("{sid}.jsonl"));
        load_session_from_jsonl(&path)
    })
    .await
    .map_err(|e| format!("Could not load Claude session: {e}"))?
}

/// Parse a Claude Code `.jsonl` session transcript into oxi `ChatMessage`s.
pub(in crate::agent::acp) fn load_session_from_jsonl(
    path: &Path,
) -> Result<Vec<ChatMessage>, String> {
    use std::io::BufRead;
    let file = std::fs::File::open(path)
        .map_err(|e| format!("Could not open Claude session transcript: {e}"))?;
    let reader = std::io::BufReader::new(file);
    let mut messages: Vec<ChatMessage> = Vec::new();
    let mut tool_names: HashMap<String, String> = HashMap::new();
    let mut hidden_tools: std::collections::HashSet<String> = std::collections::HashSet::new();

    // Split on raw bytes so one malformed line (invalid UTF-8, or a half-written last line of a
    // live session) is skipped like any other unparsable line; only real read errors abort.
    for line in reader.split(b'\n') {
        let line = line.map_err(|e| format!("Could not read Claude session transcript: {e}"))?;
        let Ok(v) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if v["isMeta"].as_bool() == Some(true) || v["isSidechain"].as_bool() == Some(true) {
            continue;
        }
        match v["type"].as_str() {
            Some("user") => {
                let content = &v["message"]["content"];
                // Tool results attach to the preceding assistant message.
                let mut had_tool_result = false;
                if let Some(arr) = content.as_array() {
                    for block in arr {
                        if block["type"].as_str() == Some("tool_result")
                            && let Some(id) = block["tool_use_id"].as_str()
                        {
                            had_tool_result = true;
                            // Results of hidden tools (ToolSearch) stay hidden, like live.
                            if hidden_tools.contains(id) {
                                continue;
                            }
                            if let Some(last) = messages
                                .last_mut()
                                .filter(|m| m.role == crate::model::MsgRole::Assistant)
                            {
                                let raw_name =
                                    tool_names.get(id).map(String::as_str).unwrap_or("tool");
                                let (name, kind, _) = map_claude_tool_name(raw_name);
                                let status = if block["is_error"].as_bool() == Some(true) {
                                    ToolStatus::Failed
                                } else {
                                    ToolStatus::Completed
                                };
                                merge_tool_update(
                                    &mut last.blocks,
                                    ToolUpdate {
                                        tool_call_id: id.to_owned(),
                                        name,
                                        args: None,
                                        output: extract_tool_result_text(&block["content"]),
                                        diff: None,
                                        output_truncated: false,
                                        metadata: ToolMetadata {
                                            kind: kind.to_owned(),
                                            name: Some(raw_name.to_owned()),
                                            status,
                                            ..ToolMetadata::default()
                                        },
                                    },
                                );
                            }
                        }
                    }
                }
                let text = claude_message_text(content);
                let clean = without_oxi_preamble(&text).trim().to_owned();
                if !clean.is_empty() && !had_tool_result {
                    if let Some(last) = messages.last_mut()
                        && last.role == crate::model::MsgRole::Assistant
                    {
                        last.finish_streaming();
                    }
                    messages.push(ChatMessage::user(&clean, &[]));
                }
            }
            Some("assistant") => {
                let content = &v["message"]["content"];
                let Some(arr) = content.as_array() else {
                    continue;
                };
                if messages
                    .last()
                    .is_none_or(|m| m.role != crate::model::MsgRole::Assistant)
                {
                    messages.push(ChatMessage::streaming_assistant(None));
                }
                let Some(msg) = messages.last_mut() else {
                    continue;
                };
                for block in arr {
                    match block["type"].as_str() {
                        Some("text") => {
                            if let Some(t) = block["text"].as_str()
                                && !t.is_empty()
                            {
                                msg.append_answer(t);
                            }
                        }
                        Some("thinking") => {
                            if let Some(t) = block["thinking"].as_str()
                                && !t.is_empty()
                            {
                                msg.append_thinking(t);
                            }
                        }
                        Some("tool_use") => {
                            if let (Some(id), Some(raw_name)) =
                                (block["id"].as_str(), block["name"].as_str())
                            {
                                if raw_name == "ToolSearch" {
                                    hidden_tools.insert(id.to_owned());
                                    continue;
                                }
                                tool_names.insert(id.to_owned(), raw_name.to_owned());
                                let (name, kind, _) = map_claude_tool_name(raw_name);
                                let input = block.get("input").cloned();
                                let (title, diff, locations) =
                                    summarize_claude_tool_input(raw_name, input.as_ref());
                                apply_tool_update(
                                    &mut msg.blocks,
                                    ToolUpdate {
                                        tool_call_id: id.to_owned(),
                                        name,
                                        args: input,
                                        output: String::new(),
                                        diff,
                                        output_truncated: false,
                                        metadata: ToolMetadata {
                                            title,
                                            kind: kind.to_owned(),
                                            name: Some(raw_name.to_owned()),
                                            locations,
                                            status: ToolStatus::Completed,
                                        },
                                    },
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    for msg in &mut messages {
        if msg.role == crate::model::MsgRole::Assistant {
            msg.finish_streaming();
        }
    }
    if messages.is_empty() {
        return Err("The Claude Code session has no messages to import.".into());
    }
    Ok(messages)
}

pub(super) fn claude_message_text(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| (b["type"].as_str() == Some("text")).then(|| b["text"].as_str())?)
        .collect::<Vec<_>>()
        .join("\n")
}
