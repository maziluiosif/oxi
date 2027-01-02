//! A chat's agent runs in the folder the chat is in now, also when it was started in another one
//! (the chat's work tree was removed and it goes on in the project). Fake agents, all platforms.
//!
//! The old folder is never deleted here: an agent sits in it, and Windows refuses that.

use std::sync::mpsc::channel;

use super::*;

/// Speaks the protocol of every kind of agent: ACP, `codex app-server` and Claude Code's stream.
/// Notes its process, folder and message for each prompt in `prompts` next to the script.
const AGENT: &str = r#"
import json, os, sys
from pathlib import Path
sid = 'session-%d' % os.getpid()
def send(**v):
    print(json.dumps(v), flush=True)
def note(text):
    with Path(__file__).with_name('prompts').open('a', encoding='utf-8') as f:
        f.write(json.dumps(dict(pid=os.getpid(), cwd=os.getcwd(), text=text)) + '\n')
for line in sys.stdin:
    m = json.loads(line)
    method, id, params = m.get('method'), m.get('id'), m.get('params') or {}
    if m.get('type') == 'control_request':
        send(type='control_response', response=dict(subtype='success', request_id=m['request_id'],
            response=dict(models=[], commands=[])))
    elif m.get('type') == 'user':
        note(json.dumps(m['message']['content']))
        send(type='result', subtype='success', is_error=False, session_id=sid, usage={}, modelUsage={})
    elif method == 'initialize':
        send(jsonrpc='2.0', id=id, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True)))
    elif method == 'session/new':
        send(jsonrpc='2.0', id=id, result=dict(sessionId=sid))
    elif method == 'session/prompt':
        note(json.dumps(params['prompt']))
        send(jsonrpc='2.0', id=id, result=dict(stopReason='end_turn'))
    elif method == 'thread/start':
        send(id=id, result=dict(thread=dict(id=sid), model='m'))
    elif method == 'turn/start':
        note(json.dumps(params['input']))
        send(id=id, result=dict(turn=dict(id='turn', status='inProgress')))
        send(method='turn/completed', params=dict(threadId=sid, turn=dict(id='turn', status='completed')))
    elif id is not None:
        send(jsonrpc='2.0', id=id, result=dict(data=[]))
"#;

/// A scratch folder with the fake agent, an `old` and a `new` folder for it to work in.
struct Fixture {
    dir: PathBuf,
    key: String,
}

impl Fixture {
    fn new() -> Self {
        let dir = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-acp-folder", "d");
        for name in ["old", "new"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        std::fs::write(dir.join("agent.py"), AGENT).unwrap();
        let key = dir.join("chat.jsonl").to_string_lossy().into_owned();
        Self { dir, key }
    }

    /// Runs the fake agent over ACP.
    fn acp(&self) -> String {
        format!(
            "{} {}",
            install::shell_quote(&crate::agent::test_python_executable()),
            install::shell_quote(&self.dir.join("agent.py"))
        )
    }

    /// Runs the fake agent in place of the CLI `name`, which oxi tells by its program's name.
    fn cli(&self, name: &str) -> String {
        let run = self.acp();
        let path = if cfg!(windows) {
            let path = self.dir.join(format!("{name}.cmd"));
            std::fs::write(&path, format!("@{run}\r\n")).unwrap();
            path
        } else {
            let path = self.dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\nexec {run}\n")).unwrap();
            path
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        install::shell_quote(&path)
    }

    fn spec<'a>(&'a self, command_line: &'a str, cwd: &'a std::path::Path) -> LaunchSpec<'a> {
        LaunchSpec {
            session_key: &self.key,
            command_line,
            cwd,
            env: &[],
            model: "",
            effort: "",
            mcp_servers: &[],
        }
    }

    /// Send a message to the chat while it is in `cwd`; returns what the agent noted of it.
    async fn prompt(&self, mgr: &AcpManager, command_line: &str, cwd: PathBuf) -> Value {
        let (event_tx, _event_rx) = channel();
        let (_approval_tx, approval_rx) = channel();
        let prompt = mgr.prompt(AcpPrompt {
            session_key: self.key.clone(),
            cwd,
            command_line: command_line.to_string(),
            env: Vec::new(),
            model: String::new(),
            effort: String::new(),
            mcp_servers: Vec::new(),
            text: "go on".into(),
            history: "User: the earlier turn".into(),
            missed: String::new(),
            archive: Vec::new(),
            images: Vec::new(),
            resources: Vec::new(),
            event_tx,
            approval_rx,
            approval_policy: ApprovalPolicy::disabled(),
            bash_allowlist: Vec::new(),
            allowed_tools: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            plan_mode: false,
            evidence_policy: Default::default(),
            evidence_base: None,
            steer: None,
        });
        tokio::time::timeout(Duration::from_secs(60), prompt)
            .await
            .expect("the turn did not end")
            .unwrap();
        let noted = std::fs::read_to_string(self.dir.join("prompts")).unwrap();
        serde_json::from_str(noted.lines().last().unwrap()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        sessions::forget(&self.key);
        // Windows keeps a folder while an agent in it is still exiting.
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ran_in(noted: &Value, folder: &std::path::Path) -> bool {
    std::path::Path::new(noted["cwd"].as_str().unwrap())
        .canonicalize()
        .unwrap()
        == folder.canonicalize().unwrap()
}

fn told_history(noted: &Value) -> bool {
    noted["text"].as_str().unwrap().contains("the earlier turn")
}

#[tokio::test]
async fn a_chat_that_moved_to_another_folder_gets_an_agent_there() {
    let mgr = AcpManager::spawn();
    for kind in ["acp", "codex", "claude"] {
        let chat = Fixture::new();
        let (old, new) = (chat.dir.join("old"), chat.dir.join("new"));
        let command = match kind {
            "acp" => chat.acp(),
            "codex" => format!("{} app-server", chat.cli("codex")),
            _ => chat.cli("claude"),
        };

        let first = chat.prompt(&mgr, &command, old.clone()).await;
        assert!(ran_in(&first, &old), "{kind}: {first}");
        // The same folder, also written differently: the same agent, which knows the chat.
        for same in [old.clone(), old.join(""), new.join("..").join("old")] {
            let next = chat.prompt(&mgr, &command, same).await;
            assert_eq!(next["pid"], first["pid"], "{kind}");
            assert!(!told_history(&next), "{kind}: {next}");
        }

        let moved = chat.prompt(&mgr, &command, new.clone()).await;
        assert!(ran_in(&moved, &new), "{kind}: {moved}");
        assert_ne!(moved["pid"], first["pid"], "{kind}");
        assert!(told_history(&moved), "{kind}: {moved}");
        let next = chat.prompt(&mgr, &command, new.clone()).await;
        assert_eq!(next["pid"], moved["pid"], "{kind}: it stays there");
        mgr.close(&chat.key);
    }
}

#[tokio::test]
async fn an_agent_is_moved_only_between_turns() {
    let chat = Fixture::new();
    let (old, new) = (chat.dir.join("old"), chat.dir.join("new"));
    let command = chat.acp();
    let agents = Agents::default();
    let Ok(ManagedHandles::Acp(handles)) = ensure_conn(&agents, &chat.spec(&command, &old)).await
    else {
        panic!("no agent")
    };
    let moved = chat.spec(&command, &new);

    // Listing models for the chat leaves its agent alone.
    ensure_conn(&agents, &moved).await.unwrap();
    assert!(handles.alive.load(Ordering::SeqCst));
    assert_eq!(agents.conns.lock().await[&chat.key].cwd(), old);

    // A turn in the old folder is waited for.
    let turn = handles.turn_lock.clone().lock_owned().await;
    let mut leaving = std::pin::pin!(leave_other_folder(&agents, &moved));
    let waits =
        std::future::poll_fn(|cx| std::task::Poll::Ready(leaving.as_mut().poll(cx).is_pending()));
    assert!(waits.await);
    assert!(agents.conns.lock().await.contains_key(&chat.key));

    // So is one the agent started itself, which nothing shows yet: the prompt is refused.
    handles.held.hold(&json!({"update": {
        "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done."}
    }}));
    drop(turn);
    let refused = leaving.await.unwrap_err();
    assert!(refused.contains("still finishing"), "{refused}");
    assert!(agents.conns.lock().await.contains_key(&chat.key));

    handles.held.drain();
    leave_other_folder(&agents, &moved).await.unwrap();
    assert!(!agents.conns.lock().await.contains_key(&chat.key));
}

#[test]
fn folders_are_compared_by_what_they_are() {
    let chat = Fixture::new();
    let (old, new) = (chat.dir.join("old"), chat.dir.join("new"));
    assert!(same_folder(&old, &old.join("")));
    assert!(same_folder(&old, &new.join("..").join("old")));
    assert!(same_folder(&old, &old.canonicalize().unwrap()));
    assert!(!same_folder(&old, &new));
    #[cfg(unix)]
    {
        let link = chat.dir.join("link");
        std::os::unix::fs::symlink(&old, &link).unwrap();
        assert!(same_folder(&link, &old));
    }
    // A removed one is itself, and no other.
    let gone = chat.dir.join("gone");
    assert!(same_folder(&gone, &gone.join("")));
    assert!(!same_folder(&gone, &new));
}
