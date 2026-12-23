//! ⌥⌘L / Ctrl+Alt+L and the palette's "Add to Chat" with a page in use: its selected text goes to
//! a chat, or a screenshot when there is none.

use super::console_to_chat::texts;
use super::screenshots::{picker_open, saved};
use super::side_by_side::CMD;
use super::*;
use crate::app::selection_to_chat::tests::shortcut::{By, run_from_palette, whole_window};
use crate::app::selection_to_chat::tests::{composer_focused, confirm_chat, picker_rows};

/// [`PAGE`] in front of chats One and Two, with the keys.
fn page_with_keys() -> (Harness<'static, OxiApp>, FakeChromium, TabId) {
    let (mut app, fake) = app();
    let tab = open(&mut app, PAGE);
    let window = render(app);
    let keys = window.state().page_with_keys(&window.ctx);
    assert_eq!(keys, page_of(window.state(), tab));
    (window, fake, tab)
}

fn press_shortcut(window: &mut Harness<'_, OxiApp>) {
    window.key_press_modifiers(CMD | Modifiers::ALT, egui::Key::L);
    window.run_steps(1);
}

#[test]
fn the_shortcut_adds_what_is_selected_in_the_page() {
    let (mut window, fake, _) = page_with_keys();
    fake.set_selection(json!("Two words\nand ``` a fence"));
    press_shortcut(&mut window);
    step_until(&mut window, "the picker", picker_open);
    assert_eq!(picker_rows(&window), ["One, Current", "New Chat", "Two"]);
    confirm_chat(&mut window);

    let text = "\
````
Title: Title of http://localhost:3000/
URL: http://localhost:3000/

Two words
and ``` a fence
````";
    let name = "selection: localhost:3000".to_owned();
    assert_eq!(texts(&window), [(name, text.to_owned())]);
    assert!(window.state().conv.composer.pending_images.is_empty());
    assert_eq!(fake.screenshots_asked(), 0);
    assert!(composer_focused(&window));

    let given = fake.input(&fake.showing(PAGE));
    assert!(given.iter().all(|key| key["code"] != "KeyL"), "{given:?}");
}

/// Presses the shortcut and picks the chat, which gets the page's screenshot and nothing else.
#[track_caller]
fn adds_a_screenshot(window: &mut Harness<'_, OxiApp>, fake: &FakeChromium) {
    press_shortcut(window);
    step_until(window, "the picker", picker_open);
    confirm_chat(window);
    let picture = ("image/png".to_owned(), fake.screenshot.to_vec());
    assert_eq!(window.state().conv.composer.pending_images, [picture]);
    let about = "```\nTitle: Title of http://localhost:3000/\nURL: http://localhost:3000/\n```";
    let name = "screenshot: localhost:3000".to_owned();
    assert_eq!(texts(window), [(name, about.to_owned())]);
}

#[test]
fn without_a_selection_the_shortcut_adds_a_screenshot() {
    // Nothing, what a page shows of a password, and what no page should answer.
    let answers = [
        json!(null),
        json!(""),
        json!(" \n\t"),
        json!("•••••••"),
        json!(true),
        json!(["a"]),
        json!({"text": "a"}),
    ];
    for answer in answers {
        let (mut window, fake, _) = page_with_keys();
        fake.set_selection(answer);
        adds_a_screenshot(&mut window, &fake);
        assert!(saved(&fake));
    }
}

#[test]
fn too_much_selected_text_is_refused_with_the_reason() {
    // The page says how much it is, or sends it all the same.
    for answer in [json!(600_000), json!("é".repeat(300_000))] {
        let (mut window, fake, _) = page_with_keys();
        fake.set_selection(answer);
        press_shortcut(&mut window);
        let refused = "The selected text is too large to attach as text (up to 512 KB).";
        let deadline = Instant::now() + Duration::from_secs(10);
        while window.query_by_label(refused).is_none() {
            assert!(Instant::now() < deadline, "the user was never told");
            window.run_steps(1);
        }
        assert!(!picker_open(window.state()));
        assert!(texts(&window).is_empty());
        assert_eq!(fake.screenshots_asked(), 0);
    }
}

#[test]
fn an_empty_tab_has_nothing_to_add() {
    let (mut app, _fake) = app();
    app.new_browser_tab();
    let mut window = render(app);
    let address = window.get_by_role(egui::accesskit::Role::TextInput);
    assert!(address.is_focused());
    press_shortcut(&mut window);
    window.run_steps(3);
    window.get_by_label("This tab has no page yet.");
    assert!(!picker_open(window.state()));
}

#[test]
fn the_palettes_command_adds_what_is_selected_in_the_page() {
    for by in [By::Keys, By::Mouse] {
        let (mut app, fake) = app();
        let tab = open(&mut app, PAGE);
        if matches!(by, By::Keys) {
            // The page would get the palette's own keys.
            app.browser_tabs
                .tabs
                .values_mut()
                .for_each(|tab| tab.view.focus_next_frame(true));
        }
        let mut window = whole_window(app);
        let page = page_of(window.state(), tab);
        let page_has_keys = window.state().page_with_keys(&window.ctx) == page;
        assert_eq!(page_has_keys, matches!(by, By::Mouse));
        fake.set_selection(json!("selected"));

        run_from_palette(&mut window, by);
        step_until(&mut window, "the picker", |app| {
            app.adding_to_chat.is_some()
        });
        confirm_chat(&mut window);

        let text = &texts(&window)[0].1;
        assert!(text.ends_with("\n\nselected\n```"), "{by:?}: {text}");
    }
}
