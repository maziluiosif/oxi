//! Starting, following and ending the pages behind browser tabs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;

use super::super::OxiApp;
use super::super::layout::{Command, TabId};
use super::{BrowserTab, BrowserTabs, TabAt};
use crate::browser::{BrowserManager, PageId, PageInfo, discovery};

/// A browser tab's page in the engine.
#[derive(Default)]
pub(super) enum PageLink {
    /// The tab is empty, or its page hasn't started or couldn't.
    #[default]
    None,
    /// The engine is opening it. `then` is an address given meanwhile.
    Opening {
        then: Option<String>,
    },
    Open(PageId),
}

impl PageLink {
    pub(super) fn page(&self) -> Option<&PageId> {
        match self {
            Self::Open(page) => Some(page),
            _ => None,
        }
    }

    pub(super) fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}

/// What background work on a page reports back to its tab.
pub(super) enum PageEvent {
    Opened(TabAt, Result<PageId, String>),
    /// A line to show in the tab for a moment.
    Notice(TabAt, String),
}

/// Runs `work` on one page in the background. A failure shows on that page.
pub(super) fn page_action<F, Fut>(engine: &Arc<BrowserManager>, page: &PageId, work: F)
where
    F: FnOnce(Arc<BrowserManager>, PageId) -> Fut + Send + 'static,
    Fut: Future<Output = Result<(), String>> + Send + 'static,
{
    let id = page.clone();
    engine.spawn_ui_action(Some(page), move |engine| work(engine, id));
}

impl BrowserTab {
    /// The engine stopped, and this tab's page with it. It isn't started again until the tab
    /// next comes into view, or a page that crashes the browser would do so for ever.
    fn engine_stopped(&mut self) {
        self.link = PageLink::None;
        self.info = None;
        self.view.drop_picture();
        self.error =
            Some("The browser stopped, and this page with it. Reload to open it again.".to_owned());
    }
}

impl BrowserTabs {
    pub(super) fn close_page(&self, page: &PageId) {
        page_action(&self.engine, page, |engine, id| async move {
            engine.close_page(&id).await
        });
    }

    /// The tab closed: its page ends. One still opening is closed when it arrives.
    pub(crate) fn end_page(&mut self, root: &Path, tab: TabId) {
        if let Some(tab) = self.tabs.remove(&(root.to_path_buf(), tab))
            && let Some(page) = tab.link.page()
        {
            self.close_page(page);
        }
    }

    /// Ends the pages of worktrees that were removed.
    pub(crate) fn retain_roots(&mut self, roots: &[PathBuf]) {
        let gone: Vec<TabAt> = self
            .tabs
            .keys()
            .filter(|(root, _)| !roots.contains(root))
            .cloned()
            .collect();
        for (root, tab) in gone {
            self.end_page(&root, tab);
        }
    }

    /// Opens `url` as the tab's page, in the background.
    fn start_page(&mut self, root: &Path, tab: TabId, url: String) {
        let at = (root.to_path_buf(), tab);
        let entry = self.tabs.entry(at.clone()).or_default();
        entry.link = PageLink::Opening { then: None };
        entry.error = None;
        let events = self.events.0.clone();
        self.engine.spawn_ui_action(None, |engine| async move {
            let opened = engine.open_page(Some(&url)).await;
            let _ = events.send(PageEvent::Opened(at, opened));
            engine.request_repaint();
            Ok(())
        });
    }
}

impl OxiApp {
    /// Browser tab `tab` of workspace `wi` is new, or came back through ⌘⇧T: its page starts, if
    /// it has an address. A tab made for a page that exists already is opened without one, and
    /// linked by [`OxiApp::link_page`].
    pub(crate) fn browser_tab_opened(&mut self, wi: usize, tab: TabId) {
        self.wake_page(&self.layout_root(wi), tab);
    }

    /// Starts browser tab `tab`'s page at its last address, without showing the tab. Does nothing
    /// for a tab that has a page or is getting one, or has no address.
    ///
    /// A tab that came back after a restart, or whose engine stopped, has no page until this:
    /// it runs when the tab comes into view, and when an agent switches to it.
    pub(crate) fn wake_page(&mut self, root: &Path, tab: TabId) {
        let url = self.browser_tab_url(root, tab);
        if self.browser_tabs.entry(root, tab).link.is_none()
            && let Some(url) = url
        {
            self.browser_tabs.start_page(root, tab, url);
        }
    }

    /// Browser tab `tab` shows `page`, which the engine has open.
    pub(super) fn link_page(&mut self, root: &Path, tab: TabId, page: PageId) {
        self.browser_tabs.entry(root, tab).link = PageLink::Open(page);
    }

    /// Loads `address` in browser tab `tab`, starting its page if it has none.
    pub(super) fn load_in_tab(&mut self, root: &Path, tab: TabId, address: &str) {
        let engine = Arc::clone(&self.browser_tabs.engine);
        let address = address.to_owned();
        let last_url = self.browser_tab_url(root, tab);
        match &mut self.browser_tabs.entry(root, tab).link {
            PageLink::Open(page) => page_action(&engine, page, |engine, id| async move {
                engine.navigate(&id, &address).await.map(|_| ())
            }),
            PageLink::Opening { then } => *then = Some(address),
            PageLink::None => {
                // Kept already, so a page that can't start can be tried again.
                if let Ok(url) = discovery::sanitize_url(&address)
                    && last_url.as_ref() != Some(&url)
                    && self
                        .layouts
                        .store
                        .set_browser_page(root, tab, Some(url), None)
                {
                    self.layouts.changed();
                }
                self.browser_tabs.start_page(root, tab, address);
            }
        }
    }

    pub(super) fn take_page_events(&mut self) {
        while let Ok(event) = self.browser_tabs.events.1.try_recv() {
            match event {
                PageEvent::Notice(at, text) => {
                    if let Some(tab) = self.browser_tabs.tabs.get_mut(&at) {
                        tab.view.notify(text);
                    }
                }
                PageEvent::Opened(at, opened) => self.page_opened(&at, opened),
            }
        }
    }

    fn page_opened(&mut self, at: &TabAt, opened: Result<PageId, String>) {
        let link = self
            .browser_tabs
            .tabs
            .get_mut(at)
            .map(|tab| (&mut tab.link, &mut tab.error));
        let Some((link @ PageLink::Opening { .. }, error)) = link else {
            // The tab closed while its page was opening.
            if let Ok(page) = opened {
                self.browser_tabs.close_page(&page);
            }
            return;
        };
        let PageLink::Opening { then } = std::mem::take(link) else {
            return;
        };
        match opened {
            Ok(page) => *link = PageLink::Open(page),
            Err(e) => *error = Some(e),
        }
        if let Some(address) = then {
            self.load_in_tab(&at.0, at.1, &address);
        }
    }

    /// Takes over each page's address and title, and closes the tabs of pages that ended. A page
    /// that ended with the engine leaves its tab, to load again when it next comes into view.
    pub(super) fn follow_pages(&mut self, ctx: &egui::Context) {
        let pages: HashMap<PageId, PageInfo> = self
            .browser_tabs
            .engine
            .pages()
            .into_iter()
            .map(|page| (page.id.clone(), page))
            .collect();
        let mut ended = Vec::new();
        let mut changed = false;
        let mut agent_active = false;
        let BrowserTabs {
            engine,
            tabs,
            drawn,
            ..
        } = &mut self.browser_tabs;
        for (at, tab) in tabs {
            let Some(id) = tab.link.page() else { continue };
            if !drawn.iter().any(|(page, _)| page == id) {
                tab.view.drop_picture();
            }
            let Some(info) = pages.get(id) else {
                if engine.stopped_with_engine(id) {
                    tab.engine_stopped();
                    continue;
                }
                ended.push(at.clone());
                continue;
            };
            let url = Some(info.url.clone()).filter(|url| url != "about:blank");
            let saved = self.layouts.store.layout(&at.0).and_then(|l| l.tab(at.1));
            let title = match &url {
                None => None,
                // Its own title comes once it has loaded.
                Some(url) if info.title.is_empty() || info.failed_to_load => saved
                    .filter(|tab| tab.url() == Some(url))
                    .and_then(|tab| tab.title())
                    .map(str::to_owned),
                Some(_) => Some(info.title.clone()),
            };
            changed |= self.layouts.store.set_browser_page(&at.0, at.1, url, title);
            agent_active |= info.agent_active;
            tab.info = Some(info.clone());
        }
        if changed {
            self.layouts.changed();
        }
        if agent_active {
            // The marker goes away a while after the agent's last call.
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        for (root, tab) in ended {
            self.page_ended(&root, tab);
        }
    }

    /// A page ended by itself, or an agent closed it: its tab closes, pinned or not. Nobody
    /// loses focus over a tab that wasn't in front.
    fn page_ended(&mut self, root: &Path, tab: TabId) {
        self.browser_tabs.tabs.remove(&(root.to_path_buf(), tab));
        let Some(wi) = self.workspace_at(root) else {
            return;
        };
        let in_front = wi == self.conv.active_workspace && self.browser_tab_in_front() == Some(tab);
        if self.tab_pinned(wi, tab) {
            self.apply_layout(wi, Command::Unpin(tab));
        }
        if in_front {
            self.close_tabs(wi, Command::close(tab));
        } else {
            self.apply_layout(wi, Command::close(tab));
            self.follow_layout();
        }
    }

    /// The workspace whose layout is kept under `root`.
    pub(super) fn workspace_at(&self, root: &Path) -> Option<usize> {
        (0..self.conv.workspaces.len()).find(|&wi| self.layout_root(wi) == root)
    }
}
