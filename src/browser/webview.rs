//! Native OS WebView backend (`wry`: `WKWebView` on macOS, `WebView2` on Windows) for Oxi's
//! integrated Browser panel.
//!
//! Unlike the headless Chromium + CDP backend, a native WebView renders directly as a child OS
//! view inside Oxi's window with real OS keyboard/mouse/scroll input for the user (and persistent
//! cookies/storage via a shared `WebContext`), while agent tools (`browser_navigate`,
//! `browser_snapshot`, `browser_click`, `browser_type`, `browser_eval`, etc.) drive the active
//! tab through a JavaScript + IPC bridge (`evaluate_script` + `window.ipc.postMessage`).
//!
//! Threading model:
//! - `wry::WebView` is `!Send` and must be created and operated on the GUI main thread.
//! - [`WebViewBridge`] is `Send + Sync`, lives inside [`super::BrowserManager`], and queues
//!   commands to [`NativeWebViewHost`] (owned by `OxiApp` on the main thread) while immediately
//!   requesting an `egui` repaint so commands are drained without polling delay.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::{Notify, oneshot};

use super::TabInfo;
use super::cdp::{ConsoleEntry, NetworkError};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use super::{BrowserManager, discovery};

#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::path::PathBuf;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::sync::mpsc;

#[cfg(any(target_os = "macos", target_os = "windows"))]
const MAX_CONSOLE_ENTRIES: usize = 200;
#[cfg(any(target_os = "macos", target_os = "windows"))]
const MAX_NETWORK_ERRORS: usize = 100;

/// Maximum time to wait for the GUI main thread to dequeue a WebView command before failing fast.
const DRAIN_TIMEOUT: Duration = Duration::from_millis(1500);
pub(crate) const UNRESPONSIVE_ERROR_PREFIX: &str = "native WebView GUI is not responding";

pub(crate) fn is_unresponsive_error(msg: &str) -> bool {
    msg.starts_with(UNRESPONSIVE_ERROR_PREFIX)
}

/// Main-frame initialization script injected at `document_start` to capture console messages,
/// failed `fetch`/`XHR` requests, and SPA navigation updates (`pushState`/`replaceState`).
#[cfg(any(target_os = "macos", target_os = "windows"))]
const INIT_SCRIPT: &str = r#"(function () {
  if (window !== window.top) return;
  if (window.__oxiBridgeInstalled) return;
  window.__oxiBridgeInstalled = true;

  const post = (payload) => {
    try {
      if (window.ipc && typeof window.ipc.postMessage === 'function') {
        window.ipc.postMessage(JSON.stringify(payload));
      }
    } catch (_) {}
  };

  const formatArg = (arg) => {
    if (typeof arg === 'string') return arg;
    if (arg instanceof Error) return arg.stack || arg.message || String(arg);
    try {
      return JSON.stringify(arg);
    } catch (_) {
      return String(arg);
    }
  };

  for (const level of ['log', 'info', 'warn', 'error']) {
    const orig = console[level];
    if (typeof orig === 'function') {
      console[level] = function (...args) {
        try {
          const text = args.map(formatArg).join(' ').slice(0, 1000);
          post({ type: 'console', level, text });
        } catch (_) {}
        return orig.apply(this, args);
      };
    }
  }

  window.addEventListener('error', (ev) => {
    post({
      type: 'console',
      level: 'error',
      text: String(ev.message || (ev.error && (ev.error.stack || ev.error.message)) || 'Uncaught error').slice(0, 1000),
      url: ev.filename || undefined,
      line: typeof ev.lineno === 'number' && ev.lineno > 0 ? ev.lineno : undefined,
    });
  });

  window.addEventListener('unhandledrejection', (ev) => {
    const r = ev.reason;
    const text = r instanceof Error ? (r.stack || r.message) : formatArg(r);
    post({
      type: 'console',
      level: 'error',
      text: ('Unhandled rejection: ' + text).slice(0, 1000),
    });
  });

  if (typeof window.fetch === 'function') {
    const origFetch = window.fetch.bind(window);
    window.fetch = function (input, init) {
      const method = ((init && init.method) || (input && input.method) || 'GET').toUpperCase();
      const reqUrl = typeof input === 'string' ? input : (input && input.url) || '';
      return origFetch(input, init).then(
        (resp) => {
          if (resp && resp.status >= 400) {
            post({
              type: 'network_error',
              method,
              url: String(resp.url || reqUrl).slice(0, 500),
              status: resp.status,
              reason: resp.statusText || ('HTTP ' + resp.status),
            });
          }
          return resp;
        },
        (err) => {
          post({
            type: 'network_error',
            method,
            url: String(reqUrl).slice(0, 500),
            status: null,
            reason: String((err && err.message) || err || 'Network error').slice(0, 200),
          });
          throw err;
        }
      );
    };
  }

  if (typeof XMLHttpRequest === 'function') {
    const origOpen = XMLHttpRequest.prototype.open;
    const origSend = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.open = function (method, url) {
      this.__oxiMethod = String(method || 'GET').toUpperCase();
      this.__oxiUrl = String(url || '');
      return origOpen.apply(this, arguments);
    };
    XMLHttpRequest.prototype.send = function () {
      this.addEventListener('load', () => {
        if (this.status >= 400) {
          post({
            type: 'network_error',
            method: this.__oxiMethod || 'GET',
            url: String(this.responseURL || this.__oxiUrl || '').slice(0, 500),
            status: this.status,
            reason: this.statusText || ('HTTP ' + this.status),
          });
        }
      });
      this.addEventListener('error', () => {
        post({
          type: 'network_error',
          method: this.__oxiMethod || 'GET',
          url: String(this.__oxiUrl || '').slice(0, 500),
          status: null,
          reason: 'XHR network error',
        });
      });
      return origSend.apply(this, arguments);
    };
  }

  const notifyNav = () => {
    post({
      type: 'nav',
      url: location.href,
      title: document.title || '',
    });
  };

  for (const fn of ['pushState', 'replaceState']) {
    const orig = history[fn];
    if (typeof orig === 'function') {
      history[fn] = function () {
        const res = orig.apply(this, arguments);
        setTimeout(notifyNav, 0);
        return res;
      };
    }
  }
  window.addEventListener('popstate', notifyNav);
  window.addEventListener('hashchange', notifyNav);
  window.addEventListener('DOMContentLoaded', notifyNav);
  window.addEventListener('load', notifyNav);
})();"#;

#[cfg(any(target_os = "macos", target_os = "windows"))]
struct QueuedCommand {
    cmd: WebViewCommand,
    started: Option<Arc<Notify>>,
}

#[derive(Debug)]
#[allow(dead_code)]
pub(crate) enum WebViewCommand {
    EnsureStarted {
        reply: oneshot::Sender<Result<String, String>>,
    },
    Navigate {
        url: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    HistoryStep {
        delta: i64,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Reload {
        reply: oneshot::Sender<Result<(), String>>,
    },
    Eval {
        script: String,
        eval_id: u64,
    },
    Screenshot {
        reply: oneshot::Sender<Result<Vec<u8>, String>>,
    },
    Tabs {
        action: String,
        url: Option<String>,
        tab_id: Option<String>,
        reply: oneshot::Sender<Result<TabsCommandResult, String>>,
    },
    OpenDevtools,
    ResetProfile {
        reply: Option<oneshot::Sender<Result<(), String>>>,
    },
    Shutdown,
}

#[derive(Debug)]
#[allow(dead_code)]
pub(crate) enum TabsCommandResult {
    Listed(Vec<TabInfo>),
    Opened { id: String, url: String },
    Switched { id: String },
    Closed { id: String, remaining: usize },
}

type EvalReplyTx = oneshot::Sender<Result<Value, String>>;
type PendingEvalMap = Arc<Mutex<HashMap<u64, EvalReplyTx>>>;

/// Thread-safe bridge stored inside [`BrowserManager`] to talk to the GUI-thread
/// [`NativeWebViewHost`].
pub(crate) struct WebViewBridge {
    attached: AtomicBool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    cmd_tx: Mutex<Option<mpsc::Sender<QueuedCommand>>>,
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[allow(dead_code)]
    cmd_tx: Mutex<Option<()>>,
    pending_evals: PendingEvalMap,
    next_eval_id: AtomicU64,
    console_logs: Arc<Mutex<Vec<ConsoleEntry>>>,
    network_errors: Arc<Mutex<Vec<NetworkError>>>,
    error_count: Arc<AtomicUsize>,
    load_gen: Arc<AtomicU64>,
    page_load_notify: Arc<Notify>,
}

impl WebViewBridge {
    pub(crate) fn new() -> Self {
        Self {
            attached: AtomicBool::new(false),
            cmd_tx: Mutex::new(None),
            pending_evals: Arc::new(Mutex::new(HashMap::new())),
            next_eval_id: AtomicU64::new(0),
            console_logs: Arc::new(Mutex::new(Vec::new())),
            network_errors: Arc::new(Mutex::new(Vec::new())),
            error_count: Arc::new(AtomicUsize::new(0)),
            load_gen: Arc::new(AtomicU64::new(0)),
            page_load_notify: Arc::new(Notify::new()),
        }
    }

    pub(crate) fn is_attached(&self) -> bool {
        self.attached.load(Ordering::Acquire)
    }

    pub(crate) fn engine_display_name() -> &'static str {
        if cfg!(target_os = "macos") {
            "WKWebView"
        } else if cfg!(target_os = "windows") {
            "WebView2"
        } else {
            "Native WebView"
        }
    }

    pub(crate) fn error_count(&self) -> usize {
        self.error_count.load(Ordering::Relaxed)
    }

    pub(crate) fn console_and_network(
        &self,
        clear: bool,
    ) -> (Vec<ConsoleEntry>, Vec<NetworkError>) {
        let logs = {
            let mut g = self.console_logs.lock().unwrap_or_else(|e| e.into_inner());
            if clear {
                std::mem::take(&mut *g)
            } else {
                g.clone()
            }
        };
        let errs = {
            let mut g = self
                .network_errors
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if clear {
                std::mem::take(&mut *g)
            } else {
                g.clone()
            }
        };
        if clear {
            self.error_count.store(0, Ordering::Relaxed);
        }
        (logs, errs)
    }

    pub(crate) fn clear_logs(&self) {
        let _ = self.console_and_network(true);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn send_cmd_inner(
        &self,
        cmd: WebViewCommand,
        started: Option<Arc<Notify>>,
    ) -> Result<(), String> {
        let tx = self
            .cmd_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| "native WebView host is not attached".to_string())?;
        tx.send(QueuedCommand { cmd, started })
            .map_err(|_| "native WebView host channel closed".to_string())?;
        BrowserManager::shared().request_repaint();
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn send_cmd(&self, cmd: WebViewCommand) -> Result<(), String> {
        self.send_cmd_inner(cmd, None)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn send_cmd_inner(
        &self,
        _cmd: WebViewCommand,
        _started: Option<Arc<Notify>>,
    ) -> Result<(), String> {
        Err("native WebView is not supported on this platform".to_string())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn send_cmd(&self, _cmd: WebViewCommand) -> Result<(), String> {
        Err("native WebView is not supported on this platform".to_string())
    }

    async fn send_cmd_checked(&self, cmd: WebViewCommand) -> Result<(), String> {
        let started = Arc::new(Notify::new());
        let notified = started.notified();
        self.send_cmd_inner(cmd, Some(Arc::clone(&started)))?;
        if tokio::time::timeout(DRAIN_TIMEOUT, notified).await.is_err() {
            return Err(format!(
                "{UNRESPONSIVE_ERROR_PREFIX} (window hidden, minimized, or throttled)"
            ));
        }
        Ok(())
    }

    pub(crate) fn send_shutdown(&self) {
        let _ = self.send_cmd(WebViewCommand::Shutdown);
        self.fail_all_pending("browser shut down");
    }

    pub(crate) fn open_devtools(&self) {
        let _ = self.send_cmd(WebViewCommand::OpenDevtools);
    }

    fn fail_all_pending(&self, reason: &str) {
        let mut map = self.pending_evals.lock().unwrap_or_else(|e| e.into_inner());
        for (_, tx) in map.drain() {
            let _ = tx.send(Err(reason.to_string()));
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn record_console(&self, level: String, text: String, url: Option<String>, line: Option<u64>) {
        if level == "error" {
            self.error_count.fetch_add(1, Ordering::Relaxed);
        }
        let timestamp_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut logs = self.console_logs.lock().unwrap_or_else(|e| e.into_inner());
        if logs.len() >= MAX_CONSOLE_ENTRIES {
            logs.remove(0);
        }
        logs.push(ConsoleEntry {
            level,
            text,
            url,
            line,
            timestamp_ms,
        });
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn record_network_error(
        &self,
        method: String,
        url: String,
        status: Option<u16>,
        reason: String,
    ) {
        self.error_count.fetch_add(1, Ordering::Relaxed);
        let timestamp_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut errs = self
            .network_errors
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if errs.len() >= MAX_NETWORK_ERRORS {
            errs.remove(0);
        }
        errs.push(NetworkError {
            method,
            url,
            status,
            reason,
            timestamp_ms,
        });
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn complete_eval(&self, id: u64, res: Result<Value, String>) {
        if let Some(tx) = self
            .pending_evals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
        {
            let _ = tx.send(res);
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn mark_page_loaded(&self) {
        self.load_gen.fetch_add(1, Ordering::AcqRel);
        self.page_load_notify.notify_waiters();
    }

    pub(crate) async fn ensure_started(&self) -> Result<String, String> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd_checked(WebViewCommand::EnsureStarted { reply: tx })
            .await?;
        tokio::time::timeout(Duration::from_secs(12), rx)
            .await
            .map_err(|_| "timed out starting native WebView".to_string())?
            .map_err(|_| "native WebView start cancelled".to_string())?
    }

    pub(crate) async fn eval_raw(
        &self,
        expression: &str,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next_eval_id.fetch_add(1, Ordering::Relaxed) + 1;
        let script = wrap_eval_script(id, expression);
        let (tx, rx) = oneshot::channel();
        self.pending_evals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        if let Err(e) = self
            .send_cmd_checked(WebViewCommand::Eval {
                script,
                eval_id: id,
            })
            .await
        {
            self.pending_evals
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("JavaScript evaluation cancelled".to_string()),
            Err(_) => {
                self.pending_evals
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                Err(format!(
                    "JavaScript evaluation timed out after {}ms",
                    timeout.as_millis()
                ))
            }
        }
    }

    pub(crate) async fn wait_for_load_or_ready(&self, prev_gen: u64, max_wait: Duration) {
        let deadline = Instant::now() + max_wait;
        // First wait for the native PageLoadEvent::Finished callback (or timeout).
        while self.load_gen.load(Ordering::Acquire) == prev_gen {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let notified = self.page_load_notify.notified();
            if self.load_gen.load(Ordering::Acquire) != prev_gen {
                break;
            }
            let wait_slice = remaining.min(Duration::from_millis(500));
            let _ = tokio::time::timeout(wait_slice, notified).await;
            if let Ok(Value::String(state)) = self
                .eval_raw("document.readyState", Duration::from_secs(1))
                .await
                && state == "complete"
                && self.load_gen.load(Ordering::Acquire) != prev_gen
            {
                break;
            }
        }
        // Brief settle so DOM/JS frameworks finish hydrating.
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    pub(crate) async fn navigate(&self, url: &str) -> Result<(), String> {
        self.clear_logs();
        let prev_gen = self.load_gen.load(Ordering::Acquire);
        let (tx, rx) = oneshot::channel();
        self.send_cmd_checked(WebViewCommand::Navigate {
            url: url.to_string(),
            reply: tx,
        })
        .await?;
        tokio::time::timeout(Duration::from_secs(15), rx)
            .await
            .map_err(|_| "timed out initiating navigation".to_string())?
            .map_err(|_| "navigation cancelled".to_string())??;
        if url != "about:blank" {
            self.wait_for_load_or_ready(prev_gen, Duration::from_secs(10))
                .await;
        }
        Ok(())
    }

    pub(crate) async fn history_step(&self, delta: i64) -> Result<(), String> {
        let prev_gen = self.load_gen.load(Ordering::Acquire);
        let (tx, rx) = oneshot::channel();
        self.send_cmd_checked(WebViewCommand::HistoryStep { delta, reply: tx })
            .await?;
        tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| "timed out stepping browser history".to_string())?
            .map_err(|_| "history step cancelled".to_string())??;
        self.wait_for_load_or_ready(prev_gen, Duration::from_secs(6))
            .await;
        Ok(())
    }

    pub(crate) async fn reload(&self) -> Result<(), String> {
        self.clear_logs();
        let prev_gen = self.load_gen.load(Ordering::Acquire);
        let (tx, rx) = oneshot::channel();
        self.send_cmd_checked(WebViewCommand::Reload { reply: tx })
            .await?;
        tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| "timed out reloading page".to_string())?
            .map_err(|_| "reload cancelled".to_string())??;
        self.wait_for_load_or_ready(prev_gen, Duration::from_secs(8))
            .await;
        Ok(())
    }

    pub(crate) async fn screenshot_png(&self) -> Result<Vec<u8>, String> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd_checked(WebViewCommand::Screenshot { reply: tx })
            .await?;
        tokio::time::timeout(Duration::from_secs(15), rx)
            .await
            .map_err(|_| "timed out capturing WebView screenshot".to_string())?
            .map_err(|_| "WebView screenshot cancelled".to_string())?
    }

    pub(crate) async fn tabs_action(
        &self,
        action: &str,
        url: Option<&str>,
        tab_id: Option<&str>,
    ) -> Result<TabsCommandResult, String> {
        let prev_gen = self.load_gen.load(Ordering::Acquire);
        let (tx, rx) = oneshot::channel();
        self.send_cmd_checked(WebViewCommand::Tabs {
            action: action.to_string(),
            url: url.map(str::to_string),
            tab_id: tab_id.map(str::to_string),
            reply: tx,
        })
        .await?;
        let res = tokio::time::timeout(Duration::from_secs(12), rx)
            .await
            .map_err(|_| "timed out executing tab action".to_string())?
            .map_err(|_| "tab action cancelled".to_string())??;
        if let TabsCommandResult::Opened { ref url, .. } = res
            && url != "about:blank"
        {
            self.wait_for_load_or_ready(prev_gen, Duration::from_secs(8))
                .await;
        }
        Ok(res)
    }

    pub(crate) fn send_reset_profile(&self) {
        self.clear_logs();
        let _ = self.send_cmd(WebViewCommand::ResetProfile { reply: None });
        self.fail_all_pending("browser profile reset");
    }

    #[allow(dead_code)]
    pub(crate) async fn reset_profile(&self) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(WebViewCommand::ResetProfile { reply: Some(tx) })?;
        tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| "timed out resetting WebView session".to_string())?
            .map_err(|_| "WebView reset cancelled".to_string())?
    }
}

fn wrap_eval_script(id: u64, expression: &str) -> String {
    format!(
        r#"(async () => {{
  const __id = {id};
  const __send = (payload) => {{
    try {{
      window.ipc.postMessage(JSON.stringify(payload));
    }} catch (_) {{
      try {{
        window.ipc.postMessage(JSON.stringify({{ type: "eval", id: __id, ok: true, value: String(payload.value) }}));
      }} catch (_) {{}}
    }}
  }};
  try {{
    const __res = await (async () => {{ return ({expression}); }})();
    __send({{ type: "eval", id: __id, ok: true, value: __res === undefined ? null : __res }});
  }} catch (__err) {{
    __send({{ type: "eval", id: __id, ok: false, error: String((__err && (__err.message || __err.stack)) || __err) }});
  }}
}})();"#
    )
}

/// Build JS for clicking an element by selector or coordinates inside a WebView.
pub(crate) fn build_click_js(
    css_selector: Option<&str>,
    coords: Option<(f64, f64)>,
    button: &str,
    double_click: bool,
) -> Result<String, String> {
    let sel_json = match css_selector {
        Some(s) => serde_json::to_string(s).map_err(|e| e.to_string())?,
        None => "null".to_string(),
    };
    let (cx, cy) = match coords {
        Some((x, y)) => (format!("{x}"), format!("{y}")),
        None => ("null".to_string(), "null".to_string()),
    };
    let btn_num: u8 = match button {
        "middle" => 1,
        "right" => 2,
        _ => 0,
    };
    let dbl = if double_click { "true" } else { "false" };
    let deep = super::DEEP_DOM_HELPER_JS;
    Ok(format!(
        r#"(() => {{
  {deep}
  const sel = {sel_json};
  const cx = {cx};
  const cy = {cy};
  let el = null;
  let x = cx;
  let y = cy;
  if (sel !== null) {{
    const found = __oxiQueryDeep(sel);
    if (!found) return {{ error: "Element not found: " + sel }};
    el = found.el;
    el.scrollIntoView({{ block: "center", inline: "center", behavior: "instant" }});
    const r = el.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) return {{ error: "Element has zero size (hidden): " + sel }};
    x = found.offsetX + r.left + r.width / 2;
    y = found.offsetY + r.top + r.height / 2;
  }} else if (cx !== null && cy !== null) {{
    el = document.elementFromPoint(cx, cy);
    if (!el) return {{ error: "No element at (" + cx + ", " + cy + ")" }};
  }} else {{
    return {{ error: "Provide ref, selector, or x/y coordinates" }};
  }}
  const btn = {btn_num};
  const opts = {{ bubbles: true, cancelable: true, view: window, clientX: x, clientY: y, button: btn }};
  el.dispatchEvent(new PointerEvent('pointerover', opts));
  el.dispatchEvent(new MouseEvent('mouseover', opts));
  el.dispatchEvent(new PointerEvent('pointerdown', opts));
  el.dispatchEvent(new MouseEvent('mousedown', opts));
  if (typeof el.focus === 'function') {{ try {{ el.focus(); }} catch (_) {{}} }}
  el.dispatchEvent(new PointerEvent('pointerup', opts));
  el.dispatchEvent(new MouseEvent('mouseup', opts));
  if (btn === 2) {{
    el.dispatchEvent(new MouseEvent('contextmenu', opts));
  }} else if ({dbl}) {{
    if (typeof el.click === 'function') el.click();
    el.dispatchEvent(new MouseEvent('dblclick', opts));
  }} else if (btn === 0) {{
    if (typeof el.click === 'function') el.click();
    else el.dispatchEvent(new MouseEvent('click', opts));
  }} else {{
    el.dispatchEvent(new MouseEvent('auxclick', opts));
  }}
  const label = (el.getAttribute('aria-label') || el.innerText || el.value || el.tagName || '').trim().slice(0, 60);
  return {{ x, y, label }};
}})()"#
    ))
}

/// Build JS for typing into an input/textarea/contenteditable element in a framework-compatible way
/// (works with React, Vue, Angular, Svelte, and standard HTML forms, including password & 2FA inputs).
pub(crate) fn build_type_js(
    css_selector: Option<&str>,
    text: &str,
    clear: bool,
    submit: bool,
) -> Result<String, String> {
    let sel_json = match css_selector {
        Some(s) => serde_json::to_string(s).map_err(|e| e.to_string())?,
        None => "null".to_string(),
    };
    let text_json = serde_json::to_string(text).map_err(|e| e.to_string())?;
    let clear_js = if clear { "true" } else { "false" };
    let submit_js = if submit { "true" } else { "false" };
    let deep = super::DEEP_DOM_HELPER_JS;
    Ok(format!(
        r#"(() => {{
  {deep}
  const sel = {sel_json};
  const text = {text_json};
  const doClear = {clear_js};
  const doSubmit = {submit_js};
  let el = sel !== null ? (__oxiQueryDeep(sel)?.el || null) : __oxiActiveElementDeep();
  if (!el || el === document.body) {{
    return {{ error: sel !== null ? ("Element not found: " + sel) : "No focused input element; pass `ref` or `selector`" }};
  }}
  if (el.scrollIntoView) el.scrollIntoView({{ block: "center", inline: "center", behavior: "instant" }});
  if (typeof el.focus === 'function') el.focus();
  el.dispatchEvent(new FocusEvent('focus', {{ bubbles: false }}));
  el.dispatchEvent(new FocusEvent('focusin', {{ bubbles: true }}));

  const setNativeValue = (target, val) => {{
    const proto = target.tagName === 'TEXTAREA'
      ? HTMLTextAreaElement.prototype
      : target.tagName === 'SELECT'
        ? HTMLSelectElement.prototype
        : HTMLInputElement.prototype;
    const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
    if (setter) setter.call(target, val);
    else target.value = val;
  }};

  if (el.isContentEditable) {{
    if (doClear) {{
      el.textContent = '';
      el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'deleteContentBackward' }}));
    }}
    if (text.length > 0) {{
      const ok = document.execCommand && document.execCommand('insertText', false, text);
      if (!ok) {{
        el.textContent = (el.textContent || '') + text;
        el.dispatchEvent(new InputEvent('input', {{ bubbles: true, data: text, inputType: 'insertText' }}));
      }}
    }}
  }} else if ('value' in el) {{
    const base = doClear ? '' : String(el.value || '');
    const next = base + text;
    if (doClear) {{
      setNativeValue(el, '');
      el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'deleteContentBackward' }}));
    }}
    if (text.length > 0 || doClear) {{
      el.dispatchEvent(new InputEvent('beforeinput', {{ bubbles: true, cancelable: true, data: text, inputType: 'insertText' }}));
      setNativeValue(el, next);
      el.dispatchEvent(new InputEvent('input', {{ bubbles: true, data: text, inputType: 'insertText' }}));
      el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    }}
  }} else {{
    return {{ error: "Target element is not editable: " + el.tagName }};
  }}

  if (doSubmit) {{
    const keyOpts = {{ key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true }};
    const kd = new KeyboardEvent('keydown', keyOpts);
    const notPrevented = el.dispatchEvent(kd);
    el.dispatchEvent(new KeyboardEvent('keypress', keyOpts));
    el.dispatchEvent(new KeyboardEvent('keyup', keyOpts));
    if (notPrevented && el.form) {{
      if (typeof el.form.requestSubmit === 'function') {{
        try {{ el.form.requestSubmit(); }} catch (_) {{ el.form.submit(); }}
      }} else {{
        el.form.submit();
      }}
    }}
  }}
  return {{ ok: true }};
}})()"#
    ))
}

/// Build JS for dispatching a named keyboard key inside a WebView.
pub(crate) fn build_press_key_js(raw_key: &str) -> Result<String, String> {
    let key = raw_key.trim();
    let (js_key, code, key_code): (&str, &str, u32) = match key {
        "Enter" | "Return" => ("Enter", "Enter", 13),
        "Escape" | "Esc" => ("Escape", "Escape", 27),
        "Tab" => ("Tab", "Tab", 9),
        "Backspace" => ("Backspace", "Backspace", 8),
        "Delete" => ("Delete", "Delete", 46),
        "ArrowUp" | "Up" => ("ArrowUp", "ArrowUp", 38),
        "ArrowDown" | "Down" => ("ArrowDown", "ArrowDown", 40),
        "ArrowLeft" | "Left" => ("ArrowLeft", "ArrowLeft", 37),
        "ArrowRight" | "Right" => ("ArrowRight", "ArrowRight", 39),
        "Home" => ("Home", "Home", 36),
        "End" => ("End", "End", 35),
        "PageUp" => ("PageUp", "PageUp", 33),
        "PageDown" => ("PageDown", "PageDown", 34),
        "Space" | " " => (" ", "Space", 32),
        other => (other, other, 0),
    };
    let key_json = serde_json::to_string(js_key).map_err(|e| e.to_string())?;
    let code_json = serde_json::to_string(code).map_err(|e| e.to_string())?;
    Ok(format!(
        r#"(() => {{
  const key = {key_json};
  const code = {code_json};
  const keyCode = {key_code};
  const el = document.activeElement || document.body || document.documentElement;
  const opts = {{ key, code, keyCode, which: keyCode, bubbles: true, cancelable: true }};
  const notPrevented = el.dispatchEvent(new KeyboardEvent('keydown', opts));
  if (key.length === 1 || key === 'Enter') el.dispatchEvent(new KeyboardEvent('keypress', opts));
  el.dispatchEvent(new KeyboardEvent('keyup', opts));

  if (notPrevented) {{
    if (key === 'Enter') {{
      if (el.form && typeof el.form.requestSubmit === 'function') {{
        try {{ el.form.requestSubmit(); }} catch (_) {{}}
      }} else if ((el.tagName === 'BUTTON' || el.tagName === 'A') && typeof el.click === 'function') {{
        el.click();
      }}
    }} else if (key === 'Escape' && typeof el.blur === 'function') {{
      el.blur();
    }} else if (key === 'Backspace' && 'value' in el && typeof el.value === 'string') {{
      const s = el.selectionStart ?? el.value.length;
      const e = el.selectionEnd ?? el.value.length;
      const next = s !== e ? el.value.slice(0, s) + el.value.slice(e) : (s > 0 ? el.value.slice(0, s - 1) + el.value.slice(s) : el.value);
      const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
      if (setter) setter.call(el, next); else el.value = next;
      el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'deleteContentBackward' }}));
    }} else if (key === 'Tab') {{
      const focusable = Array.from(document.querySelectorAll('a[href],button:not([disabled]),input:not([disabled]),textarea:not([disabled]),select:not([disabled]),[tabindex]:not([tabindex="-1"])'))
        .filter(n => n.offsetParent !== null);
      const idx = focusable.indexOf(el);
      if (focusable.length > 0) focusable[(idx + 1) % focusable.length].focus();
    }} else if (key === 'PageDown') {{
      window.scrollBy({{ top: Math.round(window.innerHeight * 0.85), behavior: 'instant' }});
    }} else if (key === 'PageUp') {{
      window.scrollBy({{ top: -Math.round(window.innerHeight * 0.85), behavior: 'instant' }});
    }}
  }}
  return {{ ok: true }};
}})()"#
    ))
}

/// Build JS for scrolling the page inside a WebView.
pub(crate) fn build_scroll_js(direction: &str, amount: f64) -> String {
    match direction {
        "top" => "window.scrollTo({ top: 0, behavior: 'instant' })".to_string(),
        "bottom" => {
            "window.scrollTo({ top: document.documentElement.scrollHeight, behavior: 'instant' })"
                .to_string()
        }
        other => {
            let (dx, dy) = match other {
                "up" => (0.0, -amount.abs()),
                "left" => (-amount.abs(), 0.0),
                "right" => (amount.abs(), 0.0),
                _ => (0.0, amount.abs()),
            };
            format!("window.scrollBy({{ left: {dx}, top: {dy}, behavior: 'instant' }})")
        }
    }
}

// ---------------------------------------------------------------------------
// Platform GUI Host (macOS WKWebView / Windows WebView2)
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod host {
    use super::*;
    use raw_window_handle::HasWindowHandle;
    use wry::dpi::{PhysicalPosition, PhysicalSize};
    use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

    enum WebViewEvent {
        PageLoadStarted {
            tab_id: String,
            url: String,
        },
        PageLoadFinished {
            tab_id: String,
            url: String,
        },
        TitleChanged {
            tab_id: String,
            title: String,
        },
        NavUpdated {
            tab_id: String,
            url: String,
            title: String,
        },
        NewWindow {
            url: String,
        },
    }

    struct NativeTab {
        id: String,
        webview: WebView,
        url: String,
        title: String,
        can_go_back: bool,
        can_go_forward: bool,
    }

    /// Main-thread owner of all native `wry::WebView` tabs embedded inside Oxi's Browser panel.
    pub(crate) struct NativeWebViewHost {
        cmd_rx: mpsc::Receiver<QueuedCommand>,
        event_tx: mpsc::Sender<WebViewEvent>,
        event_rx: mpsc::Receiver<WebViewEvent>,
        web_context: WebContext,
        profile_dir: PathBuf,
        tabs: Vec<NativeTab>,
        active_tab_id: Option<String>,
        next_tab_seq: u64,
        last_bounds: Option<(i32, i32, u32, u32)>,
        last_visible: bool,
        /// Physical bounds cached from the latest `egui` layout pass.
        desired_bounds: (i32, i32, u32, u32),
        desired_visible: bool,
    }

    impl NativeWebViewHost {
        /// Create the host and attach its command channel to the shared [`BrowserManager`].
        pub(crate) fn new() -> Self {
            let (cmd_tx, cmd_rx) = mpsc::channel();
            let (event_tx, event_rx) = mpsc::channel();
            let profile_dir = BrowserManager::webview_profile_dir();
            let _ = std::fs::create_dir_all(&profile_dir);
            let web_context = WebContext::new(Some(profile_dir.clone()));

            let bridge = &BrowserManager::shared().webview;
            *bridge.cmd_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(cmd_tx);
            bridge.attached.store(true, Ordering::Release);

            Self {
                cmd_rx,
                event_tx,
                event_rx,
                web_context,
                profile_dir,
                tabs: Vec::new(),
                active_tab_id: None,
                next_tab_seq: 0,
                last_bounds: None,
                last_visible: false,
                desired_bounds: (0, 0, 800, 600),
                desired_visible: false,
            }
        }

        pub(crate) fn is_running(&self) -> bool {
            !self.tabs.is_empty()
        }

        /// Update the desired physical viewport rectangle and visibility from `egui`, drain all
        /// pending agent/UI commands, and apply bounds/visibility to the active `WebView`.
        pub(crate) fn sync<W: HasWindowHandle>(
            &mut self,
            window: &W,
            bounds_px: Option<(i32, i32, u32, u32)>,
            visible: bool,
            reclaim_parent_focus: bool,
        ) {
            if let Some(b) = bounds_px
                && b.2 >= 40
                && b.3 >= 40
            {
                self.desired_bounds = b;
            }
            self.desired_visible = visible && bounds_px.is_some();

            self.drain_events(window);
            self.drain_commands(window);
            self.drain_events(window);

            let was_visible = self.last_visible;
            self.apply_geometry_and_visibility();

            if reclaim_parent_focus || (was_visible && !self.last_visible) {
                self.focus_parent();
            }
        }

        /// Return OS keyboard focus from the child WebView back to Oxi's parent window (`egui`).
        pub(crate) fn focus_parent(&self) {
            if let Some(tab) = self.active_tab() {
                let _ = tab.webview.focus_parent();
            }
        }

        /// Cleanly tear down all native WebViews on shutdown or backend switch.
        pub(crate) fn shutdown(&mut self) {
            self.focus_parent();
            self.tabs.clear();
            self.active_tab_id = None;
            self.last_bounds = None;
            self.last_visible = false;
            self.publish_ui_snapshot();
        }

        fn active_tab(&self) -> Option<&NativeTab> {
            let id = self.active_tab_id.as_deref()?;
            self.tabs.iter().find(|t| t.id == id)
        }

        fn active_tab_mut(&mut self) -> Option<&mut NativeTab> {
            let id = self.active_tab_id.clone()?;
            self.tabs.iter_mut().find(|t| t.id == id)
        }

        fn to_wry_rect(b: (i32, i32, u32, u32)) -> Rect {
            Rect {
                position: PhysicalPosition::new(b.0, b.1).into(),
                size: PhysicalSize::new(b.2, b.3).into(),
            }
        }

        fn create_tab<W: HasWindowHandle>(
            &mut self,
            window: &W,
            initial_url: &str,
        ) -> Result<String, String> {
            self.next_tab_seq += 1;
            let tab_id = format!("wv-{}", self.next_tab_seq);
            let url = discovery::sanitize_url(initial_url)?;

            let event_tx_load = self.event_tx.clone();
            let tab_id_load = tab_id.clone();
            let event_tx_title = self.event_tx.clone();
            let tab_id_title = tab_id.clone();
            let event_tx_ipc = self.event_tx.clone();
            let tab_id_ipc = tab_id.clone();
            let event_tx_new_win = self.event_tx.clone();

            let bounds = Self::to_wry_rect(self.desired_bounds);
            let webview = WebViewBuilder::new_with_web_context(&mut self.web_context)
                .with_url(&url)
                .with_bounds(bounds)
                .with_visible(false)
                .with_clipboard(true)
                .with_devtools(true)
                .with_hotkeys_zoom(true)
                .with_back_forward_navigation_gestures(true)
                .with_accept_first_mouse(true)
                .with_initialization_script_for_main_only(INIT_SCRIPT, true)
                .with_ipc_handler(move |req| {
                    handle_ipc_message(&tab_id_ipc, req.body(), &event_tx_ipc);
                })
                .with_on_page_load_handler(move |event, loaded_url| {
                    let bridge = &BrowserManager::shared().webview;
                    match event {
                        PageLoadEvent::Started => {
                            let _ = event_tx_load.send(WebViewEvent::PageLoadStarted {
                                tab_id: tab_id_load.clone(),
                                url: loaded_url,
                            });
                        }
                        PageLoadEvent::Finished => {
                            bridge.mark_page_loaded();
                            let _ = event_tx_load.send(WebViewEvent::PageLoadFinished {
                                tab_id: tab_id_load.clone(),
                                url: loaded_url,
                            });
                        }
                    }
                    BrowserManager::shared().request_repaint();
                })
                .with_document_title_changed_handler(move |title| {
                    let _ = event_tx_title.send(WebViewEvent::TitleChanged {
                        tab_id: tab_id_title.clone(),
                        title,
                    });
                    BrowserManager::shared().request_repaint();
                })
                .with_new_window_req_handler(move |target_url, _features| {
                    if let Ok(clean) = discovery::sanitize_url(&target_url)
                        && clean != "about:blank"
                    {
                        let _ = event_tx_new_win.send(WebViewEvent::NewWindow { url: clean });
                        BrowserManager::shared().request_repaint();
                    }
                    NewWindowResponse::Deny
                })
                .build_as_child(window)
                .map_err(|e| format!("failed to create native WebView: {e}"))?;

            // Hide previously active tab before switching to the newly created tab.
            for tab in &self.tabs {
                let _ = tab.webview.set_visible(false);
            }

            self.tabs.push(NativeTab {
                id: tab_id.clone(),
                webview,
                url,
                title: String::new(),
                can_go_back: false,
                can_go_forward: false,
            });
            self.active_tab_id = Some(tab_id.clone());
            self.last_bounds = None;
            self.last_visible = false;
            self.apply_geometry_and_visibility();
            self.publish_ui_snapshot();
            Ok(tab_id)
        }

        fn ensure_active_tab<W: HasWindowHandle>(&mut self, window: &W) -> Result<(), String> {
            if self.active_tab().is_some() {
                return Ok(());
            }
            let _ = self.create_tab(window, "about:blank")?;
            Ok(())
        }

        fn drain_events<W: HasWindowHandle>(&mut self, window: &W) {
            let mut changed = false;
            let mut open_urls: Vec<String> = Vec::new();
            while let Ok(ev) = self.event_rx.try_recv() {
                match ev {
                    WebViewEvent::PageLoadStarted { tab_id, url } => {
                        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                            if !url.is_empty() {
                                tab.url = url;
                            }
                            tab.can_go_back = tab.webview.can_go_back().unwrap_or(tab.can_go_back);
                            tab.can_go_forward =
                                tab.webview.can_go_forward().unwrap_or(tab.can_go_forward);
                            changed = true;
                        }
                    }
                    WebViewEvent::PageLoadFinished { tab_id, url } => {
                        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                            if !url.is_empty() {
                                tab.url = url;
                            } else if let Ok(cur) = tab.webview.url()
                                && !cur.is_empty()
                            {
                                tab.url = cur;
                            }
                            tab.can_go_back = tab.webview.can_go_back().unwrap_or(false);
                            tab.can_go_forward = tab.webview.can_go_forward().unwrap_or(false);
                            changed = true;
                        }
                    }
                    WebViewEvent::TitleChanged { tab_id, title } => {
                        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                            tab.title = title;
                            changed = true;
                        }
                    }
                    WebViewEvent::NavUpdated { tab_id, url, title } => {
                        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                            if !url.is_empty() {
                                tab.url = url;
                            }
                            if !title.is_empty() {
                                tab.title = title;
                            }
                            tab.can_go_back = tab.webview.can_go_back().unwrap_or(tab.can_go_back);
                            tab.can_go_forward =
                                tab.webview.can_go_forward().unwrap_or(tab.can_go_forward);
                            changed = true;
                        }
                    }
                    WebViewEvent::NewWindow { url } => {
                        open_urls.push(url);
                    }
                }
            }
            for url in open_urls {
                if let Err(e) = self.create_tab(window, &url) {
                    log::warn!("webview: failed opening popup tab for {url}: {e}");
                } else {
                    changed = true;
                }
            }
            if changed {
                self.publish_ui_snapshot();
            }
        }

        fn drain_commands<W: HasWindowHandle>(&mut self, window: &W) {
            while let Ok(queued) = self.cmd_rx.try_recv() {
                if let Some(started) = queued.started {
                    started.notify_waiters();
                }
                match queued.cmd {
                    WebViewCommand::EnsureStarted { reply } => {
                        let res = self
                            .ensure_active_tab(window)
                            .map(|()| WebViewBridge::engine_display_name().to_string());
                        let _ = reply.send(res);
                    }
                    WebViewCommand::Navigate { url, reply } => {
                        let res = if self.tabs.is_empty() {
                            self.create_tab(window, &url).map(|_| ())
                        } else if let Some(tab) = self.active_tab_mut() {
                            tab.url = url.clone();
                            tab.webview
                                .load_url(&url)
                                .map_err(|e| format!("WebView navigation failed: {e}"))
                        } else {
                            self.create_tab(window, &url).map(|_| ())
                        };
                        self.publish_ui_snapshot();
                        let _ = reply.send(res);
                    }
                    WebViewCommand::HistoryStep { delta, reply } => {
                        let res = match self.active_tab() {
                            None => Err("no active browser tab".to_string()),
                            Some(tab) if delta < 0 => {
                                if !tab.webview.can_go_back().unwrap_or(false) {
                                    Err("already at the beginning of tab history".to_string())
                                } else {
                                    tab.webview
                                        .go_back()
                                        .map_err(|e| format!("failed going back: {e}"))
                                }
                            }
                            Some(tab) => {
                                if !tab.webview.can_go_forward().unwrap_or(false) {
                                    Err("already at the end of tab history".to_string())
                                } else {
                                    tab.webview
                                        .go_forward()
                                        .map_err(|e| format!("failed going forward: {e}"))
                                }
                            }
                        };
                        self.publish_ui_snapshot();
                        let _ = reply.send(res);
                    }
                    WebViewCommand::Reload { reply } => {
                        let res = match self.active_tab() {
                            None => Err("no active browser tab".to_string()),
                            Some(tab) => tab
                                .webview
                                .reload()
                                .map_err(|e| format!("failed reloading page: {e}")),
                        };
                        let _ = reply.send(res);
                    }
                    WebViewCommand::Eval { script, eval_id } => {
                        if let Err(e) = self.ensure_active_tab(window) {
                            BrowserManager::shared()
                                .webview
                                .complete_eval(eval_id, Err(e));
                            continue;
                        }
                        if let Some(tab) = self.active_tab()
                            && let Err(e) = tab.webview.evaluate_script(&script)
                        {
                            BrowserManager::shared()
                                .webview
                                .complete_eval(eval_id, Err(format!("JS evaluation failed: {e}")));
                        }
                    }
                    WebViewCommand::Screenshot { reply } => {
                        let Some(tab) = self.active_tab() else {
                            let _ = reply.send(Err("no active browser tab".to_string()));
                            continue;
                        };
                        capture_webview_png(&tab.webview, reply);
                    }
                    WebViewCommand::Tabs {
                        action,
                        url,
                        tab_id,
                        reply,
                    } => {
                        let res = self.handle_tabs_command(window, &action, url, tab_id);
                        self.publish_ui_snapshot();
                        let _ = reply.send(res);
                    }
                    WebViewCommand::OpenDevtools => {
                        if let Some(tab) = self.active_tab() {
                            tab.webview.open_devtools();
                        }
                    }
                    WebViewCommand::ResetProfile { reply } => {
                        if let Some(tab) = self.active_tab() {
                            let _ = tab.webview.clear_all_browsing_data();
                        }
                        self.shutdown();
                        let res = if self.profile_dir.exists() {
                            std::fs::remove_dir_all(&self.profile_dir)
                                .map_err(|e| format!("failed removing WebView profile: {e}"))
                        } else {
                            Ok(())
                        };
                        let _ = std::fs::create_dir_all(&self.profile_dir);
                        self.web_context = WebContext::new(Some(self.profile_dir.clone()));
                        if let Some(tx) = reply {
                            let _ = tx.send(res);
                        }
                    }
                    WebViewCommand::Shutdown => {
                        self.shutdown();
                    }
                }
            }
        }

        fn handle_tabs_command<W: HasWindowHandle>(
            &mut self,
            window: &W,
            action: &str,
            url: Option<String>,
            tab_id: Option<String>,
        ) -> Result<TabsCommandResult, String> {
            match action {
                "open" | "new" => {
                    let target = url
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("about:blank");
                    let clean = discovery::sanitize_url(target)?;
                    let id = self.create_tab(window, &clean)?;
                    Ok(TabsCommandResult::Opened { id, url: clean })
                }
                "switch" | "activate" => {
                    let wanted = tab_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| "missing `tab_id` for switch action".to_string())?;
                    if !self.tabs.iter().any(|t| t.id == wanted) {
                        return Err(format!("tab `{wanted}` not found"));
                    }
                    for tab in &self.tabs {
                        let _ = tab.webview.set_visible(false);
                    }
                    self.active_tab_id = Some(wanted.to_string());
                    self.last_bounds = None;
                    self.last_visible = false;
                    self.apply_geometry_and_visibility();
                    Ok(TabsCommandResult::Switched {
                        id: wanted.to_string(),
                    })
                }
                "close" => {
                    let target_id = tab_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| self.active_tab_id.clone())
                        .ok_or_else(|| "no active tab to close".to_string())?;
                    let Some(idx) = self.tabs.iter().position(|t| t.id == target_id) else {
                        return Err(format!("tab `{target_id}` not found"));
                    };
                    self.tabs.remove(idx);
                    if self.active_tab_id.as_deref() == Some(target_id.as_str()) {
                        self.active_tab_id = self
                            .tabs
                            .get(idx.min(self.tabs.len().saturating_sub(1)))
                            .map(|t| t.id.clone());
                        self.last_bounds = None;
                        self.last_visible = false;
                        self.apply_geometry_and_visibility();
                    }
                    Ok(TabsCommandResult::Closed {
                        id: target_id,
                        remaining: self.tabs.len(),
                    })
                }
                _ => {
                    self.ensure_active_tab(window)?;
                    Ok(TabsCommandResult::Listed(self.tab_infos()))
                }
            }
        }

        fn apply_geometry_and_visibility(&mut self) {
            let active_id = self.active_tab_id.as_deref();
            for tab in &self.tabs {
                let is_active = Some(tab.id.as_str()) == active_id;
                if !is_active {
                    let _ = tab.webview.set_visible(false);
                    continue;
                }
                if self.desired_visible {
                    if self.last_bounds != Some(self.desired_bounds) {
                        let _ = tab
                            .webview
                            .set_bounds(Self::to_wry_rect(self.desired_bounds));
                        self.last_bounds = Some(self.desired_bounds);
                    }
                    if !self.last_visible {
                        let _ = tab.webview.set_visible(true);
                        self.last_visible = true;
                    }
                } else if self.last_visible {
                    let _ = tab.webview.set_visible(false);
                    self.last_visible = false;
                }
            }
        }

        fn tab_infos(&self) -> Vec<TabInfo> {
            self.tabs
                .iter()
                .map(|t| TabInfo {
                    id: t.id.clone(),
                    title: if t.title.is_empty() {
                        t.url.clone()
                    } else {
                        t.title.clone()
                    },
                    url: t.url.clone(),
                    active: self.active_tab_id.as_deref() == Some(t.id.as_str()),
                })
                .collect()
        }

        fn publish_ui_snapshot(&self) {
            let mgr = BrowserManager::shared();
            if !mgr.use_native_webview() {
                return;
            }
            let tabs = self.tab_infos();
            let active = self.active_tab();
            let (console_logs, network_errors) = mgr.webview.console_and_network(false);
            let error_count = mgr.webview.error_count();

            let mut ui = mgr.ui.lock().unwrap_or_else(|e| e.into_inner());
            ui.running = !self.tabs.is_empty();
            ui.starting = false;
            ui.using_native_webview = true;
            ui.binary_name = if self.tabs.is_empty() {
                None
            } else {
                Some(WebViewBridge::engine_display_name().to_string())
            };
            ui.tabs = tabs;
            ui.active_tab_id = self.active_tab_id.clone();
            if let Some(tab) = active {
                ui.url = tab.url.clone();
                ui.title = tab.title.clone();
                ui.can_go_back = tab.can_go_back;
                ui.can_go_forward = tab.can_go_forward;
            } else {
                ui.url.clear();
                ui.title.clear();
                ui.can_go_back = false;
                ui.can_go_forward = false;
            }
            ui.console_logs = console_logs;
            ui.network_errors = network_errors;
            ui.error_count = error_count;
            ui.viewport_w = self.desired_bounds.2;
            ui.viewport_h = self.desired_bounds.3;
            drop(ui);
            mgr.request_repaint();
        }
    }

    impl Drop for NativeWebViewHost {
        fn drop(&mut self) {
            let bridge = &BrowserManager::shared().webview;
            bridge.attached.store(false, Ordering::Release);
            *bridge.cmd_tx.lock().unwrap_or_else(|e| e.into_inner()) = None;
            bridge.fail_all_pending("native WebView host closed");
            self.tabs.clear();
        }
    }

    fn handle_ipc_message(tab_id: &str, body: &str, event_tx: &mpsc::Sender<WebViewEvent>) {
        let Ok(val) = serde_json::from_str::<Value>(body) else {
            return;
        };
        let bridge = &BrowserManager::shared().webview;
        match val["type"].as_str().unwrap_or("") {
            "eval" => {
                if let Some(id) = val["id"].as_u64() {
                    if val["ok"].as_bool() == Some(true) {
                        bridge.complete_eval(id, Ok(val["value"].clone()));
                    } else {
                        let err = val["error"]
                            .as_str()
                            .unwrap_or("JavaScript evaluation error")
                            .to_string();
                        bridge.complete_eval(id, Err(err));
                    }
                }
            }
            "console" => {
                let level = val["level"].as_str().unwrap_or("log").to_string();
                let text = val["text"].as_str().unwrap_or("").to_string();
                let url = val["url"].as_str().map(str::to_string);
                let line = val["line"].as_u64();
                bridge.record_console(level, text, url, line);
                BrowserManager::shared().request_repaint();
            }
            "network_error" => {
                let method = val["method"].as_str().unwrap_or("GET").to_string();
                let url = val["url"].as_str().unwrap_or("").to_string();
                let status = val["status"].as_u64().and_then(|n| u16::try_from(n).ok());
                let reason = val["reason"]
                    .as_str()
                    .unwrap_or("request failed")
                    .to_string();
                bridge.record_network_error(method, url, status, reason);
                BrowserManager::shared().request_repaint();
            }
            "nav" => {
                let url = val["url"].as_str().unwrap_or("").to_string();
                let title = val["title"].as_str().unwrap_or("").to_string();
                let _ = event_tx.send(WebViewEvent::NavUpdated {
                    tab_id: tab_id.to_string(),
                    url,
                    title,
                });
                BrowserManager::shared().request_repaint();
            }
            _ => {}
        }
    }

    #[cfg(target_os = "macos")]
    fn capture_webview_png(webview: &WebView, reply: oneshot::Sender<Result<Vec<u8>, String>>) {
        use block2::RcBlock;
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
        use objc2_foundation::{NSDictionary, NSError};
        use wry::WebViewExtMacOS as _;

        let wk = webview.webview();
        let reply = Arc::new(Mutex::new(Some(reply)));
        let block = RcBlock::new(move |img: *mut NSImage, err: *mut NSError| {
            let Some(tx) = reply.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                return;
            };
            if !err.is_null() {
                // SAFETY: WebKit passes a valid NSError pointer on failure.
                let desc = unsafe { (&*err).localizedDescription().to_string() };
                let _ = tx.send(Err(format!("WKWebView snapshot failed: {desc}")));
                return;
            }
            if img.is_null() {
                let _ = tx.send(Err("WKWebView returned empty snapshot".to_string()));
                return;
            }
            // SAFETY: WebKit passes a valid NSImage pointer on success.
            let png_res = unsafe {
                let image = &*img;
                let Some(tiff) = image.TIFFRepresentation() else {
                    let _ = tx.send(Err("failed encoding snapshot TIFF".to_string()));
                    return;
                };
                let Some(rep) = NSBitmapImageRep::imageRepWithData(&tiff) else {
                    let _ = tx.send(Err("failed creating NSBitmapImageRep".to_string()));
                    return;
                };
                let props = NSDictionary::new();
                let Some(png_data) =
                    rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props)
                else {
                    let _ = tx.send(Err("failed encoding snapshot PNG".to_string()));
                    return;
                };
                Ok(png_data.to_vec())
            };
            let _ = tx.send(png_res);
        });

        // SAFETY: Called on the main thread; completion handler runs on the main queue.
        unsafe {
            wk.takeSnapshotWithConfiguration_completionHandler(None, &block);
        }
    }

    #[cfg(target_os = "windows")]
    fn capture_webview_png(_webview: &WebView, reply: oneshot::Sender<Result<Vec<u8>, String>>) {
        let _ = reply.send(Err(
            "Native WebView screenshots on Windows are not yet implemented; switch Browser engine to Chromium (CDP) in Settings if you need screenshots.".to_string(),
        ));
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) use host::NativeWebViewHost;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) struct NativeWebViewHost;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl NativeWebViewHost {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn is_running(&self) -> bool {
        false
    }

    pub(crate) fn sync<W>(
        &mut self,
        _window: &W,
        _bounds_px: Option<(i32, i32, u32, u32)>,
        _visible: bool,
        _reclaim_parent_focus: bool,
    ) {
    }

    #[allow(dead_code)]
    pub(crate) fn focus_parent(&self) {}

    pub(crate) fn shutdown(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_script_wrapper_includes_id_and_expression() {
        let js = wrap_eval_script(42, "document.title");
        assert!(js.contains("const __id = 42;"));
        assert!(js.contains("return (document.title);"));
        assert!(js.contains("window.ipc.postMessage"));
    }

    #[test]
    fn type_js_uses_native_value_setter_and_submit() {
        let js = build_type_js(Some("#pw"), "s3cr3t", true, true).unwrap();
        assert!(js.contains("HTMLInputElement.prototype"));
        assert!(js.contains("requestSubmit"));
        assert!(js.contains("const doClear = true;"));
        assert!(js.contains("const doSubmit = true;"));
    }

    #[test]
    fn click_js_handles_selector_and_coords() {
        let by_sel = build_click_js(Some("#btn"), None, "left", false).unwrap();
        assert!(by_sel.contains("__oxiQueryDeep(sel)"));
        assert!(by_sel.contains("__oxiFrameOffset"));
        let by_xy = build_click_js(None, Some((10.0, 20.0)), "right", false).unwrap();
        assert!(by_xy.contains("elementFromPoint"));
        assert!(by_xy.contains("const btn = 2;"));
    }

    #[test]
    fn detects_unresponsive_webview_error() {
        assert!(is_unresponsive_error(&format!(
            "{UNRESPONSIVE_ERROR_PREFIX} (window hidden)"
        )));
        assert!(!is_unresponsive_error("Element not found: #login"));
    }
}
