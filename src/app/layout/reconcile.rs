//! Reconcile: repairs a worktree's loaded layout against what is really there.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::model::{
    ChatRef, Group, GroupId, Layout, SplitNode, Tab, TabId, TabKey, clamp_split_ratio,
};
use super::{Effect, LayoutStore};

/// The split ratio of a split whose ratio is unusable.
const EVEN: f32 = 0.5;

/// What the session list knows about one chat of a worktree: its header and file metadata,
/// never its messages. Times are Unix seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SessionInfo {
    pub(crate) file: PathBuf,
    /// The session file's last change.
    pub(crate) modified: u64,
    pub(crate) archived: bool,
    /// When this app archived it (`archived_at` in `layout.json`), if it did. Only a chat
    /// archived here comes back when another client continues it.
    pub(crate) archived_at: Option<u64>,
    /// When its newest user message was written, as far as the app can tell. The app reads the
    /// end of a session file only when its mtime changed, and dates a user message it had not
    /// seen before with that mtime. Only reconcile reads this.
    pub(crate) last_user_message: Option<u64>,
    /// Owned by a lead (orchestrator worker, delegated task).
    pub(crate) owned: bool,
    /// Pinned in settings. Only migration reads this.
    pub(crate) pinned: bool,
    /// A crash journal says its last turn never finished. Only migration reads this.
    pub(crate) crash_journal: bool,
}

/// Whether a path exists, as far as the app could tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Presence {
    Present,
    Missing,
    /// No answer (an unreachable remote, a probe that failed or was not run): keep.
    Unknown,
}

/// Answers reconcile's presence questions. The app probes [`paths_to_probe`] off the UI thread
/// and answers from the results.
pub(crate) trait Probe {
    fn presence(&self, path: &Path) -> Presence;
}

/// A path that was not probed is unknown.
impl Probe for HashMap<PathBuf, Presence> {
    fn presence(&self, path: &Path) -> Presence {
        self.get(path).copied().unwrap_or(Presence::Unknown)
    }
}

impl LayoutStore {
    /// Step 1: forgets the layouts of roots that are no longer workspaces. A root whose folder
    /// is missing is still a workspace and keeps its layout until it is removed in oxi.
    pub(crate) fn retain_workspaces(&mut self, workspaces: &[PathBuf]) {
        self.worktrees.retain(|root, _| workspaces.contains(root));
        self.history
            .retain_roots(|root| workspaces.iter().any(|kept| kept == root));
        if self
            .active
            .as_ref()
            .is_some_and(|root| !workspaces.contains(root))
        {
            self.active = None;
        }
    }

    /// The probe's answers about `root`'s layout arrived (probes run off the UI thread, so a
    /// layout is first reconciled with every path unknown): reconciles it again with them, so
    /// the tabs of chats, files and directories found missing go. A worktree with no layout is
    /// left alone.
    pub(crate) fn probe_answered(
        &mut self,
        root: &Path,
        sessions: &[SessionInfo],
        probe: &dyn Probe,
    ) -> Vec<Effect> {
        match self.worktrees.get_mut(root) {
            Some(worktree) => reconcile(&mut worktree.layout, root, sessions, probe),
            None => Vec::new(),
        }
    }

    /// The live part of reconcile on `root`'s session-list refresh; see [`refresh`]. A worktree
    /// with no layout yet is left alone: migration builds it once its chat list has loaded.
    pub(crate) fn chats_refreshed(&mut self, root: &Path, sessions: &[SessionInfo]) -> Vec<Effect> {
        match self.worktrees.get_mut(root) {
            Some(worktree) => refresh(&mut worktree.layout, sessions),
            None => Vec::new(),
        }
    }
}

/// The paths reconcile asks the probe about: the root, and the session files, files and
/// terminal directories the layout's tabs name.
pub(crate) fn paths_to_probe(layout: &Layout, root: &Path) -> Vec<PathBuf> {
    let mut paths = vec![root.to_path_buf()];
    for tab in layout.tabs.values() {
        let path = match &tab.key {
            TabKey::Chat(ChatRef::SessionFile(file)) => Some(file),
            TabKey::File(path) => Some(path),
            TabKey::Terminal => tab.cwd.as_ref(),
            _ => None,
        };
        if let Some(path) = path
            && !paths.contains(path)
        {
            paths.push(path.clone());
        }
    }
    paths
}

/// Repairs `root`'s loaded layout against its chat list and the probe: spec "Reconcile", steps
/// 2 to 10 in order (step 1 is [`LayoutStore::retain_workspaces`]). An unknown answer keeps
/// what it is about. Returns the chats to unarchive (continued elsewhere since this app
/// archived them); it never archives, so reconciling an empty layout rebuilds one from the
/// chats alone.
pub(crate) fn reconcile(
    layout: &mut Layout,
    root: &Path,
    sessions: &[SessionInfo],
    probe: &dyn Probe,
) -> Vec<Effect> {
    drop_gone_chats(layout, sessions, probe);
    let in_root = InRoot::new(root, probe);
    drop_gone_files(layout, &in_root);
    reset_gone_cwds(layout, root, &in_root);
    drop_duplicate_keys(layout);
    drop_dangling_ids(layout);
    trim_groups(layout);
    fix_active(layout);
    fix_strips(layout);
    let effects = bring_back_continued(layout, sessions);
    add_missing_chats(layout, sessions);
    clamp_ratios(&mut layout.root);
    effects
}

/// The session list's entry for a session file.
fn listed<'a>(sessions: &'a [SessionInfo], file: &Path) -> Option<&'a SessionInfo> {
    sessions.iter().find(|s| s.file == file)
}

/// Whether an archived chat comes back: this app archived it and its session gained a user
/// message after that. A rename, a header rewrite or a late turn record changes the file but
/// adds no user message, so it does not count.
fn continued(session: &SessionInfo) -> bool {
    session.archived
        && !session.owned
        && matches!(
            (session.archived_at, session.last_user_message),
            (Some(archived), Some(message)) if message > archived
        )
}

/// Whether `key` is a chat the session list has archived (and not continued since).
fn stays_archived(sessions: &[SessionInfo], key: &TabKey) -> bool {
    match key {
        TabKey::Chat(ChatRef::SessionFile(file)) => {
            listed(sessions, file).is_some_and(|s| s.archived && !continued(s))
        }
        _ => false,
    }
}

/// Step 2: drops chat tabs whose session file is known to be missing or whose chat is archived.
fn drop_gone_chats(layout: &mut Layout, sessions: &[SessionInfo], probe: &dyn Probe) {
    layout.tabs.retain(|_, tab| {
        let missing = matches!(
            &tab.key,
            TabKey::Chat(ChatRef::SessionFile(file)) if probe.presence(file) == Presence::Missing
        );
        !missing && !stays_archived(sessions, &tab.key)
    });
}

/// Answers for paths in a worktree whose folder may have vanished: while the root itself is not
/// known to be there, nothing under it is known to be missing (an unmounted volume, a remote
/// that cannot answer), so the worktree keeps its tabs.
struct InRoot<'a> {
    root: &'a Path,
    root_present: bool,
    probe: &'a dyn Probe,
}

impl<'a> InRoot<'a> {
    fn new(root: &'a Path, probe: &'a dyn Probe) -> Self {
        Self {
            root,
            root_present: probe.presence(root) == Presence::Present,
            probe,
        }
    }
}

impl Probe for InRoot<'_> {
    fn presence(&self, path: &Path) -> Presence {
        if !self.root_present && path.starts_with(self.root) {
            return Presence::Unknown;
        }
        self.probe.presence(path)
    }
}

/// Step 3: drops file tabs whose file is known to be missing, unless their unsaved buffer was
/// kept: those stay, as unsaved buffers whose file is gone.
fn drop_gone_files(layout: &mut Layout, probe: &dyn Probe) {
    layout.tabs.retain(|_, tab| match &tab.key {
        TabKey::File(path) => tab.draft.is_some() || probe.presence(path) != Presence::Missing,
        _ => true,
    });
}

/// Step 4: keeps every terminal tab; one whose directory is known to be missing starts in the
/// worktree root.
fn reset_gone_cwds(layout: &mut Layout, root: &Path, probe: &dyn Probe) {
    for tab in layout.tabs.values_mut() {
        if let (TabKey::Terminal, Some(cwd)) = (&tab.key, &mut tab.cwd)
            && probe.presence(cwd) == Presence::Missing
        {
            *cwd = root.to_path_buf();
        }
    }
}

/// Step 5: a key on several tabs keeps its first tab in strip order, left group first.
/// Terminals are never duplicates.
fn drop_duplicate_keys(layout: &mut Layout) {
    let mut visited = HashSet::new();
    let mut keys = HashSet::new();
    let mut duplicates = Vec::new();
    for group in layout.groups() {
        let Some(g) = layout.groups.get(&group) else {
            continue;
        };
        for id in &g.tabs {
            if let Some(tab) = layout.tabs.get(id)
                && visited.insert(*id)
                && tab.key.is_unique()
                && !keys.insert(&tab.key)
            {
                duplicates.push(*id);
            }
        }
    }
    for id in duplicates {
        layout.tabs.remove(&id);
    }
}

/// Step 6: drops ids that point to no tab, a tab listed twice (keeping the first), and tabs no
/// shown group lists. Ids given out later stay past every loaded one.
fn drop_dangling_ids(layout: &mut Layout) {
    let mut placed = HashSet::new();
    for group in layout.groups() {
        if let Some(g) = layout.groups.get_mut(&group) {
            g.tabs
                .retain(|id| layout.tabs.contains_key(id) && placed.insert(*id));
        }
    }
    layout.tabs.retain(|id, _| placed.contains(id));
    let tabs = layout.tabs.keys().map(|id| id.0);
    let groups = layout.groups.keys().map(|id| id.0);
    if let Some(last) = tabs.chain(groups).max() {
        layout.next_id = layout.next_id.max(last + 1);
    }
}

/// Step 7: removes empty groups and groups the split tree does not show, collapses the splits
/// they leave, and keeps at least one group.
fn trim_groups(layout: &mut Layout) {
    let shown = layout.groups();
    let first = shown
        .iter()
        .copied()
        .find(|group| layout.groups.contains_key(group));
    layout
        .groups
        .retain(|id, g| shown.contains(id) && !g.tabs.is_empty());
    if layout.groups.is_empty()
        && let Some(first) = first
    {
        layout.groups.insert(first, Group::default());
    }
    let root = std::mem::replace(&mut layout.root, SplitNode::Leaf(layout.active_group));
    let mut seen = HashSet::new();
    let mut keep = |group: GroupId| layout.groups.contains_key(&group) && seen.insert(group);
    match retain_leaves(root, &mut keep) {
        Some(root) => layout.root = root,
        // The tree names no group that exists: start over with one empty group.
        None => {
            let group = GroupId(layout.next_id);
            layout.next_id += 1;
            layout.groups = BTreeMap::from([(group, Group::default())]);
            layout.root = SplitNode::Leaf(group);
        }
    }
    fold_extra_groups(layout);
}

/// v1 shows at most two groups: the tabs of any further group move to the end of the second.
fn fold_extra_groups(layout: &mut Layout) {
    let leaves = layout.groups();
    let [first, second, ref extra @ ..] = leaves[..] else {
        return;
    };
    if extra.is_empty() {
        return;
    }
    for group in extra {
        if let Some(g) = layout.groups.remove(group)
            && let Some(into) = layout.groups.get_mut(&second)
        {
            into.tabs.extend(g.tabs);
        }
    }
    let ratio = match layout.root {
        SplitNode::Split { ratio, .. } => ratio,
        SplitNode::Leaf(_) => EVEN,
    };
    layout.root = SplitNode::Split {
        ratio,
        a: Box::new(SplitNode::Leaf(first)),
        b: Box::new(SplitNode::Leaf(second)),
    };
}

/// `node` without the leaves `keep` rejects, left to right; a split losing one side collapses
/// into the other.
fn retain_leaves(node: SplitNode, keep: &mut dyn FnMut(GroupId) -> bool) -> Option<SplitNode> {
    match node {
        SplitNode::Leaf(group) => keep(group).then_some(node),
        SplitNode::Split { ratio, a, b } => {
            match (retain_leaves(*a, keep), retain_leaves(*b, keep)) {
                (Some(a), Some(b)) => Some(SplitNode::Split {
                    ratio,
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            }
        }
    }
}

/// Step 8: a group whose active tab is missing shows its last tab; a missing active group
/// becomes the first group.
fn fix_active(layout: &mut Layout) {
    for g in layout.groups.values_mut() {
        if !g.active.is_some_and(|active| g.tabs.contains(&active)) {
            g.active = g.tabs.last().copied();
        }
    }
    if !layout.groups.contains_key(&layout.active_group) {
        layout.active_group = layout.groups()[0];
    }
}

/// Restores the strip rules a hand-edited file may break, which the commands rely on: pinned
/// tabs first, at most one preview per group (the leftmost), and no chat previews.
fn fix_strips(layout: &mut Layout) {
    for g in layout.groups.values_mut() {
        let pinned = |id: &TabId| layout.tabs.get(id).is_some_and(|t| t.pinned);
        let (mut tabs, unpinned): (Vec<TabId>, Vec<TabId>) =
            g.tabs.iter().copied().partition(pinned);
        tabs.extend(unpinned);
        g.tabs = tabs;
        let mut has_preview = false;
        for id in &g.tabs {
            if let Some(tab) = layout.tabs.get_mut(id)
                && tab.preview
            {
                tab.preview = !has_preview && tab.key.chat().is_none();
                has_preview |= tab.preview;
            }
        }
    }
}

/// Unarchives the chats continued from another client since this app archived them; one
/// without a tab gets one at the end of the active group.
fn bring_back_continued(layout: &mut Layout, sessions: &[SessionInfo]) -> Vec<Effect> {
    let mut effects = Vec::new();
    for session in sessions.iter().filter(|s| continued(s)) {
        let key = chat_key(session);
        if layout.find(&key).is_none() {
            layout.insert(layout.active_group, usize::MAX, chat_tab(session));
        }
        let unarchive = Effect::UnarchiveChat(ChatRef::SessionFile(session.file.clone()));
        if !effects.contains(&unarchive) {
            effects.push(unarchive);
        }
    }
    effects
}

/// Step 9: gives every non-archived, non-owned chat without a tab one at the end of the first
/// group, newest first.
fn add_missing_chats(layout: &mut Layout, sessions: &[SessionInfo]) {
    let mut missing: Vec<&SessionInfo> = sessions
        .iter()
        .filter(|s| !s.archived && !s.owned && layout.find(&chat_key(s)).is_none())
        .collect();
    missing.sort_by_key(|s| Reverse(s.modified));
    let first = layout.groups()[0];
    for session in missing {
        // A chat listed twice gets one tab.
        if layout.find(&chat_key(session)).is_none() {
            layout.insert(first, usize::MAX, chat_tab(session));
        }
    }
}

/// Step 10: keeps every split ratio within [0.2, 0.8], the bounds dragging keeps too.
fn clamp_ratios(node: &mut SplitNode) {
    if let SplitNode::Split { ratio, a, b } = node {
        *ratio = if ratio.is_nan() {
            EVEN
        } else {
            clamp_split_ratio(*ratio)
        };
        clamp_ratios(a);
        clamp_ratios(b);
    }
}

pub(super) fn chat_key(session: &SessionInfo) -> TabKey {
    TabKey::Chat(ChatRef::SessionFile(session.file.clone()))
}

/// A permanent, unpinned tab for a listed chat.
pub(super) fn chat_tab(session: &SessionInfo) -> Tab {
    Tab {
        key: chat_key(session),
        pinned: false,
        preview: false,
        view_only: false,
        draft: None,
        cwd: None,
        title: None,
        last_outcome: None,
        unseen: false,
    }
}

/// The live part of reconcile, for a session-list refresh (steps 2 and 9): drops the tabs of
/// archived chats, brings back chats continued elsewhere since this app archived them and adds
/// new chats. It probes nothing, and keeps the layout's invariants as the commands do. Returns
/// the chats to unarchive.
pub(crate) fn refresh(layout: &mut Layout, sessions: &[SessionInfo]) -> Vec<Effect> {
    let archived: Vec<TabId> = layout
        .tabs
        .iter()
        .filter(|(_, tab)| stays_archived(sessions, &tab.key))
        .map(|(id, _)| *id)
        .collect();
    for tab in archived {
        layout.remove(tab);
    }
    let effects = bring_back_continued(layout, sessions);
    add_missing_chats(layout, sessions);
    effects
}

#[cfg(test)]
mod tests;
