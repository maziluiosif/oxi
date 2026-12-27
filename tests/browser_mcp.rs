//! Exercise the real chat MCP subprocess with an isolated config and a stand-in GUI.
//! Unix lets the child redirect its config directory via HOME / XDG_CONFIG_HOME.
#![cfg(unix)]

use std::io::Write;
use std::process::{Command, Stdio};

use oxi::fsutil::{unique_temp_path, write_atomic};
use serde_json::{Value, json};
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The replies of an MCP process to `initialize`, `tools/list` and one `browser_snapshot`, which
/// must reach the GUI as `forwarded` (`None`: not at all). `chat`: its `OXI_BROWSER_CHAT`.
async fn replies(chat: Option<&str>, forwarded: Option<Value>) -> Vec<Value> {
    let home = unique_temp_path(&std::env::temp_dir(), "oxi-mcp-browser", "d");
    let config = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    };
    let dir = config.join("oxi");
    std::fs::create_dir_all(dir.join("run")).unwrap();
    let gui = MockServer::start().await;
    let params = json!({"name":"browser_snapshot","arguments":{}});
    Mock::given(method("POST"))
        .and(path("/tool"))
        .and(header("authorization", "Bearer test-token"))
        .and(body_json(forwarded.as_ref().unwrap_or(&params)))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"ok":true,"output":"live tab"})),
        )
        .expect(u64::from(forwarded.is_some()))
        .mount(&gui)
        .await;
    let ep = json!({"url":format!("{}/tool",gui.uri()),"token":"test-token"});
    write_atomic(&dir.join("run/browser.endpoint"), ep.to_string().as_bytes()).unwrap();
    let flags = oxi::settings::ALL_TOOL_NAMES.map(|name| name == "browser_snapshot");
    write_atomic(
        &dir.join("settings.json"),
        json!({"tools_enabled":flags.as_slice()})
            .to_string()
            .as_bytes(),
    )
    .unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_oxi"));
    command
        .arg("acp-todo-mcp")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &config)
        .env("OXI_EVIDENCE_DIR", &home)
        .env_remove("OXI_BROWSER_BRIDGE_URL")
        .env_remove("OXI_BROWSER_BRIDGE_TOKEN")
        .env_remove("OXI_BROWSER_LOCAL")
        .env_remove("OXI_BROWSER_CHAT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if let Some(chat) = chat {
        command.env("OXI_BROWSER_CHAT", chat);
    }
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for (id, method, args) in [
        (1, "initialize", json!({})),
        (2, "tools/list", json!({})),
        (3, "tools/call", params),
    ] {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":args})
        )
        .unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test]
async fn a_call_names_the_chat_of_its_mcp_process() {
    let chat = json!({"chat": "/chats/a.jsonl", "worktree": "/work"});
    let body =
        json!({"name": "browser_snapshot", "arguments": {}, "chat": chat, "can_run_locally": true});
    let replies = replies(Some(&chat.to_string()), Some(body)).await;
    assert_eq!(replies[2]["result"]["content"][0]["text"], "live tab");
}

#[tokio::test]
async fn a_chat_that_cannot_be_read_never_passes_for_no_chat() {
    for broken in ["", "null", "nonsense", r#"{"chat":"/chats/a.jsonl"}"#] {
        let replies = replies(Some(broken), None).await;
        assert_eq!(replies[2]["result"]["isError"], true, "{broken}");
    }
}

#[tokio::test]
async fn legacy_chat_discovers_gui_and_only_offers_enabled_browser_tools() {
    let snapshot = json!({"name": "browser_snapshot", "arguments": {}, "can_run_locally": true});
    let replies = replies(None, Some(snapshot)).await;
    let guide = replies[0]["result"]["instructions"].as_str().unwrap();
    assert!(guide.contains("Whenever a browser is needed"));
    assert!(guide.contains("Do not use Computer Use"));
    assert!(guide.contains("browser_snapshot"));
    assert!(!guide.contains("browser_navigate"));
    let names: Vec<_> = replies[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .filter(|name| name.starts_with("browser_"))
        .collect();
    assert_eq!(names, ["browser_snapshot"]);
    assert_eq!(replies[2]["result"]["content"][0]["text"], "live tab");
}

#[tokio::test]
async fn local_mode_skips_hidden_gui_endpoint() {
    let home = unique_temp_path(&std::env::temp_dir(), "oxi-mcp-hidden-gui", "d");
    let config = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    };
    let dir = config.join("oxi");
    std::fs::create_dir_all(dir.join("run")).unwrap();
    let gui = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tool"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok":true,"output":"gui"})))
        .expect(0)
        .mount(&gui)
        .await;
    let ep = json!({
        "url": format!("{}/tool", gui.uri()),
        "token": "test-token",
        "gui_window_visible": false,
    });
    write_atomic(&dir.join("run/browser.endpoint"), ep.to_string().as_bytes()).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_oxi"))
        .arg("acp-todo-mcp")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &config)
        .env("OXI_EVIDENCE_DIR", &home)
        .env("OXI_BROWSER_LOCAL", "1")
        .env_remove("OXI_BROWSER_BRIDGE_URL")
        .env_remove("OXI_BROWSER_BRIDGE_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    // Unsafe scheme fails locally in sanitize_url without launching Chromium while proving the
    // request was never forwarded to the hidden GUI bridge.
    let call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "browser_navigate", "arguments": {"url": "javascript:void(0)"}}
    });
    writeln!(input, "{call}").unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    assert!(output.status.success());
    let reply: Value = serde_json::from_str(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(reply["result"]["isError"], true);
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("blocked URL scheme"), "{text}");
}
