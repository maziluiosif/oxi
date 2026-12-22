//! Browser tabs, driven through the app the way the UI, a page or an agent drives them, over a
//! fake Chromium: no test starts a browser. Native WebViews need a person to look at them.

use std::time::{Duration, Instant};

use eframe::egui::{self, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

mod restore;

use super::*;
use crate::app::state::Workspace;
use crate::browser::fake_chromium::FakeChromium;
use crate::browser::tools;

const PAGE: &str = "http://localhost:3000/";
const OTHER: &str = "http://localhost:3000/other";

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

/// Opens `url` as `/browser <url>` does and waits until its page is there.
#[track_caller]
fn open(app: &mut OxiApp, url: &str) -> TabId {
    app.open_browser_url(url);
    let tab = app.browser_tab_in_front().expect("in front");
    wait(app, "the page", |app| page_of(app, tab).is_some());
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

fn agent_navigates(app: &OxiApp, url: &str) {
    let engine = app.browser_tabs.engine().clone();
    crate::runtime::runtime()
        .unwrap()
        .block_on(tools::run(&engine, tools::NAVIGATE, &json!({"url": url})))
        .unwrap();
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
                    app.handle_global_shortcuts(ui.ctx());
                    app.browser_tabs.begin_frame();
                    if app.conv.settings_page.open {
                        return;
                    }
                    assert!(app.render_groups(ui), "the worktree's tabs have loaded");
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
    app.conv.composer.input = format!("/browser {PAGE}");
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
    app.conv.composer.input = "/browser".into();
    app.send_message();
    assert_eq!(groups(&app, 0)[0].last().unwrap(), "New Tab");
}

#[test]
fn a_popup_opens_after_its_page_and_in_front_only_if_that_was() {
    let (mut app, fake) = app();
    let page = open(&mut app, PAGE);
    app.new_browser_tab();
    let empty = app.browser_tab_in_front().unwrap();

    fake.open_popup(&fake.showing(PAGE));
    wait(&mut app, "the popup", |app| groups(app, 0)[0].len() == 5);
    let order: Vec<TabId> = app.strip_tabs(0).unwrap().iter().map(|t| t.tab()).collect();
    let popup = order[3];
    assert_eq!(order[2..], [page, popup, empty]);
    assert_eq!(app.browser_tab_in_front(), Some(empty));

    // It closes itself, and with it its tab. Then the page is in front as it opens another.
    fake.destroy("popup");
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
fn agents_share_a_background_tab_that_takes_no_focus() {
    let (mut app, _fake) = app();
    let mine = open(&mut app, PAGE);
    agent_navigates(&app, OTHER);
    wait(&mut app, "the agent's tab", |app| {
        groups(app, 0)[0].len() == 4
    });
    assert_eq!(app.browser_tab_in_front(), Some(mine));
    assert_eq!(app.browser_tab_title(0, mine), format!("Title of {PAGE}"));

    // From another worktree it is still the same page.
    app.select_workspace(1);
    agent_navigates(&app, "http://localhost:3000/third");
    app.sync_browser_tabs(&egui::Context::default());
    assert_eq!(groups(&app, 1)[0].len(), 2);
    let root = app.layout_root(0);
    let agents = app.strip_tabs(0).unwrap()[3].tab();
    assert_eq!(
        app.browser_tab_url(&root, agents).as_deref(),
        Some("http://localhost:3000/third")
    );
    assert!(app.browser_tabs.marks(&root, agents).agent_active);
    assert!(!app.browser_tabs.marks(&root, mine).agent_active);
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

    app.conv.settings_page.open = true;
    assert!(shown(&app).is_empty());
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
    float(rect.left_top() - egui::vec2(0.0, 30.0));
    assert_eq!(shown(&app), [page]);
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
