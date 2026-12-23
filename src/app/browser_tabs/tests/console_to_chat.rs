//! "Add to Chat" in a page's console: what is listed, in the draft of the chat picked.

use egui_kittest::kittest::NodeT as _;

use super::*;
use crate::app::selection_to_chat::tests::{composer_focused, confirm_chat, picker_rows};
use crate::model::UserAttachment;

/// [`PAGE`] in front with its console open, after the page reported `events`: each a CDP
/// method and its parameters.
fn console(events: &[(&str, serde_json::Value)]) -> (Harness<'static, OxiApp>, FakeChromium) {
    let (mut app, fake) = app();
    open(&mut app, PAGE);
    let mut window = render(app);
    window.get_by_label("Console and errors").click();
    window.run_steps(2);
    for (method, params) in events {
        fake.emit(&fake.showing(PAGE), method, params.clone());
    }
    (window, fake)
}

/// Waits until the page has `count` errors.
#[track_caller]
fn errors(window: &mut Harness<'_, OxiApp>, count: usize) {
    let tab = window.state().browser_tab_in_front().unwrap();
    let root = window.state().layout_root(0);
    step_until(window, "the errors", |app| {
        app.browser_tabs.marks(&root, tab).errors == count
    });
}

/// The text attachments of the chat in front, by name.
pub(super) fn texts(window: &Harness<'_, OxiApp>) -> Vec<(String, String)> {
    let texts = window.state().conv.composer.pending_texts.iter();
    texts
        .map(|attachment| match attachment {
            UserAttachment::Text { name, text } => (name.clone(), text.clone()),
            UserAttachment::Image { .. } => panic!("images are kept apart"),
        })
        .collect()
}

#[test]
fn everything_listed_goes_to_the_chat_as_one_text() {
    let frame = json!({"url": "http://localhost:3000/app.js", "lineNumber": 11});
    let (mut window, _fake) = console(&[
        (
            "Runtime.consoleAPICalled",
            json!({"type": "warning", "args": [{"value": "slow"}]}),
        ),
        (
            "Runtime.consoleAPICalled",
            json!({
                "type": "error",
                "args": [{"value": "boom"}],
                "stackTrace": {"callFrames": [frame]},
            }),
        ),
        (
            "Network.responseReceived",
            json!({"response": {
                "url": "http://localhost:3000/api",
                "status": 500,
                "statusText": "Internal Server Error",
            }}),
        ),
    ]);
    errors(&mut window, 2);

    window.get_by_label("Add to Chat").click();
    window.run_steps(4);
    assert_eq!(picker_rows(&window), ["One, Current", "New Chat", "Two"]);
    confirm_chat(&mut window);

    let text = "\
```
Page: http://localhost:3000/

## Console
[warning] slow
[error] boom (http://localhost:3000/app.js:12)

## Network errors
GET http://localhost:3000/api -> 500 Internal Server Error
```";
    assert_eq!(
        texts(&window),
        [("console: localhost:3000".to_owned(), text.to_owned())]
    );
    assert_eq!(window.state().active_session().title, "One");
    assert!(composer_focused(&window));
}

#[test]
fn the_button_waits_until_something_is_listed_and_adding_does_not_clear_it() {
    let (mut window, fake) = console(&[]);
    let disabled = |window: &Harness<'_, OxiApp>| {
        let button = window.get_by_label("Add to Chat");
        button.accesskit_node().is_disabled()
    };
    assert!(disabled(&window));
    let (add, clear) = (
        window.get_by_label("Add to Chat").rect(),
        window.get_by_label("Clear").rect(),
    );
    assert!(add.right() <= clear.left() && clear.left() - add.right() < 10.0);
    assert_eq!(add.center().y, clear.center().y);

    fake.log_error(&fake.showing(PAGE), "boom");
    errors(&mut window, 1);
    assert!(!disabled(&window));
    window.get_by_label("Add to Chat").click();
    window.run_steps(4);
    // What comes while the picker is open is listed, but not added.
    fake.log_error(&fake.showing(PAGE), "too late");
    errors(&mut window, 2);
    confirm_chat(&mut window);
    let [(_, text)] = &texts(&window)[..] else {
        panic!("one text was added");
    };
    assert!(text.contains("boom") && !text.contains("too late"));

    let tab = window.state().browser_tab_in_front();
    assert_eq!(tab, None, "the chat is in front");
    let page = window.state().strip_tabs(0).unwrap()[2].tab();
    window.state_mut().show_tab(page);
    window.run_steps(3);
    window.get_by_label("[error] boom");
    window.get_by_label("[error] too late");
    window.get_by_label("Clear").click();
    errors(&mut window, 0);
    assert!(disabled(&window));
}

#[test]
fn a_page_cannot_end_the_code_fence_around_its_messages() {
    let (mut window, fake) = console(&[]);
    fake.log_error(&fake.showing(PAGE), "a\n```\nb");
    errors(&mut window, 1);
    window.get_by_label("Add to Chat").click();
    window.run_steps(4);
    confirm_chat(&mut window);
    let (_, text) = texts(&window).pop().unwrap();
    assert!(text.starts_with("````\n") && text.ends_with("\n````"));
}

#[test]
fn a_console_too_large_for_a_chat_is_refused_with_the_reason() {
    let (mut window, fake) = console(&[]);
    for _ in 0..3 {
        fake.log_error(&fake.showing(PAGE), &"é".repeat(100_000));
    }
    errors(&mut window, 3);
    window.get_by_label("Add to Chat").click();
    window.run_steps(4);

    window.get_by_label("console: localhost:3000 is too large to attach as text (up to 512 KB).");
    assert!(picker_rows(&window).is_empty());
    assert!(texts(&window).is_empty());
}
