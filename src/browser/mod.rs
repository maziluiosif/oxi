//! Built-in controllable browser, for browser tabs and Oxi agents.
//!
//! The engine runs any number of pages, each with its own [`PageId`], state and connection. It has
//! no notion of a current page: every call names the page it acts on. The app keeps which tab shows
//! which page, and [`agent_pages`] which one each chat's agent works in.
//!
//! A page runs in a native WebView ([`webview`]) or in a managed Chromium-based browser (Chrome,
//! Brave, Edge, Chromium, Arc, or a user-configured binary) driven over the Chrome DevTools
//! Protocol ([`chromium`]) on an ephemeral localhost port, with an isolated persistent profile
//! under Oxi's data directory.
//!
//! Both Oxi's built-in agent tools and external ACP/CLI agents (Claude Code, Codex, OpenCode,
//! Gemini CLI via `oxi_mcp` + [`ipc`]) share the live `BrowserManager` instance behind the app's
//! browser tabs.

pub(crate) mod agent_pages;
pub(crate) mod cdp;
pub mod chat_identity;
mod chromium;
pub(crate) mod discovery;
#[cfg(test)]
pub(crate) mod fake_chromium;
pub(crate) mod ipc;
mod page;
mod selection;
pub(crate) mod tools;
mod user_input;
pub(crate) mod webview;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod webview_keys;
#[cfg(target_os = "macos")]
mod webview_slot;
pub(crate) mod ws;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use crate::settings::BrowserBackend;
pub use cdp::{ConsoleEntry, NetworkError};
pub(crate) use chromium::decode_frame;
pub(crate) use page::Page;
pub use page::{AgentBrowserActivity, FrameImage, PageId, PageInfo, PageSnapshot, Popup};
use page::{PageBackend, PageState};
pub(crate) use selection::Selection;
pub use user_input::{KeyStroke, UserInput};

const DEFAULT_VIEWPORT_W: u32 = 1280;
const DEFAULT_VIEWPORT_H: u32 = 800;
const SNAPSHOT_MAX_ELEMENTS: usize = 120;
const SNAPSHOT_MAX_TEXT_CHARS: usize = 6_000;

/// The engine as a whole. What a page shows is in its [`PageSnapshot`].
#[derive(Debug, Clone, Default)]
pub struct EngineStatus {
    pub running: bool,
    pub starting: bool,
    pub using_native_webview: bool,
    pub binary_name: Option<String>,
    pub detected_binary: Option<String>,
    /// Why the engine could not start or open a page.
    pub last_error: Option<String>,
}

pub(crate) type RemoteJpegFrame = (u64, Arc<Vec<u8>>);
pub(crate) type RemoteJpegRx = tokio::sync::watch::Receiver<Option<RemoteJpegFrame>>;
type ActivityListener = Arc<dyn Fn(String) + Send + Sync>;
type StateListener = Arc<dyn Fn() + Send + Sync>;

pub struct BrowserManager {
    /// The Chromium process. Held only while it starts, stops or gains a page, never during a
    /// call on one.
    engine: AsyncMutex<Option<chromium::Chromium>>,
    status: Mutex<EngineStatus>,
    /// Every open page, oldest first.
    pages: Mutex<Vec<Arc<Page>>>,
    next_page: AtomicU64,
    /// Pages that ended because the engine stopped, not by closing.
    stopped_pages: Mutex<HashSet<PageId>>,
    /// oxi is quitting: no browser may start any more.
    quitting: AtomicBool,
    popups: Mutex<Vec<Popup>>,
    /// Size for new pages: the last one any page was given.
    viewport: Mutex<(u32, u32)>,
    backend: Mutex<BrowserBackend>,
    custom_binary_path: Mutex<String>,
    pub(crate) webview: webview::WebViewBridge,
    frame_seq: AtomicU64,
    pub(crate) agents: agent_pages::AgentPages,
    /// The app has a window, and it isn't minimized.
    gui_window_visible: AtomicBool,
    remote_streaming: AtomicBool,
    has_engine: AtomicBool,
    remote_page: Mutex<Option<PageId>>,
    remote_jpeg_tx: tokio::sync::watch::Sender<Option<RemoteJpegFrame>>,
    remote_jpeg_rx: RemoteJpegRx,
    activity_listener: Mutex<Option<ActivityListener>>,
    state_listener: Mutex<Option<StateListener>>,
    repaint_ctx: Mutex<Option<eframe::egui::Context>>,
    #[cfg(test)]
    fake_chromium: Option<(u16, String)>,
}

static SHARED: OnceLock<Arc<BrowserManager>> = OnceLock::new();

impl BrowserManager {
    pub fn shared() -> Arc<Self> {
        Arc::clone(SHARED.get_or_init(|| {
            let mgr = Self::new();
            mgr.status().detected_binary = discovery::discover_browser("").map(|b| b.name);
            Arc::new(mgr)
        }))
    }

    fn new() -> Self {
        let (remote_jpeg_tx, remote_jpeg_rx) = tokio::sync::watch::channel(None);
        Self {
            engine: AsyncMutex::new(None),
            status: Mutex::new(EngineStatus::default()),
            pages: Mutex::new(Vec::new()),
            next_page: AtomicU64::new(0),
            stopped_pages: Mutex::default(),
            quitting: AtomicBool::new(false),
            popups: Mutex::new(Vec::new()),
            viewport: Mutex::new((DEFAULT_VIEWPORT_W, DEFAULT_VIEWPORT_H)),
            backend: Mutex::new(BrowserBackend::default()),
            custom_binary_path: Mutex::new(String::new()),
            webview: webview::WebViewBridge::new(),
            frame_seq: AtomicU64::new(0),
            agents: agent_pages::AgentPages::default(),
            gui_window_visible: AtomicBool::new(false),
            remote_streaming: AtomicBool::new(false),
            has_engine: AtomicBool::new(false),
            remote_page: Mutex::new(None),
            remote_jpeg_tx,
            remote_jpeg_rx,
            activity_listener: Mutex::new(None),
            state_listener: Mutex::new(None),
            repaint_ctx: Mutex::new(None),
            #[cfg(test)]
            fake_chromium: None,
        }
    }

    /// The engine the app's browser tabs use.
    #[cfg(not(test))]
    pub(crate) fn for_app() -> Arc<Self> {
        Self::shared()
    }

    /// Tests must never start a real browser: every page fails to open until one is given a
    /// fake Chromium.
    #[cfg(test)]
    pub(crate) fn for_app() -> Arc<Self> {
        let mut mgr = Self::new();
        mgr.fake_chromium = Some((0, String::new()));
        Arc::new(mgr)
    }

    fn status(&self) -> MutexGuard<'_, EngineStatus> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn page_list(&self) -> MutexGuard<'_, Vec<Arc<Page>>> {
        self.pages.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn registered_pages(&self) -> Vec<Arc<Page>> {
        self.page_list().clone()
    }

    fn page(&self, id: &PageId) -> Result<Arc<Page>, String> {
        self.page_list()
            .iter()
            .find(|p| p.id == *id)
            .cloned()
            .ok_or_else(|| no_such_page(id))
    }

    fn register_page(&self, backend: PageBackend, state: PageState) -> Arc<Page> {
        let id = self.next_page.fetch_add(1, Ordering::Relaxed) + 1;
        // An agent's calls can move between the app's browser and one of its own process, so an
        // id from one must never name a page of the other.
        let id = PageId::new(format!("page-{}-{id}", std::process::id()));
        let page = Arc::new(Page::new(id, backend, state));
        self.page_list().push(Arc::clone(&page));
        self.request_repaint();
        page
    }

    /// Forget a page and fail whatever still waits on it. `None` if it is already gone.
    fn remove_page(&self, id: &PageId) -> Option<Arc<Page>> {
        let page = {
            let mut pages = self.page_list();
            let index = pages.iter().position(|p| p.id == *id)?;
            pages.remove(index)
        };
        page.end();
        self.request_repaint();
        Some(page)
    }

    /// End a page because its engine stops.
    fn stop_page(&self, id: &PageId) {
        // Noted first, so a page is never seen gone without its reason.
        self.stopped_pages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone());
        self.remove_page(id);
    }

    /// Whether a page that is gone ended with its engine (a crash, another backend, a profile
    /// reset) rather than by closing. Its tab stays then.
    pub(crate) fn stopped_with_engine(&self, id: &PageId) -> bool {
        self.stopped_pages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(id)
    }

    fn add_popup(&self, popup: Popup) {
        if let Ok(page) = self.page(&popup.page) {
            page.state().opener.clone_from(&popup.opener);
        }
        let mut popups = self.popups.lock().unwrap_or_else(|e| e.into_inner());
        // Nothing takes them where there is no app.
        popups.retain(|p| self.page(&p.page).is_ok());
        popups.push(popup);
        drop(popups);
        self.request_repaint();
    }

    /// Pages that other pages opened since the last call.
    pub fn take_popups(&self) -> Vec<Popup> {
        std::mem::take(&mut *self.popups.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn default_viewport(&self) -> (u32, u32) {
        *self.viewport.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_default_viewport(&self, size: (u32, u32)) {
        *self.viewport.lock().unwrap_or_else(|e| e.into_inner()) = size;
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

    /// Whether pages can be seen here or streamed to a remote browser tab client.
    fn draws_pages(&self) -> bool {
        cfg!(test) || self.has_ui() || self.is_remote_streaming()
    }

    pub(crate) fn is_remote_streaming(&self) -> bool {
        self.remote_streaming.load(Ordering::Acquire)
    }

    pub(crate) fn has_running_engine(&self) -> bool {
        self.has_engine.load(Ordering::Acquire) || !self.page_list().is_empty()
    }

    pub(crate) fn set_remote_listeners(
        &self,
        on_activity: ActivityListener,
        on_state: StateListener,
    ) {
        *self
            .activity_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(on_activity);
        *self
            .state_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(on_state);
    }

    pub(crate) fn clear_remote_listeners(&self) {
        *self
            .activity_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .state_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(crate) fn remote_frames(&self) -> RemoteJpegRx {
        self.remote_jpeg_rx.clone()
    }

    pub(crate) fn latest_remote_frame(&self) -> Option<RemoteJpegFrame> {
        self.remote_jpeg_rx.borrow().clone()
    }

    fn publish_remote_jpeg(&self, bytes: Arc<Vec<u8>>, seq: u64) {
        let _ = self.remote_jpeg_tx.send(Some((seq, bytes)));
    }

    pub(crate) fn notify_state_changed(&self) {
        if let Some(cb) = self
            .state_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    pub(crate) fn active_remote_page_id(&self) -> Option<PageId> {
        let pages = self.page_list();
        let selected = self
            .remote_page
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(id) = selected
            && pages.iter().any(|p| p.id == id)
        {
            return Some(id);
        }
        pages.last().map(|p| p.id.clone())
    }

    pub(crate) fn should_publish_remote_frame(&self, id: &PageId) -> bool {
        self.is_remote_streaming() && self.active_remote_page_id().as_ref() == Some(id)
    }

    pub(crate) fn select_remote_page(self: &Arc<Self>, id: &PageId) -> Result<(), String> {
        if self.page(id).is_err() {
            return Err(no_such_page(id));
        }
        *self.remote_page.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.clone());
        let _ = self.remote_jpeg_tx.send(None);
        if self.is_remote_streaming() {
            self.set_shown(std::slice::from_ref(id));
            self.request_frame_refresh(id);
        }
        self.notify_state_changed();
        Ok(())
    }

    pub(crate) fn set_remote_streaming(self: &Arc<Self>, active: bool) {
        let prev = self.remote_streaming.swap(active, Ordering::AcqRel);
        if prev == active {
            return;
        }
        if active {
            if let Some(id) = self.active_remote_page_id() {
                self.set_shown(std::slice::from_ref(&id));
                self.request_frame_refresh(&id);
            }
        } else if !self.has_ui() {
            self.set_shown(&[]);
        }
    }

    pub(crate) async fn poll_remote_fallback_frame(self: &Arc<Self>) {
        if !self.is_remote_streaming() {
            return;
        }
        if let Some(id) = self.active_remote_page_id()
            && let Ok(page) = self.page(&id)
            && page.chromium().is_some_and(|cdp| !cdp.session.streaming())
        {
            self.refresh_chromium_page(&page, true).await;
        }
    }

    pub(crate) fn remote_browser_state(&self) -> crate::remote::protocol::RemoteBrowserState {
        let status = self.engine_status();
        let active_id = self.active_remote_page_id();
        let pages = self.pages();
        let tabs = pages
            .iter()
            .map(|p| crate::remote::protocol::RemoteBrowserTabInfo {
                id: p.id.to_string(),
                title: if p.title.is_empty() {
                    p.url.clone()
                } else {
                    p.title.clone()
                },
                url: p.url.clone(),
                active: active_id.as_ref() == Some(&p.id),
                error_count: p.error_count,
                agent_active: p.agent_active,
            })
            .collect();
        let (vp_w, vp_h) = self.default_viewport();
        let active_snap = active_id.as_ref().and_then(|id| self.page_snapshot(id));
        let active_title = active_id
            .as_ref()
            .and_then(|id| pages.iter().find(|p| &p.id == id))
            .map(|p| p.title.clone())
            .unwrap_or_default();
        let mut state = crate::remote::protocol::RemoteBrowserState {
            running: status.running || !pages.is_empty(),
            starting: status.starting,
            binary_name: status.binary_name,
            detected_binary: status.detected_binary,
            viewport_w: vp_w,
            viewport_h: vp_h,
            tabs,
            active_tab_id: active_id.map(|id| id.to_string()),
            last_error: status.last_error,
            title: active_title,
            ..Default::default()
        };
        if let Some(snap) = active_snap {
            state.url = snap.url;
            state.can_go_back = snap.can_go_back;
            state.can_go_forward = snap.can_go_forward;
            state.viewport_w = snap.viewport_w;
            state.viewport_h = snap.viewport_h;
            state.frame_seq = snap.frame_seq;
            state.console_logs = snap.console_logs;
            state.network_errors = snap.network_errors;
            state.error_count = snap.error_count;
            state.agent_activity = snap.agent_activity.map(|a| a.label);
            if snap.last_error.is_some() {
                state.last_error = snap.last_error;
            }
        }
        state
    }

    /// Every frame: whether the window can be seen. Agents of other processes only send their
    /// browser calls here while it can.
    pub(crate) fn set_gui_window_visible(&self, visible: bool) {
        self.gui_window_visible.store(visible, Ordering::Release);
        ipc::publish_gui_visibility(visible);
    }

    pub(crate) fn gui_window_visible(&self) -> bool {
        self.gui_window_visible.load(Ordering::Acquire)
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

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn request_repaint_after(&self, delay: Duration) {
        if let Some(ctx) = self
            .repaint_ctx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            ctx.request_repaint_after(delay);
        }
    }

    /// Puts text on the system clipboard, with the next frame.
    fn copy_text(&self, text: &str) {
        let ctx = self.repaint_ctx.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ctx) = ctx.as_ref() {
            ctx.copy_text(text.to_owned());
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
    /// effective mode changes, with every page in it, so only one engine runs at a time.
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
    }

    pub fn open_devtools(&self, id: &PageId) {
        if self.page(id).is_ok_and(|p| p.native().is_ok()) {
            self.webview.open_devtools(id);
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
            self.status().detected_binary = detected;
        }
    }

    pub fn engine_status(&self) -> EngineStatus {
        let mut status = self.status().clone();
        status.using_native_webview = self.use_native_webview();
        if status.using_native_webview {
            status.running = !self.page_list().is_empty();
            status.binary_name = status
                .running
                .then(|| webview::WebViewBridge::engine_display_name().to_string());
        }
        status
    }

    /// Every open page, oldest first.
    pub fn pages(&self) -> Vec<PageInfo> {
        self.page_list().iter().map(|p| p.info()).collect()
    }

    /// What a page shows right now, read by `egui` every frame. `None` once it has closed.
    pub fn page_snapshot(&self, id: &PageId) -> Option<PageSnapshot> {
        self.page(id).ok().map(|p| p.snapshot())
    }

    /// An agent's call in the page starts, or with `running` false has just ended.
    pub(crate) fn note_agent_activity(&self, id: &PageId, label: impl Into<String>, running: bool) {
        let label = label.into();
        if let Ok(page) = self.page(id) {
            page.state().agent_activity = Some(AgentBrowserActivity {
                label: label.clone(),
                running,
                updated_at: Instant::now(),
            });
            *self.remote_page.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.clone());
            self.request_repaint();
            if running
                && let Some(cb) = self
                    .activity_listener
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .cloned()
            {
                cb(label);
            }
            self.notify_state_changed();
        }
    }

    /// The agent that was working in the page went to another one.
    pub(crate) fn clear_agent_activity(&self, id: &PageId) {
        if let Ok(page) = self.page(id) {
            page.state().agent_activity = None;
            self.request_repaint();
        }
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

    /// Stop the engine for good. A page still waiting to open gets an error, so no browser
    /// process is started that nothing would stop.
    pub fn quit(&self) {
        self.quitting.store(true, Ordering::Release);
        self.shutdown();
    }

    /// End every page and stop the managed browser process.
    pub fn shutdown(&self) {
        for page in self.registered_pages() {
            self.stop_page(&page.id);
        }
        self.webview.send_shutdown();
        if let Ok(rt) = crate::runtime::runtime() {
            rt.block_on(self.stop_chromium());
        }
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

    /// Spawn a background task from the UI thread without blocking `egui`. A failure shows on
    /// `page`, or on the engine for work that isn't about one.
    pub fn spawn_ui_action<F, Fut>(self: &Arc<Self>, page: Option<&PageId>, work: F)
    where
        F: FnOnce(Arc<Self>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let mgr = Arc::clone(self);
        let page = page.cloned();
        if let Ok(rt) = crate::runtime::runtime() {
            rt.spawn(async move {
                let Err(e) = work(Arc::clone(&mgr)).await else {
                    return;
                };
                match page {
                    None => mgr.status().last_error = Some(e),
                    Some(id) => {
                        if let Ok(page) = mgr.page(&id) {
                            page.state().last_error = Some(e);
                        }
                    }
                }
                mgr.request_repaint();
            });
        }
    }

    /// Request an asynchronous refresh of one page (coalesced so at most one is in flight).
    /// Native WebViews keep themselves up to date.
    pub fn request_frame_refresh(self: &Arc<Self>, id: &PageId) {
        if let Ok(page) = self.page(id) {
            self.spawn_refresh(page);
        }
    }

    /// Open a page, starting the engine if needed. Returns as soon as the page exists; `url`
    /// (blank without one) keeps loading, see [`Self::wait_loaded`].
    pub async fn open_page(self: &Arc<Self>, url: Option<&str>) -> Result<PageId, String> {
        let url = url
            .filter(|u| !u.trim().is_empty())
            .map(discovery::sanitize_url)
            .transpose();
        let opened = match url {
            Err(e) => Err(e),
            Ok(url) if self.use_native_webview() => {
                self.open_native_page(url.as_deref().unwrap_or("about:blank"))
                    .await
            }
            Ok(url) => {
                self.open_chromium_page(url.filter(|u| u != "about:blank"))
                    .await
            }
        };
        self.status().last_error = opened.as_ref().err().cloned();
        self.request_repaint();
        opened
    }

    async fn open_native_page(&self, url: &str) -> Result<PageId, String> {
        let page = self.register_native_page(url);
        if let Err(e) = self.webview.open(&page, url).await {
            self.webview.send_close(&page.id);
            self.remove_page(&page.id);
            return Err(e);
        }
        Ok(page.id.clone())
    }

    fn register_native_page(&self, url: &str) -> Arc<Page> {
        let (viewport_w, viewport_h) = self.default_viewport();
        self.register_page(
            PageBackend::Native(webview::NativePage::default()),
            PageState {
                url: url.to_string(),
                viewport_w,
                viewport_h,
                ..Default::default()
            },
        )
    }

    /// Wait for a page that was just opened to load its first address.
    pub async fn wait_loaded(&self, id: &PageId) -> Result<(), String> {
        let page = self.page(id)?;
        match page.chromium() {
            Some(cdp) => drop(cdp.calls.lock().await),
            None if page.info().url == "about:blank" => {}
            None => {
                page.native()?
                    .wait_for_load(0, Duration::from_secs(8))
                    .await
            }
        }
        if page.is_closed() {
            return page.outcome(Err(String::new()));
        }
        let failed = page.state().last_error.clone();
        failed.map_or(Ok(()), Err)
    }

    /// End a page. The engine stops with its last one.
    pub async fn close_page(self: &Arc<Self>, id: &PageId) -> Result<(), String> {
        let page = self.remove_page(id).ok_or_else(|| no_such_page(id))?;
        if page.chromium().is_some() {
            self.finish_chromium_close(&page).await;
        } else {
            self.webview.send_close(id);
        }
        Ok(())
    }

    pub async fn navigate(self: &Arc<Self>, id: &PageId, raw_url: &str) -> Result<String, String> {
        let page = self.page(id)?;
        page.state().last_error = None;
        let result = async {
            let url = discovery::sanitize_url(raw_url)?;
            let Some(cdp) = page.chromium() else {
                self.webview.navigate(&page, &url).await?;
                return self.native_snapshot(&page).await;
            };
            let _call = self.drive(&page, cdp).await;
            let sess = &*cdp.session;

            if let Err(e) = chromium::navigate_session(sess, &url).await {
                self.note_error_page(&page).await;
                self.refresh_chromium_page(&page, true).await;
                return Err(e);
            }
            let snap = build_page_snapshot(sess).await?;
            self.refresh_chromium_page(&page, true).await;
            Ok(snap)
        }
        .await;
        page.loaded(result)
    }

    pub async fn history_step(self: &Arc<Self>, id: &PageId, delta: i64) -> Result<String, String> {
        let page = self.page(id)?;
        page.state().last_error = None;
        let result = async {
            let Some(cdp) = page.chromium() else {
                self.webview.history_step(&page, delta).await?;
                return self.native_snapshot(&page).await;
            };
            let _call = self.drive(&page, cdp).await;
            let sess = &*cdp.session;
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
            self.refresh_chromium_page(&page, true).await;
            Ok(snap)
        }
        .await;
        page.loaded(result)
    }

    pub async fn reload(self: &Arc<Self>, id: &PageId) -> Result<String, String> {
        let page = self.page(id)?;
        page.state().last_error = None;
        let result = async {
            let Some(cdp) = page.chromium() else {
                self.webview.reload(&page).await?;
                return self.native_snapshot(&page).await;
            };
            let _call = self.drive(&page, cdp).await;
            let sess = &*cdp.session;
            sess.send("Page.reload", json!({})).await?;
            wait_for_ready_state(sess, Duration::from_secs(8)).await;
            if chromium::shows_error_page(sess).await == Some(true) {
                // A reload doesn't say what went wrong. Loading the address does.
                let url = page.info().url;
                if let Err(e) = chromium::navigate_session(sess, &url).await {
                    self.note_error_page(&page).await;
                    self.refresh_chromium_page(&page, true).await;
                    return Err(e);
                }
            }
            let snap = build_page_snapshot(sess).await?;
            self.refresh_chromium_page(&page, true).await;
            Ok(snap)
        }
        .await;
        page.loaded(result)
    }

    pub async fn snapshot(self: &Arc<Self>, id: &PageId) -> Result<String, String> {
        let page = self.page(id)?;
        let result = async {
            let _call = match page.chromium() {
                Some(cdp) => Some(self.drive(&page, cdp).await),
                None => None,
            };
            self.snapshot_now(&page).await
        }
        .await;
        page.outcome(result)
    }

    /// The page's snapshot, for a call that has the page's turn already.
    async fn snapshot_now(&self, page: &Arc<Page>) -> Result<String, String> {
        let Some(cdp) = page.chromium() else {
            return self.native_snapshot(page).await;
        };
        let snap = build_page_snapshot(&cdp.session).await?;
        self.refresh_chromium_page(page, true).await;
        Ok(snap)
    }

    pub async fn click(
        self: &Arc<Self>,
        id: &PageId,
        element_ref: Option<&str>,
        selector: Option<&str>,
        coords: Option<(f64, f64)>,
        button: &str,
        double_click: bool,
    ) -> Result<String, String> {
        let page = self.page(id)?;
        let result = async {
            let Some(cdp) = page.chromium() else {
                let css = if coords.is_some() && element_ref.is_none() && selector.is_none() {
                    None
                } else {
                    Some(resolve_target_selector(element_ref, selector)?)
                };
                let js = webview::build_click_js(css.as_deref(), coords, button, double_click)?;
                let val = self
                    .webview
                    .eval_raw(&page, &js, Duration::from_secs(12))
                    .await?;
                if let Some(err) = val.get("error").and_then(Value::as_str) {
                    return Err(err.to_string());
                }
                let x = val["x"].as_f64().unwrap_or(0.0);
                let y = val["y"].as_f64().unwrap_or(0.0);
                let label = val["label"].as_str().unwrap_or("element").to_string();
                tokio::time::sleep(Duration::from_millis(250)).await;
                let snap = self.native_snapshot(&page).await?;
                return Ok(format!("Clicked {label} at ({x:.0}, {y:.0})\n\n{snap}"));
            };
            let _call = self.drive(&page, cdp).await;
            let sess = &*cdp.session;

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
            for count in 1..=if double_click { 2 } else { 1 } {
                dispatch_mouse_click(sess, x, y, cdp_btn, count).await?;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            wait_for_ready_state(sess, Duration::from_secs(4)).await;
            let snap = build_page_snapshot(sess).await?;
            self.refresh_chromium_page(&page, true).await;
            Ok(format!("Clicked {label} at ({x:.0}, {y:.0})\n\n{snap}"))
        }
        .await;
        page.outcome(result)
    }

    pub async fn type_text(
        self: &Arc<Self>,
        id: &PageId,
        element_ref: Option<&str>,
        selector: Option<&str>,
        text: &str,
        clear: bool,
        submit: bool,
    ) -> Result<String, String> {
        let page = self.page(id)?;
        let result = async {
            let Some(cdp) = page.chromium() else {
                let css = if element_ref.is_some() || selector.is_some() {
                    Some(resolve_target_selector(element_ref, selector)?)
                } else {
                    None
                };
                let js = webview::build_type_js(css.as_deref(), text, clear, submit)?;
                let val = self
                    .webview
                    .eval_raw(&page, &js, Duration::from_secs(12))
                    .await?;
                if let Some(err) = val.get("error").and_then(Value::as_str) {
                    return Err(err.to_string());
                }
                tokio::time::sleep(Duration::from_millis(if submit { 350 } else { 140 })).await;
                let snap = self.native_snapshot(&page).await?;
                return Ok(format!(
                    "Typed {} chars{}\n\n{snap}",
                    text.chars().count(),
                    if submit { " and pressed Enter" } else { "" }
                ));
            };
            let _call = self.drive(&page, cdp).await;
            let sess = &*cdp.session;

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
            self.refresh_chromium_page(&page, true).await;
            Ok(format!(
                "Typed {} chars{}\n\n{snap}",
                text.chars().count(),
                if submit { " and pressed Enter" } else { "" }
            ))
        }
        .await;
        page.outcome(result)
    }

    pub async fn press_key(self: &Arc<Self>, id: &PageId, key: &str) -> Result<String, String> {
        let page = self.page(id)?;
        let result = async {
            let Some(cdp) = page.chromium() else {
                let js = webview::build_press_key_js(key)?;
                let _ = self
                    .webview
                    .eval_raw(&page, &js, Duration::from_secs(10))
                    .await?;
                tokio::time::sleep(Duration::from_millis(200)).await;
                let snap = self.native_snapshot(&page).await?;
                return Ok(format!("Pressed `{key}`\n\n{snap}"));
            };
            let _call = self.drive(&page, cdp).await;
            let sess = &*cdp.session;
            dispatch_named_key(sess, key).await?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let snap = build_page_snapshot(sess).await?;
            self.refresh_chromium_page(&page, true).await;
            Ok(format!("Pressed `{key}`\n\n{snap}"))
        }
        .await;
        page.outcome(result)
    }

    pub async fn scroll(
        self: &Arc<Self>,
        id: &PageId,
        direction: &str,
        amount: f64,
    ) -> Result<String, String> {
        let page = self.page(id)?;
        let result = async {
        let Some(cdp) = page.chromium() else {
            let js = webview::build_scroll_js(direction, amount);
            let _ = self.webview.eval_raw(&page, &js, Duration::from_secs(10)).await?;
            tokio::time::sleep(Duration::from_millis(180)).await;
            return self.native_snapshot(&page).await;
        };
        let _call = self.drive(&page, cdp).await;
        let sess = &*cdp.session;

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
                let (vp_w, vp_h) = page.viewport();
                let cx = f64::from(vp_w) / 2.0;
                let cy = f64::from(vp_h) / 2.0;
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
        self.refresh_chromium_page(&page, true).await;
        Ok(snap)
        }
        .await;
        page.outcome(result)
    }

    pub async fn eval_js(
        self: &Arc<Self>,
        id: &PageId,
        expression: &str,
    ) -> Result<String, String> {
        let page = self.page(id)?;
        let result = async {
            let Some(cdp) = page.chromium() else {
                let val = self
                    .webview
                    .eval_raw(&page, expression, Duration::from_secs(15))
                    .await?;
                return match val {
                    Value::String(s) => Ok(s),
                    other => serde_json::to_string_pretty(&other).map_err(|e| e.to_string()),
                };
            };
            let _call = self.drive(&page, cdp).await;
            let sess = &*cdp.session;
            let val = eval_raw(sess, expression).await?;
            self.refresh_chromium_page(&page, true).await;
            match val {
                Value::String(s) => Ok(s),
                other => serde_json::to_string_pretty(&other).map_err(|e| e.to_string()),
            }
        }
        .await;
        page.outcome(result)
    }

    /// [`Self::capture`], as agents are told about it.
    pub async fn screenshot(
        self: &Arc<Self>,
        id: &PageId,
        full_page: bool,
    ) -> Result<String, String> {
        let shot = self.capture(id, full_page).await?;
        Ok(format!(
            "Saved {} screenshot ({}x{}) to: {}",
            if shot.full_page {
                "full-page"
            } else {
                "viewport"
            },
            shot.width,
            shot.height,
            shot.path.display()
        ))
    }

    /// Notes that oxi hides every page but those in `shown`. For WebView2, which may have no
    /// picture of a hidden page.
    pub(crate) fn hide_except(&self, shown: &[PageId]) {
        for page in self.registered_pages() {
            page.set_hidden(!shown.contains(&page.id));
        }
    }

    /// [`Self::capture`] of the visible area, for the user. What they asked from, a menu or the
    /// palette, can still be over the page and hide it: it waits until the page is back.
    pub(crate) async fn capture_shown(self: &Arc<Self>, id: &PageId) -> Result<Screenshot, String> {
        self.page(id)?.until_shown().await;
        self.capture(id, false).await
    }

    /// Takes a picture of a page and saves it in [`Self::screenshots_dir`]. A native WebView's is
    /// always of the visible area.
    pub(crate) async fn capture(
        self: &Arc<Self>,
        id: &PageId,
        full_page: bool,
    ) -> Result<Screenshot, String> {
        let page = self.page(id)?;
        let result = async {
            let Some(cdp) = page.chromium() else {
                let bytes = self.webview.screenshot_png(&page).await?;
                let (vp_w, vp_h) = page.viewport();
                return on_blocking_thread(move || save_screenshot_png(bytes, false, vp_w, vp_h))
                    .await;
            };
            let _call = self.drive(&page, cdp).await;
            let sess = &*cdp.session;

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
            let (vp_w, vp_h) = page.viewport();
            let shot = on_blocking_thread(move || {
                let b64 = shot["data"]
                    .as_str()
                    .ok_or_else(|| "browser returned empty screenshot".to_string())?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .map_err(|e| format!("invalid base64 screenshot: {e}"))?;
                save_screenshot_png(bytes, full_page, vp_w, vp_h)
            })
            .await?;
            self.refresh_chromium_page(&page, true).await;
            Ok(shot)
        }
        .await;
        page.outcome(result)
    }

    pub async fn console_logs(&self, id: &PageId, clear: bool) -> Result<String, String> {
        let (logs, net_errs) = self.page(id)?.console_and_network(clear);
        self.request_repaint();
        Ok(format_console_logs(&logs, &net_errs))
    }

    async fn native_snapshot(&self, page: &Arc<Page>) -> Result<String, String> {
        let js = build_snapshot_js();
        let val = self
            .webview
            .eval_raw(page, &js, Duration::from_secs(12))
            .await?;
        Ok(format_page_snapshot(&val, page.error_count()))
    }

    pub async fn wait_for(
        self: &Arc<Self>,
        id: &PageId,
        selector: Option<&str>,
        text: Option<&str>,
        timeout_ms: u64,
    ) -> Result<String, String> {
        let page = self.page(id)?;
        let result = async {
            let timeout = Duration::from_millis(timeout_ms.clamp(100, 30_000));
            let _call = match page.chromium() {
                Some(cdp) => Some(self.drive(&page, cdp).await),
                None => None,
            };
            let quoted = |s: &str| serde_json::to_string(s).map_err(|e| e.to_string());
            let (condition, waiting_for) = match (selector, text) {
                (Some(sel), _) => (
                    format!(
                        "(() => {{ {DEEP_DOM_HELPER_JS} return Boolean(__oxiQueryDeep({})); }})()",
                        quoted(sel)?
                    ),
                    format!("selector `{sel}`"),
                ),
                (None, Some(needle)) => (
                    format!(
                        "(() => {{ {DEEP_DOM_HELPER_JS} return __oxiTextDeep().includes({}); }})()",
                        quoted(needle)?
                    ),
                    format!("text `{needle}`"),
                ),
                (None, None) => {
                    tokio::time::sleep(timeout.min(Duration::from_secs(10))).await;
                    return self.snapshot_now(&page).await;
                }
            };
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline && !page.is_closed() {
                let holds = match page.chromium() {
                    Some(cdp) => eval_raw(&cdp.session, &condition).await,
                    None => {
                        self.webview
                            .eval_raw(&page, &condition, Duration::from_secs(3))
                            .await
                    }
                };
                if holds.is_ok_and(|holds| holds == Value::Bool(true)) {
                    return self.snapshot_now(&page).await;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            self.refresh_chromium_page(&page, true).await;
            Err(format!(
                "timed out after {}ms waiting for {waiting_for}",
                timeout.as_millis()
            ))
        }
        .await;
        page.outcome(result)
    }

    /// Give a page the size it is shown at. Native WebViews take theirs from the bounds the app
    /// passes each frame.
    pub async fn resize_page(&self, id: &PageId, width: u32, height: u32) -> Result<(), String> {
        let size = page_size(width, height);
        let page = self.page(id)?;
        self.set_default_viewport(size);
        let Some(cdp) = page.chromium() else {
            return Ok(());
        };
        if page.viewport() != size {
            {
                let mut state = page.state();
                (state.viewport_w, state.viewport_h) = size;
            }
            let (sc_size, quality) = self.screencast_params(&page);
            cdp.resize(sc_size, quality).await;
            self.refresh_chromium_page(&page, true).await;
        }
        Ok(())
    }
}

/// The size a Chromium page gets where it is drawn at `width` by `height`. Outside these limits
/// its picture is scaled instead.
pub(crate) fn page_size(width: u32, height: u32) -> (u32, u32) {
    (width.clamp(400, 2000), height.clamp(300, 1400))
}

fn no_such_page(id: &PageId) -> String {
    format!("page `{id}` not found; it may have been closed")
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
    while Instant::now() < deadline && sess.is_alive() {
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

/// One click. `count` is 2 for the second click of a double click.
async fn dispatch_mouse_click(
    sess: &cdp::CdpSession,
    x: f64,
    y: f64,
    button: &str,
    count: u32,
) -> Result<(), String> {
    sess.send(
        "Input.dispatchMouseEvent",
        json!({"type": "mouseMoved", "x": x, "y": y}),
    )
    .await?;
    for kind in ["mousePressed", "mouseReleased"] {
        sess.send(
            "Input.dispatchMouseEvent",
            json!({
                "type": kind,
                "x": x,
                "y": y,
                "button": button,
                "clickCount": count,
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

async fn on_blocking_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| format!("saving the screenshot failed: {e}"))?
}

/// A picture of a page, saved to disk.
pub(crate) struct Screenshot {
    pub(crate) png: Vec<u8>,
    full_page: bool,
    width: u32,
    height: u32,
    path: PathBuf,
}

/// The time in milliseconds, or the next one not given out yet: pages can be captured at once.
fn unused_ms() -> u64 {
    static LAST: Mutex<u64> = Mutex::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    *last = now.max(*last + 1);
    *last
}

fn save_screenshot_png(
    png: Vec<u8>,
    full_page: bool,
    fallback_w: u32,
    fallback_h: u32,
) -> Result<Screenshot, String> {
    let (width, height) = image::load_from_memory(&png)
        .map(|img| (img.width(), img.height()))
        .unwrap_or((fallback_w, fallback_h));

    let dir = BrowserManager::screenshots_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("failed creating screenshot directory: {e}"))?;
    let path = dir.join(format!("browser-{}.png", unused_ms()));
    crate::fsutil::write_atomic(&path, &png)
        .map_err(|e| format!("failed saving screenshot: {e}"))?;

    Ok(Screenshot {
        png,
        full_page,
        width,
        height,
        path,
    })
}

/// A page's console messages and network errors, as agents and chats get them.
pub(crate) fn format_console_logs(logs: &[ConsoleEntry], net_errs: &[NetworkError]) -> String {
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
    use super::fake_chromium::FakeChromium;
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

    #[cfg(unix)]
    #[test]
    fn terminate_child_gracefully_sends_sigterm_before_kill() {
        let marker = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-sigterm", "txt");
        let script = format!(
            "trap 'echo got_sigterm > \"{}\"; exit 0' TERM; while true; do sleep 0.1; done",
            marker.display()
        );
        let mut child = std::process::Command::new("sh")
            .args(["-c", &script])
            .spawn()
            .expect("spawn dummy child");
        std::thread::sleep(Duration::from_millis(120));
        chromium::terminate_child_gracefully(&mut child, Duration::from_secs(2));
        let got = std::fs::read_to_string(&marker).unwrap_or_default();
        let _ = std::fs::remove_file(&marker);
        assert_eq!(got.trim(), "got_sigterm");
    }

    #[test]
    fn remote_browser_state_and_page_selection_work() {
        let mgr = BrowserManager::new();
        let state = mgr.remote_browser_state();
        assert!(!state.running);
        assert!(state.viewport_w > 0 && state.viewport_h > 0);
        assert!(state.tabs.is_empty());
    }

    /// Wait for something the engine does in the background.
    async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("timed out waiting: {what}");
    }

    const A: &str = "http://localhost:3000/a";
    const B: &str = "http://localhost:3000/b";

    async fn open(mgr: &Arc<BrowserManager>, url: &str) -> PageId {
        let page = mgr.open_page(Some(url)).await.unwrap();
        mgr.wait_loaded(&page).await.unwrap();
        page
    }

    fn url_of(mgr: &BrowserManager, page: &PageId) -> String {
        mgr.page_snapshot(page).unwrap().url
    }

    #[tokio::test]
    async fn two_pages_navigate_apart() {
        let (_fake, mgr) = FakeChromium::start().await;
        let (a, b) = (open(&mgr, A).await, open(&mgr, B).await);
        assert_ne!(a, b);

        let snap = mgr.navigate(&a, "http://localhost:3000/a2").await.unwrap();

        assert!(snap.contains("URL: http://localhost:3000/a2"), "{snap}");
        assert_eq!(url_of(&mgr, &a), "http://localhost:3000/a2");
        assert_eq!(url_of(&mgr, &b), B);
        assert_eq!(mgr.eval_js(&b, "location.href").await.unwrap(), B);
        let back = |page| mgr.page_snapshot(page).unwrap().can_go_back;
        assert!(back(&a));
        assert!(
            !back(&b),
            "a page's own first address has nothing before it"
        );
    }

    #[tokio::test]
    async fn console_and_errors_stay_with_their_page() {
        let (fake, mgr) = FakeChromium::start().await;
        let (a, b) = (open(&mgr, A).await, open(&mgr, B).await);

        fake.log_error(&fake.showing(A), "from a");
        eventually("the error to arrive", || {
            mgr.page_snapshot(&a).unwrap().error_count == 1
        })
        .await;

        assert_eq!(mgr.page_snapshot(&b).unwrap().error_count, 0);
        assert!(
            mgr.console_logs(&b, true)
                .await
                .unwrap()
                .starts_with("No console")
        );
        assert!(
            mgr.console_logs(&a, false)
                .await
                .unwrap()
                .contains("from a")
        );
    }

    #[tokio::test]
    async fn input_and_size_reach_only_the_page_named() {
        let (fake, mgr) = FakeChromium::start().await;
        let (a, b) = (open(&mgr, A).await, open(&mgr, B).await);

        mgr.user_input(&a, UserInput::Text("for a".into())).unwrap();
        mgr.type_text(&b, None, None, "for b", false, false)
            .await
            .unwrap();
        mgr.resize_page(&b, 700, 500).await.unwrap();
        mgr.note_agent_activity(&b, "Agent typing", false);

        let target = fake.showing(A);
        eventually("the text", || fake.typed(&target) == "for a").await;
        assert_eq!(fake.typed(&fake.showing(B)), "for b");
        let (a, b) = (
            mgr.page_snapshot(&a).unwrap(),
            mgr.page_snapshot(&b).unwrap(),
        );
        assert_eq!(
            (a.viewport_w, a.viewport_h),
            (DEFAULT_VIEWPORT_W, DEFAULT_VIEWPORT_H)
        );
        assert_eq!((b.viewport_w, b.viewport_h), (700, 500));
        assert!(a.agent_activity.is_none());
        assert_eq!(b.agent_activity.unwrap().label, "Agent typing");
    }

    #[tokio::test]
    async fn an_agents_double_click_is_both_clicks() {
        let (fake, mgr) = FakeChromium::start().await;
        let page = open(&mgr, A).await;
        let at = Some((5.0, 5.0));
        mgr.click(&page, None, None, at, "left", true)
            .await
            .unwrap();
        let counts: Vec<u64> = fake
            .input(&fake.showing(A))
            .iter()
            .filter(|input| input["type"] == "mousePressed")
            .map(|input| input["clickCount"].as_u64().unwrap())
            .collect();
        assert_eq!(counts, [1, 2]);
    }

    #[tokio::test]
    async fn a_slow_call_holds_up_only_its_own_page() {
        let (_fake, mgr) = FakeChromium::start().await;
        let (a, b) = (open(&mgr, A).await, open(&mgr, B).await);
        let slow = tokio::spawn({
            let (mgr, a) = (Arc::clone(&mgr), a.clone());
            async move { mgr.eval_js(&a, "slow").await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;

        let quick = tokio::time::timeout(Duration::from_secs(5), async {
            mgr.snapshot(&b).await.unwrap();
            let c = open(&mgr, "http://localhost:3000/c").await;
            mgr.close_page(&c).await.unwrap();
        });
        quick.await.expect("other pages should not wait");
        assert!(!slow.is_finished());

        // Closing the page answers the call still running on it.
        mgr.close_page(&a).await.unwrap();
        let err = slow.await.unwrap().unwrap_err();
        assert_eq!(err, format!("page `{a}` was closed"));
    }

    #[tokio::test]
    async fn a_closed_or_unknown_page_is_an_error() {
        let (_fake, mgr) = FakeChromium::start().await;
        let (a, b) = (open(&mgr, A).await, open(&mgr, B).await);
        mgr.close_page(&a).await.unwrap();

        for id in [a, PageId::new("nope")] {
            let calls = [
                mgr.navigate(&id, B).await,
                mgr.history_step(&id, -1).await,
                mgr.reload(&id).await,
                mgr.snapshot(&id).await,
                mgr.click(&id, None, None, Some((1.0, 1.0)), "left", false)
                    .await,
                mgr.type_text(&id, None, None, "x", false, false).await,
                mgr.press_key(&id, "Enter").await,
                mgr.scroll(&id, "down", 10.0).await,
                mgr.eval_js(&id, "1").await,
                mgr.screenshot(&id, false).await,
                mgr.console_logs(&id, false).await,
                mgr.wait_for(&id, None, None, 100).await,
                mgr.resize_page(&id, 800, 600).await.map(|()| String::new()),
                mgr.user_input(&id, UserInput::Text("x".into()))
                    .map(|()| String::new()),
                mgr.close_page(&id).await.map(|()| String::new()),
            ];
            for call in calls {
                assert_eq!(call.unwrap_err(), no_such_page(&id));
            }
            assert!(mgr.page_snapshot(&id).is_none());
        }
        assert_eq!(url_of(&mgr, &b), B);
    }

    #[tokio::test]
    async fn only_shown_or_driven_pages_stream() {
        let (fake, mgr) = FakeChromium::start().await;
        let (a, b) = (mgr.open_page(None).await.unwrap(), open(&mgr, B).await);
        let blank = fake.showing("about:blank");
        let streaming = || (fake.streaming(&blank), fake.streaming(&fake.showing(B)));
        eventually("the page being driven to stream", || {
            streaming() == (false, true)
        })
        .await;

        mgr.set_shown(&[a.clone(), b.clone()]);
        eventually("both shown pages to stream", || streaming() == (true, true)).await;
        fake.paint(&blank);
        eventually("the frame to reach its page", || {
            mgr.page_snapshot(&a).unwrap().frame.is_some()
        })
        .await;
        assert!(mgr.page_snapshot(&b).unwrap().frame.is_none());

        mgr.set_shown(std::slice::from_ref(&b));
        eventually("the hidden page to stop", || streaming() == (false, true)).await;
    }

    #[tokio::test]
    async fn a_hidden_page_is_captured_for_the_user_once_it_is_back() {
        let (fake, mgr) = FakeChromium::start().await;
        let (a, b) = (open(&mgr, A).await, open(&mgr, B).await);
        mgr.hide_except(&[]);
        let capture = |page: &PageId| {
            let (mgr, page) = (Arc::clone(&mgr), page.clone());
            tokio::spawn(async move { mgr.capture_shown(&page).await })
        };
        let (of_a, of_b) = (capture(&a), capture(&b));
        // An agent's doesn't wait.
        mgr.screenshot(&a, false).await.unwrap();
        assert_eq!(fake.screenshots_asked(), 1);
        assert!(!of_a.is_finished() && !of_b.is_finished());

        mgr.hide_except(std::slice::from_ref(&a));
        assert_eq!(of_a.await.unwrap().unwrap().png, *fake.screenshot);
        mgr.close_page(&b).await.unwrap();
        assert_eq!(of_b.await.unwrap().err(), Some(no_such_page(&b)));
        assert_eq!(fake.screenshots_asked(), 2);
    }

    #[tokio::test]
    async fn the_engine_starts_without_a_page_and_stops_with_its_last() {
        let (fake, mgr) = FakeChromium::start().await;
        mgr.ensure_chromium(&mut *mgr.engine.lock().await)
            .await
            .map(|_| ())
            .unwrap();
        assert!(mgr.engine_status().running);
        assert!(mgr.pages().is_empty());

        let (a, b) = (open(&mgr, A).await, open(&mgr, B).await);
        assert_eq!(fake.target_ids().len(), 2, "the startup page is not a page");
        mgr.close_page(&a).await.unwrap();
        assert!(mgr.engine_status().running);
        assert!(!fake.has_quit());

        mgr.close_page(&b).await.unwrap();
        assert!(mgr.pages().is_empty());
        assert!(!mgr.engine_status().running);
        assert!(fake.has_quit());
    }

    #[tokio::test]
    async fn a_popup_names_the_page_that_opened_it() {
        let (fake, mgr) = FakeChromium::start().await;
        let (_a, b) = (open(&mgr, A).await, open(&mgr, B).await);

        fake.open_popup(&fake.showing(B));
        let mut popups = Vec::new();
        eventually("the popup", || {
            popups.extend(mgr.take_popups());
            !popups.is_empty()
        })
        .await;

        assert_eq!(popups.len(), 1);
        assert_eq!(popups[0].opener, Some(b));
        assert!(mgr.snapshot(&popups[0].page).await.is_ok());
        assert_eq!(mgr.pages().len(), 3);
    }

    #[tokio::test]
    async fn pages_that_end_by_themselves_are_gone() {
        let (fake, mgr) = FakeChromium::start().await;
        let (a, b) = (open(&mgr, A).await, open(&mgr, B).await);
        fake.destroy(&fake.showing(A));
        eventually("the closed page to go", || mgr.page_snapshot(&a).is_none()).await;
        assert!(mgr.page_snapshot(&b).is_some());

        fake.crash();
        eventually("the engine to notice the crash", || {
            !mgr.engine_status().running
        })
        .await;
        assert!(mgr.pages().is_empty());
    }

    #[tokio::test]
    async fn a_page_that_cannot_load_stays_open_with_its_error() {
        let (fake, mgr) = FakeChromium::start().await;
        let refused = "http://localhost:3000/refused";
        let page = mgr.open_page(Some(refused)).await.unwrap();
        assert_eq!(url_of(&mgr, &page), refused, "named while it loads");
        let err = mgr.wait_loaded(&page).await.unwrap_err();
        assert!(err.contains("ERR_CONNECTION_REFUSED"), "{err}");
        assert_eq!(
            mgr.page_snapshot(&page).unwrap().last_error.as_ref(),
            Some(&err)
        );

        assert!(mgr.pages()[0].failed_to_load);
        assert_eq!(mgr.reload(&page).await.unwrap_err(), err, "still refused");

        fake.accept_refused();
        mgr.reload(&page).await.unwrap();
        assert_eq!(mgr.page_snapshot(&page).unwrap().last_error, None);
        assert!(!mgr.pages()[0].failed_to_load);
        assert_eq!(mgr.pages()[0].title, format!("Title of {refused}"));
    }

    #[tokio::test]
    async fn only_pages_that_end_with_the_engine_are_said_to() {
        let (fake, mgr) = FakeChromium::start().await;
        let (a, b, c) = (
            open(&mgr, A).await,
            open(&mgr, B).await,
            open(&mgr, B).await,
        );
        mgr.close_page(&a).await.unwrap();
        fake.destroy(&fake.showing(B));
        eventually("the closed page to go", || mgr.pages().len() == 1).await;
        fake.crash();
        eventually("the crash", || mgr.pages().is_empty()).await;
        let stopped = [&a, &b, &c].map(|page| mgr.stopped_with_engine(page));
        assert_eq!(stopped, [false, false, true]);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn changing_the_backend_ends_every_page_with_its_engine() {
        let rt = crate::runtime::runtime().unwrap();
        let (fake, mgr) = rt.block_on(FakeChromium::start());
        mgr.webview.attach_for_test();
        mgr.set_backend(BrowserBackend::ChromiumCdp);
        let page = rt.block_on(open(&mgr, A));

        mgr.set_backend(BrowserBackend::NativeWebView);

        assert!(mgr.pages().is_empty());
        assert!(mgr.stopped_with_engine(&page));
        assert!(fake.has_quit());
    }

    #[test]
    fn no_browser_starts_once_oxi_quits() {
        let rt = crate::runtime::runtime().unwrap();
        let (fake, mgr) = rt.block_on(FakeChromium::start());
        rt.block_on(open(&mgr, A));
        mgr.quit();
        assert!(fake.has_quit());
        assert!(!mgr.engine_status().running);
        rt.block_on(mgr.open_page(Some(B))).unwrap_err();
        assert_eq!(fake.launches(), 1);
    }

    /// The processes running on this test's browser profile.
    #[cfg(unix)]
    fn profile_processes() -> Vec<String> {
        let out = std::process::Command::new("ps")
            .args(["-axo", "pid=,args="])
            .output()
            .unwrap();
        let profile = BrowserManager::profile_dir().display().to_string();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|line| line.contains(&profile))
            .map(str::to_string)
            .collect()
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "launches a real local Chromium/Brave browser, kills it once, and quits it"]
    fn live_browser_leaves_no_process_behind() {
        let rt = crate::runtime::runtime().unwrap();
        let server = rt.block_on(async {
            use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};
            let server = MockServer::start().await;
            let page = "<title>Live</title>".to_string();
            Mock::given(any())
                .respond_with(ResponseTemplate::new(200).set_body_raw(page, "text/html"))
                .mount(&server)
                .await;
            server
        });
        let url = server.uri();
        // A server that isn't running yet: its port is free again once this is dropped.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = gone.local_addr().unwrap().port();
        drop(gone);
        let refused = format!("http://127.0.0.1:{port}/");

        let mgr = Arc::new(BrowserManager::new());
        let info = |page: &PageId| mgr.pages().into_iter().find(|p| p.id == *page).unwrap();
        let (a, b) = rt.block_on(async {
            let a = open(&mgr, &url).await;
            let b = mgr.open_page(Some(&refused)).await.unwrap();
            let error = mgr.wait_loaded(&b).await.unwrap_err();
            assert!(error.contains("ERR_CONNECTION_REFUSED"), "{error}");
            assert_eq!(mgr.reload(&b).await.unwrap_err(), error);
            assert!(info(&b).failed_to_load);
            let server = tokio::net::TcpListener::bind(("127.0.0.1", port)).await;
            let server = server.unwrap();
            tokio::spawn(async move {
                loop {
                    let (mut sock, _) = server.accept().await.unwrap();
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 200 OK
Content-Type: text/html
Content-Length: 17
Connection: close

<title>Up</title>",
                        )
                        .await;
                }
            });
            mgr.reload(&b).await.unwrap();
            assert!(!info(&b).failed_to_load);
            eventually("its title", || info(&b).title == "Up").await;
            (a, b)
        });
        assert!(!profile_processes().is_empty());

        // SIGTERM is what a logout sends it, SIGKILL is as sudden as a crash.
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            let pages = if signal == libc::SIGTERM {
                vec![a.clone(), b.clone()]
            } else {
                rt.block_on(async { vec![open(&mgr, &url).await, open(&mgr, &url).await] })
            };
            let pid = rt.block_on(async {
                let engine = mgr.engine.lock().await;
                engine.as_ref().unwrap().pid().unwrap()
            });
            // SAFETY: plain signal delivery to the browser started above, which is not reaped yet.
            unsafe { libc::kill(pid.cast_signed(), signal) };
            rt.block_on(eventually("the engine to notice", || {
                !mgr.engine_status().running
            }));
            for page in pages {
                assert!(mgr.stopped_with_engine(&page), "{page} after {signal}");
            }
            rt.block_on(eventually("its processes to go", || {
                profile_processes().is_empty()
            }));
        }

        rt.block_on(async { (open(&mgr, &url).await, open(&mgr, &url).await) });
        // One still opening as oxi quits must not outlive it.
        let opening = rt.spawn({
            let (mgr, url) = (Arc::clone(&mgr), url.clone());
            async move { mgr.open_page(Some(&url)).await }
        });
        mgr.quit();
        let _ = rt.block_on(opening).unwrap();
        // Its helper processes end just after it.
        rt.block_on(eventually("its processes to go", || {
            profile_processes().is_empty()
        }));

        // Quitting while the browser is still starting.
        let mgr = Arc::new(BrowserManager::new());
        let opening = rt.spawn({
            let (mgr, url) = (Arc::clone(&mgr), url.clone());
            async move { mgr.open_page(Some(&url)).await }
        });
        rt.block_on(eventually("it to start", || mgr.engine_status().starting));
        mgr.quit();
        let _ = rt.block_on(opening).unwrap();
        rt.block_on(eventually("its processes to go", || {
            profile_processes().is_empty()
        }));
    }

    #[tokio::test]
    async fn a_page_gets_its_keys_in_the_order_they_came() {
        let (fake, mgr) = FakeChromium::start().await;
        let a = open(&mgr, A).await;
        let target = fake.showing(A);
        let text: String = ('a'..='z').cycle().take(200).collect();
        for letter in text.chars() {
            let letter = letter.to_string();
            let stroke = KeyStroke {
                key: eframe::egui::Key::from_name(&letter.to_uppercase()).unwrap(),
                physical_key: None,
                modifiers: eframe::egui::Modifiers::NONE,
                pressed: true,
                repeat: false,
                text: Some(letter),
            };
            mgr.user_input(&a, UserInput::Key(stroke)).unwrap();
        }
        eventually("the text", || fake.typed(&target).len() == text.len()).await;
        assert_eq!(fake.typed(&target), text);
    }

    #[tokio::test]
    async fn a_shown_page_renders_even_behind_another_in_its_window() {
        let (fake, mgr) = FakeChromium::start().await;
        let a = mgr.open_page(None).await.unwrap();
        let target = fake.showing("about:blank");
        assert!(!fake.kept_visible(&target));
        // Its popup is a tab over it, in the same window. Both are shown, side by side.
        let popup_target = fake.open_popup(&target);
        let mut popups = Vec::new();
        eventually("the popup", || {
            popups.extend(mgr.take_popups());
            !popups.is_empty()
        })
        .await;
        mgr.set_shown(&[a.clone(), popups[0].page.clone()]);
        eventually("both to render", || {
            fake.kept_visible(&target) && fake.kept_visible(&popup_target)
        })
        .await;
        mgr.set_shown(&[a]);
        eventually("the hidden one to rest", || {
            !fake.kept_visible(&popup_target)
        })
        .await;
        assert!(fake.kept_visible(&target));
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
            loop {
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

        let page = mgr.open_page(None).await.expect("a page should open");
        let nav_snap = mgr
            .navigate(&page, &url)
            .await
            .expect("navigate should succeed");
        assert!(
            nav_snap.contains("Title: Oxi Browser Smoke Test"),
            "{nav_snap}"
        );
        assert!(nav_snap.contains("[e1]"), "{nav_snap}");
        assert!(nav_snap.contains("Submit"), "{nav_snap}");

        let typed = mgr
            .type_text(&page, None, Some("#name-input"), "Manu", true, false)
            .await
            .expect("type should succeed");
        assert!(typed.contains("Typed 4 chars"), "{typed}");

        let clicked = mgr
            .click(&page, None, Some("#go-btn"), None, "left", false)
            .await
            .expect("click should succeed");
        assert!(clicked.contains("Hi Manu"), "{clicked}");

        let eval_res = mgr
            .eval_js(&page, "document.getElementById('out').textContent")
            .await
            .expect("eval should succeed");
        assert_eq!(eval_res, "Hi Manu");

        let console = mgr
            .console_logs(&page, false)
            .await
            .expect("console should succeed");
        assert!(console.contains("intentional-test-error"), "{console}");

        let shot = mgr
            .screenshot(&page, false)
            .await
            .expect("screenshot should succeed");
        assert!(shot.contains("Saved viewport screenshot"), "{shot}");
        let shot_path = shot.split("to: ").nth(1).unwrap().trim();
        let shot_bytes = std::fs::read(shot_path).expect("screenshot PNG should exist");
        assert!(shot_bytes.starts_with(b"\x89PNG"));
        let _ = std::fs::remove_file(shot_path);

        // A second page, side by side with the first.
        let other = open(&mgr, &format!("{url}other")).await;
        mgr.type_text(&other, None, Some("#name-input"), "Ana", true, false)
            .await
            .expect("type should succeed");
        let input = "document.getElementById('name-input').value";
        assert_eq!(mgr.eval_js(&page, input).await.unwrap(), "Manu");
        assert_eq!(mgr.eval_js(&other, input).await.unwrap(), "Ana");
        assert_eq!(mgr.page_snapshot(&other).unwrap().error_count, 0);
        assert!(!mgr.page_snapshot(&other).unwrap().can_go_back);
        assert_eq!(url_of(&mgr, &page), url);

        mgr.set_shown(&[page.clone(), other.clone()]);
        // Moving to another site swaps the renderer, which must not end the stream.
        let elsewhere = url.replace("127.0.0.1", "localhost");
        mgr.navigate(&page, &elsewhere).await.unwrap();
        let frames = || [&page, &other].map(|p| mgr.page_snapshot(p).unwrap().frame_seq);
        for id in [&page, &other] {
            mgr.eval_js(
                id,
                "void setInterval(() => document.getElementById('out').textContent = Date.now(), 50)",
            )
            .await
            .unwrap();
        }
        let before = frames();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let after = frames();
        assert!(
            before[0] < after[0] && before[1] < after[1],
            "both pages should be live: {before:?} {after:?}"
        );

        // Even a popup that hides its opener from scripts names it.
        mgr.eval_js(
            &other,
            "void Object.assign(document.createElement('a'), {href: '/popup', target: '_blank', rel: 'noopener'}).click()",
        )
        .await
        .unwrap();
        let mut popups = Vec::new();
        eventually("the popup", || {
            popups.extend(mgr.take_popups());
            !popups.is_empty()
        })
        .await;
        assert_eq!(popups[0].opener.as_ref(), Some(&other));
        let popup = &popups[0].page;
        eventually("the popup's address", || {
            url_of(&mgr, popup).ends_with("/popup")
        })
        .await;

        // It shares its opener's window. Side by side, both stay live.
        mgr.set_shown(&[other.clone(), popup.clone()]);
        mgr.eval_js(
            popup,
            "void setInterval(() => document.getElementById('out').textContent = Date.now(), 50)",
        )
        .await
        .unwrap();
        // Past what driving them alone would stream.
        tokio::time::sleep(Duration::from_secs(9)).await;
        let frames = || [&other, popup].map(|p| mgr.page_snapshot(p).unwrap().frame_seq);
        let mut seen = [frames(), frames()];
        let mut fresh = [0, 0];
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            seen = [seen[1], frames()];
            for page in [0, 1] {
                fresh[page] += usize::from(seen[0][page] != seen[1][page]);
            }
        }
        assert!(
            fresh.iter().all(|new| *new >= 10),
            "a page and its popup should both be live: {fresh:?} pictures in 2 s"
        );

        live_user_input(&mgr, &other, popup).await;
        live_selection(&mgr, &other).await;

        for id in [&page, &other, popup] {
            assert!(mgr.engine_status().running);
            mgr.close_page(id).await.unwrap();
        }
        assert!(!mgr.engine_status().running, "stops with its last page");
        server.abort();
    }

    /// Clicks, scrolls and types in two pages side by side, as the user would.
    async fn live_user_input(mgr: &Arc<BrowserManager>, a: &PageId, b: &PageId) {
        use eframe::egui::{Context, Key, Modifiers, OutputCommand};
        let cmd = if cfg!(target_os = "macos") {
            Modifiers::MAC_CMD | Modifiers::COMMAND
        } else {
            Modifiers::CTRL | Modifiers::COMMAND
        };
        let stroke = |key: Key, modifiers, text: Option<&str>| KeyStroke {
            key,
            physical_key: Some(key),
            modifiers,
            pressed: true,
            repeat: false,
            text: text.map(str::to_string),
        };
        let is = async |page: &PageId, script: &str, expected: &str| {
            let mut last = String::new();
            for _ in 0..100 {
                last = mgr.eval_js(page, script).await.unwrap();
                if last == expected {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("{script} is {last:?}, not {expected:?}");
        };
        let clipboard = Context::default();
        mgr.set_repaint_ctx(clipboard.clone());
        for page in [a, b] {
            mgr.eval_js(
                page,
                "void (document.body.innerHTML = '<textarea id=t style=\"position:fixed;left:0;top:0;width:300px;height:100px\"></textarea><div style=\"height:5000px\"></div>', window.keys = [], addEventListener('keydown', e => keys.push(e.key + (e.metaKey || e.ctrlKey ? '+' : ''))))",
            )
            .await
            .unwrap();
            let click = UserInput::Click {
                at: (50.0, 50.0),
                button: "left",
                count: 1,
            };
            mgr.user_input(page, click).unwrap();
        }
        let value = "document.getElementById('t').value";
        for (page, letters) in [(a, "xyz"), (b, "uvw")] {
            for letter in letters.chars() {
                let letter = letter.to_string();
                let key = Key::from_name(&letter.to_uppercase()).unwrap();
                let press = stroke(key, Modifiers::NONE, Some(&letter));
                mgr.user_input(page, UserInput::Key(press)).unwrap();
            }
        }
        is(a, value, "xyz").await;
        is(b, value, "uvw").await;

        // The second click of a double click selects the word.
        for count in [1, 2] {
            let click = UserInput::Click {
                at: (12.0, 12.0),
                button: "left",
                count,
            };
            mgr.user_input(a, click).unwrap();
        }
        let selected =
            "(t => t.value.slice(t.selectionStart, t.selectionEnd))(document.getElementById('t'))";
        is(a, selected, "xyz").await;
        let to_the_end = stroke(Key::ArrowRight, Modifiers::NONE, None);
        mgr.user_input(a, UserInput::Key(to_the_end)).unwrap();

        // The caret moves, and shortcuts reach the page: its own, and the editing ones.
        let press = |page, key, modifiers| {
            let press = stroke(key, modifiers, None);
            mgr.user_input(page, UserInput::Key(press)).unwrap();
        };
        press(a, Key::ArrowLeft, Modifiers::NONE);
        press(a, Key::Backspace, Modifiers::NONE);
        is(a, value, "xz").await;
        press(a, Key::Z, cmd);
        is(a, value, "xyz").await;
        press(a, Key::F, cmd);
        press(a, Key::Escape, Modifiers::NONE);
        is(a, "keys.slice(-2).join()", "f+,Escape").await;

        // Copied in one page, pasted in the other, by way of the system clipboard.
        press(a, Key::A, cmd);
        mgr.user_input(a, UserInput::Copy(stroke(Key::C, cmd, None)))
            .unwrap();
        let mut copied = Vec::new();
        eventually("the copy", || {
            copied.extend(clipboard.output_mut(|o| std::mem::take(&mut o.commands)));
            !copied.is_empty()
        })
        .await;
        assert!(matches!(&copied[..], [OutputCommand::CopyText(text)] if text == "xyz"));
        mgr.eval_js(
            b,
            "void addEventListener('paste', () => keys.push('paste'))",
        )
        .await
        .unwrap();
        let paste = UserInput::Paste(stroke(Key::V, cmd, None), "\"é\n".into());
        mgr.user_input(b, paste).unwrap();
        is(b, value, "uvw\"é\n").await;
        is(b, "keys.at(-1)", "paste").await;
        mgr.user_input(a, UserInput::Copy(stroke(Key::X, cmd, None)))
            .unwrap();
        is(a, value, "").await;

        for page in [a, b] {
            mgr.user_input(
                page,
                UserInput::Wheel {
                    at: (500.0, 300.0),
                    delta: (0.0, 200.0),
                },
            )
            .unwrap();
            is(page, "scrollY > 0", "true").await;
        }
    }

    /// Reads what is selected in a page, in every place a selection can be.
    async fn live_selection(mgr: &Arc<BrowserManager>, page: &PageId) {
        use eframe::egui::{Context, Key, Modifiers};
        let clipboard = Context::default();
        mgr.set_repaint_ctx(clipboard.clone());
        mgr.eval_js(
            page,
            r#"void (() => {
                document.body.innerHTML = `
                    <p id=p>Some <b>bold</b> text</p><button id=b>B</button>
                    <textarea id=area>first\nsecond</textarea>
                    <input id=mail type=email value="a@b.c">
                    <input id=secret type=password value="hunter2">
                    <div id=editable contenteditable>edited</div>
                    <div id=open></div><div id=closed></div>
                    <iframe id=frame srcdoc="<p>framed</p>"></iframe>`;
                const inside = '<p>shaded</p><input value="field"><input type=password value="hunter3">';
                window.roots = ['open', 'closed'].map(mode => {
                    const root = document.getElementById(mode).attachShadow({ mode });
                    root.innerHTML = inside;
                    return root;
                });
                window.pick = (node) => {
                    document.activeElement.blur();
                    getSelection().removeAllRanges();
                    if (node.select) { node.focus(); node.select(); }
                    else getSelection().selectAllChildren(node);
                };
                window.copies = 0;
                for (const kind of ['copy', 'cut']) addEventListener(kind, () => copies++, true);
            })()"#,
        )
        .await
        .unwrap();
        let text = |text: &str| Selection::Text(text.to_owned());
        for (select, expected) in [
            ("getSelection().removeAllRanges()", Selection::None),
            ("pick(p)", text("Some bold text")),
            ("pick(p), b.focus()", text("Some bold text")),
            ("pick(area)", text("first\nsecond")),
            ("pick(area), area.setSelectionRange(3, 8)", text("st\nse")),
            ("area.setSelectionRange(3, 3)", Selection::None),
            ("pick(mail)", text("a@b.c")),
            ("pick(editable)", text("edited")),
            ("pick(roots[0].querySelector('p'))", text("shaded")),
            ("pick(roots[1].querySelector('p'))", text("shaded")),
            ("pick(roots[0].querySelector('input'))", text("field")),
            ("pick(roots[1].querySelector('input'))", text("field")),
            ("pick(secret)", Selection::None),
            ("pick(secret), secret.blur()", Selection::None),
            (
                "pick(roots[0].querySelector('[type=password]'))",
                Selection::None,
            ),
            (
                "pick(roots[1].querySelector('[type=password]'))",
                Selection::None,
            ),
            (
                "pick(p), frame.focus(), frame.contentWindow.getSelection().selectAllChildren(frame.contentDocument.body)",
                Selection::None,
            ),
            (
                "pick(area), area.value = 'x'.repeat(512 * 1024), area.select()",
                Selection::Text("x".repeat(512 * 1024)),
            ),
            ("area.value += 'x', area.select()", Selection::TooLong),
            // Fewer characters, but too many bytes.
            (
                "area.value = 'é'.repeat(300_000), area.select()",
                Selection::TooLong,
            ),
            ("p.id = 'q', pick(q), getSelection = null", Selection::None),
        ] {
            mgr.eval_js(page, &format!("void ({select})"))
                .await
                .unwrap();
            let selection = mgr.selection(page).await.unwrap();
            let same = selection == expected;
            assert!(same, "after {select}: {:.99}", format!("{selection:?}"));
        }

        // The keys before it have had their effect.
        mgr.eval_js(page, "void (area.value = '', area.focus())")
            .await
            .unwrap();
        let press = |key: Key, modifiers, text: Option<&str>| {
            let stroke = KeyStroke {
                key,
                physical_key: Some(key),
                modifiers,
                pressed: true,
                repeat: false,
                text: text.map(str::to_string),
            };
            mgr.user_input(page, UserInput::Key(stroke)).unwrap();
        };
        for _ in 0..50 {
            press(Key::A, Modifiers::NONE, Some("a"));
        }
        let all = if cfg!(target_os = "macos") {
            Modifiers::MAC_CMD | Modifiers::COMMAND
        } else {
            Modifiers::CTRL | Modifiers::COMMAND
        };
        press(Key::A, all, None);
        let selection = mgr.selection(page).await.unwrap();
        assert_eq!(selection, text(&"a".repeat(50)));

        assert_eq!(mgr.eval_js(page, "copies").await.unwrap(), "0");
        assert!(clipboard.output_mut(|o| o.commands.is_empty()));

        // A page that is stuck doesn't hold anything up.
        let stuck =
            "void setTimeout(() => { for (const end = Date.now() + 6000; Date.now() < end;); })";
        mgr.eval_js(page, stuck).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let asked = Instant::now();
        assert!(mgr.selection(page).await.is_err());
        assert!(asked.elapsed() < Duration::from_secs(4));
    }
}
