//! The app's chat tabs, driven through the app the way the UI drives it: chat lists loading,
//! chat switches, new chats, keys and restarts. The tab rules themselves are covered in
//! `layout/tests.rs`.

use std::time::Duration;

use eframe::egui;
use egui_kittest::kittest::Queryable as _;

use super::*;
use crate::app::SessionKey;
use crate::app::state::Workspace;
use crate::app::tab_strip::TabStep;

const HOUR: u64 = 3600;
const WEEK: u64 = 7 * 24 * HOUR;

/// A saved chat changed `age_secs` ago.
fn chat(title: &str, file: &str, age_secs: u64) -> crate::model::Session {
    let mut session = OxiApp::blank_session(title);
    session.session_file = Some(format!("/chats/{file}.jsonl"));
    session.modified = SystemTime::now() - Duration::from_secs(age_secs);
    session.messages_loaded = false;
    session
}

pub(in crate::app) fn workspace(root: &str, sessions: Vec<crate::model::Session>) -> Workspace {
    Workspace {
        root_path: root.into(),
        sessions,
        active: 0,
        sidebar_folded: false,
        pinned: Vec::new(),
        archived: Vec::new(),
        folded_groups: Vec::new(),
        added_at: None,
        worktree: None,
    }
}

fn key(workspace_idx: usize, session_idx: usize) -> SessionKey {
    SessionKey {
        workspace_idx,
        session_idx,
    }
}

/// `/a` with chats from an hour ago (A1), two hours ago (A2) and last week (Old); `/b` with one
/// chat from today. Nothing loaded yet.
pub(in crate::app) fn app() -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = vec![
        workspace(
            "/tmp/oxi-tabs-a",
            vec![
                chat("A1", "a1", HOUR),
                chat("A2", "a2", 2 * HOUR),
                chat("Old", "a3", WEEK),
            ],
        ),
        workspace("/tmp/oxi-tabs-b", vec![chat("B1", "b1", HOUR)]),
    ];
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.conv.settings.pinned_projects.clear();
    app.conv.sidebar.notice = None;
    app.flow.sessions.clear();
    app
}

/// The titles of worktree `wi`'s chat tabs, in strip order.
pub(in crate::app) fn tab_titles(app: &OxiApp, wi: usize) -> Vec<String> {
    app.chat_tabs(wi)
        .expect("the chat list has loaded")
        .iter()
        .map(|tab| app.conv.workspaces[wi].sessions[tab.si].title.clone())
        .collect()
}

pub(in crate::app) fn active_title(app: &OxiApp) -> String {
    app.active_session().title.clone()
}

/// The row of the chat titled `title` in workspace `wi`.
pub(in crate::app) fn row(app: &OxiApp, wi: usize, title: &str) -> usize {
    app.conv.workspaces[wi]
        .sessions
        .iter()
        .position(|s| s.title == title)
        .unwrap_or_else(|| panic!("no chat {title}"))
}

#[test]
fn first_launch_keeps_recent_chats_as_tabs_archives_the_rest_and_says_so_once() {
    let mut app = app();
    assert!(app.chat_tabs(0).is_none(), "no tabs before the list loads");

    app.restore_layouts();

    assert_eq!(tab_titles(&app, 0), ["A1", "A2"], "newest first");
    assert_eq!(tab_titles(&app, 1), ["B1"]);
    assert_eq!(app.conv.workspaces[0].archived, ["/chats/a3.jsonl"]);
    assert_eq!(
        app.conv.sidebar.notice.as_deref(),
        Some("1 older chat moved to History")
    );
    assert_eq!(active_title(&app), "A1", "the newest tab is shown");

    // A folder added later is migrated by the same rules, without a notice.
    app.conv.sidebar.notice = None;
    app.conv.workspaces.push(workspace(
        "/tmp/oxi-tabs-c",
        vec![chat("C1", "c1", HOUR), chat("C old", "c2", WEEK)],
    ));
    app.layout_chats_changed(2);
    assert_eq!(tab_titles(&app, 2), ["C1"]);
    assert_eq!(app.conv.workspaces[2].archived, ["/chats/c2.jsonl"]);
    assert_eq!(app.conv.sidebar.notice, None);
}

#[test]
fn a_worktree_with_old_chats_only_keeps_its_newest() {
    let mut app = app();
    app.conv.workspaces[1] = workspace(
        "/tmp/oxi-tabs-b",
        vec![chat("Older", "b1", 2 * WEEK), chat("Newer", "b2", WEEK)],
    );
    app.restore_layouts();
    assert_eq!(tab_titles(&app, 1), ["Newer"]);
    assert_eq!(
        app.conv.sidebar.notice.as_deref(),
        Some("2 older chats moved to History"),
        "Old from /a and Older from /b"
    );
}

#[test]
fn clicking_a_chat_switches_worktree_and_focuses_its_tab_and_a_worktree_restores_its_own() {
    let mut app = app();
    app.restore_layouts();
    app.select_session_in_workspace(0, row(&app, 0, "A2"));
    assert_eq!(active_title(&app), "A2");

    app.select_session_in_workspace(1, 0);
    assert_eq!(app.active_session_key(), key(1, 0));
    assert_eq!(
        app.layouts.store.active_worktree(),
        Some(Path::new("/tmp/oxi-tabs-b"))
    );

    // Back to /a's row: its active tab, A2, comes back.
    app.select_workspace(0);
    assert_eq!(active_title(&app), "A2");
}

#[test]
fn the_current_chat_follows_the_active_tab() {
    let mut app = app();
    app.restore_layouts();
    let a2 = app.chat_tab_of(0, row(&app, 0, "A2")).unwrap();
    app.apply_layout(0, Command::Focus(a2));
    app.follow_layout();
    assert_eq!(active_title(&app), "A2");

    // In a worktree that isn't shown, its row cache follows too.
    app.conv.workspaces[1]
        .sessions
        .insert(0, chat("B new", "b2", 60));
    app.conv.workspaces[1].active = 1;
    app.layout_chats_changed(1);
    let b_new = app.chat_tab_of(1, 0).unwrap();
    app.apply_layout(1, Command::Focus(b_new));
    app.follow_layout();
    assert_eq!(app.conv.workspaces[1].active, 0);
    assert_eq!(app.conv.active_workspace, 0, "the shown worktree stays");
}

#[test]
fn new_chats_open_at_the_end_and_a_fork_right_after_its_source() {
    let mut app = app();
    app.restore_layouts();
    app.select_session_in_workspace(0, row(&app, 0, "A1"));
    app.new_chat();
    assert_eq!(tab_titles(&app, 0), ["A1", "A2", "New chat"]);
    assert_eq!(active_title(&app), "New chat");

    // Once saved, the new chat's tab names its file, in the same place.
    let fresh = app.active_session_key();
    app.session_mut_by_key(fresh).session_file = Some("/chats/a4.jsonl".into());
    app.follow_layout();
    let layout = app
        .layouts
        .store
        .layout(Path::new("/tmp/oxi-tabs-a"))
        .unwrap();
    let last = *layout
        .group(layout.active_group())
        .unwrap()
        .tabs()
        .last()
        .unwrap();
    assert_eq!(
        layout.tab(last).unwrap().key(),
        &TabKey::Chat(ChatRef::SessionFile("/chats/a4.jsonl".into()))
    );

    let a1 = app.chat_tab_of(0, row(&app, 0, "A1")).unwrap();
    app.select_session_in_workspace(0, row(&app, 0, "A1"));
    app.new_chat_at(Place::After(a1));
    assert_eq!(tab_titles(&app, 0), ["A1", "New chat", "A2", "New chat"]);
}

#[test]
fn a_deleted_new_chat_loses_its_tab() {
    let mut app = app();
    app.restore_layouts();
    app.new_chat();
    assert_eq!(tab_titles(&app, 0).len(), 3);
    app.delete_session(0);
    app.follow_layout();
    assert_eq!(tab_titles(&app, 0), ["A1", "A2"]);
    assert!(["A1", "A2"].contains(&active_title(&app).as_str()));
}

#[test]
fn tab_keys_step_and_pick_tabs_in_strip_order() {
    let mut app = app();
    app.restore_layouts();
    app.new_chat();
    app.select_session_in_workspace(0, row(&app, 0, "A1"));
    assert!(app.step_tab(TabStep::Next));
    assert_eq!(active_title(&app), "A2");
    app.step_tab(TabStep::Next);
    assert_eq!(active_title(&app), "New chat");
    app.step_tab(TabStep::Next);
    assert_eq!(active_title(&app), "A1", "wraps around");
    app.step_tab(TabStep::Previous);
    assert_eq!(active_title(&app), "New chat");

    app.select_tab(2);
    assert_eq!(active_title(&app), "A2");
    app.select_tab(9);
    assert_eq!(active_title(&app), "New chat", "9 is the last tab");
    app.select_tab(5);
    assert_eq!(active_title(&app), "New chat", "no fifth tab");
}

#[test]
fn chats_from_other_clients_become_tabs_and_archived_ones_leave() {
    let mut app = app();
    app.restore_layouts();
    // Another client made a chat in /a.
    app.insert_session_row(0, chat("From phone", "a5", 30));
    app.layout_chats_changed(0);
    assert_eq!(tab_titles(&app, 0), ["A1", "A2", "From phone"]);

    // Archived from the sidebar's menu: its tab goes.
    app.conv.workspaces[0]
        .archived
        .push("/chats/a2.jsonl".into());
    app.layout_chats_changed(0);
    assert_eq!(tab_titles(&app, 0), ["A1", "From phone"]);
}

#[test]
fn an_owned_chat_opens_view_only_and_is_not_listed() {
    let mut app = app();
    let mut worker = chat("Worker", "w1", HOUR);
    worker.config = Some(crate::model::SessionConfig {
        lead: Some("/chats/a1.jsonl".into()),
        ..crate::model::SessionConfig::from_provider(app.conv.settings.active_config())
    });
    app.conv.workspaces[0].sessions.push(worker);
    app.restore_layouts();
    assert_eq!(tab_titles(&app, 0), ["A1", "A2"], "reconcile never adds it");

    app.select_session_in_workspace(0, row(&app, 0, "Worker"));
    let tabs = app.chat_tabs(0).unwrap();
    assert!(tabs.last().unwrap().view_only);
    let ctx = egui::Context::default();
    let worker = key(0, row(&app, 0, "Worker"));
    assert!(
        !app.sidebar_stops(&ctx)
            .contains(&crate::app::sidebar::stepping::SidebarStop::Chat(worker)),
        "the sidebar leaves it out"
    );
    let file = app.layouts.snapshot_for_test();
    let saved = &file.worktrees[Path::new("/tmp/oxi-tabs-a")];
    assert!(
        saved
            .find(&TabKey::Chat(ChatRef::SessionFile(
                "/chats/w1.jsonl".into()
            )))
            .is_some(),
        "kept in memory"
    );
}

#[test]
fn creating_a_worktree_switches_to_it_with_one_chat_tab() {
    let mut app = app();
    app.restore_layouts();
    app.conv.workspaces.push(workspace(
        "/tmp/oxi-tabs-new-tree",
        vec![OxiApp::blank_session("New chat")],
    ));
    app.new_worktree_layout(2);
    app.select_workspace(2);
    app.follow_layout();
    assert_eq!(tab_titles(&app, 2), ["New chat"]);
    assert_eq!(app.active_session_key(), key(2, 0));
}

/// Seam 3: the sidebar lists a worktree's chat tabs, in strip order.
#[test]
fn the_sidebar_lists_a_worktrees_chat_tabs_in_strip_order() {
    let mut app = app();
    app.restore_layouts();
    app.new_chat();
    // A title of its own, to tell it from any other new chat.
    app.active_session_mut().title = "Fresh".into();
    let a1 = app.chat_tab_of(0, row(&app, 0, "A1")).unwrap();
    app.apply_layout(
        0,
        Command::Reorder {
            tab: a1,
            index: usize::MAX,
        },
    );
    assert_eq!(tab_titles(&app, 0), ["A2", "Fresh", "A1"]);

    let mut harness = sidebar_harness(app);
    let top = |label: &str| {
        let row = harness.query_all_by_label(label).next();
        row.unwrap_or_else(|| panic!("{label} is listed"))
            .rect()
            .top()
    };
    assert!(top("A2") < top("Fresh"), "A2 first");
    assert!(top("Fresh") < top("A1"), "then the new chat, then A1");
    assert!(
        harness.query_by_label("Old").is_none(),
        "archived chats are not listed"
    );
    // The main checkout is a row of its own, named after its folder outside a repository.
    assert!(harness.query_by_label("Checkout oxi-tabs-a").is_some());

    // A project row folds and unfolds; it doesn't switch.
    harness.get_by_label("Project oxi-tabs-b").click();
    harness.run_steps(2);
    assert!(harness.state().conv.workspaces[1].sidebar_folded);
    assert_eq!(harness.state().conv.active_workspace, 0);
    harness.get_by_label("Project oxi-tabs-b").click();
    harness.run_steps(2);
    assert!(!harness.state().conv.workspaces[1].sidebar_folded);
    // A worktree row opens that worktree at its active tab.
    harness.get_by_label("Checkout oxi-tabs-b").click();
    harness.run_steps(2);
    assert_eq!(active_title(harness.state()), "B1");
}

fn sidebar_harness(app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(320.0, 600.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => app.render_sidebar(ui),
            },
            app,
        );
    harness.run_steps(6);
    harness
}

fn press(harness: &mut egui_kittest::Harness<'_, OxiApp>, pos: egui::Pos2, pressed: bool) {
    harness.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
}

/// Drags project `name` onto the middle of the row labelled `onto`, checks `during` while it
/// is held there, and drops it.
fn drag_project(
    harness: &mut egui_kittest::Harness<'_, OxiApp>,
    name: &str,
    onto: &str,
    during: impl Fn(&egui_kittest::Harness<'_, OxiApp>),
) {
    let from = harness.get_by_label(name).rect().center();
    let to = harness.get_by_label(onto).rect().center();
    harness.event(egui::Event::PointerMoved(from));
    harness.step();
    press(harness, from, true);
    for i in 1..=8 {
        let pos = from + (to - from) * (i as f32 / 8.0);
        harness.event(egui::Event::PointerMoved(pos));
        harness.step();
    }
    harness.run_steps(2);
    during(harness);
    press(harness, to, false);
    harness.run_steps(3);
}

/// One Projects title: dropping a project on it pins it to the top of the list, dropping a
/// pinned one on the unpinned projects unpins it.
#[test]
fn dragging_onto_the_projects_title_pins_and_onto_unpinned_projects_unpins() {
    let mut app = app();
    app.restore_layouts();
    let mut harness = sidebar_harness(app);
    let names = |harness: &egui_kittest::Harness<'_, OxiApp>| {
        let app = harness.state();
        let tops = app.sidebar_projects();
        tops.into_iter()
            .map(|wi| app.sidebar_project_label(wi))
            .collect::<Vec<_>>()
    };
    let hint = "Projects · Drop here to pin";
    let last = names(&harness)[1].clone();
    let first = names(&harness)[0].clone();
    drag_project(
        &mut harness,
        &format!("Project {last}"),
        "Projects",
        |harness| assert!(harness.query_by_label(hint).is_some(), "nothing pinned yet"),
    );
    let pinned = |harness: &egui_kittest::Harness<'_, OxiApp>| {
        harness.state().conv.settings.pinned_projects.clone()
    };
    assert_eq!(pinned(&harness), [format!("/tmp/{last}")]);
    assert_eq!(names(&harness), [last.clone(), first.clone()]);
    assert!(harness.query_by_label("Pinned").is_none());

    // The title pins at the top, above the ones already pinned.
    drag_project(
        &mut harness,
        &format!("Project {first}"),
        "Projects",
        |harness| assert!(harness.query_by_label(hint).is_none(), "one is pinned"),
    );
    assert_eq!(
        pinned(&harness),
        [format!("/tmp/{first}"), format!("/tmp/{last}")]
    );

    harness.state_mut().conv.settings.pinned_projects = vec![format!("/tmp/{last}")];
    harness.run_steps(2);
    drag_project(
        &mut harness,
        &format!("Project {last}"),
        &format!("Project {first}"),
        |_| {},
    );
    assert!(pinned(&harness).is_empty(), "unpinned");
}

/// "Add a project" is on the Projects title, also with no projects; sorting needs some.
#[test]
fn the_projects_title_adds_a_project_even_with_none_open() {
    let mut harness = sidebar_harness(app());
    let add = harness.get_by_label("Add a project").rect();
    let sort = harness.get_by_label("Projects options").rect();
    assert!(sort.right() <= add.left(), "sort, then add");
    for gone in ["New chat", "Search chats", "More ways to start a chat"] {
        assert!(harness.query_by_label(gone).is_none(), "{gone}");
    }

    let conv = &mut harness.state_mut().conv;
    conv.workspaces.truncate(1);
    conv.no_workspace = true;
    harness.run_steps(2);
    assert!(harness.query_by_label("Projects options").is_none());
    harness.get_by_label("Add a project").click();
    harness.run_steps(3);
    assert!(
        harness
            .query_by_label("Connect to remote host (SSH)…")
            .is_some()
    );
}

/// Seam 3: the strip shows each chat tab with its title.
#[test]
fn the_tab_strip_shows_the_active_worktrees_chat_tabs() {
    let mut app = app();
    app.restore_layouts();
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(700.0, 60.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_focused_tab_strip(ui),
            },
            app,
        );
    harness.run_steps(3);
    let a1 = harness.get_by_label("A1");
    let a2 = harness.get_by_label("A2");
    assert!(a1.rect().left() < a2.rect().left());
    assert!(harness.query_by_label("Old").is_none());
    harness.get_by_label("A2").click();
    harness.run_steps(2);
    assert_eq!(active_title(harness.state()), "A2");
}

/// Seam 3: a long title stays on one line, cut short, whatever kind of whitespace is in it.
#[test]
fn a_long_chat_title_stays_on_one_line_in_its_tab() {
    let mut app = app();
    app.restore_layouts();
    let long = "Investigate why the retry loop\nspins forever once the server drops the stream";
    app.conv.workspaces[0].sessions[0].title = long.into();
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(700.0, 60.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_focused_tab_strip(ui),
            },
            app,
        );
    harness.run_steps(3);

    let tab = harness.get_by_label(long).rect();
    assert!(tab.width() <= 200.0, "{}", tab.width());
    let painted: Vec<_> = harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Investigate") => {
                Some(text.galley.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(painted.len(), 1);
    assert_eq!(painted[0].rows.len(), 1, "one line");
    assert!(painted[0].elided);
}

#[test]
fn new_tab_follows_the_last_tab_and_all_tabs_keeps_to_the_right() {
    let mut app = app();
    app.restore_layouts();
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(900.0, 60.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_focused_tab_strip(ui),
            },
            app,
        );
    harness.run_steps(3);

    let last = harness.get_by_label("A2").rect();
    let new_tab = harness.get_by_label("New tab").rect();
    let all_tabs = harness.get_by_label("All tabs").rect();
    let gap = new_tab.left() - last.right();
    assert!((0.0..=8.0).contains(&gap), "{gap}");
    assert!(
        all_tabs.left() - new_tab.right() > 300.0,
        "{all_tabs:?} {new_tab:?}"
    );
    // The strip fills the title-bar band, clear of the window controls at either edge.
    let window = harness.ctx.content_rect();
    let first = harness.get_by_label("A1").rect();
    assert!(
        first.left() >= window.left() + crate::ui::window_chrome::WINDOW_CONTROLS_W,
        "{first:?}"
    );
    let right_room = window.right() - all_tabs.right();
    let controls = crate::ui::window_chrome::RIGHT_CONTROLS_W;
    assert!(
        (controls..controls + 20.0).contains(&right_room),
        "{right_room}"
    );
}
