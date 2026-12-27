//! Providers settings page: Waku-style grouped overview with instant master-detail drill-down.

use eframe::egui::{self, Align, Layout, RichText, Stroke, Ui};

use crate::agent::acp::cli_manage::{CliAuthState, CliProbeInfo};
use crate::settings::LlmProviderKind;
use crate::theme::*;
use crate::ui::chrome::{
    card_divider_color, card_frame, flat_button_icon, ghost_button, primary_button,
    settings_card_header, settings_section_title, toggle,
};

use super::super::OxiApp;
use super::provider_catalog::provider_blurb;
use super::provider_cli::{
    ProviderDot, ProviderRowSpec, paint_provider_badge, provider_display_name,
    render_provider_list_row,
};

const AUTOMATIC_PROVIDERS: &[LlmProviderKind] =
    &[LlmProviderKind::Router, LlmProviderKind::Orchestrator];

const LOCAL_PROVIDERS: &[LlmProviderKind] = &[
    LlmProviderKind::LocalHf,
    LlmProviderKind::RemoteHf,
    LlmProviderKind::Ollama,
    LlmProviderKind::LmStudio,
    LlmProviderKind::LlamaCpp,
];

const HOSTED_PROVIDERS: &[LlmProviderKind] = &[
    LlmProviderKind::GptCodex,
    LlmProviderKind::OpenAi,
    LlmProviderKind::OpenRouter,
    LlmProviderKind::CustomAnthropic,
    LlmProviderKind::AzureOpenAi,
    LlmProviderKind::OpenCodeGo,
    LlmProviderKind::MetaMuse,
];

/// The model worth naming next to the provider in use: none for Auto/Orchestrator (they pick
/// per turn) or when nothing is chosen yet.
fn in_use_model(kind: LlmProviderKind, model_id: &str) -> Option<&str> {
    let model = model_id.trim();
    (!kind.is_pseudo() && !model.is_empty()).then_some(model)
}

#[derive(Clone, Default)]
struct ProviderOverviewSnapshot {
    configured: Vec<LlmProviderKind>,
    available: Vec<LlmProviderKind>,
    codex_oauth_signed_in: bool,
}

impl OxiApp {
    pub(super) fn render_settings_providers_panel(&mut self, ui: &mut Ui) {
        if self.conv.settings_page.provider_detail_open {
            self.render_provider_detail_page(ui);
        } else {
            self.render_providers_overview_page(ui);
        }
    }

    fn render_providers_overview_page(&mut self, ui: &mut Ui) {
        settings_section_title(
            ui,
            "Providers",
            Some(
                "Coding agents, local runtimes, and hosted APIs. Click any provider to configure, sign in, or make it active.",
            ),
        );

        let overview = self.cached_provider_overview(ui.ctx());

        self.render_in_use_card(ui);
        self.render_coding_agents_card(ui);

        self.render_provider_group_card(
            ui,
            "Hosted APIs",
            "Direct cloud providers using your own API keys or ChatGPT OAuth.",
            HOSTED_PROVIDERS,
            &overview,
        );

        self.render_provider_group_card(
            ui,
            "Local / self-hosted",
            "Run open models on this computer, on your LAN, or over SSH without API keys.",
            LOCAL_PROVIDERS,
            &overview,
        );

        self.render_provider_group_card(
            ui,
            "Automatic",
            "Route turns automatically or coordinate parallel worker agents across your ready providers.",
            AUTOMATIC_PROVIDERS,
            &overview,
        );
    }

    /// One line on top of the page: which provider new chats use, its model, and a missing
    /// key with the fix one click away. The lists below are long; this answers
    /// "what am I using?" without reading them.
    fn render_in_use_card(&mut self, ui: &mut Ui) {
        let kind = self.conv.settings.active_provider;
        let model = in_use_model(kind, &self.conv.settings.provider(kind).model_id);
        let ready = self.active_provider_ready();
        let mut open = false;
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new("New chats use")
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                );
                ui.label(strong_rich(
                    provider_display_name(kind),
                    FS_SMALL,
                    c_text_strong(),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let button = if ready {
                        ghost_button(ui, "Change", false)
                            .on_hover_text("Change the model or connection new chats use")
                    } else {
                        primary_button(ui, "Add key")
                    };
                    open = button.clicked();
                    // Only the missing key is certain here; an agent's install and sign-in
                    // show on its own row below.
                    if !ready {
                        ui.label(
                            RichText::new("Needs an API key")
                                .size(FS_SMALL)
                                .color(c_warning_fg()),
                        );
                    }
                    if let Some(model) = model {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(model)
                                        .size(FS_SMALL)
                                        .monospace()
                                        .color(c_text_muted()),
                                )
                                .truncate(),
                            )
                            .on_hover_text("Model new chats start with");
                        });
                    }
                });
            });
        });
        if open {
            self.conv.settings_page.provider_tab = kind;
            self.conv.settings_page.provider_detail_open = true;
        }
    }

    fn render_provider_group_card(
        &mut self,
        ui: &mut Ui,
        title: &str,
        help: &str,
        kinds: &[LlmProviderKind],
        overview: &ProviderOverviewSnapshot,
    ) {
        let active = self.conv.settings.active_provider;
        let mut clicked: Option<LlmProviderKind> = None;
        let mut toggled: Option<(LlmProviderKind, bool)> = None;

        card_frame().show(ui, |ui| {
            settings_card_header(ui, title, Some(help));

            for &kind in kinds {
                let y = ui.cursor().top();
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    y,
                    Stroke::new(1.0, card_divider_color()),
                );

                let available = overview.available.contains(&kind);
                let enabled = self.conv.settings.is_provider_enabled(kind);
                let dot = if !available || !(kind.is_pseudo() || enabled) {
                    ProviderDot::Muted
                } else if self.key_rejected(kind) {
                    ProviderDot::Warning
                } else {
                    ProviderDot::Ready
                };
                let subline = self.non_cli_provider_subline(kind, available, overview);
                let toggle_enabled = if kind.is_pseudo() {
                    None
                } else {
                    (available || !enabled).then_some(enabled)
                };

                let outcome = render_provider_list_row(
                    ui,
                    ProviderRowSpec {
                        kind,
                        title: provider_display_name(kind),
                        version: None,
                        subline,
                        busy_status: None,
                        dot,
                        active: kind == active,
                        badge_active: available,
                        toggle_enabled,
                    },
                );
                if outcome.clicked {
                    clicked = Some(kind);
                }
                if let Some(new_enabled) = outcome.toggled_enabled {
                    toggled = Some((kind, new_enabled));
                }
            }
        });

        if let Some(kind) = clicked {
            self.conv.settings_page.provider_tab = kind;
            self.conv.settings_page.provider_detail_open = true;
        }
        if let Some((kind, enabled)) = toggled {
            self.conv.settings.set_provider_enabled(kind, enabled);
        }
    }

    fn render_provider_detail_page(&mut self, ui: &mut Ui) {
        let provider = self.conv.settings_page.provider_tab;
        let active = self.conv.settings.active_provider;
        let overview = self.cached_provider_overview(ui.ctx());

        // ── Back to Providers overview ──
        // The button's own padding would push its label right of the page's edge, so it starts
        // that much further left.
        let mut back_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("provider_detail_back")
                .max_rect(
                    ui.available_rect_before_wrap()
                        .translate(egui::vec2(-8.0, 0.0)),
                ),
        );
        let back = flat_button_icon(
            &mut back_ui,
            ICON_CHEVRON_LEFT,
            "Providers",
            FS_SMALL,
            egui::vec2(104.0, CONTROL_HEIGHT),
            c_text_muted(),
        )
        .on_hover_text("Back to all providers (Esc)");
        if back.clicked() {
            self.conv.settings_page.provider_detail_open = false;
        }
        ui.add_space(back.rect.height());
        ui.add_space(6.0);

        // ── Provider hero header (badge + title + version + blurb, Active/Make active + toggle) ──
        let cli_probe = provider
            .is_acp()
            .then(|| {
                if let Some(host) = self.remote_settings_host() {
                    self.remote
                        .settings
                        .get(host)
                        .and_then(|c| c.cli_probes.get(&provider))
                        .cloned()
                } else {
                    self.conv
                        .settings_page
                        .cli_agents
                        .probes
                        .get(&provider)
                        .cloned()
                }
            })
            .flatten();
        let enabled = self.conv.settings.is_provider_enabled(provider);
        let available = if provider.is_acp() {
            cli_probe.as_ref().is_some_and(CliProbeInfo::installed)
                || overview.available.contains(&provider)
        } else {
            overview.available.contains(&provider)
        };
        let dot = if !available || (!provider.is_pseudo() && !enabled) {
            ProviderDot::Muted
        } else if matches!(
            cli_probe.as_ref().map(|p| &p.auth),
            Some(CliAuthState::SignedOut)
        ) || self.key_rejected(provider)
        {
            ProviderDot::Warning
        } else {
            ProviderDot::Ready
        };

        let header_full = ui.available_rect_before_wrap();
        let top = ui.cursor().top();
        let mut make_active_clicked = false;
        let mut toggled_enabled: Option<bool> = None;

        let mut right_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("provider_detail_actions", provider.slug()))
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(header_full.left(), top),
                    egui::pos2(header_full.right(), top + 42.0),
                ))
                .layout(Layout::right_to_left(Align::Center)),
        );
        right_ui.set_min_height(36.0);
        right_ui.spacing_mut().item_spacing.x = 10.0;
        if !provider.is_pseudo() && (available || !enabled) {
            let mut on = enabled;
            if toggle(&mut right_ui, &mut on, "")
                .on_hover_text(if on {
                    "Shown in the composer picker. Turn off to hide it."
                } else {
                    "Hidden from the composer picker. Turn on to show it."
                })
                .changed()
            {
                toggled_enabled = Some(on);
            }
            right_ui.label(
                RichText::new(if on { "In picker" } else { "Hidden" })
                    .size(FS_TINY)
                    .color(if on { c_text_muted() } else { c_text_faint() }),
            );
        }
        if active == provider {
            super::layout::active_pill(&mut right_ui, "Active");
        } else if primary_button(&mut right_ui, "Make active")
            .on_hover_text("Use this provider for new chats")
            .clicked()
        {
            make_active_clicked = true;
        }
        let right_rect = right_ui.min_rect();
        let left_max_x = (right_rect.left() - 16.0).max(header_full.left() + 140.0);

        let mut left_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("provider_detail_title", provider.slug()))
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(header_full.left(), top),
                    egui::pos2(left_max_x, top + 140.0),
                ))
                .layout(Layout::left_to_right(Align::Min)),
        );
        left_ui.spacing_mut().item_spacing.x = 12.0;
        let (badge_rect, _) =
            left_ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
        paint_provider_badge(&left_ui, badge_rect, provider, available, dot, c_bg_main());
        left_ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(strong_rich(
                    provider_display_name(provider),
                    FS_H1,
                    c_text_strong(),
                ));
                if let Some(version) = cli_probe.as_ref().and_then(|p| p.version.as_deref()) {
                    ui.label(
                        RichText::new(format!("v{version}"))
                            .size(FS_SMALL)
                            .monospace()
                            .color(c_text_muted()),
                    );
                }
            });
            ui.add(
                egui::Label::new(
                    RichText::new(provider_blurb(provider))
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                )
                .wrap()
                .selectable(false),
            );
        });
        let left_rect = left_ui.min_rect();
        let bottom = left_rect.bottom().max(right_rect.bottom()) + 16.0;
        ui.advance_cursor_after_rect(egui::Rect::from_min_max(
            header_full.min,
            egui::pos2(header_full.right(), bottom),
        ));

        if make_active_clicked {
            self.conv.settings.active_provider = provider;
            if !provider.is_pseudo() && !self.conv.settings.is_provider_enabled(provider) {
                self.conv.settings.set_provider_enabled(provider, true);
            }
        }
        if let Some(on) = toggled_enabled {
            self.conv.settings.set_provider_enabled(provider, on);
        }

        // ── Provider-specific cards (immediately in view at the top!) ──
        if provider == LlmProviderKind::Router {
            self.render_router_settings(ui);
            return;
        }
        if provider == LlmProviderKind::Orchestrator {
            self.render_orchestrator_settings(ui);
            return;
        }
        if provider.is_acp() {
            if let Some(host) = self.remote_settings_host().map(str::to_string) {
                let name = self.conv.servers.display_name(&host);
                let slug = provider.slug();
                let meta_entry = self
                    .remote_settings_meta()
                    .and_then(|m| m["providers"].as_array())
                    .and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(slug)))
                    .cloned();
                let configured = meta_entry
                    .as_ref()
                    .and_then(|p| p["configured"].as_bool())
                    .unwrap_or(false);
                let probe = self
                    .remote
                    .settings
                    .get(&host)
                    .and_then(|c| c.cli_probes.get(&provider))
                    .cloned();
                let probing = self
                    .remote
                    .settings
                    .get(&host)
                    .is_some_and(|c| c.cli_probing);
                let mut trigger_refresh = false;
                let mut trigger_sign_in = false;
                let mut trigger_install = false;
                let cli_message = self
                    .remote
                    .admin
                    .hosts
                    .get(&host)
                    .and_then(|a| a.cli_message.clone());
                let job_running = self.remote.admin.terminal_job.is_some();
                crate::ui::chrome::settings_section(
                    ui,
                    "Agent CLI on server",
                    Some(&format!(
                        "Runs on {name}. Install, update, or sign in directly on that host if needed."
                    )),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            match probe.as_ref() {
                                Some(p) if p.installed() => {
                                    match &p.auth {
                                        CliAuthState::SignedIn { detail, short } => {
                                            let lbl = if !detail.is_empty() {
                                                format!("Signed in \u{00b7} {detail}")
                                            } else if !short.is_empty() {
                                                format!("Signed in \u{00b7} {short}")
                                            } else {
                                                format!("Ready on {name}")
                                            };
                                            super::layout::success_pill(ui, &lbl);
                                        }
                                        CliAuthState::SignedOut => {
                                            super::layout::warning_pill(
                                                ui,
                                                &format!("Signed out on {name}"),
                                            );
                                        }
                                        CliAuthState::Unknown => {
                                            super::layout::success_pill(
                                                ui,
                                                &format!("Installed on {name}"),
                                            );
                                        }
                                    }
                                    if let Some(ver) = p.version.as_deref() {
                                        ui.label(
                                            RichText::new(format!("v{ver}"))
                                                .size(FS_TINY)
                                                .monospace()
                                                .color(c_text_muted()),
                                        );
                                    }
                                    if let Some(bin) = p.binary_path.as_deref() {
                                        ui.label(
                                            RichText::new(bin.to_string_lossy().as_ref())
                                                .size(FS_TINY)
                                                .monospace()
                                                .color(c_text_faint()),
                                        );
                                    }
                                }
                                Some(_) => {
                                    super::layout::inactive_pill(
                                        ui,
                                        &format!("Not installed on {name}"),
                                    );
                                }
                                None => {
                                    if configured {
                                        super::layout::success_pill(
                                            ui,
                                            &format!("Ready on {name}"),
                                        );
                                    } else {
                                        super::layout::inactive_pill(
                                            ui,
                                            &format!("Not configured on {name}"),
                                        );
                                    }
                                    if let Some(cmd) = meta_entry
                                        .as_ref()
                                        .and_then(|p| p["default_acp_command"].as_str())
                                    {
                                        ui.label(
                                            RichText::new(cmd)
                                                .size(FS_TINY)
                                                .monospace()
                                                .color(c_text_muted()),
                                        );
                                    }
                                }
                            }
                            if !probing && ghost_button(ui, "Refresh", false).clicked() {
                                trigger_refresh = true;
                            }
                        });
                        // Sign in or install right there, in a terminal on the server.
                        let installed = probe.as_ref().is_none_or(|p| p.installed());
                        let signed_out = matches!(
                            probe.as_ref().map(|p| &p.auth),
                            Some(CliAuthState::SignedOut)
                        );
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            if installed {
                                let label = if signed_out || probe.is_none() {
                                    "Sign in\u{2026}"
                                } else {
                                    "Re-authenticate\u{2026}"
                                };
                                let button = if signed_out {
                                    crate::ui::chrome::primary_button_widget(label)
                                } else {
                                    crate::ui::chrome::ghost_button_widget(label, false)
                                };
                                if ui
                                    .add_enabled(!job_running, button)
                                    .on_hover_text(format!(
                                        "Runs the CLI's sign-in on {name} in a terminal here"
                                    ))
                                    .clicked()
                                {
                                    trigger_sign_in = true;
                                }
                            }
                            if !installed || probe.is_none() {
                                let button = if installed {
                                    crate::ui::chrome::ghost_button_widget("Install\u{2026}", false)
                                } else {
                                    crate::ui::chrome::primary_button_widget("Install\u{2026}")
                                };
                                if ui
                                    .add_enabled(!job_running, button)
                                    .on_hover_text(format!(
                                        "Installs the CLI on {name} in a terminal here"
                                    ))
                                    .clicked()
                                {
                                    trigger_install = true;
                                }
                            }
                        });
                        if let Some(message) = &cli_message {
                            ui.add_space(4.0);
                            let (text, color) = match message {
                                Ok(t) => (t.as_str(), c_text_muted()),
                                Err(e) => (e.as_str(), c_error_fg()),
                            };
                            ui.label(RichText::new(text).size(FS_TINY).color(color));
                        }
                    },
                );
                if trigger_refresh {
                    self.remote_probe_cli_agents(&host);
                }
                if trigger_sign_in {
                    self.ensure_remote_connected(&host);
                    self.remote_cli_sign_in(ui.ctx(), &host, provider);
                }
                if trigger_install {
                    self.remote_cli_install(ui.ctx(), &host, provider);
                }
            } else {
                self.render_cli_agent_section(ui, provider);
            }
        }
        // The managed llama-server setup (downloads, runtime, SSH tunnel) runs on this
        // computer, so a remote server's Hugging Face providers are set up on that server.
        if self.is_remote_settings_scope()
            && matches!(
                provider,
                LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf
            )
        {
            let host = self
                .remote_settings_host()
                .map(|h| self.conv.servers.display_name(h))
                .unwrap_or_else(|| "this server".to_string());
            crate::ui::chrome::settings_section(
                ui,
                "Local Hugging Face runtime",
                Some(&format!(
                    "Downloading models and starting llama-server for Local HF is managed directly on {host}."
                )),
                |_| {},
            );
            return;
        }
        self.render_provider_config(ui, provider);

        if provider == LlmProviderKind::GptCodex {
            match self.remote_settings_host().map(str::to_string) {
                Some(host) => self.render_remote_codex_oauth_section(ui, &host),
                None => self.render_codex_oauth_section(ui),
            }
        }
    }

    fn non_cli_provider_subline(
        &self,
        kind: LlmProviderKind,
        available: bool,
        overview: &ProviderOverviewSnapshot,
    ) -> String {
        let cfg = self.conv.settings.provider(kind);
        let model_count = self
            .conv
            .fetched_models
            .get(&kind)
            .map(|f| f.models.len())
            .filter(|&n| n > 0);
        let count_part = model_count.map(|n| {
            if n == 1 {
                "1 model".to_owned()
            } else {
                format!("{n} models")
            }
        });

        match kind {
            LlmProviderKind::Router => {
                let strategy = self.conv.settings.provider(kind).model_id.trim();
                let strategy = if strategy.is_empty() {
                    "balanced"
                } else {
                    strategy
                };
                let ready = overview
                    .configured
                    .iter()
                    .filter(|k| !k.is_pseudo())
                    .count();
                if ready == 0 {
                    format!("{strategy}  \u{00b7}  Configure a provider first")
                } else if ready == 1 {
                    format!("{strategy}  \u{00b7}  1 ready provider")
                } else {
                    format!("{strategy}  \u{00b7}  {ready} ready providers")
                }
            }
            LlmProviderKind::Orchestrator => {
                let lead = self.conv.settings.orchestrator.lead_provider;
                let lead_name = provider_display_name(lead);
                if available {
                    format!("Lead: {lead_name}  \u{00b7}  Multi-agent workers")
                } else {
                    format!("Lead: {lead_name} (not configured)")
                }
            }
            LlmProviderKind::LocalHf => {
                let port = self.conv.settings.local_hf.runtime_port;
                if available {
                    let mut parts = vec![format!("127.0.0.1:{port}")];
                    if !cfg.model_id.trim().is_empty() && cfg.model_id != kind.default_model_id() {
                        parts.push(cfg.model_id.clone());
                    }
                    if let Some(c) = count_part {
                        parts.push(c);
                    }
                    parts.join("  \u{00b7}  ")
                } else {
                    format!("Not configured  \u{00b7}  Local llama-server on port {port}")
                }
            }
            LlmProviderKind::RemoteHf => {
                if let Some(ssh) = cfg.ssh_config().filter(|s| !s.host.trim().is_empty()) {
                    let target = if ssh.user.trim().is_empty() {
                        ssh.host.clone()
                    } else {
                        format!("{}@{}", ssh.user, ssh.host)
                    };
                    format!("ssh {target}  \u{00b7}  port {}", ssh.remote_runtime_port)
                } else {
                    "Not configured  \u{00b7}  SSH llama-server".to_owned()
                }
            }
            LlmProviderKind::Ollama | LlmProviderKind::LmStudio | LlmProviderKind::LlamaCpp => {
                let endpoint =
                    if let Some(ssh) = cfg.ssh_config().filter(|s| !s.host.trim().is_empty()) {
                        format!("ssh {}:{}", ssh.host, ssh.remote_runtime_port)
                    } else {
                        cfg.effective_base_url()
                    };
                if available {
                    let mut parts = vec![endpoint];
                    if !cfg.model_id.trim().is_empty() {
                        parts.push(cfg.model_id.clone());
                    }
                    if let Some(c) = count_part {
                        parts.push(c);
                    }
                    parts.join("  \u{00b7}  ")
                } else {
                    format!("Not configured  \u{00b7}  {endpoint}")
                }
            }
            LlmProviderKind::GptCodex => {
                if overview.codex_oauth_signed_in {
                    let mut parts = vec!["Signed in with ChatGPT".to_owned()];
                    if !cfg.model_id.trim().is_empty() {
                        parts.push(cfg.model_id.clone());
                    }
                    if let Some(c) = count_part {
                        parts.push(c);
                    }
                    parts.join("  \u{00b7}  ")
                } else if available {
                    let mut parts = vec!["API key configured".to_owned()];
                    if !cfg.model_id.trim().is_empty() {
                        parts.push(cfg.model_id.clone());
                    }
                    if let Some(c) = count_part {
                        parts.push(c);
                    }
                    parts.join("  \u{00b7}  ")
                } else {
                    "Not signed in  \u{00b7}  ChatGPT OAuth or OpenAI API key".to_owned()
                }
            }
            LlmProviderKind::AzureOpenAi => {
                if available {
                    let mut parts = vec![compact_endpoint(&cfg.effective_base_url())];
                    if !cfg.model_id.trim().is_empty() {
                        parts.push(cfg.model_id.clone());
                    }
                    parts.join("  \u{00b7}  ")
                } else {
                    "Not configured  \u{00b7}  Azure deployment endpoint & key".to_owned()
                }
            }
            _ => {
                let endpoint = compact_endpoint(&cfg.effective_base_url());
                if available {
                    let mut parts = vec![endpoint];
                    if !cfg.model_id.trim().is_empty() {
                        parts.push(cfg.model_id.clone());
                    }
                    if let Some(c) = count_part {
                        parts.push(c);
                    }
                    parts.join("  \u{00b7}  ")
                } else {
                    format!("No API key  \u{00b7}  {endpoint}")
                }
            }
        }
    }

    /// Cache discovery on a worker, including keychain access and login-shell PATH lookup.
    /// Key by provider config so edits/session switches cannot reuse another config's result.
    pub(in crate::app) fn cached_configured_providers(
        &self,
        ctx: &egui::Context,
    ) -> Vec<LlmProviderKind> {
        self.cached_provider_overview(ctx).configured
    }

    /// Like [`Self::cached_configured_providers`], but `None` until the first discovery for
    /// the current settings has finished (an empty list then means "none found").
    pub(in crate::app) fn configured_providers_if_known(
        &self,
        ctx: &egui::Context,
    ) -> Option<Vec<LlmProviderKind>> {
        let (snapshot, known) = self.cached_provider_overview_known(ctx);
        known.then_some(snapshot.configured)
    }

    fn cached_provider_overview(&self, ctx: &egui::Context) -> ProviderOverviewSnapshot {
        self.cached_provider_overview_known(ctx).0
    }

    fn cached_provider_overview_known(
        &self,
        ctx: &egui::Context,
    ) -> (ProviderOverviewSnapshot, bool) {
        if let Some(host) = self.active_remote_host() {
            let mut snap = ProviderOverviewSnapshot::default();
            if let Some(cache) = self.remote.settings.get(host)
                && cache.status == super::super::remote::RemoteSettingsStatus::Ready
                && let Some(arr) = cache.meta["providers"].as_array()
            {
                let eff = if self.conv.settings_page.swapped {
                    &self.conv.settings
                } else {
                    &cache.current
                };
                snap.codex_oauth_signed_in = cache.meta["codex_oauth_signed_in"]
                    .as_bool()
                    .unwrap_or(false);
                for item in arr {
                    let Some(slug) = item["id"].as_str() else {
                        continue;
                    };
                    let Some(kind) = LlmProviderKind::ALL.into_iter().find(|k| k.slug() == slug)
                    else {
                        continue;
                    };
                    if item["configured"].as_bool() == Some(true) {
                        snap.available.push(kind);
                        if eff.is_provider_enabled(kind) {
                            snap.configured.push(kind);
                        }
                    }
                }
                return (snap, true);
            }
            return (snap, false);
        }
        use std::hash::{Hash, Hasher};
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        #[derive(Default)]
        struct Discovery {
            result: Option<(Instant, ProviderOverviewSnapshot)>,
            running: bool,
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        // Hash only discovery inputs; cached model catalogs can be large, and secrets
        // deliberately skip serde. No filesystem/keychain work happens on this thread.
        for (kind, config) in &self.conv.settings.providers {
            kind.hash(&mut hash);
            config.api_key.hash(&mut hash);
            config.acp_command.hash(&mut hash);
            config.base_url.hash(&mut hash);
            config.model_id.hash(&mut hash);
            config.ssh_config().map(|ssh| &ssh.host).hash(&mut hash);
        }
        self.conv.settings.disabled_providers.hash(&mut hash);
        self.conv
            .settings
            .orchestrator
            .lead_provider
            .hash(&mut hash);
        let id = egui::Id::new(("settings_configured_providers", hash.finish()));
        let cache = ctx.data_mut(|data| {
            data.get_temp_mut_or_default::<Arc<Mutex<Discovery>>>(id)
                .clone()
        });
        let mut discovery = cache.lock().unwrap_or_else(|e| e.into_inner());
        let known = discovery.result.is_some();
        let snapshot = discovery
            .result
            .as_ref()
            .map(|(_, snap)| snap.clone())
            .unwrap_or_default();
        // Poll every 2 s only while an OAuth or CLI install/login flow is actively running on
        // the Providers tab. Otherwise refresh when the window regains focus (e.g. after running
        // `claude login` in a terminal) or when stale on a user-driven frame — never wake an
        // idle app on a timer.
        let on_providers_tab = self.conv.settings_page.open
            && self.conv.settings_page.tab == crate::app::state::SettingsTab::Providers;
        let active_auth_flow = on_providers_tab
            && (self.conv.settings_page.oauth_busy
                || !self.conv.settings_page.cli_agents.busy.is_empty()
                || self.conv.settings_page.cli_agents.probing);
        let focus_regained = on_providers_tab
            && ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::WindowFocused(true)))
            });
        let every = if active_auth_flow {
            Duration::from_secs(2)
        } else {
            Duration::from_secs(60)
        };
        if !discovery.running
            && (focus_regained
                || discovery
                    .result
                    .as_ref()
                    .is_none_or(|(at, _)| at.elapsed() >= every))
        {
            discovery.running = true;
            let settings = self.conv.settings.clone();
            let ctx = ctx.clone();
            let cache = cache.clone();
            std::thread::spawn(move || {
                let oauth = crate::oauth::load_oauth_store();
                let snap = ProviderOverviewSnapshot {
                    configured: settings.configured_provider_kinds(&oauth),
                    available: settings.available_provider_kinds(&oauth),
                    codex_oauth_signed_in: oauth.openai_codex.is_some(),
                };
                let mut discovery = cache.lock().unwrap_or_else(|e| e.into_inner());
                discovery.result = Some((Instant::now(), snap));
                discovery.running = false;
                ctx.request_repaint();
            });
        }
        if active_auth_flow {
            ctx.request_repaint_after(every);
        }
        (snapshot, known)
    }
}

fn compact_endpoint(url: &str) -> String {
    url.trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_use_model_names_only_a_chosen_model() {
        assert_eq!(
            in_use_model(LlmProviderKind::OpenRouter, " some/model "),
            Some("some/model")
        );
        assert_eq!(in_use_model(LlmProviderKind::OpenRouter, "  "), None);
        assert_eq!(in_use_model(LlmProviderKind::Router, "some/model"), None);
    }
}
