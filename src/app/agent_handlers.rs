//! Consume local [`AgentEvent`](crate::agent::AgentEvent) stream.

use crate::agent::{AgentEvent, AgentOutcome};
use crate::oauth::OAuthUiMsg;
use eframe::egui;

use super::{OxiApp, PendingApproval, SessionKey};

impl OxiApp {
    pub(crate) fn drain_agent(&mut self, ctx: &egui::Context) {
        let keys: Vec<SessionKey> = self.flow.sessions.keys().copied().collect();
        let mut repainted = false;
        let mut disconnected: Vec<SessionKey> = Vec::new();

        for key in keys {
            let Some(rx) = self
                .flow
                .sessions
                .get_mut(&key)
                .and_then(|state| state.agent_rx.take())
            else {
                continue;
            };

            const MAX_AGENT_EVENTS_PER_FRAME: usize = 512;
            let mut processed = 0usize;
            loop {
                if processed >= MAX_AGENT_EVENTS_PER_FRAME {
                    if let Some(state) = self.flow.sessions.get_mut(&key) {
                        state.agent_rx = Some(rx);
                    }
                    repainted = true;
                    break;
                }
                match rx.try_recv() {
                    Ok(ev) => {
                        // The agent's first event comes after it (re)connected: say when it
                        // could not reopen its earlier session.
                        if processed == 0
                            && key == self.active_session_key()
                            && let Some(notice) =
                                crate::agent::acp::take_resume_notice(&self.acp_session_key(key))
                        {
                            self.notify_composer(notice);
                        }
                        self.apply_agent_event(ctx, key, ev);
                        processed += 1;
                        repainted = true;
                        // The event started another run (the finished turn sent the next
                        // queued message): that run owns the session now. Drop this finished
                        // run's receiver, or its disconnect would cancel the new run and mark
                        // it "stopped unexpectedly", and putting it back would hide the new
                        // run's events.
                        if self
                            .flow
                            .sessions
                            .get(&key)
                            .is_some_and(|state| state.agent_rx.is_some())
                        {
                            break;
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        if let Some(state) = self.flow.sessions.get_mut(&key) {
                            state.agent_rx = Some(rx);
                        }
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        if let Some(state) = self.flow.sessions.get_mut(&key) {
                            state.cancel_agent = None;
                        }
                        disconnected.push(key);
                        repainted = true;
                        break;
                    }
                }
            }
        }

        // A disconnect while still waiting means the worker died without a terminal
        // event (e.g. a panic): close out the stream so the session doesn't hang.
        // After a normal Finished event, waiting is already off and this is a no-op.
        for key in disconnected {
            if self
                .run_state(key)
                .is_some_and(|state| state.waiting_response)
            {
                self.close_turn_bookkeeping(key);
                self.invalidate_wire_cache(key);
                self.append_assistant_answer(key, "\n[Error] Agent stopped unexpectedly.\n");
                self.record_outcome(key, super::layout::Outcome::Failed);
                let completion_unseen =
                    key != self.active_session_key() || !self.active_chat_is_visible(ctx);
                self.finish_assistant_stream(key);
                self.run_state_mut(key).completion_unseen = completion_unseen;
            }
        }

        self.flow.sessions.retain(|_, state| {
            state.agent_rx.is_some()
                || state.waiting_response
                || state.stream_error.is_some()
                || state.completion_unseen
                // Keep completed usage metadata around for the header "Ready" chip.
                || !state.turn_usage.is_zero()
                || !state.last_turn_usage.is_zero()
                || !state.session_usage.is_zero()
                || state.keeps_chat_modes()
        });

        if repainted {
            ctx.request_repaint();
        }
    }

    pub(crate) fn drain_models(&mut self, ctx: &egui::Context) {
        if self.conv.model_rxs.is_empty() {
            return;
        }
        let mut repainted = false;
        let mut pending = Vec::with_capacity(self.conv.model_rxs.len());
        for rx in self.conv.model_rxs.drain(..) {
            let mut keep_rx = true;
            loop {
                match rx.try_recv() {
                    Ok(msg) => {
                        let entry = self.conv.fetched_models.entry(msg.provider).or_default();
                        entry.loading = false;
                        match msg.result {
                            Ok(models) => {
                                entry.models = models;
                                entry.error = None;
                                entry.unreachable_since = None;
                            }
                            Err(e) => {
                                entry.unreachable_since =
                                    super::settings_ui::provider_models::is_unreachable(&e)
                                        .then(std::time::Instant::now);
                                entry.error = Some(
                                    super::settings_ui::provider_models::friendly_fetch_error(&e),
                                );
                            }
                        }
                        repainted = true;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        keep_rx = false;
                        break;
                    }
                }
            }
            if keep_rx {
                pending.push(rx);
            }
        }
        self.conv.model_rxs = pending;
        if repainted {
            ctx.request_repaint();
        }
    }

    pub(crate) fn drain_oauth(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.conn.oauth_rx.take() else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(msg) => match msg {
                    OAuthUiMsg::CodexOpenBrowser { url } => {
                        self.conv.settings_page.oauth_last_message = Some(format!(
                            "Complete sign-in in the browser (or check port 1455). {url}"
                        ));
                    }
                    OAuthUiMsg::CodexDone(r) => {
                        self.conv.settings_page.oauth_busy = false;
                        self.conv.settings_page.oauth_last_message = Some(match r {
                            Ok(()) => "ChatGPT (Codex): signed in.".to_string(),
                            Err(e) => format!("Codex OAuth: {e}"),
                        });
                    }
                    OAuthUiMsg::RemoteCodexSignIn { host, result } => {
                        // The sign-in happened in this computer's browser; the tokens go
                        // straight to the server's keychain and are not kept here.
                        self.conv.settings_page.oauth_busy = false;
                        let name = self.conv.servers.display_name(&host);
                        self.conv.settings_page.oauth_last_message = Some(match result {
                            Ok(record) => {
                                if self.remote_set_secret(
                                    &host,
                                    serde_json::json!({ "codex_oauth": record }),
                                    "ChatGPT sign-in",
                                ) {
                                    format!("ChatGPT (Codex): signing {name} in\u{2026}")
                                } else {
                                    format!("Codex OAuth: {name} is offline; try again.")
                                }
                            }
                            Err(e) => format!("Codex OAuth: {e}"),
                        });
                    }
                },
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.conn.oauth_rx = Some(rx);
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // Worker ended without a terminal message (normal after CodexDone;
                    // abnormal mid-flow) — make sure the UI doesn't stay silent.
                    if self.conv.settings_page.oauth_busy {
                        self.conv.settings_page.oauth_last_message =
                            Some("Sign-in was interrupted — try again.".to_string());
                    }
                    self.conv.settings_page.oauth_busy = false;
                    break;
                }
            }
        }
        ctx.request_repaint();
    }

    /// Append one provider round to the usage ledger the Router budgets against.
    fn record_usage(&self, key: SessionKey, usage: &crate::agent::TokenUsage) {
        if let Some((kind, model)) = self.run_state(key).and_then(|r| r.usage_target.as_ref()) {
            let billing = self.conv.settings.router.billing(*kind);
            crate::router::ledger::record(*kind, model, billing, usage);
        }
    }

    fn apply_agent_event(&mut self, ctx: &egui::Context, key: SessionKey, ev: AgentEvent) {
        // Any event other than another retry means the stream is flowing again.
        if !matches!(ev, AgentEvent::StreamRetry { .. }) {
            self.run_state_mut(key).stream_retrying = None;
        }
        self.run_state_mut(key).last_event_at = Some(std::time::Instant::now());
        match ev {
            AgentEvent::Delegated { root, params } => {
                self.session_mut_by_key(key).delegated.apply(&root, &params);
            }
            AgentEvent::AgentStart => {}
            AgentEvent::Steered(text) => self.show_steered_message(key, &text),
            AgentEvent::SteerAvailable => {
                let run = self.run_state_mut(key);
                if run.waiting_response {
                    if let Some(inbox) = run.steer_offered.take() {
                        run.steer = Some(inbox);
                    } else {
                        run.remote_steer_available = true;
                    }
                }
            }
            AgentEvent::SteerReturned => self.return_steered_message(key),
            AgentEvent::AcpTerminal(pending) => {
                if let Some(terminal) = pending.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    if key.workspace_idx == self.conv.active_workspace {
                        self.terminals.push(terminal);
                        self.active_terminal = self.terminals.len() - 1;
                        self.conv.terminal_panel.open = true;
                    } else {
                        let root = self.conv.workspaces[key.workspace_idx].root_path.clone();
                        self.parked_terminals
                            .entry(root)
                            .or_default()
                            .push(terminal);
                    }
                }
            }
            AgentEvent::TextStart => {
                self.on_text_block_start(key);
            }
            AgentEvent::TextDelta(d) => {
                self.append_text_delta(key, &d);
            }
            AgentEvent::ThinkingDelta(d) => {
                self.append_thinking_delta(key, &d);
            }
            AgentEvent::ToolUpdate(update) => {
                let finished = matches!(
                    update.metadata.status,
                    crate::model::ToolStatus::Completed | crate::model::ToolStatus::Failed
                );
                if let Some(journal) = self.run_state_mut(key).journal.as_mut() {
                    if finished {
                        journal.tool_done(
                            &update.tool_call_id,
                            update.metadata.status == crate::model::ToolStatus::Failed,
                        );
                    } else {
                        let effect = crate::session_store::run_journal::Effect::of(
                            &update.name,
                            Some(update.metadata.kind.as_str()),
                        );
                        let args = update.args.as_ref().map(|a| a.to_string());
                        journal.tool(
                            &update.tool_call_id,
                            &update.name,
                            args.as_deref().unwrap_or(""),
                            effect,
                        );
                    }
                }
                let session = self.session_mut_by_key(key);
                let last_idx = session
                    .messages
                    .iter()
                    .rposition(|m| m.role == crate::model::MsgRole::Assistant);
                let existing_idx = (!update.tool_call_id.is_empty())
                    .then(|| {
                        session.messages.iter().rposition(|m| {
                            m.role == crate::model::MsgRole::Assistant
                                && m.blocks.iter().any(|b| {
                                    matches!(
                                        b,
                                        crate::model::AssistantBlock::Tool { tool_call_id, .. }
                                            if *tool_call_id == update.tool_call_id
                                    )
                                })
                        })
                    })
                    .flatten();
                match (existing_idx, last_idx) {
                    (Some(idx), Some(last)) if idx != last => {
                        crate::model::merge_tool_update(&mut session.messages[idx].blocks, *update);
                    }
                    (Some(idx), _) => {
                        crate::model::apply_tool_update(&mut session.messages[idx].blocks, *update);
                    }
                    (None, Some(last)) => {
                        crate::model::apply_tool_update(
                            &mut session.messages[last].blocks,
                            *update,
                        );
                    }
                    (None, None) => {}
                }
                if finished {
                    self.conv.explorer.cache.invalidate();
                }
            }
            AgentEvent::ToolStart {
                name,
                tool_call_id,
                args,
            } => {
                let id = if tool_call_id.is_empty() {
                    None
                } else {
                    Some(tool_call_id.as_str())
                };
                if let Some(journal) = self.run_state_mut(key).journal.as_mut()
                    && let Some(id) = id
                {
                    let summary = args.as_ref().map(|a| a.to_string()).unwrap_or_default();
                    let effect = crate::session_store::run_journal::Effect::of(&name, None);
                    journal.tool(id, &name, &summary, effect);
                }
                self.start_tool_block(key, &name, id, args.as_ref());
            }
            AgentEvent::ApprovalResolved => self.run_state_mut(key).pending_approval = None,
            AgentEvent::ApprovalRequest { name, args } => {
                let summary = crate::agent::approval_summary(&name, &args);
                let allow_prefix = (name == "bash")
                    .then(|| crate::agent::suggest_bash_allow_prefix(&summary))
                    .flatten();
                self.run_state_mut(key).pending_approval = Some(PendingApproval {
                    name,
                    summary,
                    allow_prefix,
                    elicitation: None,
                });
                self.notify_attention(ctx, key, super::notify::Attention::Approval);
            }
            AgentEvent::ElicitationRequest { params } => {
                self.run_state_mut(key).pending_approval =
                    Some(PendingApproval::for_elicitation(&params));
                self.notify_attention(ctx, key, super::notify::Attention::Approval);
            }
            AgentEvent::ToolOutput {
                tool_call_id,
                text,
                truncated,
            } => {
                let id = if tool_call_id.is_empty() {
                    None
                } else {
                    Some(tool_call_id.as_str())
                };
                self.set_tool_output(key, id, &text, truncated);
            }
            AgentEvent::ToolEnd {
                tool_call_id,
                is_error,
                full_output_path,
                diff,
            } => {
                let id = if tool_call_id.is_empty() {
                    None
                } else {
                    Some(tool_call_id.as_str())
                };
                if let Some(journal) = self.run_state_mut(key).journal.as_mut()
                    && let Some(id) = id
                {
                    journal.tool_done(id, is_error == Some(true));
                }
                self.finalize_tool_run(key, id, is_error, full_output_path, diff);
                // The tool may have created, moved or deleted files: show them right away.
                self.conv.explorer.cache.invalidate();
                self.refresh_scratchpad();
            }
            AgentEvent::StreamRetry { attempt, reason } => {
                log::info!("stream retry (attempt {attempt}): {reason}");
                self.run_state_mut(key).stream_retrying =
                    Some(format!("Retrying (attempt {attempt}): {reason}"));
                self.reset_streaming_tail(key);
            }
            AgentEvent::AssistantMessageDone => {}
            AgentEvent::Routed(note) => {
                self.run_state_mut(key).usage_target = Some((note.provider, note.model.clone()));
                if let Some(message) = self.last_assistant_mut(key) {
                    message.route = Some(note);
                }
            }
            AgentEvent::ContextUsage { used, size } => {
                let provider = self
                    .run_state(key)
                    .and_then(|r| r.usage_target.as_ref().map(|(p, _)| *p))
                    .unwrap_or_else(|| {
                        let configured = self.ensure_session_config(key).provider;
                        if configured == crate::settings::LlmProviderKind::Orchestrator {
                            crate::orchestrator::lead_config(&self.conv.settings).provider
                        } else {
                            configured
                        }
                    });
                self.session_mut_by_key(key).agent_context = Some((provider, used, size));
            }
            AgentEvent::SubagentUsage(usage) | AgentEvent::ExternalUsage(usage) => {
                self.record_usage(key, &usage);
                let run = self.run_state_mut(key);
                run.turn_usage.add(&usage);
                run.session_usage.add(&usage);
            }
            AgentEvent::Usage(usage) => {
                self.record_usage(key, &usage);
                {
                    let run = self.run_state_mut(key);
                    run.turn_usage.add(&usage);
                    run.session_usage.add(&usage);
                }
                // Calibrate chars-per-token from the real prompt size the provider reported.
                // The estimate is taken against the current in-UI transcript, which can run a
                // little ahead of what this round's prompt contained (in-flight tool output),
                // so the ratio is clamped and simply overwritten each round (latest wins).
                let prompt_tokens = usage.total_input();
                if prompt_tokens > 500 {
                    let est = self.estimated_session_context_chars(key);
                    let cpt = crate::agent::calibrate_chars_per_token(est, prompt_tokens);
                    self.session_mut_by_key(key).chars_per_token = Some(cpt);
                }
            }
            AgentEvent::TurnChanges(changes) => {
                if let Some(message) = self.last_assistant_mut(key) {
                    message.changes = Some(changes);
                }
            }
            AgentEvent::Evidence(report) => {
                if let Some(message) = self.last_assistant_mut(key) {
                    message.evidence = Some(report);
                }
            }
            AgentEvent::Finished(outcome) => {
                self.record_outcome(key, super::agent_status::turn_outcome(&outcome));
                let succeeded = matches!(&outcome, AgentOutcome::Success { .. });
                let attention = match &outcome {
                    AgentOutcome::Success { .. } => Some(super::notify::Attention::Finished),
                    AgentOutcome::Failed { .. } => Some(super::notify::Attention::Failed),
                    AgentOutcome::Cancelled => None,
                };
                let completion_unseen = !matches!(&outcome, AgentOutcome::Cancelled)
                    && (key != self.active_session_key() || !self.active_chat_is_visible(ctx));
                // A remote prompt lost with the connection keeps its request id, so sending it
                // again cannot run it twice; any other end makes the next send a new request.
                let lost = matches!(&outcome, AgentOutcome::Failed { error } if error.starts_with("Not connected"));
                if !lost {
                    self.run_state_mut(key).remote_request = None;
                }
                match outcome {
                    AgentOutcome::Success { wire_cache } => {
                        self.session_mut_by_key(key).wire_cache = wire_cache;
                        self.maybe_start_title_gen(key);
                    }
                    AgentOutcome::Failed { error } => {
                        self.invalidate_wire_cache(key);
                        self.append_assistant_answer(key, &format!("\n[Error] {error}\n"));
                    }
                    AgentOutcome::Cancelled => {
                        self.invalidate_wire_cache(key);
                    }
                }
                self.close_turn_bookkeeping(key);
                self.finish_assistant_stream(key);
                let waiting_bg = succeeded && self.session_has_acp_background_tools(key);
                self.run_state_mut(key).completion_unseen = completion_unseen && !waiting_bg;
                if succeeded {
                    self.send_next_queued(key);
                }
                // A queued follow-up or a background command keeps the chat working; notify once
                // the agent is actually done.
                if let Some(attention) = attention
                    && !waiting_bg
                    && !self.run_state(key).is_some_and(|r| r.waiting_response)
                {
                    if attention == super::notify::Attention::Finished {
                        self.notify_finished_later(ctx, key);
                    } else {
                        self.notify_attention(ctx, key, attention);
                    }
                }
            }
        }
    }
}
