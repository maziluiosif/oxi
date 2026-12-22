//! Persistent bottom status bar: thin strip below the terminal panel with quick
//! toggles for the chats/explorer/search sidebar, Settings, terminal/git panels, the active chat's
//! context and usage limits, and the current git branch.

use eframe::egui::{self, Align, Layout, Stroke};

use crate::theme::*;

use super::OxiApp;

const STATUS_BAR_H: f32 = 24.0;

impl OxiApp {
    /// Render the bottom status bar (call before the terminal panel / `CentralPanel`
    /// so it claims the very bottom strip of the window).
    pub(crate) fn render_status_bar(&mut self, ui: &mut egui::Ui) {
        use crate::app::git_panel::GitTab;

        egui::Panel::bottom("status_bar")
            .resizable(false)
            .exact_size(STATUS_BAR_H)
            .frame(
                egui::Frame::new()
                    .fill(c_bg_sidebar())
                    .stroke(Stroke::new(1.0, c_border_subtle()))
                    .inner_margin(egui::Margin::symmetric(6, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let file_shown = self.conv.editor.active.is_some()
                        && !self.conv.settings_page.open
                        && !self.conv.editor.diff_tab_active;
                    let key_b =
                        super::commands::shortcut_label(egui::Modifiers::COMMAND, egui::Key::B);
                    let key_e =
                        super::commands::shortcut_label(egui::Modifiers::COMMAND, egui::Key::E);
                    let key_sf = super::commands::shortcut_label(
                        egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
                        egui::Key::F,
                    );
                    let key_sb = super::commands::shortcut_label(
                        egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
                        egui::Key::B,
                    );
                    let key_comma =
                        super::commands::shortcut_label(egui::Modifiers::COMMAND, egui::Key::Comma);
                    let key_term = super::commands::shortcut_label(
                        if cfg!(target_os = "macos") {
                            egui::Modifiers::CTRL
                        } else {
                            egui::Modifiers::COMMAND
                        },
                        egui::Key::Backtick,
                    );

                    self.render_server_picker(ui);
                    status_bar_divider(ui);

                    // Settings takes over the window, so no sidebar view reads as active.
                    let settings_on = self.conv.settings_page.open;
                    let sidebar_on = !settings_on
                        && self.conv.sidebar.open
                        && self.conv.sidebar.mode == crate::app::state::SidebarMode::Chats;
                    if crate::ui::chrome::icon_button_plain(ui, ICON_MENU, 20.0, sidebar_on)
                        .on_hover_text(if sidebar_on {
                            format!("Chats view active — click to hide ({key_b})")
                        } else {
                            format!("Chats view ({key_b})")
                        })
                        .clicked()
                    {
                        self.request_settings_exit(
                            crate::app::state::SettingsExitAction::ToggleSidebar,
                        );
                    }

                    let explorer_on = !settings_on
                        && self.conv.sidebar.open
                        && self.conv.sidebar.mode == crate::app::state::SidebarMode::Explorer;
                    if crate::ui::chrome::icon_button_plain(ui, ICON_EXPLORER, 20.0, explorer_on)
                        .on_hover_text(if explorer_on {
                            format!("Files explorer active — click to hide ({key_e})")
                        } else {
                            format!("Files explorer ({key_e})")
                        })
                        .clicked()
                    {
                        self.request_settings_exit(
                            crate::app::state::SettingsExitAction::ToggleExplorer,
                        );
                    }

                    let search_on = !settings_on
                        && self.conv.sidebar.open
                        && self.conv.sidebar.mode == crate::app::state::SidebarMode::Search;
                    if crate::ui::chrome::icon_button_plain(ui, ICON_SEARCH, 20.0, search_on)
                        .on_hover_text(if search_on {
                            format!("Search view active — click to hide ({key_sf})")
                        } else {
                            format!("Search in files ({key_sf})")
                        })
                        .clicked()
                    {
                        self.request_settings_exit(
                            crate::app::state::SettingsExitAction::ShowSearch { toggle: true },
                        );
                    }

                    // Settings sits with the views it replaces, VS Code's gear at the foot
                    // of the activity bar: reachable from every view, even with the
                    // sidebar hidden.
                    let settings_btn =
                        crate::ui::chrome::icon_button_plain(ui, ICON_SETTINGS, 20.0, settings_on)
                            .on_hover_text(if settings_on {
                                "Close settings (Esc)".to_string()
                            } else if self.conv.servers.has_remote() {
                                format!(
                                    "App settings ({key_comma}) · Right-click for server settings"
                                )
                            } else {
                                format!("Settings ({key_comma})")
                            });
                    if settings_btn.clicked() {
                        self.toggle_settings_page();
                    }
                    if self.conv.servers.has_remote() {
                        crate::ui::chrome::context_menu(&settings_btn, |ui| {
                            if ui.button("App settings").clicked() {
                                self.open_settings_for(super::servers::SettingsScope::App);
                                ui.close();
                            }
                            let active_label = match &self.conv.servers.active {
                                super::servers::ServerScope::Local => {
                                    "Server settings (This computer)".to_string()
                                }
                                super::servers::ServerScope::Remote { host } => format!(
                                    "Server settings ({})",
                                    self.conv.servers.display_name(host)
                                ),
                            };
                            if ui.button(active_label).clicked() {
                                let scope = super::servers::SettingsScope::Server(
                                    self.conv.servers.active.clone(),
                                );
                                self.open_settings_for(scope);
                                ui.close();
                            }
                        });
                    }

                    if file_shown || !settings_on {
                        status_bar_divider(ui);
                    }
                    if file_shown {
                        self.render_caret_status(ui);
                        if !settings_on {
                            ui.add_space(10.0);
                        }
                    }
                    if !settings_on {
                        self.render_chat_status(ui);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let activity_on = super::activity_window::activity_window_open(ui.ctx());
                        let recording = self.conv.settings.activity_log_enabled;
                        if crate::ui::chrome::icon_button_plain(
                            ui,
                            ICON_ACTIVITY,
                            20.0,
                            activity_on || recording,
                        )
                        .on_hover_text(if recording {
                            "Activity log (recording)"
                        } else {
                            "Activity log: inspect raw requests, responses and tool calls"
                        })
                        .clicked()
                        {
                            super::activity_window::toggle_activity_window(ui.ctx());
                        }
                        let term_on = self.conv.terminal_panel.open;
                        if crate::ui::chrome::icon_button_plain(ui, ICON_TERMINAL, 20.0, term_on)
                            .on_hover_text(format!("Toggle terminal panel ({key_term})"))
                            .clicked()
                        {
                            self.request_settings_exit(
                                crate::app::state::SettingsExitAction::ToggleTerminal,
                            );
                        }
                        let key_browser = super::commands::shortcut_label(
                            egui::Modifiers::COMMAND.plus(egui::Modifiers::ALT),
                            egui::Key::B,
                        );
                        let browser_snap = crate::browser::BrowserManager::shared().ui_snapshot();
                        let browser_on = !settings_on && self.right_sidebar_browser_shown();
                        let browser_hover = if browser_snap.error_count > 0 {
                            format!(
                                "Toggle built-in browser ({key_browser}) · {} error(s)",
                                browser_snap.error_count
                            )
                        } else if browser_snap.running {
                            format!("Toggle built-in browser ({key_browser}) · running")
                        } else {
                            format!("Toggle built-in browser ({key_browser})")
                        };
                        if crate::ui::chrome::icon_button_plain(
                            ui,
                            ICON_GLOBE,
                            20.0,
                            browser_on || browser_snap.agent_activity.is_some(),
                        )
                        .on_hover_text(browser_hover)
                        .clicked()
                        {
                            self.request_settings_exit(
                                crate::app::state::SettingsExitAction::ToggleBrowserPanel,
                            );
                        }
                        if file_shown || self.conv.git.repo || self.update_available().is_some() {
                            status_bar_divider(ui);
                        }

                        if file_shown {
                            ui.add_space(8.0);
                            self.render_file_status(ui);
                            ui.add_space(12.0);
                        }
                        self.render_update_status(ui);

                        if self.conv.git.repo {
                            self.render_pr_pill(ui);
                            let branches_on = self.right_sidebar_git_shown()
                                && self.conv.git_ui.tab == GitTab::Branches;
                            let mut label = self.conv.git.branch.clone();
                            if self.conv.git.ahead > 0 {
                                label.push_str(&format!(" \u{2191}{}", self.conv.git.ahead));
                            }
                            if self.conv.git.behind > 0 {
                                label.push_str(&format!(" \u{2193}{}", self.conv.git.behind));
                            }
                            let bg_slot = ui.painter().add(egui::Shape::Noop);
                            let branch_max_w = (ui.available_width() * 0.35).clamp(72.0, 220.0);
                            let branch_resp = ui
                                .add_sized(
                                    [
                                        branch_max_w.min(
                                            ui.painter()
                                                .layout_no_wrap(
                                                    label.clone(),
                                                    egui::FontId::proportional(FS_TINY),
                                                    c_text_muted(),
                                                )
                                                .size()
                                                .x
                                                + 18.0,
                                        ),
                                        18.0,
                                    ],
                                    egui::Label::new(crate::ui::chrome::icon_label_job(
                                        ICON_BRANCH,
                                        &label,
                                        FS_TINY,
                                        if branches_on {
                                            c_accent()
                                        } else {
                                            c_text_muted()
                                        },
                                    ))
                                    .truncate()
                                    .show_tooltip_when_elided(false)
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(if branches_on {
                                    format!("{label}\nHide git panel ({key_sb})")
                                } else {
                                    format!("{label}\nOpen git branches ({key_sb})")
                                });
                            crate::ui::chrome::paint_status_bar_hover(
                                ui,
                                bg_slot,
                                branch_resp.rect,
                                &branch_resp,
                                branches_on,
                            );
                            if branch_resp.clicked() {
                                self.request_settings_exit(
                                    crate::app::state::SettingsExitAction::ToggleGitBranches,
                                );
                            }
                        }
                    });
                });
            });
    }
}

impl OxiApp {
    /// "Restart to update" once a new release is installed; progress while it downloads; a link
    /// to About when an update exists that oxi will not install by itself.
    fn render_update_status(&mut self, ui: &mut egui::Ui) {
        use crate::app::state::UpdateInstall;

        let (label, hover, accent) = match &self.conv.update.install {
            UpdateInstall::Ready { version, .. } => (
                format!("Restart to update to v{version}"),
                if self.any_waiting_response() {
                    format!("v{version} is installed. Restarting stops the running reply.")
                } else {
                    format!("v{version} is installed. Restart oxi to use it.")
                },
                true,
            ),
            UpdateInstall::Installing(version) => (
                format!("Updating to v{version}\u{2026}"),
                "Downloading the update in the background".to_owned(),
                false,
            ),
            _ => match self.update_available() {
                Some(info) => (
                    format!("v{} available", info.version),
                    "Open About to update".to_owned(),
                    true,
                ),
                None => return,
            },
        };
        let bg_slot = ui.painter().add(egui::Shape::Noop);
        let response = ui
            .add(
                egui::Label::new(egui::RichText::new(label).size(FS_TINY).color(if accent {
                    c_accent()
                } else {
                    c_text_muted()
                }))
                .sense(egui::Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(hover);
        crate::ui::chrome::paint_status_bar_hover(ui, bg_slot, response.rect, &response, false);
        if response.clicked() {
            if matches!(self.conv.update.install, UpdateInstall::Ready { .. }) {
                self.restart_to_update(ui.ctx());
            } else {
                self.conv.settings_page.tab = crate::app::state::SettingsTab::About;
                self.open_settings_page();
            }
        }
        ui.add_space(6.0);
    }
}

fn status_bar_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(7.0, 12.0), egui::Sense::hover());
    ui.painter().vline(
        rect.center().x,
        rect.y_range(),
        Stroke::new(1.0, c_border_subtle()),
    );
}
