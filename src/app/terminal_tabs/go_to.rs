//! Opening a terminal tab (⌘T), and going to one and back (Ctrl+`, "Go to Terminal").
//!
//! Neither can do anything before the worktree's tabs have loaded, nor can "Open in terminal"
//! ([`super::from_chat`]). What was asked for then waits for the tabs as a [`WantedTerminal`].

use std::path::PathBuf;

use super::super::OxiApp;
use super::super::layout::{Command, Place, Tab, TabId, TabKey};
use crate::model::ChatId;

/// A terminal the user asked for, until it opens.
pub(super) struct WantedTerminal {
    /// The worktree that was in front.
    root: PathBuf,
    which: Wanted,
}

/// Which terminal the user asked for.
pub(super) enum Wanted {
    /// Ctrl+`: the last-used one, or a new one if there are none.
    LastUsed,
    /// ⌘T: a new one.
    New,
    /// "Open in terminal": a new one beside `chat`, with `command` typed.
    ForCommand { chat: ChatId, command: String },
}

impl Wanted {
    /// Whether asking for `later` too leaves this one wanted. One terminal opens, however often
    /// the user asked: for the last command, else a new one if any request was for that.
    fn stays(&self, later: &Wanted) -> bool {
        match later {
            Self::LastUsed => true,
            Self::New => matches!(self, Self::ForCommand { .. }),
            Self::ForCommand { .. } => false,
        }
    }
}

impl OxiApp {
    /// ⌘T, "+" › Terminal: a terminal tab at the end of the active group, in front, its shell
    /// in the worktree root.
    pub(crate) fn open_terminal_tab(&mut self) {
        self.want_terminal(Wanted::New);
        self.open_wanted_terminal();
    }

    /// Ctrl+`, "Go to Terminal": the worktree's last-used terminal tab takes focus, or a new one
    /// if there are none. With `back`, when a terminal tab had the focus: the tab the user came
    /// from, or if that has closed the most recent other one.
    pub(crate) fn go_to_terminal(&mut self, back: bool) {
        match self.terminal_tab_in_front().filter(|_| back) {
            Some(terminal) => {
                if let Some(tab) = self.latest_tab(|tab, _| tab != terminal) {
                    self.show_tab(tab);
                }
                self.focus_active_view_next_frame();
            }
            None => {
                self.want_terminal(Wanted::LastUsed);
                self.open_wanted_terminal();
            }
        }
    }

    /// The tab of the active worktree that `wanted` accepts and that was in front last. An
    /// agent's terminal counts only once the user has looked at it.
    fn latest_tab(&self, wanted: impl Fn(TabId, &Tab) -> bool) -> Option<TabId> {
        let root = self.layout_root(self.conv.active_workspace);
        let looked_at = |tab| {
            let shell = self.terminal_tabs.get(&root, tab);
            shell.is_some_and(|shell| shell.looked_at)
        };
        self.layouts.store.latest_tab(&root, |id, tab| {
            wanted(id, tab) && (!tab.agents_terminal() || looked_at(id))
        })
    }

    /// Notes that the user asked for a terminal in the active worktree, for
    /// [`Self::open_wanted_terminal`]. While the worktree's tabs load, says that it opens later.
    /// With no project open none ever will: the user is only told so.
    pub(super) fn want_terminal(&mut self, which: Wanted) {
        if self.no_project_open() {
            self.notify_composer("Open a project first: a terminal is a tab of a project.");
            return;
        }
        let root = self.layout_root(self.conv.active_workspace);
        if !self.layouts.is_loaded(&root) {
            self.notify_composer(
                "This project's tabs are still loading. The terminal opens once they are there.",
            );
        }
        let wanted = self.terminal_tabs.wanted.as_ref();
        if !wanted.is_some_and(|wanted| wanted.root == root && wanted.which.stays(&which)) {
            self.terminal_tabs.wanted = Some(WantedTerminal { root, which });
        }
    }

    /// Opens the terminal the user asked for, once the worktree's tabs have loaded. Leaving the
    /// worktree before that gives it up.
    pub(super) fn open_wanted_terminal(&mut self) {
        let Some(wanted) = self.terminal_tabs.wanted.take() else {
            return;
        };
        if wanted.root != self.layout_root(self.conv.active_workspace) {
            return;
        }
        if !self.layouts.is_loaded(&wanted.root) {
            self.terminal_tabs.wanted = Some(wanted);
            return;
        }
        match wanted.which {
            Wanted::LastUsed => {
                match self.latest_tab(|_, tab| *tab.key() == TabKey::Terminal) {
                    Some(tab) => self.show_terminal_tab(tab),
                    None => self.new_terminal_tab(Place::Active),
                };
            }
            Wanted::New => self.new_terminal_tab(Place::Active),
            Wanted::ForCommand { chat, command } => self.open_terminal_for_command(chat, command),
        }
    }

    /// Opens a terminal tab at `place` of the active worktree, in front and focused, its shell in
    /// the worktree root.
    pub(super) fn new_terminal_tab(&mut self, place: Place) {
        let wi = self.conv.active_workspace;
        let cwd = self.layout_root(wi);
        self.apply_layout(wi, Command::OpenTerminal { cwd, place });
        self.focus_active_view_next_frame();
    }
}
