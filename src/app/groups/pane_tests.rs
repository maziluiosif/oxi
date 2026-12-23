//! Two chats side by side in two groups, drawn the way the window draws them: each group shows
//! its own chat from that chat's own state, and nothing the other group does reaches the
//! current chat.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::agent::ApprovalDecision;
use crate::app::layout::{Command, Side};
use crate::app::state::{SessionKey, Workspace};
use crate::app::{OxiApp, PendingApproval};
use crate::model::{ChatMessage, Session, SessionConfig};
use crate::settings::LlmProviderKind;

pub(super) fn chat(root: &str, name: &str, topic: &str) -> Session {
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
pub(super) fn one_group() -> (OxiApp, SessionKey, SessionKey) {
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
pub(super) fn groups(app: &OxiApp) -> Vec<Vec<String>> {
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

/// The centre's groups as the window draws them, its fonts installed first, over the title
/// band's window-drag strip (macOS only) as in the window.
pub(super) fn render(app: OxiApp) -> Harness<'static, OxiApp> {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1280.0, 720.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    crate::ui::window_chrome::title_bar_drag_strip(ui);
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

/// The agent of chat `right` asks to run `cargo test`; its answer arrives on the returned channel.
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

/// Left beside Right, which is above "Below" (about gamma), a third chat. Left is focused.
pub(super) fn three_groups() -> OxiApp {
    let (mut app, left, right) = app();
    let root = app.conv.workspaces[0].root_path.clone();
    app.conv.workspaces[0]
        .sessions
        .push(chat(&root, "Below", "gamma"));
    app.layout_chats_changed(0);
    let tab = app.chat_tab_of(0, 2).expect("a tab for Below");
    let group = app.chat_group(0, right.session_idx).unwrap();
    let side = Side::Bottom;
    app.apply_layout(0, Command::SplitGroup { tab, group, side });
    app.select_session_in_workspace(0, left.session_idx);
    assert_eq!(groups(&app), [["Left"], ["Right"], ["Below"]]);
    app
}

/// A chat in each quarter: Left above "Under Left", beside Right above "Under Right". Left is
/// focused.
fn two_by_two() -> OxiApp {
    let (mut app, left, right) = app();
    let root = app.conv.workspaces[0].root_path.clone();
    for (over, name, topic) in [
        (left, "Under Left", "gamma"),
        (right, "Under Right", "delta"),
    ] {
        let chats = &mut app.conv.workspaces[0].sessions;
        chats.push(chat(&root, name, topic));
        let si = chats.len() - 1;
        app.layout_chats_changed(0);
        let tab = app.chat_tab_of(0, si).expect("a tab for the chat");
        let group = app.chat_group(0, over.session_idx).unwrap();
        let side = Side::Bottom;
        app.apply_layout(0, Command::SplitGroup { tab, group, side });
    }
    app.select_session_in_workspace(0, left.session_idx);
    assert_eq!(
        groups(&app),
        [["Left"], ["Under Left"], ["Right"], ["Under Right"]]
    );
    app
}

/// Where each group is drawn, in reading order.
pub(super) fn group_rects(harness: &Harness<'_, OxiApp>) -> Vec<egui::Rect> {
    let groups = harness.state().arrangement().groups.into_iter();
    groups.map(|(_, rect)| rect).collect()
}

/// The accent line over each focused group's strip.
fn focus_lines(harness: &Harness<'_, OxiApp>) -> Vec<(egui::Pos2, egui::Pos2)> {
    let accent = crate::theme::c_accent();
    let shapes = harness.output().shapes.iter();
    shapes
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::LineSegment { points, stroke }
                if stroke.color == accent && points[0].y == points[1].y =>
            {
                Some((points[0], points[1]))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn every_group_of_a_nested_layout_shows_its_strip_and_content_and_the_key_reaches_them_all() {
    let mut harness = render(three_groups());
    let rects = group_rects(&harness);
    assert_eq!(rects.len(), 3);
    let in_group = |harness: &Harness<'_, OxiApp>, label: &str, at: usize| {
        let shown = harness.get_by_label_contains(label).rect();
        assert!(rects[at].contains_rect(shown), "{label}: {shown:?}");
    };

    for focused in [0, 1, 2, 0] {
        for (at, name) in ["Left", "Right", "Below"].iter().enumerate() {
            in_group(&harness, &format!("Close {name}"), at);
        }
        for (at, topic) in ["alpha", "beta", "gamma"].iter().enumerate() {
            in_group(&harness, &format!("{topic} answer"), at);
        }
        let lines = focus_lines(&harness);
        let [(from, to)] = lines[..] else {
            panic!("one group has the focus: {lines:?}")
        };
        assert_eq!(egui::Rangef::new(from.x, to.x), rects[focused].x_range());
        assert_eq!(from.y, rects[focused].top() + 0.5);
        harness.state_mut().focus_other_group();
        harness.run_steps(3);
    }

    harness.state_mut().merge_groups();
    harness.run_steps(3);
    assert_eq!(groups(harness.state()), [["Left", "Right", "Below"]]);
}

#[test]
fn dropping_a_tab_on_the_right_quarter_of_the_centre_splits_the_view() {
    let (app, _, _) = one_group();
    let mut harness = render(app);
    assert_eq!(groups(harness.state()), [vec!["Left", "Right"]]);

    drag_tab(&mut harness, "Right", egui::pos2(1200.0, 400.0));

    assert_eq!(groups(harness.state()), [vec!["Left"], vec!["Right"]]);
}

#[test]
fn a_centre_too_narrow_for_two_groups_takes_no_tab_on_its_right_quarter() {
    let (app, _, _) = one_group();
    let mut harness = render(app);
    // The harness leaves 8 points on either side of the centre.
    for (width, split) in [(616.0, false), (617.0, true)] {
        harness.set_size(egui::vec2(width, 720.0));
        harness.run_steps(4);
        drag_tab(&mut harness, "Right", egui::pos2(560.0, 400.0));
        assert_eq!(groups(harness.state()).len() == 2, split, "at {width}");
    }
}

/// Halfway down the tab strips.
fn strip_y(harness: &Harness<'_, OxiApp>) -> f32 {
    harness.get_by_label("Left").rect().center().y
}

#[test]
fn a_tab_dropped_after_the_last_tab_goes_last_in_its_strip() {
    let (app, _, _) = one_group();
    let mut harness = render(app);
    let onto = egui::pos2(700.0, strip_y(&harness));

    drag_tab(&mut harness, "Left", onto);

    assert_eq!(groups(harness.state()), [vec!["Right", "Left"]]);
}

#[test]
fn a_tab_dropped_after_the_other_strips_last_tab_moves_there_and_the_split_closes() {
    let (app, _, _) = app();
    let mut harness = render(app);
    let onto = egui::pos2(1100.0, strip_y(&harness));

    drag_tab(&mut harness, "Left", onto);

    assert_eq!(groups(harness.state()), [vec!["Right", "Left"]]);
}

#[test]
fn a_tab_dropped_on_the_other_groups_content_moves_there_but_not_on_its_own() {
    let (app, _, _) = app();
    let mut harness = render(app);
    drag_tab(&mut harness, "Left", egui::pos2(300.0, 400.0));
    assert_eq!(
        groups(harness.state()),
        [vec!["Left"], vec!["Right"]],
        "its own group's content takes nothing"
    );

    drag_tab(&mut harness, "Right", egui::pos2(300.0, 400.0));

    assert_eq!(groups(harness.state()), [vec!["Left", "Right"]]);
}

#[test]
fn a_dragged_tab_follows_the_pointer_with_a_grabbing_hand() {
    let (app, _, _) = one_group();
    let mut harness = render(app);
    let from = harness.get_by_label("Left").rect().center();
    let painted = |harness: &Harness<'_, OxiApp>| {
        harness
            .output()
            .shapes
            .iter()
            .filter(|clipped| {
                matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == "Left")
            })
            .count()
    };
    let before = painted(&harness);
    harness.hover_at(from);
    harness.run_steps(1);
    harness.drag_at(from);
    harness.run_steps(1);
    harness.hover_at(egui::pos2(500.0, 300.0));
    harness.run_steps(2);

    assert_eq!(painted(&harness), before + 1, "a copy of the tab");
    assert_eq!(
        harness.output().platform_output.cursor_icon,
        egui::CursorIcon::Grabbing
    );
    harness.drop_at(egui::pos2(500.0, 300.0));
    harness.run_steps(2);
    assert_eq!(painted(&harness), before, "gone once dropped");
}

/// Where the accent insertion line shows while `tab` is held over `onto`, mid-drag.
fn insertion_line_x(harness: &mut Harness<'_, OxiApp>, tab: &str, onto: egui::Pos2) -> f32 {
    let from = harness.get_by_label(tab).rect().center();
    harness.hover_at(from);
    harness.run_steps(1);
    harness.drag_at(from);
    harness.run_steps(1);
    harness.hover_at(onto);
    harness.run_steps(2);
    let accent = crate::theme::c_accent();
    let lines: Vec<f32> = harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            // Only one that shows: inside the rect it is clipped to.
            egui::Shape::LineSegment { points, stroke }
                if stroke.color == accent
                    && points[0].x == points[1].x
                    && clipped.clip_rect.x_range().contains(points[0].x) =>
            {
                Some(points[0].x)
            }
            _ => None,
        })
        .collect();
    harness.drop_at(egui::pos2(640.0, 700.0));
    harness.run_steps(2);
    assert_eq!(lines.len(), 1, "one insertion line: {lines:?}");
    lines[0]
}

#[test]
fn the_insertion_line_sits_in_the_gap_between_tabs() {
    let (app, _, _) = one_group();
    let mut harness = render(app);
    let left = harness.get_by_label("Left").rect();
    let right = harness.get_by_label("Right").rect();

    let before_left = insertion_line_x(
        &mut harness,
        "Right",
        left.left_center() + egui::vec2(3.0, 0.0),
    );
    assert!(
        before_left < left.left() && before_left > left.left() - 4.0,
        "before Left, outside it: {before_left} vs {left:?}"
    );

    let after_right = insertion_line_x(
        &mut harness,
        "Left",
        right.right_center() - egui::vec2(3.0, 0.0),
    );
    assert!(
        after_right > right.right() && after_right < right.right() + 4.0,
        "after Right, outside it: {after_right} vs {right:?}"
    );

    let past_the_end = insertion_line_x(&mut harness, "Left", egui::pos2(700.0, right.center().y));
    assert_eq!(past_the_end, after_right, "past the last tab, the same gap");
    assert_eq!(groups(harness.state()), [vec!["Left", "Right"]]);
}

#[test]
fn the_gap_beside_a_tab_takes_a_drop_as_that_tab_would() {
    let (app, _, _) = one_group();
    let mut harness = render(app);
    let left = harness.get_by_label("Left").rect();
    let in_the_gap = egui::pos2(left.left() - 1.0, left.center().y);

    let line = insertion_line_x(&mut harness, "Right", in_the_gap);
    assert!(line < left.left(), "the line shows in the gap: {line}");

    drag_tab(&mut harness, "Right", in_the_gap);
    assert_eq!(groups(harness.state()), [vec!["Right", "Left"]]);
}

#[test]
fn only_strips_at_the_top_of_the_centre_keep_clear_of_the_window_controls() {
    use crate::ui::window_chrome::{RIGHT_CONTROLS_W, WINDOW_CONTROLS_W};
    // A second group under Left, and one under Right.
    let mut harness = render(two_by_two());
    let window = harness.ctx.content_rect();
    let edges = |harness: &Harness<'_, OxiApp>, name: &str, group: usize| {
        let group = group_rects(harness)[group];
        let tab = harness.get_by_label(name).rect();
        let all_tabs = harness.query_all_by_label("All tabs").map(|n| n.rect());
        let all_tabs = all_tabs.filter(|rect| group.contains_rect(*rect));
        let all_tabs: Vec<_> = all_tabs.collect();
        assert_eq!(all_tabs.len(), 1, "one in {name}'s strip");
        (
            tab.left() - window.left(),
            window.right() - all_tabs[0].right(),
        )
    };

    assert!(edges(&harness, "Left", 0).0 > WINDOW_CONTROLS_W);
    assert!(edges(&harness, "Right", 2).1 >= RIGHT_CONTROLS_W);
    // The harness leaves 8 points around the centre.
    assert!(edges(&harness, "Under Left", 1).0 < 20.0);
    assert!(edges(&harness, "Under Right", 3).1 < 20.0);

    // A tab of a lower strip drags like any other.
    let onto = harness.get_by_label("Right").rect().right_center() - egui::vec2(4.0, 0.0);
    drag_tab(&mut harness, "Under Left", onto);
    assert_eq!(
        groups(harness.state()),
        [
            vec!["Left"],
            vec!["Right", "Under Left"],
            vec!["Under Right"]
        ]
    );
}

/// On macOS empty space in the title band moves and zooms the window; a tab there drags itself.
#[cfg(target_os = "macos")]
#[test]
fn empty_strip_space_moves_the_window_and_a_tab_does_not() {
    let (app, _, _) = one_group();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1280.0, 720.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    crate::ui::window_chrome::title_bar_drag_strip(ui);
                    app.render_groups(ui);
                }
            },
            app,
        );
    harness.run_steps(6);
    let sent = |harness: &Harness<'_, OxiApp>, want: fn(&egui::ViewportCommand) -> bool| {
        harness
            .output()
            .viewport_output
            .values()
            .any(|v| v.commands.iter().any(want))
    };
    let start_drag = |c: &egui::ViewportCommand| matches!(c, egui::ViewportCommand::StartDrag);
    let drag_from = |harness: &mut Harness<'_, OxiApp>, from: egui::Pos2| {
        let mut moved = false;
        harness.hover_at(from);
        harness.run_steps(1);
        harness.drag_at(from);
        for dx in [4.0, 12.0, 40.0] {
            harness.hover_at(from + egui::vec2(dx, 0.0));
            harness.step();
            moved |= sent(harness, start_drag);
        }
        harness.drop_at(from + egui::vec2(40.0, 0.0));
        harness.run_steps(2);
        moved
    };

    let tab = harness.get_by_label("Left").rect().center();
    assert!(!drag_from(&mut harness, tab), "a tab drags itself");
    let empty = egui::pos2(700.0, strip_y(&harness));
    assert!(
        drag_from(&mut harness, empty),
        "empty band space moves the window"
    );
}

#[test]
fn the_divider_is_dragged_from_beside_its_line_without_focusing_that_group() {
    let (app, ..) = app();
    let mut harness = render(app);
    harness.run_steps(2);
    let ratio = |harness: &Harness<'_, OxiApp>| {
        let layout = harness.state().active_layout().unwrap();
        (layout.split_ratio().unwrap(), layout.active_group())
    };
    let (before, focused) = ratio(&harness);
    let line = harness.state().arrangement().dividers[0].line.left();
    // Beside the line, on the side of the group without focus.
    let layout = harness.state().active_layout().unwrap();
    let left_focused = harness.state().shown_groups()[0] == layout.active_group();
    let x = if left_focused { line + 4.0 } else { line - 1.0 };
    let from = egui::pos2(x, 400.0);
    harness.hover_at(from);
    harness.run_steps(2);
    harness.drag_at(from);
    harness.run_steps(2);
    harness.hover_at(from + egui::vec2(100.0, 0.0));
    harness.run_steps(2);
    harness.drop_at(from + egui::vec2(100.0, 0.0));
    harness.run_steps(2);
    let (after, still_focused) = ratio(&harness);
    assert!(after > before + 0.03, "{before} -> {after}");
    assert_eq!(still_focused, focused);
}

/// Presses at `from`, moves by `by` and releases.
fn drag(harness: &mut Harness<'_, OxiApp>, from: egui::Pos2, by: egui::Vec2) {
    harness.hover_at(from);
    harness.run_steps(2);
    harness.drag_at(from);
    harness.run_steps(2);
    harness.hover_at(from + by);
    harness.run_steps(2);
    harness.drop_at(from + by);
    harness.run_steps(2);
}

/// The middle of the divider that is `at` this place in the arrangement.
fn divider(harness: &Harness<'_, OxiApp>, at: usize) -> egui::Pos2 {
    harness.state().arrangement().dividers[at].line.center()
}

#[test]
fn each_divider_resizes_the_two_sides_it_separates() {
    let mut harness = render(two_by_two());
    let sizes = |harness: &Harness<'_, OxiApp>| -> Vec<egui::Vec2> {
        group_rects(harness)
            .iter()
            .map(|rect| rect.size())
            .collect()
    };
    let before = sizes(&harness);
    let half_a_pixel = egui::Vec2::splat(0.5);
    let grown = |harness: &Harness<'_, OxiApp>| -> Vec<egui::Vec2> {
        let now = sizes(harness);
        let grown = now.iter().zip(&before).map(|(now, before)| *now - *before);
        grown.map(|by| (by / 10.0).round() * 10.0).collect()
    };
    // From inside the gap, a point wide.
    let left = divider(&harness, 0) - half_a_pixel;
    drag(&mut harness, left, egui::vec2(0.0, 50.0));
    let (none, tall) = (egui::Vec2::ZERO, egui::vec2(0.0, 50.0));
    assert_eq!(grown(&harness), [tall, -tall, none, none]);

    let between = divider(&harness, 2) - half_a_pixel;
    drag(&mut harness, between, egui::vec2(-100.0, 0.0));
    let wide = egui::vec2(100.0, 0.0);
    assert_eq!(grown(&harness), [tall - wide, -tall - wide, wide, wide]);

    // As far as the smallest group beside it lets it.
    drag(&mut harness, between - wide, egui::vec2(-500.0, 0.0));
    assert_eq!(sizes(&harness)[0].x, 300.0);
    let right = divider(&harness, 1);
    drag(&mut harness, right, egui::vec2(0.0, 500.0));
    assert_eq!(sizes(&harness)[3].y, 200.0);
}

#[test]
fn double_clicking_a_divider_evens_out_its_row() {
    // Left | (Right | Below): a half and two quarters.
    let (mut app, left, _) = app();
    let root = app.conv.workspaces[0].root_path.clone();
    let chats = &mut app.conv.workspaces[0].sessions;
    chats.push(chat(&root, "Below", "gamma"));
    app.layout_chats_changed(0);
    let tab = app.chat_tab_of(0, 2).unwrap();
    let group = app.chat_group(0, 1).unwrap();
    let side = Side::Right;
    app.apply_layout(0, Command::SplitGroup { tab, group, side });
    app.select_session_in_workspace(0, left.session_idx);
    let mut harness = render(app);
    harness.ctx.options_mut(|options| {
        options.input_options.max_double_click_delay = 60.0;
    });
    let widths = |harness: &Harness<'_, OxiApp>| -> Vec<f32> {
        group_rects(harness)
            .iter()
            .map(|rect| rect.width())
            .collect()
    };
    let before = widths(&harness);
    assert!(before[0] > 600.0 && before[1] < 320.0, "{before:?}");

    let at = divider(&harness, 0);
    harness.hover_at(at);
    harness.run_steps(2);
    for _ in 0..2 {
        harness.drag_at(at);
        harness.run_steps(1);
        harness.drop_at(at);
        harness.run_steps(1);
    }
    harness.run_steps(2);

    let after = widths(&harness);
    assert!(
        after.iter().all(|w| (w - after[0]).abs() <= 1.0),
        "{after:?}"
    );
}

#[test]
fn pressing_a_divider_focuses_no_group() {
    let mut harness = render(two_by_two());
    let focused = harness.state().active_layout().unwrap().active_group();
    let grabs = harness.state().arrangement().dividers;
    for grab in grabs.iter().map(|divider| divider.grab()) {
        let (near, far) = (
            grab.min + egui::vec2(0.5, 0.5),
            grab.max - egui::vec2(0.5, 0.5),
        );
        for at in [near, grab.center(), far] {
            harness.hover_at(at);
            harness.run_steps(1);
            harness.drag_at(at);
            harness.run_steps(1);
            harness.drop_at(at);
            harness.run_steps(1);
            let now = harness.state().active_layout().unwrap().active_group();
            assert_eq!(now, focused, "after a press at {at:?}");
        }
    }
    let other = group_rects(&harness)[3].center();
    harness.hover_at(other);
    harness.run_steps(1);
    harness.drag_at(other);
    harness.run_steps(1);
    assert_ne!(
        harness.state().active_layout().unwrap().active_group(),
        focused,
        "beside it, a press focuses the group"
    );
}

#[test]
fn a_small_window_shows_every_group_and_changes_no_stored_ratio() {
    let mut app = two_by_two();
    let split = app.active_layout().unwrap().tree().split_id().unwrap();
    app.apply_layout(0, Command::Resize { split, ratio: 0.7 });
    let mut harness = render(app);
    let before = (
        group_rects(&harness),
        harness.state().active_layout().unwrap().clone(),
    );
    assert_ne!(before.0[0].width(), before.0[2].width());

    harness.set_size(egui::vec2(516.0, 316.0));
    harness.run_steps(4);
    let rects = group_rects(&harness);
    assert_eq!(rects.len(), 4);
    for rect in &rects {
        assert!(rect.width() >= 249.0 && rect.height() >= 149.0, "{rect:?}");
    }
    for (name, rect) in ["Left", "Under Left", "Right", "Under Right"]
        .iter()
        .zip(&rects)
    {
        assert!(
            rect.contains_rect(harness.get_by_label(name).rect()),
            "{name}"
        );
    }
    // Every group is too small, so no divider moves.
    for at in 0..3 {
        let from = divider(&harness, at);
        drag(&mut harness, from, egui::vec2(60.0, 60.0));
        drag(&mut harness, from, egui::vec2(-60.0, -60.0));
    }
    assert_eq!(group_rects(&harness), rects);

    harness.set_size(egui::vec2(1280.0, 720.0));
    harness.run_steps(4);
    assert_eq!(group_rects(&harness), before.0);
    assert_eq!(*harness.state().active_layout().unwrap(), before.1);
}

#[test]
fn a_composer_too_tall_for_its_group_leaves_the_tabs_alone() {
    let mut app = three_groups();
    // Left above Right and Below, which share a group. Right has the composer.
    let [left, right, below] = [0, 1, 2].map(|si| app.chat_tab_of(0, si).unwrap());
    app.merge_groups();
    let group = app.active_layout().unwrap().active_group();
    let side = Side::Top;
    app.apply_layout(
        0,
        Command::SplitGroup {
            tab: left,
            group,
            side,
        },
    );
    app.show_tab(right);
    assert_eq!(groups(&app), [vec!["Left"], vec!["Right", "Below"]]);
    let mut harness = render(app);
    harness.set_size(egui::vec2(500.0, 180.0));
    harness.run_steps(4);

    let tab = harness.get_by_label("Below").rect().center();
    crate::app::add_to_chat::tests::click_at(&mut harness, tab, egui::PointerButton::Primary);

    let layout = harness.state().active_layout().unwrap();
    assert_eq!(layout.active_tab(), Some(below));
}

#[test]
fn a_chat_in_any_group_counts_as_looked_at_however_small() {
    let mut app = two_by_two();
    // A fifth chat, behind Left.
    let root = app.conv.workspaces[0].root_path.clone();
    let chats = &mut app.conv.workspaces[0].sessions;
    chats.push(chat(&root, "Behind", "epsilon"));
    app.layout_chats_changed(0);
    let mut harness = render(app);
    harness.set_size(egui::vec2(216.0, 216.0));
    harness.run_steps(3);
    let ctx = harness.ctx.clone();
    let app = harness.state_mut();
    app.watch_unseen(&ctx);

    for si in 0..5 {
        let _answer = right_asks(app, app.session_key(0, si));
    }
    app.watch_unseen(&ctx);

    let unseen: Vec<bool> = (0..5).map(|si| app.chat_unseen(0, si)).collect();
    assert_eq!(unseen, [false, false, false, false, true]);
}
