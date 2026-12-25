//! Background provider model discovery, including ACP warming.

use eframe::egui;

use crate::app::task_runner::spawn_async_task;
use crate::oauth::{ensure_codex_access_token, load_oauth_store};
use crate::settings::{LlmProviderKind, ProviderConfig};

use super::super::{ModelFetchMsg, OxiApp};

/// How long to wait before loading the model list again after the provider was unreachable.
pub(crate) const UNREACHABLE_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

/// A model-list error that means the provider could not be reached at all (as opposed to
/// answering with a refusal), so trying again later may work.
pub(crate) fn is_unreachable(error: &str) -> bool {
    error.contains("models request failed")
}

impl OxiApp {
    // ── Model list fetch ─────────────────────────────────────────────────────
    /// Ensure the active provider's model catalog has been fetched at least once
    /// (e.g. on startup) so the composer model dropdown offers the full list
    /// instead of falling back to just the current model id.
    pub(crate) fn ensure_active_models_fetched(&mut self, ctx: &egui::Context) {
        let kind = self.conv.settings.active_provider;
        if self.new_chat_needs_acp_warm(kind) {
            self.spawn_acp_warm(ctx, kind);
            return;
        }
        // Already fetched, in flight, or failed? Then nothing to do — don't auto-retry every
        // frame (a failed retry would re-launch the ACP subprocess on each repaint). The manual
        // refresh button clears the error and re-fetches. The one exception: a provider that
        // could not be reached at all (offline, VPN down) is tried again every so often.
        if let Some(f) = self.conv.fetched_models.get(&kind)
            && (f.loading || !f.models.is_empty() || f.error.is_some())
        {
            let retry = !f.loading
                && f.models.is_empty()
                && f.unreachable_since
                    .is_some_and(|t| t.elapsed() >= UNREACHABLE_RETRY);
            if !retry {
                if let Some(t) = f.unreachable_since
                    && f.models.is_empty()
                {
                    ctx.request_repaint_after(UNREACHABLE_RETRY.saturating_sub(t.elapsed()));
                }
                return;
            }
        }
        self.spawn_model_fetch(ctx, kind);
    }

    /// The agent's config options are published per chat, so a new chat needs its own warm
    /// agent even though the provider's model list was already loaded by another chat. Only
    /// idle, empty chats: their first prompt reuses the subprocess, while warming every old
    /// chat that is merely viewed would leave idle agents behind. One warm at a time, and none
    /// after a failed one (the manual refresh button clears the error).
    fn new_chat_needs_acp_warm(&self, kind: LlmProviderKind) -> bool {
        let cfg = self.conv.settings.provider(kind);
        if !cfg.is_acp() {
            return false;
        }
        if self
            .conv
            .fetched_models
            .get(&kind)
            .is_some_and(|f| f.loading || f.error.is_some())
        {
            return false;
        }
        let key = self.active_session_key();
        if !self.session_by_key(key).messages.is_empty()
            || self.run_state(key).is_some_and(|r| r.agent_rx.is_some())
        {
            return false;
        }
        crate::agent::acp::config_options::options(
            &self.acp_session_key(key),
            &cfg.effective_acp_command(),
        )
        .is_none()
    }

    /// Warm the Claude Code (ACP) subprocess for the active session in the background and load
    /// its advertised model list, if a fetch isn't already in flight. Reuses the same per-session
    /// key as [`Self::send_prompt_payload`] so the warmed subprocess is reused by the first
    /// prompt. Results arrive on `conv.model_rxs` (as a [`ModelFetchMsg`]) and are drained each
    /// frame like an HTTP model fetch.
    fn spawn_acp_warm(&mut self, ctx: &egui::Context, kind: LlmProviderKind) {
        let entry = self.conv.fetched_models.entry(kind).or_default();
        if entry.loading {
            return;
        }
        entry.loading = true;
        entry.error = None;

        let cfg = self.conv.settings.provider(kind).clone();
        let key = self.active_session_key();
        // Only bind the warmed subprocess to the active chat when warming the active chat's
        // own idle provider. Browsing another provider in the model picker or refreshing in
        // Settings must probe under a disposable key so it never kills the active chat's live
        // agent or disrupts a running turn.
        let use_probe_key = kind != self.conv.settings.active_provider
            || self.is_remote_key(key)
            || self
                .run_state(key)
                .is_some_and(|r| r.waiting_response || r.agent_rx.is_some());
        let acp_session_key = if use_probe_key {
            format!("mem:probe:{}:{}", kind.slug(), rand::random::<u64>())
        } else {
            self.acp_session_key(key)
        };
        // A remote chat's agent runs on its host; the one warmed here only lists the models.
        let cwd = if self.is_remote_key(key) {
            dirs::home_dir().unwrap_or_default()
        } else {
            std::path::PathBuf::from(self.conv.workspaces[key.workspace_idx].root_path.trim())
        };
        let env = cfg.acp_env();
        let command_line = cfg.effective_acp_command();
        let mcp_servers = self.conv.settings.effective_mcp_servers();
        let acp = self.acp.clone();

        let (tx, rx) = std::sync::mpsc::channel::<ModelFetchMsg>();
        self.conv.model_rxs.push(rx);
        let ctx = ctx.clone();
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        spawn_async_task(
            move |err| {
                let _ = err_tx.send(ModelFetchMsg {
                    provider: kind,
                    result: Err(err),
                });
                err_ctx.request_repaint();
            },
            move |rt| {
                let r = rt.block_on(acp.warm(crate::agent::acp::AcpWarm {
                    session_key: acp_session_key.clone(),
                    cwd,
                    command_line,
                    env,
                    model: cfg.model_id.clone(),
                    effort: cfg.effort.clone(),
                    mcp_servers,
                }));
                if use_probe_key {
                    acp.close(&acp_session_key);
                }
                let _ = tx.send(ModelFetchMsg {
                    provider: kind,
                    result: r,
                });
                ctx.request_repaint();
            },
        );
    }

    /// Launch the active chat's ACP agent while a message is being typed into it, so sending
    /// doesn't wait for the launch. The agent may have been stopped for idling (see
    /// `acp::reaper`) or never started since oxi opened. Launched with exactly what the prompt
    /// will use, so the prompt reuses it.
    pub(crate) fn prewarm_typed_acp_chat(&mut self, ctx: &egui::Context) {
        /// A launch that failed (or is slow) is not tried again sooner than this.
        const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(60);
        if self.current_composer().input.trim().is_empty() {
            return;
        }
        let key = self.active_session_key();
        // A daemon-backed chat's agent runs in its daemon.
        if self.is_daemon_key(key) {
            return;
        }
        // A new chat is warmed as soon as it opens (`new_chat_needs_acp_warm`).
        if self.session_by_key(key).messages.is_empty()
            || self.run_state(key).is_some_and(|r| r.agent_rx.is_some())
        {
            return;
        }
        let acp_session_key = self.acp_session_key(key);
        if crate::agent::acp::is_live(&acp_session_key)
            || self
                .conv
                .acp_prewarmed_at
                .get(&acp_session_key)
                .is_some_and(|at| at.elapsed() < RETRY_AFTER)
        {
            return;
        }
        let session_config = self.ensure_session_config(key);
        if !session_config.provider.is_acp() {
            return;
        }
        self.conv
            .acp_prewarmed_at
            .insert(acp_session_key.clone(), std::time::Instant::now());
        // The same settings `send_prompt_payload` builds the prompt from.
        let mut settings = self.conv.settings.clone();
        session_config.apply_to_settings(&mut settings);
        let cfg = settings.active_config();
        let req = crate::agent::acp::AcpWarm {
            session_key: acp_session_key,
            cwd: std::path::PathBuf::from(self.conv.workspaces[key.workspace_idx].root_path.trim()),
            command_line: cfg.effective_acp_command(),
            env: cfg.acp_env(),
            model: cfg.model_id.clone(),
            effort: cfg.effort.clone(),
            mcp_servers: settings.effective_mcp_servers(),
        };
        let acp = self.acp.clone();
        let ctx = ctx.clone();
        spawn_async_task(
            |e| log::warn!("could not launch the ACP agent ahead of a prompt: {e}"),
            move |rt| {
                if let Err(e) = rt.block_on(acp.warm(req)) {
                    log::warn!("could not launch the ACP agent ahead of a prompt: {e}");
                }
                // The composer shows the agent's options once it is up.
                ctx.request_repaint();
            },
        );
    }

    /// Kick off a background `/v1/models` fetch for `kind`, if one isn't already in
    /// flight. Results arrive on `conv.model_rxs` and are drained each frame.
    pub(crate) fn spawn_model_fetch(&mut self, ctx: &egui::Context, kind: LlmProviderKind) {
        // While Settings shows a remote server, `self.conv.settings` is that server's copy:
        // never start its agents or call its endpoints from this computer.
        if self.conv.settings_page.swapped {
            return;
        }
        // Remote HF's useful catalog is the GGUF files downloaded on the SSH host. It must be
        // available while llama-server is stopped (so a model can be selected and started),
        // therefore list the managed directory over SSH rather than opening a runtime tunnel and
        // calling `/v1/models`.
        if kind == LlmProviderKind::RemoteHf {
            if self.conv.local_models.remote_list_loading {
                return;
            }
            self.spawn_remote_list(ctx);
            return;
        }
        // ACP agents advertise their models during session setup rather than over HTTP.
        if self.conv.settings.provider(kind).is_acp() {
            self.spawn_acp_warm(ctx, kind);
            return;
        }
        let cfg = self.conv.settings.provider(kind).clone();
        let entry = self.conv.fetched_models.entry(kind).or_default();
        if entry.loading {
            return;
        }
        entry.loading = true;
        entry.error = None;

        let (tx, rx) = std::sync::mpsc::channel::<ModelFetchMsg>();
        self.conv.model_rxs.push(rx);
        let ctx = ctx.clone();
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        let tunnels = self.tunnels.clone();
        spawn_async_task(
            move |err| {
                let _ = err_tx.send(ModelFetchMsg {
                    provider: kind,
                    result: Err(err),
                });
                err_ctx.request_repaint();
            },
            move |rt| {
                let client = match reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(30))
                    .tls_danger_accept_invalid_certs(cfg.allows_self_signed_tls())
                    .build()
                {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tx.send(ModelFetchMsg {
                            provider: kind,
                            result: Err(e.to_string()),
                        });
                        ctx.request_repaint();
                        return;
                    }
                };
                let mut oauth = load_oauth_store();
                let (base, key, extra) = if cfg.provider == LlmProviderKind::GptCodex
                    && oauth.openai_codex.is_some()
                {
                    let creds = match rt.block_on(ensure_codex_access_token(&client, &mut oauth)) {
                        Ok(creds) => creds,
                        Err(e) => {
                            let _ = tx.send(ModelFetchMsg {
                                provider: kind,
                                result: Err(e),
                            });
                            ctx.request_repaint();
                            return;
                        }
                    };
                    let base = if cfg.base_url.trim().is_empty() {
                        "https://chatgpt.com/backend-api/codex".to_string()
                    } else {
                        cfg.effective_base_url()
                    };
                    let extra = vec![
                        ("ChatGPT-Account-ID".to_string(), creds.1),
                        ("originator".to_string(), "codex_cli_rs".to_string()),
                    ];
                    (base, creds.0, extra)
                } else {
                    let base = match rt.block_on(crate::compute::resolve_base_url(&cfg, &tunnels)) {
                        Ok(b) => b,
                        Err(e) => {
                            let _ = tx.send(ModelFetchMsg {
                                provider: kind,
                                result: Err(e),
                            });
                            ctx.request_repaint();
                            return;
                        }
                    };
                    // OpenCode Go expects /v1/models but its default base lacks /v1.
                    let base = if cfg.provider == LlmProviderKind::OpenCodeGo
                        && !base.trim_end_matches('/').ends_with("/v1")
                    {
                        format!("{}/v1", base.trim_end_matches('/'))
                    } else {
                        base
                    };
                    // Anthropic-compatible APIs typically expose `/v1/models` relative to the
                    // same root used for `/v1/messages`; `fetch_models` appends that suffix.
                    let extra = if cfg.provider == LlmProviderKind::OpenRouter {
                        crate::agent::runner::openrouter_extra_headers(&cfg)
                    } else {
                        Vec::new()
                    };
                    let key = match resolve_fetch_key(&cfg) {
                        Ok(k) => k,
                        Err(e) => {
                            let _ = tx.send(ModelFetchMsg {
                                provider: kind,
                                result: Err(e),
                            });
                            ctx.request_repaint();
                            return;
                        }
                    };
                    (base, key, extra)
                };
                let r = rt.block_on(crate::agent::fetch_models(&client, &base, &key, &extra));
                let r = r.map(|ms| ms.into_iter().map(|m| m.id).collect::<Vec<_>>());
                let _ = tx.send(ModelFetchMsg {
                    provider: kind,
                    result: r,
                });
                ctx.request_repaint();
            },
        );
    }
}

/// How long the API key field must sit still before the new key is checked.
pub(crate) const KEY_CHECK_QUIET_SECS: f64 = 0.8;

/// Opening words of the message for a key the provider refused (HTTP 401/403).
pub(crate) const KEY_REJECTED: &str = "The provider rejected this API key.";

/// Providers whose key is required and whose model list needs it, so loading the list is
/// a check of the key.
pub(crate) fn model_list_checks_key(kind: LlmProviderKind) -> bool {
    matches!(
        kind,
        LlmProviderKind::OpenAi
            | LlmProviderKind::OpenRouter
            | LlmProviderKind::AzureOpenAi
            | LlmProviderKind::CustomAnthropic
            | LlmProviderKind::OpenCodeGo
            | LlmProviderKind::MetaMuse
    )
}

/// A model-list error in words a person can act on, with the raw reason kept short at the
/// end. Errors that are already plain pass through unchanged.
pub(crate) fn friendly_fetch_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let has = |code: &str| lower.contains(&format!("http {code}"));
    let plain = if has("401") || has("403") {
        format!("{KEY_REJECTED} Check that it was copied in full and is still active.")
    } else if has("402") {
        "This account is out of credits. Add credits on the provider's website, then try again."
            .to_owned()
    } else if has("404") {
        "There is no model list at this address. Check the base URL, or type the model id."
            .to_owned()
    } else if has("429") {
        "The provider is rate-limiting requests. Wait a moment, then refresh.".to_owned()
    } else if lower.starts_with("models request failed") {
        "Couldn't reach the provider. Check your internet connection and the base URL.".to_owned()
    } else {
        return raw.to_owned();
    };
    let detail: String = raw.chars().take(160).collect();
    let ellipsis = if raw.chars().count() > 160 {
        "\u{2026}"
    } else {
        ""
    };
    format!("{plain}\nDetails: {detail}{ellipsis}")
}

impl OxiApp {
    /// One line under the API key field: checking, works, or rejected. Hidden while the key
    /// is being edited (the last result was for an older key) and for providers whose model
    /// list says nothing about the key.
    pub(super) fn key_status(&self, kind: LlmProviderKind) -> Option<(String, egui::Color32)> {
        if self.is_remote_settings_scope()
            || !model_list_checks_key(kind)
            || self.conv.settings.provider(kind).api_key.trim().is_empty()
            || self
                .conv
                .settings_page
                .key_edited
                .is_some_and(|(k, _)| k == kind)
        {
            return None;
        }
        let f = self.conv.fetched_models.get(&kind)?;
        if f.loading {
            Some((
                "Checking the key\u{2026}".to_owned(),
                crate::theme::c_text_muted(),
            ))
        } else if let Some(e) = f.error.as_deref().filter(|e| e.starts_with(KEY_REJECTED)) {
            // The whole first line, recovery hint included: the Model card no longer repeats
            // this error as a banner.
            let line = e.lines().next().unwrap_or(KEY_REJECTED);
            Some((format!("\u{2715} {line}"), crate::theme::c_error_fg()))
        } else if f.error.is_none() && !f.models.is_empty() {
            Some(("\u{2713} Key works".to_owned(), crate::theme::c_success()))
        } else {
            None
        }
    }

    /// The last check said the saved key is rejected (and the user isn't editing it).
    pub(super) fn key_rejected(&self, kind: LlmProviderKind) -> bool {
        self.key_status(kind).is_some()
            && self
                .conv
                .fetched_models
                .get(&kind)
                .and_then(|f| f.error.as_deref())
                .is_some_and(|e| e.starts_with(KEY_REJECTED))
    }

    /// Once the edited key has sat still for a moment, reload the provider's model list:
    /// that checks the key and fills the model picker in one go. Waits for a list load
    /// that is already running, since it used the old key.
    pub(super) fn check_edited_key(&mut self, ctx: &egui::Context) {
        if self.is_remote_settings_scope() {
            self.conv.settings_page.key_edited = None;
            return;
        }
        let Some((kind, at)) = self.conv.settings_page.key_edited else {
            return;
        };
        if !model_list_checks_key(kind) {
            self.conv.settings_page.key_edited = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        let busy = self
            .conv
            .fetched_models
            .get(&kind)
            .is_some_and(|f| f.loading);
        if now - at < KEY_CHECK_QUIET_SECS || busy {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                (KEY_CHECK_QUIET_SECS - (now - at)).max(0.1),
            ));
            return;
        }
        self.conv.settings_page.key_edited = None;
        if self.conv.settings.provider(kind).api_key.trim().is_empty() {
            return;
        }
        self.spawn_model_fetch(ctx, kind);
    }
}

/// Resolve the bearer key to use for a model-list fetch (mirrors the runner's auth fallbacks).
fn resolve_fetch_key(cfg: &ProviderConfig) -> Result<String, String> {
    let key = cfg.api_key.trim();
    if !key.is_empty() {
        return Ok(key.to_string());
    }
    match cfg.provider {
        LlmProviderKind::OpenAi | LlmProviderKind::GptCodex => {
            std::env::var("OPENAI_API_KEY").map_err(|_| "Set an API key to list models.".into())
        }
        LlmProviderKind::OpenRouter => {
            std::env::var("OPENROUTER_API_KEY").map_err(|_| "Set an API key to list models.".into())
        }
        LlmProviderKind::MetaMuse => {
            std::env::var("MODEL_API_KEY").map_err(|_| "Set an API key to list models.".into())
        }
        LlmProviderKind::CustomAnthropic => std::env::var("CUSTOM_ANTHROPIC_API_KEY")
            .or_else(|_| std::env::var("ANTHROPIC_API_KEY"))
            .map_err(|_| "Set an API key to list models.".into()),
        LlmProviderKind::AzureOpenAi => std::env::var("AZURE_OPENAI_API_KEY")
            .map_err(|_| "Set an API key to list models.".into()),
        // OpenCode Go, LM Studio, and Ollama may expose the model list without auth.
        LlmProviderKind::OpenCodeGo | LlmProviderKind::LmStudio | LlmProviderKind::Ollama => {
            Ok(String::new())
        }
        LlmProviderKind::LlamaCpp => Ok(std::env::var("LLAMA_API_KEY").unwrap_or_default()),
        LlmProviderKind::LocalHf
        | LlmProviderKind::RemoteHf
        | LlmProviderKind::ClaudeCodeAcp
        | LlmProviderKind::CursorAcp
        | LlmProviderKind::CodexAcp
        | LlmProviderKind::MuseCodeAcp
        | LlmProviderKind::AntigravityAcp
        | LlmProviderKind::CopilotAcp
        | LlmProviderKind::OpenCodeAcp
        | LlmProviderKind::Router
        | LlmProviderKind::Orchestrator => Ok(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::FetchedModels;

    fn app() -> OxiApp {
        crate::secrets::use_mock_store();
        OxiApp::new()
    }

    #[test]
    fn fetch_errors_read_as_plain_advice() {
        let e = friendly_fetch_error("models HTTP 401 Unauthorized: {\"error\":\"bad key\"}");
        assert!(e.starts_with(KEY_REJECTED), "{e}");
        assert!(e.contains("Details: models HTTP 401"), "{e}");
        assert!(friendly_fetch_error("models HTTP 403 Forbidden: no").starts_with(KEY_REJECTED));
        assert!(friendly_fetch_error("models HTTP 402 Payment Required: x").contains("credits"));
        assert!(friendly_fetch_error("models HTTP 404 Not Found: x").contains("base URL"));
        assert!(
            friendly_fetch_error("models request failed: dns error").contains("Couldn't reach")
        );
        // Plain errors stay as they are.
        assert_eq!(
            friendly_fetch_error("Set an API key to list models."),
            "Set an API key to list models."
        );
        // Long bodies are cut short.
        let long = format!("models HTTP 401 Unauthorized: {}", "x".repeat(500));
        assert!(friendly_fetch_error(&long).chars().count() < 300);
    }

    #[test]
    fn key_status_follows_the_last_check() {
        let mut app = app();
        let kind = LlmProviderKind::OpenRouter;
        app.conv.settings.provider_mut(kind).api_key = "placeholder".into();
        app.conv.settings_page.key_edited = None;

        app.conv.fetched_models.insert(
            kind,
            FetchedModels {
                loading: true,
                ..Default::default()
            },
        );
        assert!(app.key_status(kind).unwrap().0.contains("Checking"));

        app.conv.fetched_models.insert(
            kind,
            FetchedModels {
                models: vec!["m".into()],
                ..Default::default()
            },
        );
        assert!(app.key_status(kind).unwrap().0.contains("works"));

        app.conv.fetched_models.insert(
            kind,
            FetchedModels {
                error: Some(friendly_fetch_error("models HTTP 401 Unauthorized: no")),
                ..Default::default()
            },
        );
        assert!(app.key_status(kind).unwrap().0.contains(KEY_REJECTED));
        // The recovery hint rides along, and the header badge turns to a warning.
        assert!(app.key_status(kind).unwrap().0.contains("copied in full"));
        assert!(app.key_rejected(kind));

        // While the key is being edited the old result no longer applies.
        app.conv.settings_page.key_edited = Some((kind, 0.0));
        assert!(app.key_status(kind).is_none());

        // Providers whose list doesn't need a key say nothing about it.
        app.conv.settings_page.key_edited = None;
        assert!(app.key_status(LlmProviderKind::Ollama).is_none());
        app.conv.settings.provider_mut(kind).api_key.clear();
    }

    #[test]
    fn an_edited_key_waits_for_a_quiet_moment() {
        let mut app = app();
        let ctx = egui::Context::default();
        let kind = LlmProviderKind::OpenRouter;
        app.conv.settings.provider_mut(kind).api_key = "placeholder".into();
        // A list load with the old key is still running: wait for it.
        app.conv.fetched_models.insert(
            kind,
            FetchedModels {
                loading: true,
                ..Default::default()
            },
        );
        app.conv.settings_page.key_edited = Some((kind, -10.0));
        app.check_edited_key(&ctx);
        assert!(app.conv.settings_page.key_edited.is_some());

        // Typing just now: wait.
        app.conv.fetched_models.remove(&kind);
        app.conv.settings_page.key_edited = Some((kind, ctx.input(|i| i.time)));
        app.check_edited_key(&ctx);
        assert!(app.conv.settings_page.key_edited.is_some());

        // A cleared key isn't checked, and the edit is done with.
        app.conv.settings.provider_mut(kind).api_key.clear();
        app.conv.settings_page.key_edited = Some((kind, -10.0));
        app.check_edited_key(&ctx);
        assert!(app.conv.settings_page.key_edited.is_none());
        assert!(!app.conv.fetched_models.contains_key(&kind));

        // Providers that don't check keys drop the edit straight away.
        app.conv.settings_page.key_edited = Some((LlmProviderKind::Ollama, -10.0));
        app.check_edited_key(&ctx);
        assert!(app.conv.settings_page.key_edited.is_none());
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use crate::app::state::FetchedModels;

    #[test]
    fn an_unreachable_provider_is_tried_again_later() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let ctx = egui::Context::default();
        let kind = LlmProviderKind::OpenRouter;
        app.conv.settings.active_provider = kind;
        let failed = |ago: std::time::Duration, error: &str| FetchedModels {
            error: Some(error.into()),
            unreachable_since: std::time::Instant::now().checked_sub(ago),
            ..Default::default()
        };

        // Just failed: wait.
        app.conv.fetched_models.insert(
            kind,
            failed(
                std::time::Duration::ZERO,
                "models request failed: dns error",
            ),
        );
        app.ensure_active_models_fetched(&ctx);
        assert!(!app.conv.fetched_models[&kind].loading);

        // A refusal isn't retried on its own.
        app.conv.fetched_models.insert(
            kind,
            FetchedModels {
                error: Some("models HTTP 401 Unauthorized: no".into()),
                ..Default::default()
            },
        );
        app.ensure_active_models_fetched(&ctx);
        assert!(!app.conv.fetched_models[&kind].loading);

        // Unreachable a while ago: try again.
        app.conv.fetched_models.insert(
            kind,
            failed(
                UNREACHABLE_RETRY + std::time::Duration::from_secs(1),
                "models request failed: dns error",
            ),
        );
        app.ensure_active_models_fetched(&ctx);
        assert!(app.conv.fetched_models[&kind].loading);
    }

    #[test]
    fn only_network_failures_count_as_unreachable() {
        assert!(is_unreachable(
            "models request failed: error sending request"
        ));
        assert!(!is_unreachable("models HTTP 401 Unauthorized: no"));
        assert!(!is_unreachable("Set an API key to list models."));
    }
}
