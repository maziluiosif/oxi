//! Settings → Permissions: file & command approvals, per-tool oxi confirmations, and safety limits.

use super::super::OxiApp;
use super::layout::tool_chip;
use crate::settings::{AppSettings, OXI_TOOLS, OxiToolGroup, oxi_tool_default};
use crate::theme::*;
use crate::ui::chrome::{
    ghost_button, ghost_button_icon, icon_button_plain, setting_block, setting_number,
    setting_permission_row, setting_row, settings_disclosure_badge, settings_section,
    settings_section_title, settings_text_field_width,
};
use eframe::egui::{self, RichText, Ui};

impl OxiApp {
    pub(super) fn render_settings_permissions_panel(&mut self, ui: &mut Ui) {
        settings_section_title(
            ui,
            "Permissions",
            Some(
                "Choose what runs automatically and what asks for your approval first, plus safety limits.",
            ),
        );

        // ── File & command approvals ───────────────────────────────────────
        settings_section(
            ui,
            "Approvals",
            Some(
                "Bash is not sandboxed, so keeping shell commands on Ask is the primary safety boundary.",
            ),
            |ui| {
                setting_permission_row(
                    ui,
                    "perm_file_changes",
                    "File changes",
                    None,
                    Some("write, edit, delete, move, and mkdir."),
                    &mut self.conv.settings.require_write_edit_approval,
                );
                setting_permission_row(
                    ui,
                    "perm_shell_commands",
                    "Shell commands",
                    None,
                    Some("bash, and diagnostics (runs the project's build tools)."),
                    &mut self.conv.settings.require_bash_approval,
                );
                if self.conv.settings.require_bash_approval {
                    setting_block(
                        ui,
                        "Always allowed commands",
                        Some(
                            "Commands starting with one of these run without asking. Pipes, ;, &&, redirects, $, quotes, and globs always ask.",
                        ),
                        |ui| {
                            let mut remove_idx: Option<usize> = None;
                            for (i, entry) in
                                self.conv.settings.bash_allowlist.iter_mut().enumerate()
                            {
                                ui.horizontal(|ui| {
                                    settings_text_field_width(ui, entry, "cargo test", 240.0);
                                    if icon_button_plain(ui, ICON_CLOSE, 22.0, false)
                                        .on_hover_text("Remove")
                                        .clicked()
                                    {
                                        remove_idx = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = remove_idx {
                                self.conv.settings.bash_allowlist.remove(i);
                            }
                            if ghost_button_icon(ui, ICON_PLUS, "Add command", false).clicked() {
                                self.conv.settings.bash_allowlist.push(String::new());
                            }
                        },
                    );
                }
                if self
                    .conv
                    .settings
                    .workspace_tool_allowlist
                    .values()
                    .any(|tools| !tools.is_empty())
                {
                    setting_block(
                        ui,
                        "Always allowed workspace tools",
                        Some(
                            "Allowed with \u{201c}Always allow here\u{201d} on an approval, per workspace.",
                        ),
                        |ui| {
                            let mut remove: Option<(String, usize)> = None;
                            for (root, tools) in &self.conv.settings.workspace_tool_allowlist {
                                if tools.is_empty() {
                                    continue;
                                }
                                ui.label(
                                    RichText::new(root.as_str())
                                        .size(FS_TINY)
                                        .color(c_text_muted()),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                    for (i, tool) in tools.iter().enumerate() {
                                        if tool_chip(ui, tool, true)
                                            .on_hover_text("Click to stop allowing it")
                                            .clicked()
                                        {
                                            remove = Some((root.clone(), i));
                                        }
                                    }
                                });
                                ui.add_space(4.0);
                            }
                            if let Some((root, i)) = remove
                                && let Some(tools) =
                                    self.conv.settings.workspace_tool_allowlist.get_mut(&root)
                            {
                                tools.remove(i);
                                if tools.is_empty() {
                                    self.conv.settings.workspace_tool_allowlist.remove(&root);
                                }
                            }
                        },
                    );
                }
            },
        );

        // ── Oxi tool permissions ───────────────────────────────────────────
        settings_section(
            ui,
            "Oxi tool permissions",
            Some(
                "Choose whether agents run oxi's built-in and MCP tools automatically (Auto) or pause for confirmation (Ask). Agents in auto-approve/bypass mode skip these prompts.",
            ),
            |ui| {
                let ask_count = OXI_TOOLS
                    .iter()
                    .filter(|info| self.conv.settings.oxi_tool_asks(info.name))
                    .count();
                let auto_count = OXI_TOOLS.len().saturating_sub(ask_count);
                let summary = format!("{ask_count} ask \u{00b7} {auto_count} auto");
                setting_row(ui, "All oxi tools", Some(&summary), |ui| {
                    if ghost_button(ui, "Reset defaults", false).clicked() {
                        reset_oxi_tool_confirmations(&mut self.conv.settings);
                    }
                });
                for group in OxiToolGroup::ALL {
                    let group_tools: Vec<_> =
                        OXI_TOOLS.iter().filter(|t| t.group == group).collect();
                    let g_ask = group_tools
                        .iter()
                        .filter(|t| self.conv.settings.oxi_tool_asks(t.name))
                        .count();
                    let g_auto = group_tools.len().saturating_sub(g_ask);
                    let badge = format!("{g_ask} ask \u{00b7} {g_auto} auto");
                    let reveals: Vec<&str> = group_tools
                        .iter()
                        .flat_map(|t| [t.name, t.label])
                        .collect();
                    settings_disclosure_badge(ui, group.label(), Some(&badge), &reveals, |ui| {
                        render_oxi_tool_confirm_group(ui, &mut self.conv.settings, group);
                    });
                }
            },
        );

        // ── Safety limits ──────────────────────────────────────────────────
        settings_section(
            ui,
            "Limits",
            Some("Guards against runaway loops and caps background coding-agent processes."),
            |ui| {
                let settings = &mut self.conv.settings;
                setting_number(
                    ui,
                    "Max tool calls per run",
                    Some("0 means no cap."),
                    &mut settings.max_tool_rounds,
                    0,
                    0..=u32::MAX,
                );
                setting_number(
                    ui,
                    "Bash timeout cap (seconds)",
                    Some(
                        "Longest one command may run, 5\u{2013}3600. The model's own timeout is clamped to it.",
                    ),
                    &mut settings.bash_timeout_cap_secs,
                    300,
                    5..=3600,
                );
                setting_number(
                    ui,
                    "Stop idle ACP agents after (minutes)",
                    Some(
                        "Claude Code, Codex, and Copilot chats each keep an agent process. An idle one stops and resumes on the next message. 0 means never.",
                    ),
                    &mut settings.acp_idle_minutes,
                    0,
                    0..=24 * 60,
                );
                let live = crate::agent::acp::live_count();
                let help = format!(
                    "Past this, the least recently used idle agent stops. Running now: {live}. 0 means no cap."
                );
                setting_number(
                    ui,
                    "Max ACP agents running",
                    Some(&help),
                    &mut settings.acp_max_live_agents,
                    0,
                    0..=u32::MAX,
                );
            },
        );
    }
}

/// Render `[ Auto | Ask ]` permission selectors for every oxi tool in `group`, writing explicit
/// choices into `settings.oxi_tool_confirmation` only when changed.
pub(super) fn render_oxi_tool_confirm_group(
    ui: &mut Ui,
    settings: &mut AppSettings,
    group: OxiToolGroup,
) {
    for info in OXI_TOOLS.iter().filter(|t| t.group == group) {
        let mut asks = settings.oxi_tool_asks(info.name);
        if setting_permission_row(
            ui,
            info.name,
            info.label,
            Some(info.name),
            Some(info.description),
            &mut asks,
        ) {
            settings
                .oxi_tool_confirmation
                .insert(info.name.to_owned(), asks);
        }
    }
}

fn reset_oxi_tool_confirmations(settings: &mut AppSettings) {
    let file_edit = settings.require_write_edit_approval;
    settings.oxi_tool_confirmation.clear();
    for info in OXI_TOOLS {
        settings
            .oxi_tool_confirmation
            .insert(info.name.to_owned(), oxi_tool_default(info, file_edit));
    }
}
