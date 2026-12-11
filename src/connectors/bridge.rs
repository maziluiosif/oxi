//! `oxi mcp-bridge <name> <url> [--oauth]`: a stdio MCP server that forwards every message to
//! a Streamable HTTP MCP server and adds the credentials oxi keeps for it.
//!
//! Agents spawn MCP servers themselves and only know static headers, so a connector whose
//! token expires (OAuth), or whose secrets must stay out of process arguments, is handed to
//! them as this bridge instead of its URL. The bridge reads the server's secrets by name from
//! oxi's secret store (bearer token, extra headers) and, with `--oauth`, a signed-in access
//! token that it refreshes when it runs out ([`crate::oauth::mcp`]).
//!
//! One JSON-RPC message per stdin line goes out as one POST; the server's answer (a JSON body
//! or an SSE stream) comes back as one message per stdout line. Requests run concurrently;
//! notifications and responses go out in order. When the server forgets the session (404),
//! the bridge opens a new one by replaying `initialize` and retries.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::settings::McpServerConfig;

pub const SUBCOMMAND: &str = "mcp-bridge";
const OAUTH_FLAG: &str = "--oauth";
const SESSION_HEADER: &str = "mcp-session-id";
const PROTOCOL_HEADER: &str = "mcp-protocol-version";
const REINIT_ID: &str = "oxi-bridge-reinitialize";

/// The stdio server agents get for `server`: this oxi running the bridge. `None` when the
/// executable cannot be found (agents then get the server as it is).
pub fn stdio_config(server: &McpServerConfig) -> Option<McpServerConfig> {
    let exe = std::env::current_exe().ok()?;
    let mut args = vec![
        SUBCOMMAND.to_string(),
        server.name.trim().to_string(),
        server.url.trim().to_string(),
    ];
    if server.oauth {
        args.push(OAUTH_FLAG.to_string());
    }
    Some(McpServerConfig {
        name: server.name.clone(),
        enabled: server.enabled,
        transport: crate::settings::McpTransport::Stdio,
        command: exe.to_string_lossy().into_owned(),
        args,
        timeout_secs: server.timeout_secs,
        catalog_id: server.catalog_id.clone(),
        ..Default::default()
    })
}

/// Entry point for `oxi mcp-bridge`; returns the exit code.
pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let (Some(name), Some(url)) = (args.first(), args.get(1)) else {
        eprintln!("usage: oxi {SUBCOMMAND} <name> <url> [{OAUTH_FLAG}]");
        return 2;
    };
    let oauth = args.iter().skip(2).any(|a| a == OAUTH_FLAG);
    let secrets = crate::secrets::load_unified()
        .mcp
        .get(name.as_str())
        .cloned()
        .unwrap_or_default();
    let mut headers = McpServerConfig {
        headers: secrets.headers,
        ..Default::default()
    }
    .header_pairs();
    headers.retain(|(k, _)| !super::is_auth_header(k) || !oauth);
    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("mcp-bridge: {e}");
            return 1;
        }
    };
    let bridge = Arc::new(Bridge {
        name: name.clone(),
        url: url.clone(),
        oauth,
        bearer: secrets.bearer_token.trim().to_string(),
        headers,
        client,
        state: Mutex::new(State::default()),
        out: tokio::sync::Mutex::new(tokio::io::stdout()),
    });
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("mcp-bridge: {e}");
            return 1;
        }
    };
    runtime.block_on(bridge.serve());
    0
}

#[derive(Default)]
struct State {
    session: Option<String>,
    protocol: Option<String>,
    /// The client's `initialize` and `notifications/initialized`, replayed when the server
    /// loses the session.
    initialize: Option<Value>,
    initialized: Option<Value>,
}

struct Bridge {
    name: String,
    url: String,
    oauth: bool,
    bearer: String,
    headers: Vec<(String, String)>,
    client: reqwest::Client,
    state: Mutex<State>,
    out: tokio::sync::Mutex<tokio::io::Stdout>,
}

/// Why a POST failed.
enum Failure {
    /// 401: the credentials were turned down.
    Unauthorized,
    /// 404 while a session was open: the server forgot it.
    SessionLost,
    Other(String),
}

impl Bridge {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn serve(self: Arc<Self>) {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        let mut tasks = tokio::task::JoinSet::new();
        while let Ok(Some(line)) = lines.next_line().await {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<Value>(line) else {
                eprintln!("mcp-bridge: skipping a line that is not JSON");
                continue;
            };
            let method = msg
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let is_request = msg.get("id").is_some() && !method.is_empty();
            if method == "initialize" {
                self.state().initialize = Some(msg.clone());
            } else if method == "notifications/initialized" {
                self.state().initialized = Some(msg.clone());
            }
            if is_request && method != "initialize" {
                let bridge = self.clone();
                tasks.spawn(async move { bridge.forward(msg).await });
            } else {
                // `initialize` sets up the session everything else uses; notifications and
                // responses keep their order.
                self.forward(msg).await;
            }
            while tasks.try_join_next().is_some() {}
        }
        // stdin closed: the agent is done. Let calls in flight answer, then end the session.
        while tasks.join_next().await.is_some() {}
        self.end_session().await;
    }

    /// Send `msg` and pass on what comes back; answer a failed request with an error.
    async fn forward(&self, msg: Value) {
        let id = msg.get("method").and(msg.get("id")).cloned();
        let mut refreshed = false;
        let mut reopened = false;
        loop {
            match self.post(&msg, id.as_ref(), refreshed).await {
                Ok(()) => return,
                Err(Failure::Unauthorized) if self.oauth && !refreshed => refreshed = true,
                Err(Failure::SessionLost) if !reopened => {
                    reopened = true;
                    if let Err(e) = self.reopen().await {
                        return self.fail(id, &e).await;
                    }
                }
                Err(Failure::Unauthorized) => {
                    let message = if self.oauth {
                        format!(
                            "`{}` is signed out. Sign in again in Settings → Connectors.",
                            self.name
                        )
                    } else {
                        format!(
                            "`{}` turned the token down (HTTP 401). Check it in Settings → Tools & MCP.",
                            self.name
                        )
                    };
                    return self.fail(id, &message).await;
                }
                Err(Failure::SessionLost) => {
                    return self.fail(id, "the server keeps losing the session").await;
                }
                Err(Failure::Other(e)) => return self.fail(id, &e).await,
            }
        }
    }

    /// A JSON-RPC error for request `id`; failed notifications only get logged.
    async fn fail(&self, id: Option<Value>, message: &str) {
        eprintln!("mcp-bridge {}: {message}", self.name);
        if let Some(id) = id {
            self.emit(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32603, "message": format!("MCP `{}`: {message}", self.name) },
            }))
            .await;
        }
    }

    /// Start a new session after the server dropped the old one.
    async fn reopen(&self) -> Result<(), String> {
        let (initialize, initialized) = {
            let mut state = self.state();
            state.session = None;
            (state.initialize.clone(), state.initialized.clone())
        };
        let Some(mut initialize) = initialize else {
            return Err("the server lost the session before it was set up".into());
        };
        // Its answer is not for the agent, which already has one.
        initialize["id"] = json!(REINIT_ID);
        self.post_quiet(&initialize).await?;
        if let Some(initialized) = initialized {
            self.post_quiet(&initialized).await?;
        }
        Ok(())
    }

    async fn post_quiet(&self, msg: &Value) -> Result<(), String> {
        let res = self.send(msg, false).await?;
        let status = res.status();
        self.remember_session(&res, msg);
        if !status.is_success() {
            return Err(format!("HTTP {status} while reopening the session"));
        }
        // Drain the body so the connection can be reused.
        let _ = res.bytes().await;
        Ok(())
    }

    async fn apply_auth(
        &self,
        mut req: reqwest::RequestBuilder,
        force_refresh: bool,
        strict_oauth: bool,
    ) -> Result<reqwest::RequestBuilder, String> {
        for (k, v) in &self.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if self.oauth {
            match crate::oauth::mcp::access_token(&self.name, &self.url, force_refresh).await {
                Ok(token) => req = req.bearer_auth(token),
                Err(e) if strict_oauth => return Err(e),
                Err(_) => {}
            }
        } else if !self.bearer.is_empty() {
            req = req.bearer_auth(&self.bearer);
        }
        Ok(req)
    }

    async fn send(&self, msg: &Value, force_refresh: bool) -> Result<reqwest::Response, String> {
        let req = self
            .client
            .post(&self.url)
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .json(msg);
        let mut req = self.apply_auth(req, force_refresh, true).await?;
        let (session, protocol) = {
            let state = self.state();
            (state.session.clone(), state.protocol.clone())
        };
        if let Some(session) = session {
            req = req.header(SESSION_HEADER, session);
        }
        if let Some(protocol) = protocol {
            req = req.header(PROTOCOL_HEADER, protocol);
        }
        req.send().await.map_err(|e| error_chain(&e))
    }

    fn remember_session(&self, res: &reqwest::Response, msg: &Value) {
        if let Some(session) = res
            .headers()
            .get(SESSION_HEADER)
            .and_then(|v| v.to_str().ok())
            && msg.get("method").and_then(Value::as_str) == Some("initialize")
        {
            self.state().session = Some(session.to_string());
        }
    }

    async fn post(
        &self,
        msg: &Value,
        id: Option<&Value>,
        force_refresh: bool,
    ) -> Result<(), Failure> {
        let had_session = self.state().session.is_some();
        let res = self
            .send(msg, force_refresh)
            .await
            .map_err(Failure::Other)?;
        self.remember_session(&res, msg);
        let status = res.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(Failure::Unauthorized);
        }
        if status == reqwest::StatusCode::NOT_FOUND && had_session {
            return Err(Failure::SessionLost);
        }
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            let snippet: String = body.trim().chars().take(300).collect();
            return Err(Failure::Other(if snippet.is_empty() {
                format!("HTTP {status}")
            } else {
                format!("HTTP {status}: {snippet}")
            }));
        }
        let Some(id) = id else {
            // A notification or a response: 202, nothing to pass on.
            return Ok(());
        };
        let is_sse = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/event-stream"));
        if !is_sse {
            let body = res
                .text()
                .await
                .map_err(|e| Failure::Other(error_chain(&e)))?;
            let value: Value = serde_json::from_str(&body)
                .map_err(|e| Failure::Other(format!("the server sent invalid JSON: {e}")))?;
            // A batch is unusual but allowed.
            for message in json_messages(value) {
                self.pass_on(message).await;
            }
            return Ok(());
        }
        let mut stream = res.bytes_stream();
        let mut buf = String::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| Failure::Other(error_chain(&e)))?;
            buf.push_str(&String::from_utf8_lossy(&chunk).replace("\r\n", "\n"));
            while let Some(pos) = buf.find("\n\n") {
                let event: String = buf.drain(..pos + 2).collect();
                for message in sse_messages(&event) {
                    let done = message.get("id") == Some(id) && message.get("method").is_none();
                    self.pass_on(message).await;
                    if done {
                        return Ok(());
                    }
                }
            }
        }
        for message in sse_messages(&buf) {
            self.pass_on(message).await;
        }
        Ok(())
    }

    /// Hand a server message to the agent, noting the protocol version it agreed to.
    async fn pass_on(&self, message: Value) {
        if message.get("id").and_then(Value::as_str) == Some(REINIT_ID) {
            return;
        }
        if let Some(version) = message
            .pointer("/result/protocolVersion")
            .and_then(Value::as_str)
        {
            self.state().protocol = Some(version.to_string());
        }
        self.emit(&message).await;
    }

    async fn emit(&self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        let mut out = self.out.lock().await;
        let _ = out.write_all(line.as_bytes()).await;
        let _ = out.flush().await;
    }

    /// Tell the server the session is over (best effort).
    async fn end_session(&self) {
        let Some(session) = self.state().session.clone() else {
            return;
        };
        let req = self
            .client
            .delete(&self.url)
            .header(SESSION_HEADER, session);
        if let Ok(req) = self.apply_auth(req, false, false).await {
            let _ = req.timeout(Duration::from_secs(5)).send().await;
        }
    }
}

fn json_messages(value: Value) -> Vec<Value> {
    match value {
        Value::Array(batch) => batch,
        other => vec![other],
    }
}

/// The JSON messages in one SSE event (`data:` lines joined).
fn sse_messages(event: &str) -> Vec<Value> {
    let data: Vec<&str> = event
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .map(|d| d.strip_prefix(' ').unwrap_or(d))
        .collect();
    if data.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Value>(&data.join("\n"))
        .map(json_messages)
        .unwrap_or_default()
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let text = s.to_string();
        if !out.contains(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = s.source();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_events_carry_one_message_or_a_batch() {
        let one = sse_messages("event: message\ndata: {\"id\":1}\n\n");
        assert_eq!(one, vec![json!({"id": 1})]);
        let split = sse_messages("data: {\"id\":\ndata: 2}\n\n");
        assert_eq!(split, vec![json!({"id": 2})]);
        let batch = sse_messages("data: [{\"a\":1},{\"b\":2}]\n\n");
        assert_eq!(batch.len(), 2);
        assert!(sse_messages(": keep-alive\n\n").is_empty());
    }

    #[test]
    fn the_bridge_keeps_the_name_and_secrets_stay_out_of_its_arguments() {
        let server = McpServerConfig {
            name: "notion".into(),
            transport: crate::settings::McpTransport::Http,
            url: "https://mcp.notion.com/mcp".into(),
            bearer_token: "secret".into(),
            headers: "X-Key: also-secret".into(),
            oauth: true,
            timeout_secs: Some(90),
            ..Default::default()
        };
        let bridge = stdio_config(&server).unwrap();
        assert_eq!(bridge.args[0], SUBCOMMAND);
        assert_eq!(bridge.name, "notion");
        assert_eq!(bridge.transport, crate::settings::McpTransport::Stdio);
        assert_eq!(
            bridge.args,
            [
                SUBCOMMAND,
                "notion",
                "https://mcp.notion.com/mcp",
                OAUTH_FLAG
            ]
        );
        assert_eq!(bridge.timeout_secs, Some(90));
        assert!(bridge.env.is_empty() && bridge.bearer_token.is_empty());
        assert!(bridge.headers.is_empty());
    }
}
