//! Reusable chrome primitives shared across panels: draggable splitters, compact on-demand
//! toolbar search fields, and inline rename inputs.

use eframe::egui::{self, Align, FontId, Frame, Layout, Margin, Rect, Sense, Stroke, TextEdit, Ui};

use crate::theme::*;

/// Outcome of rendering an inline rename field for one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineRenameOutcome {
    Editing,
    Commit,
    Cancel,
}

/// Draw a vertical draggable splitter between two side-by-side panes.
///
/// - `left_x`: left edge of the two-pane region.
/// - `total_width`: combined width of left pane + splitter + right pane.
/// - `top_y` / `height`: vertical span of the splitter.
/// - `sep_w`: width the splitter takes between the panes; its line is in the middle.
/// - `grab`: how far it can be grabbed past `sep_w`, over the left and the right pane. Panes it
///   reaches over must be drawn first, so it is on top of them.
/// - `min_left` / `min_right`: minimum pixel widths for the two panes.
/// - `min_ratio` / `max_ratio`: allowed normalized ratio bounds.
/// - `default_ratio`: ratio restored on double-click.
/// - `ratio`: current normalized ratio, updated in place when dragged or double-clicked.
///
/// Advances the UI cursor past the splitter rect and returns true if `ratio` changed.
#[allow(clippy::too_many_arguments)]
pub fn vertical_splitter(
    ui: &mut Ui,
    id: egui::Id,
    left_x: f32,
    total_width: f32,
    top_y: f32,
    height: f32,
    sep_w: f32,
    grab: (f32, f32),
    min_left: f32,
    min_right: f32,
    min_ratio: f32,
    max_ratio: f32,
    default_ratio: f32,
    ratio: &mut f32,
) -> bool {
    let boundary_x = ui.cursor().min.x;
    let sep_rect = Rect::from_min_size(egui::pos2(boundary_x, top_y), egui::vec2(sep_w, height));
    let grab_rect = Rect::from_min_max(
        sep_rect.min - egui::vec2(grab.0, 0.0),
        sep_rect.max + egui::vec2(grab.1, 0.0),
    );
    let sep = ui.interact(grab_rect, id, Sense::click_and_drag());
    if sep.hovered() || sep.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let mut changed = false;
    if sep.double_clicked() {
        *ratio = default_ratio.clamp(min_ratio, max_ratio);
        changed = true;
    } else if sep.dragged()
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        let usable = (total_width - sep_w).max(1.0);
        let lo = min_left.min(usable * 0.5);
        let hi = (usable - min_right).max(lo);
        let new_left = (pos.x - left_x).clamp(lo, hi);
        *ratio = (new_left / usable).clamp(min_ratio, max_ratio);
        changed = true;
    }
    let sep_col = if sep.hovered() || sep.dragged() {
        c_accent()
    } else {
        c_border_subtle()
    };
    ui.painter().vline(
        sep_rect.center().x,
        sep_rect.y_range(),
        Stroke::new(1.0, sep_col),
    );
    ui.advance_cursor_after_rect(sep_rect);
    changed
}

/// Compact one-row on-demand search/filter field matching the Chats sidebar toolbar.
///
/// Renders a framed search input plus a close (`×`) button. Pressing Escape, clicking close, or
/// blurring while empty clears `query` and sets `*open = false`. Returns `true` if the field was
/// closed this frame.
pub fn toolbar_search_field(
    ui: &mut Ui,
    query: &mut String,
    hint: &str,
    open: &mut bool,
    focus_next_frame: &mut bool,
) -> bool {
    const GAP: f32 = 2.0;
    let mut dismissed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        ui.set_height(CONTROL_HEIGHT);
        let search_w = (ui.available_width() - CONTROL_HEIGHT - GAP).max(48.0);
        let field = ui
            .allocate_ui_with_layout(
                egui::vec2(search_w, CONTROL_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(search_w);
                    super::sidebar_text_field(ui, query, hint)
                },
            )
            .inner;
        if std::mem::take(focus_next_frame) {
            field.request_focus();
        }
        let escaped = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        if field.lost_focus() {
            ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
        }
        let closed = super::icon_button_plain(ui, ICON_CLOSE, CONTROL_HEIGHT, false)
            .on_hover_text("Close filter (Esc)")
            .clicked();
        let left_empty = field.lost_focus() && query.trim().is_empty();
        if escaped || closed || left_empty {
            query.clear();
            *open = false;
            dismissed = true;
        }
    });
    dismissed
}

/// Compact inline rename text input for tree rows, tab headers, or list items.
///
/// Consumes Enter (commit) and Escape (cancel) so surrounding panels/cards don't receive them.
/// Blur commits if `commit_on_blur` is true, or cancels otherwise.
pub fn inline_rename_field(
    ui: &mut Ui,
    id: egui::Id,
    draft: &mut String,
    focus_next_frame: &mut bool,
    width: f32,
    commit_on_blur: bool,
) -> InlineRenameOutcome {
    let mut outcome = InlineRenameOutcome::Editing;
    let response = Frame::new()
        .fill(c_bg_input())
        .stroke(Stroke::new(1.0, c_composer_focus_border()))
        .corner_radius(RADIUS_CHIP)
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.add(
                TextEdit::singleline(draft)
                    .id(id)
                    .frame(Frame::NONE)
                    .margin(Margin::symmetric(1, 0))
                    .font(FontId::proportional(FS_SMALL))
                    .desired_width(width.max(36.0)),
            )
        })
        .inner;

    if std::mem::take(focus_next_frame) {
        response.request_focus();
        // Select all text when first focusing so typing replaces immediately.
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            let end = draft.chars().count();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(end),
                )));
            state.store(ui.ctx(), id);
        }
    }

    if response.lost_focus() {
        let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let esc = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if esc {
            outcome = InlineRenameOutcome::Cancel;
        } else if enter || commit_on_blur {
            outcome = InlineRenameOutcome::Commit;
        } else {
            outcome = InlineRenameOutcome::Cancel;
        }
    } else if response.has_focus() {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
            outcome = InlineRenameOutcome::Commit;
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            outcome = InlineRenameOutcome::Cancel;
        }
    }

    outcome
}
