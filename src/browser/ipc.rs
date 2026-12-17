//! Localhost HTTP bridge so external MCP subprocesses (`oxi acp-todo-mcp` used by Claude Code,
//! Codex, OpenCode, Gemini CLI, etc.) drive the exact same live `BrowserManager` rendered in
//! Oxi's interactive Browser panel.
//!
//! Security: binds strictly to `127.0.0.1:0` and requires a per-process 256-bit random bearer
//! token passed only via environment variables to Oxi's child MCP processes.

use std::sync::OnceLock;

use rand::Rng as _;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

pub const BRIDGE_URL_ENV: &str = "OXI_BROWSER_BRIDGE_URL";
pub const BRIDGE_TOKEN_ENV: &str = "OXI_BROWSER_BRIDGE_TOKEN";

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct BridgeEndpoint {
    pub url: String,
    pub token: String,
}

static ENDPOINT: OnceLock<BridgeEndpoint> = OnceLock::new();

/// Start the in-app localhost bridge (once per GUI process) and return its URL + token.
pub(crate) fn ensure_started() -> Option<BridgeEndpoint> {
    if let Some(ep) = ENDPOINT.get() {
        return Some(ep.clone());
    }
    let rt = crate::runtime::runtime().ok()?;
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

    if ENDPOINT.set(endpoint.clone()).is_err() {
        return ENDPOINT.get().cloned();
    }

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

    Some(endpoint)
}

/// Active bridge endpoint if this process started it.
pub(crate) fn active_endpoint() -> Option<BridgeEndpoint> {
    ENDPOINT.get().cloned()
}

/// Forward a browser tool call from an external `oxi acp-todo-mcp` process to the running GUI app
/// if `OXI_BROWSER_BRIDGE_URL` and `OXI_BROWSER_BRIDGE_TOKEN` are present in the environment.
pub(crate) fn try_call_remote(name: &str, args: &Value) -> Option<Result<String, String>> {
    let url = std::env::var(BRIDGE_URL_ENV).ok()?;
    let token = std::env::var(BRIDGE_TOKEN_ENV).ok()?;
    if url.trim().is_empty() || token.trim().is_empty() {
        return None;
    }

    let rt = match crate::runtime::runtime() {
        Ok(rt) => rt,
        Err(e) => return Some(Err(format!("browser bridge runtime error: {e}"))),
    };

    let body = json!({
        "name": name,
        "arguments": args,
    });

    let res = rt.block_on(async move {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(|e| format!("bridge HTTP client error: {e}"))?;
        let resp = client
            .post(&url)
            .bearer_auth(&token)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("failed reaching oxi browser bridge: {e}"))?;
        let status = resp.status();
        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("invalid bridge response (HTTP {status}): {e}"))?;
        if val["ok"].as_bool() == Some(true) {
            Ok(val["output"].as_str().unwrap_or_default().to_string())
        } else {
            Err(val["error"]
                .as_str()
                .unwrap_or("browser bridge returned an error")
                .to_string())
        }
    });
    Some(res)
}

async fn handle_connection(
    stream: &mut tokio::net::TcpStream,
    expected_token: &str,
) -> Result<(), String> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 16 * 1024 {
            write_http_json(
                stream,
                413,
                &json!({"ok": false, "error": "headers too large"}),
            )
            .await;
            return Ok(());
        }
    };

    let headers_str = String::from_utf8_lossy(&buf[..header_end]);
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
    while buf.len() < body_start + content_len {
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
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

    let name = parsed["name"].as_str().unwrap_or_default().to_string();
    let args = parsed
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let result = tokio::task::spawn_blocking(move || super::tools::call_local(&name, &args))
        .await
        .unwrap_or_else(|e| Err(format!("browser task failed: {e}")));

    match result {
        Ok(output) => {
            write_http_json(stream, 200, &json!({"ok": true, "output": output})).await;
        }
        Err(error) => {
            write_http_json(stream, 200, &json!({"ok": false, "error": error})).await;
        }
    }
    Ok(())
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
