//! Settings building blocks: elevated rounded cards holding label-left / control-right rows,
//! segmented controls, explicit `[ Auto | Ask ]` permission selectors, and disclosures with
//! live summary badges.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, RichText, Sense, Stroke, Ui, UiBuilder,
};

use super::{
    card_divider_color, card_frame, keyboard_focus_ring, settings_card_header,
    settings_reveal_flash, toggle,
};
use crate::theme::*;
use crate::ui::select_menu::{SelectMenu, SelectOption};

/// Vertical padding above and below each row's content.
const ROW_PAD: f32 = 10.0;
/// Gap between a row's text and its control.
const ROW_GAP: f32 = 20.0;
/// Space between two sections on a page.
pub const SECTION_GAP: f32 = 20.0;
/// Width of select and short text controls on the right of a row.
pub const CONTROL_W: f32 = 220.0;
/// Standard width for slider controls in settings rows.
pub const SLIDER_W: f32 = 140.0;
/// Minimum label column width before a setting row stacks its control below the text.
const MIN_ROW_TEXT_W: f32 = 150.0;

/// A titled group of rows: one elevated card, the title and an optional one-line description at
/// its top, rows separated by hairlines.
pub fn settings_section<R>(
    ui: &mut Ui,
    title: &str,
    help: Option<&str>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    card_frame()
        .show(ui, |ui| {
            settings_card_header(ui, title, help);
            add_contents(ui)
        })
        .inner
}

/// Hairline between rows; nothing above the first thing in a section.
fn row_separator(ui: &mut Ui) {
    if ui.min_rect().height() > 0.5 {
        let y = ui.cursor().top();
        ui.painter().hline(
            ui.max_rect().x_range(),
            y,
            Stroke::new(1.0, card_divider_color()),
        );
    }
}

/// The label + optional monospace code tag + description column of a row, in `rect`.
fn row_text_tagged(
    ui: &mut Ui,
    rect: egui::Rect,
    label: &str,
    code_tag: Option<&str>,
    help: Option<&str>,
    id: egui::Id,
) -> egui::Rect {
    let mut text_ui = ui.new_child(
        UiBuilder::new()
            .id_salt(id.with("text"))
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    text_ui.spacing_mut().item_spacing.y = 2.0;
    if let Some(tag) = code_tag.filter(|t| !t.is_empty()) {
        text_ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 2.0);
            ui.add(
                egui::Label::new(RichText::new(label).size(FS_SMALL).color(c_text()))
                    .selectable(false),
            );
            paint_code_tag(ui, tag);
        });
    } else {
        text_ui.add(
            egui::Label::new(RichText::new(label).size(FS_SMALL).color(c_text()))
                .wrap()
                .selectable(false),
        );
    }
    if let Some(help) = help.filter(|help| !help.is_empty()) {
        text_ui.add(
            egui::Label::new(help_text_job(help, FS_TINY, c_text_muted()))
                .wrap()
                .selectable(false),
        );
    }
    text_ui.min_rect()
}

/// Description text where `code` spans are drawn in the code font instead of showing their
/// backticks. Text with an unpaired backtick is drawn as written.
pub fn help_text_job(text: &str, size: f32, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let plain = egui::TextFormat::simple(FontId::proportional(size), color);
    let parts: Vec<&str> = text.split('`').collect();
    if parts.len().is_multiple_of(2) {
        job.append(text, 0.0, plain);
        return job;
    }
    let code = egui::TextFormat::simple(FontId::monospace(size - 0.5), c_text());
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        let format = if i % 2 == 1 { &code } else { &plain };
        job.append(part, 0.0, format.clone());
    }
    job
}

/// Subtle rounded monospace tag (e.g. `spawn_workers`) rendered beside a human-readable title.
pub fn paint_code_tag(ui: &mut Ui, text: &str) {
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), FontId::monospace(FS_TINY), c_text_muted());
    let size = egui::vec2(galley.size().x + 10.0, 17.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(4),
        c_bg_main(),
        Stroke::new(1.0, card_divider_color()),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, c_text_muted());
}

/// One setting: label and optional description on the left, `control` on the right (laid out
/// right to left, so add the rightmost widget first).
pub fn setting_row<R>(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    setting_row_tagged(ui, label, None, help, control)
}

fn setting_row_tagged<R>(
    ui: &mut Ui,
    label: &str,
    code_tag: Option<&str>,
    help: Option<&str>,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    row_separator(ui);
    let id = ui.id().with(("setting_row", label, code_tag));
    let ctrl_w_id = id.with("ctrl_w");
    let flash = ui.painter().add(egui::Shape::Noop);
    let full = ui.available_rect_before_wrap();
    let top = ui.cursor().top();
    let content_top = top + ROW_PAD;

    // Last frame's control size: its width picks the layout, its height centers small
    // controls (a pill, a plain value) on the label's line like the taller ones.
    let prev_ctrl = ui.data(|d| d.get_temp::<egui::Vec2>(ctrl_w_id));
    let prev_ctrl_w = prev_ctrl.map(|size| size.x);
    let stack = prev_ctrl_w.is_some_and(|w| w > 0.5 && full.width() - w - ROW_GAP < MIN_ROW_TEXT_W);

    if stack {
        let text_rect = row_text_tagged(
            ui,
            egui::Rect::from_min_max(
                egui::pos2(full.left(), content_top),
                egui::pos2(full.right(), content_top + 4000.0),
            ),
            label,
            code_tag,
            help,
            id,
        );
        let ctrl_top = text_rect.bottom() + 6.0;
        let mut control_ui = ui.new_child(
            UiBuilder::new()
                .id_salt(id.with("control"))
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(full.left(), ctrl_top),
                    egui::pos2(full.right(), ctrl_top + 4000.0),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        let inner = control(&mut control_ui);
        let control_rect = control_ui.min_rect();
        ui.data_mut(|d| d.insert_temp(ctrl_w_id, control_rect.size()));
        let bottom = control_rect.bottom().max(text_rect.bottom()) + ROW_PAD;
        let row = egui::Rect::from_min_max(
            egui::pos2(full.left(), top),
            egui::pos2(full.right(), bottom),
        );
        settings_reveal_flash(ui, label, text_rect, flash);
        if let Some(tag) = code_tag {
            settings_reveal_flash(ui, tag, text_rect, flash);
        }
        ui.advance_cursor_after_rect(row);
        return inner;
    }

    let control_nudge = prev_ctrl.map_or(0.0, |size| ((CONTROL_HEIGHT - size.y) * 0.5).max(0.0));
    let mut control_ui = ui.new_child(
        UiBuilder::new()
            .id_salt(id.with("control"))
            .max_rect(egui::Rect::from_min_max(
                egui::pos2(full.left(), content_top + control_nudge),
                egui::pos2(full.right(), content_top + 4000.0),
            ))
            .layout(Layout::right_to_left(Align::Min)),
    );
    let inner = control(&mut control_ui);
    let control_rect = control_ui.min_rect();
    ui.data_mut(|d| d.insert_temp(ctrl_w_id, control_rect.size()));
    let text_right = if control_rect.width() > 0.5 {
        control_rect.left() - ROW_GAP
    } else {
        full.right()
    };
    // Center the label's first line on a typical control (switch, select, field ~26px).
    let label_nudge = 4.0;
    let text_rect = row_text_tagged(
        ui,
        egui::Rect::from_min_max(
            egui::pos2(full.left(), content_top + label_nudge),
            egui::pos2(text_right.max(full.left() + 60.0), content_top + 4000.0),
        ),
        label,
        code_tag,
        help,
        id,
    );
    let bottom = control_rect.bottom().max(text_rect.bottom()) + ROW_PAD;
    let row = egui::Rect::from_min_max(
        egui::pos2(full.left(), top),
        egui::pos2(full.right(), bottom),
    );
    settings_reveal_flash(ui, label, text_rect, flash);
    if let Some(tag) = code_tag {
        settings_reveal_flash(ui, tag, text_rect, flash);
    }
    ui.advance_cursor_after_rect(row);
    inner
}

/// A setting whose control needs the full width (URLs, tokens, prompts, lists): label and
/// description on top, the control underneath.
pub fn setting_block<R>(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    row_separator(ui);
    ui.add_space(ROW_PAD);
    let flash = ui.painter().add(egui::Shape::Noop);
    let full = ui.available_rect_before_wrap();
    let id = ui.id().with(("setting_block", label));
    let text_rect = row_text_tagged(
        ui,
        egui::Rect::from_min_max(full.min, egui::pos2(full.right(), full.top() + 4000.0)),
        label,
        None,
        help,
        id,
    );
    settings_reveal_flash(ui, label, text_rect, flash);
    ui.advance_cursor_after_rect(text_rect);
    ui.add_space(6.0);
    let inner = control(ui);
    ui.add_space(ROW_PAD);
    inner
}

/// A free-form item in a section (one MCP server, one model…), separated from its neighbors
/// like a row.
pub fn setting_item<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    row_separator(ui);
    ui.add_space(ROW_PAD);
    let inner = add_contents(ui);
    ui.add_space(ROW_PAD);
    inner
}

/// An on/off setting; `.changed()` on the result tells whether it flipped this frame.
pub fn setting_switch(
    ui: &mut Ui,
    on: &mut bool,
    label: &str,
    help: Option<&str>,
) -> egui::Response {
    setting_row(ui, label, help, |ui| toggle(ui, on, ""))
}

/// A pick-one setting using the composer's dropdown. Returns the index picked this frame.
pub fn setting_select(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    help: Option<&str>,
    current: &str,
    options: impl FnOnce() -> Vec<SelectOption>,
) -> Option<usize> {
    setting_row(ui, label, help, |ui| {
        SelectMenu::new(id_salt, current)
            .framed(CONTROL_W)
            .show(ui, options)
    })
}

/// Compact pill-track segmented control for 2–4 mutually exclusive choices.
/// Returns `Some(new_index)` when the user selects a different option.
pub fn segmented_control(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    options: &[&str],
    selected: usize,
    accent_index: Option<usize>,
) -> Option<usize> {
    if options.is_empty() {
        return None;
    }
    const PAD: f32 = 2.0;
    const H: f32 = CONTROL_HEIGHT;
    const MIN_SEG_W: f32 = 52.0;

    let mut widths = Vec::with_capacity(options.len());
    for &opt in options {
        let g = ui.painter().layout_no_wrap(
            opt.to_owned(),
            // The same text size as the buttons and tabs around it.
            FontId::new(FS_SMALL, strong_font()),
            Color32::PLACEHOLDER,
        );
        widths.push((g.size().x + 18.0).max(MIN_SEG_W));
    }
    let min_w = widths.iter().copied().fold(f32::INFINITY, f32::min);
    let max_w = widths.iter().copied().fold(MIN_SEG_W, f32::max);
    // Keep equal widths when labels are close in length (e.g. Auto / Ask); use natural widths
    // when one option is much longer so short siblings don't bloat the row.
    if max_w - min_w <= 22.0 {
        widths.fill(max_w);
    }
    let total_w = widths.iter().sum::<f32>() + PAD * 2.0;

    let (track_rect, _) = ui.allocate_exact_size(egui::vec2(total_w, H), Sense::hover());
    ui.painter().rect(
        track_rect,
        CornerRadius::same(RADIUS_BUTTON),
        c_bg_main(),
        Stroke::new(1.0, card_divider_color()),
        egui::StrokeKind::Inside,
    );

    let mut picked = None;
    let base_id = ui.id().with(("segmented", id_salt));
    let enabled = ui.is_enabled();
    let mut seg_left = track_rect.left() + PAD;
    for (i, (&opt, &seg_w)) in options.iter().zip(widths.iter()).enumerate() {
        let seg_rect = egui::Rect::from_min_size(
            egui::pos2(seg_left, track_rect.top() + PAD),
            egui::vec2(seg_w, H - PAD * 2.0),
        );
        seg_left += seg_w;
        let resp = ui.interact(
            seg_rect,
            base_id.with(i),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let is_selected = i == selected;
        let is_accented = is_selected && accent_index == Some(i);
        let hovered = enabled && (resp.hovered() || resp.has_focus());

        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, is_selected, opt)
        });

        let alpha = if enabled { 1.0 } else { 0.5 };
        let seg_radius = CornerRadius::same(RADIUS_BUTTON.saturating_sub(2));
        if is_accented {
            let accent = c_accent().gamma_multiply(alpha);
            let fill = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34);
            let stroke = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 120);
            ui.painter().rect(
                seg_rect,
                seg_radius,
                fill,
                Stroke::new(1.0, stroke),
                egui::StrokeKind::Inside,
            );
        } else if is_selected {
            ui.painter().rect(
                seg_rect,
                seg_radius,
                c_bg_elevated_2(),
                Stroke::new(1.0, c_border().gamma_multiply(alpha)),
                egui::StrokeKind::Inside,
            );
        } else if hovered {
            ui.painter()
                .rect_filled(seg_rect, seg_radius, c_row_hover());
        }
        keyboard_focus_ring(ui, &resp, seg_radius);

        let text_col = if is_accented {
            c_accent()
        } else if is_selected {
            c_text_strong()
        } else if hovered {
            c_text()
        } else {
            c_text_muted()
        }
        .gamma_multiply(alpha);
        let font = if is_selected {
            FontId::new(FS_SMALL, strong_font())
        } else {
            FontId::proportional(FS_SMALL)
        };
        let galley = ui.painter().layout_no_wrap(opt.to_owned(), font, text_col);
        ui.painter()
            .galley(seg_rect.center() - galley.size() * 0.5, galley, text_col);

        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if enabled && resp.clicked() && !is_selected {
            picked = Some(i);
        }
    }
    picked
}

/// A pick-one setting rendered as an inline segmented pill control (best for 2–3 short choices).
pub fn setting_segmented(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    help: Option<&str>,
    options: &[&str],
    selected: usize,
) -> Option<usize> {
    setting_row(ui, label, help, |ui| {
        segmented_control(ui, id_salt, options, selected, None)
    })
}

/// Explicit `[ Auto | Ask ]` permission selector.
/// `asks = false` selects `Auto` (run without asking); `asks = true` selects `Ask` (prompt first).
/// Returns `true` when changed.
pub fn permission_segmented(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    asks: &mut bool,
) -> bool {
    let selected = usize::from(*asks);
    let resp = ui.horizontal(|ui| {
        segmented_control(ui, ("perm", id_salt), &["Auto", "Ask"], selected, Some(1))
    });
    resp.response.on_hover_text(if *asks {
        "Ask: pauses and requests your approval before running"
    } else {
        "Auto: runs automatically without prompting"
    });
    if let Some(new_idx) = resp.inner {
        *asks = new_idx == 1;
        true
    } else {
        false
    }
}

/// A permission setting row with human-readable title, optional monospace tool name tag,
/// description, and an explicit `[ Auto | Ask ]` segmented selector on the right.
pub fn setting_permission_row(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    code_tag: Option<&str>,
    help: Option<&str>,
    asks: &mut bool,
) -> bool {
    setting_row_tagged(ui, label, code_tag, help, |ui| {
        permission_segmented(ui, id_salt, asks)
    })
}

/// A framed numeric field with a focus-persisted draft buffer so typing `-`, clearing all digits,
/// or backspacing mid-edit never fights the parsed value on every keystroke.
#[allow(clippy::too_many_arguments)]
pub fn draft_number_field<T>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut T,
    empty: T,
    min: T,
    max: T,
    hint: &str,
    width: f32,
) -> egui::Response
where
    T: Copy + PartialOrd + std::fmt::Display + std::str::FromStr,
{
    let id = ui.id().with(("draft_number_field", id_salt));
    let mut text = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| value.to_string());
    let response = super::settings_text_field_width(ui, &mut text, hint, width);
    if response.changed() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            *value = empty;
        } else if let Ok(n) = trimmed.parse::<T>() {
            *value = if n < min {
                min
            } else if n > max {
                max
            } else {
                n
            };
        }
    }
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    response
}

/// A whole-number setting typed into a short field. Empty input means `empty`.
pub fn setting_number(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    value: &mut u32,
    empty: u32,
    clamp: std::ops::RangeInclusive<u32>,
) -> egui::Response {
    setting_row(ui, label, help, |ui| {
        draft_number_field(
            ui,
            label,
            value,
            empty,
            *clamp.start(),
            *clamp.end(),
            &empty.to_string(),
            72.0,
        )
    })
}

/// A slider setting with consistent width across all settings panels.
pub fn setting_slider<N: egui::emath::Numeric>(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step_by: Option<f64>,
    suffix: Option<&str>,
) -> egui::Response {
    setting_row(ui, label, help, |ui| {
        ui.spacing_mut().slider_width = SLIDER_W;
        let mut slider = egui::Slider::new(value, range);
        if let Some(step) = step_by {
            slider = slider.step_by(step);
        }
        if let Some(suf) = suffix {
            slider = slider.suffix(suf);
        }
        ui.add(slider)
    })
}

/// A folded group of rarely needed settings at the end of a section ("Advanced"). Opens by
/// itself when a Settings search jumps to one of `reveals` inside it.
pub fn settings_disclosure(
    ui: &mut Ui,
    title: &str,
    reveals: &[&str],
    add_contents: impl FnOnce(&mut Ui),
) {
    settings_disclosure_badge(ui, title, None, reveals, add_contents);
}

/// Like [`settings_disclosure`], with a subtle right-aligned summary badge (e.g. `4 ask · 3 auto`).
pub fn settings_disclosure_badge(
    ui: &mut Ui,
    title: &str,
    badge: Option<&str>,
    reveals: &[&str],
    add_contents: impl FnOnce(&mut Ui),
) {
    row_separator(ui);
    let id = ui.id().with(("settings_disclosure", title));
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(id));
    if let Some(pending) = super::settings_reveal_pending(ui.ctx())
        && reveals
            .iter()
            .chain(std::iter::once(&title))
            .any(|r| r.eq_ignore_ascii_case(&pending))
    {
        open = true;
    }
    ui.add_space(4.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::click());
    let hovered = response.hovered() || response.has_focus();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(
            rect.expand2(egui::vec2(6.0, 0.0)),
            egui::CornerRadius::same(RADIUS_ROW),
            c_row_hover(),
        );
    }
    super::keyboard_focus_ring(ui, &response, egui::CornerRadius::same(RADIUS_ROW));
    let color = if hovered || open {
        c_text()
    } else {
        c_text_muted()
    };
    ui.painter().text(
        egui::pos2(rect.left() + 6.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        if open {
            ICON_ANGLE_DOWN
        } else {
            ICON_CHEVRON_RIGHT
        },
        egui::FontId::new(FS_MICRO, icon_font()),
        color,
    );
    let badge_galley = badge.filter(|b| !b.is_empty()).map(|b| {
        ui.painter()
            .layout_no_wrap(b.to_owned(), FontId::proportional(FS_TINY), c_text_muted())
    });
    let badge_reserve = badge_galley
        .as_ref()
        .map_or(0.0, |g| g.size().x + 14.0 + 12.0);
    let flash = ui.painter().add(egui::Shape::Noop);
    let title_font = if open {
        FontId::new(FS_SMALL, strong_font())
    } else {
        FontId::proportional(FS_SMALL)
    };
    let mut title_job =
        egui::text::LayoutJob::simple_singleline(title.to_owned(), title_font, color);
    title_job.wrap = egui::text::TextWrapping::truncate_at_width(
        (rect.width() - 22.0 - badge_reserve).max(40.0),
    );
    let galley = ui.painter().layout_job(title_job);
    let text_pos = egui::pos2(rect.left() + 18.0, rect.center().y - galley.size().y * 0.5);
    let text_rect = egui::Rect::from_min_size(text_pos, galley.size());
    ui.painter().galley(text_pos, galley, color);
    settings_reveal_flash(ui, title, text_rect, flash);

    if let Some(bg_galley) = badge_galley {
        let pill_size = egui::vec2(bg_galley.size().x + 14.0, 20.0);
        let pill_rect = egui::Rect::from_center_size(
            egui::pos2(rect.right() - pill_size.x * 0.5 - 2.0, rect.center().y),
            pill_size,
        );
        ui.painter().rect(
            pill_rect,
            CornerRadius::same(255),
            c_bg_main(),
            Stroke::new(1.0, card_divider_color()),
            egui::StrokeKind::Inside,
        );
        ui.painter().galley(
            pill_rect.center() - bg_galley.size() * 0.5,
            bg_galley,
            c_text_muted(),
        );
    }

    if response.clicked() {
        open = !open;
    }
    ui.data_mut(|d| d.insert_persisted(id, open));
    ui.add_space(if open { 2.0 } else { 4.0 });
    if open {
        add_contents(ui);
    }
}

#[cfg(test)]
mod help_text_tests {
    use super::*;

    fn pieces(text: &str) -> Vec<(String, bool)> {
        let job = help_text_job(text, 12.0, Color32::WHITE);
        job.sections
            .iter()
            .map(|s| {
                (
                    job.text[s.byte_range.start.0..s.byte_range.end.0].to_owned(),
                    s.format.font_id.family == egui::FontFamily::Monospace,
                )
            })
            .collect()
    }

    #[test]
    fn backticks_become_the_code_font() {
        assert_eq!(
            pieces("Install `claude` first to sign in."),
            vec![
                ("Install ".to_owned(), false),
                ("claude".to_owned(), true),
                (" first to sign in.".to_owned(), false),
            ]
        );
    }

    #[test]
    fn an_unpaired_backtick_stays_as_written() {
        assert_eq!(
            pieces("Use the ` key"),
            vec![("Use the ` key".to_owned(), false)]
        );
        assert_eq!(
            pieces("No code here"),
            vec![("No code here".to_owned(), false)]
        );
    }
}
