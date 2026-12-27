//! Back / forward: the tabs that were in front of the user, one history across every worktree.
//!
//! The app says which worktree is in front ([`LayoutStore::watch_front`]); a tab coming to the
//! front of any other worktree is not something the user saw, so it is not recorded. An empty
//! worktree has no tab to come back to: it is left out, and what was shown before it stays one
//! step back.

use std::path::{Path, PathBuf};

use super::model::{TabId, TabKey};
use super::{Command, LayoutStore, Place};

/// How many tabs back / forward remember, each way.
pub(super) const DEPTH: usize = 100;

/// A tab that was in front. Its key finds it again after its id changed, or reopens it once
/// closed.
#[derive(Clone, Debug)]
struct Visit {
    root: PathBuf,
    tab: TabId,
    key: TabKey,
}

impl Visit {
    /// Whether both are the same tab, or show the same thing in a tab reopened since.
    fn same_place(&self, other: &Visit) -> bool {
        self.root == other.root
            && (self.tab == other.tab || (self.key.is_unique() && self.key == other.key))
    }
}

#[derive(Debug, Default)]
pub(super) struct History {
    /// The worktree in front. None before the app says, and while its tabs haven't loaded.
    root: Option<PathBuf>,
    /// The tab in front of the user when last looked.
    front: Option<Visit>,
    /// The tabs in front before `front`, the most recent last, and those back went past.
    back: Vec<Visit>,
    forward: Vec<Visit>,
}

impl History {
    fn stack(&mut self, back: bool) -> &mut Vec<Visit> {
        if back {
            &mut self.back
        } else {
            &mut self.forward
        }
    }

    /// Drops the visits to worktrees `keep` refuses.
    pub(super) fn retain_roots(&mut self, keep: impl Fn(&Path) -> bool) {
        self.back.retain(|visit| keep(&visit.root));
        self.forward.retain(|visit| keep(&visit.root));
        self.front.take_if(|visit| !keep(&visit.root));
    }
}

impl LayoutStore {
    /// `root` is the worktree in front of the user, or none whose tabs have loaded is. Going
    /// from one worktree to another is one step, from tab to tab.
    pub(crate) fn watch_front(&mut self, root: Option<&Path>) {
        if self.history.root.as_deref() != root {
            self.history.root = root.map(Path::to_path_buf);
        }
        self.record_front();
    }

    /// Whether back (`true`) or forward would show something.
    pub(crate) fn can_go(&self, back: bool) -> bool {
        self.destination(back).is_some()
    }

    /// Back (`true`) or forward: takes the step in the history and returns the worktree to bring
    /// to the front and the command that shows the tab there. A closed file, diff or commit
    /// comes back as a preview; closed chats, terminals, web pages and untitled
    /// buffers are skipped.
    pub(crate) fn go(&mut self, back: bool) -> Option<(PathBuf, Command)> {
        let (at, found) = self.destination(back)?;
        let stack = self.history.stack(back);
        stack.truncate(at + 1);
        let visit = stack.pop()?;
        let command = match found {
            Some(tab) => Command::Focus(tab),
            None => Command::Preview {
                key: visit.key.clone(),
                place: Place::Active,
            },
        };
        let root = visit.root.clone();
        self.history.root = Some(root.clone());
        if let Some(left) = self.history.front.replace(visit) {
            push(self.history.stack(!back), left);
        }
        Some((root, command))
    }

    /// Notes the tab in front now. If another one was, that one is a step back, and there is
    /// nothing forward any more.
    pub(super) fn record_front(&mut self) {
        let now = self.visit_in_front();
        let same = match (&self.history.front, &now) {
            (Some(before), Some(now)) => before.same_place(now),
            (None, None) => true,
            _ => false,
        };
        // Kept even if it is the same tab: its key can change in place (a saved buffer).
        let before = std::mem::replace(&mut self.history.front, now);
        if !same {
            if let Some(before) = before {
                push(&mut self.history.back, before);
            }
            self.history.forward.clear();
        }
    }

    fn visit_in_front(&self) -> Option<Visit> {
        let root = self.history.root.as_ref()?;
        let layout = self.layout(root)?;
        let tab = layout.active_tab()?;
        Some(Visit {
            root: root.clone(),
            tab,
            key: layout.tab(tab)?.key().clone(),
        })
    }

    /// The most recent visit that way that would show something else than what is in front:
    /// its place in the stack, and its tab unless a preview has to bring it back.
    fn destination(&self, back: bool) -> Option<(usize, Option<TabId>)> {
        let stack = if back {
            &self.history.back
        } else {
            &self.history.forward
        };
        let front = self.history.front.as_ref();
        stack.iter().enumerate().rev().find_map(|(at, visit)| {
            let found = self
                .worktrees
                .get(&visit.root)?
                .revisit(visit.tab, &visit.key)?;
            let in_front =
                front.is_some_and(|front| front.root == visit.root && Some(front.tab) == found);
            (!in_front).then_some((at, found))
        })
    }
}

/// Remembers `visit` on top of `stack`, once, forgetting the oldest beyond the depth.
fn push(stack: &mut Vec<Visit>, visit: Visit) {
    if stack.last().is_some_and(|top| top.same_place(&visit)) {
        return;
    }
    stack.push(visit);
    if stack.len() > DEPTH {
        stack.remove(0);
    }
}
