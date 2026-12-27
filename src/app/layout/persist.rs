//! `layout.json`: every worktree's layout and the global layout state, kept across restarts.
//!
//! The file is versioned JSON in the config directory. A change marks it dirty; it is
//! written atomically and privately a moment later, and at quit. A file that can't be read is
//! kept beside it and rebuilt; a file from a newer oxi is backed up before it is replaced. There
//! is no lock: when two oxi processes write it, the last one wins.
//!
//! Layouts are read as written, keeping their tab ids (side files are named after them):
//! reconcile repairs them (dangling ids, empty groups, missing active tabs, a damaged split
//! tree) against the worktree's chats and files.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::LayoutStore;
use super::model::{
    ChatRef, DiskStamp, Draft, EVEN_SPLIT, Group, GroupId, Layout, SplitDir, SplitNode, Tab, TabId,
    TabKey,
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
    /// worktree without a layout.
    pub(crate) migrated_v1: bool,
    /// The worktree shown at quit.
    pub(crate) active_worktree: Option<PathBuf>,
    /// When each worktree was last visited.
    pub(crate) last_visited: BTreeMap<PathBuf, u64>,
    /// When each chat this app archived was archived, by session file: a user message another
    /// client adds after that brings the chat back.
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
/// `<data dir>/workspace-state/--<root>--/`, named like the worktree's session directory.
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
    /// None for a tree that can't be read.
    #[serde(default, deserialize_with = "or_default")]
    root: Option<NodeDto>,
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
        #[serde(default, deserialize_with = "or_default")]
        dir: DirDto,
        /// None for a ratio that can't be read.
        #[serde(default, deserialize_with = "or_default")]
        ratio: Option<f32>,
        a: Box<NodeDto>,
        b: Box<NodeDto>,
    },
}

#[derive(Default, Deserialize, Serialize)]
enum DirDto {
    /// Also what a direction this oxi doesn't know becomes.
    #[default]
    #[serde(rename = "h")]
    SideBySide,
    #[serde(rename = "v")]
    TopBottom,
}

impl From<SplitDir> for DirDto {
    fn from(dir: SplitDir) -> Self {
        match dir {
            SplitDir::SideBySide => Self::SideBySide,
            SplitDir::TopBottom => Self::TopBottom,
        }
    }
}

impl DirDto {
    fn dir(self) -> SplitDir {
        match self {
            Self::SideBySide => SplitDir::SideBySide,
            Self::TopBottom => SplitDir::TopBottom,
        }
    }
}

/// A part of the split tree, or its default if it can't be read: the tree only places the
/// groups, so damage to it must not cost the file its tabs.
fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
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
        /// What the user named it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// A web page, as it was last shown.
    Browser {
        /// Left out for an empty page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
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
        root: Some(encode_node(&layout.root)),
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
        SplitNode::Split { dir, ratio, a, b } => NodeDto::Split {
            dir: DirDto::from(*dir),
            ratio: Some(*ratio),
            a: Box::new(encode_node(a)),
            b: Box::new(encode_node(b)),
        },
    }
}

/// The tab as written, or `None` for a tab that is not saved: diffs and commits (cheap to
/// rebuild from git), owned chats (their lead shows them), agents' terminals (their command ends
/// with oxi), chats never sent a message (they have no session file to come back to) and paths
/// JSON can't hold.
fn encode_tab(tab: &Tab) -> Option<TabDto> {
    if tab.view_only || tab.agents_terminal {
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
            name: tab.name.clone(),
        },
        TabKey::Browser => KindDto::Browser {
            url: tab.url.clone(),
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
    // Reconcile gives the groups a tree doesn't show a place.
    let root = dto.root.map_or(SplitNode::Leaf(dto.active_group), |root| {
        decode_node(root, &mut seen)
    });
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
        focused_before: Vec::new(),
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
        NodeDto::Split { dir, ratio, a, b } => SplitNode::Split {
            dir: dir.dir(),
            ratio: ratio.unwrap_or(EVEN_SPLIT),
            a: Box::new(decode_node(*a, seen)),
            b: Box::new(decode_node(*b, seen)),
        },
    }
}

fn decode_tab(dto: TabDto) -> Option<Tab> {
    let (mut cwd, mut title, mut name, mut url, mut draft) = (None, None, None, None, None);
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
            title: last_title,
            name: given,
        } => {
            cwd = dir;
            title = last_title;
            name = given;
            TabKey::Terminal
        }
        KindDto::Browser {
            url: address,
            title: last_title,
        } => {
            url = address;
            title = last_title;
            TabKey::Browser
        }
        KindDto::Scratchpad => TabKey::Scratchpad,
        KindDto::Unknown => return None,
    };
    Some(Tab {
        key,
        pinned: dto.pinned,
        preview: dto.preview,
        view_only: false,
        agents_terminal: false,
        draft,
        cwd,
        title,
        name,
        url,
        last_outcome,
        unseen,
    })
}

#[cfg(test)]
mod tests;
