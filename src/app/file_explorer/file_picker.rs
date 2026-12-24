//! Workspace file discovery, fuzzy ranking, and temporary editor previews. Like Sublime's Goto
//! Anything, `@query` lists the current file's symbols, `:42` goes to a line and `name:42` opens
//! a file at a line; Cmd/Ctrl+Shift+R lists the whole project's symbols. `>query` is the command
//! palette (Cmd/Ctrl+Shift+P): every menu command, run as if its keys were pressed. `#query`
//! switches chat (Cmd/Ctrl+Shift+O), across every workspace, and `%query` project. The palette
//! also opens two sub-pickers: "Switch Provider / Model…" and "Switch Git Branch…". Add to Chat
//! asks here which chat gets its content.

use crate::ui::scrollbar::ScrollAreaExt as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use crate::git::GitOp;
use crate::settings::LlmProviderKind;
use eframe::egui::{self, RichText, ScrollArea, TextEdit};
use walkdir::WalkDir;

use crate::theme::*;

use super::super::OxiApp;
use super::super::add_to_chat::{ChatTarget, Standing};
use super::support::{GitIgnore, fuzzy_match_positions, fuzzy_path_score, should_ignore};

/// Where a picker row leads.
#[derive(Clone, PartialEq)]
enum PickerTarget {
    /// A workspace file, optionally at a 1-based line.
    File { path: PathBuf, line: Option<usize> },
    /// A byte range in a file (a symbol or a line).
    Location { path: PathBuf, range: Range<usize> },
    /// A palette command (index into [`crate::app::commands::palette_commands`]).
    Command(usize),
    /// A chat, by workspace and session index.
    Chat {
        workspace_idx: usize,
        session_idx: usize,
    },
    /// A sidebar project, by workspace index.
    Project(usize),
    /// A palette entry that turns the picker into one of its sub-pickers.
    Submode(PickerSubmode),
    /// A provider in "Switch Provider / Model…".
    Provider(LlmProviderKind),
    /// A provider's model in "Switch Provider / Model…".
    Model {
        provider: LlmProviderKind,
        model: String,
    },
    /// A local branch in "Switch Git Branch…".
    Branch(String),
    /// A chat that can get what Add to Chat adds.
    AddToChat(ChatTarget),
}

/// A sub-picker: a list of its own, whose query has no prefixes. Backspace on an empty query
/// returns to the command palette it was reached from; Escape closes the picker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PickerSubmode {
    #[default]
    None,
    ProviderModel,
    GitBranch,
    /// Not reached from the palette: shows while [`OxiApp::adding_to_chat`] waits for its chat.
    AddToChat,
}

/// Palette rows that open a sub-picker, after the menu commands.
const SUBMODE_COMMANDS: &[(&str, PickerSubmode)] = &[
    ("Switch Provider / Model…", PickerSubmode::ProviderModel),
    ("Switch Git Branch…", PickerSubmode::GitBranch),
];

/// Title of a chat that was never named or written in.
const NEW_CHAT_TITLE: &str = "New chat";

/// Goto Symbol entries of one file: outline symbols with their 1-based line numbers.
pub(crate) type PickerOutline = Vec<(crate::code_nav::Symbol, usize)>;

/// A workspace file with its path relative to the root, as the picker shows and ranks it.
struct PickerFile {
    path: PathBuf,
    display: String,
}

/// The picker's file list and its ranked rows. Walking a large workspace takes seconds on
/// Windows, so the walk runs on a worker and the last list stays usable meanwhile; ranking runs
/// only when the query or the inputs change, not on every frame.
#[derive(Default)]
pub(crate) struct PickerCache {
    root: String,
    files: Arc<Vec<PickerFile>>,
    /// Bumped whenever `files` is replaced, to invalidate `ranked`.
    generation: u64,
    loaded: bool,
    walk: Option<Receiver<Vec<PickerFile>>>,
    ranked: Option<(RankKey, Arc<Vec<PickerEntry>>)>,
    /// The palette sub-picker showing, if any; read it with [`OxiApp::picker_submode`].
    submode: PickerSubmode,
    /// Configured providers, refreshed each frame while the provider sub-picker shows.
    providers: Vec<LlmProviderKind>,
    /// Workspace root and Git snapshot count when the branch sub-picker opened. Branches are
    /// listed only from a snapshot that arrived after that, for that same root: right after a
    /// workspace switch `conv.git` still holds the previous repository's branches.
    branch_root: String,
    branch_epoch: u64,
}

/// Everything the ranked rows depend on.
#[derive(PartialEq)]
struct RankKey {
    query: String,
    project_symbols: bool,
    files_generation: u64,
    /// Identity of the loaded project symbol list (`Arc` address), 0 while loading.
    symbols: usize,
    /// The picker's origin document and its revision, for `@` and `:` queries.
    origin: Option<(PathBuf, u64)>,
}

/// Paths relative to `root` of its non-ignored files, sorted: what Cmd/Ctrl+P lists. A remote
/// server answers `fs.walk` with this.
pub(crate) fn workspace_file_list(root: &Path) -> Vec<String> {
    walk_workspace_files(root)
        .into_iter()
        .map(|file| file.display)
        .collect()
}

/// Every non-ignored file under `root`, sorted by relative path.
fn walk_workspace_files(root: &Path) -> Vec<PickerFile> {
    if crate::vfs::is_remote(root) {
        return crate::vfs::walk_files(root)
            .unwrap_or_default()
            .into_iter()
            .map(|display| PickerFile {
                path: root.join(&display),
                display,
            })
            .collect();
    }
    let ignored = GitIgnore::load(root);
    let mut files: Vec<PickerFile> = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry.path() == root
                || !should_ignore(root, entry.path(), entry.file_type().is_dir(), &ignored)
        })
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            let path = entry.into_path();
            let display = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            PickerFile { path, display }
        })
        .collect();
    files.sort_by_cached_key(|file| file.display.to_ascii_lowercase());
    files
}

#[derive(Default)]
struct PickerEntry {
    primary: String,
    primary_matches: Vec<usize>,
    secondary: String,
    secondary_matches: Vec<usize>,
    /// Right-aligned hint (a command's shortcut).
    trailing: String,
    target: Option<PickerTarget>,
    /// Leading color dot (a chat's project color).
    dot: Option<egui::Color32>,
    /// Small status pill before the trailing hint ("Running", "Current", …).
    badge: Option<(&'static str, egui::Color32)>,
}

/// Rows shown when no query matches, by mode.
const NO_MATCHES: &[&str] = &[
    "No matching files",
    "No matching symbols",
    "No matching commands",
    "No matching chats",
    "No matching projects",
    "No matching providers or models",
    "No matching branches",
];

impl OxiApp {
    /// Open the picker with a mode prefix already typed (`@` symbols, `:` line, `>` commands).
    /// It opens with no project too: only its files and symbols need one.
    pub(crate) fn open_file_picker_with(&mut self, query: &str) {
        self.show_file_picker();
        self.conv.editor.file_picker_query = query.to_owned();
        self.conv.editor.file_picker_caret_to_end = true;
    }

    /// Goto Symbol in Project: the picker lists every function/type in the workspace.
    pub(crate) fn open_project_symbol_picker(&mut self, ctx: &egui::Context) {
        if !self.ensure_files_can_open() {
            return;
        }
        self.show_file_picker();
        self.conv.editor.file_picker_project_symbols = true;
        self.load_project_symbols(ctx);
    }

    /// ⌘P: the picker on the workspace's files, where a file can open.
    pub(crate) fn open_file_picker(&mut self) {
        if self.ensure_files_can_open() {
            self.show_file_picker();
        }
    }

    fn show_file_picker(&mut self) {
        let no_project = self.no_project_open();
        // Show the last list right away and refresh it in the background, so files created
        // since then appear a moment later instead of the picker waiting for a full walk.
        // With no project there is no folder to list: typing over a prefix finds no files.
        let root = if no_project {
            String::new()
        } else {
            self.active_workspace().root_path.clone()
        };
        let cache = &mut self.conv.editor.file_picker_cache;
        if cache.root != root {
            *cache = PickerCache {
                root: root.clone(),
                generation: cache.generation + 1,
                ..Default::default()
            };
        }
        if no_project {
            cache.loaded = true;
        } else if cache.walk.is_none() {
            let (sender, receiver) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("oxi-file-picker".into())
                .spawn(move || {
                    let _ = sender.send(walk_workspace_files(Path::new(&root)));
                });
            if spawned.is_ok() {
                cache.walk = Some(receiver);
            }
        }
        self.show_empty_picker();
    }

    /// Open the picker on the chats Add to Chat can go to (see [`OxiApp::chat_choices`]). If
    /// another picker is open, it closes, and focus goes back to what had it before that one.
    pub(crate) fn open_chat_choice_picker(&mut self) {
        let replaced = self.conv.editor.file_picker_open;
        if replaced {
            self.cancel_file_picker();
        }
        let focus = self.conv.editor.file_picker_return_focus.take();
        self.show_empty_picker();
        self.conv.editor.file_picker_return_focus = focus.filter(|_| replaced);
    }

    /// Open the picker with no query, whatever it listed before.
    fn show_empty_picker(&mut self) {
        self.adding_to_chat = None;
        self.focus_after_press = None;
        self.conv.editor.file_picker_cache.submode = PickerSubmode::None;
        self.conv.editor.file_picker_query.clear();
        self.conv.editor.file_picker_last_query.clear();
        self.conv.editor.file_picker_selected = 0;
        self.conv.editor.file_picker_preview = None;
        self.conv.editor.file_picker_previous_active = self.conv.editor.active;
        self.conv.editor.file_tabs.before_picker = self.front_tab().map(|(tab, _)| tab);
        self.conv.editor.file_picker_preview_created = false;
        self.conv.editor.file_picker_project_symbols = false;
        self.conv.editor.file_picker_previewed = None;
        self.conv.editor.file_picker_origin = self.conv.editor.active_document().map(|document| {
            let caret = super::editor_text::byte_index(
                &document.content,
                self.conv.editor.followed.navigation_cursor_char,
            );
            (document.path.clone(), caret)
        });
        self.conv.editor.file_picker_return_focus = None;
        self.conv.editor.file_picker_caret_to_end = true;
        self.conv.editor.file_picker_open = true;
    }

    fn preview_file_picker_path(&mut self, path: &Path) {
        self.conv.editor.git_full_highlight_path = None;
        if self
            .conv
            .editor
            .file_picker_preview
            .as_deref()
            .is_some_and(|preview| preview == path)
        {
            return;
        }

        if self.conv.editor.file_picker_preview_created
            && let Some(preview) = self.conv.editor.file_picker_preview.as_ref()
            && let Some(index) = self
                .conv
                .editor
                .documents
                .iter()
                .position(|document| &document.path == preview)
        {
            self.drop_document(index);
        }

        let safe_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if crate::vfs::is_remote(path)
            && !self
                .conv
                .editor
                .documents
                .iter()
                .any(|document| document.path == safe_path)
        {
            // Reading it takes a round trip to the host per highlighted row; it opens on Enter.
            self.conv.editor.file_picker_preview = None;
            self.conv.editor.file_picker_preview_created = false;
            return;
        }
        let was_open = self
            .conv
            .editor
            .documents
            .iter()
            .any(|document| document.path == safe_path);
        self.conv.editor.file_picker_preview = None;
        self.conv.editor.file_picker_preview_created = false;
        self.open_editor_file_impl(path.to_path_buf(), false);
        if self
            .conv
            .editor
            .active_document()
            .is_some_and(|document| document.path == safe_path)
        {
            self.conv.editor.file_picker_preview = Some(safe_path);
            self.conv.editor.file_picker_preview_created = !was_open;
        }
    }

    fn clear_file_picker_preview(&mut self) {
        if self.conv.editor.file_picker_preview_created
            && let Some(preview) = self.conv.editor.file_picker_preview.as_ref()
            && let Some(index) = self
                .conv
                .editor
                .documents
                .iter()
                .position(|document| &document.path == preview)
        {
            self.drop_document(index);
        }
        self.conv.editor.active = self
            .conv
            .editor
            .file_picker_previous_active
            .filter(|&index| index < self.conv.editor.documents.len());
        self.conv.editor.file_picker_preview = None;
        self.conv.editor.file_picker_preview_created = false;
        // The tab that was in front comes back with it.
        if let Some(tab) = self.conv.editor.file_tabs.before_picker
            && self.front_tab().is_some_and(|(front, _)| front != tab)
        {
            let wi = self.conv.active_workspace;
            self.apply_layout(wi, super::super::layout::Command::Focus(tab));
        }
    }

    pub(crate) fn cancel_file_picker(&mut self) {
        self.clear_file_picker_preview();
        // A symbol/line preview moved the caret: put it back where it was, like Sublime.
        if self.conv.editor.file_picker_previewed.take().is_some()
            && let Some((path, caret)) = self.conv.editor.file_picker_origin.take()
        {
            self.conv.editor.navigation_target = Some((path, caret..caret));
        }
        self.conv.editor.file_picker_open = false;
        self.adding_to_chat = None;
    }

    /// Escape or a click outside: close the picker with nothing chosen.
    pub(crate) fn dismiss_file_picker(&mut self, ctx: &egui::Context) {
        if self.adding_to_chat.is_some() {
            self.finish_adding_to_chat(ctx, None);
        } else {
            self.cancel_file_picker();
        }
    }

    /// The sub-picker showing.
    fn picker_submode(&self) -> PickerSubmode {
        if self.adding_to_chat.is_some() {
            PickerSubmode::AddToChat
        } else {
            self.conv.editor.file_picker_cache.submode
        }
    }

    /// The Goto Symbol outline of `path` (an open document), with 1-based line numbers.
    fn picker_outline(&mut self, path: &Path) -> Arc<PickerOutline> {
        let Some(document) = self
            .conv
            .editor
            .documents
            .iter()
            .find(|document| document.path == path)
        else {
            return Arc::default();
        };
        if let Some((cached_path, revision, outline)) = &self.conv.editor.file_picker_outline
            && cached_path == path
            && *revision == document.content_revision
        {
            return Arc::clone(outline);
        }
        let language = crate::code_nav::language_for_path(path).unwrap_or_default();
        let mut line = 1;
        let mut counted = 0;
        let outline: Vec<_> = crate::code_nav::file_symbols(language, &document.content)
            .into_iter()
            .filter(|symbol| symbol.kind.is_outline())
            .map(|symbol| {
                let start = symbol.name_range.start;
                line += memchr::memchr_iter(b'\n', &document.content.as_bytes()[counted..start])
                    .count();
                counted = start;
                (symbol, line)
            })
            .collect();
        let outline = Arc::new(outline);
        self.conv.editor.file_picker_outline = Some((
            path.to_path_buf(),
            document.content_revision,
            Arc::clone(&outline),
        ));
        outline
    }

    /// Adopt a finished workspace walk. Returns whether one is still running.
    fn poll_file_picker_walk(&mut self) -> bool {
        let cache = &mut self.conv.editor.file_picker_cache;
        let Some(walk) = &cache.walk else {
            return false;
        };
        match walk.try_recv() {
            Ok(files) => {
                cache.files = Arc::new(files);
                cache.generation += 1;
                cache.loaded = true;
                cache.walk = None;
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                cache.loaded = true;
                cache.walk = None;
                false
            }
        }
    }

    /// Ensure the active workspace's file list is populated (starting a background walk once if
    /// needed) and return `(relative_paths, still_loading)` for the composer's `@` mention menu.
    pub(crate) fn workspace_files_for_mentions(
        &mut self,
        ctx: &egui::Context,
    ) -> (Vec<String>, bool) {
        let root = self.active_workspace().root_path.clone();
        let cache = &mut self.conv.editor.file_picker_cache;
        if cache.root != root {
            *cache = PickerCache {
                root: root.clone(),
                generation: cache.generation + 1,
                ..Default::default()
            };
        }
        if !cache.loaded && cache.walk.is_none() {
            let (sender, receiver) = std::sync::mpsc::channel();
            let repaint_ctx = ctx.clone();
            let walk_root = root.clone();
            let spawned = std::thread::Builder::new()
                .name("oxi-mention-walk".into())
                .spawn(move || {
                    let _ = sender.send(walk_workspace_files(Path::new(&walk_root)));
                    repaint_ctx.request_repaint();
                });
            if spawned.is_ok() {
                cache.walk = Some(receiver);
            }
        }
        let loading = self.poll_file_picker_walk();
        if loading {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
        let files = self
            .conv
            .editor
            .file_picker_cache
            .files
            .iter()
            .map(|f| f.display.clone())
            .collect();
        (files, loading)
    }

    /// Rows for the current query, best first; reused until the query or its inputs change.
    fn cached_picker_entries(&mut self, root: &Path, query: &str) -> Arc<Vec<PickerEntry>> {
        // A few dozen commands, ordered by recent use, or the chats: cheap, and not worth a
        // cache key (chat titles and recency change under it).
        if self.picker_submode() != PickerSubmode::None
            || query.starts_with('>')
            || query.starts_with('#')
            || query.starts_with('%')
        {
            return Arc::new(self.picker_entries(root, query));
        }
        let origin = self
            .conv
            .editor
            .file_picker_origin
            .as_ref()
            .and_then(|(path, _)| {
                self.conv
                    .editor
                    .documents
                    .iter()
                    .find(|document| &document.path == path)
                    .map(|document| (path.clone(), document.content_revision))
            });
        let key = RankKey {
            query: query.to_owned(),
            project_symbols: self.conv.editor.file_picker_project_symbols,
            files_generation: self.conv.editor.file_picker_cache.generation,
            symbols: self
                .conv
                .editor
                .code_nav
                .project_symbols
                .as_ref()
                .map_or(0, |symbols| Arc::as_ptr(symbols) as usize),
            origin,
        };
        if let Some((cached, entries)) = &self.conv.editor.file_picker_cache.ranked
            && *cached == key
        {
            return Arc::clone(entries);
        }
        let entries = Arc::new(self.picker_entries(root, query));
        self.conv.editor.file_picker_cache.ranked = Some((key, Arc::clone(&entries)));
        entries
    }

    /// Rows for the current query, best first.
    fn picker_entries(&mut self, root: &Path, query: &str) -> Vec<PickerEntry> {
        let relative = |path: &Path| {
            path.strip_prefix(root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/")
        };
        match self.picker_submode() {
            PickerSubmode::ProviderModel => return self.provider_model_entries(query.trim()),
            PickerSubmode::GitBranch => return self.branch_entries(query.trim()),
            PickerSubmode::AddToChat => return self.chat_choice_entries(query.trim()),
            PickerSubmode::None => {}
        }
        if let Some(command_query) = query.strip_prefix('>') {
            return self.palette_entries(command_query.trim_start());
        }
        if let Some(chat_query) = query.strip_prefix('#') {
            return self.chat_entries(chat_query.trim_start());
        }
        if let Some(project_query) = query.strip_prefix('%') {
            return self.project_entries(project_query.trim_start());
        }
        if self.conv.editor.file_picker_project_symbols {
            let Some(symbols) = self.conv.editor.code_nav.project_symbols.clone() else {
                return vec![PickerEntry {
                    primary: "Indexing workspace symbols…".into(),
                    primary_matches: Vec::new(),
                    secondary: String::new(),
                    secondary_matches: Vec::new(),
                    trailing: String::new(),
                    dot: None,
                    badge: None,
                    target: None,
                }];
            };
            let mut ranked: Vec<_> = symbols
                .iter()
                .filter_map(|item| {
                    fuzzy_path_score(&item.symbol.name, query).map(|score| (score, item))
                })
                .collect();
            ranked.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| a.1.symbol.name.cmp(&b.1.symbol.name))
            });
            return ranked
                .into_iter()
                .take(100)
                .map(|(_, item)| PickerEntry {
                    primary: item.symbol.name.clone(),
                    primary_matches: fuzzy_match_positions(&item.symbol.name, query),
                    secondary: format!("{}   {}", item.symbol.kind.label(), relative(&item.path)),
                    secondary_matches: Vec::new(),
                    trailing: String::new(),
                    dot: None,
                    badge: None,
                    target: Some(PickerTarget::Location {
                        path: item.path.clone(),
                        range: item.symbol.name_range.clone(),
                    }),
                })
                .collect();
        }

        let origin = self
            .conv
            .editor
            .file_picker_origin
            .as_ref()
            .map(|(path, _)| path.clone());
        if let Some(symbol_query) = query.strip_prefix('@') {
            let Some(path) = origin else {
                return Vec::new();
            };
            let outline = self.picker_outline(&path);
            let mut ranked: Vec<_> = outline
                .iter()
                .enumerate()
                .filter_map(|(order, (symbol, line))| {
                    let score = if symbol_query.is_empty() {
                        // No query: file order, like Sublime's outline.
                        -(order as i64)
                    } else {
                        fuzzy_path_score(&symbol.name, symbol_query)?
                    };
                    Some((score, symbol, *line))
                })
                .collect();
            ranked.sort_by_key(|entry| std::cmp::Reverse(entry.0));
            return ranked
                .into_iter()
                .map(|(_, symbol, line)| PickerEntry {
                    primary: symbol.name.clone(),
                    primary_matches: fuzzy_match_positions(&symbol.name, symbol_query),
                    secondary: format!("{}   line {line}", symbol.kind.label()),
                    secondary_matches: Vec::new(),
                    trailing: String::new(),
                    dot: None,
                    badge: None,
                    target: Some(PickerTarget::Location {
                        path: path.clone(),
                        range: symbol.name_range.clone(),
                    }),
                })
                .collect();
        }
        if let Some(line_query) = query.strip_prefix(':') {
            let Some(path) = origin else {
                return Vec::new();
            };
            let Some(document) = self
                .conv
                .editor
                .documents
                .iter()
                .find(|document| document.path == path)
            else {
                return Vec::new();
            };
            let lines = memchr::memchr_iter(b'\n', document.content.as_bytes()).count() + 1;
            let target = line_query
                .trim()
                .parse::<usize>()
                .ok()
                .map(|line| line.clamp(1, lines))
                .map(|line| (line, line_start(&document.content, line)));
            return vec![PickerEntry {
                primary: target.map_or_else(
                    || "Type a line number".to_owned(),
                    |(line, _)| format!("Go to line {line}"),
                ),
                primary_matches: Vec::new(),
                secondary: format!("of {lines}"),
                secondary_matches: Vec::new(),
                trailing: String::new(),
                dot: None,
                badge: None,
                target: target.map(|(_, start)| PickerTarget::Location {
                    path,
                    range: start..start,
                }),
            }];
        }

        // `name:42` opens a file at a line.
        let (file_query, line) = match query.rsplit_once(':') {
            Some((name, line)) if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) => {
                (name, line.parse::<usize>().ok())
            }
            Some((name, "")) => (name, None),
            _ => (query, None),
        };
        let cache = &self.conv.editor.file_picker_cache;
        if !cache.loaded && cache.files.is_empty() {
            return vec![PickerEntry {
                primary: "Indexing workspace files…".into(),
                primary_matches: Vec::new(),
                secondary: String::new(),
                secondary_matches: Vec::new(),
                trailing: String::new(),
                dot: None,
                badge: None,
                target: None,
            }];
        }
        let files = Arc::clone(&cache.files);
        let mut ranked = files
            .iter()
            .filter_map(|file| {
                fuzzy_path_score(&file.display, file_query)
                    .map(|score| (score, file.display.as_str(), &file.path))
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        ranked
            .into_iter()
            .take(100)
            .map(|(_, display, path)| {
                let matched = fuzzy_match_positions(display, file_query);
                let name_start = display.rfind('/').map_or(0, |i| i + 1);
                PickerEntry {
                    primary: display[name_start..].to_owned(),
                    primary_matches: matched
                        .iter()
                        .filter(|at| **at >= name_start)
                        .map(|at| at - name_start)
                        .collect(),
                    secondary: display[..name_start.saturating_sub(1)].to_owned(),
                    secondary_matches: matched
                        .into_iter()
                        .filter(|at| *at + 1 < name_start)
                        .collect(),
                    trailing: String::new(),
                    dot: None,
                    badge: None,
                    target: Some(PickerTarget::File {
                        path: path.clone(),
                        line,
                    }),
                }
            })
            .collect()
    }

    /// Palette rows for `query`: every command that applies here, best match first. With no
    /// query, recently run commands come first, then menu order.
    fn palette_entries(&self, query: &str) -> Vec<PickerEntry> {
        use crate::app::commands::{Scope, palette_commands, shortcut_label};
        let editing = self.conv.editor.file_picker_origin.is_some();
        let recent = &self.conv.editor.palette_recent;
        let recency = |index: usize| {
            recent
                .iter()
                .position(|&recent| recent == index)
                .map_or(i64::MIN, |rank| -(rank as i64))
        };
        let mut ranked: Vec<_> = palette_commands()
            .iter()
            .enumerate()
            .filter(|(_, (_, command))| editing || command.scope != Scope::Editor)
            .filter(|(_, (_, command))| self.offers(command.action))
            .filter_map(|(index, (title, command))| {
                let title = self.current_title(title, command);
                let score = if query.is_empty() {
                    0
                } else {
                    fuzzy_path_score(&title, query)?
                };
                Some((score, recency(index), index, title, command))
            })
            .collect();
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        // The sub-pickers rank with the menu commands by match; with no query they come first,
        // where they are easy to find.
        let submodes: Vec<_> = SUBMODE_COMMANDS
            .iter()
            .filter_map(|&(title, submode)| {
                let score = if query.is_empty() {
                    i64::MAX
                } else {
                    fuzzy_path_score(title, query)?
                };
                Some((
                    score,
                    PickerEntry {
                        primary: title.to_owned(),
                        primary_matches: fuzzy_match_positions(title, query),
                        target: Some(PickerTarget::Submode(submode)),
                        ..Default::default()
                    },
                ))
            })
            .collect();
        let mut entries: Vec<(i64, PickerEntry)> = ranked
            .into_iter()
            .map(|(score, _, index, title, command)| {
                (
                    score,
                    PickerEntry {
                        primary_matches: fuzzy_match_positions(&title, query),
                        primary: title.into_owned(),
                        secondary: String::new(),
                        secondary_matches: Vec::new(),
                        trailing: command
                            .shortcut
                            .map(|(modifiers, key)| shortcut_label(modifiers, key))
                            .unwrap_or_default(),
                        dot: None,
                        badge: None,
                        target: Some(PickerTarget::Command(index)),
                    },
                )
            })
            .collect();
        for (score, entry) in submodes {
            // Stable: after commands with the same score, before lower ones.
            let at = entries.partition_point(|(other, _)| *other >= score);
            entries.insert(at, (score, entry));
        }
        entries.into_iter().map(|(_, entry)| entry).collect()
    }

    /// Every chat, most recent first; with an empty query the current chat is left out, so
    /// Enter goes back to the previous one. Orchestrator workers' chats (listed above their
    /// lead's composer) and never-used "New chat" stand-ins are left out, like in the sidebar.
    /// The query matches the chat title or its project's name.
    fn chat_entries(&self, query: &str) -> Vec<PickerEntry> {
        let active = (
            self.conv.active_workspace,
            self.conv.workspaces[self.conv.active_workspace].active,
        );
        let projects: Vec<String> = (0..self.conv.workspaces.len())
            .map(|wi| self.sidebar_project_label(self.sidebar_top_project(wi)))
            .collect();
        let mut keys = Vec::new();
        let mut candidates = Vec::new();
        for (wi, workspace) in self.conv.workspaces.iter().enumerate() {
            for (si, session) in workspace.sessions.iter().enumerate() {
                // Archived chats are in History, not here.
                if session
                    .session_file
                    .as_ref()
                    .is_some_and(|file| workspace.archived.contains(file))
                {
                    continue;
                }
                keys.push((wi, si));
                candidates.push(ChatCandidate {
                    title: &session.title,
                    project: &projects[wi],
                    modified: session.modified,
                    active: (wi, si) == active,
                    hidden: self.hidden_worker_chat(session.session_file.as_deref()),
                    empty: is_unused_new_chat(session),
                });
            }
        }
        rank_chats(&candidates, query)
            .into_iter()
            .take(100)
            .map(|ranked| {
                let (wi, si) = keys[ranked.index];
                let workspace = &self.conv.workspaces[wi];
                let session = &workspace.sessions[si];
                let project = &projects[wi];
                let mut secondary = project.clone();
                if let Some(info) = &workspace.worktree {
                    secondary.push_str(" · ");
                    secondary.push_str(&info.branch);
                }
                let run = self.run_state(self.session_key(wi, si));
                let badge = if run.is_some_and(|run| run.pending_approval.is_some()) {
                    Some(("Approval", c_warning_fg()))
                } else if run.is_some_and(|run| run.waiting_response)
                    || self.session_row_is_running(wi, si)
                {
                    Some(("Running", c_accent()))
                } else if self.chat_unseen(wi, si) {
                    Some(("Done", c_success()))
                } else {
                    None
                };
                PickerEntry {
                    primary: session.title.clone(),
                    primary_matches: if ranked.title_matched {
                        fuzzy_match_positions(&session.title, query)
                    } else {
                        Vec::new()
                    },
                    secondary_matches: if ranked.title_matched {
                        Vec::new()
                    } else {
                        fuzzy_match_positions(project, query)
                    },
                    secondary,
                    trailing: format_relative_time(session.modified),
                    target: Some(PickerTarget::Chat {
                        workspace_idx: wi,
                        session_idx: si,
                    }),
                    dot: Some(self.sidebar_project_color(self.sidebar_top_project(wi))),
                    badge,
                }
            })
            .collect()
    }

    /// The chats Add to Chat can go to, the current and the archived ones marked.
    fn chat_choice_entries(&self, query: &str) -> Vec<PickerEntry> {
        self.chat_choices(query)
            .into_iter()
            .map(|choice| PickerEntry {
                primary: choice.title.clone(),
                primary_matches: fuzzy_match_positions(&choice.title, query),
                trailing: choice
                    .modified
                    .map(format_relative_time)
                    .unwrap_or_default(),
                target: Some(PickerTarget::AddToChat(choice.target.clone())),
                badge: match choice.standing {
                    Standing::Current => Some(("Current", c_accent())),
                    Standing::Archived => Some(("Archived", c_text_muted())),
                    Standing::New | Standing::Open => None,
                },
                ..Default::default()
            })
            .collect()
    }

    /// "Switch Provider / Model…": each configured provider (in Settings' group order, the
    /// open one first) followed by its models. ACP agents and the Router/Orchestrator pick
    /// their models in the composer, so they list as providers only.
    fn provider_model_entries(&self, query: &str) -> Vec<PickerEntry> {
        let active = self.conv.settings.active_provider;
        let active_model = self.conv.settings.active_config().model_id.clone();
        let configured = &self.conv.editor.file_picker_cache.providers;
        let mut rows: Vec<(i64, (bool, usize), PickerEntry)> = Vec::new();
        let mut order = 0usize;
        for (group, kinds) in super::super::settings_ui::PROVIDER_GROUPS {
            for &kind in kinds.iter() {
                if !configured.contains(&kind) {
                    continue;
                }
                let label = crate::app::composer::composer_provider_label(kind);
                let is_active = kind == active;
                let rank = (!is_active, order);
                order += 1;
                let fetch = self.conv.fetched_models.get(&kind);
                let loading = fetch.is_some_and(|f| f.loading);
                if let Some(score) = provider_row_score(label, group, query) {
                    rows.push((
                        score,
                        rank,
                        PickerEntry {
                            primary: label.to_owned(),
                            primary_matches: fuzzy_match_positions(label, query),
                            secondary: if loading {
                                format!("{group} · loading models…")
                            } else {
                                (*group).to_owned()
                            },
                            target: Some(PickerTarget::Provider(kind)),
                            badge: is_active.then_some(("Current", c_accent())),
                            ..Default::default()
                        },
                    ));
                }
                let current = self.conv.settings.provider(kind).model_id.clone();
                let models: Vec<String> = match kind {
                    _ if kind.is_pseudo() || kind.is_acp() => Vec::new(),
                    LlmProviderKind::LocalHf => self
                        .conv
                        .local_models
                        .downloaded
                        .iter()
                        .map(|m| m.id.clone())
                        .collect(),
                    LlmProviderKind::RemoteHf => self
                        .conv
                        .local_models
                        .remote_downloaded
                        .iter()
                        .map(|m| m.id.clone())
                        .collect(),
                    _ => fetch.map(|f| f.models.clone()).unwrap_or_default(),
                };
                let with_current = !kind.is_pseudo() && !kind.is_acp();
                for model in merge_current_model(models, with_current.then_some(&current)) {
                    let Some(score) = model_row_score(label, &model, query) else {
                        continue;
                    };
                    let is_current = is_active && model == active_model;
                    rows.push((
                        score,
                        rank,
                        PickerEntry {
                            primary_matches: fuzzy_match_positions(&model, query),
                            primary: model.clone(),
                            secondary: label.to_owned(),
                            target: Some(PickerTarget::Model {
                                provider: kind,
                                model,
                            }),
                            badge: is_current.then_some(("Current", c_accent())),
                            ..Default::default()
                        },
                    ));
                }
            }
        }
        if query.is_empty() {
            // Group order, the open provider first; each provider's own rows keep their order.
            rows.sort_by_key(|row| row.1);
        } else {
            rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        let mut entries: Vec<PickerEntry> = rows
            .into_iter()
            .take(200)
            .map(|(_, _, entry)| entry)
            .collect();
        if configured.is_empty() && query.is_empty() {
            entries.push(PickerEntry {
                primary: "No providers configured yet".into(),
                secondary: "Settings → Providers".into(),
                ..Default::default()
            });
        }
        entries
    }

    /// "Switch Git Branch…": the open workspace's local branches, the checked-out one first.
    fn branch_entries(&self, query: &str) -> Vec<PickerEntry> {
        let git = &self.conv.git;
        if !self.no_project_open() && !self.branch_list_current() {
            return vec![PickerEntry {
                primary: "Loading branches…".into(),
                ..Default::default()
            }];
        }
        if git.branches.is_empty() {
            let note = if git.busy {
                "Loading branches…"
            } else if git.repo {
                "No branches found"
            } else {
                "Not a git repository (or branches still loading)"
            };
            return vec![PickerEntry {
                primary: note.into(),
                ..Default::default()
            }];
        }
        rank_branches(&git.branches, &git.branch, query)
            .into_iter()
            .map(|branch| {
                let current = branch == git.branch;
                PickerEntry {
                    primary_matches: fuzzy_match_positions(branch, query),
                    primary: branch.to_owned(),
                    target: Some(PickerTarget::Branch(branch.to_owned())),
                    badge: current.then_some(("Current", c_accent())),
                    ..Default::default()
                }
            })
            .collect()
    }

    /// Whether `conv.git` holds the branches of the workspace the branch sub-picker opened in:
    /// still that workspace, no Git operation running, and a snapshot finished since it opened.
    fn branch_list_current(&self) -> bool {
        let cache = &self.conv.editor.file_picker_cache;
        cache.submode == PickerSubmode::GitBranch
            && cache.branch_root == self.active_workspace().root_path
            && self.conv.git_ui.epoch > cache.branch_epoch
            && !self.conv.git.busy
    }

    /// Turn the picker into `submode`, with an empty query, and start loading what it lists.
    fn enter_picker_submode(&mut self, ctx: &egui::Context, submode: PickerSubmode) {
        self.clear_file_picker_preview();
        self.conv.editor.file_picker_cache.submode = submode;
        self.conv.editor.file_picker_query.clear();
        self.conv.editor.file_picker_selected = 0;
        self.conv.editor.file_picker_caret_to_end = true;
        match submode {
            PickerSubmode::ProviderModel => {
                let kind = self.conv.settings.active_provider;
                if matches!(kind, LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf) {
                    self.refresh_local_hf_model_choices();
                } else if !kind.is_pseudo()
                    && !kind.is_acp()
                    && !self.conv.fetched_models.contains_key(&kind)
                {
                    self.spawn_model_fetch(ctx, kind);
                }
            }
            PickerSubmode::GitBranch => {
                let root = self.active_workspace().root_path.clone();
                let cache = &mut self.conv.editor.file_picker_cache;
                cache.branch_root = root;
                cache.branch_epoch = self.conv.git_ui.epoch;
                // Same worker the git panel uses; it answers with the branch list.
                self.start_git_worker();
                self.request(GitOp::Refresh);
            }
            PickerSubmode::AddToChat | PickerSubmode::None => {}
        }
    }

    /// Back from a sub-picker to the command palette.
    fn leave_picker_submode(&mut self) {
        self.conv.editor.file_picker_cache.submode = PickerSubmode::None;
        self.conv.editor.file_picker_query = ">".to_owned();
        self.conv.editor.file_picker_selected = 0;
        self.conv.editor.file_picker_caret_to_end = true;
    }

    /// Close the picker after a sub-picker choice and hand focus back to what had it.
    fn close_picker_for_choice(&mut self, ctx: &egui::Context) {
        self.cancel_file_picker();
        self.conv.editor.file_picker_cache.submode = PickerSubmode::None;
        if let Some(Some(id)) = self.conv.editor.file_picker_return_focus.take() {
            ctx.memory_mut(|memory| memory.request_focus(id));
        }
    }

    /// Switch the open chat to `kind`, exactly like the composer's provider selector.
    fn picker_switch_provider(&mut self, ctx: &egui::Context, kind: LlmProviderKind) {
        if kind == self.conv.settings.active_provider {
            return;
        }
        self.set_active_session_provider(kind);
        self.save_settings_quietly();
        if matches!(kind, LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf) {
            self.refresh_local_hf_model_choices();
        } else if !kind.is_pseudo() {
            self.spawn_model_fetch(ctx, kind);
        }
    }

    /// Switch the open chat to `model` of `provider`, like the composer's model selector
    /// (a local/remote HF model is started rather than just selected).
    fn picker_switch_model(
        &mut self,
        ctx: &egui::Context,
        provider: LlmProviderKind,
        model: String,
    ) {
        self.picker_switch_provider(ctx, provider);
        if self.conv.settings.active_provider != provider
            || self.conv.settings.active_config().model_id == model
        {
            return;
        }
        if matches!(
            provider,
            LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf
        ) {
            self.start_selected_local_hf_model(ctx, &model);
        } else {
            self.set_active_session_model(model);
            self.save_settings_quietly();
        }
    }

    /// Projects in sidebar order (pinned first), each with its Ctrl+N shortcut; with an empty
    /// query the open project is left out, so Enter goes to the next one.
    fn project_entries(&self, query: &str) -> Vec<PickerEntry> {
        use crate::app::commands::shortcut_label;
        let active = self.sidebar_top_project(self.conv.active_workspace);
        let mut ranked: Vec<_> = self
            .sidebar_projects()
            .into_iter()
            .enumerate()
            .filter(|&(_, wi)| !query.is_empty() || wi != active)
            .filter_map(|(slot, wi)| {
                let label = self.sidebar_project_label(wi);
                let score = if query.is_empty() {
                    0
                } else {
                    fuzzy_path_score(&label, query)?
                };
                Some((score, slot, wi, label))
            })
            .collect();
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        ranked
            .into_iter()
            .map(|(_, slot, wi, label)| PickerEntry {
                primary_matches: fuzzy_match_positions(&label, query),
                primary: label,
                secondary: self.conv.workspaces[wi].root_path.clone(),
                secondary_matches: Vec::new(),
                trailing: super::editor_tabs::DIGIT_KEYS
                    .get(slot)
                    .map(|&key| shortcut_label(egui::Modifiers::CTRL, key))
                    .unwrap_or_default(),
                dot: None,
                badge: None,
                target: Some(PickerTarget::Project(wi)),
            })
            .collect()
    }

    /// Close the palette and run command `index` as if its keys were pressed where the user
    /// was: focus goes back to what had it before the palette, or to the editor for an editor
    /// command.
    fn run_palette_command(&mut self, ctx: &egui::Context, index: usize) {
        use crate::app::commands::{Scope, palette_commands};
        let Some((_, command)) = palette_commands().get(index) else {
            return;
        };
        self.cancel_file_picker();
        self.conv
            .editor
            .palette_recent
            .retain(|&recent| recent != index);
        self.conv.editor.palette_recent.insert(0, index);
        self.conv.editor.palette_recent.truncate(8);
        let focus = self.conv.editor.file_picker_return_focus.take().flatten();
        let editor = command.scope == Scope::Editor;
        if editor {
            self.conv.editor.focus_editor_next_frame = true;
        } else if let Some(id) = focus {
            ctx.memory_mut(|memory| memory.request_focus(id));
        }
        self.queue_action(command.action, editor || focus.is_some());
    }

    /// Show `target` in the editor behind the picker. Files open as a temporary preview tab;
    /// locations select their range, only when it changed so the view is not re-scrolled
    /// every frame.
    fn preview_picker_target(&mut self, target: &PickerTarget) {
        let (path, range) = match target {
            PickerTarget::Command(_)
            | PickerTarget::Chat { .. }
            | PickerTarget::Project(_)
            | PickerTarget::Submode(_)
            | PickerTarget::Provider(_)
            | PickerTarget::Model { .. }
            | PickerTarget::Branch(_)
            | PickerTarget::AddToChat(_) => {
                if self.conv.editor.file_picker_preview.is_some() {
                    self.clear_file_picker_preview();
                }
                return;
            }
            PickerTarget::File { path, line } => {
                self.preview_file_picker_path(path);
                let Some(line) = line else {
                    return;
                };
                let Some(document) = self.conv.editor.active_document() else {
                    return;
                };
                let start = line_start(&document.content, *line);
                (document.path.clone(), start..start)
            }
            PickerTarget::Location { path, range } => {
                let origin = self
                    .conv
                    .editor
                    .file_picker_origin
                    .as_ref()
                    .is_some_and(|(origin, _)| origin == path);
                if origin {
                    // Symbols/lines of the file the picker was opened from: drop any file
                    // preview so that file is the one shown.
                    if self.conv.editor.file_picker_preview.is_some() {
                        self.clear_file_picker_preview();
                    }
                } else {
                    self.preview_file_picker_path(path);
                }
                (path.clone(), range.clone())
            }
        };
        let location = (path, range);
        if self.conv.editor.file_picker_previewed.as_ref() != Some(&location) {
            self.conv.editor.navigation_target = Some(location.clone());
            self.conv.editor.file_picker_previewed = Some(location);
        }
    }

    /// Enter/click: keep the previewed file as a real tab and jump there.
    fn accept_picker_target(&mut self, ctx: &egui::Context, target: PickerTarget) {
        if let PickerTarget::Command(index) = target {
            self.run_palette_command(ctx, index);
            return;
        }
        if let PickerTarget::Chat {
            workspace_idx,
            session_idx,
        } = target
        {
            self.cancel_file_picker();
            self.conv.editor.file_picker_return_focus = None;
            self.select_session_in_workspace(workspace_idx, session_idx);
            self.reveal_chat_view();
            self.focus_active_view_next_frame();
            return;
        }
        if let PickerTarget::Project(wi) = target {
            self.cancel_file_picker();
            self.conv.editor.file_picker_return_focus = None;
            self.switch_to_project(wi);
            return;
        }
        match target {
            PickerTarget::Submode(submode) => {
                self.enter_picker_submode(ctx, submode);
                return;
            }
            PickerTarget::Provider(kind) => {
                self.close_picker_for_choice(ctx);
                self.picker_switch_provider(ctx, kind);
                return;
            }
            PickerTarget::Model { provider, model } => {
                self.close_picker_for_choice(ctx);
                self.picker_switch_model(ctx, provider, model);
                return;
            }
            PickerTarget::Branch(branch) => {
                // The row may come from a list drawn before a workspace switch or a refresh
                // that dropped the branch: check it still belongs to this repository.
                if !self.branch_list_current() || !self.conv.git.branches.contains(&branch) {
                    crate::ui::chrome::show_toast(
                        ctx,
                        format!("Branch list changed; {branch} not checked out"),
                    );
                    return;
                }
                self.close_picker_for_choice(ctx);
                if branch != self.conv.git.branch {
                    crate::ui::chrome::show_toast(ctx, format!("Checking out {branch}…"));
                    self.request(GitOp::Checkout(branch));
                }
                return;
            }
            PickerTarget::AddToChat(target) => {
                self.finish_adding_to_chat(ctx, Some(target));
                return;
            }
            _ => {}
        }
        let origin = self.conv.editor.file_picker_origin.take();
        self.conv.editor.file_picker_previewed = None;
        self.preview_picker_target(&target);
        let path = match &target {
            PickerTarget::File { path, .. } | PickerTarget::Location { path, .. } => path.clone(),
            _ => return,
        };
        if let Some((target_path, range)) = self.conv.editor.file_picker_previewed.take() {
            self.conv.editor.navigation_target = Some((target_path, range));
            // A symbol or line jump is a navigation: Cmd+Ctrl+- style back history returns here.
            if let Some((origin_path, caret)) = origin {
                self.conv
                    .editor
                    .navigation_back
                    .push((origin_path, caret..caret));
                self.conv.editor.navigation_forward.clear();
            }
        }
        self.conv.editor.file_picker_preview = None;
        self.conv.editor.file_picker_preview_created = false;
        self.conv.editor.file_picker_open = false;
        if matches!(target, PickerTarget::File { .. }) {
            self.reveal_editor_file_in_explorer(&path);
        }
        self.conv.editor.focus_editor_next_frame = true;
    }

    pub(crate) fn render_file_picker(&mut self, ctx: &egui::Context) {
        if !self.conv.editor.file_picker_open {
            self.follow_press_that_closed_picker(ctx);
            return;
        }
        self.poll_code_navigation();
        if self.poll_file_picker_walk() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        let root = PathBuf::from(&self.active_workspace().root_path);
        let submode = self.picker_submode();
        // Backspace on an empty sub-picker query goes back to the command palette.
        if !matches!(submode, PickerSubmode::None | PickerSubmode::AddToChat)
            && self.conv.editor.file_picker_query.is_empty()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace))
        {
            self.leave_picker_submode();
        }
        let submode = self.picker_submode();
        match submode {
            PickerSubmode::ProviderModel => {
                let configured = self.cached_configured_providers(ctx);
                self.conv.editor.file_picker_cache.providers = configured;
                if self.conv.fetched_models.values().any(|f| f.loading) {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                }
            }
            PickerSubmode::GitBranch
                if self.conv.git.branches.is_empty() || !self.branch_list_current() =>
            {
                ctx.request_repaint_after(std::time::Duration::from_millis(150));
            }
            _ => {}
        }
        let query = self.conv.editor.file_picker_query.to_ascii_lowercase();
        if query != self.conv.editor.file_picker_last_query {
            self.conv.editor.file_picker_selected = 0;
            self.conv.editor.file_picker_last_query.clone_from(&query);
        }
        let mode = if submode == PickerSubmode::ProviderModel {
            5
        } else if submode == PickerSubmode::GitBranch {
            6
        } else if submode == PickerSubmode::AddToChat {
            3
        } else if query.starts_with('>') {
            2
        } else if query.starts_with('#') {
            3
        } else if query.starts_with('%') {
            4
        } else {
            usize::from(self.conv.editor.file_picker_project_symbols || query.starts_with('@'))
        };
        if self.conv.editor.file_picker_return_focus.is_none() {
            self.conv.editor.file_picker_return_focus = Some(ctx.memory(|m| m.focused()));
        }
        let matches = self.cached_picker_entries(&root, &query);

        let (arrow_up, arrow_down, enter) = ctx.input_mut(|input| {
            (
                input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                input.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        });
        let keyboard_navigation = arrow_up || arrow_down;
        let pointer_moved = ctx.input(|input| input.pointer.delta() != egui::Vec2::ZERO);
        if !matches.is_empty() {
            let len = matches.len();
            self.conv.editor.file_picker_selected =
                self.conv.editor.file_picker_selected.min(len - 1);
            if arrow_down {
                self.conv.editor.file_picker_selected =
                    (self.conv.editor.file_picker_selected + 1) % len;
            } else if arrow_up {
                self.conv.editor.file_picker_selected =
                    (self.conv.editor.file_picker_selected + len - 1) % len;
            }
        } else {
            self.conv.editor.file_picker_selected = 0;
        }
        let mut selected = enter
            .then(|| {
                matches
                    .get(self.conv.editor.file_picker_selected)
                    .and_then(|entry| entry.target.clone())
            })
            .flatten();
        let mut open = true;
        // Shrink for short result lists, but cap the picker so longer lists remain scrollable.
        let available = ctx.content_rect().size();
        let max_picker_height = 440.0_f32.min((available.y - 104.0).max(120.0));
        // Measure rows from the real font instead of assuming 24 px: with the default text size
        // a row is taller than that, and a short list ended with its last row cut in half.
        let style = ctx.global_style();
        let text_h =
            ctx.fonts_mut(|fonts| fonts.row_height(&egui::TextStyle::Button.resolve(&style)));
        let (interact_h, pad_y, gap_y) = (
            style.spacing.interact_size.y,
            style.spacing.button_padding.y,
            style.spacing.item_spacing.y,
        );
        let row_height = interact_h.max(text_h + 2.0 * pad_y) + gap_y;
        let query_height = interact_h.max(text_h + 10.0);
        // Whatever the list still overflowed by last frame (window chrome we can't predict).
        let overflow_id = egui::Id::new("workspace_file_picker_overflow");
        let overflow = ctx.data(|d| d.get_temp::<f32>(overflow_id)).unwrap_or(0.0);
        let picker_height =
            (16.0 + query_height + 8.0 + matches.len() as f32 * row_height + overflow)
                .clamp(120.0, max_picker_height);
        // Over the editor column when it is on screen this frame, like Sublime/VS Code's
        // palettes; otherwise (chat view) over the whole window.
        let frame_nr = ctx.cumulative_frame_nr();
        let area = self
            .conv
            .editor
            .followed
            .editor_area
            .filter(|(drawn, rect)| *drawn == frame_nr && rect.width() >= 320.0)
            .map_or_else(|| ctx.content_rect(), |(_, rect)| rect);
        let picker_size = egui::vec2(
            560.0_f32.min((area.width() - 32.0).max(280.0)),
            picker_height,
        );
        let picker_pos = egui::pos2(area.center().x, area.top() + 72.0);
        // A command-palette style popup: no title bar (the hint says what it does); Escape or a
        // click outside closes it.
        let window = egui::Window::new("Open file")
            .id(egui::Id::new("workspace_file_picker"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .frame(crate::ui::chrome::popup_frame().inner_margin(egui::Margin::same(10)))
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(picker_pos)
            .fixed_size(picker_size)
            .show(ctx, |ui| {
                let hint = match submode {
                    PickerSubmode::ProviderModel => {
                        "Switch provider / model…  (⌫ back to commands)"
                    }
                    PickerSubmode::GitBranch => "Switch git branch…  (⌫ back to commands)",
                    PickerSubmode::AddToChat => {
                        "Add to which chat?  (type to search archived ones too)"
                    }
                    PickerSubmode::None if self.conv.editor.file_picker_project_symbols => {
                        "Go to symbol in project…"
                    }
                    PickerSubmode::None => {
                        "Go to file…  (@ symbol, : line, > command, # chat, % project)"
                    }
                };
                let response = egui::Frame::new()
                    .fill(c_bg_input())
                    .stroke(egui::Stroke::new(1.0, c_composer_focus_border()))
                    .corner_radius(RADIUS_BUTTON)
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(crate::ui::chrome::icon_glyph_rich(
                                ICON_SEARCH,
                                FS_SMALL,
                                c_text_faint(),
                            ));
                            ui.add(
                                TextEdit::singleline(&mut self.conv.editor.file_picker_query)
                                    .id_salt("workspace_file_picker_query")
                                    .frame(egui::Frame::NONE)
                                    .font(egui::FontId::proportional(FS_SMALL))
                                    .hint_text(hint)
                                    .desired_width(ui.available_width()),
                            )
                        })
                        .inner
                    })
                    .inner;
                if !response.has_focus() {
                    response.request_focus();
                }
                if std::mem::take(&mut self.conv.editor.file_picker_caret_to_end) {
                    // The field remembers its caret from the last time the picker was open, so a
                    // prefilled `>` would otherwise start with the caret in front of it.
                    let end = egui::text::CCursor::new(
                        self.conv.editor.file_picker_query.chars().count(),
                    );
                    let mut state = TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    state.store(ui.ctx(), response.id);
                }
                ui.add_space(6.0);
                // Fill the remaining window height even when every match fits. Otherwise the
                // scroll area's clip edge can land on the final row as selection repaints.
                let list = ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .animated(false)
                    .show_in_padding(ui, 10.0, |ui| {
                        if matches.is_empty() {
                            ui.label(RichText::new(NO_MATCHES[mode]).color(c_text_muted()));
                        }
                        for (match_index, entry) in matches.iter().enumerate() {
                            let response = file_picker_row(
                                ui,
                                entry,
                                match_index == self.conv.editor.file_picker_selected,
                            );
                            // Scrolling a hover-selected row every frame moves a different row under
                            // the stationary pointer, which changes selection again and causes a
                            // scroll/hover feedback loop. Only keyboard navigation needs auto-scroll.
                            if keyboard_navigation
                                && match_index == self.conv.editor.file_picker_selected
                            {
                                response.scroll_to_me(None);
                            }
                            // Keyboard navigation may scroll the list under the pointer. Do not let
                            // that same frame's hover state override the arrow-selected row.
                            if pointer_moved && !keyboard_navigation && response.hovered() {
                                self.conv.editor.file_picker_selected = match_index;
                            }
                            if response.clicked() {
                                selected = entry.target.clone();
                            }
                        }
                        ui.add_space(2.0);
                    });
                // A list longer than the cap scrolls by design; only correct a short list.
                let missing = (list.content_size.y - list.inner_rect.height())
                    .min(max_picker_height - picker_height);
                ctx.data_mut(|d| {
                    let total = d.get_temp::<f32>(overflow_id).unwrap_or(0.0);
                    d.insert_temp(overflow_id, (total + missing).clamp(0.0, 200.0));
                });
            });
        if let Some(window) = window {
            let rect = window.response.rect;
            let clicked_outside = ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|pos| !rect.contains(pos))
            });
            if clicked_outside {
                open = false;
            }
        }
        if let Some(target) = selected {
            // Enter/click promotes the temporary preview to a regular editor tab.
            self.accept_picker_target(ctx, target);
        } else if !open {
            self.dismiss_file_picker(ctx);
        } else {
            self.conv.editor.file_picker_open = true;
            if !query.is_empty() || self.conv.editor.file_picker_project_symbols {
                if let Some(target) = matches
                    .get(self.conv.editor.file_picker_selected)
                    .and_then(|entry| entry.target.clone())
                {
                    self.preview_picker_target(&target);
                } else if !query.starts_with(':') {
                    self.clear_file_picker_preview();
                }
            } else {
                // Cmd/Ctrl+P initially lists files without changing the editor. Preview starts only
                // after the user types at least one character.
                self.clear_file_picker_preview();
            }
        }
    }
}

/// One result row: the name (file name or symbol) in the normal text color, its context after
/// it in a faint color (directory, or symbol kind and location), matched characters in the
/// accent color. Only the keyboard/hover selection is filled — there is no separate hover fill,
/// so exactly one row is ever highlighted.
fn file_picker_row(ui: &mut egui::Ui, entry: &PickerEntry, selected: bool) -> egui::Response {
    use egui::text::{LayoutJob, TextFormat};
    let height = ui.spacing().interact_size.y + 4.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        let label = match entry.badge {
            Some((badge, _)) => format!("{}, {badge}", entry.primary),
            None => entry.primary.clone(),
        };
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label)
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    if selected {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(RADIUS_ROW), c_row_active());
    }
    // A chat's project color, like the sidebar's project dots.
    let mut text_left = rect.left() + 8.0;
    if let Some(color) = entry.dot {
        ui.painter()
            .circle_filled(egui::pos2(text_left + 3.5, rect.center().y), 3.5, color);
        text_left += 15.0;
    }
    // A file row leads with its type icon, like the explorer, so the list scans the same way.
    if let Some(PickerTarget::File { path, .. }) = &entry.target {
        let (icon, color) = super::support::file_icon(path);
        let painted = ui.painter().text(
            egui::pos2(text_left, rect.center().y),
            egui::Align2::LEFT_CENTER,
            icon,
            egui::FontId::new(FS_SMALL, icon_font()),
            color,
        );
        text_left = painted.right() + 8.0;
    }
    let font = egui::FontId::proportional(FS_SMALL);
    let mut job = LayoutJob::default();
    let push = |job: &mut LayoutJob, text: &str, matched: &[usize], base: egui::Color32| {
        if matched.is_empty() {
            job.append(text, 0.0, TextFormat::simple(font.clone(), base));
            return;
        }
        for (at, ch) in text.char_indices() {
            let color = if matched.contains(&at) {
                c_accent()
            } else {
                base
            };
            let mut buf = [0u8; 4];
            job.append(
                ch.encode_utf8(&mut buf),
                0.0,
                TextFormat::simple(font.clone(), color),
            );
        }
    };
    push(
        &mut job,
        &entry.primary,
        &entry.primary_matches,
        if selected { c_text_strong() } else { c_text() },
    );
    if !entry.secondary.is_empty() {
        job.append("   ", 0.0, TextFormat::simple(font.clone(), c_text_faint()));
        push(
            &mut job,
            &entry.secondary,
            &entry.secondary_matches,
            c_text_faint(),
        );
    }
    // A command's shortcut sits at the right edge, like VS Code's palette.
    let trailing = (!entry.trailing.is_empty()).then(|| {
        let job = crate::ui::chrome::shortcut_job(&entry.trailing, FS_SMALL, c_text_muted());
        ui.fonts_mut(|f| f.layout_job(job))
    });
    let trailing_w = trailing
        .as_ref()
        .map_or(0.0, |galley| galley.size().x + 12.0);
    // A status pill ("Running", "Current", …) sits just before the trailing hint.
    let badge = entry.badge.map(|(text, color)| {
        let galley = ui.painter().layout_no_wrap(
            text.to_owned(),
            egui::FontId::proportional(FS_TINY),
            color,
        );
        (galley, color)
    });
    let badge_w = badge
        .as_ref()
        .map_or(0.0, |(galley, _)| galley.size().x + 12.0 + 8.0);
    job.wrap.max_width = (rect.right() - 8.0 - trailing_w - badge_w - text_left).max(24.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(
        egui::pos2(text_left, rect.center().y - galley.size().y / 2.0),
        galley,
        c_text(),
    );
    if let Some((galley, color)) = badge {
        let size = galley.size() + egui::vec2(12.0, 2.0);
        let right = rect.right() - 8.0 - trailing_w;
        let pill = egui::Rect::from_min_size(
            egui::pos2(right - size.x, rect.center().y - size.y / 2.0),
            size,
        );
        ui.painter().rect(
            pill,
            egui::CornerRadius::same(RADIUS_CHIP),
            color.gamma_multiply(0.14),
            egui::Stroke::new(1.0, color.gamma_multiply(0.45)),
            egui::StrokeKind::Inside,
        );
        ui.painter()
            .galley(pill.center() - galley.size() / 2.0, galley, color);
    }
    if let Some(galley) = trailing {
        ui.painter().galley(
            egui::pos2(
                rect.right() - 8.0 - galley.size().x,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            c_text_faint(),
        );
    }
    if response.hovered() && entry.target.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Byte offset where 1-based `line` starts (end of text past the last line).
pub(super) fn line_start(content: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    memchr::memchr_iter(b'\n', content.as_bytes())
        .nth(line - 2)
        .map_or(content.len(), |newline| newline + 1)
}

/// What `# chat` needs to know about one chat to filter and rank it.
struct ChatCandidate<'a> {
    title: &'a str,
    /// Name of the project the chat is listed under in the sidebar.
    project: &'a str,
    modified: std::time::SystemTime,
    /// The chat open in the main view.
    active: bool,
    /// An Orchestrator worker's chat, shown above its lead's composer instead.
    hidden: bool,
    /// A never-used "New chat" stand-in.
    empty: bool,
}

/// One `# chat` result: the candidate's index and whether its title (rather than only its
/// project name) matched the query.
#[derive(Debug, PartialEq, Eq)]
struct RankedChat {
    index: usize,
    title_matched: bool,
}

/// A chat that was never named or written in, and holds no draft: listing it only offers an
/// empty chat. A saved chat whose transcript is not loaded yet is kept, since its messages are
/// unknown.
fn is_unused_new_chat(session: &crate::model::Session) -> bool {
    session.title == NEW_CHAT_TITLE
        && session.messages.is_empty()
        && (session.session_file.is_none() || session.messages_loaded)
        && session.input_text.trim().is_empty()
        && session.pending_images.is_empty()
        && session.pending_texts.is_empty()
}

/// Filter and order `# chat` candidates for `query`: hidden worker chats and unused "New
/// chat"s go (the open chat stays even when empty); with no query the open chat goes too, so
/// Enter returns to the previous one. Title matches rank above project-name-only matches,
/// then by score, then most recent first.
fn rank_chats(candidates: &[ChatCandidate], query: &str) -> Vec<RankedChat> {
    let mut ranked: Vec<_> = candidates
        .iter()
        .enumerate()
        .filter(|(_, chat)| !chat.hidden && (chat.active || !chat.empty))
        .filter(|(_, chat)| !query.is_empty() || !chat.active)
        .filter_map(|(index, chat)| {
            if query.is_empty() {
                return Some((true, 0, index, chat.modified));
            }
            match fuzzy_path_score(chat.title, query) {
                Some(score) => Some((true, score, index, chat.modified)),
                None => fuzzy_path_score(chat.project, query)
                    .map(|score| (false, score, index, chat.modified)),
            }
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(b.3.cmp(&a.3)));
    ranked
        .into_iter()
        .map(|(title_matched, _, index, _)| RankedChat {
            index,
            title_matched,
        })
        .collect()
}

/// Score of a provider row: its name or its settings group.
fn provider_row_score(label: &str, group: &str, query: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    fuzzy_path_score(label, query).or_else(|| fuzzy_path_score(group, query).map(|s| s - 400))
}

/// Score of a model row: the model id, or "provider model" so `openai 4o` finds it.
fn model_row_score(provider: &str, model: &str, query: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    fuzzy_path_score(model, query)
        .or_else(|| fuzzy_path_score(&format!("{provider} {model}"), query).map(|s| s - 200))
}

/// A provider's model list with its current model first (added when the fetched list lacks
/// it, so it is never empty), without duplicates.
fn merge_current_model(models: Vec<String>, current: Option<&String>) -> Vec<String> {
    let mut merged = Vec::with_capacity(models.len() + 1);
    if let Some(current) = current.filter(|current| !current.is_empty()) {
        merged.push(current.clone());
    }
    for model in models {
        if !merged.contains(&model) {
            merged.push(model);
        }
    }
    merged
}

/// Branches matching `query`, the checked-out one first when there is no query.
fn rank_branches<'a>(branches: &'a [String], current: &str, query: &str) -> Vec<&'a str> {
    let mut ranked: Vec<_> = branches
        .iter()
        .enumerate()
        .filter_map(|(order, branch)| {
            let score = if query.is_empty() {
                i64::from(branch == current)
            } else {
                fuzzy_path_score(branch, query)?
            };
            Some((score, order, branch.as_str()))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, branch)| branch).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn chat<'a>(title: &'a str, project: &'a str, age_secs: u64) -> ChatCandidate<'a> {
        ChatCandidate {
            title,
            project,
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age_secs),
            active: false,
            hidden: false,
            empty: false,
        }
    }

    fn indices(ranked: &[RankedChat]) -> Vec<usize> {
        ranked.iter().map(|r| r.index).collect()
    }

    #[test]
    fn with_no_project_the_palette_opens_and_lists_no_files() {
        use super::super::{file_tabs::tests::Folder, no_tabs_tests::app_without_project};
        let home = Folder::new(&["a.rs"]);
        let mut app = app_without_project(&home);

        app.open_file_picker_with(">");
        assert!(app.conv.editor.file_picker_open);
        let cache = &app.conv.editor.file_picker_cache;
        assert!(cache.loaded && cache.files.is_empty() && cache.walk.is_none());
    }

    #[test]
    fn chat_picker_skips_unused_new_chats_but_keeps_the_open_one() {
        let mut empty = chat("New chat", "oxi", 1);
        empty.empty = true;
        let mut open_empty = chat("New chat", "oxi", 2);
        open_empty.empty = true;
        open_empty.active = true;
        let candidates = [empty, open_empty, chat("Fix login", "oxi", 3)];
        // No query: the open chat is left out (Enter goes back), and so are stand-ins.
        assert_eq!(indices(&rank_chats(&candidates, "")), vec![2]);
        // Searching keeps the open chat, even an empty one, but not other stand-ins.
        assert_eq!(indices(&rank_chats(&candidates, "new")), vec![1]);
    }

    #[test]
    fn chat_picker_skips_hidden_worker_chats() {
        let mut worker = chat("Worker: tests", "oxi", 1);
        worker.hidden = true;
        let candidates = [worker, chat("Lead chat", "oxi", 2)];
        assert_eq!(indices(&rank_chats(&candidates, "")), vec![1]);
        assert!(rank_chats(&candidates, "worker").is_empty());
    }

    #[test]
    fn chat_picker_matches_project_names_after_titles() {
        let candidates = [
            chat("Refactor parser", "oxi", 1),
            chat("Write docs", "website", 2),
            chat("oxi release notes", "website", 3),
        ];
        let ranked = rank_chats(&candidates, "oxi");
        // The title match ranks first, then the chat only its project matched.
        assert_eq!(indices(&ranked), vec![2, 0]);
        assert!(ranked[0].title_matched);
        assert!(!ranked[1].title_matched);
        assert!(rank_chats(&candidates, "zzz").is_empty());
    }

    #[test]
    fn chat_picker_lists_most_recent_first_without_query() {
        let candidates = [
            chat("Old", "a", 50),
            chat("New", "b", 1),
            chat("Mid", "a", 10),
        ];
        assert_eq!(indices(&rank_chats(&candidates, "")), vec![1, 2, 0]);
    }

    #[test]
    fn unused_new_chat_detection() {
        let mut session = OxiApp::blank_session(NEW_CHAT_TITLE);
        assert!(is_unused_new_chat(&session));
        session.input_text = "draft".into();
        assert!(!is_unused_new_chat(&session), "a draft keeps it");
        session.input_text.clear();
        session.title = "Named".into();
        assert!(!is_unused_new_chat(&session), "a title keeps it");
        session.title = NEW_CHAT_TITLE.into();
        session.session_file = Some("saved.json".into());
        session.messages_loaded = false;
        assert!(
            !is_unused_new_chat(&session),
            "a saved chat whose transcript is not loaded is kept"
        );
    }

    #[test]
    fn current_model_leads_without_duplicates() {
        let current = "gpt-5".to_string();
        assert_eq!(
            merge_current_model(vec!["a".into(), "gpt-5".into()], Some(&current)),
            vec!["gpt-5".to_string(), "a".to_string()]
        );
        assert_eq!(
            merge_current_model(vec!["a".into()], Some(&String::new())),
            vec!["a".to_string()]
        );
        assert!(merge_current_model(Vec::new(), None).is_empty());
    }

    #[test]
    fn model_rows_match_provider_and_model_together() {
        assert!(model_row_score("OpenAI", "gpt-4o", "4o").is_some());
        assert!(model_row_score("OpenAI", "gpt-4o", "openai 4o").is_some());
        assert!(model_row_score("OpenAI", "gpt-4o", "claude").is_none());
        assert!(provider_row_score("Claude", "Agents", "agents").is_some());
    }

    #[test]
    fn branches_put_the_current_one_first() {
        let branches = vec![
            "dev".to_string(),
            "master".to_string(),
            "feat/x".to_string(),
        ];
        assert_eq!(
            rank_branches(&branches, "master", ""),
            vec!["master", "dev", "feat/x"]
        );
        assert_eq!(rank_branches(&branches, "master", "feat"), vec!["feat/x"]);
    }

    #[test]
    fn palette_lists_the_submode_commands() {
        let titles: Vec<_> = SUBMODE_COMMANDS.iter().map(|(title, _)| *title).collect();
        assert!(titles.contains(&"Switch Provider / Model…"));
        assert!(titles.contains(&"Switch Git Branch…"));
        assert_eq!(NO_MATCHES.len(), 7);
    }
}
