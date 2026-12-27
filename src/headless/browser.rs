//! Server side of the remote Browser tab (`remote-browser-1`).
//!
//! Streams the daemon's managed Chromium CDP session (state + rate-limited JPEG frames) to
//! subscribed desktop clients and forwards their interactive controls (navigation, tabs, mouse,
//! wheel, text, keys, viewport resize, start/stop, console clear) straight to
//! [`crate::browser::BrowserManager`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};

use super::{Input, ReplyTo, Server};
use crate::browser::{BrowserManager, PageId, UserInput};
use crate::remote::protocol::RemoteBrowserState;

/// Cap pushed JPEG frames to ~10 fps so SSH stdio never builds a backlog.
const FRAME_PUSH_MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Periodic fallback screenshot cadence when CDP screencast is unavailable on the server.
const FALLBACK_FRAME_INTERVAL: Duration = Duration::from_millis(1500);

/// Holds the background frame-pump cancellation flag for active remote browser viewers.
pub(super) struct RemoteBrowserHub {
    streaming: Arc<AtomicBool>,
}

impl Default for RemoteBrowserHub {
    fn default() -> Self {
        Self {
            streaming: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl RemoteBrowserHub {
    /// Start or stop the server's JPEG frame forwarding task to match subscriber count.
    pub(super) fn sync_streaming(&self, active: bool, tx: &Sender<Input>) {
        let was_active = self.streaming.swap(active, Ordering::AcqRel);
        if was_active == active {
            return;
        }
        let mgr = BrowserManager::shared();
        mgr.set_remote_streaming(active);
        if !active {
            return;
        }
        let flag = Arc::clone(&self.streaming);
        let tx = tx.clone();
        let Ok(rt) = crate::runtime::runtime() else {
            return;
        };
        // Forward screencast/snapshot JPEG frames using `watch` coalescing so a slow SSH link
        // always receives the latest settled frame without queuing stale intermediate ones.
        let mut rx = mgr.remote_frames();
        let flag_for_pump = Arc::clone(&flag);
        rt.spawn(async move {
            let mut last_seq = 0u64;
            while flag_for_pump.load(Ordering::Acquire) {
                let frame = rx.borrow_and_update().clone();
                if let Some((seq, jpeg)) = frame
                    && seq != last_seq
                {
                    last_seq = seq;
                    let _ = tx.send(Input::BrowserFrame { seq, jpeg });
                    tokio::time::sleep(FRAME_PUSH_MIN_INTERVAL).await;
                    continue;
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
        });
        // Gentle fallback capture loop for environments where CDP screencast yields no frames.
        rt.spawn(async move {
            while flag.load(Ordering::Acquire) {
                tokio::time::sleep(FALLBACK_FRAME_INTERVAL).await;
                if !flag.load(Ordering::Acquire) {
                    break;
                }
                mgr.poll_remote_fallback_frame().await;
            }
        });
    }
}

/// Wire `BrowserManager` notifications into the headless server event loop.
pub(super) fn install_listeners(tx: Sender<Input>) {
    let tx_act = tx.clone();
    let tx_state = tx;
    BrowserManager::shared().set_remote_listeners(
        Arc::new(move |label| {
            let _ = tx_act.send(Input::BrowserActivity { label });
        }),
        Arc::new(move || {
            let _ = tx_state.send(Input::BrowserStateChanged);
        }),
    );
}

pub(super) fn state_payload(
    state: &RemoteBrowserState,
    frame: Option<(u64, Arc<Vec<u8>>)>,
) -> Value {
    let mut payload = json!({ "state": state });
    if let Some((seq, bytes)) = frame {
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes.as_slice());
        payload["frame_seq"] = json!(seq);
        payload["jpeg_b64"] = json!(b64);
    }
    payload
}

impl Server {
    /// `browser.subscribe`: start receiving live state and JPEG frames from this server's browser.
    pub(super) fn browser_subscribe(&mut self, client: u64, params: &Value) -> Value {
        let mgr = BrowserManager::shared();
        mgr.load_settings_if_headless();
        self.browser_clients.insert(client);
        self.remote_browser.sync_streaming(true, &self.tx);

        let width = params["width"].as_u64().and_then(|v| u32::try_from(v).ok());
        let height = params["height"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok());
        if let (Some(w), Some(h)) = (width, height)
            && let Some(page) = mgr.active_remote_page_id()
            && let Ok(rt) = crate::runtime::runtime()
        {
            let mgr_c = Arc::clone(&mgr);
            rt.spawn(async move {
                let _ = mgr_c.resize_page(&page, w, h).await;
            });
        }

        state_payload(&mgr.remote_browser_state(), mgr.latest_remote_frame())
    }

    /// `browser.unsubscribe`: stop receiving browser frames for `client`.
    pub(super) fn browser_unsubscribe(&mut self, client: u64) -> Value {
        self.remove_browser_client(client);
        json!({"ok": true})
    }

    pub(super) fn remove_browser_client(&mut self, client: u64) {
        self.browser_clients.remove(&client);
        if self.browser_clients.is_empty() {
            self.remote_browser.sync_streaming(false, &self.tx);
        }
    }

    /// `browser.state`: return the current browser state and latest cached JPEG frame.
    pub(super) fn browser_state(&self) -> Value {
        let mgr = BrowserManager::shared();
        state_payload(&mgr.remote_browser_state(), mgr.latest_remote_frame())
    }

    /// `browser.action`: run a user interaction command on the server's browser off the main loop.
    pub(super) fn browser_action(&mut self, params: Value, to: ReplyTo) -> Result<(), String> {
        let action = params["action"].as_str().unwrap_or_default().to_string();
        if action.is_empty() {
            return Err("missing parameter: action".into());
        }
        let tx = self.tx.clone();
        let Ok(rt) = crate::runtime::runtime() else {
            return Err("async runtime unavailable".into());
        };
        rt.spawn(async move {
            let mgr = BrowserManager::shared();
            mgr.load_settings_if_headless();
            let res = run_action(&mgr, &action, &params).await;
            let result = match res {
                Ok(message) => {
                    let mut payload = state_payload(&mgr.remote_browser_state(), None);
                    if let Some(msg) = message {
                        payload["message"] = json!(msg);
                    }
                    Ok(payload)
                }
                Err(e) => Err(e),
            };
            let _ = tx.send(Input::BrowserStateChanged);
            if !to.id.is_null() {
                let _ = tx.send(Input::Reply { to, result });
            }
        });
        Ok(())
    }

    pub(super) fn broadcast_browser_activity(&self, label: &str) {
        if self.event_clients.is_empty() && self.browser_clients.is_empty() {
            return;
        }
        let line: Arc<str> = json!({
            "method": "browser_activity",
            "params": { "label": label },
        })
        .to_string()
        .into();
        for client in self.event_clients.union(&self.browser_clients) {
            if let Some(writer) = self.clients.get(client) {
                let _ = writer.send(line.clone());
            }
        }
    }

    pub(super) fn broadcast_browser_state(&self) {
        if self.browser_clients.is_empty() {
            return;
        }
        let state = BrowserManager::shared().remote_browser_state();
        let line: Arc<str> = json!({
            "method": "browser_state",
            "params": { "state": state },
        })
        .to_string()
        .into();
        for client in &self.browser_clients {
            if let Some(writer) = self.clients.get(client) {
                let _ = writer.send(line.clone());
            }
        }
    }

    pub(super) fn broadcast_browser_frame(&self, seq: u64, jpeg: &[u8]) {
        if self.browser_clients.is_empty() {
            return;
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg);
        let state = BrowserManager::shared().remote_browser_state();
        let line: Arc<str> = json!({
            "method": "browser_frame",
            "params": {
                "seq": seq,
                "viewport_w": state.viewport_w,
                "viewport_h": state.viewport_h,
                "jpeg_b64": b64,
            },
        })
        .to_string()
        .into();
        for client in &self.browser_clients {
            if let Some(writer) = self.clients.get(client) {
                let _ = writer.send(line.clone());
            }
        }
    }
}

async fn ensure_active_page(
    mgr: &Arc<BrowserManager>,
    initial_url: Option<&str>,
) -> Result<PageId, String> {
    if let Some(page) = mgr.active_remote_page_id() {
        return Ok(page);
    }
    let page = mgr.open_page(initial_url).await?;
    let _ = mgr.select_remote_page(&page);
    Ok(page)
}

/// Dispatch one `browser.action` command onto [`BrowserManager`].
pub(super) async fn run_action(
    mgr: &Arc<BrowserManager>,
    action: &str,
    params: &Value,
) -> Result<Option<String>, String> {
    match action {
        "start" => {
            let page = ensure_active_page(mgr, Some("about:blank")).await?;
            let _ = mgr.wait_loaded(&page).await;
            let _ = mgr.select_remote_page(&page);
            Ok(Some("Browser started".to_string()))
        }
        "stop" => {
            let mgr_owned = Arc::clone(mgr);
            tokio::task::spawn_blocking(move || mgr_owned.shutdown())
                .await
                .map_err(|e| format!("browser stop failed: {e}"))?;
            Ok(Some("Browser stopped".to_string()))
        }
        "navigate" => {
            let url = params["url"]
                .as_str()
                .ok_or_else(|| "missing parameter: url".to_string())?;
            if let Some(page) = mgr.active_remote_page_id() {
                mgr.navigate(&page, url).await.map(|_| None)
            } else {
                let page = mgr.open_page(Some(url)).await?;
                let _ = mgr.select_remote_page(&page);
                mgr.wait_loaded(&page).await?;
                Ok(None)
            }
        }
        "back" => {
            let page = mgr
                .active_remote_page_id()
                .ok_or_else(|| "no open browser page".to_string())?;
            mgr.history_step(&page, -1).await.map(|_| None)
        }
        "forward" => {
            let page = mgr
                .active_remote_page_id()
                .ok_or_else(|| "no open browser page".to_string())?;
            mgr.history_step(&page, 1).await.map(|_| None)
        }
        "reload" => {
            let page = mgr
                .active_remote_page_id()
                .ok_or_else(|| "no open browser page".to_string())?;
            mgr.reload(&page).await.map(|_| None)
        }
        "tab_open" => {
            let url = params["url"].as_str();
            let page = mgr.open_page(url).await?;
            let _ = mgr.select_remote_page(&page);
            Ok(None)
        }
        "tab_switch" => {
            let tab_id = params["tab_id"]
                .as_str()
                .ok_or_else(|| "missing parameter: tab_id".to_string())?;
            mgr.select_remote_page(&PageId::new(tab_id))?;
            Ok(None)
        }
        "tab_close" => {
            let target = params["tab_id"]
                .as_str()
                .map(PageId::new)
                .or_else(|| mgr.active_remote_page_id())
                .ok_or_else(|| "no open browser page".to_string())?;
            mgr.close_page(&target).await?;
            if let Some(next) = mgr.active_remote_page_id() {
                let _ = mgr.select_remote_page(&next);
            }
            Ok(None)
        }
        "click" => {
            let x = params["x"]
                .as_f64()
                .ok_or_else(|| "missing parameter: x".to_string())?;
            let y = params["y"]
                .as_f64()
                .ok_or_else(|| "missing parameter: y".to_string())?;
            let page = mgr
                .active_remote_page_id()
                .ok_or_else(|| "no open browser page".to_string())?;
            let button = match params["button"].as_str().unwrap_or("left") {
                "right" => "right",
                "middle" => "middle",
                _ => "left",
            };
            let count = params["clicks"].as_u64().unwrap_or(1).clamp(1, 3) as u32;
            mgr.user_input(
                &page,
                UserInput::Click {
                    at: (x, y),
                    button,
                    count,
                },
            )?;
            Ok(None)
        }
        "wheel" => {
            let page = mgr
                .active_remote_page_id()
                .ok_or_else(|| "no open browser page".to_string())?;
            let x = params["x"].as_f64().unwrap_or(0.0);
            let y = params["y"].as_f64().unwrap_or(0.0);
            let dx = params["dx"].as_f64().unwrap_or(0.0);
            let dy = params["dy"].as_f64().unwrap_or(0.0);
            mgr.user_input(
                &page,
                UserInput::Wheel {
                    at: (x, y),
                    delta: (dx, dy),
                },
            )?;
            Ok(None)
        }
        "insert_text" => {
            let text = params["text"]
                .as_str()
                .ok_or_else(|| "missing parameter: text".to_string())?;
            let page = mgr
                .active_remote_page_id()
                .ok_or_else(|| "no open browser page".to_string())?;
            mgr.user_input(&page, UserInput::Text(text.to_string()))?;
            Ok(None)
        }
        "press_key" => {
            let key = params["key"]
                .as_str()
                .ok_or_else(|| "missing parameter: key".to_string())?;
            let page = mgr
                .active_remote_page_id()
                .ok_or_else(|| "no open browser page".to_string())?;
            mgr.press_key(&page, key).await.map(|_| None)
        }
        "resize" => {
            let width = params["width"]
                .as_u64()
                .ok_or_else(|| "missing parameter: width".to_string())?
                as u32;
            let height = params["height"]
                .as_u64()
                .ok_or_else(|| "missing parameter: height".to_string())?
                as u32;
            if let Some(page) = mgr.active_remote_page_id() {
                mgr.resize_page(&page, width, height).await?;
            }
            Ok(None)
        }
        "console_clear" => {
            if let Some(page) = mgr.active_remote_page_id() {
                let _ = mgr.console_logs(&page, true).await?;
            }
            Ok(None)
        }
        "screenshot" => {
            let page = mgr
                .active_remote_page_id()
                .ok_or_else(|| "no open browser page".to_string())?;
            mgr.screenshot(&page, false).await.map(Some)
        }
        "refresh" => {
            if let Some(page) = mgr.active_remote_page_id() {
                mgr.request_frame_refresh(&page);
            }
            Ok(None)
        }
        other => Err(format!("unknown browser action: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_payload_encodes_optional_jpeg_frame() {
        let state = RemoteBrowserState {
            running: true,
            url: "http://localhost:3000/".into(),
            title: "Dev".into(),
            viewport_w: 1280,
            viewport_h: 800,
            frame_seq: 7,
            ..Default::default()
        };
        let without = state_payload(&state, None);
        assert_eq!(without["state"]["url"], "http://localhost:3000/");
        assert!(without.get("jpeg_b64").is_none());

        let with = state_payload(&state, Some((7, Arc::new(vec![0xFF, 0xD8, 0xFF]))));
        assert_eq!(with["frame_seq"], 7);
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(with["jpeg_b64"].as_str().unwrap())
            .unwrap();
        assert_eq!(decoded, vec![0xFF, 0xD8, 0xFF]);
    }

    #[tokio::test]
    async fn run_action_validates_required_parameters() {
        let mgr = BrowserManager::shared();
        assert!(run_action(&mgr, "navigate", &json!({})).await.is_err());
        assert!(run_action(&mgr, "tab_switch", &json!({})).await.is_err());
        assert!(run_action(&mgr, "click", &json!({"x": 10})).await.is_err());
        assert!(run_action(&mgr, "insert_text", &json!({})).await.is_err());
        assert!(run_action(&mgr, "press_key", &json!({})).await.is_err());
        assert!(
            run_action(&mgr, "resize", &json!({"width": 800}))
                .await
                .is_err()
        );
        assert!(
            run_action(&mgr, "does_not_exist", &json!({}))
                .await
                .unwrap_err()
                .contains("unknown browser action")
        );
    }

    #[test]
    fn subscribe_broadcasts_activity_state_and_frame_then_cleans_up() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let (mut server, _root) = super::super::tests::fake_agent_server(tx, "headless-browser");
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        let (br_tx, br_rx) = std::sync::mpsc::channel();
        server.handle(Input::Connected {
            client: 1,
            writer: ev_tx,
        });
        server.client_features(1, &json!({"events": true}));
        server.handle(Input::Connected {
            client: 2,
            writer: br_tx,
        });

        let sub = server.browser_subscribe(2, &json!({}));
        assert!(sub.get("state").is_some());
        assert!(server.browser_clients.contains(&2));

        server.handle(Input::BrowserActivity {
            label: "Agent opening https://example.com".into(),
        });
        let ev_msg: Value = serde_json::from_str(&ev_rx.try_recv().unwrap()).unwrap();
        assert_eq!(ev_msg["method"], "browser_activity");
        assert_eq!(
            ev_msg["params"]["label"],
            "Agent opening https://example.com"
        );
        let br_act: Value = serde_json::from_str(&br_rx.try_recv().unwrap()).unwrap();
        assert_eq!(br_act["method"], "browser_activity");

        server.handle(Input::BrowserFrame {
            seq: 3,
            jpeg: Arc::new(vec![0xFF, 0xD8, 0xFF, 0xD9]),
        });
        let frame_msg: Value = serde_json::from_str(&br_rx.try_recv().unwrap()).unwrap();
        assert_eq!(frame_msg["method"], "browser_frame");
        assert_eq!(frame_msg["params"]["seq"], 3);
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(frame_msg["params"]["jpeg_b64"].as_str().unwrap())
            .unwrap();
        assert_eq!(decoded, vec![0xFF, 0xD8, 0xFF, 0xD9]);
        assert!(ev_rx.try_recv().is_err());

        server.handle(Input::BrowserStateChanged);
        let state_msg: Value = serde_json::from_str(&br_rx.try_recv().unwrap()).unwrap();
        assert_eq!(state_msg["method"], "browser_state");

        server.handle(Input::Disconnected { client: 2 });
        assert!(!server.browser_clients.contains(&2));
        assert!(!server.remote_browser.streaming.load(Ordering::Acquire));
    }
}
