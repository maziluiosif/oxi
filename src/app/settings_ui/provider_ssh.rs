//! Remote compute target, SSH credentials, and connection testing.

use eframe::egui::{self, RichText, Ui};

use crate::app::task_runner::spawn_async_task;
use crate::settings::{ComputeLocation, LlmProviderKind, SshConfig};
use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, card_frame, field_label_first, ghost_button, settings_card_header,
    settings_password_field, settings_text_field_width,
};

use super::super::{OxiApp, SshTestMsg};
use super::connection_helpers::HostSuggestion;

/// `user@host` (or just `host`), with a non-default SSH port.
pub(super) fn ssh_target_label(cfg: &SshConfig) -> String {
    let mut s = if cfg.user.trim().is_empty() {
        cfg.host.trim().to_string()
    } else {
        format!("{}@{}", cfg.user.trim(), cfg.host.trim())
    };
    if cfg.port != 22 {
        s.push_str(&format!(":{}", cfg.port));
    }
    s
}

/// Fill an SSH target from a suggested host.
pub(super) fn apply_host_suggestion(cfg: &mut SshConfig, h: &HostSuggestion) {
    if cfg.host != h.host {
        // Another host presents another key.
        cfg.pinned_host_key = None;
    }
    cfg.host = h.host.clone();
    if let Some(user) = &h.user {
        cfg.user = user.clone();
    }
    cfg.port = h.port.unwrap_or(22);
}

/// Host / port / user (and the runtime port on the remote side) fields.
pub(super) fn ssh_fields(ui: &mut Ui, cfg: &mut SshConfig, show_remote_port: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
        ui.vertical(|ui| {
            field_label_first(ui, "SSH host");
            settings_text_field_width(ui, &mut cfg.host, "192.168.1.10 or myhost.local", 220.0);
        });
        ui.vertical(|ui| {
            field_label_first(ui, "SSH port");
            crate::ui::chrome::draft_number_field(
                ui,
                "ssh_port",
                &mut cfg.port,
                22,
                1,
                u16::MAX,
                "22",
                80.0,
            );
        });
    });
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
        ui.vertical(|ui| {
            field_label_first(ui, "SSH user");
            settings_text_field_width(ui, &mut cfg.user, "Empty uses your login name", 220.0);
        });
        if show_remote_port {
            ui.vertical(|ui| {
                field_label_first(ui, "Remote runtime port");
                crate::ui::chrome::draft_number_field(
                    ui,
                    "ssh_remote_runtime_port",
                    &mut cfg.remote_runtime_port,
                    11434,
                    1,
                    u16::MAX,
                    "11434",
                    80.0,
                );
            });
        }
    });
}

/// Compact green "Connected to …" bar with a toggle button on the right.
pub(super) fn connected_bar(ui: &mut Ui, text: &str, button: &str, clicked: &mut bool) {
    let tint = |alpha| {
        egui::Color32::from_rgba_unmultiplied(
            c_success().r(),
            c_success().g(),
            c_success().b(),
            alpha,
        )
    };
    egui::Frame::new()
        .fill(tint(24))
        .stroke(egui::Stroke::new(1.0, tint(90)))
        .corner_radius(egui::CornerRadius::same(RADIUS_BUTTON))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(crate::ui::chrome::icon_label_job(
                    ICON_CHECK_CIRCLE,
                    text,
                    FS_SMALL,
                    c_success(),
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ghost_button(ui, button, false).clicked() {
                        *clicked = true;
                    }
                });
            });
        });
    ui.add_space(8.0);
}

impl OxiApp {
    /// Remote HF's "Connect to the host" step: once connected it folds into a one-line summary
    /// with an "Edit connection" toggle, so the page is about picking and running models.
    pub(super) fn render_compute_target_section(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        let connected_port = self
            .conv
            .settings_page
            .ssh_test
            .get(&kind)
            .and_then(|s| s.result.as_ref())
            .and_then(|r| r.as_ref().ok().copied());
        // A successful model listing over SSH proves the connection as well as a test does.
        let lm = &self.conv.local_models;
        let listed = kind == LlmProviderKind::RemoteHf
            && !lm.remote_list_loading
            && self
                .conv
                .settings
                .provider(kind)
                .ssh_config()
                .is_some_and(|c| {
                    !c.host.trim().is_empty()
                        && lm.remote_list_for.as_deref()
                            == Some(format!("{}@{}:{}", c.user, c.host, c.port).as_str())
                })
            && !lm
                .remote_runtime_status
                .as_deref()
                .is_some_and(|s| s.starts_with("Could not list models"));
        let connected = connected_port.is_some() || listed;
        let editing = self.conv.settings_page.connection.editing_remote_hf;
        if connected && !editing {
            let target = self
                .conv
                .settings
                .provider(kind)
                .ssh_config()
                .map(ssh_target_label)
                .unwrap_or_default();
            let port = self
                .conv
                .settings
                .provider(kind)
                .ssh_config()
                .map(|c| c.remote_runtime_port)
                .unwrap_or_default();
            let mut edit = false;
            connected_bar(
                ui,
                &format!("Connected to {target} (port {port})"),
                "Edit connection",
                &mut edit,
            );
            if edit {
                self.conv.settings_page.connection.editing_remote_hf = true;
            }
            return;
        }
        card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let flash = ui.painter().add(egui::Shape::Noop);
                let title = ui.label(strong_rich("Server", FS_H3, c_text_strong()));
                crate::ui::chrome::settings_reveal_flash(ui, "Server", title.rect, flash);
                if connected {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost_button(ui, "Done", false).clicked() {
                            self.conv.settings_page.connection.editing_remote_hf = false;
                        }
                    });
                }
            });
            ui.add_space(8.0);
            self.render_ssh_host_fields(ui, kind);
        });
        card_frame().show(ui, |ui| {
            settings_card_header(
                ui,
                "SSH credentials",
                Some(
                    "Your SSH keys (ssh-agent, ~/.ssh/id_*) are tried first; a password is only needed without one. It's stored in the OS keychain, never in settings.json.",
                ),
            );
            self.render_ssh_credentials_body(ui, kind);
        });
    }

    /// Host chips (`~/.ssh/config`, other providers, Tailscale), "Reuse host from…" and the
    /// host / port / user / remote port fields of `kind`'s SSH target.
    pub(super) fn render_ssh_host_fields(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        let hosts = self.host_suggestions(ui.ctx());
        let sources = super::connection_helpers::ssh_sources(&self.conv.settings, Some(kind));
        let mut picked: Option<SshConfig> = None;
        if !sources.is_empty() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                ui.label(
                    RichText::new("Reuse host from")
                        .size(FS_TINY)
                        .color(c_text_faint()),
                );
                for (source, cfg) in &sources {
                    if super::layout::tool_chip(ui, source.label(), false)
                        .on_hover_text(ssh_target_label(cfg))
                        .clicked()
                    {
                        picked = Some(cfg.clone());
                    }
                }
            });
        }
        let chip = super::connection_helpers::host_chips(ui, "Hosts", &hosts);
        if let ComputeLocation::RemoteSsh(cfg) = &mut self.conv.settings.provider_mut(kind).location
        {
            if let Some(src) = picked {
                cfg.host = src.host;
                cfg.user = src.user;
                cfg.port = src.port;
                cfg.pinned_host_key = src.pinned_host_key;
            }
            if let Some(h) = chip {
                apply_host_suggestion(cfg, &h);
            }
            ui.add_space(8.0);
            ssh_fields(ui, cfg, kind != LlmProviderKind::RemoteHf);
        }
    }

    /// SSH password, "Test connection" and host-key status for `kind` (no card around it).
    pub(super) fn render_ssh_credentials_body(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        // The password lives in this computer's keychain and the test opens a tunnel from
        // here, so neither says anything about a remote server's tunnel.
        if let Some(host) = self.remote_settings_host() {
            let name = self.conv.servers.display_name(host);
            ui.label(
                RichText::new(format!(
                    "{name} opens this tunnel with its own SSH keys. Set up key access from {name} to the host there; passwords are not sent from this computer."
                ))
                .size(FS_TINY)
                .color(c_text_muted()),
            );
            return;
        }
        // Lazily load the saved password (if any) into the in-memory draft on first touch.
        self.conv
            .settings_page
            .ssh_password_drafts
            .entry(kind)
            .or_insert_with(|| {
                let creds = crate::compute::load_ssh_credentials();
                creds
                    .get(kind.slug())
                    // Remote HF used the Local HF credential key before the providers
                    // were split. Keep that setup working without asking for the password again.
                    .or_else(|| {
                        (kind == LlmProviderKind::RemoteHf)
                            .then(|| creds.get(LlmProviderKind::LocalHf.slug()))
                            .flatten()
                    })
                    .unwrap_or_default()
                    .to_string()
            });
        {
            field_label_first(ui, "SSH password (optional)");
            let changed = self
                .conv
                .settings_page
                .ssh_password_drafts
                .get_mut(&kind)
                .is_some_and(|password| {
                    settings_password_field(ui, password, "Password or key passphrase").changed()
                });
            if changed {
                let pw = self
                    .conv
                    .settings_page
                    .ssh_password_drafts
                    .get(&kind)
                    .cloned()
                    .unwrap_or_default();
                let mut creds = crate::compute::load_ssh_credentials();
                creds.set(kind.slug(), pw);
                if let Err(e) = crate::compute::save_ssh_credentials(&creds) {
                    let msg = format!("Save SSH password: {e}");
                    self.conv.settings_page.save_error = Some(msg.clone());
                    crate::ui::chrome::show_error_toast(ui.ctx(), msg);
                }
            }
            ui.add_space(8.0);
            // Clone the status out first so rendering it doesn't hold an immutable borrow of
            // `self.conv` while the buttons need `&mut self`.
            let status = self.conv.settings_page.ssh_test.get(&kind).cloned();
            let pinned = self
                .conv
                .settings
                .provider(kind)
                .ssh_config()
                .and_then(|c| c.pinned_host_key.clone());
            let mut rerun_test = false;
            let mut accept_key: Option<String> = None;
            ui.horizontal(|ui| {
                if ghost_button(ui, "Test connection", false).clicked() {
                    rerun_test = true;
                }
                ui.add_space(8.0);
                if let Some(status) = &status {
                    if status.loading {
                        ui.label(
                            RichText::new("Connecting…")
                                .size(FS_TINY)
                                .color(c_text_muted()),
                        );
                    } else if let Some(Ok(port)) = &status.result {
                        ui.label(
                            RichText::new(format!("Connected (local tunnel port {port})"))
                                .size(FS_TINY)
                                .color(c_accent()),
                        );
                    }
                }
            });
            if let Some(status) = &status
                && let Some(Err(err)) = &status.result
            {
                ui.add_space(6.0);
                match err {
                    crate::compute::TunnelError::HostKeyMismatch { pinned, observed } => {
                        alert_banner(
                            ui,
                            &format!(
                                "Host key changed! Pinned {pinned}, server now presents \
                                 {observed}. Accept only if you know the host was rebuilt.",
                            ),
                            true,
                        );
                        ui.add_space(6.0);
                        if ghost_button(ui, "Accept new key", false).clicked() {
                            accept_key = Some(observed.clone());
                        }
                    }
                    e => alert_banner(ui, &e.to_string(), true),
                }
            }
            if let Some(fp) = &pinned {
                let short = fp.get(..23).unwrap_or(fp.as_str());
                ui.label(
                    RichText::new(format!("Host key pinned: {short}…"))
                        .size(FS_TINY)
                        .color(c_text_faint()),
                );
            }
            if let Some(fp) = accept_key {
                if let ComputeLocation::RemoteSsh(cfg) =
                    &mut self.conv.settings.provider_mut(kind).location
                {
                    cfg.pinned_host_key = Some(fp);
                }
                if let Err(e) = self.conv.settings.save() {
                    let msg = format!("Save settings: {e}");
                    self.conv.settings_page.save_error = Some(msg.clone());
                    crate::ui::chrome::show_error_toast(ui.ctx(), msg);
                }
                rerun_test = true;
            }
            if rerun_test {
                self.spawn_ssh_test(ui.ctx(), kind);
            }
        }
    }

    /// Kick off a background SSH "Test connection" check for `kind`'s `RemoteSsh` config,
    /// if one isn't already in flight. Results arrive on `conv.settings_page.ssh_test_rx` and are
    /// drained each frame.
    fn spawn_ssh_test(&mut self, ctx: &egui::Context, kind: LlmProviderKind) {
        let Some(cfg) = self.conv.settings.provider(kind).ssh_config().cloned() else {
            return;
        };
        let password = self
            .conv
            .settings_page
            .ssh_password_drafts
            .get(&kind)
            .cloned()
            .unwrap_or_default();

        let entry = self.conv.settings_page.ssh_test.entry(kind).or_default();
        if entry.loading {
            return;
        }
        entry.loading = true;
        entry.result = None;

        let (tx, rx) = std::sync::mpsc::channel::<SshTestMsg>();
        self.conv.settings_page.ssh_test_rx = Some(rx);
        let ctx = ctx.clone();
        let tunnels = self.tunnels.clone();
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        spawn_async_task(
            move |err| {
                let _ = err_tx.send(SshTestMsg {
                    provider: kind,
                    result: Err(crate::compute::TunnelError::Other(err)),
                });
                err_ctx.request_repaint();
            },
            move |rt| {
                let r = rt.block_on(tunnels.ensure_tunnel(kind.slug(), &cfg, &password));
                let _ = tx.send(SshTestMsg {
                    provider: kind,
                    result: r,
                });
                ctx.request_repaint();
            },
        );
    }

    /// Pin host keys observed on successful SSH connects (trust-on-first-use), whether by a
    /// tunnel or a one-shot remote command. Drains the observed-fingerprint map each frame;
    /// for any provider whose `SshConfig` has no pinned key yet, records the observed
    /// fingerprint and saves settings. Already-pinned providers are left untouched — a
    /// mismatch never reaches a successful connect, so an attacker key can't silently
    /// overwrite an existing pin.
    pub(crate) fn pin_observed_host_keys(&mut self) {
        let observed = crate::compute::take_observed_host_keys();
        if observed.is_empty() {
            return;
        }
        let mut changed = false;
        for (slug, fp) in observed {
            if slug == crate::settings::IMAGE_GEN_CREDENTIAL_KEY {
                let ssh = &mut self.conv.settings.image_gen.ssh;
                if ssh.pinned_host_key.is_none() {
                    ssh.pinned_host_key = Some(fp.clone());
                    changed = true;
                }
                // Settings → Image generation edits a copy: keep the dirty check quiet.
                if let Some(orig) = self.conv.settings_page.original.as_mut()
                    && orig.image_gen.ssh.host == ssh.host
                    && orig.image_gen.ssh.pinned_host_key.is_none()
                {
                    orig.image_gen.ssh.pinned_host_key = Some(fp);
                }
                continue;
            }
            let Some(kind) = LlmProviderKind::ALL.into_iter().find(|k| k.slug() == slug) else {
                continue;
            };
            if let ComputeLocation::RemoteSsh(cfg) =
                &mut self.conv.settings.provider_mut(kind).location
                && cfg.pinned_host_key.is_none()
            {
                cfg.pinned_host_key = Some(fp);
                changed = true;
            }
        }
        if changed && let Err(e) = self.conv.settings.save() {
            let msg = format!("Save settings: {e}");
            self.conv.settings_page.save_error = Some(msg.clone());
            crate::ui::chrome::show_error_toast(&self.conv.git_ctx, msg);
        }
    }

    /// Drain background SSH "Test connection" results into `conv.settings_page.ssh_test`. Mirrors
    /// [`Self::drain_models`].
    pub(crate) fn drain_ssh_test(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.conv.settings_page.ssh_test_rx.take() else {
            return;
        };
        let mut repainted = false;
        loop {
            match rx.try_recv() {
                Ok(msg) => {
                    // A working Remote HF connection means credentials are good now —
                    // drop the cached (possibly failed) remote model listing so the
                    // panel refetches it.
                    if msg.provider == LlmProviderKind::RemoteHf && msg.result.is_ok() {
                        self.conv.local_models.remote_list_for = None;
                    }
                    let entry = self
                        .conv
                        .settings_page
                        .ssh_test
                        .entry(msg.provider)
                        .or_default();
                    entry.loading = false;
                    entry.result = Some(msg.result);
                    repainted = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.conv.settings_page.ssh_test_rx = Some(rx);
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            }
        }
        if repainted {
            ctx.request_repaint();
        }
    }
}
