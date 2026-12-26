//! Find and replace in the text editor: the search of each group, and its bar over the text.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Rect, vec2};

use crate::app::state::EditorState;
use crate::text_find::is_query;
use crate::ui::find_bar::{FindBar, FindBarState, FindCount, FindOption};

use super::super::OxiApp;
use super::editor_logic::{char_index_to_byte, clamp_byte_range};
use super::editor_paint::byte_range_rects;
use super::{DocumentId, EditorLayoutCache, EditorPane, FindOptions, FindResults, find_matches};

/// Matches of the Find query in one document revision.
pub(crate) struct FindCache {
    path: PathBuf,
    revision: u64,
    content_len: usize,
    query: String,
    options: FindOptions,
    results: Arc<FindResults>,
}

/// An editor group's search, and the state of its find bar. Closing the bar keeps the query and the
/// options.
#[derive(Default)]
pub(crate) struct EditorFind {
    /// With the query and the replacement.
    pub(in crate::app) bar: FindBarState,
    pub(in crate::app) options: FindOptions,
    /// The document searched last. The rest is about its matches.
    document: Option<DocumentId>,
    /// The current one of the matches.
    pub(in crate::app) current: usize,
    /// Byte offset the incremental search starts from: the editor selection when Find opened.
    origin_byte: usize,
    /// Matches for the document, reused until its text, the query or the options change.
    cache: Option<FindCache>,
    /// Whether the search or the user went to the current match: closing Find selects it.
    navigated: bool,
    /// Whether the current match was in view when Find opened, or was gone to since. The next step
    /// goes on from it, and otherwise to it.
    seen: bool,
    /// The bar or its Replace row just opened over the text, or another document came under it: see
    /// on the next frame where the match shows.
    just_opened: bool,
    /// The bar is at the bottom until the next match: it opened over the current one.
    at_bottom: bool,
    /// Where the text was drawn, for the bar that is drawn over it next.
    pub(super) view: Option<FindView>,
    /// Move the editor caret to the current match on the next render of this document. In another
    /// one, which came to the front since, it is another text.
    pub(super) select_pending: Option<DocumentId>,
    /// Reveal the current match without moving the editor caret or taking focus from Find.
    pub(super) reveal_pending: bool,
    /// Return keyboard focus to the editor after Find is closed, preserving its current match.
    pub(in crate::app) focus_editor_pending: bool,
}

/// Where the text the find bar is over was last drawn, on screen.
pub struct FindView {
    /// The room for the bar: the line numbers and the text, without what is right of them.
    pub(super) pane: Rect,
    /// The part of `pane` the text scrolls in.
    pub(super) text: Rect,
    /// The whole text, also what is scrolled out of `text`.
    pub(super) content: Rect,
    /// The current match.
    pub(super) current: Option<Rect>,
}

impl FindView {
    /// Whether the current match is so far up in the text that no scrolling gets it from under a
    /// bar that covers `bar`.
    fn stuck_under(&self, bar: Rect) -> bool {
        let unscrolled = vec2(0.0, self.text.top() - self.content.top());
        self.current
            .is_some_and(|found| found.translate(unscrolled).intersects(bar))
    }

    /// What to scroll to the middle of the view to have the current match in the middle of what
    /// the bar leaves free of it. `bar` is what an open bar covers at the top.
    pub(super) fn scroll_target(&self, bar: Option<Rect>) -> Option<Rect> {
        let mut found = self.current?;
        let covered = bar.map_or(0.0, |bar| bar.height());
        // Of a match that is larger than the room for it, the start.
        let room = vec2(self.text.width(), self.text.height() - covered);
        found.max = found.max.min(found.min + room.max(vec2(1.0, 1.0)));
        // It also scrolls sideways, which can bring the match under the bar.
        let hidden = (self.content.width() - self.text.width()).max(0.0);
        let before = found.center().x - self.content.left() - self.text.width() / 2.0;
        let sideways = self.text.left() - before.clamp(0.0, hidden) - self.content.left();
        let there = Self {
            current: Some(found.translate(vec2(sideways, 0.0))),
            ..*self
        };
        let at_bottom = bar.is_some_and(|bar| there.stuck_under(bar));
        let off_middle = if at_bottom { covered } else { -covered } / 2.0;
        Some(found.translate(vec2(0.0, off_middle)))
    }
}

/// The match at the bytes `range` of `content`, laid out in `galley` at `origin`. The match can
/// be of the text before what was typed in this frame.
pub(super) fn match_rect(
    galley: &egui::Galley,
    origin: egui::Pos2,
    content: &str,
    range: &Range<usize>,
) -> Rect {
    let range = clamp_byte_range(content, range);
    let rows = byte_range_rects(galley, origin, content, &range);
    rows.into_iter().reduce(Rect::union).unwrap_or_else(|| {
        // Nothing to see, as in a fold.
        let start = super::editor_text::char_index(content, range.start);
        galley
            .pos_from_cursor(egui::text::CCursor::new(start))
            .translate(origin.to_vec2())
    })
}

impl EditorState {
    /// Matches of the pane's Find query in its document. Cached per document revision, so the
    /// bar and the editor share one search per edit instead of rescanning every frame.
    pub(crate) fn find_results(&mut self, pane: &EditorPane) -> Arc<FindResults> {
        let (group, Some(document)) = self.parts_of(pane) else {
            return Arc::default();
        };
        if let Some(cache) = &group.find.cache
            && cache.revision == document.content_revision
            && cache.content_len == document.content.len()
            && cache.path == document.path
            && cache.options == group.find.options
            && cache.query == group.find.bar.query
        {
            return Arc::clone(&cache.results);
        }
        let results = Arc::new(find_matches(
            &document.content,
            &group.find.bar.query,
            group.find.options,
        ));
        group.find.cache = Some(FindCache {
            path: document.path.clone(),
            revision: document.content_revision,
            content_len: document.content.len(),
            query: group.find.bar.query.clone(),
            options: group.find.options,
            results: Arc::clone(&results),
        });
        results
    }

    /// Byte range of the pane's selection as of its last frame.
    fn selection_bytes(&self, pane: &EditorPane) -> Option<(usize, usize)> {
        let document = self.document_of(pane)?;
        let (start, end) = self.group_editor(pane).editor_selection_chars?;
        let start_byte = char_index_to_byte(&document.content, start);
        let end_byte =
            start_byte + char_index_to_byte(&document.content[start_byte..], end - start);
        Some((start_byte, end_byte))
    }

    /// The editor selection when it is short and on one line, to seed a search query.
    pub(crate) fn single_line_selection(&self, pane: &EditorPane) -> Option<String> {
        let (start, end) = self.selection_bytes(pane)?;
        let selected = self.document_of(pane)?.content.get(start..end)?;
        is_query(selected).then(|| selected.to_owned())
    }

    /// Whether the pane shows a text to search and replace in: no image, Markdown preview or
    /// diff between texts of Git's.
    pub(crate) fn searchable(&self, pane: &EditorPane) -> bool {
        self.document_of(pane).is_some_and(|document| {
            let diff = document.tab.diff.as_ref();
            document.media.is_none()
                && !document.shows_markdown_preview()
                && diff.is_none_or(|diff| diff.source.editable())
        })
    }

    /// Open the pane's bar (`replace` also shows the Replace row). A short single-line selection
    /// becomes the query, and the whole query is selected so typing replaces it. The text stays
    /// where it is, also when the current match doesn't show. Whether there is a text to search.
    pub(crate) fn open_find(
        &mut self,
        ctx: &egui::Context,
        pane: &EditorPane,
        replace: bool,
    ) -> bool {
        if !self.searchable(pane) {
            return false;
        }
        let caret = self.selection_bytes(pane).map(|(start, _)| start);
        let query = self.single_line_selection(pane);
        let document = self.document_of(pane).map(|document| document.view.id);
        let group = self.group_editor_mut(pane);
        // The text has no caret while the bar has the keys.
        let same_search = group.find.is_open()
            && caret.is_none_or(|caret| caret == group.find.origin_byte)
            && query
                .as_ref()
                .is_none_or(|query| *query == group.find.bar.query);
        group.find.bar.open(ctx, query);
        group.find.bar.replace_open |= replace;
        group.find.just_opened = true;
        if same_search {
            return true;
        }
        group.find.document = document;
        group.find.origin_byte = caret.unwrap_or(0);
        group.find.select_pending = None;
        group.find.focus_editor_pending = false;
        self.find_from_caret(pane);
        true
    }

    /// Makes the first match from where the caret was when Find opened the current one, without
    /// going to it. Whether there is one.
    fn find_from_caret(&mut self, pane: &EditorPane) -> bool {
        let results = self.find_results(pane);
        let group = self.group_editor_mut(pane);
        let origin = group.find.origin_byte;
        let mut ranges = results.ranges.iter();
        group.find.current = ranges.position(|range| range.start >= origin).unwrap_or(0);
        group.find.navigated = false;
        group.find.seen = false;
        group.find.reveal_pending = false;
        group.find.at_bottom = false;
        !results.ranges.is_empty()
    }

    /// The query or an option changed: goes to the first match from the caret. The caret is left
    /// alone, so the bar keeps the keys.
    fn find_as_typed(&mut self, pane: &EditorPane) {
        if self.find_from_caret(pane) {
            let group = self.group_editor_mut(pane);
            group.find.go_to_match(group.find.current);
        }
    }

    /// Move to the next/previous match, wrapping around the document. While the bar is open
    /// this steps through the results; otherwise (F3 / Cmd+G) it continues from the editor
    /// selection and selects the match in the editor. Returns whether anything matched.
    pub(crate) fn find_step(&mut self, pane: &EditorPane, forward: bool) -> bool {
        let results = self.find_results(pane);
        let count = results.ranges.len();
        if count == 0 {
            return false;
        }
        let selection = self.selection_bytes(pane);
        let document = self.document_of(pane).map(|document| document.view.id);
        let group = self.group_editor_mut(pane);
        let open = group.find.is_open();
        let active = group.find.current.min(count - 1);
        let next = if open && group.find.seen {
            if forward {
                (active + 1) % count
            } else {
                active.checked_sub(1).unwrap_or(count - 1)
            }
        } else {
            let (start, end) = if open {
                (group.find.origin_byte, group.find.origin_byte)
            } else {
                selection.unwrap_or((0, 0))
            };
            if forward {
                results
                    .ranges
                    .iter()
                    .position(|range| range.start >= end)
                    .unwrap_or(0)
            } else {
                results
                    .ranges
                    .iter()
                    .rposition(|range| range.end <= start)
                    .unwrap_or(count - 1)
            }
        };
        group.find.go_to_match(next);
        if !open {
            group.find.select_pending = document;
            group.find.focus_editor_pending = true;
        }
        true
    }

    /// Close the bar and return the focus to the editor, with the match gone to selected.
    pub(crate) fn close_find(&mut self, pane: &EditorPane) {
        let group = self.group_editor_mut(pane);
        group.find.bar.close();
        group.find.just_opened = false;
        group.find.at_bottom = false;
        group.find.reveal_pending = false;
        let searched = group.find.document;
        group.find.select_pending = searched.filter(|_| group.find.navigated);
        group.find.focus_editor_pending = true;
    }

    /// Replace the current match and move to the following one. Before it was seen this only
    /// goes to it, so the user sees what will be replaced (Sublime behaviour).
    fn replace_current(&mut self, pane: &EditorPane) {
        let results = self.find_results(pane);
        if results.ranges.is_empty() {
            return;
        }
        if !self.group_editor(pane).find.seen {
            self.find_step(pane, true);
            return;
        }
        let (group, Some(document)) = self.parts_of(pane) else {
            return;
        };
        let range = results.ranges[group.find.current.min(results.ranges.len() - 1)].clone();
        let text = results.replacement_for(&document.content, &range, &group.find.bar.replacement);
        document.content.replace_range(range.clone(), &text);
        mark_edited(document);
        // Continue after the inserted text, so a replacement containing the query is not
        // matched again.
        let resume = range.start + text.len();
        let results = self.find_results(pane);
        let mut ranges = results.ranges.iter();
        let next = ranges.position(|next| next.start >= resume).unwrap_or(0);
        if results.ranges.is_empty() {
            self.find_from_caret(pane);
        } else {
            self.group_editor_mut(pane).find.go_to_match(next);
        }
    }

    /// Replace every match in one pass.
    fn replace_all(&mut self, pane: &EditorPane) {
        let results = self.find_results(pane);
        if results.ranges.is_empty() {
            return;
        }
        let (group, Some(document)) = self.parts_of(pane) else {
            return;
        };
        let mut replaced = String::with_capacity(document.content.len());
        let mut copied = 0;
        for range in &results.ranges {
            replaced.push_str(&document.content[copied..range.start]);
            replaced.push_str(&results.replacement_for(
                &document.content,
                range,
                &group.find.bar.replacement,
            ));
            copied = range.end;
        }
        replaced.push_str(&document.content[copied..]);
        document.content = replaced;
        mark_edited(document);
        self.find_from_caret(pane);
    }
}

fn mark_edited(document: &mut crate::app::state::EditorDocument) {
    document.content_revision = document.content_revision.wrapping_add(1);
    document.dirty = document.content != document.saved_content;
    document.tab.layout_cache = EditorLayoutCache::default();
    document.tab.minimap_cache = None;
}

impl EditorFind {
    pub(crate) fn is_open(&self) -> bool {
        self.bar.is_open()
    }

    /// Makes match `index` the current one and scrolls to it.
    fn go_to_match(&mut self, index: usize) {
        self.current = index;
        self.navigated = true;
        self.seen = true;
        self.reveal_pending = true;
        self.at_bottom = false;
    }

    /// Sees where the current match shows, once the bar or its Replace row opened over the text.
    /// The text doesn't move for that: over the match, the bar goes to the bottom.
    fn look_at_match(&mut self, view: &FindView) {
        self.at_bottom = false;
        let Some(found) = view.current else {
            return;
        };
        // egui rounds where it puts the text to whole pixels.
        self.seen |= view.text.expand(1.0).contains_rect(found);
        let top = self.bar.top_area(view.pane);
        if found.intersects(top) {
            let bottom = top.translate(vec2(0.0, view.pane.height() - top.height()));
            self.at_bottom = !found.intersects(bottom);
            // In a low pane only scrolling helps.
            self.reveal_pending |= !self.at_bottom;
        }
    }
}

impl OxiApp {
    /// Escape with `pane`'s find bar open: closes what the bar has open, then the bar.
    pub(crate) fn escape_find(&mut self, ctx: &egui::Context, pane: &EditorPane) {
        let editor = &mut self.conv.editor;
        if editor.group_editor_mut(pane).find.bar.escape(ctx) {
            editor.close_find(pane);
        }
    }

    /// The open find bar of `pane`'s group, over the text that was just drawn. Nothing while no
    /// text to search shows, as before a diff has loaded.
    pub(super) fn render_find_bar(&mut self, ctx: &egui::Context, pane: &EditorPane) {
        let editor = &mut self.conv.editor;
        let Some(view) = editor.group_editor_mut(pane).find.view.take() else {
            return;
        };
        let follows = editor.follows(pane);
        let results = editor.find_results(pane);
        let total = results.ranges.len();
        let document = editor.document_of(pane).map(|document| document.view.id);
        let another = editor.group_editor(pane).find.document != document;
        if another {
            // Another tab came to the front under the open bar.
            let caret = editor.selection_bytes(pane).map_or(0, |(start, _)| start);
            let group = editor.group_editor_mut(pane);
            group.find.document = document;
            group.find.origin_byte = caret;
            editor.find_from_caret(pane);
        }
        let group = editor.group_editor_mut(pane);
        group.find.current = group.find.current.min(total.saturating_sub(1));
        if std::mem::take(&mut group.find.just_opened) {
            group.find.look_at_match(&view);
        }
        let find = &mut group.find;
        let replace_open = find.bar.replace_open;
        let shown = FindBar {
            id: egui::Id::new(("editor_find_bar", &pane.group)),
            hint: "Find",
            pane: view.pane,
            count: FindCount::new(results.error.is_some(), find.current, total),
            options: &mut FindOption::all(&mut find.options),
            replace: true,
            at_bottom: find.at_bottom || view.stuck_under(find.bar.top_area(view.pane)),
        }
        .show(ctx, &mut find.bar);
        if !follows && find.bar.has_focus() {
            // The keys are for the group in focus, also when that shows something without keys
            // of its own.
            ctx.memory_mut(|memory| memory.stop_text_input());
        }
        find.just_opened = another || find.bar.replace_open != replace_open;

        if shown.changed {
            editor.find_as_typed(pane);
        }
        if let Some(forward) = shown.step {
            editor.find_step(pane, forward);
        }
        if shown.replace_all {
            editor.replace_all(pane);
        } else if shown.replace {
            editor.replace_current(pane);
        }
        if shown.close {
            editor.close_find(pane);
        }
        let group = editor.group_editor(pane);
        if group.find.reveal_pending || group.find.just_opened || shown.replace_all || shown.close {
            // The text is drawn before the bar.
            ctx.request_repaint();
        }
        if (shown.replace_all || shown.replace)
            && let Some(index) = pane.document
            && editor
                .documents
                .get(index)
                .is_some_and(|document| document.is_scratchpad)
        {
            self.autosave_scratchpad(index);
        }
    }
}
