//! One browser page: its identity, everything known about it, and the backend that runs it.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::cdp::{ConsoleEntry, NetworkError};
use super::chromium::CdpPage;
use super::webview::NativePage;

/// How long an agent still counts as working in a page after its last call there ended.
pub(super) const ACTIVITY_SHOWN_FOR: Duration = Duration::from_secs(8);

/// Names one page for as long as oxi runs. Ids are never reused, so a stale one is an error
/// rather than some other page.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PageId(String);

impl PageId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

impl fmt::Display for PageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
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
    /// The call hasn't ended yet.
    pub running: bool,
    pub updated_at: Instant,
}

/// The light summary used to list pages.
#[derive(Debug, Clone)]
pub struct PageInfo {
    pub id: PageId,
    pub url: String,
    pub title: String,
    /// The page that opened this one by itself.
    pub opener: Option<PageId>,
    pub error_count: usize,
    /// An agent is working in it, or just was.
    pub agent_active: bool,
    /// Its address couldn't be loaded, so the title is not that of the page there.
    pub failed_to_load: bool,
}

/// Everything needed to draw one page, without waiting on the browser.
#[derive(Debug, Clone)]
pub struct PageSnapshot {
    pub url: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport_w: u32,
    pub viewport_h: u32,
    /// Changes with every new frame, and never repeats across pages.
    pub frame_seq: u64,
    pub frame: Option<Arc<FrameImage>>,
    pub console_logs: Vec<ConsoleEntry>,
    pub network_errors: Vec<NetworkError>,
    pub error_count: usize,
    pub agent_activity: Option<AgentBrowserActivity>,
    pub last_error: Option<String>,
}

/// A page that another page opened (`window.open`, `target=_blank`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Popup {
    pub page: PageId,
    /// `None` when the page that asked has already closed.
    pub opener: Option<PageId>,
}

#[derive(Default)]
pub(super) struct PageState {
    pub url: String,
    pub title: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport_w: u32,
    pub viewport_h: u32,
    pub frame_seq: u64,
    pub frame: Option<Arc<FrameImage>>,
    pub agent_activity: Option<AgentBrowserActivity>,
    pub last_error: Option<String>,
    /// Still on its way to the address it was opened with.
    pub first_load_pending: bool,
    /// The engine shows an error page, or nothing, in place of the address.
    pub failed_to_load: bool,
    pub opener: Option<PageId>,
}

impl PageState {
    /// What an agent is doing in the page, until a while after its last call ended.
    fn shown_activity(&self) -> Option<&AgentBrowserActivity> {
        self.agent_activity
            .as_ref()
            .filter(|a| a.running || a.updated_at.elapsed() <= ACTIVITY_SHOWN_FOR)
    }
}

pub(super) enum PageBackend {
    Native(NativePage),
    Chromium(CdpPage),
}

pub(crate) struct Page {
    pub(super) id: PageId,
    pub(super) backend: PageBackend,
    state: Mutex<PageState>,
    /// See [`super::BrowserManager::hide_except`].
    hidden: watch::Sender<bool>,
    closed: AtomicBool,
}

impl Page {
    pub(super) fn new(id: PageId, backend: PageBackend, state: PageState) -> Self {
        Self {
            id,
            backend,
            state: Mutex::new(state),
            hidden: watch::Sender::new(false),
            closed: AtomicBool::new(false),
        }
    }

    pub(super) fn state(&self) -> MutexGuard<'_, PageState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn native(&self) -> Result<&NativePage, String> {
        match &self.backend {
            PageBackend::Native(native) => Ok(native),
            PageBackend::Chromium(_) => Err(format!("page `{}` is not a native WebView", self.id)),
        }
    }

    pub(super) fn chromium(&self) -> Option<&CdpPage> {
        match &self.backend {
            PageBackend::Chromium(cdp) => Some(cdp),
            PageBackend::Native(_) => None,
        }
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub(super) fn set_hidden(&self, hidden: bool) {
        self.hidden.send_replace(hidden);
    }

    /// Waits while the page is hidden, unless it closes.
    pub(super) async fn until_shown(&self) {
        let mut hidden = self.hidden.subscribe();
        let _ = hidden.wait_for(|hidden| !hidden || self.is_closed()).await;
    }

    /// Fail everything still waiting on this page.
    pub(super) fn end(&self) {
        self.closed.store(true, Ordering::Release);
        // Has `until_shown` look again.
        self.hidden.send_modify(|_| {});
        match &self.backend {
            PageBackend::Native(native) => native.end(),
            PageBackend::Chromium(cdp) => cdp.session.close(),
        }
    }

    /// The result of a call on this page, naming the real cause when the page closed under it.
    pub(super) fn outcome<T>(&self, result: Result<T, String>) -> Result<T, String> {
        match result {
            Err(_) if self.is_closed() => Err(format!("page `{}` was closed", self.id)),
            other => other,
        }
    }

    /// Like [`Self::outcome`], for a call that loads something: the page shows its error, or
    /// drops the one from before.
    pub(super) fn loaded<T>(&self, result: Result<T, String>) -> Result<T, String> {
        self.state().last_error = result.as_ref().err().cloned();
        self.outcome(result)
    }

    pub(super) fn console_and_network(
        &self,
        clear: bool,
    ) -> (Vec<ConsoleEntry>, Vec<NetworkError>) {
        match &self.backend {
            PageBackend::Native(native) => native.console_and_network(clear),
            PageBackend::Chromium(cdp) => cdp.session.console_and_network(clear),
        }
    }

    pub(super) fn error_count(&self) -> usize {
        match &self.backend {
            PageBackend::Native(native) => native.error_count(),
            PageBackend::Chromium(cdp) => cdp.session.error_count(),
        }
    }

    pub(super) fn viewport(&self) -> (u32, u32) {
        let state = self.state();
        (state.viewport_w, state.viewport_h)
    }

    pub(super) fn info(&self) -> PageInfo {
        let error_count = self.error_count();
        let state = self.state();
        PageInfo {
            id: self.id.clone(),
            url: state.url.clone(),
            title: state.title.clone(),
            opener: state.opener.clone(),
            error_count,
            agent_active: state.shown_activity().is_some(),
            failed_to_load: state.failed_to_load,
        }
    }

    pub(super) fn snapshot(&self) -> PageSnapshot {
        let (console_logs, network_errors) = self.console_and_network(false);
        let error_count = self.error_count();
        let state = self.state();
        PageSnapshot {
            url: state.url.clone(),
            can_go_back: state.can_go_back,
            can_go_forward: state.can_go_forward,
            viewport_w: state.viewport_w,
            viewport_h: state.viewport_h,
            frame_seq: state.frame_seq,
            frame: state.frame.clone(),
            console_logs,
            network_errors,
            error_count,
            agent_activity: state.shown_activity().cloned(),
            last_error: state.last_error.clone(),
        }
    }
}
