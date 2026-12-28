use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::agent::events::AgentEvent;
use crate::agent::runner::AgentRunRequest;
use crate::agent::spawn_agent_run;
use crate::model::{
    AssistantBlock, ChatMessage, MsgRole, UserAttachment, make_session_title,
    set_tool_output_on_blocks,
};
use eframe::egui;

use super::{OxiApp, SessionKey};
use crate::session_store;

impl OxiApp {
    /// The workspace's folder, shortened for display, when it no longer exists on this
    /// computer. Remote workspaces and the general chats folder (made on demand) never count.
    pub(crate) fn missing_workspace_folder(&self, workspace_idx: usize) -> Option<String> {
        let ws = self.conv.workspaces.get(workspace_idx)?;
        if ws.root_path.is_empty()
            || self.is_remote_workspace(workspace_idx)
            || crate::app_dirs::is_general_chats_dir(&ws.root_path)
            || crate::assistant::is_chats_dir(&ws.root_path)
        {
            return None;
        }
        let root = std::path::Path::new(&ws.root_path);
        (!root.is_dir()).then(|| crate::agent::acp::cli_manage::shorten_home_path(root))
    }

    fn run_browser_command(&mut self, key: SessionKey, url: Option<String>) {
        let text = std::mem::take(&mut self.composer_mut(key).input);
        self.push_input_history(&text);
        self.composer_mut(key).leave_history();
        self.conv.composers.alternate_send = false;
        match url {
            Some(url) => self.open_browser_url(&url),
            None => self.new_browser_tab(),
        }
    }

    pub(crate) fn send_message(&mut self) {
        // While dictating, stop the mic and send the final (reviewed) transcript instead
        // of the live text. Background queue delivery bypasses this entry point.
        if self.defer_send_for_dictation() {
            return;
        }
        self.cancel_dictation();
        // A pasted API key is saved to its provider (or held with a warning), not sent.
        if self.guard_keys_in_composer() {
            return;
        }
        let active_key = self.active_session_key();
        if self.remote_offline(active_key) {
            self.conv.composers.alternate_send = false;
            if self.daemon_host_of_workspace(active_key.workspace_idx)
                == Some(super::remote::LOCAL_MACHINE)
            {
                self.retry_remote_host(super::remote::LOCAL_MACHINE);
                self.notify_composer(
                    "Message not sent. Reconnecting to the local oxi daemon — try again in a moment.",
                );
            } else {
                self.notify_composer("Message not sent. Reconnect to the server and try again.");
            }
            return;
        }
        // Diff comments go out with the next message the user sends.
        self.attach_review_comments();
        if self.current_composer().editing_last_prompt.is_some() {
            self.submit_edited_last_prompt();
        } else if let Some(super::compaction::SlashCommand::Browser(url)) =
            super::compaction::composer_browser_command(
                &self.current_composer().input,
                self.composer_has_attachments(active_key),
            )
        {
            // Open once, before split-view mirroring or steering into a running agent.
            self.run_browser_command(active_key, url);
        } else {
            let mirror = self.mirror_payload();
            self.send_message_opts(false);
            // What this chat couldn't take is still the draft: the others get it once it goes.
            if let Some(payload) = mirror
                && !self.composer_has_message(self.active_session_key())
            {
                self.send_to_other_chats(payload);
            }
        }
    }

    #[allow(dead_code)]
    pub(crate) fn begin_edit_last_prompt(&mut self) {
        let key = self.active_session_key();
        if self.active_waiting_response() || self.compaction_active_for(key) {
            self.notify_composer(
                "Wait for the current operation to finish before editing the prompt.",
            );
            return;
        }
        if let Err(reason) = self.last_turn_rollback(key) {
            self.notify_composer(format!("Edit & retry is unavailable: {reason}"));
            return;
        }
        let Some(user) = self
            .active_session()
            .messages
            .iter()
            .rev()
            .find(|m| m.role == MsgRole::User && !m.is_summary)
            .cloned()
        else {
            return;
        };
        let previous_input = std::mem::take(&mut self.current_composer_mut().input);
        let previous_images = std::mem::take(&mut self.current_composer_mut().pending_images);
        let previous_texts = std::mem::take(&mut self.current_composer_mut().pending_texts);
        self.current_composer_mut().pending_texts = user
            .attachments
            .iter()
            .filter(|a| matches!(a, UserAttachment::Text { .. }))
            .cloned()
            .collect();
        self.current_composer_mut().input = self
            .run_state(key)
            .and_then(|run| run.last_user_prompt.clone())
            .unwrap_or(user.text);
        self.current_composer_mut().pending_images = user
            .attachments
            .into_iter()
            .filter_map(|a| match a {
                UserAttachment::Image { mime, data } => Some((mime, data)),
                _ => None,
            })
            .collect();
        self.current_composer_mut().editing_last_prompt = Some(super::state::PromptEditState {
            previous_input,
            previous_images,
            previous_texts,
        });
        self.conv.composers.focus_next_frame = true;
    }

    pub(crate) fn cancel_edit_last_prompt(&mut self) {
        let composer = self.current_composer_mut();
        if let Some(edit) = composer.editing_last_prompt.take() {
            composer.input = edit.previous_input;
            composer.pending_images = edit.previous_images;
            composer.pending_texts = edit.previous_texts;
        }
    }

    fn submit_edited_last_prompt(&mut self) {
        let key = self.active_session_key();
        if !self.current_composer().has_draft() {
            return;
        }
        let Some(user_idx) = self
            .active_session()
            .messages
            .iter()
            .rposition(|m| m.role == MsgRole::User && !m.is_summary)
        else {
            return;
        };
        let restored = self.last_turn_rollback(key).and_then(|files| {
            let root = PathBuf::from(&self.conv.workspaces[key.workspace_idx].root_path);
            if let Some(repo) = &files.repo {
                crate::git::checkpoint::restore_turns(repo, &files.turns, None)?;
            }
            match &files.journal {
                Some(journal) => journal
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .restore(&root),
                None => Ok(()),
            }
        });
        if let Err(e) = restored {
            self.notify_composer(format!("Cannot restore this response: {e}"));
            return;
        }
        self.active_session_mut().messages.truncate(user_idx);
        self.invalidate_wire_cache(key);
        self.reset_acp_session(key);
        self.current_composer_mut().editing_last_prompt = None;
        self.send_message_opts(true);
    }

    /// How the files of `key`'s latest response can be put back for Edit & retry: from the
    /// in-memory journal of the run, or (also after a restart) from the snapshots saved with
    /// the turn. `Err` says why they can't.
    pub(crate) fn last_turn_rollback(
        &self,
        key: SessionKey,
    ) -> Result<super::rewind::RewindFiles, String> {
        if let Some(journal) = self
            .run_state(key)
            .and_then(|run| run.undo_journal.as_ref())
            && let Some(reason) = journal
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .unavailable_reason()
        {
            return Err(reason.to_string());
        }
        let Some(user_idx) = self
            .session_by_key(key)
            .messages
            .iter()
            .rposition(|m| m.role == MsgRole::User && !m.is_summary)
        else {
            return Err("there is no prompt to edit".into());
        };
        if self.run_state(key).is_some_and(|run| run.steered) {
            return Err(
                "messages were sent into this response; rewind from its first message instead"
                    .into(),
            );
        }
        let files = self.rewind_files(key, user_idx);
        if files.unrestorable > 0 {
            return Err(
                "the response changed files without a snapshot to restore them from".into(),
            );
        }
        // A remote chat's files are restored on its host: use Rewind, which waits for it off
        // the UI thread.
        if self.is_remote_key(key) && files.any() {
            return Err("in a remote chat, use Rewind to here from the message's menu".into());
        }
        Ok(files)
    }

    /// Index of the most recent real (non-summary) user message in the chat at `key`.
    pub(crate) fn last_user_prompt_index(&self, key: SessionKey) -> Option<usize> {
        self.session_by_key(key)
            .messages
            .iter()
            .rposition(|m| m.role == MsgRole::User && !m.is_summary)
    }

    /// Re-sends the last prompt after a failed run: drops that prompt and everything after it,
    /// then submits it again. Whatever is in the composer is kept as a draft.
    pub(crate) fn retry_last_prompt(&mut self) {
        let key = self.active_session_key();
        if self.active_waiting_response() || self.compaction_active_for(key) {
            return;
        }
        if self.held_for_folder_consent(key) {
            return;
        }
        let Some(user_idx) = self.last_user_prompt_index(key) else {
            return;
        };
        let user = self.active_session().messages[user_idx].clone();
        let text = self
            .run_state(key)
            .and_then(|run| run.last_user_prompt.clone())
            .unwrap_or(user.text);
        let draft_input = std::mem::replace(&mut self.current_composer_mut().input, text);
        let draft_texts = std::mem::replace(
            &mut self.current_composer_mut().pending_texts,
            user.attachments
                .iter()
                .filter(|a| matches!(a, UserAttachment::Text { .. }))
                .cloned()
                .collect(),
        );
        let draft_images = std::mem::replace(
            &mut self.current_composer_mut().pending_images,
            user.attachments
                .into_iter()
                .filter_map(|a| match a {
                    UserAttachment::Image { mime, data } => Some((mime, data)),
                    _ => None,
                })
                .collect(),
        );
        self.active_session_mut().messages.truncate(user_idx);
        self.invalidate_wire_cache(key);
        self.reset_acp_session(key);
        self.run_state_mut(key).stream_error = None;
        self.send_message_opts(false);
        if self.current_composer().input.is_empty()
            && self.current_composer().pending_images.is_empty()
            && self.current_composer().pending_texts.is_empty()
        {
            self.current_composer_mut().input = draft_input;
            self.current_composer_mut().pending_images = draft_images;
            self.current_composer_mut().pending_texts = draft_texts;
        }
    }

    /// The most recent other agent that answered in this chat, if any.
    pub(crate) fn other_agent_in_chat(
        &mut self,
        key: SessionKey,
    ) -> Option<crate::settings::LlmProviderKind> {
        let current = self.ensure_session_config(key).provider;
        self.session_by_key(key)
            .messages
            .iter()
            .rev()
            .filter_map(|m| m.route.as_deref())
            .map(|r| r.provider)
            .find(|p| *p != current && !p.is_pseudo())
    }

    /// After a failed turn, switch the chat to `kind` and ask it to finish the request. Unlike
    /// Retry, the failed turn stays: the new agent gets it as context, partial work included.
    pub(crate) fn continue_with_agent(
        &mut self,
        kind: crate::settings::LlmProviderKind,
        error: &str,
    ) {
        let key = self.active_session_key();
        if self.active_waiting_response() || self.compaction_active_for(key) {
            return;
        }
        if self.held_for_folder_consent(key) {
            return;
        }
        let failed = self.ensure_session_config(key).provider;
        self.set_active_session_provider(kind);
        self.save_settings_quietly();
        self.run_state_mut(key).stream_error = None;
        let reason = error.lines().next().unwrap_or("").trim();
        let text = format!(
            "Continue my last request. {} stopped with an error before finishing ({reason}). Check what it already changed, then carry on from there.",
            crate::app::composer::composer_provider_label(failed)
        );
        let draft = self.composer_mut(key).take_draft();
        self.composer_mut(key).input = text;
        self.send_message_opts(false);
        self.composer_mut(key).put_draft(draft);
    }

    /// `skip_autocompact` is set when an auto-compaction has just finished and is replaying
    /// the deferred message — it must not re-trigger the threshold check (loop guard).
    pub(crate) fn send_message_opts(&mut self, skip_autocompact: bool) {
        let key = self.active_session_key();
        self.send_message_for(key, skip_autocompact);
    }

    /// Send what `key`'s composer holds into its chat. While that chat is still answering, the
    /// message is queued instead and goes out when the response finishes.
    pub(super) fn send_message_for(&mut self, key: SessionKey, skip_autocompact: bool) {
        let alternate = std::mem::take(&mut self.conv.composers.alternate_send);
        let text = self.composer(key).input.trim().to_string();
        let has_attachments = self.composer(key).has_attachments();
        if text.is_empty() && !has_attachments {
            return;
        }
        // A chat never opened here starts the way its composer says.
        if key != self.active_session_key() && self.run_state(key).is_none() {
            self.run_state_mut(key).plan_mode = self.starts_in_plan_mode(key);
        }
        // A project folder moved or deleted since it was added: every agent would fail on it
        // with a bare "No such file or directory". Keep the draft and say what happened.
        if let Some(missing) = self.missing_workspace_folder(key.workspace_idx) {
            self.notify_chat(
                key,
                format!(
                    "This project's folder is gone: {missing}. If you moved it, add it again from \
                 the top of the sidebar; right-click the project to remove it."
                ),
            );
            return;
        }
        // Writing in an archived chat brings it back, as a tab.
        self.unarchive_chat(key);
        // A turn run from an editor (the headless daemon) a moment ago must not be overwritten.
        self.reload_session_if_changed(key);
        let command = super::compaction::parse_slash_command(&text);
        let live_evidence_toggle = !has_attachments
            && matches!(
                command,
                Some(super::compaction::SlashCommand::Evidence(None))
            );
        // `/image` is generated by oxi itself, never queued for (or sent to) the agent.
        if matches!(command, Some(super::compaction::SlashCommand::Image(_))) {
            if self
                .run_state(key)
                .is_some_and(|state| state.waiting_response)
            {
                self.notify_chat(
                    key,
                    "Wait for the current answer to finish before generating an image.",
                );
                return;
            }
            let ctx = self.conv.git_ctx.clone();
            self.start_image_command(&ctx, key, &text);
            return;
        }
        // A new work tree still being set up: the agent starts once setup is done.
        let setup_holds = self.setup_holding_agent(key.workspace_idx).is_some();
        if setup_holds {
            self.notify_chat(
                key,
                "Queued: the agent starts once the work tree setup finishes.",
            );
        }
        if !live_evidence_toggle
            && (setup_holds
                || self
                    .run_state(key)
                    .is_some_and(|state| state.waiting_response))
        {
            self.push_input_history(&text);
            self.composer_mut(key).leave_history();
            let queued = self.composer_mut(key).take_message();
            let run = self.run_state_mut(key);
            run.queued.push_back(queued);
            let last = run.queued.len() - 1;
            // Into the running turn (or the opposite, with Cmd/Ctrl+Enter) when it takes it.
            if !setup_holds
                && self.conv.settings.steer_follow_ups != alternate
                && self.can_steer(key, last)
            {
                self.steer_into_turn(key, last);
            }
            self.persist_queue(key);
            return;
        }

        // Slash commands: `/new` and `/compact` only exact, argument-free and with no attachments.
        // An ACP agent's own command of the same name wins (except `/new` and `/plan`): oxi's
        // compaction can't shrink the context the agent keeps in its subprocess.
        let mut text = text;
        match command {
            Some(super::compaction::SlashCommand::Plan(task)) => {
                let run = self.run_state_mut(key);
                match task {
                    // `/plan <task>`: plan mode on, then send the task as a normal message.
                    Some(task) => {
                        run.plan_mode = true;
                        text = task;
                        self.save_settings_quietly();
                    }
                    None if !has_attachments => {
                        run.plan_mode = !run.plan_mode;
                        self.save_settings_quietly();
                        self.push_input_history(&text);
                        self.composer_mut(key).leave_history();
                        self.composer_mut(key).input.clear();
                        return;
                    }
                    // Bare `/plan` with attachments: plan them.
                    None => {
                        run.plan_mode = true;
                        text.clear();
                        self.save_settings_quietly();
                    }
                }
            }
            Some(super::compaction::SlashCommand::Evidence(task)) => {
                let run = self.run_state_mut(key);
                match task {
                    Some(task) => {
                        run.evidence_mode.set(true);
                        text = task;
                    }
                    None => {
                        run.evidence_mode.toggle();
                        let on = run.evidence_mode.enabled();
                        self.push_input_history(&text);
                        self.composer_mut(key).leave_history();
                        self.composer_mut(key).input.clear();
                        self.notify_chat(key, if on {
                            "Evidence mode on: changes are checked at the end when proof is needed, including the current response."
                        } else {
                            "Evidence mode off."
                        });
                        return;
                    }
                }
            }
            Some(super::compaction::SlashCommand::Browser(url)) if !has_attachments => {
                self.run_browser_command(key, url);
                return;
            }
            // The agent's connection turns it into the real prompt; the chat keeps `/learn`.
            Some(super::compaction::SlashCommand::Learn) => {
                if !self.ensure_session_config(key).provider.is_acp() {
                    self.notify_chat(key, "/learn needs an ACP agent, like Claude Code or Codex.");
                    return;
                }
            }
            Some(cmd)
                if !has_attachments
                    && (cmd == super::compaction::SlashCommand::New
                        || !self
                            .acp_commands_for(key)
                            .iter()
                            .any(|c| c.name == "compact")) =>
            {
                self.push_input_history(&text);
                self.composer_mut(key).leave_history();
                self.composer_mut(key).input.clear();
                match cmd {
                    super::compaction::SlashCommand::Compact => {
                        self.start_compaction(key, None);
                    }
                    _ => self.new_chat(),
                }
                return;
            }
            _ => {}
        }

        if self.needs_folder_consent(key) {
            self.ask_to_continue_in_project(key);
            return;
        }

        let session_config = self.ensure_session_config(key);
        // Don't send into a session whose history is mid-compaction.
        if self.compaction_active_for(key) {
            self.notify_chat(key, "Context is being compacted — try again in a moment.");
            return;
        }

        // Auto-compaction: if the context is near full, summarize first and defer this send.
        // ACP agents compact their own context, which oxi's transcript summary can't shrink.
        if !skip_autocompact
            && self.conv.compaction.is_none()
            && let provider = session_config.effective_config(&self.conv.settings)
            && !provider.is_acp()
        {
            let max_tokens =
                provider.effective_context_window(self.conv.settings.context_window_default);
            let est_tokens = self.estimated_session_context_tokens(key);
            if max_tokens > 0
                && est_tokens as f32
                    >= super::compaction::AUTO_COMPACT_THRESHOLD * max_tokens as f32
                && self.compactable_turns(key) > super::compaction::COMPACT_KEEP_RECENT_TURNS
            {
                let images = std::mem::take(&mut self.composer_mut(key).pending_images);
                let texts = std::mem::take(&mut self.composer_mut(key).pending_texts);
                self.composer_mut(key).input.clear();
                self.notify_chat(
                    key,
                    "Context is almost full — compacting first; your message will be sent \
                     automatically.",
                );
                self.start_compaction(
                    key,
                    Some(super::compaction::QueuedSend {
                        text,
                        images,
                        texts,
                    }),
                );
                return;
            }
        }

        if self.session_by_key(key).messages.is_empty()
            && self.session_by_key(key).session_file.is_none()
        {
            self.session_mut_by_key(key).title = if !text.is_empty() {
                make_session_title(&text)
            } else {
                if !self.composer(key).pending_texts.is_empty() {
                    "Pasted text"
                } else {
                    "Image"
                }
                .to_string()
            };
        }

        self.push_input_history(&text);
        self.composer_mut(key).leave_history();

        let pending = std::mem::take(&mut self.composer_mut(key).pending_images);
        let mut user_attachments: Vec<UserAttachment> = pending
            .iter()
            .map(|(mime, data)| UserAttachment::Image {
                mime: mime.clone(),
                data: data.clone(),
            })
            .collect();
        user_attachments.append(&mut self.composer_mut(key).pending_texts);
        self.transcript_mut(key).scroll_to_bottom_once = true;

        // Expand @path mentions into attached file/folder context for the agent.
        let cwd = PathBuf::from(&self.conv.workspaces[key.workspace_idx].root_path);
        let daemon = self.is_daemon_key(key);
        // A daemon-backed chat's server expands the mentions.
        let expanded = if daemon {
            text.clone()
        } else {
            let expanded = super::mentions::expand_at_mentions(&text, &cwd);
            let session = self.session_by_key(key);
            match session
                .session_file
                .as_deref()
                .and_then(session_store::removed_worktree_of)
            {
                Some(gone) => gone.tell_agent(expanded, &session.messages),
                None => expanded,
            }
        };
        if self.start_prompt(key, &text, &expanded, &user_attachments) {
            self.composer_mut(key).input.clear();
        } else {
            // Synchronous dispatch failure. Keep the original text (before @ expansion)
            // and attachments. For a deferred send, send_queued puts them back in the queue.
            self.composer_mut(key).pending_images = pending;
            self.composer_mut(key).pending_texts = user_attachments
                .into_iter()
                .skip(self.composer(key).pending_images.len())
                .collect();
            self.notify_chat(key, "Message not sent. Your draft was kept.");
        }
    }

    /// A prompt its server never took (refused, or the connection went first): back into the
    /// chat's composer when that is empty, so nothing typed is lost, with the reason.
    pub(crate) fn restore_unsent_prompt(&mut self, key: SessionKey, text: &str, error: &str) {
        if text.trim().is_empty() {
            return;
        }
        let Some(session) = self
            .conv
            .workspaces
            .get(key.workspace_idx)
            .and_then(|w| w.sessions.get(key.session_idx))
        else {
            return;
        };
        // Only into the chat that sent it: rows may have moved since.
        if !session
            .messages
            .iter()
            .rev()
            .find(|m| m.role == MsgRole::User)
            .is_some_and(|m| m.text == text)
        {
            return;
        }
        if !self.composer(key).input.trim().is_empty() {
            return;
        }
        self.composer_mut(key).input = text.to_string();
        if key == self.active_session_key() {
            self.conv.composers.focus_next_frame = true;
        }
        self.notify_chat(
            key,
            format!("Message not sent ({error}). Your text is back in the composer."),
        );
    }

    /// Submit a worker report or lead follow-up directly, without interpreting composer commands or attaching files.
    pub(super) fn start_delegated_prompt(&mut self, key: SessionKey, text: &str) {
        self.ensure_session_loaded(key);
        self.reload_session_if_changed(key);
        self.start_prompt(key, text, text, &[]);
    }

    fn start_prompt(
        &mut self,
        key: SessionKey,
        text: &str,
        expanded: &str,
        user_attachments: &[UserAttachment],
    ) -> bool {
        let run = self.run_state_mut(key);
        run.begin_waiting_response();
        run.stream_error = None;
        run.last_user_prompt = Some(text.to_owned());
        // The previous cache remains only a candidate for this run. Removing it before the
        // initial save prevents a crash from persisting an advanced transcript with stale wire.
        let wire_candidate = self.session_mut_by_key(key).wire_cache.take();
        self.materialize_prompt(key, expanded, user_attachments);
        let previous_acp_key =
            (self.session_by_key(key).session_file.is_none()).then(|| self.acp_session_key(key));
        let root_path = self.conv.workspaces[key.workspace_idx].root_path.clone();
        if self.is_daemon_key(key) {
            // The daemon saves the chat when the turn starts.
        } else if let Err(e) =
            session_store::save_session_messages(&root_path, self.session_mut_by_key(key))
        {
            self.run_state_mut(key).stream_error = Some(format!("Save session: {e}"));
        } else {
            // Carry options set on the unsaved chat (permission mode, fast mode…) onto its
            // new session-file key before `send_prompt_payload` retires the warm `mem:` key.
            if let Some(old_key) = previous_acp_key {
                let new_key = self.acp_session_key(key);
                if old_key != new_key {
                    crate::agent::acp::config_options::transfer(&old_key, &new_key);
                }
            }
            if key == self.active_session_key() {
                self.persist_active_session_selection();
            }
        }

        if let Err(e) = self.send_prompt_payload(key, wire_candidate) {
            self.invalidate_wire_cache(key);
            self.run_state_mut(key).stream_error = Some(e.clone());
            let sess = self.session_mut_by_key(key);
            if let Some(last) = sess.messages.last_mut()
                && last.role == MsgRole::Assistant
            {
                last.finish_streaming();
                last.blocks = vec![AssistantBlock::Answer(format!("[Send error] {e}"))];
            }
            let run = self.run_state_mut(key);
            run.end_waiting_response();
            return false;
        }
        true
    }

    pub(crate) fn materialize_prompt(
        &mut self,
        key: SessionKey,
        text: &str,
        attachments: &[UserAttachment],
    ) {
        let sess = self.session_mut_by_key(key);
        sess.messages_loaded = true;
        sess.messages.push(ChatMessage::user(text, attachments));
        sess.messages.push(ChatMessage::streaming_assistant(None));
    }

    pub(crate) fn last_assistant_mut(&mut self, key: SessionKey) -> Option<&mut ChatMessage> {
        self.session_mut_by_key(key)
            .messages
            .iter_mut()
            .rev()
            .find(|m| m.role == MsgRole::Assistant)
    }

    pub(crate) fn on_text_block_start(&mut self, key: SessionKey) {
        if let Some(m) = self.last_assistant_mut(key) {
            m.begin_text_block();
        }
    }

    pub(crate) fn append_text_delta(&mut self, key: SessionKey, delta: &str) {
        if let Some(m) = self.last_assistant_mut(key) {
            m.append_answer(delta);
        }
    }

    pub(crate) fn append_thinking_delta(&mut self, key: SessionKey, delta: &str) {
        if let Some(m) = self.last_assistant_mut(key) {
            m.append_thinking(delta);
        }
    }

    /// See [`ChatMessage::reset_streaming_tail`].
    pub(crate) fn reset_streaming_tail(&mut self, key: SessionKey) {
        if let Some(m) = self.last_assistant_mut(key) {
            m.reset_streaming_tail();
        }
    }

    pub(crate) fn append_assistant_answer(&mut self, key: SessionKey, s: &str) {
        if let Some(m) = self.last_assistant_mut(key) {
            m.append_answer(s);
        }
    }

    pub(crate) fn start_tool_block(
        &mut self,
        key: SessionKey,
        name: &str,
        tool_call_id: Option<&str>,
        args: Option<&serde_json::Value>,
    ) {
        if let Some(m) = self.last_assistant_mut(key) {
            m.start_tool(name, tool_call_id, args);
        }
    }

    pub(crate) fn set_tool_output(
        &mut self,
        key: SessionKey,
        tool_call_id: Option<&str>,
        text: &str,
        truncated: bool,
    ) {
        let Some(m) = self.last_assistant_mut(key) else {
            return;
        };
        set_tool_output_on_blocks(&mut m.blocks, tool_call_id, text, truncated);
    }

    pub(crate) fn finalize_tool_run(
        &mut self,
        key: SessionKey,
        tool_call_id: Option<&str>,
        is_error: Option<bool>,
        full_output_path: Option<String>,
        diff: Option<String>,
    ) {
        if let Some(m) = self.last_assistant_mut(key) {
            m.finish_tool(tool_call_id, is_error, full_output_path, diff);
        }
    }

    fn worker_plan_mode(&mut self, key: SessionKey, config: &crate::model::SessionConfig) -> bool {
        let run = self.run_state_mut(key);
        run.plan_mode |=
            config.lead.is_some() && config.worker_access == crate::orchestrator::Access::ReadOnly;
        run.plan_mode
    }

    pub(crate) fn send_prompt_payload(
        &mut self,
        key: SessionKey,
        wire_candidate: Option<crate::model::WireCache>,
    ) -> Result<(), String> {
        // Every way to send ends here.
        if self.needs_folder_consent(key) {
            return Err("This chat's work tree was removed".into());
        }
        let mut session_config = self.ensure_session_config(key);
        if session_config.lead.is_some() {
            self.admit_worker_turn(key)?;
        }
        let plan_mode = self.worker_plan_mode(key, &session_config);
        if self.is_daemon_key(key) {
            return self.start_remote_turn(key);
        }
        let cwd = PathBuf::from(self.conv.workspaces[key.workspace_idx].root_path.trim());
        let chat = {
            let s = self.session_mut_by_key(key);
            if s.messages.len() < 2 {
                return Err("internal: expected user and assistant messages".into());
            }
            s.messages[..s.messages.len() - 1].to_vec()
        };
        let mut settings = self.conv.settings.clone();
        session_config.apply_to_settings(&mut settings);
        let lead_chat = session_config.provider == crate::settings::LlmProviderKind::Orchestrator;
        if lead_chat {
            // The lead answers; its team and tools come from the chat's mailbox.
            crate::orchestrator::apply_lead(&mut settings);
            let lead = settings.active_config();
            session_config.provider = lead.provider;
            session_config.model_id = lead.model_id.clone();
            session_config.effort = lead.effort.clone();
            self.write_orchestrator_team(key, &settings);
        }
        // Under the Router the real target arrives with `AgentEvent::Routed`; a directly chosen
        // model is recorded on the reply now.
        let direct =
            (session_config.provider != crate::settings::LlmProviderKind::Router).then(|| {
                crate::model::RouteNote::direct(
                    session_config.provider,
                    &session_config.model_id,
                    &session_config.effort,
                )
            });
        self.run_state_mut(key).usage_target = direct
            .as_ref()
            .map(|note| (note.provider, note.model.clone()));
        if let Some(note) = direct
            && let Some(reply) = self.last_assistant_mut(key)
        {
            reply.route = Some(Box::new(note));
        }
        let session_file = self.conv.workspaces[key.workspace_idx].sessions[key.session_idx]
            .session_file
            .clone();
        if !lead_chat && !session_config.provider.is_pseudo() && session_config.lead.is_none() {
            let text = chat
                .iter()
                .rev()
                .find(|m| m.role == crate::model::MsgRole::User)
                .map(|m| m.text.as_str())
                .unwrap_or_default();
            crate::router::habits::record(
                session_config.provider,
                &session_config.model_id,
                &session_file
                    .clone()
                    .unwrap_or_else(|| self.acp_session_key(key)),
                text,
            );
        }
        let chars_per_token = self.calibrated_chars_per_token(key);
        // Stable key for the per-session ACP subprocess: prefer the session file, falling back
        // to a synthetic id for an as-yet-unsaved chat. Once a chat has been saved it switches
        // from the `mem:` key (used while warming a brand-new chat) to its file path, so retire
        // the now-orphaned warm subprocess to avoid leaking an idle Claude Code process.
        if session_file.is_some() {
            let warm = self.acp_key_with_role(key, self.session_by_key(key).chat_id.unsaved_key());
            self.acp.close(&warm);
        }
        let acp_session_key = self.acp_session_key(key);
        let (tx, rx) = relay_waking_ui(self.conv.git_ctx.clone());
        let (approval_tx, approval_rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let undo_journal = Arc::new(std::sync::Mutex::new(
            crate::agent::tools::TurnUndoJournal::default(),
        ));
        self.run_state_mut(key).undo_journal = Some(undo_journal.clone());
        let evidence_mode = self.run_state_mut(key).evidence_mode.clone();
        self.run_state_mut(key).last_turn_planned = plan_mode;
        // What the turn starts goes on disk, so a restart can tell what was lost with it.
        // A journal still held by an earlier turn that ended without its end being seen is
        // closed first (it holds the file's lock).
        if let Some(journal) = self.run_state_mut(key).journal.take() {
            journal.end(&[]);
        }
        if let Some(file) = session_file.as_deref() {
            let prompt = chat.last().map(|m| m.text.clone()).unwrap_or_default();
            let journal =
                crate::session_store::run_journal::TurnJournal::start(file, &prompt, None);
            let run = self.run_state_mut(key);
            run.journal = journal;
            run.interrupted = None;
        }
        self.persist_queue(key);
        // ACP agents run their own loop: their turn takes messages only once the agent said it
        // supports `_session/steering`.
        let steer = crate::agent::steer::SteerInbox::default();
        let acp = session_config.provider.is_acp();
        {
            let run = self.run_state_mut(key);
            run.steer = (!acp).then(|| steer.clone());
            run.steer_offered = acp.then(|| steer.clone());
            run.steered = false;
        }
        let request = AgentRunRequest {
            settings,
            tunnels: self.tunnels.clone(),
            acp: self.acp.clone(),
            mcp: self.mcp.clone(),
            acp_session_key,
            cwd,
            chat_for_history: chat,
            approval_rx,
            cancel: cancel.clone(),
            wire_candidate,
            chars_per_token,
            plan_mode,
            evidence_mode,
            undo_journal,
            steer,
        };
        let _join = spawn_agent_run(&self.agent_executor, request, tx);
        let run = self.run_state_mut(key);
        run.agent_rx = Some(rx);
        run.approval_tx = Some(approval_tx);
        run.pending_approval = None;
        run.cancel_agent = Some(cancel);
        Ok(())
    }

    /// Show the turns ACP agents started on their own (a background command finished, a
    /// scheduled wake-up fired) in their chats, as soon as each chat is free.
    pub(crate) fn attach_autonomous_turns(&mut self, ctx: &egui::Context) {
        let waker = ctx.clone();
        crate::agent::acp::set_autonomous_waker(move || waker.request_repaint());
        self.apply_agent_titles(ctx);
        for (acp_key, root, params) in crate::agent::acp::take_delegated() {
            if let Some(key) = self.session_key_for_acp(&acp_key) {
                self.ensure_session_loaded(key);
                let delegated = &mut self.session_mut_by_key(key).delegated;
                if delegated.apply(&root, &params) {
                    delegated.mark_unsaved();
                }
            }
        }
        self.save_delegated_chats(ctx);
        for acp_key in crate::agent::acp::pending_autonomous() {
            let Some(key) = self.session_key_for_acp(&acp_key) else {
                crate::agent::acp::claim_autonomous(&acp_key);
                continue;
            };
            // A turn in flight shows it itself; one that is ending leaves it to the next frame.
            if self
                .run_state(key)
                .is_some_and(|run| run.waiting_response || run.agent_rx.is_some())
            {
                continue;
            }
            crate::agent::acp::claim_autonomous(&acp_key);
            self.start_autonomous_turn(key, acp_key);
        }
        self.reconcile_stopped_background_tools();
    }

    /// If a chat kept an `InProgress` background tool after `end_turn` and its ACP subprocess
    /// later exited or was stopped without sending a terminal update, mark that tool interrupted.
    fn reconcile_stopped_background_tools(&mut self) {
        let pending_auto = crate::agent::acp::pending_autonomous();
        for wi in 0..self.conv.workspaces.len() {
            let session_count = self.conv.workspaces[wi].sessions.len();
            for si in 0..session_count {
                let key = SessionKey {
                    workspace_idx: wi,
                    session_idx: si,
                };
                if self.is_daemon_key(key)
                    || self
                        .run_state(key)
                        .is_some_and(|run| run.waiting_response || run.agent_rx.is_some())
                {
                    continue;
                }
                let has_unfinished =
                    self.conv.workspaces[wi].sessions[si]
                        .messages
                        .iter()
                        .any(|m| {
                            m.role == MsgRole::Assistant
                                && !m.streaming
                                && m.blocks.iter().any(|b| {
                                    matches!(
                                        b,
                                        AssistantBlock::Tool {
                                            metadata: Some(meta),
                                            ..
                                        } if matches!(
                                            meta.status,
                                            crate::model::ToolStatus::Pending
                                                | crate::model::ToolStatus::InProgress
                                        )
                                    )
                                })
                        });
                if !has_unfinished {
                    continue;
                }
                let acp_key = self.acp_session_key(key);
                if pending_auto.contains(&acp_key) {
                    continue;
                }
                let active: std::collections::HashSet<String> =
                    crate::agent::acp::background_tools(&acp_key)
                        .into_iter()
                        .map(|t| t.tool_call_id)
                        .collect();
                for msg in &mut self.conv.workspaces[wi].sessions[si].messages {
                    if msg.role != MsgRole::Assistant || msg.streaming {
                        continue;
                    }
                    for block in &mut msg.blocks {
                        if let AssistantBlock::Tool {
                            tool_call_id,
                            metadata: Some(meta),
                            ..
                        } = block
                            && !active.contains(tool_call_id)
                        {
                            meta.interrupt_if_unfinished();
                        }
                    }
                }
            }
        }
    }

    /// Write chats whose subagent transcripts changed between turns, at most once per
    /// [`crate::model::delegated::SAVE_DEBOUNCE`]: a running workflow reports every second, and
    /// each save rewrites the whole transcript on this thread.
    fn save_delegated_chats(&mut self, ctx: &egui::Context) {
        if self.conn.no_session {
            return;
        }
        let mut due = Vec::new();
        for (wi, workspace) in self.conv.workspaces.iter().enumerate() {
            for (si, session) in workspace.sessions.iter().enumerate() {
                match session.delegated.save_wait() {
                    Some(wait) if wait.is_zero() => due.push(self.session_key(wi, si)),
                    Some(wait) => ctx.request_repaint_after(wait),
                    None => {}
                }
            }
        }
        for key in due {
            if self.is_daemon_key(key) {
                // The daemon saves the chat.
                self.session_mut_by_key(key).delegated.unsaved_since = None;
                continue;
            }
            let root = self.conv.workspaces[key.workspace_idx].root_path.clone();
            if let Err(e) =
                session_store::save_session_messages(&root, self.session_mut_by_key(key))
            {
                log::warn!("saving subagent transcript: {e}");
                self.session_mut_by_key(key).delegated.unsaved_since = None;
            }
        }
    }

    /// The chat an ACP session key belongs to.
    pub(crate) fn session_key_for_acp(&self, acp_key: &str) -> Option<SessionKey> {
        self.conv.workspaces.iter().enumerate().find_map(|(w, ws)| {
            (0..ws.sessions.len())
                .map(|s| SessionKey {
                    workspace_idx: w,
                    session_idx: s,
                })
                .find(|key| self.acp_session_key(*key) == acp_key)
        })
    }

    fn start_autonomous_turn(&mut self, key: SessionKey, acp_session_key: String) {
        let session = self.session_by_key(key);
        let disk_mtime = session
            .session_file
            .as_deref()
            .and_then(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
        if !session.messages_loaded
            && let Some(file) = session.session_file.clone()
            && let Some((loaded, wire)) = session_store::load_session_messages_with_wire(&file)
        {
            let session = self.session_mut_by_key(key);
            session.disk_mtime = disk_mtime;
            session.delegated = loaded.delegated;
            session.messages = loaded.messages;
            session.config = loaded.config;
            session.wire_cache = wire;
        }
        if self
            .session_by_key(key)
            .config
            .as_ref()
            .is_some_and(|c| c.lead.is_some())
            && let Err(e) = self.admit_worker_turn(key)
        {
            self.acp.close(&acp_session_key);
            self.run_state_mut(key).stream_error = Some(e);
            return;
        }
        let session = self.session_mut_by_key(key);
        session.messages_loaded = true;
        // The agent that ran last is the one still attached to the chat.
        let route = session
            .messages
            .iter()
            .rev()
            .find_map(|m| m.route.clone())
            .filter(|r| r.provider.is_acp());
        session
            .messages
            .push(ChatMessage::streaming_assistant(route));
        self.transcript_mut(key).scroll_to_bottom_once = true;

        let cwd = PathBuf::from(self.conv.workspaces[key.workspace_idx].root_path.trim());
        let mut settings = self.conv.settings.clone();
        let session_config = self.ensure_session_config(key);
        session_config.apply_to_settings(&mut settings);
        crate::orchestrator::apply_lead(&mut settings);
        let (tx, rx) = relay_waking_ui(self.conv.git_ctx.clone());
        let (approval_tx, approval_rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let undo_journal = Arc::new(std::sync::Mutex::new(
            crate::agent::tools::TurnUndoJournal::default(),
        ));
        let plan_mode = self.worker_plan_mode(key, &session_config);
        let run = crate::agent::AcpAttachRun {
            settings,
            acp: self.acp.clone(),
            acp_session_key,
            cwd,
            approval_rx,
            cancel: cancel.clone(),
            plan_mode,
            undo_journal: undo_journal.clone(),
        };
        let _join = crate::agent::spawn_acp_attach(&self.agent_executor, run, tx);
        let run = self.run_state_mut(key);
        run.begin_waiting_response();
        run.stream_error = None;
        run.last_turn_planned = plan_mode;
        run.undo_journal = Some(undo_journal);
        run.agent_rx = Some(rx);
        run.approval_tx = Some(approval_tx);
        run.pending_approval = None;
        run.cancel_agent = Some(cancel);
    }

    /// Key of the chat's ACP agent subprocess: its session file, or a synthetic id while unsaved.
    pub(crate) fn acp_session_key(&self, key: SessionKey) -> String {
        let base = match &self.session_by_key(key).session_file {
            Some(path) => path.clone(),
            None => self.session_by_key(key).chat_id.unsaved_key(),
        };
        self.acp_key_with_role(key, base)
    }

    /// An orchestrator lead's or worker's agent session is its own (see
    /// [`crate::orchestrator::Role`]): its key carries the role.
    pub(crate) fn acp_key_with_role(&self, key: SessionKey, base: String) -> String {
        use crate::orchestrator::Role;
        match self.session_by_key(key).config.as_ref() {
            Some(c) if c.lead.is_some() => Role::Worker.session_key(&base),
            Some(c) if c.provider == crate::settings::LlmProviderKind::Orchestrator => {
                Role::Lead.session_key(&base)
            }
            _ => base,
        }
    }

    /// Drop the ACP agent's own memory of this chat. Used when oxi rewrites the transcript
    /// (rewind, retry, fork): the next prompt starts a fresh agent session that is handed oxi's
    /// transcript instead.
    pub(crate) fn reset_acp_session(&mut self, key: SessionKey) {
        // Every agent the chat used keeps a session, not only the selected one.
        let session_key = self.acp_session_key(key);
        self.acp.close(&session_key);
    }

    pub(crate) fn invalidate_wire_cache(&mut self, key: SessionKey) {
        self.session_mut_by_key(key).wire_cache = None;
    }

    pub(crate) fn finish_assistant_stream(&mut self, key: SessionKey) {
        let active_bg: std::collections::HashSet<String> = self
            .session_acp_background_tools(key)
            .into_iter()
            .map(|t| t.tool_call_id)
            .collect();
        if let Some(last) = self.conv.workspaces[key.workspace_idx].sessions[key.session_idx]
            .messages
            .iter_mut()
            .rev()
            .find(|m| m.role == MsgRole::Assistant)
        {
            last.finish_streaming_preserving_tools(&active_bg);
        }
        // Do not force the transcript back to the bottom when streaming ends. The user may
        // have scrolled up to read earlier content while the response was being generated.
        let root_path = self.conv.workspaces[key.workspace_idx].root_path.clone();
        if self.is_daemon_key(key) {
            // Saved by the daemon; take its version of the reply.
            self.remote_reconcile(key);
        } else if let Err(e) =
            session_store::save_session_messages(&root_path, self.session_mut_by_key(key))
        {
            self.run_state_mut(key).stream_error = Some(format!("Save session: {e}"));
        } else if key == self.active_session_key() {
            self.persist_active_session_selection();
        }
        let completed_turn_usage = self
            .run_state(key)
            .map(|run| run.turn_usage)
            .filter(|usage| !usage.is_zero());
        let run = self.run_state_mut(key);
        if let Some(usage) = completed_turn_usage {
            run.last_turn_usage = usage;
        }
        run.end_waiting_response();
        run.cancel_agent = None;
        run.agent_rx = None;
        run.approval_tx = None;
        run.pending_approval = None;
    }
}

/// Agent event channel whose sends also wake the UI.
///
/// The worker only pushes into a plain channel, and the UI drains it when it paints. Without a
/// wake-up, streamed text reached the screen on the 50 ms fallback tick in bursts (20 updates a
/// second) instead of on the next frame. A relay thread forwards each event and requests a
/// repaint; egui coalesces those into at most one frame per vsync. When the worker hangs up, the
/// relay drops its sender too, so the UI still sees `Disconnected` exactly as before.
fn relay_waking_ui(
    ctx: egui::Context,
) -> (
    std::sync::mpsc::Sender<AgentEvent>,
    std::sync::mpsc::Receiver<AgentEvent>,
) {
    let (worker_tx, worker_rx) = std::sync::mpsc::channel::<AgentEvent>();
    let (ui_tx, ui_rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("oxi-agent-events".into())
        .spawn(move || {
            for event in worker_rx {
                if ui_tx.send(event).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    match spawned {
        Ok(_) => (worker_tx, ui_rx),
        // No relay thread: fall back to a direct channel drained on the fallback tick.
        Err(_) => std::sync::mpsc::channel(),
    }
}

#[cfg(test)]
mod relay_tests {
    use super::*;

    #[test]
    fn relay_forwards_in_order_wakes_the_ui_and_reports_hangup() {
        let ctx = egui::Context::default();
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&woken);
        ctx.set_request_repaint_callback(move |_| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        let (tx, rx) = relay_waking_ui(ctx);
        for delta in ["a", "b", "c"] {
            tx.send(AgentEvent::TextDelta(delta.into())).unwrap();
        }
        drop(tx);
        let timeout = std::time::Duration::from_secs(5);
        let received: Vec<String> = (0..3)
            .map(|_| match rx.recv_timeout(timeout).unwrap() {
                AgentEvent::TextDelta(delta) => delta,
                _ => panic!("unexpected event"),
            })
            .collect();
        assert_eq!(received, ["a", "b", "c"]);
        assert_eq!(
            rx.recv_timeout(timeout).unwrap_err(),
            std::sync::mpsc::RecvTimeoutError::Disconnected
        );
        assert!(woken.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    }
}

#[cfg(test)]
mod missing_folder_tests {
    use super::*;

    #[test]
    fn a_prompt_the_server_never_took_goes_back_to_the_composer() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let key = app.active_session_key();
        app.materialize_prompt(key, "deploy the fix", &[]);
        app.restore_unsent_prompt(key, "something else", "Not connected to mini");
        assert!(
            app.current_composer().input.is_empty(),
            "only the prompt that chat sent"
        );
        app.current_composer_mut().input = "new draft".into();
        app.restore_unsent_prompt(key, "deploy the fix", "Not connected to mini");
        assert_eq!(
            app.current_composer().input,
            "new draft",
            "a new draft is never overwritten"
        );
        app.current_composer_mut().input.clear();
        app.restore_unsent_prompt(key, "deploy the fix", "Not connected to mini");
        assert_eq!(app.current_composer().input, "deploy the fix");
        let (notice, _) = app.current_composer().notice.clone().expect("a notice");
        assert!(notice.contains("Not connected to mini"), "{notice}");
    }

    #[test]
    fn a_project_whose_folder_is_gone_keeps_the_draft_and_says_why() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let gone = std::env::temp_dir().join(format!(
            "oxi-missing-project-{}-does-not-exist",
            std::process::id()
        ));
        let key = app.active_session_key();
        app.conv.workspaces[key.workspace_idx].root_path = gone.to_string_lossy().into_owned();
        let before = app.active_session().messages.len();
        app.current_composer_mut().input = "explain the reporting module".into();
        app.send_message();
        assert_eq!(app.current_composer().input, "explain the reporting module");
        assert_eq!(app.active_session().messages.len(), before, "nothing sent");
        let (notice, _) = app.current_composer().notice.clone().expect("a notice");
        assert!(notice.contains("folder is gone"), "{notice}");
    }

    #[test]
    fn an_existing_folder_is_not_missing() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let key = app.active_session_key();
        app.conv.workspaces[key.workspace_idx].root_path =
            std::env::temp_dir().to_string_lossy().into_owned();
        assert_eq!(app.missing_workspace_folder(key.workspace_idx), None);
    }
}

#[cfg(test)]
mod browser_tests {
    use super::*;
    use crate::browser::BrowserManager;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

    #[test]
    #[ignore = "launches the integrated Chromium engine against an isolated local page"]
    fn open_from_composer_loads_a_tab_without_an_agent() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let mgr = BrowserManager::shared();
        app.browser_tabs = crate::app::browser_tabs::BrowserTabs::new(mgr.clone());
        app.restore_layouts();
        let server = crate::runtime::runtime().unwrap().block_on(async {
            let server = MockServer::start().await;
            Mock::given(path("/test"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_raw("<title>Oxi direct open</title>", "text/html"),
                )
                .mount(&server)
                .await;
            server
        });
        let url = format!("{}/test", server.uri());
        let before = app.active_session().messages.len();
        app.current_composer_mut().input = format!("deschide {url}");
        app.send_message();
        assert!(app.browser_tab_in_front().is_some());
        assert!(app.current_composer().input.is_empty());
        assert_eq!(app.active_session().messages.len(), before);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let snap = loop {
            let snap = mgr.pages().pop();
            if snap.as_ref().is_some_and(|s| s.title == "Oxi direct open")
                || std::time::Instant::now() > deadline
            {
                break snap;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let engine = mgr.engine_status();
        mgr.shutdown();
        let snap = snap.unwrap_or_else(|| panic!("no page: {:?}", engine.last_error));
        assert_eq!(snap.title, "Oxi direct open");
        assert_eq!(snap.url, url);
    }
}
