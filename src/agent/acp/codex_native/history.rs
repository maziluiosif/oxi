use super::*;
use crate::agent::acp::import::import_title;

// ── External session listing & import (`thread/list` + `thread/read`) ────────

pub(super) const MAX_IMPORT_PAGES: usize = 5;
const MAX_TURN_PAGES: usize = 20;

async fn load_turns_paginated(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    next_id: &Arc<AtomicI64>,
    pending: &Pending,
    session_id: &str,
) -> Result<Option<Vec<Value>>, String> {
    let mut turns = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_TURN_PAGES {
        let mut params = json!({
            "threadId": session_id,
            "sortDirection": "asc",
            "itemsView": "full",
            "limit": 50,
        });
        if let Some(c) = &cursor {
            params["cursor"] = json!(c);
        }
        let page = tokio::time::timeout(
            Duration::from_secs(30),
            codex_request(stdin, next_id, pending, "thread/turns/list", params),
        )
        .await
        .map_err(|_| "Codex took too long to list session turns.".to_string())??;
        let Some(arr) = page["data"].as_array() else {
            return Ok(None);
        };
        turns.extend(arr.iter().cloned());
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(Some(turns))
}

pub(in crate::agent::acp) async fn list_sessions(
    req: &AcpImport,
) -> Result<Vec<ExternalSession>, String> {
    let (mut child, stdin, stdout, stderr) =
        spawn_codex_process(&req.command_line, &req.cwd, &req.env, &[], None, None, None).await?;
    let stdin = Arc::new(AsyncMutex::new(stdin));
    let pending: Pending = Arc::new(AsyncMutex::new(HashMap::new()));
    let turn_ctx: Arc<AsyncMutex<Option<CodexTurnCtx>>> = Arc::new(AsyncMutex::new(None));
    let next_id = Arc::new(AtomicI64::new(1));
    let alive = Arc::new(AtomicBool::new(true));
    let activity = Arc::new(reaper::Activity::new());
    let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));
    let _stderr = tokio::spawn(drain_stderr(stderr, stderr_tail));
    let _reader = tokio::spawn(read_loop(
        stdout,
        pending.clone(),
        turn_ctx,
        alive,
        activity,
        String::new(),
    ));

    let res = async {
        codex_request(
            &stdin,
            &next_id,
            &pending,
            "initialize",
            json!({
                "clientInfo": { "name": "oxi", "title": "oxi", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "experimentalApi": true, "requestAttestation": false }
            }),
        )
        .await?;
        write_line(
            &stdin,
            &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        )
        .await?;

        let known = sessions::known_ids();
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_IMPORT_PAGES {
            let mut params = json!({
                "cwd": req.cwd.to_string_lossy(),
                "limit": 50,
            });
            if let Some(c) = &cursor {
                params["cursor"] = json!(c);
            }
            let page = tokio::time::timeout(
                Duration::from_secs(30),
                codex_request(&stdin, &next_id, &pending, "thread/list", params),
            )
            .await
            .map_err(|_| "Codex took too long to list sessions.".to_string())??;
            for t in page["data"].as_array().into_iter().flatten() {
                let Some(id) = t["id"].as_str() else { continue };
                if known.contains(id) {
                    continue;
                }
                let title = t["name"]
                    .as_str()
                    .and_then(import_title)
                    .or_else(|| t["preview"].as_str().and_then(import_title))
                    .unwrap_or("Untitled session")
                    .to_owned();
                let updated_at = t["updatedAt"]
                    .as_i64()
                    .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
                    .map(|dt| dt.to_rfc3339());
                out.push(ExternalSession {
                    session_id: id.to_owned(),
                    title,
                    updated_at,
                });
            }
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }
    .await;
    let _ = child.kill().await;
    res
}

pub(in crate::agent::acp) async fn load_session(
    req: &AcpImport,
    session_id: &str,
) -> Result<Vec<ChatMessage>, String> {
    let (mut child, stdin, stdout, stderr) =
        spawn_codex_process(&req.command_line, &req.cwd, &req.env, &[], None, None, None).await?;
    let stdin = Arc::new(AsyncMutex::new(stdin));
    let pending: Pending = Arc::new(AsyncMutex::new(HashMap::new()));
    let turn_ctx: Arc<AsyncMutex<Option<CodexTurnCtx>>> = Arc::new(AsyncMutex::new(None));
    let next_id = Arc::new(AtomicI64::new(1));
    let alive = Arc::new(AtomicBool::new(true));
    let activity = Arc::new(reaper::Activity::new());
    let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));
    let _stderr = tokio::spawn(drain_stderr(stderr, stderr_tail));
    let _reader = tokio::spawn(read_loop(
        stdout,
        pending.clone(),
        turn_ctx,
        alive,
        activity,
        String::new(),
    ));

    let res = async {
        codex_request(
            &stdin,
            &next_id,
            &pending,
            "initialize",
            json!({
                "clientInfo": { "name": "oxi", "title": "oxi", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "experimentalApi": true, "requestAttestation": false }
            }),
        )
        .await?;
        write_line(
            &stdin,
            &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        )
        .await?;
        // Prefer paginated `thread/turns/list` (Codex 0.178+); fall back to `thread/read`
        // (`includeTurns: true`) for older Codex CLIs that don't expose `thread/turns/list`.
        let turns = match load_turns_paginated(&stdin, &next_id, &pending, session_id).await {
            Ok(Some(turns)) => turns,
            Ok(None) | Err(_) => {
                let data = tokio::time::timeout(
                    Duration::from_secs(60),
                    codex_request(
                        &stdin,
                        &next_id,
                        &pending,
                        "thread/read",
                        json!({ "threadId": session_id, "includeTurns": true }),
                    ),
                )
                .await
                .map_err(|_| "Codex took too long to read the session.".to_string())??;
                data["thread"]["turns"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            }
        };
        let messages = thread_to_messages(&json!({ "turns": turns }));
        if messages.is_empty() {
            return Err("The Codex thread has no messages to import.".into());
        }
        Ok(messages)
    }
    .await;
    let _ = child.kill().await;
    res
}

/// Convert a Codex `Thread` (with `turns`) into oxi `ChatMessage`s.
pub(in crate::agent::acp) fn thread_to_messages(thread: &Value) -> Vec<ChatMessage> {
    let mut messages = Vec::new();
    for turn in thread["turns"].as_array().into_iter().flatten() {
        let mut assistant: Option<ChatMessage> = None;
        for item in turn["items"].as_array().into_iter().flatten() {
            match item["type"].as_str() {
                Some("userMessage") => {
                    if let Some(mut a) = assistant.take() {
                        a.finish_streaming();
                        messages.push(a);
                    }
                    let text: String = item["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|c| match c["type"].as_str() {
                            Some("text") => c["text"].as_str().map(str::to_owned),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let clean = without_oxi_preamble(&text).trim().to_owned();
                    if !clean.is_empty() {
                        messages.push(ChatMessage::user(&clean, &[]));
                    }
                }
                Some("agentMessage" | "plan") => {
                    if let Some(text) = item["text"].as_str()
                        && !text.is_empty()
                    {
                        let msg =
                            assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                        msg.append_answer(text);
                    }
                }
                Some("reasoning") => {
                    let text = reasoning_item_text(item);
                    if !text.is_empty() {
                        let msg =
                            assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                        msg.append_thinking(&text);
                    }
                }
                Some("commandExecution") => {
                    let msg =
                        assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                    let command = item["command"].as_str().unwrap_or("");
                    let update = ToolUpdate {
                        tool_call_id: item["id"].as_str().unwrap_or("cmd").to_owned(),
                        name: "bash".into(),
                        args: Some(json!({ "command": command })),
                        output: item["aggregatedOutput"].as_str().unwrap_or("").to_owned(),
                        diff: None,
                        output_truncated: false,
                        metadata: ToolMetadata {
                            title: command.to_owned(),
                            kind: "execute".into(),
                            name: Some("bash".into()),
                            locations: Vec::new(),
                            status: map_codex_status(item["status"].as_str(), true),
                        },
                    };
                    apply_tool_update(&mut msg.blocks, update);
                }
                Some("fileChange") => {
                    let msg =
                        assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                    let (title, diff, locations) = extract_file_changes(&item["changes"]);
                    let update = ToolUpdate {
                        tool_call_id: item["id"].as_str().unwrap_or("edit").to_owned(),
                        name: "edit".into(),
                        args: None,
                        output: String::new(),
                        diff,
                        output_truncated: false,
                        metadata: ToolMetadata {
                            title,
                            kind: "edit".into(),
                            name: Some("edit".into()),
                            locations,
                            status: map_codex_status(item["status"].as_str(), true),
                        },
                    };
                    apply_tool_update(&mut msg.blocks, update);
                }
                Some("mcpToolCall") => {
                    let msg =
                        assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                    let server = item["server"].as_str().unwrap_or("");
                    let tool = item["tool"].as_str().unwrap_or("");
                    let full = format!("mcp__{server}__{tool}");
                    let update = ToolUpdate {
                        tool_call_id: item["id"].as_str().unwrap_or("mcp").to_owned(),
                        name: oxi_mcp::oxi_tool_name(&full)
                            .map(str::to_owned)
                            .unwrap_or_else(|| full.clone()),
                        args: Some(item["arguments"].clone()).filter(|v| !v.is_null()),
                        output: extract_mcp_result(item),
                        diff: None,
                        output_truncated: false,
                        metadata: ToolMetadata {
                            title: full,
                            kind: "other".into(),
                            name: Some(tool.to_owned()),
                            locations: Vec::new(),
                            status: map_codex_status(item["status"].as_str(), true),
                        },
                    };
                    apply_tool_update(&mut msg.blocks, update);
                }
                Some("webSearch") => {
                    let msg =
                        assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                    let query = item["query"].as_str().unwrap_or("");
                    let update = ToolUpdate {
                        tool_call_id: item["id"].as_str().unwrap_or("search").to_owned(),
                        name: "web_search".into(),
                        args: (!query.is_empty()).then(|| json!({ "query": query })),
                        output: String::new(),
                        diff: None,
                        output_truncated: false,
                        metadata: ToolMetadata {
                            title: if query.is_empty() {
                                "Web search".into()
                            } else {
                                query.to_owned()
                            },
                            kind: "search".into(),
                            name: Some("web_search".into()),
                            locations: Vec::new(),
                            status: ToolStatus::Completed,
                        },
                    };
                    apply_tool_update(&mut msg.blocks, update);
                }
                Some("imageView") => {
                    let msg =
                        assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                    let path = item["path"].as_str().unwrap_or("");
                    let update = ToolUpdate {
                        tool_call_id: item["id"].as_str().unwrap_or("image").to_owned(),
                        name: "read".into(),
                        args: (!path.is_empty()).then(|| json!({ "path": path })),
                        output: String::new(),
                        diff: None,
                        output_truncated: false,
                        metadata: ToolMetadata {
                            title: if path.is_empty() {
                                "View image".into()
                            } else {
                                path.to_owned()
                            },
                            kind: "read".into(),
                            name: Some("read".into()),
                            locations: if path.is_empty() {
                                Vec::new()
                            } else {
                                vec![ToolLocation {
                                    path: path.to_owned(),
                                    line: None,
                                }]
                            },
                            status: ToolStatus::Completed,
                        },
                    };
                    apply_tool_update(&mut msg.blocks, update);
                }
                Some("collabAgentToolCall") => {
                    let msg =
                        assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                    let tool_kind = item["tool"].as_str().unwrap_or("subagent");
                    let prompt = item["prompt"].as_str().unwrap_or("");
                    let update = ToolUpdate {
                        tool_call_id: item["id"].as_str().unwrap_or("subagent").to_owned(),
                        name: "subagent".into(),
                        args: (!prompt.is_empty()).then(|| json!({ "prompt": prompt })),
                        output: String::new(),
                        diff: None,
                        output_truncated: false,
                        metadata: ToolMetadata {
                            title: format!("Subagent ({tool_kind})"),
                            kind: "think".into(),
                            name: Some("subagent".into()),
                            locations: Vec::new(),
                            status: map_codex_status(item["status"].as_str(), true),
                        },
                    };
                    apply_tool_update(&mut msg.blocks, update);
                }
                Some("dynamicToolCall") => {
                    let msg =
                        assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                    let raw_tool = item["tool"].as_str().unwrap_or("tool");
                    let full = match item["namespace"].as_str().filter(|s| !s.is_empty()) {
                        Some(ns) => format!("{ns}.{raw_tool}"),
                        None => raw_tool.to_owned(),
                    };
                    let status = if item["success"].as_bool() == Some(false) {
                        ToolStatus::Failed
                    } else {
                        map_codex_status(item["status"].as_str(), true)
                    };
                    let update = ToolUpdate {
                        tool_call_id: item["id"].as_str().unwrap_or("dyn").to_owned(),
                        name: full.clone(),
                        args: Some(item["arguments"].clone()).filter(|v| !v.is_null()),
                        output: extract_dynamic_tool_output(item),
                        diff: None,
                        output_truncated: false,
                        metadata: ToolMetadata {
                            title: full,
                            kind: "other".into(),
                            name: Some(raw_tool.to_owned()),
                            locations: Vec::new(),
                            status,
                        },
                    };
                    apply_tool_update(&mut msg.blocks, update);
                }
                Some("imageGeneration") => {
                    let msg =
                        assistant.get_or_insert_with(|| ChatMessage::streaming_assistant(None));
                    let saved = item["savedPath"].as_str().filter(|s| !s.is_empty());
                    let prompt = item["revisedPrompt"].as_str().filter(|s| !s.is_empty());
                    let failure = item["failure"]["message"]
                        .as_str()
                        .or_else(|| item["failure"].as_str())
                        .filter(|s| !s.is_empty());
                    let update = ToolUpdate {
                        tool_call_id: item["id"].as_str().unwrap_or("img").to_owned(),
                        name: "generate_image".into(),
                        args: prompt.map(|p| json!({ "prompt": p })),
                        output: failure.or(saved).unwrap_or("").to_owned(),
                        diff: None,
                        output_truncated: false,
                        metadata: ToolMetadata {
                            title: prompt
                                .map(|p| {
                                    format!(
                                        "Generate image: {}",
                                        p.chars().take(80).collect::<String>()
                                    )
                                })
                                .unwrap_or_else(|| "Generate image".into()),
                            kind: "other".into(),
                            name: Some("generate_image".into()),
                            locations: saved
                                .map(|p| {
                                    vec![ToolLocation {
                                        path: p.to_owned(),
                                        line: None,
                                    }]
                                })
                                .unwrap_or_default(),
                            status: if failure.is_some() {
                                ToolStatus::Failed
                            } else {
                                map_codex_status(item["status"].as_str(), true)
                            },
                        },
                    };
                    apply_tool_update(&mut msg.blocks, update);
                }
                _ => {}
            }
        }
        if let Some(mut a) = assistant {
            a.finish_streaming();
            messages.push(a);
        }
    }
    messages
}
