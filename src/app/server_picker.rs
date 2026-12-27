//! Status bar server picker and saved host actions.

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Rect, RichText, ScrollArea, Sense,
    Ui, Vec2,
};

use crate::remote::client::ConnState;
use crate::theme::*;

use super::OxiApp;
use super::servers::{SavedServer, ServerScope, SettingsScope};
use super::state::ConfirmAction;

/// Eight calm, readable accent tints for server monograms.
const SERVER_TINTS: [Color32; 8] = [
    Color32::from_rgb(76, 132, 232),  // cobalt
    Color32::from_rgb(56, 168, 134),  // emerald
    Color32::from_rgb(209, 128, 52),  // amber
    Color32::from_rgb(156, 102, 214), // violet
    Color32::from_rgb(214, 92, 118),  // rose
    Color32::from_rgb(52, 158, 186),  // teal
    Color32::from_rgb(138, 164, 58),  // olive
    Color32::from_rgb(196, 104, 164), // orchid
];

fn server_tint_color(index: usize) -> Color32 {
    SERVER_TINTS[index % SERVER_TINTS.len()]
}

pub(crate) fn conn_status_color(state: Option<&ConnState>, time: f64) -> (Color32, &'static str) {
    match state {
        Some(ConnState::Connected) => (c_success(), "Connected"),
        Some(ConnState::Connecting) => {
            let pulse = (0.55 + 0.45 * (time * 4.2).sin() as f32).clamp(0.25, 1.0);
            (c_warning_fg().gamma_multiply(pulse), "Connecting…")
        }
        Some(ConnState::Failed(_)) => (c_danger(), "Connection failed"),
        None => (c_text_faint(), "Idle"),
    }
}

fn server_slot_shortcut(slot: usize) -> String {
    if slot > 9 {
        return String::new();
    }
    if cfg!(target_os = "macos") {
        format!("\u{2303}\u{2318}{slot}")
    } else {
        format!("Ctrl+Shift+{slot}")
    }
}

impl OxiApp {
    pub(crate) fn render_server_picker(&mut self, ui: &mut Ui) {
        let settings = self.conv.settings_page.open;
        let current = if settings {
            self.conv.settings_page.scope.clone()
        } else {
            SettingsScope::Server(self.conv.servers.active.clone())
        };
        let host = current.remote_host();
        let time = ui.input(|i| i.time);
        let (icon, title) = match host {
            Some(host) => (ICON_SERVER, self.conv.servers.display_name(host)),
            None if current == SettingsScope::App => (ICON_SETTINGS, "App".into()),
            None => (ICON_HARDDISK, "Local".into()),
        };
        let status = host.map(|h| conn_status_color(self.remote.state(h).as_ref(), time));
        let menu = ui.id().with("server_picker");
        let open = egui::Popup::is_id_open(ui.ctx(), menu);
        let color = if open {
            c_text_strong()
        } else {
            c_text_muted()
        };
        let mut job = egui::text::LayoutJob::single_section(
            title.clone(),
            egui::TextFormat::simple(FontId::proportional(FS_TINY), color),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(
            (ui.available_width() * 0.13).clamp(46.0, 122.0),
        );
        let label = ui.painter().layout_job(job);
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(label.size().x + 39.0, 20.0), Sense::click());
        let tip = match (host, status) {
            (Some(h), Some((_, state))) if title == h => format!("{title} · {state}"),
            (Some(h), Some((_, state))) => format!("{title} · {state}\n{h}"),
            _ => title,
        };
        let hint = if settings {
            "Switch settings"
        } else {
            "Switch server"
        };
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::ComboBox,
                ui.is_enabled(),
                format!("{hint}: {tip}"),
            )
        });
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("{tip}\n{hint}"));
        let painter = ui.painter();
        if open {
            painter.rect_filled(rect, CornerRadius::same(RADIUS_ROW), c_row_active());
        } else if resp.hovered() {
            painter.rect_filled(rect, CornerRadius::same(RADIUS_ROW), c_row_hover());
        }
        let center = rect.left_center() + Vec2::new(10.0, 0.0);
        painter.text(
            center,
            Align2::CENTER_CENTER,
            icon,
            FontId::new(FS_TINY, icon_font()),
            color,
        );
        if let Some((dot, _)) = status {
            let pos = center + Vec2::new(5.0, 4.0);
            painter.circle_filled(pos, 4.0, c_bg_sidebar());
            painter.circle_filled(pos, 2.8, dot);
        }
        painter.galley(
            center + Vec2::new(12.0, -label.size().y * 0.5),
            label,
            color,
        );
        painter.text(
            rect.right_center() - Vec2::new(9.0, 0.0),
            Align2::CENTER_CENTER,
            if open { ICON_ANGLE_DOWN } else { ICON_ANGLE_UP },
            FontId::new(9.0, icon_font()),
            if open { c_text_muted() } else { c_text_faint() },
        );
        crate::ui::chrome::keyboard_focus_ring(ui, &resp, CornerRadius::same(RADIUS_ROW));
        egui::Popup::menu(&resp)
            .id(menu)
            .align(egui::RectAlign::TOP_START)
            .gap(4.0)
            .frame(crate::ui::chrome::popup_frame().inner_margin(egui::Margin::same(6)))
            .show(|ui| {
                ui.set_width(276.0);
                self.server_menu(ui, &current, time);
            });
    }

    fn server_menu(&mut self, ui: &mut Ui, current: &SettingsScope, time: f64) {
        let settings = self.conv.settings_page.open;
        let host = current.remote_host();
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new(if settings {
                    "Settings for"
                } else {
                    "Switch server"
                })
                .font(FontId::new(FS_TINY, strong_font()))
                .color(c_sidebar_section()),
            );
        });
        ui.add_space(2.0);
        let mut pick = None;
        ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 260.0).clamp(48.0, 320.0))
            .show_in_padding(ui, 6.0, |ui| {
                if settings && app_settings_picker_row(ui, *current == SettingsScope::App) {
                    pick = Some(SettingsScope::App);
                }
                for (idx, server) in std::iter::once(None)
                    .chain(self.conv.servers.servers.iter().map(Some))
                    .enumerate()
                {
                    if let Some(target) = self.server_picker_row(ui, server, idx + 1, current, time)
                    {
                        pick = Some(target);
                    }
                }
            });
        if let Some(target) = pick {
            if settings {
                self.switch_settings_scope(target);
            } else if let SettingsScope::Server(scope) = target {
                self.switch_server(scope);
            }
            ui.close();
        }
        ui.add_space(2.0);
        crate::ui::chrome::hairline(ui);
        ui.add_space(2.0);
        let action = |ui: &mut Ui, icon: &str, title: &str, danger: bool| {
            crate::ui::chrome::menu_item_row(ui, Some(icon), title, None, false, danger).clicked()
        };
        if action(ui, ICON_PLUS, "Add server (SSH)…", false) {
            self.open_remote_dialog();
            ui.close();
        }
        if !settings {
            if action(ui, ICON_FOLDER_OPEN, "Open folder…", false) {
                if let Some(host) = host {
                    self.open_remote_dialog_for(host);
                } else {
                    self.open_workspace_folder();
                }
                ui.close();
            }
            if action(ui, ICON_SETTINGS, "Server settings", false) {
                self.open_settings_for(current.clone());
                ui.close();
            }
        }
        if let Some(host) = host {
            ui.add_space(2.0);
            crate::ui::chrome::hairline(ui);
            ui.add_space(2.0);
            if action(ui, ICON_REFRESH, "Reconnect", false) {
                self.retry_remote_host(host);
                ui.close();
            }
            if action(ui, ICON_PENCIL, "Rename server…", false) {
                self.conv.sidebar.renaming_server =
                    Some((host.into(), self.conv.servers.display_name(host)));
                ui.close();
            }
            if action(ui, ICON_TRASH, "Remove server…", true) {
                self.request_confirm(ConfirmAction::RemoveServer { host: host.into() });
                ui.close();
            }
        }
    }

    fn server_picker_row(
        &self,
        ui: &mut Ui,
        server: Option<&SavedServer>,
        slot: usize,
        current: &SettingsScope,
        time: f64,
    ) -> Option<SettingsScope> {
        let scope = server.map_or(ServerScope::Local, |s| ServerScope::remote(&s.host));
        let is_assistant_hub = server
            .is_some_and(|s| self.conv.settings.assistant_hub_host() == Some(s.host.as_str()));
        let waiting = self.server_waiting_count(&scope);
        let name = server.map_or("Local", |s| s.display_name());
        let (dot, detail) = server.map_or((c_text_muted(), "This computer"), |s| {
            conn_status_color(self.remote.state(&s.host).as_ref(), time)
        });
        let target = SettingsScope::Server(scope);
        let selected = *current == target;
        let (row, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
        let hub_tip = if is_assistant_hub {
            " · Assistant hub"
        } else {
            ""
        };
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!(
                "{}{hub_tip}  {}",
                server.map_or(detail, |s| s.host.as_str()),
                server_slot_shortcut(slot)
            ));
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                format!("{name}, {detail}"),
            )
        });
        let p = ui.painter();
        let radius = CornerRadius::same(RADIUS_ROW);
        if selected || response.hovered() {
            p.rect_filled(
                row,
                radius,
                if selected {
                    c_row_active()
                } else {
                    c_row_hover()
                },
            );
        }
        crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);
        let avatar = row.left_center() + Vec2::new(21.0, 0.0);
        if let Some(s) = server {
            let tint = server_tint_color(s.tint_index());
            p.rect_filled(
                Rect::from_center_size(avatar, Vec2::splat(28.0)),
                7,
                tint.gamma_multiply(0.2),
            );
            p.text(
                avatar,
                Align2::CENTER_CENTER,
                s.monogram(),
                FontId::new(FS_TINY, strong_font()),
                tint,
            );
            p.circle_filled(avatar + Vec2::splat(11.0), 3.5, dot);
        } else {
            p.text(
                avatar,
                Align2::CENTER_CENTER,
                ICON_HARDDISK,
                FontId::new(14.0, icon_font()),
                c_text_muted(),
            );
        }
        let mut job = egui::text::LayoutJob::single_section(
            name.into(),
            egui::TextFormat::simple(FontId::new(FS_SMALL, strong_font()), c_text_strong()),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(row.width() - 74.0);
        let text = p.layout_job(job);
        p.galley(row.min + Vec2::new(44.0, 5.0), text, c_text_strong());
        let subtitle = match (waiting, is_assistant_hub) {
            (0, false) => detail.into(),
            (0, true) => format!("{detail} · Assistant hub"),
            (w, false) => format!("{detail} · {w} waiting"),
            (w, true) => format!("{detail} · Assistant hub · {w} waiting"),
        };
        p.text(
            row.min + Vec2::new(44.0, 23.0),
            Align2::LEFT_TOP,
            subtitle,
            FontId::proportional(FS_TINY),
            if waiting > 0 {
                c_warning_fg()
            } else {
                c_text_muted()
            },
        );
        if selected {
            p.text(
                row.right_center() - Vec2::new(14.0, 0.0),
                Align2::CENTER_CENTER,
                ICON_CHECK,
                FontId::new(FS_SMALL, icon_font()),
                c_accent(),
            );
        } else {
            let shortcut = server_slot_shortcut(slot);
            if !shortcut.is_empty() {
                let sg = p.layout_job(crate::ui::chrome::shortcut_job(
                    &shortcut,
                    FS_TINY,
                    c_text_faint(),
                ));
                p.galley(
                    egui::pos2(
                        row.right() - 10.0 - sg.size().x,
                        row.center().y - sg.size().y * 0.5,
                    ),
                    sg,
                    c_text_faint(),
                );
            }
        }
        response.clicked().then_some(target)
    }

    /// Small modal for renaming a saved server's display label.
    pub(crate) fn render_server_rename_dialog(&mut self, ctx: &egui::Context) {
        let Some((host, mut draft)) = self.conv.sidebar.renaming_server.clone() else {
            return;
        };
        let mut close = crate::ui::chrome::modal_backdrop(ctx, "server_rename_backdrop");
        let mut save = false;
        let focus_id = egui::Id::new("server_rename_focused");
        let input_id = egui::Id::new("server_rename_input");
        egui::Area::new(egui::Id::new("server_rename_modal"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_frame(ui).show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 64.0).clamp(200.0, 340.0));
                    crate::ui::chrome::modal_title(ui, "Rename server");
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Display name for SSH host {host}"))
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                    );
                    ui.add_space(10.0);
                    let (_, resp) = crate::ui::chrome::framed_singleline_input(
                        ui,
                        input_id,
                        &mut draft,
                        &host,
                        ui.available_width(),
                        8,
                    );
                    if !ctx.data(|d| d.get_temp::<bool>(focus_id).unwrap_or(false)) {
                        resp.request_focus();
                        if let Some(mut state) = egui::TextEdit::load_state(ctx, input_id) {
                            let end = draft.chars().count();
                            state
                                .cursor
                                .set_char_range(Some(egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(end),
                                )));
                            state.store(ctx, input_id);
                        }
                        ctx.data_mut(|d| d.insert_temp(focus_id, true));
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                    ui.add_space(12.0);
                    let row = egui::vec2(ui.available_width(), 28.0);
                    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                        if crate::ui::chrome::primary_button(ui, "Save")
                            .on_hover_text("Enter")
                            .clicked()
                        {
                            save = true;
                        }
                        if crate::ui::chrome::ghost_button(ui, "Cancel", false)
                            .on_hover_text("Esc")
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            close = true;
        }
        if save {
            ctx.data_mut(|d| d.remove::<bool>(focus_id));
            if self.conv.servers.rename(&host, Some(draft)) {
                self.conv.servers.save();
            }
            self.conv.sidebar.renaming_server = None;
        } else if close {
            ctx.data_mut(|d| d.remove::<bool>(focus_id));
            self.conv.sidebar.renaming_server = None;
        } else {
            self.conv.sidebar.renaming_server = Some((host, draft));
        }
    }
}

/// Matching 44px row for "App settings" inside the server picker while Settings is open.
fn app_settings_picker_row(ui: &mut Ui, selected: bool) -> bool {
    let (row, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            "App settings, This computer",
        )
    });
    let p = ui.painter();
    let radius = CornerRadius::same(RADIUS_ROW);
    if selected || response.hovered() {
        p.rect_filled(
            row,
            radius,
            if selected {
                c_row_active()
            } else {
                c_row_hover()
            },
        );
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);
    let avatar = row.left_center() + Vec2::new(21.0, 0.0);
    p.text(
        avatar,
        Align2::CENTER_CENTER,
        ICON_SETTINGS,
        FontId::new(14.0, icon_font()),
        if selected { c_accent() } else { c_text_muted() },
    );
    p.text(
        row.min + Vec2::new(44.0, 5.0),
        Align2::LEFT_TOP,
        "App settings",
        FontId::new(FS_SMALL, strong_font()),
        c_text_strong(),
    );
    p.text(
        row.min + Vec2::new(44.0, 23.0),
        Align2::LEFT_TOP,
        "This computer",
        FontId::proportional(FS_TINY),
        c_text_muted(),
    );
    if selected {
        p.text(
            row.right_center() - Vec2::new(14.0, 0.0),
            Align2::CENTER_CENTER,
            ICON_CHECK,
            FontId::new(FS_SMALL, icon_font()),
            c_accent(),
        );
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn switch_to_local_from_status_bar_with_sidebar_closed() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.sidebar.open = false;
        app.conv.servers.servers = vec![SavedServer::new("remote-development-machine")];
        app.conv.servers.active = ServerScope::remote("remote-development-machine");
        let mut initialized = false;
        let mut harness = Harness::builder()
            .with_size(egui::vec2(620.0, 480.0))
            .build_ui(|ui| {
                if !initialized {
                    apply_theme(ui.ctx(), "dark");
                    initialized = true;
                    return;
                }
                app.render_status_bar(ui);
            });
        harness.run_steps(5);
        harness
            .get_by_label("Switch server: remote-development-machine · Idle")
            .click();
        harness.run_steps(8);
        let local = harness.get_by_label("Local, This computer").rect();
        assert!(local.top() > 0.0 && local.bottom() < 480.0);
        harness.get_by_label("Local, This computer").click();
        harness.run_steps(4);
        harness.get_by_label("Switch server: Local");
        drop(harness);
        assert_eq!(app.conv.servers.active, ServerScope::Local);
    }
}
