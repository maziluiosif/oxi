//! Chats whose work tree is gone (merged, discarded or deleted). They are listed under the
//! project the work tree was made from (see `session_store::removed_worktrees`), closed until
//! opened from History, a task or a link. The next message would run in the project's own folder,
//! so it goes out only once the user agreed to that.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText, Ui};

use super::layout::{ChatRef, TabKey};
use super::state::ConfirmAction;
use super::{OxiApp, SessionKey};
use crate::session_store;
use crate::theme::*;

impl OxiApp {
    /// Note which chats of workspace `wi` ran in a work tree that is gone, and archive those
    /// without a tab: a project can get dozens of them at once. Opening one gives it its tab
    /// back, which is saved, so it stays open. Called when the chat list changed.
    pub(super) fn settle_removed_worktree_chats(&mut self, wi: usize) {
        let root = self.conv.workspaces[wi].root_path.clone();
        if !crate::remote::is_remote(&root) {
            let own = session_store::workspace_session_dir(&root);
            for session in &self.conv.workspaces[wi].sessions {
                let Some(file) = &session.session_file else {
                    continue;
                };
                if Path::new(file).parent() == Some(own.as_path()) {
                    continue;
                }
                if let Some(gone) = session_store::removed_worktree_of(file) {
                    let agreed = self
                        .conv
                        .removed_worktree_chats
                        .entry(file.clone())
                        .or_default();
                    *agreed |= gone.continued;
                }
            }
        }
        let layout = self.layouts.store.layout(&self.layout_root(wi));
        let ws = &self.conv.workspaces[wi];
        let closed: Vec<String> = ws
            .sessions
            .iter()
            .filter_map(|s| s.session_file.as_ref())
            .filter(|file| {
                self.conv.removed_worktree_chats.contains_key(*file)
                    && !ws.archived.contains(file)
                    && !layout.is_some_and(|layout| {
                        let chat = ChatRef::SessionFile(PathBuf::from(file));
                        layout.find(&TabKey::Chat(chat)).is_some()
                    })
            })
            .cloned()
            .collect();
        self.conv.workspaces[wi].archived.extend(closed);
    }

    /// Whether the chat at `key` ran in a work tree that is gone, and the user has not agreed yet
    /// to go on in the project's folder.
    pub(super) fn needs_folder_consent(&self, key: SessionKey) -> bool {
        self.session_by_key(key)
            .session_file
            .as_ref()
            .is_some_and(|file| self.conv.removed_worktree_chats.get(file) == Some(&false))
    }

    /// [`Self::needs_folder_consent`], saying so in the chat: for messages the user is not
    /// writing in its composer right now (Retry, its queue).
    pub(super) fn held_for_folder_consent(&mut self, key: SessionKey) -> bool {
        let held = self.needs_folder_consent(key);
        if held {
            self.notify_chat(
                key,
                "Not sent: first choose above to go on in the project's folder.",
            );
        }
        held
    }

    /// The user agreed that the chat at `key` goes on in its project's folder.
    pub(super) fn agree_to_project_folder(&mut self, key: SessionKey) {
        let Some(file) = self.session_by_key(key).session_file.clone() else {
            return;
        };
        // A server is told with the next message (`continue_in`), and remembers it then.
        if !self.is_remote_key(key)
            && let Err(e) = session_store::continue_in_project(&file)
        {
            log::warn!("Could not save where {file} goes on: {e}");
        }
        self.conv.removed_worktree_chats.insert(file, true);
    }

    /// Where a message to the chat at `key` runs: the project's folder and its branch.
    pub(super) fn project_folder_label(&self, wi: usize) -> String {
        let root = &self.conv.workspaces[wi].root_path;
        let folder = if crate::remote::is_remote(root) {
            root.clone()
        } else {
            crate::agent::acp::cli_manage::shorten_home_path(Path::new(root))
        };
        match self.sidebar_branch_label(wi) {
            branch if branch.is_empty() || branch == "Checkout" => folder,
            branch => format!("{folder} (branch {branch})"),
        }
    }

    /// Above the composer of a chat whose work tree is gone, until the user agrees: where the
    /// next message would run.
    pub(super) fn render_removed_worktree_bar(&mut self, ui: &mut Ui, key: SessionKey) {
        if !self.needs_folder_consent(key) {
            return;
        }
        let folder = self.project_folder_label(key.workspace_idx);
        let mut agreed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new(ICON_INFO)
                    .font(egui::FontId::new(FS_TINY, icon_font()))
                    .color(c_warning_fg()),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                agreed = crate::ui::chrome::mini_button(ui, "Continue in project")
                    .on_hover_text(format!("The agent will work directly in {folder}"))
                    .clicked();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let text =
                        format!("This chat's work tree was removed. It can go on in {folder}.");
                    ui.add(
                        egui::Label::new(RichText::new(&text).size(FS_SMALL).color(c_text_muted()))
                            .truncate()
                            .selectable(false),
                    )
                    .on_hover_text(&text);
                });
            });
        });
        if agreed {
            self.agree_to_project_folder(key);
        }
    }

    /// The dialog's title, text, note and button for [`ConfirmAction::ContinueInProject`].
    pub(super) fn continue_in_project_texts(
        &self,
        wi: usize,
    ) -> (String, String, Option<String>, String) {
        (
            "Continue in the project's folder?".into(),
            format!(
                "The work tree this chat worked in was merged or removed. The agent will now work \
                 directly in {}, not in a copy of its own.",
                self.project_folder_label(wi)
            ),
            None,
            "Continue and send".into(),
        )
    }

    pub(super) fn ask_to_continue_in_project(&mut self, key: SessionKey) {
        self.request_confirm(ConfirmAction::ContinueInProject {
            wi: key.workspace_idx,
            si: key.session_idx,
        });
    }

    /// Drop work tree workspace `wi`, whose folder is gone, unless a chat in it still runs. Its
    /// chats are then listed under its project; the one in front stays in front there.
    pub(super) fn drop_removed_worktree(&mut self, wi: usize) {
        let ws = &self.conv.workspaces[wi];
        let root = ws.root_path.clone();
        if let Some(info) = &ws.worktree
            && session_store::project_of_removed(Path::new(&root)).is_none()
        {
            // Removed by hand, and made before oxi noted where its chats belong.
            session_store::keep_chats_of(Path::new(&root), &info.main_root);
        }
        let front = (wi == self.conv.active_workspace)
            .then(|| self.current_chat_key())
            .flatten()
            .and_then(|key| self.session_by_key(key).session_file.clone());
        self.delete_workspace(wi);
        if self.conv.workspaces.iter().any(|w| w.root_path == root) {
            return;
        }
        let Some(project) = session_store::project_of_removed(Path::new(&root)) else {
            return;
        };
        self.list_chats_again(&project);
        if let Some(file) = front
            && self.workspace_of_folder(&project).is_some()
        {
            self.open_chat_in(&file, Some(&root));
        }
    }

    fn workspace_of_folder(&self, folder: &Path) -> Option<usize> {
        let canonical = |path: &Path| path.canonicalize().ok();
        let wanted = canonical(folder)?;
        self.conv.workspaces.iter().position(|ws| {
            !crate::remote::is_remote(&ws.root_path)
                && canonical(Path::new(&ws.root_path)).as_ref() == Some(&wanted)
        })
    }

    /// The chats listed for the project at `folder` changed: a work tree of it is gone.
    pub(super) fn list_chats_again(&mut self, folder: &Path) {
        let Some(wi) = self.workspace_of_folder(folder) else {
            return;
        };
        if self.local_daemon_connected() {
            self.remote_list_chats(wi);
        } else {
            self.chat_watch.look_again();
        }
    }

    /// The chats of removed work trees that workspace `wi` should list, by file. Not those another
    /// workspace still has: a work tree with unsaved work stays until the user removes it.
    pub(super) fn removed_worktree_files_of(&self, wi: usize) -> Vec<String> {
        let elsewhere: HashSet<&str> = self
            .conv
            .workspaces
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != wi)
            .flat_map(|(_, ws)| ws.sessions.iter().filter_map(|s| s.session_file.as_deref()))
            .collect();
        session_store::removed_worktree_files(Path::new(&self.conv.workspaces[wi].root_path))
            .into_iter()
            .map(|file| file.to_string_lossy().into_owned())
            .filter(|file| !elsewhere.contains(file.as_str()))
            .collect()
    }
}

/// Take the chats of a work tree that is gone but still has a workspace out of its project's
/// list: they are shown once, and the workspace is dropped when nothing unsaved is in it.
pub(super) fn list_chats_once(workspaces: &mut [super::state::Workspace]) {
    let own: HashSet<String> = workspaces
        .iter()
        .filter(|ws| !crate::remote::is_remote(&ws.root_path))
        .flat_map(|ws| {
            let dir = session_store::workspace_session_dir(&ws.root_path);
            let files = ws.sessions.iter().filter_map(|s| s.session_file.clone());
            files.filter(move |file| Path::new(file).parent() == Some(dir.as_path()))
        })
        .collect();
    for ws in workspaces {
        let dir = session_store::workspace_session_dir(&ws.root_path);
        ws.sessions.retain(|s| {
            s.session_file.as_ref().is_none_or(|file| {
                Path::new(file).parent() == Some(dir.as_path()) || !own.contains(file)
            })
        });
        if ws.sessions.is_empty() {
            ws.sessions.push(OxiApp::blank_session("New chat"));
        }
    }
}

#[cfg(test)]
mod tests;
