//! Diff and commit tabs: a file's changes against a base (`TabKey::Diff`) or a whole commit
//! (`TabKey::Commit`), each a tab of the worktree's layout, beside its chats and files.
//!
//! - A diff of a file that opens as text (or as an image) shows the file's document in diff
//!   mode. It is the document the file's tab shows, so an edit on the working side is an edit
//!   of the file. The document carries the diff of the tab in front (`EditorDocument.diff`);
//!   the diffs of the other tabs wait here, with their scroll and their place, until their tab
//!   comes back to the front.
//! - A commit, and a diff of a file with no text to edit (deleted, binary, a remote file not
//!   open yet), shows Git's patch. Git answers one patch request at a time (`GitState.diff`);
//!   each patch tab asks for its own when it comes to the front and keeps the last answer.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{self, Ui};

use super::super::OxiApp;
use super::super::layout::{Command, Place, TabId, TabKey};
use super::{DiffSource, DocumentDiff, MediaKind};
use crate::git::GitOp;
use crate::ui::diff_view::{BlockAction, DiffView};

/// The diff and commit tabs' runtime state, by worktree root and tab key. Never saved: these
/// tabs are cheap to rebuild from Git.
#[derive(Default)]
pub(crate) struct DiffTabState {
    /// Diffs of diff tabs that are not in front.
    parked: HashMap<(PathBuf, TabKey), DocumentDiff>,
    /// Commits, and diffs shown as Git's patch.
    patches: HashMap<(PathBuf, TabKey), Patch>,
}

/// A tab showing Git's patch.
#[derive(Default)]
struct Patch {
    /// The last patch Git sent for this tab.
    text: Option<String>,
    view: Option<DiffView>,
    /// `GitState.view_generation` when the patch was last asked for: a newer answer that is not
    /// this tab's (another tab's patch, an operation that reset Git's view) asks again.
    asked_at: Option<u64>,
}

/// What a diff tab of `source` says after the file name: `x.rs (Working Tree)`.
pub(crate) fn source_label(source: &DiffSource) -> String {
    match source {
        DiffSource::WorkTree => "Working Tree".to_owned(),
        DiffSource::Staged => "Staged".to_owned(),
        DiffSource::Compare { base, .. }
            if base.starts_with(crate::git::checkpoint::TURN_BASE_PREFIX) =>
        {
            "turn".to_owned()
        }
        DiffSource::Compare { base, .. } => format!("vs {base}"),
        DiffSource::Unsaved => "unsaved vs disk".to_owned(),
    }
}

/// A commit tab's label: `Commit a1b2c3d`.
pub(crate) fn commit_label(hash: &str) -> String {
    format!("Commit {}", &hash[..hash.len().min(7)])
}

impl OxiApp {
    /// The absolute path a diff tab of `relative` (repository-relative) is keyed by: the path
    /// the file's document has, or would have once opened.
    fn diff_tab_path(&self, relative: &str) -> PathBuf {
        let root = PathBuf::from(&self.active_workspace().root_path);
        let path = root.join(relative);
        crate::vfs::canonicalize(&path)
            .or_else(|_| crate::vfs::canonicalize(&root).map(|root| root.join(relative)))
            .unwrap_or(path)
    }

    /// `path` relative to the active worktree, as Git names it.
    pub(crate) fn repo_relative(&self, path: &Path) -> String {
        let root = PathBuf::from(&self.active_workspace().root_path);
        let canonical = crate::vfs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        path.strip_prefix(&canonical)
            .or_else(|_| path.strip_prefix(&root))
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// Opens the diff tab of `relative` (repository-relative) against `source`, or focuses it,
    /// at the change on 0-based `line` (else the first change). A single click opens a preview.
    /// A worktree whose tabs have not loaded shows the diff in the file's document instead.
    pub(crate) fn open_diff_tab(
        &mut self,
        relative: &str,
        source: DiffSource,
        line: Option<usize>,
        preview: bool,
    ) {
        self.open_diff_tab_at(relative, source, line, preview, Place::Active);
    }

    /// An ⌥-click on a change in Source Control: its diff tab opens as a preview in the other
    /// group, splitting the view if there is one group. A tab open in the focused group moves
    /// there.
    pub(crate) fn preview_diff_beside(&mut self, relative: &str, source: DiffSource) {
        self.open_diff_tab_at(relative, source, None, true, Place::Other);
    }

    fn open_diff_tab_at(
        &mut self,
        relative: &str,
        source: DiffSource,
        line: Option<usize>,
        preview: bool,
        place: Place,
    ) {
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        if !self.layouts.is_loaded(&root) {
            self.show_diff_in_document(relative, source, line);
            return;
        }
        let key = TabKey::Diff {
            path: self.diff_tab_path(relative),
            source: source.clone(),
        };
        self.reveal_diff_change(&root, &key, relative, line);
        self.open_editor_tab(key, preview, place);
    }

    /// Opens the tab of commit `hash`, or focuses it. A single click opens a preview.
    pub(crate) fn open_commit_tab(&mut self, hash: &str, preview: bool) {
        if !self
            .layouts
            .is_loaded(&self.layout_root(self.conv.active_workspace))
        {
            return;
        }
        self.open_editor_tab(TabKey::Commit(hash.to_owned()), preview, Place::Active);
    }

    fn open_editor_tab(&mut self, key: TabKey, preview: bool, place: Place) {
        let command = self.open_command(key, preview, place);
        self.apply_layout(self.conv.active_workspace, command);
        let editor = &mut self.conv.editor;
        editor.git_full_highlight_path = None;
        editor.focus_editor_next_frame = true;
        let focused = editor.file_tabs.window_focused;
        self.follow_file_tabs(focused);
    }

    /// The diff of tab `key` brings the change on `line` into view once shown.
    fn reveal_diff_change(
        &mut self,
        root: &Path,
        key: &TabKey,
        relative: &str,
        line: Option<usize>,
    ) {
        let TabKey::Diff { path, source } = key else {
            return;
        };
        let shown = self
            .conv
            .editor
            .documents
            .iter_mut()
            .filter(|d| !d.is_scratchpad && d.path == *path)
            .find_map(|d| d.diff.as_mut().filter(|diff| diff.source == *source));
        if let Some(diff) = shown {
            diff.reveal_change(line);
            return;
        }
        let slot = (root.to_path_buf(), key.clone());
        let parked = &mut self.conv.editor.file_tabs.diffs.parked;
        match parked.get_mut(&slot) {
            Some(diff) => diff.reveal_change(line),
            None => {
                parked.insert(
                    slot,
                    DocumentDiff::new(source.clone(), relative.to_owned(), line),
                );
            }
        }
    }

    /// Every frame while diff tab `key` of worktree `root` is in front: its file's document
    /// shows its diff, loaded first if need be; a file with no text to edit shows Git's patch.
    pub(super) fn show_diff_tab(&mut self, root: &Path, key: &TabKey, newly_shown: bool) {
        let TabKey::Diff { path, source } = key else {
            return;
        };
        let slot = (root.to_path_buf(), key.clone());
        let open = self.conv.editor.documents.iter().position(|d| {
            !d.is_scratchpad && d.path == *path && d.media.is_none_or(|m| m == MediaKind::Image)
        });
        let index = match open {
            Some(index) => Some(index),
            // Tried once each time the tab comes to the front, not every frame.
            None if newly_shown => self.load_diff_document(path),
            None => None,
        };
        let Some(index) = index else {
            self.show_patch_tab(slot, newly_shown);
            return;
        };
        self.conv.editor.file_tabs.diffs.patches.remove(&slot);
        let current = self.conv.editor.documents[index]
            .diff
            .as_ref()
            .map(|diff| diff.source.clone());
        if current.as_ref() != Some(source) {
            self.park_document_diff(root, index);
            let diff = match self.conv.editor.file_tabs.diffs.parked.remove(&slot) {
                Some(diff) => diff,
                None => DocumentDiff::new(source.clone(), self.repo_relative(path), None),
            };
            self.conv.editor.documents[index].diff = Some(diff);
        }
        let editor = &mut self.conv.editor;
        if editor.active != Some(index) {
            editor.active = Some(index);
            editor.hidden_active = None;
        }
    }

    /// Every frame while commit tab `key` of worktree `root` is in front.
    pub(super) fn show_commit_tab(&mut self, root: &Path, key: &TabKey, newly_shown: bool) {
        self.show_patch_tab((root.to_path_buf(), key.clone()), newly_shown);
    }

    /// A tab showing Git's patch is in front: the editor steps aside, and Git is asked for the
    /// patch when the tab comes to the front, or again when another view took Git's place
    /// before this tab got its answer. Git's answer is kept when it is this tab's (and Git's
    /// refreshes keep it current); a failure is shown, not asked again.
    fn show_patch_tab(&mut self, slot: (PathBuf, TabKey), newly_shown: bool) {
        if let Some(index) = self.conv.editor.active.take() {
            self.conv.editor.hidden_active = Some(index);
        }
        let generation = self.conv.git.view_generation;
        let repo_key = self.repo_key(&slot.1);
        let answer = patch_title(&repo_key).and_then(|title| {
            self.conv
                .git
                .diff
                .as_ref()
                .filter(|(shown, _)| *shown == title)
                .map(|(_, text)| text)
        });
        let patch = self
            .conv
            .editor
            .file_tabs
            .diffs
            .patches
            .entry(slot)
            .or_default();
        if let Some(text) = answer
            && patch.text.as_ref() != Some(text)
        {
            patch.text = Some(text.clone());
        }
        let replaced = answer.is_none() && self.conv.git.diff.is_some();
        let ask = newly_shown || (replaced && patch.asked_at != Some(generation));
        if !ask {
            return;
        }
        patch.asked_at = Some(generation);
        if let Some(op) = patch_request(&repo_key) {
            self.request(op);
        }
    }

    /// `key` with its path relative to the active worktree, as Git names it.
    fn repo_key(&self, key: &TabKey) -> RepoKey {
        match key {
            TabKey::Commit(hash) => RepoKey::Commit(hash.clone()),
            TabKey::Diff { path, source } => {
                RepoKey::Diff(self.repo_relative(path), source.clone())
            }
            _ => RepoKey::None,
        }
    }

    /// Loads the document of a diff tab's file without opening its file tab. `None` when it has
    /// no text to edit (deleted, binary, unreadable) or is on a remote host.
    fn load_diff_document(&mut self, path: &Path) -> Option<usize> {
        let media = MediaKind::from_path(path);
        if crate::vfs::is_remote(path)
            || !path.is_file()
            || media.is_some_and(|kind| kind != MediaKind::Image)
        {
            return None;
        }
        let loaded = super::documents::load_document(path).ok()?;
        // Not text after all (not UTF-8, too large).
        if loaded.1.is_some_and(|kind| kind != MediaKind::Image) {
            return None;
        }
        Some(self.insert_loaded_document(path.to_path_buf(), loaded))
    }

    /// Takes document `index`'s diff off it, keeping it for its tab.
    pub(super) fn park_document_diff(&mut self, root: &Path, index: usize) {
        let Some(document) = self.conv.editor.documents.get_mut(index) else {
            return;
        };
        let Some(diff) = document.diff.take() else {
            return;
        };
        let key = TabKey::Diff {
            path: document.path.clone(),
            source: diff.source.clone(),
        };
        self.conv
            .editor
            .file_tabs
            .diffs
            .parked
            .insert((root.to_path_buf(), key), diff);
    }

    /// Drops the diffs and patches of worktree `root`'s closed tabs, including a diff still on
    /// a shown document.
    pub(crate) fn forget_closed_diff_tabs(&mut self, root: &Path) {
        let Some(layout) = self.layouts.store.layout(root) else {
            return;
        };
        let open: HashSet<TabKey> = layout
            .groups()
            .into_iter()
            .flat_map(|g| layout.group(g).map_or(&[][..], |g| g.tabs()).to_vec())
            .filter_map(|tab| layout.tab(tab).map(|t| t.key().clone()))
            .filter(|key| matches!(key, TabKey::Diff { .. } | TabKey::Commit(_)))
            .collect();
        let diffs = &mut self.conv.editor.file_tabs.diffs;
        diffs
            .parked
            .retain(|(r, key), _| r != root || open.contains(key));
        let patches = diffs.patches.len();
        diffs
            .patches
            .retain(|(r, key), _| r != root || open.contains(key));
        let closed_patch = diffs.patches.len() < patches;
        if *root != self.layout_root(self.conv.active_workspace) {
            return;
        }
        if closed_patch {
            // Git stops refreshing the patch it showed.
            self.request(GitOp::ClearDiff);
        }
        for document in &mut self.conv.editor.documents {
            let closed = document.diff.as_ref().is_some_and(|diff| {
                !open.contains(&TabKey::Diff {
                    path: document.path.clone(),
                    source: diff.source.clone(),
                })
            });
            if closed {
                document.diff = None;
            }
        }
    }

    /// Closes the active worktree's diff and commit tabs ("Close all tabs").
    pub(crate) fn close_diff_tabs(&mut self) {
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        let Some(layout) = self.layouts.store.layout(&root) else {
            return;
        };
        let tabs: Vec<TabId> = layout
            .groups()
            .into_iter()
            .flat_map(|g| layout.group(g).map_or(&[][..], |g| g.tabs()).to_vec())
            .filter(|&tab| {
                layout
                    .tab(tab)
                    .is_some_and(|t| matches!(t.key(), TabKey::Diff { .. } | TabKey::Commit(_)))
            })
            .collect();
        for tab in tabs {
            self.apply_layout(wi, Command::close(tab));
        }
        self.forget_closed_diff_tabs(&root);
    }

    /// The tab in front when it shows Git's patch: a commit, or a diff of a file with no text.
    pub(crate) fn patch_in_front(&self) -> Option<TabKey> {
        let (_, key) = self.editor_tab()?;
        let slot = (self.layout_root(self.conv.active_workspace), key.clone());
        match key {
            TabKey::Commit(_) => Some(key.clone()),
            TabKey::Diff { .. } if self.conv.editor.file_tabs.diffs.patches.contains_key(&slot) => {
                Some(key.clone())
            }
            _ => None,
        }
    }

    /// The patch the tab in front shows, once Git has sent it.
    #[cfg(test)]
    pub(crate) fn shown_patch(&self) -> Option<&str> {
        let key = self.patch_in_front()?;
        let slot = (self.layout_root(self.conv.active_workspace), key);
        self.conv
            .editor
            .file_tabs
            .diffs
            .patches
            .get(&slot)?
            .text
            .as_deref()
    }

    /// Draws the patch of the tab in front, taking Git's answer when it is this tab's.
    pub(super) fn render_patch_tab(&mut self, ui: &mut Ui) {
        let Some(key) = self.patch_in_front() else {
            return;
        };
        let repo_key = self.repo_key(&key);
        let slot = (self.layout_root(self.conv.active_workspace), key);
        let root = PathBuf::from(&self.active_workspace().root_path);
        // Asked per row and frame: a remote file is assumed to be there.
        let remote = crate::vfs::is_remote(&root);
        let can_open = |path: &str| remote || root.join(path).is_file();
        let wrap = self.conv.settings.editor.word_wrap;
        let error = self.conv.git.error.clone();
        let Some(patch) = self.conv.editor.file_tabs.diffs.patches.get_mut(&slot) else {
            return;
        };
        let Some(text) = patch.text.as_deref() else {
            let note = match (&repo_key, error) {
                (RepoKey::Diff(_, DiffSource::Unsaved), _) => {
                    "This file has no text to compare.".to_owned()
                }
                (_, Some(error)) => format!("Cannot show the changes: {error}"),
                _ => "Loading changes…".to_owned(),
            };
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(note)
                        .size(crate::theme::FS_SMALL)
                        .color(crate::theme::c_text_muted()),
                );
            });
            return;
        };
        DiffView::sync(&mut patch.view, text);
        let Some(view) = patch.view.as_mut() else {
            return;
        };
        let action = view.show(
            ui,
            &repo_key.view_label(),
            &can_open,
            repo_key.block_actions(),
            wrap,
        );
        if let Some(action) = action {
            self.apply_diff_action(action);
        }
    }
}

/// A diff or commit tab's key as Git names it.
enum RepoKey {
    Commit(String),
    Diff(String, DiffSource),
    None,
}

impl RepoKey {
    /// Where the patch's left side comes from, for the patch view's toolbar.
    fn view_label(&self) -> String {
        match self {
            Self::Diff(_, DiffSource::WorkTree) => "Working Tree".to_owned(),
            Self::Diff(_, DiffSource::Staged) => "Staged".to_owned(),
            Self::Diff(_, DiffSource::Compare { base, .. }) => {
                format!("Since {}", crate::git::checkpoint::base_label(base))
            }
            _ => String::new(),
        }
    }

    /// The per-change buttons the patch view offers.
    fn block_actions(&self) -> &'static [BlockAction] {
        match self {
            Self::Diff(_, DiffSource::WorkTree) => &[BlockAction::Stage, BlockAction::Revert],
            Self::Diff(_, DiffSource::Staged) => &[BlockAction::Unstage],
            Self::Diff(_, DiffSource::Compare { .. }) => &[BlockAction::Revert],
            _ => &[],
        }
    }
}

/// What to ask Git for to show `key`'s patch. An unsaved-changes diff has none.
fn patch_request(key: &RepoKey) -> Option<GitOp> {
    Some(match key {
        RepoKey::Commit(hash) => GitOp::ShowCommit(hash.clone()),
        RepoKey::Diff(path, DiffSource::WorkTree) => GitOp::ShowDiff {
            path: path.clone(),
            staged: false,
        },
        RepoKey::Diff(path, DiffSource::Staged) => GitOp::ShowDiff {
            path: path.clone(),
            staged: true,
        },
        RepoKey::Diff(path, DiffSource::Compare { base, old_path }) => GitOp::ShowCompareDiff {
            base: base.clone(),
            path: path.clone(),
            old_path: old_path.clone(),
        },
        RepoKey::Diff(_, DiffSource::Unsaved) | RepoKey::None => return None,
    })
}

/// How Git titles its answer to [`patch_request`], to tell it apart from answers for other
/// tabs.
fn patch_title(key: &RepoKey) -> Option<String> {
    Some(match key {
        RepoKey::Commit(hash) => format!("Commit {hash}"),
        RepoKey::Diff(path, DiffSource::WorkTree) => path.clone(),
        RepoKey::Diff(path, DiffSource::Staged) => format!("Staged: {path}"),
        RepoKey::Diff(path, DiffSource::Compare { base, .. }) => {
            crate::git::compare_diff_title(base, path)
        }
        RepoKey::Diff(_, DiffSource::Unsaved) | RepoKey::None => return None,
    })
}

#[cfg(test)]
mod tests;
