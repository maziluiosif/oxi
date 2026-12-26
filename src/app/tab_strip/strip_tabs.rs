//! The strip's tabs, whatever they show, and going from one to another: which are open, which is
//! in front, showing one, and stepping or picking with the keys.

use std::path::PathBuf;

use super::super::OxiApp;
use super::super::chat_tabs::ChatTab;
use super::super::layout::{Command, DiffSource, TabId, TabKey};
use super::super::sidebar::stepping::stepped;
use super::TabStep;

/// A tab of the strip, with what it shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum StripTab {
    Chat(ChatTab),
    File {
        tab: TabId,
        path: PathBuf,
    },
    Scratchpad(TabId),
    /// A New File buffer not saved yet, and its number in the worktree.
    Untitled(TabId, u32),
    /// A file's changes against `source`.
    Diff {
        tab: TabId,
        path: PathBuf,
        source: DiffSource,
    },
    /// A whole commit's changes.
    Commit {
        tab: TabId,
        hash: String,
    },
    /// A terminal tab, and its place among the strip's terminals (for "Shell n").
    Terminal(TabId, usize),
    /// A web page.
    Browser(TabId),
}

impl StripTab {
    pub(crate) fn tab(&self) -> TabId {
        match self {
            Self::Chat(chat) => chat.tab,
            Self::File { tab, .. }
            | Self::Scratchpad(tab)
            | Self::Untitled(tab, _)
            | Self::Diff { tab, .. }
            | Self::Commit { tab, .. }
            | Self::Terminal(tab, _)
            | Self::Browser(tab) => *tab,
        }
    }
}

impl OxiApp {
    /// Worktree `wi`'s tabs, left group first, each group in strip order. `None` until its chat
    /// list has loaded. A chat tab whose chat is not listed (yet) is left out.
    pub(crate) fn strip_tabs(&self, wi: usize) -> Option<Vec<StripTab>> {
        let root = self.layout_root(wi);
        if !self.layouts.is_loaded(&root) {
            return None;
        }
        let layout = self.layouts.store.layout(&root)?;
        let mut tabs = Vec::new();
        let mut terminals = 0;
        for group in layout.groups() {
            for &tab in layout.group(group).map_or(&[][..], |g| g.tabs()) {
                let Some(t) = layout.tab(tab) else {
                    continue;
                };
                match t.key() {
                    TabKey::Chat(chat) => {
                        if let Some(si) = self.session_of_chat(wi, chat) {
                            tabs.push(StripTab::Chat(ChatTab {
                                tab,
                                si,
                                view_only: t.view_only(),
                            }));
                        }
                    }
                    TabKey::File(path) => tabs.push(StripTab::File {
                        tab,
                        path: path.clone(),
                    }),
                    TabKey::Scratchpad => tabs.push(StripTab::Scratchpad(tab)),
                    TabKey::Untitled(n) => tabs.push(StripTab::Untitled(tab, *n)),
                    TabKey::Diff { path, source } => tabs.push(StripTab::Diff {
                        tab,
                        path: path.clone(),
                        source: source.clone(),
                    }),
                    TabKey::Commit(hash) => tabs.push(StripTab::Commit {
                        tab,
                        hash: hash.clone(),
                    }),
                    TabKey::Terminal => {
                        tabs.push(StripTab::Terminal(tab, terminals));
                        terminals += 1;
                    }
                    TabKey::Browser => tabs.push(StripTab::Browser(tab)),
                }
            }
        }
        Some(tabs)
    }

    /// The active worktree's tab in front, once its layout has loaded.
    pub(crate) fn front_tab(&self) -> Option<(TabId, &TabKey)> {
        let root = self.layout_root(self.conv.active_workspace);
        if !self.layouts.is_loaded(&root) {
            return None;
        }
        let layout = self.layouts.store.layout(&root)?;
        let tab = layout.active_tab()?;
        Some((tab, layout.tab(tab)?.key()))
    }

    /// A click on tab `tab` of the active worktree's strip: its chat, file, terminal or web page
    /// comes to the front.
    pub(crate) fn show_tab(&mut self, tab: TabId) {
        let wi = self.conv.active_workspace;
        let Some(shown) = self
            .strip_tabs(wi)
            .and_then(|tabs| tabs.into_iter().find(|t| t.tab() == tab))
        else {
            return;
        };
        match shown {
            StripTab::Chat(chat) => {
                self.select_session_in_workspace(wi, chat.si);
                self.reveal_chat_view();
            }
            StripTab::Terminal(..) => self.show_terminal_tab(tab),
            StripTab::Browser(_) => self.show_browser_tab(tab),
            StripTab::File { .. }
            | StripTab::Scratchpad(_)
            | StripTab::Untitled(..)
            | StripTab::Diff { .. }
            | StripTab::Commit { .. } => {
                self.apply_layout(wi, Command::Focus(tab));
                self.conv.editor.focus_editor_next_frame = true;
                self.refollow_file_tabs();
            }
        }
    }

    /// Ctrl+Tab / Ctrl+⇧Tab and ⌘⇧] / [: the next or previous tab of the active worktree, in
    /// strip order, wrapping. `false` when the worktree has no tabs yet.
    pub(crate) fn step_tab(&mut self, step: TabStep) -> bool {
        let Some(tabs) = self.strip_tabs(self.conv.active_workspace) else {
            return false;
        };
        let order: Vec<TabId> = tabs.iter().map(StripTab::tab).collect();
        let current = self.front_tab().map(|(tab, _)| tab);
        let next = match current {
            Some(current) => stepped(&order, current, step.back()),
            None => order.first().copied(),
        };
        if let Some(next) = next {
            self.show_tab(next);
        }
        true
    }

    /// ⌘1–9 (Alt+1–9 off macOS): the nth tab of the active worktree, 9 being the last.
    pub(crate) fn select_tab(&mut self, n: usize) {
        let Some(tabs) = self.strip_tabs(self.conv.active_workspace) else {
            return;
        };
        let index = if n == 9 {
            tabs.len().checked_sub(1)
        } else {
            Some(n - 1)
        };
        if let Some(tab) = index.and_then(|i| tabs.get(i)) {
            self.show_tab(tab.tab());
        }
    }

    /// The chat came to the front ([`OxiApp::reveal_chat_view`]): so does its tab.
    pub(crate) fn focus_current_chat_tab(&mut self) {
        let wi = self.conv.active_workspace;
        if let Some(tab) = self.chat_tab_of(wi, self.conv.workspaces[wi].active)
            && self.front_tab().is_some_and(|(front, _)| front != tab)
        {
            self.apply_layout(wi, Command::Focus(tab));
        }
    }
}
