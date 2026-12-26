//! The app's scroll bars: one look, one behaviour, and room of their own.
//!
//! Most of the app scrolls in an [`egui::ScrollArea`], whose bar takes its look from the style in
//! `theme/style.rs`. That style also reserves a [`LANE`] at the right of what scrolls, so the bar
//! never covers it. [`Bar`] is the same bar for places egui can't put one: beside the minimap
//! or a diff's change marks, or on a terminal, which has no `ScrollArea`.

use eframe::egui::scroll_area::{ScrollAreaOutput, ScrollBarVisibility};
use eframe::egui::{
    self, Id, Margin, NumExt as _, Rangef, Rect, ScrollArea, Sense, Ui, UiBuilder, lerp, pos2,
    remap, remap_clamp, vec2,
};

/// The room kept free for a scroll bar: the 6 px of a hovered bar, and 2 px before it.
pub const LANE: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
}

/// A scroll bar drawn by hand. It follows `ScrollArea`'s floating bar: hidden until the pointer is
/// over `area`, wider under the pointer, dragged from where it was grabbed, and centred on a click
/// beside it.
pub struct Bar {
    pub axis: Axis,
    /// The room it is drawn in, at the far edge.
    pub lane: Rect,
    /// What the pointer is over when the bar shows.
    pub area: Rect,
    pub content: f32,
    pub viewport: f32,
    pub offset: f32,
}

impl Bar {
    fn max_offset(&self) -> f32 {
        (self.content - self.viewport).max(0.0)
    }

    /// Whether there is anything to scroll to. Rounded as `ScrollArea` does, so that a fraction of
    /// a pixel doesn't bring up a bar.
    fn scrolls(&self) -> bool {
        self.viewport.ceil() < self.content
    }

    fn handle_length(&self, track: Rangef, min: f32) -> f32 {
        (track.span() * (self.viewport / self.content))
            .at_least(min)
            .at_most(track.span())
    }

    /// The offset a wheel turned over `rect` scrolls to. For what is drawn beside a `ScrollArea`,
    /// where its own wheel handling doesn't reach.
    pub fn wheel_over(&self, ui: &Ui, rect: Rect) -> Option<f32> {
        if !self.scrolls() || !ui.rect_contains_pointer(rect) {
            return None;
        }
        let delta = ui.input(|i| i.smooth_scroll_delta);
        let delta = match self.axis {
            Axis::X => delta.x,
            Axis::Y => delta.y,
        };
        (delta != 0.0).then(|| (self.offset - delta).clamp(0.0, self.max_offset()))
    }

    /// Draws the bar, and returns the offset it was dragged or clicked to.
    pub fn show(&self, ui: &mut Ui, id: Id) -> Option<f32> {
        if !self.scrolls() {
            return None;
        }
        let style = ui.spacing().scroll;
        let (track, across) = match self.axis {
            Axis::X => (self.lane.x_range(), self.lane.y_range()),
            Axis::Y => (self.lane.y_range(), self.lane.x_range()),
        };
        let response = ui.interact(self.lane, id, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::new(egui::WidgetType::ScrollBar));
        let held = response.hovered() || response.dragged();

        let length = self.handle_length(track, style.handle_min_length);
        let travel = Rangef::new(track.min, track.max - length);
        let max_offset = self.max_offset();
        let handle_start =
            |offset: f32| remap_clamp(offset, 0.0..=max_offset, travel.min..=travel.max);

        let grab_id = id.with("grab");
        let mut offset = self.offset.clamp(0.0, max_offset);
        let mut moved = None;
        if let Some(pointer) = response.interact_pointer_pos() {
            let pointer = match self.axis {
                Axis::X => pointer.x,
                Axis::Y => pointer.y,
            };
            let start = handle_start(offset);
            // Where the handle is held. Pressed beside it, it comes to the pointer.
            let grab = ui.data(|d| d.get_temp::<f32>(grab_id)).unwrap_or_else(|| {
                if (start..=start + length).contains(&pointer) {
                    pointer - start
                } else {
                    pointer - (pointer - length / 2.0).clamp(travel.min, travel.max)
                }
            });
            ui.data_mut(|d| d.insert_temp(grab_id, grab));
            if travel.span() > 0.0 {
                offset = remap(pointer - grab, travel.min..=travel.max, 0.0..=max_offset)
                    .clamp(0.0, max_offset);
                if offset != self.offset {
                    moved = Some(offset);
                }
            }
        } else {
            ui.data_mut(|d| d.remove::<f32>(grab_id));
        }

        let over_area = ui.rect_contains_pointer(self.area) && ui.ctx().dragged_id().is_none();
        let shown = ui
            .ctx()
            .animate_bool_responsive(id.with("over_area"), over_area);
        let widened = ui.ctx().animate_bool_responsive(id.with("held"), held);
        let (handle_opacity, track_opacity) = if held {
            (
                style.interact_handle_opacity,
                style.interact_background_opacity,
            )
        } else {
            (
                lerp(
                    style.dormant_handle_opacity..=style.active_handle_opacity,
                    shown,
                ),
                if over_area {
                    style.active_background_opacity
                } else {
                    style.dormant_background_opacity
                },
            )
        };
        let width = lerp(style.floating_width..=style.bar_width, widened);
        let across = Rangef::new(across.max - width, across.max);
        let bar = |along: Rangef| match self.axis {
            Axis::X => Rect::from_x_y_ranges(along, across),
            Axis::Y => Rect::from_x_y_ranges(across, along),
        };
        let start = handle_start(offset);
        let handle = bar(Rangef::new(start, start + length));
        let visuals = ui.visuals();
        let over_handle = response.hovered()
            && ui.input(|i| i.pointer.latest_pos().is_some_and(|p| handle.contains(p)));
        let widget = if response.is_pointer_button_down_on() {
            &visuals.widgets.active
        } else if over_handle {
            &visuals.widgets.hovered
        } else {
            &visuals.widgets.inactive
        };
        let color = if style.foreground_color {
            widget.fg_stroke.color
        } else {
            widget.bg_fill
        };
        let painter = ui.painter();
        painter.rect_filled(
            bar(track),
            widget.corner_radius,
            visuals.extreme_bg_color.gamma_multiply(track_opacity),
        );
        painter.rect_filled(
            handle,
            widget.corner_radius,
            color.gamma_multiply(handle_opacity),
        );
        moved
    }
}

pub trait ScrollAreaExt {
    /// Shows a vertical area whose bar sits in the `padding` that is already empty right of `ui`.
    /// What scrolls loses only the part of the [`LANE`] that doesn't fit there.
    fn show_in_padding<R>(
        self,
        ui: &mut Ui,
        padding: f32,
        add_contents: impl FnOnce(&mut Ui) -> R,
    ) -> ScrollAreaOutput<R>;

    /// Shows an area that scrolls both ways and fills `ui`, with a [`LANE`] at its right and one
    /// at its bottom. Room reserved inside what scrolls would scroll sideways with it.
    fn show_both_ways<R>(
        self,
        ui: &mut Ui,
        add_contents: impl FnOnce(&mut Ui, Rect) -> R,
    ) -> ScrollAreaOutput<R>;
}

impl ScrollAreaExt for ScrollArea {
    fn show_in_padding<R>(
        self,
        ui: &mut Ui,
        padding: f32,
        add_contents: impl FnOnce(&mut Ui) -> R,
    ) -> ScrollAreaOutput<R> {
        let reach = padding.clamp(0.0, LANE);
        let mut rect = ui.available_rect_before_wrap();
        rect.max.x += reach;
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt("scroll_in_padding")
                .max_rect(rect)
                .layout(*ui.layout()),
        );
        let output = self.show(&mut child, add_contents);
        let mut used = child.min_rect();
        used.max.x = (used.max.x - reach).max(used.min.x);
        ui.advance_cursor_after_rect(used);
        output
    }

    fn show_both_ways<R>(
        self,
        ui: &mut Ui,
        add_contents: impl FnOnce(&mut Ui, Rect) -> R,
    ) -> ScrollAreaOutput<R> {
        let outer = ui.available_rect_before_wrap();
        let inner = Rect::from_min_max(outer.min, (outer.max - vec2(LANE, LANE)).max(outer.min));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
        let mut output = self
            .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
            .content_margin(Margin::ZERO)
            .show_viewport(&mut child, add_contents);
        ui.advance_cursor_after_rect(outer);

        let vertical = Bar {
            axis: Axis::Y,
            lane: Rect::from_min_max(
                pos2(inner.right(), outer.top()),
                inner.max + vec2(LANE, 0.0),
            ),
            area: outer,
            content: output.content_size.y,
            viewport: output.inner_rect.height(),
            offset: output.state.offset.y,
        };
        let horizontal = Bar {
            axis: Axis::X,
            lane: Rect::from_min_max(
                pos2(outer.left(), inner.bottom()),
                inner.max + vec2(0.0, LANE),
            ),
            area: outer,
            content: output.content_size.x,
            viewport: output.inner_rect.width(),
            offset: output.state.offset.x,
        };
        let y = vertical
            .show(ui, output.id.with("bar_y"))
            .or_else(|| vertical.wheel_over(ui, vertical.lane));
        let x = horizontal
            .show(ui, output.id.with("bar_x"))
            .or_else(|| horizontal.wheel_over(ui, horizontal.lane));
        if x.is_some() || y.is_some() {
            output.state.offset = vec2(
                x.unwrap_or(output.state.offset.x),
                y.unwrap_or(output.state.offset.y),
            );
            output.state.store(ui.ctx(), output.id);
            ui.ctx().request_repaint();
        }
        output
    }
}

#[cfg(test)]
#[path = "scrollbar_tests.rs"]
mod tests;
