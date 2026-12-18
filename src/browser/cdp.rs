//! Async Chrome DevTools Protocol (CDP) session client over [`super::ws`].

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};

use super::ws::{WsIncoming, WsWriter};

const MAX_CONSOLE_ENTRIES: usize = 200;
const MAX_NETWORK_ERRORS: usize = 100;
const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsoleEntry {
    pub level: String,
    pub text: String,
    pub url: Option<String>,
    pub line: Option<u64>,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkError {
    pub url: String,
    pub method: String,
    pub status: Option<u16>,
    pub reason: String,
    pub timestamp_ms: u64,
}

#[derive(Default)]
struct EventStore {
    console: VecDeque<ConsoleEntry>,
    network_errors: VecDeque<NetworkError>,
    pending_requests: HashMap<String, (String, String)>,
    last_url: Option<String>,
    alive: bool,
}

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// Latest encoded screencast frame (JPEG bytes). A `watch` keeps only the newest one, so a slow
/// consumer skips stale frames instead of building a backlog.
pub(crate) type FrameRx = watch::Receiver<Option<Arc<Vec<u8>>>>;

pub(crate) struct CdpSession {
    writer: Arc<AsyncMutex<WsWriter>>,
    pending: PendingMap,
    events: Arc<Mutex<EventStore>>,
    next_id: Arc<AtomicU64>,
    reader_task: tokio::task::JoinHandle<()>,
    frames: FrameRx,
}

impl CdpSession {
    pub(crate) async fn connect(ws_url: &str) -> Result<Self, String> {
        let (mut reader, writer) = super::ws::connect(ws_url).await?;
        let writer = Arc::new(AsyncMutex::new(writer));
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let events = Arc::new(Mutex::new(EventStore {
            alive: true,
            ..Default::default()
        }));

        let writer_for_reader = Arc::clone(&writer);
        let pending_for_reader = Arc::clone(&pending);
        let events_for_reader = Arc::clone(&events);
        let next_id = Arc::new(AtomicU64::new(1));
        let next_id_for_reader = Arc::clone(&next_id);
        let (frame_tx, frames) = watch::channel(None);

        let reader_task = tokio::spawn(async move {
            loop {
                match reader.next_message().await {
                    Ok(WsIncoming::Text(text)) => {
                        if let Ok(val) = serde_json::from_str::<Value>(&text) {
                            if let Some(id) = val.get("id").and_then(Value::as_u64) {
                                let tx = pending_for_reader
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .remove(&id);
                                if let Some(tx) = tx {
                                    let res = if let Some(err) = val.get("error") {
                                        let msg = err
                                            .get("message")
                                            .and_then(Value::as_str)
                                            .unwrap_or("CDP command error");
                                        Err(msg.to_string())
                                    } else {
                                        Ok(val.get("result").cloned().unwrap_or(Value::Null))
                                    };
                                    let _ = tx.send(res);
                                }
                            } else if let Some(method) = val.get("method").and_then(Value::as_str) {
                                let params = val.get("params").unwrap_or(&Value::Null);
                                if method == "Page.screencastFrame" {
                                    // Chromium sends the next frame only after this ack, so send
                                    // it right away; the decoder works off the latest frame.
                                    if let Some(sid) = params.get("sessionId") {
                                        let id = next_id_for_reader.fetch_add(1, Ordering::Relaxed);
                                        let ack = json!({
                                            "id": id,
                                            "method": "Page.screencastFrameAck",
                                            "params": {"sessionId": sid},
                                        })
                                        .to_string();
                                        let mut w = writer_for_reader.lock().await;
                                        let _ = w.send_text(&ack).await;
                                    }
                                    if let Some(bytes) =
                                        params.get("data").and_then(Value::as_str).and_then(|b64| {
                                            base64::engine::general_purpose::STANDARD
                                                .decode(b64)
                                                .ok()
                                        })
                                    {
                                        let _ = frame_tx.send(Some(Arc::new(bytes)));
                                    }
                                } else {
                                    record_event(&events_for_reader, method, params);
                                }
                            }
                        }
                    }
                    Ok(WsIncoming::Ping(payload)) => {
                        let mut w = writer_for_reader.lock().await;
                        let _ = w.send_pong(&payload).await;
                    }
                    Ok(WsIncoming::Close) | Err(_) => break,
                }
            }

            events_for_reader
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .alive = false;
            let waiters: Vec<_> = pending_for_reader
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .drain()
                .map(|(_, tx)| tx)
                .collect();
            for tx in waiters {
                let _ = tx.send(Err("CDP websocket connection closed".to_string()));
            }
        });

        let session = Self {
            writer,
            pending,
            events,
            next_id,
            reader_task,
            frames,
        };

        // Enable core domains so console logs, page events, and network failures stream in.
        let _ = session.send("Page.enable", json!({})).await;
        let _ = session.send("Runtime.enable", json!({})).await;
        let _ = session.send("Network.enable", json!({})).await;
        Ok(session)
    }

    /// Stream frames as the page changes (`Page.startScreencast`). Calling it again restarts
    /// the stream with the new size.
    pub(crate) async fn start_screencast(&self, max_w: u32, max_h: u32) -> Result<(), String> {
        let _ = self.send("Page.stopScreencast", json!({})).await;
        self.send(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": 75,
                "maxWidth": max_w,
                "maxHeight": max_h,
                "everyNthFrame": 1,
            }),
        )
        .await
        .map(|_| ())
    }

    /// Receiver for screencast frames; ends when the session is dropped.
    pub(crate) fn frames(&self) -> FrameRx {
        self.frames.clone()
    }

    /// Whether the screencast has delivered at least one frame on this session.
    pub(crate) fn streaming(&self) -> bool {
        self.frames.borrow().is_some()
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.events.lock().unwrap_or_else(|e| e.into_inner()).alive
    }

    pub(crate) async fn send(&self, method: &str, params: Value) -> Result<Value, String> {
        self.send_with_timeout(method, params, DEFAULT_COMMAND_TIMEOUT)
            .await
    }

    pub(crate) async fn send_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if !self.is_alive() {
            return Err("CDP session is closed".to_string());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);

        let payload = json!({
            "id": id,
            "method": method,
            "params": params,
        })
        .to_string();

        {
            let mut w = self.writer.lock().await;
            if let Err(e) = w.send_text(&payload).await {
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                return Err(e);
            }
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("CDP command cancelled (session closed)".to_string()),
            Err(_) => {
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                Err(format!(
                    "CDP command `{method}` timed out after {}s",
                    timeout.as_secs()
                ))
            }
        }
    }

    pub(crate) fn console_and_network(
        &self,
        clear: bool,
    ) -> (Vec<ConsoleEntry>, Vec<NetworkError>) {
        let mut store = self.events.lock().unwrap_or_else(|e| e.into_inner());
        let console: Vec<_> = store.console.iter().cloned().collect();
        let network: Vec<_> = store.network_errors.iter().cloned().collect();
        if clear {
            store.console.clear();
            store.network_errors.clear();
        }
        (console, network)
    }

    pub(crate) fn last_url(&self) -> Option<String> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_url
            .clone()
    }

    pub(crate) fn error_count(&self) -> usize {
        let store = self.events.lock().unwrap_or_else(|e| e.into_inner());
        let console_errs = store
            .console
            .iter()
            .filter(|c| c.level == "error" || c.level == "exception")
            .count();
        console_errs + store.network_errors.len()
    }

    pub(crate) async fn close(self) {
        {
            let mut w = self.writer.lock().await;
            let _ = w.send_close().await;
        }
        self.reader_task.abort();
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn push_bounded<T>(q: &mut VecDeque<T>, item: T, cap: usize) {
    if q.len() >= cap {
        q.pop_front();
    }
    q.push_back(item);
}

fn format_remote_object(obj: &Value) -> String {
    if let Some(s) = obj.get("value").and_then(Value::as_str) {
        return s.to_string();
    }
    if let Some(v) = obj.get("value")
        && !v.is_null()
    {
        return v.to_string();
    }
    if let Some(desc) = obj.get("description").and_then(Value::as_str) {
        return desc.to_string();
    }
    obj.get("type")
        .and_then(Value::as_str)
        .unwrap_or("undefined")
        .to_string()
}

fn record_event(events: &Arc<Mutex<EventStore>>, method: &str, params: &Value) {
    let mut store = events.lock().unwrap_or_else(|e| e.into_inner());
    match method {
        "Runtime.consoleAPICalled" => {
            let level = params
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("log")
                .to_string();
            let text = params
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(format_remote_object)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            let top_frame = params
                .get("stackTrace")
                .and_then(|s| s.get("callFrames"))
                .and_then(Value::as_array)
                .and_then(|arr| arr.first());
            let url = top_frame
                .and_then(|f| f.get("url"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let line = top_frame
                .and_then(|f| f.get("lineNumber"))
                .and_then(Value::as_u64)
                .map(|n| n + 1);
            push_bounded(
                &mut store.console,
                ConsoleEntry {
                    level,
                    text,
                    url,
                    line,
                    timestamp_ms: now_ms(),
                },
                MAX_CONSOLE_ENTRIES,
            );
        }
        "Runtime.exceptionThrown" => {
            let details = &params["exceptionDetails"];
            let desc = details
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(Value::as_str)
                .or_else(|| details.get("text").and_then(Value::as_str))
                .unwrap_or("Uncaught exception")
                .to_string();
            let url = details
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let line = details
                .get("lineNumber")
                .and_then(Value::as_u64)
                .map(|n| n + 1);
            push_bounded(
                &mut store.console,
                ConsoleEntry {
                    level: "exception".to_string(),
                    text: desc,
                    url,
                    line,
                    timestamp_ms: now_ms(),
                },
                MAX_CONSOLE_ENTRIES,
            );
        }
        "Network.requestWillBeSent" => {
            if let Some(req_id) = params.get("requestId").and_then(Value::as_str) {
                let url = params["request"]["url"].as_str().unwrap_or("").to_string();
                let method_str = params["request"]["method"]
                    .as_str()
                    .unwrap_or("GET")
                    .to_string();
                if store.pending_requests.len() > 500 {
                    store.pending_requests.clear();
                }
                store
                    .pending_requests
                    .insert(req_id.to_string(), (method_str, url));
            }
        }
        "Network.responseReceived" => {
            let status = params["response"]["status"].as_u64().unwrap_or(0) as u16;
            let req_id = params.get("requestId").and_then(Value::as_str);
            let (method_str, url) = req_id
                .and_then(|id| store.pending_requests.remove(id))
                .unwrap_or_else(|| {
                    (
                        "GET".to_string(),
                        params["response"]["url"].as_str().unwrap_or("").to_string(),
                    )
                });
            if status >= 400 {
                let reason = params["response"]["statusText"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("HTTP {status}"));
                push_bounded(
                    &mut store.network_errors,
                    NetworkError {
                        url,
                        method: method_str,
                        status: Some(status),
                        reason,
                        timestamp_ms: now_ms(),
                    },
                    MAX_NETWORK_ERRORS,
                );
            }
        }
        "Network.loadingFailed" => {
            let canceled = params
                .get("canceled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let req_id = params.get("requestId").and_then(Value::as_str);
            let entry = req_id.and_then(|id| store.pending_requests.remove(id));
            if !canceled && let Some((method_str, url)) = entry {
                let reason = params
                    .get("errorText")
                    .and_then(Value::as_str)
                    .unwrap_or("network error")
                    .to_string();
                push_bounded(
                    &mut store.network_errors,
                    NetworkError {
                        url,
                        method: method_str,
                        status: None,
                        reason,
                        timestamp_ms: now_ms(),
                    },
                    MAX_NETWORK_ERRORS,
                );
            }
        }
        "Page.frameNavigated" => {
            if params["frame"]["parentId"].is_null()
                && let Some(url) = params["frame"]["url"].as_str()
            {
                store.last_url = Some(url.to_string());
            }
        }
        _ => {}
    }
}
