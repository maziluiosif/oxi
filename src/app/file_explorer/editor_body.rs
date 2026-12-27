//! Main text editor viewport, layout caching, gutter, and in-memory Git markers.

use std::{path::PathBuf, sync::Arc};

use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::{self, Margin, ScrollArea, TextEdit, Ui};

use crate::theme::*;
use crate::ui::diff_view::{RULER_W, Ruler, RulerMark};
use crate::ui::scrollbar::{Axis, Bar, LANE};

use super::super::OxiApp;
use super::super::add_to_chat::add_to_chat_label;
use super::editor_logic::{char_index_to_byte, live_git_line_changes};
use super::editor_paint::{
    byte_range_rects, caret_logical_line, editor_selection_rects, paint_bracket_underlines,
    paint_caret, paint_find_matches, paint_indent_guides, paint_selected_whitespace,
    paint_selection, paint_selection_matches, selected_logical_lines,
};
use super::editor_text::EditorText;
use super::find_replace::{FindView, match_rect};
use super::support::apply_definition_underline;
use super::{EditorLayoutCache, EditorPane, line_layout, minimap, syntax_window};

pub(super) type EditorScrollOutput = egui::scroll_area::ScrollAreaOutput<(
    Vec<(usize, f32)>,
    bool,
    Option<(usize, usize)>,
    Option<usize>,
    Option<usize>,
    Option<usize>,
    (usize, Option<f32>),
    bool,
    f32,
    egui::Id,
)>;

impl OxiApp {
    /// The text of the pane's document, with the bytes `reveal` selected and in view.
    pub(super) fn render_editor_body(
        &mut self,
        ui: &mut Ui,
        pane: &EditorPane,
        reveal: Option<std::ops::Range<usize>>,
    ) {
        let Some(index) = pane.document else {
            return;
        };
        let extension =
            super::status_info::document_language(&self.conv.editor.documents[index]).to_owned();
        super::editor_commands::set_indent_override(
            self.conv.editor.documents[index]
                .view
                .indent_override
                .clone(),
        );
        let prefs = self.conv.settings.editor.clone();
        let word_wrap = prefs.word_wrap;
        let navigation_supported = crate::code_nav::supports(&extension);
        if navigation_supported {
            self.prewarm_code_navigation(&extension);
        }
        // What commands ask of the editor, and the keys, are for the followed pane: another
        // one leaves them alone.
        let follows = self.conv.editor.follows(pane);
        let path = &self.conv.editor.documents[index].path;
        let navigation_target = self
            .conv
            .editor
            .navigation_target
            .take_if(|(target, _)| follows && target == path);
        let navigation_range = reveal.or(navigation_target.map(|(_, range)| range));
        let goto_definition_requested =
            follows && std::mem::take(&mut self.conv.editor.goto_definition_requested);
        // Keep match geometry for one extra frame while Find closes so Escape/X can
        // apply the current match caret before the bar disappears.
        let group = self.conv.editor.group_editor(pane);
        let find_open = group.find.is_open();
        let find_results = if find_open
            || group.find.select_pending.is_some()
            || group.find.focus_editor_pending
        {
            self.conv.editor.find_results(pane)
        } else {
            Arc::default()
        };
        let find_ranges: &[std::ops::Range<usize>] = &find_results.ranges;
        let document = self.conv.editor.documents[index].view.id;
        let group = self.conv.editor.group_editor_mut(pane);
        let active_find_match =
            (!find_ranges.is_empty()).then(|| group.find.current.min(find_ranges.len() - 1));
        let select_find_match =
            group.find.select_pending.take() == Some(document) && active_find_match.is_some();
        let reveal_find_match = group.find.reveal_pending && active_find_match.is_some();
        let focus_editor_for_find = std::mem::take(&mut group.find.focus_editor_pending);
        group.find.reveal_pending = false;
        let focus_editor_requested = follows
            && (std::mem::take(&mut self.conv.editor.focus_editor_next_frame)
                || focus_editor_for_find);
        let logical_line_count = self.conv.editor.documents[index]
            .tab
            .minimap_cache
            .as_ref()
            .map_or_else(
                || {
                    self.conv.editor.documents[index]
                        .content
                        .bytes()
                        .filter(|byte| *byte == b'\n')
                        .count()
                        + 1
                },
                |geometry| geometry.line_count,
            );
        let gutter_digits = logical_line_count.to_string().len().max(2) as f32;
        let digit_width = ui.fonts_mut(|fonts| {
            fonts
                .glyph_width(&crate::theme::editor_font(), '0')
                .max(crate::theme::editor_font_size() * 0.5)
        });
        const GIT_MARKER_WIDTH: f32 = 2.0;
        // Keep the line numbers at their original position while placing the slimmer Git
        // marker flush against the editor container's left boundary.
        const GUTTER_LEFT_PADDING: f32 = 10.0;
        const GUTTER_RIGHT_PADDING: f32 = 12.0;
        // Sublime's fold arrows sit between the line numbers and the text.
        // A diff pane has no folds: keep its numbers aligned with the base pane's.
        let fold_w = if self.conv.editor.documents[index].tab.diff.is_some() {
            0.0
        } else {
            14.0
        };
        let gutter_width = gutter_digits * digit_width
            + GUTTER_LEFT_PADDING
            + GUTTER_RIGHT_PADDING
            + GIT_MARKER_WIDTH
            + fold_w;
        let root = PathBuf::from(&self.active_workspace().root_path);
        let relative_path = self.conv.editor.documents[index]
            .path
            .strip_prefix(&root)
            .unwrap_or(&self.conv.editor.documents[index].path)
            .to_string_lossy()
            .replace('\\', "/");
        let full_git_highlight = self
            .conv
            .editor
            .git_full_highlight_path
            .as_ref()
            .is_some_and(|path| path == &self.conv.editor.documents[index].path);
        // Diff mode (see `diff_editor`): space inserted to line rows up with the base (soft wrap
        // in both layouts), and an overview ruler instead of the minimap.
        let diff_mode = {
            let document = &mut self.conv.editor.documents[index];
            let revision = document.content_revision;
            document
                .tab
                .diff
                .as_mut()
                .filter(|diff| diff.source.editable() && diff.ready())
                .map(|diff| {
                    let decor = diff.decor_at(revision, &document.content);
                    (
                        diff.inline,
                        diff.wrap,
                        diff.layout_key(),
                        diff.scroll_request.take(),
                        decor,
                    )
                })
        };
        let diff_key = diff_mode.as_ref().map_or(0, |(_, _, key, _, _)| *key);
        // Folds follow edits made at the caret (see `folding::Folds::shift`); a diff never folds.
        let (hidden_lines, fold_generation) = {
            let document = &mut self.conv.editor.documents[index];
            let view = &mut document.view;
            if view.fold_revision != document.content_revision {
                let delta = logical_line_count as isize - view.fold_line_count as isize;
                if !view.folds.is_empty() {
                    view.folds
                        .shift(view.last_caret_line, delta, logical_line_count);
                }
                if !view.bookmarks.is_empty() {
                    super::folding::shift_lines(
                        &mut view.bookmarks,
                        view.last_caret_line,
                        delta,
                        logical_line_count,
                    );
                }
                view.fold_revision = document.content_revision;
                view.fold_line_count = logical_line_count;
            }
            if diff_key == 0 {
                (view.folds.hidden(), view.folds.generation)
            } else {
                (Vec::new(), 0)
            }
        };
        let is_hidden = |line: usize| {
            let at = hidden_lines.partition_point(|range| range.end <= line);
            hidden_lines
                .get(at)
                .is_some_and(|range| range.contains(&line))
        };
        let diff_inline = diff_mode.as_ref().is_some_and(|(inline, ..)| *inline);
        let diff_wrap = diff_mode.as_ref().is_some_and(|(_, wrap, ..)| *wrap);
        let diff_scroll_request = diff_mode
            .as_ref()
            .and_then(|(_, _, _, request, _)| *request);
        let diff_decor = diff_mode.and_then(|(_, _, _, _, decor)| decor);
        // Review comments waiting to be sent, marked on the lines they cover.
        let comment_lines: Vec<(usize, usize, String)> = if diff_decor.is_some() {
            self.comments_on(&relative_path)
                .into_iter()
                .filter_map(|c| c.new_lines.map(|(a, b)| (a, b, c.note.clone())))
                .collect()
        } else {
            Vec::new()
        };
        let disk_git_line_changes = self
            .git_gutter_line_changes(&relative_path)
            .cloned()
            .unwrap_or_default();
        // Git itself only sees the saved file. When editing changes the number of lines,
        // project those disk-based markers onto the in-memory buffer so the gutter follows
        // inserted/deleted newlines without doing Git work on every keystroke.
        let git_line_changes = if let Some(decor) = &diff_decor {
            super::diff_editor::line_changes(decor, logical_line_count)
        } else if self.conv.editor.documents[index].is_dirty() {
            // Splits both texts into lines: once per edit (the cache is reset with the text),
            // not on every frame.
            let document = &mut self.conv.editor.documents[index];
            match &document.tab.layout_cache.live_git_lines {
                Some((disk, live)) if *disk == disk_git_line_changes => live.clone(),
                _ => {
                    let live = live_git_line_changes(
                        &disk_git_line_changes,
                        &document.saved_content,
                        &document.content,
                    );
                    document.tab.layout_cache.live_git_lines =
                        Some((disk_git_line_changes, live.clone()));
                    live
                }
            }
        } else {
            disk_git_line_changes
        };
        const MINIMAP_WIDTH: f32 = 96.0;
        let wraps = if diff_key != 0 { diff_wrap } else { word_wrap };
        let mut editor_view_size = ui.available_size();
        // Without soft wrap, a lane under the text holds its sideways scroll bar.
        if !wraps {
            editor_view_size.y -= LANE;
        }
        let minimap_width = if prefs.minimap { MINIMAP_WIDTH } else { 0.0 };
        let side_strip_width = if diff_key != 0 {
            RULER_W
        } else {
            minimap_width + LANE
        };
        let prospective_editor_width =
            (editor_view_size.x - gutter_width - side_strip_width).max(80.0);
        // Exact, not rounded: at fractional DPI (125%/150% on Windows) a sidebar drag moves the
        // width by sub-pixel steps that still re-wrap rows. Treating those frames as "no resize"
        // re-sampled the anchor from a shifted layout and the file crept away while dragging.
        //
        // Unwrapped, the width moves no rows and turning wrap on or off moves them all: the
        // anchor goes by the width the text wraps at (infinite when it doesn't).
        let prospective_width_bits = if wraps {
            prospective_editor_width.to_bits()
        } else {
            f32::INFINITY.to_bits()
        };
        let resize_anchor = self.conv.editor.documents[index]
            .tab
            .viewport_width_bits
            .filter(|width| *width != prospective_width_bits)
            .map(|_| self.conv.editor.documents[index].tab.viewport_anchor_line);
        self.conv.editor.documents[index].tab.viewport_width_bits = Some(prospective_width_bits);
        let mut goto_definition_byte = None;
        let mut editor_selection = None;
        let mut add_to_chat_picked = false;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            // The gutter is fixed, like Sublime's: horizontal scrolling only moves source text.
            let (_, gutter_rect) =
                ui.allocate_space(egui::vec2(gutter_width, editor_view_size.y.max(24.0)));
            ui.painter().vline(
                gutter_rect.right(),
                gutter_rect.y_range(),
                egui::Stroke::new(1.0, c_border_subtle()),
            );

            const EDITOR_TEXT_MARGIN: i8 = 8;
            let editor_view_width = prospective_editor_width;
            let editor_text_width =
                (editor_view_width.max(80.0) - f32::from(EDITOR_TEXT_MARGIN) * 2.0).max(1.0);
            let find_text = egui::Rect::from_min_size(
                gutter_rect.right_top(),
                egui::vec2(editor_view_width, gutter_rect.height()),
            );
            let find_pane = gutter_rect.union(find_text).intersect(ui.clip_rect());
            let find_bar_area = find_open.then(|| {
                self.conv
                    .editor
                    .group_editor(pane)
                    .find
                    .bar
                    .top_area(find_pane)
            });
            let mut find_view = FindView {
                pane: find_pane,
                text: find_text,
                content: find_text,
                current: None,
            };
            let scroll_output = ui
                .vertical(|ui| {
                    ui.set_width(editor_view_width);
                    ui.set_height(editor_view_size.y.max(24.0));
                    let mut scroll_area = ScrollArea::both()
                        .id_salt("text_editor_scroll")
                        // Its bars are drawn below: right of the minimap, and under the text.
                        .content_margin(egui::Margin::ZERO)
                        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
                        .auto_shrink([false, false]);
                    if let Some(offset) = diff_scroll_request {
                        scroll_area = scroll_area.vertical_scroll_offset(offset);
                    }
                    scroll_area.show(ui, |ui| {
                        let editor_size =
                            egui::vec2(editor_view_width.max(80.0), editor_view_size.y.max(24.0));
                        let document = &mut self.conv.editor.documents[index];
                        // Sublime's `scroll_past_end`: the last line can scroll up to the top.
                        // TextEdit takes its height from `desired_rows` (`min_size` only sets
                        // the width), so ask for enough rows to cover the text plus a view
                        // minus one line. The extra space still takes clicks and drags (mapped
                        // to the end of the text below). It trails the text by a frame, which
                        // only shows as one line of slack while typing.
                        let past_end_rows = match &document.tab.layout_cache.geometry {
                            Some(galley) if prefs.scroll_past_end && diff_key == 0 => {
                                let row_height = ui
                                    .fonts_mut(|fonts| {
                                        fonts.row_height(&crate::theme::editor_font())
                                    })
                                    .max(1.0);
                                // Scrolled fully down, the last row sits at the view's top:
                                // content (rows + 16 px margins) - view = text - row + 8.
                                let height =
                                    galley.rect.height() + editor_size.y - row_height - 8.0;
                                Some((height / row_height).floor() as usize)
                            }
                            _ => None,
                        };
                        let editor_id = ui.make_persistent_id("workspace_text_editor");
                        document.tab.text_edit = Some(editor_id);
                        self.conv
                            .editor
                            .text_edits
                            .insert(editor_id, document.view.id);
                        if !follows {
                            // Typing goes to the group in focus, also when that shows something
                            // without keys of its own (an image, a commit).
                            super::editor_commands::leave(ui, editor_id);
                        } else if let Some(old) = document.tab.unseen.take() {
                            super::documents::record_replacement(
                                ui.ctx(),
                                editor_id,
                                old,
                                &document.content,
                            );
                        }
                        // Sublime's typing model (multiple selections, auto-pairs, auto-indent)
                        // and editing commands (Cmd+/, Cmd+L, ...) run before TextEdit so it
                        // never sees their keys.
                        let chord_k = follows && super::editor_commands::chord_k(ui, editor_id);
                        // The completion list takes Up/Down/Enter/Tab while it is open.
                        let focused = ui.memory(|memory| memory.has_focus(editor_id));
                        let mut completed = false;
                        let list_pick = match document.tab.completion.as_mut() {
                            Some(open) if focused => match ui
                                .input_mut(|input| super::completion::take_list_keys(input, open))
                            {
                                Some(super::completion::ListKey::Accept(word)) => Some(word),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(word) =
                            list_pick.or_else(|| document.tab.completion_pick.take())
                            && let Some(open) = document.tab.completion.take()
                            && let Some(mut state) = TextEdit::load_state(ui.ctx(), editor_id)
                            && let Some(range) = state.cursor.char_range()
                        {
                            let caret =
                                char_index_to_byte(&document.content, range.primary.index.0);
                            if open.start <= caret && caret <= document.content.len() {
                                document.content.replace_range(open.start..caret, &word);
                                let caret =
                                    egui::text::CCursor::new(super::editor_text::char_index(
                                        &document.content,
                                        open.start + word.len(),
                                    ));
                                state
                                    .cursor
                                    .set_char_range(Some(egui::text::CCursorRange::one(caret)));
                                state.store(ui.ctx(), editor_id);
                                ui.memory_mut(|memory| memory.request_focus(editor_id));
                                completed = true;
                            }
                        }
                        let fold_command = (diff_key == 0
                            && ui.memory(|memory| memory.has_focus(editor_id)))
                        .then(|| {
                            ui.input_mut(|input| super::folding::take_fold_command(input, chord_k))
                        })
                        .flatten();
                        if let Some(command) = fold_command {
                            let unit = super::editor_commands::indent_unit(&document.content).len();
                            let view = &mut document.view;
                            view.fold_map
                                .refresh(&document.content, document.content_revision);
                            let line = view.last_caret_line;
                            match command {
                                super::folding::FoldCommand::Fold => {
                                    if let Some(region) = view.fold_map.region_at(line) {
                                        view.folds.fold(region);
                                    }
                                }
                                super::folding::FoldCommand::Unfold => {
                                    if !view.folds.unfold_at(line) {
                                        // On a line inside a fold's block: open the one around it.
                                        if let Some(region) = view.fold_map.region_at(line) {
                                            view.folds.unfold_at(region.start);
                                        }
                                    }
                                }
                                super::folding::FoldCommand::UnfoldAll => view.folds.clear(),
                                super::folding::FoldCommand::Level(level) => {
                                    for region in view.fold_map.regions_at_level(level, unit) {
                                        view.folds.fold(region);
                                    }
                                }
                            }
                            ui.ctx().request_repaint();
                        }
                        let typed = super::multi_cursor::handle_typing(
                            ui, editor_id, document, &extension, chord_k,
                        );
                        let mut previous_minimap = None;
                        let typed_text = typed.as_ref().is_some_and(|typed| typed.edited);
                        if typed_text || completed {
                            previous_minimap = mark_document_edited(document);
                        }
                        if typed.is_some() {
                            document.tab.extra_revision = document.content_revision;
                        }
                        let command = super::editor_commands::handle_editor_commands(
                            ui,
                            editor_id,
                            &mut document.content,
                            &extension,
                            chord_k,
                        );
                        let command_edited = command.is_some_and(|(_, edited)| edited);
                        if command_edited {
                            let replaced = mark_document_edited(document);
                            previous_minimap = previous_minimap.or(replaced);
                        }
                        let command = command.or(typed.map(|typed| (typed.caret, typed.edited)));
                        // Cmd+click adds a caret: remember the selection the click replaces.
                        let pre_click_selection = ui
                            .input(|input| input.pointer.primary_pressed())
                            .then(|| TextEdit::load_state(ui.ctx(), editor_id))
                            .flatten()
                            .and_then(|state| state.cursor.char_range())
                            .map(|range| {
                                super::multi_cursor::Sel::new(
                                    char_index_to_byte(&document.content, range.secondary.index.0),
                                    char_index_to_byte(&document.content, range.primary.index.0),
                                )
                            });
                        let revision = document.content_revision;
                        let pixels_per_point_bits = ui.ctx().pixels_per_point().to_bits();
                        let allow_layout_cache = !has_mutating_text_input(ui);
                        let layout_cache = &mut document.tab.layout_cache;
                        let diff_slot = &mut document.tab.diff;
                        // TextEdit moves the caret on any button press, so a right-click
                        // would drop the selection the context menu acts on. Keep it.
                        let selection_before_secondary_press = ui
                            .input(|i| i.pointer.secondary_pressed())
                            .then(|| TextEdit::load_state(ui.ctx(), editor_id))
                            .flatten()
                            .and_then(|state| state.cursor.char_range())
                            .filter(|range| !range.is_empty());
                        let mut layouter =
                            |ui: &Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
                                // A diff wraps with the editor's setting; gaps keep its rows
                                // aligned with the base's however each side wraps.
                                let wraps = if diff_key != 0 { diff_wrap } else { word_wrap };
                                let wrap_width = if !wraps { f32::INFINITY } else { wrap_width };
                                let wrap_width_bits = wrap_width.round().to_bits();
                                // TextEdit only needs glyph geometry here; cache it before
                                // egui's whole-LayoutJob hashing so selection-only frames are O(1).
                                let geometry_job = |text: &str| {
                                    let mut job = egui::text::LayoutJob::simple(
                                        text.to_owned(),
                                        crate::theme::editor_font(),
                                        egui::Color32::TRANSPARENT,
                                        wrap_width,
                                    );
                                    job.wrap.max_width = wrap_width;
                                    job
                                };
                                // A keystroke frame first lays out the text as it was before
                                // the input; that is still the cached text, so check it by
                                // content (a memcmp) instead of skipping the cache outright.
                                if layout_cache.revision == revision
                                    && layout_cache.wrap_width_bits == wrap_width_bits
                                    && layout_cache.pixels_per_point_bits == pixels_per_point_bits
                                    && let Some(galley) = &layout_cache.geometry
                                    && (allow_layout_cache
                                        || galley.job.text.as_str() == text.as_str())
                                    && layout_cache.fonts_generation
                                        == crate::theme::fonts_generation()
                                    && layout_cache.diff_key == diff_key
                                    && layout_cache.folds == fold_generation
                                {
                                    return Arc::clone(galley);
                                }

                                let pixels_per_point = ui.ctx().pixels_per_point();
                                // Check the incremental layout cache before cloning the full
                                // document string into a `LayoutJob`: on a keystroke frame
                                // `TextEdit` lays out the previous text first, which matches.
                                let galley = if let Some(cached) =
                                    layout_cache.lines.as_ref().and_then(|lines| {
                                        lines.cached_if_unchanged(
                                            text.as_str(),
                                            wrap_width,
                                            pixels_per_point,
                                            crate::theme::editor_wrap_indent(),
                                            fold_generation,
                                        )
                                    }) {
                                    cached
                                } else {
                                    ui.fonts_mut(|fonts| {
                                        line_layout::layout(
                                            &mut layout_cache.lines,
                                            geometry_job(text.as_str()),
                                            pixels_per_point,
                                            crate::theme::editor_wrap_indent(),
                                            (&hidden_lines, fold_generation),
                                            |job| fonts.layout_job(job),
                                        )
                                    })
                                };
                                let galley = match diff_slot
                                    .as_mut()
                                    .filter(|_| diff_key != 0)
                                    .and_then(|diff| {
                                        diff.align_editor(
                                            ui,
                                            text.as_str(),
                                            &galley,
                                            diff_row_height(&galley),
                                            wrap_width,
                                        )
                                    }) {
                                    Some(alignment) => {
                                        super::diff_editor::apply_gaps(&galley, 0, &alignment.new)
                                    }
                                    None => galley,
                                };
                                if allow_layout_cache {
                                    layout_cache.revision = revision;
                                    layout_cache.wrap_width_bits = wrap_width_bits;
                                    layout_cache.pixels_per_point_bits = pixels_per_point_bits;
                                    layout_cache.fonts_generation =
                                        crate::theme::fonts_generation();
                                    layout_cache.diff_key = diff_key;
                                    layout_cache.folds = fold_generation;
                                    layout_cache.geometry = Some(Arc::clone(&galley));
                                    // The cached syntax galley was laid out for the previous
                                    // wrap width / dpi. The keys now describe this new
                                    // geometry, so keeping it would repaint stale rows (text
                                    // visibly truncated after the editor is resized).
                                    layout_cache.syntax = None;
                                }
                                galley
                            };
                        let mut output = ui
                            .scope(|ui| {
                                ui.visuals_mut().extreme_bg_color = egui::Color32::TRANSPARENT;
                                // Paint the complete selection ourselves after TextEdit. Keeping
                                // egui's pass transparent avoids the moving edge being painted once
                                // natively and once from our syntax galley (the last-row flicker).
                                // Note: stock egui still clones the galley for transparent
                                // selection painting — that was the main reason for the fork.
                                ui.visuals_mut().selection.bg_fill = egui::Color32::TRANSPARENT;
                                ui.visuals_mut().selection.stroke = egui::Stroke::NONE;
                                // The native caret is hidden and repainted after syntax text
                                // below, giving it identical pixel width on empty and text rows.
                                ui.visuals_mut().text_cursor.stroke.color =
                                    egui::Color32::TRANSPARENT;
                                ui.visuals_mut().text_cursor.blink = false;
                                TextEdit::multiline(&mut EditorText(&mut document.content))
                                    .id(editor_id)
                                    // After `code_editor()`, which would reset it to the
                                    // style's monospace: `desired_rows` counts in this font.
                                    .code_editor()
                                    .font(crate::theme::editor_font())
                                    .frame(egui::Frame::NONE)
                                    .background_color(egui::Color32::TRANSPARENT)
                                    .desired_width(f32::INFINITY)
                                    .min_size(editor_size)
                                    .desired_rows(past_end_rows.unwrap_or(4))
                                    .margin(Margin::same(EDITOR_TEXT_MARGIN))
                                    .layouter(&mut layouter)
                                    .show(ui)
                            })
                            .inner;
                        // egui drops focus on Escape before any widget runs, so the selection
                        // vanished for a frame until the editor took focus back. Keep focus
                        // here; the app-level Escape handler decides what Escape does.
                        if output.response.has_focus() {
                            ui.memory_mut(|memory| {
                                memory.set_focus_lock_filter(
                                    editor_id,
                                    egui::EventFilter {
                                        tab: true,
                                        horizontal_arrows: true,
                                        vertical_arrows: true,
                                        escape: true,
                                    },
                                )
                            });
                        }
                        if let Some(range) = selection_before_secondary_press
                            && output.response.hovered()
                        {
                            output.state.cursor.set_char_range(Some(range));
                            output.state.clone().store(ui.ctx(), output.response.id);
                            output.cursor_range = Some(range);
                        }
                        let scratchpad_changed = (output.response.changed()
                            || command_edited
                            || typed_text
                            || completed)
                            && document.is_scratchpad;
                        // An empty Scratchpad says what it is instead of a bare line number.
                        if document.is_scratchpad && document.content.is_empty() {
                            ui.painter().text(
                                output.galley_pos + egui::vec2(2.0, 0.0),
                                egui::Align2::LEFT_TOP,
                                "Write a note\u{2026} Saved automatically and shared across \
                                 projects.",
                                crate::theme::editor_font(),
                                crate::theme::c_text_faint(),
                            );
                        }
                        if output.response.hovered()
                            && let Some(previous) = pre_click_selection
                        {
                            let add = ui.input(|input| {
                                input.modifiers.command
                                    && !input.modifiers.alt
                                    && !input.modifiers.shift
                            });
                            if add {
                                document.tab.extra.push(previous);
                                document.tab.extra_revision = document.content_revision;
                            } else {
                                document.tab.extra.clear();
                            }
                        }
                        if output.response.changed() {
                            previous_minimap = mark_document_edited(document);
                        }
                        // TextEdit's large minimum height makes its hit area extend below the
                        // document. Explicitly map a click in that blank tail to EOF; otherwise
                        // egui can retain the previous caret instead of treating the area as the
                        // end of the last line.
                        let clicked_below_document = output.response.clicked()
                            && ui.input(|input| input.modifiers.is_none())
                            && output
                                .response
                                .interact_pointer_pos()
                                .is_some_and(|pointer| {
                                    pointer.y > output.galley_pos.y + output.galley.rect.bottom()
                                });
                        if clicked_below_document {
                            let end = egui::text::CCursor::new(document.content.chars().count());
                            let caret = egui::text::CCursorRange::one(end);
                            output.state.cursor.set_char_range(Some(caret));
                            output.state.clone().store(ui.ctx(), output.response.id);
                            output.cursor_range = Some(caret);
                            output.response.request_focus();
                        }
                        // TextEdit reports `text_clip_rect` as the full text rect — the whole
                        // document laid out inside the ScrollArea — not the visible viewport.
                        // Every "visible only" cull below must use the real viewport, or it
                        // silently degrades to whole-file work per frame (a select-all in a
                        // few-thousand-line file drops to ~12 fps otherwise).
                        // Horizontally it is only as wide as the galley — zero for an empty
                        // file, which clipped the caret away, and flush with column 0, which
                        // cut the caret there in half — so take the x range from the whole
                        // TextEdit (margins included) instead.
                        let viewport_clip = ui.clip_rect().intersect(egui::Rect::from_x_y_ranges(
                            output.response.rect.x_range(),
                            output.text_clip_rect.y_range(),
                        ));
                        let navigation_range = navigation_range.as_ref().map(|range| {
                            super::editor_logic::clamp_byte_range(&document.content, range)
                        });
                        let selection_target = navigation_range.as_ref();
                        let find_caret_target =
                            select_find_match.then(|| &find_ranges[active_find_match.unwrap_or(0)]);
                        if let Some(byte_range) = selection_target.or(find_caret_target) {
                            let start = document.content[..byte_range.start].chars().count();
                            let end = start + document.content[byte_range.clone()].chars().count();
                            let cursor_range = if selection_target.is_some() {
                                egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(start),
                                    egui::text::CCursor::new(end),
                                )
                            } else {
                                // Find selects the match, like Sublime: typing replaces it and
                                // F3 / Cmd+G continue from its end.
                                egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(start),
                                    egui::text::CCursor::new(end),
                                )
                            };
                            output.state.cursor.set_char_range(Some(cursor_range));
                            output.state.clone().store(ui.ctx(), output.response.id);
                            output.cursor_range = Some(cursor_range);
                            if focus_editor_requested {
                                output.response.request_focus();
                            }
                        }

                        find_view.content = output.response.rect;
                        find_view.current = active_find_match.map(|index| {
                            match_rect(
                                &output.galley,
                                output.galley_pos,
                                &document.content,
                                &find_ranges[index],
                            )
                        });
                        // Scrolling only needs match geometry. Keep it separate from cursor
                        // mutation so live query updates cannot disturb the focused Find field.
                        if let Some(byte_range) = selection_target {
                            let end = document.content[..byte_range.end].chars().count();
                            let caret = output
                                .galley
                                .pos_from_cursor(egui::text::CCursor {
                                    index: egui::text::CharIndex(end),
                                    prefer_next_row: true,
                                })
                                .translate(output.galley_pos.to_vec2());
                            ui.scroll_to_rect(caret, Some(egui::Align::Center));
                        } else if reveal_find_match {
                            if let Some(target) = find_view.scroll_target(find_bar_area) {
                                ui.scroll_to_rect(target, Some(egui::Align::Center));
                            }
                        } else if select_find_match && let Some(found) = find_view.current {
                            // Find closed. No scrolling, unless the match was scrolled away.
                            ui.scroll_to_rect(found, None);
                        }

                        if focus_editor_requested && find_caret_target.is_none() {
                            output.response.request_focus();
                        }
                        if let Some((caret, _)) = command {
                            let caret = output
                                .galley
                                .pos_from_cursor(egui::text::CCursor::new(caret))
                                .translate(output.galley_pos.to_vec2());
                            ui.scroll_to_rect(caret, None);
                        }

                        // The primary caret's char index is free from the cursor range. The
                        // byte offset (needed only when a definition jump fires) and the logical
                        // line are derived from the layout, not by walking the document. The old
                        // char-by-char scans grew to the whole file whenever the caret sat near
                        // the end, e.g. right after Select All.
                        let caret_char = output.cursor_range.map(|range| range.primary.index.0);
                        let mut active_line = output
                            .cursor_range
                            .map(|range| caret_logical_line(&output.galley, range.primary));
                        // The caret never rests inside a fold: Up/Down step over it, anything
                        // else (a click, Find, Go to) opens it, as in Sublime.
                        if let Some(line) = active_line
                            && let Some(fold) = document.view.folds.hiding(line).cloned()
                            && let Some(range) = output.cursor_range
                        {
                            let (up, down) = ui.input(|input| {
                                (
                                    input.key_pressed(egui::Key::ArrowUp),
                                    input.key_pressed(egui::Key::ArrowDown),
                                )
                            });
                            let target = if down && fold.end < logical_line_count {
                                Some((
                                    fold.end,
                                    super::folding::line_start_byte(&document.content, fold.end),
                                ))
                            } else if up {
                                Some((
                                    fold.start,
                                    super::folding::line_end_byte(&document.content, fold.start),
                                ))
                            } else {
                                None
                            };
                            match target {
                                Some((target_line, byte)) => {
                                    let caret = egui::text::CCursor::new(
                                        super::editor_text::char_index(&document.content, byte),
                                    );
                                    let moved = if ui.input(|input| input.modifiers.shift) {
                                        egui::text::CCursorRange::two(range.secondary, caret)
                                    } else {
                                        egui::text::CCursorRange::one(caret)
                                    };
                                    output.state.cursor.set_char_range(Some(moved));
                                    output.state.clone().store(ui.ctx(), output.response.id);
                                    output.cursor_range = Some(moved);
                                    active_line = Some(target_line);
                                }
                                None => {
                                    document.view.folds.unfold_at(fold.start);
                                    ui.ctx().request_repaint();
                                }
                            }
                        }
                        // Sublime's column selection: Alt+drag (or middle-drag) selects the same
                        // horizontal span on every line it crosses, one selection per line.
                        let (pressed, down, column_mod, middle) = ui.input(|input| {
                            (
                                input.pointer.primary_pressed()
                                    || input.pointer.middle_down() && input.pointer.any_pressed(),
                                input.pointer.primary_down() || input.pointer.middle_down(),
                                // The press's own modifiers, falling back to the held keys.
                                input
                                    .events
                                    .iter()
                                    .find_map(|event| match event {
                                        egui::Event::PointerButton {
                                            pressed: true,
                                            modifiers,
                                            ..
                                        } => Some(*modifiers),
                                        _ => None,
                                    })
                                    .unwrap_or(input.modifiers)
                                    .alt
                                    && !input.modifiers.command,
                                input.pointer.middle_down(),
                            )
                        });
                        if pressed
                            && (column_mod || middle)
                            && output.response.hovered()
                            && let Some(pointer) = ui.input(|input| input.pointer.interact_pos())
                        {
                            document.tab.column_drag = Some(pointer - output.galley_pos);
                        }
                        if !down {
                            document.tab.column_drag = None;
                        }
                        if let Some(start) = document.tab.column_drag
                            && let Some(pointer) = ui.input(|input| input.pointer.interact_pos())
                        {
                            let current = pointer - output.galley_pos;
                            let (top, bottom) = (start.y.min(current.y), start.y.max(current.y));
                            // The first row of every logical line whose top lies in the span.
                            let mut rows: Vec<f32> = Vec::new();
                            for (row, placed) in output.galley.rows.iter().enumerate() {
                                let starts_line =
                                    row == 0 || output.galley.rows[row - 1].ends_with_newline;
                                if !starts_line || placed.rect().height() <= 0.0 {
                                    continue;
                                }
                                let rect = placed.rect();
                                if rect.bottom() >= top && rect.top() <= bottom {
                                    rows.push(rect.center().y);
                                }
                                if rect.top() > bottom {
                                    break;
                                }
                            }
                            let to_byte = |cursor: egui::text::CCursor| {
                                char_index_to_byte(&document.content, cursor.index.0)
                            };
                            let mut sels: Vec<super::multi_cursor::Sel> = rows
                                .iter()
                                .map(|&y| {
                                    let anchor =
                                        output.galley.cursor_from_pos(egui::vec2(start.x, y));
                                    let head =
                                        output.galley.cursor_from_pos(egui::vec2(current.x, y));
                                    super::multi_cursor::Sel::new(to_byte(anchor), to_byte(head))
                                })
                                .collect();
                            if current.y < start.y {
                                sels.reverse();
                            }
                            if let Some(primary) = sels.pop() {
                                let caret = egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(super::editor_text::char_index(
                                        &document.content,
                                        primary.anchor,
                                    )),
                                    egui::text::CCursor::new(super::editor_text::char_index(
                                        &document.content,
                                        primary.head,
                                    )),
                                );
                                output.state.cursor.set_char_range(Some(caret));
                                output.state.clone().store(ui.ctx(), output.response.id);
                                output.cursor_range = Some(caret);
                                document.tab.extra = sels;
                                document.tab.extra_revision = document.content_revision;
                            }
                        }

                        // Bookmarks: toggle on the caret's line, or jump to the next one.
                        let bookmark_command = output
                            .response
                            .has_focus()
                            .then(|| ui.input_mut(super::folding::take_bookmark_command))
                            .flatten();
                        if let (Some(command), Some(line)) = (bookmark_command, active_line) {
                            use super::folding::BookmarkCommand;
                            let marks = &mut document.view.bookmarks;
                            let target = match command {
                                BookmarkCommand::Toggle => {
                                    match marks.binary_search(&line) {
                                        Ok(at) => {
                                            marks.remove(at);
                                        }
                                        Err(at) => marks.insert(at, line),
                                    }
                                    None
                                }
                                BookmarkCommand::Clear => {
                                    marks.clear();
                                    None
                                }
                                BookmarkCommand::Next => marks
                                    .iter()
                                    .copied()
                                    .find(|mark| *mark > line)
                                    .or_else(|| marks.first().copied()),
                                BookmarkCommand::Previous => marks
                                    .iter()
                                    .rev()
                                    .copied()
                                    .find(|mark| *mark < line)
                                    .or_else(|| marks.last().copied()),
                            };
                            if let Some(target) = target {
                                document.view.folds.unfold_at(target);
                                let byte =
                                    super::folding::line_start_byte(&document.content, target);
                                let caret =
                                    egui::text::CCursorRange::one(egui::text::CCursor::new(
                                        super::editor_text::char_index(&document.content, byte),
                                    ));
                                output.state.cursor.set_char_range(Some(caret));
                                output.state.clone().store(ui.ctx(), output.response.id);
                                output.cursor_range = Some(caret);
                                active_line = Some(target);
                                let rect = output
                                    .galley
                                    .pos_from_cursor(caret.primary)
                                    .translate(output.galley_pos.to_vec2());
                                ui.scroll_to_rect(rect, Some(egui::Align::Center));
                            }
                        }
                        if let Some(line) = active_line {
                            document.view.last_caret_line = line;
                        }
                        document.tab.galley_pos = output.galley_pos;
                        // Word completion under a single caret.
                        if prefs.auto_complete && diff_key == 0 {
                            let single = output
                                .cursor_range
                                .filter(|range| range.is_empty() && document.tab.extra.is_empty())
                                .map(|range| {
                                    char_index_to_byte(&document.content, range.primary.index.0)
                                });
                            let typed_now = typed_text || (output.response.changed() && !completed);
                            super::completion::update(
                                &mut document.tab.completion,
                                &mut document.view.words,
                                &document.content,
                                document.content_revision,
                                // A press on the list itself takes focus from the editor; keep
                                // the list until that click has landed.
                                single.filter(|_| {
                                    output.response.has_focus()
                                        || ui.input(|input| {
                                            input.pointer.any_down() || input.pointer.any_released()
                                        })
                                }),
                                typed_now,
                            );
                            if let (Some(open), Some(range)) =
                                (document.tab.completion.as_mut(), output.cursor_range)
                            {
                                let caret = output
                                    .galley
                                    .pos_from_cursor(range.primary)
                                    .translate(output.galley_pos.to_vec2());
                                if let Some(word) = super::completion::show(
                                    ui.ctx(),
                                    editor_id.with("completion"),
                                    caret,
                                    open,
                                ) {
                                    document.tab.completion_pick = Some(word);
                                    ui.ctx().request_repaint();
                                }
                            }
                        } else {
                            document.tab.completion = None;
                        }
                        // Cmd+click adds a caret (Sublime); Cmd+Alt+click goes to the definition.
                        let definition_modifier = ui.input(|input| {
                            input.modifiers.alt && (input.modifiers.command || input.modifiers.ctrl)
                        });
                        let hovered_definition = if navigation_supported
                            && definition_modifier
                            && output.response.hovered()
                        {
                            ui.input(|input| input.pointer.hover_pos())
                                .filter(|position| viewport_clip.contains(*position))
                                .and_then(|position| {
                                    let cursor =
                                        output.galley.cursor_from_pos(position - output.galley_pos);
                                    let byte =
                                        char_index_to_byte(&document.content, cursor.index.0);
                                    crate::code_nav::identifier_at(&document.content, byte)
                                        .map(|(_, range)| range)
                                        .filter(|range| {
                                            byte_range_rects(
                                                &output.galley,
                                                output.galley_pos,
                                                &document.content,
                                                range,
                                            )
                                            .iter()
                                            .any(|rect| rect.contains(position))
                                        })
                                })
                        } else {
                            None
                        };
                        if hovered_definition.is_some() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let click_byte = (output.response.clicked() && definition_modifier)
                            .then(|| hovered_definition.as_ref().map(|range| range.start))
                            .flatten();
                        let mut context_goto = false;
                        let has_selection =
                            output.cursor_range.is_some_and(|range| !range.is_empty());
                        // A diff has nothing to add as a whole.
                        let add_to_chat = (has_selection || document.tab.diff.is_none())
                            .then(|| add_to_chat_label(has_selection));
                        if navigation_supported || add_to_chat.is_some() {
                            crate::ui::chrome::context_menu(&output.response, |ui| {
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                let menu_button = |ui: &mut Ui, label: &str, shortcut: &str| {
                                    ui.add(egui::Button::new(label).gap(8.0).right_text(
                                        egui::WidgetText::from(crate::ui::chrome::shortcut_job(
                                            shortcut,
                                            FS_SMALL,
                                            c_text_muted(),
                                        )),
                                    ))
                                };
                                if navigation_supported
                                    && menu_button(ui, "Go to Definition", "F12").clicked()
                                {
                                    context_goto = true;
                                    ui.close();
                                }
                                if navigation_supported
                                    && menu_button(
                                        ui,
                                        "Find References",
                                        if cfg!(target_os = "macos") {
                                            "⇧F12"
                                        } else {
                                            "Shift+F12"
                                        },
                                    )
                                    .clicked()
                                {
                                    ui.ctx().data_mut(|data| {
                                        data.insert_temp(
                                            egui::Id::new(super::FIND_REFERENCES_REQUEST),
                                            (),
                                        )
                                    });
                                    ui.close();
                                }
                                if let Some(label) = add_to_chat
                                    && menu_button(
                                        ui,
                                        label,
                                        if cfg!(target_os = "macos") {
                                            "⌥⌘L"
                                        } else {
                                            "Ctrl+Alt+L"
                                        },
                                    )
                                    .clicked()
                                {
                                    add_to_chat_picked = true;
                                    ui.close();
                                }
                            });
                        } else if output.response.context_menu_opened() {
                            egui::Popup::close_id(
                                ui.ctx(),
                                egui::Popup::default_response_id(&output.response),
                            );
                        }
                        let navigation_request = if navigation_supported {
                            click_byte.or_else(|| {
                                (goto_definition_requested || context_goto)
                                    .then(|| {
                                        caret_char.map(|index| {
                                            char_index_to_byte(&document.content, index)
                                        })
                                    })
                                    .flatten()
                            })
                        } else {
                            None
                        };
                        editor_selection = output.cursor_range.map(|range| {
                            let sorted = range.as_sorted_char_range();
                            (sorted.start.0, sorted.end.0)
                        });
                        let selection = output.cursor_range.filter(|range| !range.is_empty());
                        let wrap_width_bits = output.galley.job.wrap.max_width.round().to_bits();
                        let pixels_per_point_bits = ui.ctx().pixels_per_point().to_bits();
                        let window = syntax_window::line_window(
                            &output.galley,
                            output.galley_pos,
                            viewport_clip,
                        );
                        let cached_lines = &document.tab.layout_cache.syntax_lines;
                        let can_reuse_syntax = hovered_definition.is_none()
                            && document.tab.layout_cache.syntax_palette
                                == crate::theme::palette_generation()
                            && document.tab.layout_cache.revision == document.content_revision
                            && document.tab.layout_cache.wrap_width_bits == wrap_width_bits
                            && document.tab.layout_cache.pixels_per_point_bits
                                == pixels_per_point_bits
                            && cached_lines.start <= window.visible.start
                            && cached_lines.end >= window.visible.end;
                        let mut highlight_pending = false;
                        let mut syntax_lines = document.tab.layout_cache.syntax_lines.clone();
                        // A whole-document colored job, when one is at hand for free (the
                        // syntect path); the minimap reuses it for its colors.
                        let mut full_job = None;
                        let visible_galley = if can_reuse_syntax {
                            document.tab.layout_cache.syntax.as_ref().map(Arc::clone)
                        } else {
                            None
                        }
                        .unwrap_or_else(|| {
                            syntax_lines = window.padded.clone();
                            let window_bytes =
                                syntax_window::line_byte_range(&document.content, &syntax_lines);
                            // Tree-sitter colors just the window; other languages go through
                            // syntect on a worker thread, which colors the whole text.
                            let (mut job, job_start) =
                                match crate::theme::highlight_editor_code_with_revision(
                                    &mut document.syntax_state,
                                    &document.content,
                                    &extension,
                                    crate::theme::editor_font(),
                                    Some(document.content_revision),
                                    Some(window_bytes.clone()),
                                ) {
                                    Some(job) => {
                                        // Colors from a tree still being reparsed in the
                                        // background: show them, but don't cache them.
                                        if document
                                            .syntax_state
                                            .as_ref()
                                            .is_some_and(|state| state.parse_pending())
                                        {
                                            highlight_pending = true;
                                            ui.ctx().request_repaint_after(
                                                std::time::Duration::from_millis(16),
                                            );
                                        }
                                        (job, window_bytes.start)
                                    }
                                    None => match crate::theme::highlight_code_async(
                                        &document.content,
                                        &extension,
                                        crate::theme::editor_font(),
                                        ui.ctx(),
                                    ) {
                                        Some(job) => {
                                            full_job = Some(job.clone());
                                            (job, 0)
                                        }
                                        None => {
                                            // Highlighting runs in the background; show the
                                            // previous colors (or plain text) now and let a
                                            // later frame pick the new ones up.
                                            highlight_pending = true;
                                            if let Some(job) = crate::theme::stale_highlight(
                                                &document.content,
                                                &extension,
                                                &crate::theme::editor_font(),
                                            ) {
                                                (job, 0)
                                            } else {
                                                (
                                                    egui::text::LayoutJob::simple(
                                                        document.content[window_bytes.clone()]
                                                            .to_owned(),
                                                        crate::theme::editor_font(),
                                                        c_text(),
                                                        f32::INFINITY,
                                                    ),
                                                    window_bytes.start,
                                                )
                                            }
                                        }
                                    },
                                };
                            // Find matches and the go-to-definition underline are document
                            // byte ranges; move them into the job's own coordinates.
                            let job_end = job_start + job.text.len();
                            let to_job = |range: &std::ops::Range<usize>| {
                                let start = range.start.clamp(job_start, job_end);
                                start - job_start..range.end.clamp(start, job_end) - job_start
                            };
                            if let Some(range) = hovered_definition.as_ref()
                                && !to_job(range).is_empty()
                            {
                                apply_definition_underline(&mut job, &to_job(range));
                            }
                            job.wrap.max_width = output.galley.job.wrap.max_width;
                            let visible_job =
                                if job_start == 0 && job.text.len() == document.content.len() {
                                    syntax_window::slice_job(&job, &syntax_lines)
                                } else {
                                    job
                                };
                            let pixels_per_point = ui.ctx().pixels_per_point();
                            let galley = ui.fonts_mut(|fonts| {
                                if crate::theme::editor_wrap_indent() || !hidden_lines.is_empty() {
                                    let first = syntax_lines.start;
                                    line_layout::layout_paragraphs(
                                        visible_job,
                                        pixels_per_point,
                                        crate::theme::editor_wrap_indent(),
                                        |line| is_hidden(first + line),
                                        |job| fonts.layout_job(job),
                                    )
                                } else {
                                    fonts.layout_job(visible_job)
                                }
                            });
                            // Store only when the cache keys already describe this exact
                            // layout (they are written by the geometry layouter). Overwriting
                            // the keys here could relabel a geometry galley from an older
                            // wrap width as current and corrupt both caches.
                            if hovered_definition.is_none()
                                && !highlight_pending
                                && document.tab.layout_cache.revision == document.content_revision
                                && document.tab.layout_cache.wrap_width_bits == wrap_width_bits
                                && document.tab.layout_cache.pixels_per_point_bits
                                    == pixels_per_point_bits
                            {
                                document.tab.layout_cache.syntax = Some(Arc::clone(&galley));
                                document.tab.layout_cache.syntax_lines = syntax_lines.clone();
                                document.tab.layout_cache.syntax_palette =
                                    crate::theme::palette_generation();
                            }
                            galley
                        });
                        minimap::refresh(ui.ctx(), document, &extension, full_job.as_ref());
                        minimap::carry_layout_over_edit(
                            previous_minimap.take(),
                            &mut document.tab.minimap_cache,
                        );
                        minimap::ensure_layout(
                            ui.ctx(),
                            document
                                .tab
                                .minimap_cache
                                .as_mut()
                                .expect("editor geometry was just prepared"),
                            &output.galley,
                            editor_text_width,
                            document
                                .tab
                                .layout_cache
                                .edited_at
                                .is_some_and(|edited_at| {
                                    edited_at.elapsed() < minimap::RECOLOR_AFTER_EDIT
                                }),
                        );
                        paint_indent_guides(
                            ui,
                            &output.galley,
                            output.galley_pos,
                            viewport_clip,
                            &document
                                .tab
                                .minimap_cache
                                .as_ref()
                                .expect("editor geometry was just prepared")
                                .indent_columns,
                        );

                        // Make Git changes readable where they are edited, not only as a thin
                        // gutter stripe. Every visual row belonging to a changed logical line
                        // gets a full-width tint; unchanged lines retain the normal editor
                        // background, so the boundary between the two is immediately visible.
                        if let Some(decor) = &diff_decor
                            && let Some(diff) = document.tab.diff.as_mut()
                        {
                            // The changes the text was just laid out with, which the alignment's
                            // spans are indexed by (newer than `diff_decor` after a keystroke).
                            let decor = &diff.aligned_decor(decor);
                            let new_lines = diff.new_lines();
                            let alignment = diff.alignment();
                            let rows = super::diff_editor::PaneRows {
                                galley: &output.galley,
                                origin: output.galley_pos,
                                row_h: diff_row_height(&output.galley),
                                lines: &new_lines,
                                alignment: &alignment,
                            };
                            let clip = egui::Rect::from_x_y_ranges(
                                ui.clip_rect().x_range(),
                                viewport_clip.y_range(),
                            );
                            diff.base_job(&extension, ui.ctx());
                            super::diff_editor::Underlay {
                                decor,
                                side: super::diff_editor::Side::New,
                                inline: diff_inline,
                                clip,
                                zones: diff_inline.then(|| super::diff_editor::ZoneText {
                                    base: diff.base_text().unwrap_or_default(),
                                    base_job: diff.cached_base_job(),
                                    line_starts: diff.base_starts(),
                                    wrap_width: output.galley.job.wrap.max_width,
                                }),
                            }
                            .paint(
                                ui.painter(),
                                &rows,
                                &crate::theme::editor_font(),
                            );
                            diff.frame.new_spans = decor
                                .changes
                                .iter()
                                .enumerate()
                                .map(|(index, change)| {
                                    rows.span(
                                        index,
                                        change,
                                        super::diff_editor::Side::New,
                                        diff_inline,
                                    )
                                })
                                .collect();
                            diff.frame.new_clip = clip;
                            // A light accent wash over the commented lines, with a bar at the
                            // text's left edge (the gutter is painted over anything left of it).
                            let painter = ui.painter().with_clip_rect(clip);
                            for (n, (first, last, note)) in comment_lines.iter().enumerate() {
                                let top = rows.top(first.saturating_sub(1));
                                let bottom = rows.top(*last).max(top + rows.row_h);
                                if bottom < clip.top() || top > clip.bottom() {
                                    continue;
                                }
                                let lines = egui::Rect::from_min_max(
                                    egui::pos2(clip.left(), top),
                                    egui::pos2(clip.right(), bottom),
                                );
                                painter.rect_filled(
                                    lines,
                                    0.0,
                                    crate::theme::c_accent().gamma_multiply(0.10),
                                );
                                let bar = egui::Rect::from_min_max(
                                    egui::pos2(clip.left(), top),
                                    egui::pos2(clip.left() + 3.0, bottom),
                                );
                                painter.rect_filled(bar, 0.0, crate::theme::c_accent());
                                ui.interact(
                                    bar.expand2(egui::vec2(4.0, 0.0)),
                                    ui.id().with(("diff_comment_marker", index, n)),
                                    egui::Sense::hover(),
                                )
                                .on_hover_text(format!("Review comment: {note}"));
                            }
                            diff.frame.zone_numbers = if diff_inline {
                                decor.zone_numbers(&rows, clip.y_range())
                            } else {
                                Vec::new()
                            };
                        } else if full_git_highlight {
                            // Up to the viewport's right edge, not just the text's: the
                            // TextEdit is only as wide as its longest line.
                            let tint_clip = egui::Rect::from_min_max(
                                viewport_clip.min,
                                egui::pos2(
                                    ui.clip_rect().right().max(viewport_clip.right()),
                                    viewport_clip.bottom(),
                                ),
                            );
                            let change_painter = ui.painter().with_clip_rect(tint_clip);
                            let mut logical_line = 0usize;
                            for (row, placed_row) in output.galley.rows.iter().enumerate() {
                                if row > 0 && output.galley.rows[row - 1].ends_with_newline {
                                    logical_line += 1;
                                }
                                let row_rect =
                                    placed_row.rect().translate(output.galley_pos.to_vec2());
                                if !row_rect.intersects(viewport_clip) {
                                    continue;
                                }
                                let Ok(change_index) = git_line_changes
                                    .binary_search_by_key(&logical_line, |change| change.line)
                                else {
                                    continue;
                                };
                                let change = &git_line_changes[change_index];
                                let highlight_rect = egui::Rect::from_min_max(
                                    egui::pos2(tint_clip.left(), row_rect.top()),
                                    egui::pos2(tint_clip.right(), row_rect.bottom()),
                                );
                                let color = match change.kind {
                                    crate::git::GitLineKind::Added => c_diff_add_bg(),
                                    crate::git::GitLineKind::Modified => c_warning_bg(),
                                    crate::git::GitLineKind::Deleted => continue,
                                };
                                change_painter.rect_filled(highlight_rect, 0.0, color);
                            }
                        }

                        if prefs.highlight_line
                            && diff_decor.is_none()
                            && let Some(cursor_range) = output.cursor_range
                        {
                            super::editor_paint::paint_current_line(
                                ui,
                                &output.galley,
                                output.galley_pos,
                                egui::Rect::from_x_y_ranges(
                                    ui.clip_rect().x_range(),
                                    viewport_clip.y_range(),
                                ),
                                cursor_range.primary,
                            );
                        }
                        // Paint selection behind the visible galley. The previous order put a
                        // translucent wash over the glyphs; depending on the backend it looked
                        // opaque and left only our whitespace markers visible.
                        if let Some(selection) = selection {
                            let selection_color = crate::theme::editor_selection_fill();
                            let selection_painter = ui.painter().with_clip_rect(viewport_clip);
                            let selection_rects = editor_selection_rects(
                                &output.galley,
                                output.galley_pos,
                                viewport_clip,
                                selection,
                            );
                            paint_selection(&selection_painter, &selection_rects, selection_color);
                        }
                        let extra_ranges: Vec<egui::text::CCursorRange> = document
                            .tab
                            .extra
                            .iter()
                            .map(|sel| {
                                egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(super::editor_text::char_index(
                                        &document.content,
                                        sel.anchor,
                                    )),
                                    egui::text::CCursor::new(super::editor_text::char_index(
                                        &document.content,
                                        sel.head,
                                    )),
                                )
                            })
                            .collect();
                        for range in extra_ranges.iter().filter(|range| !range.is_empty()) {
                            let rects = editor_selection_rects(
                                &output.galley,
                                output.galley_pos,
                                viewport_clip,
                                *range,
                            );
                            paint_selection(
                                &ui.painter().with_clip_rect(viewport_clip),
                                &rects,
                                crate::theme::editor_selection_fill(),
                            );
                        }
                        paint_find_matches(
                            ui,
                            &output.galley,
                            output.galley_pos,
                            viewport_clip,
                            &document.content,
                            find_ranges,
                            active_find_match,
                            &window.visible,
                        );

                        // TextEdit's geometry is transparent; paint the syntax galley, which
                        // covers only a window of lines, at that window's first row.
                        let mut window_top =
                            syntax_window::line_top(&output.galley, syntax_lines.start);
                        let visible_galley =
                            match document.tab.diff.as_ref().filter(|_| diff_decor.is_some()) {
                                Some(diff) => {
                                    // From line 0, `apply_gaps` keeps the gap above that line
                                    // (a change at the top of the file), so the window goes at
                                    // the galley's top rather than below that gap.
                                    if syntax_lines.start == 0 {
                                        window_top = 0.0;
                                    }
                                    super::diff_editor::apply_gaps(
                                        &visible_galley,
                                        syntax_lines.start,
                                        &diff.alignment().new,
                                    )
                                }
                                None => visible_galley,
                            };
                        let syntax_origin = output.galley_pos + egui::vec2(0.0, window_top);
                        ui.painter().with_clip_rect(viewport_clip).galley(
                            syntax_origin,
                            visible_galley,
                            c_text(),
                        );
                        // Sublime's "…" after a folded line; clicking it opens the fold.
                        let mut unfold = None;
                        for fold in &document.view.folds.ranges {
                            let end = super::folding::line_end_byte(&document.content, fold.start);
                            let caret = output
                                .galley
                                .pos_from_cursor(egui::text::CCursor::new(
                                    super::editor_text::char_index(&document.content, end),
                                ))
                                .translate(output.galley_pos.to_vec2());
                            if !caret.intersects(viewport_clip) {
                                continue;
                            }
                            let height = (caret.height() * 0.62).round();
                            let marker = egui::Rect::from_min_size(
                                egui::pos2(caret.right() + 6.0, caret.center().y - height * 0.5),
                                egui::vec2(height * 1.6, height),
                            );
                            let response = ui
                                .interact(
                                    marker,
                                    editor_id.with(("fold_marker", fold.start)),
                                    egui::Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Unfold");
                            let painter = ui.painter().with_clip_rect(viewport_clip);
                            let fill = if response.hovered() {
                                c_warning_fg()
                            } else {
                                crate::theme::blend_color(c_warning_fg(), c_bg_main(), 0.15)
                            };
                            painter.rect_filled(marker, 2.0, fill);
                            for dot in 0..3 {
                                painter.circle_filled(
                                    egui::pos2(
                                        marker.center().x + (dot as f32 - 1.0) * height * 0.38,
                                        marker.center().y + height * 0.12,
                                    ),
                                    (height * 0.08).max(1.0),
                                    c_bg_main(),
                                );
                            }
                            if response.clicked() {
                                unfold = Some(fold.start);
                            }
                        }
                        if let Some(line) = unfold {
                            document.view.folds.unfold_at(line);
                            ui.ctx().request_repaint();
                        }

                        paint_selection_matches(
                            ui,
                            &output.galley,
                            output.galley_pos,
                            viewport_clip,
                            &document.content,
                            selection,
                            &window.visible,
                        );
                        if let Some(cursor_range) = output.cursor_range
                            && cursor_range.is_empty()
                        {
                            let caret = cursor_range.primary.index.0;
                            let pair = match document.tab.layout_cache.bracket_pair {
                                Some((cached, pair)) if cached == caret => pair,
                                _ => {
                                    let content = document.content.as_str();
                                    let pair = super::editor_commands::bracket_pair_at(
                                        content,
                                        super::editor_text::byte_index(content, caret),
                                    )
                                    .map(|(a, b)| {
                                        (
                                            super::editor_text::char_index(content, a),
                                            super::editor_text::char_index(content, b),
                                        )
                                    });
                                    document.tab.layout_cache.bracket_pair = Some((caret, pair));
                                    pair
                                }
                            };
                            if let Some((a, b)) = pair {
                                paint_bracket_underlines(
                                    ui,
                                    &output.galley,
                                    output.galley_pos,
                                    viewport_clip,
                                    [a, b],
                                );
                            }
                        }
                        match prefs.draw_white_space {
                            crate::settings::DrawWhiteSpace::Selection => {
                                if let Some(selection) = selection {
                                    paint_selected_whitespace(
                                        ui,
                                        &output.galley,
                                        output.galley_pos,
                                        viewport_clip,
                                        selection,
                                        false,
                                    );
                                }
                            }
                            crate::settings::DrawWhiteSpace::All => {
                                let everything = egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    output.galley.end(),
                                );
                                paint_selected_whitespace(
                                    ui,
                                    &output.galley,
                                    output.galley_pos,
                                    viewport_clip,
                                    everything,
                                    true,
                                );
                            }
                            crate::settings::DrawWhiteSpace::None => {}
                        }
                        if output.response.has_focus()
                            && let Some(cursor_range) = output.cursor_range
                        {
                            paint_caret(
                                ui,
                                &output.galley,
                                output.galley_pos,
                                viewport_clip,
                                cursor_range.primary,
                            );
                            for range in &extra_ranges {
                                paint_caret(
                                    ui,
                                    &output.galley,
                                    output.galley_pos,
                                    viewport_clip,
                                    range.primary,
                                );
                            }
                        }

                        let selected_lines =
                            selection.map(|range| selected_logical_lines(&output.galley, range));

                        // Return the screen-space positions needed to paint the fixed gutter,
                        // plus whether the pointer is extending a text selection. egui normally
                        // suppresses ScrollArea wheel input while a child is being dragged, so
                        // the latter is used below to keep editor scrolling responsive.
                        //
                        // Only the lines inside the viewport are emitted. The gutter lays out a
                        // number glyph per entry, so returning every logical line made a 3000-line
                        // file shape 3000 tiny galleys each frame; culling here keeps that O(visible).
                        let gutter_clip_range = viewport_clip.y_range();
                        let gutter_line_height = crate::theme::editor_line_height();
                        let mut logical_line = 0usize;
                        let mut viewport_anchor_line = 0usize;
                        let mut resize_anchor_top = None;
                        let mut line_positions: Vec<(usize, f32)> = Vec::new();
                        for (row, placed_row) in output.galley.rows.iter().enumerate() {
                            let starts_line =
                                row == 0 || output.galley.rows[row - 1].ends_with_newline;
                            if !starts_line {
                                continue;
                            }
                            // A folded line: no number, no anchor.
                            if placed_row.rect().height() <= 0.0 {
                                logical_line += 1;
                                continue;
                            }
                            let line_rect =
                                placed_row.rect().translate(output.galley_pos.to_vec2());
                            let y = line_rect.center().y;
                            // Tolerance: after a resize rebase the anchor line sits exactly at
                            // the viewport top, and float error must not hand the anchor to
                            // the line above (each resize frame would then creep upwards).
                            if line_rect.top() <= viewport_clip.top() + 0.5 {
                                viewport_anchor_line = logical_line;
                            }
                            if resize_anchor == Some(logical_line) {
                                resize_anchor_top = Some(line_rect.top());
                            }
                            if y >= gutter_clip_range.min - gutter_line_height
                                && y <= gutter_clip_range.max + gutter_line_height
                            {
                                line_positions.push((logical_line, y));
                            }
                            logical_line += 1;
                        }
                        (
                            line_positions,
                            output.response.dragged(),
                            selected_lines,
                            navigation_request,
                            active_line,
                            caret_char,
                            (viewport_anchor_line, resize_anchor_top),
                            scratchpad_changed,
                            output.galley_pos.y + output.galley.rect.bottom(),
                            output.response.id,
                        )
                    })
                })
                .inner;

            // ScrollArea preserves a raw pixel offset when its width changes. That makes
            // soft-wrapped rows above the viewport appear to push the document around. Rebase
            // that offset to the same first logical line instead, keeping its line number at the
            // top regardless of how many visual rows are added or removed by wrapping.
            if resize_anchor.is_some()
                && let Some(line_top) = scroll_output.inner.6.1
            {
                let mut state = scroll_output.state;
                let max_y =
                    (scroll_output.content_size.y - scroll_output.inner_rect.height()).max(0.0);
                state.offset.y =
                    (line_top - scroll_output.inner_rect.top() + state.offset.y).clamp(0.0, max_y);
                state.store(ui.ctx(), scroll_output.id);
                ui.ctx().request_repaint();
            }

            if resize_anchor.is_none() {
                self.conv.editor.documents[index].tab.viewport_anchor_line =
                    scroll_output.inner.6.0;
            }

            if find_open {
                self.conv.editor.group_editor_mut(pane).find.view = Some(find_view);
            }

            let gutter_clip = gutter_rect.intersect(ui.clip_rect());
            if let Some(diff) = self.conv.editor.documents[index]
                .tab
                .diff
                .as_mut()
                .filter(|_| diff_decor.is_some())
            {
                diff.scroll_y = scroll_output.state.offset.y;
                for &(number, y) in &diff.frame.zone_numbers {
                    ui.painter().with_clip_rect(gutter_clip).text(
                        egui::pos2(
                            gutter_rect.right() - GUTTER_RIGHT_PADDING - fold_w + fold_w.min(6.0),
                            y,
                        ),
                        egui::Align2::RIGHT_CENTER,
                        number,
                        crate::theme::editor_font(),
                        c_diff_del_fg().gamma_multiply(0.75),
                    );
                }
            }
            for (line, y) in scroll_output.inner.0.iter().copied() {
                let line_height = crate::theme::editor_line_height();
                if scroll_output.inner.4 == Some(line) {
                    ui.painter().with_clip_rect(gutter_clip).rect_filled(
                        egui::Rect::from_center_size(
                            egui::pos2(gutter_rect.center().x, y),
                            egui::vec2(gutter_rect.width(), line_height),
                        ),
                        0.0,
                        c_row_active(),
                    );
                }
                if let Some(change) = git_line_changes.iter().find(|change| change.line == line) {
                    let color = match change.kind {
                        crate::git::GitLineKind::Added => c_diff_add_fg(),
                        crate::git::GitLineKind::Modified => c_warning_fg(),
                        crate::git::GitLineKind::Deleted => {
                            // Removed lines sit between rows: a wedge on this row's top edge.
                            let top = y - line_height * 0.5;
                            let x = gutter_rect.left();
                            ui.painter().with_clip_rect(gutter_clip).add(
                                egui::Shape::convex_polygon(
                                    vec![
                                        egui::pos2(x, top - 4.0),
                                        egui::pos2(x + 5.0, top),
                                        egui::pos2(x, top + 4.0),
                                    ],
                                    c_diff_del_fg(),
                                    egui::Stroke::NONE,
                                ),
                            );
                            egui::Color32::TRANSPARENT
                        }
                    };
                    ui.painter().with_clip_rect(gutter_clip).rect_filled(
                        egui::Rect::from_center_size(
                            egui::pos2(gutter_rect.left() + GIT_MARKER_WIDTH * 0.5, y),
                            egui::vec2(GIT_MARKER_WIDTH, line_height),
                        ),
                        0.0,
                        color,
                    );
                }
                ui.painter().with_clip_rect(gutter_clip).text(
                    egui::pos2(
                        gutter_rect.right() - GUTTER_RIGHT_PADDING - fold_w + fold_w.min(6.0),
                        y,
                    ),
                    egui::Align2::RIGHT_CENTER,
                    line + 1,
                    crate::theme::editor_font(),
                    if scroll_output.inner.4 == Some(line) {
                        c_text_muted()
                    } else {
                        c_text_faint()
                    },
                );
            }

            // Bookmarks: a small tag at the left of the line number.
            {
                let bookmarks = &self.conv.editor.documents[index].view.bookmarks;
                if !bookmarks.is_empty() {
                    let line_height = crate::theme::editor_line_height();
                    let painter = ui.painter().with_clip_rect(gutter_clip);
                    for &(line, y) in &scroll_output.inner.0 {
                        if bookmarks.binary_search(&line).is_err() {
                            continue;
                        }
                        let h = (line_height * 0.62).round();
                        let w = (h * 0.62).round();
                        let left = gutter_rect.left() + GIT_MARKER_WIDTH + 4.0;
                        let top = y - h * 0.5;
                        painter.add(egui::Shape::convex_polygon(
                            vec![
                                egui::pos2(left, top),
                                egui::pos2(left + w, top),
                                egui::pos2(left + w, top + h * 0.78),
                                egui::pos2(left + w * 0.5, top + h),
                                egui::pos2(left, top + h * 0.78),
                            ],
                            c_accent(),
                            egui::Stroke::NONE,
                        ));
                    }
                }
            }

            // Fold arrows: on every folded line, and while the pointer is over the gutter on each
            // line that can fold (Sublime's `fade_fold_buttons`).
            if diff_decor.is_none() {
                let line_height = crate::theme::editor_line_height();
                let arrow_x = gutter_rect.right() - fold_w * 0.5 - 3.0;
                let column = egui::Rect::from_x_y_ranges(
                    gutter_rect.right() - fold_w - 6.0..=gutter_rect.right(),
                    gutter_rect.y_range(),
                );
                let response = ui.interact(
                    column.intersect(gutter_clip),
                    ui.id().with(("fold_column", index)),
                    egui::Sense::click(),
                );
                let hovered = ui.rect_contains_pointer(gutter_clip);
                let document = &mut self.conv.editor.documents[index];
                if hovered {
                    document
                        .view
                        .fold_map
                        .refresh(&document.content, document.content_revision);
                }
                let view = &mut document.view;
                let painter = ui.painter().with_clip_rect(gutter_clip);
                let mut toggle = None;
                for &(line, y) in &scroll_output.inner.0 {
                    let folded = view.folds.starting_at(line).is_some();
                    let foldable = hovered
                        && view.fold_map.revision == Some(document.content_revision)
                        && view.fold_map.ends.get(line).copied().flatten().is_some();
                    if !(folded || foldable) {
                        continue;
                    }
                    let near = response
                        .hover_pos()
                        .is_some_and(|pointer| (pointer.y - y).abs() < line_height * 0.5);
                    let color = if near || folded {
                        c_text_muted()
                    } else {
                        c_text_faint()
                    };
                    let size = (line_height * 0.24).round();
                    let points = if folded {
                        vec![
                            egui::pos2(arrow_x - size * 0.5, y - size),
                            egui::pos2(arrow_x + size * 0.7, y),
                            egui::pos2(arrow_x - size * 0.5, y + size),
                        ]
                    } else {
                        vec![
                            egui::pos2(arrow_x - size, y - size * 0.5),
                            egui::pos2(arrow_x + size, y - size * 0.5),
                            egui::pos2(arrow_x, y + size * 0.7),
                        ]
                    };
                    painter.add(egui::Shape::convex_polygon(
                        points,
                        color,
                        egui::Stroke::NONE,
                    ));
                    if near && response.clicked() {
                        toggle = Some((line, folded));
                    }
                }
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if let Some((line, folded)) = toggle {
                    if folded {
                        view.folds.unfold_at(line);
                    } else if let Some(Some(end)) = view.fold_map.ends.get(line) {
                        view.folds.fold(line..end + 1);
                    }
                    ui.ctx().request_repaint();
                }
            }

            // ScrollArea deliberately ignores the wheel while TextEdit owns a selection drag.
            // Restore that expected editor behavior and also auto-scroll when the pointer approaches
            // the top/bottom edge while extending the selection.
            let selection_scroll = if scroll_output.inner.1 {
                let wheel_y = ui.input(|input| input.smooth_scroll_delta.y);
                let edge_y =
                    ui.input(|input| input.pointer.interact_pos())
                        .map_or(0.0, |pointer| {
                            const EDGE_ZONE: f32 = 28.0;
                            if pointer.y < scroll_output.inner_rect.top() + EDGE_ZONE {
                                ((scroll_output.inner_rect.top() + EDGE_ZONE - pointer.y)
                                    / EDGE_ZONE)
                                    .clamp(0.0, 2.5)
                                    * -12.0
                            } else if pointer.y > scroll_output.inner_rect.bottom() - EDGE_ZONE {
                                ((pointer.y - (scroll_output.inner_rect.bottom() - EDGE_ZONE))
                                    / EDGE_ZONE)
                                    .clamp(0.0, 2.5)
                                    * 12.0
                            } else {
                                0.0
                            }
                        });
                -wheel_y + edge_y
            } else {
                0.0
            };
            if selection_scroll != 0.0 {
                let mut state = scroll_output.state;
                let max_y =
                    (scroll_output.content_size.y - scroll_output.inner_rect.height()).max(0.0);
                state.offset.y = (state.offset.y + selection_scroll).clamp(0.0, max_y);
                state.store(ui.ctx(), scroll_output.id);
                ui.ctx().request_repaint();
            }

            // The ScrollArea can own the blank viewport below a short document instead of the
            // TextEdit response. Handle that outer area too, so clicking anywhere in the source
            // column below the final row reliably places the caret at EOF. A click on a menu or
            // the picker over that area is theirs.
            let mut blank_tail = scroll_output.inner_rect;
            blank_tail.min.y = blank_tail.min.y.max(scroll_output.inner.8);
            let clicked_blank_tail = ui.input(|input| input.pointer.primary_clicked())
                && ui.input(|input| input.modifiers.is_none())
                && ui.rect_contains_pointer(blank_tail);
            if clicked_blank_tail {
                let id = scroll_output.inner.9;
                let end = egui::text::CCursor::new(
                    self.conv.editor.documents[index].content.chars().count(),
                );
                let caret = egui::text::CCursorRange::one(end);
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                    state.cursor.set_char_range(Some(caret));
                    state.store(ui.ctx(), id);
                }
                ui.ctx().memory_mut(|memory| memory.request_focus(id));
                self.conv
                    .editor
                    .group_editor_mut(pane)
                    .navigation_cursor_char = end.index.0;
                ui.ctx().request_repaint();
            }

            if scroll_output.inner.7 {
                self.autosave_scratchpad(index);
            }

            goto_definition_byte = scroll_output.inner.3;
            if let Some(caret_char) = scroll_output.inner.5 {
                self.conv
                    .editor
                    .group_editor_mut(pane)
                    .navigation_cursor_char = caret_char;
            }

            // Beside the editor's ScrollArea, left to right: the minimap and the scroll bar, or a
            // diff's ruler, which has a bar of its own.
            let view_h = editor_view_size.y.max(24.0);
            let content = scroll_output.content_size;
            let viewport = scroll_output.inner_rect.size();
            let offset = scroll_output.state.offset;
            let text_rect = scroll_output.inner_rect;
            let mut scrolled_y = None;
            // The pointer over any of it shows the bars, the lane under the text included.
            let mut area = gutter_rect.union(text_rect);
            if !wraps {
                area.max.y += LANE;
            }
            if let Some(decor) = &diff_decor {
                let (ruler_rect, _) =
                    ui.allocate_exact_size(egui::vec2(RULER_W, view_h), egui::Sense::hover());
                area = area.union(ruler_rect);
                let content_top = text_rect.top() - offset.y;
                let diff = self.conv.editor.documents[index].tab.diff.as_ref();
                let marks: Vec<_> = diff
                    .map(|diff| {
                        // `new_spans` follows the changes the editor last aligned.
                        let decor = diff.aligned_decor(decor);
                        diff.frame
                            .new_spans
                            .iter()
                            .zip(&decor.changes)
                            .map(|(&(top, bottom), change)| RulerMark {
                                top: top - content_top,
                                bottom: bottom - content_top,
                                removed: !change.old_lines.is_empty(),
                                added: !change.new_lines.is_empty(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let ruler = Ruler {
                    rect: ruler_rect,
                    area: diff.map_or(area, |diff| diff.area(area)),
                    content_h: content.y,
                    viewport_h: viewport.y,
                    scroll_y: offset.y,
                };
                scrolled_y = ruler.show(ui, marks);
            } else {
                let mut wheel_rect = egui::Rect::NOTHING;
                if prefs.minimap {
                    let size = egui::vec2(minimap_width, view_h);
                    let fraction = minimap::paint(
                        ui,
                        size,
                        &scroll_output,
                        editor_text_width,
                        scroll_output.inner.2,
                        self.conv.editor.documents[index]
                            .tab
                            .minimap_cache
                            .as_ref()
                            .expect("minimap geometry is prepared during editor rendering"),
                    );
                    scrolled_y = fraction.map(|f| (content.y - viewport.y).max(0.0) * f);
                    wheel_rect = ui.min_rect().with_min_x(text_rect.right());
                }
                let (lane, _) =
                    ui.allocate_exact_size(egui::vec2(LANE, view_h), egui::Sense::hover());
                area = area.union(lane);
                let bar = Bar {
                    axis: Axis::Y,
                    lane,
                    area,
                    content: content.y,
                    viewport: viewport.y,
                    offset: offset.y,
                };
                scrolled_y = scrolled_y
                    .or(bar.show(ui, scroll_output.id.with("bar_y")))
                    .or_else(|| bar.wheel_over(ui, wheel_rect.union(lane)));
            }
            let mut scrolled_x = None;
            if !wraps {
                let bar = Bar {
                    axis: Axis::X,
                    lane: egui::Rect::from_min_size(
                        text_rect.left_bottom(),
                        egui::vec2(text_rect.width(), LANE),
                    ),
                    area,
                    content: content.x,
                    viewport: viewport.x,
                    offset: offset.x,
                };
                scrolled_x = bar
                    .show(ui, scroll_output.id.with("bar_x"))
                    .or_else(|| bar.wheel_over(ui, bar.lane));
            }
            if scrolled_x.is_some() || scrolled_y.is_some() {
                let mut state = scroll_output.state;
                state.offset = egui::vec2(
                    scrolled_x.unwrap_or(offset.x),
                    scrolled_y.unwrap_or(offset.y),
                );
                state.store(ui.ctx(), scroll_output.id);
                ui.ctx().request_repaint();
            }

            // Sublime's Next/Previous Modification walks the Git changes in place.
            if diff_decor.is_none()
                && follows
                && let Some(forward) = ui.input_mut(take_modification_key)
                && let Some(line) = super::editor_logic::modification_target(
                    &git_line_changes,
                    scroll_output.inner.4.unwrap_or(0),
                    forward,
                )
            {
                let document = &self.conv.editor.documents[index];
                let byte: usize = document
                    .content
                    .split_inclusive('\n')
                    .take(line)
                    .map(str::len)
                    .sum();
                self.conv.editor.navigation_target = Some((document.path.clone(), byte..byte));
                self.conv.editor.focus_editor_next_frame = true;
                ui.ctx().request_repaint();
            }

            // Last: opening the diff changes how the document is laid out.
            if diff_decor.is_none() {
                self.gutter_marker_click(
                    ui,
                    index,
                    gutter_rect,
                    &scroll_output.inner.0,
                    &git_line_changes,
                );
            }
        });
        self.conv
            .editor
            .group_editor_mut(pane)
            .editor_selection_chars = editor_selection;
        if add_to_chat_picked {
            self.add_editor_to_chat(ui.ctx());
        }
        if let Some(byte) = goto_definition_byte {
            self.go_to_definition(byte, ui.ctx());
        }
    }
}

/// Invalidate every per-revision cache after the text changed. Returns the old minimap, which
/// keeps being shown until the new one is laid out.
pub(super) fn mark_document_edited(
    document: &mut crate::app::state::EditorDocument,
) -> Option<super::MinimapGeometry> {
    document.content_revision = document.content_revision.wrapping_add(1);
    document.dirty = document.content != document.saved_content;
    forget_layout(document)
}

/// Drops what was laid out from the text before it changed. Returns the old minimap, as
/// [`mark_document_edited`] does.
pub(super) fn forget_layout(
    document: &mut crate::app::state::EditorDocument,
) -> Option<super::MinimapGeometry> {
    // On large files (> 1k lines), keep the existing minimap geometry while actively typing so
    // we don't rescan 40k lines of indentation on every keystroke; `minimap::refresh` rebuilds
    // both indentation and syntax colors once typing settles.
    let defer_minimap = document
        .tab
        .minimap_cache
        .as_ref()
        .is_some_and(|m| m.line_count > 1_000);
    document.tab.layout_cache = EditorLayoutCache {
        edited_at: Some(std::time::Instant::now()),
        lines: document.tab.layout_cache.lines.take(),
        minimap_placeholder: defer_minimap,
        ..Default::default()
    };
    if defer_minimap {
        None
    } else {
        document.tab.minimap_cache.take()
    }
}

/// Next/Previous Modification: F7 / Shift+F7, and Sublime's Ctrl+. / Ctrl+, on macOS (elsewhere
/// Ctrl+. is Stop Response). Consumes the key; `Some(true)` means forward.
pub(super) fn take_modification_key(input: &mut egui::InputState) -> Option<bool> {
    use egui::{Key, Modifiers};
    // Shifted first: a pattern without Shift also matches with it held.
    if input.consume_key(Modifiers::SHIFT, Key::F7) {
        return Some(false);
    }
    if input.consume_key(Modifiers::NONE, Key::F7) {
        return Some(true);
    }
    if cfg!(target_os = "macos") {
        if input.consume_key(Modifiers::CTRL, Key::Period) {
            return Some(true);
        }
        if input.consume_key(Modifiers::CTRL, Key::Comma) {
            return Some(false);
        }
    }
    None
}

/// Height of one row of a diff pane's galley (rows never wrap there).
fn diff_row_height(galley: &egui::Galley) -> f32 {
    galley
        .rows
        .first()
        .map_or(crate::theme::editor_line_height(), |row| {
            row.rect().height()
        })
}

fn has_mutating_text_input(ui: &Ui) -> bool {
    ui.input(|input| {
        input.events.iter().any(|event| match event {
            egui::Event::Cut | egui::Event::Paste(_) | egui::Event::Text(_) => true,
            egui::Event::Ime(egui::ImeEvent::Preedit { .. } | egui::ImeEvent::Commit(_)) => true,
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                matches!(
                    key,
                    egui::Key::Backspace | egui::Key::Delete | egui::Key::Enter | egui::Key::Tab
                ) || (modifiers.command && matches!(key, egui::Key::Z | egui::Key::Y))
            }
            _ => false,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::EditorDocument;
    use egui_kittest::kittest::Queryable;
    use std::path::PathBuf;

    #[test]
    fn editor_context_menu_keeps_every_option_on_one_line() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let content = "fn demo() {\n    let value = 42;\n}\n".to_string();
        let doc = EditorDocument {
            preview: None,
            markdown_preview_open: false,
            path: PathBuf::from("example.rs"),
            is_scratchpad: false,
            untitled: None,
            saved_content: content.clone(),
            content,
            disk_modified: None,
            externally_modified: false,
            syntax_state: None,
            content_revision: 0,
            dirty: false,
            view: Default::default(),
            tab: Default::default(),
            media: None,
        };
        app.restore_layouts();
        app.conv.editor.documents.push(doc);
        app.show_document(0);

        let mut theme_ready = false;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(800.0, 400.0))
            .build_ui_state(
                |ui, app| {
                    if !theme_ready {
                        crate::theme::apply_theme(ui.ctx(), "dark");
                        theme_ready = true;
                        return;
                    }
                    app.render_editor_body(ui, &app.followed_pane().unwrap(), None);
                },
                app,
            );
        harness.run_steps(3);

        let editor_pos = egui::pos2(120.0, 60.0);
        let right_click = |harness: &mut egui_kittest::Harness<OxiApp>| {
            harness.event(egui::Event::PointerMoved(editor_pos));
            harness.event(egui::Event::PointerButton {
                pos: editor_pos,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            harness.event(egui::Event::PointerButton {
                pos: editor_pos,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run_steps(4);
        };

        // First open without selection so egui caches the narrower context-menu Area width.
        right_click(&mut harness);
        assert!(
            harness
                .query_by_label_contains("Go to Definition")
                .is_some()
        );
        assert!(
            harness
                .query_by_label_contains("Add Selection to Chat")
                .is_none()
        );
        harness.key_press(egui::Key::Escape);
        harness.run_steps(2);

        // Select text (double-click on code or Cmd/Ctrl+A) and open the context menu again.
        harness.event(egui::Event::PointerMoved(editor_pos));
        harness.event(egui::Event::PointerButton {
            pos: editor_pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        harness.event(egui::Event::PointerButton {
            pos: editor_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(2);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.run_steps(2);

        right_click(&mut harness);

        for label in [
            "Go to Definition",
            "Find References",
            "Add Selection to Chat",
        ] {
            let rect = harness.get_by_label_contains(label).rect();
            assert!(
                rect.height() <= 30.0,
                "context menu option {label:?} wrapped onto multiple lines (height = {:.1}px, width = {:.1}px)",
                rect.height(),
                rect.width()
            );
        }
    }

    #[test]
    fn plain_text_right_click_without_selection_offers_only_add_to_chat() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let content = "Just a plain note.\n".to_string();
        let doc = EditorDocument {
            preview: None,
            markdown_preview_open: false,
            path: PathBuf::from("notes.md"),
            is_scratchpad: true,
            untitled: None,
            saved_content: content.clone(),
            content,
            disk_modified: None,
            externally_modified: false,
            syntax_state: None,
            content_revision: 0,
            dirty: false,
            view: Default::default(),
            tab: Default::default(),
            media: None,
        };
        app.restore_layouts();
        app.conv.editor.documents.push(doc);
        app.show_document(0);

        let mut theme_ready = false;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(800.0, 400.0))
            .build_ui_state(
                |ui, app| {
                    if !theme_ready {
                        crate::theme::apply_theme(ui.ctx(), "dark");
                        theme_ready = true;
                        return;
                    }
                    app.render_editor_body(ui, &app.followed_pane().unwrap(), None);
                },
                app,
            );
        harness.run_steps(3);

        let editor_pos = egui::pos2(120.0, 60.0);
        harness.event(egui::Event::PointerMoved(editor_pos));
        harness.event(egui::Event::PointerButton {
            pos: editor_pos,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        harness.event(egui::Event::PointerButton {
            pos: editor_pos,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(4);

        assert!(harness.query_by_label_contains("Add to Chat").is_some());
        assert!(
            harness
                .query_by_label_contains("Go to Definition")
                .is_none()
        );
    }

    /// Below a short file, its menu and the picker lie over the empty area, where a click on the
    /// editor itself moves the caret to the end.
    #[test]
    fn a_click_on_what_lies_over_the_empty_area_keeps_the_selection() {
        use crate::app::add_to_chat::tests as add_to_chat;

        let folder = add_to_chat::Folder::new();
        let mut app = add_to_chat::app(&folder);
        app.open_editor_file(folder.0.join("a.rs"));
        app.open_chat_beside(app.session_key(0, 1));
        let mut window = add_to_chat::window(app);
        add_to_chat::add_editor_selection(&mut window, &folder);
        // Kept while another field has the keys, unlike `editor_selection_chars`.
        let document = window.state().conv.editor.active_document().unwrap();
        let text = document.tab.text_edit.unwrap();
        let selected = |window: &egui_kittest::Harness<'_, OxiApp>| {
            let state = egui::TextEdit::load_state(&window.ctx, text).unwrap();
            let selection = state.cursor.char_range().unwrap();
            let selection = selection.as_sorted_char_range();
            selection.start.0..selection.end.0
        };
        assert_eq!(selected(&window), 0..20);

        // The picker's row, with the editor still beside the chat.
        add_to_chat::choose_chat(&mut window, "Two, Current");
        assert_eq!(add_to_chat::attached(window.state()), ["a.rs:1-2"]);
        assert_eq!(selected(&window), 0..20);

        // The menu's item.
        let text = window.ctx.read_response(text).unwrap().rect;
        let on_selection = text.left_top() + egui::vec2(20.0, 10.0);
        add_to_chat::pick_from_menu(&mut window, on_selection, "Add Selection to Chat");
        assert!(add_to_chat::selected_row(&window).is_some());
        window.key_press(egui::Key::Escape);
        window.run_steps(3);
        assert_eq!(selected(&window), 0..20);

        // The empty area itself still takes the caret to the end.
        let below = egui::pos2(text.left() + 20.0, 500.0);
        add_to_chat::click_at(&mut window, below, egui::PointerButton::Primary);
        assert_eq!(selected(&window), 20..20);
    }
}
