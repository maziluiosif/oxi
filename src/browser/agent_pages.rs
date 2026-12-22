//! Which page an agent's tool calls act on.
//!
//! The engine has no current page. All agents share one here, until each chat has its own
//! (ticket 35). It is only ever a page an agent opened, switched to, or got as a popup from one
//! of those, so a call never navigates a page the user opened for themselves.
//!
//! A page opened here has no tab yet: the app takes it with [`AgentPages::take_opened`] and gives
//! it one.

use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::Mutex as AsyncMutex;

use super::{BrowserManager, PageId};

#[derive(Default)]
struct State {
    /// The pages agents have worked in that are still open, the current one last. When it
    /// closes, the one before is current again, as a login popup leads back to its page.
    used: Vec<PageId>,
    /// Every popup already open when last looked. A later one from the current page is followed.
    popups_seen: Vec<PageId>,
    /// Pages agents opened that the app has not given a tab yet.
    opened: Vec<PageId>,
}

#[derive(Default)]
pub(crate) struct AgentPages {
    state: Mutex<State>,
    /// Two calls that find no page open one between them, not one each.
    opening: AsyncMutex<()>,
}

impl AgentPages {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The current page, if there is one. A popup it opened since the last look takes over.
    pub(crate) fn current(&self, mgr: &BrowserManager) -> Option<PageId> {
        let mut state = self.state();
        let pages = mgr.pages();
        state.used.retain(|id| pages.iter().any(|p| p.id == *id));
        let popup = state.used.last().and_then(|current| {
            pages
                .iter()
                .rfind(|p| p.opener.as_ref() == Some(current) && !state.popups_seen.contains(&p.id))
        });
        if let Some(popup) = popup {
            state.used.push(popup.id.clone());
        }
        state.popups_seen = pages
            .into_iter()
            .filter(|p| p.opener.is_some())
            .map(|p| p.id)
            .collect();
        state.used.last().cloned()
    }

    /// Make `page` the current one.
    pub(crate) fn select(&self, mgr: &BrowserManager, page: PageId) {
        // Popups that are open already are not news from it.
        self.current(mgr);
        let mut state = self.state();
        state.used.retain(|id| *id != page);
        state.used.push(page);
    }

    /// Open a page and make it the current one, without waiting for it to load.
    pub(crate) async fn open(
        &self,
        mgr: &Arc<BrowserManager>,
        url: Option<&str>,
    ) -> Result<PageId, String> {
        let page = mgr.open_page(url).await?;
        self.select(mgr, page.clone());
        {
            let mut state = self.state();
            // Nothing takes them where there is no app.
            state.opened.retain(|id| mgr.page_snapshot(id).is_some());
            state.opened.push(page.clone());
        }
        mgr.request_repaint();
        Ok(page)
    }

    /// The pages agents opened since the last call, which have no tab yet.
    pub(crate) fn take_opened(&self) -> Vec<PageId> {
        std::mem::take(&mut self.state().opened)
    }

    /// The current page, or a new blank one when there is none.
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

    /// Load `url` in the current page, or in a new one when there is none, after passing that
    /// page to `on_page`. Returns the page's snapshot.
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
