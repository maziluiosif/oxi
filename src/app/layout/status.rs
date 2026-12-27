//! A chat's status, in Orca's vocabulary, computed from plain signals the app reads off its run
//! state, plus the outcome of its last turn, which its tab keeps across restarts.

use std::path::Path;

use super::{LayoutStore, TabId};

/// How a chat's last turn ended. Kept on its tab and saved with the layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Done,
    Failed,
    /// The user stopped it. Not "interrupted", which names a turn a crash left unfinished.
    Stopped,
}

/// What the app knows about a chat right now, for its status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChatSignals {
    /// An approval or a question waits on the user.
    pub(crate) needs_you: bool,
    /// Waiting for a response, streaming, compacting, or an owned chat still working.
    pub(crate) working: bool,
    /// The turn finished but background tools still run.
    pub(crate) monitoring: bool,
    pub(crate) last_outcome: Option<Outcome>,
}

/// The one status a chat shows on its tab and sidebar row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChatStatus {
    NeedsYou,
    Working,
    Monitoring,
    Failed,
    Stopped,
    Done,
    /// No turn has ended since the chat got its tab.
    Idle,
}

impl ChatSignals {
    /// The first signal that holds, in the order of [`ChatStatus`]'s variants.
    pub(crate) fn status(&self) -> ChatStatus {
        if self.needs_you {
            ChatStatus::NeedsYou
        } else if self.working {
            ChatStatus::Working
        } else if self.monitoring {
            ChatStatus::Monitoring
        } else {
            match self.last_outcome {
                Some(Outcome::Failed) => ChatStatus::Failed,
                Some(Outcome::Stopped) => ChatStatus::Stopped,
                Some(Outcome::Done) => ChatStatus::Done,
                None => ChatStatus::Idle,
            }
        }
    }
}

impl ChatStatus {
    /// Entering it while nobody looks makes a chat unseen: its turn finished or failed, or it
    /// waits on the user. A stopped turn was the user's own doing.
    fn asks_for_a_look(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::NeedsYou)
    }
}

/// What a worktree row, or a collapsed project row, shows of its chats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RollUp {
    /// The glyph of its most urgent chat: NeedsYou > Failed and unseen > Working > Monitoring >
    /// Done and unseen > Stopped or Failed seen > Idle or Done seen. A failure counts only
    /// while unseen, so a failure already looked at doesn't stay on top: a seen one shows as
    /// Stopped, and a seen Done as Idle.
    pub(crate) status: ChatStatus,
    /// Some chat is unseen: the row is bold.
    pub(crate) unseen: bool,
}

/// Where Smart sort puts a project or worktree row: the greater key first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SmartKey<T> {
    attention: u8,
    last_activity: T,
}

impl RollUp {
    /// Needs-you first, then unseen failures, then working or monitoring, then done-unseen,
    /// then the rest; within each, the most recent `last_activity` first.
    pub(crate) fn smart_key<T: Ord>(self, last_activity: T) -> SmartKey<T> {
        let attention = match self.status {
            ChatStatus::NeedsYou => 4,
            ChatStatus::Failed => 3,
            ChatStatus::Working | ChatStatus::Monitoring => 2,
            ChatStatus::Done => 1,
            ChatStatus::Stopped | ChatStatus::Idle => 0,
        };
        SmartKey {
            attention,
            last_activity,
        }
    }
}

/// The roll-up of chats given as (status, unseen).
pub(crate) fn roll_up(chats: impl IntoIterator<Item = (ChatStatus, bool)>) -> RollUp {
    chats.into_iter().fold(
        RollUp {
            status: ChatStatus::Idle,
            unseen: false,
        },
        |row, (status, unseen)| {
            let shown = shown_in_roll_up(status, unseen);
            RollUp {
                status: if urgency(shown) > urgency(row.status) {
                    shown
                } else {
                    row.status
                },
                unseen: row.unseen || unseen,
            }
        },
    )
}

/// How a chat counts in a roll-up: an outcome already looked at is no news.
fn shown_in_roll_up(status: ChatStatus, unseen: bool) -> ChatStatus {
    match status {
        ChatStatus::Failed if !unseen => ChatStatus::Stopped,
        ChatStatus::Done if !unseen => ChatStatus::Idle,
        status => status,
    }
}

/// A roll-up's priority, the most urgent highest. Failed and Done stand for their unseen kind.
fn urgency(shown: ChatStatus) -> u8 {
    match shown {
        ChatStatus::NeedsYou => 6,
        ChatStatus::Failed => 5,
        ChatStatus::Working => 4,
        ChatStatus::Monitoring => 3,
        ChatStatus::Done => 2,
        ChatStatus::Stopped => 1,
        ChatStatus::Idle => 0,
    }
}

/// What a chat tab showed the last time the app watched it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Watched {
    status: ChatStatus,
    looking: bool,
}

impl LayoutStore {
    /// Chat tab `tab` of `root` shows `status` now, and the user is `looking` at it or not: it
    /// is the active tab of a shown group in the active worktree, not under Settings, in a
    /// focused window. Call it every frame for every chat tab. Returns whether its unseen flag
    /// changed.
    /// - Entering Done, Failed or NeedsYou while nobody looks makes the chat unseen; Stopped and
    ///   owned (view-only) chats never do. The status a tab shows when first watched (at start,
    ///   or once opened) is not "entering" it.
    /// - Starting to look clears it: showing the tab, or focusing the window it shows in,
    ///   with no dwell time. Clearing on the start of a look, not during it, lets Mark Unread
    ///   on the tab in front stick until the user looks at it again.
    pub(crate) fn watch_chat(
        &mut self,
        root: &Path,
        tab: TabId,
        status: ChatStatus,
        looking: bool,
    ) -> bool {
        let Some(worktree) = self.worktrees.get_mut(root) else {
            return false;
        };
        let Some(chat) = worktree
            .layout
            .tab_mut(tab)
            .filter(|t| t.key.chat().is_some())
        else {
            return false;
        };
        let before = worktree.watched.insert(tab, Watched { status, looking });
        let entered = before.is_some_and(|b| b.status != status) && status.asks_for_a_look();
        let started_looking = looking && !before.is_some_and(|b| b.looking);
        let unseen = if started_looking {
            false
        } else if !looking && entered && !chat.view_only {
            true
        } else {
            chat.unseen
        };
        let changed = chat.unseen != unseen;
        chat.unseen = unseen;
        changed
    }

    /// Mark Read / Mark Unread on chat tab `tab` of `root`. An owned chat is never unseen, and
    /// other tabs have no such flag. Returns whether it changed.
    pub(crate) fn set_unseen(&mut self, root: &Path, tab: TabId, unseen: bool) -> bool {
        let Some(chat) = self
            .worktrees
            .get_mut(root)
            .and_then(|w| w.layout.tab_mut(tab))
            .filter(|t| t.key.chat().is_some() && !t.view_only)
        else {
            return false;
        };
        let changed = chat.unseen != unseen;
        chat.unseen = unseen;
        changed
    }

    /// Keeps how the turn of chat tab `tab` of `root` ended. Returns whether that changed
    /// anything to save; other tabs keep nothing.
    pub(crate) fn record_outcome(&mut self, root: &Path, tab: TabId, outcome: Outcome) -> bool {
        let Some(tab) = self
            .worktrees
            .get_mut(root)
            .and_then(|w| w.layout.tab_mut(tab))
            .filter(|t| t.key.chat().is_some())
        else {
            return false;
        };
        let changed = tab.last_outcome != Some(outcome);
        tab.last_outcome = Some(outcome);
        changed
    }
}

#[cfg(test)]
mod tests;
