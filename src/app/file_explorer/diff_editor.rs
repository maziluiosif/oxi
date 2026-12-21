//! The editor's diff mode, VS Code style: a document tab shows its changes against a base
//! (the index, `HEAD`, a branch or agent turn, or the saved file) side by side or inline. The
//! document itself stays the live, editable editor (syntax colors, find, navigation, undo); the
//! base is a read-only pane beside it, aligned by blank rows. Hovering a change offers its
//! Stage / Discard (or Unstage) actions.
//!
//! The base is read from Git off the UI thread and re-read whenever Git reports a change, so
//! staging a change makes it disappear; the changes themselves are recomputed from the live
//! buffer on every edit.

mod decor;
mod pane;
#[cfg(test)]
mod tests;

use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, FontId, Layout, Rect, Sense, Stroke, TextFormat, Ui, UiBuilder, pos2, vec2,
};

use crate::git::{GitLineChange, GitLineKind};
use crate::theme::*;
use crate::ui::diff_view::{path_title_job, segment, toolbar_icon, toolbar_title};

use super::super::OxiApp;
pub(crate) use decor::{
    Alignment, Change, DiffDecor, LineGeometry, PaneRows, Side, Underlay, ZoneText, apply_gaps,
    ruler,
};
pub(crate) use pane::PaneCache;

const TOOLBAR_H: f32 = 32.0;
/// Width of the overview ruler that replaces the minimap in diff mode.
pub(super) const RULER_W: f32 = 12.0;
/// Below this width two panes are too cramped to read; fall back to the inline layout.
const MIN_SPLIT_WIDTH: f32 = 640.0;

// The type lives in the layout module, where it is part of a diff tab's key; its behaviour
// in the diff editor stays here.
pub(crate) use crate::app::layout::DiffSource;

impl DiffSource {
    /// What the diff compares with, for review comments: "the index", "agent turn", a branch.
    pub(crate) fn comparison_label(&self) -> String {
        match self {
            Self::WorkTree => "the index".to_owned(),
            Self::Staged => "HEAD (staged changes)".to_owned(),
            Self::Compare { base, .. } => crate::git::checkpoint::base_label(base).to_owned(),
            Self::Unsaved => "the saved file".to_owned(),
        }
    }

    /// Where the left side comes from, for the toolbar.
    fn base_label(&self) -> String {
        match self {
            Self::WorkTree => "Index vs Working Tree".to_owned(),
            Self::Staged => "HEAD vs Index (read-only)".to_owned(),
            Self::Compare { base, .. } => {
                format!("Since {}", crate::git::checkpoint::base_label(base))
            }
            Self::Unsaved => "Saved vs Unsaved".to_owned(),
        }
    }

    pub(crate) fn editable(&self) -> bool {
        !matches!(self, Self::Staged)
    }

    pub(super) fn git_base(&self) -> Option<crate::git::DiffBase> {
        match self {
            Self::WorkTree => Some(crate::git::DiffBase::Index),
            Self::Staged => Some(crate::git::DiffBase::Staged),
            Self::Compare { base, old_path } => Some(crate::git::DiffBase::Compare {
                base: base.clone(),
                old_path: old_path.clone(),
            }),
            Self::Unsaved => None,
        }
    }

    fn actions(&self) -> &'static [BlockAction] {
        match self {
            Self::WorkTree => &[
                BlockAction::Comment,
                BlockAction::Stage,
                BlockAction::Discard,
            ],
            Self::Staged => &[BlockAction::Comment, BlockAction::Unstage],
            Self::Compare { .. } | Self::Unsaved => &[BlockAction::Comment, BlockAction::Discard],
        }
    }
}

/// Per-change buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockAction {
    /// Write the change into the index.
    Stage,
    /// Take the change back out of the index.
    Unstage,
    /// Put the base's lines back in the buffer (one undoable edit).
    Discard,
    /// Write a note on the change for the agent (see `app::review_comments`).
    Comment,
}

impl BlockAction {
    fn label(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Stage => (ICON_PLUS, "Stage", "Stage this change"),
            Self::Unstage => (ICON_CLOSE, "Unstage", "Unstage this change"),
            Self::Discard => (
                ICON_UNDO,
                "Discard",
                "Discard this change (undo with Cmd/Ctrl+Z)",
            ),
            Self::Comment => (
                ICON_PROMPTS,
                "Comment",
                "Comment on this change for the agent; comments go out with your next message",
            ),
        }
    }
}

type Texts = Result<(String, Option<String>), String>;

/// A document's diff mode: the base text, the changes against the buffer and the view state.
pub(crate) struct DocumentDiff {
    pub(crate) source: DiffSource,
    /// Repository-relative path, for Git.
    pub(crate) relative: String,
    /// The base (left) text with `\n` line endings, once read.
    base: Option<Arc<String>>,
    /// The index text of a staged diff (its right side).
    staged: Option<Arc<String>>,
    base_starts: Vec<usize>,
    /// Bumped whenever `base` or `staged` change.
    version: u64,
    loading: Option<Receiver<Texts>>,
    /// `git_ui.epoch` the base was last requested at: a newer Git snapshot re-reads it.
    loaded_epoch: Option<u64>,
    /// The saved content an unsaved-changes base was taken from.
    saved_snapshot: Option<String>,
    error: Option<String>,
    /// Changes of the text with this (hash, version), and the content revision they match.
    decor: Option<((u64, u64), Arc<DiffDecor>)>,
    decor_revision: Option<(u64, u64)>,
    /// Whole-text syntax colors of the base and staged texts.
    base_job: Option<(u64, LayoutJob)>,
    staged_job: Option<(u64, LayoutJob)>,
    /// Tree-sitter parses of the base and staged texts, for the editor's own colors.
    base_syntax: Option<crate::theme::EditorSyntaxState>,
    staged_syntax: Option<crate::theme::EditorSyntaxState>,
    pub(super) left: PaneCache,
    pub(super) right: PaneCache,
    /// Effective layout of the last frame (narrow editors fall back to inline).
    pub(super) inline: bool,
    /// Whether the panes soft-wrap this frame (the editor's word wrap, in both layouts).
    pub(super) wrap: bool,
    /// Tells this diff's layouts apart from an earlier diff of the same document.
    id: u64,
    /// The space that lines the sides up, for the layout the editor (or the staged pane) last
    /// made.
    alignment: Arc<Alignment>,
    /// Bumped whenever [`Self::alignment`] changes, so the panes keep their gapped layout
    /// without comparing every gap each frame.
    alignment_generation: u64,
    /// The changes [`Self::alignment`] was computed from. On a keystroke frame these are newer
    /// than the decor taken before the editor ran, and the alignment's spans are indexed by
    /// them.
    aligned_decor: Option<Arc<DiffDecor>>,
    /// What [`Self::alignment`] of a staged diff was computed from.
    alignment_key: u64,
    /// The rows of each line of the editable side's last layout.
    new_lines: Arc<LineGeometry>,
    /// Inline view: how tall each base line is when shown removed, for the wrap width etc. the
    /// key describes (NaN until measured).
    zone_heights: (u64, Vec<f32>),
    /// Vertical scroll shared by the panes: the editor's offset as of this frame, or the
    /// read-only panes' own offset.
    pub(super) scroll_y: f32,
    /// A scroll offset for the editor to take on its next frame (wheel over the base pane).
    pub(super) scroll_request: Option<f32>,
    /// New-side geometry of the last frame, for hover actions and the ruler.
    pub(super) frame: DiffFrame,
    /// Bring the change at this 0-based line (or the first change) into view once loaded.
    reveal: Option<Option<usize>>,
    /// The Git sides when the document is an image (see `image_diff`).
    pub(super) images: super::image_diff::ImageDiffState,
}

pub(super) struct DiffFrame {
    /// Screen spans of the changes in the new-side pane, and its text column.
    pub new_spans: Vec<(f32, f32)>,
    pub new_clip: Rect,
    pub old_spans: Vec<(f32, f32)>,
    pub old_clip: Rect,
    /// Removed lines' old numbers and row centers (inline), for the gutter.
    pub zone_numbers: Vec<(usize, f32)>,
}

impl Default for DiffFrame {
    fn default() -> Self {
        Self {
            new_spans: Vec::new(),
            new_clip: Rect::NOTHING,
            old_spans: Vec::new(),
            old_clip: Rect::NOTHING,
            zone_numbers: Vec::new(),
        }
    }
}

impl DocumentDiff {
    pub(crate) fn new(source: DiffSource, relative: String, reveal: Option<usize>) -> Self {
        Self {
            source,
            relative,
            base: None,
            staged: None,
            base_starts: Vec::new(),
            version: 0,
            loading: None,
            loaded_epoch: None,
            saved_snapshot: None,
            error: None,
            decor: None,
            decor_revision: None,
            base_job: None,
            staged_job: None,
            base_syntax: None,
            staged_syntax: None,
            left: PaneCache::default(),
            right: PaneCache::default(),
            inline: false,
            wrap: false,
            id: {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            },
            alignment: Arc::default(),
            alignment_generation: 0,
            aligned_decor: None,
            alignment_key: 0,
            new_lines: Arc::default(),
            zone_heights: (0, Vec::new()),
            scroll_y: 0.0,
            scroll_request: None,
            frame: DiffFrame::default(),
            reveal: Some(reveal),
            images: Default::default(),
        }
    }

    pub(crate) fn ready(&self) -> bool {
        self.base.is_some() && (self.source.editable() || self.staged.is_some())
    }

    /// Brings the change at 0-based `line` (or the first change) into view on the next frame.
    pub(super) fn reveal_change(&mut self, line: Option<usize>) {
        self.reveal = Some(line);
    }

    /// Replace the texts; a no-op when nothing changed (Git refreshes re-read them often).
    fn set_texts(&mut self, base: String, staged: Option<String>) {
        let base = base.replace("\r\n", "\n");
        let staged = staged.map(|text| text.replace("\r\n", "\n"));
        if self.base.as_deref() == Some(&base) && self.staged.as_deref() == staged.as_ref() {
            return;
        }
        self.base_starts = decor::line_starts(&base);
        self.base = Some(Arc::new(base));
        self.staged = staged.map(Arc::new);
        self.version += 1;
        self.decor = None;
        self.decor_revision = None;
        self.base_job = None;
        self.staged_job = None;
    }

    /// The changes from the base to `text`, cached by the text's hash.
    pub(crate) fn decor_for(&mut self, text: &str) -> Option<Arc<DiffDecor>> {
        let base = self.base.as_ref()?;
        let key = (text_hash(text), self.version);
        if let Some((cached, decor)) = &self.decor
            && *cached == key
        {
            return Some(Arc::clone(decor));
        }
        let decor = Arc::new(DiffDecor::compute(base, text));
        self.decor = Some((key, Arc::clone(&decor)));
        self.decor_revision = None;
        Some(decor)
    }

    /// [`Self::decor_for`] the document's content at `revision`, hashing it only once.
    pub(crate) fn decor_at(&mut self, revision: u64, text: &str) -> Option<Arc<DiffDecor>> {
        if self.decor_revision == Some((revision, self.version))
            && let Some((_, decor)) = &self.decor
        {
            return Some(Arc::clone(decor));
        }
        let decor = self.decor_for(text)?;
        self.decor_revision = Some((revision, self.version));
        Some(decor)
    }

    /// Changes whenever the editor's gaps could change without its text changing: the base,
    /// the layout, or how the base pane's lines wrap.
    pub(crate) fn layout_key(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (
            self.id,
            self.version,
            self.inline,
            self.wrap,
            self.base.is_some(),
            self.left.lines_generation,
        )
            .hash(&mut hasher);
        hasher.finish() | 1
    }

    /// Line the editable side up with the base, for `galley`: the editor's fresh layout of
    /// `text` (wrapped at `wrap_width`), without gaps. Kept for the base pane and the underlay
    /// painted after it.
    pub(crate) fn align_editor(
        &mut self,
        ui: &Ui,
        text: &str,
        galley: &egui::Galley,
        row_h: f32,
        wrap_width: f32,
    ) -> Option<Arc<Alignment>> {
        let decor = self.decor_for(text)?;
        self.new_lines = Arc::new(LineGeometry::measure(galley, row_h));
        let alignment = if self.inline {
            self.inline_alignment(ui, &decor, wrap_width, row_h)
        } else {
            decor.align(&self.left.lines, &self.new_lines)
        };
        self.set_alignment(alignment);
        self.aligned_decor = Some(decor);
        Some(Arc::clone(&self.alignment))
    }

    /// [`Self::alignment`] for a staged diff, whose sides are both read-only panes.
    fn align_staged(&mut self, ui: &Ui, decor: &Arc<DiffDecor>) {
        let key = {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (
                self.version,
                self.inline,
                self.left.lines_generation,
                self.right.lines_generation,
                self.right.wrap_width.to_bits(),
                // The removed lines' heights depend on these too (see `inline_alignment`).
                crate::theme::fonts_generation(),
                crate::theme::editor_wrap_indent(),
                ui.ctx().pixels_per_point().to_bits(),
            )
                .hash(&mut hasher);
            hasher.finish() | 1
        };
        if key == self.alignment_key {
            return;
        }
        let alignment = if self.inline {
            let (wrap_width, row_h) = (self.right.wrap_width, self.right.lines.row_h);
            self.inline_alignment(ui, decor, wrap_width, row_h)
        } else {
            decor.align(&self.left.lines, &self.right.lines)
        };
        self.set_alignment(alignment);
        self.aligned_decor = Some(Arc::clone(decor));
        self.alignment_key = key;
    }

    /// The inline view's alignment, the removed lines wrapping at `wrap_width`. Their heights
    /// are kept per base line, so an edit measures only the lines it newly removes.
    fn inline_alignment(
        &mut self,
        ui: &Ui,
        decor: &DiffDecor,
        wrap_width: f32,
        row_h: f32,
    ) -> Alignment {
        let font = code_font();
        let key = {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (
                self.version,
                wrap_width.to_bits(),
                row_h.to_bits(),
                crate::theme::fonts_generation(),
                crate::theme::editor_wrap_indent(),
                ui.ctx().pixels_per_point().to_bits(),
            )
                .hash(&mut hasher);
            hasher.finish()
        };
        let (cached, heights) = &mut self.zone_heights;
        if *cached != key {
            *cached = key;
            heights.clear();
        }
        ui.fonts_mut(|fonts| {
            decor.inline_alignment(|line, text| {
                if heights.len() <= line {
                    heights.resize(line + 1, f32::NAN);
                }
                if heights[line].is_nan() {
                    heights[line] =
                        decor::zone_line_height(text, &font, wrap_width, row_h, |job| {
                            fonts.layout_job(job)
                        });
                }
                heights[line]
            })
        })
    }

    pub(crate) fn alignment(&self) -> Arc<Alignment> {
        Arc::clone(&self.alignment)
    }

    /// Keeps the current alignment (and its generation) when `alignment` is the same: the
    /// editor realigns every frame, mostly to the same result.
    fn set_alignment(&mut self, alignment: Alignment) {
        if *self.alignment != alignment {
            self.alignment = Arc::new(alignment);
            self.alignment_generation += 1;
        }
    }

    /// The changes [`Self::alignment`] lines up, falling back to `decor` before any alignment.
    pub(crate) fn aligned_decor(&self, decor: &Arc<DiffDecor>) -> Arc<DiffDecor> {
        Arc::clone(self.aligned_decor.as_ref().unwrap_or(decor))
    }

    pub(crate) fn new_lines(&self) -> Arc<LineGeometry> {
        Arc::clone(&self.new_lines)
    }

    pub(crate) fn base_text(&self) -> Option<&str> {
        self.base.as_deref().map(String::as_str)
    }

    pub(crate) fn base_starts(&self) -> &[usize] {
        &self.base_starts
    }

    /// The base's syntax colors, highlighted in the background on first use.
    pub(crate) fn base_job(&mut self, extension: &str, ctx: &egui::Context) -> Option<&LayoutJob> {
        let base = self.base.as_ref()?;
        cached_job(
            &mut self.base_job,
            &mut self.base_syntax,
            self.version,
            base,
            extension,
            ctx,
        )
    }

    #[cfg(test)]
    pub(crate) fn frame_new_span(&self, index: usize) -> Option<(f32, f32)> {
        self.frame.new_spans.get(index).copied()
    }

    #[cfg(test)]
    pub(crate) fn frame_new_clip(&self) -> Rect {
        self.frame.new_clip
    }

    pub(crate) fn cached_base_job(&self) -> Option<&LayoutJob> {
        self.base_job.as_ref().map(|(_, job)| job)
    }

    fn staged_job(&mut self, extension: &str, ctx: &egui::Context) -> Option<&LayoutJob> {
        let staged = self.staged.as_ref()?;
        cached_job(
            &mut self.staged_job,
            &mut self.staged_syntax,
            self.version,
            staged,
            extension,
            ctx,
        )
    }
}

/// The whole text's colors: Tree-sitter like the editor where it knows the language, syntect
/// (in the background) otherwise.
fn cached_job<'a>(
    slot: &'a mut Option<(u64, LayoutJob)>,
    syntax: &mut Option<crate::theme::EditorSyntaxState>,
    version: u64,
    text: &str,
    extension: &str,
    ctx: &egui::Context,
) -> Option<&'a LayoutJob> {
    // The font is part of the job: an editor font size change must lay it out again.
    let stale = |(cached, job): &(u64, LayoutJob)| {
        *cached != version
            || job
                .sections
                .first()
                .is_some_and(|section| section.format.font_id != code_font())
    };
    if slot.as_ref().is_none_or(stale) {
        if extension.is_empty() {
            return None;
        }
        let job = match crate::theme::highlight_editor_code_with_revision(
            syntax,
            text,
            extension,
            code_font(),
            Some(version),
            None,
        ) {
            Some(_) if syntax.as_ref().is_some_and(|state| state.parse_pending()) => {
                // Still parsing in the background: plain text until it is done.
                ctx.request_repaint_after(std::time::Duration::from_millis(16));
                return None;
            }
            Some(job) => job,
            None => crate::theme::highlight_code_async(text, extension, code_font(), ctx)?,
        };
        *slot = Some((version, job));
    }
    slot.as_ref().map(|(_, job)| job)
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn code_font() -> FontId {
    crate::theme::editor_font()
}

/// Gutter markers for the new side, like Git's (added, modified, removed-above).
pub(crate) fn line_changes(decor: &DiffDecor, line_count: usize) -> Vec<GitLineChange> {
    let last_line = line_count.saturating_sub(1);
    let mut markers = Vec::new();
    for change in &decor.changes {
        if change.new_lines.is_empty() {
            markers.push(GitLineChange {
                line: change.new_start.min(last_line),
                kind: GitLineKind::Deleted,
            });
            continue;
        }
        let kind = if change.old_lines.is_empty() {
            GitLineKind::Added
        } else {
            GitLineKind::Modified
        };
        markers.extend(
            (change.new_start..change.new_start + change.new_lines.len())
                .map(|line| GitLineChange { line, kind }),
        );
    }
    markers.sort_by_key(|marker| marker.line);
    markers.dedup_by_key(|marker| marker.line);
    markers
}

impl OxiApp {
    /// Opens `relative`'s diff against `source` as a permanent diff tab, at the change on 0-based
    /// `line` (or the first change). Returns whether it shows as an editable diff rather than
    /// Git's patch (a deleted or binary file, a remote file not open yet).
    #[cfg(test)]
    pub(crate) fn open_diff_editor(
        &mut self,
        relative: &str,
        source: DiffSource,
        line: Option<usize>,
    ) -> bool {
        self.open_diff_tab(relative, source, line, false);
        self.patch_in_front().is_none()
            && self
                .conv
                .editor
                .active_document()
                .is_some_and(|document| document.diff.is_some())
    }

    /// A worktree without tabs (its layout has not loaded): diff mode on the file's document.
    /// Returns false when the file can't be edited as text (deleted, binary).
    pub(super) fn show_diff_in_document(
        &mut self,
        relative: &str,
        source: DiffSource,
        line: Option<usize>,
    ) -> bool {
        let path = PathBuf::from(&self.active_workspace().root_path).join(relative);
        // Images get their own diff (old and new picture); other media has nothing to show.
        let media = super::MediaKind::from_path(&path);
        if !crate::vfs::is_file(&path) || media.is_some_and(|kind| kind != super::MediaKind::Image)
        {
            return false;
        }
        let Ok(wanted) = crate::vfs::canonicalize(&path) else {
            return false;
        };
        self.open_editor_file_only(path);
        let Some(index) = self.conv.editor.active.filter(|&index| {
            self.conv.editor.documents[index].path == wanted
                && self.conv.editor.documents[index].media == media
        }) else {
            return false;
        };
        let document = &mut self.conv.editor.documents[index];
        match document.diff.as_mut() {
            Some(diff) if diff.source == source => diff.reveal = Some(line),
            _ => document.diff = Some(DocumentDiff::new(source, relative.to_owned(), line)),
        }
        self.conv.editor.git_full_highlight_path = None;
        self.conv.editor.focus_editor_next_frame = true;
        true
    }

    /// The file and source of the diff in front, for highlighting it in Git lists.
    pub(crate) fn active_diff_target(&self) -> Option<(String, DiffSource)> {
        match self.front_tab() {
            Some((_, crate::app::layout::TabKey::Diff { path, source })) => {
                Some((self.repo_relative(path), source.clone()))
            }
            Some(_) => None,
            None => self
                .conv
                .editor
                .active_document()
                .and_then(|document| document.diff.as_ref())
                .map(|diff| (diff.relative.clone(), diff.source.clone())),
        }
    }

    /// A diff of the open document `index` (tab menu, gutter markers): its diff tab, at the
    /// change on 0-based line `at`, else the caret's when the document is in front.
    pub(crate) fn open_document_diff(
        &mut self,
        index: usize,
        source: DiffSource,
        at: Option<usize>,
    ) {
        let Some(document) = self.conv.editor.documents.get(index) else {
            return;
        };
        let relative = self.repo_relative(&document.path);
        let caret = self
            .conv
            .editor
            .active
            .filter(|active| at.is_none() && *active == index)
            .map(|_| {
                let document = &self.conv.editor.documents[index];
                let byte = super::editor_logic::char_index_to_byte(
                    &document.content,
                    self.conv.editor.navigation_cursor_char,
                );
                document.content[..byte].matches('\n').count()
            });
        let line = at.or(caret);
        if self
            .layouts
            .is_loaded(&self.layout_root(self.conv.active_workspace))
        {
            self.open_diff_tab(&relative, source, line, false);
            return;
        }
        let document = &mut self.conv.editor.documents[index];
        document.diff = Some(DocumentDiff::new(source, relative, line));
        self.show_document(index);
        self.conv.editor.focus_editor_next_frame = true;
    }

    /// "Close diff, keep editing the file": the file's tab comes to the front and the diff tab
    /// closes. A worktree without tabs leaves diff mode.
    pub(crate) fn close_document_diff(&mut self, index: usize) {
        match self.front_tab() {
            Some((tab, crate::app::layout::TabKey::Diff { .. })) => {
                self.show_document(index);
                self.close_tabs(
                    self.conv.active_workspace,
                    crate::app::layout::Command::close(tab),
                );
            }
            // A file tab shows the text.
            Some(_) => {}
            None => {
                if let Some(document) = self.conv.editor.documents.get_mut(index) {
                    document.diff = None;
                }
            }
        }
        self.conv.editor.focus_editor_next_frame = true;
    }

    /// Where an editor marker click should compare: the Compare tab's base while it drives
    /// the gutter, otherwise the unstaged changes.
    pub(crate) fn gutter_diff_source(&self) -> DiffSource {
        if self.source_control_shown()
            && self.conv.git_ui.tab == crate::app::git_panel::GitTab::Compare
            && let Some(data) = self
                .conv
                .git_ui
                .compare
                .data
                .as_ref()
                .filter(|data| data.error.is_none())
        {
            return DiffSource::Compare {
                base: data.base.clone(),
                old_path: None,
            };
        }
        DiffSource::WorkTree
    }

    /// Read (or re-read after a Git change) the base of document `index`'s diff.
    fn poll_document_diff(&mut self, index: usize) {
        let epoch = self.conv.git_ui.epoch;
        let root = self.active_workspace().root_path.clone();
        let ctx = self.conv.git_ctx.clone();
        let Some(document) = self.conv.editor.documents.get_mut(index) else {
            return;
        };
        let saved = &document.saved_content;
        let Some(diff) = document.diff.as_mut() else {
            return;
        };
        let Some(git_base) = diff.source.git_base() else {
            if diff.saved_snapshot.as_ref() != Some(saved) {
                diff.saved_snapshot = Some(saved.clone());
                diff.set_texts(saved.clone(), None);
            }
            return;
        };
        if let Some(rx) = &diff.loading {
            match rx.try_recv() {
                Ok(Ok((base, staged))) => {
                    diff.set_texts(base, staged);
                    diff.error = None;
                }
                Ok(Err(error)) => diff.error = Some(error),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    diff.error = Some("the Git reader stopped".to_owned());
                }
            }
            diff.loading = None;
        }
        if diff.loaded_epoch == Some(epoch) {
            return;
        }
        diff.loaded_epoch = Some(epoch);
        let relative = diff.relative.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::git::diff_texts(&root, &relative, &git_base));
            ctx.request_repaint();
        });
        diff.loading = Some(rx);
    }

    /// The active document in diff mode: toolbar, then the panes.
    pub(super) fn render_diff_editor(&mut self, ui: &mut Ui) {
        let Some(index) = self.conv.editor.active else {
            return;
        };
        self.poll_document_diff(index);
        let full = ui.available_rect_before_wrap();
        let body = Rect::from_min_max(pos2(full.left(), full.top() + TOOLBAR_H), full.max);
        let split_possible = body.width() - RULER_W >= MIN_SPLIT_WIDTH;
        let inline = self.conv.editor.diff_inline || !split_possible;
        // Like VS Code, soft wrap follows the editor's setting, in both layouts.
        let wrap = self.conv.settings.editor.word_wrap;
        let extension =
            super::support::language_for_path(&self.conv.editor.documents[index].path).to_owned();
        let ctx = ui.ctx().clone();

        // Changes of what the new side shows.
        let decor = {
            let document = &mut self.conv.editor.documents[index];
            let revision = document.content_revision;
            let Some(diff) = document.diff.as_mut() else {
                return;
            };
            diff.inline = inline;
            diff.wrap = wrap;
            if !diff.ready() {
                None
            } else if diff.source.editable() {
                diff.decor_at(revision, &document.content)
            } else {
                let staged = diff.staged.clone().unwrap_or_default();
                diff.decor_for(&staged)
            }
        };

        let toolbar_rect = Rect::from_min_size(full.min, vec2(full.width(), TOOLBAR_H));
        let mut toolbar = ui.new_child(
            UiBuilder::new()
                .id_salt("diff_editor_toolbar")
                .max_rect(toolbar_rect.shrink2(vec2(10.0, 0.0)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        toolbar.set_clip_rect(toolbar_rect.intersect(ui.clip_rect()));
        let toolbar_action =
            self.diff_toolbar(&mut toolbar, index, decor.as_deref(), split_possible);
        ui.painter().hline(
            full.x_range(),
            toolbar_rect.bottom() - 0.5,
            Stroke::new(1.0, c_border_subtle()),
        );
        ui.allocate_rect(full, Sense::hover());
        match toolbar_action {
            Some(ToolbarAction::Close) => {
                self.close_document_diff(index);
                return;
            }
            Some(ToolbarAction::Jump(forward)) => self.jump_to_change(index, forward),
            Some(ToolbarAction::CommentSelection((start, end), changes)) => {
                self.comment_on_selection(&ctx, index, start, end, &changes);
            }
            None => {}
        }
        if let Some(forward) = ui.input_mut(super::editor_body::take_modification_key) {
            self.jump_to_change(index, forward);
        }

        let Some(decor) = decor else {
            let document = &self.conv.editor.documents[index];
            let message = document
                .diff
                .as_ref()
                .and_then(|diff| diff.error.clone())
                .map_or_else(
                    || "Loading diff…".to_owned(),
                    |error| format!("Cannot compare with Git: {error}"),
                );
            ui.painter().text(
                body.min + vec2(16.0, 16.0),
                egui::Align2::LEFT_TOP,
                message,
                FontId::proportional(FS_SMALL),
                c_text_muted(),
            );
            return;
        };

        let editable = self.conv.editor.documents[index]
            .diff
            .as_ref()
            .is_some_and(|diff| diff.source.editable());
        let (old_rect, new_rect) = if inline {
            (None, body)
        } else {
            let half = ((body.width() - RULER_W) / 2.0).floor();
            (
                Some(Rect::from_min_size(body.min, vec2(half, body.height()))),
                Rect::from_min_max(pos2(body.left() + half + 1.0, body.top()), body.max),
            )
        };

        // The sides are lined up by how tall their lines are laid out, so the read-only
        // panes are measured before the editor (or the staged pane) lays itself out.
        if let Some(diff) = self.conv.editor.documents[index].diff.as_mut() {
            if let Some(old_rect) = old_rect {
                let base = diff.base.clone().unwrap_or_default();
                diff.base_job(&extension, &ctx);
                let job = diff.base_job.as_ref().map(|(_, job)| job);
                pane::measure(ui, old_rect, &base, diff.version, job, wrap, &mut diff.left);
            }
            if !editable {
                let staged = diff.staged.clone().unwrap_or_default();
                diff.staged_job(&extension, &ctx);
                let job = diff.staged_job.as_ref().map(|(_, job)| job);
                let rect = staged_pane_rect(new_rect);
                pane::measure(ui, rect, &staged, diff.version, job, wrap, &mut diff.right);
                diff.align_staged(ui, &decor);
            }
        }
        self.reveal_pending_change(index, &decor, body.height());
        if editable {
            ui.scope_builder(UiBuilder::new().max_rect(new_rect), |ui| {
                self.render_editor_body(ui);
            });
        } else {
            self.render_staged_pane(ui, index, new_rect, &decor, &extension, inline);
        }
        // An edit the editor just laid out has newer changes than `decor`: the base pane and the
        // block buttons go by the ones the alignment (and its spans) were built from.
        let decor = match self.conv.editor.documents[index].diff.as_ref() {
            Some(diff) => diff.aligned_decor(&decor),
            None => decor,
        };
        if let Some(old_rect) = old_rect {
            let document = &mut self.conv.editor.documents[index];
            let Some(diff) = document.diff.as_mut() else {
                return;
            };
            let base = diff.base.clone().unwrap_or_default();
            let version = diff.version;
            diff.base_job(&extension, &ctx);
            let scroll_y = diff.scroll_y;
            let alignment = diff.alignment();
            let alignment_generation = diff.alignment_generation;
            let output = pane::readonly_pane(
                ui,
                old_rect,
                pane::PaneInput {
                    id: ui.id().with(("diff_base_pane", index)),
                    text: &base,
                    text_version: version,
                    job: diff.base_job.as_ref().map(|(_, job)| job),
                    wrap,
                    side: Side::Old,
                    inline: false,
                    decor: &decor,
                    alignment: &alignment,
                    alignment_generation,
                    zones: None,
                    scroll_y,
                    // The editor (or the staged pane) scrolls the diff.
                    keep_place: false,
                },
                &mut diff.left,
            );
            diff.frame.old_spans = output.spans;
            diff.frame.old_clip = output.clip;
            if output.wheel_y != 0.0 {
                let max = (output.content_h - output.viewport_h).max(0.0);
                let target = (scroll_y - output.wheel_y).clamp(0.0, max);
                if editable {
                    diff.scroll_request = Some(target);
                } else {
                    diff.scroll_y = target;
                }
                ui.ctx().request_repaint();
            }
            ui.painter().vline(
                old_rect.right() + 0.5,
                body.y_range(),
                Stroke::new(1.0, c_border()),
            );
        } else if let Some(diff) = self.conv.editor.documents[index].diff.as_mut() {
            diff.frame.old_spans.clear();
        }

        if let Some(action) = self.diff_block_buttons(ui, index, &decor) {
            self.apply_diff_block(ui.ctx(), index, &decor, action);
        }
    }

    /// Both sides of a staged diff are Git's: the index text is shown read-only.
    fn render_staged_pane(
        &mut self,
        ui: &mut Ui,
        index: usize,
        rect: Rect,
        decor: &DiffDecor,
        extension: &str,
        inline: bool,
    ) {
        let ctx = ui.ctx().clone();
        let Some(diff) = self.conv.editor.documents[index].diff.as_mut() else {
            return;
        };
        let staged = diff.staged.clone().unwrap_or_default();
        let base = diff.base.clone().unwrap_or_default();
        diff.staged_job(extension, &ctx);
        diff.base_job(extension, &ctx);
        let pane_rect = staged_pane_rect(rect);
        let alignment = diff.alignment();
        let wrap = diff.wrap;
        let output = pane::readonly_pane(
            ui,
            pane_rect,
            pane::PaneInput {
                id: ui.id().with(("diff_staged_pane", index)),
                text: &staged,
                text_version: diff.version,
                job: diff.staged_job.as_ref().map(|(_, job)| job),
                wrap,
                side: Side::New,
                inline,
                decor,
                alignment: &alignment,
                alignment_generation: diff.alignment_generation,
                zones: inline.then(|| ZoneText {
                    base: &base,
                    base_job: diff.base_job.as_ref().map(|(_, job)| job),
                    line_starts: &diff.base_starts,
                    wrap_width: diff.right.wrap_width,
                }),
                scroll_y: diff.scroll_y,
                keep_place: true,
            },
            &mut diff.right,
        );
        diff.scroll_y = output.scroll_y;
        let max = (output.content_h - output.viewport_h).max(0.0);
        if output.wheel_y != 0.0 {
            diff.scroll_y = (diff.scroll_y - output.wheel_y).clamp(0.0, max);
            ui.ctx().request_repaint();
        }
        diff.scroll_y = diff.scroll_y.min(max);
        let content_top = output.clip.top() - diff.scroll_y;
        let spans: Vec<_> = output
            .spans
            .iter()
            .zip(&decor.changes)
            .map(|(&(top, bottom), change)| {
                (
                    top - content_top,
                    bottom - content_top,
                    !change.old_lines.is_empty(),
                    !change.new_lines.is_empty(),
                )
            })
            .collect();
        diff.frame.new_spans = output.spans;
        diff.frame.new_clip = output.clip;
        let ruler_rect = Rect::from_min_max(pos2(pane_rect.right(), rect.top()), rect.max);
        if let Some(y) = decor::ruler(
            ui,
            ruler_rect,
            &spans,
            output.content_h,
            output.viewport_h,
            diff.scroll_y,
        ) {
            diff.scroll_y = y;
            ui.ctx().request_repaint();
        }
    }

    /// Once the changes are known, bring the requested one into view.
    fn reveal_pending_change(&mut self, index: usize, decor: &DiffDecor, viewport_h: f32) {
        let document = &mut self.conv.editor.documents[index];
        let Some(diff) = document.diff.as_mut() else {
            return;
        };
        let Some(line) = diff.reveal.take() else {
            return;
        };
        let target = line
            .and_then(|line| decor.change_at_new_line(line))
            .or((!decor.changes.is_empty()).then_some(0));
        let Some(target) = target else {
            return;
        };
        if diff.source.editable() {
            let line = decor.changes[target].new_start;
            let byte = line_start_byte(&document.content, line);
            self.conv.editor.navigation_target = Some((document.path.clone(), byte..byte));
        } else {
            let top = diff
                .alignment
                .change_top(target, &decor.changes[target], &diff.right.lines);
            diff.scroll_y = (top - viewport_h / 3.0).max(0.0);
        }
    }

    /// F7 / Shift+F7: the next or previous change from the caret (or the viewport).
    fn jump_to_change(&mut self, index: usize, forward: bool) {
        let caret_char = self.conv.editor.navigation_cursor_char;
        let document = &mut self.conv.editor.documents[index];
        let revision = document.content_revision;
        let Some(diff) = document.diff.as_mut() else {
            return;
        };
        if diff.source.editable() {
            let Some(decor) = diff.decor_at(revision, &document.content) else {
                return;
            };
            let byte = super::editor_logic::char_index_to_byte(&document.content, caret_char);
            let caret_line = document.content[..byte].matches('\n').count();
            let starts = decor.changes.iter().map(|change| change.new_start);
            let target = if forward {
                starts
                    .clone()
                    .find(|start| *start > caret_line)
                    .or(starts.clone().next())
            } else {
                starts
                    .clone()
                    .rev()
                    .find(|start| *start < caret_line)
                    .or(starts.clone().next_back())
            };
            if let Some(line) = target {
                let byte = line_start_byte(&document.content, line);
                self.conv.editor.navigation_target = Some((document.path.clone(), byte..byte));
                self.conv.editor.focus_editor_next_frame = true;
            }
        } else {
            let spans = &diff.frame.new_spans;
            let clip = diff.frame.new_clip;
            let anchor = clip.top() + clip.height() / 3.0;
            let target = if forward {
                spans
                    .iter()
                    .find(|(top, _)| *top > anchor + 1.0)
                    .or(spans.first())
            } else {
                spans
                    .iter()
                    .rev()
                    .find(|(top, _)| *top < anchor - 1.0)
                    .or(spans.last())
            };
            if let Some(&(top, _)) = target {
                diff.scroll_y = (diff.scroll_y + top - anchor).max(0.0);
            }
        }
    }

    fn diff_toolbar(
        &mut self,
        ui: &mut Ui,
        index: usize,
        decor: Option<&DiffDecor>,
        split_possible: bool,
    ) -> Option<ToolbarAction> {
        let mut action = None;
        let diff = self.conv.editor.documents[index].diff.as_ref()?;
        let path = diff.relative.clone();
        let base_label = diff.source.base_label();
        let editable = diff.source.editable();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if toolbar_icon(ui, ICON_CLOSE, "Close diff, keep editing the file", true).clicked() {
                action = Some(ToolbarAction::Close);
            }
            ui.add_space(6.0);
            let selection = self
                .conv
                .editor
                .editor_selection_chars
                .filter(|(start, end)| start < end);
            if let Some(decor) = decor
                && let Some(selection) = selection
                && editable
                && crate::ui::chrome::mini_button(ui, "Comment on selection")
                    .on_hover_text(
                        "Comment on the selected lines for the agent; comments go out with your next message",
                    )
                    .clicked()
            {
                action = Some(ToolbarAction::CommentSelection(selection, decor.changes.clone()));
            }
            ui.add_space(6.0);
            let inline = self.conv.editor.diff_inline || !split_possible;
            if segment(ui, "Inline", inline, true, "Show changes in one column").clicked() {
                self.conv.editor.diff_inline = true;
            }
            let split_hint = if split_possible {
                "Show old and new side by side"
            } else {
                "Too narrow for side by side"
            };
            if segment(ui, "Split", !inline, split_possible, split_hint).clicked() {
                self.conv.editor.diff_inline = false;
            }
            ui.add_space(6.0);
            // The editor's own word wrap (View > Word Wrap), as in VS Code's diff editor.
            let word_wrap = self.conv.settings.editor.word_wrap;
            let wrap_hint = if word_wrap {
                "Stop wrapping long lines"
            } else {
                "Wrap long lines"
            };
            if segment(ui, "Wrap", word_wrap, true, wrap_hint).clicked() {
                self.toggle_word_wrap();
            }
            ui.add_space(6.0);
            let has_changes = decor.is_some_and(|decor| !decor.changes.is_empty());
            if toolbar_icon(ui, ICON_ANGLE_DOWN, "Next change (F7)", has_changes).clicked() {
                action = Some(ToolbarAction::Jump(true));
            }
            if toolbar_icon(ui, ICON_ANGLE_UP, "Previous change (Shift+F7)", has_changes).clicked()
            {
                action = Some(ToolbarAction::Jump(false));
            }
            ui.add_space(4.0);
            if let Some(decor) = decor {
                for (count, sign, color) in [
                    (decor.removed, '−', c_diff_del_fg()),
                    (decor.added, '+', c_diff_add_fg()),
                ] {
                    if count > 0 {
                        ui.label(
                            egui::RichText::new(format!("{sign}{count}"))
                                .monospace()
                                .size(FS_TINY)
                                .color(color),
                        );
                    }
                }
            }
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(base_label)
                    .size(FS_TINY)
                    .color(c_text_faint()),
            );
            toolbar_title(ui, path_title_job(&path));
        });
        action
    }

    /// Open a comment on the lines of document `index` that chars `start..end` cover.
    fn comment_on_selection(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        start: usize,
        end: usize,
        changes: &[Change],
    ) {
        let document = &self.conv.editor.documents[index];
        let Some(diff) = document.diff.as_ref() else {
            return;
        };
        let content = &document.content;
        let byte = |chars: usize| {
            content
                .char_indices()
                .nth(chars)
                .map_or(content.len(), |(i, _)| i)
        };
        let (from, to) = (byte(start), byte(end));
        let first = content[..from].matches('\n').count();
        let last = first
            + content[from..to]
                .trim_end_matches('\n')
                .matches('\n')
                .count();
        let root = self.active_workspace().root_path.clone();
        let target = crate::app::review_comments::lines_target(
            &root,
            &diff.relative,
            &diff.source.comparison_label(),
            content,
            (first, last),
            changes,
        );
        let anchor = ctx
            .pointer_latest_pos()
            .unwrap_or_else(|| ctx.content_rect().center());
        self.open_comment_draft(target, anchor);
    }

    /// The hovered change's actions, over the top right of its new side.
    fn diff_block_buttons(
        &mut self,
        ui: &mut Ui,
        index: usize,
        decor: &DiffDecor,
    ) -> Option<(BlockAction, usize)> {
        let diff = self.conv.editor.documents[index].diff.as_ref()?;
        let actions = diff.source.actions();
        let pointer = ui.input(|i| i.pointer.hover_pos())?;
        let frame = &diff.frame;
        let in_spans = |spans: &[(f32, f32)], clip: Rect| {
            clip.contains(pointer)
                .then(|| {
                    spans.iter().position(|&(top, bottom)| {
                        top <= pointer.y && pointer.y < bottom.max(top + 4.0)
                    })
                })
                .flatten()
        };
        let change = in_spans(&frame.new_spans, frame.new_clip)
            .or_else(|| in_spans(&frame.old_spans, frame.old_clip))?;
        decor.changes.get(change)?;
        let &(top, bottom) = frame.new_spans.get(change)?;
        let clip = frame.new_clip;
        let line_h = crate::theme::editor_line_height();
        // Keep the buttons inside the viewport when the change starts above it.
        let top = top.max(clip.top()).min(bottom.max(top + line_h) - line_h);
        if top > clip.bottom() - line_h {
            return None;
        }
        let mut right = clip.right() - 8.0;
        let mut clicked = None;
        let painter = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
        let galleys: Vec<_> = actions
            .iter()
            .rev()
            .map(|&block_action| {
                let (icon, label, hover) = block_action.label();
                let mut job = LayoutJob::default();
                job.append(
                    icon,
                    0.0,
                    TextFormat::simple(FontId::new(FS_TINY, icon_font()), c_text()),
                );
                job.append(
                    label,
                    4.0,
                    TextFormat::simple(FontId::proportional(FS_TINY), c_text()),
                );
                (block_action, label, hover, painter.layout_job(job))
            })
            .collect();
        // An opaque strip under the buttons, so the code of that line doesn't run through them.
        let width: f32 = galleys.iter().map(|g| g.3.size().x + 16.0).sum();
        painter.rect_filled(
            Rect::from_min_max(
                pos2(right - width - 8.0, top),
                pos2(clip.right(), top + line_h),
            ),
            egui::CornerRadius::same(4),
            c_bg_main(),
        );
        for (block_action, label, hover, galley) in galleys {
            let rect = Rect::from_min_size(
                pos2(right - galley.size().x - 12.0, top + 1.0),
                vec2(galley.size().x + 12.0, line_h - 2.0),
            );
            right = rect.left() - 4.0;
            let response = ui
                .interact(
                    rect,
                    ui.id().with(("diff_editor_block", index, change, label)),
                    Sense::click(),
                )
                .on_hover_text(hover);
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
            painter.rect(
                rect,
                egui::CornerRadius::same(4),
                if response.hovered() {
                    c_row_hover()
                } else {
                    c_bg_elevated()
                },
                Stroke::new(1.0, c_border()),
                egui::StrokeKind::Inside,
            );
            painter.galley(
                pos2(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0),
                galley,
                c_text(),
            );
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                clicked = Some((block_action, change));
            }
        }
        clicked
    }

    fn apply_diff_block(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        decor: &DiffDecor,
        (action, change): (BlockAction, usize),
    ) {
        let Some(change) = decor.changes.get(change) else {
            return;
        };
        let Some(diff) = self.conv.editor.documents[index].diff.as_ref() else {
            return;
        };
        let relative = diff.relative.clone();
        let source = diff.source.clone();
        match action {
            BlockAction::Comment => {
                let root = self.active_workspace().root_path.clone();
                let target = crate::app::review_comments::change_target(
                    &root,
                    &relative,
                    &source.comparison_label(),
                    change,
                );
                let anchor = ctx
                    .pointer_latest_pos()
                    .unwrap_or_else(|| ctx.content_rect().center());
                self.open_comment_draft(target, anchor);
            }
            BlockAction::Stage => {
                self.request(crate::git::GitOp::ApplyBlock(crate::git::BlockEdit {
                    path: relative,
                    target: crate::git::BlockTarget::Index,
                    start: change.old_start + 1,
                    expected: change.old_lines.clone(),
                    replacement: change.new_lines.clone(),
                }))
            }
            BlockAction::Unstage => {
                self.request(crate::git::GitOp::ApplyBlock(crate::git::BlockEdit {
                    path: relative,
                    target: crate::git::BlockTarget::Index,
                    start: change.new_start + 1,
                    expected: change.new_lines.clone(),
                    replacement: change.old_lines.clone(),
                }));
            }
            BlockAction::Discard => {
                let was_clean = !self.conv.editor.documents[index].is_dirty();
                let edit = crate::git::BlockEdit {
                    path: relative,
                    target: crate::git::BlockTarget::WorkTree,
                    start: change.new_start + 1,
                    expected: change.new_lines.clone(),
                    replacement: change.old_lines.clone(),
                };
                if let Err(error) = self.edit_document_block(ctx, index, &edit) {
                    self.conv.editor.error = Some(error);
                    return;
                }
                // A clean file stays in step with the disk, like Git's discard; the edit is
                // still one undo step in the buffer.
                if was_clean
                    && source != DiffSource::Unsaved
                    && let Err(error) = self.save_editor_document(index, false)
                {
                    self.conv.editor.error = Some(error);
                }
            }
        }
    }

    /// In the plain editor, clicking a change marker in the gutter opens the diff at it.
    pub(super) fn gutter_marker_click(
        &mut self,
        ui: &mut Ui,
        index: usize,
        gutter_rect: Rect,
        visible: &[(usize, f32)],
        markers: &[GitLineChange],
    ) {
        const MARKER_HIT_W: f32 = 10.0;
        let line_h = crate::theme::editor_line_height();
        let strip = Rect::from_min_max(
            gutter_rect.left_top(),
            pos2(gutter_rect.left() + MARKER_HIT_W, gutter_rect.bottom()),
        )
        .intersect(ui.clip_rect());
        let response = ui.interact(strip, ui.id().with("diff_marker_strip"), Sense::click());
        let marked = response
            .hover_pos()
            .and_then(|pos| {
                visible
                    .iter()
                    .find(|(_, center)| (pos.y - center).abs() <= line_h * 0.5)
                    .map(|(line, _)| *line)
            })
            .filter(|line| markers.iter().any(|marker| marker.line == *line));
        let Some(line) = marked else {
            return;
        };
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let response = response.on_hover_text("Show change");
        if response.clicked() {
            let source = self.gutter_diff_source();
            self.open_document_diff(index, source, Some(line));
        }
    }
}

enum ToolbarAction {
    Close,
    Jump(bool),
    /// Comment on the selected chars `(start, end)`, with the changes at that moment.
    CommentSelection((usize, usize), Vec<Change>),
}

/// The staged pane's part of the new side's `rect`: the overview ruler is right of it.
fn staged_pane_rect(rect: Rect) -> Rect {
    Rect::from_min_max(rect.min, pos2(rect.right() - RULER_W, rect.bottom()))
}

/// Byte offset where 0-based `line` starts (end of text past the last line).
fn line_start_byte(content: &str, line: usize) -> usize {
    content.split_inclusive('\n').take(line).map(str::len).sum()
}
