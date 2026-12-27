//! Diff and commit tabs: a file's changes against a base (`TabKey::Diff`) or a whole commit
//! (`TabKey::Commit`), each a tab of the worktree's layout, beside its chats and files.
//!
//! - A diff of a file that opens as text (or as an image) shows the file's document in diff
//!   mode. It is the document the file's tab shows, so an edit on the working side is an edit
//!   of the file. The document carries the diff of one of its tabs (`EditorDocument.diff`), as
//!   part of that tab's view of it; the views of its other tabs wait here, with their scroll and
//!   their place, until their tab is drawn ([`OxiApp::bring_up_view`]).
//! - A commit, and a diff of a file with no text to edit (deleted, binary, a remote file not
//!   open yet), shows Git's patch. Git answers one patch request at a time (`GitState.diff`);
//!   each patch tab asks for its own when it comes to the front and keeps the last answer. Of
//!   several on screen, Git keeps the one commands act on current; the others read theirs again
//!   themselves when Git refreshes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::{self, Ui};

use super::super::OxiApp;
use super::super::layout::{LayoutStore, Place, TabKey};
use super::super::state::EditorDocument;
use super::editor_pane::TabView;
use super::file_tabs::document_key;
use super::{DiffSource, DocumentDiff, EditorPane, MediaKind};
use crate::git::GitOp;
use crate::ui::diff_view::{BlockAction, DiffView};

/// The diff and commit tabs' runtime state, by worktree root and tab key. Never saved: these
/// tabs are cheap to rebuild from Git.
#[derive(Default)]
pub(crate) struct DiffTabState {
    /// What tabs keep of their document while another tab of it has it.
    views: HashMap<(PathBuf, TabKey), TabView>,
    /// Commits, and diffs shown as Git's patch.
    patches: HashMap<(PathBuf, TabKey), Patch>,
}

impl DiffTabState {
    /// Drops the state of worktrees that are gone.
    pub(super) fn retain_worktrees(&mut self, layouts: &LayoutStore) {
        self.views
            .retain(|(root, _), _| layouts.layout(root).is_some());
        self.patches
            .retain(|(root, _), _| layouts.layout(root).is_some());
    }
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
    /// `git_ui.epoch` the text is from: a newer Git snapshot reads it again.
    read_epoch: u64,
    /// That reading, while another tab has Git's view.
    reading: Option<Receiver<Option<String>>>,
}

impl Patch {
    /// Reads the patch `op` asks for again if Git has refreshed since. A failure keeps the last.
    fn read_beside(&mut self, epoch: u64, cwd: &str, op: GitOp, ctx: &egui::Context) {
        if let Some(reading) = &self.reading {
            match reading.try_recv() {
                Ok(Some(text)) => self.text = Some(text),
                Ok(None) | Err(TryRecvError::Disconnected) => {}
                Err(TryRecvError::Empty) => return,
            }
            self.reading = None;
        }
        if self.read_epoch == epoch {
            return;
        }
        self.read_epoch = epoch;
        let (tx, rx) = std::sync::mpsc::channel();
        let (cwd, ctx) = (cwd.to_owned(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(crate::git::patch(&cwd, op));
            ctx.request_repaint();
        });
        self.reading = Some(rx);
    }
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
        if !self.ensure_files_can_open() {
            return;
        }
        let root = self.layout_root(self.conv.active_workspace);
        let key = TabKey::Diff {
            path: self.diff_tab_path(relative),
            source: source.clone(),
        };
        self.reveal_diff_change(&root, &key, relative, line);
        self.open_editor_tab(key, preview, place);
    }

    /// Opens the tab of commit `hash`, or focuses it. A single click opens a preview.
    pub(crate) fn open_commit_tab(&mut self, hash: &str, preview: bool) {
        if !self.ensure_files_can_open() {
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
            .find_map(|d| d.tab.diff.as_mut().filter(|diff| diff.source == *source));
        if let Some(diff) = shown {
            diff.reveal_change(line);
            return;
        }
        let slot = (root.to_path_buf(), key.clone());
        let views = &mut self.conv.editor.file_tabs.diffs.views;
        match views.get_mut(&slot).and_then(|view| view.tab.diff.as_mut()) {
            Some(diff) => diff.reveal_change(line),
            None => {
                let diff = DocumentDiff::new(source.clone(), relative.to_owned(), line);
                views.insert(slot, TabView::of_diff(diff));
            }
        }
    }

    /// Every frame while diff tab `key` of worktree `root` is on screen: its file's document
    /// shows its diff, loaded first if need be; a file with no text to edit shows Git's patch.
    pub(super) fn keep_diff_tab(&mut self, root: &Path, key: &TabKey, newly_shown: bool) {
        let TabKey::Diff { path, .. } = key else {
            return;
        };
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
            self.keep_patch_tab(root, key, newly_shown);
            return;
        };
        let slot = (root.to_path_buf(), key.clone());
        self.conv.editor.file_tabs.diffs.patches.remove(&slot);
        self.bring_up_view(root, index, key);
    }

    /// Every frame while tab `key` of worktree `root`, showing Git's patch, is on screen: Git is
    /// asked for the patch when the tab comes to the front, or again when another view took
    /// Git's place before this tab got its answer. Git's answer is kept when it is this tab's;
    /// a failure is shown, not asked again. Git's refreshes keep one patch current, which is
    /// the one commands act on: another beside it is read again without Git's view, unless it is
    /// a commit's, which never changes.
    pub(super) fn keep_patch_tab(&mut self, root: &Path, key: &TabKey, newly_shown: bool) {
        let followed = self.editor_tab().is_some_and(|(_, shown)| shown == key);
        let generation = self.conv.git.view_generation;
        let repo_key = self.repo_key(key);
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
            .entry((root.to_path_buf(), key.clone()))
            .or_default();
        if let Some(text) = answer {
            if patch.text.as_ref() != Some(text) {
                patch.text = Some(text.clone());
            }
            patch.read_epoch = self.conv.git_ui.epoch;
            patch.reading = None;
        } else if !followed
            && patch.text.is_some()
            && !matches!(repo_key, RepoKey::Commit(_))
            && let Some(op) = patch_request(&repo_key)
        {
            let cwd = &self.conv.workspaces[self.conv.active_workspace].root_path;
            patch.read_beside(self.conv.git_ui.epoch, cwd, op, &self.conv.git_ctx);
        }
        let replaced =
            answer.is_none() && self.conv.git.diff.is_some() && (followed || patch.text.is_none());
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

    /// Document `index` of worktree `root` has the view of its tab `key` from now on: the diff
    /// it shows, its selections, what was laid out for it. The view it had waits for its own tab.
    pub(super) fn bring_up_view(&mut self, root: &Path, index: usize, key: &TabKey) {
        let Some(document) = self.conv.editor.documents.get(index) else {
            return;
        };
        let before = view_key(document);
        if before == *key {
            return;
        }
        let slot = (root.to_path_buf(), key.clone());
        let views = &mut self.conv.editor.file_tabs.diffs.views;
        let mut view = views.remove(&slot).unwrap_or_default();
        if let TabKey::Diff { path, source } = key
            && view.tab.diff.is_none()
        {
            let relative = self.repo_relative(path);
            view.tab.diff = Some(DocumentDiff::new(source.clone(), relative, None));
        }
        view.swap(&mut self.conv.editor.documents[index]);
        let open = self.layouts.store.layout(root);
        if open.is_some_and(|layout| layout.find(&before).is_some()) {
            let views = &mut self.conv.editor.file_tabs.diffs.views;
            views.insert((slot.0, before), view);
        }
    }

    /// Drops the views and patches of worktree `root`'s closed tabs, including a diff still on
    /// an open document.
    pub(crate) fn forget_closed_diff_tabs(&mut self, root: &Path) {
        let Some(layout) = self.layouts.store.layout(root) else {
            return;
        };
        let open: HashSet<TabKey> = layout
            .groups()
            .into_iter()
            .flat_map(|g| layout.group(g).map_or(&[][..], |g| g.tabs()).to_vec())
            .filter_map(|tab| layout.tab(tab).map(|t| t.key().clone()))
            .collect();
        let diffs = &mut self.conv.editor.file_tabs.diffs;
        diffs
            .views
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
            if document.tab.diff.is_some() && !open.contains(&view_key(document)) {
                let slot = (root.to_path_buf(), document_key(document));
                let views = &mut self.conv.editor.file_tabs.diffs.views;
                views.remove(&slot).unwrap_or_default().swap(document);
            }
        }
    }

    /// Whether a tab with `key` shows Git's patch: a commit, or a diff of a file with no text.
    pub(super) fn shows_patch(&self, key: &TabKey) -> bool {
        match key {
            TabKey::Commit(_) => true,
            TabKey::Diff { .. } => {
                let slot = (self.layout_root(self.conv.active_workspace), key.clone());
                self.conv.editor.file_tabs.diffs.patches.contains_key(&slot)
            }
            _ => false,
        }
    }

    /// The tab the editor follows when it shows Git's patch.
    pub(crate) fn patch_in_front(&self) -> Option<TabKey> {
        let (_, key) = self.editor_tab()?;
        self.shows_patch(key).then(|| key.clone())
    }

    /// The patch the tab in front shows, once Git has sent it.
    #[cfg(test)]
    pub(crate) fn shown_patch(&self) -> Option<&str> {
        self.patch_of_tab(&self.patch_in_front()?)
    }

    /// The patch the tab with `key` shows, once Git has sent it.
    #[cfg(test)]
    pub(crate) fn patch_of_tab(&self, key: &TabKey) -> Option<&str> {
        let slot = (self.layout_root(self.conv.active_workspace), key.clone());
        self.conv
            .editor
            .file_tabs
            .diffs
            .patches
            .get(&slot)?
            .text
            .as_deref()
    }

    /// Draws the patch of the pane's tab.
    pub(super) fn render_patch_tab(&mut self, ui: &mut Ui, pane: &EditorPane) {
        let repo_key = self.repo_key(&pane.key);
        let slot = (
            self.layout_root(self.conv.active_workspace),
            pane.key.clone(),
        );
        let root = PathBuf::from(&self.active_workspace().root_path);
        // Asked per row and frame: a remote file is assumed to be there.
        let remote = crate::vfs::is_remote(&root);
        let can_open = |path: &str| remote || root.join(path).is_file();
        let wrap = self.conv.settings.editor.word_wrap;
        let follows = self.conv.editor.follows(pane);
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
        if follows {
            view.take_keys(ui);
        }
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

/// The tab whose view `document` has.
fn view_key(document: &EditorDocument) -> TabKey {
    match &document.tab.diff {
        Some(diff) => TabKey::Diff {
            path: document.path.clone(),
            source: diff.source.clone(),
        },
        None => document_key(document),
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
