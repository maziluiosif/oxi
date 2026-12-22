//! The one page the Browser panel and the agent tools work on together.
//!
//! The engine has no current page. This is where the panel's strip keeps the tab it has selected,
//! and what a tool call that names no page acts on.

use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::Mutex as AsyncMutex;

use super::{BrowserManager, PageId};

#[derive(Default)]
struct Selection {
    page: Option<PageId>,
    /// The pages that were open when last looked at, to find the neighbour of one that closed.
    order: Vec<PageId>,
}

#[derive(Default)]
pub(crate) struct SelectedPage {
    selection: Mutex<Selection>,
    /// Two calls that find no page open one between them, not one each.
    opening: AsyncMutex<()>,
}

impl SelectedPage {
    pub(crate) fn shared() -> &'static Self {
        static SHARED: OnceLock<SelectedPage> = OnceLock::new();
        SHARED.get_or_init(Self::default)
    }

    /// The selected page, after catching up with pages that opened or closed by themselves: a
    /// native popup is selected, and a closed page gives way to its neighbour.
    pub(crate) fn current(&self, mgr: &BrowserManager) -> Option<PageId> {
        let mut selection = self.selection.lock().unwrap_or_else(|e| e.into_inner());
        let popups = mgr.take_popups();
        let open: Vec<PageId> = mgr.pages().into_iter().map(|p| p.id).collect();
        if mgr.use_native_webview()
            && let Some(popup) = popups.into_iter().rfind(|p| open.contains(&p.page))
        {
            selection.page = Some(popup.page);
        }
        if !selection.page.as_ref().is_some_and(|p| open.contains(p)) {
            let at = selection
                .page
                .as_ref()
                .and_then(|p| selection.order.iter().position(|o| o == p))
                .unwrap_or(0);
            let (before, after) = selection.order.split_at(at);
            selection.page = after
                .iter()
                .chain(before.iter().rev())
                .find(|p| open.contains(p))
                .or(open.first())
                .cloned();
        }
        selection.order = open;
        selection.page.clone()
    }

    pub(crate) fn select(&self, mgr: &BrowserManager, page: PageId) {
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .page = Some(page);
        mgr.request_repaint();
    }

    /// Open a page and select it, without waiting for it to load.
    pub(crate) async fn open(
        &self,
        mgr: &Arc<BrowserManager>,
        url: Option<&str>,
    ) -> Result<PageId, String> {
        let page = mgr.open_page(url).await?;
        self.select(mgr, page.clone());
        Ok(page)
    }

    /// The selected page, or a new blank one when none is open.
    pub(crate) async fn current_or_open(
        &self,
        mgr: &Arc<BrowserManager>,
    ) -> Result<PageId, String> {
        let _opening = self.opening.lock().await;
        match self.current(mgr) {
            Some(page) => Ok(page),
            None => self.open(mgr, None).await,
        }
    }

    /// Load `url` in the selected page, or in a new one when none is open, after passing that page
    /// to `on_page`. Returns the page's snapshot.
    pub(crate) async fn navigate(
        &self,
        mgr: &Arc<BrowserManager>,
        url: &str,
        on_page: impl FnOnce(&PageId),
    ) -> Result<String, String> {
        let (page, opened) = {
            let _opening = self.opening.lock().await;
            match self.current(mgr) {
                Some(page) => (page, false),
                None => (self.open(mgr, Some(url)).await?, true),
            }
        };
        on_page(&page);
        if opened {
            mgr.wait_loaded(&page).await?;
            mgr.snapshot(&page).await
        } else {
            mgr.navigate(&page, url).await
        }
    }
}
