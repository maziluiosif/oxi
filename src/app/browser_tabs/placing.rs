//! Giving a tab to pages that oxi didn't open from one: an agent's, and popups.

use std::path::Path;

use eframe::egui;

use super::super::OxiApp;
use super::super::layout::{
    ChatRef, Command, Effect, GroupId, Layout, Place, Reveal, TabId, TabKey,
};
use super::TabAt;
use crate::browser::agent_pages::{AppChat, AppTab, AppView};
use crate::browser::chat_identity::ChatIdentity;
use crate::browser::{PageId, Popup};
use crate::model::ChatId;

/// What agents call a tab whose page hasn't started. Tab ids are never reused in a worktree.
fn agent_tab_name(tab: TabId) -> String {
    format!("tab-{}", tab.number())
}

impl OxiApp {
    /// A page an agent opened gets a tab in its chat's worktree, which stays behind if it is.
    /// While split it comes to the front of the group the chat isn't in, if the user wants that;
    /// otherwise it is a background tab at the end of the chat's group. It never takes focus.
    pub(super) fn place_agent_pages(&mut self, ctx: &egui::Context) {
        let mut pages = std::mem::take(&mut self.browser_tabs.waiting_agent_pages);
        pages.extend(self.browser_tabs.engine.agents.take_opened());
        for opened in pages {
            if !self.page_is_open(&opened.page) {
                continue;
            }
            let wi = match &opened.worktree {
                Some(root) => self.workspace_at(root),
                None => Some(self.conv.active_workspace),
            };
            let Some(wi) = wi else {
                // Its worktree was removed meanwhile, and every page needs a tab.
                self.browser_tabs.close_page(&opened.page);
                continue;
            };
            if !self.layouts.is_loaded(&self.layout_root(wi)) {
                self.browser_tabs.waiting_agent_pages.push(opened);
                continue;
            }
            let (place, reveal) = self.agent_page_place(ctx, wi, opened.chat.as_deref());
            self.open_tab_for_page(wi, opened.page, place, reveal);
        }
    }

    /// Where a page opened by `chat` of workspace `wi` goes.
    fn agent_page_place(
        &self,
        ctx: &egui::Context,
        wi: usize,
        chat: Option<&str>,
    ) -> (Place, Reveal) {
        let end_of_active = (Place::Active, Reveal::Background);
        let Some(layout) = self.layouts.store.layout(&self.layout_root(wi)) else {
            return end_of_active;
        };
        let chat_group = chat
            .and_then(|name| self.chat_named(wi, name))
            .and_then(|si| {
                let new = ChatRef::InMemory(self.conv.workspaces[wi].sessions[si].chat_id.raw());
                layout
                    .find(&TabKey::Chat(self.tab_chat_ref(wi, si)))
                    // It was saved just now, and its tab hasn't followed yet.
                    .or_else(|| layout.find(&TabKey::Chat(new)))
            })
            .and_then(|tab| layout.group_of(tab));
        let Some(chat_group) = chat_group else {
            return end_of_active;
        };
        let other = layout.groups().into_iter().find(|g| *g != chat_group);
        match other {
            Some(other)
                if self.conv.settings.browser_auto_open
                    && !self.user_works_in(ctx, wi, layout, other) =>
            {
                (Place::In(other), Reveal::Front)
            }
            _ => (Place::In(chat_group), Reveal::Background),
        }
    }

    /// Whether the user is typing in `group`, or in a web page there. What it shows must stay, or
    /// the keyboard would go nowhere.
    fn user_works_in(
        &self,
        ctx: &egui::Context,
        wi: usize,
        layout: &Layout,
        group: GroupId,
    ) -> bool {
        wi == self.conv.active_workspace
            && layout.active_group() == group
            && (self.browser_tab_in_front().is_some()
                || ctx.memory(|memory| memory.focused()).is_some())
    }

    /// The row of workspace `wi` whose chat is `name` (see `ChatIdentity::chat`).
    fn chat_named(&self, wi: usize, name: &str) -> Option<usize> {
        let sessions = &self.conv.workspaces[wi].sessions;
        match ChatId::from_unsaved_key(name) {
            Some(id) => sessions.iter().position(|s| s.chat_id == id),
            None => sessions
                .iter()
                .position(|s| s.session_file.as_deref() == Some(name)),
        }
    }

    /// The chat an agent's call names. `None` unless this app has it in the worktree it names:
    /// what a call says about itself comes from another process.
    fn agent_chat(&self, who: &ChatIdentity) -> Option<AppChat> {
        let skip = usize::from(self.conv.no_workspace);
        (skip..self.conv.workspaces.len()).find_map(|wi| {
            let si = self.chat_named(wi, &who.chat)?;
            let worktree = self.layout_root(wi);
            if !self.browser_tabs.same_folder(&worktree, &who.worktree) {
                return None;
            }
            let session = &self.conv.workspaces[wi].sessions[si];
            let name = session
                .session_file
                .clone()
                .unwrap_or_else(|| session.chat_id.unsaved_key());
            Some(AppChat { name, worktree })
        })
    }

    /// Tells the agents' side what is open, and which chat is where. Call once every page that
    /// can has its tab.
    pub(super) fn tell_agents(&self) {
        let active = self
            .active_layout()
            .filter(|_| !self.conv.no_workspace)
            .map(|_| self.layout_root(self.conv.active_workspace));
        let mut tabs = Vec::new();
        for wi in 0..self.conv.workspaces.len() {
            let root = self.layout_root(wi);
            for tab in self.browser_tabs_of(&root) {
                let state = self.browser_tabs.tab(&root, tab);
                let page = state.and_then(|tab| tab.link.page()).cloned();
                let url = self.browser_tab_url(&root, tab);
                if page.is_none() && url.is_none() {
                    // An empty tab: nothing to work in.
                    continue;
                }
                tabs.push(AppTab {
                    name: agent_tab_name(tab),
                    page,
                    url: url.unwrap_or_default(),
                    title: self.browser_tab_title(wi, tab),
                    error: state.and_then(|tab| tab.error.clone()),
                    worktree: root.clone(),
                });
            }
        }
        let engine = &self.browser_tabs.engine;
        engine
            .agents
            .follow_app(engine, AppView { active, tabs }, |who| self.agent_chat(who));
    }

    /// Starts the pages of tabs that agents switched to.
    pub(super) fn start_tabs_for_agents(&mut self) {
        for (root, name) in self.browser_tabs.engine.agents.take_wanted_tabs() {
            let mut tabs = self.browser_tabs_of(&root).into_iter();
            if let Some(tab) = tabs.find(|tab| agent_tab_name(*tab) == name) {
                self.start_tab_page(&root, tab);
            }
        }
    }

    /// The browser tabs of the worktree at `root`.
    fn browser_tabs_of(&self, root: &Path) -> Vec<TabId> {
        let Some(layout) = self.layouts.store.layout(root) else {
            return Vec::new();
        };
        let groups = layout.groups().into_iter();
        groups
            .filter_map(|group| layout.group(group))
            .flat_map(|group| group.tabs().iter().copied())
            .filter(|tab| {
                layout
                    .tab(*tab)
                    .is_some_and(|tab| *tab.key() == TabKey::Browser)
            })
            .collect()
    }

    /// A popup gets a tab right after the page that opened it, in front if that page was. One
    /// whose page is gone gets a background tab in the worktree in front. One that an agent
    /// caused never replaces the tab the user is in.
    pub(super) fn place_popups(&mut self) {
        let mut popups = std::mem::take(&mut self.browser_tabs.waiting_popups);
        popups.extend(self.browser_tabs.engine.take_popups());
        for popup in popups {
            if !self.page_is_open(&popup.page) {
                continue;
            }
            match self.popup_opener(&popup) {
                Some((wi, opener, in_front)) => {
                    let engine = &self.browser_tabs.engine;
                    let agents = engine.agents.opened_by_agent(engine, &popup.page);
                    let layout = self.layouts.store.layout(&self.layout_root(wi));
                    let focused = layout.is_some_and(|l| l.active_tab() == Some(opener));
                    let reveal = if in_front && !(agents && focused) {
                        Reveal::Front
                    } else {
                        Reveal::Background
                    };
                    let had_focus = focused && !agents && wi == self.conv.active_workspace;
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
