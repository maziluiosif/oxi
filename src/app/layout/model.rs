//! One worktree's layout: its tabs, the groups that hold them and the split tree that places
//! the groups side by side and above each other.
//!
//! The fields are visible to the rest of the layout module (commands, reconcile, persistence)
//! and nowhere else: the UI reads a layout through the accessors and changes it only through
//! commands, which keep the invariants listed on [`Layout`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::status::Outcome;

/// A tab, unique within its worktree's layout. Ids are never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct TabId(pub(super) u32);

impl TabId {
    pub(crate) fn number(self) -> u32 {
        self.0
    }
}

/// A group of tabs, unique within its worktree's layout. Ids are never reused, so a group that
/// was removed and a group created later never compare equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct GroupId(pub(super) u32);

#[cfg(test)]
impl GroupId {
    pub(crate) fn for_test(id: u32) -> Self {
        Self(id)
    }
}

/// A chat, as a tab refers to it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ChatRef {
    /// A new chat. It has no session file until its first message is sent; the app picks the id.
    InMemory(u64),
    /// A chat with a session file.
    SessionFile(PathBuf),
}

/// What a diff compares a file with.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DiffSource {
    /// Unstaged changes: the index against the editable buffer. Stage / Discard per change.
    WorkTree,
    /// Staged changes: `HEAD` against the index, read-only. Unstage per change.
    Staged,
    /// Changes since a branch's merge base or an agent turn (`turn:<tree>`), against the
    /// editable buffer. Discard per change.
    Compare {
        base: String,
        old_path: Option<String>,
    },
    /// Unsaved edits: the saved file against the buffer. Discard per change.
    Unsaved,
}

/// What a tab shows. Two tabs of one worktree never have the same key, except terminals
/// and browser tabs.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TabKey {
    Chat(ChatRef),
    /// A file, by absolute path.
    File(PathBuf),
    /// A New File buffer that has not been saved yet, numbered per worktree.
    Untitled(u32),
    /// A file's changes, by absolute path.
    Diff {
        path: PathBuf,
        source: DiffSource,
    },
    /// A whole commit's changes, by commit id.
    Commit(String),
    /// A terminal. Every terminal tab is its own: its identity is its tab id.
    Terminal,
    /// A web page. Like a terminal, its identity is its tab id: two tabs can show the same URL.
    Browser,
    /// The scratchpad, one document shared by every worktree.
    Scratchpad,
}

/// An editor document, which one or more tabs show.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DocRef {
    Path(PathBuf),
    Untitled(u32),
}

impl TabKey {
    /// The chat a chat tab shows.
    pub(crate) fn chat(&self) -> Option<&ChatRef> {
        match self {
            Self::Chat(chat) => Some(chat),
            _ => None,
        }
    }

    /// Whether the editor shows this tab: a file, untitled buffer, the scratchpad, a diff or a
    /// commit. Chats, terminals and web pages have views of their own.
    pub(crate) fn in_editor(&self) -> bool {
        match self {
            Self::File(_)
            | Self::Untitled(_)
            | Self::Scratchpad
            | Self::Diff { .. }
            | Self::Commit(_) => true,
            Self::Chat(_) | Self::Terminal | Self::Browser => false,
        }
    }

    /// The document this tab shows, as the key of the document's own tab: a diff, Staged
    /// included, shows its file's.
    pub(crate) fn shown_document(&self) -> Option<TabKey> {
        match self {
            Self::File(path) | Self::Diff { path, .. } => Some(Self::File(path.clone())),
            Self::Untitled(_) | Self::Scratchpad => Some(self.clone()),
            Self::Chat(_) | Self::Commit(_) | Self::Terminal | Self::Browser => None,
        }
    }

    /// The document whose unsaved changes closing this tab could lose: the one it shows
    /// ([`Self::shown_document`]), except that a Staged diff compares the index with `HEAD`
    /// and edits nothing, and the scratchpad saves itself. A file tab and every diff whose
    /// right side is the file's editable buffer (Working Tree, Compare and turn diffs, unsaved
    /// vs disk) share one document.
    pub(crate) fn document(&self) -> Option<DocRef> {
        if let Self::Diff {
            source: DiffSource::Staged,
            ..
        } = self
        {
            return None;
        }
        match self.shown_document()? {
            Self::File(path) => Some(DocRef::Path(path)),
            Self::Untitled(n) => Some(DocRef::Untitled(n)),
            _ => None,
        }
    }

    /// Whether at most one tab of a worktree may have this key.
    pub(super) fn is_unique(&self) -> bool {
        !matches!(self, Self::Terminal | Self::Browser)
    }

    /// Whether a tab with this key can be a preview.
    pub(super) fn can_preview(&self) -> bool {
        !matches!(self, Self::Chat(_) | Self::Browser)
    }
}

/// A file tab's file as it was on disk: its modification time (Unix seconds) and length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DiskStamp {
    pub(crate) mtime: u64,
    pub(crate) len: u64,
}

/// An unsaved buffer kept in a side file while oxi is closed (hot exit).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Draft {
    /// The file the buffer's unsaved changes are against, as it was on disk. `None` for an
    /// untitled buffer, and for a file that was not on disk.
    pub(crate) disk: Option<DiskStamp>,
}

impl Draft {
    /// Whether the file on disk, as it is `now` (`None`: not there), is no longer the one the
    /// buffer's changes are against: someone changed it while oxi was closed. A file that is
    /// gone is no change: its buffer is kept, unsaved, with a missing file.
    pub(crate) fn changed_on_disk(&self, now: Option<DiskStamp>) -> bool {
        match (self.disk, now) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(then), Some(now)) => then != now,
        }
    }
}

/// A tab of a group.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tab {
    pub(super) key: TabKey,
    pub(super) pinned: bool,
    /// Replaced by the next preview opened in its group. Chats and web pages are never previews.
    pub(super) preview: bool,
    /// An owned chat (orchestrator worker, delegated task) shown from its lead: closing the tab
    /// closes only the view, and the tab is never saved.
    pub(super) view_only: bool,
    /// A terminal an agent started: it runs the agent's command, and the tab is never saved.
    pub(super) agents_terminal: bool,
    /// A file or untitled tab whose unsaved buffer is kept in a side file (hot exit): reconcile
    /// keeps it even when its file is gone, and closing it deletes the side file.
    pub(super) draft: Option<Draft>,
    /// A terminal's working directory, when known.
    pub(super) cwd: Option<PathBuf>,
    /// A terminal's last title (what ran in it), kept so a restored tab is named the same until
    /// its shell starts again. A browser tab's page's last title.
    pub(super) title: Option<String>,
    /// What the user named a terminal tab, shown instead of its title. Never empty.
    pub(super) name: Option<String>,
    /// A browser tab's page's last URL; `None` for an empty page.
    pub(super) url: Option<String>,
    /// How a chat tab's last turn ended; `None` before its first turn ends.
    pub(super) last_outcome: Option<Outcome>,
    /// A chat that finished, failed or started needing the user while nobody looked: its
    /// title is bold until it is looked at.
    pub(super) unseen: bool,
}

impl Tab {
    /// A permanent, unpinned tab with nothing else known about it.
    pub(super) fn new(key: TabKey) -> Self {
        Self {
            key,
            pinned: false,
            preview: false,
            view_only: false,
            agents_terminal: false,
            draft: None,
            cwd: None,
            title: None,
            name: None,
            url: None,
            last_outcome: None,
            unseen: false,
        }
    }

    pub(crate) fn key(&self) -> &TabKey {
        &self.key
    }

    pub(crate) fn pinned(&self) -> bool {
        self.pinned
    }

    pub(crate) fn preview(&self) -> bool {
        self.preview
    }

    pub(crate) fn view_only(&self) -> bool {
        self.view_only
    }

    /// Whether an agent started this terminal.
    pub(crate) fn agents_terminal(&self) -> bool {
        self.agents_terminal
    }

    /// The unsaved buffer kept for this tab across restarts, if any.
    pub(crate) fn draft(&self) -> Option<Draft> {
        self.draft
    }

    /// The directory a terminal tab's shell starts in.
    pub(crate) fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    /// A terminal or browser tab's last title, kept across restarts.
    pub(crate) fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// The user's name for a terminal tab, kept across restarts.
    pub(crate) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// A browser tab's page's last URL, kept across restarts.
    pub(crate) fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }

    pub(crate) fn last_outcome(&self) -> Option<Outcome> {
        self.last_outcome
    }

    pub(crate) fn unseen(&self) -> bool {
        self.unseen
    }
}

/// An ordered strip of tabs, pinned ones first.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Group {
    pub(super) tabs: Vec<TabId>,
    /// `None` only while the group is empty.
    pub(super) active: Option<TabId>,
}

impl Group {
    pub(crate) fn tabs(&self) -> &[TabId] {
        &self.tabs
    }

    pub(crate) fn active(&self) -> Option<TabId> {
        self.active
    }
}

/// How a split places its two sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitDir {
    /// The first on the left, the second on the right.
    SideBySide,
    /// The first on top, the second below it.
    TopBottom,
}

/// A side of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    /// The split that puts something on this side.
    pub(crate) fn dir(self) -> SplitDir {
        match self {
            Self::Left | Self::Right => SplitDir::SideBySide,
            Self::Top | Self::Bottom => SplitDir::TopBottom,
        }
    }

    /// Whether what is on this side is the first of that split.
    pub(crate) fn is_first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }

    /// What is `here`, on this side, and the `other` in the order of that split.
    pub(crate) fn in_order<T>(self, here: T, other: T) -> (T, T) {
        if self.is_first() {
            (here, other)
        } else {
            (other, here)
        }
    }
}

/// A split, named by two groups it separates: the last of its first side and the first of its
/// second. The name holds while both groups exist, whatever is split or removed around them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SplitId(pub(super) GroupId, pub(super) GroupId);

/// The split tree: how the groups share the centre. Its order, left before right and top before
/// bottom, is the reading order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SplitNode {
    Leaf(GroupId),
    /// `ratio` is `a`'s share of the width (side by side) or the height (top and bottom).
    Split {
        dir: SplitDir,
        ratio: f32,
        a: Box<SplitNode>,
        b: Box<SplitNode>,
    },
}

impl SplitNode {
    /// The name of this split; None for a group.
    pub(crate) fn split_id(&self) -> Option<SplitId> {
        let Self::Split { a, b, .. } = self else {
            return None;
        };
        let (mut before, mut after) = (Vec::new(), Vec::new());
        a.leaves(&mut before);
        b.leaves(&mut after);
        Some(SplitId(*before.last()?, *after.first()?))
    }

    fn leaves(&self, out: &mut Vec<GroupId>) {
        match self {
            Self::Leaf(group) => out.push(*group),
            Self::Split { a, b, .. } => {
                a.leaves(out);
                b.leaves(out);
            }
        }
    }

    /// This tree without `group`'s leaf: its parent split collapses into the sibling. `None`
    /// when the tree was that leaf alone.
    fn without(self, group: GroupId) -> Option<SplitNode> {
        match self {
            Self::Leaf(g) if g == group => None,
            Self::Leaf(_) => Some(self),
            Self::Split { dir, ratio, a, b } => match (a.without(group), b.without(group)) {
                (Some(a), Some(b)) => Some(Self::Split {
                    dir,
                    ratio,
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    fn leaf_mut(&mut self, group: GroupId) -> Option<&mut SplitNode> {
        match self {
            Self::Leaf(g) if *g == group => Some(self),
            Self::Leaf(_) => None,
            Self::Split { a, b, .. } => a.leaf_mut(group).or_else(|| b.leaf_mut(group)),
        }
    }

    fn contains(&self, group: GroupId) -> bool {
        match self {
            Self::Leaf(g) => *g == group,
            Self::Split { a, b, .. } => a.contains(group) || b.contains(group),
        }
    }

    /// Whether this is the split with this name: it has one of the two groups on each side.
    fn is_named(&self, split: SplitId) -> bool {
        match self {
            Self::Leaf(_) => false,
            Self::Split { a, b, .. } => a.contains(split.0) && b.contains(split.1),
        }
    }

    /// The split with this name.
    fn split_mut(&mut self, split: SplitId) -> Option<&mut SplitNode> {
        if self.is_named(split) {
            return Some(self);
        }
        match self {
            Self::Leaf(_) => None,
            Self::Split { a, b, .. } => a.split_mut(split).or_else(|| b.split_mut(split)),
        }
    }

    /// Evens out the row or column that `split` is in, if it ends inside this node. If it may go
    /// on above, returns its direction and changes nothing.
    fn even_out(&mut self, split: SplitId) -> Option<SplitDir> {
        let named = self.is_named(split);
        let Self::Split { dir, a, b, .. } = self else {
            return None;
        };
        if named {
            return Some(*dir);
        }
        for side in [a, b] {
            match side.even_out(split) {
                Some(run) if run == *dir => return Some(run),
                Some(run) => {
                    side.share_evenly(run);
                }
                None => {}
            }
        }
        None
    }

    /// Gives every group or nested split of the row or column (`dir`) this node is the top of an
    /// equal share. Returns how many there are.
    fn share_evenly(&mut self, dir: SplitDir) -> usize {
        match self {
            Self::Split {
                dir: d,
                ratio,
                a,
                b,
            } if *d == dir => {
                let (before, after) = (a.share_evenly(dir), b.share_evenly(dir));
                *ratio = clamp_split_ratio(before as f32 / (before + after) as f32);
                before + after
            }
            _ => 1,
        }
    }

    /// Whether a split in direction `dir` has just the group `first` and just the group `second`
    /// as its sides.
    fn pairs(&self, dir: SplitDir, first: GroupId, second: GroupId) -> bool {
        let Self::Split { dir: d, a, b, .. } = self else {
            return false;
        };
        (*d == dir && **a == Self::Leaf(first) && **b == Self::Leaf(second))
            || a.pairs(dir, first, second)
            || b.pairs(dir, first, second)
    }
}

/// The share each side gets in a new split.
pub(super) const EVEN_SPLIT: f32 = 0.5;

/// The smallest share either side of a split keeps. Dragging the divider and loading
/// `layout.json` (reconcile step 10) both keep the ratio within
/// [`MIN_SPLIT_RATIO`, 1 − `MIN_SPLIT_RATIO`], so a dragged ratio survives a restart unchanged.
/// It leaves room for twenty equal groups in a row; what limits a drag is how small the UI lets a
/// group get.
pub(super) const MIN_SPLIT_RATIO: f32 = 0.05;

/// `ratio` kept within the split ratio bounds.
pub(super) fn clamp_split_ratio(ratio: f32) -> f32 {
    ratio.clamp(MIN_SPLIT_RATIO, 1.0 - MIN_SPLIT_RATIO)
}

/// One worktree's tabs and groups. Two layouts are equal whatever order their groups had the focus
/// in: that isn't saved.
///
/// Invariants, kept by every command:
/// - There is at least one group; the only group may be empty (the landing view). Any other
///   group has tabs: one losing its last tab is removed and the split collapses.
/// - Each key is on at most one tab, except terminals and browser tabs.
/// - A group has at most one preview tab; chats and web pages are never previews.
/// - Pinned tabs sit first in their group.
/// - A group's active tab is one of its tabs, and the active group is one of the groups.
/// - The split tree shows every group once.
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    pub(super) root: SplitNode,
    pub(super) groups: BTreeMap<GroupId, Group>,
    pub(super) active_group: GroupId,
    /// The groups that had the focus before the active one since oxi started, the most recent
    /// first. Tabs move between groups, so the order they were in front in can't tell.
    pub(super) focused_before: Vec<GroupId>,
    pub(super) tabs: BTreeMap<TabId, Tab>,
    /// The next tab or group id.
    pub(super) next_id: u32,
}

impl PartialEq for Layout {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            root,
            groups,
            active_group,
            focused_before: _,
            tabs,
            next_id,
        } = self;
        *root == other.root
            && *groups == other.groups
            && *active_group == other.active_group
            && *tabs == other.tabs
            && *next_id == other.next_id
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self::new()
    }
}

impl Layout {
    /// A layout with one empty group.
    pub(crate) fn new() -> Self {
        let group = GroupId(0);
        Self {
            root: SplitNode::Leaf(group),
            groups: BTreeMap::from([(group, Group::default())]),
            active_group: group,
            focused_before: Vec::new(),
            tabs: BTreeMap::new(),
            next_id: 1,
        }
    }

    /// The groups, in reading order.
    pub(crate) fn groups(&self) -> Vec<GroupId> {
        let mut out = Vec::new();
        self.root.leaves(&mut out);
        out
    }

    /// How the groups share the centre.
    pub(crate) fn tree(&self) -> &SplitNode {
        &self.root
    }

    pub(crate) fn group(&self, group: GroupId) -> Option<&Group> {
        self.groups.get(&group)
    }

    pub(crate) fn active_group(&self) -> GroupId {
        self.active_group
    }

    /// The active tab of the active group.
    pub(crate) fn active_tab(&self) -> Option<TabId> {
        self.groups.get(&self.active_group)?.active
    }

    pub(crate) fn tab(&self, tab: TabId) -> Option<&Tab> {
        self.tabs.get(&tab)
    }

    /// The tab with this key (the first one, for terminals and web pages).
    pub(crate) fn find(&self, key: &TabKey) -> Option<TabId> {
        self.tabs
            .iter()
            .find_map(|(id, tab)| (tab.key == *key).then_some(*id))
    }

    pub(crate) fn group_of(&self, tab: TabId) -> Option<GroupId> {
        self.groups
            .iter()
            .find_map(|(id, group)| group.tabs.contains(&tab).then_some(*id))
    }

    pub(crate) fn is_split(&self) -> bool {
        self.groups.len() > 1
    }

    /// Whether `tab` can split `group` on `side`. Not if that would leave the layout as it is:
    /// a group's only tab can't split its own group, nor the group it shares a split with on the
    /// side where it already is.
    pub(crate) fn can_split(&self, tab: TabId, group: GroupId, side: Side) -> bool {
        let Some(from) = self.group_of(tab) else {
            return false;
        };
        if !self.groups.contains_key(&group) {
            return false;
        }
        if self.groups.get(&from).is_some_and(|g| g.tabs.len() > 1) {
            return true;
        }
        let (first, second) = side.in_order(from, group);
        from != group && !self.root.pairs(side.dir(), first, second)
    }

    /// The first side's share of the outermost split, while split.
    #[cfg(test)]
    pub(crate) fn split_ratio(&self) -> Option<f32> {
        match self.root {
            SplitNode::Split { ratio, .. } => Some(ratio),
            SplitNode::Leaf(_) => None,
        }
    }

    // Building blocks for the commands. Each keeps the invariants.

    /// Sets the first side's share of `split`, kept within the split ratio bounds
    /// ([`MIN_SPLIT_RATIO`]). An unusable ratio, or a split that is gone, changes nothing.
    pub(super) fn set_ratio(&mut self, split: SplitId, share: f32) {
        if let Some(SplitNode::Split { ratio, .. }) = self.root.split_mut(split)
            && share.is_finite()
        {
            *ratio = clamp_split_ratio(share);
        }
    }

    /// Gives every group or nested split in the row or column of `split` an equal share.
    pub(super) fn even_out(&mut self, split: SplitId) {
        if let Some(dir) = self.root.even_out(split) {
            self.root.share_evenly(dir);
        }
    }

    fn next_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// The other group, seen from `source`: the most recently focused one but it.
    pub(crate) fn other_group(&self, source: GroupId) -> Option<GroupId> {
        self.groups_by_recency().into_iter().find(|g| *g != source)
    }

    /// The group after `group` in reading order; after the last, the first. None if it is alone.
    pub(crate) fn next_group(&self, group: GroupId) -> Option<GroupId> {
        let groups = self.groups();
        let at = groups.iter().position(|g| *g == group)?;
        let next = groups[(at + 1) % groups.len()];
        (next != group).then_some(next)
    }

    /// The groups, the most recently focused first: the active one, then those that had the
    /// focus before it, then those without it since oxi started, in reading order.
    pub(crate) fn groups_by_recency(&self) -> Vec<GroupId> {
        let mut out = vec![self.active_group];
        for group in self.focused_before.iter().copied().chain(self.groups()) {
            if !out.contains(&group) {
                out.push(group);
            }
        }
        out
    }

    /// Adds an empty group on `side` of `group`, which gives it half its space, and returns it.
    /// The caller puts a tab in it before the command ends. None if there is no such `group`.
    pub(super) fn split_group(&mut self, group: GroupId, side: Side) -> Option<GroupId> {
        let new = GroupId(self.next_id);
        let leaf = self.root.leaf_mut(group)?;
        let old = Box::new(SplitNode::Leaf(group));
        let added = Box::new(SplitNode::Leaf(new));
        let (a, b) = side.in_order(added, old);
        *leaf = SplitNode::Split {
            dir: side.dir(),
            ratio: EVEN_SPLIT,
            a,
            b,
        };
        self.next_id += 1;
        self.groups.insert(new, Group::default());
        Some(new)
    }

    /// Adds a tab to `group` at `index`, kept within its pinned or unpinned section, and returns
    /// its id. `usize::MAX` means the end of that section.
    pub(super) fn insert(&mut self, group: GroupId, index: usize, tab: Tab) -> TabId {
        let id = TabId(self.next_id());
        let pinned = tab.pinned;
        self.tabs.insert(id, tab);
        self.place(group, index, id, pinned);
        id
    }

    /// Puts `tab`, which is in no group, into `group` (else the active group) at `index` within
    /// its section.
    fn place(&mut self, group: GroupId, index: usize, tab: TabId, pinned: bool) {
        let group = if self.groups.contains_key(&group) {
            group
        } else {
            self.active_group
        };
        let pinned_count = self.pinned_count(group);
        let Some(g) = self.groups.get_mut(&group) else {
            return;
        };
        let (lo, hi) = if pinned {
            (0, pinned_count)
        } else {
            (pinned_count, g.tabs.len())
        };
        g.tabs.insert(index.clamp(lo, hi), tab);
        if g.active.is_none() {
            g.active = Some(tab);
        }
    }

    fn pinned_count(&self, group: GroupId) -> usize {
        self.groups.get(&group).map_or(0, |g| {
            g.tabs
                .iter()
                .take_while(|id| self.tabs.get(id).is_some_and(|t| t.pinned))
                .count()
        })
    }

    /// Takes `tab` out of its group, which then shows its neighbour; a group left empty is
    /// removed unless it is the only one. Returns the group and index it was at. The tab stays
    /// in `tabs`.
    pub(super) fn detach(&mut self, tab: TabId) -> Option<(GroupId, usize)> {
        let group = self.group_of(tab)?;
        let g = self.groups.get_mut(&group)?;
        let index = g.tabs.iter().position(|t| *t == tab)?;
        g.tabs.remove(index);
        if g.active == Some(tab) {
            g.active = g
                .tabs
                .get(index.min(g.tabs.len().saturating_sub(1)))
                .copied();
        }
        if g.tabs.is_empty() && self.groups.len() > 1 {
            self.remove_group(group);
        }
        Some((group, index))
    }

    /// Removes `group`: what it was split from takes its space. The only group stays.
    pub(super) fn remove_group(&mut self, group: GroupId) {
        let root = std::mem::replace(&mut self.root, SplitNode::Leaf(group));
        if let Some(root) = root.without(group) {
            self.root = root;
            self.groups.remove(&group);
            self.fix_focus();
        }
    }

    /// Forgets the focus of groups that are gone. If the active one is, the most recently focused
    /// one that remains becomes active.
    pub(super) fn fix_focus(&mut self) {
        self.focused_before.retain(|g| self.groups.contains_key(g));
        if !self.groups.contains_key(&self.active_group) {
            self.active_group = if self.focused_before.is_empty() {
                self.groups()[0]
            } else {
                self.focused_before.remove(0)
            };
        }
    }

    /// Removes `tab`; see [`Self::detach`].
    pub(super) fn remove(&mut self, tab: TabId) -> Option<(GroupId, usize, Tab)> {
        let (group, index) = self.detach(tab)?;
        let removed = self.tabs.remove(&tab)?;
        Some((group, index, removed))
    }

    /// Moves `tab` to `group` at `index` within its section.
    pub(super) fn relocate(&mut self, tab: TabId, group: GroupId, index: usize) {
        let Some(pinned) = self.tabs.get(&tab).map(|t| t.pinned) else {
            return;
        };
        let same_group = self.group_of(tab) == Some(group);
        let Some(target) = self.groups.get_mut(&group) else {
            return;
        };
        if same_group {
            target.tabs.retain(|t| *t != tab);
        } else {
            // Detaching may remove the source group, never the target: it holds tabs.
            self.detach(tab);
        }
        self.place(group, index, tab, pinned);
    }

    /// Puts `new` where `old` is, in the same group, and drops `old`. Returns the new tab's id.
    pub(super) fn replace(&mut self, old: TabId, new: Tab) -> Option<TabId> {
        let group = self.group_of(old)?;
        let id = TabId(self.next_id());
        self.tabs.remove(&old);
        self.tabs.insert(id, new);
        let g = self.groups.get_mut(&group)?;
        for slot in &mut g.tabs {
            if *slot == old {
                *slot = id;
            }
        }
        if g.active == Some(old) {
            g.active = Some(id);
        }
        Some(id)
    }

    /// Makes `tab` its group's active tab and its group the active group.
    pub(super) fn focus(&mut self, tab: TabId) -> bool {
        let Some(group) = self.show_in_group(tab) else {
            return false;
        };
        if group != self.active_group {
            self.focused_before.retain(|g| *g != group);
            self.focused_before.insert(0, self.active_group);
            self.active_group = group;
        }
        true
    }

    /// Makes `tab` its group's active tab, whichever group is active. Returns the group.
    pub(super) fn show_in_group(&mut self, tab: TabId) -> Option<GroupId> {
        let group = self.group_of(tab)?;
        self.groups.get_mut(&group)?.active = Some(tab);
        Some(group)
    }

    /// `group`'s preview tab.
    pub(super) fn preview_in(&self, group: GroupId) -> Option<TabId> {
        self.groups
            .get(&group)?
            .tabs
            .iter()
            .copied()
            .find(|id| self.tabs.get(id).is_some_and(|t| t.preview))
    }

    pub(super) fn tab_mut(&mut self, tab: TabId) -> Option<&mut Tab> {
        self.tabs.get_mut(&tab)
    }

    /// Removes `group` after moving its tabs to the end of `into`, keeping pinned tabs first.
    /// `into` keeps its own preview: an incoming preview becomes permanent if `into` has one.
    pub(super) fn merge_into(&mut self, group: GroupId, into: GroupId) {
        let Some(moving) = self.groups.get(&group).map(|g| g.tabs.clone()) else {
            return;
        };
        let into_has_preview = self.preview_in(into).is_some();
        let was_active = self.active_group == group;
        let shown = self.groups.get(&group).and_then(|g| g.active);
        for tab in moving {
            if into_has_preview && let Some(t) = self.tabs.get_mut(&tab) {
                t.preview = false;
            }
            self.relocate(tab, into, usize::MAX);
        }
        if was_active && let Some(tab) = shown {
            self.focus(tab);
        }
    }
}
