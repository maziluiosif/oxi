//! Localhost HTTP bridge so external MCP subprocesses (`oxi acp-todo-mcp` used by Claude Code,
//! Codex, OpenCode, Gemini CLI, etc.) and the local `oxi headless --daemon` drive the exact same
//! live `BrowserManager` behind Oxi's browser tabs.
//!
//! Security: binds strictly to `127.0.0.1:0`, requires a per-process 256-bit random bearer token,
//! and writes its discovery file inside `config_dir()/run/browser.endpoint` with user-only
//! permissions (`0o700` dir, `0o600` file on Unix). A call also says which chat it is from. That is
//! only a claim, which `agent_pages` checks against the app's own chats.

use std::fs;
use std::path::Path;
#[cfg(not(test))]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use rand::Rng as _;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::chat_identity::ChatIdentity;

pub const BRIDGE_URL_ENV: &str = "OXI_BROWSER_BRIDGE_URL";
pub const BRIDGE_TOKEN_ENV: &str = "OXI_BROWSER_BRIDGE_TOKEN";
/// Loopback bridge hosted by `oxi headless --daemon` (never written to `browser.endpoint`, so
/// it never shadows a local GUI). Child `oxi acp-todo-mcp` processes fall back to it when no
/// visible local GUI accepts the call, keeping all server-side browser calls inside the daemon.
pub const DAEMON_BRIDGE_URL_ENV: &str = "OXI_BROWSER_DAEMON_URL";
pub const DAEMON_BRIDGE_TOKEN_ENV: &str = "OXI_BROWSER_DAEMON_TOKEN";
/// Marker env passed to `oxi acp-todo-mcp` when no GUI bridge is active yet (e.g. headless/SSH
/// daemon mode), enabling browser tools with dynamic GUI discovery + local headless fallback.
pub const LOCAL_MODE_ENV: &str = "OXI_BROWSER_LOCAL";

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BridgeEndpoint {
    pub url: String,
    pub token: String,
}

static ENDPOINT: OnceLock<BridgeEndpoint> = OnceLock::new();
static DAEMON_ENDPOINT: OnceLock<BridgeEndpoint> = OnceLock::new();
static LAST_ADVERTISED_GUI_VISIBLE: AtomicBool = AtomicBool::new(false);
static HAS_ADVERTISED_GUI_VISIBLE: AtomicBool = AtomicBool::new(false);

#[cfg(not(test))]
fn endpoint_file_path() -> PathBuf {
    crate::app_dirs::config_dir()
        .join("run")
        .join("browser.endpoint")
}

fn is_loopback_url(url: &str) -> bool {
    url.starts_with("http://127.0.0.1:") || url.starts_with("http://[::1]:")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PersistedEndpoint {
    endpoint: BridgeEndpoint,
    pid: Option<u32>,
    gui_window_visible: Option<bool>,
}

fn write_endpoint_file_at(
    path: &Path,
    ep: &BridgeEndpoint,
    pid: u32,
    gui_window_visible: bool,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let payload = json!({
        "url": ep.url,
        "token": ep.token,
        "pid": pid,
        "gui_window_visible": gui_window_visible,
    })
    .to_string();
    crate::fsutil::write_atomic(path, payload.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn read_endpoint_file_at(path: &Path) -> Option<PersistedEndpoint> {
    let raw = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let url = val["url"].as_str()?.trim().to_string();
    let token = val["token"].as_str()?.trim().to_string();
    if token.is_empty() || !is_loopback_url(&url) {
        return None;
    }
    let pid = val["pid"].as_u64().and_then(|p| u32::try_from(p).ok());
    let gui_window_visible = val["gui_window_visible"].as_bool();
    Some(PersistedEndpoint {
        endpoint: BridgeEndpoint { url, token },
        pid,
        gui_window_visible,
    })
}

fn cleanup_endpoint_file_at(path: &Path, pid: u32) {
    if let Some(entry) = read_endpoint_file_at(path)
        && entry.pid == Some(pid)
    {
        let _ = fs::remove_file(path);
    }
}

fn read_persisted_entry() -> Option<PersistedEndpoint> {
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        read_endpoint_file_at(&endpoint_file_path())
    }
}

pub(crate) fn read_persisted_endpoint() -> Option<BridgeEndpoint> {
    read_persisted_entry().map(|e| e.endpoint)
}

/// Update the persisted endpoint's `gui_window_visible` hint whenever visibility changes so
/// standalone/headless MCP processes can skip hidden or minimized GUI instances immediately.
pub(crate) fn publish_gui_visibility(gui_window_visible: bool) {
    let prev = LAST_ADVERTISED_GUI_VISIBLE.swap(gui_window_visible, Ordering::AcqRel);
    let first = !HAS_ADVERTISED_GUI_VISIBLE.swap(true, Ordering::AcqRel);
    #[cfg(not(test))]
    if (first || prev != gui_window_visible)
        && let Some(ep) = ENDPOINT.get()
        && let Err(e) = write_endpoint_file_at(
            &endpoint_file_path(),
            ep,
            std::process::id(),
            gui_window_visible,
        )
    {
        log::warn!("browser ipc: failed updating endpoint visibility: {e}");
    }
    #[cfg(test)]
    let _ = (prev, first);
}

/// Remove the persisted GUI browser bridge file on clean GUI shutdown if it belongs to this PID.
pub(crate) fn cleanup_endpoint_file() {
    #[cfg(not(test))]
    cleanup_endpoint_file_at(&endpoint_file_path(), std::process::id());
}

/// Start an in-process localhost bridge for `oxi headless --daemon` without publishing
/// `browser.endpoint` to disk, so it never shadows a desktop GUI running on the same machine.
pub(crate) fn ensure_started_daemon() -> Option<BridgeEndpoint> {
    if let Some(ep) = DAEMON_ENDPOINT.get() {
        return Some(ep.clone());
    }
    let _ = crate::runtime::runtime().ok()?;
    let (ep, listener, token) = bind_bridge()?;
    if DAEMON_ENDPOINT.set(ep.clone()).is_err() {
        return DAEMON_ENDPOINT.get().cloned();
    }
    spawn_bridge_accept_loop(listener, token);
    Some(ep)
}

fn bind_bridge() -> Option<(BridgeEndpoint, std::net::TcpListener, String)> {
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    std_listener.set_nonblocking(true).ok()?;
    let addr = std_listener.local_addr().ok()?;

    let mut token_bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut token_bytes);
    let token: String = token_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let endpoint = BridgeEndpoint {
        url: format!("http://{addr}/tool"),
        token: token.clone(),
    };
    Some((endpoint, std_listener, token))
}

fn spawn_bridge_accept_loop(std_listener: std::net::TcpListener, token: String) {
    let Ok(rt) = crate::runtime::runtime() else {
        return;
    };
    rt.spawn(async move {
        let Ok(listener) = TcpListener::from_std(std_listener) else {
            return;
        };
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                continue;
            };
            let expected_token = token.clone();
            tokio::spawn(async move {
                let _ = handle_connection(&mut stream, &expected_token).await;
            });
        }
    });
}

/// Start the in-app localhost bridge (once per GUI process) and return its URL + token.
pub(crate) fn ensure_started() -> Option<BridgeEndpoint> {
    if let Some(ep) = ENDPOINT.get() {
        return Some(ep.clone());
    }
    let _ = crate::runtime::runtime().ok()?;
    let (endpoint, std_listener, token) = bind_bridge()?;

    if ENDPOINT.set(endpoint.clone()).is_err() {
        return ENDPOINT.get().cloned();
    }

    #[cfg(not(test))]
    {
        let visible = super::BrowserManager::shared().gui_window_visible();
        LAST_ADVERTISED_GUI_VISIBLE.store(visible, Ordering::Release);
        HAS_ADVERTISED_GUI_VISIBLE.store(true, Ordering::Release);
        if let Err(e) = write_endpoint_file_at(
            &endpoint_file_path(),
            &endpoint,
            std::process::id(),
            visible,
        ) {
            log::warn!("browser ipc: failed writing endpoint file: {e}");
        }
    }

    spawn_bridge_accept_loop(std_listener, token);
    Some(endpoint)
}

/// URL of the password-request path on the same bridge (see `crate::askpass`).
pub(crate) fn askpass_url(ep: &BridgeEndpoint) -> Option<String> {
    if !is_loopback_url(&ep.url) {
        return None;
    }
    let base = ep.url.strip_suffix("/tool").unwrap_or(&ep.url);
    Some(format!("{base}{}", crate::askpass::BRIDGE_PATH))
}

/// Active GUI bridge endpoint if this process started it.
pub(crate) fn active_endpoint() -> Option<BridgeEndpoint> {
    ENDPOINT.get().cloned()
}

/// Active daemon-local bridge endpoint if this headless process started it.
pub(crate) fn daemon_endpoint() -> Option<BridgeEndpoint> {
    DAEMON_ENDPOINT.get().cloned()
}

/// This process's own bridge, otherwise a running Oxi GUI's from
/// `config_dir()/run/browser.endpoint`. For password requests: browser calls go through
/// [`try_call_remote`], which also looks at whether the GUI's window can be seen.
pub(crate) fn resolved_endpoint() -> Option<BridgeEndpoint> {
    active_endpoint().or_else(read_persisted_endpoint)
}

enum ForwardError {
    /// Could not connect to the bridge (e.g. GUI closed or restarted on a new port).
    Unreachable,
    /// Bridge is reachable, but asked the caller to run locally (e.g. hidden/unresponsive GUI).
    FallbackLocal,
    /// The app has no place for this chat's pages: the caller has to use a browser of its own.
    Unplaced,
    /// Connected, but the bridge returned an HTTP/protocol error.
    Protocol(String),
}

fn post_tool(
    ep: &BridgeEndpoint,
    chat: Option<&ChatIdentity>,
    name: &str,
    args: &Value,
    require_visible_gui: bool,
    can_run_locally: bool,
) -> Result<Result<String, String>, ForwardError> {
    if !is_loopback_url(&ep.url) {
        return Err(ForwardError::Protocol(
            "refusing non-loopback browser bridge URL".into(),
        ));
    }
    let rt = crate::runtime::runtime()
        .map_err(|e| ForwardError::Protocol(format!("browser bridge runtime error: {e}")))?;

    let url = ep.url.clone();
    let token = ep.token.clone();
    let mut body = json!({
        "name": name,
        "arguments": args,
    });
    if let Some(chat) = chat {
        body["chat"] = chat.to_json();
    }
    if require_visible_gui {
        body["require_visible_gui"] = json!(true);
    }
    if can_run_locally {
        body["can_run_locally"] = json!(true);
    }

    rt.block_on(async move {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| ForwardError::Protocol(format!("bridge HTTP client error: {e}")))?;
        let resp = match client
            .post(&url)
            .bearer_auth(&token)
            .json(&body)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(e) if e.is_connect() => return Err(ForwardError::Unreachable),
            Err(e) => {
                return Err(ForwardError::Protocol(format!(
                    "failed reaching oxi browser bridge: {e}"
                )));
            }
        };
        let status = resp.status();
        let val: Value = resp.json().await.map_err(|e| {
            ForwardError::Protocol(format!("invalid bridge response (HTTP {status}): {e}"))
        })?;
        if !status.is_success() {
            let err = val["error"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("browser bridge returned HTTP {status}"));
            return Err(ForwardError::Protocol(err));
        }
        if val["ok"].as_bool() == Some(true) {
            Ok(Ok(val["output"].as_str().unwrap_or_default().to_string()))
        } else if val["unplaced"].as_bool() == Some(true) {
            Err(ForwardError::Unplaced)
        } else if val["fallback_local"].as_bool() == Some(true) {
            Err(ForwardError::FallbackLocal)
        } else {
            Ok(Err(val["error"]
                .as_str()
                .unwrap_or("browser bridge returned an error")
                .to_string()))
        }
    })
}

/// How long a chat the app has no place for goes straight to this process's own browser. Asking
/// the app each time would hold up every call while it looks for the chat.
const UNPLACED_FOR: Duration = Duration::from_secs(60);

/// The chats the app had no place for, and when it said so.
static UNPLACED: Mutex<Vec<(Option<ChatIdentity>, Instant)>> = Mutex::new(Vec::new());

fn unplaced_chats() -> MutexGuard<'static, Vec<(Option<ChatIdentity>, Instant)>> {
    let mut chats = UNPLACED.lock().unwrap_or_else(|e| e.into_inner());
    chats.retain(|(_, at)| at.elapsed() < UNPLACED_FOR);
    chats
}

fn should_forward_in_local_mode(entry: &PersistedEndpoint) -> bool {
    entry.gui_window_visible == Some(true)
}

/// Forward a browser tool call from an external `oxi acp-todo-mcp` process or `oxi headless --daemon`
/// to a running Oxi GUI bridge so the page shows in a browser tab.
/// Returns `None` when this process hosts the bridge itself, when no live visible GUI bridge is
/// suitable, or when the bridge asks to fall back to in-process headless Chromium.
pub(crate) fn try_call_remote(
    chat: Option<&ChatIdentity>,
    name: &str,
    args: &Value,
) -> Option<Result<String, String>> {
    // 1. Explicit env bridge (passed to `oxi acp-todo-mcp` by a running GUI process).
    if let (Ok(url), Ok(token)) = (
        std::env::var(BRIDGE_URL_ENV),
        std::env::var(BRIDGE_TOKEN_ENV),
    ) {
        let url = url.trim().to_string();
        let token = token.trim().to_string();
        if !url.is_empty() && !token.is_empty() {
            let env_ep = BridgeEndpoint { url, token };
            match post_tool(&env_ep, chat, name, args, false, false) {
                Ok(res) => return Some(res),
                Err(ForwardError::FallbackLocal | ForwardError::Unplaced) => return None,
                Err(ForwardError::Protocol(e)) => return Some(Err(e)),
                Err(ForwardError::Unreachable) => {
                    // The GUI may have restarted on a new ephemeral port; check the fresh endpoint file.
                    if let Some(fresh) = read_persisted_endpoint()
                        && fresh != env_ep
                    {
                        match post_tool(&fresh, chat, name, args, false, false) {
                            Ok(res) => return Some(res),
                            Err(ForwardError::FallbackLocal | ForwardError::Unplaced) => {
                                return None;
                            }
                            Err(ForwardError::Protocol(e)) => return Some(Err(e)),
                            Err(ForwardError::Unreachable) => {}
                        }
                    }
                    // No live GUI bridge reachable — fall back to local Chromium.
                    return None;
                }
            }
        }
    }

    // 2. If this process IS the GUI or daemon bridge host, execute directly in-process.
    if ENDPOINT.get().is_some() || DAEMON_ENDPOINT.get().is_some() {
        return None;
    }

    // 3. Separate process (e.g. `oxi acp-todo-mcp` started by the daemon):
    //    when LOCAL_MODE_ENV is set, first try a persisted GUI endpoint that explicitly
    //    advertises a visible window, then fall back to the daemon's own loopback bridge so
    //    remote viewers always see the daemon's shared Chromium session.
    let local_mode = std::env::var_os(LOCAL_MODE_ENV).is_some();
    if let Some(entry) = read_persisted_entry()
        && (!local_mode || should_forward_in_local_mode(&entry))
        && !unplaced_chats().iter().any(|(c, _)| c.as_ref() == chat)
    {
        match post_tool(&entry.endpoint, chat, name, args, local_mode, true) {
            Ok(res) => return Some(res),
            Err(ForwardError::Unplaced) => {
                unplaced_chats().push((chat.cloned(), Instant::now()));
            }
            Err(ForwardError::FallbackLocal | ForwardError::Unreachable) => {}
            Err(ForwardError::Protocol(e)) => return Some(Err(e)),
        }
    }

    if let Some(daemon_ep) = read_daemon_endpoint_from_env() {
        match post_tool(&daemon_ep, chat, name, args, false, false) {
            Ok(res) => return Some(res),
            Err(
                ForwardError::FallbackLocal | ForwardError::Unreachable | ForwardError::Unplaced,
            ) => {}
            Err(ForwardError::Protocol(e)) => return Some(Err(e)),
        }
    }
    None
}

fn parse_daemon_endpoint(url: &str, token: &str) -> Option<BridgeEndpoint> {
    let url = url.trim().to_string();
    let token = token.trim().to_string();
    if url.is_empty() || token.is_empty() || !is_loopback_url(&url) {
        return None;
    }
    Some(BridgeEndpoint { url, token })
}

fn read_daemon_endpoint_from_env() -> Option<BridgeEndpoint> {
    let url = std::env::var(DAEMON_BRIDGE_URL_ENV).ok()?;
    let token = std::env::var(DAEMON_BRIDGE_TOKEN_ENV).ok()?;
    parse_daemon_endpoint(&url, &token)
}

async fn handle_connection(
    stream: &mut tokio::net::TcpStream,
    expected_token: &str,
) -> Result<(), String> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = tokio::time::timeout(READ_TIMEOUT, async {
        loop {
            let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(None);
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok(Some(pos));
            }
            if buf.len() > 16 * 1024 {
                return Err("headers_too_large".to_string());
            }
        }
    })
    .await
    .map_err(|_| "header read timed out".to_string())?;

    let header_end = match header_end {
        Ok(Some(pos)) => pos,
        Ok(None) => return Ok(()),
        Err(e) if e == "headers_too_large" => {
            write_http_json(
                stream,
                413,
                &json!({"ok": false, "error": "headers too large"}),
            )
            .await;
            return Ok(());
        }
        Err(e) => return Err(e),
    };

    let headers_str = String::from_utf8_lossy(&buf[..header_end]);
    let path = headers_str
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_default()
        .to_string();
    let mut authorized = false;
    let mut content_len: usize = 0;
    for line in headers_str.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("authorization")
                && v.strip_prefix("Bearer ") == Some(expected_token)
            {
                authorized = true;
            } else if k.eq_ignore_ascii_case("content-length") {
                content_len = v.parse::<usize>().unwrap_or(0);
            }
        }
    }

    if !authorized {
        write_http_json(stream, 401, &json!({"ok": false, "error": "unauthorized"})).await;
        return Ok(());
    }
    if content_len > MAX_BODY_BYTES {
        write_http_json(
            stream,
            413,
            &json!({"ok": false, "error": "body too large"}),
        )
        .await;
        return Ok(());
    }

    let body_start = header_end + 4;
    tokio::time::timeout(READ_TIMEOUT, async {
        while buf.len() < body_start + content_len {
            let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|_| "body read timed out".to_string())??;

    let body_slice = &buf[body_start..(body_start + content_len).min(buf.len())];
    let parsed: Value = match serde_json::from_slice(body_slice) {
        Ok(v) => v,
        Err(e) => {
            write_http_json(
                stream,
                400,
                &json!({"ok": false, "error": format!("invalid JSON: {e}")}),
            )
            .await;
            return Ok(());
        }
    };

    if path == crate::askpass::BRIDGE_PATH {
        let reply = crate::askpass::handle_bridge_request(&parsed).await;
        write_http_json(stream, 200, &reply).await;
        return Ok(());
    }

    let name = parsed["name"].as_str().unwrap_or_default().to_string();
    let args = parsed
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let require_visible_gui = parsed["require_visible_gui"].as_bool().unwrap_or(false);
    let can_run_locally = parsed["can_run_locally"].as_bool().unwrap_or(false);

    if let Some(reason) = reject_for_hidden_gui(require_visible_gui) {
        write_http_json(
            stream,
            200,
            &json!({"ok": false, "fallback_local": true, "error": reason}),
        )
        .await;
        return Ok(());
    }

    let result = match ChatIdentity::from_json(&parsed["chat"]) {
        Ok(chat) => tokio::task::spawn_blocking(move || {
            super::tools::call_local(chat.as_ref(), &name, &args)
        })
        .await
        .unwrap_or_else(|e| Err(format!("browser task failed: {e}"))),
        Err(e) => Err(e),
    };

    match result {
        Ok(output) => {
            write_http_json(stream, 200, &json!({"ok": true, "output": output})).await;
        }
        // Such as a scheduled run of an assistant that was never opened in the app.
        Err(error) if can_run_locally && super::agent_pages::is_unplaced_error(&error) => {
            write_http_json(
                stream,
                200,
                &json!({"ok": false, "unplaced": true, "error": error}),
            )
            .await;
        }
        Err(error) if super::webview::is_unresponsive_error(&error) => {
            write_http_json(
                stream,
                200,
                &json!({"ok": false, "fallback_local": true, "error": error}),
            )
            .await;
        }
        Err(error) => {
            write_http_json(stream, 200, &json!({"ok": false, "error": error})).await;
        }
    }
    Ok(())
}

fn reject_for_hidden_gui(require_visible_gui: bool) -> Option<&'static str> {
    if !require_visible_gui {
        return None;
    }
    // A hidden or covered page still runs, and an agent's page usually starts in a tab behind
    // others, so only the window counts.
    if !super::BrowserManager::shared().gui_window_visible() {
        return Some("GUI window is hidden or minimized; falling back to local headless Chromium");
    }
    None
}

async fn write_http_json(stream: &mut tokio::net::TcpStream, status: u16, body: &Value) {
    let payload = body.to_string();
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {payload}",
        payload.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_file_roundtrip_and_pid_guarded_cleanup() {
        let dir =
            crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-browser-ipc-test", "d");
        let path = dir.join("run").join("browser.endpoint");
        let ep = BridgeEndpoint {
            url: "http://127.0.0.1:45678/tool".into(),
            token: "deadbeef".into(),
        };
        write_endpoint_file_at(&path, &ep, 4242, true).unwrap();
        let entry = read_endpoint_file_at(&path).expect("endpoint file should parse");
        assert_eq!(entry.endpoint, ep);
        assert_eq!(entry.pid, Some(4242));
        assert_eq!(entry.gui_window_visible, Some(true));
        assert!(should_forward_in_local_mode(&entry));

        write_endpoint_file_at(&path, &ep, 4242, false).unwrap();
        let hidden = read_endpoint_file_at(&path).expect("endpoint file should parse");
        assert_eq!(hidden.gui_window_visible, Some(false));
        assert!(!should_forward_in_local_mode(&hidden));

        // Cleanup by another PID must leave the file intact.
        cleanup_endpoint_file_at(&path, 9999);
        assert!(path.exists());

        // Cleanup by the owning PID removes it.
        cleanup_endpoint_file_at(&path, 4242);
        assert!(!path.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_call_with_a_broken_chat_gets_an_error_and_runs_nothing() {
        let rt = crate::runtime::runtime().unwrap();
        let addr = rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                handle_connection(&mut stream, "secret").await.unwrap();
            });
            addr
        });
        let reply: Value = rt.block_on(async {
            let call = reqwest::Client::new()
                .post(format!("http://{addr}/tool"))
                .bearer_auth("secret")
                .json(&json!({"name": "browser_tabs", "arguments": {}, "chat": "a"}));
            call.send().await.unwrap().json().await.unwrap()
        });
        assert_eq!(reply["ok"], false);
        assert!(reply["error"].as_str().unwrap().contains("names its chat"));
    }

    #[test]
    fn legacy_endpoint_without_visibility_skips_forwarding_in_local_mode() {
        let dir =
            crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-browser-ipc-legacy", "d");
        let path = dir.join("browser.endpoint");
        fs::create_dir_all(&dir).unwrap();
        crate::fsutil::write_atomic(
            &path,
            br#"{"url":"http://127.0.0.1:45678/tool","token":"secret","pid":1}"#,
        )
        .unwrap();
        let entry = read_endpoint_file_at(&path).expect("legacy endpoint should parse");
        assert_eq!(entry.gui_window_visible, None);
        assert!(!should_forward_in_local_mode(&entry));
        let _ = fs::remove_dir_all(&dir);
    }

    /// What a forwarded call makes of the bridge answering `body`.
    async fn answered(body: &'static str) -> Result<Result<String, String>, ForwardError> {
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let ep = BridgeEndpoint {
            url: format!("http://{addr}/tool"),
            token: "tok".into(),
        };
        let res = tokio::task::spawn_blocking(move || {
            post_tool(&ep, None, "browser_snapshot", &json!({}), true, true)
        })
        .await
        .unwrap();
        server.await.unwrap();
        res
    }

    #[tokio::test]
    async fn post_tool_reports_fallback_local_from_bridge() {
        let hidden = answered(r#"{"ok":false,"fallback_local":true,"error":"GUI hidden"}"#).await;
        assert!(matches!(hidden, Err(ForwardError::FallbackLocal)));
        let unplaced = answered(r#"{"ok":false,"unplaced":true,"error":"no such chat"}"#).await;
        assert!(matches!(unplaced, Err(ForwardError::Unplaced)));
    }

    #[test]
    fn endpoint_file_rejects_non_loopback_urls() {
        let dir =
            crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-browser-ipc-sec", "d");
        let path = dir.join("browser.endpoint");
        fs::create_dir_all(&dir).unwrap();
        crate::fsutil::write_atomic(
            &path,
            br#"{"url":"https://evil.example/tool","token":"secret","pid":1}"#,
        )
        .unwrap();
        assert!(read_endpoint_file_at(&path).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn daemon_endpoint_parser_accepts_only_loopback_with_token() {
        let ok = parse_daemon_endpoint("http://127.0.0.1:41234/tool", "abc").unwrap();
        assert_eq!(ok.url, "http://127.0.0.1:41234/tool");
        assert_eq!(ok.token, "abc");
        assert!(parse_daemon_endpoint("http://127.0.0.1:41234/tool", "  ").is_none());
        assert!(parse_daemon_endpoint("https://remote.example/tool", "abc").is_none());
    }

    #[tokio::test]
    async fn daemon_bridge_binds_loopback_and_rejects_unauthorized() {
        let ep = ensure_started_daemon().expect("daemon bridge should bind");
        assert!(is_loopback_url(&ep.url));
        assert!(daemon_endpoint().is_some());
        let client = reqwest::Client::new();
        let resp = client
            .post(&ep.url)
            .bearer_auth("wrong")
            .json(&json!({"name": "browser_snapshot", "arguments": {}}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 401);
    }
}
