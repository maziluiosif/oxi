//! Find in the chat, driven through the window: the keys, the History list and clicks, then what
//! the bar and the transcript show.
//!
//! The `pub(crate)` helpers are for the tests of the other surfaces with a bar.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use crate::agent::ApprovalDecision;
use crate::app::add_to_chat::tests::shortcut::replay;
use crate::app::add_to_chat::tests::{Folder, app};
use crate::app::chat_history::HistoryProject;
use crate::app::layout::Command;
use crate::app::{OxiApp, PendingApproval};
use crate::model::{AssistantBlock, ChatMessage};
use crate::settings::RightSidebarTab;

pub(crate) const CMD: egui::Modifiers = egui::Modifiers::COMMAND;
pub(crate) const CMD_SHIFT: egui::Modifiers = CMD.plus(egui::Modifiers::SHIFT);
pub(crate) const NONE: egui::Modifiers = egui::Modifiers::NONE;

pub(crate) type Window = Harness<'static, OxiApp>;

/// The window without its status bar, which asks for the subscriptions' usage with the logins of
/// whoever runs the tests.
pub(crate) fn window_of(app: OxiApp) -> Window {
    window_sized(app, egui::vec2(1100.0, 700.0))
}

pub(crate) fn window_sized(app: OxiApp, size: egui::Vec2) -> Window {
    let mut window = Harness::builder().with_size(size).build_ui_state(
        |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
            0 => crate::theme::apply_theme(ui.ctx(), "dark"),
            1 | 2 => {}
            _ => {
                app.follow_layout();
                app.follow_file_tabs(true);
                replay(app, ui.ctx());
                app.handle_app_keys(ui.ctx());
                app.sync_terminal_tabs(ui.ctx());
                app.render_main_area(ui);
                app.render_file_picker(ui.ctx());
                app.render_confirm_prompt(ui.ctx());
            }
        },
        app,
    );
    window.run_steps(6);
    window
}

/// Gives chat `si` a prompt and an answer per topic: "alpha question", "alpha answer", …
fn talk(app: &mut OxiApp, si: usize, topics: &[&str]) {
    for topic in topics {
        let messages = &mut app.conv.workspaces[0].sessions[si].messages;
        messages.push(ChatMessage::user(&format!("{topic} question"), &[]));
        let mut reply = ChatMessage::streaming_assistant(None);
        reply.append_answer(&format!("{topic} answer"));
        reply.finish_streaming();
        messages.push(reply);
    }
}

/// Adds a prompt to the first chat, "Go on", and a reply that says `before`, runs a command, then
/// says `after`.
fn reply_around_a_tool_call(app: &mut OxiApp, before: &str, after: &str) {
    let mut reply = ChatMessage::streaming_assistant(None);
    reply.blocks = vec![
        AssistantBlock::Thinking("pondering".into()),
        AssistantBlock::Answer(before.into()),
        AssistantBlock::Tool {
            tool_call_id: "call".into(),
            name: "bash".into(),
            args_summary: Some("cargo test".into()),
            output: "running 7 tests\ntest result: ok".into(),
            diff: None,
            is_error: None,
            full_output_path: None,
            output_truncated: false,
            metadata: None,
        },
        AssistantBlock::Answer(after.into()),
    ];
    reply.finish_streaming();
    let messages = &mut app.conv.workspaces[0].sessions[0].messages;
    messages.extend([ChatMessage::user("Go on", &[]), reply]);
}

pub(crate) fn press(window: &mut Window, modifiers: egui::Modifiers, key: egui::Key) {
    window.key_press_modifiers(modifiers, key);
    window.run_steps(3);
}

pub(crate) fn type_text(window: &mut Window, text: &str) {
    window.event(egui::Event::Text(text.to_owned()));
    window.run_steps(3);
}

/// A click on the button `label`: a text beside it can read the same.
pub(crate) fn click_button(window: &mut Window, label: &str) {
    let button = egui::accesskit::Role::Button;
    window.get_by_role_and_label(button, label).click();
    window.run_steps(3);
}

/// The query fields of the bars that show, left to right.
pub(crate) fn fields(window: &Window) -> Vec<egui_kittest::Node<'_>> {
    let closes = window.query_all_by_label("Close");
    let rows: Vec<_> = closes.map(|close| close.rect().center().y).collect();
    let fields = window.query_all_by_role(egui::accesskit::Role::TextInput);
    let mut fields: Vec<_> = fields
        .filter(|field| rows.contains(&field.rect().center().y))
        .collect();
    fields.sort_by(|a, b| a.rect().left().total_cmp(&b.rect().left()));
    fields
}

/// Where the Close button of the bar with `field` is. A notice in the window can have one too.
pub(crate) fn close_button(window: &Window, field: egui::Rect) -> egui::Rect {
    let closes = window.query_all_by_label("Close").map(|close| close.rect());
    closes
        .filter(|close| close.center().y == field.center().y && close.left() > field.right())
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .expect("a bar can be closed")
}

/// What the field of the only bar holds. `None` while no bar shows.
pub(crate) fn query(window: &Window) -> Option<String> {
    let fields = fields(window);
    assert!(fields.len() < 2);
    Some(fields.first()?.value().unwrap_or_default())
}

/// The bar's count: "2 of 3", or what it says instead.
pub(crate) fn count(window: &Window) -> Option<String> {
    let texts = window.query_all_by_role(egui::accesskit::Role::Label);
    texts
        .filter_map(|text| text.value())
        .find(|text| matches!(&**text, "No matches" | "Invalid pattern") || is_count(text))
}

fn is_count(text: &str) -> bool {
    text.split_once(" of ")
        .is_some_and(|(n, total)| n.parse::<u32>().is_ok() && total.parse::<u32>().is_ok())
}

/// The text field of the current chat's composer.
fn current_input(window: &Window) -> egui::Id {
    let app = window.state();
    app.composer_input_id(app.active_session_key())
}

#[test]
fn closing_and_reopening_brings_back_the_chats_last_query_and_options_with_the_query_selected() {
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 0, &["alpha", "beta"]);
    talk(&mut app, 1, &["beta"]);
    let mut window = window_of(app);

    press(&mut window, CMD, egui::Key::F);
    assert_eq!(query(&window).as_deref(), Some(""));
    assert_eq!(count(&window), None, "an empty query shows none");
    type_text(&mut window, "alpha");
    assert_eq!(count(&window).as_deref(), Some("1 of 2"));
    for option in OPTIONS {
        switch(&mut window, option);
    }

    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(query(&window), None);
    press(&mut window, CMD, egui::Key::F);
    assert_eq!(query(&window).as_deref(), Some("alpha"));
    assert_eq!(count(&window).as_deref(), Some("1 of 2"));
    for option in OPTIONS {
        assert!(option_on(&window, option), "{option}");
    }
    type_text(&mut window, "question");
    assert_eq!(
        query(&window).as_deref(),
        Some("question"),
        "it was selected"
    );

    window.state_mut().select_session_in_workspace(0, 1);
    window.run_steps(3);
    assert_eq!(query(&window), None, "the other chat's is closed");
    press(&mut window, CMD, egui::Key::F);
    assert_eq!(query(&window).as_deref(), Some(""), "and has its own query");
    for option in OPTIONS {
        assert!(!option_on(&window, option), "{option}");
    }
}

#[test]
fn enter_and_cmd_g_step_through_the_matches_and_around_the_ends_while_the_bar_is_open() {
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 0, &["alpha", "beta"]);
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "answer");
    assert_eq!(count(&window).as_deref(), Some("1 of 2"));

    for (modifiers, key, expected) in [
        (NONE, egui::Key::Enter, "2 of 2"),
        (NONE, egui::Key::Enter, "1 of 2"),
        (egui::Modifiers::SHIFT, egui::Key::Enter, "2 of 2"),
        (CMD, egui::Key::G, "1 of 2"),
        (CMD, egui::Key::G, "2 of 2"),
        (CMD_SHIFT, egui::Key::G, "1 of 2"),
    ] {
        press(&mut window, modifiers, key);
        assert_eq!(count(&window).as_deref(), Some(expected), "{key:?}");
    }

    // The keys may be back in the composer.
    window.state_mut().focus_active_view_next_frame();
    window.run_steps(2);
    press(&mut window, CMD, egui::Key::G);
    assert_eq!(count(&window).as_deref(), Some("2 of 2"));

    press(&mut window, NONE, egui::Key::Escape);
    press(&mut window, CMD, egui::Key::G);
    press(&mut window, CMD, egui::Key::F);
    assert_eq!(
        count(&window).as_deref(),
        Some("2 of 2"),
        "closed, it steps nothing"
    );
}

#[test]
fn the_palettes_find_next_steps_through_the_chats_matches() {
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 0, &["alpha"]);
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "alpha");

    for (command, expected) in [("Find Next", "2 of 2"), ("Find Previous", "1 of 2")] {
        press(&mut window, CMD_SHIFT, egui::Key::P);
        type_text(&mut window, command);
        press(&mut window, NONE, egui::Key::Enter);
        assert_eq!(count(&window).as_deref(), Some(expected), "{command}");
    }
}

/// The tint behind the current match. `None` when no match is tinted.
fn tint(window: &Window) -> Option<egui::Rect> {
    let tint = crate::theme::c_accent().gamma_multiply(0.12);
    let shapes = window.output().shapes.iter();
    shapes
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(shape) if shape.fill == tint => Some(shape.rect),
            _ => None,
        })
        .next()
}

const TOPICS: [&str; 12] = [
    "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
    "lambda", "omega",
];

#[test]
fn stepping_shows_the_match_below_the_bar_and_opening_or_closing_the_bar_scrolls_nothing() {
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 0, &TOPICS);
    let mut window = window_of(app);
    let newest = |window: &Window| window.get_by_label_contains("omega answer").rect();
    let at_the_end = newest(&window);

    press(&mut window, CMD, egui::Key::F);
    assert_eq!(newest(&window), at_the_end, "opening it scrolls nothing");
    type_text(&mut window, "gamma answer");
    let bar = close_button(&window, fields(&window)[0].rect());
    let matched = window.get_by_label_contains("gamma answer").rect();
    assert!(matched.top() > bar.bottom(), "{matched:?} under {bar:?}");
    assert!(tint(&window).unwrap().contains_rect(matched));

    press(&mut window, NONE, egui::Key::Escape);
    let shown = window.get_by_label_contains("gamma answer").rect();
    assert_eq!(shown, matched, "closing it scrolls nothing");
    assert_eq!(tint(&window), None);
    // The user scrolls back down.
    let chat = window.state().active_session_key();
    window
        .state_mut()
        .transcript_mut(chat)
        .scroll_to_bottom_once = true;
    window.run_steps(4);
    let at_the_end = newest(&window);
    press(&mut window, CMD, egui::Key::F);
    assert_eq!(count(&window).as_deref(), Some("1 of 1"));
    assert_eq!(newest(&window), at_the_end, "nor does reopening it");
}

#[test]
fn for_a_match_too_far_up_to_scroll_clear_the_bar_is_at_the_bottom_above_the_composer() {
    for beside_another in [false, true] {
        let folder = Folder::new();
        let mut app = match beside_another {
            true => side_by_side(&folder, 1),
            false => app(&folder),
        };
        let chat = usize::from(beside_another);
        app.conv.workspaces[0].sessions[chat].messages.clear();
        talk(&mut app, chat, &TOPICS);
        let mut window = window_of(app);
        // The match at the top, then the one after it, which can scroll below the bar.
        search(
            &mut window,
            &format!("{} question|{}", TOPICS[0], TOPICS[3]),
        );
        press_option(&mut window, egui::Key::R);
        let bar = |window: &Window| fields(window)[0].rect().expand(8.0);
        let composer = window.ctx.read_response(current_input(&window));
        let composer = composer.expect("the composer shows").rect;
        let button = window.get_by_label("Jump to latest").rect();
        assert_eq!(count(&window).as_deref(), Some("1 of 3"));
        let (at, matched) = (bar(&window), tint(&window).unwrap());
        assert!(!at.intersects(matched), "{at:?} over {matched:?}");
        assert!(at.top() > matched.bottom());
        assert!(at.bottom() < composer.top(), "{at:?} over {composer:?}");
        assert!(!at.intersects(button), "{at:?} over {button:?}");
        assert!(fields(&window)[0].is_focused());

        press(&mut window, NONE, egui::Key::Enter);
        assert_eq!(count(&window).as_deref(), Some("2 of 3"));
        let (at, matched) = (bar(&window), tint(&window).unwrap());
        assert!(at.bottom() < matched.top(), "{at:?} over {matched:?}");
        assert!(fields(&window)[0].is_focused(), "it is the same field");

        press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
        assert!(bar(&window).top() > tint(&window).unwrap().bottom());
    }
}

const OPTIONS: [&str; 4] = [
    "Regular expression",
    "Case sensitive",
    "Whole word",
    "Include tool outputs",
];

#[test]
fn a_history_result_opens_its_chat_on_the_match_with_the_options_off() {
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 1, &TOPICS);
    talk(&mut app, 1, &["İzmir"]);
    let mut window = window_of(app);
    window.state_mut().select_session_in_workspace(0, 1);
    window.run_steps(3);
    search(&mut window, "beta");
    for option in OPTIONS {
        switch(&mut window, option);
        assert!(option_on(&window, option), "{option}");
    }
    press(&mut window, NONE, egui::Key::Escape);

    // The end of a word, in another case than in the chat, and what lowercase makes longer.
    for (typed, shown) in [
        ("LTA answer", "delta answer"),
        ("İzmir answer", "İzmir answer"),
    ] {
        window.state_mut().select_session_in_workspace(0, 0);
        // Not `show_all_history`: it saves the open sidebar to the settings the other tests load.
        let conv = &mut window.state_mut().conv;
        conv.right_sidebar.open = true;
        conv.right_sidebar.tab = RightSidebarTab::History;
        conv.history.project = HistoryProject::All;
        conv.history.query = typed.into();
        window.run_steps(4);
        let two = |row: &egui_kittest::Node<'_>| {
            row.value().or(row.accesskit_node().label()).as_deref() == Some("Two")
        };
        let row = window
            .query_all_by_role(egui::accesskit::Role::Button)
            .rfind(two);
        row.expect("History lists Two").click();
        window.run_steps(6);

        assert_eq!(query(&window).as_deref(), Some(typed));
        assert_eq!(count(&window).as_deref(), Some("1 of 1"));
        for option in OPTIONS {
            assert!(!option_on(&window, option), "{option}");
        }
        let matched = window.get_by_label_contains(shown).rect();
        assert!(tint(&window).unwrap().contains_rect(matched));
    }
}

/// "One" (about alpha) in the left group and "Two" (about beta) in the right, `focused` in front.
fn side_by_side(folder: &Folder, focused: usize) -> OxiApp {
    let mut app = app(folder);
    talk(&mut app, 0, &["alpha"]);
    talk(&mut app, 1, &["beta"]);
    let two = app.chat_tab_of(0, 1).unwrap();
    app.apply_layout(0, Command::MoveToOther(two));
    app.select_session_in_workspace(0, focused);
    app
}

/// The agent of chat `si` asks to run a command. Its answer arrives on the returned channel.
pub(crate) fn ask_approval(
    app: &mut OxiApp,
    si: usize,
) -> std::sync::mpsc::Receiver<ApprovalDecision> {
    let (answer, answers) = std::sync::mpsc::channel();
    let run = app.run_state_mut(app.session_key(0, si));
    run.waiting_response = true;
    run.approval_tx = Some(answer);
    run.pending_approval = Some(PendingApproval {
        name: "bash".into(),
        summary: "cargo test".into(),
        allow_prefix: None,
        elicitation: None,
    });
    answers
}

#[test]
fn enter_and_escape_in_the_bar_answer_no_approval_in_its_chat_or_the_one_beside_it() {
    for (finding, asking) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        let folder = Folder::new();
        let mut app = side_by_side(&folder, finding);
        let answers = ask_approval(&mut app, asking);
        let mut window = window_of(app);
        window.get_by_label("Allow once");
        let unanswered = |key: &str| {
            let answered = answers.try_recv().is_ok();
            assert!(!answered, "{key} in chat {finding} answered chat {asking}");
        };

        press(&mut window, CMD, egui::Key::F);
        press(&mut window, NONE, egui::Key::Enter);
        unanswered("Enter without a query");
        type_text(&mut window, "a");
        // Held down.
        for _ in 0..3 {
            window.key_press_modifiers(NONE, egui::Key::Enter);
            window.run_steps(1);
        }
        assert_eq!(count(&window).as_deref(), Some("2 of 2"));
        unanswered("Enter");
        press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
        unanswered("Shift+Enter");
        press(&mut window, NONE, egui::Key::Escape);
        assert_eq!(query(&window), None);
        unanswered("Escape");
    }
}

#[test]
fn enter_and_escape_in_a_bar_reached_with_tab_answer_no_approval_of_the_chat_in_front() {
    let folder = Folder::new();
    let mut window = window_of(side_by_side(&folder, 1));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "a");
    window.state_mut().select_session_in_workspace(0, 0);
    let answers = ask_approval(window.state_mut(), 0);
    window.run_steps(3);
    let field = fields(&window)[0].accesskit_node().is_focused();
    assert!(!field, "the keys are in the chat in front");
    // As Tab does, from the last thing in the left group.
    fields(&window)[0].focus();
    window.run_steps(3);
    assert!(fields(&window)[0].is_focused());

    press(&mut window, NONE, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("2 of 2"));
    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(query(&window), None);
    assert!(answers.try_recv().is_err());
}

#[test]
fn in_a_narrow_group_the_bar_stays_inside_it_or_goes_away_and_cmd_g_still_steps() {
    let folder = Folder::new();
    let mut window = window_of(side_by_side(&folder, 1));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "a");
    let resize = |window: &mut Window, width: f32| {
        window.set_size(egui::vec2(width, 700.0));
        window.run_steps(4);
    };
    let group = |window: &Window| window.state().arrangement().groups[1].1;

    for width in [900.0, 620.0, 450.0] {
        resize(&mut window, width);
        let field = fields(&window)[0].rect();
        for shown in [field, close_button(&window, field)] {
            let group = group(&window);
            assert!(group.contains_rect(shown), "{shown:?} in {group:?}");
        }
    }

    resize(&mut window, 340.0);
    assert_eq!(query(&window), None, "no room in {:?}", group(&window));
    press(&mut window, CMD, egui::Key::G);
    resize(&mut window, 900.0);
    assert_eq!(query(&window).as_deref(), Some("a"));
    assert_eq!(count(&window).as_deref(), Some("2 of 2"));
}

#[test]
fn a_bar_without_room_leaves_enter_and_escape_to_an_approval_and_closes_on_the_next_escape() {
    for (finding, asking, key) in [
        (0, 0, egui::Key::Enter),
        (0, 1, egui::Key::Escape),
        (1, 0, egui::Key::Enter),
        (1, 0, egui::Key::Escape),
        (1, 1, egui::Key::Enter),
        (1, 1, egui::Key::Escape),
    ] {
        let expected = match key {
            egui::Key::Enter => ApprovalDecision::Approve,
            _ => ApprovalDecision::Deny,
        };
        let folder = Folder::new();
        let mut app = side_by_side(&folder, finding);
        let answers = ask_approval(&mut app, asking);
        let mut window = window_of(app);
        let topic = ["alpha", "beta"][finding];
        search(&mut window, topic);
        window.set_size(egui::vec2(340.0, 700.0));
        window.run_steps(4);
        assert_eq!(query(&window), None, "no room for it");
        window.ctx.memory_mut(|memory| memory.stop_text_input());

        press(&mut window, NONE, key);
        let answer = answers.try_recv();
        assert_eq!(answer, Ok(expected), "{key:?} in {finding} for {asking}");
        assert!(window.state().chat_find_open(), "only the approval's");
        press(&mut window, CMD, egui::Key::G);
        press(&mut window, NONE, egui::Key::Escape);
        assert!(!window.state().chat_find_open());

        window.set_size(egui::vec2(1100.0, 700.0));
        window.run_steps(4);
        assert_eq!(query(&window), None);
        press(&mut window, CMD, egui::Key::F);
        assert_eq!(query(&window).as_deref(), Some(topic));
        assert_eq!(count(&window).as_deref(), Some("2 of 2"), "⌘G stepped");
    }
}

#[test]
fn escape_in_a_field_beside_the_chat_does_not_close_a_bar_without_room() {
    let folder = Folder::new();
    let mut window = window_of(side_by_side(&folder, 1));
    search(&mut window, "beta");
    // Not `show_all_history`: it saves the open sidebar to the settings the other tests load.
    let conv = &mut window.state_mut().conv;
    conv.right_sidebar.open = true;
    conv.right_sidebar.tab = RightSidebarTab::History;
    conv.history.focus_search = true;
    window.set_size(egui::vec2(640.0, 700.0));
    window.run_steps(4);
    assert_eq!(query(&window), None, "no room for it");

    type_text(&mut window, "one");
    assert_eq!(window.state().conv.history.query, "one");
    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(window.state().conv.history.query, "");
    assert!(window.state().chat_find_open(), "the field was cleared");
    press(&mut window, NONE, egui::Key::Escape);
    assert!(!window.state().chat_find_open());
}

/// Whether the transcript of the chat in front goes along with a reply that streams in.
fn follows_a_reply(window: &mut Window) -> bool {
    let chat = window.state().active_session_key();
    let app = window.state_mut();
    app.transcript_mut(chat).scroll_to_bottom_once = true;
    app.run_state_mut(chat).waiting_response = true;
    let messages = &mut app.conv.workspaces[0].sessions[chat.session_idx].messages;
    messages.push(ChatMessage::streaming_assistant(None));
    window.run_steps(6);
    for line in 0..60 {
        let messages = &mut window.state_mut().conv.workspaces[0].sessions[chat.session_idx];
        let reply = messages.messages.last_mut().unwrap();
        reply.append_answer(&format!("line {line}\n\n"));
        window.run_steps(2);
    }
    let last = window.query_by_label_contains("line 59");
    last.is_some_and(|last| window.ctx.content_rect().contains_rect(last.rect()))
}

#[test]
fn the_transcript_follows_a_reply_unless_a_bar_shows_over_it() {
    for (width, shows) in [(1100.0, true), (340.0, false)] {
        let folder = Folder::new();
        let mut window = window_of(side_by_side(&folder, 1));
        search(&mut window, "beta");
        window.set_size(egui::vec2(width, 700.0));
        window.run_steps(4);
        assert_eq!(query(&window).is_some(), shows);
        assert_eq!(follows_a_reply(&mut window), !shows, "{width} wide");
    }
}

/// A click as the window gets it, the press and the release in frames of their own.
pub(crate) fn click(window: &mut Window, at: egui::Pos2) {
    window.hover_at(at);
    window.run_steps(1);
    for pressed in [true, false] {
        window.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: NONE,
        });
        window.run_steps(2);
    }
}

/// The queries of the bars that show, left to right, and which field has the keys.
pub(crate) fn bars(window: &Window) -> (Vec<String>, Option<usize>) {
    let fields = fields(window);
    let queries = fields.iter().map(|field| field.value().unwrap_or_default());
    let focused = fields.iter().position(|field| field.is_focused());
    (queries.collect(), focused)
}

#[test]
fn chats_side_by_side_each_have_a_bar_and_a_click_on_one_brings_the_keys_to_its_chat() {
    let folder = Folder::new();
    let mut window = window_of(side_by_side(&folder, 0));
    let (left, right) = (
        window.state().session_key(0, 0),
        window.state().session_key(0, 1),
    );
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "alpha");
    window.state_mut().select_session_in_workspace(0, 1);
    window.run_steps(3);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "beta");
    let both = || vec!["alpha".to_owned(), "beta".to_owned()];
    assert_eq!(bars(&window), (both(), Some(1)));

    let field = fields(&window)[0].rect().center();
    click(&mut window, field);
    assert_eq!(window.state().active_session_key(), left);
    assert_eq!(bars(&window), (both(), Some(0)));
    press(&mut window, CMD, egui::Key::G);
    let current = |window: &Window, key| window.state().transcript(key).unwrap().find.current;
    assert_eq!((current(&window, left), current(&window, right)), (1, 0));

    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(bars(&window), (vec!["beta".to_owned()], None));
    assert_eq!(window.state().active_session_key(), left);
    let composer = window.ctx.memory(|memory| memory.focused());
    assert_eq!(composer, Some(current_input(&window)));

    let close = close_button(&window, fields(&window)[0].rect());
    click(&mut window, close.center());
    assert_eq!(bars(&window), (Vec::new(), None));
    assert_eq!(window.state().active_session_key(), right);
}

#[test]
fn escape_closes_the_chats_bar_before_the_find_of_a_file_beside_it() {
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 0, &["alpha"]);
    app.open_editor_file(folder.0.join("a.rs"));
    let file = app.front_tab().unwrap().0;
    app.apply_layout(0, Command::MoveToOther(file));
    let mut window = window_of(app);
    let file_find = |window: &Window| window.state().conv.editor.followed.find.is_open();
    press(&mut window, CMD, egui::Key::F);
    assert!(file_find(&window));
    window.state_mut().select_session_in_workspace(0, 0);
    window.run_steps(3);
    press(&mut window, CMD, egui::Key::F);
    assert!(window.state().chat_find_open());

    press(&mut window, NONE, egui::Key::Escape);
    assert!(!window.state().chat_find_open());
    assert!(file_find(&window), "the file keeps its own");
}

pub(crate) fn option_on(window: &Window, name: &str) -> bool {
    window.get_by_label(name).accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
}

/// Searches for `query` in the only bar, opening it if needed. What the bar then says.
fn search(window: &mut Window, query: &str) -> Option<String> {
    press(window, CMD, egui::Key::F);
    type_text(window, query);
    count(window)
}

fn switch(window: &mut Window, option: &str) {
    window.get_by_label(option).click();
    window.run_steps(3);
}

#[test]
fn a_regular_expression_searches_the_markdown_source_one_text_block_at_a_time() {
    let folder = Folder::new();
    let mut app = app(&folder);
    reply_around_a_tool_call(&mut app, "Use **one**\nor `two`", "then three");
    let mut window = window_of(app);
    assert_eq!(
        search(&mut window, r"\*{2}one").as_deref(),
        Some("No matches")
    );

    switch(&mut window, "Regular expression");
    assert_eq!(count(&window).as_deref(), Some("1 of 1"), "a new search");
    for (query, expected) in [
        (r"one\*\*$", "1 of 1"),
        (r"^or `two`$", "1 of 1"),
        (r"^two", "No matches"),
        (r"one[\s\S]*two", "1 of 1"),
        (r"two[\s\S]*three", "No matches"),
        (r"pondering", "No matches"),
    ] {
        assert_eq!(
            search(&mut window, query).as_deref(),
            Some(expected),
            "{query}"
        );
    }
}

/// Presses ⌥⌘ and `key`, Alt elsewhere.
pub(crate) fn press_option(window: &mut Window, key: egui::Key) {
    let option = if cfg!(target_os = "macos") {
        CMD.plus(egui::Modifiers::MAC_CMD)
            .plus(egui::Modifiers::ALT)
    } else {
        egui::Modifiers::ALT
    };
    press(window, option, key);
}

#[test]
fn case_and_whole_word_narrow_the_search_together_with_the_tool_outputs() {
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 0, &["Test", "testing"]);
    reply_around_a_tool_call(&mut app, "All green", "Done");
    let mut window = window_of(app);

    // Both prompts and both answers.
    assert_eq!(search(&mut window, "test").as_deref(), Some("1 of 4"));
    press(&mut window, NONE, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("2 of 4"));
    switch(&mut window, "Whole word");
    assert_eq!(count(&window).as_deref(), Some("1 of 2"), "from the first");
    switch(&mut window, "Include tool outputs");
    assert_eq!(count(&window).as_deref(), Some("1 of 3"));
    switch(&mut window, "Case sensitive");
    assert_eq!(count(&window).as_deref(), Some("1 of 1"), "only the tool's");

    // The keys are in the bar.
    press_option(&mut window, egui::Key::W);
    assert_eq!(count(&window).as_deref(), Some("1 of 3"));
    press_option(&mut window, egui::Key::C);
    assert_eq!(count(&window).as_deref(), Some("1 of 5"));
    press_option(&mut window, egui::Key::R);
    assert_eq!(search(&mut window, "^test").as_deref(), Some("1 of 5"));

    window.state_mut().focus_active_view_next_frame();
    window.run_steps(2);
    press_option(&mut window, egui::Key::W);
    assert!(!option_on(&window, "Whole word"), "the keys are elsewhere");
}

/// ⌘C with `modifiers`, as the window reports it: Copy, without the key. What was copied.
#[cfg(target_os = "macos")]
pub(crate) fn copy(window: &mut Window, modifiers: egui::Modifiers) -> Option<String> {
    let input = window.input_mut();
    input.modifiers = CMD.plus(egui::Modifiers::MAC_CMD).plus(modifiers);
    input.events.push(egui::Event::Copy);
    window.step();
    let commands = window.output().platform_output.commands.clone();
    window.input_mut().modifiers = NONE;
    window.run_steps(2);
    commands.into_iter().find_map(|command| match command {
        egui::OutputCommand::CopyText(text) => Some(text),
        _ => None,
    })
}

#[cfg(target_os = "macos")]
#[test]
fn option_cmd_c_switches_case_while_the_bar_has_the_keys_and_cmd_c_still_copies() {
    const ALT: egui::Modifiers = egui::Modifiers::ALT;
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 0, &["Test", "test"]);
    let mut window = window_of(app);
    search(&mut window, "test");
    // Selects the query.
    press(&mut window, CMD, egui::Key::F);

    assert_eq!(copy(&mut window, NONE).as_deref(), Some("test"));
    assert!(!option_on(&window, "Case sensitive"));
    assert_eq!(copy(&mut window, ALT), None);
    assert!(option_on(&window, "Case sensitive"));
    assert_eq!(count(&window).as_deref(), Some("1 of 2"));
    assert_eq!(query(&window).as_deref(), Some("test"));

    // In the composer it copies, as before.
    window.state_mut().focus_active_view_next_frame();
    window.run_steps(2);
    type_text(&mut window, "draft");
    press(&mut window, CMD, egui::Key::A);
    assert_eq!(copy(&mut window, ALT).as_deref(), Some("draft"));
    assert!(option_on(&window, "Case sensitive"));
}

/// Types `text` and presses Enter within one frame.
pub(crate) fn type_and_enter(window: &mut Window, text: &str) {
    let enter = egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: NONE,
    };
    let events = &mut window.input_mut().events;
    events.extend([egui::Event::Text(text.to_owned()), enter]);
    window.run_steps(3);
}

#[test]
fn enter_in_the_frame_that_changes_the_query_steps_in_the_new_matches() {
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 0, &["one", "test one", "test two"]);
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_and_enter(&mut window, "test");
    assert_eq!(count(&window).as_deref(), Some("2 of 4"));
}

#[test]
fn spaces_at_either_end_of_the_query_count() {
    let folder = Folder::new();
    let mut app = app(&folder);
    reply_around_a_tool_call(&mut app, "in, inside or within it", "Done");
    let mut window = window_of(app);
    for (query, expected) in [
        ("in", "1 of 1"),
        (" in", "1 of 1"),
        ("in ", "1 of 1"),
        (" in ", "No matches"),
        ("  ", "No matches"),
        (" ", "1 of 2"),
    ] {
        assert_eq!(
            search(&mut window, query).as_deref(),
            Some(expected),
            "{query:?}"
        );
    }
}

#[test]
fn an_invalid_pattern_is_called_that_and_matches_nothing() {
    let folder = Folder::new();
    let mut app = app(&folder);
    talk(&mut app, 0, &["(alpha"]);
    let mut window = window_of(app);
    assert_eq!(search(&mut window, "(alpha").as_deref(), Some("1 of 2"));
    assert!(tint(&window).is_some());

    switch(&mut window, "Regular expression");
    assert_eq!(count(&window).as_deref(), Some("Invalid pattern"));
    assert_eq!(tint(&window), None);
    press(&mut window, CMD, egui::Key::G);
    assert_eq!(count(&window).as_deref(), Some("Invalid pattern"));
    assert_eq!(search(&mut window, r"\(alpha").as_deref(), Some("1 of 2"));

    // Also where there is nothing to search yet.
    window.state_mut().select_session_in_workspace(0, 1);
    window.run_steps(3);
    assert_eq!(search(&mut window, "(").as_deref(), Some("No matches"));
    switch(&mut window, "Regular expression");
    assert_eq!(count(&window).as_deref(), Some("Invalid pattern"));
}

/// How many pieces of the drawn text are marked as found.
fn marks(window: &Window) -> usize {
    let mark = crate::theme::text_highlight_fill();
    let is_mark = |shape: &&egui::Shape| match shape {
        egui::Shape::Rect(rect) => rect.fill == mark,
        _ => false,
    };
    let shapes = window.output().shapes.iter();
    shapes
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Vec(shapes) => Some(shapes.iter().filter(is_mark).count()),
            _ => None,
        })
        .sum()
}

#[test]
fn the_words_marked_in_the_text_are_what_the_options_find() {
    let folder = Folder::new();
    let mut app = app(&folder);
    reply_around_a_tool_call(&mut app, "On it", "Test, **testing**, tested");
    let mut window = window_of(app);
    for (query, expected) in [("test", 3), ("test,", 1), (" test", 2)] {
        search(&mut window, query);
        assert_eq!(marks(&window), expected, "{query:?}");
    }

    search(&mut window, "test");
    switch(&mut window, "Case sensitive");
    assert_eq!(marks(&window), 2);
    switch(&mut window, "Whole word");
    assert_eq!(marks(&window), 0);
    switch(&mut window, "Case sensitive");
    assert_eq!(marks(&window), 1);

    switch(&mut window, "Regular expression");
    search(&mut window, r"t\w+(ing|ed)");
    assert_eq!(marks(&window), 2);
    search(&mut window, "test(");
    assert_eq!(marks(&window), 0, "an invalid pattern");
    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(marks(&window), 0, "closed");
}

#[test]
fn in_a_narrow_group_the_options_are_in_a_menu_that_escape_closes_before_the_bar() {
    let folder = Folder::new();
    let mut app = side_by_side(&folder, 1);
    let answers = ask_approval(&mut app, 1);
    let mut window = window_of(app);
    window.set_size(egui::vec2(720.0, 700.0));
    window.run_steps(4);
    assert_eq!(search(&mut window, "BETA").as_deref(), Some("1 of 2"));
    assert!(window.query_by_label("Case sensitive").is_none());

    switch(&mut window, "Search options");
    switch(&mut window, "Case sensitive");
    assert_eq!(count(&window).as_deref(), Some("No matches"));
    assert!(window.query_by_label("Whole word").is_some(), "still open");
    press(&mut window, NONE, egui::Key::Escape);
    assert!(window.query_by_label("Whole word").is_none());
    assert_eq!(query(&window).as_deref(), Some("BETA"));
    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(query(&window), None);
    assert!(answers.try_recv().is_err());
}
