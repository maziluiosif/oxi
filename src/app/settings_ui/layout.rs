//! Settings page scaffolding: the sidebar/header/body layout, tab dispatch, and the
//! small pill/chip widgets shared across the other settings submodules.

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Stroke, Ui,
};

use crate::theme::*;
use crate::ui::chrome::{ghost_button, primary_button, settings_nav_row};

use super::super::OxiApp;
use super::super::remote::RemoteSettingsStatus;
use super::super::servers::{ServerScope, SettingsScope};
use super::super::state::{SettingsExitAction, SettingsTab};
use crate::settings::LlmProviderKind;

const SETTINGS_CONTENT_MAX: f32 = 720.0;
const SAVE_BAR_H: f32 = 52.0;
/// Quiet time after the last keystroke or click before a settings change is written.
const AUTOSAVE_QUIET_SECS: f64 = 0.6;
/// How long the "Saved" chip stays fully visible, then how long it takes to fade out.
const SAVED_CHIP_HOLD_SECS: f64 = 1.4;
const SAVED_CHIP_FADE_SECS: f64 = 0.4;

/// Opacity of the "Saved" chip `age` seconds after the save (0 once it has faded out).
fn saved_chip_alpha(age: f64) -> f32 {
    if age < SAVED_CHIP_HOLD_SECS {
        1.0
    } else {
        (1.0 - (age - SAVED_CHIP_HOLD_SECS) / SAVED_CHIP_FADE_SECS).clamp(0.0, 1.0) as f32
    }
}

/// One settings-sidebar section: a caption + the navigation rows under it.
struct SettingsNavGroup {
    caption: &'static str,
    items: &'static [(SettingsTab, &'static str, &'static str)],
}

/// Grouped navigation keeps related pages together instead of dumping every tab in one list.
const SETTINGS_NAV: &[SettingsNavGroup] = &[
    SettingsNavGroup {
        caption: "App",
        items: &[
            (SettingsTab::Appearance, ICON_APPEARANCE, "General"),
            (SettingsTab::Editor, ICON_FILE, "Editor & terminal"),
            (SettingsTab::Voice, ICON_MIC, "Voice"),
        ],
    },
    SettingsNavGroup {
        caption: "AI & Agents",
        items: &[
            (SettingsTab::Providers, ICON_PROVIDERS, "Providers"),
            (SettingsTab::ImageGen, ICON_IMAGE, "Image generation"),
            (SettingsTab::Agent, ICON_TOOLS, "Tools"),
            (SettingsTab::Connectors, ICON_PLUG, "Connectors"),
            (SettingsTab::Permissions, ICON_SHIELD, "Permissions"),
            (SettingsTab::Prompts, ICON_PROMPTS, "Prompts"),
        ],
    },
    SettingsNavGroup {
        caption: "Connections",
        items: &[
            (SettingsTab::GitHub, ICON_GIT, "Git & GitHub"),
            (SettingsTab::Server, ICON_SERVER, "Server & phone"),
        ],
    },
    SettingsNavGroup {
        caption: "System",
        items: &[
            (SettingsTab::Storage, ICON_HARDDISK, "Storage"),
            (SettingsTab::About, ICON_INFO, "About"),
        ],
    },
];

impl SettingsTab {
    /// True for tabs that configure a server's agents, providers, tools, connectors, and Git;
    /// false for desktop-client UX tabs (Appearance, Editor, Voice, Storage, About).
    pub(crate) fn is_server_tab(self) -> bool {
        matches!(
            self,
            Self::Providers
                | Self::ImageGen
                | Self::Agent
                | Self::Connectors
                | Self::Permissions
                | Self::Prompts
                | Self::GitHub
                | Self::Server
        )
    }
}

impl OxiApp {
    /// True when the Settings page is currently targeting a remote SSH host.
    pub(crate) fn is_remote_settings_scope(&self) -> bool {
        self.conv.settings_page.scope.is_remote()
    }

    /// Host name when the Settings page is targeting a remote SSH host.
    pub(crate) fn remote_settings_host(&self) -> Option<&str> {
        self.conv.settings_page.scope.remote_host()
    }

    /// Metadata (`providers`, `has_github_token`, `has_image_gen_key`, `mcp_secrets`) for the
    /// remote host currently open in Settings.
    pub(crate) fn remote_settings_meta(&self) -> Option<&serde_json::Value> {
        let host = self.remote_settings_host()?;
        self.remote.settings.get(host).map(|c| &c.meta)
    }

    /// True when Settings should split App tabs from Server tabs (whenever remote servers exist,
    /// or the user explicitly opened Server Settings).
    fn settings_scope_split_active(&self) -> bool {
        self.conv.servers.has_remote() || self.conv.settings_page.scope.is_server()
    }

    /// Whether `tab` belongs in the currently selected Settings scope.
    fn settings_tab_in_scope(&self, tab: SettingsTab) -> bool {
        if !self.settings_scope_split_active() {
            return true;
        }
        match self.conv.settings_page.scope {
            SettingsScope::App => !tab.is_server_tab(),
            SettingsScope::Server(_) => tab.is_server_tab(),
        }
    }

    fn ensure_tab_matches_scope(&mut self) {
        if !self.settings_tab_in_scope(self.conv.settings_page.tab) {
            self.conv.settings_page.tab = match self.conv.settings_page.scope {
                SettingsScope::App => SettingsTab::Appearance,
                SettingsScope::Server(_) => SettingsTab::Providers,
            };
            self.conv.settings_page.provider_detail_open = false;
        }
    }

    /// Run `f` with `self.conv.settings` and `self.conv.settings_page.original` temporarily
    /// swapped with the active remote host's cached settings when editing a remote server.
    /// Always swaps back before returning.
    pub(crate) fn with_settings_scope<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let remote_host = self
            .conv
            .settings_page
            .scope
            .remote_host()
            .map(str::to_string);
        let can_swap = remote_host.as_deref().is_some_and(|h| {
            self.remote
                .settings
                .get(h)
                .is_some_and(|c| c.status == RemoteSettingsStatus::Ready)
        });
        if !can_swap {
            return f(self);
        }
        let host = remote_host.expect("checked above");
        let (mut remote_current, mut remote_original) = {
            let cache = self.remote.settings.get_mut(&host).expect("checked above");
            (
                std::mem::take(&mut cache.current),
                std::mem::take(&mut cache.original),
            )
        };
        let mut saved_local_original = self.conv.settings_page.original.take();
        std::mem::swap(&mut self.conv.settings, &mut remote_current);
        self.conv.settings_page.original = Some(remote_original);
        self.conv.settings_page.swapped = true;

        let result = f(self);

        self.conv.settings_page.swapped = false;
        std::mem::swap(&mut self.conv.settings, &mut remote_current);
        remote_original = self
            .conv
            .settings_page
            .original
            .take()
            .unwrap_or_else(|| remote_current.clone());
        self.conv.settings_page.original = saved_local_original.take();
        if let Some(cache) = self.remote.settings.get_mut(&host) {
            cache.current = remote_current;
            cache.original = remote_original;
        }
        result
    }

    pub(crate) fn open_settings_page(&mut self) {
        self.open_settings_for(SettingsScope::App);
    }

    /// Open the Settings page directly in `scope` (App Settings, Local Server Settings, or a
    /// remote SSH host's Server Settings).
    pub(crate) fn open_settings_for(&mut self, scope: SettingsScope) {
        if self.conv.settings_page.open {
            self.switch_settings_scope(scope);
            return;
        }
        if self.conv.settings_page.original.is_none() {
            self.conv.settings_page.original = Some(self.conv.settings.clone());
        }
        self.conv.settings_page.scope = scope.clone();
        self.conv.settings_page.save_error = None;
        self.conv.settings_page.search.clear();
        self.conv.settings_page.open = true;
        self.ensure_tab_matches_scope();
        if let Some(host) = scope.remote_host() {
            self.remote_fetch_settings(host);
        }
    }

    /// Switch the open Settings page between App Settings and any Server's Settings, flushing
    /// pending edits on the previous scope first.
    pub(crate) fn switch_settings_scope(&mut self, target: SettingsScope) {
        if self.conv.settings_page.scope == target {
            if let Some(host) = target.remote_host() {
                let needs_load = self
                    .remote
                    .settings
                    .get(host)
                    .is_none_or(|c| c.status != RemoteSettingsStatus::Ready);
                if needs_load {
                    self.remote_fetch_settings(host);
                }
            }
            return;
        }
        // Flush pending edits in the outgoing scope before switching.
        self.with_settings_scope(|app| {
            if app.settings_dirty() {
                let _ = app.save_settings_page();
            }
        });
        self.conv.settings_page.scope = target.clone();
        self.conv.settings_page.save_error = None;
        self.conv.settings_page.saved_at = None;
        if self.conv.settings_page.tab != SettingsTab::Providers {
            self.conv.settings_page.provider_detail_open = false;
        }
        self.conv.settings_page.key_edited = None;
        self.conv.settings_page.key_first = None;
        // A connector form or sign-in belongs to the machine it was started for.
        self.conv.settings_page.connectors = Default::default();
        self.ensure_tab_matches_scope();
        if let Some(host) = target.remote_host() {
            let needs_load = self
                .remote
                .settings
                .get(host)
                .is_none_or(|c| c.status != RemoteSettingsStatus::Ready || c.stale);
            if needs_load {
                self.remote_fetch_settings(host);
            }
        }
    }

    /// Open Settings, or leave it (asking about unsaved changes) when it is already open:
    /// the status-bar gear and Cmd/Ctrl+, both toggle.
    pub(crate) fn toggle_settings_page(&mut self) {
        if self.conv.settings_page.open {
            self.request_settings_exit(SettingsExitAction::BackToChat);
        } else {
            self.open_settings_page();
        }
    }

    pub(crate) fn settings_dirty(&self) -> bool {
        self.conv
            .settings_page
            .original
            .as_ref()
            .is_some_and(|original| original != &self.conv.settings)
    }

    fn settings_tab_dirty(&self, tab: SettingsTab) -> bool {
        let Some(orig) = self.conv.settings_page.original.as_ref() else {
            return false;
        };
        let cur = &self.conv.settings;
        match tab {
            SettingsTab::Appearance => {
                cur.theme_id != orig.theme_id
                    || cur.ui_density != orig.ui_density
                    || cur.tool_detail != orig.tool_detail
                    || cur.ui_font != orig.ui_font
                    || cur.mono_font != orig.mono_font
                    || cur.chat_column_max_width != orig.chat_column_max_width
                    || cur.sidebar_focus_active_project != orig.sidebar_focus_active_project
                    || cur.notify_in_background != orig.notify_in_background
                    || cur.keep_awake_while_working != orig.keep_awake_while_working
                    || cur.steer_follow_ups != orig.steer_follow_ups
                    || cur.primary_assistant_host != orig.primary_assistant_host
                    || cur.assistant_hosts != orig.assistant_hosts
                    || cur.assistant_manual_failover != orig.assistant_manual_failover
                    || cur.assistant_primary_probe != orig.assistant_primary_probe
                    || cur.assistant_cron_retiring != orig.assistant_cron_retiring
                    || cur.assistant_cron_secondary != orig.assistant_cron_secondary
            }
            SettingsTab::Editor => {
                cur.editor != orig.editor || cur.windows_terminal != orig.windows_terminal
            }
            SettingsTab::Voice => cur.dictation != orig.dictation,
            SettingsTab::Providers => {
                cur.active_provider != orig.active_provider
                    || cur.providers != orig.providers
                    || cur.disabled_providers != orig.disabled_providers
                    || cur.local_hf != orig.local_hf
                    || cur.router != orig.router
                    || cur.orchestrator != orig.orchestrator
                    || cur.context_window_default != orig.context_window_default
                    || crate::settings::OXI_TOOLS
                        .iter()
                        .filter(|t| t.group == crate::settings::OxiToolGroup::Orchestrator)
                        .any(|t| cur.oxi_tool_asks(t.name) != orig.oxi_tool_asks(t.name))
            }
            SettingsTab::Agent => {
                cur.tools_enabled != orig.tools_enabled
                    || cur.web_search_backend != orig.web_search_backend
                    || cur.searxng_url != orig.searxng_url
                    || cur.computer_use != orig.computer_use
            }
            SettingsTab::Permissions => {
                cur.require_write_edit_approval != orig.require_write_edit_approval
                    || cur.require_bash_approval != orig.require_bash_approval
                    || cur.bash_allowlist != orig.bash_allowlist
                    || cur.workspace_tool_allowlist != orig.workspace_tool_allowlist
                    || cur.oxi_tool_confirmation != orig.oxi_tool_confirmation
                    || cur.assistant_tasks_auto_approve != orig.assistant_tasks_auto_approve
                    || cur.max_tool_rounds != orig.max_tool_rounds
                    || cur.bash_timeout_cap_secs != orig.bash_timeout_cap_secs
                    || cur.acp_idle_minutes != orig.acp_idle_minutes
                    || cur.acp_max_live_agents != orig.acp_max_live_agents
            }
            SettingsTab::Prompts => {
                cur.system_prompt != orig.system_prompt
                    || cur.include_agents_md != orig.include_agents_md
                    || cur.include_oxi_rules != orig.include_oxi_rules
                    || cur.auto_title_chats != orig.auto_title_chats
                    || cur.commit_msg_provider != orig.commit_msg_provider
                    || cur.commit_msg_model_id != orig.commit_msg_model_id
                    || cur.commit_msg_system_prompt != orig.commit_msg_system_prompt
            }
            SettingsTab::GitHub => {
                cur.git_author_name != orig.git_author_name
                    || cur.git_author_email != orig.git_author_email
                    || cur.github_username != orig.github_username
                    || cur.github_token != orig.github_token
                    || cur.git_use_system_cli != orig.git_use_system_cli
                    || cur.git_executable != orig.git_executable
            }
            SettingsTab::ImageGen => cur.image_gen != orig.image_gen,
            SettingsTab::Connectors => {
                cur.mcp_servers != orig.mcp_servers
                    || cur.assistant_vault_access != orig.assistant_vault_access
            }
            SettingsTab::Server | SettingsTab::Storage => false,
            SettingsTab::About => cur.auto_update != orig.auto_update,
        }
    }

    fn continue_after_settings_exit(&mut self, action: SettingsExitAction) {
        match action {
            SettingsExitAction::NewChat => self.new_chat(),
            SettingsExitAction::BackToChat => {
                self.focus_active_view_next_frame();
            }
            SettingsExitAction::ToggleSidebarVisibility => {
                self.conv.sidebar.open = !self.conv.sidebar.open;
                self.focus_active_view_next_frame();
            }
            SettingsExitAction::ToggleSidebar => {
                let chats_on = self.conv.sidebar.open
                    && self.conv.sidebar.mode == crate::app::state::SidebarMode::Chats;
                let chat_covered = self.conv.editor.active.is_some() || self.conv.diff_view.open;
                if chats_on && chat_covered {
                    // The chat list is already showing but an editor/diff tab covers the chat:
                    // bring the chat forward instead of hiding the list.
                    self.reveal_chat_view();
                } else {
                    self.conv.sidebar.open = !chats_on;
                }
                if !chats_on {
                    self.conv.sidebar.mode = crate::app::state::SidebarMode::Chats;
                    self.reveal_chat_view();
                }
                self.focus_active_view_next_frame();
            }
            SettingsExitAction::ToggleExplorer => {
                let explorer_on = self.conv.sidebar.open
                    && self.conv.sidebar.mode == crate::app::state::SidebarMode::Explorer;
                self.conv.sidebar.open = !explorer_on;
                if !explorer_on {
                    self.conv.sidebar.mode = crate::app::state::SidebarMode::Explorer;
                    if self.conv.editor.active.is_none() {
                        self.conv.editor.active = self.conv.editor.hidden_active.take();
                    }
                }
                self.focus_active_view_next_frame();
            }
            SettingsExitAction::ShowSearch { toggle } => {
                let search_on = self.conv.sidebar.open
                    && self.conv.sidebar.mode == crate::app::state::SidebarMode::Search;
                if toggle && search_on {
                    self.conv.sidebar.open = false;
                    self.focus_active_view_next_frame();
                } else {
                    self.show_project_search();
                }
            }
            SettingsExitAction::ToggleTerminal => self.toggle_terminal(),
            SettingsExitAction::ToggleGitPanel => self.toggle_git_panel_tab(None),
            SettingsExitAction::ToggleBrowserPanel => self.toggle_browser_panel(),
            SettingsExitAction::ToggleRightSidebar => self.toggle_right_sidebar(),
            SettingsExitAction::ToggleGitBranches => {
                self.toggle_git_panel_tab(Some(crate::app::git_panel::GitTab::Branches))
            }
        }
    }

    /// Leave Settings. Changes save as they are made, so anything still pending is written
    /// first; when that write fails the page stays open with the error and its fixes.
    pub(crate) fn request_settings_exit(&mut self, action: SettingsExitAction) {
        if self.conv.settings_page.open {
            let blocked =
                self.with_settings_scope(|app| app.settings_dirty() && !app.save_settings_page());
            if blocked {
                return;
            }
        }
        self.close_settings_page();
        self.continue_after_settings_exit(action);
    }

    pub(crate) fn close_settings_page(&mut self) {
        self.conv.settings_page.original = None;
        self.conv.settings_page.provider_detail_open = false;
        self.conv.settings_page.open = false;
        self.conv.settings_page.key_first = None;
        self.conv.settings_page.focus_key = false;
        self.conv.settings_page.remote_secret_drafts.clear();
        self.focus_active_view_next_frame();
    }

    /// Write the settings now. Returns false (and shows the error on the page) when it fails.
    pub(crate) fn save_settings_page(&mut self) -> bool {
        if let Some(host) = self
            .conv
            .settings_page
            .scope
            .remote_host()
            .map(str::to_string)
        {
            if !self.conv.settings_page.swapped {
                return true;
            }
            let Some(orig) = self.conv.settings_page.original.clone() else {
                return true;
            };
            let orig_val = match serde_json::to_value(&orig) {
                Ok(v) => v,
                Err(e) => {
                    self.conv.settings_page.save_error = Some(e.to_string());
                    return false;
                }
            };
            let cur_val = match serde_json::to_value(&self.conv.settings) {
                Ok(v) => v,
                Err(e) => {
                    self.conv.settings_page.save_error = Some(e.to_string());
                    return false;
                }
            };
            let patch = crate::settings::patch::json_diff(&orig_val, &cur_val);
            if crate::settings::patch::is_empty_patch(&patch) {
                self.conv.settings_page.save_error = None;
                self.conv.settings_page.original = Some(self.conv.settings.clone());
                return true;
            }
            if self.remote_save_settings_patch(&host, patch, orig) {
                self.conv.settings_page.save_error = None;
                self.conv.settings_page.original = Some(self.conv.settings.clone());
                return true;
            }
            let name = self.conv.servers.display_name(&host);
            self.conv.settings_page.save_error =
                Some(format!("Not saved: {name} is offline. Reconnect to save."));
            self.conv.settings_page.save_failed_at = self.conv.settings_page.last_input_at;
            return false;
        }
        debug_assert!(
            !self.conv.settings_page.swapped,
            "save_settings_page attempted local AppSettings::save() while swapped with remote settings"
        );
        // Failures stay on the Settings page (inline banner) — routing them to the
        // chat's stream-error banner hid them from the view the user is looking at.
        let page = &mut self.conv.settings_page;
        if let Err(e) = self.conv.settings.save() {
            page.save_error = Some(crate::settings::save_error_message(&e));
            page.save_failed_at = page.last_input_at;
            return false;
        }
        page.save_error = None;
        page.original = Some(self.conv.settings.clone());
        true
    }

    /// Save changes on their own once the user pauses: no Save button to remember and
    /// nothing to lose on the way out. Waits while a pointer is held (a slider being
    /// dragged) and for a short quiet spell after typing, so a field being edited is
    /// written once rather than on every keystroke. After a failed write it retries only
    /// once the user has done something new, not in a loop.
    fn autosave_settings(&mut self, ctx: &egui::Context) {
        let (now, active) = ctx.input(|i| {
            let typed = i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_)
                )
            });
            (i.time, typed || i.pointer.any_down())
        });
        let page = &mut self.conv.settings_page;
        if active {
            page.last_input_at = now;
        }
        if !self.settings_dirty() {
            return;
        }
        let page = &self.conv.settings_page;
        if page.save_error.is_some() && page.last_input_at <= page.save_failed_at {
            return;
        }
        let wait = AUTOSAVE_QUIET_SECS - (now - page.last_input_at);
        if active || wait > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.max(0.0) + 0.02));
            return;
        }
        if self.save_settings_page() {
            self.conv.settings_page.saved_at = Some(now);
        }
    }

    /// A small "Saved" chip in the page's top-right corner after an automatic save, so a
    /// change visibly lands without a Save button. Fades out after a moment.
    fn render_saved_chip(&mut self, ui: &Ui, area: egui::Rect) {
        let Some(saved_at) = self.conv.settings_page.saved_at else {
            return;
        };
        let age = ui.input(|i| i.time) - saved_at;
        let alpha = saved_chip_alpha(age);
        if alpha <= 0.0 || self.conv.settings_page.save_error.is_some() {
            self.conv.settings_page.saved_at = None;
            return;
        }
        ui.ctx().request_repaint();
        let w = SETTINGS_CONTENT_MAX.min((area.width() - 64.0).max(0.0));
        let right = area.center().x + w * 0.5;
        let y = area.top() + crate::ui::window_chrome::TITLEBAR_H * 0.5;
        let font = egui::FontId::proportional(FS_SMALL);
        let icon_font = egui::FontId::new(FS_TINY, icon_font());
        let painter = ui.painter();
        let text = painter.layout_no_wrap(
            "Saved".to_owned(),
            font,
            c_text_muted().gamma_multiply(alpha),
        );
        let icon = painter.layout_no_wrap(
            ICON_CHECK.to_owned(),
            icon_font,
            c_success().gamma_multiply(alpha),
        );
        let gap = 6.0;
        let pad = egui::vec2(10.0, 4.0);
        let size = egui::vec2(
            icon.size().x + gap + text.size().x,
            text.size().y.max(icon.size().y),
        ) + pad * 2.0;
        let rect = egui::Rect::from_min_size(egui::pos2(right - size.x, y - size.y * 0.5), size);
        painter.rect(
            rect,
            CornerRadius::same(255),
            c_bg_sidebar().gamma_multiply(alpha),
            Stroke::new(1.0, c_border_subtle().gamma_multiply(alpha)),
            egui::StrokeKind::Inside,
        );
        let ic_pos = egui::pos2(rect.left() + pad.x, rect.center().y - icon.size().y * 0.5);
        let tx_pos = egui::pos2(
            ic_pos.x + icon.size().x + gap,
            rect.center().y - text.size().y * 0.5,
        );
        painter.galley(ic_pos, icon, c_success());
        painter.galley(tx_pos, text, c_text_muted());
    }

    /// Put back the settings as they were when the page opened (or last saved).
    fn discard_settings_changes(&mut self, ctx: &egui::Context) {
        let computer_use = self.conv.settings.computer_use;
        if let Some(original) = self.conv.settings_page.original.clone() {
            self.conv.settings = original;
        }
        self.conv.settings_page.save_error = None;
        let remote_host = self
            .conv
            .settings_page
            .scope
            .remote_host()
            .map(str::to_string);
        if remote_host.is_none() {
            self.reapply_appearance(ctx);
        }
        if self.conv.settings.computer_use != computer_use {
            if let Some(host) = remote_host {
                self.sync_computer_use(&host, false);
            } else {
                self.sync_computer_use(crate::app::remote::LOCAL_MACHINE, false);
            }
        }
    }

    /// Re-apply theme + fonts + zoom after Cancel/Discard restores the settings snapshot.
    fn reapply_appearance(&mut self, ctx: &egui::Context) {
        crate::theme::set_active_fonts(crate::theme::FontSelection {
            ui: self.conv.settings.ui_font.clone(),
            mono: self.conv.settings.mono_font.clone(),
        });
        crate::theme::apply_theme(ctx, &self.conv.settings.theme_id);
        ctx.set_zoom_factor(self.conv.settings.ui_density.zoom_factor());
        // Keep Local HF UI fields in sync with restored settings.
        self.conv.local_models.runtime_port = self.conv.settings.local_hf.runtime_port;
        self.conv.local_models.context_size = self.conv.settings.local_hf.context_size;
        self.conv.local_models.gpu_layers = self.conv.settings.local_hf.gpu_layers;
    }

    pub(crate) fn render_settings_page(&mut self, ui: &mut Ui) {
        let mut pending_scope_switch: Option<SettingsScope> = None;
        self.with_settings_scope(|app| {
            pending_scope_switch = app.render_settings_page_inner(ui);
        });
        if let Some(target) = pending_scope_switch {
            self.switch_settings_scope(target);
        }
    }

    fn render_settings_page_inner(&mut self, ui: &mut Ui) -> Option<SettingsScope> {
        let mut next_scope: Option<SettingsScope> = None;
        if !self.is_remote_settings_scope() && self.conv.settings_page.original.is_none() {
            self.conv.settings_page.original = Some(self.conv.settings.clone());
        }
        if !self.is_remote_settings_scope() || self.conv.settings_page.swapped {
            self.autosave_settings(ui.ctx());
        }
        // The chat sidebar's width (within reason), so opening Settings doesn't jump the
        // boundary between the sidebar and the page.
        const SIDEBAR_W_MIN: f32 = 200.0;
        const SIDEBAR_W_MAX: f32 = 360.0;
        let full_h = ui.available_height();

        ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
            ui.set_min_height(full_h);
            ui.spacing_mut().item_spacing.x = 0.0;

            let w = self.conv.sidebar.width.clamp(SIDEBAR_W_MIN, SIDEBAR_W_MAX);
            ui.allocate_ui_with_layout(
                egui::vec2(w, full_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    Frame::new()
                        .fill(c_bg_sidebar())
                        .inner_margin(Margin {
                            left: 12,
                            right: 10,
                            top: 12 + crate::ui::window_chrome::TITLEBAR_H as i8,
                            bottom: 12,
                        })
                        .show(ui, |ui| {
                            ui.set_min_width(ui.max_rect().width());
                            ui.set_min_height(ui.max_rect().height());
                            if let Some(s) = self.render_settings_sidebar(ui) {
                                next_scope = Some(s);
                            }
                        });
                    ui.expand_to_include_rect(ui.max_rect());
                },
            );

            let boundary_x = ui.cursor().min.x;
            ui.painter().vline(
                boundary_x,
                egui::Rangef::new(ui.min_rect().top(), ui.min_rect().top() + full_h),
                Stroke::new(1.0, c_border_subtle()),
            );
            ui.add_space(SIDEBAR_RESIZE_SEP_W);

            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), full_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    Frame::new().fill(c_bg_main()).show(ui, |ui| {
                        // Changes save on their own; the bar only appears when a save failed.
                        let show_bar = self.conv.settings_page.save_error.is_some();
                        // A fixed strip under the titlebar: the "Saved" chip and the window
                        // controls sit there, so the page never scrolls under them.
                        let header_h = crate::ui::window_chrome::TITLEBAR_H;
                        ui.add_space(header_h);
                        let body_h = full_h - header_h;
                        let scroll_h = if show_bar {
                            (body_h - SAVE_BAR_H).max(80.0)
                        } else {
                            body_h.max(80.0)
                        };
                        // One scroll position per tab (and per provider detail view so drilling
                        // into a provider always opens at the top while returning to the list
                        // restores where you were).
                        let provider_scroll_key = (self.conv.settings_page.tab
                            == SettingsTab::Providers
                            && self.conv.settings_page.provider_detail_open)
                            .then_some(self.conv.settings_page.provider_tab);
                        ScrollArea::vertical()
                            .id_salt((
                                "settings_page_scroll",
                                &self.conv.settings_page.scope,
                                self.conv.settings_page.tab,
                                provider_scroll_key,
                            ))
                            .max_height(scroll_h)
                            .auto_shrink([false, false])
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                            )
                            .show(ui, |ui| {
                                Frame::new()
                                    .inner_margin(Margin {
                                        left: 32,
                                        // The reserved 10px scroll gutter adds to this;
                                        // 22 + 10 keeps optical symmetry with the left.
                                        right: 22,
                                        top: 20,
                                        bottom: 48,
                                    })
                                    .show(ui, |ui| {
                                        // Centered like the chat column, and never wider than
                                        // the viewport.
                                        let w = SETTINGS_CONTENT_MAX.min(ui.available_width());
                                        let side = ((ui.available_width() - w) * 0.5).max(0.0);
                                        ui.horizontal(|ui| {
                                            ui.add_space(side);
                                            ui.vertical(|ui| {
                                                ui.set_width(w);
                                                // The page row above zeroes it for the
                                                // sidebar/body split; buttons need a gap.
                                                ui.spacing_mut().item_spacing.x = 8.0;
                                                self.render_settings_body(ui);
                                            });
                                        });
                                    });
                            });
                        if show_bar {
                            self.render_settings_save_bar(ui);
                        }
                        let area = ui.max_rect();
                        self.render_settings_scope_header(ui, area);
                        self.render_saved_chip(ui, area);
                        ui.expand_to_include_rect(ui.max_rect());
                    });
                    ui.expand_to_include_rect(ui.max_rect());
                },
            );
        });
        next_scope
    }

    /// Left-aligned badge inside the fixed titlebar strip showing whether the user is editing
    /// App Settings or a specific Server's Settings.
    fn render_settings_scope_header(&self, ui: &Ui, area: egui::Rect) {
        if !self.settings_scope_split_active() {
            return;
        }
        let w = SETTINGS_CONTENT_MAX.min((area.width() - 64.0).max(0.0));
        let left = area.center().x - w * 0.5;
        let y = area.top() + crate::ui::window_chrome::TITLEBAR_H * 0.5;
        let (dot_color, text) = match &self.conv.settings_page.scope {
            SettingsScope::App => (None, "App settings \u{00b7} This computer".to_string()),
            SettingsScope::Server(ServerScope::Local) => (
                Some(c_success()),
                "Server settings \u{00b7} This computer".to_string(),
            ),
            SettingsScope::Server(ServerScope::Remote { host }) => {
                let (c, _) = super::super::server_picker::conn_status_color(
                    self.remote.state(host).as_ref(),
                    ui.input(|i| i.time),
                );
                let name = self.conv.servers.display_name(host);
                (Some(c), format!("Server settings \u{00b7} {name}"))
            }
        };
        let painter = ui.painter();
        let pad = egui::vec2(10.0, 4.0);
        let dot_w = if dot_color.is_some() { 13.0 } else { 0.0 };
        // Leave room on the right for the "Saved" chip so the two titlebar pills never collide.
        let right_reserve = if self.conv.settings_page.saved_at.is_some() {
            92.0
        } else {
            12.0
        };
        let max_text_w = (w - right_reserve - dot_w - pad.x * 2.0).max(40.0);
        let mut job = egui::text::LayoutJob::simple_singleline(
            text,
            egui::FontId::new(FS_SMALL, strong_font()),
            c_text_muted(),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_text_w);
        let galley = painter.layout_job(job);
        let size = egui::vec2(
            dot_w + galley.size().x + pad.x * 2.0,
            galley.size().y + pad.y * 2.0,
        );
        let rect = egui::Rect::from_min_size(egui::pos2(left, y - size.y * 0.5), size);
        painter.rect(
            rect,
            CornerRadius::same(255),
            c_bg_sidebar(),
            Stroke::new(1.0, c_border_subtle()),
            egui::StrokeKind::Inside,
        );
        let mut x = rect.left() + pad.x;
        if let Some(c) = dot_color {
            painter.circle_filled(egui::pos2(x + 3.5, rect.center().y), 3.5, c);
            x += dot_w;
        }
        painter.galley(
            egui::pos2(x, rect.center().y - galley.size().y * 0.5),
            galley,
            c_text_muted(),
        );
    }

    /// Bottom bar shown when settings could not be written: the error, Try again, and
    /// Discard (put back what was last saved).
    fn render_settings_save_bar(&mut self, ui: &mut Ui) {
        let rect = egui::Rect::from_min_size(
            egui::pos2(ui.max_rect().left(), ui.cursor().min.y),
            egui::vec2(ui.max_rect().width(), SAVE_BAR_H),
        );
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, c_bg_sidebar());
        ui.painter().hline(
            rect.x_range(),
            rect.top(),
            Stroke::new(1.0, c_border_subtle()),
        );
        // Lined up with the centered page content above it.
        let room = (rect.width() - 64.0).max(0.0);
        let w = SETTINGS_CONTENT_MAX.min(room);
        let left = rect.left() + 32.0 + (room - w) * 0.5;
        let inner = egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2(left + w, rect.bottom()),
        );
        // Buttons first (right to left), then the message truncated to what is left: a long
        // save error laid out first ran under the buttons.
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let error = self.conv.settings_page.save_error.clone();
                if crate::ui::chrome::icon_button_plain(ui, ICON_CLOSE, CONTROL_HEIGHT, false)
                    .on_hover_text("Dismiss")
                    .clicked()
                {
                    self.conv.settings_page.save_error = None;
                }
                let retry_tip = if self.is_remote_settings_scope() {
                    "Send changes to this server again"
                } else {
                    "Write settings.json again"
                };
                if primary_button(ui, "Try again")
                    .on_hover_text(retry_tip)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                    && self.save_settings_page()
                {
                    self.conv.settings_page.saved_at = Some(ui.input(|i| i.time));
                }
                if self.settings_dirty()
                    && ghost_button(ui, "Discard", false)
                        .on_hover_text("Put back the settings as they were last saved")
                        .clicked()
                {
                    self.discard_settings_changes(ui.ctx());
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(
                        RichText::new(ICON_WARNING)
                            .font(egui::FontId::new(FS_TINY, icon_font()))
                            .color(c_error_fg()),
                    );
                    let text = error.unwrap_or_default();
                    // Truncated to fit beside the buttons; the whole reason is on hover.
                    ui.add(
                        egui::Label::new(
                            RichText::new(text.as_str()).size(FS_SMALL).color(c_text()),
                        )
                        .truncate()
                        .show_tooltip_when_elided(false)
                        .sense(egui::Sense::hover()),
                    )
                    .on_hover_text(text);
                });
            },
        );
        ui.advance_cursor_after_rect(rect);
    }

    fn render_settings_sidebar(&mut self, ui: &mut Ui) -> Option<SettingsScope> {
        let mut switch_scope: Option<SettingsScope> = None;
        ui.set_min_width(ui.max_rect().width());

        // Same spot and look as the chat sidebar's "New chat": the way out comes first.
        let back_label = if self.conv.editor.active.is_some() || self.conv.diff_view.open {
            "Back to editor"
        } else {
            "Back to chat"
        };
        let back = crate::ui::chrome::flat_button_icon(
            ui,
            ICON_CHEVRON_LEFT,
            back_label,
            FS_SMALL,
            egui::vec2(ui.available_width(), CONTROL_HEIGHT),
            c_text(),
        )
        .on_hover_text("Changes save automatically");
        if back.rect.width() >= 170.0 {
            ui.painter().text(
                back.rect.right_center() - egui::vec2(8.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                "Esc",
                egui::FontId::proportional(FS_TINY),
                c_text_faint(),
            );
        }
        if back.clicked() {
            self.request_settings_exit(SettingsExitAction::BackToChat);
        }
        ui.add_space(SPACE_SM);

        // OpenBot-style scope switcher: hop directly between App Settings, This computer's
        // Server Settings, and any saved SSH server's Settings.
        if self.settings_scope_split_active() {
            if let Some(s) = self.render_settings_scope_switcher(ui) {
                switch_scope = Some(s);
            }
            ui.add_space(SPACE_SM);
        }

        let search_id = egui::Id::new("settings_sidebar_search_input");
        let search_focused = ui.ctx().memory(|m| m.has_focus(search_id));
        let query_before = self.conv.settings_page.search.clone();
        // Keep one stable layout wrapper regardless of empty/non-empty state so typing the first
        // character or clearing the last never alters the TextEdit's egui Id and drops focus.
        let mut clear_clicked = false;
        let search_frame = Frame::new()
            .fill(c_bg_input())
            .stroke(Stroke::new(
                1.0,
                if search_focused {
                    c_composer_focus_border()
                } else {
                    c_border_subtle()
                },
            ))
            .corner_radius(RADIUS_CHIP)
            .inner_margin(Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(crate::ui::chrome::icon_glyph_rich(
                        ICON_SEARCH,
                        FS_TINY,
                        c_text_faint(),
                    ));
                    let has_text = !self.conv.settings_page.search.is_empty();
                    let trailing_w = if has_text { 20.0 } else { 0.0 };
                    let field_w = (ui.available_width() - trailing_w).max(40.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.conv.settings_page.search)
                            .id(search_id)
                            .frame(Frame::NONE)
                            .margin(Margin::symmetric(1, 0))
                            .font(egui::FontId::proportional(FS_SMALL))
                            .desired_width(field_w)
                            .hint_text("Search settings\u{2026}"),
                    );
                    if has_text
                        && crate::ui::chrome::icon_button_inline(
                            ui,
                            ICON_CLOSE,
                            FS_TINY,
                            c_text_muted(),
                        )
                        .on_hover_text("Clear search (Esc)")
                        .clicked()
                    {
                        clear_clicked = true;
                    }
                    resp
                })
                .inner
            });
        let search = search_frame.inner;
        if self.conv.settings_page.search.is_empty()
            && !search.has_focus()
            && search_frame.response.rect.width() >= 170.0
        {
            let key =
                super::super::commands::shortcut_label(egui::Modifiers::COMMAND, egui::Key::F);
            let hint_galley = ui.painter().layout_job(crate::ui::chrome::shortcut_job(
                &key,
                FS_TINY,
                c_text_faint(),
            ));
            let pos = egui::pos2(
                search_frame.response.rect.right() - 8.0 - hint_galley.size().x,
                search_frame.response.rect.center().y - hint_galley.size().y * 0.5,
            );
            ui.painter().galley(pos, hint_galley, c_text_faint());
        }
        if clear_clicked {
            self.conv.settings_page.search.clear();
            search.request_focus();
        }
        if std::mem::take(&mut self.conv.settings_page.focus_search) {
            search.request_focus();
        }
        let query = self.conv.settings_page.search.trim().to_owned();
        let query_changed = self.conv.settings_page.search != query_before;
        ui.add_space(SPACE_MD);

        if query.is_empty() {
            ScrollArea::vertical()
                .id_salt("settings_nav_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(s) = self.render_settings_nav(ui) {
                        switch_scope = Some(s);
                    }
                });
        } else {
            let hits = super::search::search(&query);
            let sel_id = egui::Id::new("settings_search_selected");
            let mut selected_idx = if query_changed {
                0
            } else {
                ui.ctx().data(|d| d.get_temp::<usize>(sel_id)).unwrap_or(0)
            };
            if !hits.is_empty() {
                selected_idx = selected_idx.min(hits.len() - 1);
            } else {
                selected_idx = 0;
            }
            let (down, up, enter_key) = ui.input_mut(|i| {
                let none = egui::Modifiers::NONE;
                (
                    i.consume_key(none, egui::Key::ArrowDown),
                    i.consume_key(none, egui::Key::ArrowUp),
                    i.consume_key(none, egui::Key::Enter),
                )
            });
            let mut scroll_selected = false;
            if !hits.is_empty() {
                if down {
                    selected_idx = (selected_idx + 1) % hits.len();
                    scroll_selected = true;
                } else if up {
                    selected_idx = (selected_idx + hits.len() - 1) % hits.len();
                    scroll_selected = true;
                }
            }
            let enter =
                enter_key || (search.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            let mut chosen = enter
                .then(|| hits.get(selected_idx).map(|hit| (hit.target, hit.reveal)))
                .flatten();
            ScrollArea::vertical()
                .id_salt("settings_search_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if hits.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("No matching settings")
                                .size(FS_SMALL)
                                .color(c_text_muted()),
                        );
                        ui.add_space(6.0);
                        if crate::ui::chrome::mini_button(ui, "Clear search").clicked() {
                            self.conv.settings_page.search.clear();
                            search.request_focus();
                        }
                    }
                    let pointer_moved = ui.ctx().input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                    for (i, hit) in hits.iter().enumerate() {
                        let crumb = match hit.card {
                            Some(card) => format!("{} \u{203a} {card}", hit.page),
                            None => hit.page.to_owned(),
                        };
                        let is_selected = i == selected_idx;
                        let resp = settings_search_row(ui, hit.label, &crumb, is_selected);
                        if is_selected && scroll_selected {
                            resp.scroll_to_me(None);
                        }
                        if resp.hovered() && pointer_moved {
                            selected_idx = i;
                        }
                        let resp = if is_selected {
                            resp.on_hover_text("Press Enter to open")
                        } else {
                            resp
                        };
                        if resp.clicked() {
                            chosen = Some((hit.target, hit.reveal));
                        }
                    }
                });
            ui.ctx().data_mut(|d| d.insert_temp(sel_id, selected_idx));
            if let Some((target, reveal)) = chosen {
                ui.ctx().data_mut(|d| d.remove::<usize>(sel_id));
                if let Some(s) = self.go_to_settings_target(ui.ctx(), target, reveal) {
                    switch_scope = Some(s);
                }
            }
        }
        switch_scope
    }

    fn render_settings_scope_switcher(&mut self, ui: &mut Ui) -> Option<SettingsScope> {
        let mut chosen: Option<SettingsScope> = None;
        let mut open_add = false;
        let time = ui.input(|i| i.time);
        let cur_scope = self.conv.settings_page.scope.clone();
        let (label, dot) = match &cur_scope {
            SettingsScope::App => ("App settings".to_string(), None),
            SettingsScope::Server(ServerScope::Local) => (
                "Server \u{00b7} This computer".to_string(),
                Some(c_success()),
            ),
            SettingsScope::Server(ServerScope::Remote { host }) => {
                let (c, _) = super::super::server_picker::conn_status_color(
                    self.remote.state(host).as_ref(),
                    time,
                );
                (
                    format!("Server \u{00b7} {}", self.conv.servers.display_name(host)),
                    Some(c),
                )
            }
        };
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
        let menu_id = ui.id().with("settings_scope_menu");
        let menu_open = egui::Popup::is_id_open(ui.ctx(), menu_id);
        let hovered = resp.hovered() || menu_open;
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        ui.painter().rect(
            rect,
            CornerRadius::same(RADIUS_ROW),
            if hovered { c_row_hover() } else { c_bg_main() },
            Stroke::new(
                1.0,
                if hovered {
                    c_border()
                } else {
                    c_border_subtle()
                },
            ),
            egui::StrokeKind::Inside,
        );
        let mut x = rect.left() + 9.0;
        if let Some(dot_color) = dot {
            ui.painter()
                .circle_filled(egui::pos2(x + 3.5, rect.center().y), 3.5, dot_color);
            x += 12.0;
        } else {
            ui.painter().text(
                egui::pos2(x + 5.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                ICON_SETTINGS,
                egui::FontId::new(11.0, icon_font()),
                c_text_muted(),
            );
            x += 16.0;
        }
        let text_rect = egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2((rect.right() - 20.0).max(x + 16.0), rect.bottom()),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&label)
                            .font(egui::FontId::new(FS_SMALL, strong_font()))
                            .color(c_text_strong()),
                    )
                    .truncate()
                    .selectable(false),
                );
            });
        });
        ui.painter().text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            egui::Align2::CENTER_CENTER,
            ICON_ANGLE_DOWN,
            egui::FontId::new(9.0, icon_font()),
            c_text_faint(),
        );

        let servers = self.conv.servers.servers.clone();
        egui::Popup::from_toggle_button_response(&resp)
            .id(menu_id)
            .gap(4.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(crate::ui::chrome::popup_frame().inner_margin(Margin::same(4)))
            .show(|ui| {
                ui.set_width(256.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                if crate::ui::chrome::menu_item_row(
                    ui,
                    Some(ICON_SETTINGS),
                    "App settings",
                    Some("This computer"),
                    cur_scope == SettingsScope::App,
                    false,
                )
                .clicked()
                {
                    chosen = Some(SettingsScope::App);
                    ui.close();
                }
                ui.add_space(2.0);
                crate::ui::chrome::hairline(ui);
                ui.add_space(2.0);
                let local_srv = SettingsScope::Server(ServerScope::Local);
                if crate::ui::chrome::menu_item_row(
                    ui,
                    Some(ICON_HARDDISK),
                    "This computer",
                    Some("Local server"),
                    cur_scope == local_srv,
                    false,
                )
                .clicked()
                {
                    chosen = Some(local_srv);
                    ui.close();
                }
                for srv in &servers {
                    let target = SettingsScope::Server(ServerScope::remote(srv.host.clone()));
                    let (dot_color, status) = super::super::server_picker::conn_status_color(
                        self.remote.state(&srv.host).as_ref(),
                        time,
                    );
                    if settings_scope_server_row(
                        ui,
                        srv.display_name(),
                        status,
                        dot_color,
                        cur_scope == target,
                    )
                    .clicked()
                    {
                        chosen = Some(target);
                        ui.close();
                    }
                }
                ui.add_space(2.0);
                crate::ui::chrome::hairline(ui);
                ui.add_space(2.0);
                if crate::ui::chrome::menu_item_row(
                    ui,
                    Some(ICON_PLUS),
                    "Add server (SSH)\u{2026}",
                    None,
                    false,
                    false,
                )
                .clicked()
                {
                    open_add = true;
                    ui.close();
                }
            });
        if open_add {
            self.open_remote_dialog();
        }
        chosen
    }

    fn render_settings_nav(&mut self, ui: &mut Ui) -> Option<SettingsScope> {
        let mut switch_scope: Option<SettingsScope> = None;
        let mut first_group = true;
        for group in SETTINGS_NAV.iter() {
            let visible: Vec<_> = group
                .items
                .iter()
                .copied()
                .filter(|(tab, _, _)| self.settings_tab_in_scope(*tab))
                .collect();
            if visible.is_empty() {
                continue;
            }
            if !first_group {
                ui.add_space(SPACE_SM);
            }
            first_group = false;
            if !group.caption.is_empty() {
                crate::ui::chrome::sidebar_caption(ui, group.caption);
                ui.add_space(2.0);
            }
            for (tab, icon, label) in visible {
                let selected = self.conv.settings_page.tab == tab;
                let dirty = self.settings_tab_dirty(tab);
                let response = settings_nav_row(ui, icon, label, selected, dirty);
                if response.clicked() {
                    if tab == SettingsTab::Providers {
                        self.conv.settings_page.provider_detail_open = false;
                    }
                    self.conv.settings_page.tab = tab;
                }
                ui.add_space(1.0);
            }
        }
        // Quick cross-link at the bottom of the Settings nav (OpenBot style).
        if self.settings_scope_split_active() {
            ui.add_space(SPACE_MD);
            crate::ui::chrome::hairline(ui);
            ui.add_space(SPACE_SM);
            let (link_icon, link_label, target) = match &self.conv.settings_page.scope {
                SettingsScope::App => {
                    let srv = self.conv.servers.active.clone();
                    let label = match &srv {
                        ServerScope::Local => {
                            "Server settings (This computer) \u{2192}".to_string()
                        }
                        ServerScope::Remote { host } => {
                            format!(
                                "Server settings ({}) \u{2192}",
                                self.conv.servers.display_name(host)
                            )
                        }
                    };
                    (ICON_SERVER, label, SettingsScope::Server(srv))
                }
                SettingsScope::Server(_) => (
                    ICON_APPEARANCE,
                    "App settings (This computer) \u{2192}".to_string(),
                    SettingsScope::App,
                ),
            };
            if crate::ui::chrome::flat_button_icon(
                ui,
                link_icon,
                &link_label,
                FS_TINY,
                egui::vec2(ui.available_width(), CONTROL_HEIGHT),
                c_text_muted(),
            )
            .clicked()
            {
                switch_scope = Some(target);
            }
        }
        switch_scope
    }

    fn go_to_settings_target(
        &mut self,
        ctx: &egui::Context,
        target: super::search::SettingsTarget,
        reveal: Option<&'static str>,
    ) -> Option<SettingsScope> {
        use super::search::SettingsTarget;
        let target_tab = match target {
            SettingsTarget::Page { tab, .. } => tab,
            SettingsTarget::Provider { .. } => SettingsTab::Providers,
        };
        // If the user searches for a setting belonging to the other scope (e.g. searching "OpenAI"
        // while in App Settings), smoothly hop to the appropriate scope!
        let mut switch_scope = None;
        if !self.settings_tab_in_scope(target_tab) {
            switch_scope = Some(if target_tab.is_server_tab() {
                SettingsScope::Server(self.conv.servers.active.clone())
            } else {
                SettingsScope::App
            });
        }
        match target {
            SettingsTarget::Page { tab, card } => {
                self.conv.settings_page.tab = tab;
                if let Some(title) = reveal.or(card) {
                    crate::ui::chrome::request_settings_reveal(ctx, title);
                }
            }
            SettingsTarget::Provider { kind, card } => {
                // A field every provider form has ("API key", "Base URL") opens the form already
                // showing, or the active provider's — skipping Router/Orchestrator/managed HF
                // which don't have those standard cards. ACP-only or self-hosted-only entries
                // route to a provider that actually renders them.
                let kind = kind.unwrap_or_else(|| {
                    let candidates = [
                        self.conv.settings_page.provider_tab,
                        self.conv.settings.active_provider,
                    ];
                    if reveal == Some("Agent command") {
                        candidates
                            .into_iter()
                            .find(|k| k.is_acp())
                            .unwrap_or(LlmProviderKind::ClaudeCodeAcp)
                    } else if reveal == Some("Connection mode") {
                        candidates
                            .into_iter()
                            .find(|k| super::provider_connection::uses_connection_card(*k))
                            .unwrap_or(LlmProviderKind::Ollama)
                    } else {
                        candidates
                            .into_iter()
                            .find(|k| !k.is_pseudo() && !k.is_managed_hf())
                            .unwrap_or(LlmProviderKind::OpenAi)
                    }
                });
                self.conv.settings_page.tab = SettingsTab::Providers;
                self.conv.settings_page.provider_tab = kind;
                self.conv.settings_page.provider_detail_open = true;
                if let Some(title) = reveal.or(card) {
                    crate::ui::chrome::request_settings_reveal(ctx, title);
                }
            }
        }
        self.conv.settings_page.search.clear();
        switch_scope
    }

    fn render_settings_body(&mut self, ui: &mut Ui) {
        if let Some(host) = self.remote_settings_host().map(str::to_string) {
            let status = self.remote.settings.get(&host).map(|c| c.status.clone());
            let stale = self.remote.settings.get(&host).is_some_and(|c| c.stale);
            let name = self.conv.servers.display_name(&host);
            match status {
                None | Some(RemoteSettingsStatus::Loading) => {
                    ui.add_space(28.0);
                    crate::ui::chrome::card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            crate::theme::small_spinner(ui);
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!("Loading settings from {name}\u{2026}"))
                                    .size(FS_SMALL)
                                    .color(c_text()),
                            );
                        });
                        if let Some(crate::remote::client::ConnState::Connecting) =
                            self.remote.state(&host)
                        {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!("Connecting to {host} over SSH\u{2026}"))
                                    .size(FS_TINY)
                                    .color(c_text_muted()),
                            );
                        }
                    });
                    return;
                }
                Some(RemoteSettingsStatus::Failed(err)) => {
                    ui.add_space(28.0);
                    crate::ui::chrome::card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(strong_rich(
                            format!("Could not load settings from {name}"),
                            FS_H2,
                            c_error_fg(),
                        ));
                        ui.add_space(4.0);
                        ui.label(RichText::new(&err).size(FS_SMALL).color(c_text_muted()));
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if primary_button(ui, "Retry").clicked() {
                                self.retry_remote_host(&host);
                                self.remote_fetch_settings(&host);
                            }
                            if ghost_button(ui, "Back to App settings", false).clicked() {
                                self.conv.settings_page.scope = SettingsScope::App;
                                self.ensure_tab_matches_scope();
                            }
                        });
                    });
                    return;
                }
                Some(RemoteSettingsStatus::Ready) => {
                    if stale {
                        crate::ui::chrome::alert_banner(
                            ui,
                            &format!(
                                "Settings changed on {name} while you were editing. Reload to see the latest values, or keep editing to overwrite."
                            ),
                            false,
                        );
                        ui.horizontal(|ui| {
                            if primary_button(ui, "Reload from server").clicked() {
                                self.remote_fetch_settings(&host);
                            }
                            if ghost_button(ui, "Keep my edits", false).clicked()
                                && let Some(cache) = self.remote.settings.get_mut(&host)
                            {
                                cache.stale = false;
                            }
                        });
                        ui.add_space(SPACE_MD);
                    }
                }
            }
        }
        match self.conv.settings_page.tab {
            SettingsTab::Providers => self.render_settings_providers_panel(ui),
            SettingsTab::ImageGen => self.render_settings_image_gen_panel(ui),
            SettingsTab::Agent => self.render_settings_agent_panel(ui),
            SettingsTab::Connectors => self.render_settings_connectors_panel(ui),
            SettingsTab::Permissions => self.render_settings_permissions_panel(ui),
            SettingsTab::GitHub => self.render_settings_github_panel(ui),
            SettingsTab::Prompts => self.render_settings_prompts_panel(ui),
            SettingsTab::Voice => self.render_settings_voice_panel(ui),
            SettingsTab::Editor => self.render_settings_editor_panel(ui),
            SettingsTab::Appearance => self.render_settings_appearance_panel(ui),
            SettingsTab::Server => self.render_settings_server_panel(ui),
            SettingsTab::Storage => self.render_settings_storage_panel(ui),
            SettingsTab::About => self.render_settings_about_panel(ui),
        }
    }
}

/// Small "Active" / "Signed in" pill.
pub(super) fn active_pill(ui: &mut Ui, text: &str) {
    let tint = |alpha| {
        Color32::from_rgba_unmultiplied(c_accent().r(), c_accent().g(), c_accent().b(), alpha)
    };
    status_pill(ui, text, c_accent(), tint(32), tint(90));
}

pub(super) fn success_pill(ui: &mut Ui, text: &str) {
    let c = c_success();
    let tint = |alpha| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha);
    status_pill(ui, text, c, tint(28), tint(86));
}

pub(super) fn warning_pill(ui: &mut Ui, text: &str) {
    let c = c_warning_fg();
    let tint = |alpha| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha);
    status_pill(ui, text, c, tint(28), tint(86));
}

pub(super) fn inactive_pill(ui: &mut Ui, text: &str) {
    status_pill(ui, text, c_text_muted(), c_bg_main(), c_border_subtle());
}

/// Painted at a fixed size: a Frame inside a right-to-left row stretches to the row height.
fn status_pill(ui: &mut Ui, text: &str, fg: Color32, fill: Color32, stroke: Color32) {
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_string(), egui::FontId::proportional(FS_TINY), fg);
    let size = egui::vec2(galley.size().x + 18.0, 20.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(255),
        fill,
        Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, fg);
}

pub(super) fn tool_chip(ui: &mut Ui, name: &str, enabled: bool) -> egui::Response {
    let icon = if enabled { ICON_CHECK } else { "·" };
    let label_fid = egui::FontId::proportional(FS_SMALL);
    let icon_fid = egui::FontId::new(FS_SMALL, icon_font());
    // PLACEHOLDER so the paint-time colors below actually apply — a galley laid out with a
    // concrete color ignores the fallback passed to `painter().galley()`.
    let label_galley =
        ui.painter()
            .layout_no_wrap(name.to_string(), label_fid.clone(), Color32::PLACEHOLDER);
    let icon_galley = ui
        .painter()
        .layout_no_wrap(icon.to_string(), icon_fid, Color32::PLACEHOLDER);

    let pad_x = 10.0;
    let icon_gap = 6.0;
    let size = egui::vec2(
        icon_galley.rect.width() + icon_gap + label_galley.rect.width() + pad_x * 2.0,
        CONTROL_HEIGHT,
    );
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let hovered = response.hovered() || response.has_focus();
    let (fill, stroke_col, text_col) = if enabled && hovered {
        (c_row_active(), c_border(), c_text())
    } else if enabled {
        (c_row_active(), c_border_subtle(), c_text())
    } else if hovered {
        (c_row_hover(), c_border_subtle(), c_text_muted())
    } else {
        (c_bg_elevated_2(), c_border_subtle(), c_text_muted())
    };
    let r = CornerRadius::same(255);
    ui.painter().rect_filled(rect, r, fill);
    ui.painter().rect_stroke(
        rect,
        r,
        Stroke::new(1.0, stroke_col),
        egui::StrokeKind::Middle,
    );
    crate::ui::chrome::keyboard_focus_ring(ui, &response, r);
    let icon_col = if enabled { c_accent() } else { c_text_faint() };
    // Center each galley on its own: the icon font's line height differs from the UI font's,
    // so sharing the label's top left the check mark riding high.
    let icon_top = rect.center().y - icon_galley.rect.height() * 0.5;
    let label_top = rect.center().y - label_galley.rect.height() * 0.5;
    let icon_x = rect.left() + pad_x;
    let label_x = icon_x + icon_galley.rect.width() + icon_gap;
    ui.painter()
        .galley(egui::pos2(icon_x, icon_top), icon_galley, icon_col);
    ui.painter()
        .galley(egui::pos2(label_x, label_top), label_galley, text_col);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// One remote server row inside the Settings scope switcher popup: live status dot, display name,
/// connection state, and checkmark when active.
fn settings_scope_server_row(
    ui: &mut Ui,
    name: &str,
    status: &str,
    dot_color: Color32,
    selected: bool,
) -> egui::Response {
    let w = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(w, 28.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, name)
    });
    let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
    let radius = CornerRadius::same(RADIUS_ROW);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, radius, c_row_hover());
    } else if selected {
        ui.painter().rect_filled(rect, radius, c_row_active());
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);

    let x = rect.left() + 10.0;
    ui.painter()
        .circle_filled(egui::pos2(x + 6.0, rect.center().y), 3.5, dot_color);
    let label_x = x + 22.0;

    let mut right = rect.right() - 10.0;
    if selected {
        ui.painter().text(
            egui::pos2(right, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            ICON_CHECK,
            egui::FontId::new(FS_SMALL, icon_font()),
            c_accent(),
        );
        right -= 20.0;
    }
    let status_galley = ui.painter().layout_no_wrap(
        status.to_owned(),
        egui::FontId::proportional(FS_TINY),
        c_text_faint(),
    );
    let sx = right - status_galley.size().x;
    ui.painter().galley(
        egui::pos2(sx, rect.center().y - status_galley.size().y * 0.5),
        status_galley,
        c_text_faint(),
    );
    right = sx - 8.0;

    let fg = if selected || hovered {
        c_text_strong()
    } else {
        c_text()
    };
    let mut job = egui::text::LayoutJob::simple_singleline(
        name.to_owned(),
        if selected {
            egui::FontId::new(FS_SMALL, strong_font())
        } else {
            egui::FontId::proportional(FS_SMALL)
        },
        fg,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - label_x).max(0.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(label_x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    response
}

/// One Settings search result: the setting's name over a muted "Page › Card" breadcrumb.
fn settings_search_row(ui: &mut Ui, label: &str, crumb: &str, selected: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(w, 42.0), egui::Sense::click());
    let hovered = response.hovered() || response.has_focus();
    if selected || hovered {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(RADIUS_ROW),
            if selected {
                c_row_active()
            } else {
                c_row_hover()
            },
        );
    }
    if selected {
        let rail = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 3.0, rect.center().y),
            egui::vec2(2.5, rect.height() - 12.0),
        );
        ui.painter()
            .rect_filled(rail, CornerRadius::same(2), c_accent());
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &response, CornerRadius::same(RADIUS_ROW));
    let text_w = rect.width() - 20.0;
    let one_line = |text: &str, size: f32, color: Color32, bold: bool| {
        let font = if bold {
            egui::FontId::new(size, strong_font())
        } else {
            egui::FontId::proportional(size)
        };
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
        ui.painter().layout_job(job)
    };
    let label_col = if selected { c_text_strong() } else { c_text() };
    let label_galley = one_line(label, FS_SMALL, label_col, selected);
    let crumb_galley = one_line(crumb, FS_TINY, c_text_faint(), false);
    let left = rect.left() + 10.0;
    ui.painter()
        .galley(egui::pos2(left, rect.top() + 5.0), label_galley, label_col);
    ui.painter().galley(
        egui::pos2(left, rect.bottom() - 5.0 - crumb_galley.size().y),
        crumb_galley,
        c_text_faint(),
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.add_space(2.0);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `.rs` file under `dir`, recursively.
    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// A hint like "Set it in Settings → Providers" must name a page the sidebar really has,
    /// with the same arrow everywhere: a renamed page otherwise leaves old directions behind.
    #[test]
    fn every_settings_hint_names_a_real_page() {
        let titles: Vec<&str> = SETTINGS_NAV
            .iter()
            .flat_map(|g| g.items.iter().map(|(_, _, title)| *title))
            .collect();
        let old_names = ["Agent", "Models", "Orchestrator", "Tools"];
        let mut files = Vec::new();
        rust_files(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let mut wrong = Vec::new();
        // This test spells the patterns out itself.
        files.retain(|f| !f.ends_with(file!()));
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            // Comments may describe code paths freely; only text a user can read counts.
            let text: String = source
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            for arrow in ["Settings → ", "Settings \\u{2192} "] {
                for (at, _) in text.match_indices(arrow) {
                    // OS-level paths like macOS "System Settings → Privacy & Security" are not oxi pages.
                    if text[..at].ends_with("System ") {
                        continue;
                    }
                    let rest = text[at + arrow.len()..]
                        .trim_start_matches(|c: char| c.is_whitespace() || c == '\\');
                    if !titles.iter().any(|t| rest.starts_with(t)) {
                        wrong.push(format!(
                            "{}: Settings → {}",
                            file.display(),
                            rest.chars().take(30).collect::<String>()
                        ));
                    }
                }
            }
            for arrow in ["Settings > ", "Settings › "] {
                for (at, _) in text.match_indices(arrow) {
                    let rest = &text[at + arrow.len()..];
                    if titles
                        .iter()
                        .chain(old_names.iter())
                        .any(|t| rest.starts_with(t))
                    {
                        wrong.push(format!(
                            "{}: {arrow}{}",
                            file.display(),
                            rest.chars().take(30).collect::<String>()
                        ));
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "outdated Settings directions:\n{}",
            wrong.join("\n")
        );
    }

    fn app_with_settings_open() -> OxiApp {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.open_settings_page();
        app
    }

    /// One frame at `time` seconds, with `typing` adding a keystroke to it.
    fn frame(app: &mut OxiApp, ctx: &egui::Context, time: f64, typing: bool) {
        let mut input = egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        if typing {
            input.events.push(egui::Event::Text("x".into()));
        }
        let _ = ctx.run_ui(input, |ui| app.autosave_settings(ui.ctx()));
    }

    #[test]
    fn a_change_saves_itself_after_a_quiet_spell() {
        let mut app = app_with_settings_open();
        let ctx = egui::Context::default();
        app.conv.settings.editor.minimap = !app.conv.settings.editor.minimap;
        frame(&mut app, &ctx, 1.0, true);
        assert!(
            app.settings_dirty(),
            "nothing is written while the user types"
        );
        frame(&mut app, &ctx, 1.3, false);
        assert!(app.settings_dirty(), "nor right after the last keystroke");
        frame(&mut app, &ctx, 1.0 + AUTOSAVE_QUIET_SECS + 0.05, false);
        assert!(!app.settings_dirty(), "saved once the user paused");
        assert!(app.conv.settings_page.save_error.is_none());
        assert!(
            app.conv.settings_page.saved_at.is_some(),
            "the page shows that it saved"
        );
    }

    #[test]
    fn the_saved_chip_holds_then_fades_away() {
        assert_eq!(saved_chip_alpha(0.0), 1.0);
        assert_eq!(saved_chip_alpha(SAVED_CHIP_HOLD_SECS - 0.01), 1.0);
        let mid = saved_chip_alpha(SAVED_CHIP_HOLD_SECS + SAVED_CHIP_FADE_SECS * 0.5);
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(
            saved_chip_alpha(SAVED_CHIP_HOLD_SECS + SAVED_CHIP_FADE_SECS + 0.01),
            0.0
        );
        assert_eq!(saved_chip_alpha(60.0), 0.0);
    }

    #[test]
    fn nothing_saves_while_a_slider_is_held() {
        let mut app = app_with_settings_open();
        let ctx = egui::Context::default();
        app.conv.settings.editor.minimap = !app.conv.settings.editor.minimap;
        for step in 0..10 {
            let input = egui::RawInput {
                time: Some(1.0 + f64::from(step)),
                events: if step == 0 {
                    vec![egui::Event::PointerButton {
                        pos: egui::pos2(10.0, 10.0),
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    }]
                } else {
                    Vec::new()
                },
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| app.autosave_settings(ui.ctx()));
            assert!(app.settings_dirty(), "held for {step}s, still unsaved");
        }
    }

    #[test]
    fn leaving_settings_writes_pending_changes_without_asking() {
        let mut app = app_with_settings_open();
        app.conv.settings.editor.minimap = !app.conv.settings.editor.minimap;
        assert!(app.settings_dirty());
        app.request_settings_exit(SettingsExitAction::BackToChat);
        assert!(!app.conv.settings_page.open, "left Settings straight away");
        assert!(!app.settings_dirty());
    }

    #[test]
    fn remote_scope_swap_isolates_local_settings_and_never_clobbers_local_keys() {
        let mut app = app_with_settings_open();
        app.conv.settings.system_prompt = "local prompt".into();
        app.conv.settings.github_token = "local-secret-token".into();
        app.conv.settings_page.original = Some(app.conv.settings.clone());

        let remote_settings = crate::settings::AppSettings {
            system_prompt: "remote prompt".into(),
            ..Default::default()
        };
        app.remote.settings.insert(
            "devbox".into(),
            crate::app::remote::RemoteSettingsCache {
                status: RemoteSettingsStatus::Ready,
                current: remote_settings.clone(),
                original: remote_settings,
                meta: serde_json::json!({}),
                stale: false,
                saving: false,
                fetching: false,
                cli_probes: std::collections::HashMap::new(),
                cli_probing: false,
                cli_checked_at: None,
                cli_unsupported: false,
            },
        );
        app.conv.settings_page.scope = SettingsScope::Server(ServerScope::remote("devbox"));

        app.with_settings_scope(|app| {
            assert!(app.conv.settings_page.swapped);
            assert_eq!(app.conv.settings.system_prompt, "remote prompt");
            assert!(app.conv.settings.github_token.is_empty());
            app.conv.settings.system_prompt = "edited remote prompt".into();
            assert!(app.settings_dirty());
            // Offline host returns false without touching local disk or local secrets.
            assert!(!app.save_settings_page());
            assert!(app.conv.settings_page.save_error.is_some());
        });

        assert!(!app.conv.settings_page.swapped);
        assert_eq!(app.conv.settings.system_prompt, "local prompt");
        assert_eq!(app.conv.settings.github_token, "local-secret-token");
        assert_eq!(
            app.remote.settings["devbox"].current.system_prompt,
            "edited remote prompt"
        );
    }

    #[test]
    fn scope_splits_app_and_server_tabs_when_remote_servers_exist() {
        let mut app = app_with_settings_open();
        // Single-machine mode (no remote servers): App scope shows every tab.
        app.conv.servers.servers.clear();
        assert!(app.settings_tab_in_scope(SettingsTab::Appearance));
        assert!(app.settings_tab_in_scope(SettingsTab::Providers));

        // Once a remote server is saved, App and Server scopes separate cleanly.
        app.conv.servers.ensure_saved("devbox");
        app.conv.settings_page.scope = SettingsScope::App;
        assert!(app.settings_tab_in_scope(SettingsTab::Appearance));
        assert!(app.settings_tab_in_scope(SettingsTab::Editor));
        assert!(!app.settings_tab_in_scope(SettingsTab::Providers));
        assert!(!app.settings_tab_in_scope(SettingsTab::Connectors));

        app.conv.settings_page.scope = SettingsScope::Server(ServerScope::remote("devbox"));
        assert!(!app.settings_tab_in_scope(SettingsTab::Appearance));
        assert!(app.settings_tab_in_scope(SettingsTab::Providers));
        assert!(app.settings_tab_in_scope(SettingsTab::Connectors));
        assert!(app.settings_tab_in_scope(SettingsTab::Agent));
        assert!(app.settings_tab_in_scope(SettingsTab::Server));
    }

    #[test]
    fn remote_server_settings_sync_imports_workspaces_and_respects_remote_provider_readiness() {
        let mut app = app_with_settings_open();
        app.conv.settings_page.open = false;
        app.conv.settings.active_provider = LlmProviderKind::OpenAi;
        app.conv
            .settings
            .providers
            .get_mut(&LlmProviderKind::OpenAi)
            .unwrap()
            .api_key
            .clear();

        let mut remote_settings = crate::settings::AppSettings::default();
        remote_settings.normalize();
        remote_settings.active_provider = LlmProviderKind::OpenRouter;
        remote_settings
            .providers
            .get_mut(&LlmProviderKind::OpenRouter)
            .unwrap()
            .model_id = "anthropic/claude-sonnet-4".into();
        remote_settings.workspaces = vec![
            crate::settings::WorkspaceEntry {
                root_path: "/home/manu/app".into(),
                folded: false,
                pinned: vec!["/home/manu/.config/oxi/chats/chat1.json".into()],
                archived: vec![],
                folded_groups: vec![],
                added_at: Some(100),
            },
            crate::settings::WorkspaceEntry {
                root_path: "ssh://other/skip".into(),
                folded: false,
                pinned: vec![],
                archived: vec![],
                folded_groups: vec![],
                added_at: None,
            },
        ];
        remote_settings.pinned_projects = vec!["/home/manu/app".into()];
        remote_settings.last_active_workspace_root_path = Some("/home/manu/app".into());

        let snapshot = serde_json::json!({
            "settings": serde_json::to_value(&remote_settings).unwrap(),
            "codex_oauth_signed_in": true,
            "providers": [
                {"id": "openrouter", "configured": true, "has_key": true},
                {"id": "openai", "configured": false, "has_key": false},
            ]
        });

        let mut cache = crate::app::remote::RemoteSettingsCache {
            status: RemoteSettingsStatus::Loading,
            current: crate::settings::AppSettings::default(),
            original: crate::settings::AppSettings::default(),
            meta: serde_json::Value::Null,
            stale: false,
            saving: false,
            fetching: false,
            cli_probes: std::collections::HashMap::new(),
            cli_probing: false,
            cli_checked_at: None,
            cli_unsupported: false,
        };
        cache.apply_snapshot(&snapshot).unwrap();
        app.conv.servers.ensure_saved("devbox");
        app.conv.servers.active = ServerScope::remote("devbox");
        app.remote.settings.insert("devbox".into(), cache);

        app.sync_remote_server_workspaces_in_memory("devbox");

        // Local workspace from server is imported with ssh:// prefix; nested ssh:// is skipped.
        let imported = app
            .conv
            .workspaces
            .iter()
            .position(|w| w.root_path == "ssh://devbox/home/manu/app");
        assert!(imported.is_some());
        assert!(
            !app.conv
                .workspaces
                .iter()
                .any(|w| w.root_path.contains("other/skip"))
        );
        let wi = imported.unwrap();
        assert_eq!(app.conv.active_workspace, wi);
        assert!(
            app.conv.workspaces[wi]
                .pinned
                .contains(&"ssh://devbox/home/manu/.config/oxi/chats/chat1.json".to_string())
        );
        assert!(
            app.conv
                .settings
                .pinned_projects
                .contains(&"ssh://devbox/home/manu/app".to_string())
        );

        // New chat config on this remote workspace adopts the server's active provider & model.
        let key = crate::app::SessionKey {
            workspace_idx: wi,
            session_idx: 0,
        };
        app.session_mut_by_key(key).config = None;
        let cfg = app.ensure_session_config(key);
        assert_eq!(cfg.provider, LlmProviderKind::OpenRouter);
        assert_eq!(cfg.model_id, "anthropic/claude-sonnet-4");

        // Remote provider readiness trusts server metadata instead of empty wire api_key.
        app.conv.settings_page.open = true;
        app.conv.settings_page.scope = SettingsScope::Server(ServerScope::remote("devbox"));
        app.with_settings_scope(|app| {
            assert!(app.active_provider_ready());
            assert!(!app.provider_key_missing(LlmProviderKind::OpenRouter));
            assert!(app.provider_key_missing(LlmProviderKind::OpenAi));
        });
    }

    #[test]
    fn sidebar_projects_filters_by_active_server() {
        let mut app = app_with_settings_open();
        app.conv.no_workspace = false;
        app.conv.workspaces.clear();
        for root in [
            "/tmp/local-a",
            "ssh://devbox/home/u/api",
            "ssh://gpu/srv/train",
        ] {
            app.conv.workspaces.push(crate::app::Workspace {
                root_path: root.into(),
                sessions: vec![OxiApp::blank_session("New chat")],
                active: 0,
                sidebar_folded: false,
                pinned: Vec::new(),
                archived: Vec::new(),
                folded_groups: Vec::new(),
                added_at: None,
                worktree: None,
            });
        }
        app.conv.servers.active = ServerScope::Local;
        assert_eq!(app.sidebar_projects(), vec![0]);

        app.conv.servers.active = ServerScope::remote("devbox");
        assert_eq!(app.sidebar_projects(), vec![1]);

        app.conv.servers.active = ServerScope::remote("gpu");
        assert_eq!(app.sidebar_projects(), vec![2]);
    }

    #[test]
    fn settings_search_routes_provider_fields_to_matching_provider_kinds() {
        let mut app = app_with_settings_open();
        let ctx = egui::Context::default();
        app.conv.settings.active_provider = LlmProviderKind::Orchestrator;
        app.conv.settings_page.provider_tab = LlmProviderKind::Orchestrator;

        // Generic API key skips Orchestrator (which has no Connection card) and lands on OpenAi.
        let hit = super::super::search::search("api key")
            .into_iter()
            .find(|h| h.label == "API key / token")
            .expect("api key hit");
        app.go_to_settings_target(&ctx, hit.target, hit.reveal);
        assert_eq!(app.conv.settings_page.provider_tab, LlmProviderKind::OpenAi);

        // Agent command routes to an ACP provider even when OpenAi is open.
        let hit = super::super::search::search("agent command")
            .into_iter()
            .find(|h| h.label == "Agent command")
            .expect("agent command hit");
        app.go_to_settings_target(&ctx, hit.target, hit.reveal);
        assert!(app.conv.settings_page.provider_tab.is_acp());

        // Self-hosted connection mode routes to a local/self-hosted provider.
        let hit = super::super::search::search("ssh tunnel")
            .into_iter()
            .find(|h| h.label == "This machine / Network / SSH tunnel")
            .expect("connection mode hit");
        app.go_to_settings_target(&ctx, hit.target, hit.reveal);
        assert!(super::super::provider_connection::uses_connection_card(
            app.conv.settings_page.provider_tab
        ));
    }

    #[test]
    fn every_settings_tab_and_search_keyboard_nav_render_cleanly() {
        use egui_kittest::Harness;

        crate::secrets::use_mock_store();
        let app = app_with_settings_open();
        let tabs = [
            SettingsTab::Appearance,
            SettingsTab::Editor,
            SettingsTab::Voice,
            SettingsTab::Providers,
            SettingsTab::ImageGen,
            SettingsTab::Agent,
            SettingsTab::Connectors,
            SettingsTab::Permissions,
            SettingsTab::Prompts,
            SettingsTab::GitHub,
            SettingsTab::Server,
            SettingsTab::Storage,
            SettingsTab::About,
        ];
        let mut initialized = false;
        let mut harness = Harness::builder()
            .with_size(egui::vec2(960.0, 680.0))
            .build_ui_state(
                |ui, app: &mut OxiApp| {
                    if !initialized {
                        apply_theme(ui.ctx(), "dark");
                        initialized = true;
                        return;
                    }
                    app.render_settings_page(ui);
                },
                app,
            );
        harness.run_steps(2);
        for tab in tabs {
            harness.state_mut().conv.settings_page.tab = tab;
            harness.run_steps(2);
        }
        // Search box keeps its focus across empty -> non-empty -> empty transitions.
        let search_id = egui::Id::new("settings_sidebar_search_input");
        harness.state_mut().conv.settings_page.focus_search = true;
        harness.run_steps(2);
        assert!(harness.ctx.memory(|m| m.has_focus(search_id)));
        harness.state_mut().conv.settings_page.search.push('w');
        harness.run_steps(2);
        assert!(
            harness.ctx.memory(|m| m.has_focus(search_id)),
            "typing the first character must not drop focus from Settings search"
        );
        harness.key_press(egui::Key::ArrowDown);
        harness.run_steps(1);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
        assert!(
            harness.state().conv.settings_page.search.is_empty(),
            "pressing Enter on a search hit navigates and clears the query"
        );
    }
}
