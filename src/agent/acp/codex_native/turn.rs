use super::*;

impl CodexTurnCtx {
    pub(super) fn emit_tool(&self, id: &str, tool: &CodexToolState) {
        let limit = crate::agent::tools::MAX_TOOL_OUTPUT_CHARS;
        let output_truncated = tool.output.chars().count() > limit;
        let _ = self
            .event_tx
            .send(AgentEvent::ToolUpdate(Box::new(ToolUpdate {
                tool_call_id: id.to_owned(),
                name: tool.name.clone(),
                args: tool.args.clone(),
                output: tool.output.chars().take(limit).collect(),
                diff: tool.diff.clone(),
                output_truncated,
                metadata: ToolMetadata {
                    title: tool.title.clone(),
                    kind: tool.kind.clone(),
                    name: Some(tool.name.clone()),
                    locations: tool.locations.clone(),
                    status: tool.status,
                },
            })));
    }

    pub(super) fn emit_checklist(&mut self, entries: &[Value]) {
        let todos: Vec<Value> = entries
            .iter()
            .filter_map(|e| {
                let content = e
                    .get("content")
                    .or_else(|| e.get("step"))
                    .and_then(Value::as_str)?
                    .trim();
                let status = match e.get("status").and_then(Value::as_str).unwrap_or("pending") {
                    "inProgress" | "in_progress" => "in_progress",
                    "completed" => "completed",
                    _ => "pending",
                };
                (!content.is_empty()).then(|| json!({ "content": content, "status": status }))
            })
            .collect();
        let args = json!({ "todos": todos });
        if self.last_checklist.as_ref() == Some(&args) {
            return;
        }
        self.last_checklist = Some(args.clone());
        let _ = self
            .event_tx
            .send(AgentEvent::ToolUpdate(Box::new(ToolUpdate {
                tool_call_id: "codex-plan".to_owned(),
                name: "todo_write".to_owned(),
                output: crate::agent::tools::tool_todo_write(&args).unwrap_or_default(),
                args: Some(args),
                diff: None,
                output_truncated: false,
                metadata: ToolMetadata {
                    title: String::new(),
                    kind: "think".to_owned(),
                    name: Some("todo_write".to_owned()),
                    locations: Vec::new(),
                    status: ToolStatus::Completed,
                },
            })));
    }

    pub(super) fn handle_notification(&mut self, method: &str, params: &Value) {
        if let Some(tid) = params["threadId"].as_str()
            && tid != self.thread_id
        {
            return;
        }
        match method {
            "item/agentMessage/delta" => {
                if let Some(delta) = params["delta"].as_str()
                    && !delta.is_empty()
                {
                    if let Some(id) = params["itemId"].as_str() {
                        self.streamed_messages.insert(id.to_owned());
                    }
                    let _ = self.event_tx.send(AgentEvent::TextDelta(delta.to_owned()));
                }
            }
            "item/plan/delta" => {
                if let Some(delta) = params["delta"].as_str()
                    && !delta.is_empty()
                {
                    if let Some(id) = params["itemId"].as_str() {
                        self.streamed_messages.insert(id.to_owned());
                    }
                    let _ = self.event_tx.send(AgentEvent::TextDelta(delta.to_owned()));
                }
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                if let Some(delta) = params["delta"].as_str()
                    && !delta.is_empty()
                {
                    if let Some(id) = params["itemId"].as_str() {
                        self.streamed_reasoning.insert(id.to_owned());
                    }
                    let _ = self
                        .event_tx
                        .send(AgentEvent::ThinkingDelta(delta.to_owned()));
                }
            }
            "item/reasoning/summaryPartAdded" => {
                if let Some(id) = params["itemId"].as_str()
                    && self.streamed_reasoning.contains(id)
                {
                    let _ = self.event_tx.send(AgentEvent::ThinkingDelta("\n\n".into()));
                }
            }
            "item/commandExecution/outputDelta" => {
                if let (Some(id), Some(delta)) =
                    (params["itemId"].as_str(), params["delta"].as_str())
                {
                    let limit = crate::agent::tools::MAX_TOOL_OUTPUT_CHARS;
                    let tool = self
                        .tools
                        .entry(id.to_owned())
                        .or_insert_with(|| CodexToolState {
                            name: "bash".into(),
                            kind: "execute".into(),
                            status: ToolStatus::InProgress,
                            ..Default::default()
                        });
                    if tool.output.len() <= limit * 4 {
                        tool.output.push_str(delta);
                    }
                    let snapshot = CodexToolState {
                        name: tool.name.clone(),
                        kind: tool.kind.clone(),
                        title: tool.title.clone(),
                        args: tool.args.clone(),
                        output: tool.output.clone(),
                        diff: tool.diff.clone(),
                        locations: tool.locations.clone(),
                        status: tool.status,
                    };
                    self.emit_tool(id, &snapshot);
                }
            }
            "item/fileChange/patchUpdated" => {
                if let Some(id) = params["itemId"].as_str().filter(|s| !s.is_empty()) {
                    let (title, diff, locations) = extract_file_changes(&params["changes"]);
                    let tool = self
                        .tools
                        .entry(id.to_owned())
                        .or_insert_with(|| CodexToolState {
                            name: "edit".into(),
                            kind: "edit".into(),
                            status: ToolStatus::InProgress,
                            ..Default::default()
                        });
                    tool.name = "edit".into();
                    tool.kind = "edit".into();
                    if !title.is_empty() {
                        tool.title = title;
                    }
                    if diff.is_some() {
                        tool.diff = diff;
                    }
                    if !locations.is_empty() {
                        tool.locations = locations;
                    }
                    let snapshot = CodexToolState {
                        name: tool.name.clone(),
                        kind: tool.kind.clone(),
                        title: tool.title.clone(),
                        args: tool.args.clone(),
                        output: tool.output.clone(),
                        diff: tool.diff.clone(),
                        locations: tool.locations.clone(),
                        status: tool.status,
                    };
                    self.emit_tool(id, &snapshot);
                }
            }
            "item/mcpToolCall/progress" => {
                if let (Some(id), Some(message)) = (
                    params["itemId"].as_str().filter(|s| !s.is_empty()),
                    params["message"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty()),
                ) {
                    let limit = crate::agent::tools::MAX_TOOL_OUTPUT_CHARS;
                    let tool = self
                        .tools
                        .entry(id.to_owned())
                        .or_insert_with(|| CodexToolState {
                            name: "mcp".into(),
                            kind: "other".into(),
                            status: ToolStatus::InProgress,
                            ..Default::default()
                        });
                    if tool.output.len() <= limit * 4 {
                        if !tool.output.is_empty() && !tool.output.ends_with('\n') {
                            tool.output.push('\n');
                        }
                        tool.output.push_str(message);
                    }
                    let snapshot = CodexToolState {
                        name: tool.name.clone(),
                        kind: tool.kind.clone(),
                        title: tool.title.clone(),
                        args: tool.args.clone(),
                        output: tool.output.clone(),
                        diff: tool.diff.clone(),
                        locations: tool.locations.clone(),
                        status: tool.status,
                    };
                    self.emit_tool(id, &snapshot);
                }
            }
            "model/rerouted" => {
                if let (Some(from), Some(to)) =
                    (params["fromModel"].as_str(), params["toModel"].as_str())
                {
                    let reason = params["reason"].as_str().unwrap_or("unspecified");
                    log::info!("codex model rerouted: {from} -> {to} ({reason})");
                }
            }
            "item/started" => {
                self.handle_item(&params["item"], false);
            }
            "item/completed" => {
                self.handle_item(&params["item"], true);
            }
            "turn/plan/updated" => {
                if let Some(plan) = params["plan"].as_array() {
                    self.emit_checklist(plan);
                }
            }
            "thread/tokenUsage/updated" => {
                let usage = &params["tokenUsage"];
                if let Some(window) = usage["modelContextWindow"].as_u64()
                    && window > 0
                {
                    self.context_window = window;
                }
                let last = &usage["last"];
                let used = last["totalTokens"].as_u64().unwrap_or(0);
                if used > 0 && self.context_window > 0 {
                    let _ = self.event_tx.send(AgentEvent::ContextUsage {
                        used,
                        size: self.context_window,
                    });
                }
                let total = parse_codex_usage(&usage["total"]);
                if !total.is_zero() {
                    self.latest_total_usage = total;
                }
            }
            "error" => {
                if params["willRetry"].as_bool() != Some(true)
                    && let Some(msg) = format_turn_error(&params["error"])
                {
                    self.last_error =
                        crate::router::quota::turn_error(self.last_error.take(), Some(msg));
                }
            }
            "turn/completed" => {
                let turn = &params["turn"];
                let status = turn["status"].as_str().unwrap_or("completed").to_owned();
                let error = crate::router::quota::turn_error(
                    self.last_error.take(),
                    format_turn_error(&turn["error"]),
                );
                if let Some(done) = self.done_tx.take() {
                    let _ = done.send(TurnCompletion { status, error });
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_item(&mut self, item: &Value, completed: bool) {
        let Some(kind) = item["type"].as_str() else {
            return;
        };
        let id = item["id"].as_str().unwrap_or("").to_owned();
        match kind {
            "agentMessage" | "plan" => {
                if completed
                    && !self.streamed_messages.contains(&id)
                    && let Some(text) = item["text"].as_str()
                    && !text.is_empty()
                {
                    let _ = self.event_tx.send(AgentEvent::TextDelta(text.to_owned()));
                }
            }
            "reasoning" => {
                if completed && !self.streamed_reasoning.contains(&id) {
                    let text = reasoning_item_text(item);
                    if !text.is_empty() {
                        let _ = self.event_tx.send(AgentEvent::ThinkingDelta(text));
                    }
                }
            }
            "commandExecution" => {
                if id.is_empty() {
                    return;
                }
                let command = item["command"].as_str().unwrap_or("").to_owned();
                let cwd = item["cwd"].as_str().unwrap_or("").to_owned();
                let status = map_codex_status(item["status"].as_str(), completed);
                let tool = self.tools.entry(id.clone()).or_default();
                tool.name = "bash".into();
                tool.kind = "execute".into();
                tool.title = if command.is_empty() {
                    "Run command".into()
                } else {
                    command.clone()
                };
                tool.args = Some(json!({ "command": command, "cwd": cwd }));
                tool.status = status;
                if let Some(out) = item["aggregatedOutput"].as_str()
                    && !out.is_empty()
                {
                    tool.output = out.to_owned();
                } else if let Some(code) = item["exitCode"].as_i64()
                    && completed
                    && tool.output.is_empty()
                    && code != 0
                {
                    tool.output = format!("Exit code {code}");
                }
                let snapshot = CodexToolState {
                    name: tool.name.clone(),
                    kind: tool.kind.clone(),
                    title: tool.title.clone(),
                    args: tool.args.clone(),
                    output: tool.output.clone(),
                    diff: tool.diff.clone(),
                    locations: tool.locations.clone(),
                    status: tool.status,
                };
                self.emit_tool(&id, &snapshot);
            }
            "fileChange" => {
                if id.is_empty() {
                    return;
                }
                let status = map_codex_status(item["status"].as_str(), completed);
                let (title, diff, locations) = extract_file_changes(&item["changes"]);
                let tool = self.tools.entry(id.clone()).or_default();
                tool.name = "edit".into();
                tool.kind = "edit".into();
                tool.title = title;
                tool.diff = diff;
                tool.locations = locations;
                tool.status = status;
                let snapshot = CodexToolState {
                    name: tool.name.clone(),
                    kind: tool.kind.clone(),
                    title: tool.title.clone(),
                    args: tool.args.clone(),
                    output: tool.output.clone(),
                    diff: tool.diff.clone(),
                    locations: tool.locations.clone(),
                    status: tool.status,
                };
                self.emit_tool(&id, &snapshot);
            }
            "mcpToolCall" => {
                if id.is_empty() {
                    return;
                }
                let server = item["server"].as_str().unwrap_or("");
                let tool_name = item["tool"].as_str().unwrap_or("");
                let full_name = if server.is_empty() {
                    tool_name.to_owned()
                } else {
                    format!("mcp__{server}__{tool_name}")
                };
                // oxi's own checklist tool drives the native checklist rather than a tool row.
                if oxi_mcp::names_todo_tool(&full_name) {
                    if let Some(todos) = item["arguments"]["todos"].as_array() {
                        self.emit_checklist(todos);
                    }
                    return;
                }
                let display_name = oxi_mcp::oxi_tool_name(&full_name)
                    .map(str::to_owned)
                    .unwrap_or_else(|| full_name.clone());
                let status = map_codex_status(item["status"].as_str(), completed);
                let output = extract_mcp_result(item);
                let tool = self.tools.entry(id.clone()).or_default();
                tool.name = display_name;
                tool.kind = "other".into();
                tool.title = full_name;
                tool.args = Some(item["arguments"].clone()).filter(|v| !v.is_null());
                tool.status = status;
                if !output.is_empty() {
                    tool.output = output;
                }
                let snapshot = CodexToolState {
                    name: tool.name.clone(),
                    kind: tool.kind.clone(),
                    title: tool.title.clone(),
                    args: tool.args.clone(),
                    output: tool.output.clone(),
                    diff: tool.diff.clone(),
                    locations: tool.locations.clone(),
                    status: tool.status,
                };
                self.emit_tool(&id, &snapshot);
            }
            "webSearch" => {
                if id.is_empty() {
                    return;
                }
                let query = item["query"].as_str().unwrap_or("").to_owned();
                let status = if completed {
                    ToolStatus::Completed
                } else {
                    ToolStatus::InProgress
                };
                let tool = CodexToolState {
                    name: "web_search".into(),
                    kind: "search".into(),
                    title: if query.is_empty() {
                        "Web search".into()
                    } else {
                        query.clone()
                    },
                    args: (!query.is_empty()).then(|| json!({ "query": query })),
                    output: String::new(),
                    diff: None,
                    locations: Vec::new(),
                    status,
                };
                self.emit_tool(&id, &tool);
            }
            "imageView" => {
                if id.is_empty() {
                    return;
                }
                let path = item["path"].as_str().unwrap_or("").to_owned();
                let tool = CodexToolState {
                    name: "read".into(),
                    kind: "read".into(),
                    title: if path.is_empty() {
                        "View image".into()
                    } else {
                        path.clone()
                    },
                    args: (!path.is_empty()).then(|| json!({ "path": path })),
                    output: String::new(),
                    diff: None,
                    locations: if path.is_empty() {
                        Vec::new()
                    } else {
                        vec![ToolLocation { path, line: None }]
                    },
                    status: if completed {
                        ToolStatus::Completed
                    } else {
                        ToolStatus::InProgress
                    },
                };
                self.emit_tool(&id, &tool);
            }
            "collabAgentToolCall" => {
                if id.is_empty() {
                    return;
                }
                let tool_kind = item["tool"].as_str().unwrap_or("subagent");
                let prompt = item["prompt"].as_str().unwrap_or("");
                let tool = CodexToolState {
                    name: "subagent".into(),
                    kind: "think".into(),
                    title: format!("Subagent ({tool_kind})"),
                    args: (!prompt.is_empty()).then(|| json!({ "prompt": prompt })),
                    output: String::new(),
                    diff: None,
                    locations: Vec::new(),
                    status: map_codex_status(item["status"].as_str(), completed),
                };
                self.emit_tool(&id, &tool);
            }
            "subAgentActivity" => {
                if id.is_empty() {
                    return;
                }
                let path = item["agentPath"].as_str().unwrap_or("subagent");
                let activity = item["kind"].as_str().unwrap_or("started");
                let status = match activity {
                    "completed" => ToolStatus::Completed,
                    "interrupted" => ToolStatus::Interrupted,
                    _ if completed => ToolStatus::Completed,
                    _ => ToolStatus::InProgress,
                };
                let tool = CodexToolState {
                    name: "subagent".into(),
                    kind: "think".into(),
                    title: format!("Subagent {path} ({activity})"),
                    args: None,
                    output: String::new(),
                    diff: None,
                    locations: Vec::new(),
                    status,
                };
                self.emit_tool(&id, &tool);
            }
            "dynamicToolCall" => {
                if id.is_empty() {
                    return;
                }
                let raw_tool = item["tool"].as_str().unwrap_or("tool");
                let full_name = match item["namespace"].as_str().filter(|s| !s.is_empty()) {
                    Some(ns) => format!("{ns}.{raw_tool}"),
                    None => raw_tool.to_owned(),
                };
                let status = if item["success"].as_bool() == Some(false) {
                    ToolStatus::Failed
                } else {
                    map_codex_status(item["status"].as_str(), completed)
                };
                let output = extract_dynamic_tool_output(item);
                let tool = self.tools.entry(id.clone()).or_default();
                tool.name = full_name.clone();
                tool.kind = "other".into();
                tool.title = full_name;
                tool.args = Some(item["arguments"].clone()).filter(|v| !v.is_null());
                tool.status = status;
                if !output.is_empty() {
                    tool.output = output;
                }
                let snapshot = CodexToolState {
                    name: tool.name.clone(),
                    kind: tool.kind.clone(),
                    title: tool.title.clone(),
                    args: tool.args.clone(),
                    output: tool.output.clone(),
                    diff: tool.diff.clone(),
                    locations: tool.locations.clone(),
                    status: tool.status,
                };
                self.emit_tool(&id, &snapshot);
            }
            "imageGeneration" => {
                if id.is_empty() {
                    return;
                }
                let saved_path = item["savedPath"].as_str().filter(|s| !s.is_empty());
                let prompt = item["revisedPrompt"].as_str().filter(|s| !s.is_empty());
                let failure = item["failure"]["message"]
                    .as_str()
                    .or_else(|| item["failure"].as_str())
                    .filter(|s| !s.is_empty());
                let status = if failure.is_some() {
                    ToolStatus::Failed
                } else {
                    map_codex_status(item["status"].as_str(), completed)
                };
                let locations = saved_path
                    .map(|p| {
                        vec![ToolLocation {
                            path: p.to_owned(),
                            line: None,
                        }]
                    })
                    .unwrap_or_default();
                let output = failure.or(saved_path).unwrap_or("").to_owned();
                let tool = CodexToolState {
                    name: "generate_image".into(),
                    kind: "other".into(),
                    title: prompt
                        .map(|p| {
                            format!("Generate image: {}", p.chars().take(80).collect::<String>())
                        })
                        .unwrap_or_else(|| "Generate image".into()),
                    args: prompt.map(|p| json!({ "prompt": p })),
                    output,
                    diff: None,
                    locations,
                    status,
                };
                self.emit_tool(&id, &tool);
            }
            "enteredReviewMode" | "exitedReviewMode" => {
                if id.is_empty() {
                    return;
                }
                let review = item["review"].as_str().unwrap_or("").trim();
                let exited = kind == "exitedReviewMode";
                let title = if review.is_empty() {
                    if exited {
                        "Review completed".into()
                    } else {
                        "Reviewing changes".into()
                    }
                } else {
                    format!("Review: {review}")
                };
                let tool = CodexToolState {
                    name: "review".into(),
                    kind: "think".into(),
                    title,
                    args: None,
                    output: String::new(),
                    diff: None,
                    locations: Vec::new(),
                    status: if exited || completed {
                        ToolStatus::Completed
                    } else {
                        ToolStatus::InProgress
                    },
                };
                self.emit_tool(&id, &tool);
            }
            "contextCompaction" => {
                if id.is_empty() {
                    return;
                }
                let tool = CodexToolState {
                    name: "compact".into(),
                    kind: "think".into(),
                    title: "Compacted context".into(),
                    args: None,
                    output: String::new(),
                    diff: None,
                    locations: Vec::new(),
                    status: if completed {
                        ToolStatus::Completed
                    } else {
                        ToolStatus::InProgress
                    },
                };
                self.emit_tool(&id, &tool);
            }
            _ => {}
        }
    }
}
