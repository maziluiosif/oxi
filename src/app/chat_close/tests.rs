//! Closing chats, driven through the app the way the UI drives it: the effects the layout
//! commands return, carried out (stop, archive, stash, reopen). The close rules themselves are
//! covered in `layout/tests.rs`.

use std::path::Path;
use std::time::{Duration, SystemTime};

use super::*;
use crate::app::SessionKey;
use crate::app::layout::{Busy, Confirm, ConfirmItem};
use crate::app::state::{ConfirmAction, Workspace};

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

/// `/a` with chats from an hour ago (A1), two hours ago (A2) and last week (Old, archived on
/// the first launch); `/b` with one chat from today. Tabs restored.
fn app() -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = vec![
        workspace(
            "/tmp/oxi-close-a",
            vec![
                chat("A1", "a1", HOUR),
                chat("A2", "a2", 2 * HOUR),
                chat("Old", "a3", WEEK),
            ],
        ),
        workspace("/tmp/oxi-close-b", vec![chat("B1", "b1", HOUR)]),
    ];
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.conv.settings.pinned_projects.clear();
    app.conv.sidebar.notice = None;
    app.current_composer_mut().input.clear();
    app.flow.sessions.clear();
    app.restore_layouts();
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

/// The title of the chat in front, if any.
fn current_title(app: &OxiApp) -> Option<String> {
    let key = app.current_chat_key()?;
    Some(app.session_by_key(key).title.clone())
}

/// The row of the chat titled `title` in workspace `wi`.
fn row(app: &OxiApp, wi: usize, title: &str) -> usize {
    app.conv.workspaces[wi]
        .sessions
        .iter()
        .position(|s| s.title == title)
        .unwrap_or_else(|| panic!("no chat {title}"))
}

fn key(app: &OxiApp, wi: usize, title: &str) -> SessionKey {
    app.session_key(wi, row(app, wi, title))
}

/// Closes the chat titled `title` from its tab's ✕.
fn close(app: &mut OxiApp, wi: usize, title: &str) {
    let tab = app
        .chat_tab_of(wi, row(app, wi, title))
        .unwrap_or_else(|| panic!("{title} has a tab"));
    app.close_tabs(wi, crate::app::layout::Command::close(tab));
}

fn archived(app: &OxiApp, wi: usize, file: &str) -> bool {
    app.conv.workspaces[wi].archived.iter().any(|f| f == file)
}

fn archived_at(app: &OxiApp, file: &str) -> Option<u64> {
    app.layouts
        .snapshot_for_test()
        .archived_at
        .get(Path::new(file))
        .copied()
}

#[test]
fn closing_a_chat_tab_archives_it_and_a_refresh_never_brings_it_back() {
    let mut app = app();
    close(&mut app, 0, "A1");

    assert_eq!(tab_titles(&app, 0), ["A2"]);
    assert_eq!(current_title(&app).as_deref(), Some("A2"));
    assert!(archived(&app, 0, "/chats/a1.jsonl"));
    assert!(archived_at(&app, "/chats/a1.jsonl").is_some());
    // The archive is in settings before the next session-list refresh.
    assert!(
        app.conv.settings.workspaces[0]
            .archived
            .contains(&"/chats/a1.jsonl".to_string())
    );

    app.layout_chats_changed(0);
    assert_eq!(tab_titles(&app, 0), ["A2"], "reconcile leaves it closed");
}

#[test]
fn closing_the_last_tab_leaves_the_worktree_without_a_current_chat() {
    let mut app = app();
    close(&mut app, 0, "A1");
    close(&mut app, 0, "A2");

    assert!(tab_titles(&app, 0).is_empty());
    assert_eq!(app.current_chat_key(), None, "the landing view shows");
    app.follow_layout();
    assert!(
        tab_titles(&app, 0).is_empty(),
        "no chat gets a tab by itself"
    );
    assert_eq!(app.current_chat_key(), None);

    // Another worktree still has its chat in front.
    app.select_workspace(1);
    app.follow_layout();
    assert_eq!(current_title(&app).as_deref(), Some("B1"));
}

#[test]
fn closing_a_never_sent_chat_stashes_its_text_and_leaves_nothing_to_reopen() {
    let mut app = app();
    app.select_workspace(1);
    app.follow_layout();
    app.new_chat();
    app.current_composer_mut().input = "half a thought".into();
    assert_eq!(tab_titles(&app, 1), ["B1", "New chat"]);

    close(&mut app, 1, "New chat");
    assert_eq!(tab_titles(&app, 1), ["B1"]);
    assert_eq!(current_title(&app).as_deref(), Some("B1"));
    assert!(
        app.conv.workspaces[1]
            .sessions
            .iter()
            .all(|s| s.title != "New chat"),
        "the never-sent chat is gone"
    );
    let stashed: Vec<&str> = app
        .conv
        .composers
        .stash
        .iter()
        .map(|d| d.text.as_str())
        .collect();
    assert!(stashed.contains(&"half a thought"));
    assert!(
        app.current_composer().input.is_empty(),
        "B1's own draft shows"
    );

    // Its last tab closed, an empty never-sent chat goes without a trace.
    close(&mut app, 1, "B1");
    app.new_chat();
    close(&mut app, 1, "New chat");
    app.follow_layout();
    assert!(tab_titles(&app, 1).is_empty());
    assert_eq!(app.current_chat_key(), None);
    app.reopen_closed_tab();
    assert_eq!(tab_titles(&app, 1), ["B1"], "⌘⇧T skips the never-sent chat");
}

#[test]
fn a_folder_with_no_saved_chats_opens_on_the_landing_view() {
    let mut app = app();
    app.conv.workspaces.push(workspace(
        "/tmp/oxi-close-empty",
        vec![OxiApp::blank_session("New chat")],
    ));
    app.layout_chats_changed(2);
    app.select_workspace(2);
    app.follow_layout();
    assert!(tab_titles(&app, 2).is_empty());
    assert_eq!(app.current_chat_key(), None);

    app.new_chat();
    assert_eq!(tab_titles(&app, 2), ["New chat"]);
    assert_eq!(current_title(&app).as_deref(), Some("New chat"));
}

/// The chat at `key` is answering: a prompt went out and its reply streams in.
fn start_turn(app: &mut OxiApp, key: SessionKey) {
    let session = app.session_mut_by_key(key);
    session.messages_loaded = true;
    session
        .messages
        .push(crate::model::ChatMessage::user("Go", &[]));
    session
        .messages
        .push(crate::model::ChatMessage::streaming_assistant(None));
    app.run_state_mut(key).waiting_response = true;
}

/// The close question on screen, if any.
fn asked(app: &OxiApp) -> Option<(usize, Confirm)> {
    match app.conv.confirm_prompt.clone()? {
        ConfirmAction::CloseTabs { wi, confirm } => Some((wi, confirm)),
        _ => None,
    }
}

/// Answers the close question with OK.
fn agree(app: &mut OxiApp) {
    let (wi, confirm) = asked(app).expect("a close question");
    app.conv.confirm_prompt = None;
    // What `confirm.rs` runs on OK.
    app.close_tabs(wi, confirm.then);
}

#[test]
fn closing_a_working_chat_asks_first_then_stops_it_and_archives_it() {
    let mut app = app();
    let a1 = key(&app, 0, "A1");
    start_turn(&mut app, a1);

    close(&mut app, 0, "A1");
    assert_eq!(
        tab_titles(&app, 0),
        ["A1", "A2"],
        "nothing closes before OK"
    );
    let (_, confirm) = asked(&app).expect("asks first");
    assert_eq!(
        confirm.items,
        [ConfirmItem::BusyChat {
            chat: ChatRef::SessionFile("/chats/a1.jsonl".into()),
            busy: Busy::Working,
        }]
    );

    agree(&mut app);
    let a1 = key(&app, 0, "A1");
    assert!(!app.waiting_response(a1), "the turn was stopped");
    assert!(
        !app.session_by_key(a1).messages.last().unwrap().streaming,
        "its reply was finished"
    );
    assert_eq!(tab_titles(&app, 0), ["A2"]);
    assert!(archived(&app, 0, "/chats/a1.jsonl"));
    assert!(archived_at(&app, "/chats/a1.jsonl").is_some());
}

#[test]
fn the_archive_time_waits_until_the_stop_has_finished() {
    let mut app = app();
    // A remote chat whose server can't be reached: its stop can't finish yet.
    let mut remote = chat("R1", "r1", HOUR);
    remote.session_file = Some("ssh://devbox/chats/r1.jsonl".into());
    let mut other = chat("R2", "r2", 2 * HOUR);
    other.session_file = Some("ssh://devbox/chats/r2.jsonl".into());
    app.conv
        .workspaces
        .push(workspace("ssh://devbox/home/me/proj", vec![remote, other]));
    app.layout_chats_changed(2);
    let r1 = key(&app, 2, "R1");
    start_turn(&mut app, r1);

    close(&mut app, 2, "R1");
    agree(&mut app);
    let file = "ssh://devbox/chats/r1.jsonl";
    assert_eq!(tab_titles(&app, 2), ["R2"], "the tab closes at once");
    assert!(archived(&app, 2, file), "archived at once");
    assert_eq!(archived_at(&app, file), None, "still stopping");
    app.layout_chats_changed(2);
    assert_eq!(tab_titles(&app, 2), ["R2"], "a refresh leaves it closed");

    // The server reports the end of the turn.
    let r1 = key(&app, 2, "R1");
    app.run_state_mut(r1).waiting_response = false;
    app.session_mut_by_key(r1)
        .messages
        .last_mut()
        .unwrap()
        .finish_streaming();
    app.follow_layout();
    assert!(archived_at(&app, file).is_some());
}

#[test]
fn closing_a_chat_with_background_commands_asks_as_monitoring() {
    let mut app = app();
    // Background commands can only be faked on a remote chat (the ACP registry is global).
    let mut remote = chat("R1", "r1", HOUR);
    remote.session_file = Some("ssh://devbox/chats/r1.jsonl".into());
    app.conv
        .workspaces
        .push(workspace("ssh://devbox/home/me/proj", vec![remote]));
    app.layout_chats_changed(2);
    let r1 = key(&app, 2, "R1");
    app.run_state_mut(r1).remote_background_tools = true;

    close(&mut app, 2, "R1");
    let (_, confirm) = asked(&app).expect("asks first");
    assert_eq!(
        confirm.items,
        [ConfirmItem::BusyChat {
            chat: ChatRef::SessionFile("ssh://devbox/chats/r1.jsonl".into()),
            busy: Busy::Monitoring,
        }]
    );
    assert_eq!(tab_titles(&app, 2), ["R1"], "nothing closed yet");
}

#[test]
fn closing_a_lead_stops_its_running_tasks_and_closes_their_views() {
    let mut app = app();
    // A1 delegated a task to W1, which is still answering; W1 shows as a view-only tab.
    let mut task = chat("W1", "w1", HOUR);
    task.config = Some(crate::model::SessionConfig {
        lead: Some("/chats/a1.jsonl".into()),
        ..crate::model::SessionConfig::from_provider(app.conv.settings.active_config())
    });
    app.conv.workspaces[0].sessions.push(task);
    app.layout_chats_changed(0);
    let a1 = key(&app, 0, "A1");
    app.push_demo_worker(
        a1,
        crate::delegation::Status {
            task: "t1".into(),
            state: crate::delegation::TaskState::Running,
            provider: "codex".into(),
            model: String::new(),
            title: "W1".into(),
            chat: Some("/chats/w1.jsonl".into()),
            worktree: None,
            result: None,
            error: None,
            worker: None,
        },
    );
    let w1 = key(&app, 0, "W1");
    start_turn(&mut app, w1);
    app.select_session_in_workspace(0, w1.session_idx);
    app.select_session_in_workspace(0, a1.session_idx);
    assert!(app.chat_tab_of(0, row(&app, 0, "W1")).is_some());

    close(&mut app, 0, "A1");
    let (_, confirm) = asked(&app).expect("its running task counts as busy");
    assert_eq!(
        confirm.items,
        [ConfirmItem::OwnedChat {
            lead: ChatRef::SessionFile("/chats/a1.jsonl".into()),
            chat: ChatRef::SessionFile("/chats/w1.jsonl".into()),
        }]
    );
    agree(&mut app);

    assert!(!app.waiting_response(key(&app, 0, "W1")), "W1 was stopped");
    assert!(
        app.chat_tab_of(0, row(&app, 0, "W1")).is_none(),
        "its view closed"
    );
    assert_eq!(tab_titles(&app, 0), ["A2"]);
    assert!(archived(&app, 0, "/chats/a1.jsonl"));
}

#[test]
fn a_closed_chat_keeps_its_draft_and_reopens_where_it_was() {
    let mut app = app();
    assert_eq!(current_title(&app).as_deref(), Some("A1"));
    app.current_composer_mut().input = "unsent words".into();

    close(&mut app, 0, "A1");
    assert_eq!(current_title(&app).as_deref(), Some("A2"));
    assert!(app.current_composer().input.is_empty(), "A2's own draft");

    app.reopen_closed_tab();
    assert_eq!(tab_titles(&app, 0), ["A1", "A2"], "back in its place");
    assert_eq!(current_title(&app).as_deref(), Some("A1"));
    assert_eq!(app.current_composer().input, "unsent words");
    assert!(!archived(&app, 0, "/chats/a1.jsonl"));
    assert_eq!(archived_at(&app, "/chats/a1.jsonl"), None);

    // From the landing view too.
    close(&mut app, 0, "A1");
    close(&mut app, 0, "A2");
    app.reopen_closed_tab();
    assert_eq!(tab_titles(&app, 0), ["A2"]);
    assert_eq!(current_title(&app).as_deref(), Some("A2"));
}

#[test]
fn deleting_a_chat_stops_it_closes_its_tab_and_drops_its_draft() {
    let mut app = app();
    let a1 = key(&app, 0, "A1");
    start_turn(&mut app, a1);
    app.current_composer_mut().input = "for A1".into();
    let a2 = key(&app, 0, "A2");
    app.composer_mut(a2).input = "for A2".into();

    assert!(
        app.delete_session(a1.session_idx),
        "a running chat can be deleted"
    );
    app.follow_layout();
    assert_eq!(tab_titles(&app, 0), ["A2"]);
    assert_eq!(current_title(&app).as_deref(), Some("A2"));
    assert_eq!(
        app.current_composer().input,
        "for A2",
        "A2's own draft, not A1's"
    );
    assert!(
        app.flow.sessions.values().all(|run| !run.waiting_response),
        "its turn was stopped"
    );

    // Closed, then deleted: ⌘⇧T has nothing to bring back.
    close(&mut app, 0, "A2");
    let a2 = row(&app, 0, "A2");
    app.delete_session(a2);
    app.reopen_closed_tab();
    assert!(tab_titles(&app, 0).is_empty());
}

#[test]
fn sending_to_an_archived_chat_brings_it_back_as_a_tab() {
    let mut app = app();
    std::fs::create_dir_all("/tmp/oxi-close-a").unwrap();
    close(&mut app, 0, "A1");
    assert_eq!(tab_titles(&app, 0), ["A2"]);

    // Any send path: here a bare `/plan`, which reaches no agent.
    let a1 = key(&app, 0, "A1");
    app.composer_mut(a1).input = "/plan".into();
    app.send_message_for(a1, false);
    app.follow_layout();

    assert_eq!(tab_titles(&app, 0), ["A2", "A1"], "at the end of the group");
    assert_eq!(current_title(&app).as_deref(), Some("A1"));
    assert!(!archived(&app, 0, "/chats/a1.jsonl"));
    assert_eq!(archived_at(&app, "/chats/a1.jsonl"), None);
}

/// Appends `lines` to session file `path` and dates the change `secs_ahead` from now.
fn append(path: &Path, lines: &[&str], secs_ahead: u64) {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    for line in lines {
        writeln!(file, "{line}").unwrap();
    }
    file.set_modified(SystemTime::now() + Duration::from_secs(secs_ahead))
        .unwrap();
}

#[test]
fn a_chat_continued_elsewhere_after_its_archive_comes_back_but_not_for_a_rename() {
    let dir = crate::app_dirs::test_root().join(format!(
        "chat-close-continued-{:?}",
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a1.jsonl");
    std::fs::write(
        &path,
        "{\"type\":\"session\",\"id\":\"a1\"}\n\
         {\"type\":\"session_info\",\"name\":\"A1\"}\n\
         {\"message\":{\"content\":\"first\",\"role\":\"user\"},\"type\":\"message\"}\n",
    )
    .unwrap();
    let mut app = app();
    let a1 = row(&app, 0, "A1");
    app.conv.workspaces[0].sessions[a1].session_file = Some(path.to_string_lossy().into());
    app.layout_chats_changed(0);
    close(&mut app, 0, "A1");
    assert_eq!(tab_titles(&app, 0), ["A2"]);

    // A rename and a late reply change the file but add no user message.
    let text = std::fs::read_to_string(&path).unwrap().replace(
        "\"name\":\"A1\"",
        "\"name\":\"A1, renamed on another machine with a title longer than its last line\"",
    );
    std::fs::write(&path, text).unwrap();
    append(
        &path,
        &[
            "{\"message\":{\"content\":[{\"text\":\"late\",\"type\":\"text\"}],\"role\":\"assistant\"},\"type\":\"message\"}",
        ],
        5,
    );
    app.layout_chats_changed(0);
    assert_eq!(tab_titles(&app, 0), ["A2"], "still closed");

    // Another client sends a message in it.
    append(
        &path,
        &["{\"message\":{\"content\":\"from my phone\",\"role\":\"user\"},\"type\":\"message\"}"],
        10,
    );
    app.layout_chats_changed(0);
    assert_eq!(tab_titles(&app, 0), ["A2", "A1"], "back, at the end");
    let file = path.to_string_lossy();
    assert!(!archived(&app, 0, &file));
    assert_eq!(archived_at(&app, &file), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The landing view alone in a window, its fonts installed before it first draws.
fn landing_harness(app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => app.render_landing_view(ui),
            },
            app,
        );
    harness.run_steps(4);
    harness
}

#[test]
fn the_landing_view_starts_a_chat_or_reopens_a_recently_archived_one() {
    use egui_kittest::kittest::Queryable as _;
    let mut app = app();
    close(&mut app, 0, "A1");
    close(&mut app, 0, "A2");
    assert_eq!(current_title(&app), None);

    let mut harness = landing_harness(app);
    for label in ["New Chat", "New Terminal", "Open File", "A1", "A2", "Old"] {
        harness.get_by_label(label);
    }

    harness.get_by_label("Old").click();
    harness.run_steps(2);
    let app = harness.state_mut();
    app.follow_layout();
    assert_eq!(tab_titles(app, 0), ["Old"]);
    assert_eq!(current_title(app).as_deref(), Some("Old"));
    assert!(!archived(app, 0, "/chats/a3.jsonl"));

    close(app, 0, "Old");
    let mut harness = landing_harness(std::mem::replace(app, OxiApp::new()));
    harness.get_by_label("New Chat").click();
    harness.run_steps(2);
    let app = harness.state_mut();
    app.follow_layout();
    assert_eq!(tab_titles(app, 0), ["New chat"]);

    let new_chat = app.chat_tab_of(0, row(app, 0, "New chat")).unwrap();
    app.close_tabs(0, crate::app::layout::Command::close(new_chat));
    let mut harness = landing_harness(std::mem::replace(app, OxiApp::new()));
    harness.get_by_label("New Terminal").click();
    harness.run_steps(1);
    let app = harness.state_mut();
    assert!(app.terminal_tab_in_front().is_some(), "a terminal tab");
    assert_eq!(current_title(app), None, "still no chat in front");
}

#[test]
fn a_tabs_close_button_and_cmd_w_close_chats() {
    use egui_kittest::kittest::Queryable as _;
    let app = app();
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(800.0, 60.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => app.render_focused_tab_strip(ui),
            },
            app,
        );
    harness.run_steps(4);
    harness.get_by_label("Close A2").click();
    harness.run_steps(2);
    let app = harness.state_mut();
    app.follow_layout();
    assert_eq!(tab_titles(app, 0), ["A1"]);
    assert!(archived(app, 0, "/chats/a2.jsonl"));

    // ⌘W with no document in front closes the chat in front.
    app.close_current_chat_tab();
    assert!(tab_titles(app, 0).is_empty());
    assert_eq!(current_title(app), None);
    app.close_current_chat_tab();
    assert!(tab_titles(app, 0).is_empty(), "nothing left to close");
}

#[test]
fn cmd_w_on_a_web_page_closes_it_and_not_the_chat_behind_it() {
    use crate::app::layout::{Command, Place, Reveal, TabKey};
    let mut app = app();
    app.apply_layout(
        0,
        Command::OpenBrowser {
            url: Some("http://localhost:3000/".into()),
            place: Place::Active,
            reveal: Reveal::Focus,
        },
    );
    assert_eq!(app.front_tab().unwrap().1, &TabKey::Browser);
    let mut harness = egui_kittest::Harness::builder().build_ui_state(
        |ui, app: &mut OxiApp| app.handle_tab_command_keys(ui.ctx()),
        app,
    );
    harness.run_steps(1);

    let close = if cfg!(target_os = "macos") {
        egui::Modifiers::MAC_CMD.plus(egui::Modifiers::COMMAND)
    } else {
        egui::Modifiers::CTRL
    };
    harness.key_press_modifiers(close, egui::Key::W);
    harness.run_steps(2);

    let app = harness.state();
    assert_ne!(app.front_tab().unwrap().1, &TabKey::Browser);
    assert_eq!(tab_titles(app, 0), ["A1", "A2"]);
}

#[test]
fn closing_the_current_chat_behind_a_terminal_leaves_the_terminal_in_front() {
    let mut app = app();
    app.select_session_in_workspace(0, row(&app, 0, "A2"));
    app.current_composer_mut().input = "for A2".into();
    app.select_session_in_workspace(0, row(&app, 0, "A1"));
    app.current_composer_mut().input = "for A1".into();
    app.open_terminal_tab();
    let terminal = app.terminal_tab_in_front();
    assert!(terminal.is_some());

    close(&mut app, 0, "A1");
    app.follow_layout();

    assert_eq!(app.terminal_tab_in_front(), terminal);
    assert_eq!(current_title(&app).as_deref(), Some("A2"));
    assert_eq!(app.active_session_key(), key(&app, 0, "A2"));
    assert_eq!(app.current_composer().input, "for A2");
    let a1 = app.composer(key(&app, 0, "A1"));
    assert_eq!(a1.input, "for A1", "kept for when it reopens");
}
