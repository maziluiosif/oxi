//! Settings the assistant changed (`settings_changed` with a merge `patch`, see
//! `crate::headless::assistant::settings`), taken by the desktop app at once.
//!
//! The local server writes the same `settings.json` the app keeps in memory, so its patch is
//! merged in whole: the app would otherwise show the old values and write them back on its
//! next save. From the server that hosts the user's assistant, only this device's look and
//! behaviour is taken ([`crate::settings::registry::app_patch`]), since that is what the user
//! meant when they asked for dark mode on the app they are looking at.

use serde_json::Value;

use super::OxiApp;
use super::remote::LOCAL_MACHINE;
use crate::settings::patch::is_empty_patch;
use crate::settings::registry;

impl OxiApp {
    pub(super) fn adopt_assistant_settings(&mut self, host: &str, params: &Value) {
        let Some(patch) = params.get("patch").filter(|p| p.is_object()) else {
            return;
        };
        let local = host == LOCAL_MACHINE;
        let patch = if local {
            let mut patch = patch.clone();
            if params["reload_connectors"] == true {
                patch["mcp_servers"] =
                    serde_json::json!(crate::settings::AppSettings::load().mcp_servers);
            }
            patch
        } else if params["origin"] == "assistant" && self.assistant_daemon_host() == host {
            registry::app_patch(patch)
        } else {
            return;
        };
        if is_empty_patch(&patch) {
            return;
        }
        let next = match registry::merge_patch(&self.conv.settings, &patch) {
            Ok(next) => next,
            Err(e) => {
                log::warn!("settings from {host:?} not applied: {e}");
                return;
            }
        };
        // Keep the Settings page from seeing the change as an unsaved edit of its own.
        if let Some(original) = self.conv.settings_page.original.as_ref()
            && let Ok(original) = registry::merge_patch(original, &patch)
        {
            self.conv.settings_page.original = Some(original);
        }
        self.conv.settings = next;
        let ctx = self.conv.git_ctx.clone();
        crate::theme::set_active_fonts(crate::theme::FontSelection {
            ui: self.conv.settings.ui_font.clone(),
            mono: self.conv.settings.mono_font.clone(),
        });
        crate::theme::apply_theme(&ctx, &self.conv.settings.theme_id);
        ctx.set_zoom_factor(self.conv.settings.ui_density.zoom_factor());
        if !local {
            // Persist only the committed state, leaving an open Settings draft alone.
            // Saving a device preference must not remember the current chat as a project default.
            let committed = self
                .conv
                .settings_page
                .original
                .as_ref()
                .unwrap_or(&self.conv.settings);
            if let Err(error) = committed.save() {
                self.run_state_mut(self.active_session_key()).stream_error =
                    Some(format!("Save settings: {error}"));
            }
        }
        ctx.request_repaint();
    }
}
