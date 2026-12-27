//! The Chromium side of the engine: the browser process, its pages, and their frame streams.
//!
//! The browser has one connection of its own, which reports pages opening and closing. Every page
//! has another, for as long as it lives, so console messages are recorded while it is hidden and
//! a slow call on one page never delays another. Only the frame stream comes and goes.

use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use super::page::{FrameImage, Page, PageBackend, PageId, PageState, Popup};
use super::user_input::InputQueue;
use super::{BrowserManager, cdp, discovery, wait_for_ready_state};

/// How long a page keeps streaming frames after the last call on it.
const DRIVEN_FOR: Duration = Duration::from_secs(8);
/// How long after a page's connection ends the browser's own may still end with it.
const BROWSER_END_WAIT: Duration = Duration::from_secs(1);
/// How long the browser gets to save cookies and quit before SIGTERM / kill.
const QUIT_WAIT: Duration = Duration::from_secs(3);
#[cfg(unix)]
const SIGTERM_WAIT: Duration = Duration::from_millis(1500);
const LOCAL_SCREENCAST_QUALITY: u8 = 75;
const REMOTE_SCREENCAST_QUALITY: u8 = 65;
const REMOTE_SCREENCAST_MAX_W: u32 = 1280;
const REMOTE_SCREENCAST_MAX_H: u32 = 800;
const LOCAL_SNAPSHOT_QUALITY: u8 = 80;
const REMOTE_SNAPSHOT_QUALITY: u8 = 65;

pub(super) struct CdpPage {
    target_id: String,
    pub session: Arc<cdp::CdpSession>,
    browser: Arc<cdp::CdpSession>,
    /// Held by each call that navigates, reads or drives the page, so they run one at a time.
    pub calls: Arc<AsyncMutex<()>>,
    /// Keeps the steps of one click or key press together. Separate from `calls`, so the user can
    /// still use a page an agent is waiting on.
    pub input: AsyncMutex<()>,
    /// What the user did in the page that it hasn't been given yet.
    queued_input: Mutex<InputQueue>,
    /// Whether the screencast is on. Held while it starts, stops or changes size.
    stream: AsyncMutex<bool>,
    shown: AtomicBool,
    driven_at: Mutex<Option<Instant>>,
    drive_watched: AtomicBool,
    refreshing: AtomicBool,
    refresh_again: AtomicBool,
}

impl CdpPage {
    fn new(target_id: &str, session: Arc<cdp::CdpSession>, browser: Arc<cdp::CdpSession>) -> Self {
        Self {
            target_id: target_id.to_string(),
            session,
            browser,
            calls: Arc::new(AsyncMutex::new(())),
            input: AsyncMutex::new(()),
            queued_input: Mutex::default(),
            stream: AsyncMutex::new(false),
            shown: AtomicBool::new(false),
            driven_at: Mutex::new(None),
            drive_watched: AtomicBool::new(false),
            refreshing: AtomicBool::new(false),
            refresh_again: AtomicBool::new(false),
        }
    }

    pub(super) fn queued_input(&self) -> MutexGuard<'_, InputQueue> {
        self.queued_input.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_driven(&self) -> bool {
        self.calls.try_lock().is_err()
            || self
                .driven_at
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some_and(|at| at.elapsed() < DRIVEN_FOR)
    }

    fn is_watched(&self) -> bool {
        self.shown.load(Ordering::Acquire) || self.is_driven()
    }

    async fn set_metrics(&self, (width, height): (u32, u32)) {
        let _ = self
            .session
            .send(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": width,
                    "height": height,
                    "deviceScaleFactor": 1,
                    "mobile": false,
                }),
            )
            .await;
    }

    async fn start_stream(&self, (width, height): (u32, u32), quality: u8) {
        let started = self
            .while_navigating(|| self.session.start_screencast(width, height, quality))
            .await;
        if let Err(e) = started {
            // Not fatal: the periodic refresh falls back to screenshots.
            log::warn!("browser: screencast unavailable, using screenshots: {e}");
        }
    }

    /// Run a command that fails while the page moves to another site: Chromium swaps its renderer
    /// and is briefly attached to neither.
    async fn while_navigating<T, Fut>(&self, command: impl Fn() -> Fut) -> Result<T, String>
    where
        Fut: Future<Output = Result<T, String>>,
    {
        let mut tries = 0;
        loop {
            let result = command().await;
            tries += 1;
            if result.is_ok() || tries == 10 || !self.session.is_alive() {
                return result;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Start or stop the frame stream to match whether anyone is watching the page. Without
    /// `draws`, nobody can see the frames: the page is only kept rendering.
    pub(super) async fn sync_stream(&self, size: (u32, u32), quality: u8, draws: bool) {
        let mut on = self.stream.lock().await;
        let wanted = self.is_watched();
        if wanted && !*on {
            self.keep_visible(true).await;
            if draws {
                self.start_stream(size, quality).await;
            }
        } else if !wanted && *on {
            self.session.stop_screencast().await;
            self.keep_visible(false).await;
        }
        *on = wanted;
    }

    pub(super) async fn resize(&self, size: (u32, u32), quality: u8) {
        let on = self.stream.lock().await;
        self.set_metrics(size).await;
        if *on {
            self.start_stream(size, quality).await;
        }
    }

    /// Render the page as the one in front of its window, whether or not it is. It shares the
    /// window with the pages it opened, and Chromium renders only one of them otherwise. It also
    /// keeps the page's own keyboard focus, so it shows a caret beside another page.
    async fn keep_visible(&self, keep: bool) {
        let _ = self
            .session
            .send(
                "Emulation.setFocusEmulationEnabled",
                json!({"enabled": keep}),
            )
            .await;
    }

    async fn close_target(&self) {
        let _ = self
            .browser
            .send_with_timeout(
                "Target.closeTarget",
                json!({"targetId": self.target_id}),
                Duration::from_secs(5),
            )
            .await;
    }

    async fn history(&self) -> Option<Value> {
        self.while_navigating(|| self.session.send("Page.getNavigationHistory", json!({})))
            .await
            .ok()
    }

    async fn capture_jpeg(&self, quality: u8) -> Option<Vec<u8>> {
        let shot = self
            .session
            .send_with_timeout(
                "Page.captureScreenshot",
                json!({"format": "jpeg", "quality": quality}),
                Duration::from_secs(8),
            )
            .await
            .ok()?;
        base64::engine::general_purpose::STANDARD
            .decode(shot["data"].as_str()?)
            .ok()
    }
}

/// A browser that has just been launched.
pub(super) struct Launched {
    pub child: Option<Child>,
    /// `None` for a fake browser, which has no profile.
    pub profile: Option<discovery::ProfileGuard>,
    pub port: u16,
    pub ws_path: String,
    pub binary_name: String,
}

/// The running browser process.
pub(super) struct Chromium {
    child: Option<Child>,
    /// Keeps other oxi processes off the profile until the browser has stopped.
    _profile: Option<discovery::ProfileGuard>,
    port: u16,
    browser: Arc<cdp::CdpSession>,
    /// The blank page Chromium starts with. Closed once there is a page to keep it running.
    startup_targets: Vec<String>,
}

impl Drop for Chromium {
    fn drop(&mut self) {
        self.browser.close();
        if let Some(mut child) = self.child.take() {
            terminate_child_gracefully(&mut child, Duration::from_secs(1));
        }
    }
}

/// Wait briefly for `child` to exit on its own.
fn wait_for_child_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return true,
            Ok(None) if Instant::now() >= deadline => return false,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
        }
    }
}

/// Send `SIGTERM` (on Unix) so Chromium can flush cookies and session storage before falling back
/// to a hard kill.
pub(super) fn terminate_child_gracefully(child: &mut Child, sigterm_wait: Duration) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    #[cfg(unix)]
    {
        let pid = child.id() as i32;
        if pid > 1 {
            // SAFETY: delivering SIGTERM to a child process we own.
            unsafe { libc::kill(pid, libc::SIGTERM) };
            if wait_for_child_exit(child, sigterm_wait) {
                return;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = sigterm_wait;
    let _ = child.kill();
    let _ = child.wait();
}

impl Chromium {
    #[cfg(all(test, unix))]
    pub(super) fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    fn is_running(&mut self) -> bool {
        let exited = self
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))));
        !exited && self.browser.is_alive()
    }

    /// Ask the browser to quit via `Browser.close`, then fall back to `SIGTERM` (Unix) before
    /// `kill` so cookies and logins are flushed to disk.
    async fn quit(mut self) {
        let _ = self
            .browser
            .send_with_timeout("Browser.close", json!({}), Duration::from_secs(1))
            .await;
        if let Some(mut child) = self.child.take() {
            let _ = tokio::task::spawn_blocking(move || {
                if !wait_for_child_exit(&mut child, QUIT_WAIT) {
                    #[cfg(unix)]
                    let wait = SIGTERM_WAIT;
                    #[cfg(not(unix))]
                    let wait = Duration::ZERO;
                    terminate_child_gracefully(&mut child, wait);
                }
            })
            .await;
        }
    }
}

impl BrowserManager {
    async fn launch_chromium(&self) -> Result<Launched, String> {
        #[cfg(test)]
        if let Some((port, ws_path)) = self.fake_chromium.clone() {
            return Ok(Launched {
                child: None,
                profile: None,
                port,
                ws_path,
                binary_name: "Fake Chromium".to_string(),
            });
        }
        let custom = self
            .custom_binary_path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let binary = discovery::discover_browser(&custom).ok_or_else(|| {
            "No Chromium-based browser found (Chrome, Brave, Edge, Chromium, or Arc). Install one or set a custom browser path in Settings → Tools.".to_string()
        })?;
        let (width, height) = self.default_viewport();
        let profile = Self::profile_dir();
        let launched = tokio::task::spawn_blocking(move || {
            discovery::launch_headless(&binary, &profile, width, height)
        })
        .await
        .map_err(|e| format!("browser launch task panicked: {e}"))??;
        Ok(Launched {
            child: Some(launched.child),
            profile: Some(launched.profile_guard),
            port: launched.port,
            ws_path: launched.ws_path,
            binary_name: launched.binary_name,
        })
    }

    async fn start_chromium(self: &Arc<Self>) -> Result<(Chromium, String), String> {
        let launched = self.launch_chromium().await?;
        let ws_url = format!("ws://127.0.0.1:{}{}", launched.port, launched.ws_path);
        let connected = cdp::CdpSession::connect_browser(&ws_url).await;
        let (browser, targets) = match connected {
            Ok(connected) => connected,
            Err(e) => {
                if let Some(mut child) = launched.child {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                return Err(e);
            }
        };
        let mut chromium = Chromium {
            child: launched.child,
            _profile: launched.profile,
            port: launched.port,
            browser: Arc::new(browser),
            startup_targets: Vec::new(),
        };
        let existing = chromium
            .browser
            .send("Target.getTargets", json!({}))
            .await?;
        chromium.startup_targets = existing["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["type"] == "page")
            .filter_map(|t| t["targetId"].as_str().map(str::to_string))
            .collect();
        chromium
            .browser
            .send("Target.setDiscoverTargets", json!({"discover": true}))
            .await?;
        tokio::spawn(Arc::clone(self).follow_targets(Arc::clone(&chromium.browser), targets));
        Ok((chromium, launched.binary_name))
    }

    /// The running browser, started first if there is none.
    pub(super) async fn ensure_chromium<'a>(
        self: &Arc<Self>,
        engine: &'a mut Option<Chromium>,
    ) -> Result<&'a mut Chromium, String> {
        if engine.as_mut().is_some_and(|e| !e.is_running()) {
            *engine = None;
            self.end_chromium_pages();
        }
        if engine.is_none() {
            if self.quitting.load(Ordering::Acquire) {
                return Err("oxi is quitting".to_string());
            }
            {
                let mut status = self.status();
                status.starting = true;
                status.last_error = None;
            }
            self.request_repaint();
            let started = self.start_chromium().await;
            let mut status = self.status();
            status.starting = false;
            match started {
                Ok((chromium, name)) => {
                    status.running = true;
                    status.binary_name = Some(name);
                    *engine = Some(chromium);
                    self.has_engine.store(true, Ordering::Release);
                }
                Err(e) => status.last_error = Some(e),
            }
            drop(status);
            self.request_repaint();
            self.notify_state_changed();
        }
        match engine {
            Some(engine) => Ok(engine),
            None => Err(self
                .status()
                .last_error
                .clone()
                .unwrap_or_else(|| "the browser did not start".to_string())),
        }
    }

    /// Open a page and start loading `url` in it, without waiting for that.
    pub(super) async fn open_chromium_page(
        self: &Arc<Self>,
        url: Option<String>,
    ) -> Result<PageId, String> {
        let opened = {
            let mut engine = self.engine.lock().await;
            let engine = self.ensure_chromium(&mut engine).await?;
            self.create_chromium_page(engine, url.as_deref()).await
        };
        let page = match opened {
            Ok(page) => page,
            Err(e) => {
                self.stop_chromium_if_idle().await;
                return Err(e);
            }
        };
        let id = page.id.clone();
        if let (Some(url), Some(cdp)) = (url, page.chromium()) {
            // Taken before returning, so every later call waits for the page to load.
            let call = Arc::clone(&cdp.calls).lock_owned().await;
            let mgr = Arc::clone(self);
            tokio::spawn(async move {
                mgr.load_first_url(&page, &url).await;
                drop(call);
            });
        }
        Ok(id)
    }

    async fn load_first_url(self: &Arc<Self>, page: &Arc<Page>, url: &str) {
        let Some(cdp) = page.chromium() else { return };
        self.mark_driven(page);
        let loaded = navigate_session(&cdp.session, url).await;
        if loaded.is_err() {
            self.note_error_page(page).await;
        }
        page.state().first_load_pending = false;
        // Otherwise Back would lead to the blank page the tab was created with.
        let _ = cdp
            .while_navigating(|| cdp.session.send("Page.resetNavigationHistory", json!({})))
            .await;
        if let Err(e) = page.outcome(loaded) {
            page.state().last_error = Some(e);
        }
        self.refresh_chromium_page(page, true).await;
    }

    async fn create_chromium_page(
        self: &Arc<Self>,
        engine: &mut Chromium,
        url: Option<&str>,
    ) -> Result<Arc<Page>, String> {
        // A window of its own, as in any browser that opens one page beside another.
        let created = engine
            .browser
            .send(
                "Target.createTarget",
                json!({"url": "about:blank", "newWindow": true}),
            )
            .await?;
        let target_id = created["targetId"]
            .as_str()
            .ok_or_else(|| "new page missing its target id".to_string())?;
        let page = self
            .attach_chromium_page(engine, target_id, url.unwrap_or("about:blank"))
            .await?;
        page.state().first_load_pending = url.is_some();
        for target_id in engine.startup_targets.drain(..) {
            let _ = engine
                .browser
                .send("Target.closeTarget", json!({"targetId": target_id}))
                .await;
        }
        Ok(page)
    }

    async fn attach_chromium_page(
        self: &Arc<Self>,
        engine: &Chromium,
        target_id: &str,
        url: &str,
    ) -> Result<Arc<Page>, String> {
        let ws_url = format!("ws://127.0.0.1:{}/devtools/page/{target_id}", engine.port);
        let session = match cdp::CdpSession::connect(&ws_url).await {
            Ok(session) => Arc::new(session),
            Err(e) => {
                let _ = engine
                    .browser
                    .send("Target.closeTarget", json!({"targetId": target_id}))
                    .await;
                return Err(e);
            }
        };
        let cdp = CdpPage::new(target_id, session, Arc::clone(&engine.browser));
        let size = self.default_viewport();
        cdp.set_metrics(size).await;
        let frames = cdp.session.frames();
        let page = self.register_page(
            PageBackend::Chromium(cdp),
            PageState {
                url: url.to_string(),
                viewport_w: size.0,
                viewport_h: size.1,
                ..Default::default()
            },
        );
        tokio::spawn(Arc::clone(self).follow_page(Arc::clone(&page), frames));
        Ok(page)
    }

    /// Publish a page's newest frame as it arrives. The stream ends with the connection, and a
    /// page without one is over.
    async fn follow_page(self: Arc<Self>, page: Arc<Page>, mut frames: cdp::FrameRx) {
        while frames.changed().await.is_ok() {
            let Some(bytes) = frames.borrow_and_update().clone() else {
                continue;
            };
            let needs_decode = cfg!(test) || self.has_ui();
            if needs_decode {
                let for_decode = Arc::clone(&bytes);
                let decoded = tokio::task::spawn_blocking(move || decode_frame(&for_decode)).await;
                if let Ok(Some(frame)) = decoded {
                    let seq = self.publish_frame(&page, frame);
                    if self.should_publish_remote_frame(&page.id) {
                        self.publish_remote_jpeg(bytes, seq);
                    }
                }
            } else if self.should_publish_remote_frame(&page.id) {
                let seq = self.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                page.state().frame_seq = seq;
                self.publish_remote_jpeg(bytes, seq);
            }
        }
        // A page that closed is reported by the browser (`Target.targetDestroyed`). When the
        // browser crashes or quits, its pages' connections end a moment before its own, and
        // `follow_targets` or `ensure_chromium` ends them all together.
        tokio::time::sleep(BROWSER_END_WAIT).await;
        if page.chromium().is_some_and(|cdp| cdp.browser.is_alive()) {
            self.chromium_page_ended(&page).await;
        }
    }

    fn publish_frame(&self, page: &Page, frame: FrameImage) -> u64 {
        let seq = self.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut state = page.state();
            state.frame = Some(Arc::new(frame));
            state.frame_seq = seq;
        }
        self.request_repaint();
        seq
    }

    /// Follow pages that open, change or close without being asked to by oxi.
    async fn follow_targets(
        self: Arc<Self>,
        browser: Arc<cdp::CdpSession>,
        mut targets: cdp::TargetEvents,
    ) {
        while let Some((method, params)) = targets.recv().await {
            let info = &params["targetInfo"];
            match method.as_str() {
                // Pages oxi opens itself have no opener, and are registered where they are made.
                "Target.targetCreated" if info["type"] == "page" => {
                    if let (Some(target), Some(opener)) =
                        (info["targetId"].as_str(), info["openerId"].as_str())
                    {
                        self.adopt_popup(&browser, target, opener, info["url"].as_str())
                            .await;
                    }
                }
                "Target.targetInfoChanged" => {
                    if let Some(page) = self.page_of_target(&info["targetId"]) {
                        self.spawn_refresh(page);
                    }
                }
                "Target.targetDestroyed" => {
                    if let Some(page) = self.page_of_target(&params["targetId"]) {
                        self.chromium_page_ended(&page).await;
                    }
                }
                _ => {}
            }
        }
        // The browser quit or crashed. After a requested stop there is nothing left to do.
        let mut engine = self.engine.lock().await;
        if engine
            .as_ref()
            .is_some_and(|e| Arc::ptr_eq(&e.browser, &browser))
        {
            *engine = None;
            self.end_chromium_pages();
            self.chromium_stopped();
        }
    }

    async fn adopt_popup(
        self: &Arc<Self>,
        browser: &Arc<cdp::CdpSession>,
        target_id: &str,
        opener_target: &str,
        url: Option<&str>,
    ) {
        let engine = self.engine.lock().await;
        let Some(engine) = engine.as_ref().filter(|e| Arc::ptr_eq(&e.browser, browser)) else {
            return;
        };
        let opener = self.page_of_target(&json!(opener_target));
        let url = url.unwrap_or_default();
        match self.attach_chromium_page(engine, target_id, url).await {
            Ok(page) => {
                self.add_popup(Popup {
                    page: page.id.clone(),
                    opener: opener.as_ref().map(|p| p.id.clone()),
                });
                self.spawn_refresh(page);
            }
            Err(e) => log::warn!("browser: failed attaching to a popup: {e}"),
        }
    }

    fn page_of_target(&self, target_id: &Value) -> Option<Arc<Page>> {
        let target_id = target_id.as_str()?;
        self.registered_pages()
            .into_iter()
            .find(|p| p.chromium().is_some_and(|c| c.target_id == target_id))
    }

    async fn chromium_page_ended(self: &Arc<Self>, page: &Page) {
        if self.remove_page(&page.id).is_some() {
            self.finish_chromium_close(page).await;
        }
    }

    /// Close an already unregistered page in the browser, and stop the browser after its last.
    pub(super) async fn finish_chromium_close(&self, page: &Page) {
        if let Some(cdp) = page.chromium() {
            cdp.close_target().await;
        }
        self.stop_chromium_if_idle().await;
    }

    /// The browser stopped, and its pages with it.
    fn end_chromium_pages(&self) {
        for page in self.registered_pages() {
            if page.chromium().is_some() {
                self.stop_page(&page.id);
            }
        }
    }

    fn chromium_stopped(&self) {
        self.has_engine.store(false, Ordering::Release);
        {
            let mut status = self.status();
            status.running = false;
            status.binary_name = None;
        }
        let _ = self.remote_jpeg_tx.send(None);
        self.request_repaint();
        self.notify_state_changed();
    }

    async fn stop_chromium_if_idle(&self) {
        let mut engine = self.engine.lock().await;
        if self
            .registered_pages()
            .iter()
            .any(|p| p.chromium().is_some())
        {
            return;
        }
        if let Some(chromium) = engine.take() {
            chromium.quit().await;
            self.chromium_stopped();
        }
    }

    pub(super) async fn stop_chromium(&self) {
        let mut engine = self.engine.lock().await;
        self.end_chromium_pages();
        if let Some(chromium) = engine.take() {
            chromium.quit().await;
        }
        self.chromium_stopped();
    }

    pub(super) fn screencast_params(&self, page: &Page) -> ((u32, u32), u8) {
        let (w, h) = page.viewport();
        if self.has_ui() || cfg!(test) {
            ((w, h), LOCAL_SCREENCAST_QUALITY)
        } else {
            (
                (
                    w.min(REMOTE_SCREENCAST_MAX_W),
                    h.min(REMOTE_SCREENCAST_MAX_H),
                ),
                REMOTE_SCREENCAST_QUALITY,
            )
        }
    }

    /// Tell the engine which pages are on screen. Only these, and pages being driven, stream
    /// frames. Cheap enough to call every frame.
    pub fn set_shown(self: &Arc<Self>, shown: &[PageId]) {
        for page in self.registered_pages() {
            let Some(cdp) = page.chromium() else { continue };
            let show = shown.contains(&page.id);
            if cdp.shown.swap(show, Ordering::AcqRel) == show {
                continue;
            }
            let Ok(rt) = crate::runtime::runtime() else {
                continue;
            };
            let draws = self.draws_pages();
            let (size, quality) = self.screencast_params(&page);
            rt.spawn(async move {
                let Some(cdp) = page.chromium() else { return };
                cdp.sync_stream(size, quality, draws).await;
            });
        }
    }

    /// Wait for the page's turn and note that something is driving it.
    pub(super) async fn drive<'a>(
        self: &Arc<Self>,
        page: &Arc<Page>,
        cdp: &'a CdpPage,
    ) -> tokio::sync::MutexGuard<'a, ()> {
        let call = cdp.calls.lock().await;
        self.mark_driven(page);
        call
    }

    fn mark_driven(&self, page: &Arc<Page>) {
        let Some(cdp) = page.chromium() else { return };
        *cdp.driven_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        if cdp.drive_watched.swap(true, Ordering::AcqRel) {
            return;
        }
        let page = Arc::clone(page);
        let draws = self.draws_pages();
        let (size, quality) = self.screencast_params(&page);
        tokio::spawn(async move {
            let Some(cdp) = page.chromium() else { return };
            cdp.sync_stream(size, quality, draws).await;
            while cdp.is_driven() && !page.is_closed() {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            cdp.drive_watched.store(false, Ordering::Release);
            cdp.sync_stream(size, quality, draws).await;
        });
    }

    /// Refresh a page in the background. Requests made while one is running become one more.
    pub(super) fn spawn_refresh(self: &Arc<Self>, page: Arc<Page>) {
        let Some(cdp) = page.chromium() else { return };
        cdp.refresh_again.store(true, Ordering::Release);
        if cdp.refreshing.swap(true, Ordering::AcqRel) {
            return;
        }
        let Ok(rt) = crate::runtime::runtime() else {
            cdp.refreshing.store(false, Ordering::Release);
            return;
        };
        let mgr = Arc::clone(self);
        rt.spawn(async move {
            let Some(cdp) = page.chromium() else { return };
            while cdp.refresh_again.swap(false, Ordering::AcqRel) {
                mgr.refresh_chromium_page(&page, true).await;
            }
            cdp.refreshing.store(false, Ordering::Release);
        });
    }

    /// A load failed: note whether the browser shows its error page for it.
    pub(super) async fn note_error_page(&self, page: &Page) {
        let Some(cdp) = page.chromium() else { return };
        let shown = shows_error_page(&cdp.session).await == Some(true);
        page.state().failed_to_load = shown;
    }

    /// Bring the page's address, title and history up to date, and its picture too when it is
    /// being watched but no stream is delivering frames.
    pub(super) async fn refresh_chromium_page(&self, page: &Page, capture: bool) {
        let Some(cdp) = page.chromium() else { return };
        let history = cdp.history().await;
        // An error page has a title of its own. The browser also replaces one by itself, when the
        // network comes back.
        let may_have_failed = {
            let state = page.state();
            state.first_load_pending || state.failed_to_load
        };
        let error_page = if may_have_failed {
            shows_error_page(&cdp.session).await
        } else {
            Some(false)
        };
        {
            let mut state = page.state();
            match error_page {
                Some(true) => state.failed_to_load = true,
                Some(false) if state.failed_to_load => {
                    state.failed_to_load = false;
                    state.last_error = None;
                }
                _ => {}
            }
            let entries = history.as_ref().and_then(|h| h["entries"].as_array());
            if let (Some(history), Some(entries)) = (&history, entries) {
                let index = history["currentIndex"].as_u64().unwrap_or(0) as usize;
                state.can_go_back = index > 0;
                state.can_go_forward = index + 1 < entries.len();
                let current = &entries.get(index).unwrap_or(&Value::Null);
                let url = current["url"].as_str().unwrap_or("");
                let blank = url == "about:blank" && state.first_load_pending;
                if error_page == Some(false) && !blank {
                    state.title = current["title"].as_str().unwrap_or("").to_string();
                }
                let url = Some(url.to_string())
                    .filter(|u| !u.is_empty())
                    .or_else(|| cdp.session.last_url());
                // A new page is blank until its first address commits; keep showing where it goes.
                if let Some(url) = url
                    && !(url == "about:blank" && state.first_load_pending)
                {
                    state.url = url;
                }
            }
        }
        if capture && self.draws_pages() && cdp.is_watched() && !cdp.session.streaming() {
            let needs_decode = cfg!(test) || self.has_ui();
            let quality = if needs_decode {
                LOCAL_SNAPSHOT_QUALITY
            } else {
                REMOTE_SNAPSHOT_QUALITY
            };
            if let Some(bytes) = cdp.capture_jpeg(quality).await {
                let bytes = Arc::new(bytes);
                if needs_decode {
                    if let Some(frame) = decode_frame(&bytes) {
                        let seq = self.publish_frame(page, frame);
                        if self.should_publish_remote_frame(&page.id) {
                            self.publish_remote_jpeg(bytes, seq);
                        }
                    }
                } else if self.should_publish_remote_frame(&page.id) {
                    let seq = self.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    page.state().frame_seq = seq;
                    self.publish_remote_jpeg(bytes, seq);
                }
            }
        }
        self.request_repaint();
        self.notify_state_changed();
    }
}

/// Whether the document is the browser's own error page. `None` while it can't say.
pub(super) async fn shows_error_page(sess: &cdp::CdpSession) -> Option<bool> {
    let url = super::eval_raw(sess, "location.href").await.ok()?;
    Some(url.as_str()?.starts_with("chrome-error:"))
}

/// Load `url` and wait until its document can be used.
pub(super) async fn navigate_session(sess: &cdp::CdpSession, url: &str) -> Result<(), String> {
    // Errors belong to the page that raised them; without this the new page's snapshot reports
    // every error from earlier pages too.
    let _ = sess.console_and_network(true);
    let nav = sess
        .send_with_timeout(
            "Page.navigate",
            json!({"url": url}),
            Duration::from_secs(25),
        )
        .await?;
    if let Some(err_text) = nav["errorText"].as_str().filter(|e| !e.is_empty()) {
        return Err(format!("navigation failed for `{url}`: {err_text}"));
    }
    wait_for_ready_state(sess, Duration::from_secs(10)).await;
    Ok(())
}

pub(crate) fn decode_frame(bytes: &[u8]) -> Option<FrameImage> {
    let rgba = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(FrameImage {
        width: w as usize,
        height: h as usize,
        rgba: rgba.into_raw(),
    })
}
