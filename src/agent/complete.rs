//! One-shot LLM text completion (no tools) used for the "generate commit message" button and
//! chat titles.
//!
//! Reuses the provider dispatch of normal agent runs, but with no tool definitions and a single
//! round, so the model just returns plain text. Deltas are
//! streamed back over the channel, followed by a terminal [`CompleteEvent::Done`]. The Claude
//! and Codex agents answer through their own CLI instead (see [`super::cli_complete`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use serde_json::{Value, json};

use crate::agent::approval::ApprovalGate;
use crate::agent::events::AgentEvent;
use crate::settings::{AppSettings, LlmProviderKind, ProviderConfig, WebSearchBackend};

/// One streaming event from a completion run.
#[derive(Debug)]
pub enum CompleteEvent {
    /// Incremental generated text.
    Delta(String),
    /// A replacement provider starts from the original prompt.
    Reset,
    /// Terminal event: `Ok` carries the full accumulated text, `Err` carries a message.
    Done(Result<String, String>),
}

/// Request payload for a one-shot completion.
pub struct CompleteRequest {
    pub config: ProviderConfig,
    pub system_prompt: String,
    pub user_prompt: String,
    /// Optional max output characters before we stop early (used to keep commit
    /// messages short). `None` = no cap.
    pub max_chars: Option<usize>,
    pub effort_override: Option<String>,
}

/// Spawn a background completion. The returned [`Receiver`] yields deltas and a final
/// [`CompleteEvent::Done`]. Cancelling is not exposed (the run finishes in one round);
/// the handle stays alive until the worker thread exits.
pub fn spawn_completion(
    settings: &AppSettings,
    req: CompleteRequest,
) -> (Receiver<CompleteEvent>, JoinHandle<()>) {
    let (tx, rx) = mpsc::channel::<CompleteEvent>();
    let settings = settings.clone();
    let handle = std::thread::spawn(move || run(settings, req, tx));
    (rx, handle)
}

fn run(settings: AppSettings, req: CompleteRequest, tx: Sender<CompleteEvent>) {
    let rt = match crate::runtime::runtime() {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(CompleteEvent::Done(Err(e)));
            return;
        }
    };
    rt.block_on(async move {
        let result = complete_with_failover(settings, req, &tx).await;
        let _ = tx.send(CompleteEvent::Done(result));
    });
}

/// Helpers have no interactive turn to resume. Retry the original input once per eligible
/// provider, without sleeping in the background for a quota reset.
async fn complete_with_failover(
    mut settings: AppSettings,
    mut req: CompleteRequest,
    tx: &Sender<CompleteEvent>,
) -> Result<String, String> {
    use crate::router::{helper_config, quota, subscription};
    let router = LlmProviderKind::Router;
    let routed = req.config.provider == router;
    let route = if routed {
        req.config.clone()
    } else {
        settings.provider(router).clone()
    };
    let chars = req.user_prompt.len();
    req.config = helper_config(&settings, req.config, chars);
    if req.config.provider == router {
        return Err("No eligible provider for this completion.".into());
    }
    loop {
        let kind = req.config.provider;
        let model = &req.config.model_id;
        let error = if quota::is_exhausted(kind, model) {
            format!("{} has reached its usage limit.", kind.label())
        } else {
            match run_async(&req, tx).await {
                Err(error) if quota::is_quota_error(&error) => {
                    quota::start_cooldown(kind, model, &error, super::runner::QUOTA_COOLDOWN);
                    error
                }
                result => return result,
            }
        };
        if !settings.router.failover
            || (!routed && !kind.is_acp() && !subscription(&settings, kind))
        {
            return Err(error);
        }
        settings.router.prefs_mut(kind).enabled = false;
        if !routed {
            crate::router::restrict_to_subscriptions(&mut settings);
        }
        req.config = helper_config(&settings, route.clone(), chars);
        if req.config.provider == router {
            return Err(error);
        }
        let _ = tx.send(CompleteEvent::Reset);
    }
}

async fn run_async(req: &CompleteRequest, tx: &Sender<CompleteEvent>) -> Result<String, String> {
    let CompleteRequest {
        config: cfg,
        system_prompt,
        user_prompt,
        max_chars,
        effort_override,
    } = req;

    let max_chars = *max_chars;
    let client = crate::agent::dispatch::streaming_client(cfg, 60)?;

    // No tools, no approval, single round.
    let tools: Vec<Value> = Vec::new();
    let mut messages: Vec<Value> = vec![
        json!({ "role": "system", "content": system_prompt }),
        json!({ "role": "user", "content": user_prompt }),
    ];
    let cancel = Arc::new(AtomicBool::new(false));
    let (_approval_tx, approval_rx) = mpsc::channel();
    let mut gate = ApprovalGate::new(
        crate::agent::approval::ApprovalPolicy::disabled(),
        approval_rx,
    );
    let max_rounds = 1;

    // Bridge agent events into completion deltas.
    let (agent_tx, agent_rx) = mpsc::channel::<AgentEvent>();
    // `collect_deltas` blocks on a std channel, so it must not occupy a runtime worker.
    let delta_tx = tx.clone();
    let collector =
        tokio::task::spawn_blocking(move || collect_deltas(agent_rx, delta_tx, max_chars));

    let cwd = std::path::Path::new(".");
    let tool_env = crate::agent::tools::ToolEnv {
        enabled: Vec::new(),
        web_search_url: String::new(),
        web_search_backend: WebSearchBackend::default(),
        // Inert: completion runs have no tools enabled.
        bash_timeout_cap_secs: 300,
        mcp: None,
        undo_journal: None,
        subagent: None,
        evidence: None,
        delegation: None,
        image_gen: None,
        browser_chat: None,
    };

    if cfg.is_acp() {
        drop(agent_tx);
        let _ = collector.await;
        // An ACP session is a full interactive agent. Claude Code and Codex have a one-shot
        // CLI on the same login; the other agents have no cheap path for helpers.
        if !crate::agent::cli_complete::supports(cfg.provider) {
            return Err(format!(
                "{} cannot draft text on its own. Pick another provider for commit messages \
                 and chat titles in Settings.",
                cfg.provider.label()
            ));
        }
        let text = crate::agent::cli_complete::complete(cfg, system_prompt, user_prompt, max_chars)
            .await?;
        let _ = tx.send(CompleteEvent::Delta(text.clone()));
        return Ok(text);
    }
    let r = {
        crate::agent::dispatch::run_provider_loop(
            crate::agent::dispatch::DispatchParams {
                cfg,
                client: &client,
                tunnels: None,
                cwd,
                env: &tool_env,
                tx: &agent_tx,
                cancel: &cancel,
                gate: &mut gate,
                max_rounds,
                effort_override: effort_override.as_deref(),
                context_char_budget: usize::MAX,
                tools_chars: 0,
                steer: None,
                session_id: None,
            },
            &mut messages,
            &tools,
        )
        .await
    };

    // The agent producer side is done; drop the sender so the collector finishes.
    drop(agent_tx);
    let collected = collector
        .await
        .map_err(|e| format!("collector join: {e}"))??;

    if let Err(e) = r {
        if cancel.load(Ordering::SeqCst) {
            return Err("Cancelled".to_string());
        }
        return Err(e);
    }
    Ok(collected)
}

/// Consume [`AgentEvent`]s and forward text deltas to the completion channel,
/// accumulating the full text. Honors an optional character cap by stopping early.
fn collect_deltas(
    rx: mpsc::Receiver<AgentEvent>,
    tx: Sender<CompleteEvent>,
    max_chars: Option<usize>,
) -> Result<String, String> {
    let mut out = String::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            AgentEvent::TextDelta(d) => {
                out.push_str(&d);
                let _ = tx.send(CompleteEvent::Delta(d));
                if let Some(cap) = max_chars
                    && out.chars().count() >= cap
                {
                    break;
                }
            }
            AgentEvent::Finished(crate::agent::AgentOutcome::Failed { error }) => {
                return Err(error);
            }
            AgentEvent::Finished(crate::agent::AgentOutcome::Cancelled) => {
                return Err("Cancelled".to_string());
            }
            // The round is being re-sent after a dropped stream: discard the partial
            // text so the retried generation does not get appended to it.
            AgentEvent::StreamRetry { .. } => out.clear(),
            _ => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::quota;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    #[tokio::test]
    async fn helpers_retry_on_quota_and_skip_the_exhausted_subscription_next_time() {
        let _guard = quota::TEST_LOCK.lock().await;
        crate::secrets::use_mock_store();
        let mut settings = AppSettings::default();
        let first = LlmProviderKind::OpenCodeGo;
        let next = LlmProviderKind::OpenAi;
        for kind in LlmProviderKind::ALL {
            settings.router.prefs_mut(kind).enabled = [first, next].contains(&kind);
        }
        let limit = MockServer::start().await;
        let ready = MockServer::start().await;
        for (kind, server) in [(first, &limit), (next, &ready)] {
            quota::clear_cooldown(kind);
            settings.router.prefs_mut(kind).billing = Some(crate::settings::Billing::Subscription);
            let cfg = settings.provider_mut(kind);
            cfg.api_key = "test-key".into();
            cfg.model_id = "gpt-5-mini".into();
            cfg.base_url = format!("{}/v1", server.uri());
        }
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429).set_body_string("usage limit reached"))
            .expect(1)
            .mount(&limit)
            .await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).insert_header("content-type","text/event-stream")
            .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")).expect(2).mount(&ready).await;
        for _ in 0..2 {
            let req = CompleteRequest {
                config: settings.provider(first).clone(),
                system_prompt: "Summarize".into(),
                user_prompt: "test".into(),
                max_chars: None,
                effort_override: None,
            };
            let (tx, rx) = mpsc::channel();
            assert_eq!(
                complete_with_failover(settings.clone(), req, &tx)
                    .await
                    .unwrap(),
                "done"
            );
            assert!(matches!(rx.try_recv(), Ok(CompleteEvent::Reset)));
        }
        quota::clear_cooldown(first);
    }
}
