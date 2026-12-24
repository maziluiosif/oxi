//! Find in Files (Cmd/Ctrl+Shift+F) and Find References (Shift+F12), shown under the right
//! sidebar Explorer's Search.
//!
//! Searches run on a worker that walks the workspace like ripgrep (honouring `.gitignore`) and
//! streams each file's hits back, so the first results appear while a large tree is still being
//! read. Unsaved editor buffers are searched instead of their files on disk. A newer search
//! cancels the one still running.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::{
    self, Align, FontId, Layout, Margin, Rect, Response, RichText, ScrollArea, Sense, TextEdit, Ui,
};

use crate::theme::*;
use crate::ui::find_bar::{ToggleLabel, toggle_button};

use super::super::OxiApp;
use super::super::right_sidebar::ExplorerView;
use super::editor_logic::char_index_to_byte;
use super::{FindOptions, file_icon, find_matches};

pub(crate) const SEARCH_FIELD_ID: &str = "project_search_query";
/// egui temp-data key the editor's context menu sets to run Find References next frame.
pub(crate) const FIND_REFERENCES_REQUEST: &str = "find_references_request";
const REPLACE_FIELD_ID: &str = "project_search_replace";
const INCLUDE_FIELD_ID: &str = "project_search_include";
const EXCLUDE_FIELD_ID: &str = "project_search_exclude";
const RESULTS_FOCUS_ID: &str = "project_search_results_focus";
/// Pause after the last keystroke before searching, so typing a word runs one search, not five.
const DEBOUNCE: Duration = Duration::from_millis(180);
/// Hits kept across the workspace; a one-letter query would otherwise list the whole tree.
const MAX_HITS: usize = 10_000;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Characters of a long line shown before the match in a result row.
const PREVIEW_LEAD: usize = 40;
const PREVIEW_MAX: usize = 240;
const ROW_H: f32 = SIDEBAR_ROW_H;

/// One hit: where it is in the file and how its row shows it.
pub(crate) struct LineHit {
    pub range: Range<usize>,
    /// 1-based.
    pub line: usize,
    pub preview: String,
    /// The match within `preview`.
    pub highlight: Range<usize>,
}

pub(crate) struct FileHits {
    pub path: PathBuf,
    pub display: String,
    pub hits: Vec<LineHit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchRow {
    File(usize),
    Hit(usize, usize),
}

struct SearchJump {
    path: PathBuf,
    range: Range<usize>,
    line: usize,
}

fn visible_search_rows(files: &[FileHits], collapsed: &HashSet<PathBuf>) -> Vec<SearchRow> {
    let mut rows = Vec::new();
    for (file_index, file) in files.iter().enumerate() {
        rows.push(SearchRow::File(file_index));
        if !collapsed.contains(&file.path) {
            rows.extend(
                (0..file.hits.len()).map(|hit_index| SearchRow::Hit(file_index, hit_index)),
            );
        }
    }
    rows
}

fn step_search_row(selected: Option<usize>, len: usize, forward: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match (selected, forward) {
        (None, true) => 0,
        (None, false) => last,
        (Some(row), true) => row.saturating_add(1).min(last),
        (Some(row), false) => row.min(last).saturating_sub(1),
    })
}

/// Take result navigation before a focused search field handles the same keys.
fn take_search_navigation(ui: &Ui, mut has_selection: bool) -> Vec<egui::Key> {
    let mut keys = Vec::new();
    ui.input_mut(|input| {
        input.events.retain(|event| {
            let egui::Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = event
            else {
                return true;
            };
            if !modifiers.is_none() {
                return true;
            }
            match key {
                egui::Key::ArrowDown | egui::Key::ArrowUp => has_selection = true,
                egui::Key::Enter if has_selection => {
                    if *repeat {
                        return false;
                    }
                }
                _ => return true,
            }
            keys.push(*key);
            false
        });
    });
    if keys
        .iter()
        .any(|key| matches!(key, egui::Key::ArrowDown | egui::Key::ArrowUp))
    {
        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    }
    keys
}

enum SearchMsg {
    File(FileHits),
    Done { truncated: bool },
}

/// What the result list currently shows.
#[derive(Clone, PartialEq)]
enum ResultsKind {
    Text,
    /// Find References for this identifier.
    References(String),
}

struct RunningSearch {
    receiver: Receiver<SearchMsg>,
    cancel: Arc<AtomicBool>,
}

impl Drop for RunningSearch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Inputs a text search depends on; a change re-runs the search.
#[derive(Clone, PartialEq)]
struct SearchKey {
    root: String,
    query: String,
    options: FindOptions,
    include: String,
    exclude: String,
}

#[derive(Default)]
pub(crate) struct ProjectSearchState {
    pub query: String,
    pub replacement: String,
    /// Comma-separated globs (`*.rs, src/**`) limiting which files are searched.
    pub include: String,
    /// Comma-separated globs or path substrings for files to skip.
    pub exclude: String,
    pub options: FindOptions,
    pub replace_open: bool,
    pub focus_query: bool,
    /// Set when the query or options changed; the search starts once typing pauses.
    edited_at: Option<Instant>,
    searched: Option<SearchKey>,
    running: Option<RunningSearch>,
    kind: Option<ResultsKind>,
    files: Vec<FileHits>,
    total: usize,
    truncated: bool,
    error: Option<String>,
    collapsed: HashSet<PathBuf>,
    selected_row: Option<usize>,
    scroll_to_selected: bool,
    focus_results: bool,
    pending_remote_hit: Option<(String, SearchJump)>,
    /// Outcome of the last Replace All, shown under the fields.
    notice: Option<String>,
}

impl ProjectSearchState {
    fn clear_results(&mut self) {
        self.running = None;
        self.files.clear();
        self.total = 0;
        self.truncated = false;
        self.error = None;
        self.collapsed.clear();
        self.clear_selection();
    }

    fn clear_selection(&mut self) {
        self.selected_row = None;
        self.scroll_to_selected = false;
    }

    fn toggle_file(&mut self, index: usize) {
        let path = &self.files[index].path;
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.clone());
        }
    }

    fn jump_to_hit(&self, file: usize, hit: usize) -> SearchJump {
        let file = &self.files[file];
        let hit = &file.hits[hit];
        SearchJump {
            path: file.path.clone(),
            range: hit.range.clone(),
            line: hit.line,
        }
    }

    pub(crate) fn total_hits(&self) -> (usize, usize) {
        (self.total, self.files.len())
    }

    /// Adopt hits streamed by the worker since the last frame.
    fn drain(&mut self) -> bool {
        let Some(running) = &self.running else {
            return false;
        };
        let mut changed = false;
        loop {
            match running.receiver.try_recv() {
                Ok(SearchMsg::File(file)) => {
                    self.total += file.hits.len();
                    self.files.push(file);
                    changed = true;
                }
                Ok(SearchMsg::Done { truncated }) => {
                    self.truncated = truncated;
                    self.running = None;
                    return true;
                }
                Err(TryRecvError::Empty) => return changed,
                Err(TryRecvError::Disconnected) => {
                    self.running = None;
                    return true;
                }
            }
        }
    }
}

/// Files under `root` worth searching: `.gitignore`d trees and `.git` are skipped, hidden
/// project folders such as `.github` are kept.
fn walk_files(root: &Path) -> impl Iterator<Item = PathBuf> {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(|entry| entry.file_name() != ".git")
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(ignore::DirEntry::into_path)
}

/// UTF-8 text of `path`, unless it is large or binary.
fn read_text(path: &Path) -> Option<String> {
    if crate::vfs::metadata(path).ok()?.len > MAX_FILE_BYTES {
        return None;
    }
    let bytes = crate::vfs::read(path).ok()?;
    if memchr::memchr(0, &bytes).is_some() {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn include_filter(include: &str) -> impl Fn(&str) -> bool + use<> {
    path_filter(include, true)
}

fn exclude_filter(exclude: &str) -> impl Fn(&str) -> bool + use<> {
    path_filter(exclude, false)
}

/// A pattern without a glob character matches as a path substring.
fn path_filter(input: &str, match_empty: bool) -> impl Fn(&str) -> bool + use<> {
    let patterns: Vec<Result<glob::Pattern, String>> = input
        .split(',')
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .map(|pattern| {
            if pattern.contains(['*', '?', '[']) {
                glob::Pattern::new(pattern).map_err(|_| pattern.to_owned())
            } else {
                Err(pattern.to_owned())
            }
        })
        .collect();
    move |display: &str| {
        (match_empty && patterns.is_empty())
            || patterns.iter().any(|pattern| match pattern {
                Ok(glob) => {
                    glob.matches(display)
                        || display
                            .rsplit('/')
                            .next()
                            .is_some_and(|name| glob.matches(name))
                }
                Err(text) => display.contains(text.as_str()),
            })
    }
}

/// Rows for `ranges` (sorted) in `content`: line numbers and a preview cropped around the match.
pub(crate) fn line_hits(content: &str, ranges: &[Range<usize>]) -> Vec<LineHit> {
    let mut hits = Vec::with_capacity(ranges.len());
    let mut line = 1;
    let mut counted_to = 0;
    for range in ranges {
        line += memchr::memchr_iter(b'\n', &content.as_bytes()[counted_to..range.start]).count();
        counted_to = range.start;
        let line_start = content[..range.start].rfind('\n').map_or(0, |at| at + 1);
        let line_end = content[range.start..]
            .find('\n')
            .map_or(content.len(), |at| range.start + at);
        let line_text = content[line_start..line_end].trim_end_matches('\r');
        let match_end = range.end.min(line_start + line_text.len());
        // Leading indentation is noise in a narrow sidebar; long lines start near the match.
        let mut start = line_start + (line_text.len() - line_text.trim_start().len());
        start = start.min(range.start);
        let mut prefix = "";
        if range.start - start > PREVIEW_LEAD {
            start = range.start - PREVIEW_LEAD;
            while !content.is_char_boundary(start) {
                start += 1;
            }
            prefix = "…";
        }
        let mut end = (line_start + line_text.len()).max(match_end);
        if end - start > PREVIEW_MAX {
            end = (start + PREVIEW_MAX).max(match_end);
            while !content.is_char_boundary(end) {
                end += 1;
            }
        }
        let preview = format!("{prefix}{}", &content[start..end]);
        let highlight_start = prefix.len() + range.start - start;
        hits.push(LineHit {
            range: range.clone(),
            line,
            highlight: highlight_start..highlight_start + (match_end - range.start),
            preview,
        });
    }
    hits
}

fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Search every file under `root` (open buffers in `overrides` win over disk) on this thread.
fn run_text_search(
    root: &Path,
    key: &SearchKey,
    overrides: &HashMap<PathBuf, String>,
    cancel: &AtomicBool,
    sender: &Sender<SearchMsg>,
) {
    if crate::vfs::is_remote(root) {
        remote_text_search(root, key, cancel, sender);
        return;
    }
    let included = include_filter(&key.include);
    let excluded = exclude_filter(&key.exclude);
    let mut found = 0;
    for path in walk_files(root) {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let display = display_path(root, &path);
        if !included(&display) || excluded(&display) {
            continue;
        }
        let content = match overrides.get(&path) {
            Some(text) => text.clone(),
            None => match read_text(&path) {
                Some(text) => text,
                None => continue,
            },
        };
        let mut ranges = find_matches(&content, &key.query, key.options).ranges;
        if ranges.is_empty() {
            continue;
        }
        let truncated = found + ranges.len() >= MAX_HITS;
        ranges.truncate(MAX_HITS - found);
        found += ranges.len();
        let hits = line_hits(&content, &ranges);
        if sender
            .send(SearchMsg::File(FileHits {
                path,
                display,
                hits,
            }))
            .is_err()
        {
            return;
        }
        if truncated {
            let _ = sender.send(SearchMsg::Done { truncated: true });
            return;
        }
    }
    let _ = sender.send(SearchMsg::Done { truncated: false });
}

/// `fs.search` on a server: run the search on its files and return every hit at once.
pub(crate) fn search_json(root: &Path, params: &serde_json::Value) -> serde_json::Value {
    let key = SearchKey {
        root: root.to_string_lossy().to_string(),
        query: params["query"].as_str().unwrap_or_default().to_string(),
        options: FindOptions {
            regex: params["regex"].as_bool().unwrap_or(false),
            case_sensitive: params["case_sensitive"].as_bool().unwrap_or(false),
            whole_word: params["whole_word"].as_bool().unwrap_or(false),
        },
        include: params["include"].as_str().unwrap_or_default().to_string(),
        exclude: params["exclude"].as_str().unwrap_or_default().to_string(),
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    run_text_search(
        root,
        &key,
        &HashMap::new(),
        &AtomicBool::new(false),
        &sender,
    );
    drop(sender);
    let mut files = Vec::new();
    let mut truncated = false;
    for message in receiver {
        match message {
            SearchMsg::File(file) => files.push(serde_json::json!({
                "display": file.display,
                "hits": file.hits.iter().map(|hit| serde_json::json!([
                    hit.range.start, hit.range.end, hit.line,
                    hit.highlight.start, hit.highlight.end, hit.preview,
                ])).collect::<Vec<_>>(),
            })),
            SearchMsg::Done { truncated: t } => truncated = t,
        }
    }
    serde_json::json!({"files": files, "truncated": truncated})
}

/// A search of a remote workspace, run by its server.
fn remote_text_search(
    root: &Path,
    key: &SearchKey,
    cancel: &AtomicBool,
    sender: &Sender<SearchMsg>,
) {
    let Some((host, path)) = crate::remote::split(&key.root) else {
        return;
    };
    let params = serde_json::json!({
        "root": path,
        "query": key.query,
        "regex": key.options.regex,
        "case_sensitive": key.options.case_sensitive,
        "whole_word": key.options.whole_word,
        "include": key.include,
        "exclude": key.exclude,
    });
    let result = crate::remote::client::call(host, "fs.search", params, Duration::from_secs(60));
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(result) = result else {
        let _ = sender.send(SearchMsg::Done { truncated: false });
        return;
    };
    let number = |v: &serde_json::Value| v.as_u64().unwrap_or(0) as usize;
    let excluded = exclude_filter(&key.exclude);
    for file in result["files"].as_array().into_iter().flatten() {
        let display = file["display"].as_str().unwrap_or_default().to_string();
        // Older workspace servers may ignore the exclude parameter.
        if excluded(&display) {
            continue;
        }
        let hits = file["hits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|hit| LineHit {
                range: number(&hit[0])..number(&hit[1]),
                line: number(&hit[2]),
                highlight: number(&hit[3])..number(&hit[4]),
                preview: hit[5].as_str().unwrap_or_default().to_string(),
            })
            .collect();
        let path = root.join(&display);
        if sender
            .send(SearchMsg::File(FileHits {
                path,
                display,
                hits,
            }))
            .is_err()
        {
            return;
        }
    }
    let _ = sender.send(SearchMsg::Done {
        truncated: result["truncated"].as_bool() == Some(true),
    });
}

fn spawn_search(
    ctx: &egui::Context,
    work: impl FnOnce(&AtomicBool, &Sender<SearchMsg>) + Send + 'static,
) -> RunningSearch {
    let (sender, receiver) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new()
        .name("oxi-project-search".into())
        .spawn(move || {
            work(&worker_cancel, &sender);
            ctx.request_repaint();
        });
    RunningSearch { receiver, cancel }
}

impl OxiApp {
    fn canonical_workspace_root(&self) -> PathBuf {
        let root = &self.active_workspace().root_path;
        crate::vfs::canonicalize(Path::new(root)).unwrap_or_else(|_| PathBuf::from(root))
    }

    /// Unsaved editor buffers by path, searched instead of their files on disk.
    fn dirty_buffers(&self) -> HashMap<PathBuf, String> {
        self.conv
            .editor
            .documents
            .iter()
            .filter(|document| document.media.is_none() && document.is_dirty())
            .map(|document| (document.path.clone(), document.content.clone()))
            .collect()
    }

    /// Show Explorer's Search with the query focused (⌘⇧F); a short single-line editor
    /// selection becomes the query.
    pub(crate) fn show_project_search(&mut self) {
        if let Some(pane) = self.followed_pane()
            && let Some(selected) = self.conv.editor.single_line_selection(&pane)
        {
            self.conv.project_search.query = selected;
            self.conv.project_search.edited_at = Some(Instant::now() - DEBOUNCE);
        }
        self.show_explorer(ExplorerView::Search);
        self.conv.project_search.focus_query = true;
    }

    /// Open Project Search scoped to `folder` inside the active workspace (or whole workspace if
    /// `folder` is the workspace root).
    pub(crate) fn show_project_search_in(&mut self, folder: &Path) {
        let root = PathBuf::from(&self.active_workspace().root_path);
        let include = folder
            .strip_prefix(&root)
            .ok()
            .filter(|rel| !rel.as_os_str().is_empty())
            .map(|rel| format!("{}/**", rel.to_string_lossy().replace('\\', "/")))
            .unwrap_or_default();
        self.conv.project_search.include = include;
        self.conv.project_search.kind = None;
        self.conv.project_search.searched = None;
        self.show_project_search();
    }

    /// Find References (Shift+F12) for the identifier at the editor caret.
    pub(crate) fn find_references_at_caret(&mut self, ctx: &egui::Context) {
        let Some(document) = self.conv.editor.active_document() else {
            return;
        };
        let Some(language) = crate::code_nav::language_for_path(&document.path) else {
            return;
        };
        let cursor = char_index_to_byte(
            &document.content,
            self.conv.editor.followed.navigation_cursor_char,
        );
        let Some(target) = crate::code_nav::reference_target(language, &document.content, cursor)
        else {
            self.conv.editor.error = Some("No identifier at the caret.".into());
            return;
        };
        let root = self.canonical_workspace_root();
        let current_path = document.path.clone();
        let current_source = document.content.clone();
        let mut overrides = self.dirty_buffers();
        overrides.insert(current_path.clone(), current_source);

        let search = &mut self.conv.project_search;
        search.clear_results();
        search.searched = None;
        search.edited_at = None;
        search.notice = None;
        search.kind = Some(ResultsKind::References(target.name.clone()));
        search.focus_results = true;
        search.running = Some(spawn_search(ctx, move |cancel, sender| {
            let emit = |path: PathBuf, content: &str, ranges: Vec<Range<usize>>| {
                if ranges.is_empty() {
                    return true;
                }
                let hits = line_hits(content, &ranges);
                let display = display_path(&root, &path);
                sender
                    .send(SearchMsg::File(FileHits {
                        path,
                        display,
                        hits,
                    }))
                    .is_ok()
            };
            let current = &overrides[&current_path];
            if let Some(scope) = &target.local_scope {
                let ranges = crate::code_nav::reference_ranges(language, current, &target.name)
                    .into_iter()
                    .filter(|range| scope.contains(&range.start))
                    .collect();
                emit(current_path, current, ranges);
                let _ = sender.send(SearchMsg::Done { truncated: false });
                return;
            }
            // The current file first, then the rest of the language family's files.
            let ranges = crate::code_nav::reference_ranges(language, current, &target.name);
            if !emit(current_path.clone(), current, ranges) {
                return;
            }
            for path in walk_files(&root) {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if path == current_path {
                    continue;
                }
                let Some(other) = crate::code_nav::language_for_path(&path) else {
                    continue;
                };
                if !crate::code_nav::same_family(language, other) {
                    continue;
                }
                let content = match overrides.get(&path) {
                    Some(text) => text.clone(),
                    None => match read_text(&path) {
                        Some(text) => text,
                        None => continue,
                    },
                };
                if !content.contains(target.name.as_str()) {
                    continue;
                }
                let ranges = crate::code_nav::reference_ranges(other, &content, &target.name);
                if !emit(path, &content, ranges) {
                    return;
                }
            }
            let _ = sender.send(SearchMsg::Done { truncated: false });
        }));
        self.show_explorer(ExplorerView::Search);
    }

    /// Start the text search once typing pauses, and pull in streamed results.
    fn update_project_search(&mut self, ctx: &egui::Context) {
        if self.conv.project_search.drain() {
            ctx.request_repaint();
        }
        if self.conv.project_search.running.is_some() {
            // Show streamed hits as they arrive; the worker wakes the UI once more when done.
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        let root = self.active_workspace().root_path.clone();
        let search = &self.conv.project_search;
        if search
            .kind
            .as_ref()
            .is_some_and(|kind| *kind != ResultsKind::Text)
        {
            return;
        }
        let key = SearchKey {
            root,
            query: search.query.clone(),
            options: search.options,
            include: search.include.clone(),
            exclude: search.exclude.clone(),
        };
        if search.searched.as_ref() == Some(&key) {
            return;
        }
        if let Some(edited_at) = search.edited_at
            && edited_at.elapsed() < DEBOUNCE
        {
            ctx.request_repaint_after(DEBOUNCE - edited_at.elapsed());
            return;
        }
        let overrides = self.dirty_buffers();
        let root = self.canonical_workspace_root();
        let search = &mut self.conv.project_search;
        search.clear_results();
        search.searched = Some(key.clone());
        search.edited_at = None;
        if key.query.is_empty() {
            search.kind = None;
            return;
        }
        let validity = find_matches("", &key.query, key.options);
        if let Some(error) = validity.error {
            search.error = Some(error);
            search.kind = None;
            return;
        }
        search.kind = Some(ResultsKind::Text);
        search.running = Some(spawn_search(ctx, move |cancel, sender| {
            run_text_search(&root, &key, &overrides, cancel, sender);
        }));
    }

    /// Open `path` at `hit`, recording the jump in the back history like Go to Definition.
    fn open_search_hit(&mut self, jump: SearchJump) {
        if !self.ensure_files_can_open() {
            return;
        }
        if let Some(current) = self.conv.editor.active_document() {
            let byte = char_index_to_byte(
                &current.content,
                self.conv.editor.followed.navigation_cursor_char,
            );
            self.conv
                .editor
                .navigation_back
                .push((current.path.clone(), byte..byte));
            self.conv.editor.navigation_forward.clear();
        }
        self.conv.project_search.pending_remote_hit = None;
        self.open_editor_file_only(jump.path.clone());
        if !self.reveal_search_hit(&jump)
            && crate::vfs::is_remote(&jump.path)
            && self.conv.editor.error.is_none()
        {
            // Opening an SSH file can complete on a later frame.
            self.conv.project_search.pending_remote_hit =
                Some((self.active_workspace().root_path.clone(), jump));
        }
    }

    /// The file of a clicked hit won't show: its place in it is forgotten.
    pub(super) fn forget_pending_search_hit(&mut self) {
        self.conv.project_search.pending_remote_hit = None;
    }

    fn reveal_search_hit(&mut self, jump: &SearchJump) -> bool {
        let Some(document) = self.conv.editor.active_document() else {
            return false;
        };
        if document.path != jump.path {
            return false;
        }
        // The file may have changed since the search: fall back to the hit's line.
        let range = if document.content.get(jump.range.clone()).is_some() {
            jump.range.clone()
        } else {
            let start = super::file_picker::line_start(&document.content, jump.line);
            start..start
        };
        self.conv.editor.navigation_target = Some((jump.path.clone(), range));
        self.focus_active_view_next_frame();
        true
    }

    /// Replace every match of the current query in the listed files: open documents are edited
    /// in place (and left unsaved), other files are rewritten on disk.
    pub(crate) fn replace_in_files(&mut self) {
        let search = &self.conv.project_search;
        let Some(key) = search.searched.clone() else {
            return;
        };
        let replacement = search.replacement.clone();
        let paths: Vec<PathBuf> = search.files.iter().map(|file| file.path.clone()).collect();
        let mut replaced = 0;
        let mut files = 0;
        let mut failures = Vec::new();
        for path in paths {
            let substitute = |content: &str| {
                let results = find_matches(content, &key.query, key.options);
                if results.ranges.is_empty() {
                    return None;
                }
                let mut out = String::with_capacity(content.len());
                let mut copied = 0;
                for range in &results.ranges {
                    out.push_str(&content[copied..range.start]);
                    out.push_str(&results.replacement_for(content, range, &replacement));
                    copied = range.end;
                }
                out.push_str(&content[copied..]);
                Some((out, results.ranges.len()))
            };
            if let Some(document) = self
                .conv
                .editor
                .documents
                .iter_mut()
                .find(|document| document.path == path && document.media.is_none())
            {
                if let Some((content, count)) = substitute(&document.content) {
                    document.content = content;
                    super::editor_body::mark_document_edited(document);
                    replaced += count;
                    files += 1;
                }
                continue;
            }
            let Some(content) = read_text(&path) else {
                failures.push(display_path(Path::new(&key.root), &path));
                continue;
            };
            if let Some((content, count)) = substitute(&content) {
                match crate::vfs::write(&path, content.as_bytes()) {
                    Ok(()) => {
                        replaced += count;
                        files += 1;
                    }
                    Err(_) => failures.push(display_path(Path::new(&key.root), &path)),
                }
            }
        }
        let search = &mut self.conv.project_search;
        let mut notice = format!(
            "Replaced {replaced} {} in {files} {}.",
            if replaced == 1 { "match" } else { "matches" },
            if files == 1 { "file" } else { "files" },
        );
        if !failures.is_empty() {
            notice.push_str(&format!(" Could not write: {}.", failures.join(", ")));
        }
        search.notice = Some(notice);
        // Search again: what is left is what the replacement did not cover.
        search.searched = None;
        search.edited_at = None;
    }

    pub(crate) fn render_project_search(&mut self, ui: &mut Ui) {
        ui.set_min_width(ui.max_rect().width());
        self.update_project_search(ui.ctx());
        if let Some((root, jump)) = self.conv.project_search.pending_remote_hit.take()
            && self.active_workspace().root_path == root
            && !self.reveal_search_hit(&jump)
            && self.conv.editor.error.is_none()
        {
            self.conv.project_search.pending_remote_hit = Some((root, jump));
        }
        let results_focus = ui.interact(
            ui.max_rect(),
            egui::Id::new(RESULTS_FOCUS_ID),
            Sense::focusable_noninteractive(),
        );
        if std::mem::take(&mut self.conv.project_search.focus_results) {
            results_focus.request_focus();
        }
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                results_focus.id,
                egui::EventFilter {
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });

        ui.horizontal(|ui| {
            // Same 24 px toolbar as Files, so the Files | Search toggle stays put.
            ui.set_height(24.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let has_results = !self.conv.project_search.files.is_empty();
                if has_results
                    && crate::ui::chrome::icon_button_plain(ui, ICON_CLOSE, 20.0, false)
                        .on_hover_text("Clear results")
                        .clicked()
                {
                    let search = &mut self.conv.project_search;
                    search.query.clear();
                    search.kind = None;
                    search.notice = None;
                    search.clear_results();
                    search.searched = None;
                    search.focus_query = true;
                }
                if has_results {
                    let all_collapsed = self.conv.project_search.collapsed.len()
                        == self.conv.project_search.files.len();
                    if crate::ui::chrome::icon_button_plain(
                        ui,
                        if all_collapsed {
                            ICON_ANGLE_DOWN
                        } else {
                            ICON_ANGLE_UP
                        },
                        20.0,
                        false,
                    )
                    .on_hover_text(if all_collapsed {
                        "Expand all"
                    } else {
                        "Collapse all"
                    })
                    .clicked()
                    {
                        let search = &mut self.conv.project_search;
                        if all_collapsed {
                            search.collapsed.clear();
                        } else {
                            search.collapsed =
                                search.files.iter().map(|file| file.path.clone()).collect();
                        }
                        search.clear_selection();
                        results_focus.request_focus();
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    self.render_explorer_view_toggle(ui);
                });
            });
        });
        ui.add_space(8.0);

        let references = match &self.conv.project_search.kind {
            Some(ResultsKind::References(name)) => Some(name.clone()),
            _ => None,
        };
        let focus_in_search = ui.memory(|memory| {
            memory.allows_interaction(ui.layer_id())
                && memory.focused().is_some_and(|id| {
                    [
                        SEARCH_FIELD_ID,
                        INCLUDE_FIELD_ID,
                        EXCLUDE_FIELD_ID,
                        RESULTS_FOCUS_ID,
                    ]
                    .into_iter()
                    .any(|field| id == egui::Id::new(field))
                })
        });
        let search = &self.conv.project_search;
        let search_keyboard = focus_in_search
            && self.conv.confirm_prompt.is_none()
            && self.conv.editor.prompt.is_none()
            && !self.conv.editor.file_picker_open;
        let keys = if search_keyboard && !search.files.is_empty() && search.edited_at.is_none() {
            take_search_navigation(ui, search.selected_row.is_some())
        } else {
            Vec::new()
        };
        if let Some(name) = &references {
            self.render_references_header(ui, name);
        } else {
            self.render_search_fields(ui, search_keyboard);
        }
        ui.add_space(6.0);

        let search = &self.conv.project_search;
        let (total, files) = search.total_hits();
        let searching = search.running.is_some();
        let summary = if let Some(error) = &search.error {
            Some((error.clone(), true))
        } else if search.kind.is_none() {
            search.notice.clone().map(|notice| (notice, false))
        } else if total == 0 {
            Some((
                if searching {
                    "Searching…".to_owned()
                } else if references.is_some() {
                    "No references found.".to_owned()
                } else {
                    "No results.".to_owned()
                },
                false,
            ))
        } else {
            let mut text = format!(
                "{total} result{} in {files} file{}{}",
                if total == 1 { "" } else { "s" },
                if files == 1 { "" } else { "s" },
                if search.truncated {
                    " (limit reached)"
                } else {
                    ""
                },
            );
            if searching {
                text.push_str(" …");
            }
            if let Some(notice) = &search.notice {
                text = format!("{notice} {text}");
            }
            Some((text, false))
        };
        if let Some((text, error)) = summary {
            ui.add(
                egui::Label::new(RichText::new(text).size(FS_TINY).color(if error {
                    c_error_fg()
                } else {
                    c_text_faint()
                }))
                .wrap(),
            );
            ui.add_space(4.0);
        } else if search.query.trim().is_empty() && references.is_none() {
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Type to search across files. Use Include / Exclude globs (e.g. src/**, *.rs) to narrow scope.",
                    )
                    .size(FS_TINY)
                    .color(c_text_faint()),
                )
                .wrap(),
            );
            ui.add_space(4.0);
        }

        self.render_search_results(ui, &results_focus, keys);
    }

    fn render_search_results(
        &mut self,
        ui: &mut Ui,
        results_focus: &egui::Response,
        keys: Vec<egui::Key>,
    ) {
        let search = &mut self.conv.project_search;
        let mut rows = visible_search_rows(&search.files, &search.collapsed);
        search.selected_row = search.selected_row.filter(|&row| row < rows.len());
        let mut open = None;
        if search.edited_at.is_none() {
            for key in keys {
                match key {
                    egui::Key::ArrowDown | egui::Key::ArrowUp => {
                        search.selected_row = step_search_row(
                            search.selected_row,
                            rows.len(),
                            key == egui::Key::ArrowDown,
                        );
                        search.scroll_to_selected = true;
                    }
                    egui::Key::Enter => match search.selected_row.map(|row| rows[row]) {
                        Some(SearchRow::File(file)) => {
                            search.toggle_file(file);
                            rows = visible_search_rows(&search.files, &search.collapsed);
                        }
                        Some(SearchRow::Hit(file, hit)) => {
                            open = Some(search.jump_to_hit(file, hit));
                            break;
                        }
                        None => {}
                    },
                    _ => {}
                }
            }
        }
        let mut clicked_row = None;
        let scroll = std::mem::take(&mut search.scroll_to_selected);
        ScrollArea::vertical()
            .id_salt("project_search_results")
            .auto_shrink([false, false])
            .show_in_padding(ui, super::super::right_sidebar::PADDING, |ui| {
                let width = ui.available_width();
                for (index, row) in rows.into_iter().enumerate() {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(width, ROW_H), Sense::click());
                    let selected = search.selected_row == Some(index);
                    if selected && scroll {
                        response.scroll_to_me(None);
                    }
                    if ui.is_rect_visible(rect) {
                        paint_row_background(ui, rect, response.hovered(), selected);
                        match row {
                            SearchRow::File(file) => {
                                let file = &search.files[file];
                                paint_file_row(
                                    ui,
                                    rect,
                                    file,
                                    search.collapsed.contains(&file.path),
                                );
                                response.clone().on_hover_text(&file.display);
                            }
                            SearchRow::Hit(file, hit) => {
                                let hit = &search.files[file].hits[hit];
                                paint_hit_row(ui, rect, hit);
                                response.clone().on_hover_text(format!("Line {}", hit.line));
                            }
                        }
                    }
                    if response.clicked() {
                        clicked_row = Some((index, row));
                    }
                }
            });
        if let Some((index, row)) = clicked_row {
            search.selected_row = Some(index);
            match row {
                SearchRow::File(file) => {
                    search.toggle_file(file);
                    results_focus.request_focus();
                }
                SearchRow::Hit(file, hit) => open = Some(search.jump_to_hit(file, hit)),
            }
        }
        if let Some(jump) = open {
            self.open_search_hit(jump);
        }
    }

    fn render_references_header(&mut self, ui: &mut Ui, name: &str) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(
                RichText::new("References to")
                    .size(FS_SMALL)
                    .color(c_text_muted()),
            );
            ui.label(
                RichText::new(name)
                    .monospace()
                    .size(FS_SMALL)
                    .color(c_text()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if crate::ui::chrome::mini_button(ui, "Text search")
                    .on_hover_text("Back to Find in Files")
                    .clicked()
                {
                    let search = &mut self.conv.project_search;
                    search.kind = None;
                    search.clear_results();
                    search.searched = None;
                    search.focus_query = true;
                }
            });
        });
    }

    fn render_search_fields(&mut self, ui: &mut Ui, search_keyboard: bool) {
        const FIELD_H: f32 = 26.0;
        const TOGGLE: f32 = 22.0;
        let search = &mut self.conv.project_search;
        let width = ui.available_width();
        let (row, _) = ui.allocate_exact_size(egui::vec2(width, FIELD_H), Sense::hover());
        let expander = Rect::from_min_size(row.min, egui::vec2(16.0, FIELD_H));
        let chevron = toggle_button(
            ui,
            expander,
            "project_search_toggle_replace",
            false,
            ToggleLabel::Icon(if search.replace_open {
                ICON_ANGLE_DOWN
            } else {
                ICON_CHEVRON_RIGHT
            }),
        )
        .on_hover_text(if search.replace_open {
            "Hide Replace"
        } else {
            "Show Replace"
        });
        if chevron.clicked() {
            search.replace_open = !search.replace_open;
        }
        let field_left = expander.right() + 4.0;
        let toggles_w = TOGGLE * 3.0 + 4.0;
        let field = Rect::from_min_max(
            egui::pos2(field_left, row.top()),
            egui::pos2(row.right(), row.bottom()),
        );
        let query_id = egui::Id::new(SEARCH_FIELD_ID);
        let response = query_field(
            ui,
            field,
            query_id,
            &mut search.query,
            "Search",
            toggles_w,
            search.error.is_some(),
        );
        let focus_query = std::mem::take(&mut search.focus_query);
        if focus_query {
            response.request_focus();
            select_all(ui.ctx(), query_id, &search.query);
        }
        if focus_query
            || response.gained_focus()
            || response.clicked_by(egui::PointerButton::Primary)
        {
            search.clear_selection();
        }
        let mut changed = response.changed();
        let toggles = [
            (".*", "Regular expression", 0),
            ("Aa", "Case sensitive", 1),
            ("ab", "Whole word", 2),
        ];
        for (index, (label, tip, slot)) in toggles.into_iter().enumerate() {
            let rect = Rect::from_min_size(
                egui::pos2(
                    field.right() - toggles_w + 2.0 + slot as f32 * TOGGLE,
                    field.center().y - TOGGLE / 2.0,
                ),
                egui::vec2(TOGGLE, TOGGLE),
            );
            let flag = match index {
                0 => &mut search.options.regex,
                1 => &mut search.options.case_sensitive,
                _ => &mut search.options.whole_word,
            };
            let label = if index == 2 {
                ToggleLabel::Word
            } else {
                ToggleLabel::Text(label)
            };
            if toggle_button(
                ui,
                rect,
                &format!("project_search_opt_{index}"),
                *flag,
                label,
            )
            .on_hover_text(tip)
            .clicked()
            {
                *flag = !*flag;
                changed = true;
            }
        }
        if search.replace_open {
            ui.add_space(4.0);
            let (row, _) = ui.allocate_exact_size(egui::vec2(width, FIELD_H), Sense::hover());
            const BUTTON_W: f32 = 30.0;
            let field = Rect::from_min_max(
                egui::pos2(field_left, row.top()),
                egui::pos2(row.right() - BUTTON_W - 4.0, row.bottom()),
            );
            query_field(
                ui,
                field,
                egui::Id::new(REPLACE_FIELD_ID),
                &mut search.replacement,
                "Replace",
                0.0,
                false,
            );
            let button = Rect::from_min_max(
                egui::pos2(field.right() + 4.0, row.top()),
                row.right_bottom(),
            );
            let can_replace =
                search.running.is_none() && search.edited_at.is_none() && search.total > 0;
            let clicked = ui
                .put(
                    button,
                    egui::Button::new(icon_glyph(ICON_REFRESH, FS_SMALL)).min_size(button.size()),
                )
                .on_hover_text("Replace all")
                .clicked();
            if clicked && can_replace {
                let (total, files) = search.total_hits();
                self.request_confirm(crate::app::state::ConfirmAction::ReplaceInFiles {
                    matches: total,
                    files,
                });
                return;
            }
        }

        let mut enter = search_keyboard && finish_search_field(ui, &response);
        for (id, value, hint) in [
            (
                INCLUDE_FIELD_ID,
                &mut search.include,
                "Files to include (*.rs, src/)",
            ),
            (
                EXCLUDE_FIELD_ID,
                &mut search.exclude,
                "Files to exclude (*.lock, target/**)",
            ),
        ] {
            ui.add_space(4.0);
            let (row, _) = ui.allocate_exact_size(egui::vec2(width, FIELD_H), Sense::hover());
            let field = Rect::from_min_max(egui::pos2(field_left, row.top()), row.right_bottom());
            let edit = query_field(ui, field, egui::Id::new(id), value, hint, 0.0, false);
            changed |= edit.changed();
            enter |= search_keyboard && finish_search_field(ui, &edit);
        }
        if changed {
            search.edited_at = Some(Instant::now());
            search.notice = None;
            search.clear_selection();
            ui.ctx().request_repaint_after(DEBOUNCE);
        }
        if enter {
            // With no result selected, Enter applies the fields immediately.
            search.edited_at = Some(Instant::now() - DEBOUNCE);
            search.searched = None;
            ui.ctx().request_repaint();
        }
    }
}

/// Single-line field at `rect`; `reserve_right` keeps typed text clear of the match count.
fn query_field(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    reserve_right: f32,
    error: bool,
) -> Response {
    let response = ui.put(
        rect,
        TextEdit::singleline(text)
            .id(id)
            .font(FontId::monospace(FS_SMALL))
            .vertical_align(egui::Align::Center)
            .margin(Margin {
                left: 8,
                right: (8.0 + reserve_right) as i8,
                top: 2,
                bottom: 2,
            })
            .hint_text(hint)
            .min_size(rect.size()),
    );
    if error {
        ui.painter().rect_stroke(
            rect,
            ui.visuals().widgets.inactive.corner_radius,
            egui::Stroke::new(1.0, c_error_stroke()),
            egui::StrokeKind::Inside,
        );
    }
    response
}

fn finish_search_field(ui: &Ui, response: &egui::Response) -> bool {
    if (response.has_focus() || response.lost_focus())
        && ui.input_mut(|input| {
            input.modifiers.is_none() && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
        })
    {
        response.request_focus();
        true
    } else {
        false
    }
}

fn icon_glyph(icon: &str, size: f32) -> RichText {
    RichText::new(icon).font(FontId::new(size, icon_font()))
}

fn select_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(text.chars().count()),
        )));
    state.store(ctx, id);
}

fn paint_row_background(ui: &Ui, rect: Rect, hovered: bool, selected: bool) {
    if selected || hovered {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(RADIUS_ROW),
            if selected {
                c_row_active()
            } else {
                c_row_hover()
            },
        );
    }
}

fn paint_file_row(ui: &Ui, rect: Rect, file: &FileHits, collapsed: bool) {
    let painter = ui.painter_at(rect);
    let center_y = rect.center().y;
    let mut x = rect.left() + 4.0;
    painter.text(
        egui::pos2(x + 7.0, center_y),
        egui::Align2::CENTER_CENTER,
        if collapsed {
            ICON_CHEVRON_RIGHT
        } else {
            ICON_ANGLE_DOWN
        },
        FontId::new(FS_TINY, icon_font()),
        c_text_faint(),
    );
    x += 16.0;
    let (icon, color) = file_icon(&file.path);
    let icon_rect = painter.text(
        egui::pos2(x, center_y),
        egui::Align2::LEFT_CENTER,
        icon,
        FontId::new(FS_SMALL, icon_font()),
        color,
    );
    x = icon_rect.right() + 5.0;
    let count_rect = painter.text(
        egui::pos2(rect.right() - 12.0, center_y),
        egui::Align2::RIGHT_CENTER,
        file.hits.len().to_string(),
        FontId::proportional(FS_TINY),
        c_text_faint(),
    );
    // File name first, its directory after in a fainter color, like VS Code.
    let (directory, name) = match file.display.rsplit_once('/') {
        Some((directory, name)) => (directory, name),
        None => ("", file.display.as_str()),
    };
    let mut job = egui::text::LayoutJob::default();
    job.append(
        name,
        0.0,
        egui::TextFormat::simple(FontId::proportional(FS_SMALL), c_text()),
    );
    if !directory.is_empty() {
        job.append(
            directory,
            6.0,
            egui::TextFormat::simple(FontId::proportional(FS_TINY), c_text_faint()),
        );
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width((count_rect.left() - 6.0 - x).max(0.0));
    let galley = painter.layout_job(job);
    painter.galley(
        egui::pos2(x, center_y - galley.size().y * 0.5),
        galley,
        c_text(),
    );
}

fn paint_hit_row(ui: &Ui, rect: Rect, hit: &LineHit) {
    let painter = ui.painter_at(rect);
    let x = rect.left() + 26.0;
    let font = FontId::monospace(FS_TINY);
    let plain = egui::TextFormat::simple(font.clone(), c_text_muted());
    let mut marked = egui::TextFormat::simple(font, c_text());
    marked.background = crate::theme::blend_color(c_bg_sidebar(), c_warning_fg(), 0.38);
    let mut job = egui::text::LayoutJob::default();
    let preview = hit.preview.as_str();
    let highlight = hit.highlight.start.min(preview.len())..hit.highlight.end.min(preview.len());
    job.append(&preview[..highlight.start], 0.0, plain.clone());
    job.append(&preview[highlight.clone()], 0.0, marked);
    job.append(&preview[highlight.end..], 0.0, plain);
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.right() - 8.0 - x).max(0.0));
    let galley = painter.layout_job(job);
    painter.galley(
        egui::pos2(x, rect.center().y - galley.size().y * 0.5),
        galley,
        c_text(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_hits_number_lines_and_crop_previews() {
        let long = format!("{}needle tail", "x".repeat(100));
        let content = format!("first\n    indented needle\n{long}\n");
        let ranges: Vec<_> = content
            .match_indices("needle")
            .map(|(at, found)| at..at + found.len())
            .collect();
        let hits = line_hits(&content, &ranges);
        assert_eq!(hits[0].line, 2);
        assert_eq!(hits[0].preview, "indented needle");
        assert_eq!(&hits[0].preview[hits[0].highlight.clone()], "needle");
        assert_eq!(hits[1].line, 3);
        assert!(hits[1].preview.starts_with('…'));
        assert_eq!(&hits[1].preview[hits[1].highlight.clone()], "needle");
    }

    #[test]
    fn include_filter_matches_globs_names_and_substrings() {
        let filter = include_filter("*.rs, docs/");
        assert!(filter("src/app/mod.rs"));
        assert!(filter("docs/index.html"));
        assert!(!filter("src/app/style.css"));
        assert!(include_filter("")("anything"));
    }

    #[test]
    fn include_and_exclude_match_globs_and_substrings() {
        let include = include_filter("*.rs, *.lock, docs/");
        let exclude = exclude_filter(" *.lock, tests/**, generated, ");
        let paths = [
            "src/app.rs",
            "tools/Cargo.lock",
            "tests/cases/widget.rs",
            "src/generated_widget.rs",
            "docs/guide.txt",
            "image.png",
        ];
        assert_eq!(
            paths
                .into_iter()
                .filter(|path| include(path) && !exclude(path))
                .collect::<Vec<_>>(),
            ["src/app.rs", "docs/guide.txt"],
        );
        assert!(!exclude_filter(" , ")("src/app.rs"));
    }

    #[test]
    fn search_row_steps_across_files_and_skips_collapsed_hits() {
        let files = ["a", "b", "c"].map(|name| FileHits {
            path: PathBuf::from(name),
            display: name.into(),
            hits: line_hits("two hits", &[0..3, 4..8]),
        });
        let mut collapsed = HashSet::from([PathBuf::from("b")]);
        let rows = visible_search_rows(&files, &collapsed);
        assert_eq!(
            rows,
            [
                SearchRow::File(0),
                SearchRow::Hit(0, 0),
                SearchRow::Hit(0, 1),
                SearchRow::File(1),
                SearchRow::File(2),
                SearchRow::Hit(2, 0),
                SearchRow::Hit(2, 1),
            ]
        );
        let mut selected = None;
        for expected in &rows {
            selected = step_search_row(selected, rows.len(), true);
            assert_eq!(rows[selected.unwrap()], *expected);
        }
        assert_eq!(step_search_row(selected, rows.len(), true), selected);
        selected = None;
        for expected in rows.iter().rev() {
            selected = step_search_row(selected, rows.len(), false);
            assert_eq!(rows[selected.unwrap()], *expected);
        }
        assert_eq!(step_search_row(selected, rows.len(), false), selected);
        assert_eq!(step_search_row(selected, 0, true), None);

        collapsed.clear();
        let expanded = visible_search_rows(&files, &collapsed);
        let next = step_search_row(Some(3), expanded.len(), true).unwrap();
        assert_eq!(expanded[next], SearchRow::Hit(1, 0));
    }

    #[test]
    fn search_navigation_consumes_plain_keys_only_when_handled() {
        use egui::{Key, Modifiers};

        let key = |key, modifiers, pressed| egui::Event::Key {
            key,
            modifiers,
            physical_key: None,
            pressed,
            repeat: false,
        };
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![
                    key(Key::Enter, Modifiers::NONE, true),
                    key(Key::Enter, Modifiers::NONE, false),
                    key(Key::ArrowUp, Modifiers::SHIFT, true),
                    key(Key::ArrowDown, Modifiers::NONE, true),
                    key(Key::Enter, Modifiers::NONE, true),
                ],
                ..Default::default()
            },
            |ui| {
                assert_eq!(
                    take_search_navigation(ui, false),
                    [Key::ArrowDown, Key::Enter]
                );
                assert_eq!(
                    ui.input(|input| input.events.clone()),
                    [
                        key(Key::Enter, Modifiers::NONE, true),
                        key(Key::Enter, Modifiers::NONE, false),
                        key(Key::ArrowUp, Modifiers::SHIFT, true),
                    ],
                );
            },
        );
    }

    #[test]
    fn search_navigation_requires_focus_and_reentering_query_clears_selection() {
        use egui_kittest::kittest::{By, Queryable};

        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let root = app.active_workspace().root_path.clone();
        let search = &mut app.conv.project_search;
        search.query = "needle".into();
        search.searched = Some(SearchKey {
            root,
            query: search.query.clone(),
            options: search.options,
            include: String::new(),
            exclude: String::new(),
        });
        search.files.push(FileHits {
            path: "test.txt".into(),
            display: "test.txt".into(),
            hits: Vec::new(),
        });
        let mut theme_ready = false;
        let mut harness = egui_kittest::Harness::builder().build_ui_state(
            |ui, app| {
                if !theme_ready {
                    crate::theme::apply_theme(ui.ctx(), "dark");
                    theme_ready = true;
                    return;
                }
                app.render_project_search(ui);
            },
            app,
        );
        harness.run_steps(3);
        assert!(harness.ctx.memory(|m| m.focused()).is_none());
        harness.key_press(egui::Key::ArrowDown);
        harness.run_steps(1);
        assert!(harness.state().conv.project_search.selected_row.is_none());

        let query_id = egui::Id::new(SEARCH_FIELD_ID);
        let query = By::new()
            .role(egui::accesskit::Role::TextInput)
            .value("needle");
        harness.get(query.clone()).click();
        harness.run_steps(2);
        assert!(harness.ctx.memory(|m| m.has_focus(query_id)));
        harness.key_press(egui::Key::ArrowDown);
        harness.run_steps(1);
        assert_eq!(harness.state().conv.project_search.selected_row, Some(0));
        harness.key_press(egui::Key::Enter);
        harness.run_steps(1);
        assert!(
            harness
                .state()
                .conv
                .project_search
                .collapsed
                .contains(Path::new("test.txt"))
        );

        harness.get(query).click();
        harness.run_steps(2);
        assert!(harness.state().conv.project_search.selected_row.is_none());
        harness.key_down(egui::Key::Enter);
        harness.run_steps(1);
        assert!(harness.ctx.memory(|m| m.has_focus(query_id)));
        assert!(harness.state().conv.project_search.searched.is_none());
    }

    #[test]
    fn text_search_respects_gitignore_open_buffers_and_path_filters() {
        let root = std::env::temp_dir().join(format!(
            "oxi-project-search-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("dist")).unwrap();
        std::fs::write(root.join(".gitignore"), "dist/\n").unwrap();
        std::fs::write(root.join("dist/out.js"), "needle").unwrap();
        std::fs::write(root.join("a.txt"), "needle\nneedle").unwrap();
        std::fs::write(root.join("b.txt"), "nothing").unwrap();
        std::fs::write(root.join("c.rs"), "needle").unwrap();
        std::fs::write(root.join("generated.txt"), "nothing").unwrap();
        let overrides = HashMap::from([
            (root.join("b.txt"), "unsaved needle".to_owned()),
            (root.join("generated.txt"), "excluded needle".to_owned()),
        ]);
        let key = SearchKey {
            root: String::new(),
            query: "needle".into(),
            options: FindOptions::default(),
            include: "*.txt, *.js".into(),
            exclude: "generated".into(),
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        run_text_search(&root, &key, &overrides, &AtomicBool::new(false), &sender);
        let files: Vec<(String, usize)> = receiver
            .try_iter()
            .filter_map(|message| match message {
                SearchMsg::File(file) => Some((file.display, file.hits.len())),
                SearchMsg::Done { .. } => None,
            })
            .collect();
        assert_eq!(files, [("a.txt".to_owned(), 2), ("b.txt".to_owned(), 1)]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn find_references_results_show_under_explorer_search() {
        let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-references", "d");
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("lib.rs");
        std::fs::write(&file, "fn needle() {}\nfn main() { needle(); }\n").unwrap();
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.active_workspace_mut().root_path = root.display().to_string();
        app.open_editor_file(file);
        app.conv.editor.followed.navigation_cursor_char = "fn ne".len();

        app.find_references_at_caret(&egui::Context::default());
        assert!(app.explorer_shown(ExplorerView::Search));
        assert!(
            app.conv.project_search.kind == Some(ResultsKind::References("needle".into())),
            "Search lists the references"
        );

        app.toggle_right_sidebar();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn show_project_search_in_scopes_include_glob_to_folder() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let root = PathBuf::from(&app.active_workspace().root_path);
        app.show_project_search_in(&root.join("src/ui"));
        assert!(app.explorer_shown(ExplorerView::Search));
        assert_eq!(app.conv.project_search.include, "src/ui/**");

        app.show_project_search_in(&root);
        assert!(app.conv.project_search.include.is_empty());
        app.toggle_right_sidebar();
    }
}
