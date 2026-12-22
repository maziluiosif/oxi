//! Closing chat tabs: a chat tab is a chat being worked on, so closing it stops the chat
//! and archives it, asking first when it is busy. ⌘⇧T brings the last closed chat back where it
//! was. The rules are the layout module's (`Command::Close`, `Command::Reopen`); this is the app
//! carrying out the effects they return.
//!
//! A worktree whose last chat tab closed has no current chat: [`OxiApp::current_chat_key`]
//! is `None` and the centre shows the landing view (`landing.rs`). The row cache
//! (`Workspace.active`) keeps pointing at a real row, so indexing never fails; code that acts on
//! "the chat in front" asks `current_chat_key` instead.

use std::collections::HashMap;
use std::io::{Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::layout::{Busy, ChatRef, Command, Confirm, ConfirmItem, DocRef, Effect};
use super::{OxiApp, SessionKey};

/// What closing keeps track of between frames.
#[derive(Default)]
pub(crate) struct Closing {
    /// Chats archived here whose archive time waits for their stop to finish, so what the stop
    /// still writes doesn't look newer than the archiving.
    archiving: Vec<PathBuf>,
    /// Archived chats' session files as last looked at, to tell a new user message from
    /// another client, which brings the chat back, apart from a rename or a late turn record.
    user_messages: HashMap<PathBuf, LastLook>,
}

/// How much of a session file's end is kept to find, later, where the new part starts.
const END_BYTES: u64 = 512;

/// A session file as it was when last looked at.
#[derive(Clone)]
struct LastLook {
    modified: SystemTime,
    /// Its last bytes. Saves rewrite the file with the same lines, so what was added since
    /// follows them; a rename only changes a line near the top.
    end: Vec<u8>,
    /// When a user message was first seen added since, Unix seconds.
    user_message_at: Option<u64>,
}

impl Closing {
    /// When archived chat `file` was first seen with a new user message.
    pub(crate) fn user_message_at(&self, file: &Path) -> Option<u64> {
        self.user_messages.get(file)?.user_message_at
    }
}

impl OxiApp {
    /// The chat in front of the active worktree: its focused group's active tab if that is
    /// a chat, else its most recently focused chat tab. `None` when the worktree has no chat tab
    /// (the landing view): there is no composer, and actions on "the current chat" do nothing.
    /// Before the worktree's chat list has loaded, the chat its row cache points at.
    pub(crate) fn current_chat_key(&self) -> Option<SessionKey> {
        if self.no_project_open() {
            return None;
        }
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        if !self.layouts.is_loaded(&root) {
            return Some(self.active_session_key());
        }
        let chat = self.layouts.store.current_chat(&root)?;
        let si = self.session_of_chat(wi, chat)?;
        Some(self.session_key(wi, si))
    }

    /// ⌘W with no document in front: closes the active worktree's current chat's tab.
    pub(crate) fn close_current_chat_tab(&mut self) {
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        let Some(layout) = self.layouts.store.layout(&root) else {
            return;
        };
        let Some(chat) = self.layouts.store.current_chat(&root) else {
            return;
        };
        if let Some(tab) = layout.find(&super::layout::TabKey::Chat(chat.clone())) {
            self.request_close_tab(tab);
        }
    }

    /// ⌘⇧T: brings back the active worktree's last closed tab where it was, unarchiving a chat.
    pub(crate) fn reopen_closed_tab(&mut self) {
        let wi = self.conv.active_workspace;
        if !self.layouts.is_loaded(&self.layout_root(wi)) {
            return;
        }
        self.apply_layout(wi, Command::Reopen);
        self.follow_layout();
    }

    /// A chat row's ✕ or "Archive chat": closes the chat's tab, in any worktree. A chat with no
    /// tab (its worktree's tabs not loaded yet) is archived as before tabs.
    pub(crate) fn close_chat_row(&mut self, wi: usize, si: usize) {
        let chat = self.tab_chat_ref(wi, si);
        let tab = self
            .layouts
            .store
            .layout(&self.layout_root(wi))
            .and_then(|layout| layout.find(&super::layout::TabKey::Chat(chat)));
        if let Some(tab) = tab {
            // The strip's close path; another worktree's tab goes to `close_tabs` directly.
            if wi == self.conv.active_workspace {
                self.request_close_tab(tab);
            } else {
                self.close_tabs(wi, Command::close(tab));
            }
            return;
        }
        let Some(file) = self.conv.workspaces[wi].sessions[si].session_file.clone() else {
            return;
        };
        let ws = &mut self.conv.workspaces[wi];
        if !ws.archived.contains(&file) {
            ws.pinned.retain(|f| f != &file);
            ws.archived.push(file);
            self.sync_workspaces_to_settings();
            self.layout_chats_changed(wi);
        }
    }

    /// Brings archived chat `key` back as a tab at the end of its worktree's active group: a
    /// message sent to it from any path, or "Unarchive chat".
    pub(crate) fn unarchive_chat(&mut self, key: SessionKey) {
        let wi = key.workspace_idx;
        let Some(file) = self.session_by_key(key).session_file.clone() else {
            return;
        };
        if !self.conv.workspaces[wi].archived.contains(&file) {
            return;
        }
        if self.layouts.is_loaded(&self.layout_root(wi)) {
            // Opening the tab unarchives the chat (`UnarchiveChat`).
            self.open_chat_tab(wi, key.session_idx, super::layout::Place::Active);
        } else {
            self.conv.workspaces[wi].archived.retain(|f| f != &file);
            self.layouts
                .meta
                .archived_at
                .remove(std::path::Path::new(&file));
            self.chat_unarchived(std::path::Path::new(&file));
            self.sync_workspaces_to_settings();
        }
    }

    /// Carries out a layout effect other than archiving and unarchiving. Terminal and document
    /// effects belong to the tickets that add those tabs.
    pub(super) fn carry_out_chat_effect(&mut self, wi: usize, effect: &Effect) {
        match effect {
            Effect::StopAgent(chat) => {
                let owned = match chat {
                    ChatRef::SessionFile(file) => self.stop_owned_chat(&file.to_string_lossy()),
                    ChatRef::InMemory(_) => false,
                };
                if !owned && let Some(key) = self.chat_key_in(wi, chat) {
                    self.stop_agent_run(key);
                }
            }
            Effect::KillBackgroundTools(chat) => {
                if let Some(key) = self.chat_key_in(wi, chat) {
                    if self.is_daemon_key(key) {
                        self.stop_agent_run(key);
                    } else {
                        let acp_key = self.acp_session_key(key);
                        self.acp.stop(&acp_key);
                    }
                }
            }
            Effect::StashComposer(chat) => {
                if let Some(si) = self.session_of_chat(wi, chat) {
                    self.stash_chat_composer(wi, si);
                }
            }
            Effect::DeleteChatDraft(chat) => {
                if let Some(si) = self.session_of_chat(wi, chat) {
                    self.drop_chat_draft(wi, si);
                }
            }
            Effect::DropNewChat(chat) => {
                if let Some(si) = self.session_of_chat(wi, chat) {
                    self.drop_new_chat(wi, si);
                }
            }
            _ => {}
        }
    }

    /// The close question's title, body, note and button, for chats (Close or a bulk close)
    /// and for bulk closes of any tabs. Terminals alone keep their own wording (`confirm.rs`).
    pub(super) fn close_confirm_texts(
        &self,
        wi: usize,
        confirm: &Confirm,
    ) -> (String, String, Option<String>, String) {
        let title_of = |chat: &ChatRef| {
            self.chat_key_in(wi, chat).map_or_else(
                || "A chat".to_string(),
                |key| {
                    let title = &self.session_by_key(key).title;
                    format!(
                        "\u{201c}{}\u{201d}",
                        crate::theme::sidebar_session_title_display(title)
                    )
                },
            )
        };
        let root = self.layout_root(wi);
        let lines: Vec<String> = confirm
            .items
            .iter()
            .map(|item| match item {
                ConfirmItem::BusyChat { chat, busy } => {
                    let what = match busy {
                        Busy::Working => "is working",
                        Busy::NeedsYou => "is waiting for your answer",
                        Busy::Monitoring => "is running background commands",
                    };
                    format!("{} {what}", title_of(chat))
                }
                ConfirmItem::OwnedChat { lead, chat } => {
                    format!(
                        "{}, started by {}, is running",
                        title_of(chat),
                        title_of(lead)
                    )
                }
                ConfirmItem::UnsavedDocument(DocRef::Path(path)) => format!(
                    "{} has unsaved changes",
                    path.strip_prefix(&root).unwrap_or(path).display()
                ),
                ConfirmItem::UnsavedDocument(DocRef::Untitled(n)) => {
                    format!(
                        "{} has unsaved changes",
                        super::file_explorer::untitled_name(*n)
                    )
                }
                ConfirmItem::RunningTerminal(_) => "A terminal is running a program".to_string(),
            })
            .collect();
        let unsaved = confirm
            .items
            .iter()
            .filter(|item| matches!(item, ConfirmItem::UnsavedDocument(_)))
            .count();
        let loses = match (unsaved, confirm.items.len() - unsaved) {
            (0, _) => "stops what is still running",
            (_, 0) => "drops unsaved changes",
            _ => "stops what is still running and drops unsaved changes",
        };
        let body = match lines.as_slice() {
            [line] if unsaved == 1 => format!("{line}. Closing drops them."),
            [line] => format!("{line}. Closing stops it."),
            lines => format!(
                "Closing {loses}:\n{}",
                lines
                    .iter()
                    .map(|line| format!("\u{2022} {line}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        };
        let bulk = !matches!(confirm.then, Command::Close { .. });
        let chats = confirm.items.iter().any(|item| {
            matches!(
                item,
                ConfirmItem::BusyChat { .. } | ConfirmItem::OwnedChat { .. }
            )
        });
        let title = match confirm.archives.len() {
            n if n > 1 => format!("Close {n} chats?"),
            _ if bulk => "Close tabs?".to_string(),
            1 => "Close chat?".to_string(),
            _ if chats => "Close chat?".to_string(),
            _ => "Close tab?".to_string(),
        };
        let reopen = super::commands::shortcut_label(
            eframe::egui::Modifiers::COMMAND.plus(eframe::egui::Modifiers::SHIFT),
            eframe::egui::Key::T,
        );
        let note = (!confirm.archives.is_empty())
            .then(|| format!("Closed chats move to History; {reopen} reopens the last one."));
        (title, body, note, "Close".to_string())
    }

    /// The row of workspace `wi` showing `chat`, or of any workspace (an owned chat may run in
    /// its own work tree).
    fn chat_key_in(&self, wi: usize, chat: &ChatRef) -> Option<SessionKey> {
        match self.session_of_chat(wi, chat) {
            Some(si) => Some(self.session_key(wi, si)),
            None => self.chat_key_anywhere(chat),
        }
    }

    /// Moves chat `si`'s unsent text and attachments to the stash, so closing loses nothing
    /// typed. An empty composer is discarded.
    fn stash_chat_composer(&mut self, wi: usize, si: usize) {
        let draft = if self.active_session_key() == self.session_key(wi, si) {
            self.take_composer_payload()
        } else {
            let session = &mut self.conv.workspaces[wi].sessions[si];
            super::compaction::QueuedSend {
                text: std::mem::take(&mut session.input_text).trim().to_string(),
                images: std::mem::take(&mut session.pending_images),
                texts: std::mem::take(&mut session.pending_texts),
            }
        };
        if !draft.text.is_empty() || !draft.images.is_empty() || !draft.texts.is_empty() {
            self.stash_draft(draft);
        }
    }

    /// Drops deleted chat `si`'s unsent text and attachments.
    fn drop_chat_draft(&mut self, wi: usize, si: usize) {
        if self.active_session_key() == self.session_key(wi, si) {
            self.take_composer_payload();
        } else {
            let session = &mut self.conv.workspaces[wi].sessions[si];
            session.input_text.clear();
            session.pending_images.clear();
            session.pending_texts.clear();
        }
    }

    /// Forgets closed chat `si`, which was never sent: it has no file to archive. The row cache
    /// moves off it first, the way a chat switch does. A workspace's only row stays, as the
    /// blank chat its landing view sits on.
    fn drop_new_chat(&mut self, wi: usize, si: usize) {
        let ws = &self.conv.workspaces[wi];
        if ws.sessions.len() == 1 {
            return;
        }
        if wi == self.conv.active_workspace && si == ws.active {
            let other = usize::from(si == 0);
            match self.current_chat_key() {
                Some(current) if current.session_idx != si => {
                    self.select_session_in_workspace(wi, current.session_idx);
                }
                // No chat in front: point the cache at another row without opening it.
                _ => {
                    self.swap_session_input(wi, other);
                    self.conv.workspaces[wi].active = other;
                }
            }
        }
        self.remove_session_row(wi, si);
        let ws = &mut self.conv.workspaces[wi];
        ws.active = ws.active.min(ws.sessions.len() - 1);
    }

    /// An `ArchiveChat` effect: the chat is archived now, so no refresh can bring its tab back;
    /// its archive time is recorded once its stop has finished. A pending title for it is
    /// dropped, since writing it later would touch the file.
    pub(super) fn chat_archived(&mut self, file: PathBuf) {
        let file_str = file.to_string_lossy();
        self.conv.title_gen.retain(|(_, f, _, _)| *f != file_str);
        if !self.layouts.closing.archiving.contains(&file) {
            self.layouts.closing.archiving.push(file);
        }
    }

    /// An `UnarchiveChat` effect: forgets what closing kept about the chat.
    pub(super) fn chat_unarchived(&mut self, file: &Path) {
        self.layouts.closing.archiving.retain(|f| f != file);
        self.layouts.closing.user_messages.remove(file);
    }

    /// Records the archive time of each chat archived here whose stop has finished: it no
    /// longer runs. Late writes of the stop then come before the archive time, so they don't
    /// bring the chat back.
    pub(crate) fn settle_archive_times(&mut self) {
        if self.layouts.closing.archiving.is_empty() {
            return;
        }
        let now = super::layouts::unix_secs(SystemTime::now());
        let pending = std::mem::take(&mut self.layouts.closing.archiving);
        for file in pending {
            let chat = ChatRef::SessionFile(file.clone());
            if self
                .chat_key_anywhere(&chat)
                .is_some_and(|key| self.chat_runs(key))
            {
                self.layouts.closing.archiving.push(file);
                continue;
            }
            // What the file holds now is what was there when it was archived.
            let look = local_file_look(&file);
            match look {
                Some(look) => self
                    .layouts
                    .closing
                    .user_messages
                    .insert(file.clone(), look),
                None => self.layouts.closing.user_messages.remove(&file),
            };
            self.layouts.meta.archived_at.insert(file, now);
            self.layouts.changed();
        }
    }

    /// On a session-list refresh of worktree `wi`: looks again at the session files of chats
    /// archived here. One that grew a user message since the last look dates it with the file's
    /// mtime; reconcile then brings the chat back if that is after its archive time. Only
    /// what was added at the end is read, and only when the file changed. A chat archived in an
    /// earlier run is first looked at here, so what another client added meanwhile goes unseen.
    pub(crate) fn date_user_messages(&mut self, wi: usize) {
        let ws = &self.conv.workspaces[wi];
        if crate::remote::is_remote(&ws.root_path) {
            return;
        }
        let files: Vec<PathBuf> = ws
            .archived
            .iter()
            .map(PathBuf::from)
            .filter(|file| self.layouts.meta.archived_at.contains_key(file))
            .collect();
        let looks = &mut self.layouts.closing.user_messages;
        looks.retain(|file, _| self.layouts.meta.archived_at.contains_key(file));
        for file in files {
            let Some(now) = local_file_look(&file) else {
                continue;
            };
            let Some(before) = looks.get(&file) else {
                looks.insert(file, now);
                continue;
            };
            if now.modified == before.modified {
                continue;
            }
            let user_message_at = if user_message_added(&file, &before.end) {
                Some(super::layouts::unix_secs(now.modified))
            } else {
                before.user_message_at
            };
            looks.insert(
                file,
                LastLook {
                    user_message_at,
                    ..now
                },
            );
        }
    }

    /// Whether the chat at `key` is still doing something a stop ends: a turn, a compaction,
    /// subagents or background commands.
    fn chat_runs(&self, key: SessionKey) -> bool {
        self.chat_is_busy(key) || self.session_row_is_running(key.workspace_idx, key.session_idx)
    }

    /// The row showing `chat`, in any workspace.
    pub(super) fn chat_key_anywhere(&self, chat: &ChatRef) -> Option<SessionKey> {
        (0..self.conv.workspaces.len()).find_map(|wi| {
            self.session_of_chat(wi, chat)
                .map(|si| self.session_key(wi, si))
        })
    }
}

/// A local session file's mtime and last bytes.
fn local_file_look(file: &Path) -> Option<LastLook> {
    if crate::remote::is_remote(&file.to_string_lossy()) {
        return None;
    }
    let mut f = std::fs::File::open(file).ok()?;
    let meta = f.metadata().ok()?;
    f.seek(std::io::SeekFrom::Start(
        meta.len().saturating_sub(END_BYTES),
    ))
    .ok()?;
    let mut end = Vec::new();
    f.read_to_end(&mut end).ok()?;
    Some(LastLook {
        modified: meta.modified().ok()?,
        end,
        user_message_at: None,
    })
}

/// Whether session file `file` holds a user message after `old_end`, its end when last looked
/// at. A file whose old end is gone was rewritten (compacted): nothing counts as added.
/// Summaries and the reports oxi delivers to a lead don't count.
fn user_message_added(file: &Path, old_end: &[u8]) -> bool {
    let Ok(content) = std::fs::read(file) else {
        return false;
    };
    let added = if old_end.is_empty() {
        &content[..]
    } else {
        match memchr::memmem::rfind(&content, old_end) {
            Some(at) => &content[at + old_end.len()..],
            None => return false,
        }
    };
    let mut lines = added.split(|b| *b == b'\n');
    // An old end cut mid-line leaves that line's tail first.
    if old_end.last().is_some_and(|b| *b != b'\n') {
        lines.next();
    }
    lines.any(|line| {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line.trim_ascii()) else {
            return false;
        };
        let message = &value["message"];
        if value["type"] != "message"
            || message["role"] != "user"
            || message["summary"].as_bool() == Some(true)
        {
            return false;
        }
        let text = match &message["content"] {
            serde_json::Value::String(text) => text.as_str(),
            serde_json::Value::Array(parts) => parts
                .iter()
                .find_map(|p| p["text"].as_str())
                .unwrap_or_default(),
            _ => "",
        };
        !crate::delegation::is_report_message(text) && !crate::orchestrator::is_worker_report(text)
    })
}

#[cfg(test)]
mod tests;
