//! The composers of two chats side by side: each is drawn from its own chat, whichever is the
//! current one.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::pane_tests::{app, group_rects, render, split, two_by_two};
use crate::app::OxiApp;
use crate::app::add_to_chat::tests::shortcut::whole_window;
use crate::app::compaction::QueuedSend;
use crate::app::layout::Side;
use crate::app::review_comments::ReviewComment;
use crate::app::state::SessionKey;
use crate::model::{ChatMessage, UserAttachment};

pub(super) type Window = Harness<'static, OxiApp>;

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
pub(super) fn painted(window: &Window) -> Vec<String> {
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

pub(super) fn shows(window: &Window, text: &str) -> bool {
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

fn press_button(window: &mut Window, pos: egui::Pos2, pressed: bool) {
    window.event(egui::Event::PointerMoved(pos));
    window.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
    window.step();
}

/// One click as a hand makes it: the button goes down in one frame and up in a later one. The
/// harness's clock runs a quarter of a second for each layout of a frame, so a press that changes
/// the layout would last too long for egui to count as a click.
pub(super) fn click(window: &mut Window, pos: egui::Pos2) {
    let ctx = &window.ctx;
    ctx.options_mut(|options| options.input_options.max_click_duration = f64::INFINITY);
    window.event(egui::Event::PointerMoved(pos));
    window.run_steps(2);
    press_button(window, pos, true);
    press_button(window, pos, false);
    window.run_steps(3);
}

/// Where the text field of `key`'s composer is.
fn field(window: &Window, key: SessionKey) -> egui::Rect {
    let input = window.state().composer_input_id(key);
    window.ctx.read_response(input).expect("a composer").rect
}

/// The button called `label` in the pane of `key`'s composer.
fn button(window: &Window, key: SessionKey, label: &str) -> egui::Pos2 {
    let column = field(window, key).x_range();
    let found = window.query_all_by_label_contains(label);
    let mut found = found.filter(|node| column.contains(node.rect().center().x));
    let button = found.next().unwrap_or_else(|| panic!("no {label} there"));
    button.rect().center()
}

fn comment(app: &OxiApp) -> ReviewComment {
    ReviewComment {
        root: app.active_workspace().root_path.clone(),
        path: "a.rs".into(),
        base: "HEAD".into(),
        old_lines: None,
        new_lines: Some((1, 1)),
        excerpt: "+a".into(),
        note: "rename this".into(),
    }
}

fn queue(app: &OxiApp, key: SessionKey) -> Vec<&str> {
    let queued = app.run_state(key).map(|run| run.queued.iter());
    queued
        .into_iter()
        .flatten()
        .map(|message| message.text.as_str())
        .collect()
}

#[test]
fn one_click_in_another_chats_field_puts_the_caret_there() {
    let (mut app, left, right) = app();
    app.composer_mut(right).input = "abcdef".into();
    let mut window = render(app);
    let before = (field(&window, left), field(&window, right));

    let start = field(&window, right).left_center();
    click(&mut window, start);
    window.event(egui::Event::Text("X".into()));
    window.run_steps(2);

    let app = window.state();
    assert_eq!(app.active_session_key(), right);
    assert!(app.composer_focused(&window.ctx));
    assert_eq!(app.composer(right).input, "Xabcdef");
    assert_eq!(app.composer(left).input, "left draft");
    assert_eq!((field(&window, left), field(&window, right)), before);
}

#[test]
fn one_click_on_another_chats_send_or_stop_acts_on_that_chat_only() {
    let (mut app, left, right) = app();
    answering(&mut app, left);
    answering(&mut app, right);
    app.composer_mut(right).input = "for right".into();
    let mut window = render(app);

    let send = button(&window, right, "Queue message");
    click(&mut window, send);
    let app = window.state();
    assert_eq!(app.active_session_key(), right);
    assert_eq!(queue(app, right), ["for right"]);
    assert!(queue(app, left).is_empty());
    assert_eq!(app.composer(left).input, "left draft");

    window.state_mut().composer_mut(left).input.clear();
    window.run_steps(2);
    let stop = button(&window, left, "Stop generation");
    click(&mut window, stop);
    let app = window.state();
    assert_eq!(app.active_session_key(), left);
    assert!(!app.waiting_response(left) && app.waiting_response(right));
}

/// Comments go out with the current chat's next message, so the press that makes a chat the
/// current one also gives its composer something to send.
#[test]
fn review_comments_are_not_sent_by_the_click_that_focuses_the_chat() {
    let (mut app, left, right) = app();
    app.current_composer_mut().input.clear();
    app.conv.review_comments = vec![comment(&app)];
    app.conv.composers.stash = vec![queued("put aside")];
    let mut window = render(app);
    assert_eq!(
        painted(&window)
            .iter()
            .filter(|t| *t == "rename this")
            .count(),
        1
    );
    let sent = window.state().session_by_key(right).messages.len();

    let send = button(&window, right, "Send message");
    click(&mut window, send);
    let app = window.state();
    assert_eq!(app.active_session_key(), right);
    assert_eq!(app.conv.review_comments.len(), 1);
    assert_eq!(app.session_by_key(right).messages.len(), sent);
    let shown = painted(&window);
    assert_eq!(shown.iter().filter(|t| *t == "rename this").count(), 1);

    // Stop is Stop, though comments now wait to be sent there too.
    answering(window.state_mut(), left);
    window.run_steps(2);
    let stop = button(&window, left, "Stop generation");
    click(&mut window, stop);
    let app = window.state();
    assert!(!app.waiting_response(left));
    assert!(queue(app, left).is_empty());
    assert_eq!(app.conv.review_comments.len(), 1);
    window.state_mut().conv.review_comments.clear();
}

#[test]
fn one_click_on_another_chats_model_opens_its_picker() {
    let (app, _, right) = app();
    let mut window = render(app);
    let model = button(&window, right, "gpt-right");
    click(&mut window, model);

    let app = window.state();
    assert_eq!(app.active_session_key(), right);
    assert_eq!(app.conv.settings.active_config().model_id, "gpt-right");
    let selectors = crate::app::composer::selectors_id(app.active_session().chat_id);
    let picker = egui::Id::new(("model_picker", selectors.with("model"))).with("popup");
    assert!(egui::Popup::is_id_open(&window.ctx, picker));
}

#[test]
fn one_click_opens_a_link_and_one_drag_selects_text_in_another_chats_transcript() {
    let (mut app, _, right) = app();
    let mut reply = ChatMessage::streaming_assistant(None);
    reply.append_answer("[the docs](https://example.com/docs)");
    reply.finish_streaming();
    app.session_mut_by_key(right).messages.push(reply);
    let mut window = render(app);

    let link = window.get_by_label("the docs").rect().center();
    click(&mut window, link);
    let app = window.state();
    assert_eq!(app.active_session_key(), right);
    let tab = app.chat_tab_of(right.workspace_idx, right.session_idx);
    assert!(tab.is_some());
    let opened = [("https://example.com/docs".to_owned(), tab)];
    assert_eq!(app.layouts.groups.chat_links, opened);

    let text = window.get_by_label_contains("alpha answer").rect();
    press_button(&mut window, text.left_center() + egui::vec2(1.0, 0.0), true);
    for step in 1..=4 {
        let to = text.left_center() + egui::vec2(step as f32 * 10.0, 0.0);
        window.event(egui::Event::PointerMoved(to));
        window.step();
    }
    let selection = window
        .ctx
        .plugin::<egui::text_selection::LabelSelectionState>();
    assert!(selection.lock().has_selection());
    assert_ne!(window.state().active_session_key(), right);
}

#[test]
fn looking_scrolling_and_hovering_leave_the_focus() {
    let (app, left, right) = app();
    let mut window = render(app);
    for at in [
        field(&window, right).center(),
        window.get_by_label_contains("beta answer").rect().center(),
    ] {
        window.event(egui::Event::PointerMoved(at));
        window.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 30.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        window.run_steps(3);
        assert_eq!(window.state().active_session_key(), left);
    }
}

#[test]
fn moving_the_focus_moves_nothing() {
    let (mut app, left, right) = app();
    // Long enough to be scrolled to the end, which is above each chat's own composer.
    for (key, last) in [(left, "left's last word"), (right, "right's last word")] {
        for n in 0..30 {
            let message = ChatMessage::user(&format!("message {n}"), &[]);
            app.session_mut_by_key(key).messages.push(message);
        }
        let message = ChatMessage::user(last, &[]);
        app.session_mut_by_key(key).messages.push(message);
    }
    app.composer_mut(right).input = "a\nb\nc\nd\ne".into();
    let mut window = render(app);
    window.run_steps(6);
    let places = |window: &Window| {
        let text = |label| window.get_by_label_contains(label).rect();
        [
            field(window, left),
            field(window, right),
            text("left's last word"),
            text("right's last word"),
        ]
    };
    let before = places(&window);
    assert!(before[1].height() > before[0].height());
    for (field, last) in [(before[0], before[2]), (before[1], before[3])] {
        assert!(last.bottom() < field.top());
    }
    for current in [right, left] {
        window.state_mut().focus_next_group();
        window.run_steps(3);
        assert_eq!(window.state().active_session_key(), current);
        assert!(window.state().composer_focused(&window.ctx));
        assert_eq!(places(&window), before);
    }
}

/// A key press moves the keyboard, and so the chat that gets it.
#[test]
fn a_field_reached_with_the_keyboard_makes_its_chat_the_current_one() {
    let (app, _, right) = app();
    let mut window = render(app);
    let input = window.state().composer_input_id(right);
    window.ctx.memory_mut(|memory| memory.request_focus(input));
    window.run_steps(3);
    assert_eq!(window.state().active_session_key(), right);
    assert!(window.state().composer_focused(&window.ctx));
}

#[test]
fn stashed_drafts_are_listed_in_the_current_chats_composer_only() {
    let (mut app, left, right) = app();
    app.conv.composers.stash = vec![queued("put aside")];
    let mut window = render(app);
    for current in [left, right] {
        assert_eq!(window.state().active_session_key(), current);
        let stashed = window.get_by_label("Restore").rect().center().x;
        assert!(field(&window, current).x_range().contains(stashed));
        window.state_mut().focus_next_group();
        window.run_steps(3);
    }
}

#[test]
fn chats_keep_their_composers_while_a_file_has_the_focus() {
    let (app, left, right) = app();
    let file = std::path::PathBuf::from(&app.active_workspace().root_path).join("a.rs");
    std::fs::write(&file, "fn a() {}").unwrap();
    let mut window = render(app);
    let app = window.state_mut();
    let beside = app.chat_tab_of(0, left.session_idx).unwrap();
    app.open_editor_file(file);
    let (tab, _) = app.front_tab().unwrap();
    split(app, tab, beside, Side::Bottom);
    window.run_steps(4);
    // Its pane is below the left chat's.
    let below = field(&window, left).center_bottom() + egui::vec2(0.0, 150.0);
    click(&mut window, below);

    assert_eq!(group_rects(&window).len(), 3);
    let app = window.state();
    assert!(app.editor_in_front());
    assert!(!app.composer_focused(&window.ctx));
    assert_eq!(
        field(&window, left).height(),
        field(&window, right).height()
    );
}

#[test]
fn focusing_another_chat_stops_dictation_and_keeps_the_text() {
    let (mut app, left, right) = app();
    app.conv.settings.dictation.enabled = true;
    app.conv.voice_ui.owner = Some(left);
    app.conv.voice_ui.recording = true;
    app.conv.voice_ui.last_input = "left draft".into();
    let mut window = render(app);
    assert_eq!(
        window.query_all_by_label_contains("Stop recording").count(),
        1
    );

    let there = field(&window, right).center();
    click(&mut window, there);
    let app = window.state();
    assert!(!app.conv.voice_ui.recording);
    assert_eq!(app.composer(left).input, "left draft");
    assert_eq!(app.composer(right).input, "");
}

#[test]
fn in_tiny_panes_nothing_is_drawn_outside_its_pane() {
    let mut app = two_by_two();
    for si in 0..4 {
        let key = app.session_key(0, si);
        app.composer_mut(key).input = format!("draft {si}");
    }
    let mut window = render(app);
    for size in [egui::vec2(420.0, 260.0), egui::vec2(240.0, 140.0)] {
        window.set_size(size);
        window.run_steps(4);
        for _ in 0..4 {
            let panes = group_rects(&window);
            assert_eq!(panes.len(), 4);
            for clipped in &window.output().shapes {
                let egui::Shape::Text(text) = &clipped.shape else {
                    continue;
                };
                if !text.galley.text().starts_with("draft ") {
                    continue;
                }
                let inside = |pane: &egui::Rect| pane.expand(1.0).contains_rect(clipped.clip_rect);
                let hidden = !clipped.clip_rect.is_positive();
                assert!(
                    hidden || panes.iter().any(inside),
                    "{:?}",
                    clipped.clip_rect
                );
            }
            window.state_mut().focus_next_group();
            window.run_steps(3);
        }
    }
}

/// Files held over `at`, then dropped there; what is shown while they are held.
fn drop_files(
    window: &mut Window,
    at: egui::Pos2,
    files: &[std::path::PathBuf],
) -> Vec<egui::Pos2> {
    window.event(egui::Event::PointerMoved(at));
    window.step();
    let held = files.iter().map(|path| egui::HoveredFile {
        path: Some(path.clone()),
        ..Default::default()
    });
    window.input_mut().hovered_files = held.collect();
    window.step();
    let label = |shape: &egui::epaint::ClippedShape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text().starts_with("Drop") => {
            Some(text.visual_bounding_rect().center())
        }
        _ => None,
    };
    let lit = window.output().shapes.iter().filter_map(label).collect();
    let dropped = files.iter().map(|path| egui::DroppedFile {
        path: Some(path.clone()),
        ..Default::default()
    });
    window.input_mut().dropped_files = dropped.collect();
    window.step();
    window.run_steps(3);
    lit
}

#[test]
fn files_dropped_on_a_chats_pane_go_to_that_chat() {
    let (app, left, right) = app();
    let file = std::path::PathBuf::from(&app.active_workspace().root_path).join("a.rs");
    std::fs::write(&file, "fn a() {}").unwrap();
    let mut window = whole_window(app);
    let transcript = window.get_by_label_contains("beta answer").rect().center();
    let composer = field(&window, right).center();

    for at in [transcript, composer] {
        window.state_mut().focus_chat(left);
        window.run_steps(3);
        let card = window.state().composer(right).last_card_rect.unwrap();
        let lit = drop_files(&mut window, at, std::slice::from_ref(&file));
        assert_eq!(lit.len(), 1);
        assert!(card.contains(lit[0]), "{lit:?} in {card:?}");
        let app = window.state_mut();
        assert_eq!(app.active_session_key(), right);
        assert_eq!(std::mem::take(&mut app.composer_mut(right).input), "@a.rs ");
        assert_eq!(app.composer(left).input, "left draft");
        assert!(window.state().composer_focused(&window.ctx));
    }
}

#[test]
fn the_limit_on_images_is_that_of_the_chat_they_are_dropped_on() {
    let (mut app, left, right) = app();
    let file = std::path::PathBuf::from(&app.active_workspace().root_path).join("a.png");
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]));
    image.save(&file).unwrap();
    let full = crate::theme::MAX_PENDING_IMAGES;
    let picture = ("image/png".to_owned(), Vec::new());
    app.composer_mut(left).pending_images = vec![picture; full];
    let mut window = whole_window(app);

    for (key, images, refused) in [(right, 1, false), (left, full, true)] {
        let at = field(&window, key).center();
        drop_files(&mut window, at, std::slice::from_ref(&file));
        let composer = window.state().composer(key);
        assert_eq!(composer.pending_images.len(), images);
        assert_eq!(composer.notice.is_some(), refused);
    }
}

#[test]
fn files_dropped_on_an_editor_open_there_whatever_chats_are_beside_it() {
    let (app, left, right) = app();
    let root = std::path::PathBuf::from(&app.active_workspace().root_path);
    let [open, dropped] = ["a.rs", "b.rs"].map(|name| root.join(name));
    for file in [&open, &dropped] {
        std::fs::write(file, "fn a() {}").unwrap();
    }
    let mut window = whole_window(app);
    let app = window.state_mut();
    let beside = app.chat_tab_of(0, right.session_idx).unwrap();
    app.open_editor_file(open);
    let (tab, _) = app.front_tab().unwrap();
    split(app, tab, beside, Side::Right);
    app.focus_chat(left);
    window.run_steps(6);
    let at = group_rects(&window)[2].center();

    drop_files(&mut window, at, std::slice::from_ref(&dropped));
    let app = window.state();
    assert!(app.editor_in_front());
    let mut documents = app.conv.editor.documents.iter();
    assert!(documents.any(|document| document.path.ends_with("b.rs")));
    assert_eq!(app.composer(left).input, "left draft");
    assert_eq!(app.composer(right).input, "");
}
