use super::*;

impl ClaudeTurnCtx {
    pub(super) fn new(
        handles: &ClaudeHandles,
        event_tx: StdSender<AgentEvent>,
        ctrl_tx: mpsc::UnboundedSender<ClaudeControlReq>,
        done_tx: oneshot::Sender<ClaudeTurnResult>,
        session_key: String,
        command_line: String,
        cwd: PathBuf,
    ) -> Self {
        Self {
            event_tx,
            ctrl_tx,
            done_tx: Some(done_tx),
            withdrawn_map: Arc::new(Mutex::new(HashMap::new())),
            block_tools: HashMap::new(),
            tools: HashMap::new(),
            streamed_text: false,
            streamed_thinking: false,
            answer_text: String::new(),
            last_checklist: None,
            last_error: None,
            context_window: handles.context_window.clone(),
            last_call: None,
            session_key,
            command_line,
            cwd,
            session_id: handles.session_id.clone(),
            backgrounded: Default::default(),
            bg_tools: handles.bg_tools.clone(),
            skip_results: 0,
        }
    }

    /// A tool's background task ended: finish its pill, wherever it was shown.
    pub(super) fn finish_background(&mut self, msg: &Value) {
        let Some(id) = msg["tool_use_id"].as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        let stored = self
            .bg_tools
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        let Some(mut tool) = self.tools.get(id).cloned().or(stored) else {
            return;
        };
        tool.status = match msg["status"].as_str() {
            Some("failed") => ToolStatus::Failed,
            Some("killed" | "stopped" | "cancelled") => ToolStatus::Interrupted,
            _ => ToolStatus::Completed,
        };
        if let Some(summary) = msg["summary"].as_str().filter(|s| !s.trim().is_empty()) {
            if !tool.output.is_empty() {
                tool.output.push_str("\n\n");
            }
            tool.output.push_str(summary.trim());
        }
        if let Some(t) = self.tools.get_mut(id) {
            *t = tool.clone();
        }
        self.emit_tool(id, &tool);
    }

    pub(super) fn emit_tool(&self, id: &str, tool: &ClaudeToolState) {
        let limit = crate::agent::tools::MAX_TOOL_OUTPUT_CHARS;
        let output_truncated = tool.output.chars().count() > limit;
        let _ = self
            .event_tx
            .send(AgentEvent::ToolUpdate(Box::new(ToolUpdate {
                tool_call_id: id.to_owned(),
                name: tool.name.clone(),
                args: tool.input.clone(),
                output: tool.output.chars().take(limit).collect(),
                diff: tool.diff.clone(),
                output_truncated,
                metadata: ToolMetadata {
                    title: tool.title.clone(),
                    kind: tool.kind.clone(),
                    name: Some(tool.raw_name.clone()),
                    locations: tool.locations.clone(),
                    status: tool.status,
                },
            })));
    }

    pub(super) fn emit_checklist(&mut self, entries: &[Value]) {
        let todos: Vec<Value> = entries
            .iter()
            .filter_map(|e| {
                let content = e.get("content")?.as_str()?.trim();
                let status = e
                    .get("status")
                    .and_then(Value::as_str)
                    .filter(|s| matches!(*s, "in_progress" | "completed"))
                    .unwrap_or("pending");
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
                tool_call_id: "claude-plan".to_owned(),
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

    pub(super) fn record_tool_use(
        &mut self,
        id: &str,
        raw_name: &str,
        input: Option<Value>,
        emit: bool,
    ) {
        if raw_name == "ToolSearch" {
            return;
        }
        if raw_name == "TodoWrite" || oxi_mcp::names_todo_tool(raw_name) {
            // Keep a buffer for streamed arguments, but only publish the single checklist.
            // A second card under the tool-use id would never receive a result.
            if let Some(todos) = input.as_ref().and_then(|v| v["todos"].as_array()) {
                self.emit_checklist(todos);
            } else {
                self.tools.entry(id.to_owned()).or_default().raw_name = raw_name.to_owned();
            }
            return;
        }
        let (name, kind, _) = map_claude_tool_name(raw_name);
        let (title, diff, locations) = summarize_claude_tool_input(raw_name, input.as_ref());
        let mut plan_to_emit: Option<String> = None;
        let snapshot = {
            let tool = self.tools.entry(id.to_owned()).or_default();
            tool.name = name;
            tool.raw_name = raw_name.to_owned();
            tool.kind = kind.to_owned();
            if !title.is_empty() {
                tool.title = title;
            } else if tool.title.is_empty() {
                tool.title = raw_name.to_owned();
            }
            if let Some(inp) = input {
                tool.input = Some(inp);
            }
            if diff.is_some() {
                tool.diff = diff;
            }
            if !locations.is_empty() {
                tool.locations = locations;
            }
            if tool.status == ToolStatus::Pending {
                tool.status = ToolStatus::InProgress;
            }
            if raw_name == "ExitPlanMode"
                && !tool.plan_emitted
                && let Some(plan) = tool
                    .input
                    .as_ref()
                    .and_then(|i| i["plan"].as_str())
                    .map(str::trim)
                    .filter(|p| !p.is_empty() && !self.answer_text.contains(p))
            {
                tool.plan_emitted = true;
                plan_to_emit = Some(format!("\n\n{plan}\n\n"));
            }
            ClaudeToolState {
                name: tool.name.clone(),
                raw_name: tool.raw_name.clone(),
                kind: tool.kind.clone(),
                title: tool.title.clone(),
                input_buf: String::new(),
                input: tool.input.clone(),
                output: tool.output.clone(),
                diff: tool.diff.clone(),
                locations: tool.locations.clone(),
                status: tool.status,
                plan_emitted: tool.plan_emitted,
            }
        };
        if emit {
            self.emit_tool(id, &snapshot);
        }
        if let Some(plan) = plan_to_emit {
            self.answer_text.push_str(&plan);
            let _ = self.event_tx.send(AgentEvent::TextDelta(plan));
        }
    }

    pub(super) fn handle_message(&mut self, msg: &Value) {
        if let Some(sid) = msg["session_id"].as_str().filter(|s| !s.is_empty()) {
            let mut slot = self.session_id.lock().unwrap_or_else(|e| e.into_inner());
            if *slot != sid {
                *slot = sid.to_owned();
                sessions::remember(&self.session_key, &self.command_line, &self.cwd, sid);
            }
        }
        let is_subagent = msg
            .get("parent_tool_use_id")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());

        match msg["type"].as_str() {
            Some("stream_event") if !is_subagent => {
                let ev = &msg["event"];
                match ev["type"].as_str() {
                    Some("message_start") => {
                        self.block_tools.clear();
                        self.streamed_text = false;
                        self.streamed_thinking = false;
                        if let Some(usage) = ev["message"].get("usage") {
                            self.note_call_usage(usage, true);
                        }
                    }
                    Some("message_delta") => {
                        if let Some(usage) = ev.get("usage") {
                            self.note_call_usage(usage, false);
                        }
                    }
                    Some("content_block_start") => {
                        let idx = ev["index"].as_u64().unwrap_or(0) as usize;
                        let block = &ev["content_block"];
                        if block["type"].as_str() == Some("tool_use")
                            && let (Some(id), Some(name)) =
                                (block["id"].as_str(), block["name"].as_str())
                        {
                            self.block_tools.insert(idx, id.to_owned());
                            let initial_input = block
                                .get("input")
                                .filter(|v| {
                                    v.is_object()
                                        && !v.as_object().is_none_or(serde_json::Map::is_empty)
                                })
                                .cloned();
                            self.record_tool_use(id, name, initial_input, true);
                        }
                    }
                    Some("content_block_delta") => {
                        let idx = ev["index"].as_u64().unwrap_or(0) as usize;
                        let delta = &ev["delta"];
                        match delta["type"].as_str() {
                            Some("text_delta") => {
                                if let Some(text) = delta["text"].as_str()
                                    && !text.is_empty()
                                {
                                    self.streamed_text = true;
                                    self.answer_text.push_str(text);
                                    let _ =
                                        self.event_tx.send(AgentEvent::TextDelta(text.to_owned()));
                                }
                            }
                            Some("thinking_delta") => {
                                if let Some(thinking) = delta["thinking"].as_str()
                                    && !thinking.is_empty()
                                {
                                    self.streamed_thinking = true;
                                    let _ = self
                                        .event_tx
                                        .send(AgentEvent::ThinkingDelta(thinking.to_owned()));
                                }
                            }
                            Some("input_json_delta") => {
                                if let (Some(id), Some(part)) = (
                                    self.block_tools.get(&idx).cloned(),
                                    delta["partial_json"].as_str(),
                                ) && let Some(tool) = self.tools.get_mut(&id)
                                {
                                    tool.input_buf.push_str(part);
                                }
                            }
                            _ => {}
                        }
                    }
                    Some("content_block_stop") => {
                        let idx = ev["index"].as_u64().unwrap_or(0) as usize;
                        if let Some(id) = self.block_tools.remove(&idx) {
                            let parsed = self.tools.get_mut(&id).and_then(|t| {
                                let raw = std::mem::take(&mut t.input_buf);
                                let name = t.raw_name.clone();
                                (!raw.is_empty())
                                    .then(|| serde_json::from_str::<Value>(&raw).ok())
                                    .flatten()
                                    .map(|v| (name, v))
                            });
                            if let Some((raw_name, val)) = parsed {
                                self.record_tool_use(&id, &raw_name, Some(val), true);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("assistant") if !is_subagent => {
                if let Some(err) = msg["error"].as_str()
                    && !self
                        .last_error
                        .as_deref()
                        .is_some_and(crate::router::quota::is_quota_error)
                {
                    self.last_error = Some(claude_assistant_error_text(err).to_owned());
                }
                let message = &msg["message"];
                if let Some(usage) = message.get("usage") {
                    self.note_call_usage(usage, false);
                }
                for block in message["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") if !self.streamed_text => {
                            if let Some(text) = block["text"].as_str()
                                && !text.is_empty()
                            {
                                self.answer_text.push_str(text);
                                let _ = self.event_tx.send(AgentEvent::TextDelta(text.to_owned()));
                            }
                        }
                        Some("thinking") if !self.streamed_thinking => {
                            if let Some(thinking) = block["thinking"].as_str()
                                && !thinking.is_empty()
                            {
                                let _ = self
                                    .event_tx
                                    .send(AgentEvent::ThinkingDelta(thinking.to_owned()));
                            }
                        }
                        Some("tool_use") => {
                            if let (Some(id), Some(name)) =
                                (block["id"].as_str(), block["name"].as_str())
                            {
                                let input = block.get("input").cloned();
                                self.record_tool_use(id, name, input, true);
                            }
                        }
                        _ => {}
                    }
                }
                // Reset stream flags in case the next assistant block arrives without stream_event.
                self.streamed_text = false;
                self.streamed_thinking = false;
            }
            Some("user") if !is_subagent => {
                for block in msg["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"].as_str() != Some("tool_result") {
                        continue;
                    }
                    let Some(id) = block["tool_use_id"].as_str() else {
                        continue;
                    };
                    let is_err = block["is_error"].as_bool() == Some(true);
                    let output = extract_tool_result_text(&block["content"]);
                    // A command moved to a background task: it reports back after the turn.
                    let backgrounded = !is_err
                        && (self.backgrounded.contains(id)
                            || msg["tool_use_result"]["backgroundTaskId"]
                                .as_str()
                                .is_some_and(|s| !s.is_empty()));
                    if let Some(tool) = self.tools.get_mut(id) {
                        if tool.raw_name == "ToolSearch"
                            || tool.raw_name == "TodoWrite"
                            || oxi_mcp::names_todo_tool(&tool.raw_name)
                        {
                            continue;
                        }
                        tool.status = if is_err {
                            ToolStatus::Failed
                        } else if backgrounded {
                            ToolStatus::InProgress
                        } else {
                            ToolStatus::Completed
                        };
                        if !output.is_empty() {
                            tool.output = output;
                        }
                        if backgrounded {
                            self.bg_tools
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(id.to_owned(), tool.clone());
                        }
                        let snapshot = ClaudeToolState {
                            name: tool.name.clone(),
                            raw_name: tool.raw_name.clone(),
                            kind: tool.kind.clone(),
                            title: tool.title.clone(),
                            input_buf: String::new(),
                            input: tool.input.clone(),
                            output: tool.output.clone(),
                            diff: tool.diff.clone(),
                            locations: tool.locations.clone(),
                            status: tool.status,
                            plan_emitted: tool.plan_emitted,
                        };
                        self.emit_tool(id, &snapshot);
                    }
                }
            }
            Some("system") => match msg["subtype"].as_str() {
                Some("task_started") if msg["is_backgrounded"].as_bool() == Some(true) => {
                    if let Some(id) = msg["tool_use_id"].as_str().filter(|s| !s.is_empty()) {
                        self.backgrounded.insert(id.to_owned());
                        // Moved to the background after its result arrived: keep it running.
                        if let Some(tool) = self.tools.get_mut(id)
                            && tool.status != ToolStatus::InProgress
                        {
                            tool.status = ToolStatus::InProgress;
                            let snapshot = tool.clone();
                            self.bg_tools
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(id.to_owned(), snapshot.clone());
                            self.emit_tool(id, &snapshot);
                        }
                    }
                }
                Some("task_notification") => self.finish_background(msg),
                _ => {}
            },
            Some("rate_limit_event") => {
                let info = &msg["rate_limit_info"];
                if info["status"].as_str() == Some("rejected") {
                    self.last_error = Some(crate::router::quota::provider_error(
                        info,
                        "Claude Code usage rate limit reached.",
                    ));
                }
            }
            Some("result") => {
                if self.skip_results > 0 {
                    // Closes the agent's own cycle that ran ahead of this turn's prompt.
                    self.skip_results -= 1;
                    if let Some(usage) = parse_claude_usage(&msg["usage"]) {
                        let _ = self.event_tx.send(AgentEvent::ExternalUsage(usage));
                    }
                    return;
                }
                // Report exact per-turn usage & context window & cost.
                if let Some(usage) = parse_claude_usage(&msg["usage"]) {
                    let _ = self.event_tx.send(AgentEvent::ExternalUsage(usage));
                }
                // `modelUsage` token counts add up every API call of the turn, so they say
                // nothing about how full the context is; only its window is used.
                if let Some(size) = model_context_window(&msg["modelUsage"]) {
                    self.context_window.store(size, Ordering::Relaxed);
                }
                self.emit_context();
                if let Some(cost) = msg["total_cost_usd"].as_f64() {
                    let sid = self
                        .session_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    session_info::note_cost(&self.session_key, &sid, cost, "USD");
                }

                let subtype = msg["subtype"].as_str().unwrap_or("success");
                let is_error = msg["is_error"].as_bool() == Some(true);
                let stop_notice = match subtype {
                    "error_max_turns" => Some(
                        "\n\n*The agent stopped: it reached its limit of turns for this request. Say \"continue\" to let it go on.*\n\n",
                    ),
                    "error_max_budget_usd" => {
                        Some("\n\n*The agent stopped: it reached its configured spend limit.*\n\n")
                    }
                    _ => match msg["terminal_reason"].as_str() {
                        Some("max_tokens") => Some(
                            "\n\n*The agent stopped: the reply reached its output token limit. Say \"continue\" to pick up where it left off.*\n\n",
                        ),
                        Some("refusal") => {
                            Some("\n\n*The agent declined to continue with this request.*\n\n")
                        }
                        _ => None,
                    },
                };
                let ok = !is_error && subtype == "success";
                let error = if ok {
                    None
                } else {
                    crate::router::quota::turn_error(
                        self.last_error.take(),
                        extract_result_error(msg),
                    )
                };
                if let Some(done) = self.done_tx.take() {
                    let _ = done.send(ClaudeTurnResult {
                        ok,
                        error,
                        stop_notice,
                    });
                }
            }
            _ => {}
        }
    }

    /// Usage of one main-agent API call. `message_start` opens a new call; the full `assistant`
    /// frames and `message_delta` repeat it with a growing output count.
    pub(super) fn note_call_usage(&mut self, usage: &Value, new_call: bool) {
        let prompt = usage["input_tokens"].as_u64().unwrap_or(0)
            + usage["cache_read_input_tokens"].as_u64().unwrap_or(0)
            + usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
        let output = usage["output_tokens"].as_u64().unwrap_or(0);
        let next = match self.last_call {
            Some((p, o)) if !new_call => (if prompt > 0 { prompt } else { p }, o.max(output)),
            _ if prompt > 0 => (prompt, output),
            _ => return,
        };
        let changed = self.last_call != Some(next);
        self.last_call = Some(next);
        if changed {
            self.emit_context();
        }
    }

    pub(super) fn emit_context(&self) {
        let size = self.context_window.load(Ordering::Relaxed);
        if let (Some((prompt, output)), true) = (self.last_call, size > 0) {
            let _ = self.event_tx.send(AgentEvent::ContextUsage {
                used: prompt + output,
                size,
            });
        }
    }
}
