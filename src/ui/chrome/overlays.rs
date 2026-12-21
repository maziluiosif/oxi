//! Cards, settings headers & search-reveal flash, sidebar nav/captions, alert banners,
//! dismissible notices, and global transient toasts.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Label, Layout, Margin, Response, RichText,
    Sense, Stroke, Ui,
};

use super::{SECTION_GAP, icon_button_plain, icon_glyph_rich, keyboard_focus_ring};
use crate::theme::*;

/// Primary section title inside a panel.
pub fn settings_section_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.label(strong_rich(title, FS_H1, c_text_strong()));
    if let Some(sub) = subtitle {
        ui.add_space(4.0);
        ui.add(
            Label::new(RichText::new(sub).size(FS_SMALL).color(c_text_muted()))
                .wrap()
                .selectable(false),
        );
    }
    ui.add_space(20.0);
}

/// Card header: caption + optional one-line helper. Returns nothing; just paints.
pub fn settings_card_header(ui: &mut Ui, title: &str, help: Option<&str>) {
    let flash = ui.painter().add(egui::Shape::Noop);
    let mut rect = ui.label(strong_rich(title, FS_H3, c_text_strong())).rect;
    if let Some(help) = help {
        ui.add_space(2.0);
        rect = rect.union(
            ui.add(
                Label::new(super::help_text_job(help, FS_TINY, c_text_muted()))
                    .wrap()
                    .selectable(false),
            )
            .rect,
        );
    }
    settings_reveal_flash(ui, title, rect, flash);
    ui.add_space(8.0);
}

/// A Settings search hit waiting to be shown: the page scrolls to the card (or caption) with
/// this title and tints it briefly so the eye lands on it.
#[derive(Clone)]
struct SettingsReveal {
    title: String,
    at: f64,
    scrolled: bool,
}

fn settings_reveal_id() -> egui::Id {
    egui::Id::new("oxi_settings_reveal")
}

/// Title of the settings card a search hit is about to reveal, if any (lets a folded group
/// open itself first).
pub fn settings_reveal_pending(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<SettingsReveal>(settings_reveal_id()))
        .map(|reveal| reveal.title)
}

/// Scroll to the settings card or caption titled `title` on the next frame and flash it.
pub fn request_settings_reveal(ctx: &egui::Context, title: &str) {
    let at = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        d.insert_temp(
            settings_reveal_id(),
            SettingsReveal {
                title: title.to_owned(),
                at,
                scrolled: false,
            },
        )
    });
}

/// Paint the reveal tint into the `slot` reserved before the header's text was laid out, so it
/// sits behind the text.
pub fn settings_reveal_flash(ui: &Ui, title: &str, rect: egui::Rect, slot: egui::layers::ShapeIdx) {
    const FLASH_S: f64 = 1.6;
    let Some(mut reveal) = ui
        .ctx()
        .data(|d| d.get_temp::<SettingsReveal>(settings_reveal_id()))
    else {
        return;
    };
    if !reveal.title.eq_ignore_ascii_case(title) {
        return;
    }
    let elapsed = ui.input(|i| i.time) - reveal.at;
    if elapsed > FLASH_S {
        ui.ctx()
            .data_mut(|d| d.remove::<SettingsReveal>(settings_reveal_id()));
        return;
    }
    let rect = rect.expand2(egui::vec2(8.0, 5.0));
    if !reveal.scrolled {
        reveal.scrolled = true;
        ui.scroll_to_rect(
            egui::Rect::from_min_max(rect.min - egui::vec2(0.0, 48.0), rect.max),
            Some(Align::TOP),
        );
        ui.ctx()
            .data_mut(|d| d.insert_temp(settings_reveal_id(), reveal));
    }
    // Hold, then fade out over the last half.
    let fade = (1.0 - ((elapsed / FLASH_S - 0.5) * 2.0).clamp(0.0, 1.0)) as f32;
    let accent = c_accent();
    ui.painter().set(
        slot,
        egui::Shape::rect_filled(
            rect,
            CornerRadius::same(RADIUS_ROW),
            Color32::from_rgba_unmultiplied(
                accent.r(),
                accent.g(),
                accent.b(),
                (48.0 * fade) as u8,
            ),
        ),
    );
    ui.ctx().request_repaint();
}

/// Border color for elevated settings cards, blended so it stays crisp on every palette.
pub fn card_border_color() -> Color32 {
    blend_color(c_border(), c_bg_elevated(), 0.55)
}

/// Hairline divider color inside elevated settings cards.
pub fn card_divider_color() -> Color32 {
    blend_color(c_border(), c_bg_elevated(), 0.42)
}

/// Title of a floating (non-modal) window, set like the modal ones.
pub fn window_title(text: &str) -> RichText {
    strong_rich(text, FS_BODY, c_text_strong())
}

/// Where a floating window of `size` first opens: centered, clear of the title bar and the
/// window buttons in it.
pub fn window_default_pos(ctx: &egui::Context, size: egui::Vec2) -> egui::Pos2 {
    let area = ctx.content_rect();
    let top = area.top() + crate::ui::window_chrome::TITLEBAR_H + SPACE_SM;
    egui::pos2(
        (area.center().x - size.x * 0.5).max(area.left() + SPACE_SM),
        (area.center().y - size.y * 0.5).max(top),
    )
}

/// A group of related settings in an elevated rounded card. Spans the full content width so
/// a page's groups line up, whatever each one contains.
pub fn card_frame() -> Card {
    Card
}

pub struct Card;

impl Card {
    pub fn show<R>(
        self,
        ui: &mut Ui,
        add_contents: impl FnOnce(&mut Ui) -> R,
    ) -> egui::InnerResponse<R> {
        let response = Frame::new()
            .fill(c_bg_elevated())
            .stroke(Stroke::new(1.0, card_border_color()))
            .corner_radius(CornerRadius::same(RADIUS_CARD))
            .inner_margin(Margin {
                left: 16,
                right: 16,
                top: 14,
                bottom: 10,
            })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                add_contents(ui)
            });
        ui.add_space(SECTION_GAP);
        response
    }
}

/// The elevated, shadowed frame shared by dropdowns, pickers, and popovers.
pub fn popup_frame() -> Frame {
    Frame::new()
        .fill(c_bg_elevated())
        .stroke(Stroke::new(1.0, c_border()))
        .corner_radius(CornerRadius::same(RADIUS_CARD))
        .shadow(egui::epaint::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: if active_palette().dark_base {
                Color32::from_black_alpha(115)
            } else {
                Color32::from_black_alpha(28)
            },
        })
}

/// egui's flat menu rows, with the padding [`menu_item_row`] uses so the hover fill has some air
/// around the label.
fn menu_row_style(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style.spacing.item_spacing.y = 1.0;
}

/// A menu under `button`, toggled by its clicks, in the app's popup look.
pub fn button_menu(button: &Response) -> egui::Popup<'_> {
    egui::Popup::menu(button)
        .gap(4.0)
        .frame(popup_frame().inner_margin(Margin::same(4)))
        .style(menu_row_style)
}

/// The right-click menu of `response`, in the same look as [`button_menu`]. Use it instead of
/// [`Response::context_menu`].
pub fn context_menu(response: &Response, add_contents: impl FnOnce(&mut Ui)) {
    egui::Popup::context_menu(response)
        .frame(popup_frame().inner_margin(Margin::same(4)))
        .style(menu_row_style)
        .show(add_contents);
}

/// The faint caption that names what a menu acts on, lined up with the rows under it.
pub fn menu_caption(ui: &mut Ui, text: &str) -> Response {
    ui.add_space(3.0);
    let response = ui
        .horizontal(|ui| {
            ui.add_space(8.0);
            let response = ui.add(
                egui::Label::new(RichText::new(text).size(FS_TINY).color(c_text_muted()))
                    .truncate(),
            );
            ui.add_space(8.0);
            response
        })
        .inner;
    ui.add_space(2.0);
    response
}

/// Flat full-width action row for popup menus (leading Nerd-Font icon, label, optional trailing
/// checkmark or muted right-side hint). Shares hover fill, rounding, and focus ring with list rows.
pub fn menu_item_row(
    ui: &mut Ui,
    icon: Option<&str>,
    label: &str,
    right_hint: Option<&str>,
    selected: bool,
    danger: bool,
) -> Response {
    let w = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(w, 28.0), Sense::click());
    response.widget_info(|| {
        if selected {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), true, label)
        } else {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        }
    });
    let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
    let radius = CornerRadius::same(RADIUS_ROW);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(
            rect,
            radius,
            if danger { c_error_bg() } else { c_row_hover() },
        );
    } else if selected {
        ui.painter().rect_filled(rect, radius, c_row_active());
    }
    keyboard_focus_ring(ui, &response, radius);

    let mut x = rect.left() + 10.0;
    let fg = if danger {
        c_danger()
    } else if selected || hovered {
        c_text_strong()
    } else {
        c_text()
    };
    if let Some(glyph) = icon {
        let icon_col = if danger {
            c_danger()
        } else if selected {
            c_accent()
        } else if hovered {
            c_text_strong()
        } else {
            c_text_muted()
        };
        ui.painter().text(
            egui::pos2(x + 6.0, rect.center().y),
            egui::Align2::CENTER_CENTER,
            glyph,
            FontId::new(FS_SMALL, icon_font()),
            icon_col,
        );
        x += 22.0;
    }

    let mut right = rect.right() - 10.0;
    if selected {
        ui.painter().text(
            egui::pos2(right, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            ICON_CHECK,
            FontId::new(FS_SMALL, icon_font()),
            c_accent(),
        );
        right -= 20.0;
    }
    if let Some(hint) = right_hint.filter(|h| !h.is_empty()) {
        let galley = ui.painter().layout_no_wrap(
            hint.to_owned(),
            FontId::proportional(FS_TINY),
            c_text_faint(),
        );
        let hx = right - galley.size().x;
        ui.painter().galley(
            egui::pos2(hx, rect.center().y - galley.size().y * 0.5),
            galley,
            c_text_faint(),
        );
        right = hx - 8.0;
    }

    let mut job = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        if selected {
            FontId::new(FS_SMALL, strong_font())
        } else {
            FontId::proportional(FS_SMALL)
        },
        fg,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(0.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    response
}

/// Inline alert banner (`error` chooses red error / amber warning) — replaces the duplicated
/// hard-coded red/orange `Frame`s in the transcript and git panel.
pub fn alert_banner(ui: &mut Ui, text: &str, error: bool) {
    let (bg, stroke, fg) = if error {
        (
            crate::theme::c_error_bg(),
            Stroke::new(1.0, crate::theme::c_error_stroke()),
            crate::theme::c_error_fg(),
        )
    } else {
        (
            crate::theme::c_warning_bg(),
            Stroke::new(1.0, crate::theme::c_warning_stroke()),
            crate::theme::c_warning_fg(),
        )
    };
    Frame::new()
        .fill(bg)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(RADIUS_BUTTON))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(Label::new(RichText::new(text).size(FS_TINY).color(fg).monospace()).wrap());
        });
}

/// Inline success banner for positive status confirmations (e.g. connected, installed).
pub fn success_banner(ui: &mut Ui, text: &str) {
    let fg = c_success();
    let bg = Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 22);
    let stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 84),
    );
    Frame::new()
        .fill(bg)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(RADIUS_BUTTON))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(icon_glyph_rich(ICON_CHECK_CIRCLE, FS_TINY, fg));
                ui.add(Label::new(RichText::new(text).size(FS_TINY).color(fg)).wrap());
            });
        });
}

/// How long a transient notice stays up before dismissing itself (paused while hovered).
const NOTICE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// Transient error notice with a close button that also auto-dismisses after
/// [`NOTICE_TIMEOUT`]. The countdown restarts whenever the text changes or the notice reappears
/// after not being drawn, and is held while the pointer is over it, so it can be read at
/// leisure. Returns true when the caller should clear the underlying error.
pub fn dismissible_notice(ui: &mut Ui, id_salt: &str, text: &str) -> bool {
    dismissible_notice_with_action(ui, id_salt, text, None) == NoticeOutcome::Dismissed
}

/// What happened to a [`dismissible_notice_with_action`] this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeOutcome {
    Shown,
    Dismissed,
    /// The action button was clicked; the caller does it and clears the notice.
    Action,
}

/// [`dismissible_notice`] with an optional button under the text (for example "Open crash
/// log"). A notice with something to do stays until it is closed or acted on: it would be
/// worse to lose the way to the details after eight seconds.
pub fn dismissible_notice_with_action(
    ui: &mut Ui,
    id_salt: &str,
    text: &str,
    action: Option<&str>,
) -> NoticeOutcome {
    let id = ui.id().with(("dismissible_notice", id_salt));
    let text_hash = egui::util::hash(text);
    let now = ui.input(|i| i.time);
    let pass = ui.ctx().cumulative_pass_nr();
    // (text hash, shown since, last pass drawn)
    let shown_since = ui.data_mut(|d| {
        let entry = d.get_temp_mut_or_insert_with(id, || (text_hash, now, pass));
        if entry.0 != text_hash || entry.2 + 1 < pass {
            *entry = (text_hash, now, pass);
        }
        entry.2 = pass;
        entry.1
    });

    let mut dismissed = false;
    let mut acted = false;
    let response = Frame::new()
        .fill(c_error_bg())
        .stroke(Stroke::new(1.0, c_error_stroke()))
        .corner_radius(CornerRadius::same(RADIUS_BUTTON))
        .inner_margin(Margin {
            left: 8,
            right: 4,
            top: 4,
            bottom: 4,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if icon_button_plain(ui, ICON_CLOSE, 18.0, false)
                        .on_hover_text("Dismiss")
                        .clicked()
                    {
                        dismissed = true;
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.add_space(2.0);
                        ui.add(
                            Label::new(RichText::new(text).size(FS_TINY).color(c_error_fg()))
                                .wrap(),
                        );
                        if let Some(label) = action {
                            ui.add_space(4.0);
                            if super::mini_button(ui, label).clicked() {
                                acted = true;
                            }
                            ui.add_space(2.0);
                        }
                    });
                });
            });
        })
        .response;

    if response.contains_pointer() || action.is_some() {
        ui.data_mut(|d| d.insert_temp(id, (text_hash, now, pass)));
    } else {
        let remaining = NOTICE_TIMEOUT.as_secs_f64() - (now - shown_since);
        if remaining <= 0.0 {
            dismissed = true;
        } else {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(remaining));
        }
    }
    if dismissed || acted {
        ui.data_mut(|d| d.remove::<(u64, f64, u64)>(id));
    }
    if acted {
        NoticeOutcome::Action
    } else if dismissed {
        NoticeOutcome::Dismissed
    } else {
        NoticeOutcome::Shown
    }
}

/// Settings-page sidebar nav row, drawn like a chat row in the chat sidebar: accent tint and
/// rail when selected, a hover tint otherwise, muted label until selected. Shows a subtle
/// accent dot on the right when `dirty` is true.
pub fn settings_nav_row(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    selected: bool,
    dirty: bool,
) -> Response {
    let row_w = ui.available_width();
    let h = CONTROL_HEIGHT;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(row_w, h), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            label,
        )
    });
    let hovered = response.hovered() || response.has_focus();
    let fill = if selected {
        c_row_active()
    } else if hovered {
        c_row_hover()
    } else {
        Color32::TRANSPARENT
    };
    let radius = CornerRadius::same(RADIUS_ROW);
    ui.painter().rect_filled(rect, radius, fill);
    if selected {
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, c_border()),
            egui::StrokeKind::Inside,
        );
        let rail = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 3.0, rect.center().y),
            egui::vec2(2.5, rect.height() - 10.0),
        );
        ui.painter()
            .rect_filled(rail, CornerRadius::same(2), c_accent());
    }
    keyboard_focus_ring(ui, &response, radius);
    let text_color = if selected {
        c_text_strong()
    } else {
        c_text_muted()
    };
    ui.painter().text(
        egui::pos2(rect.left() + 18.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::new(FS_SMALL, icon_font()),
        if selected { c_accent() } else { c_text_faint() },
    );
    let right_reserve = if dirty { 54.0 } else { 40.0 };
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        if selected {
            FontId::new(FS_SMALL, strong_font())
        } else {
            FontId::proportional(FS_SMALL)
        },
        text_color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - right_reserve).max(0.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(rect.left() + 34.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    if dirty {
        ui.painter().circle_filled(
            egui::pos2(rect.right() - 12.0, rect.center().y),
            3.0,
            c_accent(),
        );
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Caption over a group of rows in a sidebar, like the chat list's date headers.
pub fn sidebar_caption(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::hover());
    ui.painter().text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        // Same weight and ink as every other section label (sidebar Projects, git Changes).
        FontId::new(FS_TINY, strong_font()),
        c_sidebar_section(),
    );
}

/// Global transient toast state shown bottom-right above the status bar, visible from any view
/// (chat, editor, diff, settings).
#[derive(Clone)]
struct ToastState {
    message: String,
    is_error: bool,
    at: f64,
}

fn toast_id() -> egui::Id {
    egui::Id::new("oxi_global_toast")
}

/// Show a brief confirmation toast (e.g. "Copied", "Settings saved", "Committed").
pub fn show_toast(ctx: &egui::Context, message: impl Into<String>) {
    let at = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        d.insert_temp(
            toast_id(),
            ToastState {
                message: message.into(),
                is_error: false,
                at,
            },
        );
    });
    ctx.request_repaint();
}

/// Show a brief error/warning toast visible across views.
pub fn show_error_toast(ctx: &egui::Context, message: impl Into<String>) {
    let at = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        d.insert_temp(
            toast_id(),
            ToastState {
                message: message.into(),
                is_error: true,
                at,
            },
        );
    });
    ctx.request_repaint();
}

/// Render the active global toast, if any, fading out smoothly near expiration.
pub fn render_toast(ctx: &egui::Context) {
    const DURATION_S: f64 = 2.4;
    const FADE_S: f64 = 0.45;
    let Some(toast) = ctx.data(|d| d.get_temp::<ToastState>(toast_id())) else {
        return;
    };
    let elapsed = ctx.input(|i| i.time) - toast.at;
    if elapsed >= DURATION_S {
        ctx.data_mut(|d| d.remove::<ToastState>(toast_id()));
        return;
    }
    let alpha = if elapsed > DURATION_S - FADE_S {
        ((DURATION_S - elapsed) / FADE_S).clamp(0.0, 1.0) as f32
    } else {
        1.0
    };
    egui::Area::new(egui::Id::new("oxi_global_toast_area"))
        .order(egui::Order::Foreground)
        .interactable(false)
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -34.0))
        .show(ctx, |ui| {
            let bg = c_bg_elevated().gamma_multiply(alpha);
            let border = if toast.is_error {
                c_error_fg().gamma_multiply(0.5 * alpha)
            } else {
                c_border().gamma_multiply(alpha)
            };
            let icon_col = if toast.is_error {
                c_error_fg().gamma_multiply(alpha)
            } else {
                c_success().gamma_multiply(alpha)
            };
            let text_col = c_text_strong().gamma_multiply(alpha);
            Frame::new()
                .fill(bg)
                .stroke(Stroke::new(1.0, border))
                .corner_radius(CornerRadius::same(RADIUS_BUTTON))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 3],
                    blur: 14,
                    spread: 0,
                    color: Color32::from_black_alpha((90.0 * alpha) as u8),
                })
                .inner_margin(Margin::symmetric(11, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(icon_glyph_rich(
                            if toast.is_error {
                                ICON_WARNING
                            } else {
                                ICON_CHECK_CIRCLE
                            },
                            FS_SMALL,
                            icon_col,
                        ));
                        ui.label(RichText::new(&toast.message).size(FS_SMALL).color(text_col));
                    });
                });
        });
    let next = if elapsed > DURATION_S - FADE_S {
        std::time::Duration::from_millis(16)
    } else {
        std::time::Duration::from_millis(120)
    };
    ctx.request_repaint_after(next);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame at `time` seconds showing a notice; returns what happened to it.
    fn notice_at(ctx: &egui::Context, time: f64, action: Option<&str>) -> NoticeOutcome {
        let input = egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        let mut outcome = NoticeOutcome::Shown;
        let _ = ctx.run_ui(input, |ui| {
            outcome = dismissible_notice_with_action(ui, "n", "Something broke.", action);
        });
        outcome
    }

    #[test]
    fn a_plain_notice_goes_away_on_its_own() {
        let ctx = egui::Context::default();
        let mut time = 0.0;
        while time < 7.5 {
            assert_eq!(notice_at(&ctx, time, None), NoticeOutcome::Shown);
            time += 0.5;
        }
        assert_eq!(notice_at(&ctx, 9.0, None), NoticeOutcome::Dismissed);
    }

    #[test]
    fn a_notice_with_a_button_waits_for_the_user() {
        let ctx = egui::Context::default();
        let mut time = 0.0;
        while time < 60.0 {
            assert_eq!(
                notice_at(&ctx, time, Some("Open crash log")),
                NoticeOutcome::Shown
            );
            time += 0.5;
        }
    }
}
