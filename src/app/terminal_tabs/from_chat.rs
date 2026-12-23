//! Terminal tabs that open from a chat: the terminals its agent starts.
//!
//! An agent's terminal gets a background tab at the end of its chat's group. The tab closes by
//! itself when the command ends, unless the user has looked at it. The agent has the command's
//! output and exit status from its own end ([`crate::terminal::TerminalProcess`]), with or
//! without a tab.
//!
//! Dropping the terminal would kill the command. So one that can't have a tab yet, because its
//! worktree's tabs haven't loaded or no folder is open, is kept until it can, or until its
//! command ends.

use std::path::{Path, PathBuf};

use eframe::egui;

use super::super::OxiApp;
use super::super::layout::{Command, Effect, Place, TabId};
use super::super::state::SessionKey;
use crate::model::ChatId;
use crate::terminal::TerminalSession;

/// An agent's terminal that has no tab yet.
pub(super) struct WaitingTerminal {
    /// Its chat's worktree.
    root: PathBuf,
    chat: ChatId,
    session: TerminalSession,
}

impl OxiApp {
    /// The agent of chat `key` started `session`: it gets its tab in
    /// [`Self::sync_terminal_tabs`].
    pub(crate) fn agent_started_terminal(
        &mut self,
        ctx: &egui::Context,
        key: SessionKey,
        session: TerminalSession,
    ) {
        session.repaint_with(ctx);
        self.terminal_tabs.waiting.push(WaitingTerminal {
            root: self.layout_root(key.workspace_idx),
            chat: self.session_by_key(key).chat_id,
            session,
        });
    }

    /// Every frame, before anything is drawn: opens and closes the tabs of agents' terminals.
    pub(crate) fn sync_terminal_tabs(&mut self) {
        self.place_agents_terminals();
        self.close_ended_agents_terminals();
    }

    fn place_agents_terminals(&mut self) {
        for waiting in std::mem::take(&mut self.terminal_tabs.waiting) {
            if waiting.session.has_ended() {
                continue;
            }
            let loaded = self.layouts.is_loaded(&waiting.root);
            let Some(wi) = self.workspace_at(&waiting.root).filter(|_| loaded) else {
                self.terminal_tabs.waiting.push(waiting);
                continue;
            };
            let place = self.conv.workspaces[wi]
                .sessions
                .iter()
                .position(|session| session.chat_id == waiting.chat)
                .and_then(|si| self.chat_group(wi, si))
                .map_or(Place::Active, Place::In);
            let effects = self.apply_layout(wi, Command::OpenAgentTerminal { place });
            match effects[..] {
                [Effect::AgentTerminalOpened(tab)] => {
                    self.terminal_tabs.entry(&waiting.root, tab).session = Some(waiting.session);
                }
                _ => self.terminal_tabs.waiting.push(waiting),
            }
        }
    }

    /// Closes the tabs of agents' terminals whose command has ended, except those the user looked
    /// at. A pinned one stays too: no close reaches it.
    fn close_ended_agents_terminals(&mut self) {
        for (root, tab) in self.terminal_tabs.ended_unseen() {
            if self.is_agents_terminal(&root, tab)
                && let Some(wi) = self.workspace_at(&root)
            {
                self.apply_layout(wi, Command::close(tab));
            }
        }
    }

    /// Whether an agent started the terminal of tab `tab` of worktree `root`.
    pub(super) fn is_agents_terminal(&self, root: &Path, tab: TabId) -> bool {
        let layout = self.layouts.store.layout(root);
        layout
            .and_then(|layout| layout.tab(tab))
            .is_some_and(|tab| tab.agents_terminal())
    }
}
