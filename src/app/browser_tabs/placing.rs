//! Giving a tab to pages that oxi didn't open from one: an agent's, and popups.

use super::super::OxiApp;
use super::super::layout::{Command, Effect, Place, Reveal, TabId};
use super::TabAt;
use crate::browser::{PageId, Popup};

impl OxiApp {
    /// A page an agent opened gets a background tab at the end of the active group, in the
    /// worktree in front as it opens.
    pub(super) fn place_agent_pages(&mut self) {
        let mut pages = std::mem::take(&mut self.browser_tabs.waiting_agent_pages);
        pages.extend(self.browser_tabs.engine.agents.take_opened());
        for page in pages {
            if !self.page_is_open(&page) {
                continue;
            }
            if self.active_layout().is_none() {
                self.browser_tabs.waiting_agent_pages.push(page);
                continue;
            }
            let wi = self.conv.active_workspace;
            self.open_tab_for_page(wi, page, Place::Active, Reveal::Background);
        }
    }

    /// A popup gets a tab right after the page that opened it, in front if that page was. One
    /// whose page is gone gets a background tab in the worktree in front.
    pub(super) fn place_popups(&mut self) {
        let mut popups = std::mem::take(&mut self.browser_tabs.waiting_popups);
        popups.extend(self.browser_tabs.engine.take_popups());
        for popup in popups {
            if !self.page_is_open(&popup.page) {
                continue;
            }
            match self.popup_opener(&popup) {
                Some((wi, opener, in_front)) => {
                    let reveal = if in_front {
                        Reveal::Front
                    } else {
                        Reveal::Background
                    };
                    let had_focus = wi == self.conv.active_workspace
                        && self.browser_tab_in_front() == Some(opener);
                    self.open_tab_for_page(wi, popup.page, Place::After(opener), reveal);
                    if had_focus {
                        self.focus_active_view_next_frame();
                    }
                }
                // Its own tab is still on the way, or this worktree's tabs are.
                None if self.active_layout().is_none()
                    || popup.opener.as_ref().is_some_and(|p| self.page_is_open(p)) =>
                {
                    self.browser_tabs.waiting_popups.push(popup);
                }
                None => {
                    let wi = self.conv.active_workspace;
                    self.open_tab_for_page(wi, popup.page, Place::Active, Reveal::Background);
                }
            }
        }
    }

    /// The workspace and tab of the page that opened `popup`, and whether that tab is in front of
    /// its group.
    fn popup_opener(&self, popup: &Popup) -> Option<(usize, TabId, bool)> {
        let (root, tab): &TabAt = self.browser_tabs.tab_of(popup.opener.as_ref()?)?;
        let layout = self.layouts.store.layout(root)?;
        let group = layout.group(layout.group_of(*tab)?)?;
        Some((self.workspace_at(root)?, *tab, group.active() == Some(*tab)))
    }

    fn page_is_open(&self, page: &PageId) -> bool {
        self.browser_tabs.engine.page_snapshot(page).is_some()
    }

    /// A new tab of workspace `wi` for `page`, which is open already.
    fn open_tab_for_page(&mut self, wi: usize, page: PageId, place: Place, reveal: Reveal) {
        // Without the address, or the tab would start a page of its own.
        let open = Command::OpenBrowser {
            url: None,
            place,
            reveal,
        };
        let root = self.layout_root(wi);
        for effect in self.apply_layout(wi, open) {
            if let Effect::BrowserOpened(tab) = effect {
                self.link_page(&root, tab, page.clone());
            }
        }
    }
}
