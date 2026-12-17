//! The Connection card of self-hosted providers (llama.cpp, Ollama, LM Studio): one place for
//! "where does the model server run" with three modes — this machine (just a port), another
//! machine on the network or tailnet (a server address, shorthand welcome), or an SSH tunnel —
//! plus "Test & detect", which loads the models and spots an image-capable AI gateway.

use eframe::egui::{RichText, Ui};

use crate::image_gen::{
    HttpEndpoint, ResolvedTarget, ServerProbeResult, normalize_openai_base_url, resolve_target,
};
use crate::settings::{
    ComputeLocation, ImageGenTarget, LlmProviderKind, ProviderConfig, SshConfig,
};
use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, ghost_button, primary_button, segmented_control, setting_block, setting_number,
    setting_row, setting_switch, settings_text_field,
};

use super::super::OxiApp;
use super::connection_helpers::{ProbeTarget, host_chips};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnectionMode {
    ThisMachine,
    Network,
    SshTunnel,
}

impl ConnectionMode {
    const ALL: [ConnectionMode; 3] = [
        ConnectionMode::ThisMachine,
        ConnectionMode::Network,
        ConnectionMode::SshTunnel,
    ];

    fn label(self) -> &'static str {
        match self {
            ConnectionMode::ThisMachine => "This machine",
            ConnectionMode::Network => "Network / Tailscale",
            ConnectionMode::SshTunnel => "SSH Tunnel",
        }
    }
}

/// Providers that get the three-mode card.
pub(crate) fn uses_connection_card(kind: LlmProviderKind) -> bool {
    matches!(
        kind,
        LlmProviderKind::LlamaCpp | LlmProviderKind::Ollama | LlmProviderKind::LmStudio
    )
}

/// Port of the provider's default local server (8080 / 11434 / 1234).
pub(crate) fn default_port(kind: LlmProviderKind) -> u16 {
    url_port(kind.default_base_url()).unwrap_or(8080)
}

fn url_port(url: &str) -> Option<u16> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split('/').next()?;
    let port = if authority.starts_with('[') {
        authority.rsplit_once("]:")?.1
    } else {
        authority.rsplit_once(':')?.1
    };
    port.parse().ok()
}

fn is_loopback_url(url: &str) -> bool {
    matches!(
        crate::settings::url_host(url).as_str(),
        "localhost" | "127.0.0.1" | "::1" | "0.0.0.0"
    )
}

/// The mode the settings describe: SSH when tunnelled, otherwise by the base URL's host.
pub(crate) fn derive_mode(cfg: &ProviderConfig) -> ConnectionMode {
    match &cfg.location {
        ComputeLocation::RemoteSsh(_) => ConnectionMode::SshTunnel,
        ComputeLocation::Local => {
            let url = cfg.base_url.trim();
            if url.is_empty() || is_loopback_url(url) {
                ConnectionMode::ThisMachine
            } else {
                ConnectionMode::Network
            }
        }
    }
}

/// The local server's port: from the base URL when it's a loopback one, else the default.
pub(crate) fn local_port(cfg: &ProviderConfig) -> u16 {
    let url = cfg.base_url.trim();
    (!url.is_empty() && is_loopback_url(url))
        .then(|| url_port(url))
        .flatten()
        .unwrap_or_else(|| default_port(cfg.provider))
}

/// The base URL for a server on this machine at `port` (empty = the provider's default).
pub(crate) fn base_url_for_local_port(kind: LlmProviderKind, port: u16) -> String {
    if port == default_port(kind) {
        String::new()
    } else {
        format!("http://localhost:{port}/v1")
    }
}

/// The image settings already send images to the server `probe` checked.
fn image_gen_points_at(
    app_settings: &crate::settings::AppSettings,
    probe: &ServerProbeResult,
) -> bool {
    let ig = &app_settings.image_gen;
    if !ig.enabled {
        return false;
    }
    let active = app_settings.provider(app_settings.active_provider);
    matches!(
        resolve_target(ig, Some(active)),
        Ok(ResolvedTarget::Http(HttpEndpoint::Direct { base_url, .. }))
            if base_url.trim_end_matches('/') == probe.base_url.trim_end_matches('/')
    )
}

impl OxiApp {
    fn connection_mode(&self, kind: LlmProviderKind) -> ConnectionMode {
        let cfg = self.conv.settings.provider(kind);
        let derived = derive_mode(cfg);
        match (
            derived,
            self.conv.settings_page.connection.mode_override.get(&kind),
        ) {
            (ConnectionMode::SshTunnel, _) => ConnectionMode::SshTunnel,
            (_, Some(ConnectionMode::Network)) => ConnectionMode::Network,
            (_, Some(ConnectionMode::ThisMachine)) => ConnectionMode::ThisMachine,
            (derived, _) => derived,
        }
    }

    fn set_connection_mode(&mut self, kind: LlmProviderKind, mode: ConnectionMode) {
        let current = self.connection_mode(kind);
        if current == mode {
            return;
        }
        let conn = &mut self.conv.settings_page.connection;
        conn.probes.remove(&ProbeTarget::Provider(kind));
        let cfg = self.conv.settings.provider_mut(kind);
        if let ComputeLocation::RemoteSsh(ssh) = &cfg.location {
            conn.ssh_stash.insert(kind, ssh.clone());
        }
        match mode {
            ConnectionMode::ThisMachine => {
                cfg.location = ComputeLocation::Local;
                if !cfg.base_url.trim().is_empty() && !is_loopback_url(&cfg.base_url) {
                    cfg.base_url.clear();
                }
                conn.mode_override.insert(kind, mode);
            }
            ConnectionMode::Network => {
                cfg.location = ComputeLocation::Local;
                if is_loopback_url(&cfg.base_url) {
                    cfg.base_url.clear();
                }
                conn.address_drafts.insert(kind, cfg.base_url.clone());
                conn.mode_override.insert(kind, mode);
            }
            ConnectionMode::SshTunnel => {
                cfg.location =
                    ComputeLocation::RemoteSsh(conn.ssh_stash.remove(&kind).unwrap_or_else(|| {
                        SshConfig {
                            remote_runtime_port: kind.default_remote_runtime_port(),
                            ..SshConfig::default()
                        }
                    }));
                conn.mode_override.remove(&kind);
            }
        }
    }

    /// The Connection card body for llama.cpp / Ollama / LM Studio (inside the section).
    pub(super) fn render_self_hosted_connection(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        let mode = self.connection_mode(kind);
        let labels = ConnectionMode::ALL.map(ConnectionMode::label);
        let picked = crate::ui::chrome::setting_block(
            ui,
            "Connection mode",
            Some("Run locally, connect over Tailscale / LAN, or forward a port over SSH."),
            |ui| {
                segmented_control(
                    ui,
                    ("connection_mode", kind.slug()),
                    &labels,
                    ConnectionMode::ALL
                        .iter()
                        .position(|m| *m == mode)
                        .unwrap_or(0),
                    None,
                )
                .map(|i| ConnectionMode::ALL[i])
            },
        );
        if let Some(m) = picked {
            self.set_connection_mode(kind, m);
        }
        let mode = self.connection_mode(kind);
        match mode {
            ConnectionMode::ThisMachine => self.render_this_machine(ui, kind),
            ConnectionMode::Network => self.render_network_address(ui, kind),
            ConnectionMode::SshTunnel => {
                ui.label(
                    RichText::new(
                        "The server listens on 127.0.0.1 on another host; oxi forwards a local port to it over SSH.",
                    )
                    .size(FS_TINY)
                    .color(c_text_faint()),
                );
                setting_block(
                    ui,
                    "SSH host",
                    Some(
                        "Pick a host or type one. The remote runtime port is the server's port on that host.",
                    ),
                    |ui| self.render_ssh_host_fields(ui, kind),
                );
                setting_block(
                    ui,
                    "SSH credentials",
                    Some(
                        "SSH keys are tried first; a password is only needed without one. Kept in the OS keychain.",
                    ),
                    |ui| self.render_ssh_credentials_body(ui, kind),
                );
            }
        }
    }

    fn render_this_machine(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        let mut port = u32::from(local_port(self.conv.settings.provider(kind)));
        let default = u32::from(default_port(kind));
        if setting_number(
            ui,
            "Port",
            Some("The port the server listens on, on this computer."),
            &mut port,
            default,
            1..=65535,
        )
        .changed()
        {
            self.conv.settings.provider_mut(kind).base_url =
                base_url_for_local_port(kind, port as u16);
        }
        let url = self.conv.settings.provider(kind).effective_base_url();
        setting_row(ui, "Endpoint", None, |ui| {
            ui.label(
                RichText::new(&url)
                    .size(FS_SMALL)
                    .color(c_text_muted())
                    .monospace(),
            )
        });
        self.render_test_and_detect(ui, kind);
    }

    fn render_network_address(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        let hosts = self.host_suggestions(ui.ctx());
        let port = default_port(kind);
        let mut draft = self
            .conv
            .settings_page
            .connection
            .address_drafts
            .get(&kind)
            .cloned()
            .unwrap_or_else(|| self.conv.settings.provider(kind).base_url.clone());
        let mut chip = None;
        let mut normalize_now = false;
        setting_block(
            ui,
            "Server address",
            Some("IP or host name with its port, from your LAN or tailnet. A full URL works too."),
            |ui| {
                let resp = settings_text_field(
                    ui,
                    &mut draft,
                    &format!("100.121.160.28:{port} or my-mac-mini:{port}"),
                );
                if resp.changed() {
                    // Saved normalized at once; the field keeps the typed text until blur.
                    self.conv.settings.provider_mut(kind).base_url =
                        normalize_openai_base_url(&draft, port);
                }
                normalize_now = resp.lost_focus();
                let normalized = normalize_openai_base_url(&draft, port);
                if !normalized.is_empty() && normalized != draft.trim() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("\u{2192} {normalized}"))
                            .size(FS_TINY)
                            .color(c_text_muted())
                            .monospace(),
                    );
                }
                if let Some(warning) = self.conv.settings.provider(kind).base_url_warning() {
                    ui.add_space(4.0);
                    alert_banner(ui, warning, false);
                }
                chip = host_chips(ui, "Suggestions", &hosts);
            },
        );
        if let Some(h) = chip {
            draft = format!("http://{}:{port}/v1", h.host);
            normalize_now = true;
        }
        if normalize_now {
            draft = normalize_openai_base_url(&draft, port);
            self.conv.settings.provider_mut(kind).base_url = draft.clone();
        }
        self.conv
            .settings_page
            .connection
            .address_drafts
            .insert(kind, draft);

        let mut accept_invalid = self.conv.settings.provider(kind).allows_self_signed_tls();
        if setting_switch(
            ui,
            &mut accept_invalid,
            "Accept self-signed TLS certificates",
            Some("Only for a server you control on a trusted network."),
        )
        .changed()
        {
            self.conv.settings.provider_mut(kind).allow_self_signed_tls = Some(accept_invalid);
        }
        self.render_test_and_detect(ui, kind);
    }

    fn render_test_and_detect(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        let mut test = false;
        setting_row(
            ui,
            "Test & detect",
            Some("Checks the server, loads its models and looks for image generation."),
            |ui| {
                let loading = self
                    .conv
                    .settings_page
                    .connection
                    .probes
                    .get(&ProbeTarget::Provider(kind))
                    .is_some_and(|s| s.loading);
                if ui
                    .add_enabled(
                        !loading,
                        crate::ui::chrome::ghost_button_widget("Test & detect", false),
                    )
                    .clicked()
                {
                    test = true;
                }
            },
        );
        if test {
            // Normalize what was typed before testing it.
            let network = self.connection_mode(kind) == ConnectionMode::Network;
            if network
                && let Some(draft) = self
                    .conv
                    .settings_page
                    .connection
                    .address_drafts
                    .get_mut(&kind)
            {
                *draft = normalize_openai_base_url(draft, default_port(kind));
                self.conv.settings.provider_mut(kind).base_url = draft.clone();
            }
            let cfg = self.conv.settings.provider(kind);
            let (url, key, tls) = (
                cfg.effective_base_url(),
                cfg.api_key.clone(),
                cfg.allows_self_signed_tls(),
            );
            self.spawn_server_probe(ui.ctx(), ProbeTarget::Provider(kind), url, key, tls);
        }
        self.render_probe_status(ui, ProbeTarget::Provider(kind));
        self.render_enable_image_gen_offer(ui, kind);
    }

    /// After a probe found image models: one click to send images there.
    fn render_enable_image_gen_offer(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        let Some(probe) = self
            .probe_result(ProbeTarget::Provider(kind))
            .filter(|p| p.has_images())
            .cloned()
        else {
            return;
        };
        ui.add_space(6.0);
        if image_gen_points_at(&self.conv.settings, &probe) {
            ui.label(
                RichText::new("/image and the generate_image tool use this server.")
                    .size(FS_TINY)
                    .color(c_text_muted()),
            );
            return;
        }
        let mut enable = false;
        ui.horizontal(|ui| {
            if primary_button(ui, "Enable image generation").clicked() {
                enable = true;
            }
            ui.add_space(6.0);
            if ghost_button(ui, "Image settings\u{2026}", false).clicked() {
                self.conv.settings_page.tab = super::super::state::SettingsTab::ImageGen;
            }
        });
        if enable {
            let provider_key = self.conv.settings.provider(kind).api_key.clone();
            let is_active = self.conv.settings.active_provider == kind;
            let ig = &mut self.conv.settings.image_gen;
            ig.enabled = true;
            if is_active {
                ig.target = ImageGenTarget::Auto;
            } else {
                ig.target = ImageGenTarget::DirectUrl;
                ig.base_url = probe.base_url.clone();
                if ig.api_key.is_empty() {
                    ig.api_key = provider_key;
                }
            }
            if !probe.image_models.iter().any(|m| m.id == ig.model)
                && let Some(first) = probe.image_models.first()
            {
                ig.model = first.id.clone();
                if let Some(steps) = first.default_steps {
                    ig.default_steps = steps;
                }
            }
            crate::ui::chrome::show_toast(
                ui.ctx(),
                format!(
                    "Image generation will use {} \u{2014} try /image in a chat.",
                    probe.base_url
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(kind: LlmProviderKind, base: &str) -> ProviderConfig {
        ProviderConfig {
            base_url: base.into(),
            ..ProviderConfig::new(kind)
        }
    }

    #[test]
    fn modes_follow_the_settings() {
        assert_eq!(
            derive_mode(&cfg(LlmProviderKind::LlamaCpp, "")),
            ConnectionMode::ThisMachine
        );
        assert_eq!(
            derive_mode(&cfg(LlmProviderKind::LlamaCpp, "http://127.0.0.1:9000/v1")),
            ConnectionMode::ThisMachine
        );
        assert_eq!(
            derive_mode(&cfg(
                LlmProviderKind::LlamaCpp,
                "http://100.121.160.28:8080/v1"
            )),
            ConnectionMode::Network
        );
        let mut ssh = cfg(LlmProviderKind::Ollama, "");
        ssh.location = ComputeLocation::RemoteSsh(SshConfig::default());
        assert_eq!(derive_mode(&ssh), ConnectionMode::SshTunnel);
    }

    #[test]
    fn ports() {
        assert_eq!(default_port(LlmProviderKind::LlamaCpp), 8080);
        assert_eq!(default_port(LlmProviderKind::Ollama), 11434);
        assert_eq!(default_port(LlmProviderKind::LmStudio), 1234);
        assert_eq!(local_port(&cfg(LlmProviderKind::LlamaCpp, "")), 8080);
        assert_eq!(
            local_port(&cfg(LlmProviderKind::LlamaCpp, "http://localhost:9001/v1")),
            9001
        );
        // A network address doesn't leak its port into "This machine".
        assert_eq!(
            local_port(&cfg(LlmProviderKind::Ollama, "http://mini:9999/v1")),
            11434
        );
        assert_eq!(base_url_for_local_port(LlmProviderKind::LlamaCpp, 8080), "");
        assert_eq!(
            base_url_for_local_port(LlmProviderKind::LlamaCpp, 8081),
            "http://localhost:8081/v1"
        );
        assert_eq!(url_port("http://[::1]:7000/v1"), Some(7000));
        assert_eq!(url_port("http://host/v1"), None);
    }

    #[test]
    fn image_gen_pointing_is_detected() {
        let mut s = crate::settings::AppSettings {
            active_provider: LlmProviderKind::LlamaCpp,
            ..Default::default()
        };
        s.provider_mut(LlmProviderKind::LlamaCpp).base_url = "http://100.121.160.28:8080/v1".into();
        let probe = ServerProbeResult {
            base_url: "http://100.121.160.28:8080/v1".into(),
            ..Default::default()
        };
        assert!(image_gen_points_at(&s, &probe));
        s.image_gen.enabled = false;
        assert!(!image_gen_points_at(&s, &probe));
        s.image_gen.enabled = true;
        s.active_provider = LlmProviderKind::OpenRouter;
        assert!(!image_gen_points_at(&s, &probe));
        s.image_gen.base_url = "100.121.160.28:8080".into();
        assert!(image_gen_points_at(&s, &probe));
    }
}
