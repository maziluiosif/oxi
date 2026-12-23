//! Settings → Tools & MCP: built-in agent tools, computer use, web search, and MCP servers.

use super::super::OxiApp;
use super::layout::{active_pill, inactive_pill, success_pill, tool_chip, warning_pill};
use crate::agent::mcp::McpServerStatus;
use crate::app::remote::LOCAL_MACHINE;
use crate::settings::{ALL_TOOL_NAMES, DEFAULT_MCP_TIMEOUT_SECS, McpServerConfig, McpTransport};
use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, card_divider_color, field_hint, field_label, ghost_button, ghost_button_icon,
    segmented_control, setting_block, setting_item, setting_row, setting_segmented, setting_switch,
    settings_disclosure_badge, settings_password_field, settings_section, settings_section_title,
    settings_text_area, settings_text_field, settings_text_field_width,
};
use eframe::egui::{self, Align, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui};
use serde_json::{Value, json};

/// Tool chips grouped by intent. Keep this list in sync with `ALL_TOOL_NAMES`.
const TOOL_GROUPS: &[(&str, &[&str])] = &[
    (
        "Explore workspace",
        &["read", "grep", "find", "ls", "codebase_search"],
    ),
    (
        "Change files",
        &["write", "edit", "delete", "move", "mkdir"],
    ),
    ("Run commands", &["bash", "diagnostics"]),
    ("Plan & delegate", &["todo_write", "task"]),
    (
        "Other agents",
        &["delegate_task", "task_status", "task_cancel"],
    ),
    ("Notes", &["scratchpad"]),
    ("Git", &["git_status", "git_diff"]),
    ("Web", &["web_search", "web_fetch"]),
    (
        "Browser",
        &[
            "browser_navigate",
            "browser_snapshot",
            "browser_click",
            "browser_type",
            "browser_press",
            "browser_scroll",
            "browser_eval",
            "browser_screenshot",
            "browser_tabs",
            "browser_console",
            "browser_wait",
        ],
    ),
    ("Media", &["generate_image"]),
];

impl OxiApp {
    pub(super) fn render_settings_agent_panel(&mut self, ui: &mut Ui) {
        settings_section_title(
            ui,
            "Tools & MCP",
            Some("Capabilities, desktop automation, web search, and external MCP servers."),
        );

        // ── Built-in tools ─────────────────────────────────────────────────
        settings_section(
            ui,
            "Built-in tools",
            Some(
                "Used by oxi's own agent (API and local models). External coding agents like Claude Code and Codex use their own tools.",
            ),
            |ui| {
                let enabled_count = self
                    .conv
                    .settings
                    .tools_enabled
                    .iter()
                    .take(ALL_TOOL_NAMES.len())
                    .filter(|enabled| **enabled)
                    .count();
                let summary = format!(
                    "{enabled_count} of {} available to the agent.",
                    ALL_TOOL_NAMES.len()
                );
                let badge = format!("{enabled_count}/{}", ALL_TOOL_NAMES.len());
                setting_row(ui, "Enabled tools", Some(&summary), |ui| {
                    if ghost_button(ui, "Disable all", false).clicked() {
                        self.conv.settings.tools_enabled.fill(false);
                    }
                    if ghost_button(ui, "Enable all", false).clicked() {
                        self.conv.settings.tools_enabled.fill(true);
                    }
                });
                settings_disclosure_badge(
                    ui,
                    "Choose individual tools",
                    Some(&badge),
                    &["Enabled tools", "Choose tools"],
                    |ui| {
                        for (group, names) in TOOL_GROUPS {
                            let group_on = names
                                .iter()
                                .filter(|name| {
                                    ALL_TOOL_NAMES
                                        .iter()
                                        .position(|n| n == *name)
                                        .is_some_and(|i| self.conv.settings.tools_enabled[i])
                                })
                                .count();
                            let title = format!("{group} ({group_on}/{})", names.len());
                            setting_block(ui, &title, None, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                    for name in *names {
                                        let Some(i) = ALL_TOOL_NAMES.iter().position(|n| n == name)
                                        else {
                                            continue;
                                        };
                                        let enabled = self.conv.settings.tools_enabled[i];
                                        if tool_chip(ui, name, enabled).clicked() {
                                            self.conv.settings.tools_enabled[i] = !enabled;
                                        }
                                    }
                                });
                            });
                        }
                    },
                );
            },
        );

        // ── Computer use ───────────────────────────────────────────────────
        self.render_builtin_browser_section(ui);
        self.render_computer_use_section(ui);

        // ── Web search ─────────────────────────────────────────────────────
        settings_section(
            ui,
            "Web search",
            Some("Search engine used by the built-in `web_search` tool."),
            |ui| {
                use crate::settings::WebSearchBackend;
                let current = self.conv.settings.web_search_backend;
                let help = match current {
                    WebSearchBackend::Bing => "No setup. Uses Bing's RSS results feed.",
                    WebSearchBackend::DuckDuckGo => {
                        "No setup. Falls back to Bing when DuckDuckGo rate-limits."
                    }
                    WebSearchBackend::SearXng => "Your own instance, with JSON output enabled.",
                };
                let labels: Vec<&str> = WebSearchBackend::ALL.iter().map(|b| b.label()).collect();
                let selected = WebSearchBackend::ALL
                    .iter()
                    .position(|b| *b == current)
                    .unwrap_or(0);
                if let Some(i) = setting_segmented(
                    ui,
                    "web_search_backend",
                    "Search with",
                    Some(help),
                    &labels,
                    selected,
                ) && let Some(backend) = WebSearchBackend::ALL.get(i)
                {
                    self.conv.settings.web_search_backend = *backend;
                }
                if self.conv.settings.web_search_backend == WebSearchBackend::SearXng {
                    setting_block(ui, "SearXNG instance URL", None, |ui| {
                        settings_text_field(
                            ui,
                            &mut self.conv.settings.searxng_url,
                            "https://searxng.example.com",
                        );
                        if self.conv.settings.searxng_url.trim().is_empty() {
                            field_hint(ui, "No URL set: web_search reports a configuration error.");
                        }
                    });
                }
            },
        );

        // ── MCP servers ────────────────────────────────────────────────────
        settings_section(
            ui,
            "MCP servers",
            Some(
                "Local commands or remote HTTP servers. Their tools appear as `mcp_<name>_<tool>`.",
            ),
            |ui| {
                let remote = self
                    .remote_settings_host()
                    .map(|h| (h.to_string(), self.conv.servers.display_name(h)));
                // This computer's MCP client only knows its own servers.
                let statuses = if remote.is_some() {
                    Vec::new()
                } else {
                    self.mcp.statuses()
                };
                let meta = self.remote_settings_meta().cloned();
                let mut drafts = std::mem::take(&mut self.conv.settings_page.remote_secret_drafts);
                let mut secret_update: Option<(String, &'static str, String)> = None;
                let mut remove_idx: Option<usize> = None;
                if self.conv.settings.mcp_servers.is_empty() {
                    setting_item(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "No MCP servers configured yet. Add one below to connect extra tools.",
                            )
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                        );
                    });
                }
                for (i, server) in self.conv.settings.mcp_servers.iter_mut().enumerate() {
                    let status = statuses.iter().find(|s| s.name == server.name);
                    setting_item(ui, |ui| {
                        Frame::new()
                            .fill(c_bg_main())
                            .stroke(Stroke::new(1.0, card_divider_color()))
                            .corner_radius(CornerRadius::same(RADIUS_BUTTON))
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                                    crate::ui::chrome::toggle(ui, &mut server.enabled, "");
                                    settings_text_field_width(ui, &mut server.name, "name", 130.0);
                                    let transport_idx =
                                        usize::from(server.transport == McpTransport::Http);
                                    if let Some(picked) = segmented_control(
                                        ui,
                                        ("mcp_transport", i),
                                        &["Command", "HTTP"],
                                        transport_idx,
                                        None,
                                    ) {
                                        server.transport = if picked == 0 {
                                            McpTransport::Stdio
                                        } else {
                                            McpTransport::Http
                                        };
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ghost_button(ui, "Remove", true).clicked() {
                                            remove_idx = Some(i);
                                        }
                                        mcp_status_pill(ui, server, status);
                                    });
                                });
                                if let Some(err) = status
                                    .filter(|s| server.enabled && !s.connected && !s.connecting)
                                    .and_then(|s| s.error.as_deref())
                                {
                                    ui.add_space(6.0);
                                    alert_banner(ui, err, true);
                                }
                                ui.add_space(6.0);
                                match server.transport {
                                    McpTransport::Stdio => {
                                        ui.horizontal(|ui| {
                                            settings_text_field_width(
                                                ui,
                                                &mut server.command,
                                                "command (npx, uvx, …)",
                                                160.0,
                                            );
                                            let mut args = server.args.join(" ");
                                            if settings_text_field(ui, &mut args, "args…").changed()
                                            {
                                                server.args = args
                                                    .split_whitespace()
                                                    .map(str::to_string)
                                                    .collect();
                                            }
                                        });
                                        if let Some((host, host_name)) = &remote {
                                            remote_mcp_secret(
                                                ui,
                                                RemoteSecretField {
                                                    host,
                                                    host_name,
                                                    server: &server.name,
                                                    key: "env",
                                                    label: "Environment (KEY=VALUE per line)",
                                                    saved: meta.as_ref().and_then(|m| {
                                                        m["mcp_secrets"][&server.name]["has_env"]
                                                            .as_bool()
                                                    }) == Some(true),
                                                },
                                                &mut drafts,
                                                &mut secret_update,
                                            );
                                        } else {
                                            field_label(
                                                ui,
                                                "Environment (KEY=VALUE per line, stored in the OS keychain)",
                                            );
                                            settings_text_area(
                                                ui,
                                                &mut server.env,
                                                "GITHUB_TOKEN=…",
                                                2,
                                            );
                                        }
                                    }
                                    McpTransport::Http => {
                                        settings_text_field(
                                            ui,
                                            &mut server.url,
                                            "https://example.com/mcp",
                                        );
                                        if let Some((host, host_name)) = &remote {
                                            remote_mcp_secret(
                                                ui,
                                                RemoteSecretField {
                                                    host,
                                                    host_name,
                                                    server: &server.name,
                                                    key: "bearer_token",
                                                    label: "Bearer token (optional)",
                                                    saved: meta.as_ref().and_then(|m| {
                                                        m["mcp_secrets"][&server.name]["has_bearer"]
                                                            .as_bool()
                                                    }) == Some(true),
                                                },
                                                &mut drafts,
                                                &mut secret_update,
                                            );
                                        } else {
                                            field_label(
                                                ui,
                                                "Bearer token (optional, stored in the OS keychain)",
                                            );
                                            settings_password_field(
                                                ui,
                                                &mut server.bearer_token,
                                                "token",
                                            );
                                        }
                                    }
                                }
                                field_label(ui, "Call timeout (seconds)");
                                let mut timeout = server
                                    .timeout_secs
                                    .map(|t| t.to_string())
                                    .unwrap_or_default();
                                if settings_text_field_width(
                                    ui,
                                    &mut timeout,
                                    &DEFAULT_MCP_TIMEOUT_SECS.to_string(),
                                    110.0,
                                )
                                .changed()
                                {
                                    server.timeout_secs =
                                        timeout.trim().parse::<u32>().ok().filter(|t| *t > 0);
                                }
                            });
                    });
                }
                self.conv.settings_page.remote_secret_drafts = drafts;
                if let Some(i) = remove_idx {
                    self.conv.settings.mcp_servers.remove(i);
                }
                if let (Some((host, _)), Some((server, key, value))) = (&remote, secret_update) {
                    // The server has to exist there before it can hold a secret.
                    if self.save_settings_page() {
                        self.remote_set_secret(
                            host,
                            json!({"mcp_server": server, key: value}),
                            &format!(
                                "{server} {}",
                                if key == "env" { "environment" } else { "token" }
                            ),
                        );
                    }
                }
                setting_item(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ghost_button_icon(ui, ICON_PLUS, "Add MCP server", false).clicked() {
                            self.conv
                                .settings
                                .mcp_servers
                                .push(crate::settings::McpServerConfig::default());
                        }
                        if ghost_button_icon(ui, ICON_PLUG, "Browse connectors", false)
                            .on_hover_text("Add ready-made servers for popular apps.")
                            .clicked()
                        {
                            self.conv.settings_page.tab =
                                super::super::state::SettingsTab::Connectors;
                        }
                        // Testing would start a remote server's commands on this computer.
                        if remote.is_none()
                            && !self.conv.settings.mcp_servers.is_empty()
                            && ghost_button(ui, "Connect / test", false)
                                .on_hover_text(
                                    "Restart every server with the settings above and list its tools.",
                                )
                                .clicked()
                        {
                            let mcp = self.mcp.clone();
                            let servers = self.conv.settings.effective_mcp_servers();
                            let ctx = ui.ctx().clone();
                            std::thread::spawn(move || {
                                mcp.reconnect_all(&servers);
                                ctx.request_repaint();
                            });
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_millis(200));
                        }
                    })
                });
                if statuses.iter().any(|s| s.connecting) {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(250));
                }
            },
        );
    }

    fn render_builtin_browser_section(&mut self, ui: &mut Ui) {
        settings_section(
            ui,
            "Built-in browser",
            Some(
                "Controllable browser shown in oxi's browser tabs and exposed to both built-in and external (Claude, Codex, ACP) agents.",
            ),
            |ui| {
                let mgr = std::sync::Arc::clone(self.browser_tabs.engine());
                mgr.set_backend(self.conv.settings.browser_backend);
                mgr.set_custom_binary_path(&self.conv.settings.browser_binary_path);
                let snap = mgr.engine_status();

                if crate::settings::BrowserBackend::native_supported() {
                    let current = self.conv.settings.browser_backend;
                    let help = match current {
                        crate::settings::BrowserBackend::NativeWebView => {
                            "Embedded native OS WebView (real OS input, persistent session, JS+IPC bridge for agents). Headless/SSH mode falls back to Chromium CDP."
                        }
                        crate::settings::BrowserBackend::ChromiumCdp => {
                            "Managed headless Chromium streamed into the browser tab over Chrome DevTools Protocol (CDP)."
                        }
                    };
                    let labels: Vec<&str> = crate::settings::BrowserBackend::ALL
                        .iter()
                        .map(|b| b.label())
                        .collect();
                    let selected = crate::settings::BrowserBackend::ALL
                        .iter()
                        .position(|b| *b == current)
                        .unwrap_or(0);
                    if let Some(i) = setting_segmented(
                        ui,
                        "browser_backend",
                        "Browser backend",
                        Some(help),
                        &labels,
                        selected,
                    ) && let Some(backend) = crate::settings::BrowserBackend::ALL.get(i)
                    {
                        self.conv.settings.browser_backend = *backend;
                        mgr.set_backend(*backend);
                    }
                }

                let engine_desc = if snap.using_native_webview {
                    crate::browser::webview::WebViewBridge::engine_display_name()
                } else {
                    snap.binary_name
                        .as_deref()
                        .or(snap.detected_binary.as_deref())
                        .unwrap_or(
                            "No Chromium browser detected (install Chrome, Brave, Edge, or set a custom path below)",
                        )
                };
                setting_row(ui, "Active engine", Some(engine_desc), |ui| {
                    if snap.running {
                        success_pill(ui, "Running");
                    } else if snap.using_native_webview || snap.detected_binary.is_some() {
                        active_pill(ui, "Ready");
                    } else {
                        warning_pill(ui, "Not found");
                    }
                });
                setting_switch(
                    ui,
                    &mut self.conv.settings.browser_auto_open,
                    "Bring agents' pages to the front while split",
                    Some(
                        "While the view is split, a page an agent opens comes to the front of the group you used last, other than its chat's, unless you are typing there. Otherwise it opens as a background tab. It never takes the keyboard or covers the chat.",
                    ),
                );
                setting_block(
                    ui,
                    "Custom Chromium executable (optional)",
                    Some(
                        "Used when Chromium (CDP) is selected or as the headless/SSH fallback. Leave blank to auto-detect Chrome, Brave, Edge, Chromium, or Arc.",
                    ),
                    |ui| {
                        settings_text_field(
                            ui,
                            &mut self.conv.settings.browser_binary_path,
                            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                        );
                    },
                );
                setting_row(
                    ui,
                    "Browser session data",
                    Some(
                        "Isolated cookies, localStorage, and cache stored under oxi's data folder.",
                    ),
                    |ui| {
                        if ghost_button(ui, "Reset session", false).clicked() {
                            let _ = mgr.reset_profile();
                        }
                    },
                );
            },
        );
    }

    fn render_computer_use_section(&mut self, ui: &mut Ui) {
        settings_section(ui, "Computer use", None, |ui| {
            let was_on = self.conv.settings.computer_use;
            setting_switch(
                ui,
                &mut self.conv.settings.computer_use,
                "Let agents use the desktop",
                Some(
                    "See and operate desktop apps through agent-desktop, without asking. Agents get the latest version when they start. In a project opened over SSH, this is the server's desktop.",
                ),
            );
            let switched = self.conv.settings.computer_use != was_on;
            let machines = if let Some(host) = self.remote_settings_host().map(str::to_string) {
                let label = self.conv.servers.display_name(&host);
                vec![(host, label)]
            } else {
                vec![(LOCAL_MACHINE.to_string(), "This computer".to_string())]
            };
            for (machine, label) in machines {
                let state = self.computer_use_state(&machine);
                if switched || (state.is_none() && self.conv.settings.computer_use) {
                    self.sync_computer_use(&machine, false);
                }
                if !self.conv.settings.computer_use {
                    continue;
                }
                let state = state.unwrap_or_else(|| Ok(json!({"checking": true})));
                setting_row(ui, &label, Some(&computer_use_summary(&state)), |ui| {
                    if ghost_button(ui, "Check again", false).clicked() {
                        self.sync_computer_use(&machine, false);
                    }
                    let missing = state.as_ref().is_ok_and(crate::computer_use::needs_access);
                    if missing
                        && ghost_button(ui, crate::app::remote::GRANT_ACCESS_LABEL, false).clicked()
                    {
                        self.sync_computer_use(&machine, true);
                    }
                    ui.add_space(4.0);
                    computer_use_pill(ui, &state);
                });
            }
        });
    }

    fn computer_use_state(&self, machine: &str) -> Option<Result<Value, String>> {
        self.remote
            .computer_use
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(machine)
            .cloned()
    }
}

/// One MCP secret kept in a remote server's keychain.
struct RemoteSecretField<'a> {
    host: &'a str,
    host_name: &'a str,
    server: &'a str,
    /// `env` or `bearer_token` in `settings.set_secret`.
    key: &'static str,
    label: &'a str,
    saved: bool,
}

/// A write-only field for `field`: the value never comes back from the server, so the field
/// starts empty and "Save" or "Clear" sends `(server, key, value)` through `update`.
fn remote_mcp_secret(
    ui: &mut Ui,
    field: RemoteSecretField<'_>,
    drafts: &mut std::collections::HashMap<String, String>,
    update: &mut Option<(String, &'static str, String)>,
) {
    let draft_key = format!("{}:mcp:{}:{}", field.host, field.server, field.key);
    let draft = drafts.entry(draft_key.clone()).or_default();
    field_label(
        ui,
        &format!("{} — stored in {}'s keychain", field.label, field.host_name),
    );
    if field.key == "env" {
        settings_text_area(ui, draft, "GITHUB_TOKEN=…", 2);
    } else {
        settings_password_field(
            ui,
            draft,
            if field.saved {
                "Paste a new token to replace…"
            } else {
                "token"
            },
        );
    }
    ui.horizontal(|ui| {
        let named = !field.server.trim().is_empty();
        if ui
            .add_enabled(
                named && !draft.trim().is_empty(),
                crate::ui::chrome::primary_button_widget("Save"),
            )
            .clicked()
        {
            *update = Some((
                field.server.trim().to_string(),
                field.key,
                draft.trim().to_string(),
            ));
        }
        if field.saved {
            success_pill(ui, &format!("Saved on {}", field.host_name));
            if ghost_button(ui, "Clear", true).clicked() {
                *update = Some((field.server.trim().to_string(), field.key, String::new()));
            }
        }
    });
    if update
        .as_ref()
        .is_some_and(|(s, k, _)| s == field.server.trim() && *k == field.key)
    {
        drafts.remove(&draft_key);
    }
}

fn computer_use_pill(ui: &mut Ui, state: &Result<Value, String>) {
    match state {
        Err(_) => warning_pill(ui, "Error"),
        Ok(s) if s["checking"] == true => inactive_pill(ui, "Checking…"),
        Ok(s) => match (s["version"].as_str(), s["accessibility"].as_str()) {
            (None, _) => inactive_pill(ui, "Not installed"),
            (Some(_), Some("granted")) => success_pill(ui, "Ready"),
            (Some(_), Some(_)) => warning_pill(ui, "Needs access"),
            (Some(_), None) => success_pill(ui, "Ready"),
        },
    }
}

fn computer_use_summary(state: &Result<Value, String>) -> String {
    match state {
        Err(e) => e.clone(),
        Ok(state) if state["checking"] == true => "Checking\u{2026}".to_string(),
        Ok(state) => match (state["version"].as_str(), state["accessibility"].as_str()) {
            (None, _) => "Not installed yet.".to_string(),
            (Some(version), Some("granted")) => format!("agent-desktop {version}, ready."),
            (Some(version), Some(_)) => {
                format!("agent-desktop {version}, needs Accessibility access for oxi.")
            }
            (Some(version), None) => format!("agent-desktop {version}."),
        },
    }
}

fn mcp_status_pill(ui: &mut Ui, server: &McpServerConfig, status: Option<&McpServerStatus>) {
    if !server.enabled {
        inactive_pill(ui, "Disabled");
        return;
    }
    match status {
        Some(s) if s.connecting => inactive_pill(ui, "Connecting\u{2026}"),
        Some(s) if s.connected => {
            let mut text = format!("{} tools", s.tools);
            if s.resources {
                text.push_str(" \u{00b7} resources");
            }
            success_pill(ui, &text);
        }
        Some(McpServerStatus {
            error: Some(err), ..
        }) => {
            warning_pill(ui, "Error");
            let _ = err; // Full error is shown in the alert_banner right below the header row.
        }
        _ => active_pill(ui, "Idle"),
    }
}
