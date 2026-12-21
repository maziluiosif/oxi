//! File tabs: open files, the scratchpad, diffs and commits as tabs of the worktree's layout, in
//! the same strip as its chats. Diff and commit tabs are `diff_tabs`'.
//!
//! The layout ([`super::super::layout`]) says which files are open as tabs and which tab is in
//! front. The documents themselves stay in `EditorState.documents` (the shown worktree's) and
//! `parked_documents` (the others'), one per path, and `EditorState.active` stays a cache of the
//! document in front, as `Workspace.active` is for the current chat:
//! - Whatever shows a document goes through [`OxiApp::show_document`], which opens or focuses
//!   its tab.
//! - [`OxiApp::follow_file_tabs`] runs every frame and brings the cache in line with the
//!   layout: a file tab in front shows its document, loading it from disk the first time (tabs
//!   restored after a restart load lazily); a chat in front hides the editor.
//!
//! A worktree whose layout has not loaded (a remote before its chat list arrives, the stand-in
//! used without any workspace) keeps the editor as before, without tabs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::super::OxiApp;
use super::super::chat_tabs::ChatTab;
use super::super::layout::{
    Command, Confirm, ConfirmItem, DiffSource, DocRef, Layout, Place, TabId, TabKey,
};
use super::super::state::{EditorDocument, EditorPrompt};
use super::untitled::untitled_name;

/// A tab of the strip, with what it shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum StripTab {
    Chat(ChatTab),
    File {
        tab: TabId,
        path: PathBuf,
    },
    Scratchpad(TabId),
    /// A New File buffer not saved yet, and its number in the worktree.
    Untitled(TabId, u32),
    /// A file's changes against `source`.
    Diff {
        tab: TabId,
        path: PathBuf,
        source: DiffSource,
    },
    /// A whole commit's changes.
    Commit {
        tab: TabId,
        hash: String,
    },
    /// A terminal tab, and its place among the strip's terminals (for "Shell n").
    Terminal(TabId, usize),
}

impl StripTab {
    pub(crate) fn tab(&self) -> TabId {
        match self {
            Self::Chat(chat) => chat.tab,
            Self::File { tab, .. }
            | Self::Scratchpad(tab)
            | Self::Untitled(tab, _)
            | Self::Diff { tab, .. }
            | Self::Commit { tab, .. }
            | Self::Terminal(tab, _) => *tab,
        }
    }
}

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
    /// The tab in front last frame, to notice a tab coming to the front.
    front: Option<(PathBuf, TabId)>,
    /// Whether the window had focus last frame.
    pub(super) window_focused: bool,
    /// The tab in front when the file picker opened, shown again if the picker is cancelled.
    pub(super) before_picker: Option<TabId>,
    /// Shows of this file open a preview tab there (a single click in Explorer: the focused
    /// group; an ⌥-click: the other group), also once a remote file has arrived.
    preview: Option<(PathBuf, Place)>,
    /// The preview tab in front and its document's content revision: an edit makes it
    /// permanent.
    preview_revision: Option<(TabId, u64)>,
    /// The diff and commit tabs' diffs and patches.
    pub(super) diffs: super::diff_tabs::DiffTabState,
}

impl FileTabState {
    /// `path` could not be loaded: its tab stops asking until it is shown again.
    pub(super) fn failed(&mut self, path: PathBuf) {
        self.failed.insert(path);
    }
}

/// The document a tab shows, as the key of the file's own tab: diffs show their file's.
fn shown_document(key: &TabKey) -> Option<TabKey> {
    match key {
        TabKey::File(path) | TabKey::Diff { path, .. } => Some(TabKey::File(path.clone())),
        TabKey::Untitled(_) | TabKey::Scratchpad => Some(key.clone()),
        _ => None,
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

/// Whether `document` is the one a tab with `key` shows.
fn shows(key: &TabKey, document: &EditorDocument) -> bool {
    match key {
        TabKey::Scratchpad => document.is_scratchpad,
        TabKey::Untitled(n) => document.untitled == Some(*n),
        TabKey::File(path) => {
            !document.is_scratchpad && document.untitled.is_none() && document.path == *path
        }
        _ => false,
    }
}

impl OxiApp {
    /// Worktree `wi`'s tabs, left group first, each group in strip order. `None` until its chat
    /// list has loaded. A chat tab whose chat is not listed (yet) is left out, and so are kinds
    /// the strip does not show yet.
    pub(crate) fn strip_tabs(&self, wi: usize) -> Option<Vec<StripTab>> {
        let root = self.layout_root(wi);
        if !self.layouts.is_loaded(&root) {
            return None;
        }
        let layout = self.layouts.store.layout(&root)?;
        let mut tabs = Vec::new();
        let mut terminals = 0;
        for group in layout.groups() {
            for &tab in layout.group(group).map_or(&[][..], |g| g.tabs()) {
                let Some(t) = layout.tab(tab) else {
                    continue;
                };
                match t.key() {
                    TabKey::Chat(chat) => {
                        if let Some(si) = self.session_of_chat(wi, chat) {
                            tabs.push(StripTab::Chat(ChatTab {
                                tab,
                                si,
                                view_only: t.view_only(),
                            }));
                        }
                    }
                    TabKey::File(path) => tabs.push(StripTab::File {
                        tab,
                        path: path.clone(),
                    }),
                    TabKey::Scratchpad => tabs.push(StripTab::Scratchpad(tab)),
                    TabKey::Untitled(n) => tabs.push(StripTab::Untitled(tab, *n)),
                    TabKey::Diff { path, source } => tabs.push(StripTab::Diff {
                        tab,
                        path: path.clone(),
                        source: source.clone(),
                    }),
                    TabKey::Commit(hash) => tabs.push(StripTab::Commit {
                        tab,
                        hash: hash.clone(),
                    }),
                    TabKey::Terminal => {
                        tabs.push(StripTab::Terminal(tab, terminals));
                        terminals += 1;
                    }
                }
            }
        }
        Some(tabs)
    }

    /// Whether the file of a file tab was found gone from disk: its tab is struck through.
    pub(crate) fn file_tab_gone(&self, path: &Path) -> bool {
        self.conv.editor.file_tabs.missing.contains(path)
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
        let document = key
            .as_ref()
            .and_then(|key| self.conv.editor.documents.iter().find(|d| shows(key, d)));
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

    /// The labels of the file, untitled, diff and commit tabs among `tabs` (`None` for chats and
    /// terminals): file names, with as much of their folders as tells two of the same name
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
                | StripTab::Terminal(..) => None,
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
                StripTab::Chat(_) | StripTab::Terminal(..) => None,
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

    /// The active worktree's tab in front, once its layout has loaded.
    pub(crate) fn front_tab(&self) -> Option<(TabId, &TabKey)> {
        let root = self.layout_root(self.conv.active_workspace);
        if !self.layouts.is_loaded(&root) {
            return None;
        }
        let layout = self.layouts.store.layout(&root)?;
        let tab = layout.active_tab()?;
        Some((tab, layout.tab(tab)?.key()))
    }

    /// Whether a file, an untitled buffer, the scratchpad, a diff or a commit is the tab in
    /// front.
    fn file_tab_in_front(&self) -> bool {
        self.front_tab().is_some_and(|(_, key)| {
            matches!(
                key,
                TabKey::File(_)
                    | TabKey::Untitled(_)
                    | TabKey::Scratchpad
                    | TabKey::Diff { .. }
                    | TabKey::Commit(_)
            )
        })
    }

    /// Whether the editor is what has focus: a file, diff or commit is the focused group's tab,
    /// or (without tabs) a document is shown. The editor can also show beside a focused chat
    /// (see [`OxiApp::editor_tab`]); that does not count.
    pub(crate) fn editor_in_front(&self) -> bool {
        if self.active_layout().is_some() {
            self.file_tab_in_front()
        } else {
            self.conv.editor.active_document().is_some()
        }
    }

    /// [`OxiApp::follow_file_tabs`] at once, with the window focus it last saw.
    pub(crate) fn refollow_file_tabs(&mut self) {
        let focused = self.conv.editor.file_tabs.window_focused;
        self.follow_file_tabs(focused);
    }

    /// What the header names while the editor is in front: the file, relative to the worktree,
    /// and what a diff compares; a commit.
    pub(crate) fn editor_title(&self) -> String {
        let root = PathBuf::from(&self.active_workspace().root_path);
        match self.editor_tab() {
            Some((_, TabKey::Diff { path, source })) => {
                return format!(
                    "{} ({})",
                    super::support::display_path(&root, path),
                    super::diff_tabs::source_label(source)
                );
            }
            Some((_, TabKey::Commit(hash))) => return super::diff_tabs::commit_label(hash),
            _ => {}
        }
        let path = match self.conv.editor.active_document() {
            Some(document) if document.is_scratchpad => return "Scratchpad".into(),
            Some(document) => match document.untitled {
                Some(n) => return untitled_name(n),
                None => document.path.clone(),
            },
            None => match self.editor_tab() {
                Some((_, TabKey::File(path))) => path.clone(),
                Some((_, TabKey::Scratchpad)) => return "Scratchpad".into(),
                Some((_, TabKey::Untitled(n))) => return untitled_name(*n),
                _ => return "Changes".into(),
            },
        };
        super::support::display_path(&root, &path)
    }

    /// The editor for a file tab whose file could not be opened (or is still on its way from a
    /// remote host): why, in place of the text.
    pub(super) fn render_unopened_file_tab(&mut self, ui: &mut eframe::egui::Ui) {
        let Some((_, TabKey::File(path))) = self.editor_tab() else {
            return;
        };
        let note = if self.file_tab_gone(path) {
            format!("{} is no longer on disk.", path.display())
        } else if self.conv.editor.file_tabs.failed.contains(path) {
            format!("{} could not be opened.", path.display())
        } else {
            format!("Opening {}…", path.display())
        };
        if let Some(error) = self.conv.editor.error.clone()
            && crate::ui::chrome::dismissible_notice(ui, "editor_error", &error)
        {
            self.conv.editor.error = None;
        }
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(
                eframe::egui::RichText::new(note)
                    .size(crate::theme::FS_SMALL)
                    .color(crate::theme::c_text_muted()),
            );
        });
    }

    /// Shows document `index` of the shown worktree, opening or focusing its tab.
    pub(crate) fn show_document(&mut self, index: usize) {
        let editor = &mut self.conv.editor;
        let Some(document) = editor.documents.get(index) else {
            return;
        };
        let key = document_key(document);
        let preview = editor
            .file_tabs
            .preview
            .take_if(|(path, _)| *path == document.path)
            .map(|(_, place)| place);
        editor.active = Some(index);
        editor.hidden_active = None;
        let wi = self.conv.active_workspace;
        if self.layouts.is_loaded(&self.layout_root(wi)) {
            let command = match preview {
                Some(place) => self.open_command(key, true, place),
                None => self.open_command(key, false, Place::Active),
            };
            self.apply_layout(wi, command);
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

    /// A click on tab `tab` of the active worktree's strip: its chat, file or terminal comes to
    /// the front.
    pub(crate) fn show_tab(&mut self, tab: TabId) {
        let wi = self.conv.active_workspace;
        let Some(shown) = self
            .strip_tabs(wi)
            .and_then(|tabs| tabs.into_iter().find(|t| t.tab() == tab))
        else {
            return;
        };
        match shown {
            StripTab::Chat(chat) => {
                self.select_session_in_workspace(wi, chat.si);
                self.reveal_chat_view();
            }
            StripTab::Terminal(..) => self.show_terminal_tab(tab),
            StripTab::File { .. }
            | StripTab::Scratchpad(_)
            | StripTab::Untitled(..)
            | StripTab::Diff { .. }
            | StripTab::Commit { .. } => {
                self.apply_layout(wi, Command::Focus(tab));
                let editor = &mut self.conv.editor;
                editor.focus_editor_next_frame = true;
                let focused = editor.file_tabs.window_focused;
                self.follow_file_tabs(focused);
            }
        }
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
            if let Some(shown) = shown_document(&key)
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
        if !self.layouts.is_loaded(&root) {
            return;
        }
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
                    .any(|(_, k)| shown_document(k).as_ref() == Some(key))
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
            .position(|d| shows(key, d))
        {
            self.conv.editor.remove_document(index);
        }
    }

    /// Ctrl+Tab / Ctrl+⇧Tab and ⌘⇧] / [: the next or previous tab of the active worktree, in
    /// strip order, wrapping. `false` when the worktree has no tabs yet.
    pub(crate) fn step_tab(&mut self, back: bool) -> bool {
        let Some(tabs) = self.strip_tabs(self.conv.active_workspace) else {
            return false;
        };
        let order: Vec<TabId> = tabs.iter().map(StripTab::tab).collect();
        let current = self.front_tab().map(|(tab, _)| tab);
        let next = match current {
            Some(current) => super::super::sidebar::stepping::stepped(&order, current, back),
            None => order.first().copied(),
        };
        if let Some(next) = next {
            self.show_tab(next);
        }
        true
    }

    /// ⌘1–9 (Alt+1–9 off macOS): the nth tab of the active worktree, 9 being the last.
    pub(crate) fn select_tab(&mut self, n: usize) {
        let Some(tabs) = self.strip_tabs(self.conv.active_workspace) else {
            return;
        };
        let index = if n == 9 {
            tabs.len().checked_sub(1)
        } else {
            Some(n - 1)
        };
        if let Some(tab) = index.and_then(|i| tabs.get(i)) {
            self.show_tab(tab.tab());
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

    /// The chat came to the front ([`OxiApp::reveal_chat_view`]): so does its tab.
    pub(crate) fn focus_current_chat_tab(&mut self) {
        let wi = self.conv.active_workspace;
        if let Some(tab) = self.chat_tab_of(wi, self.conv.workspaces[wi].active)
            && self.front_tab().is_some_and(|(front, _)| front != tab)
        {
            self.apply_layout(wi, Command::Focus(tab));
        }
    }

    /// Every frame: brings the shown document in line with the tab the editor shows
    /// ([`OxiApp::editor_tab`]: the focused group's, or the other group's beside a chat).
    /// A file tab whose document is not open yet loads it; a diff tab shows its file's document
    /// in diff mode (see `diff_tabs`). A chat in front hides the editor. Files of the
    /// worktree's tabs are looked for on disk when the window gains focus, and a file tab's when
    /// it comes to the front. A preview tab whose document is edited becomes permanent.
    pub(crate) fn follow_file_tabs(&mut self, window_focused: bool) {
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        if !self.layouts.is_loaded(&root) {
            return;
        }
        let gained_focus = window_focused && !self.conv.editor.file_tabs.window_focused;
        self.conv.editor.file_tabs.window_focused = window_focused;
        let Some((tab, key)) = self.editor_tab().map(|(tab, key)| (tab, key.clone())) else {
            self.hide_editor();
            return;
        };
        let front = Some((root.clone(), tab));
        let newly_shown = self.conv.editor.file_tabs.front != front;
        self.conv.editor.file_tabs.front = front;
        if gained_focus {
            self.look_for_tab_files();
        } else if newly_shown && let TabKey::File(path) = &key {
            self.look_for_file(path);
        }
        match &key {
            TabKey::File(_) | TabKey::Untitled(_) | TabKey::Scratchpad => {}
            TabKey::Diff { .. } => {
                self.show_diff_tab(&root, &key, newly_shown);
                self.promote_edited_preview(tab);
                return;
            }
            TabKey::Commit(_) => {
                self.show_commit_tab(&root, &key, newly_shown);
                return;
            }
            _ => {
                self.hide_editor();
                return;
            }
        }
        if newly_shown && let TabKey::File(path) = &key {
            self.conv.editor.file_tabs.failed.remove(path);
        }
        let editor = &mut self.conv.editor;
        match editor.documents.iter().position(|d| shows(&key, d)) {
            Some(index) => {
                if editor.active != Some(index) {
                    editor.active = Some(index);
                    editor.hidden_active = None;
                }
                // The file's own tab shows its text; its diff waits for its diff tab.
                self.park_document_diff(&root, index);
            }
            None => {
                editor.active = None;
                self.load_tab_document(&key);
            }
        }
        self.promote_edited_preview(tab);
    }

    /// Editing the document of preview tab `tab`, in front, makes the tab permanent. A reload
    /// from disk is no edit: the document stays clean.
    fn promote_edited_preview(&mut self, tab: TabId) {
        let root = self.layout_root(self.conv.active_workspace);
        let preview = self
            .layouts
            .store
            .layout(&root)
            .and_then(|layout| layout.tab(tab))
            .is_some_and(|t| t.preview());
        let revision = self
            .conv
            .editor
            .active_document()
            .map(|document| (document.content_revision, document.is_dirty()));
        let file_tabs = &mut self.conv.editor.file_tabs;
        let Some((revision, dirty)) = revision.filter(|_| preview) else {
            file_tabs.preview_revision = None;
            return;
        };
        match file_tabs.preview_revision {
            Some((shown, before)) if shown == tab && before != revision && dirty => {
                file_tabs.preview_revision = None;
                self.apply_layout(self.conv.active_workspace, Command::Promote(tab));
            }
            Some((shown, before)) if shown == tab && before == revision => {}
            _ => file_tabs.preview_revision = Some((tab, revision)),
        }
    }

    /// The chat is in front: the shown document waits behind it.
    fn hide_editor(&mut self) {
        let editor = &mut self.conv.editor;
        if let Some(index) = editor.active.take() {
            editor.hidden_active = Some(index);
        }
    }

    /// Opens the document of a file tab that has none yet: a restored tab, or the scratchpad
    /// after another worktree closed its tab. A tab that kept an unsaved buffer has its
    /// document already (`hot_exit.rs`); an untitled tab without one comes back empty.
    fn load_tab_document(&mut self, key: &TabKey) {
        match key {
            TabKey::Scratchpad => self.open_scratchpad(),
            TabKey::Untitled(n) => self.push_untitled_document(*n),
            TabKey::File(path) => {
                if self.conv.editor.file_tabs.failed.contains(path) {
                    return;
                }
                if crate::vfs::is_remote(path) {
                    self.conv.editor.remote_io.open(path.clone(), false);
                    return;
                }
                match super::documents::load_document(path) {
                    // Shown by its tab, as it is (a preview stays one).
                    Ok(loaded) => {
                        let index = self.insert_loaded_document(path.clone(), loaded);
                        let editor = &mut self.conv.editor;
                        editor.active = Some(index);
                        editor.hidden_active = None;
                        editor.error = None;
                    }
                    Err(error) => {
                        self.conv.editor.file_tabs.failed.insert(path.clone());
                        self.look_for_file(path);
                        self.conv.editor.error = Some(error);
                    }
                }
            }
            _ => {}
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
