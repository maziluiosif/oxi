//! Waku-style "Coding agents" overview card plus per-agent CLI update and sign-in/sign-out flows.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, RichText, Sense, Stroke, Ui,
};

use crate::agent::acp::cli_manage::{
    self, CODING_AGENTS, CliAuthState, CliProbeInfo, expected_binary, install_command,
    install_hint, supports_cli_login,
};
use crate::app::task_runner::spawn_async_task;
use crate::settings::LlmProviderKind;
use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, card_divider_color, card_frame, ghost_button, ghost_button_widget, icon_button,
    keyboard_focus_ring, primary_button_widget, setting_row, setting_switch, settings_section,
    toggle,
};

use super::super::OxiApp;
use super::layout::{active_pill, inactive_pill};

/// Background probe, update, and auth state for external coding-agent CLIs.
#[derive(Default)]
pub(crate) struct CliAgentsState {
    pub probes: HashMap<LlmProviderKind, CliProbeInfo>,
    pub checked_at: Option<Instant>,
    pub probing: bool,
    pub busy: HashMap<LlmProviderKind, CliAgentBusy>,
    pub notices: HashMap<LlmProviderKind, CliAgentNotice>,
    pub rxs: Vec<std::sync::mpsc::Receiver<CliAgentMsg>>,
}

pub(crate) struct CliAgentBusy {
    pub kind: CliBusyKind,
    pub status: String,
    pub login_url: Option<String>,
    pub cancel: Option<Arc<AtomicBool>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CliBusyKind {
    Updating,
    SigningIn,
    SigningOut,
}

#[derive(Clone, Debug)]
pub(crate) struct CliAgentNotice {
    pub text: String,
    pub is_error: bool,
}

pub(crate) enum CliAgentMsg {
    ProbedAll(Vec<CliProbeInfo>),
    LoginUrl {
        kind: LlmProviderKind,
        url: String,
    },
    ActionDone {
        kind: LlmProviderKind,
        probe: CliProbeInfo,
        result: Result<String, String>,
        recycle_idle: bool,
    },
}

impl OxiApp {
    /// Trigger an initial background CLI probe the first time Settings → Providers opens.
    pub(super) fn ensure_cli_agents_probed(&mut self, ctx: &egui::Context) {
        if self.conv.settings_page.cli_agents.checked_at.is_none()
            && !self.conv.settings_page.cli_agents.probing
        {
            self.spawn_cli_agents_probe(ctx);
        }
    }

    /// Re-probe every coding-agent CLI (binary path, version, login state) off the UI thread.
    pub(crate) fn spawn_cli_agents_probe(&mut self, ctx: &egui::Context) {
        if self.conv.settings_page.cli_agents.probing {
            return;
        }
        self.conv.settings_page.cli_agents.probing = true;
        let configs: Vec<_> = CODING_AGENTS
            .iter()
            .map(|&kind| (kind, self.conv.settings.provider(kind).clone()))
            .collect();
        let (tx, rx) = std::sync::mpsc::channel();
        self.conv.settings_page.cli_agents.rxs.push(rx);
        let ctx = ctx.clone();
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        spawn_async_task(
            move |_err| {
                let _ = err_tx.send(CliAgentMsg::ProbedAll(Vec::new()));
                err_ctx.request_repaint();
            },
            move |rt| {
                let results = rt.block_on(cli_manage::probe_all_agents(configs));
                let _ = tx.send(CliAgentMsg::ProbedAll(results));
                ctx.request_repaint();
            },
        );
    }

    /// Run the detected CLI updater (`claude update`, `brew upgrade --cask codex`, etc.).
    pub(super) fn spawn_cli_agent_update(&mut self, ctx: &egui::Context, kind: LlmProviderKind) {
        if self.conv.settings_page.cli_agents.busy.contains_key(&kind) {
            return;
        }
        let previous = self
            .conv
            .settings_page
            .cli_agents
            .probes
            .get(&kind)
            .cloned();
        let status = previous
            .as_ref()
            .and_then(|p| p.update_method.as_ref())
            .map(|m| format!("Running `{}`\u{2026}", m.command_hint()))
            .unwrap_or_else(|| "Updating\u{2026}".to_owned());
        self.conv.settings_page.cli_agents.busy.insert(
            kind,
            CliAgentBusy {
                kind: CliBusyKind::Updating,
                status,
                login_url: None,
                cancel: None,
            },
        );
        self.conv.settings_page.cli_agents.notices.remove(&kind);

        let cfg = self.conv.settings.provider(kind).clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.conv.settings_page.cli_agents.rxs.push(rx);
        let ctx = ctx.clone();
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        let fallback_probe = previous.clone();
        spawn_async_task(
            move |err| {
                let probe = fallback_probe.unwrap_or_else(|| empty_probe(kind));
                let _ = err_tx.send(CliAgentMsg::ActionDone {
                    kind,
                    probe,
                    result: Err(err),
                    recycle_idle: false,
                });
                err_ctx.request_repaint();
            },
            move |rt| {
                let (result, probe) =
                    rt.block_on(cli_manage::update_agent_cli(kind, &cfg, previous.as_ref()));
                let recycle_idle = result.is_ok();
                let _ = tx.send(CliAgentMsg::ActionDone {
                    kind,
                    probe,
                    result,
                    recycle_idle,
                });
                ctx.request_repaint();
            },
        );
    }

    /// Launch the CLI's browser sign-in flow (`claude auth login` / `codex login`).
    pub(super) fn spawn_cli_agent_login(&mut self, ctx: &egui::Context, kind: LlmProviderKind) {
        if self.conv.settings_page.cli_agents.busy.contains_key(&kind) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.conv.settings_page.cli_agents.busy.insert(
            kind,
            CliAgentBusy {
                kind: CliBusyKind::SigningIn,
                status: "Waiting for browser sign-in\u{2026}".to_owned(),
                login_url: None,
                cancel: Some(cancel.clone()),
            },
        );
        self.conv.settings_page.cli_agents.notices.remove(&kind);

        let cfg = self.conv.settings.provider(kind).clone();
        let fallback_probe = self
            .conv
            .settings_page
            .cli_agents
            .probes
            .get(&kind)
            .cloned();
        let (tx, rx) = std::sync::mpsc::channel();
        self.conv.settings_page.cli_agents.rxs.push(rx);
        let ctx = ctx.clone();
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        spawn_async_task(
            move |err| {
                let probe = fallback_probe.unwrap_or_else(|| empty_probe(kind));
                let _ = err_tx.send(CliAgentMsg::ActionDone {
                    kind,
                    probe,
                    result: Err(err),
                    recycle_idle: false,
                });
                err_ctx.request_repaint();
            },
            move |rt| {
                let url_tx = tx.clone();
                let url_ctx = ctx.clone();
                let (result, probe) = rt.block_on(cli_manage::login_agent_cli(
                    kind,
                    &cfg,
                    cancel,
                    move |url| {
                        let _ = url_tx.send(CliAgentMsg::LoginUrl { kind, url });
                        url_ctx.request_repaint();
                    },
                ));
                let recycle_idle = result.is_ok();
                let _ = tx.send(CliAgentMsg::ActionDone {
                    kind,
                    probe,
                    result,
                    recycle_idle,
                });
                ctx.request_repaint();
            },
        );
    }

    pub(super) fn cancel_cli_agent_login(&mut self, kind: LlmProviderKind) {
        if let Some(busy) = self.conv.settings_page.cli_agents.busy.get_mut(&kind) {
            if let Some(cancel) = &busy.cancel {
                cancel.store(true, Ordering::SeqCst);
            }
            busy.status = "Cancelling\u{2026}".to_owned();
        }
    }

    /// Sign out of the external CLI (`claude auth logout` / `codex logout`).
    pub(super) fn spawn_cli_agent_logout(&mut self, ctx: &egui::Context, kind: LlmProviderKind) {
        if self.conv.settings_page.cli_agents.busy.contains_key(&kind) {
            return;
        }
        self.conv.settings_page.cli_agents.busy.insert(
            kind,
            CliAgentBusy {
                kind: CliBusyKind::SigningOut,
                status: "Signing out\u{2026}".to_owned(),
                login_url: None,
                cancel: None,
            },
        );
        self.conv.settings_page.cli_agents.notices.remove(&kind);

        let cfg = self.conv.settings.provider(kind).clone();
        let fallback_probe = self
            .conv
            .settings_page
            .cli_agents
            .probes
            .get(&kind)
            .cloned();
        let (tx, rx) = std::sync::mpsc::channel();
        self.conv.settings_page.cli_agents.rxs.push(rx);
        let ctx = ctx.clone();
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        spawn_async_task(
            move |err| {
                let probe = fallback_probe.unwrap_or_else(|| empty_probe(kind));
                let _ = err_tx.send(CliAgentMsg::ActionDone {
                    kind,
                    probe,
                    result: Err(err),
                    recycle_idle: false,
                });
                err_ctx.request_repaint();
            },
            move |rt| {
                let (result, probe) = rt.block_on(cli_manage::logout_agent_cli(kind, &cfg));
                let recycle_idle = result.is_ok();
                let _ = tx.send(CliAgentMsg::ActionDone {
                    kind,
                    probe,
                    result,
                    recycle_idle,
                });
                ctx.request_repaint();
            },
        );
    }

    /// Drain CLI probe/update/login results each frame. Mirrors [`Self::drain_models`].
    pub(crate) fn drain_cli_agents(&mut self, ctx: &egui::Context) {
        if self.conv.settings_page.cli_agents.rxs.is_empty() {
            return;
        }
        let mut repainted = false;
        let mut recycle_kinds: Vec<LlmProviderKind> = Vec::new();
        let mut pending = Vec::with_capacity(self.conv.settings_page.cli_agents.rxs.len());
        let rxs = std::mem::take(&mut self.conv.settings_page.cli_agents.rxs);
        for rx in rxs {
            let mut keep_rx = true;
            loop {
                match rx.try_recv() {
                    Ok(CliAgentMsg::ProbedAll(infos)) => {
                        let state = &mut self.conv.settings_page.cli_agents;
                        state.probing = false;
                        state.checked_at = Some(Instant::now());
                        for info in infos {
                            state.probes.insert(info.kind, info);
                        }
                        repainted = true;
                    }
                    Ok(CliAgentMsg::LoginUrl { kind, url }) => {
                        if let Some(busy) = self.conv.settings_page.cli_agents.busy.get_mut(&kind) {
                            busy.login_url = Some(url);
                        }
                        repainted = true;
                    }
                    Ok(CliAgentMsg::ActionDone {
                        kind,
                        probe,
                        result,
                        recycle_idle,
                    }) => {
                        let state = &mut self.conv.settings_page.cli_agents;
                        state.busy.remove(&kind);
                        state.probes.insert(kind, probe);
                        state.checked_at = Some(Instant::now());
                        let notice = match result {
                            Ok(text) => CliAgentNotice {
                                text,
                                is_error: false,
                            },
                            Err(text) => CliAgentNotice {
                                text,
                                is_error: true,
                            },
                        };
                        state.notices.insert(kind, notice);
                        if recycle_idle {
                            recycle_kinds.push(kind);
                        }
                        repainted = true;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        keep_rx = false;
                        break;
                    }
                }
            }
            if keep_rx {
                pending.push(rx);
            }
        }
        self.conv.settings_page.cli_agents.rxs = pending;
        for kind in recycle_kinds {
            self.acp.recycle_idle_for_provider(kind);
            // Refresh models when the updated/re-authenticated provider is active or had models/errors.
            let should_refetch = self.conv.settings.active_provider == kind
                || self
                    .conv
                    .fetched_models
                    .get(&kind)
                    .is_some_and(|f| !f.models.is_empty() || f.error.is_some());
            if should_refetch {
                if let Some(entry) = self.conv.fetched_models.get_mut(&kind) {
                    entry.error = None;
                }
                self.spawn_model_fetch(ctx, kind);
            }
        }
        if repainted {
            ctx.request_repaint();
        }
    }

    /// Waku-inspired "Coding agents" overview card in Settings → Providers.
    pub(super) fn render_coding_agents_card(&mut self, ui: &mut Ui) {
        let remote_host = self.remote_settings_host().map(str::to_string);
        if let Some(host) = remote_host.as_deref() {
            let should_probe = self.remote.settings.get(host).is_some_and(|c| {
                c.cli_checked_at.is_none() && !c.cli_probing && !c.cli_unsupported
            });
            if should_probe {
                self.remote_probe_cli_agents(host);
            }
        } else {
            self.ensure_cli_agents_probed(ui.ctx());
        }

        let checked_at = if let Some(host) = remote_host.as_deref() {
            self.remote
                .settings
                .get(host)
                .and_then(|c| c.cli_checked_at)
        } else {
            self.conv.settings_page.cli_agents.checked_at
        };
        let probing = if let Some(host) = remote_host.as_deref() {
            self.remote
                .settings
                .get(host)
                .is_some_and(|c| c.cli_probing)
        } else {
            self.conv.settings_page.cli_agents.probing
        };
        let remote_unsupported = remote_host.as_deref().is_some_and(|h| {
            self.remote
                .settings
                .get(h)
                .is_some_and(|c| c.cli_unsupported)
        });
        // Keep the relative timestamp ("Checked just now" → "Checked 1m ago") fresh while focused.
        if checked_at.is_some() && ui.ctx().input(|i| i.focused) {
            ui.ctx().request_repaint_after(Duration::from_secs(30));
        }

        let active = self.conv.settings.active_provider;

        let mut clicked_agent: Option<LlmProviderKind> = None;
        let mut toggled_agent: Option<(LlmProviderKind, bool)> = None;
        let mut refresh_clicked = false;

        card_frame().show(ui, |ui| {
            // ── Header: title + subtitle left, Refresh button + timestamp right ──
            let header_full = ui.available_rect_before_wrap();
            let top = ui.cursor().top();
            // While checking, the button itself says so.
            let checked_label = if probing {
                String::new()
            } else if let Some(at) = checked_at {
                format_checked_ago(at.elapsed())
            } else {
                String::new()
            };

            let mut right_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("coding_agents_header_right")
                    .max_rect(egui::Rect::from_min_max(
                        egui::pos2(header_full.left(), top),
                        egui::pos2(header_full.right(), top + 120.0),
                    ))
                    .layout(Layout::top_down(Align::Max)),
            );
            right_ui.spacing_mut().item_spacing.y = 4.0;
            let btn_resp = right_ui
                .horizontal(|ui| {
                    ui.add_enabled(
                        !probing && !remote_unsupported,
                        refresh_button_widget(probing),
                    )
                    .on_hover_text(
                        "Look again for installed coding agents, their versions and sign-in",
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                })
                .inner;
            if btn_resp.clicked() {
                refresh_clicked = true;
            }
            if !checked_label.is_empty() {
                right_ui.label(
                    RichText::new(&checked_label)
                        .size(FS_TINY)
                        .color(c_text_faint()),
                );
            }
            let right_rect = right_ui.min_rect();
            let left_max_x = (right_rect.left() - 16.0).max(header_full.left() + 120.0);

            let mut left_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("coding_agents_header_left")
                    .max_rect(egui::Rect::from_min_max(
                        egui::pos2(header_full.left(), top),
                        egui::pos2(left_max_x, top + 120.0),
                    ))
                    .layout(Layout::top_down(Align::Min)),
            );
            left_ui.spacing_mut().item_spacing.y = 3.0;
            let flash = left_ui.painter().add(egui::Shape::Noop);
            let title = left_ui.label(strong_rich("Coding agents", FS_H3, c_text_strong()));
            crate::ui::chrome::settings_reveal_flash(&left_ui, "Coding agents", title.rect, flash);
            let subtitle = if let Some(host) = remote_host.as_deref() {
                format!(
                    "oxi drives agent CLIs installed on {}. Click any agent to configure or make it active.",
                    self.conv.servers.display_name(host)
                )
            } else {
                "oxi drives agent CLIs installed on this computer. Click any agent to update or sign in, then refresh.".to_string()
            };
            left_ui.add(
                egui::Label::new(
                    RichText::new(subtitle)
                        .size(FS_TINY)
                        .color(c_text_muted()),
                )
                .wrap()
                .selectable(false),
            );
            let left_rect = left_ui.min_rect();
            let header_bottom = right_rect.bottom().max(left_rect.bottom()) + 10.0;
            ui.advance_cursor_after_rect(egui::Rect::from_min_max(
                header_full.min,
                egui::pos2(header_full.right(), header_bottom),
            ));

            // ── Agent rows ──
            for kind in CODING_AGENTS {
                let y = ui.cursor().top();
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    y,
                    Stroke::new(1.0, card_divider_color()),
                );

                let (probe, busy, remote_configured) = if let Some(host) = remote_host.as_deref() {
                    let cache = self.remote.settings.get(host);
                    let probe = cache.and_then(|c| c.cli_probes.get(&kind));
                    let configured = cache
                        .and_then(|c| c.meta["providers"].as_array())
                        .and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(kind.slug())))
                        .and_then(|p| p["configured"].as_bool())
                        .unwrap_or(false);
                    (probe, None, Some(configured))
                } else {
                    (
                        self.conv.settings_page.cli_agents.probes.get(&kind),
                        self.conv.settings_page.cli_agents.busy.get(&kind),
                        None,
                    )
                };
                let installed = match (probe, remote_configured) {
                    (Some(p), _) => p.installed(),
                    (None, Some(configured)) => configured,
                    (None, None) => false,
                };
                let enabled = self.conv.settings.is_provider_enabled(kind);
                let model_count = if remote_host.is_some() {
                    None
                } else {
                    self.conv
                        .fetched_models
                        .get(&kind)
                        .map(|f| f.models.len())
                        .filter(|&n| n > 0)
                };
                let dot = if !installed || !enabled {
                    ProviderDot::Muted
                } else if matches!(probe.map(|p| &p.auth), Some(CliAuthState::SignedOut)) {
                    ProviderDot::Warning
                } else {
                    ProviderDot::Ready
                };
                let subline = if remote_host.is_some() && probe.is_none() && !probing {
                    if installed {
                        "Configured on server".to_string()
                    } else {
                        "Not configured on server".to_string()
                    }
                } else {
                    format_agent_subline(kind, probe, model_count, probing && probe.is_none())
                };

                let row_outcome = render_provider_list_row(
                    ui,
                    ProviderRowSpec {
                        kind,
                        title: provider_display_name(kind),
                        version: probe.and_then(|p| p.version.as_deref()),
                        subline,
                        busy_status: busy.map(|b| b.status.as_str()),
                        dot,
                        active: kind == active,
                        badge_active: installed,
                        toggle_enabled: (installed || !enabled).then_some(enabled),
                    },
                );
                if row_outcome.clicked {
                    clicked_agent = Some(kind);
                }
                if let Some(new_enabled) = row_outcome.toggled_enabled {
                    toggled_agent = Some((kind, new_enabled));
                }
            }
        });

        // On a server, agents that need signing in get a one-click sign-in right here.
        let mut sign_in_agent: Option<LlmProviderKind> = None;
        if let Some(host) = remote_host.as_deref() {
            let signed_out: Vec<LlmProviderKind> = CODING_AGENTS
                .into_iter()
                .filter(|kind| {
                    self.conv.settings.is_provider_enabled(*kind)
                        && self
                            .remote
                            .settings
                            .get(host)
                            .and_then(|c| c.cli_probes.get(kind))
                            .is_some_and(|p| {
                                p.installed() && matches!(p.auth, CliAuthState::SignedOut)
                            })
                })
                .collect();
            let job_running = self.remote.admin.terminal_job.is_some();
            if !signed_out.is_empty() {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Signed out on {}:",
                            self.conv.servers.display_name(host)
                        ))
                        .size(FS_TINY)
                        .color(c_text_muted()),
                    );
                    for kind in signed_out {
                        let label = format!("Sign in to {}\u{2026}", provider_display_name(kind));
                        if ui
                            .add_enabled(!job_running, ghost_button_widget(&label, false))
                            .clicked()
                        {
                            sign_in_agent = Some(kind);
                        }
                    }
                });
            }
        }
        if let (Some(kind), Some(host)) = (sign_in_agent, remote_host.as_deref()) {
            self.remote_cli_sign_in(ui.ctx(), host, kind);
        }

        if refresh_clicked {
            if let Some(host) = remote_host {
                self.remote_probe_cli_agents(&host);
            } else {
                self.spawn_cli_agents_probe(ui.ctx());
            }
        }
        if let Some(kind) = clicked_agent {
            self.conv.settings_page.provider_tab = kind;
            self.conv.settings_page.provider_detail_open = true;
        }
        if let Some((kind, enabled)) = toggled_agent {
            self.conv.settings.set_provider_enabled(kind, enabled);
        }
    }

    /// Dedicated "CLI & account" section shown inside a selected coding agent's settings panel.
    pub(super) fn render_cli_agent_section(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        self.ensure_cli_agents_probed(ui.ctx());

        let probe = self
            .conv
            .settings_page
            .cli_agents
            .probes
            .get(&kind)
            .cloned();
        let busy_kind = self
            .conv
            .settings_page
            .cli_agents
            .busy
            .get(&kind)
            .map(|b| (b.kind, b.status.clone(), b.login_url.clone()));
        let notice = self
            .conv
            .settings_page
            .cli_agents
            .notices
            .get(&kind)
            .cloned();
        let probing = self.conv.settings_page.cli_agents.probing;

        let mut trigger_update = false;
        let mut trigger_refresh = false;
        let mut trigger_login = false;
        let mut trigger_cancel_login = false;
        let mut trigger_logout = false;
        let mut open_url: Option<String> = None;

        settings_section(ui, "CLI & account", None, |ui| {
            // ── Row 1: Installed version, binary path, Update button ──
            let installed = probe.as_ref().is_some_and(CliProbeInfo::installed);
            let version_label = match probe.as_ref().and_then(|p| p.version.as_deref()) {
                Some(v) => format!("{}  v{v}", provider_display_name(kind)),
                None if installed => format!("{} CLI", provider_display_name(kind)),
                None if probing => format!("Checking {}\u{2026}", provider_display_name(kind)),
                None => format!("{} not detected", provider_display_name(kind)),
            };
            let path_help = if let Some(path) = probe.as_ref().and_then(CliProbeInfo::display_path)
            {
                match probe.as_ref().and_then(|p| p.update_method.as_ref()) {
                    Some(method) => {
                        format!("{path}  \u{00b7}  Updates via `{}`", method.command_hint())
                    }
                    None => path,
                }
            } else {
                install_hint(kind).to_owned()
            };

            let update_method = probe.as_ref().and_then(|p| p.update_method.clone());
            let is_busy = busy_kind.is_some();
            let is_updating = busy_kind
                .as_ref()
                .is_some_and(|(k, _, _)| *k == CliBusyKind::Updating);

            let install_command = (!installed && !probing)
                .then(|| install_command(kind))
                .flatten();
            setting_row(ui, &version_label, Some(&path_help), |ui| {
                if icon_button(ui, ICON_REFRESH, 26.0, false)
                    .on_hover_text("Check again for the CLI, its version and sign-in")
                    .clicked()
                {
                    trigger_refresh = true;
                }
                if let Some(command) = install_command {
                    ui.add_space(6.0);
                    if crate::ui::chrome::ghost_button_icon(
                        ui,
                        ICON_COPY,
                        "Copy install command",
                        false,
                    )
                    .on_hover_text(format!(
                        "Copy `{command}`, run it in a terminal, then check again"
                    ))
                    .clicked()
                    {
                        ui.ctx().copy_text(command.to_owned());
                        crate::ui::chrome::show_toast(ui.ctx(), "Install command copied");
                    }
                }
                ui.add_space(6.0);
                if is_updating {
                    spinner(ui, 13.0, c_accent());
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Updating\u{2026}")
                            .size(FS_TINY)
                            .color(c_text_muted()),
                    );
                } else if let Some(method) = &update_method
                    && ui
                        .add_enabled(!is_busy, ghost_button_widget("Update CLI", false))
                        .on_hover_text(format!("Run `{}`", method.command_hint()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                {
                    trigger_update = true;
                }
            });

            // ── Row 2: CLI sign-in / sign-out (Claude Code & Codex CLI) ──
            if supports_cli_login(kind) {
                let auth = probe
                    .as_ref()
                    .map(|p| p.auth.clone())
                    .unwrap_or(CliAuthState::Unknown);
                let is_signing_in = busy_kind
                    .as_ref()
                    .is_some_and(|(k, _, _)| *k == CliBusyKind::SigningIn);
                let is_signing_out = busy_kind
                    .as_ref()
                    .is_some_and(|(k, _, _)| *k == CliBusyKind::SigningOut);

                let auth_help = if is_signing_in {
                    busy_kind
                        .as_ref()
                        .map(|(_, s, _)| s.as_str())
                        .unwrap_or("Waiting for browser sign-in\u{2026}")
                        .to_owned()
                } else if is_signing_out {
                    "Signing out\u{2026}".to_owned()
                } else if !installed {
                    format!("Install `{}` first to sign in.", expected_binary(kind))
                } else {
                    match &auth {
                        CliAuthState::SignedIn { detail, .. } => detail.clone(),
                        CliAuthState::SignedOut => {
                            "Not signed in. Sign in opens your browser via the CLI.".to_owned()
                        }
                        CliAuthState::Unknown => {
                            "Opens your browser via the CLI's own login command.".to_owned()
                        }
                    }
                };

                let signed_in = matches!(auth, CliAuthState::SignedIn { .. });
                setting_row(ui, "Account", Some(&auth_help), |ui| {
                    if is_signing_in {
                        if ghost_button(ui, "Cancel", false).clicked() {
                            trigger_cancel_login = true;
                        }
                        ui.add_space(6.0);
                        spinner(ui, 13.0, c_accent());
                    } else if is_signing_out {
                        spinner(ui, 13.0, c_text_muted());
                    } else if !installed {
                        // Nothing to sign in to yet; the help line says to install it first.
                    } else if signed_in {
                        if ui
                            .add_enabled(
                                installed && !is_busy,
                                ghost_button_widget("Sign out", false),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            trigger_logout = true;
                        }
                        ui.add_space(6.0);
                        if ui
                            .add_enabled(
                                installed && !is_busy,
                                ghost_button_widget("Switch account", false),
                            )
                            .on_hover_text("Run CLI login again in your browser")
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            trigger_login = true;
                        }
                        ui.add_space(6.0);
                        active_pill(ui, "Signed in");
                    } else {
                        if ui
                            .add_enabled(installed && !is_busy, primary_button_widget("Sign in"))
                            .on_hover_text(match kind {
                                LlmProviderKind::ClaudeCodeAcp => "Run `claude auth login`",
                                LlmProviderKind::CodexAcp => "Run `codex login`",
                                _ => "Sign in with CLI",
                            })
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            trigger_login = true;
                        }
                        ui.add_space(6.0);
                        inactive_pill(ui, "Signed out");
                    }
                });

                if let Some((CliBusyKind::SigningIn, _, Some(url))) = &busy_kind {
                    ui.horizontal(|ui| {
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("Browser didn't open?")
                                .size(FS_TINY)
                                .color(c_text_muted()),
                        );
                        if ghost_button(ui, "Open login link", false).clicked() {
                            open_url = Some(url.clone());
                        }
                    });
                    ui.add_space(6.0);
                }
            }

            // ── Row 3: Subscription usage reading (for CLIs that expose quota windows) ──
            let usage_field: Option<(&mut bool, &str)> = match kind {
                LlmProviderKind::ClaudeCodeAcp => Some((
                    &mut self.conv.settings.router.read_claude_code_usage,
                    "Queries the claude CLI's /usage limits (no prompt sent, costs nothing; never triggers a keychain prompt).",
                )),
                LlmProviderKind::CodexAcp => Some((
                    &mut self.conv.settings.router.read_codex_cli_usage,
                    "Reads ~/.codex/auth.json to display ChatGPT usage windows and inform routing and orchestration.",
                )),
                LlmProviderKind::AntigravityAcp => Some((
                    &mut self.conv.settings.router.read_antigravity_usage,
                    "Queries the agy CLI's /usage quota summary (no prompt sent, costs nothing; uses Antigravity's own login).",
                )),
                _ => None,
            };
            if let Some((enabled, help)) = usage_field {
                setting_switch(ui, enabled, "Read subscription usage", Some(help));
            }

            if let Some(notice) = notice {
                ui.add_space(4.0);
                alert_banner(ui, &notice.text, notice.is_error);
                ui.add_space(6.0);
            }
        });

        if trigger_refresh {
            self.spawn_cli_agents_probe(ui.ctx());
        }
        if trigger_update {
            self.spawn_cli_agent_update(ui.ctx(), kind);
        }
        if trigger_login {
            self.spawn_cli_agent_login(ui.ctx(), kind);
        }
        if trigger_cancel_login {
            self.cancel_cli_agent_login(kind);
        }
        if trigger_logout {
            self.spawn_cli_agent_logout(ui.ctx(), kind);
        }
        if let Some(url) = open_url {
            let _ = webbrowser::open(&url);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProviderDot {
    Ready,
    Warning,
    Muted,
}

pub(super) struct ProviderRowSpec<'a> {
    pub kind: LlmProviderKind,
    pub title: &'a str,
    pub version: Option<&'a str>,
    pub subline: String,
    pub busy_status: Option<&'a str>,
    pub dot: ProviderDot,
    pub active: bool,
    pub badge_active: bool,
    /// `Some(enabled)` draws the Waku-style enable/disable toggle on the right; `None` omits it.
    pub toggle_enabled: Option<bool>,
}

pub(super) struct ProviderRowOutcome {
    pub clicked: bool,
    pub toggled_enabled: Option<bool>,
}

/// Paint a provider's rounded-square logo badge with its bottom-right status dot.
pub(super) fn paint_provider_badge(
    ui: &Ui,
    rect: egui::Rect,
    kind: LlmProviderKind,
    badge_active: bool,
    dot: ProviderDot,
    ring_color: Color32,
) {
    use crate::ui::provider_icon::{IconTone, paint_provider_logo, provider_badge};

    let (badge_glyph, badge_tint) = provider_badge(kind);
    let badge_border = if badge_active {
        c_border()
    } else {
        c_border_subtle()
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(7),
        c_bg_elevated_2(),
        Stroke::new(1.0, badge_border),
        egui::StrokeKind::Inside,
    );
    let icon_side = (rect.height() * 0.62).clamp(13.0, 24.0);
    let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(icon_side, icon_side));
    let tone = if badge_active {
        IconTone::Active
    } else {
        IconTone::Muted
    };
    if !paint_provider_logo(ui.ctx(), ui.painter(), icon_rect, kind, tone) {
        let badge_fg = if badge_active {
            badge_tint
        } else {
            c_text_faint()
        };
        let font_size = (rect.height() * 0.4).clamp(11.0, 14.0);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            badge_glyph,
            FontId::new(font_size, strong_font()),
            badge_fg,
        );
    }

    let dot_color = match dot {
        ProviderDot::Ready => c_success(),
        ProviderDot::Warning => c_warning_fg(),
        ProviderDot::Muted => c_text_faint(),
    };
    let dot_center = egui::pos2(rect.right() - 1.5, rect.bottom() - 1.5);
    ui.painter().circle_filled(dot_center, 4.8, ring_color);
    ui.painter().circle_filled(dot_center, 3.2, dot_color);
}

/// Unified Waku-style provider list row used for Coding agents, Automatic, Local, and Hosted APIs.
pub(super) fn render_provider_list_row(
    ui: &mut Ui,
    spec: ProviderRowSpec<'_>,
) -> ProviderRowOutcome {
    const ROW_H: f32 = 56.0;
    const BADGE_SIZE: f32 = 30.0;

    let full_w = ui.available_width();
    let row_rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(full_w, ROW_H));

    let has_toggle = spec.toggle_enabled.is_some();
    let toggle_reserve = if has_toggle { 46.0 } else { 0.0 };
    let click_rect = egui::Rect::from_min_max(
        row_rect.min,
        egui::pos2(
            (row_rect.right() - toggle_reserve).max(row_rect.left() + 40.0),
            row_rect.bottom(),
        ),
    );
    let id = ui.id().with(("provider_list_row", spec.kind.slug()));
    let resp = ui.interact(click_rect, id, Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), spec.title)
    });

    let hovered = resp.hovered() || resp.has_focus();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let bg_rect = row_rect.shrink2(egui::vec2(-4.0, 3.0));
    let rounding = CornerRadius::same(RADIUS_ROW);
    if hovered {
        ui.painter().rect_filled(bg_rect, rounding, c_row_hover());
    }
    keyboard_focus_ring(ui, &resp, rounding);

    // ── Left badge + status dot ──
    let badge_rect = egui::Rect::from_center_size(
        egui::pos2(row_rect.left() + BADGE_SIZE * 0.5, row_rect.center().y),
        egui::vec2(BADGE_SIZE, BADGE_SIZE),
    );
    let ring_color = if hovered {
        c_row_hover()
    } else {
        c_bg_elevated()
    };
    paint_provider_badge(
        ui,
        badge_rect,
        spec.kind,
        spec.badge_active,
        spec.dot,
        ring_color,
    );

    // ── Right controls: chevron + optional enable toggle ──
    let mut toggled_enabled = None;
    let chevron_x = if let Some(mut enabled) = spec.toggle_enabled {
        let toggle_rect = egui::Rect::from_min_max(
            egui::pos2(row_rect.right() - 40.0, row_rect.top()),
            row_rect.max,
        );
        let mut toggle_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(id.with("toggle"))
                .max_rect(toggle_rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let t_resp = toggle(&mut toggle_ui, &mut enabled, "").on_hover_text(if enabled {
            "Hide this provider from the composer picker"
        } else {
            "Show this provider in the composer picker"
        });
        if t_resp.changed() {
            toggled_enabled = Some(enabled);
        }
        row_rect.right() - 54.0
    } else {
        row_rect.right() - 8.0
    };

    ui.painter().text(
        egui::pos2(chevron_x, row_rect.center().y),
        egui::Align2::CENTER_CENTER,
        ICON_CHEVRON_RIGHT,
        FontId::new(FS_MICRO, icon_font()),
        if hovered {
            c_text_muted()
        } else {
            c_text_faint()
        },
    );

    // ── Middle text column (title + version + pills, and subline) ──
    let text_left = badge_rect.right() + 12.0;
    let text_right = (chevron_x - 16.0).max(text_left + 80.0);

    let title_y = row_rect.center().y - 9.0;
    let mut cursor_x = text_left;
    let is_enabled = spec.toggle_enabled.unwrap_or(true);
    let title_col = if spec.badge_active && is_enabled {
        c_text_strong()
    } else {
        c_text_muted()
    };
    let name_galley = ui.painter().layout_no_wrap(
        spec.title.to_owned(),
        FontId::new(FS_SMALL, strong_font()),
        title_col,
    );
    ui.painter().galley(
        egui::pos2(cursor_x, title_y - name_galley.size().y * 0.5),
        name_galley.clone(),
        title_col,
    );
    cursor_x += name_galley.size().x + 8.0;

    if let Some(version) = spec.version {
        let ver_galley = ui.painter().layout_no_wrap(
            format!("v{version}"),
            FontId::monospace(FS_TINY),
            c_text_muted(),
        );
        if cursor_x + ver_galley.size().x <= text_right {
            ui.painter().galley(
                egui::pos2(cursor_x, title_y - ver_galley.size().y * 0.5),
                ver_galley.clone(),
                c_text_muted(),
            );
            cursor_x += ver_galley.size().x + 8.0;
        }
    }

    if spec.active {
        let pill_galley = ui.painter().layout_no_wrap(
            "Active".to_owned(),
            FontId::proportional(FS_TINY),
            c_accent(),
        );
        let pill_w = pill_galley.size().x + 12.0;
        if cursor_x + pill_w <= text_right {
            let pill_rect = egui::Rect::from_center_size(
                egui::pos2(cursor_x + pill_w * 0.5, title_y),
                egui::vec2(pill_w, 16.0),
            );
            let tint = |a| {
                Color32::from_rgba_unmultiplied(c_accent().r(), c_accent().g(), c_accent().b(), a)
            };
            ui.painter().rect(
                pill_rect,
                CornerRadius::same(255),
                tint(28),
                Stroke::new(1.0, tint(80)),
                egui::StrokeKind::Inside,
            );
            ui.painter().galley(
                pill_rect.center() - pill_galley.size() * 0.5,
                pill_galley,
                c_accent(),
            );
            cursor_x += pill_w + 8.0;
        }
    } else if spec.toggle_enabled == Some(false) {
        let pill_galley = ui.painter().layout_no_wrap(
            "Hidden".to_owned(),
            FontId::proportional(FS_TINY),
            c_text_faint(),
        );
        let pill_w = pill_galley.size().x + 12.0;
        if cursor_x + pill_w <= text_right {
            let pill_rect = egui::Rect::from_center_size(
                egui::pos2(cursor_x + pill_w * 0.5, title_y),
                egui::vec2(pill_w, 16.0),
            );
            ui.painter().rect(
                pill_rect,
                CornerRadius::same(255),
                c_bg_main(),
                Stroke::new(1.0, card_divider_color()),
                egui::StrokeKind::Inside,
            );
            ui.painter().galley(
                pill_rect.center() - pill_galley.size() * 0.5,
                pill_galley,
                c_text_faint(),
            );
            cursor_x += pill_w + 8.0;
        }
    }

    if let Some(busy_status) = spec.busy_status {
        let busy_galley = ui.painter().layout_no_wrap(
            busy_status.to_owned(),
            FontId::proportional(FS_TINY),
            c_accent(),
        );
        if cursor_x + busy_galley.size().x <= text_right {
            ui.painter().galley(
                egui::pos2(cursor_x, title_y - busy_galley.size().y * 0.5),
                busy_galley,
                c_accent(),
            );
        }
    }

    let sub_y = row_rect.center().y + 9.0;
    let mut job = egui::text::LayoutJob::simple_singleline(
        spec.subline,
        FontId::proportional(FS_TINY),
        if spec.badge_active {
            c_text_muted()
        } else {
            c_text_faint()
        },
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((text_right - text_left).max(40.0));
    let sub_galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(text_left, sub_y - sub_galley.size().y * 0.5),
        sub_galley,
        c_text_muted(),
    );

    ui.advance_cursor_after_rect(row_rect);
    ProviderRowOutcome {
        clicked: resp.clicked(),
        toggled_enabled,
    }
}

/// The list line of an agent that was not found: says so plainly and names the command oxi
/// looked for, so a custom install can be pointed at.
fn not_installed_subline(binary: &str) -> String {
    format!("Not installed  \u{00b7}  no {binary} command found")
}

fn format_agent_subline(
    kind: LlmProviderKind,
    probe: Option<&CliProbeInfo>,
    model_count: Option<usize>,
    initial_checking: bool,
) -> String {
    if initial_checking {
        return "Looking for it on this computer…".to_owned();
    }
    let Some(probe) = probe else {
        return not_installed_subline(expected_binary(kind));
    };
    let Some(path) = probe.display_path() else {
        return not_installed_subline(probe.expected_binary);
    };
    let mut parts = vec![path];
    match &probe.auth {
        CliAuthState::SignedIn { short, .. } => parts.push(short.clone()),
        CliAuthState::SignedOut => parts.push("Not signed in".to_owned()),
        CliAuthState::Unknown => {}
    }
    if let Some(count) = model_count {
        parts.push(if count == 1 {
            "1 model".to_owned()
        } else {
            format!("{count} models")
        });
    }
    parts.join("  \u{00b7}  ")
}

/// Clean display name for every provider in the Waku-style Providers list & detail header.
pub(crate) fn provider_display_name(kind: LlmProviderKind) -> &'static str {
    match kind {
        LlmProviderKind::ClaudeCodeAcp => "Claude Code",
        LlmProviderKind::CodexAcp => "Codex CLI",
        LlmProviderKind::AntigravityAcp => "Antigravity",
        LlmProviderKind::CursorAcp => "Cursor CLI",
        LlmProviderKind::CopilotAcp => "GitHub Copilot",
        LlmProviderKind::OpenCodeAcp => "OpenCode",
        LlmProviderKind::MuseCodeAcp => "Muse Code",
        LlmProviderKind::LlamaCpp => "llama.cpp",
        _ => kind.label(),
    }
}

fn refresh_button_widget(probing: bool) -> egui::Button<'static> {
    let text = if probing {
        "Refreshing\u{2026}".to_owned()
    } else {
        format!("{ICON_REFRESH}  Refresh")
    };
    let mut job = egui::text::LayoutJob::default();
    if !probing {
        job.append(
            ICON_REFRESH,
            0.0,
            egui::TextFormat {
                font_id: FontId::new(FS_TINY, icon_font()),
                color: c_text(),
                ..Default::default()
            },
        );
        job.append(
            "  Refresh",
            0.0,
            egui::TextFormat {
                font_id: FontId::proportional(FS_SMALL),
                color: c_text(),
                ..Default::default()
            },
        );
    } else {
        job.append(
            &text,
            0.0,
            egui::TextFormat {
                font_id: FontId::proportional(FS_SMALL),
                color: c_text_muted(),
                ..Default::default()
            },
        );
    }
    egui::Button::new(job)
        .fill(c_bg_input())
        .stroke(Stroke::new(1.0, c_border()))
        .corner_radius(CornerRadius::same(RADIUS_BUTTON))
        .min_size(egui::vec2(88.0, CONTROL_HEIGHT))
}

fn format_checked_ago(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 45 {
        "Checked just now".to_owned()
    } else if secs < 3600 {
        let mins = (secs / 60).max(1);
        format!("Checked {mins}m ago")
    } else {
        let hrs = (secs / 3600).max(1);
        format!("Checked {hrs}h ago")
    }
}

fn empty_probe(kind: LlmProviderKind) -> CliProbeInfo {
    CliProbeInfo {
        kind,
        expected_binary: expected_binary(kind),
        binary_path: None,
        version: None,
        auth: CliAuthState::Unknown,
        update_method: None,
        supports_login: supports_cli_login(kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_checked_ago_strings() {
        assert_eq!(
            format_checked_ago(Duration::from_secs(0)),
            "Checked just now"
        );
        assert_eq!(
            format_checked_ago(Duration::from_secs(44)),
            "Checked just now"
        );
        assert_eq!(
            format_checked_ago(Duration::from_secs(60)),
            "Checked 1m ago"
        );
        assert_eq!(
            format_checked_ago(Duration::from_secs(185)),
            "Checked 3m ago"
        );
        assert_eq!(
            format_checked_ago(Duration::from_secs(7200)),
            "Checked 2h ago"
        );
    }

    #[test]
    fn formats_agent_subline_for_installed_and_missing_states() {
        let missing = empty_probe(LlmProviderKind::CursorAcp);
        assert_eq!(
            format_agent_subline(LlmProviderKind::CursorAcp, Some(&missing), None, false),
            "Not installed  \u{00b7}  no agent command found"
        );
        let installed = CliProbeInfo {
            kind: LlmProviderKind::CodexAcp,
            expected_binary: "codex",
            binary_path: Some(std::path::PathBuf::from("/opt/homebrew/bin/codex")),
            version: Some("0.172.0".to_owned()),
            auth: CliAuthState::SignedIn {
                short: "ChatGPT".to_owned(),
                detail: "Logged in using ChatGPT".to_owned(),
            },
            update_method: None,
            supports_login: true,
        };
        assert_eq!(
            format_agent_subline(LlmProviderKind::CodexAcp, Some(&installed), Some(10), false),
            "/opt/homebrew/bin/codex  \u{00b7}  ChatGPT  \u{00b7}  10 models"
        );
    }
}
