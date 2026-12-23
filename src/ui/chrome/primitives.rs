//! Reusable chrome primitives shared across panels: draggable splitters, compact on-demand
//! toolbar search fields, and inline rename inputs.

use eframe::egui::{
    self, Align, FontId, Frame, Layout, Margin, Pos2, Rect, Sense, Stroke, TextEdit, Ui,
};

use crate::theme::*;

/// Outcome of rendering an inline rename field for one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineRenameOutcome {
    Editing,
    Commit,
    Cancel,
}

/// What a splitter was used for this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SplitterAction {
    /// It is dragged, with the pointer here.
    Drag(Pos2),
    DoubleClick,
}

/// Draw a draggable splitter in `gap`, the room between two panes: side by side, or above each
/// other if `stacked`. Its line is in the middle of the gap.
///
/// It can be grabbed anywhere in `grab`. Panes that reaches over must be drawn first, so it is
/// on top of them.
pub fn splitter(
    ui: &Ui,
    id: egui::Id,
    gap: Rect,
    grab: Rect,
    stacked: bool,
) -> Option<SplitterAction> {
    let sep = ui.interact(grab, id, Sense::click_and_drag());
    let color = if sep.hovered() || sep.dragged() {
        ui.ctx().set_cursor_icon(if stacked {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        });
        c_accent()
    } else {
        c_border_subtle()
    };
    let stroke = Stroke::new(1.0, color);
    if stacked {
        ui.painter().hline(gap.x_range(), gap.center().y, stroke);
    } else {
        ui.painter().vline(gap.center().x, gap.y_range(), stroke);
    }
    if sep.double_clicked() {
        Some(SplitterAction::DoubleClick)
    } else if sep.dragged() {
        sep.interact_pointer_pos().map(SplitterAction::Drag)
    } else {
        None
    }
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

/// Compact inline rename text input for tree rows or list items.
///
/// Consumes Enter (commit) and Escape (cancel) so surrounding panels/cards don't receive them.
/// Blur cancels.
pub fn inline_rename_field(
    ui: &mut Ui,
    id: egui::Id,
    draft: &mut String,
    focus_next_frame: &mut bool,
    width: f32,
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
        outcome = if enter && !esc {
            InlineRenameOutcome::Commit
        } else {
            InlineRenameOutcome::Cancel
        };
    } else if response.has_focus() {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
            outcome = InlineRenameOutcome::Commit;
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            outcome = InlineRenameOutcome::Cancel;
        }
    }

    outcome
}
