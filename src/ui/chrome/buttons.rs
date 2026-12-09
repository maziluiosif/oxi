//! Icon buttons, primary/ghost/mini/flat action buttons, pill and underline tabs, and
//! interactive chrome controls.

use eframe::egui::{self, Color32, CornerRadius, FontId, Response, RichText, Sense, Stroke, Ui};

use super::{icon_label_job, keyboard_focus_ring, paint_icon_glyph};
use crate::theme::*;

fn icon_accessible_label(icon: &str) -> &str {
    match icon {
        ICON_CLOSE => "Close",
        ICON_PLUS => "Add",
        ICON_FILE => "File",
        ICON_PROMPTS => "Scratchpad",
        ICON_SETTINGS => "Settings",
        ICON_MENU => "Chats",
        ICON_EXPLORER => "Files",
        ICON_TERMINAL => "Terminal",
        ICON_GIT => "Git panel",
        ICON_REFRESH => "Refresh",
        ICON_SEND => "Send message",
        ICON_STOP => "Stop",
        ICON_ATTACH => "Attach image",
        ICON_MIC => "Dictation",
        ICON_EXTERNAL => "Open",
        ICON_TRASH => "Delete",
        ICON_FOLDER_PLUS => "Add workspace",
        ICON_COPY => "Copy",
        ICON_CHEVRON_LEFT => "Back",
        ICON_CHEVRON_RIGHT => "Expand",
        ICON_ANGLE_UP => "Collapse",
        ICON_ANGLE_DOWN => "Expand",
        ICON_SEARCH => "Search",
        ICON_DOWNLOAD => "Download",
        ICON_UPLOAD => "Upload",
        ICON_PLAY => "Start",
        _ => icon,
    }
}

/// Visual spec for [`icon_button_core`]: rest/hover fills and strokes plus the resting glyph ink.
/// The hover glyph ink is always the accent — every clickable icon in the app shares the sidebar
/// "Add workspace" hover language.
pub struct IconButtonLook {
    pub fill: Color32,
    pub hover_fill: Color32,
    pub stroke: Color32,
    pub hover_stroke: Color32,
    pub rounding: CornerRadius,
    pub glyph: Color32,
}

/// Two-pass icon button: allocate + sense first, then paint by hover state — an `egui::Button`
/// bakes its galley color at construction, so it can never recolor the glyph on hover. Painting
/// the glyph with `Align2::CENTER_CENTER` also sidesteps icon-font baseline drift.
pub fn icon_button_core(
    ui: &mut Ui,
    icon: &str,
    size: egui::Vec2,
    glyph_size: f32,
    active: bool,
    look: &IconButtonLook,
) -> Response {
    icon_button_core_with_hover(ui, icon, size, glyph_size, active, true, look)
}

/// Variant of [`icon_button_core`] that can keep its resting visuals while hovered. The button
/// remains clickable and keeps the pointer cursor, which is useful for strongly colored active
/// states where replacing the active fill or glyph would make the state appear to switch off.
#[allow(clippy::too_many_arguments)]
pub fn icon_button_core_with_hover(
    ui: &mut Ui,
    icon: &str,
    size: egui::Vec2,
    glyph_size: f32,
    active: bool,
    show_hover_visuals: bool,
    look: &IconButtonLook,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        if matches!(
            icon,
            ICON_MENU | ICON_EXPLORER | ICON_TERMINAL | ICON_GIT | ICON_MIC
        ) {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                ui.is_enabled(),
                active,
                icon_accessible_label(icon),
            )
        } else {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                icon_accessible_label(icon),
            )
        }
    });
    let hovered =
        ui.is_enabled() && show_hover_visuals && (response.hovered() || response.has_focus());
    let fill = if hovered { look.hover_fill } else { look.fill };
    let stroke = if hovered {
        look.hover_stroke
    } else {
        look.stroke
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, look.rounding, fill);
    }
    if stroke != Color32::TRANSPARENT {
        ui.painter().rect_stroke(
            rect,
            look.rounding,
            Stroke::new(1.0, stroke),
            egui::StrokeKind::Middle,
        );
    }
    paint_icon_glyph(
        ui.painter(),
        rect.center(),
        icon,
        glyph_size,
        if active || hovered {
            c_accent()
        } else {
            look.glyph
        },
    );
    keyboard_focus_ring(ui, &response, look.rounding);
    if ui.is_enabled() && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Compact square icon button for toolbars (refresh, hide, close, etc.) — uses the shared
/// elevated fill, subtle border, and 8px rounding so every toolbar chip in the app matches.
/// `active` keeps the icon on the accent color ("on" state for toggle buttons); hover swaps
/// the icon to the accent as well.
pub fn icon_button(ui: &mut Ui, icon: &str, height: f32, active: bool) -> Response {
    icon_button_framed(ui, icon, egui::vec2(height, height), active)
}

/// [`icon_button`] with an arbitrary width × height — for the wider header chips.
pub fn icon_button_framed(ui: &mut Ui, icon: &str, size: egui::Vec2, active: bool) -> Response {
    icon_button_core(
        ui,
        icon,
        size,
        FS_SMALL,
        active,
        &IconButtonLook {
            fill: if active {
                c_row_active()
            } else {
                c_bg_elevated()
            },
            hover_fill: c_row_hover(),
            stroke: c_border_subtle(),
            hover_stroke: c_border(),
            rounding: CornerRadius::same(RADIUS_CHIP),
            glyph: c_text_muted(),
        },
    )
}

/// Borderless, transparent square icon button for tight chrome strips (sidebar hide,
/// top-row toggles). Hover uses `c_row_hover` plus the accent glyph; no frame.
pub fn icon_button_plain(ui: &mut Ui, icon: &str, height: f32, active: bool) -> Response {
    icon_button_plain_enabled(ui, icon, height, active, true)
}

/// [`icon_button_plain`] with an explicit enabled state; when disabled the glyph dims to
/// `c_text_faint` and stops sensing clicks/hover visuals.
pub fn icon_button_plain_enabled(
    ui: &mut Ui,
    icon: &str,
    height: f32,
    active: bool,
    enabled: bool,
) -> Response {
    if !enabled {
        let size = egui::vec2(height, height);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, false, icon_accessible_label(icon))
        });
        paint_icon_glyph(ui.painter(), rect.center(), icon, FS_SMALL, c_text_faint());
        return response;
    }
    icon_button_core(
        ui,
        icon,
        egui::vec2(height, height),
        FS_SMALL,
        active,
        &IconButtonLook {
            fill: if active {
                c_row_active()
            } else {
                Color32::TRANSPARENT
            },
            hover_fill: c_row_hover(),
            stroke: Color32::TRANSPARENT,
            hover_stroke: Color32::TRANSPARENT,
            rounding: CornerRadius::same(RADIUS_CHIP),
            glyph: c_sidebar_section(),
        },
    )
}

/// Shared dual-pane split icon button for top toolbars (chat header and editor tab strip).
/// Matches [`icon_button_plain`]'s rounding, hover surface, accent ink, and focus ring.
pub fn split_pane_button(ui: &mut Ui, label: &str, active: bool, fill_left: bool) -> Response {
    let size = egui::vec2(26.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, label)
    });
    let hovered = ui.is_enabled() && (resp.hovered() || resp.has_focus());
    let radius = CornerRadius::same(RADIUS_CHIP);
    if active {
        ui.painter().rect_filled(rect, radius, c_row_active());
    } else if hovered {
        ui.painter().rect_filled(rect, radius, c_row_hover());
    }
    let icon = rect.shrink2(egui::vec2(6.5, 7.5));
    let color = if active || hovered {
        c_accent()
    } else {
        c_sidebar_section()
    };
    ui.painter()
        .rect_stroke(icon, 2, Stroke::new(1.15, color), egui::StrokeKind::Inside);
    if active && fill_left {
        let left_half = egui::Rect::from_min_max(
            icon.min + egui::vec2(1.5, 1.5),
            egui::pos2(icon.center().x, icon.bottom() - 1.5),
        );
        ui.painter()
            .rect_filled(left_half, 0, c_accent().gamma_multiply(0.35));
    }
    ui.painter().line_segment(
        [
            egui::pos2(icon.center().x, icon.top()),
            egui::pos2(icon.center().x, icon.bottom()),
        ],
        Stroke::new(1.0, color),
    );
    keyboard_focus_ring(ui, &resp, radius);
    if ui.is_enabled() && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Subtle hover pill and keyboard focus ring for clickable status-bar items so text chips
/// share the same interactive feedback as the neighboring status-bar icon buttons.
/// `bg_slot` should be reserved via `ui.painter().add(egui::Shape::Noop)` before laying out
/// the label so the pill paints cleanly behind the text.
pub fn paint_status_bar_hover(
    ui: &Ui,
    bg_slot: egui::layers::ShapeIdx,
    rect: egui::Rect,
    response: &Response,
    active: bool,
) {
    let pill = rect.expand2(egui::vec2(5.0, 1.0));
    let radius = CornerRadius::same(RADIUS_ROW);
    let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
    if active {
        ui.painter().set(
            bg_slot,
            egui::Shape::rect_filled(pill, radius, c_row_active()),
        );
    } else if hovered {
        ui.painter().set(
            bg_slot,
            egui::Shape::rect_filled(pill, radius, c_row_hover()),
        );
    }
    keyboard_focus_ring(ui, response, radius);
}

/// Tiny frameless icon button for list rows (18px square on 22px rows). Hand-allocated
/// because a plain `Button` inherits the global `button_padding`/`interact_size` and
/// inflates well past the row; the hover fill uses `c_row_active` so it still reads on
/// top of an already-hovered row.
pub fn icon_button_inline(ui: &mut Ui, icon: &str, glyph_size: f32, color: Color32) -> Response {
    icon_button_inline_opts(ui, icon, glyph_size, color, false)
}

/// Destructive variant of [`icon_button_inline`]: hovers with danger ink and a soft danger wash
/// so every row-level trash/discard action across the app shares one clear visual signal.
pub fn icon_button_inline_danger(
    ui: &mut Ui,
    icon: &str,
    glyph_size: f32,
    color: Color32,
) -> Response {
    icon_button_inline_opts(ui, icon, glyph_size, color, true)
}

fn icon_button_inline_opts(
    ui: &mut Ui,
    icon: &str,
    glyph_size: f32,
    color: Color32,
    danger: bool,
) -> Response {
    const SIDE: f32 = 18.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(SIDE, SIDE), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            icon_accessible_label(icon),
        )
    });
    let hovered = ui.is_enabled() && (resp.hovered() || resp.has_focus());
    let radius = CornerRadius::same(RADIUS_ROW);
    if hovered {
        ui.painter().rect_filled(
            rect,
            radius,
            if danger { c_error_bg() } else { c_row_active() },
        );
    }
    keyboard_focus_ring(ui, &resp, radius);
    paint_icon_glyph(
        ui.painter(),
        rect.center(),
        icon,
        glyph_size,
        if hovered {
            if danger { c_danger() } else { c_accent() }
        } else {
            color
        },
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Compact disclosure row with a chevron icon, hover highlight, and keyboard focus ring —
/// replaces bare `egui::CollapsingHeader` so collapsible regions match the rest of the app.
pub fn disclosure_row(ui: &mut Ui, id: egui::Id, title: &str, default_open: bool) -> bool {
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or_insert_with(id, || default_open));
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::CollapsingHeader,
            ui.is_enabled(),
            open,
            title,
        )
    });
    let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
    let radius = CornerRadius::same(RADIUS_ROW);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, radius, c_row_hover());
    }
    keyboard_focus_ring(ui, &response, radius);
    let ink = if hovered { c_text() } else { c_text_muted() };
    ui.painter().text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        if open {
            ICON_ANGLE_DOWN
        } else {
            ICON_CHEVRON_RIGHT
        },
        FontId::new(FS_TINY - 1.5, icon_font()),
        ink,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 20.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(FS_SMALL),
        ink,
    );
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(id, open));
    }
    open
}

/// Small pill-style status badge: `running` / `done` / `failed`. Uses the shared semantic badge
/// palette from [`crate::theme`] so every badge across the app shares one set of colors.
/// Pill-style tab used for provider selection or sub-tabs. Returns `true` when clicked.
pub fn pill_tab(ui: &mut Ui, label: &str, selected: bool) -> bool {
    let text_size = FS_SMALL;
    // PLACEHOLDER so the paint-time color (selected/hover state) actually applies — a galley
    // laid out with a concrete color ignores the fallback passed to `painter().galley()`.
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(text_size),
        Color32::PLACEHOLDER,
    );
    let pad_x = 10.0;
    let size = egui::vec2(galley.rect.width() + pad_x * 2.0, CONTROL_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            label,
        )
    });
    let hovered = response.hovered() || response.has_focus();
    let (fill, stroke, text_color) = if selected {
        (
            c_pill_selected_bg(),
            Stroke::new(1.0, c_pill_selected_border()),
            c_text_strong(),
        )
    } else if hovered {
        (c_row_hover(), Stroke::new(1.0, c_border_subtle()), c_text())
    } else {
        (
            Color32::TRANSPARENT,
            Stroke::new(1.0, c_border_subtle()),
            c_text_muted(),
        )
    };
    let r = CornerRadius::same(255);
    ui.painter().rect_filled(rect, r, fill);
    ui.painter()
        .rect_stroke(rect, r, stroke, egui::StrokeKind::Middle);
    keyboard_focus_ring(ui, &response, r);
    let text_pos = egui::pos2(
        rect.left() + pad_x,
        rect.center().y - galley.rect.height() * 0.5,
    );
    ui.painter().galley(text_pos, galley, text_color);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

/// Flat panel tab strip (VS Code / Zed style): labels with an optional faint count, the
/// selected one in strong ink over a 2 px accent underline, a hairline under the whole
/// strip. Tabs share any spare width so the strip spans the panel. Returns the clicked index.
pub fn underline_tabs(ui: &mut Ui, tabs: &[(&str, usize, bool)]) -> Option<usize> {
    let label_font = FontId::proportional(FS_SMALL);
    let count_font = FontId::proportional(FS_TINY);
    let pad_x = 6.0;
    let gap = 4.0;
    let height = 26.0;
    let galleys: Vec<_> = tabs
        .iter()
        .map(|(label, count, _)| {
            let label = ui.painter().layout_no_wrap(
                label.to_string(),
                label_font.clone(),
                Color32::PLACEHOLDER,
            );
            let count = (*count > 0).then(|| {
                ui.painter().layout_no_wrap(
                    count.to_string(),
                    count_font.clone(),
                    Color32::PLACEHOLDER,
                )
            });
            (label, count)
        })
        .collect();
    let natural: Vec<f32> = galleys
        .iter()
        .map(|(label, count)| {
            label.rect.width() + count.as_ref().map_or(0.0, |c| gap + c.rect.width()) + pad_x * 2.0
        })
        .collect();
    let avail = ui.available_width();
    let extra = ((avail - natural.iter().sum::<f32>()) / tabs.len().max(1) as f32).max(0.0);

    let (strip, _) = ui.allocate_exact_size(egui::vec2(avail, height), Sense::hover());
    let painter = ui.painter_at(strip);
    painter.hline(
        strip.x_range(),
        strip.bottom() - 0.5,
        Stroke::new(1.0, c_border_subtle()),
    );
    let mut clicked = None;
    let mut x = strip.left();
    for (i, ((label, count), w)) in galleys.into_iter().zip(&natural).enumerate() {
        let selected = tabs[i].2;
        let rect =
            egui::Rect::from_min_size(egui::pos2(x, strip.top()), egui::vec2(w + extra, height));
        x = rect.right();
        let response = ui
            .interact(rect, ui.id().with(("underline_tab", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, tabs[i].0)
        });
        let hovered = response.hovered();
        let ink = if selected {
            c_text_strong()
        } else if hovered {
            c_text()
        } else {
            c_text_muted()
        };
        let content_w = w - pad_x * 2.0;
        let mut tx = rect.center().x - content_w / 2.0;
        let cy = rect.center().y - 1.0;
        let label_w = label.rect.width();
        painter.galley(egui::pos2(tx, cy - label.rect.height() / 2.0), label, ink);
        tx += label_w + gap;
        if let Some(count) = count {
            let count_ink = if selected {
                c_text_muted()
            } else {
                c_text_faint()
            };
            painter.galley(
                egui::pos2(tx, cy - count.rect.height() / 2.0),
                count,
                count_ink,
            );
        }
        if selected || hovered {
            let line = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 2.0, rect.bottom() - 2.0),
                egui::pos2(rect.right() - 2.0, rect.bottom()),
            );
            let color = if selected { c_accent() } else { c_border() };
            painter.rect_filled(line, CornerRadius::ZERO, color);
        }
        keyboard_focus_ring(ui, &response, CornerRadius::same(RADIUS_ROW));
        if response.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

/// Primary filled button with accent color.
pub fn primary_button_widget(label: &str) -> egui::Button<'_> {
    let rich = RichText::new(label).size(FS_SMALL).color(c_on_accent());
    egui::Button::new(rich)
        .fill(c_accent())
        .stroke(Stroke::NONE)
        .corner_radius(RADIUS_BUTTON)
        .min_size(egui::vec2(60.0, CONTROL_HEIGHT))
}
pub fn primary_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(primary_button_widget(label))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Primary filled button with a leading Nerd-Font icon glyph.
pub fn primary_button_icon_widget<'a>(icon: &'a str, label: &'a str) -> egui::Button<'a> {
    let text = icon_label_job(icon, label, FS_SMALL, c_on_accent());
    egui::Button::new(text)
        .fill(c_accent())
        .stroke(Stroke::NONE)
        .corner_radius(RADIUS_BUTTON)
        .min_size(egui::vec2(60.0, CONTROL_HEIGHT))
}

/// Neutral secondary button — used for Sign out, Delete, etc. (with `danger` color swap).
pub fn ghost_button_widget(label: &str, danger: bool) -> egui::Button<'_> {
    let color = if danger {
        crate::theme::c_danger()
    } else {
        c_text()
    };
    egui::Button::new(RichText::new(label).size(FS_SMALL).color(color))
        .fill(c_bg_elevated_2())
        .stroke(Stroke::new(1.0, c_border_subtle()))
        .corner_radius(RADIUS_BUTTON)
        .min_size(egui::vec2(60.0, CONTROL_HEIGHT))
}
pub fn ghost_button(ui: &mut Ui, label: &str, danger: bool) -> Response {
    ui.add(ghost_button_widget(label, danger))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Two-pass icon + label button (painted, not an `egui::Button`) so the icon can recolor to the
/// accent on hover and both spans render vertically centered (no icon-font baseline drift).
/// `hover_glyph` lets destructive buttons keep the danger ink instead of the accent. When
/// `enabled` is false the button paints faint and only senses hover.
#[allow(clippy::too_many_arguments)]
fn icon_text_button_core(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    text_size: f32,
    min_size: egui::Vec2,
    look: &IconButtonLook,
    label_color: Color32,
    hover_glyph: Color32,
    enabled: bool,
    centered: bool,
) -> Response {
    let pad_x = 8.0;
    let gap = 5.0;
    let icon_font_id = FontId::new(text_size, icon_font());
    let label_font_id = FontId::proportional(text_size);
    let icon_w = if icon.is_empty() {
        0.0
    } else {
        ui.painter()
            .layout_no_wrap(icon.to_string(), icon_font_id.clone(), look.glyph)
            .rect
            .width()
            + gap
    };
    let label_galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), label_font_id.clone(), label_color);
    let size = egui::vec2(
        (pad_x * 2.0 + icon_w + label_galley.rect.width()).max(min_size.x),
        (label_galley.rect.height() + 8.0).max(min_size.y),
    );
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled() && enabled, label)
    });
    let hovered = enabled && ui.is_enabled() && (response.hovered() || response.has_focus());
    let fill = if hovered { look.hover_fill } else { look.fill };
    let stroke = if hovered {
        look.hover_stroke
    } else {
        look.stroke
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, look.rounding, fill);
    }
    if stroke != Color32::TRANSPARENT {
        ui.painter().rect_stroke(
            rect,
            look.rounding,
            Stroke::new(1.0, stroke),
            egui::StrokeKind::Middle,
        );
    }
    let (glyph_ink, label_ink) = if !enabled {
        (c_text_faint(), c_text_faint())
    } else if hovered {
        (hover_glyph, label_color)
    } else {
        (look.glyph, label_color)
    };
    // A button stretched wider than its content keeps it centered when asked (equal-width
    // button rows), else left-aligned (full-width list rows like "Back to chat").
    let content_w = icon_w + label_galley.rect.width();
    let mut x = if centered {
        rect.center().x - content_w / 2.0
    } else {
        rect.left() + pad_x
    };
    if !icon.is_empty() {
        let painted = ui.painter().text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            icon,
            icon_font_id,
            glyph_ink,
        );
        x = painted.right() + gap;
    }
    ui.painter().text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        label_font_id,
        label_ink,
    );
    if enabled {
        keyboard_focus_ring(ui, &response, look.rounding);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Ghost (neutral) secondary button with a leading Nerd-Font icon glyph. Hover recolors the
/// icon to the accent (danger buttons keep the danger ink).
pub fn ghost_button_icon(ui: &mut Ui, icon: &str, label: &str, danger: bool) -> Response {
    ghost_button_icon_enabled(ui, icon, label, danger, true)
}
pub fn ghost_button_icon_enabled(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    danger: bool,
    enabled: bool,
) -> Response {
    ghost_button_icon_sized(ui, icon, label, danger, enabled, 0.0)
}

/// [`ghost_button_icon_enabled`] at least `width` wide, content centered, for rows of
/// equal-width buttons.
pub fn ghost_button_icon_sized(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    danger: bool,
    enabled: bool,
    width: f32,
) -> Response {
    let danger_ink = crate::theme::c_danger();
    let (label_ink, glyph_ink, hover_glyph) = if danger {
        (danger_ink, danger_ink, danger_ink)
    } else {
        (c_text(), c_text_muted(), c_accent())
    };
    icon_text_button_core(
        ui,
        icon,
        label,
        FS_SMALL,
        egui::vec2(width, CONTROL_HEIGHT),
        &IconButtonLook {
            fill: c_bg_elevated_2(),
            hover_fill: c_row_hover(),
            stroke: c_border_subtle(),
            hover_stroke: c_border(),
            rounding: CornerRadius::same(RADIUS_BUTTON),
            glyph: glyph_ink,
        },
        label_ink,
        hover_glyph,
        enabled,
        true,
    )
}

/// Compact chip-style button for tight toolbar rows (git Pull/Push/Fetch, card headers, etc.) —
/// shares the ghost-button border palette at `FS_TINY` and [`COMPACT_HEIGHT`], so small action
/// chips share one uniform scale across the app.
pub fn mini_button_icon_enabled(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> Response {
    icon_text_button_core(
        ui,
        icon,
        label,
        FS_TINY,
        egui::vec2(0.0, COMPACT_HEIGHT),
        &IconButtonLook {
            fill: c_bg_elevated(),
            hover_fill: c_row_hover(),
            stroke: c_border_subtle(),
            hover_stroke: c_border(),
            rounding: CornerRadius::same(RADIUS_BUTTON),
            glyph: c_text_muted(),
        },
        c_text_muted(),
        c_accent(),
        enabled,
        false,
    )
}

/// [`mini_button_icon_enabled`] for the one action in a row the user most likely wants: accent
/// ink on the selected-pill wash, so it stands out without a full primary button.
pub fn mini_button_icon_accent(ui: &mut Ui, icon: &str, label: &str) -> Response {
    icon_text_button_core(
        ui,
        icon,
        label,
        FS_TINY,
        egui::vec2(0.0, COMPACT_HEIGHT),
        &IconButtonLook {
            fill: crate::theme::c_pill_selected_bg(),
            hover_fill: crate::theme::c_pill_selected_bg(),
            stroke: crate::theme::c_pill_selected_border(),
            hover_stroke: c_accent(),
            rounding: CornerRadius::same(RADIUS_BUTTON),
            glyph: c_accent(),
        },
        c_accent(),
        c_accent(),
        true,
        false,
    )
}

/// Destructive variant of [`mini_button_icon_enabled`] (e.g. Revert in the Changed files bar).
pub fn mini_button_icon_danger(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> Response {
    let danger = crate::theme::c_danger();
    icon_text_button_core(
        ui,
        icon,
        label,
        FS_TINY,
        egui::vec2(0.0, COMPACT_HEIGHT),
        &IconButtonLook {
            fill: c_bg_elevated(),
            hover_fill: c_error_bg(),
            stroke: c_border_subtle(),
            hover_stroke: c_error_stroke(),
            rounding: CornerRadius::same(RADIUS_BUTTON),
            glyph: danger,
        },
        danger,
        danger,
        enabled,
        false,
    )
}

/// Text-only [`mini_button_icon_enabled`]: the small inline action next to a status line
/// ("Restore", "Run again", "Clear"). Use it instead of `ui.small_button`, whose default egui
/// frame matches nothing else in the app.
pub fn mini_button(ui: &mut Ui, label: &str) -> Response {
    mini_button_icon_enabled(ui, "", label, true)
}

/// [`mini_button`] with an accent label, for the one action in a row the user most likely wants.
pub fn mini_button_accent(ui: &mut Ui, label: &str) -> Response {
    icon_text_button_core(
        ui,
        "",
        label,
        FS_TINY,
        egui::vec2(0.0, COMPACT_HEIGHT),
        &IconButtonLook {
            fill: c_bg_elevated(),
            hover_fill: c_row_hover(),
            stroke: c_border_subtle(),
            hover_stroke: c_border(),
            rounding: CornerRadius::same(RADIUS_BUTTON),
            glyph: c_accent(),
        },
        c_accent(),
        c_accent(),
        true,
        false,
    )
}

/// The small "×" that dismisses an inline notice or row.
pub fn dismiss_button(ui: &mut Ui) -> Response {
    icon_button_plain(ui, ICON_CLOSE, 20.0, false)
}

/// Frameless icon + label button (transparent at rest, `c_row_hover` fill + accent icon on
/// hover) — for quiet inline actions like "Back to chat" or fold headers. `min_size` lets a
/// caller stretch it into a full-width row.
pub fn flat_button_icon(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    text_size: f32,
    min_size: egui::Vec2,
    color: Color32,
) -> Response {
    icon_text_button_core(
        ui,
        icon,
        label,
        text_size,
        min_size,
        &IconButtonLook {
            fill: Color32::TRANSPARENT,
            hover_fill: c_row_hover(),
            stroke: Color32::TRANSPARENT,
            hover_stroke: Color32::TRANSPARENT,
            rounding: CornerRadius::same(RADIUS_BUTTON),
            glyph: color,
        },
        color,
        c_accent(),
        true,
        false,
    )
}
