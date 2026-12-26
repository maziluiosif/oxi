//! Settings → Tools: built-in agent tools, browser, computer use, and web search.

use super::super::OxiApp;
use super::layout::{active_pill, inactive_pill, success_pill, tool_chip, warning_pill};
use crate::app::remote::LOCAL_MACHINE;
use crate::settings::ALL_TOOL_NAMES;
use crate::ui::chrome::{
    field_hint, ghost_button, setting_block, setting_row, setting_segmented, setting_switch,
    settings_disclosure_badge, settings_section, settings_section_title, settings_text_field,
};
use eframe::egui::{self, Ui};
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
            "Tools",
            Some(
                "Built-in capabilities, browser, desktop automation, and web search. External apps and MCP servers live in Connectors.",
            ),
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
