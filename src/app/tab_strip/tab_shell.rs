//! What every tab of the strip draws the same way, whatever it shows: its size, its fill and
//! accent bar, how it is announced, and its corner at the right, a ✕ (a pin while pinned, or an
//! unsaved dot). Each kind of tab draws its own icon and label inside.

use std::sync::Arc;

use eframe::egui::{self, CornerRadius, FontId, Galley, Rect, Response, Sense, Ui};

use super::{GAP, ICON, TAB_H, TAB_MAX_W, TAB_PAD_X, TabState, pin_button};
use crate::theme::*;

/// Room for the corner (✕, pin or unsaved dot) at the right of a tab.
const CORNER_SLOT: f32 = 18.0;
/// The corner's ✕ or pin.
const CORNER_W: f32 = 16.0;

/// A tab's label on one line, cut short with "…" where it would make the tab too wide. `extra`
/// is what sits between the tab's icon and its label.
pub(super) fn label_job(
    text: &str,
    font: FontId,
    color: egui::Color32,
    extra: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    let width = TAB_MAX_W - ICON - GAP - extra - CORNER_SLOT - TAB_PAD_X * 2.0;
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    job
}

/// A click on a tab's corner: its ✕ (or a middle click on the tab), or its pin.
pub(super) enum CornerClick {
    Close,
    Unpin,
}

/// One tab, laid out and painted up to its icon and label.
pub(super) struct TabShell {
    pub(super) rect: Rect,
    pub(super) response: Response,
    /// The pointer is over the tab (its corner included) or its menu is open.
    pub(super) hovered: bool,
    active: bool,
}

impl TabShell {
    /// Lays out a tab whose icon is followed by `after_icon` of content (what sits before the
    /// label, then the label), announces it as `announced`, scrolls it into view when `state`
    /// says to, and paints its fill and, when it is in front, its accent bar.
    pub(super) fn new(ui: &mut Ui, after_icon: f32, announced: &str, state: TabState) -> Self {
        let TabState { active, reveal } = state;
        let width = TAB_PAD_X * 2.0 + ICON + GAP + after_icon + CORNER_SLOT;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, TAB_H), Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, announced)
        });
        if active && reveal {
            response.scroll_to_me(None);
        }
        let hovered = ui.rect_contains_pointer(rect) || response.context_menu_opened();
        let fill = if active {
            c_row_active()
        } else if hovered {
            c_row_hover()
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(RADIUS_ROW), fill);
        if active {
            let bar = Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
                egui::vec2(rect.width() - 8.0, 2.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(1), c_accent());
        }
        Self {
            rect,
            response,
            hovered,
            active,
        }
    }

    /// The centre of the tab's icon.
    pub(super) fn icon_center(&self) -> egui::Pos2 {
        egui::pos2(
            self.rect.left() + TAB_PAD_X + ICON / 2.0,
            self.rect.center().y,
        )
    }

    /// Where what follows the icon starts.
    pub(super) fn after_icon(&self) -> f32 {
        self.rect.left() + TAB_PAD_X + ICON + GAP
    }

    /// Where the inline rename field goes: from `left` to the tab's right edge.
    pub(super) fn rename_area(&self, left: f32) -> Rect {
        Rect::from_min_max(
            egui::pos2(left, self.rect.top() + 3.0),
            egui::pos2(self.rect.right() - 4.0, self.rect.bottom() - 3.0),
        )
    }

    /// Draws the label `galley` from `left`, centred on the tab's height.
    pub(super) fn paint_label(
        &self,
        ui: &Ui,
        left: f32,
        galley: Arc<Galley>,
        color: egui::Color32,
    ) {
        let top = self.rect.center().y - galley.size().y / 2.0;
        ui.painter().galley(egui::pos2(left, top), galley, color);
    }

    /// The tab's corner: its ✕ (shown while the tab is hovered or in front), or while `pinned`
    /// the pin that unpins it. A `dirty` tab shows an unsaved dot there until the pointer is over
    /// it. A middle click on an unpinned tab closes it too. `label` names the tab to screen
    /// readers ("Close x", "Unpin x").
    pub(super) fn corner(
        &self,
        ui: &mut Ui,
        label: &str,
        pinned: bool,
        dirty: bool,
    ) -> Option<CornerClick> {
        let slot = Rect::from_center_size(
            egui::pos2(
                self.rect.right() - TAB_PAD_X / 2.0 - CORNER_W / 2.0,
                self.rect.center().y,
            ),
            egui::vec2(CORNER_W, CORNER_W),
        );
        let dot_color = if self.active {
            c_text()
        } else {
            c_text_muted()
        };
        if pinned {
            let pin_shown = self.hovered || !dirty;
            let pin = pin_button(ui, self.response.id.with("pin"), slot, label, pin_shown);
            if !pin_shown && !pin.hovered() {
                ui.painter().circle_filled(slot.center(), 3.0, dot_color);
            }
            return pin.clicked().then_some(CornerClick::Unpin);
        }
        let close = ui.interact(slot, self.response.id.with("close"), Sense::click());
        close.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Close {label}"),
            )
        });
        if close.hovered() {
            ui.painter()
                .rect_filled(slot, CornerRadius::same(4), c_row_hover());
        }
        if self.hovered || (self.active && !dirty) {
            crate::ui::chrome::paint_close_mark(
                ui.painter(),
                slot.center(),
                3.0,
                if close.hovered() {
                    c_text_strong()
                } else {
                    c_text_muted()
                },
            );
        } else if dirty {
            ui.painter().circle_filled(slot.center(), 3.0, dot_color);
        }
        (close.clicked() || self.response.middle_clicked()).then_some(CornerClick::Close)
    }
}
