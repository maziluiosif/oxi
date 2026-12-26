//! Native OS WebView backend (`wry`: `WKWebView` on macOS, `WebView2` on Windows) for Oxi's
//! browser tabs.
//!
//! Unlike the headless Chromium + CDP backend, a native WebView renders directly as a child OS
//! view inside Oxi's window with real OS keyboard/mouse/scroll input for the user (and persistent
//! cookies/storage via a shared `WebContext`), while agent tools (`browser_navigate`,
//! `browser_snapshot`, `browser_click`, `browser_type`, `browser_eval`, etc.) drive a page
//! through a JavaScript + IPC bridge (`evaluate_script` + `window.ipc.postMessage`).
//!
//! Threading model:
//! - Each page is a WebView of its own, with its own bounds and visibility, so several can show at
//!   once. Its callbacks hold their [`Page`], so what one page logs or loads never reaches another.
//! - `wry::WebView` is `!Send` and must be created and operated on the GUI main thread.
//! - [`WebViewBridge`] is `Send + Sync`, lives inside [`super::BrowserManager`], and queues
//!   commands to [`NativeWebViewHost`] (owned by `OxiApp` on the main thread) while immediately
//!   requesting an `egui` repaint so commands are drained without polling delay.
//! - A page the user clicks into takes the OS's keyboard focus without oxi hearing of it.
//!   [`NativeWebViewHost::sync_focus`] keeps it in step with egui's, and `webview_keys` takes
//!   oxi's own keys out on their way to the page.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use std::time::Instant;

use eframe::egui;
use serde_json::Value;
use tokio::sync::{Notify, oneshot};

use super::cdp::{ConsoleEntry, NetworkError};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use super::{BrowserManager, Popup, discovery};
use super::{Page, PageId};

#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::path::PathBuf;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::sync::mpsc;

#[cfg(any(target_os = "macos", target_os = "windows", test))]
const MAX_CONSOLE_ENTRIES: usize = 200;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
const MAX_NETWORK_ERRORS: usize = 100;

/// Maximum time to wait for the GUI main thread to dequeue a WebView command before failing fast.
const DRAIN_TIMEOUT: Duration = Duration::from_millis(1500);
/// The same while the GUI thread is running earlier commands: creating a page can block it for
/// seconds, and the window is not hidden then.
const BUSY_DRAIN_TIMEOUT: Duration = Duration::from_secs(12);
/// Whether the GUI thread is running commands right now.
static DRAINING: AtomicBool = AtomicBool::new(false);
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
    /// Told once the GUI thread has taken the command.
    started: Option<Arc<Notify>>,
}

#[allow(dead_code)]
pub(crate) enum WebViewCommand {
    Open {
        page: Arc<Page>,
        url: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Close {
        id: PageId,
    },
    Navigate {
        id: PageId,
        url: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    HistoryStep {
        id: PageId,
        delta: i64,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Reload {
        id: PageId,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Eval {
        page: Arc<Page>,
        script: String,
        eval_id: u64,
    },
    Screenshot {
        id: PageId,
        reply: oneshot::Sender<Result<Vec<u8>, String>>,
    },
    OpenDevtools {
        id: PageId,
    },
    ResetProfile,
    Shutdown,
}

type EvalReplyTx = oneshot::Sender<Result<Value, String>>;

#[derive(Default)]
struct PageLog {
    console: Vec<ConsoleEntry>,
    network_errors: Vec<NetworkError>,
    error_count: usize,
}

/// The part of a native page that any thread may touch. Its WebView lives in
/// [`NativeWebViewHost`].
#[derive(Default)]
pub(crate) struct NativePage {
    pending_evals: Mutex<HashMap<u64, EvalReplyTx>>,
    log: Mutex<PageLog>,
    /// How many documents have finished loading.
    loads: AtomicU64,
    loaded: Notify,
}

impl NativePage {
    fn log(&self) -> MutexGuard<'_, PageLog> {
        self.log.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn pending_evals(&self) -> MutexGuard<'_, HashMap<u64, EvalReplyTx>> {
        self.pending_evals.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Fail every script and end every wait still running on this page.
    pub(super) fn end(&self) {
        for (_, tx) in self.pending_evals().drain() {
            let _ = tx.send(Err("page closed".to_string()));
        }
        self.finish_load();
    }

    pub(super) fn error_count(&self) -> usize {
        self.log().error_count
    }

    pub(super) fn console_and_network(
        &self,
        clear: bool,
    ) -> (Vec<ConsoleEntry>, Vec<NetworkError>) {
        let mut log = self.log();
        if clear {
            let log = std::mem::take(&mut *log);
            (log.console, log.network_errors)
        } else {
            (log.console.clone(), log.network_errors.clone())
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows", test))]
    fn record_console(&self, level: String, text: String, url: Option<String>, line: Option<u64>) {
        let mut log = self.log();
        if level == "error" {
            log.error_count += 1;
        }
        if log.console.len() >= MAX_CONSOLE_ENTRIES {
            log.console.remove(0);
        }
        log.console.push(ConsoleEntry {
            level,
            text,
            url,
            line,
            timestamp_ms: now_ms(),
        });
    }

    #[cfg(any(target_os = "macos", target_os = "windows", test))]
    fn record_network_error(
        &self,
        method: String,
        url: String,
        status: Option<u16>,
        reason: String,
    ) {
        let mut log = self.log();
        log.error_count += 1;
        if log.network_errors.len() >= MAX_NETWORK_ERRORS {
            log.network_errors.remove(0);
        }
        log.network_errors.push(NetworkError {
            method,
            url,
            status,
            reason,
            timestamp_ms: now_ms(),
        });
    }

    #[cfg(any(target_os = "macos", target_os = "windows", test))]
    fn complete_eval(&self, id: u64, res: Result<Value, String>) {
        let waiting = self.pending_evals().remove(&id);
        if let Some(tx) = waiting {
            let _ = tx.send(res);
        }
    }

    fn finish_load(&self) {
        self.loads.fetch_add(1, Ordering::AcqRel);
        self.loaded.notify_waiters();
    }

    fn loads(&self) -> u64 {
        self.loads.load(Ordering::Acquire)
    }

    /// Wait until this page has finished more than `seen` loads.
    pub(super) async fn wait_for_load(&self, seen: u64, max_wait: Duration) {
        let _ = tokio::time::timeout(max_wait, async {
            loop {
                let loaded = self.loaded.notified();
                if self.loads() > seen {
                    break;
                }
                loaded.await;
            }
        })
        .await;
        // Brief settle so DOM/JS frameworks finish hydrating.
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Notices a load that failed. WKWebView shows nothing then, and wry doesn't report it: the
/// view just stops loading without having finished.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
struct LoadWatch {
    /// How many loads the page had finished before this one.
    seen: u64,
    idle_since: Option<Instant>,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Debug, PartialEq, Eq)]
enum Load {
    Running,
    Finished,
    Failed,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl LoadWatch {
    /// How long a view that stopped loading gets to report that it finished.
    const GRACE: Duration = Duration::from_millis(250);

    fn new(seen: u64) -> Self {
        Self {
            seen,
            idle_since: None,
        }
    }

    fn look(&mut self, loads: u64, loading: bool, now: Instant) -> Load {
        if loads > self.seen {
            return Load::Finished;
        }
        if loading {
            self.idle_since = None;
            return Load::Running;
        }
        let since = *self.idle_since.get_or_insert(now);
        if now.duration_since(since) < Self::GRACE {
            Load::Running
        } else {
            Load::Failed
        }
    }
}

/// The error of a load that failed while it was waited for.
fn load_result(page: &Page) -> Result<(), String> {
    let state = page.state();
    match &state.last_error {
        Some(error) if state.failed_to_load => Err(error.clone()),
        _ => Ok(()),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Thread-safe bridge stored inside [`BrowserManager`] to talk to the GUI-thread
/// [`NativeWebViewHost`].
pub(crate) struct WebViewBridge {
    attached: AtomicBool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    cmd_tx: Mutex<Option<mpsc::Sender<QueuedCommand>>>,
    next_eval_id: AtomicU64,
}

impl WebViewBridge {
    pub(crate) fn new() -> Self {
        Self {
            attached: AtomicBool::new(false),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            cmd_tx: Mutex::new(None),
            next_eval_id: AtomicU64::new(0),
        }
    }

    pub(crate) fn is_attached(&self) -> bool {
        self.attached.load(Ordering::Acquire)
    }

    /// As if there were a window to put native pages in.
    #[cfg(all(test, any(target_os = "macos", target_os = "windows")))]
    pub(super) fn attach_for_test(&self) {
        self.attached.store(true, Ordering::Release);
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

    /// Send a command and wait until the GUI thread has taken it, which it doesn't while it draws
    /// no frames.
    async fn send_cmd_checked(&self, cmd: WebViewCommand) -> Result<(), String> {
        let started = Arc::new(Notify::new());
        let mut notified = std::pin::pin!(started.notified());
        self.send_cmd_inner(cmd, Some(Arc::clone(&started)))?;
        let sent = std::time::Instant::now();
        while tokio::time::timeout(DRAIN_TIMEOUT, notified.as_mut())
            .await
            .is_err()
        {
            if !DRAINING.load(Ordering::Acquire) || sent.elapsed() >= BUSY_DRAIN_TIMEOUT {
                return Err(format!(
                    "{UNRESPONSIVE_ERROR_PREFIX} (window hidden, minimized, or throttled)"
                ));
            }
        }
        Ok(())
    }

    /// Send a command and wait for the GUI thread to answer it. `doing` names it in errors.
    async fn request<T>(
        &self,
        doing: &str,
        timeout: Duration,
        cmd: impl FnOnce(oneshot::Sender<Result<T, String>>) -> WebViewCommand,
    ) -> Result<T, String> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd_checked(cmd(tx)).await?;
        tokio::time::timeout(timeout, rx)
            .await
            .map_err(|_| format!("timed out {doing}"))?
            .map_err(|_| format!("{doing} was cancelled"))?
    }

    pub(crate) fn send_shutdown(&self) {
        let _ = self.send_cmd(WebViewCommand::Shutdown);
    }

    pub(crate) fn send_reset_profile(&self) {
        let _ = self.send_cmd(WebViewCommand::ResetProfile);
    }

    pub(crate) fn send_close(&self, id: &PageId) {
        let _ = self.send_cmd(WebViewCommand::Close { id: id.clone() });
    }

    pub(crate) fn open_devtools(&self, id: &PageId) {
        let _ = self.send_cmd(WebViewCommand::OpenDevtools { id: id.clone() });
    }

    pub(super) async fn open(&self, page: &Arc<Page>, url: &str) -> Result<(), String> {
        self.request("opening page", Duration::from_secs(12), |reply| {
            WebViewCommand::Open {
                page: Arc::clone(page),
                url: url.to_string(),
                reply,
            }
        })
        .await
    }

    pub(super) async fn eval_raw(
        &self,
        page: &Arc<Page>,
        expression: &str,
        timeout: Duration,
    ) -> Result<Value, String> {
        let native = page.native()?;
        let id = self.next_eval_id.fetch_add(1, Ordering::Relaxed) + 1;
        let script = wrap_eval_script(id, expression);
        let (tx, rx) = oneshot::channel();
        native.pending_evals().insert(id, tx);
        let eval = WebViewCommand::Eval {
            page: Arc::clone(page),
            script,
            eval_id: id,
        };
        if let Err(e) = self.send_cmd_checked(eval).await {
            native.pending_evals().remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("JavaScript evaluation cancelled".to_string()),
            Err(_) => {
                native.pending_evals().remove(&id);
                Err(format!(
                    "JavaScript evaluation timed out after {}ms",
                    timeout.as_millis()
                ))
            }
        }
    }

    pub(super) async fn navigate(&self, page: &Page, url: &str) -> Result<(), String> {
        let native = page.native()?;
        native.console_and_network(true);
        let seen = native.loads();
        self.request("initiating navigation", Duration::from_secs(15), |reply| {
            WebViewCommand::Navigate {
                id: page.id.clone(),
                url: url.to_string(),
                reply,
            }
        })
        .await?;
        if url != "about:blank" {
            native.wait_for_load(seen, Duration::from_secs(10)).await;
        }
        load_result(page)
    }

    pub(super) async fn history_step(&self, page: &Page, delta: i64) -> Result<(), String> {
        let native = page.native()?;
        let seen = native.loads();
        self.request(
            "stepping browser history",
            Duration::from_secs(10),
            |reply| WebViewCommand::HistoryStep {
                id: page.id.clone(),
                delta,
                reply,
            },
        )
        .await?;
        native.wait_for_load(seen, Duration::from_secs(6)).await;
        Ok(())
    }

    pub(super) async fn reload(&self, page: &Page) -> Result<(), String> {
        let native = page.native()?;
        native.console_and_network(true);
        let seen = native.loads();
        self.request("reloading page", Duration::from_secs(10), |reply| {
            WebViewCommand::Reload {
                id: page.id.clone(),
                reply,
            }
        })
        .await?;
        native.wait_for_load(seen, Duration::from_secs(8)).await;
        load_result(page)
    }

    pub(super) async fn screenshot_png(&self, page: &Page) -> Result<Vec<u8>, String> {
        self.request(
            "capturing WebView screenshot",
            Duration::from_secs(15),
            |reply| WebViewCommand::Screenshot {
                id: page.id.clone(),
                reply,
            },
        )
        .await
    }
}

/// Has `window.close()` close the tab where a browser would: in a page that another page opened,
/// or that has been nowhere else. The engine can't decide it alone, because oxi opens popups
/// itself, and to the engine nobody opened them.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn close_script(opened_by_page: bool) -> String {
    format!(
        r#"(function () {{
  if (window !== window.top) return;
  const refuse = window.close;
  window.close = function () {{
    if ({opened_by_page} || history.length <= 1) {{
      window.ipc.postMessage(JSON.stringify({{ type: 'close' }}));
    }} else {{
      refuse.call(window);
    }}
  }};
}})();"#
    )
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

/// A physical pixel rectangle: x, y, width, height.
pub(crate) type Bounds = (i32, i32, u32, u32);

/// A native page on screen.
pub(crate) struct Shown {
    pub(crate) page: PageId,
    #[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
    pub(crate) bounds: Bounds,
    /// Something of oxi's is over it that takes clicks, such as a menu. So the mouse is oxi's, on
    /// the rest of the page too: a click there closes the menu. Only on macOS.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) covered: bool,
}

/// What oxi draws over pages without hiding them, such as menus and tooltips.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct Overlays {
    pub(crate) rects: Vec<Bounds>,
    /// The radius of their corners, in points.
    pub(crate) corner: f64,
}

/// Whether a press is oxi's: its modifiers, its key, and the key at that place on a US keyboard.
pub(crate) type Keeps = fn(egui::Modifiers, egui::Key, Option<egui::Key>) -> bool;

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod host {
    #[cfg(target_os = "macos")]
    use super::super::selection::{REMEMBER, RESTORE};
    use super::super::webview_keys;
    #[cfg(target_os = "macos")]
    use super::super::webview_slot::Slot;
    use super::*;
    use egui::Event;
    use raw_window_handle::HasWindowHandle;
    use wry::dpi::{PhysicalPosition, PhysicalSize};
    use wry::{
        BackgroundThrottlingPolicy, NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView,
        WebViewBuilder,
    };

    enum WebViewEvent {
        PageLoadStarted {
            id: PageId,
            url: String,
        },
        PageLoadFinished {
            id: PageId,
            url: String,
        },
        TitleChanged {
            id: PageId,
            title: String,
        },
        NavUpdated {
            id: PageId,
            url: String,
            title: String,
        },
        NewWindow {
            opener: PageId,
            url: String,
        },
        /// `window.close()`.
        Closed {
            id: PageId,
        },
    }

    struct NativeView {
        page: Arc<Page>,
        webview: WebView,
        #[cfg(target_os = "macos")]
        slot: Slot,
        /// Where oxi shows through it.
        #[cfg(target_os = "macos")]
        holes: Vec<Bounds>,
        /// Whether it leaves the mouse to oxi.
        #[cfg(target_os = "macos")]
        passes_mouse: bool,
        bounds: Bounds,
        visible: bool,
        /// The load oxi asked for, until it has ended.
        loading: Option<LoadWatch>,
    }

    impl NativeView {
        fn load_starts(&mut self) {
            let Ok(native) = self.page.native() else {
                return;
            };
            self.page.state().failed_to_load = false;
            self.loading = Some(LoadWatch::new(native.loads()));
        }

        /// Reports a load that failed. Returns whether one is still running.
        fn watch_load(&mut self) -> bool {
            let (Some(watch), Ok(native)) = (&mut self.loading, self.page.native()) else {
                return false;
            };
            let loading = is_loading(&self.webview);
            match watch.look(native.loads(), loading, Instant::now()) {
                Load::Running => return true,
                Load::Finished => {}
                Load::Failed => {
                    {
                        let mut state = self.page.state();
                        state.last_error = Some(format!("could not load `{}`", state.url));
                        state.failed_to_load = true;
                    }
                    // Whoever waits for the load can go on.
                    native.finish_load();
                    BrowserManager::shared().request_repaint();
                }
            }
            self.loading = None;
            false
        }

        /// Show the view at `shown_at` with `over` left visible on it, or hide it. Returns true when it was showing and no
        /// longer is.
        fn place(&mut self, shown_at: Option<Bounds>, _covered: bool, _over: &Overlays) -> bool {
            #[cfg(target_os = "macos")]
            let moved = shown_at.is_some_and(|bounds| bounds != self.bounds);
            if let Some(bounds) = shown_at
                && bounds != self.bounds
            {
                self.move_to(bounds);
                self.bounds = bounds;
                let mut state = self.page.state();
                (state.viewport_w, state.viewport_h) = (bounds.2, bounds.3);
            }
            #[cfg(target_os = "macos")]
            if shown_at.is_some() {
                let mut holes = _over.rects.clone();
                holes.retain(|hole| overlap(*hole, self.bounds));
                if holes != self.holes || (moved && !holes.is_empty()) {
                    self.slot.cut(self.bounds, &holes, _over.corner);
                    self.holes = holes;
                }
                if _covered != self.passes_mouse {
                    self.slot.pass_mouse(_covered);
                    self.passes_mouse = _covered;
                }
            }
            let visible = shown_at.is_some();
            let hidden = self.visible && !visible;
            if visible != self.visible {
                self.set_visible(visible);
                self.visible = visible;
            }
            hidden
        }

        #[cfg(target_os = "macos")]
        fn move_to(&self, bounds: Bounds) {
            self.slot.place(bounds);
        }

        #[cfg(target_os = "windows")]
        fn move_to(&self, bounds: Bounds) {
            let _ = self.webview.set_bounds(to_wry_rect(bounds));
        }

        #[cfg(target_os = "macos")]
        fn set_visible(&self, visible: bool) {
            self.slot.set_visible(visible);
        }

        #[cfg(target_os = "windows")]
        fn set_visible(&self, visible: bool) {
            let _ = self.webview.set_visible(visible);
        }

        fn update_history(&self) {
            let mut state = self.page.state();
            state.can_go_back = self.webview.can_go_back().unwrap_or(state.can_go_back);
            state.can_go_forward = self
                .webview
                .can_go_forward()
                .unwrap_or(state.can_go_forward);
        }
    }

    #[cfg(target_os = "macos")]
    fn is_loading(webview: &WebView) -> bool {
        use wry::WebViewExtMacOS as _;
        // SAFETY: a plain property, read on the main thread, which owns every view.
        unsafe { webview.webview().isLoading() }
    }

    /// WebView2 reports every load as finished, and shows an error page for one that failed.
    #[cfg(target_os = "windows")]
    fn is_loading(_webview: &WebView) -> bool {
        true
    }

    #[cfg(target_os = "macos")]
    fn overlap(a: Bounds, b: Bounds) -> bool {
        let meet = |a: i32, a_len: u32, b: i32, b_len: u32| {
            a < b.saturating_add_unsigned(b_len) && b < a.saturating_add_unsigned(a_len)
        };
        meet(a.0, a.2, b.0, b.2) && meet(a.1, a.3, b.1, b.3)
    }

    fn to_wry_rect(b: Bounds) -> Rect {
        Rect {
            position: PhysicalPosition::new(b.0, b.1).into(),
            size: PhysicalSize::new(b.2, b.3).into(),
        }
    }

    /// Main-thread owner of all native `wry::WebView` pages embedded inside Oxi's window.
    pub(crate) struct NativeWebViewHost {
        cmd_rx: mpsc::Receiver<QueuedCommand>,
        event_tx: mpsc::Sender<WebViewEvent>,
        event_rx: mpsc::Receiver<WebViewEvent>,
        web_context: WebContext,
        profile_dir: PathBuf,
        views: Vec<NativeView>,
        /// Where a page was last shown, for sizing new ones.
        last_bounds: Bounds,
        /// Which keys oxi keeps from a focused page.
        #[cfg(target_os = "windows")]
        keeps: Keeps,
        /// The keys it kept.
        kept: (mpsc::Sender<Event>, mpsc::Receiver<Event>),
        #[cfg(target_os = "macos")]
        key_monitor: webview_keys::KeyMonitor,
        /// The page the OS last reported to have keyboard focus.
        #[cfg(target_os = "windows")]
        os_focus: Arc<Mutex<Option<PageId>>>,
        /// The page that had the keyboard when last looked at.
        had_focus: Option<PageId>,
        /// The page that was last asked to have it.
        wanted_focus: Option<PageId>,
    }

    impl NativeWebViewHost {
        /// Create the host and attach its command channel to the shared [`BrowserManager`].
        /// `keeps` says which keys never reach a page.
        pub(crate) fn new(keeps: Keeps) -> Self {
            let (cmd_tx, cmd_rx) = mpsc::channel();
            let (event_tx, event_rx) = mpsc::channel();
            let profile_dir = BrowserManager::webview_profile_dir();
            let _ = std::fs::create_dir_all(&profile_dir);
            let web_context = WebContext::new(Some(profile_dir.clone()));

            let bridge = &BrowserManager::shared().webview;
            *bridge.cmd_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(cmd_tx);
            bridge.attached.store(true, Ordering::Release);

            let kept = mpsc::channel();
            Self {
                #[cfg(target_os = "macos")]
                key_monitor: webview_keys::KeyMonitor::new(keeps, kept.0.clone()),
                #[cfg(target_os = "windows")]
                os_focus: Arc::default(),
                #[cfg(target_os = "windows")]
                keeps,
                kept,
                had_focus: None,
                wanted_focus: None,
                cmd_rx,
                event_tx,
                event_rx,
                web_context,
                profile_dir,
                views: Vec::new(),
                last_bounds: (0, 0, 800, 600),
            }
        }

        /// The keys oxi kept from a page since the last call, as key events.
        pub(crate) fn take_kept_keys(&self) -> impl Iterator<Item = Event> {
            self.kept.1.try_iter()
        }

        /// Whether a page oxi draws itself has keyboard focus. The macOS menu bar would take its
        /// shortcuts too.
        pub(crate) fn set_drawn_page_has_keys(&self, _has: bool) {
            #[cfg(target_os = "macos")]
            self.key_monitor.set_drawn_page_has_keys(_has);
        }

        /// Drain all pending agent/UI commands, then show exactly the pages in `shown`, each at
        /// its physical rectangle, and hide every other one. `over` stays visible on
        /// them, on macOS.
        pub(crate) fn sync<W: HasWindowHandle>(
            &mut self,
            window: &W,
            shown: &[Shown],
            over: &Overlays,
        ) {
            self.drain_events(window);
            self.drain_commands(window);
            self.drain_events(window);
            let mut loading = false;
            for view in &mut self.views {
                loading |= view.watch_load();
            }
            if loading {
                BrowserManager::shared().request_repaint_after(LoadWatch::GRACE);
            }

            let focused = self.page_or_inspector_with_keys();
            #[cfg(target_os = "macos")]
            if let Some(focused) = &focused
                && !shown.iter().any(|shown| shown.page == *focused)
            {
                self.run_script(focused, REMEMBER);
            }
            let mut focused_hidden = false;
            for view in &mut self.views {
                let shown = shown.iter().find(|shown| shown.page == view.page.id);
                let covered = shown.is_some_and(|shown| shown.covered);
                let shown_at = shown
                    // Too small to be a real layout: stay where it was.
                    .map(|Shown { bounds: b, .. }| {
                        if b.2 >= 40 && b.3 >= 40 {
                            *b
                        } else {
                            view.bounds
                        }
                    });
                let hidden = view.place(shown_at, covered, over);
                focused_hidden |= hidden && focused.as_ref() == Some(&view.page.id);
                if let Some(bounds) = shown_at {
                    self.last_bounds = bounds;
                    BrowserManager::shared().set_default_viewport((bounds.2, bounds.3));
                }
            }

            if focused_hidden {
                self.focus_parent();
            }
        }

        /// Give the keyboard to the page in `wanted`, or back to oxi. Returns the page the user
        /// has clicked into since the last call instead, if there is one: oxi hears of a click
        /// in a page only this way. `window_focused` is whether egui's window says it has the
        /// OS focus.
        pub(crate) fn sync_focus(
            &mut self,
            wanted: Option<&PageId>,
            window_focused: bool,
        ) -> Option<PageId> {
            let has = self.focused_page();
            let had = std::mem::replace(&mut self.had_focus, has.clone());
            if has.is_some() && has != had && has.as_ref() != wanted {
                return has;
            }
            let newly_wanted = self.wanted_focus.as_ref() != wanted;
            self.wanted_focus = wanted.cloned();
            match wanted {
                Some(page) if has.as_ref() != Some(page) => {
                    // Not while something else has the keyboard, such as the page's inspector or
                    // another app.
                    if (newly_wanted || self.oxi_has_keys(window_focused))
                        && let Ok(view) = self.view(page)
                        && view.webview.focus().is_ok()
                    {
                        self.had_focus = Some(page.clone());
                        #[cfg(target_os = "macos")]
                        self.run_script(page, RESTORE);
                    }
                }
                None if has.is_some() => {
                    #[cfg(target_os = "macos")]
                    if let Some(page) = &has {
                        self.run_script(page, REMEMBER);
                    }
                    self.focus_parent();
                }
                _ => {}
            }
            None
        }

        /// Whether the OS sends keys to oxi's own view. The window has the focus on macOS
        /// whichever of its views has the keys, and on Windows only when no page has them.
        #[cfg(target_os = "macos")]
        fn oxi_has_keys(&self, _window_focused: bool) -> bool {
            // They all have the same parent.
            let oxi = self.views.first().and_then(|view| view.slot.parent());
            oxi.is_some_and(|oxi| {
                oxi.window()
                    .and_then(|window| window.firstResponder())
                    .is_some_and(|keys| std::ptr::addr_eq(&*keys, &*oxi))
            })
        }

        #[cfg(target_os = "windows")]
        fn oxi_has_keys(&self, window_focused: bool) -> bool {
            window_focused
        }

        /// The page the OS sends keys to.
        #[cfg(target_os = "macos")]
        fn focused_page(&self) -> Option<PageId> {
            use objc2_app_kit::NSView;
            use wry::WebViewExtMacOS as _;

            let view = self.views.iter().find(|view| {
                let webview = view.webview.webview();
                webview
                    .window()
                    .and_then(|window| window.firstResponder())
                    .and_then(|responder| responder.downcast::<NSView>().ok())
                    .is_some_and(|responder| responder.isDescendantOf(&webview))
            })?;
            Some(view.page.id.clone())
        }

        #[cfg(target_os = "windows")]
        fn focused_page(&self) -> Option<PageId> {
            let focused = self.os_focus.lock().unwrap_or_else(|e| e.into_inner());
            // A page that closed with the keyboard may not have said it lost it.
            focused.clone().filter(|page| self.view(page).is_ok())
        }

        /// The page that has the keyboard, itself or through its docked inspector. Were it to go,
        /// so would the keyboard.
        #[cfg(target_os = "macos")]
        fn page_or_inspector_with_keys(&self) -> Option<PageId> {
            let view = self.views.iter().find(|view| view.slot.has_keys())?;
            Some(view.page.id.clone())
        }

        /// WebView2's inspector has a window of its own.
        #[cfg(target_os = "windows")]
        fn page_or_inspector_with_keys(&self) -> Option<PageId> {
            self.focused_page()
        }

        /// Runs a script whose result nobody needs.
        #[cfg(target_os = "macos")]
        fn run_script(&self, page: &PageId, script: &str) {
            if let Ok(view) = self.view(page) {
                let _ = view.webview.evaluate_script(script);
            }
        }

        /// Return OS keyboard focus from the child WebViews back to Oxi's parent window (`egui`).
        fn focus_parent(&self) {
            // They all have the same parent.
            if let Some(view) = self.views.first() {
                let _ = view.webview.focus_parent();
            }
        }

        /// Cleanly tear down all native WebViews on shutdown or backend switch.
        pub(crate) fn shutdown(&mut self) {
            self.focus_parent();
            self.views.clear();
        }

        fn view(&self, id: &PageId) -> Result<&NativeView, String> {
            self.views
                .iter()
                .find(|v| v.page.id == *id)
                .ok_or_else(|| super::super::no_such_page(id))
        }

        fn view_mut(&mut self, id: &PageId) -> Result<&mut NativeView, String> {
            self.views
                .iter_mut()
                .find(|v| v.page.id == *id)
                .ok_or_else(|| super::super::no_such_page(id))
        }

        fn create_view<W: HasWindowHandle>(
            &mut self,
            window: &W,
            page: Arc<Page>,
            url: &str,
            opened_by_page: bool,
        ) -> Result<(), String> {
            let event_tx_load = self.event_tx.clone();
            let page_load = Arc::clone(&page);
            let event_tx_title = self.event_tx.clone();
            let id_title = page.id.clone();
            let event_tx_ipc = self.event_tx.clone();
            let page_ipc = Arc::clone(&page);
            let event_tx_new_win = self.event_tx.clone();
            let id_new_win = page.id.clone();

            let bounds = self.last_bounds;
            let webview = WebViewBuilder::new_with_web_context(&mut self.web_context)
                .with_url(url)
                .with_bounds(to_wry_rect(bounds))
                .with_visible(false)
                // Else it would take the keyboard as it opens, on Windows.
                .with_focused(false)
                .with_clipboard(true)
                .with_devtools(true)
                .with_hotkeys_zoom(true)
                .with_back_forward_navigation_gestures(true)
                .with_accept_first_mouse(true)
                // By default macOS (14 and later) slows a hidden page down to a fraction, and may
                // suspend it. This has no effect on Windows, and needs none there: WebView2
                // suspends a page only when asked to.
                .with_background_throttling(BackgroundThrottlingPolicy::Disabled)
                .with_initialization_script_for_main_only(INIT_SCRIPT, true)
                .with_initialization_script_for_main_only(close_script(opened_by_page), true)
                .with_ipc_handler(move |req| {
                    handle_ipc_message(&page_ipc, req.body(), &event_tx_ipc);
                })
                .with_on_page_load_handler(move |event, loaded_url| {
                    match event {
                        PageLoadEvent::Started => {
                            let _ = event_tx_load.send(WebViewEvent::PageLoadStarted {
                                id: page_load.id.clone(),
                                url: loaded_url,
                            });
                        }
                        PageLoadEvent::Finished => {
                            if let Ok(native) = page_load.native() {
                                native.finish_load();
                            }
                            let _ = event_tx_load.send(WebViewEvent::PageLoadFinished {
                                id: page_load.id.clone(),
                                url: loaded_url,
                            });
                        }
                    }
                    BrowserManager::shared().request_repaint();
                })
                .with_document_title_changed_handler(move |title| {
                    let _ = event_tx_title.send(WebViewEvent::TitleChanged {
                        id: id_title.clone(),
                        title,
                    });
                    BrowserManager::shared().request_repaint();
                })
                .with_new_window_req_handler(move |target_url, _features| {
                    if let Ok(clean) = discovery::sanitize_url(&target_url)
                        && clean != "about:blank"
                    {
                        let _ = event_tx_new_win.send(WebViewEvent::NewWindow {
                            opener: id_new_win.clone(),
                            url: clean,
                        });
                        BrowserManager::shared().request_repaint();
                    }
                    NewWindowResponse::Deny
                })
                .build_as_child(window)
                .map_err(|e| format!("failed to create native WebView: {e}"))?;

            #[cfg(target_os = "macos")]
            let slot = Slot::around(&webview, bounds)
                .ok_or("failed to place the native WebView in the window")?;
            #[cfg(target_os = "windows")]
            watch_close(&webview, &page.id, self.event_tx.clone());
            #[cfg(target_os = "windows")]
            if let Err(e) = webview_keys::watch(
                &webview,
                &page.id,
                &self.os_focus,
                self.keeps,
                self.kept.0.clone(),
            ) {
                log::warn!("webview: {e}");
            }
            {
                let mut state = page.state();
                (state.viewport_w, state.viewport_h) = (bounds.2, bounds.3);
            }
            let mut view = NativeView {
                page,
                webview,
                #[cfg(target_os = "macos")]
                slot,
                #[cfg(target_os = "macos")]
                holes: Vec::new(),
                #[cfg(target_os = "macos")]
                passes_mouse: false,
                bounds,
                visible: false,
                loading: None,
            };
            view.load_starts();
            self.views.push(view);
            Ok(())
        }

        /// Close a page's view. Dropping it while it has keyboard focus would lose the focus.
        fn close_view(&mut self, id: &PageId) {
            if let Some(index) = self.views.iter().position(|v| v.page.id == *id) {
                let had_keys = self.page_or_inspector_with_keys().as_ref() == Some(id);
                let view = self.views.remove(index);
                if had_keys {
                    let _ = view.webview.focus_parent();
                }
            }
        }

        fn drain_events<W: HasWindowHandle>(&mut self, window: &W) {
            let mut changed = false;
            let mut popups: Vec<(PageId, String)> = Vec::new();
            while let Ok(ev) = self.event_rx.try_recv() {
                changed = true;
                match ev {
                    WebViewEvent::PageLoadStarted { id, url } => {
                        if let Ok(view) = self.view(&id) {
                            if !url.is_empty() {
                                view.page.state().url = url;
                            }
                            view.update_history();
                        }
                    }
                    WebViewEvent::PageLoadFinished { id, url } => {
                        if let Ok(view) = self.view(&id) {
                            let url = if url.is_empty() {
                                view.webview.url().unwrap_or_default()
                            } else {
                                url
                            };
                            {
                                let mut state = view.page.state();
                                if !url.is_empty() {
                                    state.url = url;
                                }
                                if std::mem::take(&mut state.failed_to_load) {
                                    state.last_error = None;
                                }
                            }
                            view.update_history();
                        }
                    }
                    WebViewEvent::TitleChanged { id, title } => {
                        if let Ok(view) = self.view(&id) {
                            view.page.state().title = title;
                        }
                    }
                    WebViewEvent::NavUpdated { id, url, title } => {
                        if let Ok(view) = self.view(&id) {
                            {
                                let mut state = view.page.state();
                                if !url.is_empty() {
                                    state.url = url;
                                }
                                if !title.is_empty() {
                                    state.title = title;
                                }
                            }
                            view.update_history();
                        }
                    }
                    WebViewEvent::NewWindow { opener, url } => popups.push((opener, url)),
                    WebViewEvent::Closed { id } => {
                        self.close_view(&id);
                        BrowserManager::shared().remove_page(&id);
                    }
                }
            }
            let mgr = BrowserManager::shared();
            for (opener, url) in popups {
                let page = mgr.register_native_page(&url);
                let id = page.id.clone();
                if let Err(e) = self.create_view(window, page, &url, true) {
                    log::warn!("webview: failed opening popup for {url}: {e}");
                    mgr.remove_page(&id);
                    continue;
                }
                mgr.add_popup(Popup {
                    page: id,
                    opener: Some(opener).filter(|id| self.view(id).is_ok()),
                });
            }
            if changed {
                mgr.request_repaint();
            }
        }

        fn drain_commands<W: HasWindowHandle>(&mut self, window: &W) {
            let queued: Vec<QueuedCommand> = self.cmd_rx.try_iter().collect();
            // All of them before any runs: opening one page can take longer than the call after
            // it waits for the window.
            for started in queued.iter().filter_map(|queued| queued.started.as_ref()) {
                started.notify_waiters();
            }
            DRAINING.store(!queued.is_empty(), Ordering::Release);
            for QueuedCommand { cmd, .. } in queued {
                match cmd {
                    WebViewCommand::Open { page, url, reply } => {
                        // Closed again before this frame got to it.
                        let res = if page.is_closed() {
                            Err(super::super::no_such_page(&page.id))
                        } else {
                            self.create_view(window, page, &url, false)
                        };
                        let _ = reply.send(res);
                    }
                    WebViewCommand::Close { id } => self.close_view(&id),
                    WebViewCommand::Navigate { id, url, reply } => {
                        let res = self.view_mut(&id).and_then(|view| {
                            view.load_starts();
                            view.page.state().url = url.clone();
                            view.webview
                                .load_url(&url)
                                .map_err(|e| format!("WebView navigation failed: {e}"))
                        });
                        let _ = reply.send(res);
                    }
                    WebViewCommand::HistoryStep { id, delta, reply } => {
                        let res = self.view(&id).and_then(|view| {
                            let webview = &view.webview;
                            if delta < 0 {
                                if !webview.can_go_back().unwrap_or(false) {
                                    return Err("already at the beginning of tab history".into());
                                }
                                webview
                                    .go_back()
                                    .map_err(|e| format!("failed going back: {e}"))
                            } else {
                                if !webview.can_go_forward().unwrap_or(false) {
                                    return Err("already at the end of tab history".into());
                                }
                                webview
                                    .go_forward()
                                    .map_err(|e| format!("failed going forward: {e}"))
                            }
                        });
                        let _ = reply.send(res);
                    }
                    WebViewCommand::Reload { id, reply } => {
                        let res = self.view_mut(&id).and_then(|view| {
                            // A view that couldn't load an address still has the one before, or
                            // none, and would reload that.
                            let again = {
                                let state = view.page.state();
                                state.failed_to_load.then(|| state.url.clone())
                            };
                            view.load_starts();
                            match again {
                                Some(url) => view.webview.load_url(&url),
                                None => view.webview.reload(),
                            }
                            .map_err(|e| format!("failed reloading page: {e}"))
                        });
                        let _ = reply.send(res);
                    }
                    WebViewCommand::Eval {
                        page,
                        script,
                        eval_id,
                    } => {
                        let res = self.view(&page.id).and_then(|view| {
                            view.webview
                                .evaluate_script(&script)
                                .map_err(|e| format!("JS evaluation failed: {e}"))
                        });
                        if let (Err(e), Ok(native)) = (res, page.native()) {
                            native.complete_eval(eval_id, Err(e));
                        }
                    }
                    WebViewCommand::Screenshot { id, reply } => match self.view(&id) {
                        Ok(view) => capture_webview_png(&view.webview, reply),
                        Err(e) => {
                            let _ = reply.send(Err(e));
                        }
                    },
                    WebViewCommand::OpenDevtools { id } => {
                        if let Ok(view) = self.view(&id) {
                            view.webview.open_devtools();
                        }
                    }
                    WebViewCommand::ResetProfile => {
                        // Every page shares the profile, so any of them can clear it.
                        if let Some(view) = self.views.first() {
                            let _ = view.webview.clear_all_browsing_data();
                        }
                        self.shutdown();
                        if self.profile_dir.exists()
                            && let Err(e) = std::fs::remove_dir_all(&self.profile_dir)
                        {
                            log::warn!("webview: failed removing the profile: {e}");
                        }
                        let _ = std::fs::create_dir_all(&self.profile_dir);
                        self.web_context = WebContext::new(Some(self.profile_dir.clone()));
                    }
                    WebViewCommand::Shutdown => self.shutdown(),
                }
            }
            DRAINING.store(false, Ordering::Release);
        }
    }

    impl Drop for NativeWebViewHost {
        fn drop(&mut self) {
            let bridge = &BrowserManager::shared().webview;
            bridge.attached.store(false, Ordering::Release);
            *bridge.cmd_tx.lock().unwrap_or_else(|e| e.into_inner()) = None;
            self.views.clear();
        }
    }

    fn handle_ipc_message(page: &Page, body: &str, event_tx: &mpsc::Sender<WebViewEvent>) {
        let Ok(val) = serde_json::from_str::<Value>(body) else {
            return;
        };
        let Ok(native) = page.native() else { return };
        match val["type"].as_str().unwrap_or("") {
            "eval" => {
                if let Some(id) = val["id"].as_u64() {
                    if val["ok"].as_bool() == Some(true) {
                        native.complete_eval(id, Ok(val["value"].clone()));
                    } else {
                        let err = val["error"]
                            .as_str()
                            .unwrap_or("JavaScript evaluation error")
                            .to_string();
                        native.complete_eval(id, Err(err));
                    }
                }
            }
            "console" => {
                let level = val["level"].as_str().unwrap_or("log").to_string();
                let text = val["text"].as_str().unwrap_or("").to_string();
                let url = val["url"].as_str().map(str::to_string);
                let line = val["line"].as_u64();
                native.record_console(level, text, url, line);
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
                native.record_network_error(method, url, status, reason);
                BrowserManager::shared().request_repaint();
            }
            "nav" => {
                let url = val["url"].as_str().unwrap_or("").to_string();
                let title = val["title"].as_str().unwrap_or("").to_string();
                let _ = event_tx.send(WebViewEvent::NavUpdated {
                    id: page.id.clone(),
                    url,
                    title,
                });
                BrowserManager::shared().request_repaint();
            }
            "close" => {
                let id = page.id.clone();
                let _ = event_tx.send(WebViewEvent::Closed { id });
                BrowserManager::shared().request_repaint();
            }
            _ => {}
        }
    }

    /// Hears of a close that didn't go through [`close_script`], such as a frame closing the page
    /// it is in. wry has destroyed the page's window by then.
    #[cfg(target_os = "windows")]
    fn watch_close(webview: &WebView, page: &PageId, event_tx: mpsc::Sender<WebViewEvent>) {
        use webview2_com::WindowCloseRequestedEventHandler;
        use wry::WebViewExtWindows as _;

        let id = page.clone();
        let handler = WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
            let _ = event_tx.send(WebViewEvent::Closed { id: id.clone() });
            BrowserManager::shared().request_repaint();
            Ok(())
        }));
        // The handler lives as long as the page, so the token to remove it goes unused.
        let mut token = 0;
        // SAFETY: called on the GUI thread, which made the page.
        let watching = unsafe {
            webview
                .webview()
                .add_WindowCloseRequested(&handler, &mut token)
        };
        if let Err(e) = watching {
            log::warn!("webview: cannot watch for the page closing: {e}");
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
    fn capture_webview_png(webview: &WebView, reply: oneshot::Sender<Result<Vec<u8>, String>>) {
        use ::windows::Win32::UI::Shell::SHCreateMemStream;
        use webview2_com::CapturePreviewCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
        use wry::WebViewExtWindows as _;

        // SAFETY: without initial data it takes no pointer.
        let Some(png) = (unsafe { SHCreateMemStream(None) }) else {
            let _ = reply.send(Err("no memory for the WebView2 snapshot".to_string()));
            return;
        };
        let reply = Arc::new(Mutex::new(Some(reply)));
        let answer = move |result: Result<Vec<u8>, String>| {
            if let Some(reply) = reply.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = reply.send(result);
            }
        };
        let done = CapturePreviewCompletedHandler::create(Box::new({
            let (png, answer) = (png.clone(), answer.clone());
            move |captured| {
                answer(
                    captured
                        .and_then(|()| read_from_start(&png))
                        .map_err(|e| format!("WebView2 snapshot failed: {e}")),
                );
                Ok(())
            }
        }));
        // SAFETY: called on the GUI thread, which made the page. WebView2 keeps the stream and the
        // handler for as long as it needs them.
        let started = unsafe {
            webview.webview().CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &png,
                &done,
            )
        };
        if let Err(e) = started {
            answer(Err(format!("WebView2 snapshot failed: {e}")));
        }
    }

    #[cfg(target_os = "windows")]
    fn read_from_start(
        stream: &::windows::Win32::System::Com::IStream,
    ) -> ::windows::core::Result<Vec<u8>> {
        use ::windows::Win32::System::Com::STREAM_SEEK_SET;

        // SAFETY: seeking without asking for the new position takes no pointer.
        unsafe { stream.Seek(0, STREAM_SEEK_SET, None)? };
        let mut bytes = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0;
            // SAFETY: the pointer and the length are the chunk's, and `read` outlives the call.
            unsafe {
                stream.Read(
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    Some(&mut read),
                )
            }
            .ok()?;
            if read == 0 {
                return Ok(bytes);
            }
            bytes.extend_from_slice(&chunk[..read as usize]);
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) use host::NativeWebViewHost;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) struct NativeWebViewHost;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl NativeWebViewHost {
    pub(crate) fn new(_keeps: Keeps) -> Self {
        Self
    }

    pub(crate) fn take_kept_keys(&self) -> impl Iterator<Item = egui::Event> {
        std::iter::empty()
    }

    pub(crate) fn set_drawn_page_has_keys(&self, _has: bool) {}

    pub(crate) fn sync<W>(&mut self, _window: &W, _shown: &[Shown], _over: &Overlays) {}

    pub(crate) fn sync_focus(
        &mut self,
        _wanted: Option<&PageId>,
        _window_focused: bool,
    ) -> Option<PageId> {
        None
    }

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
    fn a_load_that_stops_without_finishing_has_failed() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut watch = LoadWatch::new(3);
        assert_eq!(watch.look(3, true, at(0)), Load::Running);
        assert_eq!(watch.look(3, true, at(30_000)), Load::Running, "slow");
        assert_eq!(watch.look(3, false, at(30_010)), Load::Running);
        // A redirect starts the wait again.
        assert_eq!(watch.look(3, true, at(30_020)), Load::Running);
        assert_eq!(watch.look(3, false, at(30_300)), Load::Running);
        assert_eq!(watch.look(3, false, at(30_600)), Load::Failed);
        assert_eq!(watch.look(4, false, at(30_600)), Load::Finished);
    }

    #[tokio::test]
    async fn a_load_wakes_only_waits_on_its_own_page() {
        let (a, b) = (NativePage::default(), NativePage::default());
        let long = Duration::from_secs(30);
        let started = std::time::Instant::now();
        tokio::join!(a.wait_for_load(0, long), async { a.finish_load() });
        assert!(started.elapsed() < long / 2);

        let waited = tokio::time::timeout(Duration::from_millis(400), b.wait_for_load(0, long));
        assert!(waited.await.is_err(), "another page's load ended the wait");
    }

    #[test]
    fn logs_and_scripts_belong_to_one_page() {
        let (a, b) = (NativePage::default(), NativePage::default());
        a.record_console("error".into(), "oops".into(), None, None);
        a.record_network_error("GET".into(), "/x".into(), Some(500), "HTTP 500".into());
        assert_eq!((a.error_count(), b.error_count()), (2, 0));
        assert!(b.console_and_network(false).0.is_empty());

        let (tx, mut rx) = oneshot::channel();
        a.pending_evals().insert(7, tx);
        b.complete_eval(7, Ok(Value::Null));
        b.end();
        assert!(rx.try_recv().is_err(), "another page answered the script");
        a.end();
        assert!(rx.try_recv().unwrap().is_err());

        a.console_and_network(true);
        assert_eq!(a.error_count(), 0);
    }
    #[test]
    fn detects_unresponsive_webview_error() {
        assert!(is_unresponsive_error(&format!(
            "{UNRESPONSIVE_ERROR_PREFIX} (window hidden)"
        )));
        assert!(!is_unresponsive_error("Element not found: #login"));
    }
}
