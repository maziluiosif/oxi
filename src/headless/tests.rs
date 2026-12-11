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

/// A server whose chats run [`FAKE_AGENT`], with settings pinned so it stays, and the
/// workspace `name` its chats run in.
fn fake_agent_server(tx: Sender<Input>, name: &str) -> (Server, String) {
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
