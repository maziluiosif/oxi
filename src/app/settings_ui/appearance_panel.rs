//! Settings → General: theme, fonts, text size, how the chat looks, and background behavior.

use eframe::egui::{self, Ui};

use crate::theme::*;
use crate::ui::chrome::{
    CONTROL_W, ghost_button_icon, icon_button_plain, icon_button_plain_enabled, setting_item,
    setting_row, setting_segmented, setting_select, setting_slider, setting_switch,
    settings_disclosure, settings_section, settings_section_title, settings_text_field_width,
};
use crate::ui::select_menu::SelectOption;

use super::super::OxiApp;

/// Theme ids and bundled font pair that ship with a real semibold prose face.
const PLEX_THEME_IDS: &[&str] = &["antigravity", "zed"];
const PLEX_UI_FONT: &str = "bundled:ibm_plex_sans";
const PLEX_MONO_FONT: &str = "bundled:lilex";

impl OxiApp {
    /// Register the current font choice and rebuild egui's font atlas so the change shows
    /// immediately (theme stays as-is).
    fn apply_font_selection(&self, ctx: &egui::Context) {
        crate::theme::set_active_fonts(crate::theme::FontSelection {
            ui: self.conv.settings.ui_font.clone(),
            mono: self.conv.settings.mono_font.clone(),
        });
        crate::theme::setup_style(ctx);
    }

    pub(super) fn render_settings_appearance_panel(&mut self, ui: &mut Ui) {
        settings_section_title(ui, "General", Some("How oxi looks and behaves."));

        settings_section(ui, "Appearance", None, |ui| {
            let themes = crate::theme::available_themes();
            let current = self.conv.settings.theme_id.clone();
            let selected_theme = themes
                .iter()
                .find(|theme| theme.id == current)
                .map(|theme| theme.name.as_str())
                .unwrap_or("Default");
            let picked = setting_select(
                ui,
                "appearance_theme",
                "Theme",
                Some("Your own .json themes in the config folder's themes/ are listed too."),
                selected_theme,
                || {
                    themes
                        .iter()
                        .map(|theme| SelectOption::new(theme.name.clone(), theme.id == current))
                        .collect()
                },
            );
            if let Some(theme_id) = picked
                .and_then(|i| themes.get(i))
                .map(|theme| theme.id.clone())
                .filter(|id| id != &current)
            {
                // Antigravity and Zed pair with IBM Plex Sans (real semibold) + Lilex when
                // fonts are untouched; leaving both restores the default pair.
                let settings = &mut self.conv.settings;
                let fonts = (settings.ui_font.as_str(), settings.mono_font.as_str());
                let next_uses_plex = PLEX_THEME_IDS.contains(&theme_id.as_str());
                let cur_uses_plex = PLEX_THEME_IDS.contains(&current.as_str());
                if next_uses_plex && fonts == ("default", "default") {
                    settings.ui_font = PLEX_UI_FONT.to_string();
                    settings.mono_font = PLEX_MONO_FONT.to_string();
                } else if cur_uses_plex
                    && !next_uses_plex
                    && fonts == (PLEX_UI_FONT, PLEX_MONO_FONT)
                {
                    settings.ui_font = "default".to_string();
                    settings.mono_font = "default".to_string();
                }
                crate::theme::set_active_fonts(crate::theme::FontSelection {
                    ui: settings.ui_font.clone(),
                    mono: settings.mono_font.clone(),
                });
                settings.theme_id = theme_id.clone();
                crate::theme::apply_theme(ui.ctx(), &theme_id);
            }

            for (mono, label, help) in [
                (
                    false,
                    "Interface font",
                    Some("Inter and IBM Plex Sans are included."),
                ),
                (
                    true,
                    "Code font",
                    Some("JetBrains Mono and Lilex are included."),
                ),
            ] {
                let options = if mono {
                    crate::theme::mono_font_options()
                } else {
                    crate::theme::ui_font_options()
                };
                let current = if mono {
                    self.conv.settings.mono_font.clone()
                } else {
                    self.conv.settings.ui_font.clone()
                };
                let current_name = options
                    .iter()
                    .find(|opt| opt.id == current)
                    .map(|opt| opt.name.as_str())
                    .unwrap_or("Default");
                let picked = setting_select(ui, ("font", mono), label, help, current_name, || {
                    options
                        .iter()
                        .map(|opt| SelectOption::new(opt.name.clone(), opt.id == current))
                        .collect()
                });
                if let Some(id) = picked
                    .and_then(|i| options.get(i))
                    .map(|opt| opt.id.clone())
                    .filter(|id| id != &current)
                {
                    if mono {
                        self.conv.settings.mono_font = id;
                    } else {
                        self.conv.settings.ui_font = id;
                    }
                    self.apply_font_selection(ui.ctx());
                }
            }

            let current_density = self.conv.settings.ui_density;
            let density_labels: Vec<&str> = crate::settings::UiDensity::ALL
                .iter()
                .map(|d| d.label())
                .collect();
            let density_idx = crate::settings::UiDensity::ALL
                .iter()
                .position(|d| *d == current_density)
                .unwrap_or(0);
            if let Some(i) = setting_segmented(
                ui,
                "appearance_density",
                "Text size",
                Some("Scales the whole window."),
                &density_labels,
                density_idx,
            ) && let Some(density) = crate::settings::UiDensity::ALL.get(i)
            {
                self.conv.settings.ui_density = *density;
                ui.ctx().set_zoom_factor(density.zoom_factor());
            }
        });

        settings_section(ui, "Chat", None, |ui| {
            let current_detail = self.conv.settings.tool_detail;
            let detail_labels: Vec<&str> = crate::settings::ToolDetail::ALL
                .iter()
                .map(|d| d.label())
                .collect();
            let detail_idx = crate::settings::ToolDetail::ALL
                .iter()
                .position(|d| *d == current_detail)
                .unwrap_or(0);
            if let Some(i) = setting_segmented(
                ui,
                "appearance_tool_detail",
                "Tool calls",
                Some(current_detail.description()),
                &detail_labels,
                detail_idx,
            ) && let Some(detail) = crate::settings::ToolDetail::ALL.get(i)
            {
                self.conv.settings.tool_detail = *detail;
            }

            setting_slider(
                ui,
                "Chat width",
                Some("Widest the message column gets on a wide window."),
                &mut self.conv.settings.chat_column_max_width,
                CHAT_COLUMN_WIDTH_MIN..=CHAT_COLUMN_WIDTH_MAX,
                None,
                Some(" px"),
            );
            setting_switch(
                ui,
                &mut self.conv.settings.sidebar_focus_active_project,
                "Collapse other projects when switching",
                Some(
                    "Opening a chat in another project folds the one you left in the sidebar. \
                     Its running and waiting chats stay listed at the top.",
                ),
            );
        });

        settings_section(ui, "While agents work", None, |ui| {
            setting_switch(
                ui,
                &mut self.conv.settings.notify_in_background,
                "Notify me in the background",
                Some(
                    "A desktop notification when a reply finishes or an agent waits for approval \
                     while oxi isn't the focused window.",
                ),
            );
            setting_switch(
                ui,
                &mut self.conv.settings.keep_awake_while_working,
                "Keep the computer awake while an agent works",
                Some("Holds off idle sleep until the turn ends. Closing the lid still sleeps."),
            );
            setting_switch(
                ui,
                &mut self.conv.settings.steer_follow_ups,
                "Send follow-ups into the running response",
                Some(
                    "A message you send while the agent answers reaches it at its next step, \
                     without stopping it (agents that support it). Off: it waits for the response \
                     to finish. Cmd/Ctrl+Enter does the other.",
                ),
            );
        });

        self.render_assistant_hub_section(ui);
    }

    fn render_assistant_hub_section(&mut self, ui: &mut Ui) {
        settings_section(
            ui,
            "Assistant hub",
            Some(
                "First host is primary. Each standby receives a copy of chat, memory and schedules. Add only trusted machines. An empty list follows the current server.",
            ),
            |ui| {
                let mut hosts = self.conv.settings.assistant_hosts.clone();
                let count = hosts.len();
                for (index, host) in self.conv.settings.assistant_hosts.iter().enumerate() {
                    let role = if index == 0 {
                        "Primary: runs the assistant and its schedules."
                    } else {
                        "Standby: keeps a copy, and takes over when the primary is away."
                    };
                    let name = self.hub_host_name(host);
                    setting_row(ui, &name, Some(role), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if icon_button_plain(ui, ICON_CLOSE, CONTROL_HEIGHT, false)
                            .on_hover_text("Remove from the hub")
                            .clicked()
                        {
                            hosts.remove(index);
                        }
                        let last = index + 1 == count;
                        if count > 1
                            && icon_button_plain_enabled(
                                ui,
                                ICON_ANGLE_DOWN,
                                CONTROL_HEIGHT,
                                false,
                                !last,
                            )
                            .on_hover_text("Lower priority")
                            .clicked()
                        {
                            hosts.swap(index, index + 1);
                        }
                        if count > 1
                            && icon_button_plain_enabled(
                                ui,
                                ICON_ANGLE_UP,
                                CONTROL_HEIGHT,
                                false,
                                index > 0,
                            )
                            .on_hover_text("Higher priority")
                            .clicked()
                        {
                            hosts.swap(index, index - 1);
                        }
                    });
                }
                let addable: Vec<String> = std::iter::once("local")
                    .chain(self.conv.servers.servers.iter().map(|s| s.host.as_str()))
                    .filter(|host| !hosts.iter().any(|h| h == host))
                    .map(str::to_string)
                    .collect();
                if !addable.is_empty() {
                    setting_item(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for host in addable {
                                let name = self.hub_host_name(&host);
                                if ghost_button_icon(ui, ICON_PLUS, &name, false)
                                    .on_hover_text("Add to the hub")
                                    .clicked()
                                {
                                    hosts.push(host);
                                }
                            }
                        });
                    });
                }
                let settings = &mut self.conv.settings;
                let previous = settings.assistant_cron_secondary.clone();
                if hosts != settings.assistant_hosts {
                    settings.set_primary_assistant_host(hosts.first().cloned());
                    settings.assistant_hosts = hosts;
                    settings.assistant_cron_secondary = None;
                }
                if settings.assistant_hosts.len() > 1 {
                    setting_switch(
                        ui,
                        &mut settings.assistant_manual_failover,
                        "Manual failover only",
                        Some("Off: a standby takes over after 28 seconds without the primary."),
                    );
                    settings_disclosure(ui, "Secondary schedules", &[], |ui| {
                        let standbys: Vec<String> = settings
                            .assistant_hosts
                            .iter()
                            .skip(1)
                            .filter(|h| *h != "local")
                            .cloned()
                            .collect();
                        let current = settings
                            .assistant_cron_secondary
                            .clone()
                            .unwrap_or_else(|| "Off".to_string());
                        if let Some(picked) = setting_select(
                            ui,
                            "assistant_cron_secondary",
                            "Runs schedules when the primary is down",
                            Some(
                                "Choose one always-on server. It must first reach the primary \
                                 over TCP; after 15 minutes of timeouts it runs the schedules. A \
                                 split network can still make both run them.",
                            ),
                            &current,
                            || {
                                std::iter::once("Off".to_string())
                                    .chain(standbys.iter().cloned())
                                    .map(|name| {
                                        let selected = name == current;
                                        SelectOption::new(name, selected)
                                    })
                                    .collect()
                            },
                        ) {
                            settings.assistant_cron_secondary =
                                picked.checked_sub(1).and_then(|i| standbys.get(i).cloned());
                        }
                        if settings.assistant_cron_secondary.is_some() {
                            setting_row(
                                ui,
                                "Primary address",
                                Some("IP and TCP port, as the secondary sees them."),
                                |ui| {
                                    settings_text_field_width(
                                        ui,
                                        &mut settings.assistant_primary_probe,
                                        "192.168.1.10:22",
                                        CONTROL_W,
                                    )
                                },
                            );
                            if settings
                                .assistant_primary_probe
                                .parse::<std::net::SocketAddr>()
                                .is_err()
                            {
                                ui.label(
                                    egui::RichText::new("Off until this is a valid IP:port.")
                                        .size(FS_TINY)
                                        .color(c_warning_fg()),
                                );
                            }
                        }
                    });
                }
                if previous != settings.assistant_cron_secondary
                    && settings.assistant_cron_retiring.is_none()
                {
                    settings.assistant_cron_retiring = previous;
                }
                if let Some(host) = &settings.assistant_cron_retiring {
                    ui.colored_label(c_warning_fg(),format!("Waiting for {host} to confirm schedules are off before arming another server."));
                }
                if self.conv.settings.assistant_hosts.len() > 1 {
                    setting_item(ui, |ui| self.hub_banner(ui, true));
                }
            },
        );
    }

    fn hub_host_name(&self, host: &str) -> String {
        if host == "local" {
            "This computer".to_string()
        } else {
            self.conv.servers.display_name(host)
        }
    }
}
