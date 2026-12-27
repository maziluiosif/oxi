//! The overview ruler of a diff: where its changes are, and the scroll bar beside them.

use eframe::egui::{self, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::theme::*;
use crate::ui::scrollbar::{Axis, Bar, LANE};

const MARKS_W: f32 = 12.0;
/// The marks and the scroll bar's lane.
pub(crate) const RULER_W: f32 = MARKS_W + LANE;

/// A change in the diff, in content coordinates.
pub(crate) struct RulerMark {
    pub top: f32,
    pub bottom: f32,
    pub removed: bool,
    pub added: bool,
}

pub(crate) struct Ruler {
    /// Beside the text and as tall as it.
    pub rect: Rect,
    /// The diff: the scroll bar shows while the pointer is over it.
    pub area: Rect,
    pub content_h: f32,
    pub viewport_h: f32,
    pub scroll_y: f32,
}

impl Ruler {
    /// Draws the ruler, and returns the offset it was used to scroll to: a mark clicked or dragged
    /// over comes to the middle of the view.
    pub(crate) fn show(
        &self,
        ui: &mut Ui,
        marks: impl IntoIterator<Item = RulerMark>,
    ) -> Option<f32> {
        let rect = self.rect;
        let marks_rect = rect.with_max_x(rect.left() + MARKS_W);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, c_bg_main());
        painter.vline(
            rect.left() + 0.5,
            rect.y_range(),
            Stroke::new(1.0, c_border_subtle()),
        );
        let total = self.content_h.max(1.0);
        // Short diffs map 1:1 instead of stretching their few changes over the whole ruler.
        let scale = rect.height() / total.max(self.viewport_h);
        let lane = (MARKS_W - 4.0) / 2.0;
        for mark in marks {
            let y = rect.top() + mark.top * scale;
            let size = vec2(lane, ((mark.bottom - mark.top) * scale).max(2.0));
            let left = rect.left() + 2.0;
            for (there, x, color) in [
                (mark.removed, left, c_diff_del_fg()),
                (mark.added, left + lane, c_diff_add_fg()),
            ] {
                if there {
                    painter.rect_filled(
                        Rect::from_min_size(pos2(x, y), size),
                        0.0,
                        color.gamma_multiply(0.8),
                    );
                }
            }
        }

        let id = ui.id().with("diff_ruler");
        let bar = Bar {
            axis: Axis::Y,
            lane: rect.with_min_x(marks_rect.right()),
            area: self.area,
            content: self.content_h,
            viewport: self.viewport_h,
            offset: self.scroll_y,
        };
        let scrolled = bar.show(ui, id.with("bar"));
        if total <= self.viewport_h {
            return None;
        }
        let response = ui.interact(marks_rect, id, Sense::click_and_drag());
        let jumped = (response.clicked() || response.dragged())
            .then(|| response.interact_pointer_pos())
            .flatten()
            .map(|pointer: egui::Pos2| {
                ((pointer.y - rect.top()) / scale - self.viewport_h / 2.0)
                    .clamp(0.0, total - self.viewport_h)
            });
        scrolled.or(jumped).or_else(|| bar.wheel_over(ui, rect))
    }
}
