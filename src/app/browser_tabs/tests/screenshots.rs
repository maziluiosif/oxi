//! The camera button: the page's screenshot goes to a chat, and to disk.

use super::*;
use crate::app::add_to_chat::ChatContent;
use crate::app::add_to_chat::tests::{attached, choose_chat, confirm_chat, picker_rows, texts};
use crate::browser::fake_chromium::Screenshots;
use crate::model::UserAttachment;

const ADD: &str = "Add Screenshot to Chat";

/// [`PAGE`] in front of chats One and Two.
fn page_in_front() -> (Harness<'static, OxiApp>, FakeChromium, TabId) {
    let (mut app, fake) = app();
    let tab = open(&mut app, PAGE);
    (render(app), fake, tab)
}

pub(super) fn picker_open(app: &OxiApp) -> bool {
    app.conv.editor.file_picker_open
}

/// Whether the fake's screenshot is in the folder they are saved in.
pub(super) fn saved(fake: &FakeChromium) -> bool {
    let files = std::fs::read_dir(BrowserManager::screenshots_dir());
    files.into_iter().flatten().any(|file| {
        std::fs::read(file.unwrap().path()).is_ok_and(|bytes| bytes == *fake.screenshot)
    })
}

#[test]
fn the_camera_adds_the_page_to_the_chosen_chat_and_saves_it() {
    let (mut harness, fake, _) = page_in_front();
    harness.get_by_label(ADD).click();
    step_until(&mut harness, "the picker", picker_open);
    assert_eq!(picker_rows(&harness), ["One, Current", "New Chat", "Two"]);
    assert!(saved(&fake));

    choose_chat(&mut harness, "Two");

    let app = harness.state();
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 1)));
    let composer = app.current_composer();
    let picture = ("image/png".to_owned(), fake.screenshot.to_vec());
    assert_eq!(composer.pending_images, [picture]);
    assert_eq!(attached(app), ["screenshot: localhost:3000"]);
    let UserAttachment::Text { text, .. } = &composer.pending_texts[0] else {
        unreachable!("images are kept apart");
    };
    let about = "```\nTitle: Title of http://localhost:3000/\nURL: http://localhost:3000/\n```";
    assert_eq!(text, about);
}

#[test]
fn a_right_click_on_the_camera_offers_to_save_only() {
    let (mut harness, fake, tab) = page_in_front();
    let page = page_of(harness.state(), tab).unwrap();
    let shown = |harness: &Harness<'_, OxiApp>| {
        let pages = harness.state().uncovered_pages(&harness.ctx);
        pages.into_iter().any(|(shown, _)| shown == page)
    };
    assert!(shown(&harness));
    harness.get_by_label(ADD).click_secondary();
    harness.run_steps(3);
    // A native page would be over the menu.
    assert!(!shown(&harness));
    assert_eq!(fake.screenshots_asked(), 0);

    harness.get_by_label("Save Screenshot").click();
    step_until(&mut harness, "the file", |_| saved(&fake));
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.query_by_label("Screenshot saved").is_none() {
        assert!(Instant::now() < deadline, "the tab never said so");
        harness.run_steps(1);
    }

    assert!(shown(&harness), "the menu has closed");
    assert!(!picker_open(harness.state()));
    let composer = harness.state().current_composer();
    assert!(composer.pending_images.is_empty() && composer.pending_texts.is_empty());
}

/// WebView2 may have no picture of a page while oxi hides it.
#[test]
fn a_screenshot_waits_until_the_menu_it_was_asked_from_no_longer_hides_the_page() {
    let (mut harness, fake, _) = page_in_front();
    // One frame, after which the pages are placed as on Windows. A capture that doesn't wait has
    // begun by the time it returns.
    let frame = |harness: &mut Harness<'_, OxiApp>| {
        harness.run_steps(1);
        let app = harness.state();
        let pages = app.native_pages(&harness.ctx, false).into_iter();
        let shown: Vec<PageId> = pages.map(|(page, ..)| page).collect();
        std::thread::sleep(Duration::from_millis(50));
        let hidden = shown.is_empty();
        assert!(!hidden || fake.screenshots_asked() == 0);
        app.browser_tabs.engine.hide_except(&shown);
        hidden
    };
    harness.get_by_label(ADD).click_secondary();
    let hidden = [(); 3].map(|()| frame(&mut harness));
    assert_eq!(hidden.last(), Some(&true), "the menu is open");
    harness.get_by_label("Save Screenshot").click();
    assert!(frame(&mut harness), "the menu is closing");
    while frame(&mut harness) {}

    step_until(&mut harness, "the file", |_| saved(&fake));
    assert_eq!(fake.screenshots_asked(), 1);
}

/// Clicks the camera, and the page takes its time.
fn capturing() -> (Harness<'static, OxiApp>, FakeChromium, TabId) {
    let (mut harness, fake, tab) = page_in_front();
    fake.set_screenshots(Screenshots::Pending);
    harness.get_by_label(ADD).click();
    step_until(&mut harness, "the capture", |_| {
        fake.screenshots_asked() == 1
    });
    assert!(!picker_open(harness.state()), "not before it is taken");
    (harness, fake, tab)
}

/// The page is done, and the app has had time to notice.
fn capture_ends(harness: &mut Harness<'_, OxiApp>, fake: &FakeChromium) {
    fake.set_screenshots(Screenshots::Taken);
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(5));
        harness.run_steps(1);
    }
}

#[track_caller]
fn nothing_attached(app: &OxiApp) {
    for session in app.conv.workspaces.iter().flat_map(|ws| &ws.sessions) {
        assert!(!app.composer_of(session).has_attachments());
    }
}

#[test]
fn a_screenshot_says_what_the_page_was_at_the_click() {
    let (mut harness, fake, tab) = capturing();
    fake.follow_link(&fake.showing(PAGE), OTHER);
    let root = harness.state().layout_root(0);
    step_until(&mut harness, "the other page", |app| {
        app.browser_tab_url(&root, tab).as_deref() == Some(OTHER)
    });
    fake.set_screenshots(Screenshots::Taken);
    step_until(&mut harness, "the picker", picker_open);
    confirm_chat(&mut harness);

    let texts = &harness.state().current_composer().pending_texts;
    let UserAttachment::Text { text, .. } = &texts[0] else {
        unreachable!("images are kept apart");
    };
    assert!(text.contains(&format!("URL: {PAGE}\n")), "{text}");
    assert!(
        text.contains(&format!("Title: Title of {PAGE}\n")),
        "{text}"
    );
}

#[test]
fn a_second_click_during_a_capture_changes_nothing() {
    let (mut harness, fake, _) = capturing();
    harness.get_by_label(ADD).click();
    harness.run_steps(3);
    fake.set_screenshots(Screenshots::Taken);
    step_until(&mut harness, "the picker", picker_open);
    confirm_chat(&mut harness);
    capture_ends(&mut harness, &fake);

    assert_eq!(fake.screenshots_asked(), 1);
    assert!(!picker_open(harness.state()));
    assert_eq!(harness.state().current_composer().pending_images.len(), 1);
}

#[test]
fn the_newest_page_is_added_and_the_user_told_that_the_one_before_is_not() {
    let (mut app, fake) = app();
    let first = open(&mut app, PAGE);
    let second = open(&mut app, OTHER);
    fake.set_screenshots(Screenshots::Pending);
    let mut harness = render(app);
    let told = "The other page wasn't added: only one can be added at a time.";
    for tab in [first, second] {
        assert!(harness.query_by_label(told).is_none());
        harness.state_mut().show_tab(tab);
        harness.run_steps(2);
        harness.get_by_label(ADD).click();
        harness.run_steps(2);
    }
    harness.get_by_label(told);
    fake.set_screenshots(Screenshots::Taken);
    step_until(&mut harness, "the picker", picker_open);
    confirm_chat(&mut harness);
    capture_ends(&mut harness, &fake);

    assert!(!picker_open(harness.state()));
    assert_eq!(harness.state().current_composer().pending_images.len(), 1);
    let texts = texts(&harness);
    let [(_, about)] = &texts[..] else {
        panic!("one page was added: {texts:?}");
    };
    assert!(about.contains(&format!("URL: {OTHER}\n")), "{about}");
}

#[test]
fn leaving_the_worktree_gives_the_capture_up_for_good() {
    let (mut harness, fake, tab) = capturing();
    harness.state_mut().select_workspace(1);
    harness.run_steps(2);
    // Coming back is not asking again.
    harness.state_mut().select_workspace(0);
    harness.state_mut().show_tab(tab);
    harness.run_steps(2);
    fake.set_screenshots(Screenshots::Taken);
    step_until(&mut harness, "the file", |_| saved(&fake));
    capture_ends(&mut harness, &fake);
    assert!(!picker_open(harness.state()));

    // Nor does it get in the way of the next one.
    harness.get_by_label(ADD).click();
    step_until(&mut harness, "the picker", picker_open);
    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);

    harness.get_by_label(ADD).click();
    harness.state_mut().select_workspace(1);
    capture_ends(&mut harness, &fake);
    assert!(!picker_open(harness.state()));
    nothing_attached(harness.state());
}

#[test]
fn closing_the_tab_gives_the_capture_up() {
    for taken_already in [false, true] {
        let (mut harness, fake, tab) = capturing();
        if taken_already {
            // The picture is there, but no frame has passed since.
            fake.set_screenshots(Screenshots::Taken);
            let deadline = Instant::now() + Duration::from_secs(10);
            while !saved(&fake) {
                assert!(Instant::now() < deadline, "never saved");
                std::thread::sleep(Duration::from_millis(5));
            }
            // The app hears of it a moment after.
            std::thread::sleep(Duration::from_millis(100));
        }
        harness.state_mut().request_close_tab(tab);
        capture_ends(&mut harness, &fake);
        assert_eq!(groups(harness.state(), 0), [["One", "Two"]]);
        assert!(!picker_open(harness.state()));
        nothing_attached(harness.state());
    }
}

#[test]
fn no_picker_opens_over_settings() {
    let (mut harness, fake, _) = capturing();
    harness.state_mut().conv.settings_page.open = true;
    capture_ends(&mut harness, &fake);
    assert!(!picker_open(harness.state()));
    nothing_attached(harness.state());
}

/// Whether the picker open is the one for a chat to add to.
fn choosing_a_chat(app: &OxiApp) -> bool {
    app.adding_to_chat.is_some()
}

#[test]
fn a_capture_waits_for_the_dialog_or_picker_that_opened_meanwhile() {
    use crate::app::state::ConfirmAction;
    type Do = fn(&mut OxiApp);
    let covers: [(&str, Do, Do); 3] = [
        (
            "a dialog",
            |app| {
                app.conv.confirm_prompt = Some(ConfirmAction::DeleteSession {
                    wi: 0,
                    si: 1,
                    remove_worktree: false,
                });
            },
            |app| app.conv.confirm_prompt = None,
        ),
        (
            "the shortcuts",
            OxiApp::toggle_shortcuts_sheet,
            OxiApp::toggle_shortcuts_sheet,
        ),
        (
            "a picker",
            |app| app.open_file_picker_with("#"),
            OxiApp::cancel_file_picker,
        ),
    ];
    for (what, open, close) in covers {
        let (mut harness, fake, _) = capturing();
        open(harness.state_mut());
        harness.run_steps(2);
        let listed = picker_rows(&harness);
        capture_ends(&mut harness, &fake);
        assert!(!choosing_a_chat(harness.state()), "{what}");
        assert_eq!(picker_rows(&harness), listed, "{what}");

        close(harness.state_mut());
        step_until(&mut harness, what, choosing_a_chat);
        confirm_chat(&mut harness);
        let images = &harness.state().current_composer().pending_images;
        assert_eq!(images.len(), 1, "{what}");
    }
}

#[test]
fn a_capture_that_waits_is_given_up_like_any_other() {
    type Leave = fn(&mut OxiApp, TabId);
    let ways: [(&str, Leave); 3] = [
        ("another worktree", |app, tab| {
            app.select_workspace(1);
            app.sync_browser_tabs(&egui::Context::default());
            app.select_workspace(0);
            app.show_tab(tab);
        }),
        ("a closed tab", |app, tab| app.request_close_tab(tab)),
        ("Settings", |app, _| {
            app.conv.settings_page.open = true;
            app.sync_browser_tabs(&egui::Context::default());
            app.conv.settings_page.open = false;
        }),
    ];
    for (what, leave) in ways {
        let (mut harness, fake, tab) = capturing();
        harness.state_mut().toggle_shortcuts_sheet();
        capture_ends(&mut harness, &fake);
        leave(harness.state_mut(), tab);
        harness.run_steps(2);
        harness.state_mut().conv.shortcuts_query = None;
        harness.run_steps(4);
        assert!(!choosing_a_chat(harness.state()), "{what}");
        nothing_attached(harness.state());
    }
}

#[test]
fn a_capture_does_not_wait_for_a_floating_window() {
    let (mut harness, fake, _) = capturing();
    crate::app::activity_window::toggle_activity_window(&harness.ctx);
    fake.set_screenshots(Screenshots::Taken);
    step_until(&mut harness, "the picker", choosing_a_chat);
}

#[test]
fn a_capture_waits_for_the_chat_of_another_add_to_chat() {
    let (mut harness, fake, _) = capturing();
    let ctx = harness.ctx.clone();
    let notes = ChatContent::Path("notes.md".to_owned());
    harness.state_mut().add_to_chat(&ctx, Ok(notes));
    harness.run_steps(2);
    capture_ends(&mut harness, &fake);
    choose_chat(&mut harness, "Two");
    assert_eq!(harness.state().current_composer().input, "@notes.md ");
    assert!(harness.state().current_composer().pending_images.is_empty());

    step_until(&mut harness, "the picker", choosing_a_chat);
    confirm_chat(&mut harness);
    assert_eq!(harness.state().current_composer().pending_images.len(), 1);
    assert_eq!(harness.state().current_composer().input, "@notes.md ");
}

#[test]
fn escape_adds_nothing_and_the_file_stays() {
    let (mut harness, fake, tab) = page_in_front();
    harness.get_by_label(ADD).click();
    step_until(&mut harness, "the picker", picker_open);
    harness.key_press(egui::Key::Escape);
    harness.run_steps(4);

    assert!(!picker_open(harness.state()));
    assert_eq!(harness.state().browser_tab_in_front(), Some(tab));
    nothing_attached(harness.state());
    assert!(saved(&fake));
}

#[test]
fn a_failed_capture_says_so_on_the_tab_and_can_be_tried_again() {
    let (mut harness, fake, _) = page_in_front();
    fake.set_screenshots(Screenshots::Empty);
    harness.get_by_label(ADD).click();
    let deadline = Instant::now() + Duration::from_secs(10);
    let error = "browser returned empty screenshot";
    while harness.query_by_label(error).is_none() {
        assert!(Instant::now() < deadline, "the tab never said so");
        std::thread::sleep(Duration::from_millis(5));
        harness.run_steps(1);
    }
    assert!(!picker_open(harness.state()));
    nothing_attached(harness.state());

    fake.set_screenshots(Screenshots::Taken);
    harness.get_by_label(ADD).click();
    step_until(&mut harness, "the picker", picker_open);
}

#[test]
fn a_chat_with_no_room_for_the_screenshot_says_so() {
    let (mut harness, fake, _) = page_in_front();
    let picture = ("image/png".to_owned(), fake.screenshot.to_vec());
    let app = harness.state_mut();
    app.composer_mut(app.session_key(0, 1)).pending_images = vec![picture; 8];
    harness.get_by_label(ADD).click();
    step_until(&mut harness, "the picker", picker_open);
    choose_chat(&mut harness, "Two");

    harness.get_by_label("At most 8 images per message.");
    let app = harness.state();
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 1)));
    assert_eq!(app.current_composer().pending_images.len(), 8);
    assert!(attached(app).is_empty());
}

#[test]
fn a_tab_without_a_page_has_nothing_to_add() {
    let (mut app, _fake) = app();
    app.new_browser_tab();
    let tab = app.browser_tab_in_front().unwrap();
    let mut harness = render(app);
    let ctx = harness.ctx.clone();
    harness.state_mut().add_page_screenshot_to_chat(&ctx, tab);
    harness.run_steps(3);

    harness.get_by_label("This tab has no page yet.");
    assert!(!picker_open(harness.state()));
}

#[test]
fn a_page_that_did_not_load_goes_without_a_title() {
    let (mut harness, _fake, tab) = page_in_front();
    let root = harness.state().layout_root(0);
    let refused = "http://localhost:3000/refused";
    harness.state_mut().load_in_tab(&root, tab, refused);
    step_until(&mut harness, "the failure", |app| {
        let info = app.browser_tabs.tab(&root, tab).unwrap().info.as_ref();
        // It has failed a moment before its address is the new one.
        info.is_some_and(|page| page.failed_to_load && page.url == refused)
    });
    harness.get_by_label(ADD).click();
    step_until(&mut harness, "the picker", picker_open);
    confirm_chat(&mut harness);

    let texts = &harness.state().current_composer().pending_texts;
    let UserAttachment::Text { text, .. } = &texts[0] else {
        unreachable!("images are kept apart");
    };
    assert_eq!(*text, format!("```\nURL: {refused}\n```"));
}
