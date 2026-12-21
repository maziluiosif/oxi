//! `layout.json`: every worktree's layout and the global layout state, kept across restarts.
//!
//! The file is versioned JSON in the config directory (Q22/Q32). A change marks it dirty; it is
//! written atomically and privately a moment later, and at quit. A file that can't be read is
//! kept beside it and rebuilt; a file from a newer oxi is backed up before it is replaced. There
//! is no lock: when two oxi processes write it, the last one wins (Q63).
//!
//! Layouts are read as written, keeping their tab ids (side files are named after them):
//! reconcile repairs them (dangling ids, empty groups, missing active tabs) against the
//! worktree's chats and files.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::LayoutStore;
use super::model::{
    ChatRef, DiskStamp, Draft, Group, GroupId, Layout, SplitNode, Tab, TabId, TabKey,
};
use super::status::Outcome;

/// The file's name in the config directory.
pub(crate) const FILE_NAME: &str = "layout.json";

/// The newest file version this oxi knows.
const VERSION: u32 = 1;

/// A change is written once no other change followed it for this long…
const DEBOUNCE: Duration = Duration::from_secs(1);
/// …or once it has waited this long.
const MAX_WAIT: Duration = Duration::from_secs(5);

/// Everything `layout.json` holds. Times are Unix seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LayoutFile {
    /// The one-time "moved to History" notice was handled. Migration itself runs for each
    /// worktree without a layout (Q49).
    pub(crate) migrated_v1: bool,
    /// The worktree shown at quit.
    pub(crate) active_worktree: Option<PathBuf>,
    /// When each worktree was last visited.
    pub(crate) last_visited: BTreeMap<PathBuf, u64>,
    /// When each chat this app archived was archived, by session file (Q55, Q61).
    pub(crate) archived_at: BTreeMap<PathBuf, u64>,
    /// Each worktree's layout, by root.
    pub(crate) worktrees: BTreeMap<PathBuf, Layout>,
}

/// What [`LayoutJson::load`] found.
#[derive(Debug)]
pub(crate) struct Loaded {
    pub(crate) file: LayoutFile,
    /// The saved layouts were lost to a file that couldn't be read. Give every worktree an empty
    /// layout and let reconcile fill it with its chats, so nothing is migrated or archived.
    pub(crate) rebuild: bool,
}

/// `layout.json` on disk: reads it once, then writes it when changes are due.
#[derive(Debug)]
pub(crate) struct LayoutJson {
    path: PathBuf,
    /// Changes not written yet.
    dirty: Option<Dirty>,
    /// Where the file on disk is copied before it is first replaced: a file this oxi could not
    /// read, or one from a newer oxi.
    keep_at: Option<PathBuf>,
}

/// When the changes not written yet were made.
#[derive(Clone, Copy, Debug)]
struct Dirty {
    first: Instant,
    last: Instant,
}

/// Enough of the file to tell which oxi wrote it.
#[derive(Deserialize)]
struct Version {
    version: u32,
}

impl LayoutJson {
    /// Reads the file at `path`. `now` stamps the name a damaged file is kept under.
    pub(crate) fn load(path: PathBuf, now: SystemTime) -> (Self, Loaded) {
        let (keep_at, loaded) = match fs::read(&path) {
            Ok(bytes) => read(&path, &bytes, now),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, Loaded::first_launch()),
            Err(e) => {
                log::warn!("{}: {e}; rebuilding the layouts", path.display());
                (Some(damaged_copy(&path, now)), Loaded::rebuilt())
            }
        };
        let json = Self {
            path,
            dirty: None,
            keep_at,
        };
        (json, loaded)
    }

    /// Records a change to save.
    pub(crate) fn changed(&mut self, now: Instant) {
        let dirty = self.dirty.get_or_insert(Dirty {
            first: now,
            last: now,
        });
        dirty.last = now;
    }

    /// When the changes not written yet are due: a second after the last one, and at most five
    /// seconds after the first. `None` when there is nothing to write.
    pub(crate) fn due_at(&self) -> Option<Instant> {
        self.dirty
            .map(|d| (d.last + DEBOUNCE).min(d.first + MAX_WAIT))
    }

    /// Writes the layouts if a write is due at `now`, building them with `file` only then.
    /// Returns whether it wrote. A failed write is tried again a second later.
    pub(crate) fn poll(
        &mut self,
        now: Instant,
        file: impl FnOnce() -> LayoutFile,
    ) -> Result<bool, String> {
        if self.due_at().is_none_or(|due| now < due) {
            return Ok(false);
        }
        if let Err(e) = self.write(&file()) {
            self.dirty = Some(Dirty {
                first: now,
                last: now,
            });
            return Err(e);
        }
        self.dirty = None;
        Ok(true)
    }

    /// Writes `file` now if anything changed: at quit. Returns whether it wrote.
    pub(crate) fn flush(&mut self, file: &LayoutFile) -> Result<bool, String> {
        if self.dirty.is_none() {
            return Ok(false);
        }
        self.write(file)?;
        self.dirty = None;
        Ok(true)
    }

    /// Replaces the file with `file`, first copying a file that must be kept.
    fn write(&mut self, file: &LayoutFile) -> Result<(), String> {
        let bytes = encode(file)?;
        if let Some(keep_at) = &self.keep_at {
            match fs::read(&self.path) {
                Ok(old) => crate::fsutil::write_atomic_private(keep_at, &old)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // Never replace what couldn't be kept.
                Err(e) => return Err(format!("{}: {e}", self.path.display())),
            }
            self.keep_at = None;
        }
        crate::fsutil::write_atomic_private(&self.path, &bytes)
    }
}

/// What the file at `path` holds, and where to keep it before replacing it: a newer oxi's file
/// is backed up, a file that can't be read is kept as damaged.
fn read(path: &Path, bytes: &[u8], now: SystemTime) -> (Option<PathBuf>, Loaded) {
    let backup = serde_json::from_slice::<Version>(bytes)
        .ok()
        .filter(|v| v.version > VERSION)
        .map(|v| with_suffix(path, &format!("v{}.bak", v.version)));
    match decode(bytes) {
        Ok(file) => (backup, Loaded::read(file)),
        Err(e) => {
            let keep_at = backup.unwrap_or_else(|| damaged_copy(path, now));
            log::warn!(
                "{}: {e}; rebuilding the layouts (the file is kept as {})",
                path.display(),
                keep_at.display()
            );
            (Some(keep_at), Loaded::rebuilt())
        }
    }
}

/// `<path>.<suffix>`: `layout.json.v2.bak`.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{suffix}"));
    PathBuf::from(name)
}

/// Where a damaged file found at `now` is kept: `layout.json.bad-<UTC time>`.
fn damaged_copy(path: &Path, now: SystemTime) -> PathBuf {
    let stamp = chrono::DateTime::<chrono::Utc>::from(now).format("%Y%m%d-%H%M%S");
    with_suffix(path, &format!("bad-{stamp}"))
}

impl Loaded {
    fn read(file: LayoutFile) -> Self {
        Self {
            file,
            rebuild: false,
        }
    }

    /// No file yet: every worktree is migrated.
    fn first_launch() -> Self {
        Self::read(LayoutFile::default())
    }

    /// A file that couldn't be read. Some oxi wrote it, so the upgrade has happened.
    fn rebuilt() -> Self {
        Self {
            file: LayoutFile {
                migrated_v1: true,
                ..LayoutFile::default()
            },
            rebuild: true,
        }
    }
}

/// The folder holding every worktree's side files: `<data dir>/workspace-state/`.
pub(crate) fn workspace_state_root(data_dir: &Path) -> PathBuf {
    data_dir.join("workspace-state")
}

/// The folder holding worktree `root`'s side files (terminal scrollback, unsaved buffers):
/// `<data dir>/workspace-state/--<root>--/`, named like the worktree's session directory (Q33/Q34).
pub(crate) fn workspace_state_dir(data_dir: &Path, root: &Path) -> PathBuf {
    crate::fsutil::workspace_dir(&workspace_state_root(data_dir), root)
}

/// What clearing the workspace state (Settings › Storage) deletes: the side folders of worktrees
/// that are not in `kept`, and everything but the unsaved buffers in the folders of those that
/// are. Unsaved buffers are the user's work; saving or discarding them deletes their drafts.
pub(crate) fn clearable_workspace_state(data_dir: &Path, kept: &[PathBuf]) -> Vec<PathBuf> {
    let kept: Vec<PathBuf> = kept
        .iter()
        .map(|root| workspace_state_dir(data_dir, root))
        .collect();
    let entries = |dir: &Path| -> Vec<fs::DirEntry> {
        fs::read_dir(dir).into_iter().flatten().flatten().collect()
    };
    let mut clearable = Vec::new();
    for folder in entries(&workspace_state_root(data_dir)) {
        let folder = folder.path();
        if !kept.contains(&folder) {
            clearable.push(folder);
            continue;
        }
        clearable.extend(
            entries(&folder)
                .into_iter()
                .filter(|entry| entry.file_name() != DRAFTS)
                .map(|entry| entry.path()),
        );
    }
    clearable
}

/// Where terminal tab `tab` of worktree `root` keeps its scrollback between launches:
/// `terminals/<tab-id>.bin` in the worktree's state folder.
pub(crate) fn scrollback_file(data_dir: &Path, root: &Path, tab: TabId) -> PathBuf {
    workspace_state_dir(data_dir, root)
        .join("terminals")
        .join(format!("t{}.bin", tab.0))
}

impl DiskStamp {
    /// A file modified at `modified`, `len` bytes long.
    pub(crate) fn new(modified: SystemTime, len: u64) -> Self {
        let mtime = modified
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        Self { mtime, len }
    }
}

/// Where file or untitled tab `tab` of worktree `root` keeps its unsaved buffer while oxi is
/// closed (hot exit): `drafts/<tab-id>` in the worktree's state folder.
pub(crate) fn draft_file(data_dir: &Path, root: &Path, tab: TabId) -> PathBuf {
    workspace_state_dir(data_dir, root)
        .join(DRAFTS)
        .join(format!("t{}", tab.0))
}

/// The folder of a worktree's state folder that holds its unsaved buffers.
const DRAFTS: &str = "drafts";

impl LayoutStore {
    /// A store holding `file`'s layouts, showing its active worktree.
    pub(crate) fn from_file(file: &LayoutFile) -> Self {
        let mut store = Self::default();
        for (root, layout) in &file.worktrees {
            store.insert(root.clone(), layout.clone());
        }
        store.active = file.active_worktree.clone();
        store
    }

    /// Puts this store's layouts and active worktree into `file`, keeping its other fields.
    pub(crate) fn save_into(&self, file: &mut LayoutFile) {
        file.worktrees = self
            .worktrees
            .iter()
            .map(|(root, worktree)| (root.clone(), worktree.layout.clone()))
            .collect();
        file.active_worktree = self.active.clone();
    }
}

// The file's shape. Ids are written as "t1" and "g1".

#[derive(Deserialize, Serialize)]
struct FileDto {
    version: u32,
    #[serde(default)]
    migrated_v1: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_worktree: Option<PathBuf>,
    #[serde(default)]
    last_visited: BTreeMap<PathBuf, u64>,
    #[serde(default)]
    archived_at: BTreeMap<PathBuf, u64>,
    #[serde(default)]
    worktrees: BTreeMap<PathBuf, WorktreeDto>,
}

#[derive(Deserialize, Serialize)]
struct WorktreeDto {
    root: NodeDto,
    active_group: GroupId,
    #[serde(default)]
    groups: BTreeMap<GroupId, GroupDto>,
    #[serde(default)]
    tabs: BTreeMap<TabId, TabDto>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum NodeDto {
    Leaf(GroupId),
    Split {
        /// Always "h": v1 splits side by side only.
        #[serde(default = "horizontal")]
        dir: String,
        ratio: f32,
        a: Box<NodeDto>,
        b: Box<NodeDto>,
    },
}

fn horizontal() -> String {
    "h".to_string()
}

#[derive(Deserialize, Serialize)]
struct GroupDto {
    #[serde(default)]
    tabs: Vec<TabId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active: Option<TabId>,
}

#[derive(Deserialize, Serialize)]
struct TabDto {
    #[serde(flatten)]
    kind: KindDto,
    #[serde(default, skip_serializing_if = "is_false")]
    pinned: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    preview: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum KindDto {
    Chat {
        session_file: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_outcome: Option<OutcomeDto>,
        #[serde(default, skip_serializing_if = "is_false")]
        unseen: bool,
    },
    File {
        path: PathBuf,
        /// Its unsaved buffer is kept in `drafts/<tab-id>`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft: Option<DraftDto>,
    },
    Untitled {
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft: Option<DraftDto>,
    },
    Terminal {
        /// Where its shell starts after a restart.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<PathBuf>,
        /// What it is called until its shell starts again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Scratchpad,
    /// A kind from a newer oxi: the tab is skipped.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// A kept unsaved buffer: `{}` for an untitled buffer, else the file's mtime and length on disk.
#[derive(Deserialize, Serialize)]
struct DraftDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    disk_mtime: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    disk_len: Option<u64>,
}

impl From<Draft> for DraftDto {
    fn from(draft: Draft) -> Self {
        Self {
            disk_mtime: draft.disk.map(|d| d.mtime),
            disk_len: draft.disk.map(|d| d.len),
        }
    }
}

impl DraftDto {
    fn draft(self) -> Draft {
        let disk = match (self.disk_mtime, self.disk_len) {
            (Some(mtime), Some(len)) => Some(DiskStamp { mtime, len }),
            _ => None,
        };
        Draft { disk }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum OutcomeDto {
    Done,
    Failed,
    Stopped,
    /// An outcome from a newer oxi: the chat shows none.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<Outcome> for OutcomeDto {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Done => Self::Done,
            Outcome::Failed => Self::Failed,
            Outcome::Stopped => Self::Stopped,
        }
    }
}

impl OutcomeDto {
    fn outcome(self) -> Option<Outcome> {
        match self {
            Self::Done => Some(Outcome::Done),
            Self::Failed => Some(Outcome::Failed),
            Self::Stopped => Some(Outcome::Stopped),
            Self::Unknown => None,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Serialize for TabId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("t{}", self.0))
    }
}

impl<'de> Deserialize<'de> for TabId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        parse_id(deserializer, 't').map(TabId)
    }
}

impl Serialize for GroupId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("g{}", self.0))
    }
}

impl<'de> Deserialize<'de> for GroupId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        parse_id(deserializer, 'g').map(GroupId)
    }
}

fn parse_id<'de, D: Deserializer<'de>>(deserializer: D, prefix: char) -> Result<u32, D::Error> {
    let id = String::deserialize(deserializer)?;
    id.strip_prefix(prefix)
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| D::Error::custom(format!("not a {prefix} id: {id:?}")))
}

fn encode(file: &LayoutFile) -> Result<Vec<u8>, String> {
    let dto = FileDto {
        version: VERSION,
        migrated_v1: file.migrated_v1,
        active_worktree: file.active_worktree.clone().filter(|p| is_text(p)),
        last_visited: text_keys(&file.last_visited),
        archived_at: text_keys(&file.archived_at),
        worktrees: file
            .worktrees
            .iter()
            .filter(|(root, _)| is_text(root))
            .map(|(root, layout)| (root.clone(), encode_layout(layout)))
            .collect(),
    };
    serde_json::to_vec_pretty(&dto).map_err(|e| e.to_string())
}

/// Whether JSON can hold `path`: a path that is not valid Unicode is left out rather than
/// failing the whole write.
fn is_text(path: &Path) -> bool {
    path.to_str().is_some()
}

fn text_keys<V: Clone>(map: &BTreeMap<PathBuf, V>) -> BTreeMap<PathBuf, V> {
    map.iter()
        .filter(|(path, _)| is_text(path))
        .map(|(path, value)| (path.clone(), value.clone()))
        .collect()
}

fn encode_layout(layout: &Layout) -> WorktreeDto {
    let layout = &without_unsaved_tabs(layout);
    WorktreeDto {
        root: encode_node(&layout.root),
        active_group: layout.active_group,
        groups: layout
            .groups
            .iter()
            .map(|(id, group)| {
                let dto = GroupDto {
                    tabs: group.tabs.clone(),
                    active: group.active,
                };
                (*id, dto)
            })
            .collect(),
        tabs: layout
            .tabs
            .iter()
            .filter_map(|(id, tab)| Some((*id, encode_tab(tab)?)))
            .collect(),
    }
}

/// `layout` without the tabs that are not saved. A group showing one of them shows its nearest
/// saved neighbour instead (the right one on a tie, as when a tab closes); a group left empty is
/// removed, unless it is the only one.
fn without_unsaved_tabs(layout: &Layout) -> Layout {
    let mut out = layout.clone();
    let unsaved: Vec<TabId> = layout
        .tabs
        .iter()
        .filter_map(|(id, tab)| encode_tab(tab).is_none().then_some(*id))
        .collect();
    if unsaved.is_empty() {
        return out;
    }
    for group in out.groups.values_mut() {
        if let Some(active) = group.active
            && unsaved.contains(&active)
        {
            group.active = nearest(&group.tabs, active, |t| !unsaved.contains(t));
        }
    }
    for id in &unsaved {
        out.remove(*id);
    }
    out
}

/// The tab of `tabs` nearest `from` that `keep` accepts, looking right first.
fn nearest(tabs: &[TabId], from: TabId, keep: impl Fn(&TabId) -> bool) -> Option<TabId> {
    let at = tabs.iter().position(|t| *t == from)?;
    (1..tabs.len()).find_map(|d| {
        let right = tabs.get(at + d).filter(|t| keep(t));
        let left = at
            .checked_sub(d)
            .and_then(|i| tabs.get(i))
            .filter(|t| keep(t));
        right.or(left).copied()
    })
}

fn encode_node(node: &SplitNode) -> NodeDto {
    match node {
        SplitNode::Leaf(group) => NodeDto::Leaf(*group),
        SplitNode::Split { ratio, a, b } => NodeDto::Split {
            dir: horizontal(),
            ratio: *ratio,
            a: Box::new(encode_node(a)),
            b: Box::new(encode_node(b)),
        },
    }
}

/// The tab as written, or `None` for a tab that is not saved: diffs and commits (cheap to
/// rebuild from git), owned chats (their lead shows them), chats never sent a message (they
/// have no session file to come back to) and paths JSON can't hold.
fn encode_tab(tab: &Tab) -> Option<TabDto> {
    if tab.view_only {
        return None;
    }
    let kind = match &tab.key {
        TabKey::Chat(ChatRef::SessionFile(path)) if is_text(path) => KindDto::Chat {
            session_file: path.clone(),
            last_outcome: tab.last_outcome.map(OutcomeDto::from),
            unseen: tab.unseen,
        },
        TabKey::File(path) if is_text(path) => KindDto::File {
            path: path.clone(),
            draft: tab.draft.map(DraftDto::from),
        },
        TabKey::Untitled(n) => KindDto::Untitled {
            n: *n,
            draft: tab.draft.map(DraftDto::from),
        },
        TabKey::Terminal => KindDto::Terminal {
            cwd: tab.cwd.clone().filter(|cwd| is_text(cwd)),
            title: tab.title.clone(),
        },
        TabKey::Scratchpad => KindDto::Scratchpad,
        TabKey::Chat(_) | TabKey::File(_) | TabKey::Diff { .. } | TabKey::Commit(_) => {
            return None;
        }
    };
    Some(TabDto {
        kind,
        pinned: tab.pinned,
        preview: tab.preview,
    })
}

fn decode(bytes: &[u8]) -> Result<LayoutFile, serde_json::Error> {
    let dto: FileDto = serde_json::from_slice(bytes)?;
    Ok(LayoutFile {
        migrated_v1: dto.migrated_v1,
        active_worktree: dto.active_worktree,
        last_visited: dto.last_visited,
        archived_at: dto.archived_at,
        worktrees: dto
            .worktrees
            .into_iter()
            .map(|(root, layout)| (root, decode_layout(layout)))
            .collect(),
    })
}

fn decode_layout(dto: WorktreeDto) -> Layout {
    let mut next_id = 0;
    let mut seen = |id: u32| next_id = next_id.max(id.saturating_add(1));
    seen(dto.active_group.0);
    for (id, group) in &dto.groups {
        seen(id.0);
        group
            .tabs
            .iter()
            .chain(&group.active)
            .for_each(|t| seen(t.0));
    }
    dto.tabs.keys().for_each(|t| seen(t.0));
    let root = decode_node(dto.root, &mut seen);
    let groups = dto
        .groups
        .into_iter()
        .map(|(id, group)| {
            let group = Group {
                tabs: group.tabs,
                active: group.active,
            };
            (id, group)
        })
        .collect();
    let tabs = dto
        .tabs
        .into_iter()
        .filter_map(|(id, tab)| Some((id, decode_tab(tab)?)))
        .collect();
    Layout {
        root,
        groups,
        active_group: dto.active_group,
        tabs,
        next_id,
    }
}

fn decode_node(dto: NodeDto, seen: &mut impl FnMut(u32)) -> SplitNode {
    match dto {
        NodeDto::Leaf(group) => {
            seen(group.0);
            SplitNode::Leaf(group)
        }
        NodeDto::Split { ratio, a, b, .. } => SplitNode::Split {
            ratio,
            a: Box::new(decode_node(*a, seen)),
            b: Box::new(decode_node(*b, seen)),
        },
    }
}

fn decode_tab(dto: TabDto) -> Option<Tab> {
    let (mut cwd, mut title, mut draft) = (None, None, None);
    let (mut last_outcome, mut unseen) = (None, false);
    let key = match dto.kind {
        KindDto::Chat {
            session_file,
            last_outcome: outcome,
            unseen: chat_unseen,
        } => {
            last_outcome = outcome.and_then(OutcomeDto::outcome);
            unseen = chat_unseen;
            TabKey::Chat(ChatRef::SessionFile(session_file))
        }
        KindDto::File { path, draft: kept } => {
            draft = kept.map(DraftDto::draft);
            TabKey::File(path)
        }
        KindDto::Untitled { n, draft: kept } => {
            draft = kept.map(DraftDto::draft);
            TabKey::Untitled(n)
        }
        KindDto::Terminal {
            cwd: dir,
            title: name,
        } => {
            cwd = dir;
            title = name;
            TabKey::Terminal
        }
        KindDto::Scratchpad => TabKey::Scratchpad,
        KindDto::Unknown => return None,
    };
    Some(Tab {
        key,
        pinned: dto.pinned,
        preview: dto.preview,
        view_only: false,
        draft,
        cwd,
        title,
        last_outcome,
        unseen,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime};

    use super::super::{
        ChatFacts, ChatList, ChatRef, Command, DocRef, Facts, Place, Presence, TabId, TabKey,
    };
    use super::*;

    const ROOT: &str = "/w/proj";

    /// A folder of its own for each test, removed afterwards.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = crate::fsutil::unique_temp_path(
                &std::env::temp_dir(),
                &format!("oxi-layout-{name}"),
                "d",
            );
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn json(&self) -> PathBuf {
            self.0.join(FILE_NAME)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Chats are idle and not owned unless listed in `owned`.
    #[derive(Default)]
    struct World {
        owned: Vec<ChatRef>,
    }

    impl Facts for World {
        fn chat(&self, chat: &ChatRef) -> ChatFacts {
            ChatFacts {
                owner: self.owned.contains(chat).then(|| session(99)),
                ..ChatFacts::default()
            }
        }

        fn unsaved(&self, _doc: &DocRef) -> bool {
            false
        }

        fn terminal_busy(&self, _tab: TabId) -> bool {
            false
        }
    }

    fn root() -> PathBuf {
        PathBuf::from(ROOT)
    }

    fn session(n: u32) -> ChatRef {
        ChatRef::SessionFile(PathBuf::from(format!("/sessions/s{n}.jsonl")))
    }

    fn file(name: &str) -> TabKey {
        TabKey::File(Path::new(ROOT).join(name))
    }

    /// A store with one active worktree, an empty layout, and `world`'s answers.
    struct Fixture {
        store: LayoutStore,
        world: World,
    }

    impl Fixture {
        fn new() -> Self {
            let mut store = LayoutStore::default();
            store.insert(root(), Layout::new());
            store.set_active_worktree(root());
            Self {
                store,
                world: World::default(),
            }
        }

        fn apply(&mut self, command: Command) {
            self.store.apply(&root(), command, &self.world);
        }

        fn open(&mut self, key: TabKey) -> TabId {
            self.apply(Command::Open {
                key: key.clone(),
                place: Place::Active,
            });
            self.find(&key)
        }

        fn preview(&mut self, key: TabKey) -> TabId {
            self.apply(Command::Preview {
                key: key.clone(),
                place: Place::Active,
            });
            self.find(&key)
        }

        fn find(&self, key: &TabKey) -> TabId {
            self.layout().find(key).expect("open")
        }

        fn layout(&self) -> &Layout {
            self.store
                .layout(&root())
                .expect("the worktree has a layout")
        }

        fn file(&self) -> LayoutFile {
            let mut file = LayoutFile::default();
            self.store.save_into(&mut file);
            file
        }
    }

    /// Writes `file` at `path` the way quitting does.
    fn save(path: &Path, file: &LayoutFile) {
        let (mut json, _) = LayoutJson::load(path.to_path_buf(), SystemTime::now());
        json.changed(Instant::now());
        assert!(json.flush(file).unwrap(), "a change is written");
    }

    fn load(path: &Path) -> Loaded {
        LayoutJson::load(path.to_path_buf(), SystemTime::now()).1
    }

    #[test]
    fn layouts_and_global_state_survive_a_save_and_load() {
        let dir = TempDir::new("round-trip");
        let mut fx = Fixture::new();
        let pinned_chat = fx.open(TabKey::Chat(session(1)));
        fx.apply(Command::Pin(pinned_chat));
        fx.store
            .record_outcome(&root(), pinned_chat, Outcome::Failed);
        for (n, outcome) in [(2, Outcome::Stopped), (3, Outcome::Done)] {
            let chat = fx.open(TabKey::Chat(session(n)));
            fx.store.record_outcome(&root(), chat, outcome);
        }
        let unseen = fx.find(&TabKey::Chat(session(3)));
        assert!(fx.store.set_unseen(&root(), unseen, true));
        fx.open(TabKey::Chat(session(4)));
        fx.open(file("a.rs"));
        fx.open(TabKey::Untitled(1));
        fx.open(TabKey::Terminal);
        fx.open(TabKey::Scratchpad);
        let moved = fx.open(file("b.rs"));
        fx.apply(Command::Split(moved));
        fx.preview(file("c.rs"));
        let mut file = fx.file();
        file.migrated_v1 = true;
        file.last_visited.insert(root(), 1_765_700_000);
        file.archived_at
            .insert(PathBuf::from("/sessions/s9.jsonl"), 1_765_695_000);

        save(&dir.json(), &file);
        let loaded = load(&dir.json());

        assert!(!loaded.rebuild);
        assert_eq!(loaded.file, file);
        let store = LayoutStore::from_file(&loaded.file);
        assert_eq!(store.layout(&root()), Some(fx.layout()));
        assert!(store.layout(&root()).unwrap().tab(unseen).unwrap().unseen());
        assert_eq!(store.active_worktree(), Some(root().as_path()));
    }

    #[test]
    fn a_dragged_split_ratio_survives_a_restart_unchanged() {
        for drag in [0.05, 0.15, 0.2, 0.35, 0.8, 0.85, 0.95] {
            let dir = TempDir::new("split-ratio");
            let mut fx = Fixture::new();
            fx.open(file("a.rs"));
            let moved = fx.open(file("b.rs"));
            fx.apply(Command::Split(moved));
            fx.apply(Command::Resize(drag));
            let dragged = fx.layout().split_ratio();

            save(&dir.json(), &fx.file());
            let mut store = LayoutStore::from_file(&load(&dir.json()).file);
            let chats = ChatList {
                sessions: &[],
                last_active: None,
                now: 0,
            };
            store.chats_loaded(&root(), &chats, &HashMap::<PathBuf, Presence>::new());

            assert_eq!(
                store.layout(&root()).unwrap().split_ratio(),
                dragged,
                "dragged to {drag}"
            );
        }
    }

    #[test]
    fn terminal_tabs_keep_their_directory_and_title_across_a_save_and_load() {
        let dir = TempDir::new("terminal-cwd");
        let mut fx = Fixture::new();
        let cwd = root().join("server");
        fx.apply(Command::OpenTerminal { cwd: cwd.clone() });
        let tab = fx.layout().active_tab().unwrap();
        assert!(fx.store.set_terminal_title(&root(), tab, "zsh".into()));
        assert!(
            !fx.store.set_terminal_title(&root(), tab, "zsh".into()),
            "the same title is no change"
        );

        save(&dir.json(), &fx.file());

        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.json()).unwrap()).unwrap();
        assert_eq!(
            written["worktrees"][ROOT]["tabs"]["t1"],
            serde_json::json!({ "kind": "terminal", "cwd": "/w/proj/server", "title": "zsh" })
        );
        let loaded = load(&dir.json()).file;
        let layout = &loaded.worktrees[&root()];
        assert_eq!(layout.tab(tab).unwrap().cwd(), Some(cwd.as_path()));
        assert_eq!(layout.tab(tab).unwrap().title(), Some("zsh"));
    }

    #[test]
    fn an_unsaved_buffers_draft_and_its_files_disk_stamp_survive_a_save_and_load() {
        let dir = TempDir::new("drafts");
        let mut fx = Fixture::new();
        let edited = fx.open(file("a.rs"));
        let untitled = fx.open(TabKey::Untitled(1));
        let clean = fx.open(file("b.rs"));
        let stamp = DiskStamp {
            mtime: 1_765_690_000,
            len: 2048,
        };
        assert!(
            fx.store
                .set_draft(&root(), edited, Some(Draft { disk: Some(stamp) }))
        );
        assert!(
            fx.store
                .set_draft(&root(), untitled, Some(Draft { disk: None }))
        );
        assert!(!fx.store.set_draft(&root(), clean, None), "nothing changed");

        save(&dir.json(), &fx.file());

        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.json()).unwrap()).unwrap();
        let tabs = &written["worktrees"][ROOT]["tabs"];
        assert_eq!(
            tabs["t1"],
            serde_json::json!({ "kind": "file", "path": "/w/proj/a.rs",
                                "draft": { "disk_mtime": 1765690000, "disk_len": 2048 } })
        );
        assert_eq!(
            tabs["t2"],
            serde_json::json!({ "kind": "untitled", "n": 1, "draft": {} })
        );
        assert_eq!(
            tabs["t3"],
            serde_json::json!({ "kind": "file", "path": "/w/proj/b.rs" })
        );
        let loaded = load(&dir.json()).file;
        let layout = &loaded.worktrees[&root()];
        assert_eq!(layout, fx.layout());
        assert_eq!(
            layout.tab(edited).unwrap().draft(),
            Some(Draft { disk: Some(stamp) })
        );
        assert_eq!(
            layout.tab(untitled).unwrap().draft(),
            Some(Draft { disk: None })
        );
        assert_eq!(layout.tab(clean).unwrap().draft(), None);
    }

    /// How a file is on disk now, as a draft records it; `None` when it is not there.
    fn stamp_of(path: &Path) -> Option<DiskStamp> {
        let metadata = fs::metadata(path).ok()?;
        Some(DiskStamp::new(metadata.modified().unwrap(), metadata.len()))
    }

    fn set_mtime(path: &Path, time: SystemTime) {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    }

    #[test]
    fn a_draft_notices_when_its_file_changed_on_disk_while_oxi_was_closed() {
        let dir = TempDir::new("disk-stamp");
        let path = dir.0.join("a.rs");
        fs::write(&path, "fn main() {}").unwrap();
        let taken = SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_690_000);
        set_mtime(&path, taken);
        let draft = Draft {
            disk: stamp_of(&path),
        };
        assert!(!draft.changed_on_disk(stamp_of(&path)), "untouched");

        set_mtime(&path, taken + Duration::from_secs(60));
        assert!(draft.changed_on_disk(stamp_of(&path)), "touched later");

        fs::write(&path, "fn main() { other() }").unwrap();
        set_mtime(&path, taken);
        assert!(
            draft.changed_on_disk(stamp_of(&path)),
            "rewritten, its time kept"
        );

        fs::remove_file(&path).unwrap();
        assert!(
            !draft.changed_on_disk(stamp_of(&path)),
            "a file that is gone is no change: the buffer stays, with a missing file"
        );

        let unsaved_while_gone = Draft { disk: None };
        assert!(!unsaved_while_gone.changed_on_disk(stamp_of(&path)));
        fs::write(&path, "made by someone else").unwrap();
        assert!(
            unsaved_while_gone.changed_on_disk(stamp_of(&path)),
            "a file made while oxi was closed"
        );
    }

    #[test]
    fn the_file_has_the_spec_schema() {
        let dir = TempDir::new("schema");
        let mut fx = Fixture::new();
        let chat = fx.open(TabKey::Chat(session(1)));
        fx.apply(Command::Pin(chat));
        fx.store.record_outcome(&root(), chat, Outcome::Stopped);
        fx.store.set_unseen(&root(), chat, true);
        let moved = fx.open(file("a.rs"));
        fx.open(TabKey::Untitled(1));
        let terminal = fx.open(TabKey::Terminal);
        fx.open(TabKey::Scratchpad);
        fx.apply(Command::Split(moved));
        fx.apply(Command::Focus(terminal));
        fx.apply(Command::Focus(moved));
        let mut file = fx.file();
        file.migrated_v1 = true;
        file.last_visited.insert(root(), 1_765_700_000);
        file.archived_at
            .insert(PathBuf::from("/sessions/s9.jsonl"), 1_765_695_000);

        save(&dir.json(), &file);

        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.json()).unwrap()).unwrap();
        assert_eq!(
            written,
            serde_json::json!({
                "version": 1,
                "migrated_v1": true,
                "active_worktree": "/w/proj",
                "last_visited": { "/w/proj": 1765700000 },
                "archived_at": { "/sessions/s9.jsonl": 1765695000 },
                "worktrees": {
                    "/w/proj": {
                        "root": { "split": {
                            "dir": "h", "ratio": 0.5,
                            "a": { "leaf": "g0" }, "b": { "leaf": "g6" },
                        } },
                        "active_group": "g6",
                        "groups": {
                            "g0": { "tabs": ["t1", "t3", "t4", "t5"], "active": "t4" },
                            "g6": { "tabs": ["t2"], "active": "t2" },
                        },
                        "tabs": {
                            "t1": { "kind": "chat", "session_file": "/sessions/s1.jsonl",
                                    "last_outcome": "stopped", "unseen": true, "pinned": true },
                            "t2": { "kind": "file", "path": "/w/proj/a.rs" },
                            "t3": { "kind": "untitled", "n": 1 },
                            "t4": { "kind": "terminal" },
                            "t5": { "kind": "scratchpad" },
                        },
                    },
                },
            })
        );
    }

    /// The spec's example, with fields later tickets add and fields no version has.
    const SPEC_EXAMPLE: &str = r#"{
        "version": 1,
        "migrated_v1": true,
        "active_worktree": "/Users/x/proj",
        "last_visited": { "/Users/x/proj": 1765700000 },
        "archived_at": { "/s/session-99.jsonl": 1765695000 },
        "from_the_future": [1, 2, 3],
        "worktrees": {
            "/Users/x/proj": {
                "root": { "split": { "dir": "h", "ratio": 0.55, "a": { "leaf": "g1" },
                                     "b": { "leaf": "g7" }, "unknown": 1 } },
                "active_group": "g1",
                "groups": {
                    "g1": { "tabs": ["t2", "t3", "t4", "t5"], "active": "t2", "unknown": 1 },
                    "g7": { "tabs": ["t6"], "active": "t6" }
                },
                "tabs": {
                    "t2": { "kind": "file", "path": "/Users/x/proj/src/a.rs", "preview": false,
                            "pinned": true,
                            "draft": { "disk_mtime": 1765690000, "disk_len": 2048 } },
                    "t3": { "kind": "terminal", "cwd": "/Users/x/proj", "title": "zsh",
                            "scrollback": true },
                    "t4": { "kind": "untitled", "n": 1, "draft": {} },
                    "t5": { "kind": "scratchpad" },
                    "t6": { "kind": "chat", "session_file": "/s/session-123.jsonl",
                            "pinned": false, "unseen": false, "last_outcome": "done" }
                },
                "unknown": { "nested": true }
            }
        }
    }"#;

    #[test]
    fn the_spec_example_loads_and_unknown_fields_are_ignored() {
        let dir = TempDir::new("spec-example");
        fs::write(dir.json(), SPEC_EXAMPLE).unwrap();

        let loaded = load(&dir.json());

        assert!(!loaded.rebuild);
        let file = &loaded.file;
        assert!(file.migrated_v1);
        assert_eq!(file.active_worktree, Some(PathBuf::from("/Users/x/proj")));
        assert_eq!(
            file.last_visited,
            BTreeMap::from([(PathBuf::from("/Users/x/proj"), 1_765_700_000)])
        );
        assert_eq!(
            file.archived_at,
            BTreeMap::from([(PathBuf::from("/s/session-99.jsonl"), 1_765_695_000)])
        );
        let layout = &file.worktrees[Path::new("/Users/x/proj")];
        assert_eq!(layout.split_ratio(), Some(0.55));
        let groups = layout.groups();
        assert_eq!(groups.len(), 2);
        assert_eq!(layout.active_group(), groups[0]);
        let left = layout.group(groups[0]).unwrap();
        let right = layout.group(groups[1]).unwrap();
        let keys = |ids: &[TabId]| -> Vec<TabKey> {
            ids.iter()
                .map(|id| layout.tab(*id).unwrap().key().clone())
                .collect()
        };
        assert_eq!(
            keys(left.tabs()),
            vec![
                TabKey::File(PathBuf::from("/Users/x/proj/src/a.rs")),
                TabKey::Terminal,
                TabKey::Untitled(1),
                TabKey::Scratchpad,
            ]
        );
        assert_eq!(left.active(), Some(left.tabs()[0]));
        assert_eq!(layout.tab(left.tabs()[1]).unwrap().title(), Some("zsh"));
        assert!(layout.tab(left.tabs()[0]).unwrap().pinned());
        assert_eq!(
            layout.tab(left.tabs()[0]).unwrap().draft(),
            Some(Draft {
                disk: Some(DiskStamp {
                    mtime: 1_765_690_000,
                    len: 2048
                })
            })
        );
        assert_eq!(
            layout.tab(left.tabs()[2]).unwrap().draft(),
            Some(Draft { disk: None })
        );
        assert_eq!(
            keys(right.tabs()),
            vec![TabKey::Chat(ChatRef::SessionFile(PathBuf::from(
                "/s/session-123.jsonl"
            )))]
        );
        let chat = layout.tab(right.tabs()[0]).unwrap();
        assert_eq!(chat.last_outcome(), Some(Outcome::Done));
    }

    #[test]
    fn an_outcome_this_oxi_does_not_know_is_dropped_and_its_chat_kept() {
        let dir = TempDir::new("unknown-outcome");
        let json = r#"{
            "version": 1,
            "worktrees": { "/w/proj": {
                "root": { "leaf": "g0" },
                "active_group": "g0",
                "groups": { "g0": { "tabs": ["t1", "t2"], "active": "t1" } },
                "tabs": {
                    "t1": { "kind": "chat", "session_file": "/sessions/s1.jsonl",
                            "last_outcome": "exploded" },
                    "t2": { "kind": "chat", "session_file": "/sessions/s2.jsonl",
                            "last_outcome": "failed" }
                }
            } }
        }"#;
        fs::write(dir.json(), json).unwrap();

        let loaded = load(&dir.json());

        assert!(!loaded.rebuild, "the file is not damaged");
        let layout = &loaded.file.worktrees[&root()];
        let outcome = |n| {
            let tab = layout.find(&TabKey::Chat(session(n))).expect("kept");
            layout.tab(tab).unwrap().last_outcome()
        };
        assert_eq!(outcome(1), None);
        assert_eq!(outcome(2), Some(Outcome::Failed));
    }

    #[test]
    fn a_tab_kind_this_oxi_does_not_know_is_skipped() {
        let dir = TempDir::new("unknown-kind");
        let json = r#"{
            "version": 1,
            "worktrees": { "/w/proj": {
                "root": { "leaf": "g0" },
                "active_group": "g0",
                "groups": { "g0": { "tabs": ["t1", "t2"], "active": "t1" } },
                "tabs": {
                    "t1": { "kind": "browser", "url": "https://example.com" },
                    "t2": { "kind": "file", "path": "/w/proj/a.rs" }
                }
            } }
        }"#;
        fs::write(dir.json(), json).unwrap();

        let loaded = load(&dir.json());

        assert!(!loaded.rebuild);
        let layout = &loaded.file.worktrees[&root()];
        assert_eq!(
            layout.find(&file("a.rs")).map(|t| layout.tab(t).is_some()),
            Some(true)
        );
        let group = layout.group(layout.active_group()).unwrap();
        let known: Vec<_> = group.tabs().iter().filter_map(|t| layout.tab(*t)).collect();
        assert_eq!(known.len(), 1, "only the file tab is read");
    }

    fn diff(name: &str) -> TabKey {
        TabKey::Diff {
            path: Path::new(ROOT).join(name),
            source: super::super::DiffSource::WorkTree,
        }
    }

    /// Saves `fx`'s layouts and reads them back.
    fn reload(fx: &Fixture) -> Layout {
        let dir = TempDir::new("reload");
        save(&dir.json(), &fx.file());
        let mut loaded = load(&dir.json());
        loaded.file.worktrees.remove(&root()).expect("saved")
    }

    fn keys(layout: &Layout) -> Vec<Vec<TabKey>> {
        layout
            .groups()
            .iter()
            .map(|g| {
                let group = layout.group(*g).unwrap();
                group
                    .tabs()
                    .iter()
                    .map(|t| layout.tab(*t).unwrap().key().clone())
                    .collect()
            })
            .collect()
    }

    fn active_key(layout: &Layout) -> Option<TabKey> {
        Some(layout.tab(layout.active_tab()?)?.key().clone())
    }

    #[test]
    fn diffs_commits_owned_chats_and_never_sent_chats_are_not_saved() {
        let mut fx = Fixture::new();
        fx.world.owned.push(session(5));
        fx.open(file("a.rs"));
        fx.open(diff("a.rs"));
        fx.open(TabKey::Commit("abc123".into()));
        fx.open(TabKey::Chat(session(1)));
        fx.open(TabKey::Chat(session(5)));
        fx.open(TabKey::Chat(ChatRef::InMemory(7)));

        let layout = reload(&fx);

        assert_eq!(
            keys(&layout),
            vec![vec![file("a.rs"), TabKey::Chat(session(1))]]
        );
    }

    #[test]
    fn a_group_whose_active_tab_is_not_saved_shows_its_nearest_saved_neighbour() {
        let mut fx = Fixture::new();
        fx.open(file("a.rs"));
        let shown = fx.open(diff("a.rs"));
        fx.open(TabKey::Commit("abc123".into()));
        fx.open(file("b.rs"));
        fx.apply(Command::Focus(shown));

        assert_eq!(active_key(&reload(&fx)), Some(file("a.rs")));

        // Equally near on both sides: the right one, as when the tab is closed.
        let mut fx = Fixture::new();
        fx.open(file("a.rs"));
        let shown = fx.open(diff("a.rs"));
        fx.open(file("b.rs"));
        fx.apply(Command::Focus(shown));

        assert_eq!(active_key(&reload(&fx)), Some(file("b.rs")));
    }

    #[test]
    fn a_group_left_with_no_saved_tabs_collapses_the_split() {
        let mut fx = Fixture::new();
        fx.open(file("a.rs"));
        let commit = fx.open(TabKey::Commit("abc123".into()));
        fx.apply(Command::Split(commit));
        let diff = fx.open(diff("a.rs"));
        assert!(fx.layout().is_split());
        assert_eq!(fx.layout().group_of(diff), fx.layout().group_of(commit));

        let layout = reload(&fx);

        assert!(!layout.is_split());
        assert_eq!(keys(&layout), vec![vec![file("a.rs")]]);
        assert_eq!(active_key(&layout), Some(file("a.rs")));
    }

    #[test]
    fn a_layout_with_no_saved_tabs_keeps_one_empty_group() {
        let mut fx = Fixture::new();
        fx.open(TabKey::Commit("abc123".into()));

        let layout = reload(&fx);

        assert_eq!(keys(&layout), vec![Vec::<TabKey>::new()]);
        assert_eq!(layout.active_tab(), None);
    }

    /// 2025-12-14 08:13:20 UTC.
    fn wall_clock() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_700_000)
    }

    fn one_layout() -> LayoutFile {
        let mut fx = Fixture::new();
        fx.open(file("a.rs"));
        fx.file()
    }

    #[test]
    fn a_missing_file_is_a_first_launch() {
        let dir = TempDir::new("missing");

        let loaded = load(&dir.json());

        assert!(!loaded.rebuild);
        assert_eq!(loaded.file, LayoutFile::default());
    }

    #[test]
    fn an_unparseable_file_is_kept_aside_and_rebuilt_without_migrating() {
        for (name, damaged) in [
            ("not-json", &b"{ \"version\": 1, \"worktr"[..]),
            (
                "wrong-shape",
                &br#"{ "version": 1, "worktrees": [1, 2] }"#[..],
            ),
            ("no-version", &br#"{ "worktrees": {} }"#[..]),
        ] {
            let dir = TempDir::new(name);
            fs::write(dir.json(), damaged).unwrap();
            let kept = dir.0.join("layout.json.bad-20251214-081320");

            let (mut json, loaded) = LayoutJson::load(dir.json(), wall_clock());

            assert!(loaded.rebuild, "{name}");
            assert!(
                loaded.file.migrated_v1,
                "{name}: the upgrade happened before"
            );
            assert!(loaded.file.worktrees.is_empty(), "{name}");
            // Until something is written, the damaged file stays where it is: a crash now
            // rebuilds again rather than migrating.
            assert!(!kept.exists(), "{name}");
            assert!(
                LayoutJson::load(dir.json(), wall_clock()).1.rebuild,
                "{name}"
            );

            json.changed(Instant::now());
            json.flush(&one_layout()).unwrap();

            assert_eq!(fs::read(&kept).unwrap(), damaged, "{name}");
            let again = load(&dir.json());
            assert!(!again.rebuild, "{name}");
            assert_eq!(again.file, one_layout(), "{name}");
        }
    }

    #[test]
    fn a_file_from_a_newer_oxi_is_read_and_backed_up_before_it_is_replaced() {
        let dir = TempDir::new("newer");
        let newer = br#"{
            "version": 2,
            "migrated_v1": true,
            "active_worktree": "/w/proj",
            "worktrees": { "/w/proj": {
                "root": { "leaf": "g0" },
                "active_group": "g0",
                "groups": { "g0": { "tabs": ["t1"], "active": "t1" } },
                "tabs": { "t1": { "kind": "file", "path": "/w/proj/a.rs", "colour": "red" } }
            } }
        }"#;
        fs::write(dir.json(), newer).unwrap();
        let backup = dir.0.join("layout.json.v2.bak");

        let (mut json, loaded) = LayoutJson::load(dir.json(), wall_clock());

        assert!(!loaded.rebuild);
        assert_eq!(loaded.file, one_layout_file_with_migrated());
        assert!(
            !backup.exists(),
            "nothing is copied until the file is replaced"
        );

        json.changed(Instant::now());
        json.flush(&loaded.file).unwrap();

        assert_eq!(fs::read(&backup).unwrap(), newer);
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.json()).unwrap()).unwrap();
        assert_eq!(written["version"], 1);
    }

    fn one_layout_file_with_migrated() -> LayoutFile {
        LayoutFile {
            migrated_v1: true,
            ..one_layout()
        }
    }

    #[test]
    fn a_newer_file_this_oxi_cannot_read_is_backed_up_and_rebuilt() {
        let dir = TempDir::new("newer-unreadable");
        let newer = br#"{ "version": 3, "worktrees": "elsewhere" }"#;
        fs::write(dir.json(), newer).unwrap();

        let (mut json, loaded) = LayoutJson::load(dir.json(), wall_clock());
        assert!(loaded.rebuild);
        json.changed(Instant::now());
        json.flush(&one_layout()).unwrap();

        assert_eq!(fs::read(dir.0.join("layout.json.v3.bak")).unwrap(), newer);
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_change_is_written_one_second_after_it() {
        let dir = TempDir::new("debounce");
        let (mut json, _) = LayoutJson::load(dir.json(), wall_clock());
        let t0 = Instant::now();
        assert_eq!(json.due_at(), None);

        json.changed(t0);

        assert_eq!(json.due_at(), Some(t0 + ms(1000)));
        assert!(!json.poll(t0 + ms(999), one_layout).unwrap());
        assert!(!dir.json().exists());
        assert!(json.poll(t0 + ms(1000), one_layout).unwrap());
        assert_eq!(load(&dir.json()).file, one_layout());
        assert_eq!(json.due_at(), None);
        assert!(
            !json.poll(t0 + ms(5000), one_layout).unwrap(),
            "nothing new"
        );
    }

    #[test]
    fn steady_changes_are_written_after_at_most_five_seconds() {
        let dir = TempDir::new("max-wait");
        let (mut json, _) = LayoutJson::load(dir.json(), wall_clock());
        let t0 = Instant::now();

        for step in 0..10 {
            let now = t0 + ms(500 * step);
            json.changed(now);
            assert!(!json.poll(now, one_layout).unwrap(), "{step}");
        }

        assert_eq!(json.due_at(), Some(t0 + ms(5000)));
        assert!(!json.poll(t0 + ms(4999), one_layout).unwrap());
        assert!(json.poll(t0 + ms(5000), one_layout).unwrap());
        assert!(dir.json().exists());
    }

    #[test]
    fn quitting_writes_a_pending_change_at_once_and_nothing_otherwise() {
        let dir = TempDir::new("flush");
        let (mut json, _) = LayoutJson::load(dir.json(), wall_clock());

        assert!(!json.flush(&one_layout()).unwrap());
        assert!(!dir.json().exists(), "no change, no write");

        json.changed(Instant::now());
        assert!(json.flush(&one_layout()).unwrap());
        assert_eq!(load(&dir.json()).file, one_layout());
        assert_eq!(json.due_at(), None);
    }

    #[test]
    fn a_failed_write_is_tried_again_a_second_later() {
        let dir = TempDir::new("retry");
        // A folder where the file should be: every write fails.
        fs::create_dir_all(dir.json().join("in-the-way")).unwrap();
        let (mut json, _) = LayoutJson::load(dir.json(), wall_clock());
        let t0 = Instant::now();
        json.changed(t0);

        assert!(json.poll(t0 + ms(1000), one_layout).is_err());

        assert_eq!(json.due_at(), Some(t0 + ms(2000)));
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("private");

        save(&dir.json(), &one_layout());

        let mode = fs::metadata(dir.json()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn tabs_and_groups_made_after_loading_get_ids_past_every_saved_id() {
        // Side files are named after tab ids, so a new tab must never take a saved one's id.
        let dir = TempDir::new("next-id");
        let json = r#"{
            "version": 1,
            "worktrees": {
                "/w/groups": {
                    "root": { "leaf": "g45" },
                    "active_group": "g45",
                    "groups": { "g45": { "tabs": ["t1"], "active": "t1" } },
                    "tabs": { "t1": { "kind": "terminal" } }
                },
                "/w/tabs": {
                    "root": { "leaf": "g0" },
                    "active_group": "g0",
                    "groups": { "g0": { "tabs": ["t40"], "active": "t40" } },
                    "tabs": { "t40": { "kind": "terminal" } }
                }
            }
        }"#;
        fs::write(dir.json(), json).unwrap();
        let mut store = LayoutStore::from_file(&load(&dir.json()).file);
        let world = World::default();

        for root in ["/w/groups", "/w/tabs"] {
            let root = Path::new(root);
            let saved_group = store.layout(root).unwrap().active_group();
            let saved_tab = store.layout(root).unwrap().active_tab().unwrap();
            let open = Command::Open {
                key: TabKey::Scratchpad,
                place: Place::Active,
            };
            store.apply(root, open, &world);
            let new_tab = store
                .layout(root)
                .unwrap()
                .find(&TabKey::Scratchpad)
                .unwrap();
            store.apply(root, Command::Split(new_tab), &world);
            let layout = store.layout(root).unwrap();
            let new_group = layout.group_of(new_tab).unwrap();

            assert!(new_tab > saved_tab, "{}", root.display());
            assert!(new_group > saved_group, "{}", root.display());
            assert_eq!(layout.group(saved_group).unwrap().tabs(), [saved_tab]);
        }
    }

    #[test]
    fn a_worktrees_state_folder_is_named_like_its_session_directory() {
        let data = Path::new("/home/me/.local/share/oxi");
        let agent = Path::new("/home/me/.config/oxi");
        for root in [
            "/Users/x/proj",
            "/Users/x/my app.",
            r"C:\Users\Manu\Project<Name>|bad?*",
            "/",
        ] {
            let root = Path::new(root);
            let state = workspace_state_dir(data, root);
            let sessions = crate::session_store::default_session_dir(root, agent);

            assert_eq!(state.parent(), Some(data.join("workspace-state").as_path()));
            assert_eq!(
                state.file_name(),
                sessions.file_name(),
                "{}",
                root.display()
            );
        }
    }

    #[test]
    fn a_terminal_tabs_scrollback_is_kept_in_its_worktrees_state_folder_by_tab_id() {
        let data = Path::new("/home/me/.local/share/oxi");
        let root = Path::new("/Users/x/proj");

        let file = scrollback_file(data, root, TabId(7));

        assert_eq!(
            file,
            workspace_state_dir(data, root).join("terminals/t7.bin")
        );
    }

    #[test]
    fn clearing_workspace_state_keeps_only_the_unsaved_buffers_of_worktrees_still_in_oxi() {
        let dir = TempDir::new("clear-state");
        let data = dir.0.as_path();
        let (kept, removed) = (Path::new("/Users/x/kept"), Path::new("/Users/x/removed"));
        for file in [
            draft_file(data, kept, TabId(1)),
            scrollback_file(data, kept, TabId(2)),
            draft_file(data, removed, TabId(3)),
            scrollback_file(data, removed, TabId(4)),
        ] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, "kept across restarts").unwrap();
        }

        let mut clearable = clearable_workspace_state(data, &[kept.to_path_buf()]);
        clearable.sort();

        assert_eq!(
            clearable,
            [
                workspace_state_dir(data, kept).join("terminals"),
                workspace_state_dir(data, removed),
            ]
        );
    }

    #[test]
    fn with_no_workspace_state_nothing_is_clearable() {
        let dir = TempDir::new("clear-nothing");

        assert!(clearable_workspace_state(&dir.0, &[PathBuf::from(ROOT)]).is_empty());
    }

    #[test]
    fn an_unsaved_buffer_is_kept_in_its_worktrees_state_folder_by_tab_id() {
        let data = Path::new("/home/me/.local/share/oxi");
        let root = Path::new("/Users/x/proj");

        let file = draft_file(data, root, TabId(7));

        assert_eq!(file, workspace_state_dir(data, root).join("drafts/t7"));
    }

    #[test]
    fn a_long_worktree_root_gets_a_state_folder_short_enough_for_windows() {
        let data = Path::new(r"C:\Users\runneradmin\AppData\Roaming\oxi\data");
        let root = Path::new(
            r"C:\Users\runneradmin\AppData\Roaming\oxi\data\worktrees\oxi-orch-app-12345-0123456789abcdef.d-20261218-151133",
        );

        let state = workspace_state_dir(data, root);

        assert!(state.as_os_str().len() <= crate::fsutil::MAX_WORKSPACE_DIR_LEN);
        assert!(state.starts_with(data.join("workspace-state")));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_text_leaves_out_its_tab_instead_of_failing_the_save() {
        use std::os::unix::ffi::OsStrExt;
        let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/w/proj/\xff.rs"));
        let mut fx = Fixture::new();
        fx.open(file("a.rs"));
        fx.open(TabKey::File(odd.clone()));
        let mut saved = fx.file();
        saved.archived_at.insert(odd.clone(), 1);
        saved.last_visited.insert(odd, 1);

        let dir = TempDir::new("not-text");
        save(&dir.json(), &saved);
        let loaded = load(&dir.json()).file;

        assert_eq!(keys(&loaded.worktrees[&root()]), vec![vec![file("a.rs")]]);
        assert!(loaded.archived_at.is_empty());
        assert!(loaded.last_visited.is_empty());
    }

    #[test]
    fn with_two_oxi_processes_the_last_writer_wins() {
        let dir = TempDir::new("two-writers");
        let (mut first, _) = LayoutJson::load(dir.json(), wall_clock());
        let (mut second, _) = LayoutJson::load(dir.json(), wall_clock());
        let older = one_layout();
        let newer = LayoutFile {
            migrated_v1: true,
            ..LayoutFile::default()
        };

        first.changed(Instant::now());
        second.changed(Instant::now());
        first.flush(&older).unwrap();
        second.flush(&newer).unwrap();

        assert_eq!(load(&dir.json()).file, newer);
    }
}
