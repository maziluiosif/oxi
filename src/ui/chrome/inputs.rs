//! Framed text inputs, toggles, checkboxes, choice marks, and form field labels.

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Frame, Margin, Response, RichText, Sense, Stroke,
    TextEdit, Ui,
};

use super::icon_glyph_rich;
use crate::theme::*;

/// A framed search field, [`CONTROL_HEIGHT`] high like the other framed inputs.
pub fn sidebar_text_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    const PAD_Y: i8 = 3;
    const BORDER: f32 = 1.0;
    let id = ui.id().with(("sidebar_text_field", hint));
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let frame = Frame::new()
        .fill(c_bg_input())
        .stroke(Stroke::new(
            BORDER,
            if focused {
                c_composer_focus_border()
            } else {
                c_border_subtle()
            },
        ))
        .corner_radius(RADIUS_CHIP)
        .inner_margin(Margin::symmetric(8, PAD_Y))
        .show(ui, |ui| {
            // The row is at least as high as egui's buttons otherwise.
            ui.spacing_mut().interact_size.y = CONTROL_HEIGHT - 2.0 * (f32::from(PAD_Y) + BORDER);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(icon_glyph_rich(ICON_SEARCH, FS_TINY, c_text_faint()));
                ui.add(
                    TextEdit::singleline(text)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .margin(Margin::symmetric(1, 0))
                        .font(FontId::proportional(FS_SMALL))
                        .desired_width(ui.available_width())
                        .hint_text(hint),
                )
            })
            .inner
        });
    finish_text_field(ui, frame, RADIUS_CHIP)
}

fn finish_text_field(ui: &Ui, frame: egui::InnerResponse<Response>, radius: u8) -> Response {
    let focused = frame.inner.has_focus();
    if ui.is_enabled() && (focused || frame.response.contains_pointer()) {
        ui.painter().rect_stroke(
            frame.response.rect,
            CornerRadius::same(radius),
            Stroke::new(
                1.0,
                if focused {
                    c_composer_focus_border()
                } else {
                    c_border()
                },
            ),
            egui::StrokeKind::Inside,
        );
    }
    frame.inner
}

/// Framed single-line settings input — matches the sidebar field language so settings
/// don't fall back to bare egui `TextEdit` chrome.
pub fn settings_text_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    settings_text_field_opts(ui, text, hint, false, f32::INFINITY)
}

/// Like [`settings_text_field`], but with an explicit width (e.g. short numeric fields).
pub fn settings_text_field_width(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    settings_text_field_opts(ui, text, hint, false, width)
}

/// Password variant of [`settings_text_field`].
pub fn settings_password_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    settings_text_field_opts(ui, text, hint, true, f32::INFINITY)
}

/// Password variant of [`settings_text_field_width`].
pub fn settings_password_field_width(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    settings_text_field_opts(ui, text, hint, true, width)
}

fn settings_text_field_opts(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    password: bool,
    width: f32,
) -> Response {
    let frame = Frame::new()
        .fill(c_bg_input())
        .stroke(Stroke::new(1.0, c_border_subtle()))
        .corner_radius(RADIUS_BUTTON)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            let mut edit = TextEdit::singleline(text)
                .frame(egui::Frame::NONE)
                .margin(Margin::symmetric(1, 0))
                .font(FontId::proportional(FS_SMALL))
                .desired_width(width)
                .hint_text(hint);
            if password {
                edit = edit.password(true);
            }
            ui.add(edit)
        });
    finish_text_field(ui, frame, RADIUS_BUTTON)
}

/// Framed multiline settings editor (system prompts, etc.).
pub fn settings_text_area(ui: &mut Ui, text: &mut String, hint: &str, rows: usize) -> Response {
    settings_text_area_opts(ui, text, hint, rows, FontId::proportional(FS_SMALL))
}

/// Monospace variant of [`settings_text_area`] (shell scripts, pasted text, etc.).
pub fn settings_text_area_mono(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    rows: usize,
) -> Response {
    settings_text_area_opts(ui, text, hint, rows, FontId::monospace(FS_SMALL))
}

fn settings_text_area_opts(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    rows: usize,
    font: FontId,
) -> Response {
    let frame = Frame::new()
        .fill(c_bg_input())
        .stroke(Stroke::new(1.0, c_border_subtle()))
        .corner_radius(RADIUS_BUTTON)
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.add(
                TextEdit::multiline(text)
                    .frame(egui::Frame::NONE)
                    .font(font)
                    .desired_width(f32::INFINITY)
                    .desired_rows(rows)
                    .hint_text(hint),
            )
        });
    finish_text_field(ui, frame, RADIUS_BUTTON)
}

/// Framed single-line input with an explicit id and optional right-side inset (for overlaid
/// match counters or inline rename controls) — keeps every inline/floating input visually
/// aligned with [`settings_text_field`] and [`sidebar_text_field`].
pub fn framed_singleline_input(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
    margin_right: i8,
) -> (egui::Rect, Response) {
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let frame = Frame::new()
        .fill(c_bg_input())
        .stroke(Stroke::new(
            1.0,
            if focused {
                c_composer_focus_border()
            } else {
                c_border_subtle()
            },
        ))
        .corner_radius(RADIUS_BUTTON)
        .inner_margin(Margin {
            left: 8,
            right: margin_right.max(8),
            top: 4,
            bottom: 4,
        })
        .show(ui, |ui| {
            let inner_w = (width - 8.0 - margin_right.max(8) as f32).max(24.0);
            ui.add(
                TextEdit::singleline(text)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .margin(Margin::symmetric(1, 0))
                    .font(FontId::proportional(FS_SMALL))
                    .desired_width(inner_w)
                    .hint_text(hint),
            )
        });
    let rect = frame.response.rect;
    let resp = finish_text_field(ui, frame, RADIUS_BUTTON);
    (rect, resp)
}

/// Width of the [`toggle`] track; with [`TOGGLE_GAP`], the indent that lines help text up
/// with a toggle's label.
pub const TOGGLE_W: f32 = 28.0;
pub const TOGGLE_GAP: f32 = 8.0;

/// On/off switch with a label, a drop-in for `ui.checkbox` in Settings: egui's checkbox box
/// nearly vanished on the card background, so a checked option read as plain text.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: impl Into<egui::WidgetText>) -> Response {
    const TRACK_H: f32 = 16.0;
    let text: egui::WidgetText = label.into();
    let label_text = text.text().to_owned();
    let galley = (!label_text.is_empty()).then(|| {
        text.into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            (ui.available_width() - TOGGLE_W - TOGGLE_GAP).max(40.0),
            egui::TextStyle::Body,
        )
    });
    let row_h = galley
        .as_ref()
        .map_or(TRACK_H, |g| g.size().y / g.rows.len().max(1) as f32);
    // Taller than the text so a stack of toggles without help lines doesn't crowd.
    let line_h = row_h.max(24.0);
    let size = egui::vec2(
        TOGGLE_W + galley.as_ref().map_or(0.0, |g| TOGGLE_GAP + g.size().x),
        galley
            .as_ref()
            .map_or(0.0, |g| g.size().y + line_h - row_h)
            .max(line_h),
    );
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            *on,
            &label_text,
        )
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
    let t = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    let track = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.top() + (line_h - TRACK_H) * 0.5),
        egui::vec2(TOGGLE_W, TRACK_H),
    );
    let off_fill = if hovered {
        c_border()
    } else {
        c_bg_elevated_2()
    };
    let fill = lerp_color(off_fill, c_accent(), t);
    let radius = CornerRadius::same(255);
    ui.painter().rect_filled(track, radius, fill);
    if t < 1.0 {
        ui.painter().rect_stroke(
            track,
            radius,
            Stroke::new(1.0, lerp_color(c_border(), c_accent(), t)),
            egui::StrokeKind::Inside,
        );
    }
    let knob_r = TRACK_H * 0.5 - 3.0;
    let knob_x = egui::lerp(
        (track.left() + 3.0 + knob_r)..=(track.right() - 3.0 - knob_r),
        t,
    );
    ui.painter().circle_filled(
        egui::pos2(knob_x, track.center().y),
        knob_r,
        lerp_color(c_text_muted(), Color32::from_gray(248), t),
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            track.expand(2.0),
            radius,
            Stroke::new(1.0, c_accent()),
            egui::StrokeKind::Outside,
        );
    }
    if let Some(galley) = galley {
        ui.painter().galley(
            egui::pos2(
                track.right() + TOGGLE_GAP,
                rect.top() + (line_h - row_h) * 0.5,
            ),
            galley,
            c_text(),
        );
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Side of the box or dot [`paint_choice_mark`] draws.
pub const CHOICE_MARK: f32 = 14.0;

/// A check box (`multi`) or radio dot, drawn by hand in `mark`: egui's own take the faint
/// widget fill and border, and nearly vanish on cards and tinted backgrounds.
pub fn paint_choice_mark(
    painter: &egui::Painter,
    mark: egui::Rect,
    multi: bool,
    picked: bool,
    hovered: bool,
) {
    let outline = Stroke::new(
        1.5,
        if picked {
            c_accent()
        } else if hovered {
            c_text()
        } else {
            c_text_muted()
        },
    );
    if multi {
        let radius = CornerRadius::same(3);
        if picked {
            painter.rect_filled(mark, radius, c_accent());
            let c = mark.center();
            let tick = Stroke::new(1.6, c_on_accent());
            painter.line_segment([c + egui::vec2(-3.5, 0.0), c + egui::vec2(-1.2, 2.6)], tick);
            painter.line_segment([c + egui::vec2(-1.2, 2.6), c + egui::vec2(3.6, -2.8)], tick);
        } else {
            painter.rect_stroke(mark, radius, outline, egui::StrokeKind::Inside);
        }
    } else {
        painter.circle_stroke(mark.center(), mark.width() * 0.5 - 0.75, outline);
        if picked {
            painter.circle_filled(mark.center(), mark.width() * 0.25, c_accent());
        }
    }
}

/// Check box with a label, a drop-in for `ui.checkbox` where a switch would read wrong (an
/// option of an action about to happen, not a setting).
pub fn checkbox(ui: &mut Ui, on: &mut bool, label: impl Into<egui::WidgetText>) -> Response {
    const GAP: f32 = 8.0;
    let text: egui::WidgetText = label.into();
    let label_text = text.text().to_owned();
    let galley = text.into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        (ui.available_width() - CHOICE_MARK - GAP).max(40.0),
        egui::TextStyle::Body,
    );
    let row_h = galley.size().y / galley.rows.len().max(1) as f32;
    let line_h = row_h.max(CHOICE_MARK + 6.0);
    let size = egui::vec2(
        CHOICE_MARK + GAP + galley.size().x,
        galley.size().y + line_h - row_h,
    );
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            *on,
            &label_text,
        )
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
    let mark = egui::Rect::from_center_size(
        egui::pos2(rect.left() + CHOICE_MARK * 0.5, rect.top() + line_h * 0.5),
        egui::vec2(CHOICE_MARK, CHOICE_MARK),
    );
    paint_choice_mark(ui.painter(), mark, true, *on, hovered);
    if response.has_focus() {
        ui.painter().rect_stroke(
            mark.expand(2.0),
            CornerRadius::same(5),
            Stroke::new(1.0, c_accent()),
            egui::StrokeKind::Outside,
        );
    }
    ui.painter().galley(
        egui::pos2(mark.right() + GAP, rect.top() + (line_h - row_h) * 0.5),
        galley,
        c_text(),
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// Single-line label → value field row used on settings panels.
pub fn field_label(ui: &mut Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).size(FS_TINY).color(c_text_muted()));
    ui.add_space(3.0);
}

/// Like [`field_label`], but without the leading gap (for the first field in a card).
pub fn field_label_first(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(FS_TINY).color(c_text_muted()));
    ui.add_space(3.0);
}

/// Muted helper line under a control (kept short so cards stay scannable).
pub fn field_hint(ui: &mut Ui, text: &str) {
    ui.add_space(3.0);
    ui.label(RichText::new(text).size(FS_TINY).color(c_text_faint()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sidebar_text_field_is_as_high_as_the_other_controls() {
        let ctx = egui::Context::default();
        let mut height = 0.0;
        for frame in 0..3 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                if frame == 0 {
                    crate::theme::apply_theme(ui.ctx(), "dark");
                    return;
                }
                let field = ui.scope(|ui| sidebar_text_field(ui, &mut String::new(), "Search"));
                height = field.response.rect.height();
            });
        }
        assert_eq!(height, CONTROL_HEIGHT);
    }
}
