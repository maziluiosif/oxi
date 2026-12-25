//! History in the right sidebar, driven through the app the way the UI drives it: what it
//! lists, and what clicking a chat there does to the worktree's tabs.

use std::time::{Duration, SystemTime};

use super::*;
use crate::app::state::Workspace;
use crate::settings::RightSidebarTab;
use egui_kittest::kittest::Queryable as _;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// A saved chat changed `age_secs` ago.
fn chat(title: &str, file: &str, age_secs: u64) -> crate::model::Session {
    let mut session = OxiApp::blank_session(title);
    session.session_file = Some(format!("/chats/{file}.jsonl"));
    session.modified = SystemTime::now() - Duration::from_secs(age_secs);
    session.messages_loaded = false;
    session
}

fn workspace(root: &str, sessions: Vec<crate::model::Session>) -> Workspace {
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

/// `/a` with chats from an hour ago (A1), two hours ago (A2) and last week (Old, archived on
/// the first launch); `/b` with one chat from half an hour ago (B1), open. Tabs restored, and
/// History on every project.
fn app() -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = vec![
        workspace(
            "/tmp/oxi-history-a",
            vec![
                chat("A1", "a1", HOUR),
                chat("A2", "a2", 2 * HOUR),
                chat("Old", "a3", 8 * DAY),
            ],
        ),
        workspace("/tmp/oxi-history-b", vec![chat("B1", "b1", HOUR / 2)]),
    ];
    app.conv.active_workspace = 1;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.conv.settings.pinned_projects.clear();
    app.conv.sidebar.notice = None;
    app.current_composer_mut().input.clear();
    app.conv.history = HistoryState {
        project: HistoryProject::All,
        ..Default::default()
    };
    app.flow.sessions.clear();
    app.restore_layouts();
    app
}

/// What History lists, top to bottom: each chat's title, and whether it is marked archived.
fn listed(app: &mut OxiApp) -> Vec<(String, bool)> {
    app.history_chats()
        .into_iter()
        .map(|chat| (app.session_by_key(chat.key).title.clone(), chat.archived))
        .collect()
}

fn titles(app: &mut OxiApp) -> Vec<String> {
    listed(app).into_iter().map(|(title, _)| title).collect()
}

#[test]
fn history_lists_every_chat_newest_first_and_marks_the_archived_ones() {
    let mut app = app();

    assert_eq!(
        listed(&mut app),
        [
            ("B1".to_string(), false),
            ("A1".to_string(), false),
            ("A2".to_string(), false),
            ("Old".to_string(), true),
        ]
    );
}

#[test]
fn history_keeps_its_project_and_period_filters_and_its_search() {
    let mut app = app();
    app.conv.history.project = HistoryProject::Root("/tmp/oxi-history-a".into());
    assert_eq!(titles(&mut app), ["A1", "A2", "Old"]);
    app.conv.history.days = Some(7);
    assert_eq!(titles(&mut app), ["A1", "A2"], "Old changed last week");
    app.conv.history.project = HistoryProject::All;
    assert_eq!(titles(&mut app), ["B1", "A1", "A2"]);
    app.conv.history.days = None;

    app.conv.history.query = " OLD ".into();
    assert_eq!(titles(&mut app), ["Old"], "titles match, whatever the case");
    app.conv.workspaces[1].sessions[0]
        .messages
        .push(crate::model::ChatMessage::user(
            "Verifică exportul CSV",
            &[],
        ));
    app.conv.history.query = "csv".into();
    assert_eq!(titles(&mut app), ["B1"], "so do loaded messages");
    assert_eq!(
        app.history_search_preview(SessionKey {
            workspace_idx: 1,
            session_idx: 0
        }),
        Some("Verifică exportul CSV")
    );
}

/// Runs the app's global shortcuts each frame, nothing drawn.
fn shortcuts_harness(app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(400.0, 300.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| app.handle_global_shortcuts(ui.ctx()),
            app,
        );
    harness.run_steps(2);
    harness
}

#[test]
fn cmd_shift_h_opens_history_and_cmd_shift_e_opens_it_with_its_search_focused() {
    use eframe::egui::{Key, Modifiers};
    let mut app = app();
    if app.conv.right_sidebar.open {
        app.toggle_right_sidebar();
    }
    let cmd_shift = if cfg!(target_os = "macos") {
        Modifiers::MAC_CMD.plus(Modifiers::COMMAND)
    } else {
        Modifiers::CTRL.plus(Modifiers::COMMAND)
    }
    .plus(Modifiers::SHIFT);
    let mut harness = shortcuts_harness(app);

    harness.key_press_modifiers(cmd_shift, Key::H);
    harness.run_steps(2);
    assert!(harness.state().history_shown());
    assert!(!harness.state().conv.history.focus_search);
    assert_eq!(
        harness.state().conv.settings.right_sidebar_tab,
        RightSidebarTab::History,
        "remembered like the other tabs"
    );

    harness.state_mut().toggle_right_sidebar();
    harness.key_press_modifiers(cmd_shift, Key::E);
    harness.run_steps(2);
    assert!(harness.state().history_shown());
    assert!(harness.state().conv.history.focus_search);
    harness.state_mut().toggle_right_sidebar();
}

#[test]
fn show_more_opens_history_on_the_project_at_any_age() {
    let mut app = app();
    app.conv.history.days = Some(1);

    app.show_project_history(0);
    assert!(app.history_shown());
    assert_eq!(
        app.conv.history.project,
        HistoryProject::Root("/tmp/oxi-history-a".into())
    );
    assert_eq!(app.conv.history.days, None);

    app.show_project_history(1);
    assert_eq!(
        app.conv.history.project,
        HistoryProject::Current,
        "the project in front"
    );
    app.toggle_right_sidebar();
}

#[test]
fn history_starts_on_the_current_project_and_follows_it() {
    let mut app = app();
    app.conv.history = HistoryState::default();
    assert_eq!(titles(&mut app), ["B1"]);

    let a2 = key(&app, 0, "A2");
    app.open_history_chat(a2);
    assert_eq!(titles(&mut app), ["A1", "A2", "Old"]);

    app.conv.history.project = HistoryProject::Root("/tmp/oxi-history-b".into());
    assert_eq!(titles(&mut app), ["B1"], "a picked project stays");

    app.conv.history.project = HistoryProject::Current;
    app.conv.no_workspace = true;
    assert_eq!(
        titles(&mut app),
        ["B1"],
        "no project in front: every project"
    );
}

#[test]
fn historys_project_can_be_changed_from_the_current_one() {
    let mut app = app();
    app.conv.history = HistoryState::default();
    let mut harness = history_harness(app);
    assert!(harness.query_by_label("A1").is_none());

    harness.get_by_label_contains("Current project").click();
    harness.run_steps(3);
    harness.get_by_label("All projects").click();
    harness.run_steps(3);

    assert_eq!(harness.state().conv.history.project, HistoryProject::All);
    assert!(harness.query_by_label("A1").is_some());
    assert!(harness.query_by_label("B1").is_some());
}

/// The titles of worktree `wi`'s chat tabs, in strip order.
fn tab_titles(app: &OxiApp, wi: usize) -> Vec<String> {
    app.chat_tabs(wi)
        .expect("the chat list has loaded")
        .iter()
        .map(|tab| app.conv.workspaces[wi].sessions[tab.si].title.clone())
        .collect()
}

/// The title of the chat in front, if any.
fn current_title(app: &OxiApp) -> Option<String> {
    let key = app.current_chat_key()?;
    Some(app.session_by_key(key).title.clone())
}

/// The key of the chat titled `title` in workspace `wi`.
fn key(app: &OxiApp, wi: usize, title: &str) -> SessionKey {
    let si = app.conv.workspaces[wi]
        .sessions
        .iter()
        .position(|s| s.title == title)
        .unwrap_or_else(|| panic!("no chat {title}"));
    app.session_key(wi, si)
}

#[test]
fn opening_an_archived_chat_unarchives_it_at_the_end_of_its_worktrees_active_group() {
    let mut app = app();
    assert_eq!(tab_titles(&app, 0), ["A1", "A2"]);

    let old = key(&app, 0, "Old");
    app.open_history_chat(old);

    assert_eq!(app.conv.active_workspace, 0, "switched to its worktree");
    assert_eq!(tab_titles(&app, 0), ["A1", "A2", "Old"]);
    assert_eq!(current_title(&app).as_deref(), Some("Old"));
    assert!(app.conv.workspaces[0].archived.is_empty());
    assert_eq!(listed(&mut app)[3], ("Old".to_string(), false));
}

#[test]
fn opening_an_active_chat_focuses_its_tab() {
    let mut app = app();

    let a2 = key(&app, 0, "A2");
    app.open_history_chat(a2);

    assert_eq!(app.conv.active_workspace, 0);
    assert_eq!(tab_titles(&app, 0), ["A1", "A2"], "no tab added");
    assert_eq!(current_title(&app).as_deref(), Some("A2"));
}

#[test]
fn the_moved_to_history_notice_opens_history() {
    let mut app = app();
    if app.conv.right_sidebar.open {
        app.toggle_right_sidebar();
    }
    assert_eq!(
        app.conv.sidebar.notice.as_deref(),
        Some("1 older chat moved to History"),
        "Old was archived on the first launch"
    );
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(300.0, 500.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_sidebar(ui),
            },
            app,
        );
    harness.run_steps(3);

    harness.get_by_label("Open History").click();
    harness.run_steps(2);
    assert!(harness.state().history_shown());
    assert_eq!(harness.state().conv.history.project, HistoryProject::All);
    assert!(harness.state().conv.sidebar.notice.is_none());
    harness.state_mut().toggle_right_sidebar();
}

#[test]
fn deleting_a_chat_of_another_worktree_leaves_the_chat_in_front_alone() {
    let mut app = app();
    let a1 = key(&app, 0, "A1");
    app.run_state_mut(key(&app, 0, "A2")).stream_error = Some("offline".into());

    assert!(app.delete_chat(a1));

    assert_eq!(app.conv.active_workspace, 1, "no worktree switch");
    assert_eq!(current_title(&app).as_deref(), Some("B1"));
    assert_eq!(titles(&mut app), ["B1", "A2", "Old"]);
    assert_eq!(tab_titles(&app, 0), ["A2"], "its tab went with it");
    let a2 = key(&app, 0, "A2");
    assert!(
        app.run_state(a2)
            .is_some_and(|run| run.stream_error.as_deref() == Some("offline")),
        "the rows after it keep their state"
    );
}

#[test]
fn deleting_the_last_chat_of_another_worktree_leaves_it_a_blank_one() {
    let mut app = app();
    app.select_session_in_workspace(0, 0);
    let b1 = key(&app, 1, "B1");

    assert!(app.delete_chat(b1));

    assert_eq!(app.conv.active_workspace, 0);
    assert_eq!(app.conv.workspaces[1].sessions.len(), 1);
    assert!(app.conv.workspaces[1].sessions[0].session_file.is_none());
    assert_eq!(app.conv.workspaces[1].active, 0);
}

#[test]
fn an_archived_chat_exports_from_its_file_without_being_opened() {
    let dir = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-history-export", "d");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("old.jsonl").to_string_lossy().into_owned();
    let mut saved = OxiApp::blank_session("Old");
    saved.session_file = Some(file.clone());
    saved.messages = vec![crate::model::ChatMessage::user(
        "Why does the retry loop spin?",
        &[],
    )];
    crate::session_store::save_session_messages(&dir.to_string_lossy(), &mut saved).unwrap();
    let mut app = app();
    let old = key(&app, 0, "Old");
    let ws = &mut app.conv.workspaces[0];
    ws.sessions[old.session_idx].session_file = Some(file.clone());
    ws.archived = vec![file.clone()];

    let markdown = app.chat_markdown(old).expect("a local chat file");

    assert!(markdown.starts_with("# Old\n"), "{markdown}");
    assert!(
        markdown.contains("## User\n\nWhy does the retry loop spin?"),
        "{markdown}"
    );
    assert_eq!(app.conv.active_workspace, 1, "not opened");
    assert_eq!(app.conv.workspaces[0].archived, [file], "still archived");
    assert!(!app.session_by_key(old).messages_loaded);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The right sidebar alone in a window, on History, its fonts installed before it draws.
fn history_harness(mut app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
    app.conv.right_sidebar.open = true;
    app.conv.right_sidebar.tab = RightSidebarTab::History;
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(360.0, 600.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => app.render_right_sidebar(ui),
            },
            app,
        );
    harness.run_steps(6);
    harness
}

#[test]
fn the_history_tab_marks_archived_chats_and_offers_open_export_and_delete() {
    use egui::accesskit::Role;
    let mut harness = history_harness(app());

    assert!(harness.query_by_role(Role::TextInput).is_some(), "search");
    for filter in ["All projects", "All", "Today", "7d", "30d"] {
        assert!(harness.query_by_label(filter).is_some(), "{filter} filter");
    }
    for title in ["B1", "A1", "A2", "Old"] {
        assert!(harness.query_by_label(title).is_some(), "{title} listed");
    }
    assert_eq!(harness.query_all_by_label("Archived").count(), 1);

    harness.get_by_label("Old").click_secondary();
    harness.run_steps(3);
    for item in ["Open", "Export as Markdown…", "Delete chat…"] {
        assert!(harness.query_by_label(item).is_some(), "{item} in the menu");
    }
    harness.get_by_label("Open").click();
    harness.run_steps(3);
    assert_eq!(harness.state().conv.active_workspace, 0);
    assert_eq!(current_title(harness.state()).as_deref(), Some("Old"));
    assert_eq!(harness.query_all_by_label("Archived").count(), 0);

    harness.state_mut().conv.history.query = "z".into();
    harness.run_steps(3);
    assert!(harness.query_by_label("No chats found").is_some());
    harness.get_by_label("Clear").click();
    harness.run_steps(3);
    assert!(harness.state().conv.history.query.is_empty());
    assert!(harness.query_by_label("B1").is_some());
}
