//! Settings → Server: run the oxi server on this machine and pair phones with it.
//!
//! Everything here goes through `remote::service`, the same code as `oxi server`. Those calls
//! talk to launchd/systemd/the registry and to the daemon, so they run on a worker thread and
//! report back through `ServerPanel::rx`.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText, Ui, Widget as _};

use crate::remote::client::ConnState;
use crate::remote::service::{self, Status};
use crate::theme::*;
use crate::ui::chrome::{
    field_hint, ghost_button_widget, setting_block, setting_row, setting_switch, settings_section,
    settings_section_title,
};

use super::super::OxiApp;

/// Re-read the status this often while the page is open (phones come and go).
const REFRESH_EVERY: Duration = Duration::from_secs(5);

pub enum ServerMsg {
    Status(Status),
    Done(Result<String, String>),
}

#[derive(Default)]
pub struct ServerPanel {
    status: Option<Status>,
    checked_at: Option<Instant>,
    /// What runs now ("Installing…"), while a worker is busy.
    busy: Option<&'static str>,
    rx: Option<mpsc::Receiver<ServerMsg>>,
    message: Option<Result<String, String>>,
    qr: Option<(String, egui::TextureHandle)>,
    show_link: bool,
}

impl ServerPanel {
    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else {
            if self.checked_at.is_none_or(|t| t.elapsed() > REFRESH_EVERY) {
                self.refresh(ctx);
            }
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(ServerMsg::Status(status)) => {
                    self.status = Some(status);
                    self.checked_at = Some(Instant::now());
                }
                Ok(ServerMsg::Done(result)) => {
                    self.message = Some(result);
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(150));
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.rx = None;
                    self.busy = None;
                    ctx.request_repaint();
                    return;
                }
            }
        }
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.checked_at = Some(Instant::now());
        self.run(ctx, None, || Ok(None));
    }

    /// Run `job` on a worker, then read the status again. `Ok(Some(text))` is shown as a note.
    fn run(
        &mut self,
        ctx: &egui::Context,
        label: Option<&'static str>,
        job: impl FnOnce() -> Result<Option<String>, String> + Send + 'static,
    ) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.busy = label;
        if label.is_some() {
            self.message = None;
        }
        self.rx = Some(rx);
        std::thread::Builder::new()
            .name("oxi-server-settings".into())
            .spawn(move || {
                match job() {
                    Ok(Some(text)) => drop(tx.send(ServerMsg::Done(Ok(text)))),
                    Ok(None) => {}
                    Err(e) => drop(tx.send(ServerMsg::Done(Err(e)))),
                }
                let _ = tx.send(ServerMsg::Status(service::status()));
                ctx.request_repaint();
            })
            .ok();
    }

    fn qr_texture(&mut self, ctx: &egui::Context, link: &str) -> Option<egui::TextureHandle> {
        if let Some((cached, texture)) = &self.qr
            && cached == link
        {
            return Some(texture.clone());
        }
        let (width, modules) = service::qr_modules(link)?;
        let quiet = 3;
        let size = width + 2 * quiet;
        let mut pixels = vec![Color32::WHITE; size * size];
        for y in 0..width {
            for x in 0..width {
                if modules[y * width + x] {
                    pixels[(y + quiet) * size + x + quiet] = Color32::BLACK;
                }
            }
        }
        let image = egui::ColorImage::new([size, size], pixels);
        let texture = ctx.load_texture("oxi-pair-qr", image, egui::TextureOptions::NEAREST);
        self.qr = Some((link.to_string(), texture.clone()));
        Some(texture)
    }
}

impl OxiApp {
    pub(super) fn render_settings_server_panel(&mut self, ui: &mut Ui) {
        if let Some(host) = self.remote_settings_host().map(str::to_string) {
            self.render_remote_server_overview(ui, &host);
            return;
        }
        let ctx = ui.ctx().clone();
        let panel = &mut self.conv.settings_page.server;
        panel.poll(&ctx);

        settings_section_title(
            ui,
            "Server & phone",
            Some(
                "Run your agents on this machine and use them from your phone or another computer.",
            ),
        );

        let Some(status) = panel.status.clone() else {
            settings_section(ui, "Run the oxi server", None, |ui| {
                setting_row(ui, "Checking server status\u{2026}", None, |ui| {
                    crate::theme::small_spinner(ui);
                });
            });
            return;
        };
        let busy = panel.busy.is_some();

        // ---- the server itself ------------------------------------------------------------
        settings_section(ui, "Run the oxi server", None, |ui| {
            let mut on = status.service;
            let response = ui
                .add_enabled_ui(!busy, |ui| {
                    setting_switch(
                        ui,
                        &mut on,
                        "Start at login and keep running",
                        Some(&format!(
                            "Keeps agents running with this window closed. {}",
                            service_hint()
                        )),
                    )
                })
                .inner;
            if response.clicked() {
                let label = if on { "Installing…" } else { "Removing…" };
                panel.run(&ctx, Some(label), move || {
                    if on {
                        service::install()
                    } else {
                        service::uninstall()
                    }
                    .map(Some)
                });
            }
            {
                let (dot, text) = match &status.daemon {
                    Some(d) => (
                        c_success(),
                        format!(
                            "Running · oxi {} · {} connected",
                            d["version"].as_str().unwrap_or("?"),
                            status.clients()
                        ),
                    ),
                    None => (c_text_faint(), "Not running".to_string()),
                };
                setting_row(ui, "Status", Some(&text), |ui| {
                    status_dot(ui, dot);
                    if status.running()
                        && ui
                            .add_enabled(!busy, ghost_button_widget("Restart", false))
                            .on_hover_text("Restart the server. Running turns are stopped.")
                            .clicked()
                    {
                        panel.run(&ctx, Some("Restarting…"), || {
                            service::restart().map(|()| None)
                        });
                    }
                });
            }
        });

        // ---- phones -------------------------------------------------------------------------
        settings_section(ui, "Phone access", None, |ui| {
            let mut phones = status.phone.is_some();
            let response = ui
                .add_enabled_ui(!busy, |ui| {
                    setting_switch(
                        ui,
                        &mut phones,
                        "Allow phones to connect",
                        Some("Pair the oxi Android app. Phones connect over Tailscale with a private token."),
                    )
                })
                .inner;
            if response.clicked() {
                if phones {
                    panel.run(&ctx, Some("Turning on…"), || {
                        service::enable_phones(false).map(|_| None)
                    });
                } else {
                    panel.run(&ctx, Some("Turning off…"), || {
                        service::disable_phones().map(|()| None)
                    });
                }
            }
            let Some(config) = status.phone.clone() else {
                return;
            };
            let mut lan = config.lan;
            let response = ui
                .add_enabled_ui(!busy, |ui| {
                    setting_switch(
                        ui,
                        &mut lan,
                        "Also allow phones on my local network",
                        Some("Local network traffic is not encrypted; Tailscale's is."),
                    )
                })
                .inner;
            if response.clicked() {
                panel.run(&ctx, Some("Saving…"), move || {
                    service::set_phone_lan(lan).map(|()| None)
                });
            }
            setting_block(ui, "Pair a phone", None, |ui| match status.pair_link() {
                None => {
                    ui.label(
                        RichText::new(
                            "No Tailscale address found on this machine. Install and start \
                             Tailscale (tailscale.com/download) on it and on the phone, or allow \
                             the local network above.",
                        )
                        .size(FS_SMALL)
                        .color(c_warning_fg()),
                    );
                }
                Some(link) => {
                    ui.horizontal_top(|ui| {
                        if let Some(texture) = panel.qr_texture(&ctx, &link) {
                            ui.add(
                                egui::Image::new(&texture)
                                    .fit_to_exact_size(egui::vec2(176.0, 176.0)),
                            );
                            ui.add_space(14.0);
                        }
                        ui.vertical(|ui| {
                            let steps = [
                                "1. Install the oxi app on the phone.",
                                "2. Tap Add server → Scan QR code.",
                                "3. Point the camera at this code.",
                            ];
                            for step in steps {
                                ui.label(RichText::new(step).size(FS_SMALL).color(c_text()));
                                ui.add_space(2.0);
                            }
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} · {}:{}",
                                    status.name,
                                    status.pair_host.as_deref().unwrap_or("?"),
                                    config.port
                                ))
                                .size(FS_TINY)
                                .color(c_text_faint()),
                            );
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if crate::ui::chrome::ghost_button_icon(
                                    ui,
                                    ICON_COPY,
                                    "Copy pair link",
                                    false,
                                )
                                .clicked()
                                {
                                    ui.ctx().copy_text(link.clone());
                                    crate::ui::chrome::show_toast(ui.ctx(), "Pair link copied");
                                }
                                if ui
                                    .add_enabled(!busy, ghost_button_widget("New token", true))
                                    .on_hover_text("Phones paired before have to pair again.")
                                    .clicked()
                                {
                                    panel.run(&ctx, Some("Making a new token…"), || {
                                        service::enable_phones(true).map(|_| {
                                            Some("New token: pair your phones again.".into())
                                        })
                                    });
                                }
                                if crate::ui::chrome::ghost_button(
                                    ui,
                                    if panel.show_link {
                                        "Hide link"
                                    } else {
                                        "Show link"
                                    },
                                    false,
                                )
                                .clicked()
                                {
                                    panel.show_link = !panel.show_link;
                                }
                            });
                            if panel.show_link {
                                ui.add_space(6.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&link)
                                            .size(FS_TINY)
                                            .monospace()
                                            .color(c_text_muted()),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                    });
                }
            });
            if !status.service {
                ui.add_space(8.0);
                field_hint(
                    ui,
                    "Tip: turn on “Start at login” above, or phones can't connect once the \
                     server stops 15 minutes after its last client.",
                );
            }
        });

        settings_section(
            ui,
            "From the terminal",
            Some("The same controls, for a machine you reach over SSH."),
            |ui| {
                ui.add_space(4.0);
                for line in [
                    "oxi server install     # start at login",
                    "oxi server phone       # allow phones, print the QR code",
                    "oxi server             # status",
                ] {
                    ui.label(
                        RichText::new(line)
                            .size(FS_SMALL)
                            .monospace()
                            .color(c_text_muted()),
                    );
                }
                ui.add_space(8.0);
            },
        );

        if let Some(label) = panel.busy {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                crate::theme::spinner(ui, 14.0, c_text_muted());
                ui.label(RichText::new(label).size(FS_SMALL).color(c_text_muted()));
            });
        } else if let Some(message) = &panel.message {
            ui.add_space(10.0);
            match message {
                Ok(text) => crate::ui::chrome::success_banner(ui, text),
                Err(e) => crate::ui::chrome::alert_banner(ui, e, true),
            }
        }
    }

    /// Server overview shown in `Server & phone` when Settings is scoped to a remote SSH host.
    fn render_remote_server_overview(&mut self, ui: &mut Ui, host: &str) {
        let name = self.conv.servers.display_name(host);
        let conn = self.remote.state(host);
        let info = self.remote_server_info(host);
        let settings_path = self
            .remote_settings_meta()
            .and_then(|m| m["path"].as_str())
            .map(str::to_string);
        let (dot_color, status_text) =
            super::super::server_picker::conn_status_color(conn.as_ref(), ui.input(|i| i.time));

        settings_section_title(
            ui,
            &format!("Server \u{00b7} {name}"),
            Some(
                "Connected over SSH. Changes in this scope edit this remote server's oxi settings.",
            ),
        );

        let mut do_reconnect = false;
        let mut do_open_folder = false;
        let mut do_remove = false;
        let mut label_draft = self
            .conv
            .servers
            .find(host)
            .and_then(|s| s.label.clone())
            .unwrap_or_default();
        let mut label_changed = false;

        settings_section(ui, "Connection", None, |ui| {
            setting_row(ui, "Status", Some(&format!("SSH host: {host}")), |ui| {
                if crate::ui::chrome::ghost_button(ui, "Reconnect", false).clicked() {
                    do_reconnect = true;
                }
                if crate::ui::chrome::ghost_button(ui, "Open folder\u{2026}", false).clicked() {
                    do_open_folder = true;
                }
                ui.add_space(6.0);
                ui.label(RichText::new(status_text).size(FS_SMALL).color(c_text()));
                status_dot(ui, dot_color);
            });
            setting_row(
                ui,
                "Display name",
                Some("Shown in the status bar and server picker. Leave empty to use the SSH host."),
                |ui| {
                    let resp = crate::ui::chrome::settings_text_field_width(
                        ui,
                        &mut label_draft,
                        host,
                        crate::ui::chrome::CONTROL_W + 20.0,
                    );
                    if resp.changed() {
                        label_changed = true;
                    }
                },
            );
        });

        if label_changed && self.conv.servers.rename(host, Some(label_draft)) {
            self.conv.servers.save();
        }

        self.render_remote_oxi_admin(ui, host, conn.as_ref());

        if let Some(info) = info {
            let assistant_state = if self.remote.assistants.contains_key(host) {
                Some("Ready (supports assistant.*)".to_string())
            } else if let Some(err) = self.remote.assistant_errors.get(host) {
                if super::super::assistant::is_unknown_assistant_method(err) {
                    Some(format!("Update required ({err})"))
                } else {
                    Some(format!("Unavailable ({err})"))
                }
            } else {
                Some("Checking\u{2026}".to_string())
            };
            settings_section(ui, "Remote host details", None, |ui| {
                let rows: &[(&str, Option<String>)] = &[
                    ("oxi version", info["version"].as_str().map(str::to_string)),
                    ("Assistant", assistant_state),
                    ("OS", info["os"].as_str().map(str::to_string)),
                    ("Hostname", info["host"].as_str().map(str::to_string)),
                    ("Home folder", info["home"].as_str().map(str::to_string)),
                    (
                        "General chats",
                        info["general"].as_str().map(str::to_string),
                    ),
                    ("Settings file", settings_path.clone()),
                ];
                for (label, value) in rows {
                    let Some(val) = value.as_deref().filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    setting_row(ui, label, None, |ui| {
                        ui.label(
                            RichText::new(val)
                                .size(FS_SMALL)
                                .monospace()
                                .color(c_text_muted()),
                        );
                    });
                }
            });
        }

        settings_section(
            ui,
            "Remove from this computer",
            Some(
                "Disconnects and removes this server from your rail. Files and chats on the server stay intact.",
            ),
            |ui| {
                setting_row(ui, &format!("Remove {name}"), None, |ui| {
                    if crate::ui::chrome::ghost_button(ui, "Remove server\u{2026}", true).clicked()
                    {
                        do_remove = true;
                    }
                });
            },
        );

        if do_reconnect {
            self.retry_remote_host(host);
            self.remote_fetch_settings(host);
        }
        if do_open_folder {
            self.close_settings_page();
            self.switch_server(super::super::servers::ServerScope::remote(host));
            self.open_remote_dialog_for(host);
        }
        if do_remove {
            self.request_confirm(super::super::state::ConfirmAction::RemoveServer {
                host: host.to_string(),
            });
        }
    }
}

impl OxiApp {
    /// "oxi on this server": its version against the newest release, Update, Restart and its
    /// login service. Works over the connection when the server supports it, else over SSH
    /// (which also reaches a server too old to connect to at all).
    fn render_remote_oxi_admin(&mut self, ui: &mut Ui, host: &str, conn: Option<&ConnState>) {
        use super::super::remote_admin::{AdminAction, is_too_old};
        use crate::remote::admin::ServerJob;

        self.remote_admin_refresh(host, false);
        let name = self.conv.servers.display_name(host);
        let info = self.remote_server_info(host);
        let too_old = matches!(conn, Some(ConnState::Failed(e)) if is_too_old(e));
        let connected = matches!(conn, Some(ConnState::Connected));
        let supported = self.remote_admin_supported(host);
        let os = self.remote_os(host);
        let latest = self.remote_latest_version(host);
        let (status, checking, busy, message, needs_force, restarting) = self
            .remote
            .admin
            .hosts
            .get(host)
            .map(|a| {
                (
                    a.status.clone(),
                    a.checking,
                    a.busy.clone(),
                    a.message.clone(),
                    a.needs_force,
                    a.restarting(),
                )
            })
            .unwrap_or_default();
        let version = info
            .as_ref()
            .and_then(|i| i["version"].as_str().map(str::to_string));
        let newer = match (&version, &latest) {
            (Some(v), Some(l)) => crate::update::is_newer(l, v),
            _ => false,
        };
        let managed = status
            .as_ref()
            .and_then(|s| s["managed"].as_bool())
            .or_else(|| {
                info.as_ref()
                    .and_then(|i| i["service"]["managed"].as_bool())
            });
        let idle = busy.is_none();

        let mut do_update = false;
        let mut do_restart = false;
        let mut do_check = false;
        let mut do_force: Option<AdminAction> = None;
        let mut do_job: Option<ServerJob> = None;

        let help = if too_old {
            format!(
                "The oxi on {name} is too old for this app. Update it over SSH; the app connects again when it is done."
            )
        } else if supported {
            format!(
                "Update or restart the oxi server on {name} ({}).",
                os.label()
            )
        } else {
            format!(
                "Update or restart the oxi server on {name} ({}) over SSH.",
                os.label()
            )
        };
        settings_section(ui, "oxi on this server", Some(&help), |ui| {
            let version_help = match (&version, &latest) {
                (Some(_), Some(l)) if newer => format!("oxi {l} is available."),
                (Some(_), Some(_)) => "The latest release.".to_string(),
                (Some(_), None) if checking => "Checking for updates\u{2026}".to_string(),
                (Some(_), None) => "Couldn't check for updates.".to_string(),
                (None, _) if too_old => "Older than this app supports.".to_string(),
                (None, _) => "Not connected.".to_string(),
            };
            let version_label = match &version {
                Some(v) => format!("oxi {v}"),
                None => "oxi version".to_string(),
            };
            setting_row(ui, &version_label, Some(&version_help), |ui| {
                let label = if too_old || !supported {
                    "Update over SSH"
                } else {
                    "Update & restart"
                };
                let want_update = newer || too_old || (latest.is_none() && version.is_some());
                if ui
                    .add_enabled(
                        idle && (connected || too_old || !supported),
                        if want_update {
                            crate::ui::chrome::primary_button_widget(label)
                        } else {
                            ghost_button_widget(label, false)
                        },
                    )
                    .on_hover_text(
                        "Install the newest oxi release there, then restart its server onto it",
                    )
                    .clicked()
                {
                    do_update = true;
                }
                if supported
                    && connected
                    && ui
                        .add_enabled(idle && !checking, ghost_button_widget("Check", false))
                        .on_hover_text("Look for a newer release from the server")
                        .clicked()
                {
                    do_check = true;
                }
                if newer {
                    super::layout::warning_pill(ui, "Update available");
                } else if version.is_some() && latest.is_some() {
                    super::layout::success_pill(ui, "Up to date");
                }
            });
            setting_row(
                ui,
                "Restart server",
                Some("Stops the oxi server there and starts it again. Chats keep their history."),
                |ui| {
                    if ui
                        .add_enabled(
                            idle && (connected || too_old),
                            ghost_button_widget("Restart", false),
                        )
                        .clicked()
                    {
                        do_restart = true;
                    }
                },
            );
            let service_help = match managed {
                Some(true) => "The server starts at login and restarts if it stops.",
                Some(false) => {
                    "Not installed: the server starts when the app connects and stops when idle."
                }
                None => "Starts the server at login and restarts it if it stops.",
            };
            setting_row(ui, "Login service", Some(service_help), |ui| {
                if managed != Some(false)
                    && ui
                        .add_enabled(idle, ghost_button_widget("Remove", true))
                        .on_hover_text("Run `oxi server uninstall` there")
                        .clicked()
                {
                    do_job = Some(ServerJob::UninstallService);
                }
                if managed != Some(true)
                    && ui
                        .add_enabled(idle, ghost_button_widget("Install", false))
                        .on_hover_text("Run `oxi server install` there")
                        .clicked()
                {
                    do_job = Some(ServerJob::InstallService);
                }
                match managed {
                    Some(true) => super::layout::success_pill(ui, "Installed"),
                    Some(false) => super::layout::inactive_pill(ui, "Not installed"),
                    None => {}
                }
            });
            if let Some(status) = &status
                && let Some(running) = status["chats_running"].as_u64()
                && running > 0
            {
                field_hint(
                    ui,
                    &format!(
                        "{running} chat{} running there now; a restart waits for {} unless you restart anyway.",
                        if running == 1 { " is" } else { "s are" },
                        if running == 1 { "it" } else { "them" },
                    ),
                );
            }
            if let Some(busy) = &busy {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    crate::theme::spinner(ui, 13.0, c_text_muted());
                    ui.label(RichText::new(busy).size(FS_SMALL).color(c_text_muted()));
                });
                if restarting {
                    ui.ctx().request_repaint_after(Duration::from_millis(500));
                }
            } else if let Some(message) = &message {
                ui.add_space(6.0);
                let (text, color) = match message {
                    Ok(text) => (text.as_str(), c_text_muted()),
                    Err(e) => (e.as_str(), c_error_fg()),
                };
                ui.add(egui::Label::new(RichText::new(text).size(FS_SMALL).color(color)).wrap());
                if let Some(action) = needs_force {
                    let label = match action {
                        AdminAction::Update => "Update anyway",
                        AdminAction::Restart => "Restart anyway",
                    };
                    ui.add_space(4.0);
                    if ghost_button_widget(label, true)
                        .ui(ui)
                        .on_hover_text("Stops the chats running there")
                        .clicked()
                    {
                        do_force = Some(action);
                    }
                }
            }
        });

        if do_update {
            self.remote_update_server(host, false);
        }
        if do_restart {
            if supported && connected {
                self.remote_restart_server(host, false);
            } else {
                self.remote_server_job(host, ServerJob::Restart);
            }
        }
        if do_check {
            if let Some(entry) = self.remote.admin.hosts.get_mut(host) {
                entry.latest = None;
            }
            self.remote_admin_refresh(host, true);
        }
        match do_force {
            Some(AdminAction::Update) => self.remote_update_server(host, true),
            Some(AdminAction::Restart) => self.remote_restart_server(host, true),
            None => {}
        }
        if let Some(job) = do_job {
            self.remote_server_job(host, job);
        }
    }
}

fn service_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "Installs the dev.oxi.server LaunchAgent."
    } else if cfg!(windows) {
        "Starts the server when you sign in to Windows."
    } else {
        "Installs the oxi-server systemd user service."
    }
}

fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 14.0), egui::Sense::hover());
    ui.painter()
        .circle_filled(rect.left_center() + egui::vec2(4.0, 0.0), 4.0, color);
}
