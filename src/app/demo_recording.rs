//! Scripted product demo, rendered offscreen from the real UI.
//!
//! `scripts/render-demo.sh` runs the ignored `record_demo` test, a guided tour composed on a
//! stage (see `stage`), and turns it into the website video and the README GIF. The agent's
//! turns are scripted (no model is called), but their tools run for real against a generated
//! sample project, so the test output and the diffs are genuine.
//!
//! Isolation: the process uses a throwaway `HOME` and an in-memory credential store, so it
//! never touches the user's settings, chats or keychain.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Event};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

use super::OxiApp;
use crate::agent::tools::{ToolEnv, run_tool};
use crate::agent::{AgentEvent, AgentOutcome, TokenUsage};
use crate::model::{AssistantBlock, MsgRole};
use crate::settings::LlmProviderKind;

mod fixtures;
mod stage;
mod switch;
mod workflow_review;

use fixtures::{
    chunks, create_project, heavy_transcript, message, paint_traffic_lights, seed_chats,
    seed_local_model, seed_settings,
};

const FPS: u64 = 30;
const FRAME: Duration = Duration::from_millis(1000 / FPS);
const SIZE: egui::Vec2 = egui::vec2(1240.0, 780.0);
const SCALE: f32 = 2.0;
const MODEL: &str = "qwen2.5-coder-7b-instruct-q4_k_m.gguf";

#[test]
#[ignore = "renders the website demo; run through scripts/render-demo.sh"]
fn record_demo() {
    let video = PathBuf::from(std::env::var("OXI_DEMO_VIDEO").expect("OXI_DEMO_VIDEO"));
    let stills = std::env::var_os("OXI_DEMO_STILLS").map(PathBuf::from);
    let mut rec = setup(stills, Some(&video), TOUR_CHAPTERS.to_vec());
    tour(&mut rec);
    if let Some(stage) = rec.stage.take() {
        stage.finish();
    }
}

/// Every key screen as a still, without the video frames or real-time pacing. Used to review UI
/// changes: `OXI_GALLERY=/some/dir cargo test --release render_gallery -- --ignored`.
#[test]
#[ignore = "renders UI review stills; set OXI_GALLERY to the output folder"]
fn render_gallery() {
    let stills = PathBuf::from(std::env::var("OXI_GALLERY").expect("OXI_GALLERY"));
    let mut rec = setup(Some(stills), None, Vec::new());
    run_gallery(&mut rec);
}

/// Renders the extra staged README & website screenshots (Orchestrator, Evidence, Browser,
/// Connectors, Document viewers, and Multi-server / Server picker) into `OXI_DEMO_STILLS`
/// in the exact same stage style as `record_demo`.
#[test]
#[ignore = "renders staged README and website feature screenshots; set OXI_DEMO_STILLS"]
fn render_readme_extras() {
    let stills = PathBuf::from(std::env::var("OXI_DEMO_STILLS").expect("OXI_DEMO_STILLS"));
    let mut rec = setup(Some(stills), None, Vec::new());
    render_orchestrator_stage(&mut rec);
    render_evidence_stage(&mut rec);
    render_browser_stage(&mut rec);
    render_connectors_stage(&mut rec);
    render_documents_stage(&mut rec);
    render_servers_stage(&mut rec);
}

/// A fresh sample project, throwaway home and seeded app. With `video`, frames are composed on
/// the stage (with `chapters` on its rail) and encoded there, paced to `FPS`.
fn setup(
    stills: Option<PathBuf>,
    video: Option<&Path>,
    chapters: Vec<&'static str>,
) -> Recorder<'static> {
    let scratch = std::env::temp_dir().join(format!("oxi-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let home = scratch.join("home");
    let project = scratch.join("Projects").join("stats-kit");
    std::fs::create_dir_all(&home).unwrap();
    if let Some(stills) = &stills {
        std::fs::create_dir_all(stills).unwrap();
    }

    crate::secrets::use_mock_store();
    // SAFETY: set before any thread that reads the environment is started.
    unsafe { std::env::set_var("HOME", &home) };
    create_project(&project);
    // The app keys chats by the canonical workspace path (/private/var/… on macOS).
    let project = std::fs::canonicalize(&project).unwrap();
    std::env::set_current_dir(&project).unwrap();
    seed_settings();
    seed_chats(&project);

    let mut builder = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(SCALE);
    if video.is_some() {
        // Real-time animations: one step per video frame.
        builder = builder.with_step_dt(1.0 / FPS as f32);
    }
    let harness = builder
        .renderer(NoCursor(egui_kittest::wgpu::WgpuTestRenderer::new()))
        .build_eframe(|cc| {
            let mut app = OxiApp::new();
            crate::theme::set_active_fonts(crate::theme::FontSelection {
                ui: app.conv.settings.ui_font.clone(),
                mono: app.conv.settings.mono_font.clone(),
            });
            crate::theme::apply_theme(&cc.egui_ctx, &app.conv.settings.theme_id);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            seed_local_model(&mut app);
            app.conv.sidebar.width = 250.0;
            app.new_chat();
            app
        });
    Recorder {
        harness,
        stage: video.map(|video| stage::Stage::new(video, FPS, chapters)),
        stills,
        frame: 0,
        project: project.clone(),
        tx: None,
        tool_env: ToolEnv {
            enabled: vec![true; crate::settings::ALL_TOOL_NAMES.len()],
            web_search_url: String::new(),
            web_search_backend: Default::default(),
            bash_timeout_cap_secs: 60,
            mcp: None,
            undo_journal: None,
            subagent: None,
            evidence: None,
            delegation: None,
            image_gen: None,
        },
    }
}

fn run_gallery(rec: &mut Recorder<'_>) {
    let project = rec.project.clone();
    let rec = &mut *rec;
    if std::env::var_os("OXI_RESIZE_REVIEW").is_some() {
        review_live_resize(rec);
        return;
    }
    if std::env::var_os("OXI_POLISH_REVIEW").is_some() {
        review_ui_polish(rec);
        return;
    }
    if std::env::var_os("OXI_DIALOG_REVIEW").is_some() {
        review_dialogs(rec);
        return;
    }
    if std::env::var_os("OXI_SPLIT_REVIEW").is_some() {
        review_split_view(rec);
        return;
    }
    if std::env::var_os("OXI_ASSISTANT_REVIEW").is_some() {
        review_assistant(rec);
        return;
    }
    if std::env::var_os("OXI_WORKTREE_REVIEW").is_some() {
        review_worktree_sidebar(rec);
        return;
    }
    if std::env::var_os("OXI_PROJECT_SIDEBAR_REVIEW").is_some() {
        review_project_sidebar(rec);
        return;
    }

    if std::env::var_os("OXI_CHAT_NAV_REVIEW").is_some() {
        review_chat_navigation(rec);
        return;
    }

    if std::env::var_os("OXI_PICKER_REVIEW").is_some() {
        review_composer_pickers(rec);
        return;
    }

    if std::env::var_os("OXI_COMPOSER_REVIEW").is_some() {
        review_composer_typing(rec);
        return;
    }

    if std::env::var_os("OXI_ORCHESTRATOR_REVIEW").is_some() {
        review_orchestrator(rec);
        return;
    }

    if std::env::var_os("OXI_SUBAGENT_REVIEW").is_some() {
        review_subagent_chats(rec);
        return;
    }
    if std::env::var_os("OXI_WORKFLOW_REVIEW").is_some() {
        workflow_review::run(rec);
        return;
    }
    if std::env::var_os("OXI_ACP_REVIEW").is_some() {
        review_acp_ui(rec);
        return;
    }

    if std::env::var_os("OXI_STREAM_REVIEW").is_some() {
        review_streaming_ui(rec);
        return;
    }

    if std::env::var_os("OXI_EVIDENCE_REVIEW").is_some() {
        review_evidence_ui(rec);
        return;
    }

    if std::env::var_os("OXI_SELECTION_REVIEW").is_some() {
        review_selection_flicker(rec);
        return;
    }

    if let Ok(root) = std::env::var("OXI_REMOTE_REVIEW") {
        review_remote_workspace(rec, &root);
        return;
    }

    let gallery = true;
    // 1. The model is already downloaded and running: the guided Local HF setup.
    rec.harness.run_steps(4);
    if gallery {
        rec.still("empty-chat");
        rec.app().conv.settings.active_provider = LlmProviderKind::OpenRouter;
        rec.harness.run_steps(3);
        rec.still("empty-chat-setup");
        rec.app().conv.settings.active_provider = LlmProviderKind::LocalHf;
        use super::state::SettingsTab;
        {
            let app = rec.app();
            app.conv.settings.mcp_servers = vec![
                crate::settings::McpServerConfig {
                    name: "github".into(),
                    command: "npx".into(),
                    args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
                    ..Default::default()
                },
                crate::settings::McpServerConfig {
                    name: "docs".into(),
                    transport: crate::settings::McpTransport::Http,
                    url: "http://127.0.0.1:9/mcp".into(),
                    ..Default::default()
                },
            ];
            let servers = app.conv.settings.mcp_servers[1..].to_vec();
            app.mcp.sync_servers(&servers);
        }
        rec.app().open_settings_page();
        for (tab, name) in [
            (SettingsTab::Agent, "settings-agent"),
            (SettingsTab::Permissions, "settings-permissions"),
            (SettingsTab::ImageGen, "settings-image-gen"),
            (SettingsTab::GitHub, "settings-github"),
            (SettingsTab::Prompts, "settings-prompts"),
            (SettingsTab::Voice, "settings-voice"),
            (SettingsTab::Editor, "settings-editor"),
            (SettingsTab::Appearance, "settings-appearance"),
            (SettingsTab::Server, "settings-server"),
            (SettingsTab::About, "settings-about"),
        ] {
            rec.app().conv.settings_page.tab = tab;
            rec.harness.run_steps(3);
            if tab == SettingsTab::Server {
                // Phone access on (in the throwaway config folder); the status comes from a worker.
                crate::headless::phone::save(&crate::headless::phone::PhoneConfig {
                    port: crate::headless::phone::DEFAULT_PORT,
                    token: "0123456789abcdef0123456789abcdef".into(),
                    lan: false,
                })
                .unwrap();
                rec.app().conv.settings_page.server = Default::default();
                for _ in 0..40 {
                    rec.harness.run_steps(1);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            if tab == SettingsTab::Voice {
                rec.app().conv.settings.dictation.enabled = true;
                rec.harness.run_steps(3);
                rec.still(name);
                rec.app().conv.settings.dictation.backend =
                    crate::settings::DictationBackend::Claude;
                rec.harness.run_steps(3);
                rec.still("settings-voice-claude");
                rec.app().conv.settings.dictation = Default::default();
                continue;
            }
            rec.still(name);
            if matches!(
                tab,
                SettingsTab::Agent
                    | SettingsTab::Permissions
                    | SettingsTab::Editor
                    | SettingsTab::Prompts
                    | SettingsTab::ImageGen
            ) {
                rec.scroll_by(-700.0);
                rec.still(&format!("{name}-more"));
            }
        }
        // Settings search: the result list, then a hit's card scrolled to and flashing.
        rec.app().conv.settings_page.search = "awake".into();
        rec.harness.run_steps(3);
        rec.still("settings-search");
        {
            let app = rec.app();
            app.conv.settings_page.search.clear();
            app.conv.settings_page.tab = SettingsTab::Permissions;
        }
        crate::ui::chrome::request_settings_reveal(&rec.harness.ctx, "Approvals");
        rec.harness.run_steps(4);
        rec.still("settings-search-reveal");
        // The assistant hub with a standby. Its settings must not save themselves: the hub
        // would then try to reach the made-up servers.
        let now = rec.harness.ctx.input(|i| i.time);
        let servers = {
            let app = rec.app();
            app.conv.settings_page.tab = SettingsTab::Appearance;
            app.conv.settings_page.last_input_at = now + 60.0;
            app.conv.settings.assistant_hosts = vec!["local".into(), "gpu-box".into()];
            std::mem::replace(
                &mut app.conv.servers.servers,
                ["gpu-box", "mac-studio"]
                    .map(super::servers::SavedServer::new)
                    .into(),
            )
        };
        crate::ui::chrome::request_settings_reveal(&rec.harness.ctx, "Assistant hub");
        rec.harness.run_steps(4);
        rec.still("settings-assistant-hub");
        {
            let app = rec.app();
            app.conv.settings.assistant_hosts.clear();
            app.conv.settings_page.last_input_at = now;
            app.conv.servers.servers = servers;
        }
        // A pending change marks its page in the nav until it saves itself.
        rec.app().conv.settings.editor.minimap = !rec.app().conv.settings.editor.minimap;
        rec.app().conv.settings_page.tab = SettingsTab::Editor;
        rec.harness.run_steps(3);
        rec.still("settings-unsaved");
        // A long save error truncates before the buttons instead of running under them.
        rec.app().conv.settings_page.save_error = Some(
            "API keys couldn't be saved to the keychain. They work until oxi quits. Try \
             again to keep them. Reason: access to this item is restricted by the system \
             policy for this application"
                .into(),
        );
        rec.harness.run_steps(3);
        rec.still("settings-save-error");
        rec.app().conv.settings_page.save_error = None;
        // An automatic save shows a brief "Saved" chip in the corner.
        let now = rec.harness.ctx.input(|i| i.time);
        rec.app().conv.settings_page.saved_at = Some(now);
        rec.harness.run_steps(2);
        rec.still("settings-saved");
        rec.app().conv.settings_page.saved_at = None;
        // Search into a provider form: "API key" opens the form and flashes Connection.
        rec.app().conv.settings_page.search = "api key".into();
        rec.harness.run_steps(3);
        rec.still("settings-search-provider");
        rec.app().conv.settings_page.search.clear();
        rec.app().conv.settings.editor.minimap = !rec.app().conv.settings.editor.minimap;
        rec.app()
            .conv
            .settings
            .provider_mut(LlmProviderKind::LlamaCpp)
            .base_url = "http://localhost:8080".into();
        crate::router::quota::set_snapshot_for_tests(
            LlmProviderKind::ClaudeCodeAcp,
            crate::router::quota::QuotaSnapshot {
                windows: vec![
                    crate::router::quota::UsageWindow {
                        label: "5h".into(),
                        used_pct: 32.0,
                        resets_at: Some(crate::router::quota::now_secs() + 4_200),
                        model_scope: None,
                    },
                    crate::router::quota::UsageWindow {
                        label: "7d".into(),
                        used_pct: 61.0,
                        resets_at: Some(crate::router::quota::now_secs() + 200_000),
                        model_scope: None,
                    },
                ],
                plan: Some("max".into()),
                source: "Claude usage (Claude Code login)".into(),
                updated_at: crate::router::quota::now_secs(),
                ..Default::default()
            },
        );
        {
            let app = rec.app();
            app.conv.settings_page.tab = SettingsTab::Providers;
            app.conv.settings_page.provider_detail_open = false;
        }
        rec.harness.run_steps(3);
        rec.still("settings-providers-overview");
        for (kind, model) in [
            (LlmProviderKind::ClaudeCodeAcp, "opus"),
            (LlmProviderKind::CodexAcp, "gpt-6.3-astra"),
        ] {
            rec.app().conv.settings.toggle_star(kind, model);
        }
        for kind in [LlmProviderKind::LlamaCpp, LlmProviderKind::LocalHf] {
            rec.app().conv.settings.router.prefs_mut(kind).enabled = false;
        }
        for provider in [
            LlmProviderKind::Orchestrator,
            LlmProviderKind::Router,
            LlmProviderKind::LlamaCpp,
            LlmProviderKind::OpenAi,
            LlmProviderKind::ClaudeCodeAcp,
            LlmProviderKind::Ollama,
        ] {
            let app = rec.app();
            app.conv.settings_page.tab = SettingsTab::Providers;
            app.conv.settings_page.provider_tab = provider;
            app.conv.settings_page.provider_detail_open = true;
            rec.harness.run_steps(3);
            rec.still(&format!("settings-provider-{provider:?}").to_lowercase());
            if provider == LlmProviderKind::Orchestrator {
                rec.scroll_by(-700.0);
                rec.still("settings-provider-orchestrator-more");
            }
            if provider == LlmProviderKind::Router {
                rec.scroll_by(-900.0);
                rec.still("settings-provider-router-quota");
            }
        }
        // A pasted key is checked on its own: works, then rejected.
        {
            let app = rec.app();
            let kind = LlmProviderKind::OpenRouter;
            app.conv.settings_page.provider_tab = kind;
            app.conv.settings_page.key_edited = None;
            app.conv.settings.provider_mut(kind).api_key = "gallery-placeholder".into();
            app.conv.fetched_models.insert(
                kind,
                crate::app::state::FetchedModels {
                    models: vec!["openai/gpt-5.1".into(), "anthropic/claude-sonnet-5".into()],
                    ..Default::default()
                },
            );
        }
        rec.harness.run_steps(3);
        rec.still("settings-provider-key-works");
        {
            let app = rec.app();
            let kind = LlmProviderKind::OpenRouter;
            app.conv.fetched_models.insert(
                kind,
                crate::app::state::FetchedModels {
                    error: Some(
                        super::settings_ui::provider_models::friendly_fetch_error(
                            "models HTTP 401 Unauthorized: {\"error\":{\"message\":\"No auth credentials found\"}}",
                        ),
                    ),
                    ..Default::default()
                },
            );
        }
        rec.harness.run_steps(3);
        rec.still("settings-provider-key-rejected");
        {
            let app = rec.app();
            let kind = LlmProviderKind::OpenRouter;
            app.conv.settings.provider_mut(kind).api_key.clear();
            app.conv.fetched_models.remove(&kind);
        }
        rec.app().conv.settings_page.tab = SettingsTab::Providers;
        rec.app().conv.settings_page.open = false;
        rec.app().conv.settings_page.original = None;
        rec.harness.run_steps(3);
        // The status bar context popup with the subscription windows seeded above.
        let previous = rec.app().conv.settings.active_provider;
        rec.app().conv.settings.active_provider = LlmProviderKind::ClaudeCodeAcp;
        rec.app().conv.settings.router.read_claude_code_usage = true;
        let popup_id = egui::Id::new(crate::app::chat_status::CONTEXT_CARD_ID);
        egui::Popup::open_id(&rec.harness.ctx, popup_id);
        rec.harness.run_steps(3);
        rec.still("status-context-popup");
        egui::Popup::close_id(&rec.harness.ctx, popup_id);
        rec.app().conv.settings.active_provider = previous;
        rec.harness.run_steps(2);
        // OXI_SETTINGS_REVIEW=1: only the Settings stills above.
        if std::env::var_os("OXI_SETTINGS_REVIEW").is_some() {
            return;
        }
    }
    {
        let app = rec.app();
        app.open_settings_page();
        app.conv.settings_page.provider_tab = LlmProviderKind::LocalHf;
        app.conv.settings_page.provider_detail_open = true;
    }
    rec.hold(2.6);
    rec.still("local-models");
    rec.framed_still("local-models");
    {
        let app = rec.app();
        app.conv.settings_page.open = false;
        app.conv.settings_page.original = None;
        app.conv.composer.focus_next_frame = true;
    }

    // 2. Ask for a fix.
    rec.hold(1.0);
    rec.type_text("Run the tests and fix the failing one", 2);
    rec.hold(0.4);
    rec.begin_turn("Run the tests and fix the failing one");
    if gallery {
        rec.send(AgentEvent::Routed(Box::new(crate::model::RouteNote {
            provider: LlmProviderKind::ClaudeCodeAcp,
            model: "sonnet".into(),
            effort: "medium".into(),
            tier: "standard".into(),
            task: "debug".into(),
            strategy: "Balanced".into(),
            reason: "Standard task (fix, test). Claude Code (ACP) · sonnet because: right size \
                     for the task; subscription, 5h 32% used, 7d 61% \
                     used. Next best: OpenRouter · anthropic/claude-sonnet-4.5 (pay per use, ~$0.17)."
                .into(),
            alternatives: vec![
                "OpenRouter · anthropic/claude-sonnet-4.5 — score -8: pay per use, ~$0.17".into(),
            ],
            failover_from: None,
        interrupted_providers: Vec::new(),
            direct: false,
        })));
        rec.harness.run_steps(4);
        rec.still("chat-routed");
    }
    rec.hold(0.5);

    // 3. The agent works through it with real tools.
    fix_turn_tools(rec);
    rec.still("agent-run");
    rec.framed_still("agent");
    if gallery {
        for id in ["call_1", "call_2"] {
            let persist =
                crate::ui::preview_expand::expand_persist_id(egui::Id::new(("tool_pill", id)));
            rec.harness
                .ctx
                .data_mut(|d| d.insert_persisted(persist, true));
        }
        rec.harness.run_steps(4);
        rec.still("agent-run-expanded");
        for id in ["call_1", "call_2"] {
            let persist =
                crate::ui::preview_expand::expand_persist_id(egui::Id::new(("tool_pill", id)));
            rec.harness
                .ctx
                .data_mut(|d| d.insert_persisted(persist, false));
        }
    }
    // The same moment in every theme (stills only, not part of the video).
    for theme in [
        "antigravity",
        "mariana",
        "sublime",
        "midnight",
        "zed",
        "light",
        "dark",
    ] {
        crate::theme::apply_theme(&rec.harness.ctx, theme);
        rec.harness.run_steps(3);
        rec.still(&format!("theme-{theme}"));
    }
    let theme = rec.app().conv.settings.theme_id.clone();
    crate::theme::apply_theme(&rec.harness.ctx, &theme);
    rec.harness.run_steps(3);
    fix_turn_finish(rec);
    rec.hold(2.2);
    rec.still("chat");
    if gallery {
        // The notice after a crash last time.
        let crash = "oxi hit an internal error last time. The crash log has the details.";
        rec.app().conv.sidebar.notice = Some(crash.to_owned());
        rec.app().conv.sidebar.notice_file = Some(super::state::NoticeFile {
            for_text: crash.to_owned(),
            label: "Open crash log",
            path: crate::logging::crash_log_path(),
            reveal: false,
        });
        rec.harness.run_steps(3);
        rec.still("sidebar-notice");
        rec.app().conv.sidebar.notice = None;
        rec.harness.run_steps(2);
        {
            use crate::agent::activity_log::{self as activity, ActivityKind};
            activity::set_enabled(true);
            activity::log_json(
                ActivityKind::Request,
                "POST http://localhost:8080/v1/chat/completions",
                &serde_json::json!({
                    "model": "qwen2.5-coder-7b",
                    "stream": true,
                    "messages": [{ "role": "user", "content": "Run the tests and fix the failing one" }],
                }),
            );
            activity::log(
                ActivityKind::Retry,
                "Attempt 1/5 failed · POST http://localhost:8080/v1/chat/completions",
                "HTTP 503: loading model",
            );
            activity::log(
                ActivityKind::Response,
                "HTTP 200 OK · http://localhost:8080/v1/chat/completions · round 1",
                "data: {\"choices\":[{\"delta\":{\"content\":\"Running\"}}]}\n\ndata: [DONE]\n",
            );
            activity::log(
                ActivityKind::Tool,
                "bash",
                "Arguments:\n{ \"command\": \"python -m pytest -q\" }\n\nResult:\n5 passed",
            );
            let app = rec.app();
            app.conv.settings.activity_log_enabled = true;
            super::activity_window::toggle_activity_window(&rec.harness.ctx);
        }
        rec.harness.run_steps(3);
        rec.still("activity-log");
        super::activity_window::toggle_activity_window(&rec.harness.ctx);
        rec.app().conv.settings.activity_log_enabled = false;
        crate::agent::activity_log::set_enabled(false);
        {
            let app = rec.app();
            let key = app.active_session_key();
            app.run_state_mut(key).stream_error =
                Some("HTTP 401 Unauthorized: invalid API key for this endpoint".into());
        }
        rec.harness.run_steps(3);
        rec.still("chat-error");
        // A reply that failed: the way out sits right after it, also in a chat opened later.
        {
            let app = rec.app();
            let key = app.active_session_key();
            app.run_state_mut(key).stream_error = None;
            app.append_assistant_answer(
                key,
                "\n[Error] HTTP 429 Too Many Requests: usage limit reached, resets at 18:00\n",
            );
        }
        rec.harness.run_steps(4);
        rec.still("chat-reply-failed");
        {
            let app = rec.app();
            let key = app.active_session_key();
            if let Some(AssistantBlock::Answer(text)) = app
                .session_mut_by_key(key)
                .messages
                .last_mut()
                .and_then(|m| m.blocks.last_mut())
                && let Some(at) = text.find("\n[Error] ")
            {
                text.truncate(at);
            }
        }
        {
            let app = rec.app();
            let key = app.active_session_key();
            let run = app.run_state_mut(key);
            run.stream_error = None;
            run.pending_approval = Some(super::state::PendingApproval {
                name: "bash".into(),
                summary: "rm -rf build/ && python3 -m unittest -q".into(),
                allow_prefix: None,
                elicitation: None,
            });
        }
        rec.harness.run_steps(3);
        rec.still("chat-approval");
        {
            let app = rec.app();
            let key = app.active_session_key();
            let request = serde_json::json!({
                "mode": "form",
                "message": "Which storage should the stats cache use?",
                "requestedSchema": {"type": "object", "properties": {
                    "question_0": {"type": "string", "title": "Storage", "oneOf": [
                        {"const": "SQLite", "title": "SQLite", "description": "One file, queryable"},
                        {"const": "JSON", "title": "JSON", "description": "Simple, readable by hand"},
                    ]},
                    "question_0_custom": {"type": "string", "title": "Other",
                        "description": "Type your own answer, or add a note (optional)."},
                }},
            });
            app.run_state_mut(key).pending_approval =
                Some(super::state::PendingApproval::for_elicitation(&request));
        }
        rec.harness.run_steps(3);
        rec.still("chat-question");
        // A small window: every row has to wrap or truncate instead of overflowing.
        rec.harness.set_size(egui::vec2(760.0, 560.0));
        rec.harness.run_steps(4);
        rec.still("narrow-chat");
        rec.app().open_settings_page();
        rec.harness.run_steps(4);
        rec.still("narrow-settings");
        rec.app().conv.settings_page.open = false;
        rec.app().conv.settings_page.original = None;
        rec.harness.set_size(SIZE);
        rec.harness.run_steps(4);
        {
            let app = rec.app();
            let key = app.active_session_key();
            app.run_state_mut(key).pending_approval = None;
        }
        rec.harness.run_steps(2);
    }
    if gallery {
        let selected = rec.drag_select_label("All 5 tests pass", false);
        println!("PROFILE text selection in the short demo chat: {selected}");
        rec.profile("chat idle", false);
        rec.profile("chat hover", true);
        // Claude Code implements, Codex reviews in the same chat: the handoff line.
        {
            let app = rec.app();
            let mut claude = message(
                MsgRole::Assistant,
                "",
                vec![AssistantBlock::Answer(
                    "Added retry with backoff to `fetch`.".into(),
                )],
            );
            claude.route = Some(Box::new(crate::model::RouteNote::direct(
                LlmProviderKind::ClaudeCodeAcp,
                "opus",
                "high",
            )));
            let mut codex = message(
                MsgRole::Assistant,
                "",
                vec![AssistantBlock::Answer(
                    "Reviewed it: the jitter can overflow for large attempts.".into(),
                )],
            );
            codex.route = Some(Box::new(crate::model::RouteNote::direct(
                LlmProviderKind::CodexAcp,
                "gpt-5.5",
                "high",
            )));
            app.active_session_mut().messages = vec![
                message(MsgRole::User, "Add retry with backoff to fetch", vec![]),
                claude,
                message(MsgRole::User, "Review what Claude did", vec![]),
                codex,
            ];
        }
        rec.harness.run_steps(4);
        rec.still("chat-handoff");

        // A long, markdown-heavy conversation, scrolled with the wheel.
        {
            let app = rec.app();
            app.active_session_mut().messages = heavy_transcript(300);
            app.conv.transcript.scroll_to_bottom_once = true;
        }
        rec.harness.run_steps(4);
        rec.still("chat-heavy");
        rec.profile("heavy idle", false);
        rec.profile_scroll("heavy scroll");
        rec.profile_resize("heavy resize");
        rec.profile("heavy hover", true);
        rec.profile_streaming("heavy stream");
        rec.profile_composer_typing("composer typing");
        println!(
            "PROFILE composer received {} chars",
            rec.app().conv.composer.input.len()
        );
        rec.app().conv.composer.input.clear();
        for streaming in [false, true] {
            let selected = rec.drag_select_label("That is the whole story for turn", streaming);
            println!(
                "PROFILE text selection in a 300-turn chat (streaming={streaming}): {selected}"
            );
        }
        // Scrolled up into the middle of the history, where units on both sides are culled.
        rec.harness
            .event(Event::PointerMoved(egui::pos2(700.0, 400.0)));
        for _ in 0..40 {
            rec.harness.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 400.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            });
            rec.harness.step();
        }
        rec.harness.run_steps(20);
        let selected = rec.drag_select_label("That is the whole story for turn", false);
        println!("PROFILE text selection after scrolling up a 300-turn chat: {selected}");
        rec.app().conv.transcript.scroll_to_bottom_once = true;
        rec.harness.run_steps(4);
        // A long chat history in the sidebar.
        {
            let app = rec.app();
            let wi = app.conv.active_workspace;
            for i in 0..400 {
                let mut session =
                    OxiApp::blank_session(format!("Earlier chat number {i} about retries"));
                // A blank chat with no file or messages gets no row.
                session.messages = vec![message(MsgRole::User, "retries", vec![])];
                app.conv.workspaces[wi].sessions.push(session);
            }
            // The daily list stops at ten; History lists them all.
            app.conv.sidebar.history = true;
        }
        rec.harness.run_steps(3);
        assert!(
            rec.harness
                .query_all_by_label("Earlier chat number 399 about retries")
                .count()
                > 0,
            "the long history is listed"
        );
        rec.still("sidebar-400");
        rec.app().conv.sidebar.search = "csv".into();
        rec.harness.run_steps(3);
        rec.still("sidebar-search");
        rec.app().conv.sidebar.search.clear();
        rec.profile("400 chats idle", false);
        rec.profile("400 chats hover", true);
        {
            let app = rec.app();
            let wi = app.conv.active_workspace;
            app.conv.workspaces[wi].sessions.truncate(5);
            app.conv.sidebar.history = false;
        }
        {
            let app = rec.app();
            app.active_session_mut().messages.truncate(2);
            app.conv.transcript.scroll_to_bottom_once = true;
        }
        rec.harness.run_steps(4);
    }

    // 4. Review the change in the editor, with the Git panel open.
    {
        let app = rec.app();
        let path = std::fs::canonicalize(project.join("stats.py")).unwrap();
        app.open_editor_file(path.clone());
        app.conv.editor.git_full_highlight_path = Some(path);
        app.conv.git_ui.open = true;
    }
    rec.hold(4.0);
    rec.still("editor-git");
    if gallery {
        use crate::app::git_panel::GitTab;
        // An empty scratchpad must still show its caret at line 1, column 1.
        rec.app().open_scratchpad();
        rec.harness.run_steps(4);
        rec.still("scratchpad-empty");
        rec.app().reveal_chat_view();
        rec.app()
            .open_editor_file(std::fs::canonicalize(project.join("stats.py")).unwrap());
        rec.harness.run_steps(4);
        rec.app().conv.git_ui.tab = GitTab::History;
        rec.harness.run_steps(4);
        rec.still("git-history");
        rec.app().conv.git_ui.tab = GitTab::Branches;
        rec.harness.run_steps(4);
        rec.still("git-branches");
        rec.app().conv.git_ui.tab = GitTab::Changes;
        rec.app().conv.editor.find_open = true;
        rec.app().conv.editor.find_query = "ordered".into();
        rec.harness.run_steps(4);
        rec.still("editor-find");
        rec.app().conv.editor.find_replace_open = true;
        rec.app().conv.editor.find_options.whole_word = true;
        rec.app().conv.editor.replace_query = "sorted".into();
        rec.harness.run_steps(4);
        rec.still("editor-find-replace");
        rec.app().conv.editor.find_query = "no such text".into();
        rec.harness.run_steps(4);
        rec.still("editor-find-none");
        rec.app().conv.editor.find_open = false;
        rec.app().conv.editor.find_replace_open = false;
        // Sublime-style editor preferences: bigger font, caret line, white space, no minimap.
        {
            let prefs = &mut rec.app().conv.settings.editor;
            prefs.font_size = 15.0;
            prefs.highlight_line = true;
            prefs.draw_white_space = crate::settings::DrawWhiteSpace::All;
            prefs.minimap = false;
        }
        rec.app().conv.editor.focus_editor_next_frame = true;
        rec.harness.run_steps(4);
        rec.still("editor-prefs");
        rec.app().conv.settings.editor = crate::settings::EditorSettings::default();
        rec.harness.run_steps(2);
        // Chat beside the editor, git panel open and closed.
        rec.app().conv.editor.split_with_chat = true;
        rec.harness.run_steps(4);
        rec.still("editor-split-chat");
        let git_was_open = rec.app().conv.git_ui.open;
        rec.app().conv.git_ui.open = false;
        rec.harness.run_steps(4);
        rec.still("editor-split-chat-wide");
        rec.app().conv.git_ui.open = git_was_open;
        rec.app().conv.editor.split_with_chat = false;
        rec.harness.run_steps(2);
        rec.check_sublime_keys();
        // Scroll past end: the last line can reach the top of the view.
        rec.scroll_by(-4000.0);
        rec.still("editor-scroll-past-end");
        rec.scroll_by(4000.0);
        // Find in Files, then Find References on `median` from stats.py.
        rec.app().show_project_search();
        rec.app().conv.project_search.query = "median".into();
        rec.app().conv.project_search.replace_open = true;
        for _ in 0..20 {
            rec.harness.run_steps(2);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        rec.still("search-in-files");
        {
            let app = rec.app();
            let content = app.conv.editor.active_document().unwrap().content.clone();
            let byte = content.find("def median").unwrap() + 5;
            app.conv.editor.navigation_cursor_char = content[..byte].chars().count();
        }
        let ctx = rec.harness.ctx.clone();
        rec.app().find_references_at_caret(&ctx);
        for _ in 0..20 {
            rec.harness.run_steps(2);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        rec.still("search-references");
        rec.app().conv.sidebar.mode = super::state::SidebarMode::Explorer;
        rec.app().open_file_picker();
        rec.harness.run_steps(4);
        rec.still("file-picker");
        rec.app().cancel_file_picker();
        rec.harness.run_steps(2);
        // Sublime-style tabs: an unsaved active tab, the pointer over an inactive one.
        {
            let app = rec.app();
            let active = app.conv.editor.active;
            app.open_editor_file_only(
                std::fs::canonicalize(project.join("test_stats.py")).unwrap(),
            );
            app.conv.editor.active = active;
            if let Some(document) = app.conv.editor.active_document_mut() {
                document.content.push('\n');
                document.dirty = true;
                document.content_revision += 1;
            }
        }
        rec.harness.run_steps(4);
        let tab = rec
            .harness
            .query_all_by_label("test_stats.py")
            .map(|node| node.rect())
            .min_by(|a, b| a.top().total_cmp(&b.top()));
        if let Some(tab) = tab {
            // AccessKit rects are in physical pixels.
            let scale = rec.harness.ctx.pixels_per_point();
            rec.harness
                .hover_at((tab.center().to_vec2() / scale).to_pos2());
        }
        rec.harness.run_steps(4);
        rec.still("editor-tabs-hover");
        rec.app().open_file_picker_with("@");
        rec.harness.run_steps(4);
        rec.still("goto-symbol");
        rec.app().cancel_file_picker();
        if let Some(document) = rec.app().conv.editor.active_document_mut() {
            document.content = document.saved_content.clone();
            document.dirty = false;
            document.content_revision += 1;
        }
        rec.harness.run_steps(2);
        rec.check_editor_commands();
        // Diff mode in the editor tab: a working-tree change side by side (the right side is
        // the editable file), inline, then a commit's patch.
        assert!(rec.app().open_diff_editor(
            "stats.py",
            crate::app::file_explorer::DiffSource::WorkTree,
            None
        ));
        rec.wait_for_diff_editor();
        rec.still("diff-split");
        // Hovering a change shows its block actions (Stage / Discard).
        let mid_line = rec.diff_change_point(0);
        rec.harness.hover_at(mid_line);
        rec.harness.run_steps(4);
        rec.still("diff-block-actions");
        // Drag-select from inside that line down two lines: it is the editor's own selection.
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let select_to = mid_line + egui::vec2(110.0, 35.0);
        rec.harness.event(button(mid_line, true));
        rec.harness.step();
        for i in 1..=6 {
            rec.harness.event(egui::Event::PointerMoved(
                mid_line.lerp(select_to, i as f32 / 6.0),
            ));
            rec.harness.step();
        }
        rec.harness.event(button(select_to, false));
        rec.harness.run_steps(2);
        rec.still("diff-selection");
        rec.profile("diff split idle", false);
        rec.app().conv.git_ui.open = false;
        rec.harness.run_steps(4);
        rec.still("diff-split-wide");
        rec.app().conv.git_ui.open = true;
        rec.app().conv.editor.diff_inline = true;
        rec.harness.run_steps(4);
        rec.still("diff-inline");
        rec.app().conv.editor.diff_inline = false;
        let hash = rec.app().conv.git.log.first().map(|c| c.hash.clone());
        if let Some(hash) = hash {
            rec.app()
                .request(crate::git::GitOp::ShowCommit(hash.clone()));
            rec.wait_for_git_diff(&format!("Commit {hash}"));
            rec.still("diff-commit");
            // The commit being shown is highlighted in the History list.
            rec.app().conv.git_ui.tab = crate::app::git_panel::GitTab::History;
            rec.harness.run_steps(4);
            rec.still("git-history-selected");
            rec.app().conv.git_ui.tab = crate::app::git_panel::GitTab::Changes;
        }
        // Branch compare: a base branch one commit back, plus the uncommitted edit.
        if let Ok(repo) = git2::Repository::discover(&project)
            && let Ok(head) = repo.head().and_then(|head| head.peel_to_commit())
        {
            let base = head.parent(0).unwrap_or_else(|_| head.clone());
            let _ = repo.branch("base-demo", &base, true);
            rec.app().conv.git_ui.tab = crate::app::git_panel::GitTab::Compare;
            for _ in 0..200 {
                rec.harness.run_steps(1);
                if rec.app().conv.git_ui.compare.data.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            rec.harness.run_steps(4);
            rec.still("git-compare");
            let target = rec
                .app()
                .conv
                .git_ui
                .compare
                .data
                .as_ref()
                .and_then(|data| {
                    let file = data.files.iter().find(|f| f.status != 'D')?;
                    Some((data.base.clone(), file.path.clone()))
                });
            if let Some((base, path)) = target {
                assert!(rec.app().open_diff_editor(
                    &path,
                    crate::app::file_explorer::DiffSource::Compare {
                        base: base.clone(),
                        old_path: None,
                    },
                    None,
                ));
                rec.wait_for_diff_editor();
                rec.still("diff-compare");
                rec.app().open_changed_file(&path);
                rec.harness.run_steps(4);
                rec.still("editor-compare-gutter");
                // Clicking a gutter marker opens the diff at that change.
                if let Some(index) = rec.app().conv.editor.active {
                    let source = rec.app().gutter_diff_source();
                    rec.app().open_document_diff(index, source);
                }
                rec.wait_for_diff_editor();
                rec.app().conv.editor.diff_inline = true;
                rec.harness.run_steps(4);
                rec.still("editor-gutter-diff");
                // Discard from the hover buttons, clicked for real: the edit lands mid-render.
                let at = rec.diff_change_point(0);
                rec.harness.hover_at(at);
                rec.harness.run_steps(2);
                let scale = rec.harness.ctx.pixels_per_point();
                let button = rec
                    .harness
                    .query_all_by_label("Discard")
                    .map(|node| node.rect())
                    .next();
                assert!(button.is_some(), "Discard button not found");
                let original = std::fs::read_to_string(project.join(&path)).unwrap();
                if let Some(button) = button {
                    let at = (button.center().to_vec2() / scale).to_pos2();
                    rec.harness.hover_at(at);
                    rec.harness.run_steps(1);
                    rec.harness.drag_at(at);
                    rec.harness.run_steps(1);
                    rec.harness.drop_at(at);
                }
                rec.harness.run_steps(4);
                let app = rec.app();
                if let Some(index) = app.conv.editor.active {
                    let document = &mut app.conv.editor.documents[index];
                    let revision = document.content_revision;
                    let left = document
                        .diff
                        .as_mut()
                        .and_then(|diff| diff.decor_at(revision, &document.content))
                        .map_or(usize::MAX, |decor| decor.changes.len());
                    let reverted = document.content != original;
                    println!("CHECK diff discard: {reverted}, changes left {left}");
                    assert!(reverted, "diff discard failed");
                    // Put the file back for the rest of the demo.
                    std::fs::write(project.join(&path), &original).unwrap();
                    document.content = original.clone();
                    document.saved_content = original;
                    document.dirty = false;
                    document.content_revision += 1;
                    document.diff = None;
                }
                rec.app().conv.editor.diff_inline = false;
            }
            rec.app().conv.git_ui.tab = crate::app::git_panel::GitTab::Changes;
        }
        rec.app().close_editor_git_diff();
        rec.harness.run_steps(2);
        // An image's diff: the staged picture next to the changed one, then under the divider.
        {
            let logo = project.join("logo.png");
            let draw = |tint: [u8; 3], radius: f32| {
                image::RgbaImage::from_fn(320, 200, |x, y| {
                    let (dx, dy) = (x as f32 - 160.0, y as f32 - 100.0);
                    if (dx * dx + dy * dy).sqrt() < radius {
                        image::Rgba([tint[0], tint[1], tint[2], 255])
                    } else if y > 150 {
                        image::Rgba([40, 44, 52, 255])
                    } else {
                        image::Rgba([0, 0, 0, 0])
                    }
                })
            };
            let git = |args: &[&str]| {
                let ok = std::process::Command::new("git")
                    .args(args)
                    .current_dir(&project)
                    .status()
                    .is_ok_and(|status| status.success());
                assert!(ok, "git {args:?} failed");
            };
            draw([97, 175, 239], 60.0).save(&logo).unwrap();
            git(&["add", "logo.png"]);
            draw([229, 192, 123], 80.0).save(&logo).unwrap();
            assert!(rec.app().open_diff_editor(
                "logo.png",
                crate::app::file_explorer::DiffSource::WorkTree,
                None
            ));
            for _ in 0..60 {
                rec.harness.step();
                std::thread::sleep(Duration::from_millis(10));
            }
            rec.still("image-diff");
            rec.harness
                .ctx
                .data_mut(|d| d.insert_temp(egui::Id::new("oxi_image_diff_swipe"), true));
            rec.harness.run_steps(4);
            rec.still("image-diff-swipe");
            rec.harness
                .ctx
                .data_mut(|d| d.insert_temp(egui::Id::new("oxi_image_diff_swipe"), false));
            if let Some(index) = rec.app().conv.editor.active {
                rec.app().request_close_editor_tab(index);
            }
            git(&["rm", "-q", "-f", "--cached", "logo.png"]);
            std::fs::remove_file(&logo).unwrap();
            rec.harness.run_steps(4);
        }
        rec.profile("editor idle", false);
        rec.profile("editor hover", true);
        // A typical source file (~2k lines): typing at the caret.
        let medium = project.join("medium.rs");
        let mut source = String::new();
        for i in 0..400 {
            source.push_str(&format!(
                "/// Doubles every value below the limit.\nfn handler_{i}(values: &[u32]) -> Vec<u32> {{\n    values.iter().filter(|v| **v < {i}).map(|v| v * 2).collect()\n}}\n\n"
            ));
        }
        std::fs::write(&medium, source).unwrap();
        rec.app()
            .open_editor_file(std::fs::canonicalize(&medium).unwrap());
        rec.hold(1.0);
        rec.profile_typing("2k file typing");
        // A 20k-line file: idle, wheel scrolling, and typing at the caret.
        let big = project.join("big.py");
        let mut source = String::new();
        for i in 0..20_000 {
            source.push_str(&format!(
                "def handler_{i}(values, limit={i}):\n    return [v * 2 for v in values if v < limit]  # {i}\n"
            ));
        }
        std::fs::write(&big, source).unwrap();
        rec.app()
            .open_editor_file(std::fs::canonicalize(&big).unwrap());
        rec.hold(1.0);
        rec.profile("big file idle", false);
        rec.profile_scroll("big file scroll");
        rec.profile_typing("big file typing");
        // Colors must still match the text after edits (the highlight is now per window).
        rec.harness.run_steps(4);
        rec.still("big-file-after-typing");
    }
    if gallery {
        // A deep explorer tree with long names and a busy Git panel: row selection,
        // indentation, status letters and truncation at a normal sidebar width.
        let nested = project.join("src/reporting/exporters");
        std::fs::create_dir_all(&nested).unwrap();
        for name in [
            "csv.py",
            "a_really_long_exporter_module_name_that_overflows.py",
            "json.py",
        ] {
            std::fs::write(nested.join(name), "x = 1\n").unwrap();
        }
        for i in 0..30 {
            std::fs::write(project.join(format!("module_{i:02}.py")), "x = 1\n").unwrap();
        }
        let deep = std::fs::canonicalize(
            nested.join("a_really_long_exporter_module_name_that_overflows.py"),
        )
        .unwrap();
        {
            let app = rec.app();
            for dir in ["src", "src/reporting", "src/reporting/exporters"] {
                app.conv
                    .explorer
                    .expanded
                    .insert(std::fs::canonicalize(project.join(dir)).unwrap());
            }
            app.conv.explorer.cache.invalidate();
            app.conv.sidebar.open = true;
            app.conv.sidebar.mode = crate::app::state::SidebarMode::Explorer;
            app.open_editor_file(deep);
            app.request(crate::git::GitOp::Refresh);
        }
        rec.hold(1.5);
        rec.still("explorer-tree");
    }
    if gallery {
        rec.app().conv.terminal_panel.open = true;
        rec.hold(1.5);
        rec.still("terminal");
        crate::theme::apply_theme(&rec.harness.ctx, "light");
        rec.harness.run_steps(3);
        rec.still("editor-light");
        {
            let app = rec.app();
            app.conv.terminal_panel.open = false;
            app.conv.git_ui.open = false;
            app.conv.editor.documents.clear();
            app.conv.editor.active = None;
        }
        rec.harness.run_steps(3);
        rec.still("chat-light");

        // Plan mode: a planning turn with a live checklist, then the hand-off bar.
        crate::theme::apply_theme(&rec.harness.ctx, "dark");
        rec.app().new_chat();
        let key = rec.app().active_session_key();
        rec.app().run_state_mut(key).plan_mode = true;
        rec.harness.run_steps(3);
        rec.still("plan-mode-empty");
        rec.app().run_state_mut(key).last_turn_planned = true;
        rec.begin_turn("Add CSV export to the stats report");
        rec.app().active_session_mut().chars_per_token = Some(3.25);
        rec.send(AgentEvent::SubagentUsage(TokenUsage {
            input_tokens: 1200,
            output_tokens: 24,
            cache_read_input_tokens: 300,
            ..Default::default()
        }));
        rec.harness.run_steps(3);
        let run = rec.app().run_state(key).unwrap();
        assert_eq!(run.turn_usage.total_input(), 1500);
        assert_eq!(run.turn_usage.output_tokens, 24);
        assert_eq!(run.session_usage.total_input(), 1500);
        assert_eq!(rec.app().active_session().chars_per_token, Some(3.25));
        rec.tool(
            "todo1",
            "todo_write",
            json!({"todos": [
                {"content": "Map how reports are rendered", "status": "completed"},
                {"content": "Find where output formats are chosen", "status": "in_progress"},
                {"content": "Draft the CSV writer and CLI flag", "status": "pending"},
                {"content": "List tests to add", "status": "pending"}
            ]}),
            0.2,
        );
        rec.harness.run_steps(3);
        rec.still("tasks-panel");
        rec.tool(
            "todo2",
            "todo_write",
            json!({"todos": [
                {"content": "Map how reports are rendered", "status": "completed"},
                {"content": "Find where output formats are chosen", "status": "completed"},
                {"content": "Draft the CSV writer and CLI flag", "status": "completed"},
                {"content": "List tests to add", "status": "completed"}
            ]}),
            0.2,
        );
        rec.stream_text(
            "## Plan\n\n1. Add `write_csv(report, path)` in `stats/report.py` next to \
             `write_markdown`.\n2. Add `--format csv` to the CLI in `stats/cli.py`.\n3. Tests: \
             round-trip a small report through `csv.reader`.\n",
        );
        rec.finish_turn();
        rec.hold(1.0);
        rec.still("plan-ready");
        rec.framed_still("plan");
        assert!(rec.harness.query_by_label("Implement plan").is_some());
        let message_count = rec.app().active_session().messages.len();
        rec.app().conv.composer.editing_last_prompt = Some(super::state::PromptEditState {
            previous_input: String::new(),
            previous_images: Vec::new(),
            previous_texts: Vec::new(),
        });
        rec.app().conv.composer.input = "Revise the CSV plan".into();
        rec.harness.run_steps(3);
        assert!(rec.harness.query_by_label("Implement plan").is_none());
        rec.still("plan-editing");
        rec.app().cancel_edit_last_prompt();
        rec.harness.run_steps(3);
        assert!(rec.harness.query_by_label("Implement plan").is_some());
        assert_eq!(rec.app().active_session().messages.len(), message_count);
    }
}

/// Compare the presented resize frame with the next frame, while a long answer is live.
fn review_live_resize(rec: &mut Recorder<'_>) {
    const MARKER: &str = "The live resize marker stays above the composer.";
    let tail_rect = |rec: &Recorder<'_>| {
        rec.harness
            .output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text.contains(MARKER) => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .expect("live answer tail")
    };
    for theme in ["dark", "light"] {
        rec.app().conv.settings.theme_id = theme.into();
        crate::theme::apply_theme(&rec.harness.ctx, theme);
        rec.harness
            .ctx
            .all_styles_mut(|style| style.visuals.text_cursor.blink = false);
        for scale in [1.0, 1.25, 2.0] {
            rec.harness.set_pixels_per_point(scale);
            {
                let app = rec.app();
                app.conv.settings.dictation.enabled = true;
                app.conv.composer.input =
                    "A draft that wraps as the window gets narrower. ".repeat(3);
                app.active_session_mut().messages = heavy_transcript(100);
                let mut answer = message(MsgRole::Assistant, "", vec![AssistantBlock::Answer(
                    format!("{}\n\n{MARKER}", "I am reviewing the implementation and checking the behaviour during resizing.\n\n".repeat(30))
                )]);
                answer.streaming = true;
                app.active_session_mut().messages.push(answer);
                let key = app.active_session_key();
                app.run_state_mut(key).waiting_response = true;
                app.conv.transcript.scroll_to_bottom_once = true;
            }
            rec.harness.run_steps(6);
            for width in [
                1240.0, 1000.0, 850.0, 760.0, 680.0, 600.0, 520.0, 480.0, 520.0, 680.0, 850.0,
                1000.0, 1240.0,
            ] {
                if let Some(AssistantBlock::Answer(text)) = rec
                    .app()
                    .active_session_mut()
                    .messages
                    .last_mut()
                    .and_then(|message| message.blocks.last_mut())
                {
                    text.push_str(" Still working.");
                }
                rec.harness.set_size(egui::vec2(width, 680.0));
                rec.harness.step();
                let presented = tail_rect(rec);
                let input = rec
                    .harness
                    .ctx
                    .read_response(egui::Id::new("composer_input"))
                    .unwrap()
                    .rect;
                let resized = rec.harness.render().unwrap();
                let provider = rec.model_center();
                let send = rec.label_center("Queue message").expect("queue button");
                assert!(
                    (provider.y - send.y).abs() < 0.5,
                    "{theme} {scale} {width}: composer controls wrapped"
                );
                rec.harness.step();
                let settled = tail_rect(rec);
                assert_eq!(
                    presented, settled,
                    "{theme} {scale} {width}: live chat moves after resize"
                );
                assert_eq!(
                    input,
                    rec.harness
                        .ctx
                        .read_response(egui::Id::new("composer_input"))
                        .unwrap()
                        .rect,
                    "{theme} {scale} {width}: composer moves after resize"
                );
                let idle = rec.harness.render().unwrap();
                let x = (presented.left().max(0.0) * scale).ceil() as u32;
                let y = (presented.top().max(0.0) * scale).ceil() as u32;
                let w = (presented.width() * scale).floor() as u32;
                let h = (presented.height() * scale).floor() as u32;
                let resized_crop = image::imageops::crop_imm(&resized, x, y, w, h).to_image();
                let idle_crop = image::imageops::crop_imm(&idle, x, y, w, h).to_image();
                assert_eq!(
                    resized_crop, idle_crop,
                    "{theme} {scale} {width}: text pixels flicker after resize"
                );
                if let Some(dir) = &rec.stills {
                    resized
                        .save(dir.join(format!("resize-{theme}-{scale}-{width}.png")))
                        .unwrap();
                }
            }
            println!("LIVE RESIZE stable: {theme}, scale {scale}");
        }
    }
}

/// The dialogs and inline rows the main gallery does not reach, in the dark and light themes.
/// Run with OXI_DIALOG_REVIEW=1 OXI_GALLERY=/tmp/oxi-dialogs cargo test --release
/// --lib render_gallery -- --ignored --nocapture.
fn review_dialogs(rec: &mut Recorder<'_>) {
    for theme in ["dark", "light"] {
        rec.app().conv.settings.theme_id = theme.into();
        crate::theme::apply_theme(&rec.harness.ctx, theme);
        rec.app().demo_pr_dialog();
        rec.harness.run_steps(4);
        rec.still(&format!("dialog-pr-{theme}"));
        rec.app().pull_requests.dialog = None;

        rec.app().demo_import_dialog();
        rec.harness.run_steps(4);
        rec.still(&format!("dialog-import-{theme}"));
        // The agent list opens above the dialog, and picking from it leaves the dialog open.
        let pos = rec.label_center("Claude Code").expect("agent picker");
        rec.harness.event(Event::PointerMoved(pos));
        for pressed in [true, false] {
            rec.harness.event(Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            rec.harness.step();
        }
        rec.harness.run_steps(3);
        rec.still(&format!("dialog-import-picker-{theme}"));
        assert!(rec.app().conv.import_sessions.is_some());
        egui::Popup::close_all(&rec.harness.ctx);
        rec.app().conv.import_sessions = None;

        rec.app().remote.dialog = Some(super::remote::ConnectDialog {
            host: String::new(),
            suggestions: vec!["mac-mini".into(), "build-box".into()],
            focus_host: true,
            ..Default::default()
        });
        rec.harness.run_steps(4);
        rec.still(&format!("dialog-remote-{theme}"));
        rec.app().remote.dialog = None;

        rec.app().toggle_shortcuts_sheet();
        for width in [SIZE.x, 520.0] {
            rec.harness.set_size(egui::vec2(width, SIZE.y));
            rec.harness.run_steps(4);
            rec.still(&format!("dialog-shortcuts-{theme}-{width}"));
        }
        rec.harness.key_press(egui::Key::Escape);
        rec.harness.run_steps(2);
        assert!(rec.app().conv.shortcuts_query.is_none());
        rec.harness.set_size(SIZE);

        for text in [
            "Also check the percentile helper",
            "Write the changelog entry",
        ] {
            rec.app()
                .conv
                .composer
                .stash
                .push(super::compaction::QueuedSend {
                    text: text.into(),
                    images: Vec::new(),
                    texts: Vec::new(),
                });
        }
        rec.harness.run_steps(4);
        rec.still(&format!("inline-stash-{theme}"));
        rec.app().conv.composer.stash.clear();
        rec.harness.run_steps(2);
    }
}

/// Visual review of the actual composer at three widths in every built-in palette.
/// Run with OXI_POLISH_REVIEW=1 OXI_GALLERY=/tmp/oxi-polish cargo test --release
/// --locked --lib render_gallery -- --ignored --nocapture.
fn review_ui_polish(rec: &mut Recorder<'_>) {
    let input_id = egui::Id::new("composer_input");
    rec.app().conv.settings.dictation.enabled = true;
    for theme in ["dark", "light", "midnight", "sublime", "mariana"] {
        rec.app().conv.settings.theme_id = theme.into();
        crate::theme::apply_theme(&rec.harness.ctx, theme);
        for width in [1240.0, 760.0, 520.0] {
            rec.harness.set_size(egui::vec2(width, 680.0));
            rec.app().conv.composer.input.clear();
            rec.harness.ctx.memory_mut(|m| m.request_focus(input_id));
            rec.harness.run_steps(5);
            rec.still(&format!("polish-{theme}-{width}-empty"));
            rec.app().conv.composer.input = "Review the changes and explain the tradeoffs.\nKeep the interface responsive on smaller windows.".into();
            rec.harness.run_steps(5);
            rec.still(&format!("polish-{theme}-{width}-draft"));
            assert!(rec.harness.query_by_label("Send message").is_some());
            let send = rec.label_center("Send message").expect("send button");
            let mic = rec.label_center("Dictation").expect("microphone button");
            assert!(
                (mic.y - send.y).abs() < 0.5,
                "{theme} {width}: microphone and Send are misaligned"
            );
            let pos = rec.model_center();
            assert!(
                (pos.y - send.y).abs() < 0.5,
                "{theme} {width}: model and Send are misaligned"
            );
            let text = rec
                .harness
                .ctx
                .read_response(input_id)
                .expect("composer input");
            assert!(
                text.rect.right() <= width,
                "{theme} {width}: composer overflows"
            );
            assert!(
                text.rect.bottom() < 680.0,
                "{theme} {width}: composer is clipped"
            );
            // A click on the provider must leave keyboard focus with the picker, rather
            // than the composer card immediately taking it back.
            rec.harness.event(Event::PointerMoved(pos));
            for pressed in [true, false] {
                rec.harness.event(Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                rec.harness.step();
            }
            assert!(
                !rec.harness.ctx.memory(|m| m.has_focus(input_id)),
                "{theme} {width}: composer stole picker focus"
            );
            rec.still(&format!("polish-{theme}-{width}-picker"));
            egui::Popup::close_all(&rec.harness.ctx);
        }
    }
}

/// The scripted fix: run the suite, read the culprit, edit it.
fn fix_turn_tools(rec: &mut Recorder<'_>) {
    rec.stream_thinking(
        "The user wants the failing test fixed. I'll run the suite first to see which test \
         fails and why.",
    );
    rec.tool(
        "call_1",
        "bash",
        json!({ "command": "python3 -m unittest -q" }),
        1.2,
    );
    rec.stream_text(
        "`test_median_even_length` fails: `median([1, 2, 3, 4])` returns `3` instead of \
         `2.5`. With an even number of values the median is the mean of the two middle \
         ones. Let me look at the implementation.\n\n",
    );
    rec.tool("call_2", "read", json!({ "path": "stats.py" }), 0.6);
    rec.stream_thinking(
        "median() always returns the upper middle element. For even lengths it should \
         average ordered[mid - 1] and ordered[mid].",
    );
    rec.tool(
        "call_3",
        "edit",
        json!({
            "path": "stats.py",
            "edits": [{
                "oldText": "    return ordered[len(ordered) // 2]",
                "newText": "    mid = len(ordered) // 2\n    if len(ordered) % 2 == 0:\n        return (ordered[mid - 1] + ordered[mid]) / 2\n    return ordered[mid]",
            }],
        }),
        0.7,
    );
}

/// The rest of the fix: the suite passes, the agent sums up.
fn fix_turn_finish(rec: &mut Recorder<'_>) {
    rec.tool(
        "call_4",
        "bash",
        json!({ "command": "python3 -m unittest -q" }),
        1.0,
    );
    rec.stream_text(
        "Fixed `median()` in `stats.py`: for an even number of values it now averages the \
         two middle elements.\n\nAll 5 tests pass.",
    );
    rec.finish_turn();
}

const TOUR_CHAPTERS: [&str; 7] = [
    "Local models",
    "Any provider",
    "Agent",
    "Review",
    "Git",
    "Plan mode",
    "Themes",
];

/// The product video: one pass over the main features, a chapter each.
fn tour(rec: &mut Recorder<'_>) {
    {
        let app = rec.app();
        app.open_settings_page();
        app.conv.settings_page.provider_tab = LlmProviderKind::LocalHf;
        app.conv.settings_page.provider_detail_open = true;
    }
    rec.harness.run_steps(6);
    rec.card(Some(stage::Card::Intro), true);
    rec.hold(2.4);

    // 1. Local models.
    rec.card(Some(stage::Card::Intro), false);
    rec.chapter(
        0,
        "Run open models on your own machine",
        "Pick a model from Hugging Face. oxi installs llama.cpp, downloads the model and runs it.",
    );
    rec.hold(4.2);
    rec.still("local-models");
    rec.framed_still("local-models");

    // 2. Providers: ACP agents and the Router.
    crate::router::quota::set_snapshot_for_tests(
        LlmProviderKind::ClaudeCodeAcp,
        crate::router::quota::QuotaSnapshot {
            windows: vec![
                crate::router::quota::UsageWindow {
                    label: "5h".into(),
                    used_pct: 32.0,
                    resets_at: Some(crate::router::quota::now_secs() + 4_200),
                    model_scope: None,
                },
                crate::router::quota::UsageWindow {
                    label: "7d".into(),
                    used_pct: 61.0,
                    resets_at: Some(crate::router::quota::now_secs() + 200_000),
                    model_scope: None,
                },
            ],
            plan: Some("max".into()),
            source: "Claude usage (Claude Code login)".into(),
            updated_at: crate::router::quota::now_secs(),
            ..Default::default()
        },
    );
    rec.crossfade(0.4);
    {
        let app = rec.app();
        app.conv.settings_page.tab = super::state::SettingsTab::Providers;
        app.conv.settings_page.provider_tab = LlmProviderKind::ClaudeCodeAcp;
        app.conv.settings_page.provider_detail_open = true;
    }
    rec.chapter(
        1,
        "Or use the subscription you already pay for",
        "Claude Code, Codex, Antigravity, Cursor, Copilot, ChatGPT sign-in, or any API.",
    );
    rec.hold(3.4);
    rec.still("providers-acp");
    rec.crossfade(0.4);
    rec.app().conv.settings_page.provider_tab = LlmProviderKind::Router;
    rec.app().conv.settings_page.provider_detail_open = true;
    rec.chapter(
        1,
        "Let the Router pick for every task",
        "It sends each request to the right provider, and switches when a quota runs out.",
    );
    rec.hold(3.6);
    rec.still("providers-router");
    rec.framed_still("router");

    // 3. The agent fixes a failing test.
    rec.crossfade(0.4);
    {
        let app = rec.app();
        app.conv.settings_page.open = false;
        app.conv.settings_page.original = None;
        app.conv.composer.focus_next_frame = true;
    }
    rec.chapter(
        2,
        "Ask, and watch it work",
        "It runs your tests, reads the code and fixes it, with every step in view.",
    );
    rec.hold(1.2);
    rec.type_text("Run the tests and fix the failing one", 1);
    rec.hold(0.4);
    rec.begin_turn("Run the tests and fix the failing one");
    rec.hold(0.5);
    fix_turn_tools(rec);
    rec.still("agent-run");
    rec.framed_still("agent");
    fix_turn_finish(rec);
    rec.hold(2.0);
    rec.still("chat");

    // 4. Review the change in the diff editor.
    rec.crossfade(0.4);
    {
        let app = rec.app();
        // Wide enough for the split view.
        app.conv.git_ui.open = false;
        assert!(app.open_diff_editor(
            "stats.py",
            crate::app::file_explorer::DiffSource::WorkTree,
            None
        ));
    }
    rec.wait_for_diff_editor();
    rec.chapter(
        3,
        "Review every change side by side",
        "The diff is a real editor. Stage or discard any block with one click.",
    );
    rec.hold(1.0);
    // Over the end of the changed line, clear of its text.
    let change = rec.diff_change_point(0) + egui::vec2(250.0, 0.0);
    rec.move_pointer(change, 0.9);
    rec.hold(2.4);
    rec.still("diff-review");
    rec.framed_still("review");
    rec.crossfade(0.35);
    rec.app().conv.editor.diff_inline = true;
    rec.chapter(
        3,
        "Split or inline, your call",
        "Word-level highlights, an overview ruler, and F7 to jump between changes.",
    );
    rec.hold(2.8);
    rec.pointer(None);
    rec.crossfade(0.4);
    {
        let app = rec.app();
        app.conv.editor.diff_inline = false;
        app.set_right_sidebar_mode(super::state::RightSidebarMode::Git);
    }

    // 5. Stage and commit from the Git panel.
    rec.chapter(
        4,
        "Commit without leaving the window",
        "Stage, write a message (or let the model write it), then commit and push.",
    );
    rec.app()
        .request(crate::git::GitOp::Stage(vec!["stats.py".into()]));
    rec.hold(0.8);
    if let Some(button) = rec
        .label_center("Commit")
        .or_else(|| rec.label_center("Stage all & commit"))
        .or_else(|| rec.label_center("Generate & commit"))
    {
        rec.move_pointer(button + egui::vec2(30.0, -44.0), 0.7);
        rec.click();
    }
    for word in "Fix median() for even-length input".split_inclusive(' ') {
        rec.app().conv.git_ui.commit_message.push_str(word);
        rec.hold(0.08);
    }
    rec.hold(0.6);
    if let Some(button) = rec
        .label_center("Commit")
        .or_else(|| rec.label_center("Stage all & commit"))
        .or_else(|| rec.label_center("Generate & commit"))
    {
        rec.move_pointer(button, 0.6);
        rec.click();
    }
    rec.hold(1.0);
    rec.crossfade(0.35);
    rec.app().conv.git_ui.tab = crate::app::git_panel::GitTab::History;
    rec.hold(2.2);
    rec.still("git-commit");
    rec.framed_still("git");

    // 6. Plan mode, with its live checklist.
    rec.pointer(None);
    rec.crossfade(0.4);
    {
        let app = rec.app();
        app.conv.git_ui.tab = crate::app::git_panel::GitTab::Changes;
        app.conv.git_ui.open = false;
        app.conv.editor.documents.clear();
        app.conv.editor.active = None;
        app.new_chat();
        let key = app.active_session_key();
        app.run_state_mut(key).plan_mode = true;
        app.conv.composer.focus_next_frame = true;
    }
    rec.chapter(
        5,
        "Plan first, then build",
        "/plan investigates without touching a file, with a live checklist. One click to implement.",
    );
    rec.hold(0.8);
    rec.type_text("Add CSV export to the stats report", 1);
    rec.hold(0.3);
    let key = rec.app().active_session_key();
    rec.app().run_state_mut(key).last_turn_planned = true;
    rec.begin_turn("Add CSV export to the stats report");
    rec.stream_thinking("I'll map how reports are produced before proposing changes.");
    let todos = |done: usize| {
        let items = [
            "Map how reports are rendered",
            "Find where output formats are chosen",
            "Draft the CSV writer and CLI flag",
            "List tests to add",
        ];
        json!({"todos": items.iter().enumerate().map(|(i, item)| json!({
            "content": item,
            "status": if i < done { "completed" } else if i == done { "in_progress" } else { "pending" },
        })).collect::<Vec<_>>()})
    };
    rec.tool("todo1", "todo_write", todos(0), 0.3);
    rec.tool("call_p1", "read", json!({ "path": "stats.py" }), 0.6);
    rec.tool("todo2", "todo_write", todos(2), 0.3);
    rec.tool("todo3", "todo_write", todos(4), 0.3);
    rec.stream_text(
        "## Plan\n\n1. Add `write_csv(report, path)` next to `mean`, `median` and \
         `percentile` in `stats.py`.\n2. Add a `--format csv` flag to the report command.\n\
         3. Tests: round-trip a small report through `csv.reader`.\n",
    );
    rec.finish_turn();
    rec.hold(0.8);
    if let Some(button) = rec.label_center("Implement plan") {
        rec.move_pointer(button, 0.8);
    }
    rec.hold(2.2);
    rec.still("plan-ready");
    rec.framed_still("plan");

    // 7. Themes.
    rec.pointer(None);
    rec.chapter(
        6,
        "Make it yours",
        "Seven themes, 55+ MCP connectors, built-in browser and live voice dictation.",
    );
    for theme in [
        "light",
        "midnight",
        "sublime",
        "mariana",
        "zed",
        "dark",
        "antigravity",
    ] {
        rec.crossfade(0.3);
        crate::theme::apply_theme(&rec.harness.ctx, theme);
        rec.hold(1.1);
        rec.still(&format!("theme-{theme}"));
    }

    // Outro: how to get it.
    rec.card(Some(stage::Card::Outro), true);
    rec.hold(1.2);
    rec.framed_still("outro");
    rec.hold(3.4);
}

/// The wgpu renderer minus the triangle kittest paints at the pointer: the video draws its own
/// pointer, and stills are screenshots.
struct NoCursor(egui_kittest::wgpu::WgpuTestRenderer);

impl egui_kittest::TestRenderer for NoCursor {
    fn setup_eframe(&self, cc: &mut eframe::CreationContext<'_>, frame: &mut eframe::Frame) {
        self.0.setup_eframe(cc, frame);
    }

    fn handle_delta(&mut self, delta: &egui::TexturesDelta) {
        self.0.handle_delta(delta);
    }

    fn render(
        &mut self,
        ctx: &egui::Context,
        output: &egui::FullOutput,
    ) -> Result<image::RgbaImage, String> {
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let is_cursor = |shape: &egui::epaint::ClippedShape| {
            matches!(&shape.shape, egui::Shape::Path(path)
                if path.points.len() == 3 && Some(path.points[0]) == pointer)
        };
        if output.shapes.last().is_some_and(is_cursor) {
            let mut output = output.clone();
            output.shapes.pop();
            return self.0.render(ctx, &output);
        }
        self.0.render(ctx, output)
    }
}

struct Recorder<'a> {
    harness: Harness<'a, OxiApp>,
    /// Video frames are composed here; `None` renders stills only, as fast as possible.
    stage: Option<stage::Stage>,
    stills: Option<PathBuf>,
    frame: usize,
    project: PathBuf,
    tx: Option<mpsc::Sender<AgentEvent>>,
    tool_env: ToolEnv,
}

impl Recorder<'_> {
    fn app(&mut self) -> &mut OxiApp {
        self.harness.state_mut()
    }

    /// Advance one frame and save it. Paced to real time so on-screen timers stay honest.
    fn shot(&mut self) {
        let started = Instant::now();
        self.harness.step();
        if self.stage.is_none() {
            return;
        }
        let mut image = self.harness.render().expect("render frame");
        paint_traffic_lights(&mut image);
        if let Some(stage) = &mut self.stage {
            stage.frame(image);
        }
        self.frame += 1;
        if let Some(rest) = FRAME.checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
    }

    /// Save the current screen as a named screenshot for the website.
    fn still(&mut self, name: &str) {
        let Some(dir) = self.stills.clone() else {
            return;
        };
        self.harness.step();
        let mut image = self.harness.render().expect("render still");
        paint_traffic_lights(&mut image);
        image
            .save(dir.join(format!("{name}.png")))
            .expect("save still");
    }

    /// Save the current screen composed onto the product stage as `stage-{name}.png`.
    fn staged_still(&mut self, name: &str, title: &str, subtitle: &str) {
        let Some(dir) = self.stills.clone() else {
            return;
        };
        self.harness.step();
        let mut image = self.harness.render().expect("render still");
        paint_traffic_lights(&mut image);
        let staged = stage::compose_still(&image, title, subtitle, Vec::new(), None);
        staged
            .save(dir.join(format!("stage-{name}.png")))
            .expect("save staged still");
    }

    /// Time `frames` UI frames of the current app state and print mean/p50/max.
    ///
    /// Frames run on a separate plain egui context, not the harness: kittest keeps AccessKit
    /// on, and exporting every text row to the accessibility tree dominated the numbers (the real
    /// app only pays that while an assistive client is connected). `events` supplies the input
    /// for frame `i` and may mutate the app first (e.g. to stream text in).
    fn measure(
        &mut self,
        label: &str,
        frames: usize,
        events: impl FnMut(usize, &mut OxiApp) -> Vec<Event>,
    ) {
        self.measure_sized(label, frames, |_| SIZE, events);
    }

    /// [`Self::measure`] with the window size of frame `i` given by `size` (warm-up frames use
    /// `size(0)`).
    fn measure_sized(
        &mut self,
        label: &str,
        frames: usize,
        size: impl Fn(usize) -> egui::Vec2,
        mut events: impl FnMut(usize, &mut OxiApp) -> Vec<Event>,
    ) {
        const WARM_UP: usize = 12;
        let ctx = egui::Context::default();
        let theme = self.app().conv.settings.theme_id.clone();
        crate::theme::apply_theme(&ctx, &theme);
        egui_extras::install_image_loaders(&ctx);
        let mut frame = eframe::Frame::_new_kittest();
        let mut times = Vec::with_capacity(frames);
        let mut repaint_causes = Vec::new();
        for i in 0..WARM_UP + frames {
            let app = self.harness.state_mut();
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    size(i.saturating_sub(WARM_UP)),
                )),
                time: Some(i as f64 / 60.0),
                predicted_dt: 1.0 / 60.0,
                focused: true,
                events: if i < WARM_UP {
                    Vec::new()
                } else {
                    events(i - WARM_UP, app)
                },
                ..Default::default()
            };
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(SCALE);
            let started = Instant::now();
            let output = ctx.run_ui(raw, |ui| {
                eframe::App::logic(app, ui.ctx(), &mut frame);
                eframe::App::ui(app, ui, &mut frame);
            });
            // Tessellation runs on the UI thread every painted frame too.
            let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
            if i >= WARM_UP {
                times.push(started.elapsed());
            } else if i < 3 && std::env::var_os("OXI_COLD_FRAMES").is_some() {
                println!(
                    "PROFILE   cold frame {i} of {label}: {:.2} ms",
                    started.elapsed().as_secs_f64() * 1e3
                );
            }
            if i + 1 == WARM_UP + frames {
                repaint_causes = ctx
                    .repaint_causes()
                    .iter()
                    .map(|c| format!("{}:{} {}", c.file, c.line, c.reason))
                    .collect();
            }
        }
        times.sort();
        let mean = times.iter().sum::<Duration>() / frames as u32;
        let p50 = times[frames / 2];
        let p95 = times[(frames * 95 / 100).min(frames - 1)];
        let max = times[frames - 1];
        println!(
            "PROFILE {label:<16} mean {:>7.3} ms  p50 {:>7.3} ms  p95 {:>7.3} ms  max {:>7.3} ms",
            mean.as_secs_f64() * 1e3,
            p50.as_secs_f64() * 1e3,
            p95.as_secs_f64() * 1e3,
            max.as_secs_f64() * 1e3,
        );
        // The chat must stay instant: typical frames well inside 4 ms, and 95th-percentile frames
        // inside one 60 Hz refresh (using p95 instead of raw max avoids false failures from a
        // single OS scheduler preemption during parallel CI builds). Debug builds are an order of
        // magnitude slower, so only release runs hold the line.
        let chat = ["chat", "heavy", "composer", "400 chats"]
            .iter()
            .any(|prefix| label.starts_with(prefix));
        if chat && !cfg!(debug_assertions) {
            assert!(
                p50 < Duration::from_millis(4),
                "{label}: typical frame {p50:?} is over the 4 ms chat budget"
            );
            assert!(
                p95 < Duration::from_micros(16_600),
                "{label}: p95 frame {p95:?} misses a 60 Hz refresh"
            );
        }
        if label.ends_with("idle") {
            // Anything still asking for frames while idle keeps the CPU awake for nothing.
            repaint_causes.sort();
            repaint_causes.dedup();
            for cause in repaint_causes {
                println!("PROFILE   repaint requested by {cause}");
            }
        }
    }

    /// Press-drag-release across the on-screen label containing `text`, the way a user selects
    /// it, and report whether the transcript then holds a selection. With `streaming` the last
    /// reply keeps growing (and the view stuck to the bottom) while the pointer moves.
    fn drag_select_label(&mut self, text: &str, streaming: bool) -> bool {
        if streaming {
            let app = self.app();
            let mut reply = message(
                MsgRole::Assistant,
                "",
                vec![AssistantBlock::Answer(String::new())],
            );
            reply.streaming = true;
            app.active_session_mut().messages.push(reply);
            app.conv.transcript.scroll_to_bottom_once = true;
        }
        let grow = |rec: &mut Self| {
            if !streaming {
                return;
            }
            if let Some(AssistantBlock::Answer(t)) = rec
                .app()
                .active_session_mut()
                .messages
                .last_mut()
                .and_then(|m| m.blocks.last_mut())
            {
                t.push_str("more streamed words ");
            }
        };
        self.harness.run_steps(6);
        // AccessKit bounds are physical pixels; pointer events are in points. Several turns
        // share the text: take the on-screen match nearest the window's middle.
        let Some(rect) = self
            .harness
            .query_all_by_label_contains(text)
            .map(|node| {
                let r = node.rect();
                egui::Rect::from_min_max(
                    (r.min.to_vec2() / SCALE).to_pos2(),
                    (r.max.to_vec2() / SCALE).to_pos2(),
                )
            })
            .filter(|r| (60.0..SIZE.y - 160.0).contains(&r.center().y))
            .min_by_key(|r| (r.center().y - SIZE.y / 2.0).abs() as i64)
        else {
            println!("PROFILE   label {text:?} not on screen");
            return false;
        };
        let from = egui::pos2(rect.left() + 3.0, rect.center().y);
        let to = egui::pos2(rect.right() - 3.0, rect.center().y);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.harness.event(Event::PointerMoved(from));
        for _ in 0..6 {
            grow(self);
            self.harness.step();
        }
        self.harness.event(button(from, true));
        self.harness.step();
        for i in 1..=8 {
            grow(self);
            self.harness
                .event(Event::PointerMoved(from.lerp(to, i as f32 / 8.0)));
            self.harness.step();
            if std::env::var_os("OXI_DEBUG_SELECT").is_some() {
                let ctx = &self.harness.ctx;
                println!(
                    "SEL frame {i}: down={} press_origin={:?} dragged={:?} exists={} sel={} over_egui={} time={}",
                    ctx.input(|i| i.pointer.primary_down()),
                    ctx.input(|i| i.pointer.press_origin()),
                    ctx.dragged_id(),
                    ctx.dragged_id()
                        .and_then(|id| ctx.read_response(id))
                        .is_some(),
                    ctx.plugin::<egui::text_selection::LabelSelectionState>()
                        .lock()
                        .has_selection(),
                    ctx.is_pointer_over_egui(),
                    ctx.input(|i| i.time),
                );
            }
        }
        self.harness.event(button(to, false));
        self.harness.step();
        let selected = self
            .harness
            .ctx
            .plugin::<egui::text_selection::LabelSelectionState>()
            .lock()
            .has_selection();
        self.harness.event(button(to, true));
        self.harness.event(button(to, false));
        self.harness.run_steps(2);
        if streaming {
            self.app().active_session_mut().messages.pop();
        }
        selected
    }

    /// Press at `from` and move to `target` in steps, still holding the button.
    fn drag_to(&mut self, from: egui::Pos2, target: egui::Pos2) {
        self.harness.event(Event::PointerMoved(from));
        self.harness.step();
        self.primary_button(from, true);
        self.harness.step();
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            self.harness
                .event(Event::PointerMoved(from + (target - from) * t));
            self.harness.step();
        }
        self.harness.run_steps(2);
    }

    /// Release the drag of `drag_to`.
    fn drop_at(&mut self, pos: egui::Pos2) {
        self.primary_button(pos, false);
        self.harness.run_steps(4);
    }

    fn primary_button(&mut self, pos: egui::Pos2, pressed: bool) {
        self.harness.event(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
    }

    /// Frames with no input, or with the pointer wandering over the window.
    fn profile(&mut self, label: &str, hover: bool) {
        self.measure(label, 200, |i, _| {
            if !hover {
                return vec![Event::PointerMoved(egui::pos2(700.0, 400.0))];
            }
            let t = i as f32 / 200.0;
            vec![Event::PointerMoved(egui::pos2(
                300.0 + 600.0 * t,
                150.0 + 400.0 * ((t * 7.0).sin() * 0.5 + 0.5),
            ))]
        });
    }

    /// Frames while a long markdown reply streams in (a few tokens per frame) at the bottom of
    /// the current transcript, the pointer resting over it.
    fn profile_streaming(&mut self, label: &str) {
        let chunk = "The retry loop keeps `attempt` bounded, and **each** failure is logged. ";
        {
            let app = self.app();
            let mut reply = message(
                MsgRole::Assistant,
                "",
                vec![AssistantBlock::Answer(String::new())],
            );
            reply.streaming = true;
            app.active_session_mut().messages.push(reply);
        }
        self.measure(label, 300, |i, app| {
            if let Some(AssistantBlock::Answer(text)) = app
                .active_session_mut()
                .messages
                .last_mut()
                .and_then(|m| m.blocks.last_mut())
            {
                text.push_str(chunk);
                if i % 12 == 11 {
                    text.push_str("\n\n");
                }
            }
            vec![Event::PointerMoved(egui::pos2(700.0, 400.0))]
        });
        self.app().active_session_mut().messages.pop();
    }

    /// Frames while typing one character per frame into the focused editor.
    fn profile_typing(&mut self, label: &str) {
        self.measure(label, 120, |i, app| {
            if i == 0 {
                app.conv.editor.focus_editor_next_frame = true;
                return Vec::new();
            }
            vec![Event::Text(if i % 20 == 19 { "\n" } else { "x" }.into())]
        });
    }

    /// Click into the composer, then type a character (and now and then a space) every frame.
    fn profile_composer_typing(&mut self, label: &str) {
        let composer = egui::pos2(620.0, 688.0);
        self.measure(label, 120, |i, _| match i {
            0 => vec![
                Event::PointerMoved(composer),
                Event::PointerButton {
                    pos: composer,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            1 => vec![Event::PointerButton {
                pos: composer,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            _ => vec![Event::Text(if i % 6 == 5 { " " } else { "a" }.into())],
        });
    }

    /// Frames with the wheel scrolling up, then back down, over the middle of the window.
    fn profile_scroll(&mut self, label: &str) {
        self.measure(label, 240, |i, _| {
            let dy = if i < 120 { 120.0 } else { -120.0 };
            vec![
                Event::PointerMoved(egui::pos2(700.0, 400.0)),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, dy),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                },
            ]
        });
    }

    /// Frames while the window is dragged narrower and back, a few points per frame, the
    /// pointer at the window edge like a real resize drag, then half a second at rest so the
    /// max includes the frame that re-measures the transcript once the width settles.
    fn profile_resize(&mut self, label: &str) {
        let width = |i: usize| SIZE.x - 4.0 * (i.min(200) as f32).min(240.0 - i.min(200) as f32);
        self.measure_sized(
            label,
            270,
            |i| egui::vec2(width(i), SIZE.y),
            |i, _| vec![Event::PointerMoved(egui::pos2(width(i) - 1.0, 400.0))],
        );
    }

    /// Wheel-scroll whatever is under the middle of the window (negative = down).
    fn scroll_by(&mut self, dy: f32) {
        for _ in 0..10 {
            self.harness
                .event(Event::PointerMoved(egui::pos2(700.0, 400.0)));
            self.harness.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, dy / 10.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            });
            self.harness.run_steps(1);
        }
        self.harness.run_steps(20);
    }

    /// Step frames until the git worker delivers the diff titled `title`.
    /// Drive go to definition (F12) and the Sublime editing commands with real key events.
    fn check_editor_commands(&mut self) {
        let key = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let tests = std::fs::canonicalize(self.project.join("test_stats.py")).unwrap();
        let stats = std::fs::canonicalize(self.project.join("stats.py")).unwrap();
        {
            let app = self.app();
            app.open_editor_file(tests.clone());
            let content = &app.conv.editor.active_document().unwrap().content;
            let at = content.find("mean([1").unwrap() + 1;
            app.conv.editor.navigation_target = Some((tests.clone(), at..at));
            app.conv.editor.focus_editor_next_frame = true;
        }
        self.harness.run_steps(3);
        self.harness
            .event(key(egui::Key::F12, egui::Modifiers::NONE));
        let mut landed = false;
        for _ in 0..200 {
            self.harness.step();
            if self
                .app()
                .conv
                .editor
                .active_document()
                .is_some_and(|document| document.path == stats)
            {
                landed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.harness.run_steps(3);
        println!("CHECK F12 from an import to the defining file: {landed}");
        assert!(landed, "go to definition did not open stats.py");

        // The caret now sits on `def mean`: Cmd+/ comments that line, Cmd+Z restores it.
        let saved = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .content
            .clone();
        self.harness
            .event(key(egui::Key::Slash, egui::Modifiers::COMMAND));
        self.harness.run_steps(2);
        let commented = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .content
            .clone();
        let ok = commented.contains("# def mean(values):");
        println!("CHECK Cmd+/ comments the caret line: {ok}");
        assert!(ok, "toggle comment failed");
        self.harness
            .event(key(egui::Key::Z, egui::Modifiers::COMMAND));
        self.harness.run_steps(2);
        let restored = self.app().conv.editor.active_document().unwrap().content == saved;
        println!("CHECK Cmd+Z undoes the command: {restored}");
        assert!(restored, "undo after toggle comment failed");
        self.harness.event(key(
            egui::Key::D,
            egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
        ));
        self.harness.run_steps(2);
        // F12 selected the name `mean`; like Sublime, a selection is duplicated in place.
        let duplicated = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .content
            .contains("def meanmean(values):");
        println!("CHECK Cmd+Shift+D duplicates the selection: {duplicated}");

        assert!(duplicated, "duplicate failed");
        self.harness
            .event(key(egui::Key::Z, egui::Modifiers::COMMAND));
        self.harness.run_steps(2);
        let app = self.app();
        let path = app.conv.editor.active_document().unwrap().path.clone();
        if let Some(index) = app
            .conv
            .editor
            .documents
            .iter()
            .position(|d| d.path == tests)
        {
            app.conv.editor.remove_document(index);
        }
        if let Some(index) = app
            .conv
            .editor
            .documents
            .iter()
            .position(|d| d.path == path)
        {
            app.conv.editor.active = Some(index);
        }
        self.harness.run_steps(2);
    }

    /// Font size, Next Modification and tab keys, driven by real key events on stats.py.
    fn check_sublime_keys(&mut self) {
        use crate::settings::EDITOR_FONT_SIZE_DEFAULT;
        let key = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        self.harness
            .event(key(egui::Key::Equals, egui::Modifiers::COMMAND));
        self.harness.run_steps(2);
        let bigger = self.app().conv.settings.editor.font_size;
        self.harness
            .event(key(egui::Key::Num0, egui::Modifiers::COMMAND));
        self.harness.run_steps(2);
        let reset = self.app().conv.settings.editor.font_size;
        let ok = bigger == EDITOR_FONT_SIZE_DEFAULT + 1.0 && reset == EDITOR_FONT_SIZE_DEFAULT;
        println!("CHECK Cmd+= grows the editor font, Cmd+0 resets it: {ok} ({bigger} -> {reset})");
        assert!(ok, "editor font keys");

        // From the top, F7 lands on the first changed line (line 14, `mid = ...`).
        {
            let app = self.app();
            let path = app.conv.editor.active_document().unwrap().path.clone();
            app.conv.editor.navigation_target = Some((path, 0..0));
            app.conv.editor.focus_editor_next_frame = true;
        }
        self.harness.run_steps(3);
        self.harness
            .event(key(egui::Key::F7, egui::Modifiers::NONE));
        self.harness.run_steps(4);
        let caret_line = {
            let app = self.app();
            let caret = app.conv.editor.navigation_cursor_char;
            let content = &app.conv.editor.active_document().unwrap().content;
            content.chars().take(caret).filter(|c| *c == '\n').count()
        };
        println!(
            "CHECK F7 jumps to the next Git change: line {}",
            caret_line + 1
        );
        assert_eq!(caret_line + 1, 14, "next modification");

        // Multiple selections: Cmd+D thrice on `ordered`, type over all of them, undo.
        let original = {
            let app = self.app();
            let document = app.conv.editor.active_document().unwrap();
            let path = document.path.clone();
            let at = document.content.find("ordered = sorted").unwrap() + 2;
            let original = document.content.clone();
            app.conv.editor.navigation_target = Some((path, at..at));
            app.conv.editor.focus_editor_next_frame = true;
            original
        };
        self.harness.run_steps(3);
        for _ in 0..3 {
            self.harness
                .event(key(egui::Key::D, egui::Modifiers::COMMAND));
            self.harness.run_steps(2);
        }
        let selections = 1 + self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .view
            .extra
            .len();
        self.still("editor-multi-cursor");
        self.harness.event(Event::Text("xs".into()));
        self.harness.run_steps(2);
        let typed = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .content
            .clone();
        let replaced = typed.matches("xs").count();
        println!("CHECK Cmd+D x3 then typing edits {selections} selections: {replaced} replaced");
        assert_eq!((selections, replaced), (3, 3), "multiple selections");
        self.harness.event(Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        self.harness.run_steps(2);
        let single = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .view
            .extra
            .is_empty();
        // egui groups undo by time; wait past its stable interval so one Cmd+Z undoes the typing.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        self.harness.run_steps(2);
        self.harness
            .event(key(egui::Key::Z, egui::Modifiers::COMMAND));
        self.harness.run_steps(3);
        let restored = self.app().conv.editor.active_document().unwrap().content == original;
        println!(
            "CHECK Escape collapses to one caret: {single}; Cmd+Z restores the text: {restored}"
        );
        assert!(single && restored, "collapse/undo");

        // Folding: Cmd+Alt+[ on `median`'s body hides it, Cmd+K Cmd+0 opens everything.
        {
            let app = self.app();
            let document = app.conv.editor.active_document().unwrap();
            let path = document.path.clone();
            let at = document.content.find("def median").unwrap() + 4;
            app.conv.editor.navigation_target = Some((path, at..at));
            app.conv.editor.focus_editor_next_frame = true;
        }
        self.harness.run_steps(3);
        let mac = cfg!(target_os = "macos");
        let cmd = if mac {
            egui::Modifiers::COMMAND.plus(egui::Modifiers::MAC_CMD)
        } else {
            egui::Modifiers::COMMAND
        };
        let (fold_mods, fold_key) = if mac {
            (cmd.plus(egui::Modifiers::ALT), egui::Key::OpenBracket)
        } else {
            (
                egui::Modifiers::CTRL.plus(egui::Modifiers::SHIFT),
                egui::Key::OpenBracket,
            )
        };
        self.harness.event(key(fold_key, fold_mods));
        self.harness.run_steps(4);
        let folds = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .view
            .folds
            .ranges
            .clone();
        self.still("editor-fold");
        println!("CHECK Cmd+Alt+[ folds the caret's block: {folds:?}");
        assert_eq!(folds, vec![9..17], "fold region");
        self.harness.event(key(egui::Key::K, cmd));
        self.harness.run_steps(1);
        self.harness.event(key(egui::Key::Num0, cmd));
        self.harness.run_steps(3);
        let open = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .view
            .folds
            .is_empty();
        let font = self.app().conv.settings.editor.font_size;
        println!("CHECK Cmd+K Cmd+0 unfolds all (font untouched {font}): {open}");
        assert!(
            open && font == crate::settings::EDITOR_FONT_SIZE_DEFAULT,
            "unfold all"
        );

        // Word completion: typing `ord` on the last line offers `ordered`; Enter takes it.
        let before = {
            let app = self.app();
            let document = app.conv.editor.active_document().unwrap();
            let (path, end, content) = (
                document.path.clone(),
                document.content.len(),
                document.content.clone(),
            );
            app.conv.editor.navigation_target = Some((path, end..end));
            app.conv.editor.focus_editor_next_frame = true;
            content
        };
        self.harness.run_steps(3);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        self.harness.event(Event::Text("ord".into()));
        self.harness.run_steps(2);
        let offered = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .view
            .completion
            .as_ref()
            .map(|open| open.items.clone())
            .unwrap_or_default();
        self.still("editor-completion");
        self.harness
            .event(key(egui::Key::Enter, egui::Modifiers::NONE));
        self.harness.run_steps(2);
        let inserted = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .content
            .ends_with("ordered");
        println!("CHECK typing `ord` offers {offered:?}; Enter inserts it: {inserted}");
        assert!(
            offered.first().is_some_and(|word| word == "ordered") && inserted,
            "completion"
        );
        std::thread::sleep(std::time::Duration::from_millis(1100));
        self.harness.run_steps(1);
        self.harness
            .event(key(egui::Key::Z, egui::Modifiers::COMMAND));
        self.harness.run_steps(3);
        assert!(
            self.app().conv.editor.active_document().unwrap().content == before,
            "undo completion"
        );

        // Column selection: Alt+drag from line 13 col 4 to line 17 col 8 selects that block.
        let (from, to) = {
            let document = self.app().conv.editor.active_document().unwrap();
            (
                crate::app::file_explorer::text_point(document, 12, 4).unwrap(),
                crate::app::file_explorer::text_point(document, 16, 8).unwrap(),
            )
        };
        let alt = egui::Modifiers::ALT;
        self.harness.event(Event::PointerMoved(from));
        self.harness.run_steps(1);
        self.harness.event(Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: alt,
        });
        self.harness.run_steps(1);
        for step in 1..=6 {
            let t = step as f32 / 6.0;
            self.harness
                .event(Event::PointerMoved(from + (to - from) * t));
            self.harness.run_steps(1);
        }
        self.harness.event(Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: alt,
        });
        self.harness.run_steps(2);
        let (regions, texts) = {
            let document = self.app().conv.editor.active_document().unwrap();
            let texts: Vec<String> = document
                .view
                .extra
                .iter()
                .map(|sel| document.content[sel.range()].to_owned())
                .collect();
            (1 + document.view.extra.len(), texts)
        };
        self.still("editor-column-select");
        println!("CHECK Alt+drag makes {regions} column selections: {texts:?}");
        assert_eq!(regions, 5, "column selection");
        self.app()
            .conv
            .editor
            .active_document_mut()
            .unwrap()
            .view
            .extra
            .clear();
        self.harness.run_steps(1);

        // Bookmarks: Cmd+F2 marks the caret's line, F2 comes back to it from elsewhere.
        {
            let app = self.app();
            let document = app.conv.editor.active_document().unwrap();
            let path = document.path.clone();
            let at = document.content.find("def median").unwrap();
            app.conv.editor.navigation_target = Some((path, at..at));
            app.conv.editor.focus_editor_next_frame = true;
        }
        self.harness.run_steps(3);
        self.harness.event(key(egui::Key::F2, cmd));
        self.harness.run_steps(2);
        let marked = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .view
            .bookmarks
            .clone();
        {
            let app = self.app();
            let path = app.conv.editor.active_document().unwrap().path.clone();
            app.conv.editor.navigation_target = Some((path, 0..0));
        }
        self.harness.run_steps(3);
        self.harness
            .event(key(egui::Key::F2, egui::Modifiers::NONE));
        self.harness.run_steps(3);
        let line = self
            .app()
            .conv
            .editor
            .active_document()
            .unwrap()
            .view
            .last_caret_line;
        self.still("editor-bookmark");
        println!("CHECK Cmd+F2 bookmarks {marked:?}, F2 returns to line {line}");
        assert!(marked == vec![9] && line == 9, "bookmarks");
        self.app()
            .conv
            .editor
            .active_document_mut()
            .unwrap()
            .view
            .bookmarks
            .clear();

        // Cmd+Shift+] walks to the next tab when there is more than one.
        let (before, count) = {
            let app = self.app();
            (app.conv.editor.active, app.conv.editor.documents.len())
        };
        let modifiers = egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT);
        self.harness.event(Event::Key {
            key: egui::Key::CloseCurlyBracket,
            physical_key: Some(egui::Key::CloseBracket),
            pressed: true,
            repeat: false,
            modifiers: if cfg!(target_os = "macos") {
                modifiers.plus(egui::Modifiers::MAC_CMD)
            } else {
                modifiers
            },
        });
        self.harness.run_steps(2);
        let after = self.app().conv.editor.active;
        if cfg!(target_os = "macos") && count > 1 {
            println!("CHECK Cmd+Shift+] selects the next tab: {before:?} -> {after:?}");
            assert_ne!(before, after, "next tab");
            if let Some(before) = before {
                self.app().conv.editor.active = Some(before);
            }
            self.harness.run_steps(2);
        }
    }

    /// Wait until the active document's diff has read its base and laid out its changes.
    fn wait_for_diff_editor(&mut self) {
        for _ in 0..400 {
            self.harness.step();
            let ready = self
                .app()
                .conv
                .editor
                .active_document()
                .and_then(|document| document.diff.as_ref())
                .is_some_and(|diff| diff.ready());
            if ready {
                self.harness.run_steps(6);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the diff editor never loaded its base");
    }

    /// A point inside the first line of change `index` on the diff's new side.
    fn diff_change_point(&mut self, index: usize) -> egui::Pos2 {
        let diff = self
            .app()
            .conv
            .editor
            .active_document()
            .and_then(|document| document.diff.as_ref())
            .expect("diff mode");
        let (top, _) = diff.frame_new_span(index).expect("change on screen");
        let clip = diff.frame_new_clip();
        egui::pos2(clip.left() + 120.0, top + 6.0)
    }

    fn wait_for_git_diff(&mut self, title: &str) {
        for _ in 0..400 {
            self.harness.step();
            let ready = self
                .app()
                .conv
                .git
                .diff
                .as_ref()
                .is_some_and(|(t, _)| t == title);
            if ready {
                self.harness.run_steps(4);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("git diff {title:?} never arrived");
    }

    /// Move to `chapter` of the rail with a new headline (no-op without a stage).
    fn chapter(&mut self, chapter: usize, title: &str, subtitle: &str) {
        let Some(stage) = &mut self.stage else {
            return;
        };
        let state = stage.state();
        state.chapter = Some(chapter);
        state.previous = state.headline.take();
        state.headline = Some((title.to_owned(), subtitle.to_owned()));
        state.headline_t = 0.0;
    }

    /// Show (`on`) or hide a title card over the window; with nothing shown yet it starts
    /// fully covered.
    fn card(&mut self, card: Option<stage::Card>, on: bool) {
        let Some(stage) = &mut self.stage else {
            return;
        };
        let first = stage.state().headline.is_none() && stage.state().card.is_none();
        let state = stage.state();
        state.card = card;
        state.card_target = if on { 1.0 } else { 0.0 };
        if first {
            state.card_t = state.card_target;
        }
    }

    /// Also save the next composed video frame as `stage-{name}.png` among the stills.
    fn framed_still(&mut self, name: &str) {
        if let (Some(stage), Some(dir)) = (&mut self.stage, &self.stills) {
            stage.save_next = Some(dir.join(format!("stage-{name}.png")));
        }
        self.shot();
    }

    /// Blend the window from what is on screen now to what comes next.
    fn crossfade(&mut self, seconds: f32) {
        if let Some(stage) = &mut self.stage {
            stage.crossfade((seconds * FPS as f32).round() as usize);
        }
    }

    fn pointer(&mut self, at: Option<egui::Pos2>) {
        if at.is_none() {
            self.harness.event(Event::PointerGone);
        }
        if let Some(stage) = &mut self.stage {
            stage.pointer = at;
        }
    }

    /// Glide the pointer to `to` (window points), hovering what it passes over.
    fn move_pointer(&mut self, to: egui::Pos2, seconds: f32) {
        let from = self
            .stage
            .as_ref()
            .and_then(|stage| stage.pointer)
            .unwrap_or(egui::pos2(SIZE.x * 0.62, SIZE.y * 0.82));
        let frames = ((seconds * FPS as f32).round() as usize).max(1);
        for i in 1..=frames {
            let t = stage::ease(i as f32 / frames as f32);
            // A slight arc reads as a hand move rather than a robot's.
            let lift = (t * std::f32::consts::PI).sin() * 18.0;
            let at = from.lerp(to, t) - egui::vec2(0.0, lift);
            self.harness.event(Event::PointerMoved(at));
            self.pointer(Some(at));
            self.shot();
        }
    }

    /// Press and release the primary button where the pointer is.
    fn click(&mut self) {
        let Some(at) = self.stage.as_ref().and_then(|stage| stage.pointer) else {
            return;
        };
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.harness.event(button(true));
        if let Some(stage) = &mut self.stage {
            stage.pointer_down = true;
        }
        self.hold(0.12);
        self.harness.event(button(false));
        if let Some(stage) = &mut self.stage {
            stage.pointer_down = false;
        }
        self.hold(0.1);
    }

    /// The provider and model share one picker, even when only its icon fits.
    fn model_center(&self) -> egui::Pos2 {
        self.harness
            .query_all_by_label_contains("qwen2.5")
            .next()
            .expect("model picker")
            .rect()
            .center()
            / self.harness.ctx.pixels_per_point()
    }

    /// Center of the first on-screen widget labeled `label` (after an icon, for icon
    /// buttons), in window points.
    fn label_center(&mut self, label: &str) -> Option<egui::Pos2> {
        let scale = self.harness.ctx.pixels_per_point();
        let rect = self
            .harness
            .query_all_by_label_contains(label)
            .filter(|node| {
                node.accesskit_node()
                    .label()
                    .is_some_and(|text| text == label || text.ends_with(&format!(" {label}")))
            })
            .map(|node| node.rect())
            .next()?;
        Some((rect.center().to_vec2() / scale).to_pos2())
    }

    fn hold(&mut self, seconds: f32) {
        for _ in 0..(seconds * FPS as f32).round() as usize {
            self.shot();
        }
    }

    fn type_text(&mut self, text: &str, chars_per_frame: usize) {
        let chars: Vec<char> = text.chars().collect();
        for chunk in chars.chunks(chars_per_frame) {
            self.harness
                .event(Event::Text(chunk.iter().collect::<String>()));
            self.shot();
        }
    }

    /// What `send_message` does, minus starting a real agent: the events come from us.
    fn begin_turn(&mut self, text: &str) {
        let (tx, rx) = mpsc::channel();
        let app = self.app();
        let key = app.active_session_key();
        if app.active_session().messages.is_empty() {
            app.active_session_mut().title = crate::model::make_session_title(text);
        }
        app.conv.composer.input.clear();
        app.conv.transcript.scroll_to_bottom_once = true;
        {
            let run = app.run_state_mut(key);
            run.begin_waiting_response();
            run.stream_error = None;
            run.last_user_prompt = Some(text.to_owned());
        }
        app.materialize_prompt(key, text, &[]);
        app.run_state_mut(key).agent_rx = Some(rx);
        let _ = tx.send(AgentEvent::AgentStart);
        self.tx = Some(tx);
    }

    fn send(&self, event: AgentEvent) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(event);
        }
    }

    fn stream_thinking(&mut self, text: &str) {
        for chunk in chunks(text, 7) {
            self.send(AgentEvent::ThinkingDelta(chunk));
            self.shot();
        }
        self.hold(0.3);
    }

    fn stream_text(&mut self, text: &str) {
        self.send(AgentEvent::TextStart);
        for chunk in chunks(text, 5) {
            self.send(AgentEvent::TextDelta(chunk));
            self.shot();
        }
        self.hold(0.3);
    }

    fn tool(&mut self, id: &str, name: &str, args: Value, running_seconds: f32) {
        self.send(AgentEvent::ToolStart {
            name: name.to_owned(),
            tool_call_id: id.to_owned(),
            args: Some(args.clone()),
        });
        self.hold(running_seconds);
        let result = run_tool(&self.project, name, &args, &self.tool_env);
        self.send(AgentEvent::ToolOutput {
            tool_call_id: id.to_owned(),
            text: result.output,
            truncated: false,
        });
        self.send(AgentEvent::ToolEnd {
            tool_call_id: id.to_owned(),
            is_error: Some(result.is_error),
            full_output_path: None,
            diff: result.diff,
        });
        self.hold(0.4);
    }

    fn finish_turn(&mut self) {
        let mut usage = TokenUsage {
            input_tokens: 3_412,
            output_tokens: 186,
            ..Default::default()
        };
        usage.record_generation(Duration::from_millis(4_300));
        self.send(AgentEvent::Usage(usage));
        self.send(AgentEvent::AssistantMessageDone);
        self.send(AgentEvent::Finished(AgentOutcome::Success {
            wire_cache: None,
        }));
        self.tx = None;
    }
}

/// Stills of an evidence-mode turn: real before/after captures (headless Chrome), a check and
/// the agent's claims in the evidence card (`OXI_EVIDENCE_REVIEW=1`).
fn review_evidence_ui(rec: &mut Recorder<'_>) {
    use crate::evidence::{Claim, EvidenceItem, EvidenceReport, ItemKind, Origin, Phase};
    fn click_toggle(rec: &mut Recorder<'_>) {
        let at = rec.label_center("Evidence mode").unwrap();
        rec.harness.event(Event::PointerMoved(at));
        rec.harness.run_steps(2);
        for pressed in [true, false] {
            rec.harness.event(Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            rec.harness.run_steps(2);
        }
    }
    rec.harness.run_steps(4);
    let dir = rec.project.join(".evidence-review");
    std::fs::create_dir_all(&dir).unwrap();
    let page = |error: &str| {
        format!(
            "<html><body style=\"font-family:-apple-system,sans-serif;background:#fafaf7;margin:0;padding:48px\">\
             <h2 style=\"margin:0 0 20px\">Sign in</h2>\
             <input placeholder=\"Email\" value=\"ana@example.com\" style=\"display:block;width:280px;padding:10px;margin-bottom:10px;border:1px solid #ccc;border-radius:8px\">\
             <input type=password value=\"hunter2\" style=\"display:block;width:280px;padding:10px;margin-bottom:10px;border:1px solid {};border-radius:8px\">{}\
             <button style=\"padding:10px 20px;border:0;border-radius:8px;background:#e26a2c;color:white\">Sign in</button></body></html>",
            if error.is_empty() { "#ccc" } else { "#d33" },
            error
        )
    };
    let shoot = |name: &str, html: String| {
        let file = dir.join(format!("{name}.html"));
        std::fs::write(&file, html).unwrap();
        let out = dir.join(format!("{name}.png"));
        crate::evidence::capture::url(&format!("file://{}", file.display()), &out, 640, 360, 500)
            .expect("headless Chrome capture")
            .file
    };
    let before = shoot("before", page(""));
    let after = shoot(
        "after",
        page(
            "<p style=\"color:#d33;margin:0 0 12px;font-size:14px\">Wrong password. Try again or reset it.</p>",
        ),
    );
    let item = |id: &str, kind, phase, label: &str, file: Option<&Path>| EvidenceItem {
        workspace: None,
        id: id.into(),
        kind,
        phase,
        label: label.into(),
        origin: Origin::Oxi,
        file: file.map(|f| f.to_string_lossy().into_owned()),
        preview: None,
        fresh: false,
        source: "Chrome headless · http://localhost:5173/login".into(),
        command: None,
        cwd: Some(rec.project.to_string_lossy().into_owned()),
        exit_code: None,
        timed_out: false,
        output: String::new(),
        duration_ms: 0,
    };
    let mut check = item("e3", ItemKind::Check, Phase::Check, "Unit tests", None);
    check.command = Some("npm test -- login".into());
    check.exit_code = Some(0);
    check.duration_ms = 4_210;
    check.output = "PASS src/login.test.ts\n  ✓ shows an inline error on a wrong password (41 ms)\n\nTests: 1 passed, 1 total".into();
    let report = EvidenceReport {
        stale: false,
        workspace: None,
        turn: "review".into(),
        requested: true,
        submitted: true,
        summary: "A wrong password now shows an inline error under the field instead of failing silently.".into(),
        items: vec![
            item("e1", ItemKind::Image, Phase::Before, "Login page, wrong password", Some(&before)),
            item("e2", ItemKind::Image, Phase::After, "Login page, wrong password", Some(&after)),
            check,
        ],
        claims: vec![
            Claim {
                text: "A wrong password shows an inline error".into(),
                evidence: vec!["e2".into(), "e3".into()],
            },
            Claim {
                text: "Nothing else on the page changed".into(),
                evidence: vec![],
            },
        ],
    };
    {
        let app = rec.app();
        app.set_active_session_provider(LlmProviderKind::ClaudeCodeAcp);
        let key = app.active_session_key();
        app.run_state_mut(key).evidence_mode.set(true);
        app.conv.sidebar.open = false;
    }
    rec.begin_turn("Show an error when the password is wrong");
    rec.send(AgentEvent::TextDelta(
        "Done. The login form now shows an inline error when the password is wrong.".into(),
    ));
    rec.send(AgentEvent::Evidence(Box::new(report)));
    rec.finish_turn();
    // Image decoding runs on loader threads; let it land.
    for _ in 0..30 {
        rec.harness.run_steps(2);
        std::thread::sleep(Duration::from_millis(50));
    }
    rec.harness.run_steps(4);
    rec.still("evidence-card");
    rec.harness.set_size(egui::vec2(560.0, 900.0));
    for _ in 0..10 {
        rec.harness.run_steps(2);
        std::thread::sleep(Duration::from_millis(30));
    }
    rec.still("evidence-card-narrow");
    for provider in [LlmProviderKind::OpenAi, LlmProviderKind::Ollama] {
        rec.app().set_active_session_provider(provider);
        for scale in [1.0, 1.5, 2.0] {
            rec.harness.set_pixels_per_point(scale);
            rec.harness.run_steps(4);
            for width in [1240.0, 560.0, 430.0] {
                rec.harness.set_size(egui::vec2(width, 900.0));
                rec.harness.run_steps(6);
                let rendered = rec.harness.render().unwrap();
                assert_eq!(
                    rendered.dimensions(),
                    ((width * scale) as u32, (900.0 * scale) as u32)
                );
                assert!(rec.harness.query_by_label("Evidence mode").is_some());
                assert!(rec.harness.query_by_label("Send message").is_some());
                rec.still(&format!("evidence-{provider:?}-{width}-{scale}"));
            }
        }
        for enabled in [false, true] {
            click_toggle(rec);
            let key = rec.app().active_session_key();
            assert_eq!(
                rec.app().run_state(key).unwrap().evidence_mode.enabled(),
                enabled
            );
        }
    }
    rec.app()
        .set_active_session_provider(LlmProviderKind::OpenAi);
    rec.harness.set_pixels_per_point(1.0);
    rec.harness.run_steps(4);
    rec.harness.set_size(egui::vec2(1240.0, 900.0));
    {
        let report = rec
            .app()
            .active_session_mut()
            .messages
            .iter_mut()
            .rev()
            .find_map(|m| m.evidence.as_deref_mut())
            .unwrap();
        report.stale = true;
    }
    rec.harness.run_steps(5);
    assert!(rec.harness.query_by_label("The workspace changed after this evidence was produced. Fresh verification is needed.").is_some());
    rec.still("evidence-stale");
    let key = rec.app().active_session_key();
    rec.app().run_state_mut(key).evidence_mode.set(false);
    let running_mode = rec.app().run_state(key).unwrap().evidence_mode.clone();
    rec.begin_turn("Explain how Evidence chooses whether verification is needed");
    rec.send(AgentEvent::TextDelta("Informational replies need no automatic verification. Enabling Evidence during an edit applies at the end of that response.".into()));
    rec.harness.run_steps(6);
    assert!(rec.harness.query_by_label("Stop generation").is_some());
    click_toggle(rec);
    assert!(
        running_mode.enabled(),
        "the in-flight response must see the composer toggle immediately"
    );
    rec.still("evidence-enabled-during-response");
    rec.app().conv.composer.input = "/evidence".into();
    rec.app().send_message();
    assert!(
        !running_mode.enabled(),
        "a bare /evidence must toggle the running turn immediately"
    );
    assert!(
        rec.app().run_state(key).unwrap().queued.is_empty(),
        "the toggle must not be queued as a new task"
    );
    rec.finish_turn();
}

/// Escape over an editor selection, and a right-press inside a transcript selection, must not
/// paint the selection differently for a frame (`OXI_SELECTION_REVIEW=1`).
fn review_selection_flicker(rec: &mut Recorder<'_>) {
    use egui::PointerButton::{Primary, Secondary};
    let button = |pos, button, pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let differing = |a: &image::RgbaImage, b: &image::RgbaImage| {
        a.pixels().zip(b.pixels()).filter(|(x, y)| x != y).count()
    };
    let selection = |rec: &mut Recorder<'_>| {
        rec.harness
            .ctx
            .plugin::<egui::text_selection::LabelSelectionState>()
            .lock()
            .has_selection()
    };

    {
        let app = rec.app();
        let reply = "Retries now back off between attempts, starting at a hundred milliseconds \
                     and doubling each time up to the configured cap. Every attempt is logged \
                     with its delay so a slow endpoint shows up in the output, and the final \
                     error keeps the last response body for debugging. That is the whole \
                     selection story for this review.";
        let messages = &mut app.active_session_mut().messages;
        messages.push(message(MsgRole::User, "Add retries to fetch", vec![]));
        messages.push(message(
            MsgRole::Assistant,
            "",
            vec![AssistantBlock::Answer(reply.into())],
        ));
    }
    rec.harness.run_steps(6);
    let rect = rec
        .harness
        .query_all_by_label_contains("Retries now back off")
        .map(|node| {
            let r = node.rect();
            egui::Rect::from_min_max(
                (r.min.to_vec2() / SCALE).to_pos2(),
                (r.max.to_vec2() / SCALE).to_pos2(),
            )
        })
        .next()
        .expect("reply on screen");
    let from = rect.left_top() + egui::vec2(3.0, 4.0);
    let to = rect.right_bottom() - egui::vec2(3.0, 4.0);
    rec.harness.event(Event::PointerMoved(from));
    rec.harness.run_steps(2);
    rec.harness.event(button(from, Primary, true));
    rec.harness.step();
    for i in 1..=8 {
        rec.harness
            .event(Event::PointerMoved(from.lerp(to, i as f32 / 8.0)));
        rec.harness.step();
    }
    rec.harness.event(button(to, Primary, false));
    rec.harness.run_steps(2);
    assert!(selection(rec), "the reply is selected");
    let middle = rect.center();
    rec.harness.event(Event::PointerMoved(middle));
    rec.harness.run_steps(3);
    let before = rec.harness.render().unwrap();
    // kittest never calls `raw_input_hook`; route the press through it as eframe does.
    let hooked = |rec: &mut Recorder<'_>, event| {
        let ctx = rec.harness.ctx.clone();
        let mut input = std::mem::take(rec.harness.input_mut());
        input.events.push(event);
        eframe::App::raw_input_hook(rec.app(), &ctx, &mut input);
        *rec.harness.input_mut() = input;
        rec.harness.step();
    };
    hooked(rec, button(middle, Secondary, true));
    let pressed = rec.harness.render().unwrap();
    let changed = differing(&before, &pressed);
    println!("CHECK right-press inside a chat selection repaints {changed} pixels");
    hooked(rec, button(middle, Secondary, false));
    rec.harness.run_steps(2);
    let menu = rec.app().conv.transcript.message_menu.is_some();
    let held = rec.app().conv.transcript.held_selection.is_some();
    println!(
        "CHECK the message menu opens with Copy selection: {}",
        menu && held
    );
    rec.still("chat-selection-menu");
    assert_eq!(changed, 0, "chat selection flickers on right-press");
    assert!(menu && held, "message menu with the held selection");
    rec.harness.key_press(egui::Key::Escape);
    rec.harness.run_steps(2);

    let project = rec.project.clone();
    rec.app()
        .open_editor_file(std::fs::canonicalize(project.join("stats.py")).unwrap());
    rec.harness.run_steps(4);
    {
        let app = rec.app();
        let document = app.conv.editor.active_document().unwrap();
        let path = document.path.clone();
        let at = document.content.find("ordered = sorted").unwrap();
        app.conv.editor.navigation_target = Some((path, at..at + 40));
        app.conv.editor.focus_editor_next_frame = true;
    }
    rec.harness.run_steps(4);
    let before = rec.harness.render().unwrap();
    rec.harness.key_press(egui::Key::Escape);
    let escaped = rec.harness.render().unwrap();
    rec.harness.step();
    let after = rec.harness.render().unwrap();
    let flicker = differing(&before, &escaped);
    let settled = differing(&before, &after);
    println!("CHECK Escape over an editor selection repaints {flicker} then {settled} pixels");
    assert_eq!(
        (flicker, settled),
        (0, 0),
        "editor selection flickers on Escape"
    );
}

/// Stills of a turn while it streams: live thinking, a running command, an explore run, a failed
/// tool, and the finished turn unfolded (`OXI_STREAM_REVIEW=1`; `OXI_TOOL_DETAIL=minimal` or
/// `expanded` renders the same turn in that tool-detail mode).
fn review_streaming_ui(rec: &mut Recorder<'_>) {
    rec.harness.run_steps(4);
    {
        let app = rec.app();
        app.conv.settings_page.open = false;
        app.conv.settings_page.original = None;
        if let Ok(mode) = std::env::var("OXI_TOOL_DETAIL") {
            app.conv.settings.tool_detail =
                serde_json::from_value(json!(mode)).expect("minimal, balanced or expanded");
        }
    }
    // ACP can pause after commentary without ending the turn. Exercise the real event
    // consumer so a message boundary never leaves the transcript looking idle.
    rec.begin_turn("Check the implementation and continue with the next file.");
    rec.send(AgentEvent::TextDelta(
        "I found the first issue. I will check the next file.".into(),
    ));
    rec.send(AgentEvent::AssistantMessageDone);
    rec.harness.run_steps(4);
    assert!(rec.app().session_row_is_running(0, 0));
    assert!(rec.app().active_waiting_response());
    assert_eq!(rec.harness.query_all_by_label("Working").count(), 1);
    rec.still("stream-commentary-waiting");
    crate::theme::apply_theme(&rec.harness.ctx, "light");
    rec.harness.run_steps(4);
    assert_eq!(rec.harness.query_all_by_label("Working").count(), 1);
    rec.still("stream-commentary-waiting-light");
    // A silent agent: the tail says so and offers a way out instead of spinning forever.
    assert_eq!(
        rec.harness.query_all_by_label("Stop and continue").count(),
        0
    );
    {
        let app = rec.app();
        let key = app.active_session_key();
        app.run_state_mut(key).last_event_at =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(130));
    }
    rec.harness.run_steps(4);
    assert_eq!(rec.harness.query_all_by_label("Continue").count(), 1);
    assert_eq!(
        rec.harness.query_all_by_label("Working").count(),
        0,
        "the stall line replaces the Working line"
    );
    rec.still("stream-stalled-light");
    crate::theme::apply_theme(&rec.harness.ctx, "dark");
    rec.harness.run_steps(4);
    rec.still("stream-stalled");
    crate::theme::apply_theme(&rec.harness.ctx, "light");
    rec.finish_turn();
    rec.harness.run_steps(4);
    assert!(!rec.app().session_row_is_running(0, 0));
    assert!(!rec.app().active_waiting_response());
    assert_eq!(rec.harness.query_all_by_label("Working").count(), 0);
    rec.still("stream-commentary-finished-light");
    crate::theme::apply_theme(&rec.harness.ctx, "dark");
    rec.app().active_session_mut().messages.clear();
    rec.begin_turn("Why does the percentile test flake?");
    rec.stream_thinking(
        "The user says test_percentile is flaky. Flaky usually means ordering or floating point. \
         Let me think about what percentile() does with ties and whether the test compares \
         floats exactly. I should read the test and the implementation before guessing.",
    );
    rec.still("stream-thinking-live");
    rec.send(AgentEvent::ToolStart {
        name: "bash".into(),
        tool_call_id: "s_1".into(),
        args: Some(json!({ "command": "python3 -m unittest -q test_stats.TestPercentile" })),
    });
    rec.send(AgentEvent::ToolOutput {
        tool_call_id: "s_1".into(),
        text: "test_p50 ... ok\ntest_p90 ... ok\ntest_p99 ...".into(),
        truncated: false,
    });
    rec.harness.run_steps(4);
    rec.still("stream-bash-running");
    rec.send(AgentEvent::ToolEnd {
        tool_call_id: "s_1".into(),
        is_error: Some(true),
        full_output_path: None,
        diff: None,
    });
    for (id, name, args) in [
        ("s_2", "read", json!({ "path": "stats.py" })),
        (
            "s_3",
            "grep",
            json!({ "pattern": "def percentile", "path": "." }),
        ),
        ("s_4", "read", json!({ "path": "tests/test_stats.py" })),
    ] {
        rec.tool(id, name, args, 0.2);
    }
    rec.send(AgentEvent::ToolStart {
        name: "find".into(),
        tool_call_id: "s_5".into(),
        args: Some(json!({ "pattern": "**/conftest.py" })),
    });
    rec.harness.run_steps(4);
    rec.still("stream-explore-running");
    rec.send(AgentEvent::ToolEnd {
        tool_call_id: "s_5".into(),
        is_error: Some(false),
        full_output_path: None,
        diff: None,
    });
    rec.harness.run_steps(4);
    rec.still("stream-planning");
    rec.stream_text("`percentile()` interpolates with floats, and the test compares with `==`.");
    rec.harness.run_steps(4);
    rec.still("stream-answer");
    rec.finish_turn();
    rec.harness.run_steps(4);
    rec.still("stream-done");
    {
        let persist = crate::ui::preview_expand::expand_persist_id(egui::Id::new((
            "activity_summary",
            1usize,
        )));
        rec.harness
            .ctx
            .data_mut(|d| d.insert_persisted(persist, true));
    }
    rec.harness.run_steps(4);
    rec.still("stream-done-expanded");
    crate::theme::apply_theme(&rec.harness.ctx, "light");
    rec.harness.run_steps(4);
    rec.still("stream-done-expanded-light");
}

/// A focused GPU review using the demo's isolated settings and workspace.
fn review_acp_ui(rec: &mut Recorder<'_>) {
    let first_root = rec.project.to_string_lossy().into_owned();
    let second_root = rec.project.join("second-workspace");
    std::fs::create_dir_all(&second_root).unwrap();
    {
        let app = rec.app();
        app.set_active_session_provider(LlmProviderKind::ClaudeCodeAcp);
        app.set_active_session_model("workspace-one-model".into());
        let key = app.active_session_key();
        app.run_state_mut(key).plan_mode = true;
        app.save_settings_quietly();
        app.conv.workspaces.push(super::Workspace {
            root_path: second_root.to_string_lossy().into_owned(),
            sessions: vec![OxiApp::blank_session("Second workspace")],
            active: 0,
            sidebar_folded: false,
            pinned: vec![],
            archived: Vec::new(),
            folded_groups: vec![],
            added_at: None,
            worktree: None,
        });
        let second = app.conv.workspaces.len() - 1;
        app.select_workspace(second);
        app.set_active_session_model("workspace-two-model".into());
        let key = app.active_session_key();
        app.run_state_mut(key).plan_mode = false;
        app.save_settings_quietly();
        app.select_workspace(0);
        assert_eq!(
            app.conv.settings.active_config().model_id,
            "workspace-one-model"
        );
        assert!(app.run_state(app.active_session_key()).unwrap().plan_mode);
        app.new_chat();
        assert!(app.run_state(app.active_session_key()).unwrap().plan_mode);
        assert_eq!(
            app.conv.settings.acp_workspace_preferences[&first_root]
                .config
                .model_id,
            "workspace-one-model"
        );
    }
    let mut command =
        portable_pty::CommandBuilder::new(if cfg!(windows) { "cmd.exe" } else { "/bin/sh" });
    if cfg!(windows) {
        command.args(["/C", "echo ACP terminal ready"]);
    } else {
        command.args([
            "-c",
            "printf 'ACP terminal ready\nLive output is shown here.\n'",
        ]);
    }
    let (terminal, _process) =
        crate::terminal::TerminalSession::spawn_command(&rec.harness.ctx, command, 1024).unwrap();
    let (tx, rx) = mpsc::channel();
    tx.send(AgentEvent::AcpTerminal(crate::terminal::PendingTerminal(
        std::sync::Arc::new(std::sync::Mutex::new(Some(terminal))),
    )))
    .unwrap();
    {
        let app = rec.app();
        let key = app.active_session_key();
        app.run_state_mut(key).agent_rx = Some(rx);
        app.conv.sidebar.open = false;
    }
    rec.harness.run_steps(5);
    assert!(rec.app().conv.terminal_panel.open);
    assert_eq!(rec.app().terminals.len(), 1);
    for scale in [1.0, 1.25, 1.5] {
        rec.harness.set_pixels_per_point(scale);
        for width in [760.0, 420.0] {
            rec.harness.set_size(egui::vec2(width, 620.0));
            rec.harness.run_steps(3);
            rec.still(&format!("acp-terminal-{width}-{scale}"));
        }
    }
}

/// Project sections, pins, the cross-project "Needs you" / "Running" lists and drag to
/// reorder, on the real sidebar with several projects in different states.
fn review_project_sidebar(rec: &mut Recorder<'_>) {
    use super::state::{PendingApproval, Workspace};
    rec.harness.set_pixels_per_point(1.0);
    rec.harness.set_size(egui::vec2(1100.0, 720.0));
    let base = rec.project.parent().unwrap().to_path_buf();
    let name = rec
        .project
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let add = |rec: &mut Recorder<'_>, dir: std::path::PathBuf, titles: &[&str], folded| {
        std::fs::create_dir_all(&dir).unwrap();
        let sessions = titles
            .iter()
            .map(|title| {
                let mut session = OxiApp::blank_session(*title);
                session.title = (*title).into();
                session.messages = vec![message(MsgRole::User, title, vec![])];
                session
            })
            .collect();
        rec.app().conv.workspaces.push(Workspace {
            root_path: dir.to_string_lossy().into_owned(),
            sessions,
            active: 0,
            sidebar_folded: folded,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: None,
            worktree: None,
        });
        rec.app().conv.workspaces.len() - 1
    };
    let blog = add(
        rec,
        base.join("blog"),
        &["Draft the release notes post", "Fix RSS dates"],
        true,
    );
    let api = add(
        rec,
        base.join("api-server"),
        &[
            "Add rate limiting",
            "Migrate to axum 0.8",
            "Profile the slow query",
        ],
        true,
    );
    // Same folder name as the demo project: both get their parent folder to tell them apart.
    let twin = add(
        rec,
        base.join("mirror").join(&name),
        &["Compare configs"],
        true,
    );
    {
        let app = rec.app();
        // api-server: one chat waiting for approval, one running; blog: a finished reply.
        let key = app.session_key(api, 0);
        // A real approval always waits inside a turn; idle run states are pruned.
        app.run_state_mut(key).begin_waiting_response();
        app.run_state_mut(key).pending_approval = Some(PendingApproval {
            name: "bash".into(),
            summary: "cargo test".into(),
            allow_prefix: None,
            elicitation: None,
        });
        let mut reply = message(MsgRole::Assistant, "", vec![]);
        reply.streaming = true;
        app.conv.workspaces[api].sessions[1].messages.push(reply);
        let key = app.session_key(blog, 1);
        app.run_state_mut(key).completion_unseen = true;
        let api_root = app.conv.workspaces[api].root_path.clone();
        app.conv.settings.pinned_projects = vec![api_root];
    }
    rec.harness.run_steps(6);
    rec.still("projects-initial");
    {
        let app = rec.app();
        println!(
            "SIDEBAR open={} mode_chats={} active={} activity={:?}",
            app.conv.sidebar.open,
            app.conv.sidebar.mode == super::state::SidebarMode::Chats,
            app.conv.active_workspace,
            app.sidebar_offscreen_activity()
        );
    }
    for label in ["Needs you · 2", "Running · 1"] {
        assert!(
            rec.harness.query_all_by_label(label).count() > 0,
            "visible: {label}"
        );
    }
    // Pinned and Projects have titles, like "Needs you" and "Running".
    for label in ["Pinned", "Projects"] {
        assert!(
            rec.harness.query_all_by_label(label).count() > 0,
            "section title: {label}"
        );
    }
    // The Projects options: how projects, work trees and chats sort.
    rec.harness.get_by_label("Projects").hover();
    rec.harness.run_steps(3);
    rec.harness.get_by_label("Projects options").click();
    rec.harness.run_steps(3);
    for label in ["Date created", "Last activity"] {
        assert!(
            rec.harness.query_all_by_label(label).count() > 0,
            "menu item: {label}"
        );
    }
    rec.still("projects-options-menu");
    rec.harness.get_by_label("Date created").click();
    rec.harness.run_steps(3);
    assert_eq!(
        rec.app().conv.settings.sidebar_sort,
        crate::settings::SidebarSort::DateCreated
    );
    assert_eq!(
        rec.harness.query_all_by_label("Last activity").count(),
        0,
        "picking closes the menu"
    );

    // The search field stands in for the toolbar: its button or the shortcut opens it,
    // Escape clears it and brings the toolbar back.
    assert_eq!(rec.harness.query_all_by_label("Search chats…").count(), 0);
    rec.harness.get_by_label("Search chats").click();
    rec.harness.run_steps(3);
    assert!(
        rec.app().conv.sidebar.search_open,
        "search button opens the field"
    );
    assert_eq!(
        rec.harness
            .query_all_by_label("More ways to start a chat")
            .count(),
        0
    );
    rec.harness.key_press(egui::Key::Escape);
    rec.harness.run_steps(3);
    assert!(
        !rec.app().conv.sidebar.search_open,
        "Escape closes the field"
    );
    rec.harness.key_press_modifiers(
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::E,
    );
    rec.harness.run_steps(3);
    assert!(
        rec.app().conv.sidebar.search_open,
        "the shortcut opens the field"
    );
    rec.harness.event(egui::Event::Text("api".into()));
    rec.harness.run_steps(3);
    assert_eq!(rec.app().conv.sidebar.search, "api", "the field has focus");
    rec.still("projects-search");
    rec.harness.key_press(egui::Key::Escape);
    rec.harness.run_steps(3);
    assert!(!rec.app().conv.sidebar.search_open);
    assert!(
        rec.app().conv.sidebar.search.is_empty(),
        "Escape clears the query"
    );
    rec.harness
        .get_by_label("More ways to start a chat")
        .click();
    rec.harness.run_steps(3);
    assert!(rec.harness.query_all_by_label("New general chat").count() > 0);
    rec.still("projects-new-chat-menu");
    rec.harness.key_press(egui::Key::Escape);
    rec.harness.run_steps(3);
    assert!(
        rec.harness
            .query_all_by_label(&format!("Project mirror/{name}"))
            .count()
            > 0,
        "same-named projects show their parent folder"
    );
    for width in [250.0, 320.0] {
        for scale in [1.0, 1.5] {
            rec.harness.set_pixels_per_point(scale);
            rec.app().conv.sidebar.width = width;
            rec.harness.run_steps(4);
            rec.still(&format!("projects-{width}-{scale}"));
        }
    }
    rec.harness.set_pixels_per_point(1.0);
    rec.app().conv.sidebar.width = 280.0;
    rec.harness.run_steps(3);
    crate::theme::apply_theme(&rec.harness.ctx, "light");
    rec.harness.run_steps(3);
    rec.still("projects-light");
    crate::theme::apply_theme(&rec.harness.ctx, "dark");
    rec.harness.run_steps(3);

    // Hovering a project shows its actions in place of the folded summary.
    rec.harness.get_by_label("Project api-server").hover();
    rec.harness.run_steps(3);
    rec.still("projects-hover");

    // Drag "blog" above the pinned api-server: it is pinned there.
    let from = rec.harness.get_by_label("Project blog").rect().center();
    let to = rec.harness.get_by_label("Project api-server").rect();
    let target = egui::pos2(to.center().x, to.top() + 3.0);
    rec.drag_to(from, target);
    rec.still("projects-dragging");
    // With a project pinned, a drag adds no hint: the rows stay where they were.
    assert_eq!(
        rec.harness
            .query_all_by_label("Pinned · Drop here to pin")
            .count(),
        0
    );
    rec.drop_at(target);
    let app = rec.app();
    let order: Vec<String> = app
        .sidebar_projects()
        .into_iter()
        .map(|wi| crate::theme::workspace_sidebar_label(&app.conv.workspaces[wi].root_path))
        .collect();
    println!("PROJECT ORDER after drag: {order:?}");
    assert_eq!(
        app.conv.settings.pinned_projects,
        [
            app.conv.workspaces[blog].root_path.clone(),
            app.conv.workspaces[api].root_path.clone()
        ],
        "blog pinned above api-server"
    );
    rec.still("projects-dropped");

    // Dragged back into Projects, it is unpinned; the sort places it.
    let from = rec.harness.get_by_label("Project blog").rect().center();
    let target = rec.harness.get_by_label("Projects").rect().center();
    rec.drag_to(from, target);
    rec.still("projects-unpinning");
    rec.drop_at(target);
    let app = rec.app();
    assert_eq!(
        app.conv.settings.pinned_projects,
        [app.conv.workspaces[api].root_path.clone()],
        "blog unpinned"
    );

    // Clicking a project opens it, which folds the one left behind.
    let first = 0;
    assert!(!rec.app().conv.workspaces[first].sidebar_folded);
    rec.harness.get_by_label("Project blog").click();
    rec.harness.run_steps(3);
    assert_eq!(
        rec.app().conv.active_workspace,
        blog,
        "clicking a project opens it"
    );
    // The row and its title label both carry the title.
    rec.harness
        .query_all_by_label("Draft the release notes post")
        .next()
        .unwrap()
        .click();
    rec.harness.run_steps(4);
    assert_eq!(rec.app().conv.active_workspace, blog);
    assert!(
        rec.app().conv.workspaces[first].sidebar_folded,
        "left project folds"
    );
    assert!(
        !rec.app().conv.workspaces[blog].sidebar_folded,
        "new project unfolds"
    );
    rec.still("projects-switched");

    // The chevron folds a project without opening it.
    let api_folded = rec.app().conv.workspaces[api].sidebar_folded;
    rec.harness.get_by_label("Project api-server").hover();
    rec.harness.run_steps(3);
    let fold_label = format!("{} api-server", if api_folded { "Unfold" } else { "Fold" });
    rec.harness.get_by_label(&fold_label).click();
    rec.harness.run_steps(3);
    assert_eq!(rec.app().conv.workspaces[api].sidebar_folded, !api_folded);
    assert_eq!(
        rec.app().conv.active_workspace,
        blog,
        "folding does not switch"
    );
    rec.still("projects-chevron-folded");
    // Clicking the open project folds or unfolds it, since there is nowhere to go.
    let blog_folded = rec.app().conv.workspaces[blog].sidebar_folded;
    rec.harness.get_by_label("Project blog").click();
    rec.harness.run_steps(3);
    assert_eq!(rec.app().conv.workspaces[blog].sidebar_folded, !blog_folded);
    rec.harness.get_by_label("Project blog").click();
    rec.harness.run_steps(3);

    // Many chats in the open project: scrolled past its row, a sticky copy stays on top.
    {
        let app = rec.app();
        for i in 1..=24 {
            let mut session = OxiApp::blank_session(format!("Note {i}"));
            session.messages = vec![message(MsgRole::User, "note", vec![])];
            app.conv.workspaces[blog].sessions.push(session);
        }
    }
    // The project lists five of them, so a short window is what scrolls its row away.
    rec.harness.set_size(egui::vec2(1100.0, 340.0));
    rec.harness.run_steps(3);
    assert!(
        rec.harness
            .query_all_by_label("Show 21 more chats…")
            .count()
            > 0,
        "the rest wait behind a link"
    );
    assert_eq!(
        rec.harness
            .query_all_by_label("Scroll to project blog")
            .count(),
        0,
        "no sticky row while the project row is on screen"
    );
    // In this short window the project row can start below the list, over the footer: scroll
    // from the first caption, which is always on screen.
    let over_sidebar = rec.harness.get_by_label("Pinned").rect().center();
    rec.harness.event(egui::Event::PointerMoved(over_sidebar));
    for _ in 0..6 {
        rec.harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        });
        rec.harness.step();
    }
    rec.harness.run_steps(4);
    rec.still("projects-sticky");
    assert!(
        rec.harness
            .query_all_by_label("Scroll to project blog")
            .count()
            > 0,
        "sticky project row while its chats scroll"
    );
    rec.harness.get_by_label("Scroll to project blog").click();
    rec.harness.run_steps(6);
    rec.still("projects-sticky-clicked");
    rec.harness.set_size(egui::vec2(1100.0, 720.0));
    rec.harness.run_steps(3);

    // Ctrl+1 opens the first project in the sidebar: the pinned api-server.
    rec.harness
        .key_press_modifiers(egui::Modifiers::CTRL, egui::Key::Num1);
    rec.harness.run_steps(4);
    assert_eq!(
        rec.app().conv.active_workspace,
        api,
        "Ctrl+1 opens api-server"
    );

    // Dropping a project onto an unfolded project's chats puts it after that project.
    let from = rec
        .harness
        .get_by_label(&format!("Project mirror/{name}"))
        .rect()
        .center();
    let target = rec
        .harness
        .query_all_by_label("Add rate limiting")
        .next()
        .unwrap()
        .rect()
        .center();
    rec.drag_to(from, target);
    rec.still("projects-drop-after-block");
    rec.drop_at(target);
    let app = rec.app();
    let pins = &app.conv.settings.pinned_projects;
    println!("PINS after block drop: {pins:?}");
    assert_eq!(
        pins.get(1),
        Some(&app.conv.workspaces[twin].root_path),
        "dropped right after api-server, inside Pinned"
    );

    // "Go to Project…" lists projects with their Ctrl+N shortcuts.
    rec.app().open_file_picker_with("%");
    rec.harness.run_steps(4);
    rec.still("projects-goto");
    rec.app().cancel_file_picker();
    rec.harness.run_steps(2);
}

/// Real sidebar rendering with linked checkouts, in the isolated gallery process.
/// Split view: two chats side by side, "Send to both", swapping focus by clicking the other
/// pane, and a general chat.
fn review_split_view(rec: &mut Recorder<'_>) {
    rec.harness.set_size(egui::vec2(1500.0, 900.0));
    rec.harness.run_steps(4);
    let chats = rec.app().active_workspace().sessions.len();
    println!("SPLIT chats in workspace: {chats}");
    {
        let app = rec.app();
        // The newest seeded chat next to the blank one `setup` opened.
        let partner = app.session_key(app.conv.active_workspace, 1);
        app.ensure_session_loaded(partner);
        app.open_split_with(partner);
    }
    rec.harness.run_steps(6);
    rec.still("split-view");
    rec.app().toggle_split_mirror();
    rec.harness.run_steps(3);
    rec.still("split-mirror");
    // "Send to both": one prompt lands in both chats.
    let count = |rec: &mut Recorder<'_>, key| {
        rec.app()
            .session_by_key(key)
            .messages
            .iter()
            .filter(|m| m.role == crate::model::MsgRole::User)
            .count()
    };
    let active = rec.app().active_session_key();
    let partner = rec.app().split_partner_key().unwrap();
    let before = (count(rec, active), count(rec, partner));
    rec.app().conv.composer.input = "Summarize the README".into();
    rec.app().send_message();
    rec.harness.run_steps(4);
    let after = (count(rec, active), count(rec, partner));
    println!("SPLIT mirror user messages {before:?} -> {after:?}");
    assert_eq!(
        after,
        (before.0 + 1, before.1 + 1),
        "the prompt went to both chats"
    );
    assert_eq!(rec.app().active_session_key(), active);
    assert!(rec.app().conv.composer.input.is_empty());
    rec.still("split-mirror-sent");
    for key in [active, partner] {
        if let Some(run) = rec.app().flow.sessions.get_mut(&key) {
            run.clear_agent();
            run.waiting_response = false;
        }
    }
    rec.harness.run_steps(3);
    // Click the unfocused (right) pane: it becomes the active chat, the left one the preview.
    let before = rec.app().active_session_key();
    let click = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    // On the transcript itself, not just the footer.
    let pos = egui::pos2(1150.0, 400.0);
    rec.harness.hover_at(pos);
    rec.harness.step();
    rec.harness.event(click(pos, true));
    rec.harness.step();
    rec.harness.event(click(pos, false));
    rec.harness.run_steps(6);
    let after = rec.app().active_session_key();
    println!("SPLIT focus {before:?} -> {after:?}");
    assert_ne!(before, after, "clicking the other pane focuses it");
    rec.still("split-focus-swapped");
    rec.harness.set_size(egui::vec2(900.0, 700.0));
    rec.harness.run_steps(4);
    rec.still("split-narrow");
    rec.harness.set_size(egui::vec2(1500.0, 900.0));
    rec.app().close_split();
    rec.app().new_general_chat();
    rec.harness.run_steps(6);
    println!(
        "SPLIT general root: {}",
        rec.app().active_workspace().root_path
    );
    rec.still("general-chat");
}

/// The assistant's row, its empty conversation, its schedules and a scheduled answer.
fn review_assistant(rec: &mut Recorder<'_>) {
    rec.harness.set_pixels_per_point(1.0);
    rec.harness.run_steps(4);
    rec.still("assistant-row");
    rec.harness.get_by_label("Assistant").click();
    rec.harness.run_steps(6);
    let wi = rec.app().conv.active_workspace;
    assert!(rec.app().is_assistant_workspace(wi));
    rec.still("assistant-empty");
    let root = rec.app().active_workspace().root_path.clone();
    let info = super::assistant::AssistantInfo::from_wire(
        super::remote::LOCAL_MACHINE,
        &serde_json::json!({"root": root, "schedules": [
            {"id": "a", "title": "Morning report", "prompt": "Summarize yesterday's work",
             "when": "Every day at 08:00", "cron": "0 8 * * *", "enabled": true,
             "next_run": 1_798_000_000, "last_run": null, "retry_at": 1_797_920_000},
            {"id": "b", "title": "Watch the release build and say when it is done",
             "prompt": "Check CI", "when": "Every 30 minutes", "cron": "*/30 * * * *",
             "enabled": false, "next_run": null, "last_run": 5},
            {"id": "c", "title": "Call the dentist", "prompt": "Remind me",
             "when": "Once", "cron": null, "enabled": false, "next_run": null, "last_run": 5}
        ], "memory": [
            {"id": "m1", "section": "profile", "key": "Language",
             "content": "Answer in Romanian; code and commits stay in English.", "source": "chat"},
            {"id": "m2", "section": "open_loop", "key": "Invoices",
             "content": "Ask on Friday whether last month's invoices were imported.",
             "source": "chat"},
            {"id": "m3", "section": "project", "key": "Release day",
             "content": "Releases go out on Tuesdays, after the preview build is green.",
             "source": "user"},
        ]}),
    );
    rec.app()
        .remote
        .assistants
        .insert(super::remote::LOCAL_MACHINE.into(), info.unwrap());
    let project = rec.project.to_string_lossy().into_owned();
    let app = rec.app();
    let parent = app.acp_session_key(app.active_session_key());
    let started = crate::settings::unix_now() - 260;
    let task = |id: &str, state: &str, title: &str, extra: serde_json::Value| {
        let mut row = serde_json::json!({
            "parent": parent, "parent_root": root, "work_root": project, "delivered": true,
            "status": {"task": id, "state": state, "provider": "codexacp", "model": "gpt-5",
                       "title": title, "chat": format!("/tmp/{id}.jsonl")},
        });
        let extra = extra.as_object().unwrap().clone();
        row.as_object_mut().unwrap().extend(extra);
        super::remote::DaemonDelegationRow::from_wire(super::remote::LOCAL_MACHINE, &row).unwrap()
    };
    app.remote.delegations = vec![
        task(
            "t1",
            "running",
            "Fix the login redirect",
            serde_json::json!({"activity": "Running cargo test", "started_at": started}),
        ),
        task(
            "t2",
            "running",
            "Update the pricing page copy and its translations",
            serde_json::json!({"needs_approval": true, "started_at": started}),
        ),
        task(
            "t3",
            "interrupted",
            "Import last month's invoices",
            serde_json::json!({"resumable": true}),
        ),
    ];
    let menu = "Assistant schedules and options";
    rec.harness.get_by_label(menu).click();
    rec.harness.run_steps(6);
    rec.still("assistant-schedules");
    rec.harness.key_press(egui::Key::Escape);
    rec.harness.run_steps(3);
    super::assistant::MemoryEditorState::open_for_review(&rec.harness.ctx, true);
    rec.harness.run_steps(4);
    rec.still("assistant-memory");
    super::assistant::MemoryEditorState::open_for_review(&rec.harness.ctx, false);
    rec.harness.run_steps(2);
    // The list above the composer belongs to daemon chats; nothing here connects to one.
    rec.app().conn.local_daemon = true;
    rec.harness.run_steps(6);
    rec.still("assistant-tasks");
    rec.app().conn.local_daemon = false;
    rec.app().remote.delegations.clear();
    let asked = crate::model::ChatMessage::user(
        "[Scheduled] Morning report\nThe user did not type this.\n\nSummarize yesterday's work",
        &[],
    );
    let mut answer = crate::model::ChatMessage::streaming_assistant(None);
    answer.blocks = vec![crate::model::AssistantBlock::Answer(
        "**oxi**: the assistant branch builds; two tests are left.\n\n**website**: nothing new."
            .into(),
    )];
    answer.finish_streaming();
    let app = rec.app();
    let key = app.active_session_key();
    app.session_mut_by_key(key).messages = vec![asked, answer];
    rec.harness.run_steps(6);
    rec.still("assistant-scheduled-answer");
}

fn review_worktree_sidebar(rec: &mut Recorder) {
    use super::state::Workspace;
    // Node click coordinates are physical pixels; interact at 1x, then review scaling below.
    rec.harness.set_pixels_per_point(1.0);
    let root = rec.project.to_string_lossy().into_owned();
    let worktree_action = format!(
        "New work tree for {}",
        crate::theme::workspace_short_label(&root)
    );
    // Its hover actions show while the pointer is over the project row.
    let project_row = format!("Project {}", crate::theme::workspace_short_label(&root));
    // Exercise the daily list and full history using the actual rendered sidebar.
    for (title, pinned, archived, today) in [
        ("Pinned sidebar example", true, false, false),
        ("Today sidebar example", false, false, true),
        ("Hidden history example", false, false, false),
        ("Archived history example", false, true, true),
    ] {
        let mut session = OxiApp::blank_session(title);
        session.title = title.into();
        session.messages = vec![message(MsgRole::User, title, vec![])];
        crate::session_store::save_session_messages(&root, &mut session).unwrap();
        if !today {
            assert!(
                std::process::Command::new("touch")
                    .args([
                        "-t",
                        "202601010900",
                        session.session_file.as_deref().unwrap()
                    ])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        session.modified = std::fs::metadata(session.session_file.as_deref().unwrap())
            .unwrap()
            .modified()
            .unwrap();
        let ws = &mut rec.app().conv.workspaces[0];
        if pinned {
            ws.pinned.push(session.session_file.clone().unwrap());
        }
        if archived {
            ws.archived.push(session.session_file.clone().unwrap());
        }
        ws.sessions.push(session);
    }
    rec.harness.run_steps(4);
    // The seeded chats fill the five rows: the oldest chat waits behind the "Show N more…"
    // link, and archived ones show only in History.
    for title in ["Pinned sidebar example", "Today sidebar example"] {
        assert!(
            rec.harness.query_all_by_label(title).count() > 0,
            "visible: {title}"
        );
    }
    for title in ["Hidden history example", "Archived history example"] {
        assert_eq!(
            rec.harness.query_all_by_label(title).count(),
            0,
            "hidden: {title}"
        );
    }
    rec.still("sidebar-daily");
    rec.harness.get_by_label("History").click();
    rec.harness.run_steps(3);
    assert!(rec.app().conv.sidebar.history);
    assert!(
        rec.harness
            .query_all_by_label("Hidden history example")
            .count()
            > 0
    );
    assert!(
        rec.harness
            .query_all_by_label("Archived history example")
            .count()
            > 0
    );
    rec.still("sidebar-history");
    rec.app().conv.sidebar.history_days = Some(1);
    rec.harness.run_steps(3);
    assert_eq!(
        rec.harness
            .query_all_by_label("Hidden history example")
            .count(),
        0
    );
    rec.app().conv.sidebar.history_days = None;
    rec.harness.get_by_label("Back to recent chats").click();
    rec.app().conv.sidebar.search = "hidden history".into();
    rec.harness.run_steps(4);
    assert!(
        rec.harness
            .query_all_by_label("Hidden history example")
            .count()
            > 0
    );
    rec.still("sidebar-history-search");
    rec.app().conv.sidebar.search.clear();

    let hidden_si = rec.app().conv.workspaces[0]
        .sessions
        .iter()
        .position(|session| session.title == "Hidden history example")
        .unwrap();
    let hidden_key = rec.app().session_key(0, hidden_si);
    rec.app()
        .flow
        .sessions
        .entry(hidden_key)
        .or_default()
        .completion_unseen = true;
    rec.harness.run_steps(3);
    assert!(
        rec.harness
            .query_all_by_label("Hidden history example")
            .count()
            > 0
    );
    rec.app()
        .flow
        .sessions
        .get_mut(&hidden_key)
        .unwrap()
        .completion_unseen = false;
    let mut streaming = message(MsgRole::Assistant, "Working", vec![]);
    streaming.streaming = true;
    rec.app().conv.workspaces[0].sessions[hidden_si]
        .messages
        .push(streaming);
    rec.harness.run_steps(3);
    assert!(
        rec.harness
            .query_all_by_label("Hidden history example")
            .count()
            > 0
    );
    rec.app().conv.workspaces[0].sessions[hidden_si]
        .messages
        .pop();
    rec.app().select_session_in_workspace(0, hidden_si);
    rec.harness.run_steps(3);
    assert!(
        rec.harness
            .query_all_by_label("Hidden history example")
            .count()
            > 0
    );
    let recent_si = rec.app().conv.workspaces[0]
        .sessions
        .iter()
        .position(|session| session.title == "New chat")
        .unwrap();
    rec.app().select_session_in_workspace(0, recent_si);

    for branch in [
        "oxi/fix-sidebar",
        "oxi/a-long-feature-branch-name-for-truncation",
    ] {
        rec.app().conv.workspaces.push(Workspace {
            root_path: format!("{root}-{branch}"),
            sessions: Vec::new(),
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: None,
            worktree: Some(crate::git::worktree::WorktreeInfo {
                branch: branch.into(),
                main_root: root.clone().into(),
                main_branch: "dev".into(),
            }),
        });
    }
    rec.harness.run_steps(4);
    // Work trees list whether or not they have chats yet.
    assert!(
        rec.harness
            .query_all_by_label("Work tree oxi/fix-sidebar")
            .count()
            > 0
    );
    rec.still("worktrees-listed");
    {
        rec.harness.get_by_label_contains("Hide sidebar").click();
        rec.harness.run_steps(3);
        assert!(!rec.app().conv.sidebar.open);
        rec.still("titlebar-sidebar-hidden");
        rec.harness.get_by_label_contains("Show sidebar").click();
        rec.harness.run_steps(3);
        assert!(rec.app().conv.sidebar.open);
        // Hiding Files must preserve that view when it is shown again.
        rec.app().conv.sidebar.mode = super::state::SidebarMode::Explorer;
        rec.harness.run_steps(3);
        rec.harness.get_by_label_contains("Hide sidebar").click();
        rec.harness.run_steps(3);
        assert!(!rec.app().conv.sidebar.open);
        rec.harness.get_by_label_contains("Show sidebar").click();
        rec.harness.run_steps(3);
        assert!(rec.app().conv.sidebar.mode == super::state::SidebarMode::Explorer);
        rec.app().conv.sidebar.mode = super::state::SidebarMode::Chats;
    }
    for scale in [1.0, 1.25, 1.5] {
        rec.harness.set_pixels_per_point(scale);
        for width in [180.0, 250.0] {
            rec.app().conv.sidebar.width = width;
            rec.app().conv.workspaces[0].sidebar_folded = false;
            rec.harness.run_steps(4);
            rec.still(&format!("worktrees-{width}-{scale}"));
            rec.app().conv.workspaces[0].sidebar_folded = true;
            rec.harness.run_steps(3);
            assert_eq!(
                rec.harness
                    .query_all_by_label("Pinned sidebar example")
                    .count(),
                0
            );
            assert_eq!(rec.harness.query_all_by_label("oxi/fix-sidebar").count(), 0);
            rec.still(&format!("worktrees-folded-{width}-{scale}"));
        }
    }
    rec.harness.set_pixels_per_point(1.0);
    rec.app().conv.sidebar.width = 250.0;
    let before = rec.app().conv.workspaces.len();
    rec.harness.run_steps(3);
    rec.harness.get_by_label(&project_row).hover();
    rec.harness.run_steps(2);
    rec.harness.get_by_label(&worktree_action).click();
    rec.harness.run_steps(3);
    let deadline = Instant::now() + Duration::from_secs(10);
    while rec.app().conv.workspaces.len() == before && Instant::now() < deadline {
        rec.harness.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(rec.app().conv.workspaces.len(), before + 1);
    assert!(rec.app().active_workspace().worktree.is_some());
    assert!(!rec.app().conv.workspaces[0].sidebar_folded);
    rec.harness.run_steps(4);
    assert_eq!(
        rec.app().active_workspace().sessions.len(),
        1,
        "one fresh chat per worktree"
    );
    assert_eq!(rec.app().active_session().title, "New chat");
    assert!(rec.app().conv.composer.notice.is_none());
    rec.still("worktree-created");

    // Right-click targets the checkout under the pointer, even with another one active.
    let project_label = format!("Project {}", crate::theme::workspace_short_label(&root));
    rec.harness.get_by_label(&project_label).click_secondary();
    rec.harness.run_steps(3);
    assert!(
        rec.harness
            .query_by_label("New chat in a work tree")
            .is_some()
    );
    assert!(rec.harness.query_by_label("Remove work tree…").is_none());
    rec.still("sidebar-project-context-menu");
    let project_chats = rec.app().conv.workspaces[0].sessions.len();
    rec.harness.get_by_label("New chat here").click();
    rec.harness.run_steps(3);
    assert_eq!(rec.app().conv.active_workspace, 0);
    assert_eq!(
        rec.app().conv.workspaces[0].sessions.len(),
        project_chats + 1
    );
    assert_eq!(rec.app().conv.workspaces[before].sessions.len(), 1);
    let main_branch = rec.app().conv.workspaces[before]
        .worktree
        .as_ref()
        .unwrap()
        .main_branch
        .clone();
    let checkout_label = format!("Checkout {main_branch}");
    rec.harness.get_by_label(&checkout_label).click_secondary();
    rec.harness.run_steps(3);
    assert!(rec.harness.query_by_label("New chat here").is_some());
    assert!(rec.harness.query_by_label("Remove from sidebar…").is_none());
    assert!(
        rec.harness
            .query_by_label("New chat in a work tree")
            .is_none()
    );
    rec.still("sidebar-checkout-context-menu");
    rec.harness.key_press(egui::Key::Escape);
    rec.harness.run_steps(3);
    rec.app().select_workspace(before);
    rec.harness.run_steps(3);
    let tree_label = format!(
        "Work tree {}",
        rec.app()
            .active_workspace()
            .worktree
            .as_ref()
            .unwrap()
            .branch
    );
    rec.harness.get_by_label(&tree_label).click_secondary();
    rec.harness.run_steps(3);
    assert!(rec.harness.query_by_label("Remove work tree…").is_some());
    assert!(
        rec.harness
            .query_by_label("New chat in a work tree")
            .is_none()
    );
    assert!(rec.harness.query_by_label("Remove from sidebar…").is_some());
    rec.still("sidebar-worktree-context-menu");
    rec.harness.key_press(egui::Key::Escape);
    rec.harness.run_steps(3);
    rec.app().conv.workspaces[before].sessions[0].title = "Context menu target chat".into();
    rec.harness.run_steps(3);
    rec.harness
        .query_all_by_label("Context menu target chat")
        .next()
        .unwrap()
        .click_secondary();
    rec.harness.run_steps(3);
    assert!(rec.harness.query_by_label("Rename chat").is_some());
    assert!(rec.harness.query_by_label("Remove work tree…").is_none());
    assert!(
        rec.harness
            .query_by_label("Import agent session…")
            .is_none()
    );
    rec.still("sidebar-chat-context-menu");
    rec.harness.key_press(egui::Key::Escape);
    rec.harness.run_steps(3);
    // Folding preserves the selected worktree while hiding inactive checkouts.
    let branch = rec
        .app()
        .active_workspace()
        .worktree
        .as_ref()
        .unwrap()
        .branch
        .clone();
    rec.app().conv.workspaces[0].sidebar_folded = true;
    rec.harness.run_steps(3);
    assert!(
        rec.harness
            .query_all_by_label(&branch)
            .any(|node| node.rect().center().x < 250.0)
    );
    assert_eq!(
        rec.harness
            .query_all_by_label("Pinned sidebar example")
            .count(),
        0
    );
    assert_eq!(rec.harness.query_all_by_label("oxi/fix-sidebar").count(), 0);
    let mut running_session = OxiApp::blank_session("Running in folded worktree");
    let mut streaming = message(MsgRole::Assistant, "Working", vec![]);
    streaming.streaming = true;
    running_session.messages.push(streaming);
    rec.app().conv.workspaces[1].sessions.push(running_session);
    rec.harness.run_steps(3);
    // A folded project's running chat moves to the Running section, its work tree row stays
    // hidden.
    assert_eq!(rec.harness.query_all_by_label("oxi/fix-sidebar").count(), 0);
    assert!(
        rec.harness
            .query_all_by_label_contains("Running in folded worktree")
            .count()
            > 0
    );
    rec.still("worktrees-active-folded");
    // A single click still creates directly while the project is folded.
    let before = rec.app().conv.workspaces.len();
    rec.harness.get_by_label(&project_row).hover();
    rec.harness.run_steps(2);
    rec.harness.get_by_label(&worktree_action).click();
    let deadline = Instant::now() + Duration::from_secs(10);
    while rec.app().conv.workspaces.len() == before && Instant::now() < deadline {
        rec.harness.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(rec.app().conv.workspaces.len(), before + 1);
    assert!(!rec.app().conv.workspaces[0].sidebar_folded);
    rec.harness.run_steps(3);
    rec.still("worktree-create-from-linked-checkout");
}

/// Keyboard chat switching: `#` in Goto Anything (Cmd+Shift+O) and Ctrl+Tab, driven with real
/// key events while the composer has focus.
fn review_chat_navigation(rec: &mut Recorder<'_>) {
    use egui::{Key, Modifiers};
    let active = |rec: &mut Recorder<'_>| {
        let app = rec.app();
        (
            app.conv.active_workspace,
            app.conv.workspaces[app.conv.active_workspace].active,
        )
    };
    rec.app().conv.composer.focus_next_frame = true;
    rec.harness.run_steps(3);
    let start = active(rec);
    let titles: Vec<String> = rec.app().conv.workspaces[start.0]
        .sessions
        .iter()
        .map(|session| session.title.clone())
        .collect();
    assert!(titles.len() >= 3, "the demo seeds several chats");

    rec.harness
        .key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::O);
    rec.harness.run_steps(3);
    assert!(
        rec.app().conv.editor.file_picker_open,
        "Cmd+Shift+O opens the chat switcher"
    );
    assert_eq!(rec.app().conv.editor.file_picker_query, "#");
    rec.still("chat-switcher");
    rec.harness.key_press(Key::Enter);
    rec.harness.run_steps(3);
    assert!(!rec.app().conv.editor.file_picker_open);
    let switched = active(rec);
    assert_ne!(
        switched, start,
        "Enter on an empty query goes to the previous chat"
    );

    rec.app().conv.composer.focus_next_frame = true;
    rec.harness.run_steps(2);
    let draft_before = rec.app().conv.composer.input.clone();
    rec.harness.key_press_modifiers(Modifiers::CTRL, Key::Tab);
    rec.harness.run_steps(3);
    let next = active(rec);
    assert_ne!(next, switched, "Ctrl+Tab moves to another chat");
    rec.harness
        .key_press_modifiers(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab);
    rec.harness.run_steps(3);
    assert_eq!(active(rec), switched, "Ctrl+Shift+Tab comes back");
    assert_eq!(
        rec.app().conv.composer.input,
        draft_before,
        "the composer never receives the Tab"
    );

    // Typing narrows the list by title.
    let wanted = titles
        .iter()
        .find(|title| title.to_ascii_lowercase().contains("csv"))
        .expect("a CSV chat in the demo")
        .clone();
    rec.harness
        .key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::O);
    rec.harness.run_steps(2);
    rec.app().conv.editor.file_picker_query = "#csv".into();
    rec.harness.run_steps(3);
    rec.still("chat-switcher-query");
    rec.harness.key_press(Key::Enter);
    rec.harness.run_steps(3);
    let (wi, si) = active(rec);
    assert_eq!(rec.app().conv.workspaces[wi].sessions[si].title, wanted);

    // Hot exit: an unsent draft reaches disk once typing pauses.
    rec.app().conv.composer.input = "An unsent idea about the CSV export".into();
    rec.harness.run_steps(2);
    let drafts = crate::app_dirs::data_dir().join("drafts.json");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let saved = loop {
        rec.harness.step();
        let saved = std::fs::read_to_string(&drafts).unwrap_or_default();
        if saved.contains("An unsent idea") || std::time::Instant::now() > deadline {
            break saved;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert!(saved.contains("An unsent idea"), "draft not saved: {saved}");

    // Cmd+F: type, step through matches with Enter, close with Escape.
    {
        let app = rec.app();
        app.conv.composer.input.clear();
        app.active_session_mut().messages = heavy_transcript(60);
        app.conv.transcript.scroll_to_bottom_once = true;
    }
    rec.harness.run_steps(6);
    let on_screen = |rec: &Recorder<'_>, text: &str| {
        rec.harness
            .query_all_by_label_contains(text)
            .any(|node| (0.0..SIZE.y * SCALE).contains(&node.rect().center().y))
    };
    assert!(
        !on_screen(rec, "Question 1:"),
        "the first turns start off screen"
    );
    rec.harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    rec.harness.run_steps(3);
    assert!(
        rec.app().conv.transcript.find.is_some(),
        "Cmd+F opens chat find"
    );
    rec.harness.event(egui::Event::Text("Question 1".into()));
    rec.harness.run_steps(6);
    assert!(
        on_screen(rec, "Question 1:"),
        "typing reveals the first match"
    );
    rec.still("chat-find");
    rec.harness.key_press(Key::Enter);
    rec.harness.run_steps(6);
    assert_eq!(rec.app().conv.transcript.find.as_ref().unwrap().current, 1);
    assert!(
        on_screen(rec, "Question 10:"),
        "Enter moves to the next match"
    );
    rec.still("chat-find-next");
    rec.harness.key_press(Key::Escape);
    rec.harness.run_steps(3);
    assert!(
        rec.app().conv.transcript.find.is_none(),
        "Escape closes chat find"
    );

    // Distraction Free: Sublime's binding hides the panels and brings back the same ones.
    let (mods, key) = if cfg!(target_os = "macos") {
        (
            Modifiers::COMMAND | Modifiers::SHIFT | Modifiers::CTRL,
            Key::F,
        )
    } else {
        (Modifiers::SHIFT, Key::F11)
    };
    assert!(rec.app().conv.sidebar.open);
    rec.harness.key_press_modifiers(mods, key);
    rec.harness.run_steps(4);
    assert!(
        rec.app().distraction_free(),
        "the shortcut enters Distraction Free"
    );
    assert!(!rec.app().conv.sidebar.open);
    rec.still("distraction-free");
    rec.harness.key_press_modifiers(mods, key);
    rec.harness.run_steps(4);
    assert!(!rec.app().distraction_free());
    assert!(rec.app().conv.sidebar.open, "the sidebar comes back");

    // In the editor, Ctrl+Tab walks the open files instead of leaving for another chat.
    let chat_before = active(rec);
    let project = rec.project.clone();
    {
        let app = rec.app();
        app.open_editor_file(std::fs::canonicalize(project.join("stats.py")).unwrap());
        app.open_editor_file(std::fs::canonicalize(project.join("test_stats.py")).unwrap());
    }
    rec.harness.run_steps(3);
    let tab_before = rec.app().conv.editor.active;
    rec.harness.key_press_modifiers(Modifiers::CTRL, Key::Tab);
    rec.harness.run_steps(3);
    assert_ne!(
        rec.app().conv.editor.active,
        tab_before,
        "Ctrl+Tab switches file"
    );
    assert!(rec.app().conv.editor.active_document().is_some());
    assert_eq!(active(rec), chat_before, "the chat stays the same");
    println!("CHAT NAV ok");
}

/// Composer pickers fed by an ACP agent's config options, their searchable lists, and a user
/// turn with many images.
fn review_composer_pickers(rec: &mut Recorder<'_>) {
    use crate::model::{ChatMessage, MsgRole, UserAttachment};
    let select = |id: &str, name: &str, category: &str, current: &str, values: &[(&str, &str)]| {
        serde_json::json!({
            "id": id, "name": name, "category": category, "type": "select",
            "currentValue": current,
            "options": values.iter().map(|(v, n)| serde_json::json!({"value": v, "name": n, "description": format!("{n} description")})).collect::<Vec<_>>(),
        })
    };
    let options = serde_json::json!([
        select("mode", "Mode", "mode", "auto", &[("default", "Manual"), ("acceptEdits", "Accept edits"), ("plan", "Plan"), ("auto", "Auto"), ("bypassPermissions", "Bypass permissions")]),
        select("model", "Model", "model", "opus", &[("default", "Default (recommended)"), ("opus", "Opus 5.5"), ("sonnet", "Sonnet 5.5"), ("fable", "Fable 5.1"), ("haiku", "Haiku 4.5"), ("sonnet5", "Sonnet 5"), ("opus5", "Opus 5"), ("fable5", "Fable 5"), ("opus48", "Opus 4.8"), ("opus47", "Opus 4.7"), ("opus46", "Opus 4.6"), ("sonnet46", "Sonnet 4.6")]),
        select("effort", "Effort", "thought_level", "high", &[("default", "Default"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Xhigh"), ("max", "Max")]),
        {"id": "fast", "name": "Fast mode", "category": "model_config", "type": "boolean", "currentValue": false, "description": "Faster responses on supported models"},
    ]);
    {
        let app = rec.app();
        app.set_active_session_provider(LlmProviderKind::ClaudeCodeAcp);
        let key = app.active_session_key();
        let session_key = app.acp_session_key(key);
        let command = app.conv.settings.active_config().effective_acp_command();
        crate::agent::acp::config_options::publish(&session_key, &command, &options);
    }
    rec.harness.run_steps(4);
    for scale in [1.0, 1.25, 2.0] {
        rec.harness.set_pixels_per_point(scale);
        // Apply the DPI/zoom event before testing window resize frames. egui rescales
        // the previous viewport when the zoom changes, before consuming the next size.
        rec.harness.run_steps(4);
        let mut previous_count = usize::MAX;
        for width in (430..=1240).rev().step_by(13) {
            rec.harness.set_size(egui::vec2(width as f32, 680.0));
            rec.harness.step();
            let send = rec.label_center("Send message").expect("send button");
            let context = rec
                .label_center("Context usage")
                .expect("context usage ring");
            assert!(
                context.y > send.y,
                "{width} {scale}: context usage lives in the status bar, below the composer"
            );
            let controls: Vec<_> = rec
                .harness
                .query_all_by_role(egui::accesskit::Role::ComboBox)
                .map(|node| node.rect())
                // The server picker in the status bar is a combo box too.
                .filter(|rect| rect.center().y / scale < context.y - 12.0)
                .collect();
            assert!(!controls.is_empty(), "provider must remain visible");
            assert!(
                controls.len() <= previous_count,
                "a hidden selector reappeared while narrowing the composer"
            );
            previous_count = controls.len();
            for rect in controls {
                if rect.right() / scale > width as f32
                    && let Some(dir) = &rec.stills
                {
                    rec.harness
                        .render()
                        .unwrap()
                        .save(dir.join("picker-overflow.png"))
                        .unwrap();
                }
                assert!(
                    (rect.center().y / scale - send.y).abs() < 0.5,
                    "{width} {scale}: selector wrapped"
                );
                assert!(
                    rect.right() / scale <= width as f32,
                    "{width} {scale}: selector overflowed: {rect:?}, dpi {}",
                    rec.harness.ctx.pixels_per_point()
                );
            }
        }
    }
    rec.harness.set_pixels_per_point(SCALE);
    for width in [1240.0, 1000.0, 800.0, 600.0, 480.0, 430.0] {
        rec.harness.set_size(egui::vec2(width, 680.0));
        rec.harness.run_steps(2);
        rec.still(&format!("pickers-responsive-{width}"));
    }
    rec.harness.set_size(SIZE);
    rec.harness.run_steps(3);
    rec.still("pickers-row");
    rec.harness.set_size(egui::vec2(1000.0, 620.0));
    rec.harness.run_steps(4);
    rec.still("pickers-row-narrow");
    rec.harness.set_size(SIZE);
    rec.harness.run_steps(2);
    let model_popup = egui::Id::new(("model_picker", "composer_model")).with("popup");
    for (name, id) in [
        ("mode", crate::ui::select_menu::popup_id("permission")),
        ("model", model_popup),
        ("effort", crate::ui::select_menu::popup_id("effort")),
    ] {
        egui::Popup::open_id(&rec.harness.ctx, id);
        rec.harness.run_steps(3);
        rec.still(&format!("pickers-{name}-open"));
        egui::Popup::close_id(&rec.harness.ctx, id);
        rec.harness.run_steps(2);
    }
    // Star two models, then the Favorites tab.
    rec.app().conv.settings.favorite_models =
        vec!["claudecodeacp/sonnet".into(), "claudecodeacp/fable".into()];
    egui::Popup::open_id(&rec.harness.ctx, model_popup);
    rec.harness.run_steps(2);
    // Shift+Tab back through the rail to Favorites.
    for _ in 0..8 {
        if rec
            .label_center("Star a model to keep it here, across providers.")
            .is_some()
            || rec.label_center("Sonnet 5.5").is_some() && rec.label_center("Opus 5.5").is_none()
        {
            break;
        }
        rec.harness.event(egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        });
        rec.harness.run_steps(1);
    }
    rec.harness.run_steps(2);
    rec.still("pickers-model-tab");
    egui::Popup::close_id(&rec.harness.ctx, model_popup);
    rec.harness.run_steps(2);
    egui::Popup::open_id(&rec.harness.ctx, model_popup);
    rec.harness.run_steps(2);
    for c in "son".chars() {
        rec.harness.event(egui::Event::Text(c.to_string()));
        rec.harness.run_steps(1);
    }
    rec.harness.run_steps(2);
    rec.still("pickers-model-search");
    egui::Popup::close_id(&rec.harness.ctx, model_popup);
    // Plan and Evidence on: both show as labelled chips.
    {
        let app = rec.app();
        let key = app.active_session_key();
        app.run_state_mut(key).plan_mode = true;
        app.run_state_mut(key).evidence_mode.toggle();
    }
    rec.harness.run_steps(3);
    rec.still("pickers-modes-on");
    {
        let app = rec.app();
        let key = app.active_session_key();
        app.run_state_mut(key).plan_mode = false;
        app.run_state_mut(key).evidence_mode.toggle();
    }
    // oxi's own agent: permission levels come from the approval settings.
    rec.app()
        .set_active_session_provider(LlmProviderKind::OpenRouter);
    rec.harness.run_steps(3);
    egui::Popup::open_id(
        &rec.harness.ctx,
        crate::ui::select_menu::popup_id("permission"),
    );
    rec.harness.run_steps(3);
    rec.still("pickers-oxi-permissions");
    egui::Popup::close_id(
        &rec.harness.ctx,
        crate::ui::select_menu::popup_id("permission"),
    );
    rec.app()
        .set_active_session_provider(LlmProviderKind::ClaudeCodeAcp);
    rec.harness.run_steps(2);

    let png = |w: u32, h: u32, shade: u8| {
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([shade, (x * 255 / w) as u8, (y * 255 / h) as u8, 255])
        });
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    };
    let attachments = (0..14)
        .map(|i| UserAttachment::Image {
            mime: "image/png".into(),
            data: png(if i % 3 == 0 { 1600 } else { 900 }, 700, (i * 17) as u8),
        })
        .collect();
    {
        let app = rec.app();
        let key = app.active_session_key();
        let session = app.session_mut_by_key(key);
        session.messages.push(ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            text: "Here are all the screenshots".into(),
            is_summary: false,
            attachments,
            blocks: Vec::new(),
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        });
        app.conv.composer.pending_images = (0..12)
            .map(|i| ("image/png".to_string(), png(800, 600, (i * 20) as u8)))
            .collect();
    }
    rec.harness.run_steps(6);
    rec.still("chat-many-images");
}

/// Compare the actual app's GPU pixels on the input frame and the following idle frame.
/// Run with OXI_COMPOSER_REVIEW=1 OXI_GALLERY=/tmp/oxi-composer cargo test
/// --locked --bin oxi render_gallery -- --ignored --nocapture.
fn review_composer_typing(rec: &mut Recorder<'_>) {
    let input_id = egui::Id::new("composer_input");
    for theme in ["dark", "light"] {
        rec.app().conv.settings.theme_id = theme.into();
        crate::theme::apply_theme(&rec.harness.ctx, theme);
        rec.harness
            .ctx
            .all_styles_mut(|s| s.visuals.text_cursor.blink = false);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            rec.app().conv.composer.input.clear();
            rec.harness.set_pixels_per_point(scale);
            rec.harness.ctx.memory_mut(|m| m.request_focus(input_id));
            rec.harness.run_steps(4);
            for (i, ch) in "hello ăîșț\n世界".chars().enumerate() {
                if ch == '\n' {
                    rec.harness.input_mut().modifiers = egui::Modifiers::SHIFT;
                    rec.harness.event(Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::SHIFT,
                    });
                } else {
                    rec.harness.event(Event::Text(ch.to_string()));
                }
                rec.harness.step();
                rec.harness.input_mut().modifiers = egui::Modifiers::NONE;
                let input = &rec.harness.state().conv.composer.input;
                let text = rec
                    .harness
                    .output()
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.job.text == *input => Some(t),
                        _ => None,
                    })
                    .expect("composer text shape");
                let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                let typed = rec.harness.render().unwrap();
                rec.harness.step();
                let idle = rec.harness.render().unwrap();
                let x = (rect.left() * scale).ceil() as u32;
                let y = (rect.top() * scale).ceil() as u32;
                let w = (rect.width() * scale).floor() as u32;
                let h = (rect.height() * scale).floor() as u32;
                let typed = image::imageops::crop_imm(&typed, x, y, w, h).to_image();
                let idle = image::imageops::crop_imm(&idle, x, y, w, h).to_image();
                let changed = typed
                    .pixels()
                    .zip(idle.pixels())
                    .filter(|(a, b)| a != b)
                    .count();
                if let Some(dir) = &rec.stills {
                    typed
                        .save(dir.join(format!("composer-{theme}-{scale}-{i}-typed.png")))
                        .unwrap();
                    idle.save(dir.join(format!("composer-{theme}-{scale}-{i}-idle.png")))
                        .unwrap();
                }
                assert_eq!(
                    changed, 0,
                    "{theme}, scale {scale}, character {ch:?}: composer text changes brightness after input"
                );
            }
            // Deleting the final character must preserve the single-line field's anchor
            // on the input frame itself, not only after an extra idle frame.
            rec.app().conv.composer.input = "x".into();
            rec.harness.run_steps(4);
            let before = rec.harness.ctx.read_response(input_id).unwrap().rect;
            let height = rec.app().conv.composer.measured_full_h;
            rec.harness.event(Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            rec.harness.step();
            assert!(rec.app().conv.composer.input.is_empty());
            let deleted = rec.harness.ctx.read_response(input_id).unwrap().rect;
            assert_eq!(
                deleted, before,
                "{theme} {scale}: final deletion moves the composer"
            );
            assert_eq!(rec.app().conv.composer.measured_full_h, height);
            let placeholder = rec
                .harness
                .output()
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t)
                        if t.galley.job.text == "Ask anything, @ to mention, / for actions" =>
                    {
                        Some(t)
                    }
                    _ => None,
                })
                .expect("empty composer placeholder");
            assert!(
                placeholder
                    .galley
                    .job
                    .sections
                    .iter()
                    .all(|s| s.format.color == crate::theme::c_text_faint()),
                "{theme} {scale}: placeholder uses the normal text color"
            );
            rec.still(&format!("composer-{theme}-{scale}-last-deleted"));
            rec.harness.event(Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            rec.harness.step();
            assert_eq!(
                rec.harness.ctx.read_response(input_id).unwrap().rect,
                deleted,
                "{theme} {scale}: empty composer moves on the next frame"
            );
            println!("COMPOSER GPU stable: {theme}, scale {scale}");
        }
    }
}

/// A remote workspace against a real host: `OXI_REMOTE_REVIEW=ssh://host/path` (the host runs
/// `oxi server`). Lists its chats, runs two agent turns there and deletes the chat again.
fn review_remote_workspace(rec: &mut Recorder<'_>, root: &str) {
    let wait_for =
        |rec: &mut Recorder<'_>, what: &str, secs: u64, done: &dyn Fn(&mut OxiApp) -> bool| {
            let started = Instant::now();
            while !done(rec.app()) {
                assert!(
                    started.elapsed() < Duration::from_secs(secs),
                    "timed out waiting for {what}"
                );
                rec.harness.step();
                std::thread::sleep(Duration::from_millis(30));
            }
            println!("REMOTE {what} after {:?}", started.elapsed());
        };
    rec.harness.set_size(egui::vec2(1400.0, 860.0));
    rec.app().open_remote_dialog();
    rec.harness.run_steps(3);
    rec.still("remote-dialog");
    rec.app().remote.dialog = None;
    rec.app().open_workspace_path(root.to_string());
    let host = crate::remote::host_of(root).unwrap().to_string();
    rec.harness.run_steps(2);
    rec.still("remote-connecting");
    let started = Instant::now();
    while rec.app().remote.state(&host) != Some(crate::remote::client::ConnState::Connected) {
        let state = rec.app().remote.state(&host);
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "no connection: {state:?}"
        );
        rec.harness.step();
        std::thread::sleep(Duration::from_millis(30));
    }
    rec.harness.run_steps(20);
    let chats = rec.app().active_workspace().sessions.len();
    println!("REMOTE chats listed: {chats}");
    let wi = rec.app().conv.active_workspace;
    assert!(rec.app().workspace_on_active_server(wi));
    rec.still("remote-listed");

    // File panels can be verified even while the host's agent quota is exhausted.
    if std::env::var_os("OXI_REMOTE_PANELS_ONLY").is_some() {
        review_remote_panels(rec, root);
        return;
    }

    let provider = std::env::var("OXI_REMOTE_REVIEW_PROVIDER")
        .map(|slug| serde_json::from_value::<LlmProviderKind>(json!(slug)).expect("provider slug"))
        .unwrap_or(LlmProviderKind::ClaudeCodeAcp);
    rec.app().new_chat();
    rec.app().set_active_session_provider(provider);
    rec.app().conv.composer.input = "Reply with exactly the word pong and nothing else.".into();
    rec.app().send_message();
    rec.harness.run_steps(2);
    rec.still("remote-turn-running");
    let key = rec.app().active_session_key();
    wait_for(rec, "turn", 180, &|app| {
        !app.run_state(key).is_some_and(|r| r.waiting_response)
    });
    rec.harness.run_steps(20);
    rec.still("remote-turn-done");
    let app = rec.app();
    let session = app.session_by_key(key);
    let answer = crate::model::last_answer(&session.messages)
        .unwrap_or("")
        .to_string();
    println!(
        "REMOTE file {:?} answer {answer:?} error {:?}",
        session.session_file,
        app.run_state(key).and_then(|r| r.stream_error.clone())
    );
    assert!(
        session
            .session_file
            .as_deref()
            .is_some_and(crate::remote::is_remote)
    );
    assert!(answer.to_lowercase().contains("pong"), "answer: {answer}");

    // A follow-up uses the same chat: the transcripts agree, so no history goes along.
    rec.app().conv.composer.input = "And now reply with exactly: ping".into();
    rec.app().send_message();
    wait_for(rec, "second turn", 180, &|app| {
        !app.run_state(key).is_some_and(|r| r.waiting_response)
    });
    rec.harness.run_steps(20);
    rec.still("remote-second-turn");
    let answer = crate::model::last_answer(&rec.app().session_by_key(key).messages)
        .unwrap_or("")
        .to_string();
    println!("REMOTE second answer {answer:?}");
    assert!(answer.to_lowercase().contains("ping"), "answer: {answer}");

    review_remote_panels(rec, root);

    let si = key.session_idx;
    rec.app().reveal_chat_view();
    rec.app().delete_session(si);
    rec.harness.run_steps(20);
    std::thread::sleep(Duration::from_millis(500));
    rec.harness.run_steps(5);
}

/// The editor side of a remote workspace: explorer, a file opened and saved, Cmd+P, Find in
/// Files, the Git panel and a terminal, all on the host. `root` holds a git repository with a
/// committed `README.md` that has one uncommitted line, and `src/main.rs`.
fn review_remote_panels(rec: &mut Recorder<'_>, root: &str) {
    let step_for = |rec: &mut Recorder<'_>, secs: f32| {
        let until = Instant::now() + Duration::from_secs_f32(secs);
        while Instant::now() < until {
            rec.harness.step();
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let root_path = PathBuf::from(root);
    {
        let app = rec.app();
        app.conv.explorer.expanded.insert(root_path.join("src"));
        app.conv.explorer.cache.invalidate();
        app.conv.sidebar.open = true;
        app.conv.sidebar.mode = crate::app::state::SidebarMode::Explorer;
        app.open_editor_file(root_path.join("README.md"));
        app.conv.git_ui.open = true;
        app.request(crate::git::GitOp::Refresh);
    }
    step_for(rec, 3.0);
    let app = rec.app();
    let doc = app
        .conv
        .editor
        .active_document()
        .map(|d| (d.path.clone(), d.content.clone()));
    println!("REMOTE editor {doc:?} error {:?}", app.conv.editor.error);
    assert!(app.conv.editor.error.is_none());
    let (opened_path, content) = doc.expect("remote README opened in the editor");
    assert_eq!(opened_path, root_path.join("README.md"));
    assert!(content.contains("Hello from the mac mini."));
    println!(
        "REMOTE git repo {} branch {:?} unstaged {:?} error {:?}",
        app.conv.git.repo,
        app.conv.git.branch,
        app.conv
            .git
            .unstaged
            .iter()
            .map(|e| (&e.path, e.status))
            .collect::<Vec<_>>(),
        app.conv.git.error
    );
    assert!(app.conv.git.repo, "remote Git repository was detected");
    assert!(app.conv.git.error.is_none());
    assert_eq!(app.conv.git.branch, "main");
    assert!(app.conv.git.unstaged.iter().any(|e| e.path == "README.md"));
    rec.still("remote-editor-git");

    // Edit and save: the file on the host changes.
    {
        let app = rec.app();
        if let Some(document) = app.conv.editor.active_document_mut() {
            document.content.push_str("Saved from the app.\n");
            document.dirty = true;
            document.content_revision += 1;
        }
        let ctx = rec.harness.ctx.clone();
        rec.app().save_editor_file(&ctx);
    }
    println!("REMOTE save error {:?}", rec.app().conv.editor.error);
    let (host, path) = crate::remote::split(root).unwrap();
    let on_host = std::process::Command::new("ssh")
        .args([host, &format!("tail -n 1 '{path}/README.md'")])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    println!("REMOTE README last line on host: {on_host:?}");
    assert_eq!(on_host, "Saved from the app.");

    rec.app().open_file_picker();
    step_for(rec, 2.0);
    rec.still("remote-file-picker");
    rec.app().cancel_file_picker();
    rec.app().show_project_search();
    rec.app().conv.project_search.query = "remote".into();
    step_for(rec, 2.5);
    let (files, hits) = rec.app().conv.project_search.total_hits();
    println!("REMOTE search: {hits} hits in {files} files");
    assert!(
        files >= 2 && hits >= 2,
        "search found both remote fixture files"
    );
    rec.still("remote-search");

    rec.app().conv.sidebar.mode = crate::app::state::SidebarMode::Explorer;
    rec.app().conv.terminal_panel.open = true;
    step_for(rec, 4.0);
    assert!(
        rec.app().terminals.first().is_some_and(|t| t.is_alive()),
        "remote terminal started"
    );
    if let Some(terminal) = rec.app().terminals.first_mut() {
        terminal.type_text("pwd; git status --short\r");
    }
    step_for(rec, 2.0);
    rec.still("remote-terminal");
    let app = rec.app();
    app.conv.terminal_panel.open = false;
    app.conv.git_ui.open = false;
    app.terminals.clear();
    // Leave the folder as it was.
    let _ = std::process::Command::new("ssh")
        .args([host, &format!("cd '{path}' && git checkout -q README.md && printf '\\nAn uncommitted line.\\n' >> README.md")])
        .status();
}

/// Child transcripts reuse the same message renderer, including narrow layouts.
fn review_subagent_chats(rec: &mut Recorder<'_>) {
    use serde_json::json;
    fn click_label(rec: &mut Recorder<'_>, label: &str) {
        // Accessibility bounds use physical pixels; pointer events use logical points.
        let rect = rec.harness.get_by_label(label).rect();
        let pos = (rect.center().to_vec2() / rec.harness.ctx.pixels_per_point()).to_pos2();
        rec.harness.hover_at(pos);
        rec.harness.step();
        for pressed in [true, false] {
            rec.harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            rec.harness.step();
        }
    }
    {
        let app = rec.app();
        app.active_session_mut().title = "Audit the editor".into();
        app.active_session_mut().messages = vec![
            message(MsgRole::User,"Review the editor using two agents",vec![]),
            message(MsgRole::Assistant,"I started a workflow with two reviewers. Open their sub-chats to follow the analysis.",vec![AssistantBlock::Answer("I started a workflow with two reviewers. Open their sub-chats to follow the analysis.".into())]),
        ];
        for value in [
            json!({"sessionId":"root","update":{"sessionUpdate":"async_task_spawned","asyncTaskId":"workflow","name":"Editor review","description":"Inspect correctness and responsiveness","taskType":"workflow","canStop":true}}),
            json!({"sessionId":"root","update":{"sessionUpdate":"async_task_progress","asyncTaskId":"workflow","phases":[{"title":"Inspect"},{"title":"Review"}],"summary":"Inspect · 1 of 2 agents completed"}}),
            json!({"sessionId":"workflow","update":{"sessionUpdate":"subagent_update","sessionId":"reader","title":"Code inspection","description":"Inspect editor buffer updates and file saves.","capabilities":{"cancel":{}},"state":{"state":"running"},"model":"Claude Opus"}}),
            json!({"sessionId":"reader","update":{"sessionUpdate":"session_message","messageId":"p1","recipientSessionId":"reader","content":[{"type":"text","text":"Inspect the editor update path. Report concrete issues and validation."}]}}),
            json!({"sessionId":"reader","update":{"sessionUpdate":"tool_call","toolCallId":"read","kind":"read","title":"Read editor.rs","status":"completed","rawInput":{"path":"src/app/editor.rs"},"rawOutput":"Buffer writes are published after the file is saved."}}),
            json!({"sessionId":"reader","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"The save path preserves **buffer consistency**. I am checking the concurrent update path next.\n\n- File write finishes first.\n- The buffer revision is then published.\n- Other chats observe the updated state."}}}),
            json!({"sessionId":"reader","update":{"sessionUpdate":"usage_update","used":18400,"size":200000}}),
            json!({"sessionId":"workflow","update":{"sessionUpdate":"subagent_update","sessionId":"reviewer","title":"Responsiveness review","description":"Verified the editor stays responsive during tool updates.","state":{"state":"idle","outcome":"completed"},"model":"Codex"}}),
            json!({"sessionId":"reviewer","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"No responsiveness regressions found."}}}),
        ] {
            app.active_session_mut().delegated.apply("root", &value);
        }
    }
    for width in [1240.0, 760.0, 520.0] {
        rec.harness.set_size(egui::vec2(width, 720.0));
        rec.harness.run_steps(5);
        rec.still(&format!("subagents-parent-{width}"));
        click_label(rec, "Agents · 2  ▾");
        rec.harness.run_steps(3);
        rec.still(&format!("subagents-menu-{width}"));
        rec.harness.event(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        rec.harness.run_steps(3);
        // Sidebar agents start folded under their chat.
        if rec.harness.query_by_label("Editor review").is_none() {
            rec.still(&format!("subagents-folded-{width}"));
            click_label(rec, "Agents · 2");
            rec.harness.run_steps(3);
        }
        click_label(rec, "Editor review");
        rec.harness.run_steps(5);
        rec.still(&format!("subagents-workflow-{width}"));
        click_label(rec, "Code inspection");
        rec.harness.run_steps(5);
        rec.still(&format!("subagents-child-{width}"));
        assert!(rec.harness.query_by_label("Send message").is_none());
        click_label(rec, "Chat");
        rec.harness.run_steps(3);
        assert!(rec.harness.query_by_label("Send message").is_some());
    }
    if let Ok(dir) = std::env::var("OXI_SUBAGENT_SAVED_ROOT") {
        rec.app().active_session_mut().delegated = crate::agent::acp::saved_workflow_snapshot(
            std::path::Path::new(&dir),
            "saved-workflow",
        );
        assert!(!rec.app().active_session().delegated.chats.is_empty());
        rec.harness.set_size(egui::vec2(1240.0, 780.0));
        rec.harness.run_steps(5);
        rec.still("subagents-real-saved-workflow");
        let ctx = rec.harness.ctx.clone();
        {
            let app = rec.app();
            let key = app.active_session_key();
            let c = app
                .active_session()
                .delegated
                .chats
                .iter()
                .find(|c| c.task)
                .unwrap();
            app.select_subagent(&ctx, key, &c.root, &c.id);
        }
        for width in [1240.0, 760.0, 520.0] {
            rec.harness.set_size(egui::vec2(width, 780.0));
            rec.harness.run_steps(5);
            rec.still(&format!("subagents-real-detail-{width}"));
        }
    }
}

/// Settings > Orchestrator and a lead chat with its workers above the composer
/// (`OXI_ORCHESTRATOR_REVIEW=1`).
fn review_orchestrator(rec: &mut Recorder<'_>) {
    use crate::delegation::{Status, TaskState};
    use crate::orchestrator::{Access, WorkerInfo};
    use crate::settings::WorkerSlot;
    {
        let app = rec.app();
        app.conv.settings_page.open = true;
        app.conv.settings_page.tab = super::state::SettingsTab::Providers;
        app.conv.settings_page.provider_tab = LlmProviderKind::Orchestrator;
        app.conv.settings_page.provider_detail_open = true;
    }
    rec.harness.run_steps(4);
    rec.still("orchestrator-settings-default");
    rec.app().conv.settings.orchestrator.workers = vec![
        WorkerSlot {
            provider: LlmProviderKind::CodexAcp,
            model: "gpt-6.2-sol".into(),
            note: "backend, tests".into(),
            enabled: true,
        },
        WorkerSlot {
            provider: LlmProviderKind::ClaudeCodeAcp,
            model: "opus".into(),
            note: "architecture, hard refactors".into(),
            enabled: true,
        },
        WorkerSlot {
            provider: LlmProviderKind::AntigravityAcp,
            model: String::new(),
            note: "UI, exploration".into(),
            enabled: false,
        },
    ];
    rec.harness.run_steps(4);
    rec.scroll_by(-900.0);
    rec.still("orchestrator-settings-team");
    {
        let app = rec.app();
        app.conv.settings_page.open = false;
        app.conv.settings_page.original = None;
        app.set_active_session_provider(LlmProviderKind::Orchestrator);
        app.active_session_mut().title = "Add CSV export".into();
        app.active_session_mut().messages = vec![
            message(MsgRole::User, "Add CSV export to the reports page, with tests", vec![]),
            message(
                MsgRole::Assistant,
                "I split it in two: Codex builds the exporter and its tests, Claude adds the UI. They run in parallel in their own work trees; Codex reviews afterwards.",
                vec![AssistantBlock::Answer(
                    "I split it in two: Codex builds the exporter and its tests, Claude adds the UI. They run in parallel in their own work trees; Codex reviews afterwards.".into(),
                )],
            ),
        ];
        let lead = app.active_session_key();
        let worker = |task: &str,
                      provider: &str,
                      model: &str,
                      title: &str,
                      state,
                      own: bool,
                      activity: Option<&str>| Status {
            task: task.into(),
            state,
            provider: provider.into(),
            model: model.into(),
            title: title.into(),
            chat: None,
            worktree: own.then(|| format!("/tmp/{task}")),
            result: None,
            error: None,
            worker: Some(WorkerInfo {
                batch: "b".into(),
                access: Access::Edit,
                root: "/repo".into(),
                cwd: if own {
                    format!("/tmp/{task}")
                } else {
                    "/repo".into()
                },
                activity: activity.map(str::to_owned),
                turns: 1,
                ..Default::default()
            }),
        };
        app.push_demo_worker(
            lead,
            worker(
                "w1",
                "codexacp",
                "gpt-6.2-sol",
                "CSV exporter + tests",
                TaskState::Running,
                true,
                Some("Edit src/reports/csv.rs"),
            ),
        );
        app.push_demo_worker(
            lead,
            worker(
                "w2",
                "claudecodeacp",
                "opus",
                "Export button",
                TaskState::Completed,
                true,
                None,
            ),
        );
    }
    rec.harness.run_steps(4);
    rec.still("orchestrator-lead-chat");
}

/// Staged README screenshot of Orchestrator mode: a lead chat orchestrating Codex and Claude
/// Code workers in parallel git worktrees.
fn render_orchestrator_stage(rec: &mut Recorder<'_>) {
    use crate::delegation::{Status, TaskState};
    use crate::orchestrator::{Access, WorkerInfo};
    use crate::settings::WorkerSlot;
    {
        let app = rec.app();
        app.conv.settings_page.open = false;
        app.conv.settings_page.original = None;
        app.conv.settings.orchestrator.lead_provider = LlmProviderKind::ClaudeCodeAcp;
        app.conv.settings.orchestrator.lead_model = "opus".into();
        app.conv.settings.orchestrator.workers = vec![
            WorkerSlot {
                provider: LlmProviderKind::CodexAcp,
                model: "gpt-5.4".into(),
                note: "backend, tests".into(),
                enabled: true,
            },
            WorkerSlot {
                provider: LlmProviderKind::ClaudeCodeAcp,
                model: "opus".into(),
                note: "architecture, UI".into(),
                enabled: true,
            },
            WorkerSlot {
                provider: LlmProviderKind::AntigravityAcp,
                model: String::new(),
                note: "exploration, verification".into(),
                enabled: true,
            },
        ];
        app.set_active_session_provider(LlmProviderKind::Orchestrator);
        app.active_session_mut().title = "Add CSV export".into();
        let summary = "I split this across two parallel workers, each in its own git worktree:\n\n\
            - **Codex (`gpt-5.4`)** — implementing `write_csv()` and unit tests in `src/reports/csv.rs`\n\
            - **Claude (`opus`)** — adding the Export CSV button and download action to the reports toolbar\n\n\
            Once Codex finishes, I'll bring both worktrees back and verify the full test suite.";
        app.active_session_mut().messages = vec![
            message(
                MsgRole::User,
                "Add CSV export to the reports page, with tests",
                vec![],
            ),
            message(
                MsgRole::Assistant,
                summary,
                vec![
                    AssistantBlock::Thinking(
                        "The CSV serializer and the toolbar button touch separate files, so I can run Codex and Claude in parallel worktrees."
                            .into(),
                    ),
                    AssistantBlock::Answer(summary.into()),
                ],
            ),
        ];
        let lead = app.active_session_key();
        let worker = |task: &str,
                      provider: &str,
                      model: &str,
                      title: &str,
                      state,
                      own: bool,
                      activity: Option<&str>| Status {
            task: task.into(),
            state,
            provider: provider.into(),
            model: model.into(),
            title: title.into(),
            chat: None,
            worktree: own.then(|| format!("/tmp/oxi-worktree-{task}")),
            result: None,
            error: None,
            worker: Some(WorkerInfo {
                batch: "b".into(),
                access: Access::Edit,
                root: "/repo".into(),
                cwd: if own {
                    format!("/tmp/oxi-worktree-{task}")
                } else {
                    "/repo".into()
                },
                activity: activity.map(str::to_owned),
                turns: 1,
                ..Default::default()
            }),
        };
        app.push_demo_worker(
            lead,
            worker(
                "w1",
                "codexacp",
                "gpt-5.4",
                "CSV exporter + tests",
                TaskState::Running,
                true,
                Some("Edit src/reports/csv.rs"),
            ),
        );
        app.push_demo_worker(
            lead,
            worker(
                "w2",
                "claudecodeacp",
                "opus",
                "Export button",
                TaskState::Completed,
                true,
                None,
            ),
        );
    }
    rec.harness.run_steps(6);
    rec.still("orchestrator");
    rec.staged_still(
        "orchestrator",
        "Orchestrate a team of agents",
        "One lead plans and runs workers in parallel, each in its own git worktree.",
    );
}

/// Render a crisp 2× Retina "Sign in" web page mockup using egui (instant, deterministic,
/// never hangs on headless browser prompts).
fn write_login_mockup(path: &Path, show_error: bool) {
    use eframe::egui::{Color32, CornerRadius, FontId, Frame, Margin, RichText, Stroke, vec2};
    let mut harness = Harness::builder()
        .with_size(vec2(520.0, 300.0))
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_ui(|ui| {
            let bg = Color32::from_rgb(250, 250, 247);
            let ink = Color32::from_rgb(24, 27, 33);
            let border = Color32::from_rgb(206, 210, 218);
            let red = Color32::from_rgb(212, 46, 46);
            let rust = Color32::from_rgb(226, 106, 44);
            ui.painter().rect_filled(ui.max_rect(), 0.0, bg);
            Frame::NONE.inner_margin(Margin::same(38)).show(ui, |ui| {
                ui.label(
                    RichText::new("Sign in")
                        .font(FontId::proportional(21.0))
                        .strong()
                        .color(ink),
                );
                ui.add_space(16.0);
                // Email field
                Frame::NONE
                    .fill(Color32::WHITE)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(280.0);
                        ui.label(
                            RichText::new("ana@example.com")
                                .font(FontId::proportional(13.0))
                                .color(ink),
                        );
                    });
                ui.add_space(10.0);
                // Password field
                Frame::NONE
                    .fill(Color32::WHITE)
                    .stroke(Stroke::new(
                        if show_error { 1.5 } else { 1.0 },
                        if show_error { red } else { border },
                    ))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(280.0);
                        ui.label(
                            RichText::new("••••••••••")
                                .font(FontId::proportional(13.0))
                                .color(ink),
                        );
                    });
                if show_error {
                    ui.add_space(7.0);
                    ui.label(
                        RichText::new("Wrong password. Try again or reset it.")
                            .font(FontId::proportional(12.5))
                            .color(red),
                    );
                }
                ui.add_space(14.0);
                Frame::NONE
                    .fill(rust)
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(18, 9))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Sign in")
                                .font(FontId::proportional(13.0))
                                .strong()
                                .color(Color32::WHITE),
                        );
                    });
            });
        });
    harness.ctx.set_fonts(crate::theme::font_definitions(
        &crate::theme::FontSelection::default(),
    ));
    harness.run_steps(2);
    let img = harness.render().expect("render login mockup");
    img.save(path).expect("save login mockup");
}

/// Staged README screenshot of Evidence mode: before/after captures, a passing check, and
/// proven claims inside the evidence report card.
fn render_evidence_stage(rec: &mut Recorder<'_>) {
    use crate::evidence::{Claim, EvidenceItem, EvidenceReport, ItemKind, Origin, Phase};
    let dir = rec.project.join(".evidence-stage");
    std::fs::create_dir_all(&dir).unwrap();
    let before = dir.join("before.png");
    let after = dir.join("after.png");
    write_login_mockup(&before, false);
    write_login_mockup(&after, true);
    let item = |id: &str, kind, phase, label: &str, file: Option<&Path>| EvidenceItem {
        workspace: None,
        id: id.into(),
        kind,
        phase,
        label: label.into(),
        origin: Origin::Oxi,
        file: file.map(|f| f.to_string_lossy().into_owned()),
        preview: None,
        fresh: false,
        source: "Chrome headless · http://localhost:5173/login".into(),
        command: None,
        cwd: Some(rec.project.to_string_lossy().into_owned()),
        exit_code: None,
        timed_out: false,
        output: String::new(),
        duration_ms: 0,
    };
    let mut check = item("e3", ItemKind::Check, Phase::Check, "Unit tests", None);
    check.command = Some("npm test -- login".into());
    check.exit_code = Some(0);
    check.duration_ms = 4_210;
    check.output = "PASS src/login.test.ts\n  ✓ shows an inline error on a wrong password (41 ms)\n\nTests: 1 passed, 1 total".into();
    let report = EvidenceReport {
        stale: false,
        workspace: None,
        turn: "evidence-stage".into(),
        requested: true,
        submitted: true,
        summary: "A wrong password now shows an inline error under the field instead of failing silently.".into(),
        items: vec![
            item("e1", ItemKind::Image, Phase::Before, "Login page, wrong password", Some(&before)),
            item("e2", ItemKind::Image, Phase::After, "Login page, wrong password", Some(&after)),
            check,
        ],
        claims: vec![
            Claim {
                text: "A wrong password shows an inline error under the field".into(),
                evidence: vec!["e2".into(), "e3".into()],
            },
            Claim {
                text: "Existing email and sign-in layout remain intact".into(),
                evidence: vec!["e1".into(), "e2".into()],
            },
        ],
    };
    let publish_claude_options = |rec: &mut Recorder<'_>| {
        let app = rec.app();
        {
            let cfg = app
                .conv
                .settings
                .provider_mut(LlmProviderKind::ClaudeCodeAcp);
            cfg.model_id = "opus".into();
            cfg.effort = "high".into();
        }
        app.set_active_session_provider(LlmProviderKind::ClaudeCodeAcp);
        let key = app.active_session_key();
        let session_key = app.acp_session_key(key);
        let command = app.conv.settings.active_config().effective_acp_command();
        crate::agent::acp::config_options::publish(
            &session_key,
            &command,
            &json!([
                {
                    "id": "mode", "name": "Mode", "category": "mode", "type": "select",
                    "currentValue": "acceptEdits",
                    "options": [{"value": "acceptEdits", "name": "Accept edits"}]
                },
                {
                    "id": "model", "name": "Model", "category": "model", "type": "select",
                    "currentValue": "opus",
                    "options": [{"value": "opus", "name": "Opus"}]
                },
                {
                    "id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
                    "currentValue": "high",
                    "options": [{"value": "high", "name": "High"}]
                }
            ]),
        );
    };
    {
        let app = rec.app();
        app.new_chat();
        app.conv.sidebar.open = true;
    }
    publish_claude_options(rec);
    {
        let app = rec.app();
        let key = app.active_session_key();
        app.run_state_mut(key).evidence_mode.set(true);
    }
    rec.begin_turn("Show an error when the password is wrong");
    rec.send(AgentEvent::TextDelta(
        "Done. The login form now shows an inline error when the password is wrong.".into(),
    ));
    rec.send(AgentEvent::Evidence(Box::new(report)));
    rec.finish_turn();
    rec.harness.run_steps(2);
    publish_claude_options(rec);
    // Image decoding runs on loader threads; let it land.
    for _ in 0..30 {
        rec.harness.run_steps(2);
        std::thread::sleep(Duration::from_millis(50));
    }
    rec.harness.run_steps(6);
    rec.still("evidence");
    rec.staged_still(
        "evidence",
        "Verify every change with Evidence mode",
        "Before/after captures and checks run by oxi, cited in a proof report.",
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Render a crisp 2× Retina web dashboard viewport for the Browser panel stage (instant,
/// deterministic, real typography).
fn render_browser_dashboard_frame() -> crate::browser::FrameImage {
    use eframe::egui::{Color32, CornerRadius, FontId, Frame, Margin, RichText, Stroke, vec2};
    let mut harness = Harness::builder()
        .with_size(vec2(520.0, 620.0))
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_ui(|ui| {
            let bg = Color32::from_rgb(16, 19, 25);
            let card = Color32::from_rgb(23, 27, 35);
            let border = Color32::from_rgb(40, 47, 59);
            let text = Color32::from_rgb(236, 239, 244);
            let muted = Color32::from_rgb(142, 153, 170);
            let rust = Color32::from_rgb(226, 106, 44);
            let rust_hi = Color32::from_rgb(244, 146, 63);
            let ok = Color32::from_rgb(63, 185, 122);
            ui.painter().rect_filled(ui.max_rect(), 0.0, bg);
            Frame::NONE.inner_margin(Margin::same(20)).show(ui, |ui| {
                // Header row
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("STATS KIT")
                                .font(FontId::proportional(10.0))
                                .strong()
                                .color(rust_hi),
                        );
                        ui.label(
                            RichText::new("Weekly Report")
                                .font(FontId::proportional(20.0))
                                .strong()
                                .color(text),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        Frame::NONE
                            .fill(rust)
                            .stroke(Stroke::new(2.0, rust_hi.gamma_multiply(0.55)))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(14, 7))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("Export CSV")
                                        .font(FontId::proportional(12.0))
                                        .strong()
                                        .color(Color32::WHITE),
                                );
                            });
                    });
                });
                ui.add_space(16.0);
                // KPI cards
                ui.columns(3, |cols| {
                    let kpis = [
                        ("Mean latency", "38.4 ms", "-11.2% vs last wk"),
                        ("Median (p50)", "24.5 ms", "Even-length fixed"),
                        ("p95 latency", "81.0 ms", "Within SLA"),
                    ];
                    for (col, (label, val, sub)) in cols.iter_mut().zip(kpis) {
                        Frame::NONE
                            .fill(card)
                            .stroke(Stroke::new(1.0, border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(11))
                            .show(col, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(label)
                                        .font(FontId::proportional(10.5))
                                        .color(muted),
                                );
                                ui.add_space(3.0);
                                ui.label(
                                    RichText::new(val)
                                        .font(FontId::proportional(17.0))
                                        .strong()
                                        .color(text),
                                );
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new(sub)
                                        .font(FontId::proportional(10.0))
                                        .color(ok),
                                );
                            });
                    }
                });
                ui.add_space(16.0);
                // Table
                Frame::NONE
                    .fill(card)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::Grid::new("browser_demo_table")
                            .num_columns(4)
                            .spacing([18.0, 10.0])
                            .show(ui, |ui| {
                                for h in ["Endpoint", "Samples", "p50", "Status"] {
                                    ui.label(
                                        RichText::new(h)
                                            .font(FontId::proportional(11.0))
                                            .strong()
                                            .color(muted),
                                    );
                                }
                                ui.end_row();
                                for (ep, samples, p50, st) in [
                                    ("/api/v2/reports", "14,820", "22 ms", "200 OK"),
                                    ("/api/v2/export.csv", "1,940", "31 ms", "200 OK"),
                                    ("/api/v2/metrics", "42,110", "19 ms", "200 OK"),
                                    ("/api/v2/health", "96,000", "4 ms", "200 OK"),
                                    ("/api/v2/ingest", "8,430", "28 ms", "200 OK"),
                                ] {
                                    ui.label(
                                        RichText::new(ep).font(FontId::monospace(11.5)).color(text),
                                    );
                                    ui.label(
                                        RichText::new(samples)
                                            .font(FontId::proportional(11.5))
                                            .color(muted),
                                    );
                                    ui.label(
                                        RichText::new(p50)
                                            .font(FontId::proportional(11.5))
                                            .color(muted),
                                    );
                                    ui.label(
                                        RichText::new(st)
                                            .font(FontId::proportional(11.5))
                                            .color(ok),
                                    );
                                    ui.end_row();
                                }
                            });
                    });
                ui.add_space(14.0);
                // Success toast
                Frame::NONE
                    .fill(Color32::from_rgb(20, 48, 35))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(46, 125, 84)))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "✓  Exported weekly-report.csv (5 rows · 0 console errors)",
                            )
                            .font(FontId::proportional(11.5))
                            .color(Color32::from_rgb(184, 240, 208)),
                        );
                    });
            });
        });
    harness.ctx.set_fonts(crate::theme::font_definitions(
        &crate::theme::FontSelection::default(),
    ));
    harness.run_steps(2);
    let rgba = harness.render().expect("render browser dashboard frame");
    crate::browser::FrameImage {
        width: rgba.width() as usize,
        height: rgba.height() as usize,
        rgba: rgba.into_raw(),
    }
}

/// Staged screenshot of the built-in Browser panel in the unified right sidebar alongside an
/// agent inspecting and clicking controls on a live local web app.
fn render_browser_stage(rec: &mut Recorder<'_>) {
    use crate::browser::{AgentBrowserActivity, BrowserManager, TabInfo};
    use std::sync::Arc;

    let frame = render_browser_dashboard_frame();

    crate::router::quota::set_snapshot_for_tests(
        LlmProviderKind::ClaudeCodeAcp,
        crate::router::quota::QuotaSnapshot {
            windows: vec![crate::router::quota::UsageWindow {
                label: "5h".into(),
                used_pct: 28.0,
                resets_at: Some(crate::router::quota::now_secs() + 6_200),
                model_scope: None,
            }],
            plan: Some("max".into()),
            source: "Claude Code".into(),
            updated_at: crate::router::quota::now_secs(),
            ..Default::default()
        },
    );
    crate::router::quota::set_snapshot_for_tests(
        LlmProviderKind::CodexAcp,
        crate::router::quota::QuotaSnapshot {
            windows: vec![crate::router::quota::UsageWindow {
                label: "5h".into(),
                used_pct: 14.0,
                resets_at: Some(crate::router::quota::now_secs() + 11_000),
                model_scope: None,
            }],
            plan: Some("pro".into()),
            source: "Codex".into(),
            updated_at: crate::router::quota::now_secs(),
            ..Default::default()
        },
    );

    {
        let mgr = BrowserManager::shared();
        let mut ui = mgr.ui.lock().unwrap_or_else(|e| e.into_inner());
        ui.running = true;
        ui.starting = false;
        ui.using_native_webview = false;
        ui.url = "http://localhost:5173/reports".into();
        ui.title = "Stats Kit · Weekly Report".into();
        ui.can_go_back = true;
        ui.can_go_forward = false;
        ui.tabs = vec![
            TabInfo {
                id: "tab-1".into(),
                title: "Stats Kit · Weekly Report".into(),
                url: "http://localhost:5173/reports".into(),
                active: true,
            },
            TabInfo {
                id: "tab-2".into(),
                title: "API Docs".into(),
                url: "http://localhost:5173/docs".into(),
                active: false,
            },
        ];
        ui.active_tab_id = Some("tab-1".into());
        ui.frame_seq = 1;
        ui.frame = Some(Arc::new(frame));
        ui.agent_activity = Some(AgentBrowserActivity {
            label: "browser_click [e12] Export CSV".into(),
            updated_at: Instant::now(),
        });
        ui.error_count = 0;
        ui.last_error = None;
    }

    {
        let app = rec.app();
        app.conv.settings_page.open = false;
        app.conv.settings_page.original = None;
        app.conv.editor.documents.clear();
        app.conv.editor.active = None;
        app.conv.editor.split_with_chat = false;
        app.new_chat();
        app.conv.sidebar.open = true;
        app.conv.sidebar.width = 225.0;
        app.set_active_session_provider(LlmProviderKind::ClaudeCodeAcp);
        app.active_session_mut().title = "Verify CSV export in browser".into();
        let answer = "Tested **Export CSV** on `/reports`:\n\n\
            - Clicked `[e12] Export CSV` and verified `weekly-report.csv` (5 rows)\n\
            - **0** console errors and **0** failed network requests";
        app.active_session_mut().messages = vec![
            message(
                MsgRole::User,
                "Open http://localhost:5173/reports, click Export CSV, and check for console errors",
                vec![],
            ),
            message(
                MsgRole::Assistant,
                answer,
                vec![
                    AssistantBlock::Tool {
                        tool_call_id: "b1".into(),
                        name: "browser_navigate".into(),
                        args_summary: Some(r#"{"url":"http://localhost:5173/reports"}"#.into()),
                        output: "Navigated to http://localhost:5173/reports".into(),
                        diff: None,
                        is_error: Some(false),
                        full_output_path: None,
                        output_truncated: false,
                        metadata: None,
                    },
                    AssistantBlock::Tool {
                        tool_call_id: "b2".into(),
                        name: "browser_snapshot".into(),
                        args_summary: Some("{}".into()),
                        output: "[e12] button Export CSV · [e14] table weekly_metrics (4 rows)"
                            .into(),
                        diff: None,
                        is_error: Some(false),
                        full_output_path: None,
                        output_truncated: false,
                        metadata: None,
                    },
                    AssistantBlock::Tool {
                        tool_call_id: "b3".into(),
                        name: "browser_click".into(),
                        args_summary: Some(r#"{"ref":"e12"}"#.into()),
                        output: "Clicked [e12] Export CSV — 0 console errors".into(),
                        diff: None,
                        is_error: Some(false),
                        full_output_path: None,
                        output_truncated: false,
                        metadata: None,
                    },
                    AssistantBlock::Answer(answer.into()),
                ],
            ),
        ];
        app.conv.browser_ui.width = 470.0;
        app.conv.browser_ui.url_draft = "http://localhost:5173/reports".into();
        app.conv.browser_ui.last_synced_url = "http://localhost:5173/reports".into();
        app.conv.browser_ui.last_refresh = Some(Instant::now());
        app.set_right_sidebar_mode(super::state::RightSidebarMode::Browser);
    }

    rec.harness.run_steps(6);
    rec.still("browser-panel");
    rec.staged_still(
        "browser",
        "Browse and test live, together",
        "Built-in WebView & Chromium browser shared by you and your agents.",
    );

    // Clean up browser state for subsequent stages.
    {
        let mgr = BrowserManager::shared();
        let mut ui = mgr.ui.lock().unwrap_or_else(|e| e.into_inner());
        *ui = Default::default();
    }
    let app = rec.app();
    app.conv.git_ui.open = false;
    app.conv.browser_ui.texture = None;
    app.conv.browser_ui.uploaded_frame_seq = 0;
}

/// Staged screenshot of Settings → Connectors (55+ MCP connectors with 1-click sign-in).
fn render_connectors_stage(rec: &mut Recorder<'_>) {
    {
        let app = rec.app();
        app.conv.git_ui.open = false;
        app.conv.editor.documents.clear();
        app.conv.editor.active = None;
        app.conv.editor.split_with_chat = false;
        app.conv.settings.mcp_servers = vec![
            crate::settings::McpServerConfig {
                name: "github".into(),
                catalog_id: "io.github.github/github-mcp-server".into(),
                transport: crate::settings::McpTransport::Http,
                url: "https://api.githubcopilot.com/mcp/".into(),
                oauth: true,
                enabled: true,
                ..Default::default()
            },
            crate::settings::McpServerConfig {
                name: "composio".into(),
                catalog_id: crate::connectors::COMPOSIO_CATALOG_ID.into(),
                transport: crate::settings::McpTransport::Http,
                url: "https://connect.composio.dev/mcp".into(),
                oauth: true,
                enabled: true,
                ..Default::default()
            },
        ];
        let tokens = serde_json::json!({
            "github": {
                "url": "https://api.githubcopilot.com/mcp/",
                "token_endpoint": "",
                "client_id": "demo",
                "access_token": "demo-token",
                "refresh_token": ""
            },
            "composio": {
                "url": "https://connect.composio.dev/mcp",
                "token_endpoint": "",
                "client_id": "demo",
                "access_token": "demo-token",
                "refresh_token": ""
            }
        });
        let tokens_path = crate::app_dirs::config_dir().join("mcp-tokens.json");
        if let Some(parent) = tokens_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&tokens_path, serde_json::to_string_pretty(&tokens).unwrap());
        app.open_settings_page();
        app.conv.settings_page.tab = super::state::SettingsTab::Connectors;
    }
    rec.harness.run_steps(6);
    rec.still("connectors");
    rec.staged_still(
        "connectors",
        "Connect your tools in one click",
        "55+ MCP connectors with browser sign-in — Gmail, Slack, GitHub, Linear, Bitwarden and more.",
    );
}

/// Write a tiny valid OpenDocument Spreadsheet (`.ods`) for the in-app document viewer stage.
fn write_demo_spreadsheet(path: &Path) {
    use std::io::Write as _;
    let content_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2">
  <office:body><office:spreadsheet>
    <table:table table:name="Q4 Summary">
      <table:table-row><table:table-cell><text:p>Metric</text:p></table:table-cell><table:table-cell><text:p>Q3 2026</text:p></table:table-cell><table:table-cell><text:p>Q4 2026</text:p></table:table-cell><table:table-cell><text:p>Change</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>Enterprise ARR</text:p></table:table-cell><table:table-cell><text:p>$412,000</text:p></table:table-cell><table:table-cell><text:p>$553,000</text:p></table:table-cell><table:table-cell><text:p>+34.2%</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>Active Workspaces</text:p></table:table-cell><table:table-cell><text:p>3,840</text:p></table:table-cell><table:table-cell><text:p>4,915</text:p></table:table-cell><table:table-cell><text:p>+28.0%</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>API Requests / day</text:p></table:table-cell><table:table-cell><text:p>1.42M</text:p></table:table-cell><table:table-cell><text:p>1.83M</text:p></table:table-cell><table:table-cell><text:p>+28.9%</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>Median Latency (p50)</text:p></table:table-cell><table:table-cell><text:p>29 ms</text:p></table:table-cell><table:table-cell><text:p>24 ms</text:p></table:table-cell><table:table-cell><text:p>-17.2%</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>p95 Latency</text:p></table:table-cell><table:table-cell><text:p>54 ms</text:p></table:table-cell><table:table-cell><text:p>42 ms</text:p></table:table-cell><table:table-cell><text:p>-22.2%</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>Self-Serve Churn</text:p></table:table-cell><table:table-cell><text:p>3.1%</text:p></table:table-cell><table:table-cell><text:p>2.2%</text:p></table:table-cell><table:table-cell><text:p>-0.9 pp</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>Net Dollar Retention</text:p></table:table-cell><table:table-cell><text:p>114%</text:p></table:table-cell><table:table-cell><text:p>121%</text:p></table:table-cell><table:table-cell><text:p>+7.0 pp</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>Support Median Reply</text:p></table:table-cell><table:table-cell><text:p>18 min</text:p></table:table-cell><table:table-cell><text:p>11 min</text:p></table:table-cell><table:table-cell><text:p>-38.9%</text:p></table:table-cell></table:table-row>
    </table:table>
    <table:table table:name="By Region">
      <table:table-row><table:table-cell><text:p>Region</text:p></table:table-cell><table:table-cell><text:p>ARR</text:p></table:table-cell><table:table-cell><text:p>Growth</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>North America</text:p></table:table-cell><table:table-cell><text:p>$298,000</text:p></table:table-cell><table:table-cell><text:p>+31.4%</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>Europe</text:p></table:table-cell><table:table-cell><text:p>$176,000</text:p></table:table-cell><table:table-cell><text:p>+39.8%</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell><text:p>APAC</text:p></table:table-cell><table:table-cell><text:p>$79,000</text:p></table:table-cell><table:table-cell><text:p>+33.1%</text:p></table:table-cell></table:table-row>
    </table:table>
  </office:spreadsheet></office:body>
</office:document-content>"#;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let file = std::fs::File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    writer
        .start_file("content.xml", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(content_xml.as_bytes()).unwrap();
    writer.finish().unwrap();
}

/// Staged screenshot of the in-app Document & Spreadsheet viewer opened beside Chat in Split View.
fn render_documents_stage(rec: &mut Recorder<'_>) {
    let ods_path = rec.project.join("reports").join("q4-metrics.ods");
    write_demo_spreadsheet(&ods_path);
    {
        let app = rec.app();
        app.conv.settings_page.open = false;
        app.conv.settings_page.original = None;
        app.conv.git_ui.open = false;
        app.conv.editor.documents.clear();
        app.conv.editor.active = None;
        app.new_chat();
        app.conv.sidebar.open = false;
        app.set_active_session_provider(LlmProviderKind::ClaudeCodeAcp);
        app.active_session_mut().title = "Analyze Q4 metrics".into();
        let answer = "Highlights from **Q4 Summary** (`reports/q4-metrics.ods`):\n\n\
            - **Enterprise ARR** led growth at **+34.2%** QoQ (`$412k` → `$553k`)\n\
            - **p95 latency** dropped **22.2%** down to `42 ms` while daily API requests rose **+28.9%**\n\
            - **Europe** was the fastest-growing region at **+39.8%**";
        app.active_session_mut().messages = vec![
            message(
                MsgRole::User,
                "Summarize the biggest movers in @reports/q4-metrics.ods",
                vec![],
            ),
            message(
                MsgRole::Assistant,
                answer,
                vec![AssistantBlock::Answer(answer.into())],
            ),
        ];
        app.open_editor_file_only(ods_path);
        app.conv.sidebar.open = false;
        app.conv.editor.split_with_chat = true;
        app.conv.editor.split_ratio = 0.41;
    }
    // Let the background spreadsheet parser finish and paint the grid.
    for _ in 0..25 {
        rec.harness.run_steps(2);
        std::thread::sleep(Duration::from_millis(20));
    }
    rec.harness.run_steps(6);
    rec.still("document-viewer");
    rec.staged_still(
        "documents",
        "Read PDFs, spreadsheets and docs in-app",
        "Preview PDFs, Word, Excel, PowerPoint and GIFs right beside your chat.",
    );
}

/// Staged screenshot of multi-server management: status bar Server Picker showing Local + saved
/// SSH hosts alongside live subscription usage badges.
fn render_servers_stage(rec: &mut Recorder<'_>) {
    use super::servers::SavedServer;
    {
        let app = rec.app();
        app.conv.settings_page.open = false;
        app.conv.settings_page.original = None;
        app.conv.git_ui.open = false;
        app.conv.editor.documents.clear();
        app.conv.editor.active = None;
        app.conv.editor.split_with_chat = false;
        app.conv.sidebar.open = true;
        app.conv.sidebar.width = 240.0;
        app.conv.sidebar.mode = super::state::SidebarMode::Chats;
        app.new_chat();
        app.set_active_session_provider(LlmProviderKind::ClaudeCodeAcp);
        app.active_session_mut().title = "Run benchmark on GPU box".into();
        let answer = "Benchmark finished on **GPU Workstation** (`gpu-box`):\n\n\
            - `qwen3-coder-32b-q4_k_m.gguf` served via `llama-server` at **94.2 tok/s**\n\
            - All 18 integration tests passed in **6.4 s**";
        app.active_session_mut().messages = vec![
            message(
                MsgRole::User,
                "Run the model throughput benchmark on gpu-box and check integration tests",
                vec![],
            ),
            message(
                MsgRole::Assistant,
                answer,
                vec![AssistantBlock::Answer(answer.into())],
            ),
        ];
        app.conv.servers.servers = vec![
            SavedServer {
                host: "gpu-box".into(),
                label: Some("GPU Workstation".into()),
                color: Some(1),
            },
            SavedServer {
                host: "staging-eu".into(),
                label: Some("Staging EU".into()),
                color: Some(0),
            },
            SavedServer {
                host: "mac-studio".into(),
                label: Some("Mac Studio".into()),
                color: Some(3),
            },
        ];
    }
    rec.harness.run_steps(4);
    let scale = rec.harness.ctx.pixels_per_point();
    let server_pos = rec
        .harness
        .query_all_by_label_contains("Switch server")
        .next()
        .map(|node| (node.rect().center().to_vec2() / scale).to_pos2());
    if let Some(pos) = server_pos {
        rec.harness.event(Event::PointerMoved(pos));
        rec.primary_button(pos, true);
        rec.harness.run_steps(2);
        rec.primary_button(pos, false);
    }
    rec.harness.run_steps(6);
    rec.still("servers");
    rec.staged_still(
        "servers",
        "Local and remote servers, one window",
        "Switch SSH hosts from the status bar, manage remote agents, and pair your phone.",
    );
    egui::Popup::close_all(&rec.harness.ctx);
}
