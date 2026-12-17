//! About, updates, and diagnostics settings page.

use eframe::egui::{self, RichText, Ui};

use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, ghost_button_icon, setting_item, setting_row, setting_switch,
    settings_disclosure, settings_section, settings_section_title, show_toast,
};

use super::super::OxiApp;
use super::super::state::UpdateInstall;

/// License texts shipped with the bundled fonts (see `assets/fonts/README.md`).
const FONT_LICENSES: &[(&str, &str)] = &[
    ("Inter", include_str!("../../../assets/fonts/Inter-OFL.txt")),
    (
        "JetBrains Mono",
        include_str!("../../../assets/fonts/JetBrainsMono-OFL.txt"),
    ),
    (
        "IBM Plex Sans",
        include_str!("../../../assets/fonts/IBMPlexSans-OFL.txt"),
    ),
    ("Lilex", include_str!("../../../assets/fonts/Lilex-OFL.txt")),
    (
        "Noto Sans, Noto Emoji, scripts and symbols",
        include_str!("../../../assets/fonts/NotoScripts-OFL.txt"),
    ),
    (
        "Ubuntu Mono",
        include_str!("../../../assets/fonts/UbuntuMono-UFL.txt"),
    ),
    (
        "Symbols Nerd Font",
        include_str!("../../../assets/fonts/SymbolsNerdFont-LICENSE.txt"),
    ),
];

impl OxiApp {
    pub(super) fn render_settings_about_panel(&mut self, ui: &mut Ui) {
        settings_section_title(
            ui,
            "About",
            Some(&format!(
                "oxi {} \u{00b7} coding agent chat",
                crate::update::APP_VERSION
            )),
        );

        settings_section(
            ui,
            "Updates",
            Some("Checked at startup and every few hours against the latest GitHub release."),
            |ui| {
                let status = if self.conv.update.checking {
                    "Checking\u{2026}".to_owned()
                } else if self.update_available().is_some() {
                    String::new()
                } else {
                    match &self.conv.update.result {
                        Some(Ok(_)) => "You're up to date.".to_owned(),
                        Some(Err(_)) => "Couldn't check for updates.".to_owned(),
                        None => String::new(),
                    }
                };
                let version = format!("Version {}", crate::update::APP_VERSION);
                setting_row(ui, &version, Some(&status), |ui| {
                    if ui
                        .add_enabled(
                            !self.conv.update.checking,
                            crate::ui::chrome::ghost_button_widget("Check for updates", false),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.ensure_update_checked(ui.ctx(), true);
                    }
                });
                if !self.conv.update.checking
                    && let Some(info) = self.update_available().cloned()
                {
                    setting_item(ui, |ui| {
                        ui.horizontal_wrapped(|ui| self.render_update_install(ui, &info));
                    });
                }
                if let Some(pending) = crate::update::revertible() {
                    let ready = matches!(self.conv.update.install, UpdateInstall::Ready { .. });
                    setting_row(
                        ui,
                        &format!("Previous version v{} is kept", pending.from),
                        Some(
                            "Until this version has run for a while, the one before it stays on \
                             disk so a bad update can be undone without a download.",
                        ),
                        |ui| {
                            if !ready
                                && crate::ui::chrome::ghost_button(
                                    ui,
                                    &format!("Revert to v{}", pending.from),
                                    false,
                                )
                                .clicked()
                            {
                                self.revert_update();
                            }
                        },
                    );
                }
                if matches!(self.conv.update.install, UpdateInstall::Ready { .. })
                    && self.update_available().is_none()
                {
                    setting_row(ui, "Restart to finish", None, |ui| {
                        if ui
                            .add(crate::ui::chrome::primary_button_widget("Restart now"))
                            .clicked()
                        {
                            self.restart_to_update(ui.ctx());
                        }
                    });
                }
                if let UpdateInstall::Failed { error, .. } = &self.conv.update.install {
                    setting_item(ui, |ui| {
                        alert_banner(ui, &format!("Update failed: {error}"), true);
                    });
                }
                if crate::update::can_self_update() {
                    setting_switch(
                        ui,
                        &mut self.conv.settings.auto_update,
                        "Install updates automatically",
                        Some(
                            "Downloaded in the background; they take effect the next time oxi starts.",
                        ),
                    );
                }
                setting_row(ui, "Links", None, |ui| {
                    if ghost_button_icon(ui, ICON_EXTERNAL, "Changelog", false).clicked() {
                        let _ = webbrowser::open(&format!(
                            "{}/blob/master/CHANGELOG.md",
                            crate::update::REPO_URL
                        ));
                    }
                    if ghost_button_icon(ui, ICON_EXTERNAL, "GitHub", false).clicked() {
                        let _ = webbrowser::open(crate::update::REPO_URL);
                    }
                });
            },
        );

        let config_path = crate::settings::AppSettings::config_path();
        let config_dir = config_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_path_buf();
        settings_section(ui, "Diagnostics", None, |ui| {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "OS: {} \u{00b7} {}\nConfig: {}\nWorkspace: {}",
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    config_dir.display(),
                    self.active_workspace().root_path
                ))
                .size(FS_TINY)
                .monospace()
                .color(c_text_muted()),
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ghost_button_icon(ui, ICON_COPY, "Copy diagnostics", false).clicked() {
                    let report = format!(
                        "oxi {}\nOS: {} {}\nConfig: {}\nWorkspace: {}\nProvider: {}\nModel: {}\nGit repository: {}",
                        crate::update::APP_VERSION,
                        std::env::consts::OS,
                        std::env::consts::ARCH,
                        config_dir.display(),
                        self.active_workspace().root_path,
                        self.conv.settings.active_provider.label(),
                        self.conv.settings.active_config().model_id,
                        self.conv.git.repo,
                    );
                    ui.ctx().copy_text(report);
                    show_toast(ui.ctx(), "Diagnostics copied");
                }
                if crate::ui::chrome::ghost_button(ui, "Open config folder", false).clicked() {
                    crate::os_open::open_path(&config_dir);
                }
                let log = crate::logging::log_path();
                if log.is_file() && crate::ui::chrome::ghost_button(ui, "Open log", false).clicked()
                {
                    crate::os_open::open_path(&log);
                }
                let crash_log = crate::logging::crash_log_path();
                if crash_log.is_file()
                    && crate::ui::chrome::ghost_button(ui, "Open crash log", false).clicked()
                {
                    crate::os_open::open_path(&crash_log);
                }
            });
            ui.add_space(10.0);
        });

        settings_section(ui, "Keyboard shortcuts", None, |ui| {
            let keys = crate::app::commands::shortcut_label(
                egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
                egui::Key::Slash,
            );
            setting_row(
                ui,
                "All shortcuts",
                Some(&format!(
                    "Every menu command and composer key in one searchable sheet ({keys} from \
                     anywhere)."
                )),
                |ui| {
                    if crate::ui::chrome::ghost_button(ui, "Show shortcuts", false).clicked() {
                        self.toggle_shortcuts_sheet();
                    }
                },
            );
        });

        settings_section(ui, "Bundled font licenses", None, |ui| {
            for &(name, license) in FONT_LICENSES {
                settings_disclosure(ui, name, &[], |ui| {
                    ui.label(RichText::new(license).size(FS_TINY).color(c_text_muted()));
                    ui.add_space(8.0);
                });
            }
        });
    }
}

impl OxiApp {
    /// The "update available" row: install progress, restart, or the install / release buttons.
    fn render_update_install(&mut self, ui: &mut Ui, info: &crate::update::ReleaseInfo) {
        let ready = matches!(
            &self.conv.update.install,
            UpdateInstall::Ready { version, .. } if *version == info.version
        );
        let installing = matches!(self.conv.update.install, UpdateInstall::Installing(_));
        let status = if ready {
            format!("v{} installed", info.version)
        } else if installing {
            format!("Installing v{}\u{2026}", info.version)
        } else {
            format!("Update available: v{}", info.version)
        };
        ui.label(strong_rich(status, FS_TINY, c_accent()));
        ui.add_space(6.0);
        if ready {
            if ui
                .add(crate::ui::chrome::primary_button_widget("Restart now"))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.restart_to_update(ui.ctx());
            }
        } else if !installing
            && crate::update::can_self_update()
            && ui
                .add(crate::ui::chrome::primary_button_widget("Install"))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        {
            self.install_update(ui.ctx(), true);
        }
        if crate::ui::chrome::ghost_button(ui, "View release", false).clicked() {
            let _ = webbrowser::open(&info.html_url);
        }
    }
}
