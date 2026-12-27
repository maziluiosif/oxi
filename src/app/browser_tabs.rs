//! Browser tabs: web pages in the centre's tab strip, beside chats, files and terminals.
//!
//! The layout keeps each browser tab with its page's last address and title. The link to the
//! engine's page, and what the tab shows around it, are kept here, by worktree root and tab id. A
//! switch of tab or worktree hides a page without stopping it. Closing the tab ends its page, and
//! a page that ends by itself closes its tab. A tab with no address has no page yet: it shows the
//! empty page, and gets one when it is given an address.
//!
//! After a restart, and when the engine stops (a crash, another backend, a profile reset), a tab
//! has an address but no page. The page starts when the tab next comes into view
//! ([`OxiApp::wake_page`]).
//!
//! - [`pages`] starts, follows and ends the pages.
//! - [`placing`] gives a tab to pages oxi didn't open from one: an agent's, and popups.
//! - [`capture`] takes a page's selected text or picture for a chat.
//! - [`view`] draws a tab: its toolbar, console and empty page.
//! - [`keys`] decides which keys a page gets while it has keyboard focus.
//! - [`viewport`] draws a Chromium page and forwards input to it.
//! - [`native`] places native WebViews over the window, and hides them.

mod capture;
mod keys;
mod native;
mod pages;
mod placing;
mod remote;
mod view;
mod viewport;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use eframe::egui;

use super::OxiApp;
use super::layout::{Command, Place, Reveal, TabId, TabKey};
use super::layouts::TabAt;
use crate::browser::agent_pages::OpenedPage;
use crate::browser::{BrowserManager, PageId, PageInfo, Popup};
use capture::Capture;
use pages::{PageEvent, PageLink};
use view::PageView;

/// Every browser tab's page, and what the tab shows around it.
pub(crate) struct BrowserTabs {
    engine: Arc<BrowserManager>,
    tabs: HashMap<TabAt, BrowserTab>,
    /// What background work on pages reports back.
    events: (mpsc::Sender<PageEvent>, mpsc::Receiver<PageEvent>),
    /// What is on its way from a page to a chat. One at a time, as there is one picker.
    capture: Option<Capture>,
    /// Agents' pages and popups still waiting for a tab.
    waiting_agent_pages: Vec<OpenedPage>,
    waiting_popups: Vec<Popup>,
    /// The pages drawn this frame, and where.
    drawn: Vec<(PageId, egui::Rect)>,
    /// Where folders really are, looked up once each: agents of the background server name
    /// their worktree that way.
    real_folders: RefCell<HashMap<PathBuf, PathBuf>>,
    /// State for browser tabs backed by a remote server's Chromium CDP session.
    pub(crate) remote: remote::RemoteTabView,
}

#[derive(Default)]
struct BrowserTab {
    link: PageLink,
    /// What the page was when last looked at, this frame.
    info: Option<PageInfo>,
    /// Why the tab's page couldn't be opened.
    error: Option<String>,
    view: PageView,
}

/// What the strip marks on a browser tab.
#[derive(Clone, Copy, Default)]
pub(crate) struct PageMarks {
    pub(crate) errors: usize,
    /// An agent is working in the page.
    pub(crate) agent_active: bool,
}

impl BrowserTabs {
    pub(crate) fn new(engine: Arc<BrowserManager>) -> Self {
        engine.agents.attach_app();
        Self {
            engine,
            tabs: HashMap::new(),
            events: mpsc::channel(),
            capture: None,
            waiting_agent_pages: Vec::new(),
            waiting_popups: Vec::new(),
            drawn: Vec::new(),
            real_folders: RefCell::default(),
            remote: remote::RemoteTabView::default(),
        }
    }

    /// Whether worktree `root` is the folder an agent calls `named`.
    fn same_folder(&self, root: &Path, named: &Path) -> bool {
        if root == named || root.to_str().is_some_and(|r| Path::new(r.trim()) == named) {
            return true;
        }
        let mut real = self.real_folders.borrow_mut();
        real.entry(root.to_path_buf())
            .or_insert_with(|| root.canonicalize().unwrap_or_else(|_| root.to_path_buf()))
            == named
    }

    pub(crate) fn engine(&self) -> &Arc<BrowserManager> {
        &self.engine
    }

    fn tab(&self, root: &Path, tab: TabId) -> Option<&BrowserTab> {
        self.tabs.get(&(root.to_path_buf(), tab))
    }

    fn entry(&mut self, root: &Path, tab: TabId) -> &mut BrowserTab {
        self.tabs.entry((root.to_path_buf(), tab)).or_default()
    }

    /// The tab that shows `page`.
    fn tab_of(&self, page: &PageId) -> Option<&TabAt> {
        self.tabs
            .iter()
            .find(|(_, tab)| tab.link.page() == Some(page))
            .map(|(at, _)| at)
    }

    pub(crate) fn marks(&self, root: &Path, tab: TabId) -> PageMarks {
        self.tab(root, tab)
            .and_then(|tab| tab.info.as_ref())
            .map_or_else(PageMarks::default, |info| PageMarks {
                errors: info.error_count,
                agent_active: info.agent_active,
            })
    }

    /// Forgets what was drawn, before the window is drawn again.
    pub(crate) fn begin_frame(&mut self) {
        self.drawn.clear();
    }
}

impl OxiApp {
    /// "+" › Browser, ⌥⇧⌘B, a bare `/browser`, the palette and the landing view: an empty page at
    /// the end of the active group, its address bar focused.
    pub(crate) fn new_browser_tab(&mut self) {
        self.open_browser_tab(None, Place::Active);
    }

    /// `/browser <url>` and PDF links: `url` in a new tab, in the other group while split
    /// ([`OxiApp::page_place`]).
    pub(crate) fn open_browser_url(&mut self, url: &str) {
        let url = url.trim();
        let url = (!url.is_empty()).then(|| url.to_owned());
        if let Some(host) = self.browser_remote_host().map(str::to_string)
            && !self.browser_tabs.remote.prefer_local
            && self.remote_browser_supported(&host) == Some(true)
        {
            self.open_browser_tab(None, self.page_place());
            if let Some(u) = url {
                self.remote_browser_action(
                    &host,
                    serde_json::json!({"action": "navigate", "url": u}),
                );
            }
            return;
        }
        self.open_browser_tab(url, self.page_place());
    }

    fn open_browser_tab(&mut self, url: Option<String>, place: Place) {
        if self.conv.no_workspace {
            self.notify_composer("Open a project first: a web page is a tab of a project.");
            return;
        }
        if self.active_layout().is_none() {
            self.notify_composer("This project's tabs are still loading. Try again in a moment.");
            return;
        }
        let open = Command::OpenBrowser {
            url,
            place,
            reveal: Reveal::Focus,
        };
        self.apply_layout(self.conv.active_workspace, open);
        self.focus_active_view_next_frame();
    }

    /// Brings browser tab `tab` of the active worktree to the front.
    pub(crate) fn show_browser_tab(&mut self, tab: TabId) {
        self.apply_layout(self.conv.active_workspace, Command::Focus(tab));
        self.focus_active_view_next_frame();
    }

    /// The browser tab in front of the active worktree: its focused group's active tab.
    pub(crate) fn browser_tab_in_front(&self) -> Option<TabId> {
        match self.front_tab()? {
            (tab, TabKey::Browser) => Some(tab),
            _ => None,
        }
    }

    /// Takes keyboard focus for the browser tab in front when next drawn: the address bar's on an
    /// empty page. `false` when no browser tab is in front.
    pub(crate) fn focus_browser_tab_in_front(&mut self) -> bool {
        let Some(tab) = self.browser_tab_in_front() else {
            return false;
        };
        let root = self.layout_root(self.conv.active_workspace);
        let empty = self.browser_tab_url(&root, tab).is_none();
        let entry = self.browser_tabs.entry(&root, tab);
        entry.view.focus_next_frame(empty && entry.link.is_none());
        true
    }

    /// The user clicked into the page of browser tab `tab`: its group comes to the front.
    fn focus_group_of(&mut self, tab: TabId) {
        let group = self.active_layout().and_then(|layout| layout.group_of(tab));
        if let Some(group) = group {
            self.focus_group(group);
        }
    }

    /// The last address of browser tab `tab`'s page.
    fn browser_tab_url(&self, root: &Path, tab: TabId) -> Option<String> {
        let tab = self.layouts.store.layout(root)?.tab(tab)?;
        tab.url().map(str::to_owned)
    }

    /// What browser tab `tab` of workspace `wi` is called: its page's title, else its address,
    /// else "New Tab".
    pub(crate) fn browser_tab_title(&self, wi: usize, tab: TabId) -> String {
        self.layouts
            .store
            .layout(&self.layout_root(wi))
            .and_then(|layout| {
                let tab = layout.tab(tab)?;
                tab.title().or(tab.url())
            })
            .unwrap_or("New Tab")
            .to_owned()
    }

    /// Every frame, before anything is drawn: brings the tabs and the engine's pages in step.
    pub(crate) fn sync_browser_tabs(&mut self, ctx: &egui::Context) {
        let engine = Arc::clone(&self.browser_tabs.engine);
        engine.set_repaint_ctx(ctx.clone());
        engine.set_backend(self.conv.settings.browser_backend);
        engine.set_custom_binary_path(&self.conv.settings.browser_binary_path);
        engine.set_gui_window_visible(!native::minimized(ctx));
        // In this order: a popup needs the tab of the page that opened it.
        self.take_page_events();
        self.start_tabs_for_agents();
        self.place_agent_pages(ctx);
        self.place_popups();
        self.follow_pages(ctx);
        self.follow_capture(ctx);
        self.sync_remote_browser_subscription(ctx);
        self.tell_agents();
    }
}

#[cfg(test)]
pub(crate) mod tests;
