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

impl LayoutStore {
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
