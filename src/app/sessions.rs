use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use super::state::Workspace;
use crate::session_store;
use crate::theme::{MAX_IMAGE_ATTACHMENT_BYTES, MAX_PENDING_IMAGES};

use super::OxiApp;

pub(crate) fn delete_session_file_from_disk(path: &Path) -> Result<(), String> {
    let mut trash_error: Option<String> = None;
    let file_name_starts_with_dash = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('-'));

    let mut trash = Command::new("trash");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        trash.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    if file_name_starts_with_dash {
        trash.arg("--");
    }
    trash.arg(path);

    match trash.output() {
        Ok(output) => {
            if output.status.success() || !path.exists() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if !stderr.is_empty() {
                trash_error = Some(stderr);
            }
        }
        Err(err) => {
            trash_error = Some(err.to_string());
        }
    }

    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => {
            if let Some(trash_error) = trash_error {
                Err(format!("{err} (trash: {trash_error})"))
            } else {
                Err(err.to_string())
            }
        }
    }
}

impl OxiApp {
    /// ⌘N: a new chat, as a tab at the end of the active group.
    pub(crate) fn new_chat(&mut self) {
        self.new_chat_at(super::layout::Place::Active);
    }

    /// A new chat in the active workspace, as a tab at `place`.
    pub(crate) fn new_chat_at(&mut self, place: super::layout::Place) {
        // With no workspace there's nowhere visible to put the chat; ask for a folder instead.
        if self.conv.no_workspace {
            self.open_workspace_folder();
            return;
        }
        // With no chat open the worktree may keep one blank chat: New Chat opens that.
        if self.current_chat_key().is_none() {
            let key = self.active_session_key();
            let session = self.session_by_key(key);
            if session.session_file.is_none()
                && session.messages.is_empty()
                && !self.chat_is_busy(key)
            {
                self.open_chat_tab(key.workspace_idx, key.session_idx, place);
                self.select_session_in_workspace(key.workspace_idx, key.session_idx);
                return;
            }
        }
        // Replaced by the first prompt once the user sends it.
        let title = "New chat".to_string();

        self.cancel_dictation();
        // The composer is app-level UI state while drafts belong to sessions. Stash the
        // current draft before changing the active index; otherwise the new blank chat shows
        // the previous chat's text/images until the user switches away and back.
        self.cancel_edit_last_prompt();
        self.capture_active_session_config();
        let active_workspace = self.conv.active_workspace;
        let old_session = self.active_workspace().active;
        self.conv.workspaces[active_workspace].sessions[old_session].input_text =
            std::mem::take(&mut self.conv.composer.input);
        self.conv.workspaces[active_workspace].sessions[old_session].pending_images =
            std::mem::take(&mut self.conv.composer.pending_images);
        self.conv.workspaces[active_workspace].sessions[old_session].pending_texts =
            std::mem::take(&mut self.conv.composer.pending_texts);
        self.conv.composer.history_index = None;
        self.conv.composer.history_draft.clear();
        self.conv.composer.notice = None;

        let old_states = std::mem::take(&mut self.flow.sessions);
        let mut session = Self::blank_session(title);
        session.config = Some(crate::model::SessionConfig::from_provider(
            self.conv.settings.active_config(),
        ));
        self.active_workspace_mut().sessions.insert(0, session);
        self.active_workspace_mut().active = 0;
        self.open_chat_tab(active_workspace, 0, place);

        self.flow.sessions = old_states
            .into_iter()
            .map(|(mut key, state)| {
                if key.workspace_idx == active_workspace {
                    key.session_idx += 1;
                }
                (key, state)
            })
            .collect();

        if let Some(pending_idx) = self.flow.pending_session_idx {
            let new_idx = pending_idx + 1;
            self.flow.pending_session_idx = Some(new_idx);
            self.flow.pending_load_session_idx = Some(new_idx);
        }

        // Keep an in-flight compaction pointed at the same session after the re-key.
        if let Some(c) = self.conv.compaction.as_mut()
            && c.key.workspace_idx == active_workspace
        {
            c.key.session_idx += 1;
        }

        self.restore_active_session_config();

        // Surface the new chat no matter what was showing: hide any open editor/history diff so
        // the transcript is in front.
        self.reveal_chat_view();

        self.conv.composer.focus_next_frame = true;
        self.persist_active_session_selection();
        if let Some(state) = self.flow.sessions.get_mut(&self.active_session_key()) {
            state.stream_error = None;
        }
    }

    /// Whether the start screen shows: the hidden scratch workspace is in front, because no
    /// project is open. Nothing can open there but a folder or a general chat.
    pub(crate) fn no_project_open(&self) -> bool {
        self.is_scratch_workspace(self.conv.active_workspace)
    }

    /// Whether workspace `wi` is the hidden stand-in open while the user has none of their own.
    pub(crate) fn is_scratch_workspace(&self, wi: usize) -> bool {
        self.conv.no_workspace && wi == 0
    }

    pub(crate) fn open_workspace_folder(&mut self) {
        let Some(folder) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        let path = std::fs::canonicalize(&folder)
            .unwrap_or(folder)
            .to_string_lossy()
            .to_string();
        self.open_workspace_path(path);
    }

    /// Show workspace `path` in the sidebar (adding it when new) and make it active.
    pub(crate) fn open_workspace_path(&mut self, path: String) {
        let path = crate::session_store::normalize_root(&path);
        self.remote.dismissed_roots.remove(&path);
        // Removed from oxi before: the server lists it again (saved with the workspaces below).
        crate::workspace_removal::forget_removed(&mut self.conv.settings, &path);
        if let Some(i) = self
            .conv
            .workspaces
            .iter()
            .position(|w| w.root_path == path)
        {
            if self.is_scratch_workspace(i) {
                // The home folder, which the hidden scratch workspace stands in: it becomes a
                // project.
                self.conv.no_workspace = false;
                self.conv.workspaces[0].added_at = Some(crate::settings::unix_now());
                self.layout_chats_loaded(0);
                self.sync_workspaces_to_settings();
            }
            self.select_workspace(i);
            return;
        }
        let sessions = Self::initial_workspace_sessions(&path, self.conn.no_session);
        let worktree = (!crate::remote::is_remote(&path))
            .then(|| crate::git::worktree::info(std::path::Path::new(&path)))
            .flatten();
        self.conv.workspaces.push(Workspace {
            root_path: path,
            sessions,
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: Some(crate::settings::unix_now()),
            worktree,
        });
        let added = self.conv.workspaces.len() - 1;
        if !crate::remote::is_remote(&self.conv.workspaces[added].root_path) {
            // Its chats are listed: a folder that already has chats gets its first tabs from
            // them.
            self.layout_chats_loaded(added);
        }
        self.select_workspace(added);
        self.drop_scratch_workspace();
        self.sync_workspaces_to_settings();
        self.connect_remote_workspaces();
        let wi = self.conv.active_workspace;
        if self.is_daemon_workspace(wi) {
            self.remote_list_chats(wi);
        }
    }

    /// Start a chat that isn't about any project. It runs in a folder of its own
    /// ([`crate::app_dirs::general_chats_dir`]), shown as "General" in the sidebar.
    pub(crate) fn new_general_chat(&mut self) {
        let dir = crate::app_dirs::general_chats_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.notify_composer(format!("Could not create {}: {e}", dir.display()));
            return;
        }
        let path = dir.to_string_lossy().to_string();
        self.open_workspace_path(path.clone());
        if self.active_workspace().root_path != path {
            // Switching was blocked, e.g. by an unsaved file.
            return;
        }
        let session = self.active_session();
        if session.messages.is_empty() && session.session_file.is_none() {
            // Reuse the blank chat the workspace opened with.
            self.reveal_chat_view();
            self.conv.composer.focus_next_frame = true;
        } else {
            self.new_chat();
        }
    }

    /// Drops the hidden scratch workspace once a real one exists again. It stays (hidden) when
    /// it can't go yet, e.g. a scratch chat is still running or the switch was blocked.
    pub(crate) fn drop_scratch_workspace(&mut self) {
        if !self.conv.no_workspace || self.conv.active_workspace == 0 {
            return;
        }
        let len = self.conv.workspaces.len();
        self.conv.no_workspace = false;
        self.delete_workspace(0);
        if self.conv.workspaces.len() == len {
            self.conv.no_workspace = true;
        }
    }

    /// Mirrors the runtime workspace list (paths + fold state) into settings and saves,
    /// so sidebar projects survive a restart.
    pub(crate) fn sync_workspaces_to_settings(&mut self) {
        let skip = usize::from(self.conv.no_workspace);
        self.conv.settings.workspaces = self
            .conv
            .workspaces
            .iter()
            .skip(skip)
            .map(|w| crate::settings::WorkspaceEntry {
                root_path: w.root_path.clone(),
                folded: w.sidebar_folded,
                pinned: w.pinned.clone(),
                archived: w.archived.clone(),
                folded_groups: w.folded_groups.clone(),
                added_at: w.added_at,
            })
            .collect();
        // A removed project drops its pin, so re-adding it starts unpinned.
        let open: std::collections::HashSet<&str> = self
            .conv
            .workspaces
            .iter()
            .map(|w| w.root_path.as_str())
            .collect();
        self.conv
            .settings
            .pinned_projects
            .retain(|root| open.contains(root.as_str()));
        self.sync_active_session_to_settings();
        if let Err(e) = self.conv.settings.save() {
            self.run_state_mut(self.active_session_key()).stream_error =
                Some(format!("Save settings: {e}"));
        }
    }

    /// Attach an image currently stored in the OS clipboard (see [`clipboard_image_png`]).
    pub(crate) fn paste_clipboard_image(&mut self) -> bool {
        if self.no_project_open() {
            return false; // No composer to attach it to.
        }
        if self.conv.composer.pending_images.len() >= MAX_PENDING_IMAGES {
            self.notify_composer(format!("At most {MAX_PENDING_IMAGES} images per message"));
            return true;
        }

        let bytes = match clipboard_image_png() {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return false, // A normal text paste; let TextEdit handle it.
            Err(message) => {
                self.notify_composer(message);
                return true;
            }
        };
        self.conv
            .composer
            .pending_images
            .push(("image/png".to_string(), bytes));
        self.conv.composer.notice = None;
        true
    }

    pub(crate) fn remove_pending_image_at(&mut self, index: usize) {
        if index < self.conv.composer.pending_images.len() {
            self.conv.composer.pending_images.remove(index);
        }
    }

    /// Rename chat `key`, wherever it is: the open project may have changed since the rename
    /// began.
    pub(crate) fn rename_session(&mut self, key: super::SessionKey, new_title: String) {
        let title = new_title.trim().to_string();
        let super::SessionKey {
            workspace_idx: wi,
            session_idx: si,
        } = key;
        let exists = self
            .conv
            .workspaces
            .get(wi)
            .is_some_and(|ws| si < ws.sessions.len());
        if title.is_empty() || !exists {
            return;
        }
        if self
            .run_state(key)
            .is_some_and(|state| state.waiting_response)
        {
            return;
        }
        // The daemon renames a daemon-backed chat on its own copy, so its history needn't be here.
        if self.is_daemon_key(key) {
            self.remote_rename_chat(key, title);
            return;
        }
        // Saving writes the whole transcript: a chat that was never opened isn't loaded yet,
        // and saving it as it stands would replace its history with nothing.
        self.ensure_session_loaded(key);
        let workspace = &mut self.conv.workspaces[wi];
        let session = &mut workspace.sessions[si];
        if session.session_file.is_some() && !session.messages_loaded {
            self.conv.sidebar.notice =
                Some("Could not rename the chat: its history isn't loaded yet.".into());
            return;
        }
        session.title = title;
        if let Err(e) = session_store::save_session_messages(&workspace.root_path, session) {
            self.run_state_mut(key).stream_error = Some(format!("Rename chat: {e}"));
        }
    }

    /// Whether chat `key` can be exported now: its messages are loaded, or its file is on this
    /// computer. A remote chat that was never opened has to be opened first.
    pub(crate) fn chat_exportable(&self, key: super::SessionKey) -> bool {
        let session = self.session_by_key(key);
        session.messages_loaded || session.session_file.is_none() || !self.is_remote_key(key)
    }

    /// Chat `key` as Markdown: its title, then each message. A chat not loaded is read from its
    /// file, without opening it. `None` when it can't be exported now (`chat_exportable`).
    pub(crate) fn chat_markdown(&self, key: super::SessionKey) -> Option<String> {
        let session = self.session_by_key(key);
        let read;
        let messages = if session.messages_loaded || session.session_file.is_none() {
            &session.messages
        } else if self.is_remote_key(key) {
            return None;
        } else {
            let file = session.session_file.as_deref()?;
            read = session_store::load_session_messages_with_wire(file)?
                .0
                .messages;
            &read
        };
        let mut md = format!("# {}\n\n", session.title);
        for msg in messages {
            match msg.role {
                crate::model::MsgRole::User => {
                    md.push_str("## User\n\n");
                    if !msg.text.is_empty() {
                        md.push_str(&msg.text);
                        md.push_str("\n\n");
                    }
                }
                crate::model::MsgRole::Assistant => {
                    md.push_str("## Assistant\n\n");
                    for block in &msg.blocks {
                        match block {
                            crate::model::AssistantBlock::Thinking(t) if !t.trim().is_empty() => {
                                md.push_str("<details><summary>Thinking</summary>\n\n");
                                md.push_str(t);
                                md.push_str("\n\n</details>\n\n");
                            }
                            crate::model::AssistantBlock::Answer(t) if !t.trim().is_empty() => {
                                md.push_str(t);
                                md.push_str("\n\n");
                            }
                            crate::model::AssistantBlock::Tool { name, output, .. } => {
                                md.push_str(&format!("### Tool: {name}\n\n```\n{output}\n```\n\n"));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Some(md)
    }

    /// Export chat `key` as Markdown to a user-chosen path (the chat menus, History's included).
    pub(crate) fn export_chat_markdown(&mut self, key: super::SessionKey) {
        let Some(md) = self.chat_markdown(key) else {
            return;
        };
        let title = &self.session_by_key(key).title;
        let suggested = format!("{}.md", title.replace(['/', '\\', ':'], "-"));
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(&suggested)
            .add_filter("Markdown", &["md"])
            .save_file()
            && let Err(e) = crate::fsutil::save(&path, md.as_bytes())
        {
            self.conv.sidebar.notice = Some(format!("Export failed: {e}"));
        }
    }

    /// Delete chat `idx` of the active workspace, stopping it first. False when it is out of
    /// range.
    pub(crate) fn delete_session(&mut self, idx: usize) -> bool {
        let active_key = self.active_session_key();
        if idx >= self.active_workspace().sessions.len() {
            return false;
        }
        let deleting_last_session = self.active_workspace().sessions.len() == 1;
        let delete_key = self.session_key(active_key.workspace_idx, idx);
        let workspace_idx = active_key.workspace_idx;

        // Nothing may point at a deleted chat: it stops, its tab closes, ⌘⇧T forgets it
        // and its draft goes.
        let deleted_chat = self.tab_chat_ref(workspace_idx, idx);
        self.forget_chat_tab(workspace_idx, deleted_chat);
        if self.chat_is_busy(delete_key) {
            self.stop_agent_run(delete_key);
        }
        if delete_key == active_key {
            self.cancel_dictation();
            // The composer moves to the chat in front (or a neighbour), with that chat's draft.
            if !deleting_last_session {
                let n = self.active_workspace().sessions.len();
                let target = self
                    .current_chat_key()
                    .map(|key| key.session_idx)
                    .filter(|&si| si != idx)
                    .unwrap_or(if idx + 1 < n { idx + 1 } else { idx - 1 });
                self.swap_session_input(workspace_idx, target);
                self.active_workspace_mut().active = target;
            }
        }
        let session_file = self.active_workspace().sessions[idx].session_file.clone();
        let deleting_current_backend_session =
            session_file.as_deref() == self.flow.current_backend_session_file.as_deref();

        // Tear down any ACP subprocess bound to this session so it doesn't leak.
        let acp_key = self.acp_session_key(delete_key);
        let deleting_lead = crate::orchestrator::Role::of_session_key(&acp_key)
            == Some(crate::orchestrator::Role::Lead);
        self.acp.close(&acp_key);

        if let Some(session_file) = session_file
            .clone()
            .filter(|_| self.is_daemon_key(delete_key))
        {
            let root = self.active_workspace().root_path.clone();
            self.remote_delete_chat(&root, &session_file);
        } else if let Some(session_file) = session_file {
            if deleting_current_backend_session {
                self.flow.current_backend_session_file = None;
            }
            self.chat_watch.forget_deleted(session_file.clone());
            // Moving to the trash runs an external tool; keep it off the frame.
            self.spawn_chore("Could not delete the chat file", move || {
                delete_session_file_from_disk(Path::new(&session_file))
            });
        }

        let old_states = std::mem::take(&mut self.flow.sessions);
        self.active_workspace_mut().sessions.remove(idx);

        if deleting_last_session {
            let mut session = Self::blank_session("Chat 1");
            session.config = Some(crate::model::SessionConfig::from_provider(
                self.conv.settings.active_config(),
            ));
            self.active_workspace_mut().sessions.push(session);
            self.active_workspace_mut().active = 0;
            self.flow.sessions = old_states
                .into_iter()
                .filter_map(|(key, state)| {
                    if key.workspace_idx == workspace_idx {
                        None
                    } else {
                        Some((key, state))
                    }
                })
                .collect();
            self.flow.pending_session_idx = None;
            self.flow.pending_load_session_idx = None;
            if let Some(c) = self.conv.compaction.as_ref()
                && c.key.workspace_idx == workspace_idx
            {
                self.conv.compaction = None;
            }
            self.conv.composer.input.clear();
            self.conv.composer.pending_images.clear();
            self.conv.composer.pending_texts.clear();
            self.conv.composer.history_index = None;
            self.conv.composer.history_draft.clear();
        } else {
            if idx < self.active_workspace().active {
                self.active_workspace_mut().active -= 1;
            }

            self.flow.sessions = old_states
                .into_iter()
                .filter_map(|(mut key, state)| {
                    if key.workspace_idx != workspace_idx {
                        return Some((key, state));
                    }
                    if key.session_idx == idx {
                        return None;
                    }
                    if key.session_idx > idx {
                        key.session_idx -= 1;
                    }
                    Some((key, state))
                })
                .collect();

            if let Some(pending_idx) = self.flow.pending_session_idx {
                if idx == pending_idx {
                    self.flow.pending_session_idx = None;
                    self.flow.pending_load_session_idx = None;
                } else if idx < pending_idx {
                    let new_idx = pending_idx - 1;
                    self.flow.pending_session_idx = Some(new_idx);
                    self.flow.pending_load_session_idx = Some(new_idx);
                }
            }
            if self.active_workspace().active >= self.active_workspace().sessions.len() {
                let new_active = self.active_workspace().sessions.len().saturating_sub(1);
                self.active_workspace_mut().active = new_active;
            }
        }
        self.forget_gone_chat_transcripts();
        if deleting_lead && !self.is_daemon_key(delete_key) {
            self.cleanup_deleted_lead(&acp_key);
        }
        self.persist_active_session_selection();
        self.run_state_mut(self.active_session_key()).stream_error = None;
        true
    }

    /// Delete chat `key` (after its confirmation) in any worktree: one of the active worktree
    /// as [`Self::delete_session`] does, one of another worktree without switching to it.
    /// False when it is out of range.
    pub(crate) fn delete_chat(&mut self, key: super::SessionKey) -> bool {
        let (wi, si) = (key.workspace_idx, key.session_idx);
        if wi == self.conv.active_workspace {
            return self.delete_session(si);
        }
        let Some(session) = self
            .conv
            .workspaces
            .get(wi)
            .and_then(|ws| ws.sessions.get(si))
        else {
            return false;
        };
        let session_file = session.session_file.clone();
        // Nothing may point at a deleted chat: it stops, its tab closes, ⌘⇧T forgets it
        // and its draft goes.
        let chat = self.tab_chat_ref(wi, si);
        self.forget_chat_tab(wi, chat);
        if self.chat_is_busy(key) {
            self.stop_agent_run(key);
        }
        let acp_key = self.acp_session_key(key);
        let deleting_lead = crate::orchestrator::Role::of_session_key(&acp_key)
            == Some(crate::orchestrator::Role::Lead);
        self.acp.close(&acp_key);
        if let Some(file) = session_file.clone().filter(|_| self.is_daemon_key(key)) {
            let root = self.conv.workspaces[wi].root_path.clone();
            self.remote_delete_chat(&root, &file);
        } else if let Some(file) = session_file {
            if self.flow.current_backend_session_file.as_deref() == Some(file.as_str()) {
                self.flow.current_backend_session_file = None;
            }
            self.chat_watch.forget_deleted(file.clone());
            self.spawn_chore("Could not delete the chat file", move || {
                delete_session_file_from_disk(Path::new(&file))
            });
        }
        // A worktree always lists a chat: a blank one takes the last one's place.
        if self.conv.workspaces[wi].sessions.len() == 1 {
            let mut blank = Self::blank_session("Chat 1");
            blank.config = Some(crate::model::SessionConfig::from_provider(
                self.conv.settings.active_config(),
            ));
            self.conv.workspaces[wi].sessions.push(blank);
        }
        self.remove_session_row(wi, si);
        let ws = &mut self.conv.workspaces[wi];
        ws.active = ws.active.min(ws.sessions.len() - 1);
        if deleting_lead && !self.is_daemon_key(key) {
            self.cleanup_deleted_lead(&acp_key);
        }
        true
    }

    /// Removes a workspace from the sidebar unless one of its chats is running; see
    /// [`OxiApp::drop_workspace`]. The removal prompt's OK uses
    /// [`OxiApp::remove_workspace`], which stops them first.
    pub(crate) fn delete_workspace(&mut self, wi: usize) {
        if self.is_scratch_workspace(wi) || wi >= self.conv.workspaces.len() {
            return;
        }
        let running = (0..self.conv.workspaces[wi].sessions.len()).any(|si| {
            self.run_state(self.session_key(wi, si))
                .is_some_and(|state| state.waiting_response)
        });
        if running {
            return;
        }
        self.drop_workspace(wi);
    }

    /// Removes a workspace from the sidebar. Its chats' session files stay (they'll reappear if
    /// it's re-added); its layout and side folder go (`workspace_removal.rs`). Removing the
    /// shown one shows the most recently visited one left; removing the last one swaps in the
    /// hidden scratch workspace (see `no_workspace`).
    pub(crate) fn drop_workspace(&mut self, wi: usize) {
        if self.is_scratch_workspace(wi) || wi >= self.conv.workspaces.len() {
            return;
        }
        let deleting_active = wi == self.conv.active_workspace;
        if deleting_active {
            self.cancel_dictation();
            let active = self.active_workspace().active;
            let session_file = self.active_workspace().sessions[active]
                .session_file
                .clone();
            if session_file.as_deref() == self.flow.current_backend_session_file.as_deref() {
                self.flow.current_backend_session_file = None;
            }
        }

        if self.conv.workspaces.len() == 1 {
            self.conv.workspaces.push(Self::scratch_workspace());
            self.conv.no_workspace = true;
        }
        // The assistant's model is its own: neither it nor a project's may follow to the other.
        let from_assistant = self.is_assistant_workspace(wi);
        let removed = self.conv.workspaces.remove(wi);
        self.confirm_after_workspace_removed(wi);
        if crate::remote::is_remote(&removed.root_path) {
            self.remote
                .dismissed_roots
                .insert(removed.root_path.clone());
        }
        self.end_waiting_terminals(Path::new(&removed.root_path));
        // Its open files go with it, unsaved ones included (the removal prompt lists those).
        self.conv.editor.parked_documents.remove(&removed.root_path);

        self.flow.sessions = std::mem::take(&mut self.flow.sessions)
            .into_iter()
            .filter_map(|(mut key, state)| {
                if key.workspace_idx == wi {
                    return None;
                }
                if key.workspace_idx > wi {
                    key.workspace_idx -= 1;
                }
                Some((key, state))
            })
            .collect();

        if self.conv.active_workspace > wi {
            self.conv.active_workspace -= 1;
        } else if deleting_active {
            self.conv.active_workspace = self.workspace_after_removal();
            self.keep_project_config_from(from_assistant, self.conv.active_workspace);
            self.flow.pending_session_idx = None;
            self.flow.pending_load_session_idx = None;
            let new_si = self.active_workspace().active;
            self.conv.composer.input =
                std::mem::take(&mut self.active_workspace_mut().sessions[new_si].input_text);
            self.conv.composer.pending_images =
                std::mem::take(&mut self.active_workspace_mut().sessions[new_si].pending_images);
            self.conv.composer.pending_texts =
                std::mem::take(&mut self.active_workspace_mut().sessions[new_si].pending_texts);
            self.conv.composer.history_index = None;
            self.conv.composer.history_draft.clear();
            let new_root = self.active_workspace().root_path.clone();
            self.conv.editor.leave_removed_worktree(&new_root);
            self.ensure_active_session_loaded();
            self.restore_active_session_config();
            self.refresh_git_cwd();
        }
        // History's per-row cache is keyed by workspace index, which shifted.
        self.conv.history.search_cache.clear();
        self.forget_gone_chat_transcripts();
        self.forget_removed_layouts();
        self.forget_workspace_state(&removed);

        self.sync_workspaces_to_settings();
    }
}

/// The image in the OS clipboard as PNG bytes; `None` when it holds no image. egui's paste event
/// carries text only, so bitmap formats (notably Windows screenshots / Snipping Tool) are read
/// explicitly and encoded into the same PNG byte format used by normal attachments.
pub(crate) fn clipboard_image_png() -> Result<Option<Vec<u8>>, String> {
    // Keep the Clipboard value scoped to this operation. On Windows the clipboard is a
    // process-global lock and retaining it can interfere with egui's normal text paste.
    let Some(image) = (|| {
        let mut clipboard = arboard::Clipboard::new().ok()?;
        clipboard.get_image().ok()
    })() else {
        return Ok(None);
    };
    if image.width == 0 || image.height == 0 {
        return Ok(None);
    }
    let Some(expected_len) = image
        .width
        .checked_mul(image.height)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return Err("Clipboard image dimensions are too large".to_string());
    };
    if image.bytes.len() != expected_len {
        return Err("Clipboard returned invalid image data".to_string());
    }
    let (Ok(width), Ok(height)) = (u32::try_from(image.width), u32::try_from(image.height)) else {
        return Err("Clipboard image dimensions are too large".to_string());
    };
    let Some(rgba) = image::RgbaImage::from_raw(width, height, image.bytes.into_owned()) else {
        return Err("Could not decode clipboard image".to_string());
    };
    let mut png = std::io::Cursor::new(Vec::new());
    if image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut png, image::ImageFormat::Png)
        .is_err()
    {
        return Err("Could not encode clipboard image".to_string());
    }
    let bytes = png.into_inner();
    if bytes.len() > MAX_IMAGE_ATTACHMENT_BYTES {
        return Err(format!(
            "Clipboard image too large (max {} MB)",
            MAX_IMAGE_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod rename_tests {
    use super::super::state::Workspace;
    use super::OxiApp;
    use crate::model::ChatMessage;

    #[test]
    fn renaming_a_chat_that_was_never_opened_keeps_its_saved_history() {
        crate::secrets::use_mock_store();
        let dir =
            std::env::temp_dir().join(format!("oxi-rename-unopened-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.to_string_lossy().into_owned();
        let mut app = OxiApp::new();
        app.conv.workspaces = vec![Workspace {
            root_path: root.clone(),
            sessions: ["Open", "Unopened"]
                .iter()
                .map(|t| OxiApp::blank_session(*t))
                .collect(),
            active: 0,
            sidebar_folded: false,
            pinned: vec![],
            archived: Vec::new(),
            folded_groups: vec![],
            added_at: None,
            worktree: None,
        }];
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        app.flow.sessions.clear();
        let session = &mut app.conv.workspaces[0].sessions[1];
        session.messages.push(ChatMessage::user("keep me", &[]));
        crate::session_store::save_session_messages(&root, session).unwrap();
        // As listed at startup: known on disk, history not read yet.
        session.messages.clear();
        session.messages_loaded = false;
        let file = session.session_file.clone().unwrap();

        let key = app.session_key(0, 1);
        app.rename_session(key, "Renamed".into());

        assert_eq!(app.conv.workspaces[0].sessions[1].title, "Renamed");
        let saved = crate::session_store::load_session_messages(&file).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].text, "keep me");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
