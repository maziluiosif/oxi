//! Workspace explorer tree rendering, Git decorations, and context menus.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Layout, RichText, ScrollArea, Ui};

use crate::theme::*;
use crate::ui::chrome;

use super::super::{OxiApp, add_to_chat::add_to_chat_label, state::FileOperation};
use super::support::{GitIgnore, file_icon, is_gitignored};

const ALWAYS_SKIPPED_DIRS: &[&str] = &[".git"];
/// How long a directory listing is reused before the explorer reads the folder again. Changes
/// made through the explorer itself invalidate the cache immediately.
const EXPLORER_CACHE_TTL: Duration = Duration::from_secs(2);
/// A remote folder is read again (in the background) after this long.
const REMOTE_CACHE_TTL: Duration = Duration::from_secs(5);
/// A remote `.gitignore` costs a round trip on the UI thread; it rarely changes.
const REMOTE_GITIGNORE_TTL: Duration = Duration::from_secs(60);
const MAX_FILTER_DEPTH: usize = 12;
const MAX_FILTER_ENTRIES: usize = 8_000;
const MAX_FILTER_LOCAL_DIRS: usize = 512;
const MAX_FILTER_REMOTE_DIRS: usize = 32;
const MAX_COMPACT_FOLDERS: usize = 32;
const MAX_REMOTE_LISTINGS: usize = 4;

/// Directory listings behind the explorer tree. Rendering used to call `read_dir`, sort, and
/// match every entry against every `.gitignore` glob (compiling each glob anew) for every
/// expanded folder on every frame.
#[derive(Default)]
pub(crate) struct ExplorerCache {
    dirs: HashMap<PathBuf, CachedDir>,
    /// Remote folders being read again in the background, and the answers that came in.
    remote_refreshing: HashSet<PathBuf>,
    remote_results: Option<(Sender<RemoteListing>, Receiver<RemoteListing>)>,
    gitignore: Option<(PathBuf, Instant, Rc<GitIgnore>)>,
    /// Deepest row drawn in the current / previous frame, to size the indentation.
    deepest: usize,
    deepest_previous: usize,
    filter_scan: Option<FilterScan>,
}

/// Indentation per tree level. The full 14 px until a deep path (Java packages, monorepos)
/// would leave its name too little room; then every level shrinks evenly so a file revealed
/// twelve folders down still shows its name instead of a lone "…".
fn explorer_indent_step(row_width: f32, deepest: usize) -> f32 {
    const FULL_STEP: f32 = 14.0;
    const MIN_STEP: f32 = 5.0;
    // Chevron slot, icon, gaps and a Git status letter.
    const ROW_CHROME: f32 = 64.0;
    const MIN_NAME_WIDTH: f32 = 120.0;
    if deepest == 0 {
        return FULL_STEP;
    }
    ((row_width - ROW_CHROME - MIN_NAME_WIDTH) / deepest as f32).clamp(MIN_STEP, FULL_STEP)
}

/// A remote folder read on a worker: the folder and its entries.
type RemoteListing = (PathBuf, Result<Vec<crate::vfs::Entry>, String>);

struct CachedDir {
    at: Instant,
    listing: DirectoryListing,
}

type DirectoryListing = Result<Rc<[ExplorerEntry]>, String>;

#[derive(Clone)]
struct ExplorerEntry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    git_ignored: bool,
}

struct FilterIndex {
    entries: Vec<ExplorerEntry>,
    truncated: bool,
}

#[derive(Default)]
struct FilteredTree {
    children: HashMap<PathBuf, Vec<ExplorerEntry>>,
    truncated: bool,
    error: Option<String>,
}

struct FilterScan {
    root: PathBuf,
    result: Receiver<Result<FilterIndex, String>>,
    // Dropping the sender stops a superseded scan between directory reads.
    _cancel: Sender<()>,
    index: Option<Result<FilterIndex, String>>,
    tree: Option<(String, Rc<FilteredTree>)>,
}

impl FilterScan {
    fn start(root: &Path, ctx: &egui::Context) -> Self {
        let (send_result, result) = std::sync::mpsc::channel();
        let (cancel, canceled) = std::sync::mpsc::channel();
        let scan_root = root.to_path_buf();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("oxi-explorer-filter".into())
            .spawn(move || {
                let index = scan_filter_index(&scan_root, &canceled);
                let _ = send_result.send(index);
                ctx.request_repaint();
            });
        Self {
            root: root.to_path_buf(),
            result,
            _cancel: cancel,
            index: spawned.err().map(|error| Err(error.to_string())),
            tree: None,
        }
    }

    fn tree(&mut self, query: &str) -> Option<Rc<FilteredTree>> {
        if self.index.is_none() {
            self.index = match self.result.try_recv() {
                Ok(index) => Some(index),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err("File filter stopped unexpectedly.".into()))
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            };
        }
        let index = self.index.as_ref()?;
        if let Some((previous, tree)) = &self.tree
            && previous == query
        {
            return Some(tree.clone());
        }
        let tree = Rc::new(match index {
            Ok(index) => index.matching_tree(&self.root, query),
            Err(error) => FilteredTree {
                error: Some(error.clone()),
                ..Default::default()
            },
        });
        self.tree = Some((query.to_owned(), tree.clone()));
        Some(tree)
    }
}

impl FilterIndex {
    fn matching_tree(&self, root: &Path, query: &str) -> FilteredTree {
        let mut visible = HashSet::new();
        // The breadth-first index puts parents before their children. Walking it backwards
        // lets each match mark its parent in the same pass.
        for entry in self.entries.iter().rev() {
            let relative = entry.path.strip_prefix(root).unwrap_or(&entry.path);
            if visible.contains(entry.path.as_path())
                || relative
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/")
                    .to_lowercase()
                    .contains(query)
                || entry.name.to_lowercase().contains(query)
            {
                visible.insert(entry.path.as_path());
                if let Some(parent) = entry.path.parent() {
                    visible.insert(parent);
                }
            }
        }
        let mut tree = FilteredTree {
            truncated: self.truncated,
            ..Default::default()
        };
        for entry in &self.entries {
            if visible.contains(entry.path.as_path())
                && let Some(parent) = entry.path.parent()
            {
                tree.children
                    .entry(parent.to_path_buf())
                    .or_default()
                    .push(entry.clone());
            }
        }
        tree
    }
}

fn scan_filter_index(root: &Path, canceled: &Receiver<()>) -> Result<FilterIndex, String> {
    let ignored = GitIgnore::load(root);
    let max_dirs = if crate::vfs::is_remote(root) {
        MAX_FILTER_REMOTE_DIRS
    } else {
        MAX_FILTER_LOCAL_DIRS
    };
    let mut pending = VecDeque::from([(root.to_path_buf(), 0)]);
    let mut index = FilterIndex {
        entries: Vec::new(),
        truncated: false,
    };
    for _ in 0..max_dirs {
        let Some((directory, depth)) = pending.pop_front() else {
            return Ok(index);
        };
        if matches!(
            canceled.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ) {
            return Ok(index);
        }
        let entries = match crate::vfs::read_dir(&directory) {
            Ok(entries) => explorer_entries(root, entries, &ignored),
            Err(error) if depth == 0 => return Err(format!("Cannot read folder: {error}")),
            Err(_) => continue,
        };
        let remaining = MAX_FILTER_ENTRIES - index.entries.len();
        index.truncated |= entries.len() > remaining;
        for entry in entries.into_iter().take(remaining) {
            if entry.is_dir {
                if depth < MAX_FILTER_DEPTH {
                    pending.push_back((entry.path.clone(), depth + 1));
                } else {
                    index.truncated = true;
                }
            }
            index.entries.push(entry);
        }
        if index.entries.len() == MAX_FILTER_ENTRIES {
            break;
        }
    }
    index.truncated |= !pending.is_empty();
    Ok(index)
}

fn compact_folder_chain(
    start: &Path,
    operation_target: Option<&Path>,
    is_expanded: impl Fn(&Path) -> bool,
    mut listing: impl FnMut(&Path) -> Option<Rc<[ExplorerEntry]>>,
) -> Vec<PathBuf> {
    let mut chain = vec![start.to_path_buf()];
    if !is_expanded(start) {
        return chain;
    }
    while chain.len() < MAX_COMPACT_FOLDERS {
        let directory = chain.last().expect("chain starts with a folder");
        if Some(directory.as_path()) == operation_target {
            break;
        }
        let Some(entries) = listing(directory) else {
            break;
        };
        let [child] = entries.as_ref() else {
            break;
        };
        if !child.is_dir
            || !is_expanded(&child.path)
            || Some(child.path.as_path()) == operation_target
        {
            break;
        }
        chain.push(child.path.clone());
    }
    chain
}

struct ExplorerTree<'a> {
    root: &'a Path,
    ignored: &'a GitIgnore,
    indent_step: f32,
    filtered: Option<&'a FilteredTree>,
}

impl ExplorerCache {
    /// Forget everything, so the next frame reads the tree from disk.
    pub(crate) fn invalidate(&mut self) {
        self.filter_scan = None;
        self.remote_results = None;
        self.remote_refreshing.clear();
        // Remote folders stay on screen while they are read again in the background.
        self.dirs.retain(|path, _| crate::vfs::is_remote(path));
        for cached in self.dirs.values_mut() {
            cached.at = Instant::now()
                .checked_sub(REMOTE_CACHE_TTL)
                .unwrap_or(cached.at);
        }
        if self
            .gitignore
            .as_ref()
            .is_some_and(|(root, _, _)| !crate::vfs::is_remote(root))
        {
            self.gitignore = None;
        }
    }

    fn filtered_tree(
        &mut self,
        root: &Path,
        query: &str,
        ctx: &egui::Context,
    ) -> Option<Rc<FilteredTree>> {
        if query.is_empty() {
            self.filter_scan = None;
            return None;
        }
        if self
            .filter_scan
            .as_ref()
            .is_none_or(|scan| scan.root != root)
        {
            self.filter_scan = Some(FilterScan::start(root, ctx));
        }
        self.filter_scan.as_mut()?.tree(query)
    }

    fn gitignore(&mut self, root: &Path) -> Rc<GitIgnore> {
        let ttl = if crate::vfs::is_remote(root) {
            REMOTE_GITIGNORE_TTL
        } else {
            EXPLORER_CACHE_TTL
        };
        if let Some((cached_root, at, patterns)) = &self.gitignore
            && cached_root == root
            && at.elapsed() < ttl
        {
            return patterns.clone();
        }
        let patterns = Rc::new(GitIgnore::load(root));
        self.gitignore = Some((root.to_path_buf(), Instant::now(), patterns.clone()));
        patterns
    }

    /// Load and refresh remote folder listings on a worker, reusing cached entries meanwhile.
    fn remote_listing(
        &mut self,
        root: &Path,
        directory: &Path,
        ignored: &GitIgnore,
        ctx: &egui::Context,
    ) -> Option<DirectoryListing> {
        let (tx, rx) = self
            .remote_results
            .get_or_insert_with(std::sync::mpsc::channel);
        let tx = tx.clone();
        while let Ok((path, entries)) = rx.try_recv() {
            self.remote_refreshing.remove(&path);
            if !path.starts_with(root) {
                continue;
            }
            let listing = entries.map(|entries| explorer_entries(root, entries, ignored).into());
            self.dirs.insert(
                path,
                CachedDir {
                    at: Instant::now(),
                    listing,
                },
            );
        }
        let cached = self.dirs.get(directory);
        if cached.is_none_or(|cached| cached.at.elapsed() >= REMOTE_CACHE_TTL)
            && self.remote_refreshing.len() < MAX_REMOTE_LISTINGS
            && self.remote_refreshing.insert(directory.to_path_buf())
        {
            let path = directory.to_path_buf();
            let ctx = ctx.clone();
            let spawned = std::thread::Builder::new()
                .name("oxi-explorer-remote".into())
                .spawn(move || {
                    let entries = crate::vfs::read_dir(&path).map_err(|e| e.to_string());
                    let _ = tx.send((path, entries));
                    ctx.request_repaint();
                });
            if let Err(error) = spawned {
                self.remote_refreshing.remove(directory);
                return Some(Err(error.to_string()));
            }
        }
        cached.map(|cached| cached.listing.clone())
    }

    fn listing(
        &mut self,
        root: &Path,
        directory: &Path,
        ignored: &GitIgnore,
        ctx: &egui::Context,
    ) -> Option<DirectoryListing> {
        if crate::vfs::is_remote(directory) {
            return self.remote_listing(root, directory, ignored, ctx);
        }
        if let Some(cached) = self.dirs.get(directory)
            && cached.at.elapsed() < EXPLORER_CACHE_TTL
        {
            return Some(cached.listing.clone());
        }
        let listing = read_explorer_directory(root, directory, ignored);
        self.dirs.insert(
            directory.to_path_buf(),
            CachedDir {
                at: Instant::now(),
                listing: listing.clone(),
            },
        );
        Some(listing)
    }
}

/// Sorted (folders first, then case-insensitive name) entries of one explorer folder.
fn read_explorer_directory(root: &Path, directory: &Path, ignored: &GitIgnore) -> DirectoryListing {
    let entries = crate::vfs::read_dir(directory).map_err(|error| error.to_string())?;
    Ok(explorer_entries(root, entries, ignored).into())
}

/// The rows of one folder's entries: sorted, `.git` left out, ignored ones marked.
fn explorer_entries(
    root: &Path,
    entries: Vec<crate::vfs::Entry>,
    ignored: &GitIgnore,
) -> Vec<ExplorerEntry> {
    let mut entries: Vec<ExplorerEntry> = entries
        .into_iter()
        .filter_map(|entry| {
            if !entry.is_dir && !entry.is_file {
                return None;
            }
            if entry.is_dir && ALWAYS_SKIPPED_DIRS.contains(&entry.name.as_str()) {
                return None;
            }
            let git_ignored = is_gitignored(root, &entry.path, entry.is_dir, ignored);
            Some(ExplorerEntry {
                path: entry.path,
                name: entry.name,
                is_dir: entry.is_dir,
                git_ignored,
            })
        })
        .collect();
    entries.sort_by_cached_key(|entry| (!entry.is_dir, entry.name.to_lowercase()));
    entries
}

impl OxiApp {
    pub(crate) fn render_file_explorer(&mut self, ui: &mut Ui) {
        ui.set_min_width(ui.max_rect().width());
        let root = PathBuf::from(&self.active_workspace().root_path);
        let ignored = self.conv.explorer.cache.gitignore(&root);
        let cache = &mut self.conv.explorer.cache;
        cache.deepest_previous = std::mem::take(&mut cache.deepest);
        // Explorer decorations share the existing async Git worker with the source-control panel.
        let git_was_uninitialized = self.conv.git_ui.rx.is_none();
        self.ensure_git_channels();
        if git_was_uninitialized {
            let _ = self
                .conv
                .git_ui
                .tx
                .as_ref()
                .map(|tx| tx.send(crate::git::GitOp::Refresh));
        }

        self.render_explorer_toolbar(ui, &root);
        let query = self.conv.explorer.filter.to_lowercase();
        let filtered = self
            .conv
            .explorer
            .cache
            .filtered_tree(&root, &query, ui.ctx());
        ui.add_space(9.0);

        // Settings moved to the status bar; only a little bottom breathing room is left.
        const FOOTER_H: f32 = 4.0;
        let content_height = (ui.available_height() - FOOTER_H).max(48.0);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), content_height),
            Layout::top_down(Align::Min),
            |ui| {
                let filtering = !query.is_empty();
                let root_expanded =
                    filtering || !self.conv.explorer.collapsed_roots.contains(&root);
                self.render_explorer_root(ui, &root, root_expanded, filtering);
                ui.add_space(4.0);

                if let Some(
                    operation @ (FileOperation::Delete(_) | FileOperation::DeleteFolder(_)),
                ) = self.conv.editor.file_operation.clone()
                {
                    self.render_file_operation(ui, operation);
                    ui.add_space(6.0);
                }
                if let Some(error) = &self.conv.editor.error
                    && chrome::dismissible_notice(ui, "explorer_error", error)
                {
                    self.conv.editor.error = None;
                }

                if root_expanded {
                    let empty_tree = FilteredTree::default();
                    ScrollArea::vertical()
                        .id_salt(("workspace_file_explorer", filtering))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let tree = ExplorerTree {
                                root: &root,
                                ignored: &ignored,
                                indent_step: explorer_indent_step(
                                    ui.available_width(),
                                    self.conv.explorer.cache.deepest_previous,
                                ),
                                filtered: filtering
                                    .then(|| filtered.as_deref().unwrap_or(&empty_tree)),
                            };
                            self.render_explorer_directory(ui, &tree, &root, 1);
                            if filtering {
                                match filtered.as_deref() {
                                    None => {
                                        ui.horizontal(|ui| {
                                            small_spinner(ui);
                                            ui.label(
                                                RichText::new("Filtering files…")
                                                    .size(FS_TINY)
                                                    .color(c_text_muted()),
                                            );
                                        });
                                    }
                                    Some(results) => {
                                        let notice = results.error.as_deref().or({
                                            if results.truncated {
                                                Some("Search limits reached. Some matches may be missing.")
                                            } else if results.children.is_empty() {
                                                Some("No matching files or folders.")
                                            } else {
                                                None
                                            }
                                        });
                                        if let Some(notice) = notice {
                                            ui.label(
                                                RichText::new(notice)
                                                    .size(FS_TINY)
                                                    .color(c_text_muted()),
                                            );
                                        }
                                    }
                                }
                            }
                        });
                    if self.conv.explorer.cache.deepest != self.conv.explorer.cache.deepest_previous
                    {
                        ui.ctx().request_repaint();
                    }
                }
            },
        );
    }

    /// The Files | Search toggle and the tree's actions; the filter field, while open, sits
    /// under them so the toggle stays in reach.
    fn render_explorer_toolbar(&mut self, ui: &mut Ui, root: &Path) {
        self.render_explorer_actions(ui, root);
        let explorer = &mut self.conv.explorer;
        if explorer.filter_open || !explorer.filter.is_empty() {
            ui.add_space(6.0);
            chrome::toolbar_search_field(
                ui,
                &mut explorer.filter,
                "Filter files…",
                &mut explorer.filter_open,
                &mut explorer.focus_filter,
            );
        }
    }

    fn render_explorer_actions(&mut self, ui: &mut Ui, root: &Path) {
        ui.horizontal(|ui| {
            const CONTROL: f32 = 24.0;
            const ICON_REVEAL_FILE: &str = "\u{f05b}"; // Font Awesome crosshairs.
            const ICON_COLLAPSE_ALL: &str = "\u{f102}"; // Font Awesome angle double up.
            ui.set_height(CONTROL);
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chrome::icon_button_plain(ui, ICON_REFRESH, CONTROL, false)
                    .on_hover_text("Refresh and check files on disk")
                    .clicked()
                {
                    self.check_external_file_changes(ui.ctx());
                    self.conv.explorer.cache.invalidate();
                    let _ = self
                        .conv
                        .git_ui
                        .tx
                        .as_ref()
                        .map(|tx| tx.send(crate::git::GitOp::Refresh));
                    ui.ctx().request_repaint();
                }
                if chrome::icon_button_plain(ui, ICON_COLLAPSE_ALL, CONTROL, false)
                    .on_hover_text("Collapse all")
                    .clicked()
                {
                    self.conv.explorer.expanded.clear();
                }
                let editor = &self.conv.editor;
                let active = editor
                    .active
                    .or(editor.hidden_active)
                    .and_then(|index| editor.documents.get(index))
                    .filter(|doc| !doc.is_scratchpad && doc.untitled.is_none());
                if chrome::icon_button_plain_enabled(
                    ui,
                    ICON_REVEAL_FILE,
                    CONTROL,
                    false,
                    active.is_some(),
                )
                .on_hover_text("Reveal active file")
                .on_disabled_hover_text("Open a file in this workspace to reveal it")
                .clicked()
                    && let Some(path) = active.map(|doc| doc.path.clone())
                {
                    self.reveal_editor_file_in_explorer(&path);
                }
                if chrome::icon_button_plain(ui, ICON_FOLDER_PLUS, CONTROL, false)
                    .on_hover_text("New folder")
                    .clicked()
                {
                    self.start_file_operation(FileOperation::NewFolder(root.to_path_buf()));
                }
                if chrome::icon_button_plain(ui, ICON_FILE, CONTROL, false)
                    .on_hover_text("New file")
                    .clicked()
                {
                    self.start_file_operation(FileOperation::NewFile(root.to_path_buf()));
                }
                if chrome::icon_button_plain(ui, ICON_SEARCH, CONTROL, false)
                    .on_hover_text("Filter files")
                    .clicked()
                {
                    self.conv.explorer.filter_open = true;
                    self.conv.explorer.focus_filter = true;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    self.render_explorer_view_toggle(ui);
                });
            });
        });
    }

    fn render_explorer_root(&mut self, ui: &mut Ui, root: &Path, expanded: bool, filtering: bool) {
        let label = root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_else(|| root.to_str().unwrap_or("workspace"));
        let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), SIDEBAR_ROW_H));
        let (chevron, icon) = explorer_folder_icons(expanded);
        if self.explorer_is_renaming(root) {
            self.render_inline_explorer_field(ui, rect, 0.0, Some(chevron), (icon, c_text_muted()));
            return;
        }
        let response = ui.interact(
            rect,
            ui.id().with(("explorer_root", root)),
            egui::Sense::click(),
        );
        paint_explorer_row(ui, rect, response.hovered(), false);
        paint_explorer_entry(
            ui,
            rect,
            0.0,
            Some(chevron),
            icon,
            c_sidebar_section(),
            label,
            None,
        );
        let response = response.on_hover_text(root.display().to_string());
        if response.clicked() && !filtering {
            if expanded {
                self.conv
                    .explorer
                    .collapsed_roots
                    .insert(root.to_path_buf());
            } else {
                self.conv.explorer.collapsed_roots.remove(root);
            }
        }
        response.context_menu(|ui| self.render_root_context_menu(ui, root));
    }

    fn render_explorer_directory(
        &mut self,
        ui: &mut Ui,
        tree: &ExplorerTree<'_>,
        directory: &Path,
        depth: usize,
    ) {
        let creation = match self.conv.editor.file_operation.as_ref() {
            Some(FileOperation::NewFile(parent)) if parent == directory => Some(ICON_FILE),
            Some(FileOperation::NewFolder(parent)) if parent == directory => Some(ICON_FOLDER),
            _ => None,
        };
        let indent = depth as f32 * tree.indent_step;
        if let Some(icon) = creation {
            let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), SIDEBAR_ROW_H));
            self.render_inline_explorer_field(ui, rect, indent, None, (icon, c_text_muted()));
        }

        let unfiltered;
        let entries = if let Some(filtered) = tree.filtered {
            filtered
                .children
                .get(directory)
                .map_or(&[][..], Vec::as_slice)
        } else {
            unfiltered =
                match self
                    .conv
                    .explorer
                    .cache
                    .listing(tree.root, directory, tree.ignored, ui.ctx())
                {
                    Some(Ok(entries)) => entries,
                    Some(Err(error)) => {
                        ui.label(
                            RichText::new(format!("Cannot read folder: {error}"))
                                .size(FS_TINY)
                                .color(c_error_fg()),
                        );
                        return;
                    }
                    None => {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            crate::theme::small_spinner(ui);
                            ui.label(
                                RichText::new("Loading folder…")
                                    .size(FS_TINY)
                                    .color(c_text_muted()),
                            );
                        });
                        return;
                    }
                };
            unfiltered.as_ref()
        };

        for entry in entries {
            self.conv.explorer.cache.deepest = self.conv.explorer.cache.deepest.max(depth);
            let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), SIDEBAR_ROW_H));
            if entry.is_dir {
                let folder = self.render_explorer_folder(ui, tree, entry, indent, rect);
                if let Some(path) = folder {
                    self.render_explorer_directory(ui, tree, &path, depth + 1);
                }
            } else {
                self.render_explorer_file(ui, tree.root, entry, indent, rect);
            }
        }
    }

    fn render_explorer_folder(
        &mut self,
        ui: &mut Ui,
        tree: &ExplorerTree<'_>,
        entry: &ExplorerEntry,
        indent: f32,
        rect: egui::Rect,
    ) -> Option<PathBuf> {
        let chain = if tree.filtered.is_some() {
            vec![entry.path.clone()]
        } else {
            let target = match self.conv.editor.file_operation.as_ref() {
                Some(
                    FileOperation::NewFile(path)
                    | FileOperation::NewFolder(path)
                    | FileOperation::Rename(path)
                    | FileOperation::Delete(path)
                    | FileOperation::DeleteFolder(path),
                ) => Some(path.as_path()),
                None => None,
            };
            let visible = ui.is_rect_visible(rect);
            let explorer = &mut self.conv.explorer;
            let (cache, expanded) = (&mut explorer.cache, &explorer.expanded);
            compact_folder_chain(
                &entry.path,
                target,
                |directory| expanded.contains(directory),
                |directory| {
                    if visible {
                        cache
                            .listing(tree.root, directory, tree.ignored, ui.ctx())?
                            .ok()
                    } else {
                        cache.dirs.get(directory)?.listing.as_ref().ok().cloned()
                    }
                },
            )
        };
        let path = chain.last().expect("folder chain starts with the entry");
        let expanded = if let Some(filtered) = tree.filtered {
            filtered.children.contains_key(path)
                || matches!(
                    self.conv.editor.file_operation.as_ref(),
                    Some(FileOperation::NewFile(parent) | FileOperation::NewFolder(parent))
                        if parent == path
                )
        } else {
            self.conv.explorer.expanded.contains(path)
        };
        let (chevron, icon) = explorer_folder_icons(expanded);
        let color = explorer_entry_color(c_text(), entry.git_ignored);
        if self.explorer_is_renaming(path) {
            self.render_inline_explorer_field(ui, rect, indent, Some(chevron), (icon, color));
        } else {
            let response = ui.interact(
                rect,
                ui.id().with(("explorer_folder", path)),
                egui::Sense::click(),
            );
            if ui.is_rect_visible(rect) {
                let name = if chain.len() == 1 {
                    std::borrow::Cow::Borrowed(entry.name.as_str())
                } else {
                    let parent = entry.path.parent().unwrap_or(tree.root);
                    path.strip_prefix(parent).unwrap_or(path).to_string_lossy()
                };
                paint_explorer_row(ui, rect, response.hovered(), false);
                paint_explorer_entry(
                    ui,
                    rect,
                    indent,
                    Some(chevron),
                    icon,
                    color,
                    &name,
                    self.git_status_for_directory(tree.root, path),
                );
            }
            if response.clicked() && tree.filtered.is_none() {
                if expanded {
                    // Retain nested expansion so opening this row restores its compact chain.
                    self.conv.explorer.expanded.remove(&entry.path);
                } else {
                    self.conv.explorer.expanded.insert(entry.path.clone());
                }
            }
            response
                .on_hover_ui(|ui| {
                    ui.label(super::support::display_path(tree.root, path));
                })
                .context_menu(|ui| self.render_path_context_menu(ui, path, true));
        }
        expanded.then(|| path.clone())
    }

    fn render_explorer_file(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        entry: &ExplorerEntry,
        indent: f32,
        rect: egui::Rect,
    ) {
        let path = &entry.path;
        if self.explorer_is_renaming(path) {
            let (icon, color) = file_icon(path);
            self.render_inline_explorer_field(ui, rect, indent, None, (icon, color));
            return;
        }
        let response = ui.interact(
            rect,
            ui.id().with(("explorer_file", path)),
            egui::Sense::click(),
        );
        // Keep the Explorer selection on the committed tab during a file-picker preview.
        let selected_index = if self.conv.editor.file_picker_open {
            self.conv.editor.file_picker_previous_active
        } else {
            self.conv.editor.active
        };
        let selected = selected_index
            .and_then(|index| self.conv.editor.documents.get(index))
            .is_some_and(|document| document.path == *path);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                &entry.name,
            )
        });
        if ui.is_rect_visible(rect) {
            let (icon, color) = file_icon(path);
            paint_explorer_row(ui, rect, response.hovered(), selected);
            let color = if selected {
                crate::theme::blend_color(color, c_text_strong(), 0.28)
            } else {
                color
            };
            paint_explorer_entry(
                ui,
                rect,
                indent,
                None,
                icon,
                explorer_entry_color(color, entry.git_ignored),
                &entry.name,
                self.git_status_for_path(root, path),
            );
        }
        if self.conv.editor.explorer_reveal_pending.as_deref() == Some(path.as_path()) {
            response.scroll_to_me(Some(Align::Center));
            self.conv.editor.explorer_reveal_pending = None;
        }
        let response = response.on_hover_ui(|ui| {
            ui.label(super::support::display_path(root, path));
        });
        // A single click opens a preview tab, which the next single click replaces; a double
        // click keeps it; an ⌥-click previews it in the other group.
        if response.double_clicked() {
            self.open_editor_file(path.clone());
            self.conv.editor.focus_editor_next_frame = true;
        } else if response.clicked() {
            if ui.input(|i| i.modifiers.alt) {
                self.preview_editor_file_beside(path.clone());
            } else {
                self.preview_editor_file(path.clone());
            }
            self.conv.editor.focus_editor_next_frame = true;
        }
        response.context_menu(|ui| self.render_path_context_menu(ui, path, false));
    }

    fn explorer_is_renaming(&self, path: &Path) -> bool {
        matches!(
            self.conv.editor.file_operation.as_ref(),
            Some(FileOperation::Rename(target)) if target == path
        )
    }

    fn render_inline_explorer_field(
        &mut self,
        ui: &mut Ui,
        rect: egui::Rect,
        indent: f32,
        chevron: Option<&str>,
        (icon, color): (&str, egui::Color32),
    ) {
        if self.conv.editor.focus_file_operation_next_frame && !ui.clip_rect().contains_rect(rect) {
            ui.scroll_to_rect(rect, Some(Align::Center));
        }
        let painter = ui.painter_at(rect);
        let x = paint_explorer_entry_icons(
            &painter,
            rect,
            indent.min((rect.width() - 84.0).max(0.0)),
            chevron,
            icon,
            color,
        );
        let field_rect = egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2(rect.right() - 8.0, rect.bottom()),
        );
        let mut field = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(field_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        field.set_clip_rect(ui.clip_rect().intersect(rect));
        self.render_inline_file_operation(&mut field, (field_rect.width() - 12.0).max(0.0));
    }

    fn git_status_for_directory(&self, root: &Path, directory: &Path) -> Option<char> {
        let relative = directory
            .strip_prefix(root)
            .ok()?
            .to_string_lossy()
            .replace('\\', "/");
        let prefix = format!("{relative}/");
        self.conv
            .git
            .unstaged
            .iter()
            .chain(self.conv.git.staged.iter())
            .find(|entry| entry.path.starts_with(&prefix))
            .map(|entry| entry.status)
    }

    fn git_status_for_path(&self, root: &Path, path: &Path) -> Option<char> {
        let relative = path
            .strip_prefix(root)
            .ok()?
            .to_string_lossy()
            .replace('\\', "/");
        self.conv
            .git
            .unstaged
            .iter()
            .chain(self.conv.git.staged.iter())
            .find(|entry| entry.path == relative)
            .map(|entry| entry.status)
    }

    fn render_root_context_menu(&mut self, ui: &mut Ui, root: &Path) {
        ui.set_min_width(210.0);
        if ui.button("New file").clicked() {
            self.start_file_operation(FileOperation::NewFile(root.to_path_buf()));
            ui.close();
        }
        if ui.button("Rename…").clicked() {
            self.start_file_operation(FileOperation::Rename(root.to_path_buf()));
            ui.close();
        }
        if ui.button("Open folder…").clicked() {
            self.open_workspace_folder();
            ui.close();
        }
        if ui.button("Copy path").clicked() {
            ui.ctx().copy_text(root.display().to_string());
            chrome::show_toast(ui.ctx(), "Path copied");
            ui.close();
        }
        ui.separator();
        if ui.button("New folder…").clicked() {
            self.start_file_operation(FileOperation::NewFolder(root.to_path_buf()));
            ui.close();
        }
        if ui.button("Find in folder…").clicked() {
            self.show_project_search_in(root);
            ui.close();
        }
        if ui.button("Open global scratchpad").clicked() {
            self.open_scratchpad();
            ui.close();
        }
    }

    fn render_path_context_menu(&mut self, ui: &mut Ui, path: &Path, directory: bool) {
        ui.set_min_width(if directory { 210.0 } else { 170.0 });
        if directory {
            if ui.button("New file").clicked() {
                self.start_file_operation(FileOperation::NewFile(path.to_path_buf()));
                ui.close();
            }
            if ui.button("Rename…").clicked() {
                self.start_file_operation(FileOperation::Rename(path.to_path_buf()));
                ui.close();
            }
            if ui.button("Open folder…").clicked() {
                crate::os_open::open_path(path);
                ui.close();
            }
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(path.display().to_string());
                chrome::show_toast(ui.ctx(), "Path copied");
                ui.close();
            }
            if ui.button(add_to_chat_label(false)).clicked() {
                self.add_to_chat(ui.ctx(), self.file_content(path));
                ui.close();
            }
            ui.separator();
            if ui.button("New folder…").clicked() {
                self.start_file_operation(FileOperation::NewFolder(path.to_path_buf()));
                ui.close();
            }
            if ui.button("Find in folder…").clicked() {
                self.show_project_search_in(path);
                ui.close();
            }
            ui.separator();
            if ui
                .button(RichText::new("Delete folder…").color(c_danger()))
                .clicked()
            {
                self.start_file_operation(FileOperation::DeleteFolder(path.to_path_buf()));
                ui.close();
            }
        } else {
            if ui.button("Rename…").clicked() {
                self.start_file_operation(FileOperation::Rename(path.to_path_buf()));
                ui.close();
            }
            if ui.button(crate::os_open::reveal_label()).clicked() {
                crate::os_open::reveal_path(path);
                ui.close();
            }
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(path.display().to_string());
                chrome::show_toast(ui.ctx(), "Path copied");
                ui.close();
            }
            if ui.button(add_to_chat_label(false)).clicked() {
                self.add_to_chat(ui.ctx(), self.file_content(path));
                ui.close();
            }
            ui.separator();
            if ui
                .button(RichText::new("Delete file…").color(c_danger()))
                .clicked()
            {
                self.start_file_operation(FileOperation::Delete(path.to_path_buf()));
                ui.close();
            }
        }
    }
}

fn explorer_entry_color(color: egui::Color32, git_ignored: bool) -> egui::Color32 {
    if git_ignored {
        crate::theme::blend_color(color, c_bg_sidebar(), 0.48)
    } else {
        color
    }
}

fn explorer_folder_icons(expanded: bool) -> (&'static str, &'static str) {
    if expanded {
        (ICON_ANGLE_DOWN, ICON_FOLDER_OPEN)
    } else {
        (ICON_CHEVRON_RIGHT, ICON_FOLDER)
    }
}

fn paint_explorer_row(ui: &Ui, rect: egui::Rect, hovered: bool, selected: bool) {
    let fill = if selected {
        c_row_active()
    } else if hovered {
        c_row_hover()
    } else {
        egui::Color32::TRANSPARENT
    };
    if fill != egui::Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(RADIUS_ROW), fill);
    }
}

/// Paint one tree row's chevron, icon, name and Git status letter straight into `rect`.
///
/// Rows are painted rather than laid out: a long file name in a child layout used to grow
/// the parent's region, widening every row below it, so their highlights ran past the
/// sidebar edge and their status letters were pushed out of view.
#[allow(clippy::too_many_arguments)]
fn paint_explorer_entry(
    ui: &Ui,
    rect: egui::Rect,
    indent: f32,
    chevron: Option<&str>,
    icon: &str,
    color: egui::Color32,
    name: &str,
    git_status: Option<char>,
) {
    // Keep the status letter clear of the floating scrollbar painted over the right edge.
    const SCROLLBAR_GAP: f32 = 10.0;
    let painter = ui.painter_at(rect);
    let center_y = rect.center().y;
    let x = paint_explorer_entry_icons(&painter, rect, indent, chevron, icon, color);

    let mut name_right = rect.right() - 4.0;
    if let Some(status) = git_status {
        let status_rect = painter.text(
            egui::pos2(rect.right() - SCROLLBAR_GAP - 4.0, center_y),
            egui::Align2::RIGHT_CENTER,
            status,
            egui::FontId::monospace(FS_TINY),
            git_status_color(status),
        );
        name_right = status_rect.left() - 6.0;
    }

    let mut job = egui::text::LayoutJob::single_section(
        name.to_owned(),
        egui::TextFormat::simple(egui::FontId::proportional(FS_SMALL), color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((name_right - x).max(0.0));
    let galley = painter.layout_job(job);
    painter.galley(
        egui::pos2(x, center_y - galley.size().y * 0.5),
        galley,
        color,
    );
}

fn paint_explorer_entry_icons(
    painter: &egui::Painter,
    rect: egui::Rect,
    indent: f32,
    chevron: Option<&str>,
    icon: &str,
    color: egui::Color32,
) -> f32 {
    // Files reserve the same chevron slot so their icons align with folders' icons.
    const CHEVRON_W: f32 = 14.0;
    let x = rect.left() + 4.0 + indent;
    let center_y = rect.center().y;
    if let Some(chevron) = chevron {
        painter.text(
            egui::pos2(x + CHEVRON_W * 0.5, center_y),
            egui::Align2::CENTER_CENTER,
            chevron,
            egui::FontId::new(FS_TINY, icon_font()),
            c_text_faint(),
        );
    }
    let bounds = painter.text(
        egui::pos2(x + CHEVRON_W + 2.0, center_y),
        egui::Align2::LEFT_CENTER,
        icon,
        egui::FontId::new(FS_SMALL, icon_font()),
        color,
    );
    bounds.right() + 5.0
}

pub(crate) fn git_status_color(status: char) -> egui::Color32 {
    match status {
        '?' | 'A' => c_success(),
        'D' => c_danger(),
        'U' => c_error_fg(),
        'R' | 'C' => c_accent(),
        _ => c_warning_fg(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new() -> Self {
            Self(crate::fsutil::unique_temp_path(
                &std::env::temp_dir(),
                "oxi-explorer",
                "d",
            ))
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn entry(path: &str, is_dir: bool) -> ExplorerEntry {
        let path = PathBuf::from(path);
        ExplorerEntry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path,
            is_dir,
            git_ignored: false,
        }
    }

    #[test]
    fn compact_folders_end_at_a_branch_or_file() {
        let dirs: HashMap<_, Rc<[_]>> = HashMap::from([
            (Path::new("a"), vec![entry("a/b", true)].into()),
            (Path::new("a/b"), vec![entry("a/b/c", true)].into()),
            (
                Path::new("a/b/c"),
                vec![entry("a/b/c/main.rs", false)].into(),
            ),
            (
                Path::new("x"),
                vec![entry("x/y", true), entry("x/z", true)].into(),
            ),
            (Path::new("empty"), Vec::new().into()),
        ]);
        let listing = |path: &Path| dirs.get(path).cloned();
        let full = compact_folder_chain(Path::new("a"), None, |_| true, listing);
        assert_eq!(full, [Path::new("a"), Path::new("a/b"), Path::new("a/b/c")]);
        for start in ["x", "empty", "missing"] {
            assert_eq!(
                compact_folder_chain(Path::new(start), None, |_| true, listing),
                [Path::new(start)]
            );
        }
    }

    #[test]
    fn compact_folders_keep_an_operation_target_on_its_own_row() {
        let listing = |path: &Path| match path.to_str()? {
            "a" => Some(vec![entry("a/b", true)].into()),
            "a/b" => Some(vec![entry("a/b/c", true)].into()),
            _ => None,
        };
        assert_eq!(
            compact_folder_chain(Path::new("a"), Some(Path::new("a/b")), |_| true, listing),
            [Path::new("a")]
        );
        assert_eq!(
            compact_folder_chain(Path::new("a/b"), Some(Path::new("a/b")), |_| true, listing),
            [Path::new("a/b")]
        );
        assert_eq!(
            compact_folder_chain(
                Path::new("a"),
                Some(Path::new("elsewhere")),
                |_| true,
                listing
            )
            .len(),
            3
        );
    }

    #[test]
    fn rendering_a_parent_listing_does_not_read_collapsed_folders() {
        let root = TestRoot::new();
        let expanded = root.0.join("src");
        let collapsed_child = expanded.join("nested");
        let collapsed_sibling = root.0.join("target");
        std::fs::create_dir_all(&collapsed_child).unwrap();
        std::fs::create_dir_all(&collapsed_sibling).unwrap();
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.explorer.expanded.insert(expanded.clone());
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx, "dark");
        let ignored = GitIgnore::load(&root.0);
        let tree = ExplorerTree {
            root: &root.0,
            ignored: &ignored,
            indent_step: 14.0,
            filtered: None,
        };
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_explorer_directory(ui, &tree, &root.0, 1);
        });
        let cached = &app.conv.explorer.cache.dirs;
        assert!(cached.contains_key(&root.0));
        assert!(cached.contains_key(&expanded));
        assert!(!cached.contains_key(&collapsed_child));
        assert!(!cached.contains_key(&collapsed_sibling));
    }

    #[test]
    fn filter_keeps_ancestors_and_matches_relative_paths_case_insensitively() {
        let index = FilterIndex {
            entries: vec![
                entry("workspace/Src", true),
                entry("workspace/Tests", true),
                entry("workspace/Src/App", true),
                entry("workspace/Tests/Main.rs", false),
                entry("workspace/Src/App/Main.rs", false),
                entry("workspace/Src/App/notes.md", false),
            ],
            truncated: false,
        };
        let root = Path::new("workspace");
        let tree = index.matching_tree(root, "main.rs");
        assert_eq!(tree.children[root].len(), 2);
        assert_eq!(tree.children[Path::new("workspace/Src")][0].name, "App");
        assert_eq!(tree.children[Path::new("workspace/Src/App")].len(), 1);
        let tree = index.matching_tree(root, "app/main");
        assert_eq!(tree.children[root].len(), 1);
        assert_eq!(tree.children[root][0].name, "Src");
        assert!(index.matching_tree(root, "no match").children.is_empty());
    }

    #[test]
    fn explorer_inline_create_and_rename_commit_with_enter_and_cancel_with_escape() {
        let root = TestRoot::new();
        let folder = root.0.join("a/b/c");
        std::fs::create_dir_all(&folder).unwrap();
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.active_workspace_mut().root_path = root.0.display().to_string();
        app.conv.explorer.filter = "no match".into();
        app.conv.explorer.filter_open = true;
        if app.conv.right_sidebar.open {
            app.toggle_right_sidebar();
        }
        app.start_file_operation(FileOperation::NewFile(folder.clone()));
        assert!(app.conv.explorer.filter.is_empty());
        assert!(!app.conv.explorer.filter_open);
        assert!(
            app.explorer_shown(crate::app::right_sidebar::ExplorerView::Files),
            "the inline field shows in the right sidebar's Explorer"
        );
        let mut theme_ready = false;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(300.0, 400.0))
            .build_ui_state(
                |ui, app| {
                    if !theme_ready {
                        crate::theme::apply_theme(ui.ctx(), "dark");
                        theme_ready = true;
                        return;
                    }
                    app.render_right_sidebar(ui);
                },
                app,
            );
        harness.run_steps(3);
        assert!(harness.state().conv.explorer.expanded.contains(&folder));
        harness.event(egui::Event::Text("created.rs".into()));
        harness.run_steps(1);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
        let created = folder.join("created.rs");
        assert!(created.is_file());

        harness
            .state_mut()
            .start_file_operation(FileOperation::Rename(created.clone()));
        harness.run_steps(2);
        harness.event(egui::Event::Text("renamed.rs".into()));
        harness.run_steps(1);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
        assert!(!created.exists());
        assert!(folder.join("renamed.rs").is_file());

        harness
            .state_mut()
            .start_file_operation(FileOperation::NewFolder(folder.clone()));
        harness.run_steps(2);
        harness.event(egui::Event::Text("discarded".into()));
        harness.run_steps(1);
        harness.key_press(egui::Key::Escape);
        harness.run_steps(2);
        assert!(harness.state().conv.editor.file_operation.is_none());
        assert!(!folder.join("discarded").exists());
        harness.state_mut().toggle_right_sidebar();
    }
}
