//! File tabs: open files, the scratchpad, diffs and commits as tabs of the worktree's layout, in
//! the same strip as its chats. Diff and commit tabs are `diff_tabs`'.
//!
//! The layout ([`super::super::layout`]) says which files are open as tabs and which tab is in
//! front. The documents themselves stay in `EditorState.documents` (the shown worktree's) and
//! `parked_documents` (the others'), one per path, and `EditorState.active` stays a cache of the
//! document commands act on, as `Workspace.active` is for the current chat:
//! - Whatever shows a document goes through [`OxiApp::show_document`], which opens or focuses
//!   its tab.
//! - [`OxiApp::follow_file_tabs`] runs every frame and brings the documents and the cache in
//!   line with the layout: the file tab in front of each group on screen has its document,
//!   loaded from disk the first time (tabs restored after a restart load lazily); with only
//!   chats in front the editor is hidden. `editor_pane` tells the groups' editors apart.
//!
//! A file is only open where it has a tab. With no project open, or before a remote worktree's
//! tabs have loaded, nothing opens: every opener asks [`OxiApp::ensure_files_can_open`] first.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::super::OxiApp;
use super::super::layout::{
    Command, Confirm, ConfirmItem, DiffSource, DocRef, Layout, Place, TabId, TabKey,
};
use super::super::state::{EditorDocument, EditorPrompt};
use super::super::tab_strip::StripTab;
use super::untitled::untitled_name;

/// What a file, diff or commit tab of the strip asks for: a click, a double click, its ✕, or an
/// item of its menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FileTabAction {
    Show,
    /// Make a preview tab permanent (a double click).
    Promote,
    Close,
    /// Save (Save As… for the scratchpad).
    Save,
    Reveal,
    /// Open the file's changes against the index in a Working Tree diff tab.
    GitChanges,
    /// Open the unsaved changes against the saved file in a diff tab.
    CompareWithSaved,
    /// A diff tab's file, in its own tab.
    OpenFile,
    /// The file's path, or a commit's hash.
    CopyPath,
    /// The file, or the buffer's text, to a chat (not for diffs and commits).
    AddToChat,
}

/// What the strip draws for a file, diff or commit tab, from its document when it is open.
pub(crate) struct FileTabLook {
    pub(crate) dirty: bool,
    /// The file was found gone from disk.
    pub(crate) gone: bool,
    /// Replaced by the next single-click open: drawn in italics.
    pub(crate) preview: bool,
    pub(crate) scratchpad: bool,
    /// A New File buffer: it has no file to reveal, copy or compare with.
    pub(crate) untitled: bool,
    /// The document is open: the menu offers its actions.
    pub(crate) open: bool,
    pub(crate) diff: bool,
    pub(crate) commit: bool,
    pub(crate) image: bool,
    pub(crate) text: bool,
}

/// The runtime state of the file tabs, kept beside the layout and never saved.
#[derive(Default)]
pub(crate) struct FileTabState {
    /// Files of open tabs that were found gone from disk: their tabs are struck through.
    missing: HashSet<PathBuf>,
    /// Files whose tab could not load them; tried again when the tab is shown again.
    failed: HashSet<PathBuf>,
    /// The tabs in front of the groups on screen last frame, to notice a tab coming to the
    /// front.
    front: Vec<(PathBuf, TabId)>,
    /// Whether the window had focus last frame.
    pub(super) window_focused: bool,
    /// The tab in front when the file picker opened, shown again if the picker is cancelled.
    pub(super) before_picker: Option<TabId>,
    /// Shows of this file open a preview tab there (a single click in Explorer: the focused
    /// group; an ⌥-click: the other group), also once a remote file has arrived.
    preview: Option<(PathBuf, Place)>,
    /// The preview tabs in front and their documents' content revisions: an edit makes such a
    /// tab permanent.
    preview_revisions: Vec<(TabId, u64)>,
    /// The diff and commit tabs' diffs and patches.
    pub(super) diffs: super::diff_tabs::DiffTabState,
}

impl FileTabState {
    /// `path` could not be loaded: its tab stops asking until it is shown again.
    pub(super) fn failed(&mut self, path: PathBuf) {
        self.failed.insert(path);
    }
}

/// The tab key of an open document.
pub(crate) fn document_key(document: &EditorDocument) -> TabKey {
    if document.is_scratchpad {
        TabKey::Scratchpad
    } else if let Some(n) = document.untitled {
        TabKey::Untitled(n)
    } else {
        TabKey::File(document.path.clone())
    }
}

/// The keys of `layout`'s tabs, left group first.
fn layout_keys(layout: &Layout) -> Vec<(TabId, TabKey)> {
    layout
        .groups()
        .into_iter()
        .flat_map(|group| layout.group(group).map_or(&[][..], |g| g.tabs()).to_vec())
        .filter_map(|tab| Some((tab, layout.tab(tab)?.key().clone())))
        .collect()
}

impl OxiApp {
    /// Whether the file of a file tab was found gone from disk: its tab is struck through.
    pub(crate) fn file_tab_gone(&self, path: &Path) -> bool {
        self.conv.editor.file_tabs.missing.contains(path)
    }

    /// How a file tab's tooltip names `path`: relative to the shown worktree.
    pub(crate) fn file_tab_path(&self, path: &Path) -> String {
        super::support::display_path(Path::new(&self.active_workspace().root_path), path)
    }

    /// How the strip draws `tab`, a file, an untitled buffer, the scratchpad, a diff or a
    /// commit.
    pub(crate) fn file_tab_look(&self, tab: &StripTab) -> FileTabLook {
        let key = match tab {
            StripTab::File { path, .. } | StripTab::Diff { path, .. } => {
                Some(TabKey::File(path.clone()))
            }
            StripTab::Untitled(_, n) => Some(TabKey::Untitled(*n)),
            StripTab::Scratchpad(_) => Some(TabKey::Scratchpad),
            _ => None,
        };
        let document = key.as_ref().and_then(|key| {
            self.conv
                .editor
                .documents
                .iter()
                .find(|d| document_key(d) == *key)
        });
        let editable = match tab {
            StripTab::Diff { source, .. } => *source != DiffSource::Staged,
            _ => true,
        };
        let root = self.layout_root(self.conv.active_workspace);
        let preview = self
            .layouts
            .store
            .layout(&root)
            .and_then(|layout| layout.tab(tab.tab()))
            .is_some_and(|t| t.preview());
        FileTabLook {
            dirty: editable && document.is_some_and(|d| !d.is_scratchpad && d.is_dirty()),
            gone: matches!(tab, StripTab::File { path, .. } if self.file_tab_gone(path)),
            preview,
            scratchpad: key == Some(TabKey::Scratchpad),
            untitled: matches!(key, Some(TabKey::Untitled(_))),
            open: document.is_some(),
            diff: matches!(tab, StripTab::Diff { .. }),
            commit: matches!(tab, StripTab::Commit { .. }),
            image: document.is_some_and(|d| d.media == Some(super::MediaKind::Image)),
            text: document
                .is_some_and(|d| d.media.is_none() && !d.is_scratchpad && d.untitled.is_none()),
        }
    }

    /// The labels of the file, untitled, diff and commit tabs among `tabs` (`None` for chats,
    /// terminals and web pages): file names, with as much of their folders as tells two of the same name
    /// apart, what a diff compares (`x.rs (Working Tree)`), `Untitled-n`, `Commit a1b2c3d`.
    pub(crate) fn file_tab_labels(&self, tabs: &[StripTab]) -> Vec<Option<String>> {
        let paths: Vec<&Path> = tabs
            .iter()
            .filter_map(|tab| match tab {
                StripTab::File { path, .. } | StripTab::Diff { path, .. } => Some(path.as_path()),
                StripTab::Scratchpad(_) => Some(Path::new("Scratchpad")),
                StripTab::Chat(_)
                | StripTab::Untitled(..)
                | StripTab::Commit { .. }
                | StripTab::Terminal(..)
                | StripTab::Browser(_) => None,
            })
            .collect();
        let mut names = super::editor_tabs::disambiguated_tab_labels(&paths).into_iter();
        tabs.iter()
            .map(|tab| match tab {
                StripTab::File { .. } | StripTab::Scratchpad(_) => names.next(),
                StripTab::Untitled(_, n) => Some(untitled_name(*n)),
                StripTab::Diff { source, .. } => names
                    .next()
                    .map(|name| format!("{name} ({})", super::diff_tabs::source_label(source))),
                StripTab::Commit { hash, .. } => Some(super::diff_tabs::commit_label(hash)),
                StripTab::Chat(_) | StripTab::Terminal(..) | StripTab::Browser(_) => None,
            })
            .collect()
    }

    /// Carries out what a file, diff or commit tab of the active worktree's strip asked for.
    pub(crate) fn file_tab_action(
        &mut self,
        ctx: &eframe::egui::Context,
        tab: TabId,
        action: FileTabAction,
    ) {
        let wi = self.conv.active_workspace;
        let key = self.tab_key(tab);
        match action {
            FileTabAction::Close => return self.request_close_tab(tab),
            FileTabAction::Promote => {
                self.apply_layout(wi, Command::Promote(tab));
                return;
            }
            FileTabAction::CopyPath => {
                let root = PathBuf::from(&self.active_workspace().root_path);
                match key {
                    Some(TabKey::File(path) | TabKey::Diff { path, .. }) => {
                        ctx.copy_text(super::editor_tabs::copy_path_label(&root, &path));
                    }
                    Some(TabKey::Commit(hash)) => ctx.copy_text(hash),
                    _ => {}
                }
                return;
            }
            FileTabAction::AddToChat => {
                if let Some(key) = key {
                    self.add_to_chat(ctx, self.tab_content(&key));
                }
                return;
            }
            FileTabAction::OpenFile => {
                if let Some(TabKey::Diff { path, .. }) = key {
                    self.open_editor_file(path);
                    self.conv.editor.focus_editor_next_frame = true;
                }
                return;
            }
            FileTabAction::Reveal => {
                if let Some(TabKey::File(path) | TabKey::Diff { path, .. }) = key {
                    self.show_tab(tab);
                    self.show_explorer(super::super::right_sidebar::ExplorerView::Files);
                    self.conv.explorer.filter.clear();
                    self.conv.explorer.filter_open = false;
                    self.reveal_editor_file_in_explorer(&path);
                }
                return;
            }
            _ => {}
        }
        self.show_tab(tab);
        let Some(index) = self.conv.editor.active else {
            return;
        };
        match action {
            FileTabAction::Save => self.save_editor_file(ctx),
            FileTabAction::GitChanges => {
                self.open_document_diff(index, super::DiffSource::WorkTree, None);
            }
            FileTabAction::CompareWithSaved => {
                self.open_document_diff(index, super::DiffSource::Unsaved, None);
            }
            _ => {}
        }
    }

    /// What tab `tab` of the active worktree shows.
    fn tab_key(&self, tab: TabId) -> Option<TabKey> {
        let root = self.layout_root(self.conv.active_workspace);
        Some(self.layouts.store.layout(&root)?.tab(tab)?.key().clone())
    }

    /// Whether the editor is what has focus: a file, an untitled buffer, the scratchpad, a diff
    /// or a commit is the focused group's tab. The editor can also show beside a focused chat
    /// (see [`OxiApp::editor_tab`]); that does not count.
    pub(crate) fn editor_in_front(&self) -> bool {
        self.front_tab().is_some_and(|(_, key)| key.in_editor())
    }

    /// Whether a file can open in the active worktree: only where it gets a tab. With no project
    /// open it can't; on a remote whose tabs have not loaded it can't yet, and the chat says so.
    /// A local worktree's chats are on disk, so its tabs load now if they had not.
    pub(crate) fn ensure_files_can_open(&mut self) -> bool {
        if self.no_project_open() {
            return false;
        }
        let wi = self.conv.active_workspace;
        if self.layouts.is_loaded(&self.layout_root(wi)) {
            return true;
        }
        if crate::remote::is_remote(&self.conv.workspaces[wi].root_path) {
            self.notify_composer("Connecting to server…");
            return false;
        }
        self.layout_chats_loaded(wi);
        true
    }

    /// [`OxiApp::follow_file_tabs`] at once, with the window focus it last saw.
    pub(crate) fn refollow_file_tabs(&mut self) {
        let focused = self.conv.editor.file_tabs.window_focused;
        self.follow_file_tabs(focused);
    }

    /// The editor for a file tab whose file could not be opened (or is still on its way from a
    /// remote host): why, in place of the text.
    pub(super) fn render_unopened_file_tab(
        &mut self,
        ui: &mut eframe::egui::Ui,
        pane: &super::EditorPane,
    ) {
        let TabKey::File(path) = &pane.key else {
            return;
        };
        let note = if self.file_tab_gone(path) {
            format!("{} is no longer on disk.", path.display())
        } else if self.conv.editor.file_tabs.failed.contains(path) {
            format!("{} could not be opened.", path.display())
        } else {
            format!("Opening {}…", path.display())
        };
        self.render_editor_error(ui, pane);
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(
                eframe::egui::RichText::new(note)
                    .size(crate::theme::FS_SMALL)
                    .color(crate::theme::c_text_muted()),
            );
        });
    }

    /// Shows document `index` of the shown worktree, opening or focusing its tab. The worktree's
    /// tabs have loaded, or it would have no document ([`OxiApp::ensure_files_can_open`]).
    pub(crate) fn show_document(&mut self, index: usize) {
        let editor = &mut self.conv.editor;
        let Some(document) = editor.documents.get(index) else {
            return;
        };
        let (key, path) = (document_key(document), document.path.clone());
        editor.active = Some(index);
        editor.hidden_active = None;
        let command = self.document_command(key, &path);
        self.apply_layout(self.conv.active_workspace, command);
        self.follow_pane();
    }

    /// What opens or focuses tab `key` of the document at `path`: a preview if the click on it
    /// asked for one.
    pub(super) fn document_command(&mut self, key: TabKey, path: &Path) -> Command {
        let preview = &mut self.conv.editor.file_tabs.preview;
        match preview.take_if(|(wanted, _)| wanted == path) {
            Some((_, place)) => self.open_command(key, true, place),
            None => self.open_command(key, false, Place::Active),
        }
    }

    /// A single click on a file in Explorer: its tab opens as a preview, which the next single
    /// click replaces. An open tab is only focused.
    pub(crate) fn preview_editor_file(&mut self, path: PathBuf) {
        self.preview_editor_file_at(path, Place::Active);
    }

    /// An ⌥-click on a file in Explorer: a preview in the other group, splitting the view if
    /// there is one group. A tab open in the focused group moves there.
    pub(crate) fn preview_editor_file_beside(&mut self, path: PathBuf) {
        self.preview_editor_file_at(path, Place::Other);
    }

    fn preview_editor_file_at(&mut self, path: PathBuf, place: Place) {
        if !self.ensure_files_can_open() {
            return;
        }
        let wanted = crate::vfs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let remote = crate::vfs::is_remote(&wanted);
        self.conv.editor.file_tabs.preview = Some((wanted, place));
        self.conv.editor.git_full_highlight_path = None;
        self.open_editor_file_impl(path, true);
        // Only a remote file arrives later; a local one has opened (or failed to) by now.
        if !remote {
            self.cancel_preview_open();
        }
    }

    /// A permanent open from anywhere: a pending preview open of a file is called off.
    pub(super) fn cancel_preview_open(&mut self) {
        self.conv.editor.file_tabs.preview = None;
    }

    /// Closes tab `tab` of the active worktree: its ✕, a middle click, its menu's Close, ⌘W,
    /// Ctrl+Shift+W. The scratchpad saves itself first; the rest is [`OxiApp::close_tabs`].
    pub(crate) fn request_close_tab(&mut self, tab: TabId) {
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        let is_scratchpad = self
            .layouts
            .store
            .layout(&root)
            .and_then(|layout| layout.tab(tab))
            .is_some_and(|t| t.key() == &TabKey::Scratchpad);
        if is_scratchpad
            && let Some(index) = self
                .conv
                .editor
                .documents
                .iter()
                .position(|d| d.is_scratchpad)
        {
            self.autosave_scratchpad(index);
        }
        self.close_tabs(wi, Command::close(tab));
    }

    /// Runs a bulk close on the active worktree's strip: Close Others, Close to the Right, Close
    /// All Tabs. The scratchpad, which it may cover, saves itself first; pinned tabs stay.
    pub(crate) fn request_close_tabs(&mut self, command: Command) {
        if let Some(index) = self
            .conv
            .editor
            .documents
            .iter()
            .position(|d| d.is_scratchpad)
        {
            self.autosave_scratchpad(index);
        }
        self.close_tabs(self.conv.active_workspace, command);
    }

    /// The documents worktree `wi`'s tabs show (a diff its file's), as their file, untitled and
    /// scratchpad tabs' keys, for [`OxiApp::close_tabs`] to tell which documents a close left
    /// without a tab.
    pub(crate) fn document_tab_keys(&self, wi: usize) -> Vec<TabKey> {
        let root = self.layout_root(wi);
        let Some(layout) = self.layouts.store.layout(&root) else {
            return Vec::new();
        };
        let mut keys: Vec<TabKey> = Vec::new();
        for (_, key) in layout_keys(layout) {
            if let Some(shown) = key.shown_document()
                && !keys.contains(&shown)
            {
                keys.push(shown);
            }
        }
        keys
    }

    /// A close that needs asking: closing one unsaved file or untitled buffer alone gets the
    /// editor's Save / Don't Save / Cancel (which then closes through
    /// [`OxiApp::drop_document`]); anything else, bulk closes included, the generic prompt.
    /// `false` when `confirm` is not that single document of the shown worktree.
    pub(crate) fn ask_to_close_unsaved_file(&mut self, wi: usize, confirm: &Confirm) -> bool {
        let [ConfirmItem::UnsavedDocument(doc)] = confirm.items.as_slice() else {
            return false;
        };
        // Its answer closes that file only: a bulk close would stop there.
        if !matches!(confirm.then, Command::Close { .. }) || wi != self.conv.active_workspace {
            return false;
        }
        // The prompt names the document by its `path`, which is an untitled buffer's name.
        let path = match doc {
            DocRef::Path(path) => path.clone(),
            DocRef::Untitled(n) => PathBuf::from(untitled_name(*n)),
        };
        self.conv.editor.prompt = Some(EditorPrompt::Close(path));
        true
    }

    /// Tabs of worktree `wi` closed: documents no tab shows any more go, and the shown document
    /// follows the tab now in front.
    pub(crate) fn after_tabs_closed(&mut self, wi: usize, open_before: &[TabKey]) {
        self.forget_closed_tabs(wi, open_before);
        if wi == self.conv.active_workspace {
            let focused = self.conv.editor.file_tabs.window_focused;
            self.follow_file_tabs(focused);
        }
    }

    /// Tabs of worktree `wi` closed (or a preview was replaced): the documents that no tab
    /// shows any more go, with the closed diff and commit tabs' state. `open_before` is
    /// [`OxiApp::document_tab_keys`] from before.
    pub(crate) fn forget_closed_tabs(&mut self, wi: usize, open_before: &[TabKey]) {
        if wi == self.conv.active_workspace {
            let open_now = self.document_tab_keys(wi);
            for key in open_before {
                if !open_now.contains(key) {
                    self.forget_closed_document(key);
                }
            }
        }
        self.forget_closed_diff_tabs(&self.layout_root(wi));
    }

    /// Removes document `index` of the shown worktree and closes its tab, without asking: the
    /// user answered already, or the file is gone.
    pub(crate) fn drop_document(&mut self, index: usize) {
        let Some(document) = self.conv.editor.documents.get(index) else {
            return;
        };
        let key = document_key(document);
        self.conv.editor.remove_document(index);
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        // Its file tab and the diffs that edit it.
        let doc = key.document();
        let tabs: Vec<TabId> = self
            .layouts
            .store
            .layout(&root)
            .map(layout_keys)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, k)| *k == key || (doc.is_some() && k.document() == doc))
            .map(|(tab, _)| tab)
            .collect();
        for tab in tabs {
            self.apply_layout(wi, Command::close(tab));
        }
        self.forget_closed_diff_tabs(&root);
    }

    /// A tab showing `key` closed: its document goes, unless another tab still shows it. The
    /// scratchpad stays while any worktree has it as a tab.
    fn forget_closed_document(&mut self, key: &TabKey) {
        let roots: Vec<PathBuf> = match key {
            TabKey::Scratchpad => (0..self.conv.workspaces.len())
                .map(|wi| self.layout_root(wi))
                .collect(),
            _ => vec![self.layout_root(self.conv.active_workspace)],
        };
        let still_shown = roots.iter().any(|root| {
            self.layouts.store.layout(root).is_some_and(|layout| {
                layout_keys(layout)
                    .iter()
                    .any(|(_, k)| k.shown_document().as_ref() == Some(key))
            })
        });
        if still_shown {
            return;
        }
        if let Some(index) = self
            .conv
            .editor
            .documents
            .iter()
            .position(|d| document_key(d) == *key)
        {
            self.conv.editor.remove_document(index);
        }
    }

    /// A file or folder of the shown worktree was renamed, and its open documents with it:
    /// their tabs follow.
    pub(super) fn rename_file_tabs(&mut self, from: &Path, to: &Path) {
        let root = self.layout_root(self.conv.active_workspace);
        if self.layouts.store.rename_path(&root, from, to) {
            self.layouts.changed();
        }
    }

    /// Every frame: brings the documents in line with the tabs the groups on screen have in
    /// front, then follows the one commands act on ([`OxiApp::editor_tab`]). A file tab whose
    /// document is not open yet loads it; a diff tab shows its file's document in diff mode
    /// (see `diff_tabs`). With no such tab in front the editor hides. Files of the worktree's
    /// tabs are looked for on disk when the window gains focus, and a file tab's when it comes
    /// to the front. A preview tab whose document is edited becomes permanent.
    pub(crate) fn follow_file_tabs(&mut self, window_focused: bool) {
        let root = self.layout_root(self.conv.active_workspace);
        if self.active_layout().is_none() {
            return;
        }
        let layouts = &self.layouts.store;
        let editor = &mut self.conv.editor;
        editor.other_groups.retain(|(root, group), _| {
            let layout = layouts.layout(root);
            layout.is_some_and(|layout| layout.group(*group).is_some())
        });
        editor.file_tabs.diffs.retain_worktrees(layouts);
        let gained_focus = window_focused && !editor.file_tabs.window_focused;
        editor.file_tabs.window_focused = window_focused;
        if gained_focus {
            self.look_for_tab_files();
        }
        let shown = self.editor_panes();
        let front = shown.iter().map(|pane| (root.clone(), pane.tab)).collect();
        let before = std::mem::replace(&mut self.conv.editor.file_tabs.front, front);
        for pane in &shown {
            let newly_shown = !before.contains(&(root.clone(), pane.tab));
            match &pane.key {
                key @ TabKey::Diff { .. } => self.keep_diff_tab(&root, key, newly_shown),
                key @ TabKey::Commit(_) => self.keep_patch_tab(&root, key, newly_shown),
                key => {
                    if newly_shown && let TabKey::File(path) = key {
                        self.look_for_file(path);
                        self.conv.editor.file_tabs.failed.remove(path);
                    }
                    if self.document_of_tab(key).is_none() {
                        self.load_tab_document(key);
                    }
                }
            }
        }
        self.promote_edited_previews(&shown);
        self.follow_pane();
    }

    /// Editing the document of a preview tab, one of the panes `shown`, makes the tab permanent.
    /// A reload from disk is no edit: the document stays clean.
    fn promote_edited_previews(&mut self, shown: &[super::EditorPane]) {
        let mut edited = Vec::new();
        let mut revisions = Vec::new();
        for pane in shown {
            let preview = self
                .active_layout()
                .and_then(|layout| layout.tab(pane.tab))
                .is_some_and(|tab| tab.preview());
            let document = self.document_of_tab(&pane.key);
            let Some(document) = document.filter(|_| preview) else {
                continue;
            };
            let document = &self.conv.editor.documents[document];
            let revision = document.content_revision;
            let before = &self.conv.editor.file_tabs.preview_revisions;
            let known = before.iter().find(|(tab, _)| *tab == pane.tab);
            if known.is_some_and(|(_, before)| *before != revision) && document.is_dirty() {
                edited.push(pane.tab);
            } else {
                revisions.push((pane.tab, revision));
            }
        }
        self.conv.editor.file_tabs.preview_revisions = revisions;
        for tab in edited {
            self.apply_layout(self.conv.active_workspace, Command::Promote(tab));
        }
    }

    /// Opens the document of a file tab that has none yet, without showing the tab: a restored
    /// tab, or the scratchpad after another worktree closed its tab. A tab that kept an unsaved
    /// buffer has its document already (`hot_exit.rs`); an untitled tab without one comes back
    /// empty.
    fn load_tab_document(&mut self, key: &TabKey) {
        match key {
            TabKey::Scratchpad => self.push_scratchpad(),
            TabKey::Untitled(n) => self.push_untitled_document(*n),
            TabKey::File(path) => {
                if self.conv.editor.file_tabs.failed.contains(path) {
                    return;
                }
                if crate::vfs::is_remote(path) {
                    let worktree = self.layout_root(self.conv.active_workspace);
                    let io = &mut self.conv.editor.remote_io;
                    io.load_for_tab(path.clone(), worktree);
                    return;
                }
                match super::documents::load_document(path) {
                    // Shown by its tab, as it is (a preview stays one).
                    Ok(loaded) => {
                        self.insert_loaded_document(path.clone(), loaded);
                        self.tab_loaded(key, None);
                    }
                    Err(error) => {
                        self.conv.editor.file_tabs.failed.insert(path.clone());
                        self.look_for_file(path);
                        self.tab_loaded(key, Some(error));
                    }
                }
            }
            _ => {}
        }
    }

    /// The file of tab `key` loaded, or failed with `error`. The editor says so above the file
    /// commands act on, so only when that is this one: the tab itself says it did not open.
    pub(super) fn tab_loaded(&mut self, key: &TabKey, error: Option<String>) {
        if self.editor_tab().is_some_and(|(_, shown)| shown == key) {
            self.conv.editor.error = error;
        }
    }

    /// Notes whether a file tab's file is still on disk. Remote files are left alone.
    fn look_for_file(&mut self, path: &Path) {
        if crate::vfs::is_remote(path) {
            return;
        }
        let missing = &mut self.conv.editor.file_tabs.missing;
        match std::fs::metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.insert(path.to_owned());
            }
            _ => {
                missing.remove(path);
            }
        }
    }

    /// Looks for the files of every file tab of the active worktree.
    fn look_for_tab_files(&mut self) {
        let Some(tabs) = self.strip_tabs(self.conv.active_workspace) else {
            return;
        };
        for tab in tabs {
            if let StripTab::File { path, .. } = tab {
                self.look_for_file(&path);
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
