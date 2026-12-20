//! File tabs: open files and the scratchpad as tabs of the worktree's layout, in the same strip
//! as its chats.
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
use super::super::layout::{Command, Confirm, ConfirmItem, DocRef, Layout, Place, TabId, TabKey};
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
            | Self::Terminal(tab, _) => *tab,
        }
    }
}

/// What a file tab of the strip asks for: a click, its ✕, or an item of its menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FileTabAction {
    Show,
    Close,
    /// Save (Save As… for the scratchpad).
    Save,
    Reveal,
    /// Show the file's changes against the index in the tab.
    GitChanges,
    /// Show the unsaved changes against the saved file in the tab.
    CompareWithSaved,
    CloseDiff,
    CopyPath,
}

/// What the strip draws for a file tab, from its document when it is open.
pub(crate) struct FileTabLook {
    pub(crate) dirty: bool,
    /// The file was found gone from disk.
    pub(crate) gone: bool,
    pub(crate) scratchpad: bool,
    /// A New File buffer: it has no file to reveal, copy or compare with.
    pub(crate) untitled: bool,
    /// The document is open: the menu offers its actions.
    pub(crate) open: bool,
    pub(crate) diff: bool,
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

/// Whether a tab of `layout` shows `doc`.
fn layout_shows(layout: &Layout, doc: &DocRef) -> bool {
    layout.groups().into_iter().any(|group| {
        layout.group(group).is_some_and(|g| {
            g.tabs().iter().any(|&tab| {
                layout
                    .tab(tab)
                    .is_some_and(|t| t.key().document().as_ref() == Some(doc))
            })
        })
    })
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
                    TabKey::Terminal => {
                        tabs.push(StripTab::Terminal(tab, terminals));
                        terminals += 1;
                    }
                    _ => {}
                }
            }
        }
        Some(tabs)
    }

    /// Whether the file of a file tab was found gone from disk: its tab is struck through.
    pub(crate) fn file_tab_gone(&self, path: &Path) -> bool {
        self.conv.editor.file_tabs.missing.contains(path)
    }

    /// How the strip draws `tab`, a file, an untitled buffer or the scratchpad.
    pub(crate) fn file_tab_look(&self, tab: &StripTab) -> FileTabLook {
        let key = match tab {
            StripTab::File { path, .. } => TabKey::File(path.clone()),
            StripTab::Untitled(_, n) => TabKey::Untitled(*n),
            _ => TabKey::Scratchpad,
        };
        let document = self.conv.editor.documents.iter().find(|d| shows(&key, d));
        FileTabLook {
            dirty: document.is_some_and(|d| !d.is_scratchpad && d.is_dirty()),
            gone: matches!(tab, StripTab::File { path, .. } if self.file_tab_gone(path)),
            scratchpad: key == TabKey::Scratchpad,
            untitled: matches!(key, TabKey::Untitled(_)),
            open: document.is_some(),
            diff: document.is_some_and(|d| d.diff.is_some()),
            image: document.is_some_and(|d| d.media == Some(super::MediaKind::Image)),
            text: document
                .is_some_and(|d| d.media.is_none() && !d.is_scratchpad && d.untitled.is_none()),
        }
    }

    /// The labels of the file tabs among `tabs` (`None` for chats and terminals): file names,
    /// with as much of their folders as tells two of the same name apart, and what a diff
    /// compares. An untitled buffer is `Untitled-n`.
    pub(crate) fn file_tab_labels(&self, tabs: &[StripTab]) -> Vec<Option<String>> {
        let paths: Vec<&Path> = tabs
            .iter()
            .filter_map(|tab| match tab {
                StripTab::File { path, .. } => Some(path.as_path()),
                StripTab::Scratchpad(_) => Some(Path::new("Scratchpad")),
                StripTab::Chat(_) | StripTab::Untitled(..) | StripTab::Terminal(..) => None,
            })
            .collect();
        let mut names = super::editor_tabs::disambiguated_tab_labels(&paths).into_iter();
        tabs.iter()
            .map(|tab| {
                let StripTab::File { path, .. } = tab else {
                    return match tab {
                        StripTab::Scratchpad(_) => names.next(),
                        StripTab::Untitled(_, n) => Some(untitled_name(*n)),
                        _ => None,
                    };
                };
                let name = names.next()?;
                let diff = self
                    .conv
                    .editor
                    .documents
                    .iter()
                    .find(|d| !d.is_scratchpad && d.path == *path)
                    .and_then(|d| d.diff.as_ref());
                Some(match diff {
                    Some(diff) => format!("{name} ({})", diff.source.tab_label()),
                    None => name,
                })
            })
            .collect()
    }

    /// Carries out what a file tab of the active worktree's strip asked for.
    pub(crate) fn file_tab_action(
        &mut self,
        ctx: &eframe::egui::Context,
        tab: TabId,
        action: FileTabAction,
    ) {
        if action == FileTabAction::Close {
            self.request_close_tab(tab);
            return;
        }
        if action == FileTabAction::CopyPath {
            let path = self.tab_path(tab);
            if let Some(path) = path {
                let root = PathBuf::from(&self.active_workspace().root_path);
                ctx.copy_text(super::editor_tabs::copy_path_label(&root, &path));
            }
            return;
        }
        self.show_tab(tab);
        let Some(index) = self.conv.editor.active else {
            return;
        };
        match action {
            FileTabAction::Save => self.save_editor_file(ctx),
            FileTabAction::Reveal => {
                self.reveal_active_file();
                let path = self.conv.editor.documents[index].path.clone();
                self.conv.explorer.filter.clear();
                self.conv.explorer.filter_open = false;
                self.reveal_editor_file_in_explorer(&path);
            }
            FileTabAction::GitChanges => {
                self.open_document_diff(index, super::DiffSource::WorkTree);
            }
            FileTabAction::CompareWithSaved => {
                self.open_document_diff(index, super::DiffSource::Unsaved);
            }
            FileTabAction::CloseDiff => self.close_document_diff(index),
            FileTabAction::Show | FileTabAction::Close | FileTabAction::CopyPath => {}
        }
    }

    /// The file a file tab of the active worktree shows.
    fn tab_path(&self, tab: TabId) -> Option<PathBuf> {
        let root = self.layout_root(self.conv.active_workspace);
        match self.layouts.store.layout(&root)?.tab(tab)?.key() {
            TabKey::File(path) => Some(path.clone()),
            _ => None,
        }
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

    /// Whether a file, an untitled buffer or the scratchpad is the tab in front.
    fn file_tab_in_front(&self) -> bool {
        self.front_tab().is_some_and(|(_, key)| {
            matches!(
                key,
                TabKey::File(_) | TabKey::Untitled(_) | TabKey::Scratchpad
            )
        })
    }

    /// Whether the centre shows the editor rather than the chat: a file tab is in front, or the
    /// git diff covers the chat.
    pub(crate) fn editor_in_front(&self) -> bool {
        (self.conv.diff_view.open && self.conv.git.diff.is_some())
            || self.conv.editor.active_document().is_some()
            || self.file_tab_in_front()
    }

    /// What the header names while the editor is in front: the file, relative to the worktree.
    pub(crate) fn editor_title(&self) -> String {
        let root = PathBuf::from(&self.active_workspace().root_path);
        let path = match self.conv.editor.active_document() {
            Some(document) if document.is_scratchpad => return "Scratchpad".into(),
            Some(document) => match document.untitled {
                Some(n) => return untitled_name(n),
                None => document.path.clone(),
            },
            None => match self.front_tab() {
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
        let Some((_, TabKey::File(path))) = self.front_tab() else {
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
        editor.active = Some(index);
        editor.hidden_active = None;
        let wi = self.conv.active_workspace;
        if self.layouts.is_loaded(&self.layout_root(wi)) {
            self.apply_layout(
                wi,
                Command::Open {
                    key,
                    place: Place::Active,
                },
            );
        }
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
            StripTab::File { .. } | StripTab::Scratchpad(_) | StripTab::Untitled(..) => {
                self.apply_layout(wi, Command::Focus(tab));
                let editor = &mut self.conv.editor;
                editor.diff_tab_active = false;
                editor.markdown_preview_active = false;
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

    /// The file, untitled and scratchpad tabs of worktree `wi`'s layout, for
    /// [`OxiApp::close_tabs`] to tell which documents a close left without a tab.
    pub(crate) fn document_tab_keys(&self, wi: usize) -> Vec<TabKey> {
        let root = self.layout_root(wi);
        let Some(layout) = self.layouts.store.layout(&root) else {
            return Vec::new();
        };
        let mut keys = Vec::new();
        for group in layout.groups() {
            for &tab in layout.group(group).map_or(&[][..], |g| g.tabs()) {
                if let Some(t) = layout.tab(tab)
                    && matches!(
                        t.key(),
                        TabKey::File(_) | TabKey::Untitled(_) | TabKey::Scratchpad
                    )
                {
                    keys.push(t.key().clone());
                }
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
        if wi != self.conv.active_workspace {
            return;
        }
        let open_now = self.document_tab_keys(wi);
        for key in open_before {
            if !open_now.contains(key) {
                self.forget_closed_document(key);
            }
        }
        let focused = self.conv.editor.file_tabs.window_focused;
        self.follow_file_tabs(focused);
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
        if let Some(tab) = self
            .layouts
            .store
            .layout(&root)
            .and_then(|layout| layout.find(&key))
        {
            self.apply_layout(wi, Command::close(tab));
        }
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
            let Some(layout) = self.layouts.store.layout(root) else {
                return false;
            };
            match key.document() {
                Some(doc) => layout_shows(layout, &doc),
                None => layout.find(key).is_some(),
            }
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

    /// Every frame: brings the shown document in line with the active worktree's tab in front.
    /// A file tab whose document is not open yet loads it. A chat in front hides the editor.
    /// Files of the worktree's tabs are looked for on disk when the window gains focus, and a
    /// file tab's when it comes to the front.
    pub(crate) fn follow_file_tabs(&mut self, window_focused: bool) {
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        if !self.layouts.is_loaded(&root) {
            return;
        }
        let gained_focus = window_focused && !self.conv.editor.file_tabs.window_focused;
        self.conv.editor.file_tabs.window_focused = window_focused;
        let Some((tab, key)) = self.front_tab().map(|(tab, key)| (tab, key.clone())) else {
            self.hide_editor();
            return;
        };
        let front = Some((root, tab));
        let newly_shown = self.conv.editor.file_tabs.front != front;
        self.conv.editor.file_tabs.front = front;
        if gained_focus {
            self.look_for_tab_files();
        } else if newly_shown && let TabKey::File(path) = &key {
            self.look_for_file(path);
        }
        if !matches!(
            key,
            TabKey::File(_) | TabKey::Untitled(_) | TabKey::Scratchpad
        ) {
            self.hide_editor();
            return;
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
            }
            None => {
                editor.active = None;
                self.load_tab_document(&key);
            }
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
    /// after another worktree closed its tab. A restored untitled buffer comes back empty
    /// (its text is not kept across a restart yet).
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
                    Ok(loaded) => self.push_loaded_document(path.clone(), loaded, false),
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
mod tests;
