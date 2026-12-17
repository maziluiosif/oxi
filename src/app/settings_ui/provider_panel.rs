//! Per-provider model, endpoint, credential, and reasoning configuration.

use eframe::egui::{RichText, Ui};

use crate::settings::LlmProviderKind;
use crate::theme::*;
use crate::ui::chrome::{
    CONTROL_W, alert_banner, ghost_button, setting_block, setting_row, setting_select,
    setting_switch, settings_disclosure, settings_password_field, settings_section,
    settings_text_field, settings_text_field_width,
};
use crate::ui::select_menu::{SelectMenu, SelectOption};

use super::super::OxiApp;

impl OxiApp {
    pub(super) fn render_provider_config(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        // oxi runs these models itself, so model id, endpoint and key are derived from the
        // guided setup instead of being typed in.
        if kind.is_managed_hf() {
            self.render_managed_hf_setup(ui, kind);
            return;
        }

        // A hosted API with no key yet can't do anything else: put the key first. Decided
        // once per provider, so the page doesn't jump when the first character is typed.
        if self.provider_key_first(kind) {
            self.render_provider_connection(ui, kind);
            self.render_provider_model(ui, kind);
        } else {
            self.render_provider_model(ui, kind);
            self.render_provider_connection(ui, kind);
        }
    }

    /// Whether `kind`'s page shows its API key first; see [`Self::render_provider_config`].
    fn provider_key_first(&mut self, kind: LlmProviderKind) -> bool {
        match self.conv.settings_page.key_first {
            Some((k, first)) if k == kind => first,
            _ => {
                let first = self.provider_key_missing(kind);
                self.conv.settings_page.key_first = Some((kind, first));
                first
            }
        }
    }

    fn render_provider_model(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        // ── Model ──────────────────────────────────────────────────────────
        // ACP agents advertise their own models and thinking levels, which the composer
        // offers; only Claude Code needs a field, for ids its adapter doesn't list.
        if kind == LlmProviderKind::ClaudeCodeAcp {
            settings_section(
                ui,
                "Model",
                Some("Pick the model and effort in the composer."),
                |ui| {
                    setting_row(
                        ui,
                        "Model id",
                        Some(
                            "Follows the composer's picker. Type an id the agent doesn't list to launch with it.",
                        ),
                        |ui| {
                            settings_text_field_width(
                                ui,
                                &mut self.conv.settings.provider_mut(kind).model_id,
                                "e.g. claude-opus-5",
                                CONTROL_W - 18.0,
                            )
                        },
                    );
                },
            );
        } else if !kind.is_acp() {
            self.render_model_card(ui, kind);
        }
    }

    fn render_provider_connection(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        // ── Connection ─────────────────────────────────────────────────────
        // A hosted API needs its key before anything else on this card works, so the key leads
        // and the endpoint (which most people never change) follows. Agents and local servers
        // keep the key last: it is optional there.
        let key_leads = !kind.is_acp() && !super::provider_connection::uses_connection_card(kind);
        settings_section(ui, "Connection", None, |ui| {
            if key_leads {
                self.render_api_key(ui, kind);
            }
            if kind.is_acp() {
                // ACP launches a subprocess instead of hitting an HTTP endpoint.
                let default_command = self.conv.settings.provider(kind).default_acp_command();
                setting_block(
                    ui,
                    "Agent command",
                    Some("Empty runs the recommended default."),
                    |ui| {
                        settings_text_field(
                            ui,
                            &mut self.conv.settings.provider_mut(kind).acp_command,
                            default_command,
                        );
                        if kind == LlmProviderKind::ClaudeCodeAcp {
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(crate::ui::chrome::help_text_job(
                                    "Uses your installed `claude` CLI directly over its official \
                                     stream-json protocol (no Node ACP wrapper). Leave blank for \
                                     `claude`, or enter an ACP command to override.",
                                    FS_TINY,
                                    c_text_muted(),
                                ))
                                .wrap(),
                            );
                        } else if kind == LlmProviderKind::CodexAcp {
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(crate::ui::chrome::help_text_job(
                                    "Uses your installed `codex` CLI directly over `codex \
                                     app-server` (native steering, live model/effort switching, \
                                     and thread resume). Leave blank for `codex app-server`.",
                                    FS_TINY,
                                    c_text_muted(),
                                ))
                                .wrap(),
                            );
                        } else if kind == LlmProviderKind::AntigravityAcp {
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(crate::ui::chrome::help_text_job(
                                    "Uses your installed `agy` CLI (`agy acp`) when present, or \
                                     downloads the official server on first launch. Sign in with \
                                     Google in the browser when asked, or give a Gemini API key \
                                     below.",
                                    FS_TINY,
                                    c_text_muted(),
                                ))
                                .wrap(),
                            );
                            ui.hyperlink_to(
                                RichText::new("Antigravity authentication and plans").size(FS_TINY),
                                "https://antigravity.google/docs/ide/extensions/zed/",
                            );
                        }
                    },
                );
                let status = self.fetch_status_text(kind);
                // A test launch starts the agent on this computer, not on the server.
                if !self.is_remote_settings_scope() {
                    setting_row(
                        ui,
                        "Check that it starts",
                        Some(
                            status
                                .as_deref()
                                .unwrap_or("Failures include installation hints."),
                        ),
                        |ui| {
                            if ghost_button(ui, "Test launch", false).clicked() {
                                self.spawn_model_fetch(ui.ctx(), kind);
                            }
                        },
                    );
                    self.fetch_error(ui, kind);
                }
            } else if super::provider_connection::uses_connection_card(kind) {
                self.render_self_hosted_connection(ui, kind);
            } else if kind.has_custom_endpoint() {
                setting_block(ui, "Base URL", Some("Empty uses the default."), |ui| {
                    settings_text_field(
                        ui,
                        &mut self.conv.settings.provider_mut(kind).base_url,
                        kind.default_base_url(),
                    );
                    if let Some(warning) = self.conv.settings.provider(kind).base_url_warning() {
                        ui.add_space(4.0);
                        alert_banner(ui, warning, false);
                    }
                });
                let mut accept_invalid = self.conv.settings.provider(kind).allows_self_signed_tls();
                // Only a custom endpoint can have a self-signed certificate; the default one
                // never needs the switch, so it stays out of the way until a URL is typed.
                let custom_url = !self.conv.settings.provider(kind).base_url.trim().is_empty();
                if (custom_url || accept_invalid)
                    && setting_switch(
                    ui,
                    &mut accept_invalid,
                    "Accept self-signed TLS certificates",
                    Some("Only for a server you control on a trusted network: anyone on the path could read the API key."),
                )
                .changed()
                {
                    self.conv.settings.provider_mut(kind).allow_self_signed_tls =
                        Some(accept_invalid);
                }
            } else {
                setting_row(
                    ui,
                    "Endpoint",
                    Some("The official one. Use OpenAI or Anthropic Compatible for a custom URL."),
                    |ui| {
                        ui.label(
                            RichText::new(kind.default_base_url())
                                .size(FS_SMALL)
                                .color(c_text_muted())
                                .monospace(),
                        )
                    },
                );
            }

            if !key_leads {
                self.render_api_key(ui, kind);
            }

            if kind == LlmProviderKind::OpenRouter {
                settings_disclosure(ui, "OpenRouter headers", &[], |ui| {
                    let config = self.conv.settings.provider_mut(kind);
                    setting_row(
                        ui,
                        "HTTP-Referer",
                        Some("Your app's URL, for OpenRouter rankings."),
                        |ui| {
                            settings_text_field_width(
                                ui,
                                &mut config.openrouter_http_referer,
                                "https://\u{2026}",
                                CONTROL_W - 18.0,
                            )
                        },
                    );
                    setting_row(ui, "X-Title", Some("Your app's name."), |ui| {
                        settings_text_field_width(
                            ui,
                            &mut config.openrouter_title,
                            "oxi",
                            CONTROL_W - 18.0,
                        )
                    });
                });
            }
        });
    }

    /// The API key field, with its status line and where to get a key.
    fn render_api_key(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        if let Some(host) = self.remote_settings_host().map(str::to_string) {
            let name = self.conv.servers.display_name(&host);
            let slug = kind.slug();
            let has_key = self
                .remote_settings_meta()
                .and_then(|m| m["providers"].as_array())
                .and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(slug)))
                .and_then(|p| p["has_key"].as_bool())
                .unwrap_or(false);
            let draft_key = format!("{host}:provider:{slug}");
            let mut draft = self
                .conv
                .settings_page
                .remote_secret_drafts
                .get(&draft_key)
                .cloned()
                .unwrap_or_default();
            let help = if has_key {
                format!("Saved in {name}'s keychain. Enter a new key to replace it, or clear it.")
            } else {
                format!("Stored in {name}'s keychain (never sent back in plain text).")
            };
            let mut do_save = false;
            let mut do_clear = false;
            setting_block(ui, "API key / token", Some(&help), |ui| {
                if has_key {
                    ui.horizontal(|ui| {
                        super::layout::success_pill(ui, &format!("Key saved on {name}"));
                        if crate::ui::chrome::ghost_button(ui, "Clear key", true).clicked() {
                            do_clear = true;
                        }
                    });
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    let r = crate::ui::chrome::settings_password_field_width(
                        ui,
                        &mut draft,
                        if has_key {
                            "Paste a new key to replace…"
                        } else {
                            "Paste API key for this server…"
                        },
                        CONTROL_W + 40.0,
                    );
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        do_save = true;
                    }
                    let can_save = !draft.trim().is_empty();
                    if ui
                        .add_enabled(
                            can_save,
                            crate::ui::chrome::primary_button_widget("Save key"),
                        )
                        .clicked()
                    {
                        do_save = true;
                    }
                });
            });
            if do_clear {
                self.conv
                    .settings_page
                    .remote_secret_drafts
                    .remove(&draft_key);
                self.remote_set_secret(
                    &host,
                    serde_json::json!({"provider": slug, "key": ""}),
                    &format!("{} key", kind.label()),
                );
            } else if do_save && !draft.trim().is_empty() {
                let value = draft.trim().to_string();
                self.conv
                    .settings_page
                    .remote_secret_drafts
                    .remove(&draft_key);
                self.remote_set_secret(
                    &host,
                    serde_json::json!({"provider": slug, "key": value}),
                    &format!("{} key", kind.label()),
                );
            } else {
                self.conv
                    .settings_page
                    .remote_secret_drafts
                    .insert(draft_key, draft);
            }
            return;
        }
        let key_hint = match kind {
            LlmProviderKind::OpenAi => "OpenAI API key",
            LlmProviderKind::OpenRouter => "OpenRouter API key",
            LlmProviderKind::AzureOpenAi => "Azure API key (or AZURE_OPENAI_API_KEY)",
            LlmProviderKind::CustomAnthropic => "Anthropic-compatible API key",
            LlmProviderKind::GptCodex => "OpenAI API key for Codex fallback",
            LlmProviderKind::OpenCodeGo => "OpenCode Go API key",
            LlmProviderKind::MetaMuse => "Meta Model API key (or MODEL_API_KEY)",
            LlmProviderKind::LmStudio => "Optional (LM Studio ignores it)",
            LlmProviderKind::LlamaCpp => "Optional: the --api-key given to llama-server",
            LlmProviderKind::Ollama => "Optional (Ollama ignores it by default)",
            LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf => {
                "Optional (llama-server usually ignores it)"
            }
            LlmProviderKind::ClaudeCodeAcp => {
                "Optional ANTHROPIC_API_KEY (else Claude Code's own login is used)"
            }
            LlmProviderKind::CursorAcp => "Cursor CLI uses its own login",
            LlmProviderKind::OpenCodeAcp => "OpenCode uses its own login (`opencode auth login`)",
            LlmProviderKind::CodexAcp => {
                "Optional OPENAI_API_KEY / CODEX_API_KEY (else Codex login is used)"
            }
            LlmProviderKind::MuseCodeAcp => {
                "Optional META_API_KEY, billed pay-as-you-go (else `muse login` is used)"
            }
            LlmProviderKind::CopilotAcp => {
                "Optional COPILOT_GITHUB_TOKEN (else Copilot CLI's own login is used)"
            }
            LlmProviderKind::AntigravityAcp => {
                "Optional GEMINI_API_KEY (else Google account sign-in is used)"
            }
            LlmProviderKind::Router | LlmProviderKind::Orchestrator => "",
        };
        let key_help = if kind.is_acp() {
            "Kept in the OS keychain."
        } else {
            "Kept in the OS keychain. Empty falls back to the environment variable."
        };
        let key_status = self.key_status(kind);
        let edited = setting_block(ui, "API key / token", Some(key_help), |ui| {
            let r = settings_password_field(
                ui,
                &mut self.conv.settings.provider_mut(kind).api_key,
                key_hint,
            );
            if std::mem::take(&mut self.conv.settings_page.focus_key) {
                r.request_focus();
                r.scroll_to_me(Some(eframe::egui::Align::Center));
            }
            if let Some((text, color)) = key_status {
                ui.add_space(4.0);
                ui.label(RichText::new(text).size(FS_TINY).color(color));
            }
            if let Some((label, url)) = key_signup_link(kind, &self.conv.settings) {
                ui.add_space(4.0);
                ui.hyperlink_to(RichText::new(label).size(FS_TINY), url);
            }
            r.changed()
        });
        if edited {
            let now = ui.ctx().input(|i| i.time);
            self.conv.settings_page.key_edited = Some((kind, now));
        }
        self.check_edited_key(ui.ctx());
    }

    /// One line on the provider's model fetch (also the ACP launch check), if there is one.
    fn fetch_status_text(&self, kind: LlmProviderKind) -> Option<String> {
        let f = self.conv.fetched_models.get(&kind)?;
        if f.error.is_some() {
            None
        } else if f.loading {
            Some(
                if kind.is_acp() {
                    "Starting agent\u{2026}"
                } else {
                    "Loading models\u{2026}"
                }
                .to_owned(),
            )
        } else if !f.models.is_empty() {
            Some(if kind.is_acp() {
                format!("Agent runs \u{00b7} {} models", f.models.len())
            } else {
                format!("{} models available", f.models.len())
            })
        } else {
            None
        }
    }

    /// The model fetch's error, as a banner.
    fn fetch_error(&self, ui: &mut Ui, kind: LlmProviderKind) {
        // A rejected key is already said under the key field; one place is enough. The
        // fetched list (and its error) is this computer's, not a remote server's.
        if self.key_rejected(kind) || self.is_remote_settings_scope() {
            return;
        }
        if let Some(e) = self
            .conv
            .fetched_models
            .get(&kind)
            .and_then(|f| f.error.clone())
        {
            ui.add_space(2.0);
            alert_banner(ui, &e, true);
            ui.add_space(8.0);
        }
    }

    /// Model id, context window and effort for providers oxi talks to directly.
    fn render_model_card(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        settings_section(ui, "Model", None, |ui| {
            // The fetched list is this computer's; a remote server's model is typed in.
            let remote = self.is_remote_settings_scope();
            let fetched = if remote {
                Vec::new()
            } else {
                self.conv
                    .fetched_models
                    .get(&kind)
                    .map(|f| f.models.clone())
                    .unwrap_or_default()
            };
            let status = self.fetch_status_text(kind);
            let current = self.conv.settings.provider(kind).model_id.clone();
            setting_row(
                ui,
                "Model",
                Some(
                    status
                        .as_deref()
                        .unwrap_or("Load the provider's list with the refresh button."),
                ),
                |ui| {
                    if !remote
                        && crate::ui::chrome::icon_button(ui, ICON_REFRESH, 26.0, false)
                            .on_hover_text("Load available models from provider")
                            .clicked()
                    {
                        self.spawn_model_fetch(ui.ctx(), kind);
                    }
                    ui.add_space(4.0);
                    if fetched.is_empty() {
                        settings_text_field_width(
                            ui,
                            &mut self.conv.settings.provider_mut(kind).model_id,
                            "e.g. gpt-4o-mini",
                            CONTROL_W - 18.0,
                        );
                    } else {
                        let label = if current.is_empty() {
                            "Choose a model"
                        } else {
                            current.as_str()
                        };
                        if let Some(i) = SelectMenu::new(("model", kind.slug()), label)
                            .framed(CONTROL_W)
                            .show(ui, || {
                                fetched
                                    .iter()
                                    .map(|m| SelectOption::new(m.clone(), *m == current))
                                    .collect()
                            })
                        {
                            self.conv.settings.provider_mut(kind).model_id = fetched[i].clone();
                        }
                    }
                },
            );
            self.fetch_error(ui, kind);
            // The list replaces the free-text field once it arrives, so keep a way to use an
            // id the provider doesn't advertise.
            if !fetched.is_empty() {
                settings_disclosure(ui, "Use a model that isn't listed", &["Model id"], |ui| {
                    setting_row(ui, "Model id", None, |ui| {
                        settings_text_field_width(
                            ui,
                            &mut self.conv.settings.provider_mut(kind).model_id,
                            "e.g. claude-opus-5",
                            CONTROL_W - 18.0,
                        )
                    });
                });
            }

            let cw = self.conv.settings.provider(kind).context_window;
            let resolved = self
                .conv
                .settings
                .provider(kind)
                .effective_context_window(self.conv.settings.context_window_default);
            let help = format!(
                "Empty takes it from the model catalog. In use: {} tokens.",
                group_thousands(resolved as u64)
            );
            setting_row(ui, "Context window", Some(&help), |ui| {
                // Empty when automatic, so the hint shows what "auto" resolves to.
                let mut value = cw.map(|n| n.to_string()).unwrap_or_default();
                let hint = format!("auto ({})", group_thousands(resolved as u64));
                if settings_text_field_width(ui, &mut value, &hint, 120.0).changed() {
                    let parsed = value.trim().parse::<usize>().ok();
                    self.conv.settings.provider_mut(kind).context_window =
                        parsed.filter(|&n| n > 0);
                }
            });

            if matches!(
                kind,
                LlmProviderKind::OpenAi
                    | LlmProviderKind::GptCodex
                    | LlmProviderKind::OpenCodeGo
                    | LlmProviderKind::AzureOpenAi
                    | LlmProviderKind::CustomAnthropic
            ) {
                let is_gpt = matches!(
                    kind,
                    LlmProviderKind::OpenAi
                        | LlmProviderKind::GptCodex
                        | LlmProviderKind::AzureOpenAi
                );
                let current = self.conv.settings.provider(kind).effort.clone();
                let values: &[(&str, &str)] = if is_gpt {
                    &[
                        ("", "Default"),
                        ("low", "Low"),
                        ("medium", "Medium"),
                        ("high", "High"),
                    ]
                } else {
                    &[
                        ("", "Default (high)"),
                        ("low", "Low"),
                        ("medium", "Medium"),
                        ("high", "High"),
                        ("xhigh", "Extra high"),
                        ("max", "Max"),
                    ]
                };
                let selected_idx = values
                    .iter()
                    .position(|(value, _)| *value == current)
                    .unwrap_or(0);
                if is_gpt {
                    let labels: Vec<&str> = values.iter().map(|(_, l)| *l).collect();
                    if let Some(i) = crate::ui::chrome::setting_segmented(
                        ui,
                        ("effort", kind.slug()),
                        "Reasoning level",
                        Some("For GPT reasoning models (gpt-5, o-series) and ChatGPT Codex."),
                        &labels,
                        selected_idx,
                    ) {
                        self.conv.settings.provider_mut(kind).effort = values[i].0.to_string();
                    }
                } else if let Some(i) = setting_select(
                    ui,
                    ("effort", kind.slug()),
                    "Effort",
                    Some("For Claude 4.6+ adaptive-thinking models."),
                    values[selected_idx].1,
                    || {
                        values
                            .iter()
                            .map(|(value, label)| SelectOption::new(*label, current == *value))
                            .collect()
                    },
                ) {
                    self.conv.settings.provider_mut(kind).effort = values[i].0.to_string();
                }
            }
        });
    }
}

/// Where to get a key for `kind`, when its page is the provider's own (not a custom URL).
fn key_signup_link(
    kind: LlmProviderKind,
    settings: &crate::settings::AppSettings,
) -> Option<(&'static str, &'static str)> {
    let base_url = settings.provider(kind).base_url.to_ascii_lowercase();
    let official = base_url.trim().is_empty() || base_url == kind.default_base_url();
    match kind {
        LlmProviderKind::OpenRouter if official => Some((
            "Get an OpenRouter key \u{2197}",
            "https://openrouter.ai/keys",
        )),
        LlmProviderKind::OpenAi if official => Some((
            "Get an OpenAI key \u{2197}",
            "https://platform.openai.com/api-keys",
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signup_links_only_for_the_official_endpoint() {
        let mut settings = crate::settings::AppSettings::default();
        assert!(key_signup_link(LlmProviderKind::OpenRouter, &settings).is_some());
        assert!(key_signup_link(LlmProviderKind::Ollama, &settings).is_none());
        settings.provider_mut(LlmProviderKind::OpenAi).base_url = "http://localhost:9000/v1".into();
        assert!(key_signup_link(LlmProviderKind::OpenAi, &settings).is_none());
    }

    #[test]
    fn key_first_is_decided_once_per_provider() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let kind = LlmProviderKind::MetaMuse;
        let had_env = std::env::var_os("MODEL_API_KEY").is_some();
        app.conv.settings.provider_mut(kind).api_key.clear();
        app.conv.settings_page.key_first = None;
        assert_eq!(app.provider_key_first(kind), !had_env);

        // Typing a key keeps the order the page opened with.
        app.conv.settings.provider_mut(kind).api_key = "placeholder".into();
        assert_eq!(app.provider_key_first(kind), !had_env);
        // Another provider decides afresh.
        assert!(!app.provider_key_first(LlmProviderKind::Ollama));
        assert!(!app.provider_key_first(kind));
        app.conv.settings.provider_mut(kind).api_key.clear();
        app.conv.settings_page.key_edited = None;
    }
}
