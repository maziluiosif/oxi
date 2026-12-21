//! Built-in controllable browser for Oxi agents and interactive live Browser panel.
//!
//! Runs a managed Chromium-based browser (Chrome, Brave, Edge, Chromium, Arc, or a user-configured
//! binary) via Chrome DevTools Protocol (CDP) on an ephemeral localhost port with an isolated
//! persistent profile under Oxi's data directory.
//!
//! Both Oxi's built-in agent tools and external ACP/CLI agents (Claude Code, Codex, OpenCode,
//! Gemini CLI via `oxi_mcp` + [`ipc`]) share the same live `BrowserManager` instance that drives
//! the interactive Browser panel in the UI.

pub(crate) mod cdp;
pub(crate) mod discovery;
pub(crate) mod ipc;
pub(crate) mod tools;
pub(crate) mod webview;
pub(crate) mod ws;

use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use crate::settings::BrowserBackend;
pub use cdp::{ConsoleEntry, NetworkError};

const DEFAULT_VIEWPORT_W: u32 = 1280;
const DEFAULT_VIEWPORT_H: u32 = 800;
const SNAPSHOT_MAX_ELEMENTS: usize = 120;
const SNAPSHOT_MAX_TEXT_CHARS: usize = 6_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabInfo {
    pub id: String,
    pub title: String,
    pub url: String,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct FrameImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct AgentBrowserActivity {
    pub label: String,
    pub updated_at: Instant,
}

/// Non-blocking snapshot of the browser state read by `egui` every frame.
#[derive(Debug, Clone, Default)]
pub struct BrowserUiSnapshot {
    pub running: bool,
    pub starting: bool,
    pub using_native_webview: bool,
    pub binary_name: Option<String>,
    pub detected_binary: Option<String>,
    pub url: String,
    pub title: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport_w: u32,
    pub viewport_h: u32,
    pub tabs: Vec<TabInfo>,
    pub active_tab_id: Option<String>,
    pub frame_seq: u64,
    pub frame: Option<Arc<FrameImage>>,
    pub console_logs: Vec<ConsoleEntry>,
    pub network_errors: Vec<NetworkError>,
    pub error_count: usize,
    pub agent_activity: Option<AgentBrowserActivity>,
    pub last_error: Option<String>,
}

struct ManagedEngine {
    child: Option<Child>,
    _profile_guard: Option<discovery::ProfileGuard>,
    port: u16,
    binary_name: String,
    active_tab_id: Option<String>,
    session: Option<cdp::CdpSession>,
    viewport_w: u32,
    viewport_h: u32,
}

impl Drop for ManagedEngine {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub struct BrowserManager {
    engine: AsyncMutex<Option<ManagedEngine>>,
    pub(crate) ui: Mutex<BrowserUiSnapshot>,
    backend: Mutex<BrowserBackend>,
    custom_binary_path: Mutex<String>,
    pub(crate) webview: webview::WebViewBridge,
    frame_seq: AtomicU64,
    /// Bumped whenever the tab session changes, so a frame pump left over from an older
    /// session can never paint over the current tab.
    stream_gen: AtomicU64,
    refresh_in_flight: AtomicBool,
    auto_open_pending: AtomicBool,
    gui_window_visible: AtomicBool,
    gui_browser_visible: AtomicBool,
    repaint_ctx: Mutex<Option<eframe::egui::Context>>,
}

static SHARED: OnceLock<Arc<BrowserManager>> = OnceLock::new();

impl BrowserManager {
    pub fn shared() -> Arc<Self> {
        Arc::clone(SHARED.get_or_init(|| {
            let detected = discovery::discover_browser("").map(|b| b.name);
            Arc::new(Self {
                engine: AsyncMutex::new(None),
                ui: Mutex::new(BrowserUiSnapshot {
                    detected_binary: detected,
                    viewport_w: DEFAULT_VIEWPORT_W,
                    viewport_h: DEFAULT_VIEWPORT_H,
                    ..Default::default()
                }),
                backend: Mutex::new(BrowserBackend::default()),
                custom_binary_path: Mutex::new(String::new()),
                webview: webview::WebViewBridge::new(),
                frame_seq: AtomicU64::new(0),
                stream_gen: AtomicU64::new(0),
                refresh_in_flight: AtomicBool::new(false),
                auto_open_pending: AtomicBool::new(false),
                gui_window_visible: AtomicBool::new(false),
                gui_browser_visible: AtomicBool::new(false),
                repaint_ctx: Mutex::new(None),
            })
        }))
    }

    pub fn set_repaint_ctx(&self, ctx: eframe::egui::Context) {
        *self.repaint_ctx.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx);
    }

    pub(crate) fn has_ui(&self) -> bool {
        self.repaint_ctx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub(crate) fn set_gui_visibility(&self, window_visible: bool, browser_visible: bool) {
        self.gui_window_visible
            .store(window_visible, Ordering::Release);
        self.gui_browser_visible
            .store(browser_visible, Ordering::Release);
        ipc::publish_gui_visibility(window_visible);
    }

    pub(crate) fn gui_window_visible(&self) -> bool {
        self.gui_window_visible.load(Ordering::Acquire)
    }

    pub(crate) fn gui_browser_visible(&self) -> bool {
        self.gui_browser_visible.load(Ordering::Acquire)
    }

    /// Apply `browser_backend` and `browser_binary_path` from a `settings.json` payload.
    pub(crate) fn apply_settings_json(&self, val: &Value) {
        if let Some(raw_backend) = val.get("browser_backend").and_then(Value::as_str)
            && let Ok(backend) =
                serde_json::from_value::<BrowserBackend>(Value::String(raw_backend.to_string()))
        {
            self.set_backend(backend);
        }
        if let Some(path) = val.get("browser_binary_path").and_then(Value::as_str) {
            self.set_custom_binary_path(path);
        }
    }

    /// In standalone MCP / headless processes (where `OxiApp` never runs), pick up
    /// `browser_binary_path` and `browser_backend` directly from `settings.json`.
    pub(crate) fn load_settings_if_headless(&self) {
        #[cfg(not(test))]
        if !self.has_ui()
            && let Ok(bytes) = std::fs::read(crate::settings::AppSettings::config_path())
            && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
        {
            self.apply_settings_json(&val);
        }
    }

    pub(crate) fn request_repaint(&self) {
        if let Some(ctx) = self
            .repaint_ctx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            ctx.request_repaint();
        }
    }

    /// True when the native OS WebView backend is both selected and attached to a live GUI window.
    /// Headless processes (`oxi server`, CLI/MCP fallbacks, tests) automatically use Chromium CDP.
    pub fn use_native_webview(&self) -> bool {
        BrowserBackend::native_supported()
            && self.webview.is_attached()
            && *self.backend.lock().unwrap_or_else(|e| e.into_inner())
                == BrowserBackend::NativeWebView
    }

    /// Switch the preferred browser backend. Tears down the previously active backend when the
    /// effective mode changes so only one engine owns the Browser panel at a time.
    pub fn set_backend(&self, backend: BrowserBackend) {
        let was_native = self.use_native_webview();
        let changed = {
            let mut guard = self.backend.lock().unwrap_or_else(|e| e.into_inner());
            if *guard != backend {
                *guard = backend;
                true
            } else {
                false
            }
        };
        let now_native = self.use_native_webview();
        if changed && was_native != now_native {
            self.shutdown();
        }
        let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
        ui.using_native_webview = now_native;
    }

    pub fn open_devtools(&self) {
        if self.use_native_webview() {
            self.webview.open_devtools();
        }
    }

    pub fn set_custom_binary_path(&self, path: &str) {
        let mut guard = self
            .custom_binary_path
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *guard != path {
            *guard = path.to_string();
            let detected = discovery::discover_browser(path).map(|b| b.name);
            let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
            ui.detected_binary = detected;
        }
    }

    pub fn ui_snapshot(&self) -> BrowserUiSnapshot {
        let mut snap = self.ui.lock().unwrap_or_else(|e| e.into_inner()).clone();
        snap.using_native_webview = self.use_native_webview();
        if let Some(act) = &snap.agent_activity
            && act.updated_at.elapsed() > Duration::from_secs(8)
        {
            snap.agent_activity = None;
        }
        snap
    }

    /// Returns true once when an agent invoked a browser tool and wants the UI panel revealed.
    pub fn take_auto_open_request(&self) -> bool {
        self.auto_open_pending.swap(false, Ordering::AcqRel)
    }

    pub fn note_agent_activity(&self, label: impl Into<String>) {
        self.auto_open_pending.store(true, Ordering::Release);
        {
            let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
            ui.agent_activity = Some(AgentBrowserActivity {
                label: label.into(),
                updated_at: Instant::now(),
            });
        }
        self.request_repaint();
    }

    pub fn profile_dir() -> PathBuf {
        crate::app_dirs::data_dir().join("browser-profile")
    }

    pub fn webview_profile_dir() -> PathBuf {
        crate::app_dirs::data_dir().join("webview-profile")
    }

    pub fn screenshots_dir() -> PathBuf {
        crate::app_dirs::data_dir().join("browser-screenshots")
    }

    /// Cleanly stop the managed browser process and/or native WebViews (called on exit or reset).
    pub fn shutdown(&self) {
        self.webview.send_shutdown();
        if let Ok(rt) = crate::runtime::runtime() {
            rt.block_on(async {
                let mut guard = self.engine.lock().await;
                if let Some(mut eng) = guard.take() {
                    if let Some(sess) = eng.session.take() {
                        sess.close().await;
                    }
                    if let Some(mut child) = eng.child.take() {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
            });
        }
        let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
        ui.running = false;
        ui.starting = false;
        ui.binary_name = None;
        ui.tabs.clear();
        ui.active_tab_id = None;
        ui.frame = None;
        ui.url.clear();
        ui.title.clear();
        ui.can_go_back = false;
        ui.can_go_forward = false;
        ui.console_logs.clear();
        ui.network_errors.clear();
        ui.error_count = 0;
        self.request_repaint();
    }

    /// Stop the browser and wipe its isolated profile directory (cookies, storage, cache).
    pub fn reset_profile(&self) -> Result<(), String> {
        self.webview.send_reset_profile();
        self.shutdown();
        let dir = Self::profile_dir();
        if dir.exists() {
            std::fs::remove_dir_all(&dir)
                .map_err(|e| format!("failed to remove browser profile: {e}"))?;
        }
        if !self.webview.is_attached() {
            let wv_dir = Self::webview_profile_dir();
            if wv_dir.exists() {
                let _ = std::fs::remove_dir_all(&wv_dir);
            }
        }
        Ok(())
    }

    /// Spawn a background task from the UI thread without blocking `egui`.
    pub fn spawn_ui_action<F, Fut>(&self, work: F)
    where
        F: FnOnce(Arc<Self>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let mgr = Self::shared();
        if let Ok(rt) = crate::runtime::runtime() {
            rt.spawn(async move {
                if let Err(e) = work(Arc::clone(&mgr)).await {
                    let mut ui = mgr.ui.lock().unwrap_or_else(|e| e.into_inner());
                    ui.last_error = Some(e);
                    mgr.request_repaint();
                }
            });
        }
    }

    /// Request an asynchronous live-frame refresh (coalesced so at most one is in flight).
    pub fn request_frame_refresh(&self) {
        if self.use_native_webview() {
            return;
        }
        if self
            .refresh_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let mgr = Self::shared();
        if let Ok(rt) = crate::runtime::runtime() {
            rt.spawn(async move {
                let mut guard = mgr.engine.lock().await;
                if let Some(eng) = guard.as_mut() {
                    let _ = mgr.sync_ui_from_engine(eng, true).await;
                }
                mgr.refresh_in_flight.store(false, Ordering::Release);
            });
        } else {
            self.refresh_in_flight.store(false, Ordering::Release);
        }
    }

    async fn ensure_engine<'a>(
        &self,
        guard: &'a mut Option<ManagedEngine>,
    ) -> Result<&'a mut ManagedEngine, String> {
        let needs_restart = match guard.as_mut() {
            None => true,
            Some(eng) => {
                let exited = eng
                    .child
                    .as_mut()
                    .and_then(|c| c.try_wait().ok())
                    .flatten()
                    .is_some();
                let dead = eng.session.as_ref().is_none_or(|s| !s.is_alive());
                exited || dead
            }
        };

        if needs_restart {
            if let Some(mut old) = guard.take() {
                if let Some(s) = old.session.take() {
                    s.close().await;
                }
                if let Some(mut c) = old.child.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }

            {
                let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
                ui.starting = true;
                ui.last_error = None;
            }
            self.request_repaint();

            let custom = self
                .custom_binary_path
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let binary = discovery::discover_browser(&custom).ok_or_else(|| {
                let msg = "No Chromium-based browser found (Chrome, Brave, Edge, Chromium, or Arc). Install one or set a custom browser path in Settings → Tools.".to_string();
                let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
                ui.starting = false;
                ui.last_error = Some(msg.clone());
                self.request_repaint();
                msg
            })?;

            let (vp_w, vp_h) = {
                let ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
                (
                    ui.viewport_w.clamp(320, 2560),
                    ui.viewport_h.clamp(240, 1600),
                )
            };
            let profile = Self::profile_dir();
            let launched = tokio::task::spawn_blocking(move || {
                discovery::launch_headless(&binary, &profile, vp_w, vp_h)
            })
            .await
            .map_err(|e| format!("browser launch task panicked: {e}"))?
            .inspect_err(|e| {
                let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
                ui.starting = false;
                ui.last_error = Some(e.clone());
                self.request_repaint();
            })?;

            let mut eng = ManagedEngine {
                child: Some(launched.child),
                _profile_guard: Some(launched.profile_guard),
                port: launched.port,
                binary_name: launched.binary_name.clone(),
                active_tab_id: None,
                session: None,
                viewport_w: vp_w,
                viewport_h: vp_h,
            };

            self.attach_initial_tab(&mut eng).await.inspect_err(|e| {
                let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
                ui.starting = false;
                ui.last_error = Some(e.clone());
                self.request_repaint();
            })?;

            {
                let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
                ui.running = true;
                ui.starting = false;
                ui.binary_name = Some(eng.binary_name.clone());
                ui.last_error = None;
            }
            self.request_repaint();

            *guard = Some(eng);
        }

        Ok(guard.as_mut().expect("engine initialized"))
    }

    async fn attach_initial_tab(&self, eng: &mut ManagedEngine) -> Result<(), String> {
        let mut tabs = fetch_cdp_tabs(eng.port).await?;
        if tabs.is_empty() {
            let created = open_cdp_tab(eng.port, "about:blank").await?;
            tabs.push(created);
        }
        let first = tabs.remove(0);
        self.connect_to_tab(eng, &first.id, &first.ws_url).await
    }

    async fn connect_to_tab(
        &self,
        eng: &mut ManagedEngine,
        tab_id: &str,
        ws_url: &str,
    ) -> Result<(), String> {
        if let Some(old) = eng.session.take() {
            old.close().await;
        }
        let session = cdp::CdpSession::connect(ws_url).await?;
        let _ = session
            .send(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": eng.viewport_w,
                    "height": eng.viewport_h,
                    "deviceScaleFactor": 1,
                    "mobile": false,
                }),
            )
            .await;
        if self.has_ui() {
            let gen_id = self.stream_gen.fetch_add(1, Ordering::AcqRel) + 1;
            Self::spawn_frame_pump(session.frames(), gen_id);
            if let Err(e) = session
                .start_screencast(eng.viewport_w, eng.viewport_h)
                .await
            {
                // Not fatal: the periodic refresh falls back to screenshots.
                log::warn!("browser: screencast unavailable, using screenshots: {e}");
            }
        }
        eng.active_tab_id = Some(tab_id.to_string());
        eng.session = Some(session);
        Ok(())
    }

    /// Decode screencast frames off the async workers and publish the newest one to the panel.
    fn spawn_frame_pump(mut rx: cdp::FrameRx, gen_id: u64) {
        let mgr = Self::shared();
        tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                if mgr.stream_gen.load(Ordering::Acquire) != gen_id {
                    break;
                }
                let Some(bytes) = rx.borrow_and_update().clone() else {
                    continue;
                };
                let decoded = tokio::task::spawn_blocking(move || decode_frame(&bytes))
                    .await
                    .ok()
                    .flatten();
                if let Some(frame) = decoded
                    && mgr.stream_gen.load(Ordering::Acquire) == gen_id
                {
                    let mut ui = mgr.ui.lock().unwrap_or_else(|e| e.into_inner());
                    ui.frame = Some(Arc::new(frame));
                    ui.frame_seq = mgr.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    drop(ui);
                    mgr.request_repaint();
                }
            }
        });
    }

    /// After forwarding user input: with a live screencast the picture updates by itself, so
    /// only refresh the URL/title/tabs in the background and return at once. Without one, wait
    /// briefly and capture a frame as before.
    async fn after_user_input(
        &self,
        mut guard: tokio::sync::MutexGuard<'_, Option<ManagedEngine>>,
        settle: Duration,
    ) -> Result<(), String> {
        let Some(eng) = guard.as_mut() else {
            return Ok(());
        };
        if eng.session.as_ref().is_some_and(|s| s.streaming()) {
            drop(guard);
            self.request_frame_refresh();
            return Ok(());
        }
        tokio::time::sleep(settle).await;
        self.sync_ui_from_engine(eng, true).await
    }

    async fn sync_ui_from_engine(
        &self,
        eng: &mut ManagedEngine,
        capture_frame: bool,
    ) -> Result<(), String> {
        if !self.has_ui() {
            return Ok(());
        }
        let tabs_raw = fetch_cdp_tabs(eng.port).await.unwrap_or_default();
        let active_id = eng.active_tab_id.clone();
        let tabs: Vec<TabInfo> = tabs_raw
            .iter()
            .map(|t| TabInfo {
                id: t.id.clone(),
                title: if t.title.is_empty() {
                    t.url.clone()
                } else {
                    t.title.clone()
                },
                url: t.url.clone(),
                active: active_id.as_deref() == Some(t.id.as_str()),
            })
            .collect();

        let (mut url, mut title, mut can_back, mut can_fwd) =
            (String::new(), String::new(), false, false);
        let mut decoded_frame: Option<Arc<FrameImage>> = None;

        if let Some(sess) = eng.session.as_ref() {
            if let Ok(hist) = sess.send("Page.getNavigationHistory", json!({})).await {
                let idx = hist["currentIndex"].as_i64().unwrap_or(0);
                if let Some(entries) = hist["entries"].as_array() {
                    can_back = idx > 0;
                    can_fwd = (idx + 1) < (entries.len() as i64);
                    if let Some(cur) = entries.get(idx.max(0) as usize) {
                        url = cur["url"].as_str().unwrap_or("").to_string();
                        title = cur["title"].as_str().unwrap_or("").to_string();
                    }
                }
            }
            if url.is_empty()
                && let Some(last) = sess.last_url()
            {
                url = last;
            }
            let (c, n) = sess.console_and_network(false);
            let ec = sess.error_count();
            if capture_frame
                && !sess.streaming()
                && let Ok(shot) = sess
                    .send_with_timeout(
                        "Page.captureScreenshot",
                        json!({"format": "jpeg", "quality": 80}),
                        Duration::from_secs(8),
                    )
                    .await
                && let Some(b64) = shot["data"].as_str()
                && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
                && let Ok(img) = image::load_from_memory(&bytes)
            {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                decoded_frame = Some(Arc::new(FrameImage {
                    width: w as usize,
                    height: h as usize,
                    rgba: rgba.into_raw(),
                }));
            }
            let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
            ui.running = true;
            ui.starting = false;
            ui.binary_name = Some(eng.binary_name.clone());
            ui.tabs = tabs;
            ui.active_tab_id = active_id;
            if !url.is_empty() {
                ui.url = url;
            }
            ui.title = title;
            ui.can_go_back = can_back;
            ui.can_go_forward = can_fwd;
            ui.console_logs = c;
            ui.network_errors = n;
            ui.error_count = ec;
            ui.viewport_w = eng.viewport_w;
            ui.viewport_h = eng.viewport_h;
            if let Some(frame) = decoded_frame {
                ui.frame = Some(frame);
                ui.frame_seq = self.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
            }
            self.request_repaint();
            return Ok(());
        }

        Ok(())
    }

    pub async fn start(&self) -> Result<String, String> {
        if self.use_native_webview() {
            let name = self.webview.ensure_started().await?;
            return Ok(format!("Browser ready ({name})"));
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let name = eng.binary_name.clone();
        self.sync_ui_from_engine(eng, true).await?;
        Ok(format!("Browser ready ({name})"))
    }

    pub async fn navigate(&self, raw_url: &str) -> Result<String, String> {
        let url = discovery::sanitize_url(raw_url)?;
        if self.use_native_webview() {
            self.webview.navigate(&url).await?;
            return self.native_snapshot().await;
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;

        // Errors belong to the page that raised them; without this the new page's snapshot
        // reports every error from earlier pages too.
        let _ = sess.console_and_network(true);
        let nav = sess
            .send_with_timeout(
                "Page.navigate",
                json!({"url": url}),
                Duration::from_secs(25),
            )
            .await?;
        if let Some(err_text) = nav.get("errorText").and_then(Value::as_str)
            && !err_text.is_empty()
        {
            self.sync_ui_from_engine(eng, true).await?;
            return Err(format!("navigation failed for `{url}`: {err_text}"));
        }
        wait_for_ready_state(sess, Duration::from_secs(10)).await;
        let snap = build_page_snapshot(sess).await?;
        self.sync_ui_from_engine(eng, true).await?;
        Ok(snap)
    }

    pub async fn history_step(&self, delta: i64) -> Result<String, String> {
        if self.use_native_webview() {
            self.webview.history_step(delta).await?;
            return self.native_snapshot().await;
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;
        let hist = sess.send("Page.getNavigationHistory", json!({})).await?;
        let cur = hist["currentIndex"].as_i64().unwrap_or(0);
        let entries = hist["entries"]
            .as_array()
            .ok_or_else(|| "missing navigation history".to_string())?;
        let target_idx = cur + delta;
        if target_idx < 0 || (target_idx as usize) >= entries.len() {
            return Err(if delta < 0 {
                "already at the beginning of tab history".to_string()
            } else {
                "already at the end of tab history".to_string()
            });
        }
        let entry_id = entries[target_idx as usize]["id"]
            .as_i64()
            .ok_or_else(|| "invalid history entry".to_string())?;
        sess.send("Page.navigateToHistoryEntry", json!({"entryId": entry_id}))
            .await?;
        wait_for_ready_state(sess, Duration::from_secs(6)).await;
        let snap = build_page_snapshot(sess).await?;
        self.sync_ui_from_engine(eng, true).await?;
        Ok(snap)
    }

    pub async fn reload(&self) -> Result<String, String> {
        if self.use_native_webview() {
            self.webview.reload().await?;
            return self.native_snapshot().await;
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;
        sess.send("Page.reload", json!({})).await?;
        wait_for_ready_state(sess, Duration::from_secs(8)).await;
        let snap = build_page_snapshot(sess).await?;
        self.sync_ui_from_engine(eng, true).await?;
        Ok(snap)
    }

    pub async fn snapshot(&self) -> Result<String, String> {
        if self.use_native_webview() {
            return self.native_snapshot().await;
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;
        let snap = build_page_snapshot(sess).await?;
        self.sync_ui_from_engine(eng, true).await?;
        Ok(snap)
    }

    pub async fn click(
        &self,
        element_ref: Option<&str>,
        selector: Option<&str>,
        coords: Option<(f64, f64)>,
        button: &str,
        double_click: bool,
    ) -> Result<String, String> {
        if self.use_native_webview() {
            let css = if coords.is_some() && element_ref.is_none() && selector.is_none() {
                None
            } else {
                Some(resolve_target_selector(element_ref, selector)?)
            };
            let js = webview::build_click_js(css.as_deref(), coords, button, double_click)?;
            let val = self.webview.eval_raw(&js, Duration::from_secs(12)).await?;
            if let Some(err) = val.get("error").and_then(Value::as_str) {
                return Err(err.to_string());
            }
            let x = val["x"].as_f64().unwrap_or(0.0);
            let y = val["y"].as_f64().unwrap_or(0.0);
            let label = val["label"].as_str().unwrap_or("element").to_string();
            tokio::time::sleep(Duration::from_millis(250)).await;
            let snap = self.native_snapshot().await?;
            return Ok(format!("Clicked {label} at ({x:.0}, {y:.0})\n\n{snap}"));
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;

        let (x, y, label) = if let Some((cx, cy)) = coords {
            (cx, cy, format!("({cx:.0}, {cy:.0})"))
        } else {
            let css = resolve_target_selector(element_ref, selector)?;
            resolve_element_center(sess, &css).await?
        };

        let cdp_btn = match button {
            "right" => "right",
            "middle" => "middle",
            _ => "left",
        };
        let clicks = if double_click { 2 } else { 1 };
        dispatch_mouse_click(sess, x, y, cdp_btn, clicks).await?;
        tokio::time::sleep(Duration::from_millis(250)).await;
        wait_for_ready_state(sess, Duration::from_secs(4)).await;
        let snap = build_page_snapshot(sess).await?;
        self.sync_ui_from_engine(eng, true).await?;
        Ok(format!("Clicked {label} at ({x:.0}, {y:.0})\n\n{snap}"))
    }

    pub async fn type_text(
        &self,
        element_ref: Option<&str>,
        selector: Option<&str>,
        text: &str,
        clear: bool,
        submit: bool,
    ) -> Result<String, String> {
        if self.use_native_webview() {
            let css = if element_ref.is_some() || selector.is_some() {
                Some(resolve_target_selector(element_ref, selector)?)
            } else {
                None
            };
            let js = webview::build_type_js(css.as_deref(), text, clear, submit)?;
            let val = self.webview.eval_raw(&js, Duration::from_secs(12)).await?;
            if let Some(err) = val.get("error").and_then(Value::as_str) {
                return Err(err.to_string());
            }
            tokio::time::sleep(Duration::from_millis(if submit { 350 } else { 140 })).await;
            let snap = self.native_snapshot().await?;
            return Ok(format!(
                "Typed {} chars{}\n\n{snap}",
                text.chars().count(),
                if submit { " and pressed Enter" } else { "" }
            ));
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;

        if element_ref.is_some() || selector.is_some() {
            let css = resolve_target_selector(element_ref, selector)?;
            let (x, y, _) = resolve_element_center(sess, &css).await?;
            dispatch_mouse_click(sess, x, y, "left", 1).await?;
            focus_selector(sess, &css).await?;
        }

        if clear {
            clear_focused_input(sess).await?;
        }

        if !text.is_empty() {
            sess.send("Input.insertText", json!({"text": text})).await?;
        }
        if submit {
            dispatch_named_key(sess, "Enter").await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
            wait_for_ready_state(sess, Duration::from_secs(5)).await;
        } else {
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        let snap = build_page_snapshot(sess).await?;
        self.sync_ui_from_engine(eng, true).await?;
        Ok(format!(
            "Typed {} chars{}\n\n{snap}",
            text.chars().count(),
            if submit { " and pressed Enter" } else { "" }
        ))
    }

    pub async fn press_key(&self, key: &str) -> Result<String, String> {
        if self.use_native_webview() {
            let js = webview::build_press_key_js(key)?;
            let _ = self.webview.eval_raw(&js, Duration::from_secs(10)).await?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let snap = self.native_snapshot().await?;
            return Ok(format!("Pressed `{key}`\n\n{snap}"));
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;
        dispatch_named_key(sess, key).await?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let snap = build_page_snapshot(sess).await?;
        self.sync_ui_from_engine(eng, true).await?;
        Ok(format!("Pressed `{key}`\n\n{snap}"))
    }

    pub async fn scroll(&self, direction: &str, amount: f64) -> Result<String, String> {
        if self.use_native_webview() {
            let js = webview::build_scroll_js(direction, amount);
            let _ = self.webview.eval_raw(&js, Duration::from_secs(10)).await?;
            tokio::time::sleep(Duration::from_millis(180)).await;
            return self.native_snapshot().await;
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;

        match direction {
            "top" => {
                let _ = eval_raw(sess, "window.scrollTo({top: 0, behavior: 'instant'})").await?;
            }
            "bottom" => {
                let _ = eval_raw(
                    sess,
                    "window.scrollTo({top: document.documentElement.scrollHeight, behavior: 'instant'})",
                )
                .await?;
            }
            other => {
                let (dx, dy) = match other {
                    "up" => (0.0, -amount.abs()),
                    "left" => (-amount.abs(), 0.0),
                    "right" => (amount.abs(), 0.0),
                    _ => (0.0, amount.abs()),
                };
                let cx = (eng.viewport_w as f64) / 2.0;
                let cy = (eng.viewport_h as f64) / 2.0;
                sess.send(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseWheel",
                        "x": cx,
                        "y": cy,
                        "deltaX": dx,
                        "deltaY": dy,
                    }),
                )
                .await?;
            }
        }
        tokio::time::sleep(Duration::from_millis(180)).await;
        let snap = build_page_snapshot(sess).await?;
        self.sync_ui_from_engine(eng, true).await?;
        Ok(snap)
    }

    pub async fn eval_js(&self, expression: &str) -> Result<String, String> {
        if self.use_native_webview() {
            let val = self
                .webview
                .eval_raw(expression, Duration::from_secs(15))
                .await?;
            return match val {
                Value::String(s) => Ok(s),
                other => serde_json::to_string_pretty(&other).map_err(|e| e.to_string()),
            };
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;
        let val = eval_raw(sess, expression).await?;
        self.sync_ui_from_engine(eng, true).await?;
        match val {
            Value::String(s) => Ok(s),
            other => serde_json::to_string_pretty(&other).map_err(|e| e.to_string()),
        }
    }

    pub async fn screenshot(&self, full_page: bool) -> Result<String, String> {
        if self.use_native_webview() {
            let bytes = self.webview.screenshot_png().await?;
            let (vp_w, vp_h) = {
                let ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
                (ui.viewport_w, ui.viewport_h)
            };
            return save_screenshot_png(&bytes, false, vp_w, vp_h);
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;

        let shot = sess
            .send_with_timeout(
                "Page.captureScreenshot",
                json!({
                    "format": "png",
                    "captureBeyondViewport": full_page,
                }),
                Duration::from_secs(20),
            )
            .await?;
        let b64 = shot["data"]
            .as_str()
            .ok_or_else(|| "browser returned empty screenshot".to_string())?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| format!("invalid base64 screenshot: {e}"))?;

        let out = save_screenshot_png(&bytes, full_page, eng.viewport_w, eng.viewport_h)?;
        self.sync_ui_from_engine(eng, true).await?;
        Ok(out)
    }

    pub async fn tabs_action(
        &self,
        action: &str,
        url: Option<&str>,
        tab_id: Option<&str>,
    ) -> Result<String, String> {
        if self.use_native_webview() {
            return match self.webview.tabs_action(action, url, tab_id).await? {
                webview::TabsCommandResult::Opened { id, url } => {
                    Ok(format!("Opened tab {id} ({url})"))
                }
                webview::TabsCommandResult::Switched { id } => {
                    let snap = self.native_snapshot().await.unwrap_or_default();
                    if snap.is_empty() {
                        Ok(format!("Switched to tab {id}"))
                    } else {
                        Ok(format!("Switched to tab {id}\n\n{snap}"))
                    }
                }
                webview::TabsCommandResult::Closed { id, .. } => Ok(format!("Closed tab {id}")),
                webview::TabsCommandResult::Listed(tabs) => {
                    if tabs.is_empty() {
                        return Ok("No open tabs.".to_string());
                    }
                    let mut out = String::new();
                    for (i, t) in tabs.iter().enumerate() {
                        let marker = if t.active { "*" } else { " " };
                        out.push_str(&format!(
                            "{marker} [{}] {} — {} (id: {})\n",
                            i + 1,
                            if t.title.is_empty() {
                                "(untitled)"
                            } else {
                                &t.title
                            },
                            t.url,
                            t.id
                        ));
                    }
                    Ok(out.trim_end().to_string())
                }
            };
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;

        match action {
            "open" | "new" => {
                let target_url = match url {
                    Some(u) if !u.trim().is_empty() => discovery::sanitize_url(u)?,
                    _ => "about:blank".to_string(),
                };
                let created = open_cdp_tab(eng.port, &target_url).await?;
                self.connect_to_tab(eng, &created.id, &created.ws_url)
                    .await?;
                if target_url != "about:blank"
                    && let Some(sess) = eng.session.as_ref()
                {
                    wait_for_ready_state(sess, Duration::from_secs(8)).await;
                }
                self.sync_ui_from_engine(eng, true).await?;
                Ok(format!("Opened tab {} ({target_url})", created.id))
            }
            "switch" | "activate" => {
                let wanted = tab_id
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| "missing `tab_id` for switch action".to_string())?;
                let tabs = fetch_cdp_tabs(eng.port).await?;
                let found = tabs
                    .into_iter()
                    .find(|t| t.id == wanted)
                    .ok_or_else(|| format!("tab `{wanted}` not found"))?;
                let _ = activate_cdp_tab(eng.port, &found.id).await;
                self.connect_to_tab(eng, &found.id, &found.ws_url).await?;
                self.sync_ui_from_engine(eng, true).await?;
                Ok(format!("Switched to tab {} ({})", found.id, found.url))
            }
            "close" => {
                let target = tab_id
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .or_else(|| eng.active_tab_id.clone())
                    .ok_or_else(|| "no tab to close".to_string())?;
                let closing_active = eng.active_tab_id.as_deref() == Some(target.as_str());
                if closing_active && let Some(sess) = eng.session.take() {
                    sess.close().await;
                    eng.active_tab_id = None;
                }
                let _ = close_cdp_tab(eng.port, &target).await;
                let remaining = fetch_cdp_tabs(eng.port).await.unwrap_or_default();
                if eng.session.is_none() {
                    if let Some(next) = remaining.first() {
                        self.connect_to_tab(eng, &next.id, &next.ws_url).await?;
                    } else {
                        let created = open_cdp_tab(eng.port, "about:blank").await?;
                        self.connect_to_tab(eng, &created.id, &created.ws_url)
                            .await?;
                    }
                }
                self.sync_ui_from_engine(eng, true).await?;
                Ok(format!("Closed tab {target}"))
            }
            _ => {
                self.sync_ui_from_engine(eng, false).await?;
                let tabs = fetch_cdp_tabs(eng.port).await?;
                if tabs.is_empty() {
                    return Ok("No open tabs.".to_string());
                }
                let active_id = eng.active_tab_id.as_deref();
                let mut out = String::new();
                for (i, t) in tabs.iter().enumerate() {
                    let marker = if active_id == Some(t.id.as_str()) {
                        "*"
                    } else {
                        " "
                    };
                    out.push_str(&format!(
                        "{marker} [{}] {} — {} (id: {})\n",
                        i + 1,
                        if t.title.is_empty() {
                            "(untitled)"
                        } else {
                            &t.title
                        },
                        t.url,
                        t.id
                    ));
                }
                Ok(out.trim_end().to_string())
            }
        }
    }

    pub async fn console_logs(&self, clear: bool) -> Result<String, String> {
        if self.use_native_webview() {
            let (logs, net_errs) = self.webview.console_and_network(clear);
            if clear {
                let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
                ui.console_logs.clear();
                ui.network_errors.clear();
                ui.error_count = 0;
                drop(ui);
                self.request_repaint();
            }
            return Ok(format_console_logs(&logs, &net_errs));
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;
        let (logs, net_errs) = sess.console_and_network(clear);
        self.sync_ui_from_engine(eng, false).await?;
        Ok(format_console_logs(&logs, &net_errs))
    }

    async fn native_snapshot(&self) -> Result<String, String> {
        let js = build_snapshot_js();
        let val = self.webview.eval_raw(&js, Duration::from_secs(12)).await?;
        let err_count = self.webview.error_count();
        Ok(format_page_snapshot(&val, err_count))
    }

    pub async fn wait_for(
        &self,
        selector: Option<&str>,
        text: Option<&str>,
        timeout_ms: u64,
    ) -> Result<String, String> {
        let timeout = Duration::from_millis(timeout_ms.clamp(100, 30_000));
        if self.use_native_webview() {
            if selector.is_none() && text.is_none() {
                tokio::time::sleep(timeout.min(Duration::from_secs(10))).await;
                return self.native_snapshot().await;
            }
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                let matched = if let Some(sel) = selector {
                    let sel_json =
                        serde_json::to_string(sel).unwrap_or_else(|_| "\"\"".to_string());
                    let js = format!(
                        "(() => {{ {DEEP_DOM_HELPER_JS} return Boolean(__oxiQueryDeep({sel_json})); }})()"
                    );
                    self.webview
                        .eval_raw(&js, Duration::from_secs(3))
                        .await
                        .ok()
                        .and_then(|v| v.as_bool())
                        == Some(true)
                } else if let Some(needle) = text {
                    let needle_json =
                        serde_json::to_string(needle).unwrap_or_else(|_| "\"\"".to_string());
                    let js = format!(
                        "(() => {{ {DEEP_DOM_HELPER_JS} return __oxiTextDeep().includes({needle_json}); }})()"
                    );
                    self.webview
                        .eval_raw(&js, Duration::from_secs(3))
                        .await
                        .ok()
                        .and_then(|v| v.as_bool())
                        == Some(true)
                } else {
                    true
                };
                if matched {
                    return self.native_snapshot().await;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            return Err(format!(
                "timed out after {}ms waiting for {}",
                timeout.as_millis(),
                selector
                    .map(|s| format!("selector `{s}`"))
                    .or_else(|| text.map(|t| format!("text `{t}`")))
                    .unwrap_or_else(|| "condition".to_string())
            ));
        }
        let mut guard = self.engine.lock().await;
        let eng = self.ensure_engine(&mut guard).await?;
        let sess = eng
            .session
            .as_ref()
            .ok_or_else(|| "no active browser tab".to_string())?;

        if selector.is_none() && text.is_none() {
            tokio::time::sleep(timeout.min(Duration::from_secs(10))).await;
            let snap = build_page_snapshot(sess).await?;
            self.sync_ui_from_engine(eng, true).await?;
            return Ok(snap);
        }

        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let matched = if let Some(sel) = selector {
                let sel_json = serde_json::to_string(sel).unwrap_or_else(|_| "\"\"".to_string());
                let js = format!(
                    "(() => {{ {DEEP_DOM_HELPER_JS} return Boolean(__oxiQueryDeep({sel_json})); }})()"
                );
                eval_raw(sess, &js).await.ok().and_then(|v| v.as_bool()) == Some(true)
            } else if let Some(needle) = text {
                let needle_json =
                    serde_json::to_string(needle).unwrap_or_else(|_| "\"\"".to_string());
                let js = format!(
                    "(() => {{ {DEEP_DOM_HELPER_JS} return __oxiTextDeep().includes({needle_json}); }})()"
                );
                eval_raw(sess, &js).await.ok().and_then(|v| v.as_bool()) == Some(true)
            } else {
                true
            };
            if matched {
                let snap = build_page_snapshot(sess).await?;
                self.sync_ui_from_engine(eng, true).await?;
                return Ok(snap);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        self.sync_ui_from_engine(eng, true).await?;
        Err(format!(
            "timed out after {}ms waiting for {}",
            timeout.as_millis(),
            selector
                .map(|s| format!("selector `{s}`"))
                .or_else(|| text.map(|t| format!("text `{t}`")))
                .unwrap_or_else(|| "condition".to_string())
        ))
    }

    pub async fn resize_viewport(&self, width: u32, height: u32) -> Result<(), String> {
        let w = width.clamp(360, 2560);
        let h = height.clamp(240, 1600);
        {
            let mut ui = self.ui.lock().unwrap_or_else(|e| e.into_inner());
            ui.viewport_w = w;
            ui.viewport_h = h;
        }
        let mut guard = self.engine.lock().await;
        if let Some(eng) = guard.as_mut()
            && (eng.viewport_w != w || eng.viewport_h != h)
        {
            eng.viewport_w = w;
            eng.viewport_h = h;
            if let Some(sess) = eng.session.as_ref() {
                let _ = sess
                    .send(
                        "Emulation.setDeviceMetricsOverride",
                        json!({
                            "width": w,
                            "height": h,
                            "deviceScaleFactor": 1,
                            "mobile": false,
                        }),
                    )
                    .await;
                if self.has_ui() {
                    let _ = sess.start_screencast(w, h).await;
                }
            }
            let _ = self.sync_ui_from_engine(eng, true).await;
        }
        Ok(())
    }

    /// Forward a direct user click from Oxi's Browser panel viewport.
    pub async fn user_click(
        &self,
        x: f64,
        y: f64,
        button: &str,
        clicks: u32,
    ) -> Result<(), String> {
        let guard = self.engine.lock().await;
        let Some(eng) = guard.as_ref() else {
            return Ok(());
        };
        if let Some(sess) = eng.session.as_ref() {
            dispatch_mouse_click(sess, x, y, button, clicks).await?;
        }
        self.after_user_input(guard, Duration::from_millis(120))
            .await
    }

    /// Forward a direct user mouse wheel event from Oxi's Browser panel viewport.
    pub async fn user_wheel(&self, x: f64, y: f64, dx: f64, dy: f64) -> Result<(), String> {
        let guard = self.engine.lock().await;
        let Some(eng) = guard.as_ref() else {
            return Ok(());
        };
        if let Some(sess) = eng.session.as_ref() {
            let _ = sess
                .send(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseWheel",
                        "x": x,
                        "y": y,
                        "deltaX": dx,
                        "deltaY": dy,
                    }),
                )
                .await;
        }
        self.after_user_input(guard, Duration::from_millis(80))
            .await
    }

    /// Forward direct text typing from Oxi's Browser panel viewport.
    pub async fn user_insert_text(&self, text: &str) -> Result<(), String> {
        let guard = self.engine.lock().await;
        let Some(eng) = guard.as_ref() else {
            return Ok(());
        };
        if let Some(sess) = eng.session.as_ref() {
            let _ = sess.send("Input.insertText", json!({"text": text})).await;
        }
        self.after_user_input(guard, Duration::from_millis(60))
            .await
    }

    /// Forward a direct special key from Oxi's Browser panel viewport.
    pub async fn user_press_key(&self, key: &str) -> Result<(), String> {
        let guard = self.engine.lock().await;
        let Some(eng) = guard.as_ref() else {
            return Ok(());
        };
        if let Some(sess) = eng.session.as_ref() {
            let _ = dispatch_named_key(sess, key).await;
        }
        self.after_user_input(guard, Duration::from_millis(80))
            .await
    }
}

fn decode_frame(bytes: &[u8]) -> Option<FrameImage> {
    let rgba = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(FrameImage {
        width: w as usize,
        height: h as usize,
        rgba: rgba.into_raw(),
    })
}

#[derive(Debug, Clone)]
struct CdpTabTarget {
    id: String,
    title: String,
    url: String,
    ws_url: String,
}

async fn fetch_cdp_tabs(port: u16) -> Result<Vec<CdpTabTarget>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(format!("http://127.0.0.1:{port}/json/list"))
        .send()
        .await
        .map_err(|e| format!("failed listing CDP tabs: {e}"))?;
    let list: Value = resp
        .json()
        .await
        .map_err(|e| format!("invalid CDP tab list JSON: {e}"))?;
    let mut tabs = Vec::new();
    if let Some(arr) = list.as_array() {
        for item in arr {
            if item["type"].as_str() != Some("page") {
                continue;
            }
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            let Some(ws_url) = item["webSocketDebuggerUrl"].as_str() else {
                continue;
            };
            tabs.push(CdpTabTarget {
                id: id.to_string(),
                title: item["title"].as_str().unwrap_or("").to_string(),
                url: item["url"].as_str().unwrap_or("").to_string(),
                ws_url: ws_url.to_string(),
            });
        }
    }
    Ok(tabs)
}

async fn open_cdp_tab(port: u16, url: &str) -> Result<CdpTabTarget, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let encoded: String = url::form_urlencoded::byte_serialize(url.as_bytes()).collect();
    let endpoint = format!("http://127.0.0.1:{port}/json/new?{encoded}");
    // Newer Chromium requires PUT for /json/new; fall back to GET for older builds.
    let resp = match client.put(&endpoint).send().await {
        Ok(r) if r.status().is_success() => r,
        _ => client
            .get(&endpoint)
            .send()
            .await
            .map_err(|e| format!("failed opening CDP tab: {e}"))?,
    };
    let item: Value = resp
        .json()
        .await
        .map_err(|e| format!("invalid CDP new-tab JSON: {e}"))?;
    let id = item["id"]
        .as_str()
        .ok_or_else(|| "new tab missing id".to_string())?;
    let ws_url = item["webSocketDebuggerUrl"]
        .as_str()
        .ok_or_else(|| "new tab missing webSocketDebuggerUrl".to_string())?;
    Ok(CdpTabTarget {
        id: id.to_string(),
        title: item["title"].as_str().unwrap_or("").to_string(),
        url: item["url"].as_str().unwrap_or(url).to_string(),
        ws_url: ws_url.to_string(),
    })
}

async fn activate_cdp_tab(port: u16, tab_id: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let _ = client
        .get(format!("http://127.0.0.1:{port}/json/activate/{tab_id}"))
        .send()
        .await;
    Ok(())
}

async fn close_cdp_tab(port: u16, tab_id: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let _ = client
        .get(format!("http://127.0.0.1:{port}/json/close/{tab_id}"))
        .send()
        .await;
    Ok(())
}

async fn eval_raw(sess: &cdp::CdpSession, expression: &str) -> Result<Value, String> {
    let res = sess
        .send(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "awaitPromise": true,
                "returnByValue": true,
            }),
        )
        .await?;
    if let Some(exc) = res.get("exceptionDetails") {
        let msg = exc
            .get("exception")
            .and_then(|e| e.get("description"))
            .and_then(Value::as_str)
            .or_else(|| exc.get("text").and_then(Value::as_str))
            .unwrap_or("JavaScript evaluation error");
        return Err(msg.to_string());
    }
    Ok(res["result"].get("value").cloned().unwrap_or(Value::Null))
}

async fn wait_for_ready_state(sess: &cdp::CdpSession, max_wait: Duration) {
    let deadline = Instant::now() + max_wait;
    while Instant::now() < deadline {
        if let Ok(Value::String(state)) = eval_raw(sess, "document.readyState").await
            && (state == "complete" || state == "interactive")
        {
            tokio::time::sleep(Duration::from_millis(120)).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn resolve_target_selector(
    element_ref: Option<&str>,
    selector: Option<&str>,
) -> Result<String, String> {
    if let Some(r) = element_ref.map(str::trim).filter(|s| !s.is_empty()) {
        let clean = r.trim_start_matches('[').trim_end_matches(']');
        if !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(format!("invalid element ref `{r}`"));
        }
        return Ok(format!(r#"[data-oxi-ref="{clean}"]"#));
    }
    if let Some(s) = selector.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(s.to_string());
    }
    Err(
        "provide `ref` (e.g. \"e3\" from browser_snapshot) or `selector` (CSS selector)"
            .to_string(),
    )
}

/// Shared JS helpers for traversing open Shadow DOM roots and same-origin iframes so
/// login/2FA widgets embedded in custom elements or frames stay discoverable and clickable.
pub(crate) const DEEP_DOM_HELPER_JS: &str = r#"
const __oxiCollectRoots = (rootDoc, out, crossOriginFrames) => {
  const stack = [{ root: rootDoc, doc: rootDoc }];
  const seen = new Set();
  while (stack.length > 0) {
    const item = stack.shift();
    if (!item || !item.root || seen.has(item.root)) continue;
    seen.add(item.root);
    out.push(item);
    let nodes = [];
    try { nodes = item.root.querySelectorAll('*'); } catch (_) {}
    for (const el of nodes) {
      if (el.shadowRoot) {
        stack.push({ root: el.shadowRoot, doc: item.doc });
      }
      if (el.tagName === 'IFRAME' || el.tagName === 'FRAME') {
        let childDoc = null;
        try { childDoc = el.contentDocument; } catch (_) {}
        if (childDoc) {
          stack.push({ root: childDoc, doc: childDoc });
        } else if (crossOriginFrames) {
          const src = el.getAttribute('src') || '(blank/sandboxed)';
          crossOriginFrames.push(String(src).slice(0, 120));
        }
      }
    }
  }
};
const __oxiFrameOffset = (el) => {
  let ox = 0, oy = 0;
  let win = el && el.ownerDocument && el.ownerDocument.defaultView;
  for (let i = 0; i < 12 && win && win !== window; i++) {
    let fe = null;
    try { fe = win.frameElement; } catch (_) { break; }
    if (!fe) break;
    const fr = fe.getBoundingClientRect();
    ox += fr.left + (fe.clientLeft || 0);
    oy += fr.top + (fe.clientTop || 0);
    win = fe.ownerDocument && fe.ownerDocument.defaultView;
  }
  return { x: ox, y: oy };
};
const __oxiQueryDeep = (sel) => {
  const roots = [];
  __oxiCollectRoots(document, roots, null);
  for (const entry of roots) {
    let el = null;
    try { el = entry.root.querySelector(sel); } catch (_) {}
    if (el) {
      const off = __oxiFrameOffset(el);
      return { el, offsetX: off.x, offsetY: off.y };
    }
  }
  return null;
};
const __oxiActiveElementDeep = () => {
  let el = document.activeElement;
  for (let i = 0; i < 12 && el; i++) {
    if (el.shadowRoot && el.shadowRoot.activeElement) {
      el = el.shadowRoot.activeElement;
      continue;
    }
    if (el.tagName === 'IFRAME' || el.tagName === 'FRAME') {
      try {
        const inner = el.contentDocument && el.contentDocument.activeElement;
        if (inner && inner !== el.contentDocument.body) {
          el = inner;
          continue;
        }
      } catch (_) {}
    }
    break;
  }
  return el;
};
const __oxiTextDeep = () => {
  const roots = [];
  __oxiCollectRoots(document, roots, null);
  const parts = [];
  const seenDocs = new Set();
  for (const entry of roots) {
    if (entry.doc && !seenDocs.has(entry.doc)) {
      seenDocs.add(entry.doc);
      const t = (entry.doc.body && entry.doc.body.innerText) || '';
      if (t.trim()) parts.push(t.trim());
    }
  }
  return parts.join('\n\n');
};
"#;

async fn resolve_element_center(
    sess: &cdp::CdpSession,
    css_selector: &str,
) -> Result<(f64, f64, String), String> {
    let sel_json = serde_json::to_string(css_selector).map_err(|e| e.to_string())?;
    let js = format!(
        r#"(() => {{
            {DEEP_DOM_HELPER_JS}
            const found = __oxiQueryDeep({sel_json});
            if (!found) return {{ error: "Element not found: " + {sel_json} }};
            const el = found.el;
            el.scrollIntoView({{ block: "center", inline: "center", behavior: "instant" }});
            const off = __oxiFrameOffset(el);
            const r = el.getBoundingClientRect();
            if (r.width === 0 && r.height === 0) return {{ error: "Element has zero size (hidden): " + {sel_json} }};
            const label = (el.getAttribute("aria-label") || el.innerText || el.value || el.tagName).trim().slice(0, 60);
            return {{ x: off.x + r.left + r.width / 2, y: off.y + r.top + r.height / 2, label }};
        }})()"#
    );
    let val = eval_raw(sess, &js).await?;
    if let Some(err) = val.get("error").and_then(Value::as_str) {
        return Err(err.to_string());
    }
    let x = val["x"]
        .as_f64()
        .ok_or_else(|| "failed to resolve element X coordinate".to_string())?;
    let y = val["y"]
        .as_f64()
        .ok_or_else(|| "failed to resolve element Y coordinate".to_string())?;
    let label = val["label"].as_str().unwrap_or(css_selector).to_string();
    Ok((x, y, label))
}

async fn focus_selector(sess: &cdp::CdpSession, css_selector: &str) -> Result<(), String> {
    let sel_json = serde_json::to_string(css_selector).map_err(|e| e.to_string())?;
    let js = format!(
        r#"(() => {{ {DEEP_DOM_HELPER_JS} const found = __oxiQueryDeep({sel_json}); if (found && found.el && found.el.focus) found.el.focus(); }})()"#
    );
    let _ = eval_raw(sess, &js).await;
    Ok(())
}

async fn clear_focused_input(sess: &cdp::CdpSession) -> Result<(), String> {
    let js = format!(
        r#"(() => {{
        {DEEP_DOM_HELPER_JS}
        const el = __oxiActiveElementDeep();
        if (!el) return;
        if (el.isContentEditable) {{
            el.textContent = '';
            el.dispatchEvent(new Event('input', {{ bubbles: true }}));
            return;
        }}
        if ('value' in el) {{
            const proto = el.tagName === 'TEXTAREA'
                ? HTMLTextAreaElement.prototype
                : HTMLInputElement.prototype;
            const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
            if (setter) setter.call(el, '');
            else el.value = '';
            el.dispatchEvent(new Event('input', {{ bubbles: true }}));
            el.dispatchEvent(new Event('change', {{ bubbles: true }}));
        }}
    }})()"#
    );
    let _ = eval_raw(sess, &js).await;
    Ok(())
}

async fn dispatch_mouse_click(
    sess: &cdp::CdpSession,
    x: f64,
    y: f64,
    button: &str,
    clicks: u32,
) -> Result<(), String> {
    sess.send(
        "Input.dispatchMouseEvent",
        json!({"type": "mouseMoved", "x": x, "y": y}),
    )
    .await?;
    for c in 1..=clicks.max(1) {
        sess.send(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mousePressed",
                "x": x,
                "y": y,
                "button": button,
                "clickCount": c,
            }),
        )
        .await?;
        sess.send(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseReleased",
                "x": x,
                "y": y,
                "button": button,
                "clickCount": c,
            }),
        )
        .await?;
    }
    Ok(())
}

async fn dispatch_named_key(sess: &cdp::CdpSession, raw_key: &str) -> Result<(), String> {
    let key = raw_key.trim();
    let (cdp_key, code, vk, text) = match key {
        "Enter" | "Return" => ("Enter", "Enter", 13, Some("\r")),
        "Escape" | "Esc" => ("Escape", "Escape", 27, None),
        "Tab" => ("Tab", "Tab", 9, None),
        "Backspace" => ("Backspace", "Backspace", 8, None),
        "Delete" => ("Delete", "Delete", 46, None),
        "ArrowUp" | "Up" => ("ArrowUp", "ArrowUp", 38, None),
        "ArrowDown" | "Down" => ("ArrowDown", "ArrowDown", 40, None),
        "ArrowLeft" | "Left" => ("ArrowLeft", "ArrowLeft", 37, None),
        "ArrowRight" | "Right" => ("ArrowRight", "ArrowRight", 39, None),
        "Home" => ("Home", "Home", 36, None),
        "End" => ("End", "End", 35, None),
        "PageUp" => ("PageUp", "PageUp", 33, None),
        "PageDown" => ("PageDown", "PageDown", 34, None),
        "Space" | " " => (" ", "Space", 32, Some(" ")),
        other => (other, other, 0, None),
    };

    let mut down = json!({
        "type": "keyDown",
        "key": cdp_key,
        "code": code,
        "windowsVirtualKeyCode": vk,
    });
    if let Some(t) = text {
        down["text"] = json!(t);
    }
    sess.send("Input.dispatchKeyEvent", down).await?;
    sess.send(
        "Input.dispatchKeyEvent",
        json!({
            "type": "keyUp",
            "key": cdp_key,
            "code": code,
            "windowsVirtualKeyCode": vk,
        }),
    )
    .await?;
    Ok(())
}

fn save_screenshot_png(
    bytes: &[u8],
    full_page: bool,
    fallback_w: u32,
    fallback_h: u32,
) -> Result<String, String> {
    let (w, h) = image::load_from_memory(bytes)
        .map(|img| (img.width(), img.height()))
        .unwrap_or((fallback_w, fallback_h));

    let dir = BrowserManager::screenshots_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("failed creating screenshot directory: {e}"))?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("browser-{ts}.png"));
    crate::fsutil::write_atomic(&path, bytes)
        .map_err(|e| format!("failed saving screenshot: {e}"))?;

    Ok(format!(
        "Saved {} screenshot ({w}x{h}) to: {}",
        if full_page { "full-page" } else { "viewport" },
        path.display()
    ))
}

fn format_console_logs(logs: &[ConsoleEntry], net_errs: &[NetworkError]) -> String {
    if logs.is_empty() && net_errs.is_empty() {
        return "No console messages or network errors recorded.".to_string();
    }
    let mut out = String::new();
    if !logs.is_empty() {
        out.push_str("## Console\n");
        for entry in logs {
            let loc = match (&entry.url, entry.line) {
                (Some(u), Some(l)) => format!(" ({u}:{l})"),
                (Some(u), None) => format!(" ({u})"),
                _ => String::new(),
            };
            out.push_str(&format!("[{}] {}{loc}\n", entry.level, entry.text));
        }
    }
    if !net_errs.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("## Network errors\n");
        for err in net_errs {
            let status = err.status.map(|s| format!("{s} ")).unwrap_or_default();
            out.push_str(&format!(
                "{} {} -> {}{}\n",
                err.method, err.url, status, err.reason
            ));
        }
    }
    out.trim_end().to_string()
}

fn build_snapshot_js() -> String {
    format!(
        r#"(() => {{
            {DEEP_DOM_HELPER_JS}
            const MAX_EL = {SNAPSHOT_MAX_ELEMENTS};
            const MAX_TEXT = {SNAPSHOT_MAX_TEXT_CHARS};
            const roots = [];
            const crossOriginFrames = [];
            __oxiCollectRoots(document, roots, crossOriginFrames);
            for (const entry of roots) {{
                try {{
                    entry.root.querySelectorAll('[data-oxi-ref]').forEach(el => el.removeAttribute('data-oxi-ref'));
                }} catch (_) {{}}
            }}

            const selector = [
                'a[href]', 'button', 'input', 'textarea', 'select', 'summary',
                '[role="button"]', '[role="link"]', '[role="textbox"]', '[role="searchbox"]',
                '[role="combobox"]', '[role="checkbox"]', '[role="radio"]', '[role="switch"]',
                '[role="tab"]', '[role="menuitem"]', '[contenteditable="true"]', '[onclick]'
            ].join(',');

            const items = [];
            const seen = new Set();
            let idx = 1;
            for (const entry of roots) {{
                if (items.length >= MAX_EL) break;
                let matches = [];
                try {{ matches = entry.root.querySelectorAll(selector); }} catch (_) {{}}
                const win = (entry.doc && entry.doc.defaultView) || window;
                const inSubframe = entry.doc && entry.doc !== document;
                const inShadow = typeof ShadowRoot !== 'undefined' && entry.root instanceof ShadowRoot;
                for (const el of matches) {{
                    if (items.length >= MAX_EL) break;
                    if (seen.has(el)) continue;
                    seen.add(el);
                    const style = win.getComputedStyle(el);
                    if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') continue;
                    const r = el.getBoundingClientRect();
                    if (r.width < 2 || r.height < 2) continue;

                    const ref = 'e' + (idx++);
                    el.setAttribute('data-oxi-ref', ref);

                    const tag = el.tagName.toLowerCase();
                    const role = el.getAttribute('role') || (tag === 'a' ? 'link' : tag === 'input' ? (el.type || 'input') : tag);
                    const label = (
                        el.getAttribute('aria-label') ||
                        el.getAttribute('placeholder') ||
                        el.getAttribute('title') ||
                        (el.labels && el.labels[0] && el.labels[0].innerText) ||
                        el.innerText ||
                        el.value ||
                        ''
                    ).replace(/\s+/g, ' ').trim().slice(0, 80);

                    let extra = '';
                    if (tag === 'input' || tag === 'textarea' || tag === 'select') {{
                        if (el.type === 'password') {{
                            extra = el.value ? ' value="***"' : '';
                        }} else if (el.type === 'checkbox' || el.type === 'radio') {{
                            extra = el.checked ? ' [checked]' : ' [unchecked]';
                        }} else if (el.value) {{
                            extra = ' value="' + String(el.value).slice(0, 60).replace(/"/g, '\\"') + '"';
                        }}
                    }} else if (tag === 'a' && el.getAttribute('href')) {{
                        extra = ' -> ' + el.getAttribute('href').slice(0, 80);
                    }}
                    if (el.disabled) extra += ' [disabled]';
                    if (inSubframe) extra += ' [iframe]';
                    if (inShadow) extra += ' [shadow]';

                    items.push(`[${{ref}}] ${{role}} "${{label}}"${{extra}}`);
                }}
            }}

            const bodyText = __oxiTextDeep()
                .replace(/\n{{3,}}/g, '\n\n')
                .trim()
                .slice(0, MAX_TEXT);

            return {{
                url: location.href,
                title: document.title || '',
                scrollY: Math.round(window.scrollY),
                scrollHeight: Math.round(document.documentElement ? document.documentElement.scrollHeight : 0),
                viewportHeight: window.innerHeight,
                elements: items,
                crossOriginFrames,
                text: bodyText,
            }};
        }})()"#
    )
}

fn format_page_snapshot(val: &Value, err_count: usize) -> String {
    let url = val["url"].as_str().unwrap_or("");
    let title = val["title"].as_str().unwrap_or("");
    let scroll_y = val["scrollY"].as_i64().unwrap_or(0);
    let scroll_h = val["scrollHeight"].as_i64().unwrap_or(0);
    let vp_h = val["viewportHeight"].as_i64().unwrap_or(0);

    let mut out =
        format!("URL: {url}\nTitle: {title}\nScroll: {scroll_y}/{scroll_h}px (viewport {vp_h}px)");
    if err_count > 0 {
        out.push_str(&format!(
            "\nErrors: {err_count} console/network error(s) — call `browser_console` to inspect"
        ));
    }

    if let Some(elems) = val["elements"].as_array()
        && !elems.is_empty()
    {
        out.push_str("\n\nInteractive elements:\n");
        for e in elems {
            if let Some(line) = e.as_str() {
                out.push_str(line);
                out.push('\n');
            }
        }
    }

    if let Some(frames) = val["crossOriginFrames"].as_array()
        && !frames.is_empty()
    {
        out.push_str("\nCross-origin iframes (not directly inspectable):\n");
        for f in frames {
            if let Some(src) = f.as_str() {
                out.push_str(&format!("- {src}\n"));
            }
        }
    }

    if let Some(text) = val["text"].as_str()
        && !text.is_empty()
    {
        out.push_str("\nVisible text:\n");
        out.push_str(text);
    }

    out
}

async fn build_page_snapshot(sess: &cdp::CdpSession) -> Result<String, String> {
    let js = build_snapshot_js();
    let val = eval_raw(sess, &js).await?;
    Ok(format_page_snapshot(&val, sess.error_count()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    #[test]
    fn resolves_element_refs_and_selectors() {
        assert_eq!(
            resolve_target_selector(Some("e3"), None).unwrap(),
            r#"[data-oxi-ref="e3"]"#
        );
        assert_eq!(
            resolve_target_selector(Some("[e12]"), None).unwrap(),
            r#"[data-oxi-ref="e12"]"#
        );
        assert_eq!(
            resolve_target_selector(None, Some("button.primary")).unwrap(),
            "button.primary"
        );
        assert!(resolve_target_selector(Some("e1; drop"), None).is_err());
        assert!(resolve_target_selector(None, None).is_err());
    }

    #[test]
    fn snapshot_js_pierces_shadow_dom_and_iframes_and_reports_cross_origin() {
        let js = build_snapshot_js();
        assert!(js.contains("__oxiCollectRoots"));
        assert!(js.contains("shadowRoot"));
        assert!(js.contains("contentDocument"));
        assert!(js.contains("crossOriginFrames"));

        let formatted = format_page_snapshot(
            &json!({
                "url": "https://example.com/login",
                "title": "Login",
                "scrollY": 0,
                "scrollHeight": 900,
                "viewportHeight": 800,
                "elements": ["[e1] email \"Email\" [iframe]", "[e2] button \"Continue\" [shadow]"],
                "crossOriginFrames": ["https://auth.example.net/2fa"],
                "text": "Sign in",
            }),
            0,
        );
        assert!(formatted.contains("[iframe]"));
        assert!(formatted.contains("[shadow]"));
        assert!(formatted.contains("Cross-origin iframes"));
        assert!(formatted.contains("https://auth.example.net/2fa"));
    }

    #[test]
    fn apply_settings_json_updates_custom_binary_path() {
        let mgr = BrowserManager::shared();
        let prev = mgr
            .custom_binary_path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        mgr.apply_settings_json(&json!({
            "browser_backend": "chromium_cdp",
            "browser_binary_path": "/nonexistent/custom-chrome",
        }));
        assert_eq!(
            *mgr.custom_binary_path
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
            "/nonexistent/custom-chrome"
        );
        mgr.set_custom_binary_path(&prev);
    }

    #[tokio::test]
    async fn ipc_bridge_rejects_unauthorized_requests() {
        let ep = ipc::ensure_started().expect("bridge should start");
        let client = reqwest::Client::new();
        let resp = client
            .post(&ep.url)
            .bearer_auth("wrong-token")
            .json(&json!({"name": "browser_snapshot", "arguments": {}}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 401);
    }

    #[tokio::test]
    #[ignore = "launches a real local Chromium/Brave browser to verify full CDP end-to-end flow"]
    async fn live_browser_end_to_end_smoke_test() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let html = r#"<!doctype html>
<html>
<head><title>Oxi Browser Smoke Test</title></head>
<body>
  <h1>Hello Oxi</h1>
  <input id="name-input" placeholder="Your name" />
  <button id="go-btn" onclick="document.getElementById('out').textContent = 'Hi ' + document.getElementById('name-input').value; console.error('intentional-test-error');">Submit</button>
  <div id="out">Waiting</div>
</body>
</html>"#;

        let server = tokio::spawn(async move {
            for _ in 0..10 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let body = html.to_string();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mgr = BrowserManager::shared();
        let url = format!("http://{addr}/");

        let nav_snap = mgr.navigate(&url).await.expect("navigate should succeed");
        assert!(
            nav_snap.contains("Title: Oxi Browser Smoke Test"),
            "{nav_snap}"
        );
        assert!(nav_snap.contains("[e1]"), "{nav_snap}");
        assert!(nav_snap.contains("Submit"), "{nav_snap}");

        let typed = mgr
            .type_text(None, Some("#name-input"), "Manu", true, false)
            .await
            .expect("type should succeed");
        assert!(typed.contains("Typed 4 chars"), "{typed}");

        let clicked = mgr
            .click(None, Some("#go-btn"), None, "left", false)
            .await
            .expect("click should succeed");
        assert!(clicked.contains("Hi Manu"), "{clicked}");

        let eval_res = mgr
            .eval_js("document.getElementById('out').textContent")
            .await
            .expect("eval should succeed");
        assert_eq!(eval_res, "Hi Manu");

        let console = mgr
            .console_logs(false)
            .await
            .expect("console should succeed");
        assert!(console.contains("intentional-test-error"), "{console}");

        let shot = mgr
            .screenshot(false)
            .await
            .expect("screenshot should succeed");
        assert!(shot.contains("Saved viewport screenshot"), "{shot}");
        let shot_path = shot.split("to: ").nth(1).unwrap().trim();
        let shot_bytes = std::fs::read(shot_path).expect("screenshot PNG should exist");
        assert!(shot_bytes.starts_with(b"\x89PNG"));
        let _ = std::fs::remove_file(shot_path);

        let opened = mgr
            .tabs_action("open", Some("about:blank"), None)
            .await
            .unwrap();
        assert!(opened.contains("Opened tab"), "{opened}");
        let listed = mgr.tabs_action("list", None, None).await.unwrap();
        assert!(listed.contains("Oxi Browser Smoke Test"), "{listed}");

        // Clean shutdown (avoid calling block_on inside async test)
        {
            let mut guard = mgr.engine.lock().await;
            if let Some(mut eng) = guard.take() {
                if let Some(sess) = eng.session.take() {
                    sess.close().await;
                }
                if let Some(mut child) = eng.child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        server.abort();
    }
}
