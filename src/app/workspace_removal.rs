//! Removing a worktree or project from oxi. The prompt lists its unsaved buffers and names the
//! chats and terminal programs removing it stops. OK stops them and removes the workspace. Its
//! side folder (drafts, scrollback) and its entry in `layout.json` are deleted, and if it was
//! shown, the most recently visited remaining worktree comes to the front. Its session files
//! stay as they are; History lists chats only from worktrees still in oxi.
//!
//! A worktree whose folder vanished outside oxi while oxi runs is removed the same way, unless it
//! holds unsaved work (`OxiApp::drop_vanished_worktrees`): then it stays until it is removed here.
//! One that vanished while oxi was closed isn't listed at the next start, but keeps its layout
//! and side folder.

use std::path::{Path, PathBuf};

use super::OxiApp;
use super::chat_history::HistoryProject;
use super::layout::{ChatRef, ChatStatus, Effect, persist};
use super::state::Workspace;

#[cfg(test)]
mod tests;

/// What removing a workspace stops.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RemovalStops {
    /// The titles of its chats that are working, monitoring or waiting for the user, or whose
    /// owned chats still run.
    pub(crate) chats: Vec<String>,
    /// How many of its terminal tabs run a program other than their shell.
    pub(crate) terminals: usize,
}

impl RemovalStops {
    pub(crate) fn is_empty(&self) -> bool {
        self.chats.is_empty() && self.terminals == 0
    }
}

impl OxiApp {
    /// What removing workspace `wi` would stop, leaving out chat `except` (one deleted anyway).
    pub(crate) fn removal_stops(&self, wi: usize, except: Option<usize>) -> RemovalStops {
        let Some(workspace) = self.conv.workspaces.get(wi) else {
            return RemovalStops::default();
        };
        let chats = (0..workspace.sessions.len())
            .filter(|&si| Some(si) != except && !self.chat_stops(wi, si).is_empty())
            .map(|si| crate::theme::sidebar_session_title_display(&workspace.sessions[si].title))
            .collect();
        RemovalStops {
            chats,
            terminals: self.terminal_tabs.busy_tabs(&self.layout_root(wi)).len(),
        }
    }

    /// Removes workspace `wi` once the user agreed: stops its chats and terminal programs, then
    /// removes it ([`OxiApp::drop_workspace`]).
    pub(crate) fn remove_workspace(&mut self, wi: usize) {
        self.stop_workspace(wi);
        self.drop_workspace(wi);
    }

    /// Stops what runs in workspace `wi`, as closing its tabs would: each chat's turn or
    /// background tools with its running owned chats, and the programs in its terminal tabs.
    pub(crate) fn stop_workspace(&mut self, wi: usize) {
        let Some(workspace) = self.conv.workspaces.get(wi) else {
            return;
        };
        for si in 0..workspace.sessions.len() {
            for effect in self.chat_stops(wi, si) {
                self.carry_out_chat_effect(wi, &effect);
            }
        }
        let root = self.layout_root(wi);
        for tab in self.terminal_tabs.busy_tabs(&root) {
            self.terminal_tabs.kill(&root, tab);
        }
    }

    /// What stopping chat `si` of workspace `wi` takes: nothing for an idle chat without
    /// running owned chats.
    fn chat_stops(&self, wi: usize, si: usize) -> Vec<Effect> {
        let chat = self.tab_chat_ref(wi, si);
        let mut effects = match self.chat_status(wi, si) {
            ChatStatus::NeedsYou | ChatStatus::Working => vec![Effect::StopAgent(chat)],
            ChatStatus::Monitoring => vec![Effect::KillBackgroundTools(chat)],
            ChatStatus::Failed | ChatStatus::Stopped | ChatStatus::Done | ChatStatus::Idle => {
                Vec::new()
            }
        };
        effects.extend(
            self.running_owned_chats(self.session_key(wi, si))
                .into_iter()
                .map(|file| Effect::StopAgent(ChatRef::SessionFile(PathBuf::from(file)))),
        );
        effects
    }

    /// `removed` has left oxi: forgets what was kept for it beside its chats, unless another
    /// workspace has the same root. Its layout went with [`OxiApp::forget_removed_layouts`];
    /// this drops its visit time and its chats' archive times, and deletes its side folder.
    pub(super) fn forget_workspace_state(&mut self, removed: &Workspace) {
        if self
            .conv
            .workspaces
            .iter()
            .any(|w| w.root_path == removed.root_path)
        {
            return;
        }
        let root = PathBuf::from(&removed.root_path);
        self.layouts.meta.last_visited.remove(&root);
        for file in removed
            .sessions
            .iter()
            .filter_map(|s| s.session_file.as_deref())
        {
            self.layouts.meta.archived_at.remove(Path::new(file));
        }
        self.layouts.changed();
        self.conv.editor.file_drafts.forget_root(&root);
        if self.conv.history.project == HistoryProject::Root(removed.root_path.clone()) {
            self.conv.history.project = HistoryProject::Current;
        }
        let data_dir = crate::app_dirs::data_dir();
        let dir = persist::workspace_state_dir(&data_dir, &root);
        // Two roots can share a folder name once sanitized.
        let shared = self
            .conv
            .workspaces
            .iter()
            .any(|w| persist::workspace_state_dir(&data_dir, Path::new(&w.root_path)) == dir);
        if shared {
            return;
        }
        match std::fs::remove_dir_all(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                log::warn!("Could not delete {}: {e}", dir.display());
            }
            _ => {}
        }
    }

    /// The workspace to show once the shown one was removed: the most recently visited one,
    /// preferring those on the server the sidebar shows; the first one when none was visited.
    pub(super) fn workspace_after_removal(&self) -> usize {
        let skip = usize::from(self.conv.no_workspace);
        (skip..self.conv.workspaces.len())
            .filter_map(|wi| {
                let visited = self.layouts.meta.last_visited.get(&self.layout_root(wi))?;
                Some(((self.workspace_on_active_server(wi), *visited), wi))
            })
            .max_by_key(|(rank, _)| *rank)
            .map_or(0, |(_, wi)| wi)
    }
}
