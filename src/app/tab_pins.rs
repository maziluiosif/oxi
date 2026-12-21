//! Pinned tabs and bulk closes (ticket 11).
//!
//! A pinned tab sits first in its group, has a pin glyph instead of ✕, and no close reaches it:
//! ✕, a middle click, ⌘W and the bulk closes all leave it (the layout's Close skips pinned
//! tabs). Tab pinning replaces the sidebar's chat pinning: a worktree's old pinned-chat list
//! (`Workspace.pinned`, from settings) became pinned tabs when the worktree was migrated, and is
//! read only until then.

use super::OxiApp;
use super::layout::{Command, TabId};

impl OxiApp {
    /// Whether tab `tab` of worktree `wi` is pinned.
    pub(crate) fn tab_pinned(&self, wi: usize, tab: TabId) -> bool {
        self.layouts
            .store
            .layout(&self.layout_root(wi))
            .and_then(|layout| layout.tab(tab))
            .is_some_and(|t| t.pinned())
    }

    /// Whether chat `si` of worktree `wi` is pinned: its tab is, once the worktree has a layout;
    /// before that, the old sidebar list says.
    pub(crate) fn chat_pinned(&self, wi: usize, si: usize) -> bool {
        if self.layouts.store.layout(&self.layout_root(wi)).is_some() {
            return self
                .chat_tab_of(wi, si)
                .is_some_and(|tab| self.tab_pinned(wi, tab));
        }
        let ws = &self.conv.workspaces[wi];
        ws.sessions[si]
            .session_file
            .as_ref()
            .is_some_and(|file| ws.pinned.contains(file))
    }

    /// Pins or unpins tab `tab` of worktree `wi`: Pin / Unpin in its menu, its pin glyph, the
    /// sidebar row's menu.
    pub(crate) fn pin_tab(&mut self, wi: usize, tab: TabId, pinned: bool) {
        let command = if pinned {
            Command::Pin(tab)
        } else {
            Command::Unpin(tab)
        };
        self.apply_layout(wi, command);
    }
}

#[cfg(test)]
mod tests;
