//! Browser tabs, driven through the app the way the UI, a page or an agent drives them, over a
//! fake Chromium: no test starts a browser. Native WebViews need a person to look at them.

use std::time::{Duration, Instant};

use eframe::egui::{self, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

mod console_to_chat;
mod restore;

use super::*;
use crate::app::state::Workspace;
use crate::browser::chat_identity::ChatIdentity;
use crate::browser::fake_chromium::FakeChromium;
use crate::browser::tools;

mod page_shortcut;
mod placing;
mod screenshots;
mod side_by_side;

const PAGE: &str = "http://localhost:3000/";
const OTHER: &str = "http://localhost:3000/other";
const THIRD: &str = "http://localhost:3000/third";

/// Worktree `wi`, with two saved chats. Their session files are in a folder no test can write.
fn workspace(wi: usize) -> Workspace {
    let sessions = ["One", "Two"].iter().enumerate().map(|(i, title)| {
        let mut session = OxiApp::blank_session(*title);
        session.session_file = Some(format!("/oxi-browser-chats/{wi}-{i}.jsonl"));
        session.messages_loaded = false;
        session
    });
    Workspace {
        root_path: format!("/tmp/oxi-browser-{wi}"),
        sessions: sessions.collect(),
        active: 0,
        sidebar_folded: false,
        pinned: Vec::new(),
        archived: Vec::new(),
        folded_groups: Vec::new(),
        added_at: None,
        worktree: None,
    }
}

/// Two worktrees with chats One and Two each, One in front. No browser can be started.
fn app_without_browser() -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = vec![workspace(0), workspace(1)];
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.conv.settings.pinned_projects.clear();
    app.flow.sessions.clear();
    app.restore_layouts();
    app.select_session_in_workspace(0, 0);
    app
}

/// [`app_without_browser`], its pages in a fake Chromium.
fn app() -> (OxiApp, FakeChromium) {
    let mut app = app_without_browser();
    let (fake, engine) = crate::runtime::runtime()
        .unwrap()
        .block_on(FakeChromium::start());
    app.browser_tabs = BrowserTabs::new(engine);
    (app, fake)
}

/// Runs frames' worth of [`OxiApp::sync_browser_tabs`] until `done`.
#[track_caller]
fn wait(app: &mut OxiApp, what: &str, done: impl Fn(&OxiApp) -> bool) {
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.sync_browser_tabs(&ctx);
        if done(app) {
            return;
        }
        assert!(Instant::now() < deadline, "never came: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Opens `url` as `/browser <url>` does and waits until its page is there and has loaded.
#[track_caller]
pub(crate) fn open(app: &mut OxiApp, url: &str) -> TabId {
    app.open_browser_url(url);
    let tab = app.browser_tab_in_front().expect("in front");
    wait(app, "the page", |app| page_of(app, tab).is_some());
    let (engine, page) = (app.browser_tabs.engine(), page_of(app, tab).unwrap());
    // Whether it could load is for the test to look at.
    let _ = crate::runtime::runtime()
        .unwrap()
        .block_on(engine.wait_loaded(&page));
    tab
}

fn page_of(app: &OxiApp, tab: TabId) -> Option<PageId> {
    let root = app.layout_root(app.conv.active_workspace);
    app.browser_tabs.tab(&root, tab)?.link.page().cloned()
}

/// Each group's tabs, left to right, by title.
fn groups(app: &OxiApp, wi: usize) -> Vec<Vec<String>> {
    let layout = app.layouts.store.layout(&app.layout_root(wi)).unwrap();
    let tabs = app.strip_tabs(wi).unwrap();
    let title = |tab: &crate::app::tab_strip::StripTab| match tab {
        crate::app::tab_strip::StripTab::Chat(chat) => {
            app.conv.workspaces[wi].sessions[chat.si].title.clone()
        }
        other => app.browser_tab_title(wi, other.tab()),
    };
    layout
        .groups()
        .into_iter()
        .map(|group| {
            let of_group = layout.group(group).unwrap().tabs();
            tabs.iter()
                .filter(|tab| of_group.contains(&tab.tab()))
                .map(title)
                .collect()
        })
        .collect()
}

/// Who the agent of chat `si` of worktree `wi` says it is.
fn chat(app: &OxiApp, wi: usize, si: usize) -> ChatIdentity {
    let key = app.acp_session_key(app.session_key(wi, si));
    ChatIdentity::new(&key, &app.layout_root(wi))
}

/// An agent's call, with frames passing while it runs.
#[track_caller]
fn call(
    app: &mut OxiApp,
    who: Option<&ChatIdentity>,
    name: &'static str,
    args: serde_json::Value,
) -> Result<String, String> {
    let engine = app.browser_tabs.engine().clone();
    let who = who.cloned();
    let call = crate::runtime::runtime()
        .unwrap()
        .spawn(async move { tools::run(&engine, who.as_ref(), name, &args).await });
    wait(app, "the call's answer", |_| call.is_finished());
    // Its page gets its tab.
    app.sync_browser_tabs(&egui::Context::default());
    crate::runtime::runtime().unwrap().block_on(call).unwrap()
}

#[track_caller]
fn navigate(app: &mut OxiApp, who: &ChatIdentity, url: &str) {
    call(app, Some(who), tools::NAVIGATE, json!({"url": url})).unwrap();
}

fn title(url: &str) -> String {
    format!("Title of {url}")
}

/// Chat Two beside chat One, whose group has the focus.
fn split(app: &mut OxiApp) {
    app.open_chat_beside(app.session_key(0, 1));
    let one = app.chat_tab_of(0, 0).unwrap();
    app.show_tab(one);
    assert_eq!(groups(app, 0), [["One"], ["Two"]]);
}

/// Each group's front tab, by title.
fn fronts(app: &OxiApp) -> Vec<String> {
    let layout = app.active_layout().unwrap();
    let groups = layout.groups().into_iter();
    groups
        .map(|group| {
            let tab = layout.group(group).unwrap().active().unwrap();
            match app.chat_tab_of(0, 0) == Some(tab) {
                true => "One".to_owned(),
                false if app.chat_tab_of(0, 1) == Some(tab) => "Two".to_owned(),
                false => app.browser_tab_title(0, tab),
            }
        })
        .collect()
}

/// The centre as the window draws it, one frame at a time.
fn render(app: OxiApp) -> Harness<'static, OxiApp> {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1280.0, 720.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    app.sync_browser_tabs(ui.ctx());
                    app.handle_app_keys(ui.ctx());
                    app.browser_tabs.begin_frame();
                    if app.conv.settings_page.open {
                        return;
                    }
                    assert!(app.render_groups(ui), "the worktree's tabs have loaded");
                    app.render_file_picker(ui.ctx());
                    crate::ui::chrome::render_toast(ui.ctx());
                }
            },
            app,
        );
    harness.run_steps(6);
    harness
}

#[track_caller]
fn step_until(harness: &mut Harness<'_, OxiApp>, what: &str, done: impl Fn(&OxiApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(harness.state()) {
        assert!(Instant::now() < deadline, "never came: {what}");
        std::thread::sleep(Duration::from_millis(5));
        harness.run_steps(1);
    }
    harness.run_steps(2);
}

#[test]
fn plus_opens_an_empty_browser_tab_to_type_an_address_in() {
    let (app, _fake) = app();
    let mut harness = render(app);

    harness.get_by_label("New tab").click();
    harness.run_steps(2);
    let y = |label: &str| harness.get_by_label_contains(label).rect().center().y;
    assert!(y("Terminal") < y("Browser") && y("Browser") < y("New File"));
    harness.get_by_label_contains("Browser").click();
    harness.run_steps(4);

    assert_eq!(groups(harness.state(), 0), [["One", "Two", "New Tab"]]);
    harness.get_by_label("Close New Tab");
    harness.get_by_label("localhost:5173");
    let address = harness.get_by_role(egui::accesskit::Role::TextInput);
    assert!(address.is_focused());
    address.type_text("localhost:3000");
    harness.key_press(egui::Key::Enter);
    let tab = harness.state().browser_tab_in_front().unwrap();
    step_until(&mut harness, "the page", |app| page_of(app, tab).is_some());
    let root = harness.state().layout_root(0);
    assert_eq!(
        harness.state().browser_tab_url(&root, tab).as_deref(),
        Some(PAGE)
    );
    assert!(harness.query_by_label("localhost:5173").is_none());
}

#[test]
fn the_shortcut_and_the_landing_view_open_a_browser_tab() {
    let (mut app, _fake) = app();
    for tab in app.strip_tabs(0).unwrap() {
        app.close_tabs(0, Command::close(tab.tab()));
    }
    let mut harness = render(app);
    harness.get_by_label_contains("New Browser Tab").click();
    harness.run_steps(3);
    assert_eq!(groups(harness.state(), 0), [["New Tab"]]);

    let keys = Modifiers::COMMAND
        .plus(Modifiers::ALT)
        .plus(Modifiers::SHIFT);
    let keys = if cfg!(target_os = "macos") {
        keys.plus(Modifiers::MAC_CMD)
    } else {
        keys.plus(Modifiers::CTRL)
    };
    harness.key_press_modifiers(keys, egui::Key::B);
    harness.run_steps(3);
    assert_eq!(groups(harness.state(), 0), [["New Tab", "New Tab"]]);
}

#[test]
fn slash_browser_opens_the_address_beside_the_chat_while_split() {
    let (mut app, _fake) = app();
    let two = app.session_key(0, 1);
    app.open_chat_beside(two);
    app.current_composer_mut().input = format!("/browser {PAGE}");
    app.send_message();
    let tab = app.browser_tab_in_front().expect("focused");
    wait(&mut app, "the page", |app| page_of(app, tab).is_some());

    assert_eq!(groups(&app, 0)[0], ["One"]);
    assert_eq!(groups(&app, 0)[1].len(), 2);

    let layout = app.active_layout().unwrap();
    let left = layout.groups()[0];
    let chat = layout.group(left).unwrap().active().unwrap();
    app.show_tab(chat);
    let harness = render(app);
    // The chat is still there beside it, and the strip names the page.
    let label = harness
        .get_by_label("Title of http://localhost:3000/")
        .rect();
    assert!(label.left() > harness.get_by_label("One").rect().right());
}

#[test]
fn an_unsplit_link_opens_in_the_active_group_and_a_bare_command_an_empty_tab() {
    let (mut app, _fake) = app();
    open(&mut app, PAGE);
    assert_eq!(groups(&app, 0).len(), 1);
    app.current_composer_mut().input = "/browser".into();
    app.send_message();
    assert_eq!(groups(&app, 0)[0].last().unwrap(), "New Tab");
}

#[test]
fn a_popup_opens_after_its_page_and_in_front_only_if_that_was() {
    let (mut app, fake) = app();
    let page = open(&mut app, PAGE);
    app.new_browser_tab();
    let empty = app.browser_tab_in_front().unwrap();

    let first = fake.open_popup(&fake.showing(PAGE));
    wait(&mut app, "the popup", |app| groups(app, 0)[0].len() == 5);
    let order: Vec<TabId> = app.strip_tabs(0).unwrap().iter().map(|t| t.tab()).collect();
    let popup = order[3];
    assert_eq!(order[2..], [page, popup, empty]);
    assert_eq!(app.browser_tab_in_front(), Some(empty));

    // It closes itself, and with it its tab. Then the page is in front as it opens another.
    fake.destroy(&first);
    wait(&mut app, "its end", |app| groups(app, 0)[0].len() == 4);
    assert_eq!(app.browser_tab_in_front(), Some(empty));
    app.show_tab(page);
    fake.open_popup(&fake.showing(PAGE));
    wait(&mut app, "the popup", |app| groups(app, 0)[0].len() == 5);
    assert_ne!(app.browser_tab_in_front(), Some(page));
    assert!(page_of(&app, app.browser_tab_in_front().unwrap()).is_some());
}

#[test]
fn closing_a_tab_ends_its_page_and_a_page_that_ends_closes_its_tab() {
    let (mut app, fake) = app();
    let first = open(&mut app, PAGE);
    let second = open(&mut app, OTHER);
    app.request_close_tab(first);
    wait(&mut app, "the page's end", |_| fake.target_ids().len() == 1);
    assert!(page_of(&app, second).is_some());

    // Pinned tabs only stay against closing by hand.
    app.pin_tab(0, second, true);
    fake.destroy(&fake.showing(OTHER));
    wait(&mut app, "the tab's end", |app| {
        groups(app, 0)[0].len() == 2
    });
}

#[test]
fn a_tab_closed_while_its_page_opens_leaves_no_page() {
    let (mut app, fake) = app();
    app.open_browser_url(PAGE);
    let tab = app.browser_tab_in_front().unwrap();
    // The browser has it, but the tab hasn't heard yet.
    let deadline = Instant::now() + Duration::from_secs(10);
    while fake.target_ids().is_empty() {
        assert!(Instant::now() < deadline, "the page never opened");
        std::thread::sleep(Duration::from_millis(5));
    }
    app.request_close_tab(tab);
    wait(&mut app, "no page", |_| fake.target_ids().is_empty());
    assert_eq!(groups(&app, 0), [["One", "Two"]]);
}

#[test]
fn pages_keep_running_behind_other_tabs_and_worktrees() {
    let (mut app, fake) = app();
    let tab = open(&mut app, PAGE);
    let page = page_of(&app, tab);
    app.select_workspace(1);
    fake.log_error(&fake.showing(PAGE), "boom");
    let root = app.layout_root(0);
    wait(&mut app, "the error", |app| {
        app.browser_tabs.marks(&root, tab).errors == 1
    });
    app.select_workspace(0);
    assert_eq!(page_of(&app, tab), page);
}

#[test]
fn each_chats_page_opens_in_its_own_worktree_behind_what_is_in_front() {
    let (mut app, _fake) = app();
    let mine = open(&mut app, PAGE);
    let (here, there) = (chat(&app, 0, 0), chat(&app, 1, 1));
    navigate(&mut app, &here, OTHER);
    navigate(&mut app, &there, THIRD);

    assert_eq!(app.conv.active_workspace, 0);
    assert_eq!(app.browser_tab_in_front(), Some(mine));
    let (page, other, third) = (title(PAGE), title(OTHER), title(THIRD));
    assert_eq!(groups(&app, 0), [["One", "Two", &page, &other]]);
    assert_eq!(groups(&app, 1), [["One", "Two", &third]]);
    let list = call(&mut app, Some(&there), tools::TABS, json!({})).unwrap();
    assert!(list.contains(THIRD) && !list.contains(OTHER), "{list}");

    // Only the page being worked in is marked.
    let root = app.layout_root(0);
    let agents = app.strip_tabs(0).unwrap()[3].tab();
    assert!(app.browser_tabs.marks(&root, agents).agent_active);
    assert!(!app.browser_tabs.marks(&root, mine).agent_active);
}

#[test]
fn an_agent_can_switch_to_the_users_page_but_not_close_it() {
    let (mut app, _fake) = app();
    let mine = open(&mut app, PAGE);
    let me = chat(&app, 0, 0);
    let error = call(&mut app, Some(&me), tools::SNAPSHOT, json!({})).unwrap_err();
    assert!(error.contains(PAGE) && error.contains("switch"), "{error}");

    let id = page_of(&app, mine).unwrap().to_string();
    let switch = json!({"action": "switch", "tab_id": id});
    call(&mut app, Some(&me), tools::TABS, switch).unwrap();
    navigate(&mut app, &me, OTHER);
    assert_eq!(app.browser_tab_title(0, mine), title(OTHER));
    let close = json!({"action": "close"});
    let error = call(&mut app, Some(&me), tools::TABS, close).unwrap_err();
    assert!(error.contains("not opened by this chat"), "{error}");
    assert!(page_of(&app, mine).is_some());
}

#[test]
fn after_the_user_closes_a_chats_page_it_navigates_in_a_new_one() {
    let (mut app, _fake) = app();
    let me = chat(&app, 0, 0);
    navigate(&mut app, &me, PAGE);
    let tab = app.strip_tabs(0).unwrap()[2].tab();
    app.request_close_tab(tab);
    let error = call(&mut app, Some(&me), tools::SNAPSHOT, json!({})).unwrap_err();
    assert!(error.contains("no open pages"), "{error}");
    navigate(&mut app, &me, OTHER);
    assert_eq!(groups(&app, 0), [["One", "Two", &title(OTHER)]]);
}

#[test]
fn while_split_an_agents_page_comes_to_the_front_of_the_group_without_its_chat() {
    let (mut app, _fake) = app();
    split(&mut app);
    let (one, two) = (chat(&app, 0, 0), chat(&app, 0, 1));
    navigate(&mut app, &one, PAGE);
    assert_eq!(fronts(&app), ["One", &title(PAGE)]);
    let focused = app.front_tab().map(|(tab, _)| tab);
    assert_eq!(focused, app.chat_tab_of(0, 0));

    // The other chat's page goes to the group on the left.
    let two_tab = app.chat_tab_of(0, 1).unwrap();
    app.show_tab(two_tab);
    navigate(&mut app, &two, OTHER);
    assert_eq!(fronts(&app), [title(OTHER), "Two".to_owned()]);
    let focused = app.front_tab().map(|(tab, _)| tab);
    assert_eq!(focused, Some(two_tab));
}

#[test]
fn with_auto_open_off_an_agents_page_stays_behind_its_chat() {
    let (mut app, _fake) = app();
    split(&mut app);
    app.conv.settings.browser_auto_open = false;
    let one = chat(&app, 0, 0);
    navigate(&mut app, &one, PAGE);
    assert_eq!(fronts(&app), ["One", "Two"]);
    assert_eq!(groups(&app, 0)[0], ["One", &title(PAGE)]);
}

#[test]
fn an_agents_page_never_replaces_the_page_the_user_is_in() {
    let (mut app, _fake) = app();
    split(&mut app);
    let mine = open(&mut app, PAGE);
    let one = chat(&app, 0, 0);
    navigate(&mut app, &one, OTHER);
    assert_eq!(app.browser_tab_in_front(), Some(mine));
    assert_eq!(groups(&app, 0)[0], ["One", &title(OTHER)]);
}

#[test]
fn a_popup_from_an_agents_page_becomes_its_page_and_takes_no_focus() {
    let (mut app, fake) = app();
    let me = chat(&app, 0, 0);
    navigate(&mut app, &me, PAGE);
    let page = app.strip_tabs(0).unwrap()[2].tab();
    app.show_tab(page);
    fake.open_popup(&fake.showing(PAGE));
    wait(&mut app, "the popup", |app| groups(app, 0)[0].len() == 4);
    assert_eq!(app.browser_tab_in_front(), Some(page));

    navigate(&mut app, &me, OTHER);
    let popup = app.strip_tabs(0).unwrap()[3].tab();
    assert_eq!(app.browser_tab_title(0, popup), title(OTHER));
    assert_eq!(app.browser_tab_title(0, page), title(PAGE));
}

#[test]
fn a_wrong_or_stale_identity_reaches_no_page() {
    let (mut app, _fake) = app();
    open(&mut app, PAGE);
    let new = OxiApp::blank_session("New");
    let unsaved = new.chat_id.unsaved_key();
    let root = app.layout_root(0);
    let known = chat(&app, 0, 0);
    for wrong in [
        ChatIdentity::new("/oxi-browser-chats/gone.jsonl", &root),
        // A chat the app doesn't have, of this run and of an earlier one.
        ChatIdentity::new(&unsaved, &root),
        ChatIdentity::new("mem:0:0", &root),
        ChatIdentity::new(&known.chat, &app.layout_root(1)),
        ChatIdentity::new(&chat(&app, 1, 0).chat, &root),
    ] {
        for (name, args) in [
            (tools::TABS, json!({})),
            (tools::NAVIGATE, json!({"url": OTHER})),
        ] {
            let error = call(&mut app, Some(&wrong), name, args).unwrap_err();
            assert!(error.contains("doesn't have this chat"), "{error}");
        }
    }
    assert_eq!(app.browser_tabs.engine().pages().len(), 1);
}

#[cfg(unix)]
#[test]
fn a_chat_may_name_its_worktree_by_its_real_path() {
    let (app, _fake) = app();
    let dir = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-browser-real", "d");
    let link = dir.join("link");
    std::fs::create_dir_all(dir.join("real")).unwrap();
    std::os::unix::fs::symlink(dir.join("real"), &link).unwrap();
    assert!(
        app.browser_tabs
            .same_folder(&link, &link.canonicalize().unwrap())
    );
    assert!(!app.browser_tabs.same_folder(&link, &dir));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_new_chat_keeps_its_page_once_it_is_saved() {
    let (mut app, _fake) = app();
    app.conv.workspaces[0].sessions[0].session_file = None;
    let before = chat(&app, 0, 0);
    navigate(&mut app, &before, PAGE);
    // Another chat above it moves its row.
    let other = OxiApp::blank_session("Other");
    app.conv.workspaces[0].sessions.insert(0, other);
    app.conv.workspaces[0].sessions[1].session_file = Some("/oxi-browser-chats/new.jsonl".into());
    app.sync_browser_tabs(&egui::Context::default());
    let after = chat(&app, 0, 1);
    assert_ne!(before, after);
    for who in [&before, &after] {
        let snap = call(&mut app, Some(who), tools::SNAPSHOT, json!({})).unwrap();
        assert!(snap.contains(PAGE), "{snap}");
    }
}

#[test]
fn a_call_without_a_chat_uses_the_active_worktrees_own_page() {
    let (mut app, _fake) = app();
    let me = chat(&app, 0, 0);
    navigate(&mut app, &me, PAGE);
    let go = |url: &str| json!({"url": url});
    call(&mut app, None, tools::NAVIGATE, go(OTHER)).unwrap();
    app.select_workspace(1);
    let error = call(&mut app, None, tools::SNAPSHOT, json!({})).unwrap_err();
    assert!(error.contains("no open pages"), "{error}");
    call(&mut app, None, tools::NAVIGATE, go(THIRD)).unwrap();
    assert_eq!(groups(&app, 1), [["One", "Two", &title(THIRD)]]);
    app.select_workspace(0);
    let snap = call(&mut app, None, tools::SNAPSHOT, json!({})).unwrap();
    assert!(snap.contains(OTHER), "{snap}");
}

#[test]
fn switching_to_a_restored_tab_loads_its_page_in_place() {
    let (mut app, _fake) = app();
    let tab = open(&mut app, PAGE);
    // As after a restart: the tab has its address, and no page.
    let root = app.layout_root(0);
    let page = page_of(&app, tab).unwrap();
    app.browser_tabs.tabs.remove(&(root, tab));
    app.browser_tabs.close_page(&page);
    let one = app.chat_tab_of(0, 0).unwrap();
    app.show_tab(one);

    let me = chat(&app, 0, 0);
    let error = call(&mut app, Some(&me), tools::SNAPSHOT, json!({})).unwrap_err();
    let name = format!("tab-{}", tab.number());
    assert!(error.contains(&name) && error.contains(PAGE), "{error}");
    assert!(page_of(&app, tab).is_none());

    let there = chat(&app, 1, 0);
    let switch = json!({"action": "switch", "tab_id": name});
    assert!(call(&mut app, Some(&there), tools::TABS, switch.clone()).is_err());
    let close = json!({"action": "close", "tab_id": name});
    assert!(call(&mut app, Some(&me), tools::TABS, close).is_err());
    let snap = call(&mut app, Some(&me), tools::TABS, switch).unwrap();
    assert!(snap.contains(PAGE), "{snap}");
    assert!(page_of(&app, tab).is_some());
    assert_eq!(app.front_tab().map(|(tab, _)| tab), Some(one));
}

#[test]
fn without_a_browser_the_tab_says_so_and_keeps_the_address() {
    let mut app = app_without_browser();
    app.open_browser_url(PAGE);
    let tab = app.browser_tab_in_front().unwrap();
    let root = app.layout_root(0);
    wait(&mut app, "the failure", |app| {
        app.browser_tabs
            .tab(&root, tab)
            .is_some_and(|tab| tab.error.is_some() && tab.link.is_none())
    });
    assert_eq!(app.browser_tab_url(&root, tab).as_deref(), Some(PAGE));
    assert_eq!(app.browser_tab_title(0, tab), PAGE);
}

#[test]
fn a_page_is_covered_by_menus_settings_and_floating_windows() {
    let (mut app, _fake) = app();
    let tab = open(&mut app, PAGE);
    let page = page_of(&app, tab).unwrap();
    let harness = render(app);
    let ctx = harness.ctx.clone();
    let mut app = harness.into_state();
    let shown = |app: &OxiApp| -> Vec<PageId> {
        let pages = app.uncovered_pages(&ctx);
        pages.into_iter().map(|(page, _)| page).collect()
    };
    assert_eq!(shown(&app), std::slice::from_ref(&page));
    // Where menus show through a page it stays, without the mouse.
    let see_through = |app: &OxiApp| -> Vec<bool> {
        let pages = app.native_pages(&ctx, true);
        pages.into_iter().map(|(_, _, covered)| covered).collect()
    };
    assert_eq!(see_through(&app), [false]);
    egui::Popup::open_id(&ctx, egui::Id::new("menu"));
    assert_eq!(see_through(&app), [true]);
    assert!(app.native_pages(&ctx, false).is_empty());
    assert!(shown(&app).is_empty());
    egui::Popup::close_all(&ctx);

    app.conv.settings_page.open = true;
    assert!(shown(&app).is_empty());
    assert!(see_through(&app).is_empty());
    app.conv.settings_page.open = false;

    egui::DragAndDrop::set_payload(&ctx, crate::app::tab_strip::TabDrag(tab));
    assert!(shown(&app).is_empty());
    egui::DragAndDrop::clear_payload(&ctx);

    let rect = app.browser_tabs.drawn[0].1;
    let float = |at: egui::Pos2| {
        for _ in 0..2 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::Area::new(egui::Id::new("float"))
                    .fixed_pos(at)
                    .show(ui.ctx(), |ui| ui.allocate_space(egui::vec2(20.0, 20.0)));
            });
        }
    };
    float(rect.center());
    assert!(shown(&app).is_empty());
    assert_eq!(see_through(&app), [true]);
    float(rect.left_top() - egui::vec2(0.0, 30.0));
    assert_eq!(shown(&app), [page]);
}

#[test]
fn tooltips_and_menus_show_through_a_page_only_while_drawn() {
    let ctx = egui::Context::default();
    let frame = |order: egui::Order, drawn: bool| {
        let mut over = Vec::new();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            if drawn {
                egui::Area::new(egui::Id::new("over"))
                    .order(order)
                    .fixed_pos(egui::pos2(30.0, 40.0))
                    .show(ui.ctx(), |ui| ui.label("Add Screenshot to Chat"));
            }
            over = super::native::rects_over_pages(ui.ctx());
        });
        over
    };
    for order in [egui::Order::Tooltip, egui::Order::Foreground] {
        frame(order, true);
        let over = frame(order, true);
        assert_eq!(over.len(), 1);
        assert_eq!(over[0].min, egui::pos2(30.0, 40.0));
        assert!(frame(order, false).is_empty());
    }
}

#[test]
fn toolbar_tooltips_open_away_from_the_page() {
    let (mut app, _fake) = app();
    open(&mut app, PAGE);
    let mut harness = render(app);
    let button = harness.get_by_label("Add Screenshot to Chat").rect();
    harness.hover_at(button.center());
    let mut tooltip = None;
    for _ in 0..60 {
        harness.step();
        let layers = harness
            .ctx
            .memory(|memory| memory.areas().visible_layer_ids());
        let shown = layers.into_iter().find(|l| l.order == egui::Order::Tooltip);
        tooltip = shown.and_then(|l| harness.ctx.memory(|memory| memory.area_rect(l.id)));
    }
    let tooltip = tooltip.expect("no tooltip");
    assert!(tooltip.bottom() <= button.top(), "{tooltip} {button}");
}

#[test]
fn each_tab_keeps_its_own_console_and_address_draft() {
    let (mut app, fake) = app();
    let first = open(&mut app, PAGE);
    let second = open(&mut app, OTHER);
    fake.log_error(&fake.showing(OTHER), "boom");
    let root = app.layout_root(0);
    wait(&mut app, "the error", |app| {
        app.browser_tabs.marks(&root, second).errors == 1
    });
    let mut harness = render(app);
    harness.get_by_label(&format!("Title of {OTHER}, 1 error"));
    harness.get_by_label("Console and errors").click();
    harness.run_steps(2);
    harness.get_by_label_contains("boom");
    let address = |harness: &Harness<'_, OxiApp>| {
        let field = harness.get_by_role(egui::accesskit::Role::TextInput);
        field.value().unwrap_or_default()
    };
    assert_eq!(address(&harness), OTHER);
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run_steps(1);
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("/draft");
    harness.run_steps(2);
    let draft = address(&harness);
    assert_ne!(draft, OTHER);

    harness.state_mut().show_tab(first);
    harness.run_steps(3);
    assert!(harness.query_by_label_contains("boom").is_none());
    assert_eq!(address(&harness), PAGE);
    harness.state_mut().show_tab(second);
    harness.run_steps(3);
    harness.get_by_label_contains("boom");
    assert_eq!(address(&harness), draft);
}
