//! Each chat's status, driven through the app the way a turn drives it: agent events, a Stop,
//! a crash journal found at start. The priority rules themselves are covered in
//! `layout/status/tests.rs`.

use std::path::PathBuf;
use std::sync::mpsc;

use eframe::egui;

use super::*;
use crate::agent::{AgentEvent, AgentOutcome};
use crate::app::state::Workspace;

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

/// Where chat `name` of this test is saved: the test sandbox, a folder per test thread.
fn chat_file(name: &str) -> String {
    let dir = format!("oxi-status-{:?}", std::thread::current().id());
    let file = crate::app_dirs::test_root()
        .join(dir)
        .join(format!("{name}.jsonl"));
    file.to_string_lossy().into_owned()
}

/// A saved chat whose messages have not been read.
fn chat(title: &str, file: &str) -> crate::model::Session {
    let mut session = OxiApp::blank_session(title);
    session.session_file = Some(chat_file(file));
    session.messages_loaded = false;
    session
}

/// One worktree with chats A and B as tabs, A open.
fn app() -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = vec![workspace(
        "/tmp/oxi-status-a",
        vec![chat("A", "a"), chat("B", "b")],
    )];
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.flow.sessions.clear();
    app.restore_layouts();
    app
}

fn key(session_idx: usize) -> SessionKey {
    SessionKey {
        workspace_idx: 0,
        session_idx,
    }
}

fn status(app: &OxiApp, si: usize) -> ChatStatus {
    app.chat_status(0, si)
}

/// Starts a turn in chat `si` and returns the agent's end of it.
fn start_turn(app: &mut OxiApp, si: usize) -> mpsc::Sender<AgentEvent> {
    let (tx, rx) = mpsc::channel();
    let key = key(si);
    app.run_state_mut(key).begin_waiting_response();
    app.materialize_prompt(key, "Fix it", &[]);
    app.run_state_mut(key).agent_rx = Some(rx);
    tx
}

/// Runs chat `si`'s turn to `outcome`.
fn finish_turn(app: &mut OxiApp, si: usize, outcome: AgentOutcome) {
    let tx = start_turn(app, si);
    tx.send(AgentEvent::Finished(outcome)).unwrap();
    drop(tx);
    app.drain_agent(&egui::Context::default());
}

#[test]
fn a_turns_outcome_is_stopped_failed_or_done() {
    assert_eq!(turn_outcome(&AgentOutcome::Cancelled), Outcome::Stopped);
    let failed = AgentOutcome::Failed {
        error: "401 Unauthorized".into(),
    };
    assert_eq!(turn_outcome(&failed), Outcome::Failed);
    let success = AgentOutcome::Success { wire_cache: None };
    assert_eq!(turn_outcome(&success), Outcome::Done);
}

#[test]
fn a_chat_shows_how_its_last_turn_ended() {
    let mut app = app();
    assert_eq!(status(&app, 0), ChatStatus::Idle, "no turn yet");

    let tx = start_turn(&mut app, 0);
    assert_eq!(status(&app, 0), ChatStatus::Working);
    tx.send(AgentEvent::Finished(AgentOutcome::Success {
        wire_cache: None,
    }))
    .unwrap();
    drop(tx);
    app.drain_agent(&egui::Context::default());
    assert_eq!(status(&app, 0), ChatStatus::Done);

    let failed = AgentOutcome::Failed {
        error: "overloaded".into(),
    };
    finish_turn(&mut app, 0, failed);
    assert_eq!(status(&app, 0), ChatStatus::Failed);

    finish_turn(&mut app, 0, AgentOutcome::Cancelled);
    assert_eq!(status(&app, 0), ChatStatus::Stopped);
    assert_eq!(status(&app, 1), ChatStatus::Idle, "B ran nothing");
}

#[test]
fn an_agent_that_goes_away_mid_turn_leaves_its_chat_failed() {
    let mut app = app();
    let tx = start_turn(&mut app, 1);
    drop(tx);

    app.drain_agent(&egui::Context::default());

    assert_eq!(status(&app, 1), ChatStatus::Failed);
}

#[test]
fn stopping_a_turn_leaves_its_chat_stopped_and_stopping_an_idle_chat_changes_nothing() {
    let mut app = app();
    let _agent = start_turn(&mut app, 0);

    app.stop_agent_run(key(0));

    assert_eq!(status(&app, 0), ChatStatus::Stopped);
    assert!(
        app.run_state(key(0))
            .is_none_or(|run| !run.waiting_response)
    );

    finish_turn(&mut app, 1, AgentOutcome::Success { wire_cache: None });
    app.stop_agent_run(key(1));
    assert_eq!(status(&app, 1), ChatStatus::Done, "nothing was running");
}

#[test]
fn save_rename_and_title_errors_never_make_a_chat_failed() {
    let mut app = app();
    finish_turn(&mut app, 0, AgentOutcome::Success { wire_cache: None });
    for error in [
        "Save session: read-only file system",
        "Rename chat: permission denied",
        "Save chat title: disk full",
    ] {
        app.run_state_mut(key(0)).stream_error = Some(error.into());
        app.run_state_mut(key(1)).stream_error = Some(error.into());
        assert_eq!(status(&app, 0), ChatStatus::Done, "{error}");
        assert_eq!(status(&app, 1), ChatStatus::Idle, "{error}");
    }
}

#[test]
fn a_chat_that_needs_an_answer_needs_you_before_anything_else() {
    let mut app = app();
    finish_turn(&mut app, 0, AgentOutcome::Cancelled);
    let _agent = start_turn(&mut app, 0);
    app.run_state_mut(key(0)).pending_approval = Some(crate::app::PendingApproval {
        name: "bash".into(),
        summary: "rm -rf target".into(),
        allow_prefix: None,
        elicitation: None,
    });

    assert_eq!(status(&app, 0), ChatStatus::NeedsYou);
}

#[test]
fn a_new_chat_keeps_its_outcome_once_saved() {
    let mut app = app();
    app.new_chat();
    let si = app.conv.workspaces[0].active;
    assert_eq!(app.conv.workspaces[0].sessions[si].session_file, None);
    finish_turn(&mut app, si, AgentOutcome::Success { wire_cache: None });
    // Its first message gave it a session file; its tab takes it on the next frame.
    let saved = app.conv.workspaces[0].sessions[si].session_file.clone();
    let saved = PathBuf::from(saved.expect("saved with its first message"));
    assert_eq!(status(&app, si), ChatStatus::Done);
    app.follow_layout();
    assert_eq!(status(&app, si), ChatStatus::Done);
    let file = app.layouts.snapshot_for_test();
    let layout = &file.worktrees[&PathBuf::from("/tmp/oxi-status-a")];
    let tab = layout.find(&TabKey::Chat(ChatRef::SessionFile(saved)));
    let tab = layout.tab(tab.expect("the tab took the file")).unwrap();
    assert_eq!(tab.last_outcome(), Some(Outcome::Done));
}

/// A worktree in a folder of its own whose one chat is saved, with a turn an earlier process left
/// running. Its chat list has loaded; its messages have not.
struct Crashed {
    app: OxiApp,
    root: PathBuf,
    file: String,
}

impl Crashed {
    fn new() -> Self {
        use crate::session_store::run_journal::TurnJournal;
        crate::secrets::use_mock_store();
        let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-status-crash", "d");
        std::fs::create_dir_all(&root).unwrap();
        let root_str = root.to_string_lossy().into_owned();
        let mut session = OxiApp::blank_session("Crashed");
        session.messages = vec![crate::model::ChatMessage::user("Fix it", &[])];
        crate::session_store::save_session_messages(&root_str, &mut session).unwrap();
        let file = session.session_file.clone().unwrap();
        drop(TurnJournal::start(&file, "Fix it", None).unwrap());
        session.messages.clear();
        session.messages_loaded = false;

        let mut app = OxiApp::new();
        app.conv.workspaces = vec![workspace(&root_str, vec![session])];
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        app.conv.settings.last_active_session_file = None;
        app.flow.sessions.clear();
        app.restore_layouts();
        Self { app, root, file }
    }
}

impl Drop for Crashed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_turn_a_crash_left_unfinished_shows_failed_at_start_and_is_still_reported_when_opened() {
    let mut crashed = Crashed::new();
    let app = &mut crashed.app;
    assert_eq!(status(app, 0), ChatStatus::Idle);

    app.mark_crashed_turns_failed();

    assert_eq!(status(app, 0), ChatStatus::Failed);
    assert!(app.chat_unseen(0, 0), "it failed while nobody looked");
    let recovery = crate::session_store::run_journal::recover(&crashed.file);
    assert!(
        recovery.is_some_and(|r| r.interrupted.is_some()),
        "the chat reports it when it is read"
    );
}

#[test]
fn a_crash_journal_restored_when_a_chat_is_read_leaves_it_failed() {
    let mut crashed = Crashed::new();
    let app = &mut crashed.app;

    app.recover_interrupted_run(key(0));

    assert!(
        app.run_state(key(0))
            .is_some_and(|r| r.interrupted.is_some())
    );
    assert_eq!(status(app, 0), ChatStatus::Failed);
}

// Unseen

/// A context whose window is focused or not.
fn window(focused: bool) -> egui::Context {
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .focused = Some(focused);
    input.focused = focused;
    let _ = ctx.run_ui(input, |_| {});
    ctx
}

fn saved_unseen(app: &OxiApp, si: usize) -> bool {
    let file = app.layouts.snapshot_for_test();
    let layout = &file.worktrees[&PathBuf::from("/tmp/oxi-status-a")];
    let chat = ChatRef::SessionFile(PathBuf::from(chat_file(["a", "b"][si])));
    let tab = layout.find(&TabKey::Chat(chat)).expect("a tab");
    layout.tab(tab).unwrap().unseen()
}

#[test]
fn a_chat_that_finishes_in_the_background_is_unseen_and_saved_until_it_is_shown() {
    let mut app = app();
    let ctx = window(true);
    app.watch_unseen(&ctx);
    let tx = start_turn(&mut app, 1);
    app.watch_unseen(&ctx);
    tx.send(AgentEvent::Finished(AgentOutcome::Success {
        wire_cache: None,
    }))
    .unwrap();
    drop(tx);
    app.drain_agent(&ctx);
    app.watch_unseen(&ctx);

    assert!(app.chat_unseen(0, 1), "B finished behind A");
    assert!(saved_unseen(&app, 1), "layout.json keeps it");
    assert!(!app.chat_unseen(0, 0));

    app.select_session_in_workspace(0, 1);
    app.watch_unseen(&ctx);
    assert!(!app.chat_unseen(0, 1), "shown in a focused window");
    assert!(!saved_unseen(&app, 1));
}

#[test]
fn a_chat_that_finishes_in_an_unfocused_window_is_seen_when_the_window_is_focused_again() {
    let mut app = app();
    let away = window(false);
    app.watch_unseen(&away);
    let tx = start_turn(&mut app, 0);
    app.watch_unseen(&away);
    tx.send(AgentEvent::Finished(AgentOutcome::Failed {
        error: "overloaded".into(),
    }))
    .unwrap();
    drop(tx);
    app.drain_agent(&away);
    app.watch_unseen(&away);
    assert!(
        app.chat_unseen(0, 0),
        "A is in front, but nobody was looking"
    );

    app.watch_unseen(&window(true));

    assert!(!app.chat_unseen(0, 0));
}

#[test]
fn a_background_chat_that_starts_needing_you_is_unseen_and_one_stopped_is_not() {
    let mut app = app();
    let ctx = window(true);
    let _agent = start_turn(&mut app, 1);
    app.watch_unseen(&ctx);
    app.run_state_mut(key(1)).pending_approval = Some(crate::app::PendingApproval {
        name: "bash".into(),
        summary: "cargo test".into(),
        allow_prefix: None,
        elicitation: None,
    });
    app.watch_unseen(&ctx);
    assert!(app.chat_unseen(0, 1), "B needs you behind A");

    app.set_chat_unseen(key(1), false);
    app.run_state_mut(key(1)).pending_approval = None;
    app.watch_unseen(&ctx);
    app.stop_agent_run(key(1));
    app.watch_unseen(&ctx);
    assert_eq!(status(&app, 1), ChatStatus::Stopped);
    assert!(!app.chat_unseen(0, 1), "the user stopped it");
}

#[test]
fn mark_read_and_unread_toggle_a_chat_by_hand() {
    let mut app = app();
    app.watch_unseen(&window(true));

    app.set_chat_unseen(key(1), true);
    assert!(app.chat_unseen(0, 1));
    assert!(saved_unseen(&app, 1));
    app.set_chat_unseen(key(1), false);
    assert!(!app.chat_unseen(0, 1));

    // Mark Unread on the chat in front sticks until the user looks at it again.
    app.set_chat_unseen(key(0), true);
    app.watch_unseen(&window(true));
    assert!(app.chat_unseen(0, 0));
}

// Roll-ups and Smart sort

/// Projects `quiet`, `failed` and `asks`, one chat each, their chat lists loaded. `quiet`'s
/// chat changed last; `failed`'s failed unseen; `asks`' waits on an approval.
fn three_projects() -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    let ago = |secs| std::time::SystemTime::now() - std::time::Duration::from_secs(secs);
    app.conv.workspaces = ["quiet", "failed", "asks"]
        .into_iter()
        .zip([10, 20, 30])
        .map(|(name, age)| {
            let mut session = chat(name, &format!("smart-{name}"));
            session.modified = ago(age);
            workspace(&format!("/tmp/oxi-smart-{name}"), vec![session])
        })
        .collect();
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.conv.settings.pinned_projects.clear();
    app.flow.sessions.clear();
    app.restore_layouts();
    let at = |wi| SessionKey {
        workspace_idx: wi,
        session_idx: 0,
    };
    app.record_outcome(at(1), Outcome::Failed);
    app.set_chat_unseen(at(1), true);
    let _agent = start_turn_at(&mut app, at(2));
    app.run_state_mut(at(2)).pending_approval = Some(crate::app::PendingApproval {
        name: "bash".into(),
        summary: "cargo test".into(),
        allow_prefix: None,
        elicitation: None,
    });
    app
}

/// Starts a turn in chat `key`, which stays running while the returned sender lives.
fn start_turn_at(app: &mut OxiApp, key: SessionKey) -> mpsc::Sender<AgentEvent> {
    let (tx, rx) = mpsc::channel();
    app.run_state_mut(key).begin_waiting_response();
    app.run_state_mut(key).agent_rx = Some(rx);
    tx
}

#[test]
fn smart_sort_raises_the_project_that_needs_you_then_an_unseen_failure() {
    let mut app = three_projects();
    app.conv.settings.sidebar_sort = crate::settings::SidebarSort::LastActivity;
    assert_eq!(
        app.sidebar_projects(),
        [1, 2, 0],
        "Last activity: live rows count as now and tie, then the newest"
    );

    app.conv.settings.sidebar_sort = crate::settings::SidebarSort::Smart;
    assert_eq!(app.sidebar_projects(), [2, 1, 0]);

    // Looked at, the failure ranks by its last activity like the rest.
    app.set_chat_unseen(
        SessionKey {
            workspace_idx: 1,
            session_idx: 0,
        },
        false,
    );
    assert_eq!(app.sidebar_projects(), [2, 0, 1]);
}

// Notifications

#[test]
fn a_finished_notification_waits_a_moment_and_goes_once() {
    use crate::app::notify::FINISHED_DELAY;
    use std::time::{Duration, Instant};
    let mut app = app();
    let before = Instant::now();
    finish_turn(&mut app, 0, AgentOutcome::Success { wire_cache: None });
    let after = Instant::now();

    let early = before + FINISHED_DELAY - Duration::from_millis(100);
    assert_eq!(app.due_finished_notices(early), Vec::<SessionKey>::new());
    assert_eq!(app.due_finished_notices(after + FINISHED_DELAY), [key(0)]);
    assert_eq!(
        app.due_finished_notices(after + 10 * FINISHED_DELAY),
        Vec::<SessionKey>::new(),
        "sent once"
    );
}

#[test]
fn a_finished_notification_is_dropped_when_the_chat_works_again() {
    use crate::app::notify::FINISHED_DELAY;
    use std::time::Instant;
    let mut app = app();
    finish_turn(&mut app, 0, AgentOutcome::Success { wire_cache: None });
    finish_turn(&mut app, 1, AgentOutcome::Success { wire_cache: None });
    let _agent = start_turn(&mut app, 1);

    let due = Instant::now() + FINISHED_DELAY;
    assert_eq!(
        app.due_finished_notices(due),
        [key(0)],
        "B is working again"
    );
}

#[test]
fn failed_and_stopped_turns_are_not_delayed_as_finished() {
    use crate::app::notify::FINISHED_DELAY;
    use std::time::Instant;
    let mut app = app();
    let failed = AgentOutcome::Failed {
        error: "overloaded".into(),
    };
    finish_turn(&mut app, 0, failed);
    finish_turn(&mut app, 1, AgentOutcome::Cancelled);

    let due = Instant::now() + FINISHED_DELAY;
    assert_eq!(app.due_finished_notices(due), Vec::<SessionKey>::new());
}

#[test]
fn owned_chats_never_notify_and_others_only_in_the_background() {
    let mut app = app();
    app.conv.settings.notify_in_background = true;
    let config = crate::model::SessionConfig::from_provider(app.conv.settings.active_config());
    app.conv.workspaces[0].sessions[1].config = Some(crate::model::SessionConfig {
        lead: Some(chat_file("a")),
        ..config
    });

    assert!(app.notifies(key(0), false));
    assert!(!app.notifies(key(0), true), "oxi is in front");
    assert!(!app.notifies(key(1), false), "an owned chat");
    app.conv.settings.notify_in_background = false;
    assert!(!app.notifies(key(0), false), "turned off");
}

// Glyphs

/// Seam 3: each status has its glyph on the chat's tab, named for screen readers; Idle has none.
#[test]
fn the_tab_strip_shows_each_status_glyph() {
    use egui_kittest::kittest::Queryable as _;
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    // A remote worktree: its background tools are a run-state flag, so a chat can be
    // monitoring without a live agent.
    let root = "ssh://devbox/home/me/oxi-status";
    let titles = [
        "Asks", "Runs", "Watches", "Broke", "Halted", "Shipped", "Fresh",
    ];
    let sessions = titles
        .iter()
        .map(|title| {
            let mut session = OxiApp::blank_session(*title);
            session.session_file = Some(format!("ssh://devbox/chats/{title}.jsonl"));
            session.messages_loaded = false;
            session
        })
        .collect();
    app.conv.workspaces = vec![workspace(root, sessions)];
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.flow.sessions.clear();
    app.layout_chats_changed(0);
    app.run_state_mut(key(0)).pending_approval = Some(crate::app::PendingApproval {
        name: "bash".into(),
        summary: "cargo test".into(),
        allow_prefix: None,
        elicitation: None,
    });
    app.run_state_mut(key(1)).begin_waiting_response();
    app.run_state_mut(key(2)).remote_background_tools = true;
    app.record_outcome(key(3), Outcome::Failed);
    app.record_outcome(key(4), Outcome::Stopped);
    app.record_outcome(key(5), Outcome::Done);
    let statuses: Vec<ChatStatus> = (0..titles.len()).map(|si| status(&app, si)).collect();
    assert_eq!(
        statuses,
        [
            ChatStatus::NeedsYou,
            ChatStatus::Working,
            ChatStatus::Monitoring,
            ChatStatus::Failed,
            ChatStatus::Stopped,
            ChatStatus::Done,
            ChatStatus::Idle,
        ]
    );

    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 60.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_focused_tab_strip(ui),
            },
            app,
        );
    harness.run_steps(3);

    let glyphs = [
        ("Asks", "Needs you"),
        ("Runs", "Working"),
        ("Watches", "Monitoring"),
        ("Broke", "Failed"),
        ("Halted", "Stopped"),
        ("Shipped", "Done"),
    ];
    for (title, status) in glyphs {
        let tab = harness.get_by_label(title).rect();
        let glyph = harness.get_by_label(&format!("Status: {status}")).rect();
        assert!(
            tab.contains_rect(glyph),
            "{title}'s tab holds its {status} glyph"
        );
    }
    assert_eq!(
        harness.query_all_by_label_contains("Status: ").count(),
        glyphs.len(),
        "an idle chat has no glyph"
    );
}

/// Seam 3: a chat row in the sidebar shows the same glyph as its tab.
#[test]
fn a_sidebar_chat_row_shows_its_status_glyph() {
    use egui_kittest::kittest::Queryable as _;
    let mut app = app();
    app.record_outcome(key(0), Outcome::Failed);
    app.run_state_mut(key(1)).begin_waiting_response();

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

    // The row and its title label share the chat's title.
    let row = |title: &str| {
        let row = harness.query_all_by_label(title).next();
        row.unwrap_or_else(|| panic!("{title} is listed")).rect()
    };
    // The checkout row above rolls the chats up with the same glyphs.
    let glyph_beside = |status: &str, row: egui::Rect| {
        harness
            .query_all_by_label(&format!("Status: {status}"))
            .any(|glyph| (glyph.rect().center().y - row.center().y).abs() < 4.0)
    };
    assert!(glyph_beside("Failed", row("A")));
    assert!(glyph_beside("Working", row("B")));
}

/// Seam 3: a tab's menu marks its chat read or unread.
#[test]
fn a_tabs_menu_marks_its_chat_unread_and_read() {
    use egui_kittest::kittest::Queryable as _;
    let app = app();
    // Tall enough for the whole tab menu.
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(800.0, 400.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_focused_tab_strip(ui),
            },
            app,
        );
    harness.run_steps(3);

    harness.get_by_label("B").click_secondary();
    harness.run_steps(2);
    harness.get_by_label("Mark as Unread").click();
    harness.run_steps(2);
    assert!(harness.state().chat_unseen(0, 1));

    harness.get_by_label("B").click_secondary();
    harness.run_steps(2);
    harness.get_by_label("Mark as Read").click();
    harness.run_steps(2);
    assert!(!harness.state().chat_unseen(0, 1));
}

/// Seam 3: a checkout row shows the most urgent glyph of its chats, and so does its project row
/// once folded.
#[test]
fn a_checkout_row_and_a_folded_project_row_roll_up_their_chats() {
    use egui_kittest::kittest::Queryable as _;
    let mut app = app();
    app.run_state_mut(key(0)).begin_waiting_response();
    app.record_outcome(key(1), Outcome::Failed);
    app.set_chat_unseen(key(1), true);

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
    let glyph_in = |harness: &egui_kittest::Harness<'_, OxiApp>, row: &str, status: &str| {
        let row = harness.get_by_label(row).rect();
        harness
            .query_all_by_label(&format!("Status: {status}"))
            .any(|glyph| row.contains_rect(glyph.rect()))
    };
    assert!(
        glyph_in(&harness, "Checkout oxi-status-a", "Failed"),
        "B failed unseen: it tops A working"
    );
    assert!(
        !glyph_in(&harness, "Project oxi-status-a", "Failed"),
        "an open project leaves it to its rows"
    );

    harness.state_mut().set_chat_unseen(key(1), false);
    harness.run_steps(2);
    assert!(
        glyph_in(&harness, "Checkout oxi-status-a", "Working"),
        "a failure looked at no longer counts"
    );

    harness.state_mut().conv.workspaces[0].sidebar_folded = true;
    harness.run_steps(3);
    assert!(glyph_in(&harness, "Project oxi-status-a", "Working"));
}
