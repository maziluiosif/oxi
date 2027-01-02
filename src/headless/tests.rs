use super::*;

/// A fake agent in Claude Code's place: replies `mode=<its mode option>` to every prompt.
const FAKE_AGENT: &str = r#"
import json, sys
mode = 'default'
def send(v):
    print(json.dumps(dict(jsonrpc='2.0', **v)), flush=True)
def options():
    return [dict(id='mode', name='Mode', category='mode', type='select', currentValue=mode,
        options=[dict(value='default', name='Manual'), dict(value='bypassPermissions', name='Bypass')])]
for line in sys.stdin:
    m = json.loads(line)
    method = m.get('method')
    if method == 'initialize':
        send(dict(id=m['id'], result=dict(protocolVersion=1, agentCapabilities={})))
    elif method == 'session/new':
        send(dict(id=m['id'], result=dict(sessionId='fake', configOptions=options())))
    elif method == 'session/set_config_option':
        mode = m['params']['value']
        send(dict(id=m['id'], result=dict(configOptions=options())))
    elif method == 'session/prompt':
        send(dict(method='session/update', params=dict(sessionId='fake', update=dict(
            sessionUpdate='agent_message_chunk', content=dict(type='text', text='mode=' + mode)))))
        send(dict(id=m['id'], result=dict(stopReason='end_turn')))
    elif 'id' in m:
        send(dict(id=m['id'], result={}))
"#;

/// Handle what the fake agents send until `done`.
fn serve_until(
    server: &mut Server,
    rx: &mpsc::Receiver<Input>,
    mut done: impl FnMut(&Server) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(server) {
        assert!(Instant::now() < deadline, "timed out");
        if let Ok(input) = rx.recv_timeout(Duration::from_millis(20)) {
            server.handle(input);
        }
        server.follow_delegations();
    }
}

/// [`fake_agent_server`] with its project registered and an assistant chat that answered once.
/// Returns the server, the project, the assistant's chat and its mailbox.
pub(super) fn assistant_server(
    tx: Sender<Input>,
    rx: &mpsc::Receiver<Input>,
    name: &str,
) -> (Server, String, String, PathBuf) {
    crate::app_dirs::isolate_assistant_dir(name);
    let (mut server, project) = fake_agent_server(tx, name);
    let claude = server.settings.provider(LlmProviderKind::ClaudeCodeAcp);
    server.assistant.config = Some(SessionConfig::from_provider(claude));
    server.settings.acp_workspace_preferences.clear();
    server
        .settings
        .workspaces
        .push(serde_json::from_value(json!({"root_path": project})).unwrap());
    let info = server.assistant_get().unwrap();
    let sent = server
        .send_prompt(&json!({"root": info["root"], "text": "hi"}))
        .unwrap();
    let chat = sent["chat"].as_str().unwrap().to_string();
    serve_until(&mut server, rx, |s| s.chats[&chat].run.is_none());
    let key = acp_session_key_for(&chat, server.chats[&chat].session.config.as_ref());
    let dir = crate::delegation::dir_for(&key);
    assert!(crate::assistant::is_mailbox(&dir));
    (server, project, chat, dir)
}

fn asked(server: &Server, chat: &str) -> Vec<String> {
    let messages = &server.chats[chat].session.messages;
    let users = messages.iter().filter(|m| m.role == MsgRole::User);
    users.map(|m| m.text.clone()).collect()
}

fn start_work(server: &mut Server, dir: &Path, project: &str) -> String {
    let work =
        json!({"project": project, "prompt": "Fix it", "title": "Fix", "provider": "claude"});
    server
        .assistant_call(dir, crate::assistant::START_WORK, &work)
        .unwrap();
    let task = server.delegations.last().unwrap();
    task.status.chat.clone().unwrap()
}

/// A stopped or failed turn takes the user's own waiting messages with it, never a report.
#[test]
fn reports_and_scheduled_runs_outlive_a_stopped_turn() {
    let (tx, rx) = mpsc::channel();
    let (mut server, _, chat, _) = assistant_server(tx, &rx, "headless-queue-survives");
    let root = server.chats[&chat].root.clone();
    let report = "[Delegated task] Task t1 (x): completed.\n\nReport:\nAll good";
    let steered = "[Delegated task] Task t2 (x): completed.\n\nReport:\nAlso good";
    for text in ["one", "typed behind it"] {
        server
            .send_prompt(&json!({"root": root, "chat": chat, "text": text}))
            .unwrap();
    }
    let live = server.chats.get_mut(&chat).unwrap();
    live.queued
        .push_back(Prompt::internal(report.into(), Origin::System));
    live.run.as_ref().unwrap().steer.push(steered.into());
    server.cancel(&json!({"chat": chat})).unwrap();
    server.finish_turn(&chat, crate::agent::AgentOutcome::Cancelled);
    serve_until(&mut server, &rx, |s| {
        s.chats[&chat].run.is_none() && s.chats[&chat].queued.is_empty()
    });
    assert_eq!(&asked(&server, &chat)[1..], ["one", steered, report]);
}

/// Work the user stopped in its own chat is not reported as done, and can be resumed.
#[test]
fn a_task_stopped_in_its_chat_is_cancelled_and_resumes_in_place() {
    let (tx, rx) = mpsc::channel();
    let (mut server, project, chat, dir) = assistant_server(tx, &rx, "headless-stopped-task");
    let worker = start_work(&mut server, &dir, &project);
    assert!(server.chats[&worker].unattended);
    server.cancel(&json!({"chat": worker})).unwrap();
    server.finish_turn(&worker, crate::agent::AgentOutcome::Cancelled);
    server.follow_delegations();
    assert!(
        !server.delegations[0].status.state.ended(),
        "the user may still send it in another direction"
    );
    server.chats.get_mut(&worker).unwrap().last_event = Instant::now() - Duration::from_secs(60);
    server.follow_delegations();
    let task = &server.delegations[0];
    assert_eq!(task.status.state, crate::delegation::TaskState::Cancelled);
    assert!(server.chats[&chat].run.is_none(), "no turn about it");
    let note = server.interrupted_assistant_tasks_note();
    assert!(note.contains("\"Fix\" stopped"), "{note}");

    let listed = server.list_delegations(&json!({}))["tasks"][0].clone();
    assert_eq!(listed["resumable"], true);
    let named = json!({"parent": listed["parent"], "task": listed["status"]["task"]});
    server.rpc_resume_delegation(&named).unwrap();
    assert_eq!(server.delegations.len(), 1, "it replaces the stopped one");
    let resumed = server.delegations[0].status.chat.clone();
    assert_eq!(resumed.as_deref(), Some(worker.as_str()));
    serve_until(&mut server, &rx, |s| asked(s, &chat).len() == 2);
    let state = server.delegations[0].status.state;
    assert_eq!(state, crate::delegation::TaskState::Completed);
}

/// Stopping a task that waits behind the user's own message leaves that message running, and a
/// task's report does not wait for what the user asks after it.
#[test]
fn a_task_shares_its_chat_with_the_user() {
    let (tx, rx) = mpsc::channel();
    let (mut server, project, _, dir) = assistant_server(tx, &rx, "headless-shared-chat");
    let sent = server
        .send_prompt(&json!({"root": project, "text": "mine"}))
        .unwrap();
    let shared = sent["chat"].as_str().unwrap().to_string();
    let short = Path::new(&shared).file_stem().unwrap().to_str().unwrap();
    let message = json!({"chat": short, "text": "And the tests"});
    server
        .assistant_call(&dir, crate::assistant::MESSAGE_CHAT, &message)
        .unwrap();
    server.follow_delegations();
    let listed = server.list_delegations(&json!({}));
    assert_eq!(
        listed["tasks"][0]["activity"],
        "waiting for the chat to be free"
    );
    let listed = &listed["tasks"][0];
    let named = json!({"parent": listed["parent"], "task": listed["status"]["task"]});
    server.rpc_cancel_delegation(&named).unwrap();
    let live = &server.chats[&shared];
    assert!(live.queued.is_empty());
    let run = live.run.as_ref().expect("the user's turn goes on");
    assert!(!run.cancel.load(Ordering::SeqCst));
    serve_until(&mut server, &rx, |s| s.chats[&shared].run.is_none());

    server
        .assistant_call(&dir, crate::assistant::MESSAGE_CHAT, &message)
        .unwrap();
    server
        .send_prompt(&json!({"root": project, "chat": shared, "text": "another thing"}))
        .unwrap();
    let over = |s: &Server| {
        let turn = s.chats[&shared].task_turn.as_ref().unwrap();
        turn.ended.is_some()
    };
    while !over(&server) {
        server.handle(rx.recv_timeout(Duration::from_secs(20)).unwrap());
    }
    assert!(server.chats[&shared].run.is_some(), "the user's next turn");
    server.follow_delegations();
    let task = server.delegations.last().unwrap();
    assert_eq!(task.status.state, crate::delegation::TaskState::Completed);
    let result = task.status.result.as_deref();
    assert_eq!(result, Some("mode=default"));
}

/// A server whose chats run [`FAKE_AGENT`], with settings pinned so it stays, and the
/// workspace `name` its chats run in. A test that runs a turn holds `quota::TEST_LOCK`: others
/// give this provider a process-wide cooldown, and the turn would go to a real one.
pub(super) fn fake_agent_server(tx: Sender<Input>, name: &str) -> (Server, String) {
    crate::secrets::use_mock_store();
    let root = crate::app_dirs::test_root().join(name);
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("agent.py");
    std::fs::write(&script, FAKE_AGENT).unwrap();
    let mut server = Server::new(tx, AgentExecutor::new().unwrap(), false);
    server.settings_pinned = true;
    let kind = LlmProviderKind::ClaudeCodeAcp;
    server.settings.active_provider = kind;
    server.settings.provider_mut(kind).acp_command = format!(
        "{} {}",
        crate::agent::test_python_executable().display(),
        script.display()
    );
    let root = root.canonicalize().unwrap().to_string_lossy().to_string();
    (server, root)
}

#[test]
fn a_retransmitted_prompt_is_recognized_and_a_lost_turn_is_reported() {
    let server = || {
        let (tx, _rx) = mpsc::channel();
        fake_agent_server(tx, "headless-retransmit")
    };
    let (mut first, root) = server();
    let sent = first
        .send_prompt(&json!({"root": root, "text": "hello", "requestId": "r1"}))
        .unwrap();
    let chat = sent["chat"].as_str().unwrap().to_string();
    assert!(sent.get("duplicate").is_none());
    // The reply was lost, so the client does not know the chat yet and sends it again.
    let again = first
        .send_prompt(&json!({"root": root, "text": "hello", "requestId": "r1"}))
        .unwrap();
    assert_eq!(
        (again["chat"].as_str(), again["duplicate"].as_bool()),
        (Some(chat.as_str()), Some(true))
    );
    // The server process goes away with the turn running.
    drop(first);

    let (mut second, _) = server();
    let again = second
        .send_prompt(&json!({"root": root, "chat": chat, "text": "hello", "requestId": "r1"}))
        .unwrap();
    assert_eq!(
        again["duplicate"], true,
        "the chat's journal remembers the request"
    );
    assert_eq!(again["running"], false);
    let reloaded = second.load_chat(&root, &chat).unwrap();

    let note = crate::model::last_answer(&reloaded.session.messages).unwrap_or_default();
    assert!(note.contains("*Interrupted:"), "{note}");
    let _ = std::fs::remove_file(&chat);
    let _ = std::fs::remove_file(session_store::run_journal::path_for(&chat));
}

/// A remote client's picks reach the agent on the server, the bug being a composer showing
/// "Bypass permissions" over an agent that stayed in its default mode and kept asking.
#[test]
fn agent_options_picked_in_a_client_reach_the_agent_on_the_server() {
    let _quota_guard = crate::router::quota::TEST_LOCK.blocking_lock();
    let (tx, rx) = mpsc::channel();
    let (mut server, root) = fake_agent_server(tx.clone(), "headless-agent-options");
    config_options::set_listener(move |chat, options| {
        let _ = tx.send(Input::AgentOptions {
            chat: chat.to_owned(),
            options: options.to_vec(),
        });
    });
    // Serves the server until the chat's turn is over; returns the option lists published.
    fn finish_turn(
        server: &mut Server,
        rx: &mpsc::Receiver<Input>,
        chat: &str,
    ) -> Vec<Vec<AcpConfigOption>> {
        let mut published = Vec::new();
        while server.chats[chat].run.is_some() {
            match rx
                .recv_timeout(Duration::from_secs(20))
                .expect("agent hung")
            {
                Input::AgentOptions { chat: of, options } if of == chat => published.push(options),
                input => {
                    server.handle(input);
                }
            }
        }
        published
    }
    let reply = |server: &Server, chat: &str| {
        let last = server.chats[chat].session.messages.last().unwrap();
        message_json(last).to_string()
    };

    // Picked before the chat existed: arrives with its first prompt.
    let sent = server
        .send_prompt(&json!({
            "root": root, "text": "one",
            "agent_options": [{"id": "mode", "value": "bypassPermissions"}],
        }))
        .unwrap();
    let chat = sent["chat"].as_str().unwrap().to_string();
    let published = finish_turn(&mut server, &rx, &chat);
    let text = reply(&server, &chat);
    assert!(text.contains("mode=bypassPermissions"), "{text}");
    let last = published
        .last()
        .expect("the agent's options were published");
    assert!(matches!(
        &last[0].kind,
        config_options::AcpConfigKind::Select { current, .. } if current == "bypassPermissions"
    ));

    // Picked while the agent runs: set on it, not only shown.
    let (done_tx, done_rx) = mpsc::channel();
    let command = server.agent_command(&chat);
    server.apply_agent_option(&chat, &command, "mode".into(), json!("default"), move |r| {
        let _ = done_tx.send(r);
    });
    done_rx
        .recv_timeout(Duration::from_secs(20))
        .unwrap()
        .unwrap();
    server
        .send_prompt(&json!({"root": root, "chat": chat, "text": "two"}))
        .unwrap();
    finish_turn(&mut server, &rx, &chat);
    let text = reply(&server, &chat);
    assert!(text.contains("mode=default"), "{text}");

    let snapshot = server
        .get_chat(&json!({"root": root, "chat": chat}))
        .unwrap();
    assert_eq!(snapshot["agent_options"][0]["id"], "mode");
    server.acp.close(&chat);
}

#[test]
fn head_and_tail_cut_on_char_boundaries() {
    assert_eq!(head("ăîșț", 2), ("ăî", true));
    assert_eq!(head("ab", 5), ("ab", false));
    assert_eq!(tail("ăîșț", 2), ("șț", true));
    assert_eq!(tail("ab", 2), ("ab", false));
}

#[test]
fn tool_subject_prefers_the_command_or_path() {
    let args = json!({"command": "cargo test\n--all", "timeout": 5});
    assert_eq!(tool_subject("bash", Some(&args)), "cargo test");
    let args = json!({"path": "src/main.rs"});
    assert_eq!(tool_subject("read", Some(&args)), "src/main.rs");
    assert_eq!(tool_subject("read", None), "");
}

#[test]
fn streaming_reply_serializes_blocks_in_order() {
    let mut reply = ChatMessage::streaming_assistant(None);
    reply.append_thinking("plan");
    reply.begin_text_block();
    reply.append_answer("Hello");
    reply.start_tool("bash", Some("t1"), Some(&json!({"command": "ls"})));
    let value = message_json(&reply);
    let blocks = value["blocks"].as_array().unwrap();
    assert_eq!(blocks[0]["type"], "thinking");
    assert_eq!(blocks[1]["text"], "Hello");
    assert_eq!(blocks[2]["title"], "ls");
    assert_eq!(blocks[2]["status"], "in_progress");
    assert_eq!(value["streaming"], true);
}

#[test]
fn evidence_reports_reach_headless_clients_with_their_claims() {
    let mut reply = ChatMessage::streaming_assistant(None);
    reply.evidence = Some(Box::new(crate::evidence::EvidenceReport {
        stale: false,
        workspace: None,
        turn: "turn".into(),
        requested: true,
        submitted: true,
        summary: "Verified".into(),
        claims: vec![crate::evidence::Claim {
            text: "Check passed".into(),
            evidence: vec!["e1".into()],
        }],
        ..Default::default()
    }));
    let value = message_json(&reply);
    assert_eq!(value["evidence"]["summary"], "Verified");
    assert_eq!(value["evidence"]["claims"][0]["evidence"], json!(["e1"]));
}

#[test]
fn user_messages_hide_mention_context() {
    let dir = std::env::temp_dir().join(format!("oxi-headless-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "content").unwrap();
    let expanded = crate::app::mentions::expand_at_mentions("look at @a.txt", &dir);
    assert_ne!(expanded, "look at @a.txt");
    let value = message_json(&ChatMessage::user(&expanded, &[]));
    assert_eq!(value["text"], "look at @a.txt");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn files_are_saved_in_the_workspace_with_their_text() {
    use base64::Engine as _;
    let root = std::env::temp_dir().join(format!("oxi-attach-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&root).unwrap();
    let root_str = root.to_string_lossy().to_string();
    let send = |name: &str, bytes: &[u8]| {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        match file_attachment(&root_str, &json!({"name": name, "file": data})).unwrap() {
            UserAttachment::Text { name, text } => (name, text),
            UserAttachment::Image { .. } => panic!("a file is not an image"),
        }
    };
    let (name, text) = send("../notes.csv", b"a,b\n1,2\n");
    assert_eq!(name, "notes.csv");
    assert!(text.contains("`.oxi/attachments/notes.csv`"), "{text}");
    assert!(text.ends_with("Its text:\n\na,b\n1,2\n"), "{text}");
    assert_eq!(
        std::fs::read(root.join(".oxi/attachments/notes.csv")).unwrap(),
        b"a,b\n1,2\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join(".oxi/attachments/.gitignore")).unwrap(),
        "*\n"
    );
    // Same name again: a new file next to it, not over it.
    let (_, text) = send("notes.csv", b"other");
    assert!(text.contains("`.oxi/attachments/notes-2.csv`"), "{text}");
    let (_, text) = send("scan.bin", &[0, 1, 2]);
    assert!(text.contains("could not read its text"), "{text}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn attachment_names_are_safe() {
    assert_eq!(
        attachment_file_name("C:\\Users\\a\\Q3 report.pdf"),
        "Q3 report.pdf"
    );
    assert_eq!(attachment_file_name("what?.docx"), "what_.docx");
    assert_eq!(attachment_file_name(".."), "attachment");
    assert_eq!(attachment_file_name(""), "attachment");
    let long = format!("{}.xlsx", "x".repeat(300));
    assert_eq!(
        attachment_file_name(&long),
        format!("{}.xlsx", "x".repeat(100))
    );
}

#[test]
fn image_attachments_round_trip_as_base64() {
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3]);
    let image = attachment_param(&json!({"mime": "image/png", "data": data}));
    assert!(
        matches!(&image, Some(UserAttachment::Image { mime, data }) if mime == "image/png" && data == &[1, 2, 3])
    );
    assert!(attachment_param(&json!({"mime": "text/plain", "data": data})).is_none());
    let text = attachment_param(&json!({"name": "a", "text": "b"}));
    assert!(matches!(text, Some(UserAttachment::Text { .. })));

    let message = ChatMessage::user("look", &[image.unwrap()]);
    let value = message_json(&message);
    assert_eq!(value["images"][0]["index"], 0);
    assert_eq!(value["images"][0]["mime"], "image/png");
}

#[test]
fn git_ops_need_their_parameters() {
    use crate::git::GitOp;
    assert!(matches!(git_op_param(&json!({})), Ok(GitOp::Refresh)));
    assert!(matches!(
        git_op_param(&json!({"op": "stage", "paths": ["a"]})),
        Ok(GitOp::Stage(p)) if p == ["a"]
    ));
    assert!(git_op_param(&json!({"op": "stage"})).is_err());
    assert!(git_op_param(&json!({"op": "commit", "message": "  "})).is_err());
    assert!(git_op_param(&json!({"op": "rebase"})).is_err());
}

#[test]
fn quota_windows_past_their_reset_read_empty() {
    use crate::router::quota::{QuotaSnapshot, UsageWindow, now_secs};
    let now = now_secs();
    let snap = QuotaSnapshot {
        windows: vec![
            UsageWindow {
                label: "5h".into(),
                used_pct: 40.0,
                resets_at: Some(now + 600),
                model_scope: None,
            },
            UsageWindow {
                label: "7d".into(),
                used_pct: 90.0,
                resets_at: Some(now.saturating_sub(5)),
                model_scope: None,
            },
        ],
        ..Default::default()
    };
    let value = quota_json(LlmProviderKind::ClaudeCodeAcp, Some(true), Some(snap));
    assert_eq!(value["windows"][0]["used_pct"], 40.0);
    assert!(value["windows"][0]["resets_in"].as_u64().unwrap() <= 600);
    assert_eq!(value["windows"][1]["used_pct"], 0.0);
    let off = quota_json(LlmProviderKind::ClaudeCodeAcp, Some(false), None);
    assert_eq!(off["enabled"], false);
    assert_eq!(off["supported"], true);
    assert_eq!(off["has_snapshot"], false);
}

#[test]
fn quota_json_round_trips_snapshot_cooldowns_and_legacy_payloads() {
    use crate::router::quota::{QuotaSnapshot, TEST_LOCK, UsageWindow, now_secs};
    let _guard = TEST_LOCK.blocking_lock();
    let kind = LlmProviderKind::ClaudeCodeAcp;
    crate::router::quota::clear_cooldown(kind);
    crate::router::quota::start_cooldown(
        kind,
        "sonnet",
        "429",
        std::time::Duration::from_secs(120),
    );
    let now = now_secs();
    let snap = QuotaSnapshot {
        windows: vec![
            UsageWindow {
                label: "5h".into(),
                used_pct: 35.0,
                resets_at: Some(now + 1_800),
                model_scope: None,
            },
            UsageWindow {
                label: "7d Opus".into(),
                used_pct: 60.0,
                resets_at: Some(now + 86_400),
                model_scope: Some("opus".into()),
            },
        ],
        credits_left: Some(12.5),
        plan: Some("max".into()),
        limit_reached: false,
        source: "Claude usage".into(),
        updated_at: now.saturating_sub(45),
        error: None,
    };
    let wire = quota_json(kind, Some(true), Some(snap));
    crate::router::quota::clear_cooldown(kind);

    let parsed = quota_from_json(&wire).expect("parsed");
    assert_eq!(parsed.kind, kind);
    let parsed_snap = parsed.snapshot.expect("snapshot present");
    assert_eq!(parsed_snap.windows.len(), 2);
    assert_eq!(parsed_snap.windows[0].label, "5h");
    assert!((parsed_snap.windows[0].used_pct - 35.0).abs() < 0.01);
    assert_eq!(parsed_snap.windows[1].model_scope.as_deref(), Some("opus"));
    assert_eq!(parsed_snap.plan.as_deref(), Some("max"));
    assert_eq!(parsed_snap.credits_left, Some(12.5));
    assert_eq!(parsed_snap.source, "Claude usage");
    assert!(parsed_snap.updated_at > 0);
    assert_eq!(parsed.cooldowns.len(), 1);
    assert!(parsed.cooldowns[0].1 > now);

    // Explicit `has_snapshot: false` yields `None`.
    let empty_wire = quota_json(kind, Some(true), None);
    let empty = quota_from_json(&empty_wire).expect("parsed empty");
    assert!(empty.snapshot.is_none());
    assert!(empty.cooldowns.is_empty());

    // Legacy server response without `has_snapshot`, `updated_ago`, `source`, or `cooldowns`.
    let legacy = json!({
        "provider": "codexacp",
        "supported": true,
        "enabled": true,
        "windows": [{ "label": "5h", "used_pct": 22.0, "resets_in": 900, "scope": null }],
        "plan": "pro",
        "credits_left": null,
        "limit_reached": false,
        "error": null
    });
    let legacy = quota_from_json(&legacy).expect("legacy");
    assert_eq!(legacy.kind, LlmProviderKind::CodexAcp);
    let legacy_snap = legacy.snapshot.expect("legacy snap");
    assert_eq!(legacy_snap.windows.len(), 1);
    assert_eq!(legacy_snap.plan.as_deref(), Some("pro"));
    assert!(legacy_snap.updated_at > 0);
    assert!(legacy.cooldowns.is_empty());

    // Legacy empty payload (no windows, no error, no plan) yields `None`.
    let legacy_empty = json!({
        "provider": "codexacp",
        "supported": true,
        "enabled": true,
        "windows": []
    });
    let legacy_none = quota_from_json(&legacy_empty).expect("legacy empty");
    assert!(legacy_none.snapshot.is_none());
}

#[test]
fn unknown_provider_slug_is_an_error() {
    assert_eq!(
        provider_from_slug("claudecodeacp"),
        Ok(LlmProviderKind::ClaudeCodeAcp)
    );
    assert!(provider_from_slug("nope").is_err());
}

#[test]
fn last_client_leaving_keeps_the_turn_and_its_saved_answer() {
    let _quota_guard = crate::router::quota::TEST_LOCK.blocking_lock();
    let (tx, rx) = mpsc::channel();
    let (mut server, root) = fake_agent_server(tx, "headless-detached");
    server.daemon = true;
    let (writer, reader) = mpsc::channel();
    server.handle(Input::Connected { client: 1, writer });
    server.client_features(1, &json!({"events": true}));
    let sent = server
        .send_prompt(&json!({"root": root, "text": "hello", "requestId": "detached"}))
        .unwrap();
    let chat = sent["chat"].as_str().unwrap();
    drop(reader);
    server.handle(Input::Disconnected { client: 1 });
    assert!(server.clients.is_empty() && server.event_clients.is_empty());
    assert!(server.busy());
    let params = json!({"root": root, "chat": chat});
    // A fresh desktop client discovers even background turns through chats.list.
    let listed = server.list_chats(&params).unwrap();
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == chat && entry["running"] == true)
    );
    while server.busy() {
        assert!(!server.should_exit());
        assert!(server.idle_since.is_none());
        assert!(
            !server.chats[chat]
                .run
                .as_ref()
                .unwrap()
                .cancel
                .load(Ordering::SeqCst)
        );
        let input = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("agent hung");
        assert!(server.handle(input));
    }
    let (writer, _reader) = mpsc::channel();
    server.handle(Input::Connected { client: 2, writer });
    let snapshot = server.get_chat(&params).unwrap();
    assert_eq!(snapshot["running"], false);
    assert_eq!(snapshot["count"], 2);
    let saved = session_store::load_session(chat).unwrap();
    assert_eq!(
        crate::model::last_answer(&saved.messages).unwrap().trim(),
        "mode=default"
    );
    assert_eq!(
        snapshot["hash"],
        crate::remote::protocol::messages_hash(&saved.messages)
    );
}

#[test]
fn two_local_clients_stream_same_turn_live_over_local_daemon() {
    let _quota_guard = crate::router::quota::TEST_LOCK.blocking_lock();
    let (tx, rx) = mpsc::channel();
    let (mut server, root) = fake_agent_server(tx.clone(), "headless-two-local-windows");
    let gate = PathBuf::from(&root).join("release-turn");
    let _ = std::fs::remove_file(&gate);
    // Replace the fake agent with one that emits chunk 1, waits for `gate`, then emits chunk 2.
    let gated_agent = format!(
        r#"
import json, os, sys, time
gate = {gate:?}
def send(v):
    print(json.dumps(dict(jsonrpc='2.0', **v)), flush=True)
for line in sys.stdin:
    m = json.loads(line)
    method = m.get('method')
    if method == 'initialize':
        send(dict(id=m['id'], result=dict(protocolVersion=1, agentCapabilities={{}})))
    elif method == 'session/new':
        send(dict(id=m['id'], result=dict(sessionId='fake', configOptions=[])))
    elif method == 'session/prompt':
        send(dict(method='session/update', params=dict(sessionId='fake', update=dict(
            sessionUpdate='agent_message_chunk', content=dict(type='text', text='part-one ')))))
        deadline = time.time() + 15
        while not os.path.exists(gate) and time.time() < deadline:
            time.sleep(0.02)
        send(dict(method='session/update', params=dict(sessionId='fake', update=dict(
            sessionUpdate='agent_message_chunk', content=dict(type='text', text='part-two')))))
        send(dict(id=m['id'], result=dict(stopReason='end_turn')))
    elif 'id' in m:
        send(dict(id=m['id'], result={{}}))
"#,
        gate = gate.to_string_lossy()
    );
    let script = PathBuf::from(&root).join("agent.py");
    std::fs::write(&script, gated_agent).unwrap();
    server.daemon = true;

    #[cfg(unix)]
    let (sock_path, listener) = {
        let p = std::env::temp_dir().join(format!(
            "oxi-two-win-{}-{}.sock",
            std::process::id(),
            rand::random::<u32>()
        ));
        let _ = std::fs::remove_file(&p);
        let l = std::os::unix::net::UnixListener::bind(&p).unwrap();
        (p, l)
    };
    #[cfg(windows)]
    let (addr, listener) = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let a = l.local_addr().unwrap();
        (a, l)
    };

    let accept_tx = tx.clone();
    std::thread::spawn(move || {
        for (client, stream) in (1u64..).zip(listener.incoming().flatten()) {
            let tx = accept_tx.clone();
            std::thread::spawn(move || {
                let Ok(write_half) = stream.try_clone() else {
                    return;
                };
                let mut reader = std::io::BufReader::new(stream);
                let mut line = String::new();
                if std::io::BufRead::read_line(&mut reader, &mut line).unwrap_or(0) == 0 {
                    return;
                }
                let Ok(hello) = serde_json::from_str::<Value>(&line) else {
                    return;
                };
                let close_half = write_half.try_clone().ok();
                daemon::add_client(
                    &tx,
                    client,
                    Box::new(reader),
                    Box::new(write_half),
                    Box::new(move || {
                        if let Some(s) = close_half {
                            let _ = s.shutdown(std::net::Shutdown::Both);
                        }
                    }),
                );
                let _ = tx.send(Input::Request {
                    client,
                    request: hello,
                });
            });
        }
    });

    let server_thread = std::thread::spawn(move || {
        server.run(&rx);
    });

    let connect_client = || {
        let (notes_tx, notes_rx) = mpsc::channel();
        let waker: crate::remote::client::Waker = Arc::new(|| {});
        #[cfg(unix)]
        let path = sock_path.clone();
        let client = crate::remote::client::Client::connect_local_with(
            move || {
                #[cfg(unix)]
                let stream = std::os::unix::net::UnixStream::connect(&path)?;
                #[cfg(windows)]
                let stream = std::net::TcpStream::connect(addr)?;
                daemon::handshake_stream(stream, None)
            },
            notes_tx,
            waker,
        );
        // Wait for Connected.
        let deadline = Instant::now() + Duration::from_secs(10);
        while client.state() != crate::remote::client::ConnState::Connected {
            assert!(
                Instant::now() < deadline,
                "client failed to connect: {:?}",
                client.state()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        (client, notes_rx)
    };

    let (win1, _notes1) = connect_client();
    let (win2, notes2) = connect_client();

    // Window 1 starts a turn.
    let (reply_rx, ev1) = win1.start_turn(
        json!({"root": root, "text": "hello from window 1", "requestId": "req-live"}),
        json!([]),
    );
    let reply = reply_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    let chat = reply["chat"].as_str().unwrap().to_string();

    // Wait until Window 1 receives the first streamed chunk while the turn is STILL running.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut win1_saw_part1 = false;
    while Instant::now() < deadline && !win1_saw_part1 {
        if let Ok(AgentEvent::TextDelta(d)) = ev1.recv_timeout(Duration::from_millis(200))
            && d.contains("part-one")
        {
            win1_saw_part1 = true;
        }
    }
    assert!(
        win1_saw_part1,
        "window 1 should stream part-one before turn ends"
    );

    // Window 2 should have received a live server notification (`turn`/`agent_event`/`chats_changed`)
    // and can attach mid-turn to see part-one in the snapshot AND stream part-two live!
    let mut win2_notified = false;
    while let Ok(note) = notes2.try_recv() {
        if let crate::remote::client::Note::Server { host, .. } = note {
            assert_eq!(host, crate::remote::client::LOCAL_HOST);
            win2_notified = true;
        }
    }
    assert!(
        win2_notified,
        "window 2 should receive live notifications from local daemon"
    );

    let (snap_rx, ev2) = win2.attach(&root, &chat);
    let snap = snap_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(
        snap["running"], true,
        "turn must still be running when window 2 attaches"
    );
    assert!(
        snap["messages"].to_string().contains("part-one"),
        "window 2 snapshot should already contain part-one: {}",
        snap["messages"]
    );

    // Release the gate so part-two streams live into BOTH Window 1 and Window 2.
    std::fs::write(&gate, "go").unwrap();
    let mut win2_saw_part2 = false;
    let mut win2_finished = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && !win2_finished {
        match ev2.recv_timeout(Duration::from_millis(200)) {
            Ok(AgentEvent::TextDelta(d)) if d.contains("part-two") => win2_saw_part2 = true,
            Ok(AgentEvent::Finished(AgentOutcome::Success { .. })) => win2_finished = true,
            _ => {}
        }
    }
    assert!(
        win2_saw_part2,
        "window 2 must receive part-two live while streaming"
    );
    assert!(win2_finished, "window 2 must receive Finished");

    drop(win1);
    drop(win2);
    let _ = tx.send(Input::Exit);
    let _ = server_thread.join();
    #[cfg(unix)]
    let _ = std::fs::remove_file(&sock_path);
    let _ = std::fs::remove_file(&chat);
}

#[test]
fn steering_rpcs_push_and_unsteer_on_running_turn() {
    let _quota_guard = crate::router::quota::TEST_LOCK.blocking_lock();
    let (tx, _rx) = mpsc::channel();
    let (mut server, root) = fake_agent_server(tx, "headless-steering");
    let sent = server
        .send_prompt(&json!({"root": root, "text": "hello", "requestId": "steer-1"}))
        .unwrap();
    let chat = sent["chat"].as_str().unwrap().to_string();
    // Simulate agent reporting SteerAvailable.
    let run_id = server.chats[&chat].run.as_ref().unwrap().id;
    server.apply_event(&chat, run_id, AgentEvent::SteerAvailable);

    let snap = server
        .get_chat(&json!({"root": root, "chat": chat}))
        .unwrap();
    assert_eq!(snap["steer_available"], true);

    server
        .steer_prompt(&json!({"chat": chat, "text": "actually do B"}))
        .unwrap();
    let unsteered = server
        .unsteer_prompt(&json!({"chat": chat, "index": 0}))
        .unwrap();
    assert_eq!(unsteered["removed"], true);
    let unsteered_again = server
        .unsteer_prompt(&json!({"chat": chat, "index": 0}))
        .unwrap();
    assert_eq!(unsteered_again["removed"], false);

    server.acp.close(&chat);
    let _ = std::fs::remove_file(&chat);
}

#[test]
fn daemon_delegation_runs_task_broadcasts_and_dismisses() {
    let _quota_guard = crate::router::quota::TEST_LOCK.blocking_lock();
    let (tx, rx) = mpsc::channel();
    let (mut server, root) = fake_agent_server(tx, "headless-delegation");
    server.delegation_enabled = true;
    let (writer, reader) = mpsc::channel();
    server.handle(Input::Connected { client: 1, writer });
    server.client_features(1, &json!({"events": true}));

    // Create a parent chat and let its first turn finish.
    let sent = server
        .send_prompt(&json!({"root": root, "text": "parent", "requestId": "del-parent"}))
        .unwrap();
    let parent_chat = sent["chat"].as_str().unwrap().to_string();
    while server.chats[&parent_chat].run.is_some() {
        let input = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("parent hung");
        server.handle(input);
    }

    // Drop a Delegate request into the parent's mailbox and process it in the daemon.
    let dir = crate::delegation::dir_for(&parent_chat);
    server.handle_delegation_request(
        &dir,
        crate::delegation::Request::Delegate {
            task: "t1".into(),
            provider: "claude".into(),
            model: None,
            prompt: "review this".into(),
            title: Some("Review".into()),
            worktree: false,
        },
    );

    let listed = server.list_delegations(&json!({}));
    assert_eq!(listed["tasks"].as_array().unwrap().len(), 1);
    let child_chat = listed["tasks"][0]["status"]["chat"]
        .as_str()
        .unwrap()
        .to_string();

    // Drive the child chat to completion.
    while server.chats[&child_chat].run.is_some() {
        let input = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("child hung");
        server.handle(input);
    }
    server.last_delegation_check = Instant::now() - Duration::from_secs(5);
    server.poll_delegations_if_due();

    let listed = server.list_delegations(&json!({}));
    assert_eq!(listed["tasks"][0]["status"]["state"], "completed");

    // Verify `"delegations"` notification reached the connected client.
    let mut saw_broadcast = false;
    while let Ok(line) = reader.try_recv() {
        if line.contains("\"method\":\"delegations\"") && line.contains("\"t1\"") {
            saw_broadcast = true;
        }
    }
    assert!(
        saw_broadcast,
        "daemon must broadcast delegation updates to clients"
    );

    // Mark delivered and dismiss via RPC.
    server.delegations[0].delivered = true;
    server
        .rpc_dismiss_delegation(&json!({"parent": parent_chat, "task": "t1"}))
        .unwrap();
    assert!(
        server.list_delegations(&json!({}))["tasks"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    server.acp.close(&parent_chat);
    server.acp.close(&child_chat);
    let _ = std::fs::remove_file(&parent_chat);
    let _ = std::fs::remove_file(&child_chat);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The assistant end to end on fake agents: it schedules, the schedule runs in its own chat and
/// is kept for the phone, and work it starts in another project reports back to it.
#[test]
fn the_assistant_schedules_itself_and_hands_work_to_other_projects() {
    fn finish(server: &mut Server, rx: &mpsc::Receiver<Input>, chat: &str) {
        while server.chats[chat].run.is_some() {
            let input = rx
                .recv_timeout(Duration::from_secs(20))
                .expect("agent hung");
            server.handle(input);
        }
    }
    crate::app_dirs::isolate_assistant_dir("headless-assistant-project");
    let (tx, rx) = mpsc::channel();
    let (mut server, project) = fake_agent_server(tx, "headless-assistant-project");
    let claude =
        SessionConfig::from_provider(server.settings.provider(LlmProviderKind::ClaudeCodeAcp));
    server.assistant.config = Some(claude.clone());
    server.settings.acp_workspace_preferences.clear();
    server.assistant.forget_deliveries();

    let info = server.assistant_get().unwrap();
    let root = info["root"].as_str().unwrap().to_string();
    assert!(info["chat"].is_null() && root.ends_with("oxi-assistant"));
    // Its default model is its own, and picking one there leaves other chats alone.
    server
        .set_config(&json!({"root": root, "effort": "high"}))
        .unwrap();
    assert!(server.last_config.is_none());

    let sent = server
        .send_prompt(&json!({"root": root, "text": "I need a report every morning"}))
        .unwrap();
    let chat = sent["chat"].as_str().unwrap().to_string();
    let dir = crate::delegation::dir_for(&chat);
    let note = crate::assistant::read_note(&dir).expect("the mailbox is marked");
    assert!(note.contains("Now: ") && note.contains("- none"), "{note}");
    finish(&mut server, &rx, &chat);
    assert!(
        server.assistant_get().unwrap()["deliveries"]
            .as_array()
            .unwrap()
            .is_empty(),
        "an answer to what the user typed is no delivery"
    );

    let args = json!({"title": "Morning report", "prompt": "What changed?", "cron": "0 8 * * *"});
    let made = server
        .assistant_call(&dir, crate::assistant::SCHEDULE_CREATE, &args)
        .unwrap();
    assert!(made.contains("Every day at 08:00"), "{made}");
    assert!(server.assistant.waiting(), "the server stays up for it");
    let info = server.assistant_get().unwrap();
    assert_eq!(info["chat"], chat.as_str());
    let id = info["schedules"][0]["id"].as_str().unwrap().to_string();
    server
        .schedule_request("schedule.run", &json!({"id": id}))
        .unwrap();
    finish(&mut server, &rx, &chat);
    let info = server.assistant_get().unwrap();
    assert_eq!(info["deliveries"][0]["title"], "Morning report");
    assert_eq!(info["deliveries"][0]["text"], "mode=default");
    let asked = server.chats[&chat]
        .session
        .messages
        .iter()
        .rfind(|m| m.role == MsgRole::User)
        .unwrap();
    assert!(asked.is_system_report() && asked.text.ends_with("What changed?"));

    // Work in another project, found by a loosely spoken name.
    std::fs::create_dir_all(&project).unwrap();
    server
        .settings
        .workspaces
        .push(serde_json::from_value(json!({"root_path": project})).unwrap());
    let work = |project: &str| json!({"project": project, "prompt": "Fix it", "title": "Fix", "provider": "claude"});
    let unknown =
        server.assistant_call(&dir, crate::assistant::START_WORK, &work("nothing like it"));
    assert!(unknown.unwrap_err().contains("No project"));
    // Installed or not, the fake agent stands in for Claude Code.
    let started = server
        .assistant_call(
            &dir,
            crate::assistant::START_WORK,
            &work("Headless assistant project"),
        )
        .unwrap();
    assert!(started.contains("headless-assistant-project"), "{started}");
    let worker = server
        .chats
        .iter()
        .find(|(_, c)| c.root == project)
        .map(|(id, _)| id.clone())
        .expect("a chat in the project");
    let listed = server
        .assistant_call(&dir, crate::assistant::LIST_PROJECTS, &json!({}))
        .unwrap();
    assert!(
        listed.contains("\"Fix\"") && listed.contains("running"),
        "{listed}"
    );
    finish(&mut server, &rx, &worker);
    server.follow_delegations();
    std::thread::sleep(Duration::from_millis(2100));
    server.follow_delegations();
    assert!(
        server.chats[&chat].run.is_some(),
        "the report reached the assistant"
    );
    finish(&mut server, &rx, &chat);
    let info = server.assistant_get().unwrap();
    assert_eq!(info["deliveries"][1]["seq"], 2);

    // More work in the same chat keeps its context.
    let short = Path::new(&worker).file_stem().unwrap().to_str().unwrap();
    let message = json!({"chat": short, "text": "And the tests"});
    server
        .assistant_call(&dir, crate::assistant::MESSAGE_CHAT, &message)
        .unwrap();
    finish(&mut server, &rx, &worker);
    assert_eq!(server.chats[&worker].session.messages.len(), 4);
    let own = json!({"chat": Path::new(&chat).file_stem().unwrap().to_str().unwrap(), "text": "x"});
    assert!(
        server
            .assistant_call(&dir, crate::assistant::MESSAGE_CHAT, &own)
            .is_err()
    );

    // Other chats' mailboxes get none of this.
    let other = crate::delegation::dir_for(&worker);
    assert!(
        server
            .assistant_call(&other, crate::assistant::LIST_PROJECTS, &json!({}))
            .is_err()
    );
    server
        .schedule_request("schedule.delete", &json!({"id": id}))
        .unwrap();
    assert!(!server.assistant.waiting());

    // Persistent memory tools inject into the preamble and stay searchable.
    let saved = server
        .assistant_call(
            &dir,
            crate::assistant::MEMORY_SAVE,
            &json!({"section": "profile", "key": "Language", "content": "Reply concisely in Romanian."}),
        )
        .unwrap();
    assert!(saved.contains("Saved memory"), "{saved}");
    let note = server.assistant_note();
    assert!(note.contains("Reply concisely in Romanian."), "{note}");
    let found = server
        .assistant_call(
            &dir,
            crate::assistant::MEMORY_SEARCH,
            &json!({"query": "romanian"}),
        )
        .unwrap();
    assert!(found.contains("Language"), "{found}");
    let read_back = server
        .assistant_call(
            &dir,
            crate::assistant::MEMORY_READ,
            &json!({"key": "Language", "section": "profile"}),
        )
        .unwrap();
    assert!(
        read_back.contains("Reply concisely in Romanian."),
        "{read_back}"
    );
    let info = server.assistant_get().unwrap();
    assert_eq!(info["memory"].as_array().unwrap().len(), 1);
    assert!(info["context"]["turns"].as_u64().unwrap() >= 1);

    // Client RPC save & delete work too.
    let rpc_saved = server
        .memory_request(
            "memory.save",
            &json!({"section": "open_loop", "key": "Verify mini", "content": "Update manus-mac-mini"}),
        )
        .unwrap();
    let rpc_id = rpc_saved["id"].as_str().unwrap().to_string();
    assert_eq!(
        server.assistant_get().unwrap()["memory"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    server
        .memory_request("memory.delete", &json!({"id": rpc_id}))
        .unwrap();
    server
        .assistant_call(
            &dir,
            crate::assistant::MEMORY_FORGET,
            &json!({"key": "Language", "section": "profile"}),
        )
        .unwrap();
    assert!(
        server.assistant_get().unwrap()["memory"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Chapter rotation archives the old chat and starts a new one with a handoff summary.
    let prev_chat = chat.clone();
    server.finish_assistant_rotation(&root, &prev_chat, "Old chapter", Err("offline".into()));
    let info = server.assistant_get().unwrap();
    let next_chat = info["chat"].as_str().unwrap().to_string();
    assert_ne!(next_chat, prev_chat);
    assert_eq!(info["context"]["chapters_rotated"], 1);
    let first_msg = &server.chats[&next_chat].session.messages[0];
    assert!(first_msg.is_summary);
    assert!(first_msg.text.contains("Old chapter"));
    let link = server.chats[&next_chat]
        .session
        .previous_chapter
        .as_ref()
        .expect("previous_chapter stored on rotated session");
    assert_eq!(link.id, prev_chat);
    assert_eq!(link.title, "Old chapter");
    assert!(link.rotated_at > 0);

    let opened = server
        .open_chat(&json!({"root": root, "chat": next_chat}))
        .unwrap();
    assert_eq!(opened["previous_chapter"]["id"], prev_chat);
    assert_eq!(opened["previous_chapter"]["title"], "Old chapter");

    let fetched = server
        .get_chat(&json!({"root": root, "chat": next_chat}))
        .unwrap();
    assert_eq!(fetched["previous_chapter"]["id"], prev_chat);
    assert_eq!(fetched["previous_chapter"]["title"], "Old chapter");
}

#[test]
fn assistant_routed_task_is_idempotent_and_returns_final_report() {
    let (tx, rx) = mpsc::channel();
    let (mut server, project) = fake_agent_server(tx, "routed-assistant-project");
    server
        .settings
        .workspaces
        .push(serde_json::from_value(json!({"root_path":project})).unwrap());
    let request = json!({"id":crate::model::new_message_id(),"args":{"project":project,"prompt":"Check","provider":"claude"}});
    for _ in 0..2 {
        assert_eq!(
            server
                .assistant_route("assistant.route_task", &request)
                .unwrap()["pending"],
            true
        );
    }
    assert_eq!(server.delegations.len(), 1);
    let worker = server.delegations[0].status.chat.clone().unwrap();
    while server.chats[&worker].run.is_some() {
        server.handle(rx.recv_timeout(Duration::from_secs(20)).unwrap());
    }
    server.follow_delegations();
    std::thread::sleep(Duration::from_millis(2100));
    server.follow_delegations();
    let result = server
        .assistant_route("assistant.route_task", &request)
        .unwrap();
    assert!(result["report"].as_str().unwrap().contains("mode=default"));
    assert_eq!(server.delegations.len(), 1);
}

/// A chat whose work tree was merged or discarded is its project's: listed there, readable by
/// the folder it was known by, and it goes on in the project's folder only once agreed.
#[test]
fn a_chat_of_a_removed_work_tree_opens_and_asks_before_it_runs_in_the_project() {
    let _quota_guard = crate::router::quota::TEST_LOCK.blocking_lock();
    let (tx, rx) = mpsc::channel();
    let name = format!("headless-gone-{:x}", rand::random::<u32>());
    let (mut server, project) = fake_agent_server(tx, &name);
    let worktree = crate::git::worktree::worktrees_dir().join(format!("{name}-20260102-030405"));
    std::fs::create_dir_all(&worktree).unwrap();
    session_store::remember_worktree(&worktree, Path::new(&project));
    let old = worktree.to_string_lossy().to_string();
    // Its first turn is written, not run: an agent stays in its folder after the turn, and
    // Windows deletes no folder a process is in.
    let root = chat_root_param(&json!({"root": old})).unwrap();
    let mut session = empty_session("one".into(), server.default_config(&root));
    let mut answer = ChatMessage::streaming_assistant(None);
    answer.append_answer("Done.");
    session.messages = vec![ChatMessage::user("one", &[]), answer];
    session_store::save_session_messages(&root, &mut session).unwrap();
    let chat = session.session_file.unwrap();
    server
        .open_chat(&json!({"root": old, "chat": chat}))
        .unwrap();
    assert_eq!(server.chats[&chat].root, root);
    let ids = |list: &Value| -> Vec<String> {
        let list = list.as_array().unwrap().iter();
        list.map(|c| c["id"].as_str().unwrap().to_string())
            .collect()
    };
    let listed = server.list_chats(&json!({"root": project})).unwrap();
    assert!(!ids(&listed).contains(&chat), "listed in its work tree");

    std::fs::remove_dir_all(&worktree).unwrap();
    let listed = server.list_chats(&json!({"root": project})).unwrap();
    assert_eq!(ids(&listed), std::slice::from_ref(&chat));
    assert_eq!(listed[0]["continued"], false);
    assert!(listed[0]["removed_worktree"].is_string());
    let opened = server
        .open_chat(&json!({"root": old, "chat": chat}))
        .unwrap();
    assert_eq!(opened["messages"].as_array().unwrap().len(), 2);
    let short = Path::new(&chat).file_stem().unwrap().to_str().unwrap();
    let place = server.chat_location(short).unwrap();
    assert_eq!(place, (chat.clone(), project.clone()));

    // A message, and its retransmission, are refused with the folder's name.
    let message = json!({"root": old, "chat": chat, "text": "two", "requestId": "a"});
    for _ in 0..2 {
        let refused = server.send_prompt(&message).unwrap_err();
        assert!(refused.contains(&name), "{refused}");
    }
    assert_eq!(server.chats[&chat].session.messages.len(), 2);
    // Another folder than the one it would run in is no agreement.
    let elsewhere = json!({"root": old, "chat": chat, "text": "three", "continue_in": old});
    server.send_prompt(&elsewhere).unwrap_err();

    // Its agent still runs in another folder (standing in for the removed one, which it would
    // keep from being deleted on Windows), and answers with the folder it was started for.
    let script = Path::new(&project).join("agent.py");
    let says_folder = FAKE_AGENT.replace("'mode=' + mode", "folder").replace(
        "'session/new':",
        "'session/new':\n        folder = m['params']['cwd']",
    );
    std::fs::write(script, says_folder).unwrap();
    let other = crate::app_dirs::test_root().join(format!("{name}-other"));
    std::fs::create_dir_all(&other).unwrap();
    let config = server.chats[&chat].session.config.as_ref();
    let cfg = server.settings.provider(LlmProviderKind::ClaudeCodeAcp);
    let warm = crate::agent::acp::AcpWarm {
        session_key: acp_session_key_for(&chat, config),
        cwd: other,
        command_line: cfg.effective_acp_command(),
        env: cfg.acp_env(),
        model: cfg.model_id.clone(),
        effort: cfg.effort.clone(),
        mcp_servers: server.settings.effective_mcp_servers(),
    };
    let rt = crate::runtime::runtime().unwrap();
    rt.block_on(server.acp.warm(warm)).unwrap();

    let agreed = json!({"root": project, "chat": chat, "text": "two", "continue_in": project});
    server.send_prompt(&agreed).unwrap();
    assert_eq!(server.chats[&chat].root, project);
    serve_until(&mut server, &rx, |s| s.chats[&chat].run.is_none());
    let messages = &server.chats[&chat].session.messages;
    let answer = crate::agent::flatten_assistant(&messages[3]);
    assert!(
        answer.contains(&name) && !answer.contains("-other"),
        "{answer}"
    );
    assert!(session_store::moved_note(&messages[2].text).is_some());
    // Asked once.
    let next = json!({"root": project, "chat": chat, "text": "three"});
    server.send_prompt(&next).unwrap();
    serve_until(&mut server, &rx, |s| s.chats[&chat].run.is_none());
    assert!(!worktree.exists(), "the old folder is not made again");
}
