//! What is folded open in one chat's transcript stays closed in the chat beside it.

use eframe::egui;

use super::composer_tests::{Window, click, painted, shows};
use super::pane_tests::{app, render};
use crate::app::OxiApp;
use crate::app::state::SessionKey;
use crate::model::{AssistantBlock, ChatMessage};

/// Adds a reply that ran a command. In every chat it is the same message with the same tool call
/// id, as in a chat and its fork.
fn ran_a_command(app: &mut OxiApp, key: SessionKey, name: &str) {
    let mut reply = ChatMessage::streaming_assistant(None);
    reply.blocks.push(AssistantBlock::Tool {
        tool_call_id: "call_1".into(),
        name: "bash".into(),
        args_summary: Some(format!(r#"{{"command":"run-{name}"}}"#)),
        output: format!("{name}-output"),
        diff: None,
        is_error: Some(false),
        full_output_path: None,
        output_truncated: false,
        metadata: None,
    });
    reply.append_answer(&format!("{name} done"));
    reply.finish_streaming();
    app.session_mut_by_key(key).messages.push(reply);
}

/// The middle of each text on screen containing `text`, left to right.
fn places(window: &Window, text: &str) -> Vec<egui::Pos2> {
    fn find(shape: &egui::Shape, text: &str, found: &mut Vec<egui::Pos2>) {
        match shape {
            egui::Shape::Text(drawn) if drawn.galley.text().contains(text) => {
                found.push(drawn.visual_bounding_rect().center());
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| find(shape, text, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &window.output().shapes {
        find(&clipped.shape, text, &mut found);
    }
    found.sort_by(|a, b| a.x.total_cmp(&b.x));
    found
}

#[test]
fn unfolding_in_one_chat_leaves_the_chat_beside_it_folded() {
    let (mut app, left, right) = app();
    ran_a_command(&mut app, left, "left");
    ran_a_command(&mut app, right, "right");
    let mut window = render(app);
    let rows = places(&window, "Worked");
    assert_eq!(rows.len(), 2, "{:?}", painted(&window));

    click(&mut window, rows[1]);
    assert!(shows(&window, "run-right"), "{:?}", painted(&window));
    assert!(!shows(&window, "run-left"), "{:?}", painted(&window));

    click(&mut window, rows[0]);
    assert!(shows(&window, "run-left"), "{:?}", painted(&window));
    let command = places(&window, "run-right")[0];
    click(&mut window, command);
    assert!(shows(&window, "right-output"), "{:?}", painted(&window));
    assert!(!shows(&window, "left-output"), "{:?}", painted(&window));
    assert!(!shows(&window, "use of"), "two widgets share an id");
}
