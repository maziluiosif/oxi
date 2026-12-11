//! OpenBot-inspired Server Rail and sidebar server switcher.
//!
//! Renders a slim leftmost rail with "This computer" pinned at the top, followed by each saved
//! remote SSH server, connection status dots, waiting-chat badges, right-click actions
//! (Server settings, Reconnect, Open folder, Rename, Remove), and a `+` button to connect a
//! new SSH host.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::remote::client::ConnState;
use crate::theme::*;

use super::OxiApp;
use super::servers::{ServerScope, SettingsScope};
use super::state::ConfirmAction;

pub(crate) const SERVER_RAIL_W: f32 = 52.0;
const TILE_SIZE: f32 = 34.0;
const TILE_RADIUS: u8 = 9;
const ROW_H: f32 = 42.0;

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

pub(crate) fn server_tint_color(index: usize) -> Color32 {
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

enum RailAction {
    Select(ServerScope),
    OpenAppSettings,
    OpenServerSettings(ServerScope),
    OpenFolder(ServerScope),
    Reconnect(String),
    Rename(String),
    Remove(String),
    AddServer,
    HideRail,
}

impl OxiApp {
    /// Leftmost OpenBot-style server rail. Spans full window height above the status bar.
    pub(crate) fn render_server_rail(&mut self, ui: &mut Ui) {
        let mut action: Option<RailAction> = None;
        let time = ui.input(|i| i.time);
        let settings_open = self.conv.settings_page.open;
        let settings_scope = self.conv.settings_page.scope.clone();
        let active_server = self.conv.servers.active.clone();

        let local_selected = if settings_open {
            matches!(
                settings_scope,
                SettingsScope::App | SettingsScope::Server(ServerScope::Local)
            )
        } else {
            active_server == ServerScope::Local
        };
        let local_waiting = self.server_waiting_count(&ServerScope::Local);
        let local_folders = self
            .conv
            .workspaces
            .iter()
            .enumerate()
            .filter(|(wi, w)| {
                !self.is_scratch_index(*wi) && !crate::remote::is_remote(&w.root_path)
            })
            .count();

        let servers = self.conv.servers.servers.clone();
        let mut remote_rows = Vec::with_capacity(servers.len());
        for (idx, srv) in servers.into_iter().enumerate() {
            let host = srv.host.clone();
            let selected = if settings_open {
                settings_scope.remote_host() == Some(host.as_str())
            } else {
                active_server.host() == Some(host.as_str())
            };
            let conn = self.remote.state(&host);
            let waiting = self.server_waiting_count(&ServerScope::remote(&host));
            let folders = self
                .conv
                .workspaces
                .iter()
                .filter(|w| crate::remote::host_of(&w.root_path) == Some(host.as_str()))
                .count();
            remote_rows.push((idx + 2, srv, selected, conn, waiting, folders));
        }

        let any_connecting = remote_rows
            .iter()
            .any(|(_, _, _, conn, _, _)| matches!(conn, Some(ConnState::Connecting)));
        if any_connecting {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(90));
        }

        egui::Panel::left("server_rail")
            .resizable(false)
            .exact_size(SERVER_RAIL_W)
            .frame(Frame::new().fill(c_bg_sidebar()).inner_margin(Margin {
                left: 0,
                right: 0,
                top: (crate::ui::window_chrome::TITLEBAR_H as i8).saturating_add(4),
                bottom: 8,
            }))
            .show(ui, |ui| {
                let panel_rect = ui.max_rect();
                // Right border hairline separating the rail from the sidebar / settings nav.
                ui.painter().vline(
                    panel_rect.right() - 0.5,
                    egui::Rangef::new(
                        panel_rect.top() - crate::ui::window_chrome::TITLEBAR_H - 4.0,
                        panel_rect.bottom() + 8.0,
                    ),
                    Stroke::new(1.0, c_border_subtle()),
                );

                // Slot 1: This computer (pinned at top)
                let local_tip = format!(
                    "This computer \u{00b7} {} {} \u{00b7} {}",
                    local_folders,
                    if local_folders == 1 {
                        "folder"
                    } else {
                        "folders"
                    },
                    server_slot_shortcut(1),
                );
                let resp = paint_rail_tile(
                    ui,
                    TileContent::Icon(ICON_HARDDISK),
                    c_bg_elevated_2(),
                    c_text_strong(),
                    local_selected,
                    None,
                    local_waiting,
                    &local_tip,
                );
                if resp.clicked() {
                    action = Some(RailAction::Select(ServerScope::Local));
                }
                resp.context_menu(|ui| {
                    if ui.button("App settings").clicked() {
                        action = Some(RailAction::OpenAppSettings);
                        ui.close();
                    }
                    if ui.button("Server settings (This computer)").clicked() {
                        action = Some(RailAction::OpenServerSettings(ServerScope::Local));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Open local folder\u{2026}").clicked() {
                        action = Some(RailAction::OpenFolder(ServerScope::Local));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Hide server rail").clicked() {
                        action = Some(RailAction::HideRail);
                        ui.close();
                    }
                });

                // Divider between local machine and remote SSH servers.
                ui.add_space(4.0);
                let (div_rect, _) =
                    ui.allocate_exact_size(Vec2::new(SERVER_RAIL_W, 6.0), Sense::hover());
                ui.painter().hline(
                    egui::Rangef::new(div_rect.center().x - 12.0, div_rect.center().x + 12.0),
                    div_rect.center().y,
                    Stroke::new(1.0, c_border_subtle()),
                );
                ui.add_space(4.0);

                // Reserve bottom room for the `+` Add server button.
                let list_h = (ui.available_height() - ROW_H - 6.0).max(40.0);
                ScrollArea::vertical()
                    .id_salt("server_rail_scroll")
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        for (slot, srv, selected, conn, waiting, folders) in &remote_rows {
                            let host = srv.host.clone();
                            let name = srv.display_name().to_string();
                            let mono = srv.monogram();
                            let tint = server_tint_color(srv.tint_index());
                            let (dot_color, status_label) = conn_status_color(conn.as_ref(), time);
                            let shortcut = server_slot_shortcut(*slot);
                            let mut tip = if name == host {
                                format!("{name} \u{00b7} {status_label}")
                            } else {
                                format!("{name} ({host}) \u{00b7} {status_label}")
                            };
                            tip.push_str(&format!(
                                " \u{00b7} {} {}",
                                folders,
                                if *folders == 1 { "folder" } else { "folders" }
                            ));
                            if !shortcut.is_empty() {
                                tip.push_str(&format!(" \u{00b7} {shortcut}"));
                            }
                            if let Some(ConnState::Failed(err)) = conn {
                                tip.push_str(&format!("\n{err}"));
                            }

                            let fill = tint.gamma_multiply(if *selected { 0.38 } else { 0.18 });
                            let fg = if *selected { c_text_strong() } else { c_text() };
                            let resp = paint_rail_tile(
                                ui,
                                TileContent::Text(&mono),
                                fill,
                                fg,
                                *selected,
                                Some(dot_color),
                                *waiting,
                                &tip,
                            );
                            if resp.clicked() {
                                action =
                                    Some(RailAction::Select(ServerScope::remote(host.clone())));
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Server settings").clicked() {
                                    action = Some(RailAction::OpenServerSettings(
                                        ServerScope::remote(host.clone()),
                                    ));
                                    ui.close();
                                }
                                if ui
                                    .button(format!("Open folder on {name}\u{2026}"))
                                    .clicked()
                                {
                                    action = Some(RailAction::OpenFolder(ServerScope::remote(
                                        host.clone(),
                                    )));
                                    ui.close();
                                }
                                if ui.button("Reconnect").clicked() {
                                    action = Some(RailAction::Reconnect(host.clone()));
                                    ui.close();
                                }
                                if ui.button("Rename\u{2026}").clicked() {
                                    action = Some(RailAction::Rename(host.clone()));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Hide server rail").clicked() {
                                    action = Some(RailAction::HideRail);
                                    ui.close();
                                }
                                if ui
                                    .button(
                                        RichText::new("Remove server\u{2026}").color(c_error_fg()),
                                    )
                                    .clicked()
                                {
                                    action = Some(RailAction::Remove(host.clone()));
                                    ui.close();
                                }
                            });
                        }
                    });

                // Bottom `+` button to connect a new SSH server.
                ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                    let add_resp = paint_rail_add_button(ui);
                    if add_resp.clicked() {
                        action = Some(RailAction::AddServer);
                    }
                });
            });

        if let Some(action) = action {
            match action {
                RailAction::Select(scope) => {
                    if self.conv.settings_page.open {
                        let target = match scope {
                            ServerScope::Local => {
                                // Clicking "This computer" while already in App Settings switches
                                // to its Server Settings, and vice versa!
                                if self.conv.settings_page.scope == SettingsScope::App
                                    && self.conv.servers.has_remote()
                                {
                                    SettingsScope::Server(ServerScope::Local)
                                } else {
                                    SettingsScope::App
                                }
                            }
                            ServerScope::Remote { host } => {
                                SettingsScope::Server(ServerScope::remote(host))
                            }
                        };
                        self.switch_settings_scope(target);
                    } else {
                        self.switch_server(scope);
                    }
                }
                RailAction::OpenAppSettings => {
                    self.open_settings_for(SettingsScope::App);
                }
                RailAction::OpenServerSettings(scope) => {
                    self.open_settings_for(SettingsScope::Server(scope));
                }
                RailAction::OpenFolder(ServerScope::Local) => {
                    if self.conv.settings_page.open {
                        self.close_settings_page();
                    }
                    self.switch_server(ServerScope::Local);
                    self.open_workspace_folder();
                }
                RailAction::OpenFolder(ServerScope::Remote { host }) => {
                    if self.conv.settings_page.open {
                        self.close_settings_page();
                    }
                    self.switch_server(ServerScope::remote(&host));
                    self.open_remote_dialog_for(&host);
                }
                RailAction::Reconnect(host) => {
                    self.retry_remote_host(&host);
                }
                RailAction::Rename(host) => {
                    let current = self
                        .conv
                        .servers
                        .find(&host)
                        .and_then(|s| s.label.clone())
                        .unwrap_or_else(|| host.clone());
                    self.conv.sidebar.renaming_server = Some((host, current));
                }
                RailAction::Remove(host) => {
                    self.request_confirm(ConfirmAction::RemoveServer { host });
                }
                RailAction::AddServer => {
                    self.open_remote_dialog();
                }
                RailAction::HideRail => {
                    self.conv.servers.show_rail = Some(false);
                    self.conv.servers.save();
                }
            }
        }
    }

    /// Compact server header at the top of the sidebar (OpenBot's ServerMenu): shows the active
    /// server name + dropdown to switch servers + quick gear button for Server Settings.
    /// Drawn whenever at least one remote server exists.
    pub(crate) fn render_sidebar_server_header(&mut self, ui: &mut Ui) {
        if !self.conv.servers.has_remote() {
            return;
        }
        let time = ui.input(|i| i.time);
        let active = self.conv.servers.active.clone();
        let (title, dot, tint, mono) = match &active {
            ServerScope::Local => ("This computer".to_string(), None, c_bg_elevated_2(), None),
            ServerScope::Remote { host } => {
                let name = self.conv.servers.display_name(host);
                let tint_idx = self
                    .conv
                    .servers
                    .find(host)
                    .map_or_else(|| super::servers::host_tint_index(host), |s| s.tint_index());
                let (dot_color, _) = conn_status_color(self.remote.state(host).as_ref(), time);
                (
                    name.clone(),
                    Some(dot_color),
                    server_tint_color(tint_idx),
                    Some(super::servers::server_monogram(&name)),
                )
            }
        };

        let mut pick_server: Option<ServerScope> = None;
        let mut open_settings: Option<SettingsScope> = None;
        let mut open_add = false;
        let mut toggle_rail = false;
        let mut reconnect_active: Option<String> = None;
        let rail_shown = self.conv.servers.should_show_rail();
        let servers = self.conv.servers.servers.clone();

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.set_height(CONTROL_HEIGHT);

            let gear_w = 24.0;
            let btn_w = (ui.available_width() - gear_w - 4.0).max(80.0);
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(btn_w, CONTROL_HEIGHT), Sense::click());
            let menu_id = ui.id().with("sidebar_server_menu");
            let menu_open = egui::Popup::is_id_open(ui.ctx(), menu_id);
            let hovered = resp.hovered() || resp.has_focus() || menu_open;
            let status = active
                .host()
                .map(|host| conn_status_color(self.remote.state(host).as_ref(), time).1);
            let label = match status {
                Some(status) => format!("{title} · {status}"),
                None => title.clone(),
            };
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), &label)
            });
            let resp = resp.on_hover_text(format!("{label}\nSwitch server"));
            if hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(RADIUS_ROW), c_row_hover());
            }

            // Mini 18x18 avatar badge
            let badge = Rect::from_center_size(
                Pos2::new(rect.left() + 13.0, rect.center().y),
                Vec2::splat(18.0),
            );
            if let Some(mono) = &mono {
                ui.painter()
                    .rect_filled(badge, CornerRadius::same(5), tint.gamma_multiply(0.26));
                ui.painter().text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    mono,
                    FontId::new(9.5, strong_font()),
                    tint,
                );
            } else {
                ui.painter()
                    .rect_filled(badge, CornerRadius::same(5), c_bg_elevated_2());
                ui.painter().text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    ICON_HARDDISK,
                    FontId::new(10.0, icon_font()),
                    c_text_strong(),
                );
            }
            if let Some(dot_color) = dot {
                let c = Pos2::new(badge.right() - 1.0, badge.bottom() - 1.0);
                ui.painter().circle_filled(c, 4.0, c_bg_sidebar());
                ui.painter().circle_filled(c, 2.7, dot_color);
            }

            // Server display name + chevron
            let text_left = badge.right() + 7.0;
            let chevron_x = rect.right() - 10.0;
            let text_rect = Rect::from_min_max(
                Pos2::new(text_left, rect.top()),
                Pos2::new((chevron_x - 8.0).max(text_left + 20.0), rect.bottom()),
            );
            // The selector has already reserved this row. Painting the title
            // must not move the cursor back over its hit area for the gear.
            let mut job = egui::text::LayoutJob::single_section(
                title.clone(),
                egui::TextFormat::simple(FontId::new(FS_SMALL, strong_font()), c_text_strong()),
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(text_rect.width());
            let text = ui.painter().layout_job(job);
            let pos = text_rect.left_center() - Vec2::new(0.0, text.size().y * 0.5);
            ui.painter().galley(pos, text, c_text_strong());
            ui.painter().text(
                Pos2::new(chevron_x, rect.center().y),
                Align2::CENTER_CENTER,
                ICON_ANGLE_DOWN,
                FontId::new(9.0, icon_font()),
                c_text_faint(),
            );

            crate::ui::chrome::keyboard_focus_ring(ui, &resp, CornerRadius::same(RADIUS_ROW));
            egui::Popup::from_toggle_button_response(&resp)
                .id(menu_id)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_min_width(200.0);
                    let local_label = if active == ServerScope::Local {
                        format!("{ICON_CHECK}  This computer")
                    } else {
                        "This computer".to_string()
                    };
                    if ui.button(local_label).clicked() {
                        pick_server = Some(ServerScope::Local);
                        ui.close();
                    }
                    for srv in &servers {
                        let is_cur = active.host() == Some(srv.host.as_str());
                        let (_, status) =
                            conn_status_color(self.remote.state(&srv.host).as_ref(), time);
                        let label = if is_cur {
                            format!("{ICON_CHECK}  {} ({status})", srv.display_name())
                        } else {
                            format!("{} ({status})", srv.display_name())
                        };
                        if ui.button(label).clicked() {
                            pick_server = Some(ServerScope::remote(srv.host.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if let ServerScope::Remote { host } = &active {
                        if ui.button("Server settings").clicked() {
                            open_settings =
                                Some(SettingsScope::Server(ServerScope::remote(host.clone())));
                            ui.close();
                        }
                        if ui.button("Reconnect").clicked() {
                            reconnect_active = Some(host.clone());
                            ui.close();
                        }
                    } else if ui.button("Server settings (This computer)").clicked() {
                        open_settings = Some(SettingsScope::Server(ServerScope::Local));
                        ui.close();
                    }
                    if ui.button("App settings").clicked() {
                        open_settings = Some(SettingsScope::App);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Add server (SSH)\u{2026}").clicked() {
                        open_add = true;
                        ui.close();
                    }
                    let rail_label = if rail_shown {
                        "Hide server rail"
                    } else {
                        "Show server rail"
                    };
                    if ui.button(rail_label).clicked() {
                        toggle_rail = true;
                        ui.close();
                    }
                });

            // Quick Server Settings gear icon right beside the server selector.
            let gear_tip = match &active {
                ServerScope::Local => "Server settings (This computer)".to_string(),
                ServerScope::Remote { .. } => format!("Server settings for {title}"),
            };
            if crate::ui::chrome::icon_button_plain(ui, ICON_SETTINGS, gear_w, false)
                .on_hover_text(gear_tip)
                .clicked()
            {
                open_settings = Some(SettingsScope::Server(active.clone()));
            }
        });

        ui.add_space(4.0);
        crate::ui::chrome::hairline(ui);
        ui.add_space(6.0);

        if let Some(scope) = pick_server {
            self.switch_server(scope);
        }
        if let Some(scope) = open_settings {
            self.open_settings_for(scope);
        }
        if let Some(host) = reconnect_active {
            self.retry_remote_host(&host);
        }
        if open_add {
            self.open_remote_dialog();
        }
        if toggle_rail {
            self.conv.servers.show_rail = Some(!rail_shown);
            self.conv.servers.save();
        }
    }

    /// Small modal for renaming a saved server's display label.
    pub(crate) fn render_server_rename_dialog(&mut self, ctx: &egui::Context) {
        let Some((host, mut draft)) = self.conv.sidebar.renaming_server.clone() else {
            return;
        };
        let mut close = crate::ui::chrome::modal_backdrop(ctx, "server_rename_backdrop");
        let mut save = false;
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
                    let resp = crate::ui::chrome::settings_text_field(ui, &mut draft, &host);
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if crate::ui::chrome::primary_button(ui, "Save").clicked() {
                            save = true;
                        }
                        if crate::ui::chrome::ghost_button(ui, "Cancel", false).clicked() {
                            close = true;
                        }
                    });
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if save {
            if self.conv.servers.rename(&host, Some(draft)) {
                self.conv.servers.save();
            }
            self.conv.sidebar.renaming_server = None;
        } else if close {
            self.conv.sidebar.renaming_server = None;
        } else {
            self.conv.sidebar.renaming_server = Some((host, draft));
        }
    }

    fn is_scratch_index(&self, wi: usize) -> bool {
        self.conv.no_workspace && wi == 0
    }
}

enum TileContent<'a> {
    Icon(&'a str),
    Text(&'a str),
}

#[allow(clippy::too_many_arguments)]
fn paint_rail_tile(
    ui: &mut Ui,
    content: TileContent<'_>,
    fill: Color32,
    fg: Color32,
    selected: bool,
    status_dot: Option<Color32>,
    waiting: usize,
    tooltip: &str,
) -> egui::Response {
    let (row_rect, resp) = ui.allocate_exact_size(Vec2::new(SERVER_RAIL_W, ROW_H), Sense::click());
    let hovered = resp.hovered() || resp.has_focus();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    // Active indicator pill on the left edge (OpenBot / Discord rail style).
    if selected {
        let bar = Rect::from_center_size(
            Pos2::new(row_rect.left() + 2.0, row_rect.center().y),
            Vec2::new(3.0, 20.0),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), c_accent());
    } else if hovered {
        let bar = Rect::from_center_size(
            Pos2::new(row_rect.left() + 2.0, row_rect.center().y),
            Vec2::new(3.0, 10.0),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), c_text_faint());
    }

    let tile_rect = Rect::from_center_size(row_rect.center(), Vec2::splat(TILE_SIZE));
    let radius = CornerRadius::same(TILE_RADIUS);
    ui.painter().rect_filled(tile_rect, radius, fill);
    let border = if selected {
        Stroke::new(1.5, c_accent())
    } else if hovered {
        Stroke::new(1.0, c_border())
    } else {
        Stroke::new(1.0, c_border_subtle())
    };
    ui.painter()
        .rect_stroke(tile_rect, radius, border, StrokeKind::Inside);

    match content {
        TileContent::Icon(glyph) => {
            ui.painter().text(
                tile_rect.center(),
                Align2::CENTER_CENTER,
                glyph,
                FontId::new(15.0, icon_font()),
                fg,
            );
        }
        TileContent::Text(mono) => {
            ui.painter().text(
                tile_rect.center(),
                Align2::CENTER_CENTER,
                mono,
                FontId::new(12.5, strong_font()),
                fg,
            );
        }
    }

    // Bottom-right connection status dot with cutout ring.
    if let Some(dot_color) = status_dot {
        let center = Pos2::new(tile_rect.right() - 1.5, tile_rect.bottom() - 1.5);
        ui.painter().circle_filled(center, 5.5, c_bg_sidebar());
        ui.painter().circle_filled(center, 3.8, dot_color);
    }

    // Top-right waiting badge when chats need user input on this server.
    if waiting > 0 {
        let badge_text = if waiting > 9 {
            "9+".to_string()
        } else {
            waiting.to_string()
        };
        let badge_center = Pos2::new(tile_rect.right() - 1.0, tile_rect.top() + 2.0);
        let badge_w = if badge_text.len() > 1 { 18.0 } else { 15.0 };
        let badge_rect = Rect::from_center_size(badge_center, Vec2::new(badge_w, 15.0));
        ui.painter().rect_filled(
            badge_rect.expand(1.5),
            CornerRadius::same(255),
            c_bg_sidebar(),
        );
        ui.painter()
            .rect_filled(badge_rect, CornerRadius::same(255), c_accent());
        ui.painter().text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            badge_text,
            FontId::new(9.5, strong_font()),
            c_on_accent(),
        );
    }

    crate::ui::chrome::keyboard_focus_ring(ui, &resp, radius);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, tooltip)
    });
    resp.on_hover_text(tooltip)
}

fn paint_rail_add_button(ui: &mut Ui) -> egui::Response {
    let (row_rect, resp) = ui.allocate_exact_size(Vec2::new(SERVER_RAIL_W, ROW_H), Sense::click());
    let hovered = resp.hovered() || resp.has_focus();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let tile_rect = Rect::from_center_size(row_rect.center(), Vec2::splat(TILE_SIZE));
    let radius = CornerRadius::same(TILE_RADIUS);
    ui.painter().rect_filled(
        tile_rect,
        radius,
        if hovered {
            c_row_hover()
        } else {
            c_bg_main().gamma_multiply(0.5)
        },
    );
    ui.painter().rect_stroke(
        tile_rect,
        radius,
        Stroke::new(1.0, if hovered { c_accent() } else { c_border() }),
        StrokeKind::Inside,
    );
    ui.painter().text(
        tile_rect.center(),
        Align2::CENTER_CENTER,
        ICON_PLUS,
        FontId::new(13.0, icon_font()),
        if hovered {
            c_text_strong()
        } else {
            c_text_muted()
        },
    );
    crate::ui::chrome::keyboard_focus_ring(ui, &resp, radius);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Add SSH server")
    });
    resp.on_hover_text("Add SSH server\u{2026}")
}
