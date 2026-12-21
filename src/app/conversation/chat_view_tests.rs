//! The transcript view draws the chat it is given, whether or not that chat is the current one,
//! and its find bar and message menu act on that chat.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::OxiApp;
use crate::app::state::{SessionKey, Workspace};
use crate::model::{ChatMessage, Session};

fn chat(root: &str, name: &str, topic: &str) -> Session {
    let mut session = OxiApp::blank_session(name);
    session.session_file = Some(format!("{root}/{name}.jsonl"));
    session
        .messages
        .push(ChatMessage::user(&format!("{topic} question"), &[]));
    let mut reply = ChatMessage::streaming_assistant(None);
    reply.append_answer(&format!("{topic} answer"));
    reply.finish_streaming();
    session.messages.push(reply);
    session
}

/// One project with "Current" (about alpha, the open chat) and "Other" (about beta).
fn app() -> (OxiApp, SessionKey, SessionKey) {
    crate::secrets::use_mock_store();
    let dir = std::env::temp_dir().join(format!("oxi-chat-view-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    let root = dir.to_string_lossy().into_owned();
    let mut app = OxiApp::new();
    app.conv.workspaces = vec![Workspace {
        sessions: vec![
            chat(&root, "Current", "alpha"),
            chat(&root, "Other", "beta"),
        ],
        root_path: root,
        active: 0,
        sidebar_folded: false,
        pinned: Vec::new(),
        archived: Vec::new(),
        folded_groups: Vec::new(),
        worktree: None,
        added_at: None,
    }];
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.flow.sessions.clear();
    let (current, other) = (app.session_key(0, 0), app.session_key(0, 1));
    (app, current, other)
}

/// Which chat the harness draws; `None` draws nothing.
fn shown_id() -> egui::Id {
    egui::Id::new("chat_view_tests_shown")
}

fn show(harness: &mut Harness<'_, OxiApp>, key: Option<SessionKey>) {
    harness.ctx.data_mut(|d| d.insert_temp(shown_id(), key));
}

/// The transcript view alone in a window, drawing `key`, its fonts installed first.
fn render(app: OxiApp, key: SessionKey) -> Harness<'static, OxiApp> {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(760.0, 560.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    let shown = ui
                        .ctx()
                        .data(|d| d.get_temp::<Option<SessionKey>>(shown_id()))
                        .flatten();
                    if let Some(key) = shown {
                        let h = ui.available_height();
                        app.render_conversation(ui, key, 640.0, h, 0.0, true);
                    }
                }
            },
            app,
        );
    show(&mut harness, Some(key));
    harness.run_steps(6);
    harness
}

fn shows(harness: &Harness<'_, OxiApp>, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

#[test]
fn a_chat_that_is_not_current_is_drawn_from_its_own_messages_and_view_state() {
    let (app, current, other) = app();
    let harness = render(app, other);

    assert!(shows(&harness, "beta question"));
    assert!(shows(&harness, "beta answer"));
    assert!(!shows(&harness, "alpha question"), "not the current chat's");

    let app = harness.state();
    assert_eq!(app.active_session_key(), current, "drawing does not switch");
    let drawn = app
        .transcript(other)
        .expect("the drawn chat has view state");
    assert!(drawn.viewport.is_some(), "the drawn chat knows where it is");
    assert!(!drawn.scroll_to_bottom_once, "its opening scroll was used");
    // A chat that has never been drawn has no view state yet, and opens at its newest message.
    let untouched = app.transcript(current);
    assert!(untouched.is_none_or(|state| state.viewport.is_none()));
    assert!(
        untouched.is_none_or(|state| state.scroll_to_bottom_once),
        "the current chat still opens at its newest message"
    );
}

/// The open find bar of the chat at `key`: its query and current match.
fn find(harness: &Harness<'_, OxiApp>, key: SessionKey) -> Option<(String, usize)> {
    let find = harness.state().transcript(key)?.find.as_ref()?;
    Some((find.query.clone(), find.current))
}

#[test]
fn the_find_bar_of_a_chat_that_is_not_current_steps_through_and_closes_that_chat() {
    let (mut app, current, other) = app();
    app.find_in_chat("alpha");
    app.select_session_in_workspace(other.workspace_idx, other.session_idx);
    app.find_in_chat("beta");
    app.select_session_in_workspace(current.workspace_idx, current.session_idx);
    let mut harness = render(app, other);

    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    assert_eq!(
        find(&harness, other),
        Some(("beta".into(), 1)),
        "Enter steps to the second match in Other"
    );

    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);
    assert_eq!(find(&harness, other), None, "Escape closes Other's bar");
    assert_eq!(
        find(&harness, current),
        Some(("alpha".into(), 0)),
        "the current chat keeps its own"
    );
}

#[test]
fn the_current_chat_floats_a_find_button_that_opens_its_find_bar() {
    let (app, current, other) = app();
    let mut harness = render(app, other);
    assert!(
        !shows(&harness, "Find in chat"),
        "not on a chat that is not current"
    );

    show(&mut harness, Some(current));
    harness.run_steps(3);
    harness.get_by_label("Find in chat").click();
    harness.run_steps(3);

    assert_eq!(find(&harness, current), Some((String::new(), 0)));
    assert!(
        harness.query_by_label("Find in chat").is_none(),
        "the open bar takes the button's place"
    );
}

#[test]
fn forking_from_the_message_menu_of_a_chat_that_is_not_current_forks_that_chat() {
    let (app, current, other) = app();
    let mut harness = render(app, other);

    harness
        .get_by_label_contains("beta answer")
        .click_secondary();
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .transcript(current)
            .is_none_or(|state| state.message_menu.is_none()),
        "the menu opens in Other, not in the current chat"
    );
    harness.get_by_label("Fork chat from here").click();
    harness.run_steps(2);

    let app = harness.state();
    let fork = app.active_session();
    assert_eq!(fork.title, "Other (fork)");
    let texts: Vec<String> = fork
        .messages
        .iter()
        .map(|message| crate::app::fork::message_text(std::slice::from_ref(message)))
        .collect();
    assert_eq!(texts, ["beta question", "beta answer"]);
}

#[test]
fn a_message_menu_closes_when_its_chat_goes_out_of_view() {
    let (app, _, other) = app();
    let mut harness = render(app, other);
    harness
        .get_by_label_contains("beta answer")
        .click_secondary();
    harness.run_steps(2);
    harness.get_by_label("Copy message");

    show(&mut harness, None);
    harness.run_steps(2);
    show(&mut harness, Some(other));
    harness.run_steps(2);

    assert!(harness.query_by_label("Copy message").is_none());
    assert!(
        harness
            .state()
            .transcript(other)
            .unwrap()
            .message_menu
            .is_none()
    );
}
