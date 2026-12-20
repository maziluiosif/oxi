//! Migration: the first layout of a worktree that has none (Q41, Q49).

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::Path;

use super::model::{ChatRef, Layout, Tab};
use super::reconcile::{Probe, SessionInfo, chat_key, chat_tab, reconcile};
use super::{Effect, LayoutStore};

/// A chat changed within this many seconds keeps its tab.
const DAY: u64 = 24 * 60 * 60;

/// A worktree's chat list, once it has loaded.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ChatList<'a> {
    pub(crate) sessions: &'a [SessionInfo],
    /// The chat that was active last, in any worktree.
    pub(crate) last_active: Option<&'a Path>,
    /// Now, in Unix seconds.
    pub(crate) now: u64,
}

/// A migrated worktree's first layout.
#[derive(Debug)]
pub(crate) struct Migration {
    pub(crate) layout: Layout,
    /// One [`Effect::ArchiveChat`] per chat that did not keep a tab.
    pub(crate) effects: Vec<Effect>,
    /// How many chats it archived.
    pub(crate) archived: usize,
}

/// What loading a worktree's chat list did to its layout.
#[derive(Debug, PartialEq)]
pub(crate) struct ChatsLoaded {
    pub(crate) effects: Vec<Effect>,
    /// `Some(n)` when the worktree had no layout and was migrated, archiving `n` chats.
    pub(crate) migrated: Option<usize>,
}

impl LayoutStore {
    /// Once `root`'s chat list has loaded: reconciles its layout, or migrates it if it has none
    /// yet (Q49). The entry is the per-worktree marker, so a worktree is migrated at most once.
    ///
    /// After a `layout.json` that could not be parsed, insert an empty layout for each
    /// workspace first: reconcile alone then rebuilds them from their chats, archiving nothing.
    /// `migrated` tells the caller to show the one-time "N older chats moved to History"
    /// notice, if this is the first launch after the upgrade.
    pub(crate) fn chats_loaded(
        &mut self,
        root: &Path,
        chats: &ChatList,
        probe: &dyn Probe,
    ) -> ChatsLoaded {
        if let Some(worktree) = self.worktrees.get_mut(root) {
            return ChatsLoaded {
                effects: reconcile(&mut worktree.layout, root, chats.sessions, probe),
                migrated: None,
            };
        }
        let migration = migrate(chats);
        self.insert(root.to_path_buf(), migration.layout);
        ChatsLoaded {
            effects: migration.effects,
            migrated: Some(migration.archived),
        }
    }
}

/// Builds the first layout of a worktree from its chat list.
///
/// A non-archived, non-owned chat keeps a tab if it is pinned in settings (as a pinned tab),
/// changed in the last 24 hours, has a crash journal or is the global last-active chat. If none
/// does, the newest chat keeps one, so the worktree is not left empty. Every other such chat is
/// archived. The tabs are one group, pinned first, then newest first; the last-active chat is
/// shown, else the newest. It reads only what [`SessionInfo`] holds: headers and file metadata.
pub(crate) fn migrate(chats: &ChatList) -> Migration {
    let mut listed = HashSet::new();
    let candidates: Vec<&SessionInfo> = chats
        .sessions
        .iter()
        .filter(|s| !s.archived && !s.owned && listed.insert(&s.file))
        .collect();
    let is_last_active = |s: &SessionInfo| chats.last_active == Some(s.file.as_path());
    let keeps = |s: &SessionInfo| {
        s.pinned
            || chats.now.saturating_sub(s.modified) <= DAY
            || s.crash_journal
            || is_last_active(s)
    };
    let (mut kept, mut archived): (Vec<&SessionInfo>, Vec<&SessionInfo>) =
        candidates.iter().partition(|s| keeps(s));
    if kept.is_empty()
        && let Some(newest) = newest(&archived)
    {
        archived.retain(|s| s.file != newest.file);
        kept.push(newest);
    }
    kept.sort_by_key(|s| (!s.pinned, Reverse(s.modified)));

    let mut layout = Layout::new();
    let group = layout.active_group();
    for session in &kept {
        let tab = Tab {
            pinned: session.pinned,
            ..chat_tab(session)
        };
        layout.insert(group, usize::MAX, tab);
    }
    let shown = kept
        .iter()
        .copied()
        .find(|s| is_last_active(s))
        .or_else(|| newest(&kept));
    if let Some(shown) = shown
        && let Some(tab) = layout.find(&chat_key(shown))
    {
        layout.focus(tab);
    }

    let effects: Vec<Effect> = archived
        .iter()
        .map(|s| Effect::ArchiveChat(ChatRef::SessionFile(s.file.clone())))
        .collect();
    Migration {
        layout,
        archived: effects.len(),
        effects,
    }
}

/// The most recently changed chat; the first listed on a tie.
fn newest<'a>(sessions: &[&'a SessionInfo]) -> Option<&'a SessionInfo> {
    sessions.iter().copied().reduce(|newest, s| {
        if s.modified > newest.modified {
            s
        } else {
            newest
        }
    })
}

#[cfg(test)]
mod tests;
