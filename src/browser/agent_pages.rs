//! Which page an agent's tool calls act on.
//!
//! Each chat has its own current page: the one it last opened or switched to. A call names its
//! chat with a [`ChatIdentity`]. A call that names none, from an older MCP process, shares one
//! current page with the others like it in the active worktree.
//!
//! With an app attached, the app says which worktree a chat is in and which pages that worktree
//! has ([`AgentPages::follow_app`], every frame), and a chat never sees or reaches a page outside
//! it. A chat the app doesn't have in that worktree gets an error, or, from another process, runs in
//! a browser of that process's own (`ipc.rs`). Without an app (headless)
//! there are no tabs, and the identity is taken at its word: the browser is this process's own.
//!
//! A page opened here has no tab yet: the app takes it with [`AgentPages::take_opened`] and gives
//! it one.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex as AsyncMutex, watch};

use super::chat_identity::ChatIdentity;
use super::page::ACTIVITY_SHOWN_FOR;
use super::{BrowserManager, PageId};

/// How long a call waits for the app's next frame before it goes by the last one. While no
/// frame is drawn, nothing in the app changes either.
const FRAME_WAIT: Duration = Duration::from_secs(1);
/// How long a call waits for the app to know its chat: a chat the background server just
/// started takes a moment to reach the app.
const CHAT_WAIT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 3_000 });
/// How long switching to a tab waits for its page to start.
const TAB_WAIT: Duration = Duration::from_secs(20);

const UNKNOWN_CHAT: &str = "oxi doesn't have this chat open in this worktree, so it can't tell \
                            which browser tabs belong to it. Open the chat's project in oxi and \
                            try again.";
const NO_PROJECT: &str = "No project is open in oxi, so there is no place for a browser tab.";

/// Whether a call failed because the app has no place for its pages. Nothing ran then.
pub(super) fn is_unplaced_error(error: &str) -> bool {
    error == UNKNOWN_CHAT || error == NO_PROJECT
}

/// Whose current page it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Driver {
    /// A chat, by its number in [`State::chats`].
    Chat(u64),
    /// Every call that names no chat, in one worktree.
    Unnamed(Option<PathBuf>),
}

/// What one call may act on.
#[derive(Clone, Debug)]
pub(crate) struct Scope {
    driver: Driver,
    /// `None` only without an app, for a call that names no chat.
    worktree: Option<PathBuf>,
}

/// A chat, as the app knows it.
pub(crate) struct AppChat {
    /// What [`ChatIdentity::chat`] is for it now: it changes when a new chat is saved.
    pub(crate) name: String,
    pub(crate) worktree: PathBuf,
}

/// One browser tab of the app.
#[derive(Clone, Debug)]
pub(crate) struct AppTab {
    pub(crate) worktree: PathBuf,
    /// Names the tab within its worktree, for one whose page hasn't started.
    pub(crate) name: String,
    pub(crate) page: Option<PageId>,
    pub(crate) url: String,
    pub(crate) title: String,
    /// Why its page couldn't start.
    pub(crate) error: Option<String>,
}

/// What the app shows, as of its last frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct AppView {
    /// The active worktree, once its tabs have loaded.
    pub(crate) active: Option<PathBuf>,
    pub(crate) tabs: Vec<AppTab>,
}

/// A page an agent opened that has no tab yet.
#[derive(Clone, Debug)]
pub(crate) struct OpenedPage {
    pub(crate) page: PageId,
    pub(crate) worktree: Option<PathBuf>,
    /// The chat that opened it, as [`AppChat::name`].
    pub(crate) chat: Option<String>,
}

/// A page that came from an agent, or from a page that did.
struct Origin {
    /// Who may close it. `None` for a popup nobody was driving.
    owner: Option<Driver>,
    worktree: Option<PathBuf>,
    /// It has had a tab. Once that is gone, the page is on its way out.
    placed: bool,
}

/// The last work in a page.
struct Work {
    driver: Driver,
    calls: usize,
    at: Instant,
}

/// One line of `browser_tabs`.
pub(crate) struct Listed {
    pub(crate) id: String,
    pub(crate) url: String,
    pub(crate) title: String,
    pub(crate) current: bool,
    pub(crate) own: bool,
    pub(crate) loaded: bool,
}

#[derive(Default)]
struct State {
    app: Option<AppView>,
    /// Every chat's name now. The number stays when a new chat is saved.
    chats: HashMap<u64, String>,
    next_chat: u64,
    /// What the app answered for each identity seen: `None` until its next frame. One it
    /// doesn't know is dropped.
    callers: HashMap<ChatIdentity, Option<(u64, PathBuf)>>,
    /// Each driver's current page last, after the pages it is a popup of: when a login popup
    /// closes, the page that opened it is current again.
    current: HashMap<Driver, Vec<PageId>>,
    origins: HashMap<PageId, Origin>,
    work: HashMap<PageId, Work>,
    /// Every popup already open when last looked. Only a new one is followed.
    popups_seen: HashSet<PageId>,
    opened: Vec<(PageId, Scope)>,
    /// Tabs without a page that a chat wants to switch to: worktree and name.
    wanted: Vec<(PathBuf, String)>,
    /// Two calls of one driver that find no page open one between them, not one each.
    opening: HashMap<Driver, Arc<AsyncMutex<()>>>,
}

impl State {
    fn chat_number(&mut self, name: &str) -> u64 {
        if let Some((number, _)) = self.chats.iter().find(|(_, n)| *n == name) {
            return *number;
        }
        self.next_chat += 1;
        self.chats.insert(self.next_chat, name.to_owned());
        self.next_chat
    }

    /// Forgets closed pages, and gives new popups to whoever is driving the page they came from.
    fn follow_pages(&mut self, mgr: &BrowserManager) {
        let pages = mgr.pages();
        let open: HashSet<&PageId> = pages.iter().map(|p| &p.id).collect();
        self.origins.retain(|id, _| open.contains(id));
        self.work.retain(|id, _| open.contains(id));
        self.popups_seen.retain(|id| open.contains(id));
        self.opened.retain(|(id, _)| open.contains(id));
        for stack in self.current.values_mut() {
            stack.retain(|id| open.contains(id));
        }
        for page in &pages {
            let Some(opener) = &page.opener else { continue };
            if !self.popups_seen.insert(page.id.clone()) {
                continue;
            }
            let driver = self
                .work
                .get(opener)
                .filter(|work| work.calls > 0 || work.at.elapsed() <= ACTIVITY_SHOWN_FOR)
                .map(|work| work.driver.clone())
                .filter(|driver| {
                    let stack = self.current.get(driver);
                    stack.is_some_and(|stack| stack.contains(opener))
                });
            let worktree = self.worktree_of(opener).cloned();
            if let Some(driver) = &driver {
                let stack = self.current.entry(driver.clone()).or_default();
                stack.push(page.id.clone());
            }
            self.origins.insert(
                page.id.clone(),
                Origin {
                    owner: driver,
                    worktree,
                    placed: false,
                },
            );
        }
    }

    /// A tab waiting to be started may still say why it has no page. That is from before.
    fn forget_old_errors(&mut self) {
        for tab in self.app.iter_mut().flat_map(|app| &mut app.tabs) {
            let mut wanted = self.wanted.iter();
            if wanted.any(|(root, name)| *root == tab.worktree && *name == tab.name) {
                tab.error = None;
            }
        }
    }

    fn tab_of(&self, page: &PageId) -> Option<&AppTab> {
        let mut tabs = self.app.iter().flat_map(|app| &app.tabs);
        tabs.find(|tab| tab.page.as_ref() == Some(page))
    }

    /// Where `page` came from, while it is still to get its tab.
    fn untabbed(&self, page: &PageId) -> Option<&Origin> {
        self.origins.get(page).filter(|origin| !origin.placed)
    }

    /// The worktree `page` is in, if it is known to be in one.
    fn worktree_of(&self, page: &PageId) -> Option<&PathBuf> {
        match self.tab_of(page) {
            Some(tab) => Some(&tab.worktree),
            None => self.untabbed(page)?.worktree.as_ref(),
        }
    }

    /// Whether `scope` may act on `page`: it has a tab or is to get one, in the same worktree.
    fn reaches(&self, scope: &Scope, page: &PageId) -> bool {
        (self.tab_of(page).is_some() || self.untabbed(page).is_some())
            && self.worktree_of(page) == scope.worktree.as_ref()
    }

    fn current(&self, scope: &Scope) -> Option<PageId> {
        let stack = self.current.get(&scope.driver)?;
        stack.iter().rfind(|id| self.reaches(scope, id)).cloned()
    }

    fn owns(&self, scope: &Scope, page: &PageId) -> bool {
        let origin = self.origins.get(page);
        origin.is_some_and(|origin| origin.owner.as_ref() == Some(&scope.driver))
    }

    /// The scope the app gives `who`. Asks it on its next frame if it wasn't asked before.
    fn scope_of(&mut self, who: Option<&ChatIdentity>) -> Option<Scope> {
        let Some(who) = who else {
            let active = self.app.as_ref()?.active.clone()?;
            return Some(Scope {
                driver: Driver::Unnamed(Some(active.clone())),
                worktree: Some(active),
            });
        };
        let (chat, worktree) = self.callers.entry(who.clone()).or_default().clone()?;
        Some(Scope {
            driver: Driver::Chat(chat),
            worktree: Some(worktree),
        })
    }
}

/// A call at work in a page, for as long as this is held. It shows on the page's tab.
pub(crate) struct Working {
    mgr: Arc<BrowserManager>,
    page: PageId,
    label: String,
}

impl Drop for Working {
    fn drop(&mut self) {
        let mut state = self.mgr.agents.state();
        // The page may have closed under the call.
        let Some(work) = state.work.get_mut(&self.page) else {
            return;
        };
        work.calls = work.calls.saturating_sub(1);
        work.at = Instant::now();
        // While another call runs, the page shows that one. Noted under the lock, so a call that
        // starts now is noted after it.
        if work.calls == 0 {
            let label = std::mem::take(&mut self.label);
            self.mgr.note_agent_activity(&self.page, label, false);
        }
    }
}

pub(crate) struct AgentPages {
    state: Mutex<State>,
    /// Counts the app's frames.
    frames: watch::Sender<u64>,
}

impl Default for AgentPages {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            frames: watch::Sender::new(0),
        }
    }
}

/// The app's side.
impl AgentPages {
    /// An app shows this engine's pages: from now on it says what each call may act on.
    pub(crate) fn attach_app(&self) {
        self.state().app.get_or_insert_default();
    }

    /// Every frame: what the app shows, and `find`, which looks up the chat an identity names.
    /// It must answer `None` unless the app has that chat in that worktree.
    pub(crate) fn follow_app(
        &self,
        mgr: &BrowserManager,
        view: AppView,
        mut find: impl FnMut(&ChatIdentity) -> Option<AppChat>,
    ) {
        let mut state = self.state();
        let state = &mut *state;
        for tab in &view.tabs {
            if let Some(origin) = tab.page.as_ref().and_then(|p| state.origins.get_mut(p)) {
                origin.placed = true;
            }
        }
        state.app = Some(view);
        state.forget_old_errors();
        state.follow_pages(mgr);
        // Chats known already go first: one that was just saved takes its number along to the
        // name its next agent process will use.
        let mut callers: Vec<_> = std::mem::take(&mut state.callers).into_iter().collect();
        callers.sort_by_key(|(_, known)| known.is_none());
        for (who, known) in callers {
            let Some(chat) = find(&who) else { continue };
            let number = match known {
                Some((number, _)) => {
                    state.chats.insert(number, chat.name);
                    number
                }
                None => state.chat_number(&chat.name),
            };
            state.callers.insert(who, Some((number, chat.worktree)));
        }
        self.frames.send_modify(|n| *n += 1);
    }

    /// The pages agents opened since the last call, which have no tab yet.
    pub(crate) fn take_opened(&self) -> Vec<OpenedPage> {
        let mut state = self.state();
        std::mem::take(&mut state.opened)
            .into_iter()
            .map(|(page, scope)| OpenedPage {
                page,
                worktree: scope.worktree,
                chat: match scope.driver {
                    Driver::Chat(number) => state.chats.get(&number).cloned(),
                    Driver::Unnamed(_) => None,
                },
            })
            .collect()
    }

    /// The tabs without a page that chats asked to switch to since the last call, by worktree
    /// and [`AppTab::name`]. The app starts their pages.
    pub(crate) fn take_wanted_tabs(&self) -> Vec<(PathBuf, String)> {
        std::mem::take(&mut self.state().wanted)
    }

    /// Whether `page` belongs to an agent: it opened it, or was driving the page that did.
    pub(crate) fn opened_by_agent(&self, mgr: &BrowserManager, page: &PageId) -> bool {
        let mut state = self.state();
        state.follow_pages(mgr);
        let origin = state.origins.get(page);
        origin.is_some_and(|origin| origin.owner.is_some())
    }
}

/// The tools' side.
impl AgentPages {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What a call by `who` may act on, as the app has it now.
    pub(crate) async fn scope(
        &self,
        mgr: &BrowserManager,
        who: Option<&ChatIdentity>,
    ) -> Result<Scope, String> {
        {
            let mut state = self.state();
            if state.app.is_none() {
                return Ok(Scope {
                    driver: match who {
                        Some(who) => Driver::Chat(state.chat_number(&who.chat)),
                        None => Driver::Unnamed(None),
                    },
                    worktree: who.map(|who| who.worktree.clone()),
                });
            }
        }
        let started = Instant::now();
        let mut frames = self.frames.subscribe();
        let mut fresh = false;
        loop {
            let found = self.state().scope_of(who);
            let wait = if found.is_some() {
                FRAME_WAIT
            } else {
                CHAT_WAIT
            };
            let left = wait.saturating_sub(started.elapsed());
            match found {
                Some(scope) if fresh || left.is_zero() => return Ok(scope),
                None if left.is_zero() => {
                    return Err(match who {
                        Some(_) => UNKNOWN_CHAT,
                        None => NO_PROJECT,
                    }
                    .to_string());
                }
                _ => {}
            }
            mgr.request_repaint();
            if fresh {
                // The app looked and didn't find the chat: ask again, but not every frame.
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            fresh |= tokio::time::timeout(left, frames.changed()).await.is_ok();
        }
    }

    /// The scope's current page, if it has one. A popup its page opened takes over.
    pub(crate) fn current(&self, mgr: &BrowserManager, scope: &Scope) -> Option<PageId> {
        let mut state = self.state();
        state.follow_pages(mgr);
        state.current(scope)
    }

    /// The current page, or an error that says what to do without one.
    pub(crate) fn require_current(
        &self,
        mgr: &BrowserManager,
        scope: &Scope,
    ) -> Result<PageId, String> {
        self.current(mgr, scope).ok_or_else(|| {
            let pages = describe(&self.list(mgr, scope));
            if pages.is_empty() {
                "This chat has no current page, and this worktree has no open pages. Open one \
                 with browser_navigate."
                    .to_string()
            } else {
                format!(
                    "This chat has no current page. Switch to one of this worktree's pages with \
                     browser_tabs (action \"switch\" and its id), or open a new one with \
                     browser_navigate. Open pages:\n{pages}"
                )
            }
        })
    }

    /// Notes that a call of `scope` works in `page`, until the returned guard goes.
    pub(crate) fn work_in(
        &self,
        mgr: &Arc<BrowserManager>,
        scope: &Scope,
        page: &PageId,
        label: String,
    ) -> Working {
        let mut state = self.state();
        // The agent has left the pages it was in before.
        state.work.retain(|id, work| {
            let left = work.driver == scope.driver && work.calls == 0 && id != page;
            if left {
                mgr.clear_agent_activity(id);
            }
            !left
        });
        let work = state.work.entry(page.clone()).or_insert_with(|| Work {
            driver: scope.driver.clone(),
            calls: 0,
            at: Instant::now(),
        });
        work.driver = scope.driver.clone();
        work.calls += 1;
        mgr.note_agent_activity(page, label.clone(), true);
        Working {
            mgr: Arc::clone(mgr),
            page: page.clone(),
            label,
        }
    }

    /// Open a page and make it the current one, without waiting for it to load.
    pub(crate) async fn open(
        &self,
        mgr: &Arc<BrowserManager>,
        scope: &Scope,
        url: Option<&str>,
    ) -> Result<PageId, String> {
        let page = mgr.open_page(url).await?;
        {
            let mut state = self.state();
            state.origins.insert(
                page.clone(),
                Origin {
                    owner: Some(scope.driver.clone()),
                    worktree: scope.worktree.clone(),
                    placed: false,
                },
            );
            let stack = vec![page.clone()];
            state.current.insert(scope.driver.clone(), stack);
            state.opened.push((page.clone(), scope.clone()));
        }
        mgr.request_repaint();
        Ok(page)
    }

    /// Load `url` in the current page, or in a new one when there is none. Returns the page's
    /// snapshot.
    pub(crate) async fn navigate(
        &self,
        mgr: &Arc<BrowserManager>,
        scope: &Scope,
        url: &str,
        label: String,
    ) -> Result<String, String> {
        let (page, opened) = {
            let opening = {
                let mut state = self.state();
                Arc::clone(state.opening.entry(scope.driver.clone()).or_default())
            };
            let _opening = opening.lock().await;
            match self.current(mgr, scope) {
                Some(page) => (page, false),
                None => (self.open(mgr, scope, Some(url)).await?, true),
            }
        };
        let _working = self.work_in(mgr, scope, &page, label);
        if opened {
            mgr.wait_loaded(&page).await?;
            mgr.snapshot(&page).await
        } else {
            mgr.navigate(&page, url).await
        }
    }

    /// The worktree's pages, and its tabs whose page hasn't started.
    pub(crate) fn list(&self, mgr: &BrowserManager, scope: &Scope) -> Vec<Listed> {
        let mut state = self.state();
        state.follow_pages(mgr);
        let current = state.current(scope);
        let pages = mgr.pages().into_iter();
        let mut listed: Vec<Listed> = pages
            .filter(|page| state.reaches(scope, &page.id))
            .map(|page| Listed {
                current: current.as_ref() == Some(&page.id),
                own: state.owns(scope, &page.id),
                loaded: true,
                id: page.id.to_string(),
                url: page.url,
                title: page.title,
            })
            .collect();
        let tabs = state.app.iter().flat_map(|app| &app.tabs);
        listed.extend(
            tabs.filter(|tab| tab.page.is_none() && Some(&tab.worktree) == scope.worktree.as_ref())
                .map(|tab| Listed {
                    id: tab.name.clone(),
                    url: tab.url.clone(),
                    title: tab.title.clone(),
                    current: false,
                    own: false,
                    loaded: false,
                }),
        );
        listed
    }

    /// The worktree's page `id`, as [`Self::list`] names it.
    fn page_named(&self, mgr: &BrowserManager, scope: &Scope, id: &str) -> Option<PageId> {
        let page = PageId::new(id);
        let mut state = self.state();
        state.follow_pages(mgr);
        (mgr.page_snapshot(&page).is_some() && state.reaches(scope, &page)).then_some(page)
    }

    fn tab_named(&self, scope: &Scope, name: &str) -> Option<AppTab> {
        let state = self.state();
        let mut tabs = state.app.iter().flat_map(|app| &app.tabs);
        tabs.find(|tab| tab.name == name && Some(&tab.worktree) == scope.worktree.as_ref())
            .cloned()
    }

    /// Make page `id` of the scope's worktree the current one, whoever opened it. A tab whose
    /// page hasn't started is started first.
    pub(crate) async fn switch(
        &self,
        mgr: &BrowserManager,
        scope: &Scope,
        id: &str,
    ) -> Result<PageId, String> {
        let page = match self.page_named(mgr, scope, id) {
            Some(page) => page,
            None => self.start_tab(mgr, scope, id).await?,
        };
        let mut state = self.state();
        // Popups that are open already are not news from it.
        state.follow_pages(mgr);
        state
            .current
            .insert(scope.driver.clone(), vec![page.clone()]);
        Ok(page)
    }

    /// Has the app start tab `name`'s page, and waits for it.
    async fn start_tab(
        &self,
        mgr: &BrowserManager,
        scope: &Scope,
        name: &str,
    ) -> Result<PageId, String> {
        let deadline = Instant::now() + TAB_WAIT;
        let mut frames = self.frames.subscribe();
        let mut asked = false;
        loop {
            let tab = self.tab_named(scope, name).ok_or_else(|| not_found(name))?;
            if let Some(page) = tab.page {
                if mgr.page_snapshot(&page).is_some() {
                    return Ok(page);
                }
                // It just ended with its engine, and the app hasn't noticed yet.
            } else if !asked {
                asked = true;
                let mut state = self.state();
                state.wanted.push((tab.worktree, tab.name));
                state.forget_old_errors();
            } else if let Some(error) = tab.error {
                return Err(format!("tab `{name}` couldn't load its page: {error}"));
            }
            mgr.request_repaint();
            let left = deadline.saturating_duration_since(Instant::now());
            if tokio::time::timeout(left, frames.changed()).await.is_err() {
                return Err(format!("tab `{name}` took too long to load its page"));
            }
        }
    }

    /// Close page `id`, or the current one. Only a page this chat opened.
    pub(crate) async fn close(
        &self,
        mgr: &Arc<BrowserManager>,
        scope: &Scope,
        id: Option<&str>,
    ) -> Result<PageId, String> {
        let not_yours = |id: &str| {
            format!(
                "tab `{id}` was not opened by this chat, so this chat can't close it: the user \
                 or another chat may be using it. Leave it open."
            )
        };
        let page = match id {
            None => self.require_current(mgr, scope)?,
            Some(id) => match self.page_named(mgr, scope, id) {
                Some(page) => page,
                None if self.tab_named(scope, id).is_some() => return Err(not_yours(id)),
                None => return Err(not_found(id)),
            },
        };
        if !self.state().owns(scope, &page) {
            return Err(not_yours(&page.to_string()));
        }
        mgr.close_page(&page).await?;
        Ok(page)
    }
}

fn not_found(id: &str) -> String {
    format!("tab `{id}` not found in this worktree. List its tabs with browser_tabs.")
}

/// The pages as `browser_tabs` lists them.
pub(crate) fn describe(pages: &[Listed]) -> String {
    let line = |(i, page): (usize, &Listed)| {
        let marker = if page.current { "*" } else { " " };
        let title = if page.title.is_empty() {
            "(untitled)"
        } else {
            &page.title
        };
        let own = if page.own {
            ", opened by this chat"
        } else {
            ""
        };
        let unloaded = if page.loaded { "" } else { ", not loaded yet" };
        format!(
            "{marker} [{}] {title} — {} (id: {}{own}{unloaded})",
            i + 1,
            page.url,
            page.id
        )
    };
    let lines: Vec<String> = pages.iter().enumerate().map(line).collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::fake_chromium::FakeChromium;

    fn tab(page: Option<PageId>, error: Option<&str>) -> AppView {
        AppView {
            active: Some("/w".into()),
            tabs: vec![AppTab {
                worktree: "/w".into(),
                name: "tab-1".into(),
                page,
                url: "http://localhost:3000/".into(),
                title: String::new(),
                error: error.map(str::to_owned),
            }],
        }
    }

    /// The app's news can be a frame behind: it may still say why the page ended before, or name
    /// a page that is gone.
    #[tokio::test]
    async fn switching_waits_for_the_page_through_what_ended_the_one_before() {
        let (_fake, mgr) = FakeChromium::start().await;
        let agents = &mgr.agents;
        let frame = |view| agents.follow_app(&mgr, view, |_| None);
        let ended = "The browser stopped";
        let gone = PageId::new("page-gone");
        frame(tab(Some(gone.clone()), None));
        let scope = agents.state().scope_of(None).unwrap();
        let switch = tokio::spawn({
            let (mgr, scope) = (Arc::clone(&mgr), scope.clone());
            async move { mgr.agents.switch(&mgr, &scope, "tab-1").await }
        });
        let settle = || tokio::time::sleep(Duration::from_millis(50));
        settle().await;
        assert!(!switch.is_finished(), "a page that is gone is no answer");

        frame(tab(None, Some(ended)));
        settle().await;
        // This frame began before the tab was asked for.
        frame(tab(None, Some(ended)));
        settle().await;
        assert!(!switch.is_finished(), "that error is from before");

        assert_eq!(agents.take_wanted_tabs().len(), 1);
        settle().await;
        frame(tab(None, None));
        let page = mgr.open_page(None).await.unwrap();
        frame(tab(Some(page.clone()), None));
        assert_eq!(switch.await.unwrap(), Ok(page.clone()));
        assert_eq!(agents.current(&mgr, &scope), Some(page));

        // A new failure is one.
        frame(tab(None, Some(ended)));
        let switch = agents.switch(&mgr, &scope, "tab-1");
        let app = async {
            settle().await;
            agents.take_wanted_tabs();
            frame(tab(None, Some("no browser")));
        };
        let (answer, ()) = tokio::join!(switch, app);
        assert!(answer.unwrap_err().contains("no browser"));
    }

    #[tokio::test]
    async fn a_long_call_keeps_its_marker_and_its_popups_until_a_while_after_it_ends() {
        let (fake, mgr) = FakeChromium::start().await;
        let scope = Scope {
            driver: Driver::Unnamed(None),
            worktree: None,
        };
        let agents = &mgr.agents;
        let page = agents.open(&mgr, &scope, None).await.unwrap();
        let target = fake.target_ids().pop().unwrap();
        let marked = || mgr.page(&page).unwrap().info().agent_active;
        let much_later = || {
            let past = Instant::now() - ACTIVITY_SHOWN_FOR * 2;
            if let Some(work) = agents.state().work.get_mut(&page) {
                work.at = past;
            }
            if let Some(activity) = &mut mgr.page(&page).unwrap().state().agent_activity {
                activity.updated_at = past;
            }
        };
        let popup = async || {
            fake.open_popup(&target);
            loop {
                if let Some(popup) = mgr.pages().into_iter().find(|p| p.opener.is_some()) {
                    break popup.id;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };

        let long = agents.work_in(&mgr, &scope, &page, "waiting".into());
        drop(agents.work_in(&mgr, &scope, &page, "looking".into()));
        much_later();
        assert!(marked(), "a call is still running");
        let during = popup().await;
        assert!(agents.opened_by_agent(&mgr, &during));
        mgr.close_page(&during).await.unwrap();

        much_later();
        drop(long);
        assert!(marked(), "it has only just ended");
        much_later();
        assert!(!marked());
        let after = popup().await;
        assert!(!agents.opened_by_agent(&mgr, &after), "the user's own");
    }
}
