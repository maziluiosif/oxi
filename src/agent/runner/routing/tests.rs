use super::*;

const ADAPTER: &str = r#"
import json, sys
from pathlib import Path
mode, log = sys.argv[1:]
prompt_id = None
def send(v):
    print(json.dumps(dict(jsonrpc='2.0', **v)), flush=True)
def update(v):
    send(dict(method='session/update', params=dict(sessionId='fake-session', update=v)))
for line in sys.stdin:
    m = json.loads(line)
    method = m.get('method')
    if method == 'initialize':
        send(dict(id=m['id'], result=dict(protocolVersion=1, agentCapabilities={})))
    elif method == 'session/new':
        send(dict(id=m['id'], result=dict(sessionId='fake-session')))
    elif method == 'session/prompt':
        prompt_id = m['id']
        Path(log).write_text(json.dumps(m['params']))
        if mode == 'auth':
            send(dict(id=prompt_id, error=dict(code=-32000,message='not authenticated')))
        elif mode in ['quota', 'pending', 'error']:
            update(dict(sessionUpdate='agent_message_chunk', content=dict(type='text', text='Parser updated.')))
            update(dict(sessionUpdate='tool_call', toolCallId='edit-1', kind='edit', status='in_progress' if mode == 'pending' else 'completed', rawInput=dict(path='parser.rs'), content=[dict(type='content', content=dict(type='text',text='Applied parser patch; tests passed.'))]))
            send(dict(id=prompt_id, error=dict(code=-32000,message='model not found' if mode == 'error' else 'usage limit reached')))
        elif mode == 'structured':
            send(dict(id=prompt_id, error=dict(code=-32000,message='request failed',data=dict(error=dict(status='RESOURCE_EXHAUSTED')))))
        elif mode == 'wait':
            update(dict(sessionUpdate='agent_message_chunk', content=dict(type='text', text='Waiting.')))
        else:
            send(dict(id=901, method='session/request_permission', params=dict(sessionId='fake-session', toolCall=dict(toolCallId='edit-1',kind='edit',rawInput=dict(path='next.rs')), options=[dict(optionId='yes',kind='allow_once'),dict(optionId='no',kind='reject_once')])))
    elif m.get('id') == 901 and 'result' in m:
        option = m['result']['outcome'].get('optionId')
        update(dict(sessionUpdate='agent_message_chunk', content=dict(type='text',text='Permission '+str(option))))
        send(dict(id=prompt_id,result=dict(stopReason='end_turn')))
    elif method == 'session/cancel':
        send(dict(id=prompt_id,result=dict(stopReason='cancelled')))
    elif 'id' in m:
        send(dict(id=m['id'], result={}))
"#;

// Native agents can report a terminal quota failure without closing every command.
#[cfg(unix)]
const NATIVE_LIMIT: &str = r#"#!/usr/bin/env python3
import sys, json
def send(**msg):
    print(json.dumps(msg), flush=True)
for line in sys.stdin:
    m = json.loads(line)
    method = m.get("method")
    if m.get("type") == "control_request":
        send(type="control_response", response=dict(subtype="success", request_id=m["request_id"],
            response=dict(models=[],commands=[],current_permission_mode="default")))
    elif m.get("type") == "user":
        send(type="stream_event", event=dict(type="content_block_start", index=0,
            content_block=dict(type="tool_use", id="todo1", name="mcp__oxi__todo_write", input={})))
        send(type="assistant", message=dict(content=[
            dict(type="tool_use", id="todo1", name="mcp__oxi__todo_write", input=dict(todos=[])),
            dict(type="tool_use", id="cmd", name="Bash", input=dict(command="test-build"))]))
        send(type="rate_limit_event", rate_limit_info=dict(status="rejected"))
        send(type="result", subtype="error_during_execution", is_error=True, result="failed")
    elif method == "thread/start":
        send(id=m["id"], result=dict(thread=dict(id="t"),model="default"))
    elif method == "turn/start":
        send(id=m["id"], result=dict(turn=dict(id="turn",status="inProgress")))
        send(id=931, method="mcpServer/elicitation/request", params=dict(threadId="t", turnId="turn",
            serverName="test_external", _meta=dict(codex_approval_kind="mcp_tool_call", tool_name="edit")))
        assert json.loads(sys.stdin.readline())["result"]["action"] == "accept"
        send(method="item/started", params=dict(threadId="t",turnId="turn",
            item=dict(type="commandExecution",id="cmd",command="test-build",status="inProgress")))
        send(method="turn/completed", params=dict(threadId="t",
            turn=dict(id="turn",status="failed",error=dict(message="You've hit your usage limit."))))
    elif "id" in m:
        send(id=m["id"], result=dict(data=[]))
"#;

fn user(text: &str) -> ChatMessage {
    ChatMessage {
        msg_id: crate::model::new_message_id(),
        created_at: chrono::Utc::now().timestamp_micros(),
        role: MsgRole::User,
        text: text.into(),
        is_summary: false,
        attachments: vec![],
        blocks: vec![],
        streaming: false,
        started_at: None,
        worked_duration: None,
        route: None,
        changes: None,
        evidence: None,
    }
}

async fn run_case(
    mode: &str,
    exclusive: bool,
    plan: bool,
    stop: bool,
) -> (Vec<AgentEvent>, String) {
    crate::secrets::use_mock_store();
    for kind in [
        LlmProviderKind::CodexAcp,
        LlmProviderKind::ClaudeCodeAcp,
        LlmProviderKind::CursorAcp,
    ] {
        crate::router::quota::clear_cooldown(kind);
    }
    let root = std::env::temp_dir().join(format!(
        "oxi-routing-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("adapter.py");
    std::fs::write(&script, ADAPTER).unwrap();
    let mut settings = AppSettings {
        active_provider: if matches!(
            mode,
            "pinned"
                | "named_quota"
                | "pinned_full"
                | "worker_full"
                | "direct_full"
                | "direct"
                | "directwait"
                | "authwait"
                | "chain"
                | "lead"
                | "worker"
                | "worker_quota"
                | "worker_team_bound"
        ) {
            LlmProviderKind::CodexAcp
        } else {
            LlmProviderKind::Router
        },
        ..Default::default()
    };
    if mode == "solo" {
        settings.active_provider = LlmProviderKind::Orchestrator;
        settings.orchestrator.lead_provider = LlmProviderKind::CodexAcp;
    }
    if matches!(mode, "worker_quota" | "worker_team_bound") {
        settings.orchestrator.workers = vec![
            crate::settings::WorkerSlot {
                provider: LlmProviderKind::CodexAcp,
                model: String::new(),
                note: "backend".into(),
                enabled: true,
            },
            crate::settings::WorkerSlot {
                provider: LlmProviderKind::ClaudeCodeAcp,
                model: String::new(),
                note: "frontend only".into(),
                enabled: mode == "worker_quota",
            },
        ];
    }
    settings.router.use_jev = false;
    settings.router.wait_for_quota = matches!(
        mode,
        "directwait" | "authwait" | "initialwait" | "initialcancel"
    );
    if matches!(
        mode,
        "directwait"
            | "authwait"
            | "initialwait"
            | "initialcancel"
            | "preferred_full"
            | "pinned_full"
            | "worker_full"
            | "direct_full"
    ) {
        // Codex's 5h window is used up and resets in a few seconds.
        crate::router::quota::set_snapshot_for_tests(
            LlmProviderKind::CodexAcp,
            crate::router::quota::QuotaSnapshot {
                windows: vec![crate::router::quota::UsageWindow {
                    label: "5h".into(),
                    used_pct: 100.0,
                    resets_at: Some(crate::router::quota::now_secs() + 4),
                    model_scope: None,
                }],
                ..Default::default()
            },
        );
    }
    settings.require_write_edit_approval = true;
    for kind in LlmProviderKind::ALL {
        settings.router.prefs_mut(kind).enabled = false;
    }
    if mode == "fourth" {
        settings.provider_mut(LlmProviderKind::Router).model_id = "subscriptions-first".into();
    }
    let api_first = matches!(
        mode,
        "http" | "http429" | "streamquota" | "direct_subscription"
    );
    if mode == "direct_subscription" {
        settings.active_provider = LlmProviderKind::OpenAi;
        settings.router.prefs_mut(LlmProviderKind::OpenAi).billing =
            Some(crate::settings::Billing::Subscription);
    }
    let server = if api_first || matches!(mode, "tohttp" | "fourth") {
        let server = wiremock::MockServer::start().await;
        let response = if matches!(mode, "http" | "direct_subscription") {
            wiremock::ResponseTemplate::new(402).set_body_string("insufficient credits")
        } else if mode == "http429" {
            wiremock::ResponseTemplate::new(429)
                .insert_header("Retry-After", "321")
                .set_body_string("busy")
        } else if mode == "streamquota" {
            wiremock::ResponseTemplate::new(200).insert_header("content-type","text/event-stream")
            .set_body_string("data: {\"error\":{\"code\":\"insufficient_quota\",\"message\":\"denied\"}}\n\n")
        } else {
            wiremock::ResponseTemplate::new(200).insert_header("content-type", "text/event-stream")
                .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"Continued through API.\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
        };
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(response)
            .expect(1)
            .mount(&server)
            .await;
        settings.router.prefs_mut(LlmProviderKind::OpenAi).enabled = true;
        let cfg = settings.provider_mut(LlmProviderKind::OpenAi);
        cfg.api_key = "fixture-key".into();
        cfg.base_url = format!("{}/v1", server.uri());
        cfg.model_id = "gpt-5-mini".into();
        Some(server)
    } else {
        None
    };
    let python = crate::agent::test_python_executable();
    for (kind, adapter_mode, log) in [
        (
            LlmProviderKind::CodexAcp,
            if matches!(
                mode,
                "directwait" | "authwait" | "initialwait" | "initialcancel" | "worker"
            ) {
                "success"
            } else if matches!(
                mode,
                "exhaust"
                    | "assistant"
                    | "fourth"
                    | "tohttp"
                    | "pinned"
                    | "direct"
                    | "chain"
                    | "worker_quota"
                    | "worker_team_bound"
            ) {
                "quota"
            } else {
                mode
            },
            root.join("first.json"),
        ),
        (
            LlmProviderKind::ClaudeCodeAcp,
            if mode == "authwait" {
                "auth"
            } else if matches!(
                mode,
                "exhaust" | "fourth" | "directwait" | "chain" | "named_quota"
            ) {
                "quota"
            } else {
                "success"
            },
            root.join("second.json"),
        ),
    ] {
        settings.router.prefs_mut(kind).enabled = true;
        let cfg = settings.provider_mut(kind);
        cfg.model_id = "default".into();
        cfg.acp_command = format!(
            "\"{}\" -u \"{}\" {adapter_mode} \"{}\"",
            python.display(),
            script.display(),
            log.display()
        );
    }
    #[cfg(unix)]
    if matches!(mode, "native_claude" | "native_codex") {
        use std::os::unix::fs::PermissionsExt;
        let (kind, name) = if mode == "native_claude" {
            (LlmProviderKind::ClaudeCodeAcp, "claude")
        } else {
            settings.active_provider = LlmProviderKind::CodexAcp;
            (LlmProviderKind::CodexAcp, "codex")
        };
        let bin = root.join(name);
        std::fs::write(&bin, NATIVE_LIMIT).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        settings.provider_mut(kind).acp_command = format!("\"{}\"", bin.display());
    }
    if api_first {
        settings.router.prefs_mut(LlmProviderKind::CodexAcp).enabled = false;
    }
    if matches!(mode, "tohttp" | "initialwait" | "initialcancel") {
        settings
            .router
            .prefs_mut(LlmProviderKind::ClaudeCodeAcp)
            .enabled = false;
    }
    if matches!(mode, "exhaust" | "fourth" | "chain") {
        settings
            .router
            .prefs_mut(LlmProviderKind::CursorAcp)
            .enabled = true;
        let cfg = settings.provider_mut(LlmProviderKind::CursorAcp);
        cfg.model_id = "default".into();
        cfg.acp_command = format!(
            "\"{}\" -u \"{}\" quota \"{}\"",
            python.display(),
            script.display(),
            root.join("third.json").display()
        );
    }
    if mode == "chain" {
        let cfg = settings.provider_mut(LlmProviderKind::CursorAcp);
        cfg.acp_command = cfg.acp_command.replace(" quota ", " success ");
    }
    // Keep all quota probes offline in this test process so host CLI logins never overwrite
    // synthetic test snapshots.
    settings.router.read_claude_code_usage = false;
    settings.router.read_codex_cli_usage = false;
    settings.router.read_antigravity_usage = false;
    settings.provider_mut(LlmProviderKind::OpenRouter).base_url = "http://127.0.0.1:1/v1".into();
    let (tx, rx) = mpsc::channel();
    let (approval_tx, approval_rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let acp = crate::agent::acp::AcpManager::spawn();
    let mut session_key = format!("routing-test-{}", root.display());
    if matches!(mode, "lead") {
        session_key.push_str("#lead");
    } else if matches!(
        mode,
        "worker" | "worker_quota" | "worker_team_bound" | "worker_full"
    ) {
        session_key.push_str("#worker");
    }
    let executor = AgentExecutor::new().unwrap();
    let handle = spawn_agent_run(
        &executor,
        AgentRunRequest {
            settings,
            tunnels: crate::compute::TunnelManager::spawn(),
            acp: acp.clone(),
            mcp: crate::agent::mcp::McpManager::new(),
            acp_session_key: session_key.clone(),
            cwd: if matches!(mode, "assistant" | "native_codex") {
                let dir = crate::assistant::chats_dir();
                std::fs::create_dir_all(&dir).unwrap();
                dir
            } else {
                root.clone()
            },
            chat_for_history: vec![user(if mode == "direct_subscription" {
                "Fix the parser"
            } else if api_first {
                "Use OpenAI API for this task"
            } else if mode == "image" {
                "Generează o imagine cu o pisică pe lună"
            } else if matches!(
                mode,
                "pinned" | "lead" | "worker" | "solo" | "native_claude" | "named_quota"
            ) {
                "foloseste claude care sunt stirile de azi?"
            } else if matches!(
                mode,
                "direct"
                    | "direct_full"
                    | "worker_full"
                    | "directwait"
                    | "authwait"
                    | "initialwait"
                    | "initialcancel"
                    | "chain"
                    | "worker_quota"
                    | "worker_team_bound"
            ) {
                "Fix the parser"
            } else if exclusive {
                "Folosește doar Codex pentru asta"
            } else {
                "Folosește Codex pentru asta"
            })],
            approval_rx,
            cancel: cancel.clone(),
            wire_candidate: None,
            chars_per_token: 4.0,
            plan_mode: plan,
            evidence_mode: false.into(),
            undo_journal: Arc::new(std::sync::Mutex::new(Default::default())),
            steer: Default::default(),
        },
        tx,
    );
    let mut events = Vec::new();
    let timeout = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            while let Ok(event) = rx.try_recv() {
                if matches!(event, AgentEvent::ApprovalRequest { .. }) {
                    let _ = approval_tx.send(ApprovalDecision::Approve);
                }
                if stop && matches!(event, AgentEvent::TextDelta(_)) {
                    cancel.store(true, Ordering::SeqCst);
                }
                let done = matches!(event, AgentEvent::Finished(_));
                events.push(event);
                if done {
                    return;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    if timeout.is_err() {
        cancel.store(true, Ordering::SeqCst);
        handle.abort();
    }
    timeout.expect("router fixture timed out");
    handle.await.unwrap();
    if matches!(
        mode,
        "preferred_full" | "worker_full" | "direct_full" | "pinned_full"
    ) {
        assert!(
            !root.join("first.json").exists(),
            "exhausted provider was launched for {mode}"
        );
        crate::router::quota::clear_snapshot_for_tests(LlmProviderKind::CodexAcp);
    }
    acp.close(&session_key);
    let replay = if matches!(mode, "tohttp" | "fourth") {
        let requests = server.as_ref().unwrap().received_requests().await.unwrap();
        String::from_utf8(requests.last().unwrap().body.clone()).unwrap()
    } else if mode == "native_claude" {
        std::fs::read_to_string(root.join("first.json")).unwrap_or_default()
    } else {
        std::fs::read_to_string(root.join("second.json")).unwrap_or_default()
    };
    let _ = std::fs::remove_dir_all(root);
    for kind in [
        LlmProviderKind::CodexAcp,
        LlmProviderKind::ClaudeCodeAcp,
        LlmProviderKind::CursorAcp,
    ] {
        crate::router::quota::clear_cooldown(kind);
    }
    (events, replay)
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_quota_interrupts_unfinished_commands_and_continues() {
    let _guard = crate::router::quota::TEST_LOCK.lock().await;
    for mode in ["native_claude", "native_codex"] {
        let (events, replay) = run_case(mode, false, false, false).await;
        if mode == "native_codex" {
            assert!(!events.iter().any(|e| matches!(
                e,
                AgentEvent::ApprovalRequest { .. } | AgentEvent::ElicitationRequest { .. }
            )));
        }
        assert!(
            matches!(
                events.last(),
                Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
            ),
            "{mode}: {events:?}"
        );
        assert!(
            replay.contains("test-build") && replay.contains("Interrupted"),
            "{mode}: {events:?} {replay}"
        );
        assert!(events.iter().any(|e| matches!(e, AgentEvent::ToolUpdate(u) if u.tool_call_id == "cmd" && u.metadata.status == ToolStatus::Interrupted)));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, AgentEvent::ToolUpdate(u) if u.tool_call_id == "todo1"))
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_failover_replays_progress_preserves_permissions_and_stops_safely() {
    let _quota_guard = crate::router::quota::TEST_LOCK.lock().await;
    for mode in ["preferred_full", "direct_full", "worker_full"] {
        let (events, _) = run_case(mode, false, false, false).await;
        assert!(
            matches!(
                events.last(),
                Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
            ),
            "{mode}: {events:?}"
        );
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Routed(n) if n.provider == LlmProviderKind::ClaudeCodeAcp)), "{mode}: {events:?}");
    }
    for mode in ["pinned_full", "preferred_full"] {
        let (events, _) = run_case(mode, true, false, false).await;
        assert!(
            matches!(events.last(), Some(AgentEvent::Finished(AgentOutcome::Failed { error })) if error.contains("Earliest known retry")),
            "{events:?}"
        );
    }
    // Provider directives in user/worker text never reroute the lead or a worker.
    for mode in ["lead", "worker", "solo"] {
        let (events, second_prompt) = run_case(mode, false, false, false).await;
        assert!(second_prompt.is_empty(), "{mode}: {second_prompt}");
        assert!(
            events.iter().all(|e| !matches!(e, AgentEvent::Routed(_))),
            "{mode}: {events:?}"
        );
        assert!(
            matches!(
                events.last(),
                Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
            ),
            "{mode}: {events:?}"
        );
    }
    // When a worker's assigned subscription hits quota mid-turn, it fails over to another
    // enabled subscription on the orchestrator team regardless of its specialization note.
    let (events, second_prompt) = run_case("worker_quota", false, false, false).await;
    assert!(
        !second_prompt.is_empty(),
        "worker should fail over to Claude"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Routed(note) if note.provider == LlmProviderKind::ClaudeCodeAcp)),
        "{events:?}"
    );
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
        ),
        "{events:?}"
    );
    // A worker hitting quota never escapes to a team slot that was disabled in Settings.
    let (events, second_prompt) = run_case("worker_team_bound", false, false, false).await;
    assert!(second_prompt.is_empty(), "{second_prompt}");
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Finished(AgentOutcome::Failed { .. }))
        ),
        "{events:?}"
    );
    let (events, replay) = run_case("quota", false, false, false).await;
    let routes: Vec<_> = events
        .iter()
        .filter_map(|e| {
            if let AgentEvent::Routed(note) = e {
                Some(note.provider)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        routes,
        [LlmProviderKind::CodexAcp, LlmProviderKind::ClaudeCodeAcp]
    );
    assert!(
        replay.contains("Parser updated.")
            && replay.contains("tests passed")
            && replay.contains("Original request")
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::ApprovalRequest { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta(t) if t == "Permission yes"))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolUpdate(t) if t.tool_call_id == "edit-1"))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolUpdate(t) if t.tool_call_id == "route-2:edit-1"))
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::Finished(_)))
            .count(),
        1
    );
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
    ));

    let (events, replay) = run_case("assistant", false, false, false).await;
    assert!(replay.contains("tests passed"), "{events:?}");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ApprovalRequest { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta(t) if t == "Permission yes"))
    );

    let (events, _) = run_case("quota", false, true, false).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ApprovalRequest { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta(t) if t == "Permission no"))
    );
    for (mode, exclusive) in [("quota", true), ("error", false), ("pending", false)] {
        let (events, replay) = run_case(mode, exclusive, false, false).await;
        assert!(
            replay.is_empty(),
            "must not switch for {mode}, exclusive={exclusive}"
        );
        assert!(matches!(
            events.last(),
            Some(AgentEvent::Finished(AgentOutcome::Failed { .. }))
        ));
    }
    // Image generation goes to Codex even when another agent would score higher.
    let (events, replay) = run_case("image", false, false, false).await;
    let routes: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Routed(n) => Some((n.provider, n.reason.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(routes.len(), 1, "{events:?}");
    assert_eq!(routes[0].0, LlmProviderKind::CodexAcp);
    assert!(routes[0].1.starts_with("Image generation needs Codex."));
    assert!(replay.is_empty());
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
    ));
    // A chat pinned to Codex still moves to the agent named in the message, without
    // ever starting Codex (its adapter would fail with a quota error).
    let (events, replay) = run_case("pinned", false, false, false).await;
    let routes: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Routed(n) => Some(n.provider),
            _ => None,
        })
        .collect();
    assert_eq!(routes, [LlmProviderKind::ClaudeCodeAcp], "{events:?}");
    assert!(replay.contains("stirile de azi"));
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
    ));
    let (events, _) = run_case("named_quota", false, false, false).await;
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
        ),
        "{events:?}"
    );
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Routed(note) if note.provider == LlmProviderKind::CodexAcp && note.failover_from.is_some())), "{events:?}");
    let (events, _) = run_case("structured", false, false, false).await;
    assert!(
        events.iter().any(
            |e| matches!(e, AgentEvent::Routed(n) if n.provider == LlmProviderKind::ClaudeCodeAcp)
        ),
        "{events:?}"
    );
    for mode in ["http", "http429", "streamquota", "tohttp", "fourth"] {
        crate::router::quota::clear_cooldown(LlmProviderKind::OpenAi);
        let (events, replay) = run_case(mode, false, false, false).await;
        let routes: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Routed(n) => Some(n.provider),
                _ => None,
            })
            .collect();
        assert_eq!(
            routes.len(),
            if mode == "fourth" { 4 } else { 2 },
            "{mode}: {events:?}"
        );
        if mode == "http429" {
            assert!(matches!(
                crate::router::quota::cooldown_left(LlmProviderKind::OpenAi),
                Some(300..=321)
            ));
        }
        if mode == "fourth" {
            assert_eq!(routes.last(), Some(&LlmProviderKind::OpenAi));
            assert!(replay.contains("tests passed"));
        }
        assert!(routes.contains(&LlmProviderKind::OpenAi));
        assert!(
            matches!(
                events.last(),
                Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
            ),
            "{mode}: {events:?}"
        );
        if mode == "tohttp" {
            assert!(replay.contains("tests passed"));
        }
    }
    crate::router::quota::clear_cooldown(LlmProviderKind::OpenAi);
    let (events, _) = run_case("direct_subscription", false, false, false).await;
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
        ),
        "{events:?}"
    );
    assert!(events.iter().any(
        |e| matches!(e, AgentEvent::Routed(note) if note.provider == LlmProviderKind::ClaudeCodeAcp)
    ));
    crate::router::quota::clear_cooldown(LlmProviderKind::OpenAi);
    let (events, _) = run_case("exhaust", false, false, false).await;
    let routes: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Routed(n) => Some(n.provider),
            _ => None,
        })
        .collect();
    assert_eq!(routes.len(), 3);
    assert_eq!(
        routes
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        3
    );
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished(AgentOutcome::Failed { .. }))
    ));
    let (events, replay) = run_case("wait", false, false, true).await;
    assert!(replay.is_empty());
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished(AgentOutcome::Cancelled))
    ));

    // An agent picked in the composer hands the turn to another ACP agent when its quota
    // runs out, keeping that agent's own model.
    let (events, replay) = run_case("direct", false, false, false).await;
    let routes: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Routed(n) => Some((**n).clone()),
            _ => None,
        })
        .collect();
    assert_eq!(routes.len(), 1, "{events:?}");
    assert_eq!(routes[0].provider, LlmProviderKind::ClaudeCodeAcp);
    assert!(routes[0].direct);
    assert!(
        routes[0]
            .failover_from
            .as_deref()
            .is_some_and(|f| f.contains("usage limit"))
    );
    assert!(replay.contains("Parser updated.") && replay.contains("Fix the parser"));
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
    ));
    let (events, _) = run_case("chain", false, false, false).await;
    let final_route = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Routed(note) => Some(note),
            _ => None,
        })
        .next_back()
        .unwrap();
    assert_eq!(final_route.provider, LlmProviderKind::CursorAcp);
    assert_eq!(
        final_route.interrupted_providers,
        [LlmProviderKind::CodexAcp, LlmProviderKind::ClaudeCodeAcp]
    );
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
    ));
    let (events, _) = run_case("initialcancel", false, false, true).await;
    crate::router::quota::set_snapshot_for_tests(LlmProviderKind::CodexAcp, Default::default());
    assert!(
        events.iter().any(
            |e| matches!(e, AgentEvent::TextDelta(t) if t.contains("Continuing automatically"))
        )
    );
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished(AgentOutcome::Cancelled))
    ));
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::Routed(_))));
    // A setup failure on the replacement must not prevent waiting for the first agent.
    // Initial Router selection must also wait when no provider has quota yet.
    for mode in ["authwait", "initialwait"] {
        let (events, _) = run_case(mode, false, false, false).await;
        crate::router::quota::set_snapshot_for_tests(LlmProviderKind::CodexAcp, Default::default());
        assert!(
            events.iter().any(
                |e| matches!(e, AgentEvent::TextDelta(t) if t.contains("Continuing automatically"))
            ),
            "{mode}: {events:?}"
        );
        assert!(
            matches!(
                events.last(),
                Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
            ),
            "{mode}: {events:?}"
        );
        let routes: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Routed(note) => Some(note.provider),
                _ => None,
            })
            .collect();
        if mode == "authwait" {
            assert_eq!(
                routes,
                [LlmProviderKind::ClaudeCodeAcp, LlmProviderKind::CodexAcp]
            );
        } else {
            assert_eq!(routes, [LlmProviderKind::CodexAcp]);
        }
    }
    // With every agent out of quota the turn waits for the first reset, then continues on
    // the picked agent.
    let (events, _) = run_case("directwait", false, false, false).await;
    crate::router::quota::set_snapshot_for_tests(LlmProviderKind::CodexAcp, Default::default());
    assert!(
        events.iter().any(
            |e| matches!(e, AgentEvent::TextDelta(t) if t.contains("Every agent is out of quota"))
        ),
        "{events:?}"
    );
    let routes: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Routed(n) => Some(n.provider),
            _ => None,
        })
        .collect();
    assert_eq!(
        routes,
        [LlmProviderKind::ClaudeCodeAcp, LlmProviderKind::CodexAcp]
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta(t) if t == "Permission yes"))
    );
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
    ));
    // Leave the process-wide quota board clean for other tests.
    for provider in [
        LlmProviderKind::OpenAi,
        LlmProviderKind::ClaudeCodeAcp,
        LlmProviderKind::CodexAcp,
        LlmProviderKind::AntigravityAcp,
    ] {
        crate::router::quota::clear_cooldown(provider);
        crate::router::quota::clear_snapshot_for_tests(provider);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lead_skips_exhausted_provider_without_launching_it() {
    let _quota_guard = crate::router::quota::TEST_LOCK.lock().await;
    crate::secrets::use_mock_store();
    for kind in [LlmProviderKind::CodexAcp, LlmProviderKind::ClaudeCodeAcp] {
        crate::router::quota::clear_cooldown(kind);
        crate::router::quota::clear_snapshot_for_tests(kind);
    }
    let root = std::env::temp_dir().join(format!(
        "oxi-routing-lead-preexhaust-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("adapter.py");
    std::fs::write(&script, ADAPTER).unwrap();

    let mut settings = AppSettings {
        active_provider: LlmProviderKind::Orchestrator,
        ..Default::default()
    };
    settings.orchestrator.lead_provider = LlmProviderKind::CodexAcp;
    settings.orchestrator.workers = vec![
        crate::settings::WorkerSlot {
            provider: LlmProviderKind::CodexAcp,
            model: String::new(),
            note: "lead".into(),
            enabled: true,
        },
        crate::settings::WorkerSlot {
            provider: LlmProviderKind::ClaudeCodeAcp,
            model: String::new(),
            note: "worker".into(),
            enabled: true,
        },
    ];
    settings.router.use_jev = false;
    settings.router.failover = true;
    settings.require_write_edit_approval = true;
    for kind in LlmProviderKind::ALL {
        settings.router.prefs_mut(kind).enabled = false;
    }
    let python = crate::agent::test_python_executable();
    let first_log = root.join("first.json");
    let second_log = root.join("second.json");
    for (kind, adapter_mode, log) in [
        (LlmProviderKind::CodexAcp, "quota", &first_log),
        (LlmProviderKind::ClaudeCodeAcp, "success", &second_log),
    ] {
        settings.router.prefs_mut(kind).enabled = true;
        let cfg = settings.provider_mut(kind);
        cfg.model_id = "default".into();
        cfg.acp_command = format!(
            "\"{}\" -u \"{}\" {adapter_mode} \"{}\"",
            python.display(),
            script.display(),
            log.display()
        );
    }
    settings.router.read_claude_code_usage = false;
    settings.router.read_codex_cli_usage = false;
    settings.router.read_antigravity_usage = false;
    settings.provider_mut(LlmProviderKind::OpenRouter).base_url = "http://127.0.0.1:1/v1".into();

    // Mark the Orchestrator lead (CodexAcp) as already at 100% quota before the turn starts.
    crate::router::quota::set_snapshot_for_tests(
        LlmProviderKind::CodexAcp,
        crate::router::quota::QuotaSnapshot {
            windows: vec![crate::router::quota::UsageWindow {
                label: "5h".into(),
                used_pct: 100.0,
                resets_at: Some(crate::router::quota::now_secs() + 3600),
                model_scope: None,
            }],
            limit_reached: true,
            ..Default::default()
        },
    );

    let (tx, rx) = mpsc::channel();
    let (approval_tx, approval_rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let acp = crate::agent::acp::AcpManager::spawn();
    let session_key = format!("routing-test-{}#lead", root.display());
    let executor = AgentExecutor::new().unwrap();
    let handle = spawn_agent_run(
        &executor,
        AgentRunRequest {
            settings,
            tunnels: crate::compute::TunnelManager::spawn(),
            acp: acp.clone(),
            mcp: crate::agent::mcp::McpManager::new(),
            acp_session_key: session_key.clone(),
            cwd: root.clone(),
            chat_for_history: vec![user("Fix the parser")],
            approval_rx,
            cancel: cancel.clone(),
            wire_candidate: None,
            chars_per_token: 4.0,
            plan_mode: false,
            evidence_mode: false.into(),
            undo_journal: Arc::new(std::sync::Mutex::new(Default::default())),
            steer: Default::default(),
        },
        tx,
    );
    let mut events = Vec::new();
    let timeout = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            while let Ok(event) = rx.try_recv() {
                if matches!(event, AgentEvent::ApprovalRequest { .. }) {
                    let _ = approval_tx.send(ApprovalDecision::Approve);
                }
                let done = matches!(event, AgentEvent::Finished(_));
                events.push(event);
                if done {
                    return;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    if timeout.is_err() {
        cancel.store(true, Ordering::SeqCst);
        handle.abort();
    }
    timeout.expect("lead pre-exhausted fixture timed out");
    handle.await.unwrap();
    acp.close(&session_key);

    let first_written = first_log.exists();
    let second_written = second_log.exists();
    let _ = std::fs::remove_dir_all(root);
    for kind in [LlmProviderKind::CodexAcp, LlmProviderKind::ClaudeCodeAcp] {
        crate::router::quota::clear_cooldown(kind);
        crate::router::quota::clear_snapshot_for_tests(kind);
    }

    assert!(
        !first_written,
        "exhausted lead CodexAcp should never have been launched"
    );
    assert!(
        second_written,
        "fallback ClaudeCodeAcp should have handled the turn"
    );
    let routes: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Routed(note) => Some((**note).clone()),
            _ => None,
        })
        .collect();
    assert_eq!(routes.len(), 1, "{events:?}");
    assert_eq!(routes[0].provider, LlmProviderKind::ClaudeCodeAcp);
    assert!(
        routes[0]
            .failover_from
            .as_deref()
            .is_some_and(|f| f.contains("usage limit reached")),
        "{routes:?}"
    );
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Finished(AgentOutcome::Success { .. }))
        ),
        "{events:?}"
    );
}

#[test]
fn composer_pick_falls_back_to_agents_the_chat_used_first() {
    let mut reply = user("");
    reply.role = MsgRole::Assistant;
    reply.route = Some(Box::new(RouteNote::direct(
        LlmProviderKind::CopilotAcp,
        "m",
        "",
    )));
    let order = acp_fallback_order(LlmProviderKind::CodexAcp, &[user("hi"), reply]);
    assert_eq!(
        order[..2],
        [LlmProviderKind::CodexAcp, LlmProviderKind::CopilotAcp]
    );
    assert!(order.iter().all(|k| k.is_acp()));
    assert_eq!(
        order.len(),
        LlmProviderKind::ALL.iter().filter(|k| k.is_acp()).count()
    );
}
