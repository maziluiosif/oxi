//! The centre's tab layout, one per worktree: which tabs are open, in which group, in what order.
//!
//! This module is pure: no UI types, no I/O, no agents. Every UI action is a [`Command`] applied
//! to the [`LayoutStore`]. The command changes the layout and returns the [`Effect`]s the app must
//! carry out (archive a chat, stop an agent, kill a terminal, ask the user…). What the app knows
//! about chats, documents and terminals comes in through [`Facts`].
//!
//! A command that would lose something (a busy chat, an unsaved document, a running program)
//! changes nothing and returns [`Effect::Confirm`]. If the user agrees, the app applies the
//! confirm's `then` command, which carries the items the user saw. The command checks again:
//! items that need confirmation and were not shown are asked about on their own; the rest go
//! ahead.

mod history;
mod migrate;
mod model;
mod ops;
pub(crate) mod persist;
mod reconcile;
mod status;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use history::History;
pub(crate) use migrate::ChatList;
pub(crate) use model::{
    ChatRef, DiffSource, DiskStamp, DocRef, Draft, GroupId, Layout, Side, SplitDir, SplitId,
    SplitNode, Tab, TabId, TabKey,
};
use ops::Worktree;
pub(crate) use reconcile::{Presence, SessionInfo, paths_to_probe};
pub(crate) use status::{ChatSignals, ChatStatus, Outcome, RollUp, roll_up};

/// Where a new tab goes. The other group is [`Layout::other_group`] of the active one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Place {
    /// The end of the active group: ⌘N, ⌘T, New File, an owned chat, Go to Definition, ⌘P.
    Active,
    /// The end of the other group, splitting the view if there is only one group (⌥-click).
    Other,
    /// The end of the other group while split, else of the active group: `/browser <url>`, a PDF
    /// link, a chat's command in a terminal. Unlike [`Place::Other`], it never splits the view.
    Beside,
    /// Right after this tab: a fork after its source, a popup after the page that opened it.
    After(TabId),
    /// The end of this group, or of the active group if it is gone: a page or a terminal an agent
    /// opens, and what opens beside a chat that may not have the focus.
    In(GroupId),
}

/// How far a new browser tab comes forward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reveal {
    /// In front of its group, which becomes the focused one.
    Focus,
    /// In front of its group. The focused group and the worktree in front stay.
    Front,
    /// Behind its group's active tab (in an empty group, it is the active tab).
    Background,
}

/// A UI action on one worktree's layout.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    /// Opens a permanent tab, or focuses the tab already showing `key` (making it permanent).
    Open {
        key: TabKey,
        place: Place,
    },
    /// Opens a preview tab in place of the target group's preview, or focuses the tab already
    /// showing `key`. A chat opens as a permanent tab.
    Preview {
        key: TabKey,
        place: Place,
    },
    /// Opens a new terminal tab whose shell starts in `cwd`, in front (⌘T).
    OpenTerminal {
        cwd: PathBuf,
        place: Place,
    },
    /// Opens a tab for a terminal an agent started, behind its group's active tab (in an empty
    /// group, it is the active tab). It is never saved. The [`Effect::AgentTerminalOpened`] it
    /// returns names the tab.
    OpenAgentTerminal {
        place: Place,
    },
    /// Opens a new browser tab, always one of its own, on `url` (`None`: an empty page). The
    /// [`Effect::BrowserOpened`] it returns names the tab.
    OpenBrowser {
        url: Option<String>,
        place: Place,
        reveal: Reveal,
    },
    /// New File: an untitled buffer at the end of the active group, in front, numbered with the
    /// lowest number no untitled tab of the worktree has.
    NewUntitled,
    /// Untitled buffer `n` was saved as `path`: its tab becomes the file's tab in place, or, if
    /// the file has a tab already, merges into that tab, which comes to the front.
    SaveUntitled {
        n: u32,
        path: PathBuf,
    },
    /// Opens a link clicked in the chat tab `from`: while split, in the other group as the chat's
    /// group sees it, moving the tab there if it is open beside the chat; otherwise in the active
    /// group. A tab open in any other group is shown where it is.
    Route {
        key: TabKey,
        from: TabId,
    },
    Focus(TabId),
    /// Closes a tab. A pinned tab stays.
    Close {
        tab: TabId,
        confirmed: Vec<ConfirmItem>,
    },
    /// Closes the other unpinned tabs of `tab`'s group.
    CloseOthers {
        tab: TabId,
        confirmed: Vec<ConfirmItem>,
    },
    /// Closes the unpinned tabs right of `tab` in its group.
    CloseToRight {
        tab: TabId,
        confirmed: Vec<ConfirmItem>,
    },
    /// Closes every unpinned tab of the worktree that shows a file, a diff or the scratchpad
    /// (Close All Tabs): chats, terminals and web pages stay.
    CloseEditorTabs {
        confirmed: Vec<ConfirmItem>,
    },
    /// Makes a preview tab permanent: double-click, edit.
    Promote(TabId),
    Pin(TabId),
    Unpin(TabId),
    /// Drags `tab` to `index` of `group` (any group).
    Move {
        tab: TabId,
        group: GroupId,
        index: usize,
    },
    /// Move to Other Group: moves `tab` to the end of the other group as its own group sees it.
    /// With one group, splits that on the right.
    MoveToOther(TabId),
    /// Splits `group` on `side`: `tab`, from that group or another, moves to a new group there,
    /// which takes half of `group`'s space. Nothing where [`Layout::can_split`] says no.
    SplitGroup {
        tab: TabId,
        group: GroupId,
        side: Side,
    },
    /// Merge into Other Group: moves this group's tabs to the end of the other group, which takes
    /// the focus if this group had it. Nothing without a split.
    MergeIntoOther(GroupId),
    /// Merge All Groups (Merge Groups with two): moves the tabs of every other group to the end of
    /// the first, in reading order.
    MergeAll,
    /// Drags the divider of `split`: its first side's share of the width or height, kept between
    /// `MIN_SPLIT_RATIO` and 1 − `MIN_SPLIT_RATIO`. No other split's ratio changes. An
    /// unusable ratio, or a split that is gone, changes nothing.
    Resize {
        split: SplitId,
        ratio: f32,
    },
    /// Double-clicks the divider of `split`: every group or nested split in its row or column gets
    /// an equal share. A row is the longest run of side-by-side splits directly inside each
    /// other, a column likewise.
    EvenOut(SplitId),
    /// ⌘\: the active tab of the next group in reading order comes to the front; after the last
    /// group, the first's. Nothing without a split.
    FocusNextGroup,
    /// Drags `tab` to `index` within its group.
    Reorder {
        tab: TabId,
        index: usize,
    },
    /// Reopens the last closed tab (⌘⇧T).
    Reopen,
    /// Forgets a chat that was deleted (after its own confirmation): stops it, closes its tab
    /// even if pinned, and drops it from the reopen stack.
    DeleteChat(ChatRef),
}

impl Command {
    pub(crate) fn close(tab: TabId) -> Self {
        Self::Close {
            tab,
            confirmed: Vec::new(),
        }
    }

    pub(crate) fn close_others(tab: TabId) -> Self {
        Self::CloseOthers {
            tab,
            confirmed: Vec::new(),
        }
    }

    pub(crate) fn close_to_right(tab: TabId) -> Self {
        Self::CloseToRight {
            tab,
            confirmed: Vec::new(),
        }
    }

    pub(crate) fn close_editor_tabs() -> Self {
        Self::CloseEditorTabs {
            confirmed: Vec::new(),
        }
    }
}

/// Something the app must do after a command, in order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Effect {
    /// Make this worktree the active one; its layout already shows the tab.
    SwitchWorktree(PathBuf),
    ArchiveChat(ChatRef),
    UnarchiveChat(ChatRef),
    StopAgent(ChatRef),
    KillBackgroundTools(ChatRef),
    /// Move the never-sent chat's composer text to the stash.
    StashComposer(ChatRef),
    /// Forget a never-sent chat: it has no session file to archive.
    DropNewChat(ChatRef),
    /// Delete a deleted chat's composer draft.
    DeleteChatDraft(ChatRef),
    /// This tab is new, for a terminal an agent started.
    AgentTerminalOpened(TabId),
    KillTerminal(TabId),
    DeleteScrollback(TabId),
    /// This browser tab is new, or came back through ⌘⇧T, and no page belongs to it yet.
    BrowserOpened(TabId),
    /// End the closed browser tab's page.
    EndPage(TabId),
    /// Delete the saved copy of a closed tab's discarded unsaved buffer.
    DeleteDraft(TabId),
    Confirm(Confirm),
}

/// A question for the user before a command goes ahead.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Confirm {
    /// What would be lost: only the items the user has not been asked about yet.
    pub(crate) items: Vec<ConfirmItem>,
    /// The chats the command archives, for the prompt's wording.
    pub(crate) archives: Vec<ChatRef>,
    /// The command to apply if the user agrees. It carries every item asked about so far.
    pub(crate) then: Command,
}

/// One thing a command would lose.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ConfirmItem {
    /// A chat that is working, monitoring or needs you: closing stops it.
    BusyChat { chat: ChatRef, busy: Busy },
    /// A running owned chat of a lead that closes: it is stopped too.
    OwnedChat { lead: ChatRef, chat: ChatRef },
    /// A document with unsaved changes that no remaining tab shows.
    UnsavedDocument(DocRef),
    /// A terminal running a program other than its shell.
    RunningTerminal(TabId),
}

impl ConfirmItem {
    /// Whether the user, having seen `self`, has seen `other`: the same chat, document or
    /// terminal, whatever its state is now.
    fn covers(&self, other: &ConfirmItem) -> bool {
        use ConfirmItem::*;
        match (self, other) {
            (
                BusyChat { chat: a, .. } | OwnedChat { chat: a, .. },
                BusyChat { chat: b, .. } | OwnedChat { chat: b, .. },
            ) => a == b,
            (UnsavedDocument(a), UnsavedDocument(b)) => a == b,
            (RunningTerminal(a), RunningTerminal(b)) => a == b,
            _ => false,
        }
    }
}

/// Why closing a chat needs confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Busy {
    /// Waiting for approval or an answer.
    NeedsYou,
    Working,
    /// The turn finished but background tools still run; closing kills them.
    Monitoring,
}

/// What the app knows about a chat right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ChatFacts {
    pub(crate) busy: Option<Busy>,
    pub(crate) archived: bool,
    /// Its session file is gone.
    pub(crate) deleted: bool,
    /// The lead of an owned chat (orchestrator worker, delegated task).
    pub(crate) owner: Option<ChatRef>,
    /// A lead's owned chats that are still running.
    pub(crate) running_owned: Vec<ChatRef>,
    /// The composer holds unsent text.
    pub(crate) composer_text: bool,
}

/// The app's answers to what commands need to know, for the worktree a command applies to.
pub(crate) trait Facts {
    fn chat(&self, chat: &ChatRef) -> ChatFacts;
    /// Whether the document has unsaved changes.
    fn unsaved(&self, doc: &DocRef) -> bool;
    /// Whether the terminal tab runs a program other than its shell.
    fn terminal_busy(&self, tab: TabId) -> bool;
}

/// Every worktree's layout, plus the runtime state kept beside it (the reopen stack, the
/// recently focused tabs) and the back / forward history they share. Roots are normalised by
/// the caller, as settings normalises them.
#[derive(Debug, Default)]
pub(crate) struct LayoutStore {
    worktrees: HashMap<PathBuf, Worktree>,
    active: Option<PathBuf>,
    history: History,
}

impl LayoutStore {
    /// Adds a worktree's layout, or replaces it and its runtime state.
    pub(crate) fn insert(&mut self, root: PathBuf, layout: Layout) {
        // A new layout numbers its tabs afresh.
        self.history.retain_roots(|kept| kept != root);
        self.worktrees.insert(root, Worktree::new(layout));
    }

    pub(crate) fn layout(&self, root: &Path) -> Option<&Layout> {
        self.worktrees.get(root).map(|w| &w.layout)
    }

    pub(crate) fn active_worktree(&self) -> Option<&Path> {
        self.active.as_deref()
    }

    /// Records a worktree switch the app made itself.
    pub(crate) fn set_active_worktree(&mut self, root: PathBuf) {
        self.active = Some(root);
    }

    /// Applies `command` to `root`'s layout and returns what the app must do. A worktree with no
    /// layout yet is left alone: its entry is what tells migration it has run.
    pub(crate) fn apply(
        &mut self,
        root: &Path,
        command: Command,
        facts: &dyn Facts,
    ) -> Vec<Effect> {
        let Some(worktree) = self.worktrees.get_mut(root) else {
            return Vec::new();
        };
        let outcome = worktree.apply(command, facts);
        self.record_front();
        let mut effects = outcome.effects;
        if outcome.shown && self.active.as_deref() != Some(root) {
            self.active = Some(root.to_path_buf());
            effects.insert(0, Effect::SwitchWorktree(root.to_path_buf()));
        }
        effects
    }

    /// Upgrades a new chat's key, in place, once its session file exists.
    pub(crate) fn upgrade_chat(&mut self, id: u64, session_file: PathBuf) -> bool {
        self.worktrees
            .values_mut()
            .any(|w| w.upgrade_chat(id, &session_file))
    }

    /// A file or folder of worktree `root` was renamed from `from` to `to`: its file and diff
    /// tabs follow in place. Returns whether any tab changed.
    pub(crate) fn rename_path(&mut self, root: &Path, from: &Path, to: &Path) -> bool {
        self.worktrees
            .get_mut(root)
            .is_some_and(|w| w.rename_path(from, to))
    }

    /// Records that file or untitled tab `tab` of `root` has its unsaved buffer kept in a side
    /// file (`Some`), or no longer has (`None`). Other tabs keep nothing. Returns whether that
    /// changed anything to save.
    pub(crate) fn set_draft(&mut self, root: &Path, tab: TabId, draft: Option<Draft>) -> bool {
        let Some(tab) = self
            .worktrees
            .get_mut(root)
            .and_then(|w| w.layout.tab_mut(tab))
            .filter(|t| matches!(t.key, TabKey::File(_) | TabKey::Untitled(_)))
        else {
            return false;
        };
        let changed = tab.draft != draft;
        tab.draft = draft;
        changed
    }

    /// Keeps `title` as terminal tab `tab`'s last title, for after a restart. Other tabs keep
    /// nothing. Returns whether that changed anything to save.
    pub(crate) fn set_terminal_title(&mut self, root: &Path, tab: TabId, title: String) -> bool {
        let Some(tab) = self
            .worktrees
            .get_mut(root)
            .and_then(|w| w.layout.tab_mut(tab))
            .filter(|t| t.key == TabKey::Terminal)
        else {
            return false;
        };
        let changed = tab.title.as_deref() != Some(title.as_str());
        tab.title = Some(title);
        changed
    }

    /// Names terminal tab `tab` as the user typed it. An empty name counts as none, which brings
    /// back its title. Other tabs keep nothing. Returns whether that changed anything to save.
    pub(crate) fn set_terminal_name(&mut self, root: &Path, tab: TabId, name: &str) -> bool {
        let Some(tab) = self
            .worktrees
            .get_mut(root)
            .and_then(|w| w.layout.tab_mut(tab))
            .filter(|t| t.key == TabKey::Terminal)
        else {
            return false;
        };
        let name = Some(name.trim())
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let changed = tab.name != name;
        tab.name = name;
        changed
    }

    /// Keeps the last URL and title of browser tab `tab`'s page, for its label, ⌘⇧T and after a
    /// restart. An empty one counts as none. Other tabs keep nothing. Returns whether that
    /// changed anything to save.
    pub(crate) fn set_browser_page(
        &mut self,
        root: &Path,
        tab: TabId,
        url: Option<String>,
        title: Option<String>,
    ) -> bool {
        let Some(tab) = self
            .worktrees
            .get_mut(root)
            .and_then(|w| w.layout.tab_mut(tab))
            .filter(|t| t.key == TabKey::Browser)
        else {
            return false;
        };
        let url = url.filter(|url| !url.is_empty());
        let title = title.filter(|title| !title.is_empty());
        let changed = tab.url != url || tab.title != title;
        tab.url = url;
        tab.title = title;
        changed
    }

    /// The chat the composer and other chat-wide code act on: the focused group's active
    /// tab if it is a chat, else the worktree's most recently focused chat tab, else none.
    pub(crate) fn current_chat(&self, root: &Path) -> Option<&ChatRef> {
        self.worktrees.get(root)?.current_chat()
    }

    /// The tab of worktree `root` that `wanted` accepts and that was in front of it last. Of tabs
    /// that never were since oxi started, the first in the strip.
    pub(crate) fn latest_tab(
        &self,
        root: &Path,
        wanted: impl Fn(TabId, &Tab) -> bool,
    ) -> Option<TabId> {
        self.worktrees.get(root)?.latest_tab(wanted)
    }
}
