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

fn key(workspace_idx: usize, session_idx: usize) -> SessionKey {
    SessionKey {
        workspace_idx,
        session_idx,
    }
}

/// `/a` with chats from an hour ago (A1), two hours ago (A2) and last week (Old); `/b` with one
/// chat from today. Nothing loaded yet.
fn app() -> OxiApp {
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
fn tab_titles(app: &OxiApp, wi: usize) -> Vec<String> {
    app.chat_tabs(wi)
        .expect("the chat list has loaded")
        .iter()
        .map(|tab| app.conv.workspaces[wi].sessions[tab.si].title.clone())
        .collect()
}

fn active_title(app: &OxiApp) -> String {
    app.active_session().title.clone()
}

/// The row of the chat titled `title` in workspace `wi`.
fn row(app: &OxiApp, wi: usize, title: &str) -> usize {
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

#[test]
fn tabs_and_active_tabs_survive_a_restart_without_loading_messages() {
    let dir = crate::app_dirs::test_root().join(format!(
        "chat-tabs-restart-{:?}",
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("layout.json");

    // Reconcile drops tabs whose session file is gone, so these exist.
    let with_files = |mut app: OxiApp| {
        for session in &mut app.conv.workspaces[0].sessions {
            let name = Path::new(session.session_file.as_deref().unwrap())
                .file_name()
                .unwrap()
                .to_owned();
            let file = dir.join(name);
            std::fs::write(&file, "").unwrap();
            session.session_file = Some(file.to_string_lossy().into_owned());
        }
        app
    };
    let mut first = with_files(app());
    first.layouts = Layouts::load_from(path.clone());
    first.restore_layouts();
    let a2 = first.chat_tab_of(0, row(&first, 0, "A2")).unwrap();
    first.apply_layout(0, Command::Reorder { tab: a2, index: 0 });
    first.select_session_in_workspace(1, 0);
    first.select_session_in_workspace(0, row(&first, 0, "A1"));
    first.flush_layout_json();

    let mut second = with_files(app());
    // The archive from the first launch is in settings by now.
    second.conv.workspaces[0].archived = first.conv.workspaces[0].archived.clone();
    second.layouts = Layouts::load_from(path);
    second.restore_layouts();
    assert_eq!(tab_titles(&second, 0), ["A2", "A1"]);
    assert_eq!(active_title(&second), "A1");
    assert_eq!(second.conv.sidebar.notice, None, "the notice was handled");
    let loaded: Vec<bool> = second.conv.workspaces[0]
        .sessions
        .iter()
        .map(|s| s.messages_loaded)
        .collect();
    assert_eq!(loaded, [false, false, false], "messages load when shown");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unreachable_remote_keeps_its_saved_tabs() {
    let mut app = app();
    let root = "ssh://devbox/home/me/proj";
    app.conv.workspaces.push(workspace(root, Vec::new()));
    app.conv.workspaces[2]
        .sessions
        .push(OxiApp::blank_session("New chat"));
    let mut saved = Layout::new();
    let mut store = LayoutStore::default();
    store.insert(PathBuf::from(root), saved.clone());
    let remote_chat = TabKey::Chat(ChatRef::SessionFile(PathBuf::from(
        "ssh://devbox/chats/r1.jsonl",
    )));
    store.apply(
        Path::new(root),
        Command::Open {
            key: remote_chat.clone(),
            place: Place::Active,
        },
        &NoFacts,
    );
    saved = store.layout(Path::new(root)).unwrap().clone();
    app.layouts.store = store;

    app.restore_layouts();
    assert!(app.chat_tabs(2).is_none(), "not listed yet");
    let file = app.layouts.snapshot_for_test();
    assert_eq!(file.worktrees[Path::new(root)], saved, "kept as saved");
}

#[test]
fn startup_opens_layout_jsons_active_worktree_over_the_settings_last_active_one() {
    let workspaces = vec![
        workspace("/w/a", Vec::new()),
        workspace("/w/b", Vec::new()),
        workspace("/w/c", Vec::new()),
    ];
    let open = |layout: Option<&str>, settings: Option<&str>| {
        startup_workspace(&workspaces, layout.map(Path::new), settings, "/w/c")
    };
    assert_eq!(
        open(Some("/w/b"), Some("/w/a")),
        1,
        "layout.json supersedes"
    );
    assert_eq!(
        open(Some("/w/gone"), Some("/w/a")),
        0,
        "a worktree oxi no longer has: the setting"
    );
    assert_eq!(
        open(None, Some("/w/a")),
        0,
        "no active worktree: the setting"
    );
    assert_eq!(open(None, None), 2, "then the folder oxi was launched in");
    assert_eq!(open(None, Some("/w/gone")), 2);
    assert_eq!(
        startup_workspace(&workspaces, None, None, "/elsewhere"),
        0,
        "else the first"
    );
}

/// Idle chats, no unsaved files, no busy terminals: for building a saved layout.
struct NoFacts;

impl Facts for NoFacts {
    fn chat(&self, _: &ChatRef) -> ChatFacts {
        ChatFacts::default()
    }
    fn unsaved(&self, _: &DocRef) -> bool {
        false
    }
    fn terminal_busy(&self, _: TabId) -> bool {
        false
    }
}

#[test]
fn a_restored_layout_is_probed_off_the_ui_thread_and_a_missing_files_tab_goes_when_it_answers() {
    let dir = crate::app_dirs::test_root()
        .join(format!("chat-tabs-probe-{:?}", std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let kept = TabKey::File(dir.join("kept.rs"));
    let gone = TabKey::File(dir.join("gone.rs"));
    std::fs::write(dir.join("kept.rs"), "").unwrap();
    let mut app = app();
    app.conv.workspaces[0] = workspace(
        &dir.to_string_lossy(),
        vec![OxiApp::blank_session("New chat")],
    );
    let mut store = LayoutStore::default();
    store.insert(dir.clone(), Layout::new());
    for key in [&kept, &gone] {
        store.apply(
            &dir,
            Command::Open {
                key: key.clone(),
                place: Place::Active,
            },
            &NoFacts,
        );
    }
    app.layouts.store = store;
    let files = |app: &OxiApp| -> Vec<TabKey> {
        let layout = app.layouts.store.layout(&dir).unwrap();
        let group = layout.group(layout.active_group()).unwrap();
        group
            .tabs()
            .iter()
            .map(|tab| layout.tab(*tab).unwrap().key().clone())
            .collect()
    };

    app.restore_layouts();
    assert_eq!(
        files(&app),
        [kept.clone(), gone.clone()],
        "not probed yet: unknown keeps"
    );

    app.wait_for_layout_probes();
    assert_eq!(files(&app), [kept], "the missing file's tab goes");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Seam 3: the sidebar lists a worktree's chat tabs, in strip order.
#[test]
fn the_sidebar_lists_a_worktrees_chat_tabs_in_strip_order() {
    let mut app = app();
    app.restore_layouts();
    app.new_chat();
    // A title of its own: the toolbar's New chat button has the same label.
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

    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(320.0, 900.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => app.render_sidebar(ui),
            },
            app,
        );
    harness.run_steps(6);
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
