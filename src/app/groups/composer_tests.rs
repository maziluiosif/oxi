//! The composers of two chats side by side: each is drawn from its own chat, whichever is the
//! current one.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::pane_tests::app;
use crate::app::OxiApp;
use crate::app::compaction::QueuedSend;
use crate::app::state::SessionKey;
use crate::model::UserAttachment;

type Window = Harness<'static, OxiApp>;

fn queued(text: &str) -> QueuedSend {
    QueuedSend {
        text: text.into(),
        images: Vec::new(),
        texts: Vec::new(),
    }
}

fn answering(app: &mut OxiApp, key: SessionKey) {
    app.run_state_mut(key).begin_waiting_response();
}

/// Only the composers of `keys`, next to each other.
fn composers(app: OxiApp, keys: Vec<SessionKey>) -> Window {
    const COLUMN: f32 = 620.0;
    let mut window = Harness::builder()
        .with_size(egui::vec2(
            20.0 + keys.len() as f32 * (COLUMN + 20.0),
            420.0,
        ))
        .build_ui_state(
            move |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    for (column, key) in keys.iter().enumerate() {
                        let left = 20.0 + column as f32 * (COLUMN + 20.0);
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(left, 20.0),
                            egui::vec2(COLUMN, 380.0),
                        );
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                            app.render_composer(ui, *key, COLUMN);
                        });
                    }
                }
            },
            app,
        );
    window.run_steps(6);
    window
}

/// The texts drawn, and egui's complaints about widgets that share an id.
fn painted(window: &Window) -> Vec<String> {
    fn texts(shape: &egui::Shape, found: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => found.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &window.output().shapes {
        texts(&clipped.shape, &mut found);
    }
    found
}

fn shows(window: &Window, text: &str) -> bool {
    painted(window).iter().any(|found| found.contains(text))
}

#[test]
fn another_chats_composer_shows_that_chats_own_things() {
    let (mut app, _, right) = app();
    app.conv.composers.stash = vec![queued("put aside")];
    let composer = app.composer_mut(right);
    composer.input = "right draft".into();
    composer.pending_texts = vec![UserAttachment::Text {
        name: "right-notes.txt".into(),
        text: "one\ntwo".into(),
    }];
    app.notify_chat(right, "right notice");
    answering(&mut app, right);
    let run = app.run_state_mut(right);
    run.queued.push_back(queued("right queued"));
    run.plan_mode = true;
    let window = composers(app, vec![right]);

    for own in [
        "right draft",
        "right-notes.txt",
        "right notice",
        "right queued",
        "gpt-right",
        "Plan",
        "Working",
    ] {
        assert!(shows(&window, own), "{own}: {:?}", painted(&window));
    }
    for others in ["left draft", "opus-left", "put aside"] {
        assert!(!shows(&window, others), "{others}: {:?}", painted(&window));
    }
    assert!(window.query_by_label("Queue message").is_some());
}

#[test]
fn two_composers_in_one_window_show_two_chats_and_share_no_ids() {
    let (mut app, left, right) = app();
    for key in [left, right] {
        app.run_state_mut(key).queued.push_back(queued("waiting"));
        app.composer_mut(key).pending_images = vec![("image/png".into(), vec![1])];
    }
    answering(&mut app, right);
    let window = composers(app, vec![left, right]);

    for own in ["left draft", "opus-left", "gpt-right"] {
        assert!(shows(&window, own), "{own}: {:?}", painted(&window));
    }
    let clashes: Vec<_> = painted(&window)
        .into_iter()
        .filter(|text| text.contains("use of"))
        .collect();
    assert!(clashes.is_empty(), "{clashes:?}");
    // Left can send its draft; Right has only an image to add to what its agent does.
    assert_eq!(window.query_all_by_label("Send message").count(), 1);
    assert_eq!(window.query_all_by_label("Queue message").count(), 1);
}

#[test]
fn drawing_a_chat_never_opened_shows_what_it_will_run_with_and_changes_nothing() {
    let (mut app, left, right) = app();
    app.session_mut_by_key(right).config = None;
    // The worktree's agent was last used with this model, in plan mode.
    app.run_state_mut(left).plan_mode = true;
    app.save_settings_quietly();
    app.flow.sessions.remove(&right);
    let settings = |app: &OxiApp| serde_json::to_value(&app.conv.settings).unwrap();
    let before = settings(&app);
    let window = composers(app, vec![right]);

    assert!(shows(&window, "opus-left"), "{:?}", painted(&window));
    assert!(shows(&window, "Plan"));
    let app = window.state();
    assert_eq!(app.active_session_key(), left);
    assert_eq!(app.session_by_key(right).config, None);
    assert!(app.run_state(right).is_none(), "nothing was started");
    assert_eq!(settings(app), before);
    let file = app.session_by_key(right).session_file.as_deref().unwrap();
    assert!(!std::path::Path::new(file).exists());
}

/// A screen reader presses a button without a press in the pane.
#[test]
fn what_is_picked_in_another_chats_composer_acts_on_that_chat() {
    let (mut app, left, right) = app();
    answering(&mut app, left);
    answering(&mut app, right);
    let mut window = composers(app, vec![right]);
    window.get_by_label("Stop generation").click_accesskit();
    window.run_steps(3);

    let app = window.state();
    assert!(!app.waiting_response(right));
    assert!(app.waiting_response(left));
    assert_eq!(
        app.active_session_key(),
        right,
        "acting in a chat focuses it"
    );
    assert_eq!(app.composer(left).input, "left draft");
}
