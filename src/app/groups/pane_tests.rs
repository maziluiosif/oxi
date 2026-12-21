//! Two chats side by side in two groups, drawn the way the window draws them: each group shows
//! its own chat from that chat's own state, and nothing the other group does reaches the
//! current chat.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::agent::ApprovalDecision;
use crate::app::state::{SessionKey, Workspace};
use crate::app::{OxiApp, PendingApproval};
use crate::model::{ChatMessage, Session, SessionConfig};
use crate::settings::LlmProviderKind;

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

fn config(app: &OxiApp, provider: LlmProviderKind, model: &str) -> SessionConfig {
    let mut config = SessionConfig::from_provider(app.conv.settings.provider(provider));
    config.model_id = model.into();
    config
}

/// "Left" (about alpha, on Claude with `opus-left`) is focused, with "left draft" in the
/// composer; "Right" (about beta, on Codex with `gpt-right`) is in the other group.
fn app() -> (OxiApp, SessionKey, SessionKey) {
    let (mut app, left, right) = one_group();
    app.open_chat_beside(right);
    app.conv.composer.input = "left draft".into();
    (app, left, right)
}

/// "Left" and "Right" as tabs of one group, Left in front.
fn one_group() -> (OxiApp, SessionKey, SessionKey) {
    crate::secrets::use_mock_store();
    let dir = std::env::temp_dir().join(format!("oxi-split-panes-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    let root = dir.to_string_lossy().into_owned();
    let mut app = OxiApp::new();
    let mut left = chat(&root, "Left", "alpha");
    left.config = Some(config(&app, LlmProviderKind::ClaudeCodeAcp, "opus-left"));
    let mut right = chat(&root, "Right", "beta");
    right.config = Some(config(&app, LlmProviderKind::CodexAcp, "gpt-right"));
    app.conv.workspaces = vec![Workspace {
        sessions: vec![left, right],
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
    app.conv.settings.last_active_session_file = None;
    app.flow.sessions.clear();
    app.layout_chats_changed(0);
    app.select_session_in_workspace(0, 0);
    app.restore_active_session_config();
    let (left, right) = (app.session_key(0, 0), app.session_key(0, 1));
    (app, left, right)
}

/// The chat titles of each group, left to right.
fn groups(app: &OxiApp) -> Vec<Vec<String>> {
    let layout = app.active_layout().expect("loaded");
    layout
        .groups()
        .into_iter()
        .map(|group| {
            layout
                .group(group)
                .unwrap()
                .tabs()
                .iter()
                .map(|tab| {
                    let crate::app::layout::TabKey::Chat(chat) = layout.tab(*tab).unwrap().key()
                    else {
                        panic!("only chats here")
                    };
                    let si = app.session_of_chat(0, chat).unwrap();
                    app.conv.workspaces[0].sessions[si].title.clone()
                })
                .collect()
        })
        .collect()
}

/// Drags the tab labelled `tab` to `onto` and drops it there.
fn drag_tab(harness: &mut Harness<'_, OxiApp>, tab: &str, onto: egui::Pos2) {
    let from = harness.get_by_label(tab).rect().center();
    harness.hover_at(from);
    harness.run_steps(1);
    harness.drag_at(from);
    harness.run_steps(1);
    harness.hover_at(onto);
    harness.run_steps(2);
    harness.drop_at(onto);
    harness.run_steps(3);
}

/// The centre's groups as the window draws them, its fonts installed first.
fn render(app: OxiApp) -> Harness<'static, OxiApp> {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1280.0, 720.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    assert!(app.render_groups(ui), "the worktree's tabs have loaded");
                }
            },
            app,
        );
    harness.run_steps(6);
    harness
}

/// The horizontal middle of the widget labelled `text`, which must be on screen once.
fn x_of(harness: &Harness<'_, OxiApp>, text: &str) -> f32 {
    harness.get_by_label_contains(text).rect().center().x
}

/// The window's horizontal middle: the left pane is left of it, the right pane right of it.
const MIDDLE: f32 = 640.0;

/// Right's agent asks to run `cargo test`; its answer arrives on the returned channel.
fn right_asks(app: &mut OxiApp, right: SessionKey) -> std::sync::mpsc::Receiver<ApprovalDecision> {
    let (tx, rx) = std::sync::mpsc::channel();
    let run = app.run_state_mut(right);
    run.waiting_response = true;
    run.approval_tx = Some(tx);
    run.pending_approval = Some(PendingApproval {
        name: "bash".into(),
        summary: "cargo test --workspace".into(),
        allow_prefix: None,
        elicitation: None,
    });
    rx
}

fn session<'a>(app: &'a OxiApp, title: &str) -> &'a Session {
    app.conv.workspaces[0]
        .sessions
        .iter()
        .find(|session| session.title == title)
        .unwrap_or_else(|| panic!("no chat called {title}"))
}

#[test]
fn forking_from_the_other_panes_message_menu_forks_that_chat_and_leaves_the_focused_one_alone() {
    let (app, _, _) = app();
    let mut harness = render(app);

    harness
        .get_by_label_contains("beta answer")
        .click_secondary();
    harness.run_steps(2);
    harness.get_by_label("Fork chat from here").click();
    harness.run_steps(2);

    let app = harness.state();
    let fork = app.active_session();
    assert_eq!(fork.title, "Right (fork)");
    let texts: Vec<String> = fork
        .messages
        .iter()
        .map(|message| crate::app::fork::message_text(std::slice::from_ref(message)))
        .collect();
    assert_eq!(texts, ["beta question", "beta answer"]);
    assert_eq!(
        app.conv.settings.active_provider,
        LlmProviderKind::CodexAcp,
        "the composer works with the fork's agent"
    );
    assert_eq!(app.conv.settings.active_config().model_id, "gpt-right");
    assert_eq!(
        session(app, "Left").input_text,
        "left draft",
        "Left keeps its draft"
    );
    assert_eq!(session(app, "Right").input_text, "");
}

#[test]
fn each_pane_shows_its_own_chats_messages_error_and_approval() {
    let (mut app, left, right) = app();
    app.run_state_mut(left).stream_error = Some("left failed: the server hung up".into());
    let _answers = right_asks(&mut app, right);
    let harness = render(app);

    assert!(x_of(&harness, "alpha answer") < MIDDLE);
    assert!(x_of(&harness, "beta answer") > MIDDLE);
    assert!(
        x_of(&harness, "left failed") < MIDDLE,
        "Left's error is shown over Left only"
    );
    assert!(
        x_of(&harness, "cargo test --workspace") > MIDDLE,
        "Right's approval card is shown in Right's pane only"
    );
    assert_eq!(harness.query_all_by_label("Allow once").count(), 1);
}

#[test]
fn enter_answers_the_approval_shown_in_the_other_pane_for_that_chat() {
    let (mut app, left, right) = app();
    let answers = right_asks(&mut app, right);
    let mut harness = render(app);
    // Typing goes to the composer until the user clicks away from it (into Left's messages).
    harness.get_by_label_contains("alpha answer").click();
    harness.run_steps(2);

    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);

    assert!(matches!(answers.try_recv(), Ok(ApprovalDecision::Approve)));
    let app = harness.state();
    assert!(app.run_state(right).unwrap().pending_approval.is_none());
    assert_eq!(app.active_session_key(), left, "focus stays where it was");
}

#[test]
fn each_pane_names_its_own_agent_and_model_and_the_composer_keeps_the_focused_chats() {
    let (app, _, right) = app();
    let harness = render(app);

    assert!(
        x_of(&harness, "opus-left") < MIDDLE,
        "the composer shows Left's model"
    );
    assert!(harness.query_by_label_contains("gpt-right").is_none());
    let app = harness.state();
    assert_eq!(
        app.conv.settings.active_provider,
        LlmProviderKind::ClaudeCodeAcp
    );
    assert_eq!(app.conv.settings.active_config().model_id, "opus-left");
    let label = app.pane_label(right);
    assert!(label.ends_with("· Codex · gpt-right"), "{label}");
}

#[test]
fn a_chat_never_opened_shows_the_agent_and_model_it_will_run_with_in_the_other_pane() {
    let (mut app, _, right) = app();
    app.conv.workspaces[0].sessions[1].config = None;
    let harness = render(app);

    // New chats run with the agent and model last picked in the composer: Left's.
    let label = harness.state().pane_label(right);
    assert!(label.ends_with("· Claude · opus-left"), "{label}");
}

#[test]
fn each_group_has_its_own_strip_and_a_tab_dragged_onto_the_other_strip_moves_there() {
    let (app, _, _) = app();
    let mut harness = render(app);
    assert!(x_of(&harness, "Close Left") < MIDDLE, "Left's tab, left");
    assert!(x_of(&harness, "Close Right") > MIDDLE, "Right's tab, right");

    let onto = harness.get_by_label("Right").rect().right_center() - egui::vec2(4.0, 0.0);
    drag_tab(&mut harness, "Left", onto);

    let app = harness.state();
    assert_eq!(
        groups(app),
        [vec!["Right", "Left"]],
        "the left group closed"
    );
}

#[test]
fn dropping_a_tab_on_the_right_quarter_of_the_centre_splits_the_view() {
    let (app, _, _) = one_group();
    let mut harness = render(app);
    assert_eq!(groups(harness.state()), [vec!["Left", "Right"]]);

    drag_tab(&mut harness, "Right", egui::pos2(1200.0, 400.0));

    assert_eq!(groups(harness.state()), [vec!["Left"], vec!["Right"]]);
}
