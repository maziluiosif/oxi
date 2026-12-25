//! A page in each group: which one gets the clicks, the scrolling and the keys, and which keys oxi
//! keeps.

use eframe::egui::{Event, Key, PointerButton, Pos2, Vec2};
use serde_json::Value;

use super::*;

pub(super) const CMD: Modifiers = if cfg!(target_os = "macos") {
    Modifiers {
        mac_cmd: true,
        ..Modifiers::COMMAND
    }
} else {
    Modifiers {
        ctrl: true,
        ..Modifiers::COMMAND
    }
};

/// [`OTHER`] in the left group and [`PAGE`] in the right one, both with a picture, the left one
/// focused.
struct SideBySide {
    harness: Harness<'static, OxiApp>,
    fake: FakeChromium,
    left: TabId,
    right: TabId,
}

fn side_by_side() -> SideBySide {
    let (mut app, fake) = app();
    let two = app.session_key(0, 1);
    app.open_chat_beside(two);
    let right = open(&mut app, PAGE);
    let left = open(&mut app, OTHER);
    let mut harness = render(app);
    for url in [PAGE, OTHER] {
        fake.paint(&fake.showing(url));
    }
    let pages = [left, right].map(|tab| page_of(harness.state(), tab).unwrap());
    step_until(&mut harness, "both pictures", |app| {
        let engine = app.browser_tabs.engine();
        pages
            .iter()
            .all(|page| engine.page_snapshot(page).unwrap().frame.is_some())
    });
    SideBySide {
        harness,
        fake,
        left,
        right,
    }
}

impl SideBySide {
    /// A point in the page of `tab`.
    fn in_page(&self, tab: TabId) -> Pos2 {
        let page = page_of(self.harness.state(), tab).unwrap();
        let drawn = &self.harness.state().browser_tabs.drawn;
        let (_, rect) = drawn.iter().find(|(id, _)| *id == page).expect("shown");
        rect.center_top() + egui::vec2(0.0, 40.0)
    }

    fn click(&mut self, at: Pos2, button: PointerButton) {
        self.harness.event(Event::PointerMoved(at));
        for pressed in [true, false] {
            self.harness.event(Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            });
            self.harness.run_steps(1);
        }
        self.harness.run_steps(2);
    }

    fn press(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.harness.run_steps(3);
    }

    fn type_letter(&mut self, key: Key) {
        self.harness.key_down(key);
        self.harness.event(Event::Text(key.name().to_lowercase()));
        self.harness.key_up(key);
        self.harness.run_steps(3);
    }

    fn typed(&self, url: &str) -> String {
        self.fake.typed(&self.fake.showing(url))
    }

    /// Waits until the page at `url` was given something like this.
    #[track_caller]
    fn given(&mut self, url: &str, what: &str, like: impl Fn(&Value) -> bool) {
        let (fake, target) = (self.fake.clone(), self.fake.showing(url));
        step_until(&mut self.harness, what, |_| {
            fake.input(&target).iter().any(&like)
        });
    }

    fn front(&self) -> Option<TabId> {
        self.harness.state().browser_tab_in_front()
    }
}

#[test]
fn each_page_gets_its_own_clicks_scrolling_and_typing() {
    let mut pages = side_by_side();
    assert_eq!(pages.front(), Some(pages.left));

    pages.click(pages.in_page(pages.right), PointerButton::Primary);
    assert_eq!(
        pages.front(),
        Some(pages.right),
        "a click focuses its group"
    );
    pages.given(PAGE, "the click", |input| input["type"] == "mousePressed");
    pages.type_letter(Key::R);
    pages.given(PAGE, "the letter", |input| input["text"] == "r");

    pages.click(pages.in_page(pages.left), PointerButton::Secondary);
    assert_eq!(pages.front(), Some(pages.left), "and so does a right click");
    pages.type_letter(Key::L);
    pages.given(OTHER, "the letter", |input| input["text"] == "l");
    assert_eq!(
        (pages.typed(PAGE), pages.typed(OTHER)),
        ("r".into(), "l".into())
    );

    // Scrolling goes where the pointer is, and moves no focus.
    let right = pages.in_page(pages.right);
    pages.harness.event(Event::PointerMoved(right));
    pages.harness.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -120.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    pages.given(PAGE, "the scroll", |input| input["type"] == "mouseWheel");
    let left = pages.fake.input(&pages.fake.showing(OTHER));
    assert!(left.iter().all(|input| input["type"] != "mouseWheel"));
    assert_eq!(pages.front(), Some(pages.left));
}

#[test]
fn a_double_click_is_two_clicks_the_second_counted_as_such() {
    let mut pages = side_by_side();
    // The test's frames are a quarter of a second apart.
    pages.harness.ctx.options_mut(|options| {
        options.input_options.max_double_click_delay = 60.0;
    });
    let at = pages.in_page(pages.left);
    for _ in 0..2 {
        pages.harness.event(Event::PointerMoved(at));
        for pressed in [true, false] {
            pages.harness.event(Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        pages.harness.run_steps(1);
    }
    // Input is given in order, so once this is there, all of the clicks are.
    pages.type_letter(Key::X);
    pages.given(OTHER, "the letter", |input| input["text"] == "x");
    let clicks: Vec<(Value, Value)> = pages
        .fake
        .input(&pages.fake.showing(OTHER))
        .into_iter()
        .filter(|input| input["clickCount"].is_number())
        .map(|input| (input["type"].clone(), input["clickCount"].clone()))
        .collect();
    let (down, up) = ("mousePressed", "mouseReleased");
    let expected = [(down, 1), (up, 1), (down, 2), (up, 2)];
    assert_eq!(clicks, expected.map(|(kind, n)| (kind.into(), n.into())));
}

#[test]
fn the_other_group_key_and_tabs_move_the_keys_between_pages_and_oxi() {
    let mut pages = side_by_side();
    pages.press(CMD, Key::Backslash);
    assert_eq!(pages.front(), Some(pages.right));
    pages.type_letter(Key::R);
    pages.given(PAGE, "the letter", |input| input["text"] == "r");

    pages.press(CMD, Key::Backslash);
    pages.type_letter(Key::L);
    pages.given(OTHER, "the letter", |input| input["text"] == "l");

    // A chat in the page's group takes the keys, and hands them back.
    let layout = pages.harness.state().active_layout().unwrap();
    let group = layout.group(layout.group_of(pages.left).unwrap()).unwrap();
    let chat = group.tabs()[0];
    pages.harness.state_mut().show_tab(chat);
    pages.harness.run_steps(3);
    pages.type_letter(Key::C);
    assert_eq!(pages.harness.state().current_composer().input, "c");
    let left = pages.left;
    pages.harness.state_mut().show_tab(left);
    pages.harness.run_steps(3);
    pages.type_letter(Key::M);
    pages.given(OTHER, "the letter", |input| input["text"] == "m");
    assert_eq!(pages.harness.state().current_composer().input, "c");
    assert_eq!(
        (pages.typed(PAGE), pages.typed(OTHER)),
        ("r".into(), "lm".into())
    );
}

#[test]
fn the_next_group_key_goes_through_three_groups_and_back_to_the_page() {
    let mut pages = side_by_side();
    // `One OTHER | (PAGE / Two)`.
    let app = pages.harness.state_mut();
    let two = app.chat_tab_of(0, 1).unwrap();
    let group = app.active_layout().unwrap().group_of(two).unwrap();
    let (tab, side) = (two, crate::app::layout::Side::Bottom);
    app.apply_layout(0, Command::SplitGroup { tab, group, side });
    app.show_tab(pages.left);
    pages.harness.run_steps(3);

    pages.press(CMD, Key::Backslash);
    assert_eq!(pages.front(), Some(pages.right));
    pages.type_letter(Key::R);
    pages.given(PAGE, "the letter", |input| input["text"] == "r");

    pages.press(CMD, Key::Backslash);
    pages.type_letter(Key::C);
    let app = pages.harness.state();
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 1)));
    assert_eq!(app.current_composer().input, "c");

    pages.press(CMD, Key::Backslash);
    assert_eq!(pages.front(), Some(pages.left));
    pages.type_letter(Key::L);
    pages.given(OTHER, "the letter", |input| input["text"] == "l");
    assert_eq!(
        (pages.typed(PAGE), pages.typed(OTHER)),
        ("r".into(), "l".into())
    );
}

#[test]
fn go_to_terminal_leaves_a_focused_page_and_comes_back_to_it() {
    let mut pages = side_by_side();
    let (left, page) = (pages.left, pages.right);
    let app = pages.harness.state_mut();
    // The page stays beside the terminal, and is drawn after it.
    app.show_tab(left);
    app.open_terminal_tab();
    #[cfg(unix)]
    {
        let (root, tab) = (app.layout_root(0), app.terminal_tab_in_front().unwrap());
        let program = crate::terminal::test_support::echoing("ready");
        app.terminal_tabs.insert_for_test(&root, tab, program);
    }
    app.show_tab(page);
    pages.harness.run_steps(3);
    let page_has_keys = |pages: &SideBySide| {
        let app = pages.harness.state();
        app.page_with_keys(&pages.harness.ctx) == page_of(app, page)
    };
    assert!(page_has_keys(&pages));

    pages.press(Modifiers::CTRL, Key::Backtick);
    let app = pages.harness.state();
    assert!(app.terminal_tab_focused(&pages.harness.ctx));

    pages.press(Modifiers::CTRL, Key::Backtick);
    assert_eq!(pages.front(), Some(page));
    assert!(page_has_keys(&pages));
}

#[test]
fn a_focused_page_gets_every_key_but_the_tab_shortcuts() {
    let mut pages = side_by_side();
    pages.click(pages.in_page(pages.left), PointerButton::Primary);
    let command_bit = if cfg!(target_os = "macos") { 4 } else { 2 };

    pages.press(CMD, Key::F);
    pages.given(OTHER, "find", |input| {
        input["code"] == "KeyF" && input["modifiers"] == command_bit
    });
    assert!(!pages.harness.state().chat_find_open());
    for key in [Key::Escape, Key::Tab, Key::ArrowRight] {
        pages.press(Modifiers::NONE, key);
    }
    for code in ["Escape", "Tab", "ArrowRight"] {
        pages.given(OTHER, code, |input| input["code"] == code);
    }
    pages.harness.event(Event::Copy);
    pages.harness.event(Event::Paste("pasted".into()));
    pages.harness.run_steps(2);
    for code in ["KeyC", "KeyV"] {
        pages.given(OTHER, code, |input| {
            input["code"] == code && input["modifiers"] == command_bit
        });
    }
    // None of them moved the focus away.
    pages.type_letter(Key::X);
    pages.given(OTHER, "the letter", |input| input["text"] == "x");

    let before = pages.fake.input(&pages.fake.showing(OTHER)).len();
    let count = |pages: &SideBySide| groups(pages.harness.state(), 0).concat().len();
    let tabs = count(&pages);
    pages.press(Modifiers::CTRL, Key::Tab);
    assert_ne!(pages.front(), Some(pages.left), "stepped to the next tab");
    let left = pages.left;
    pages.harness.state_mut().show_tab(left);
    pages.harness.run_steps(3);
    let target = pages.fake.showing(OTHER);
    pages.press(CMD, Key::N);
    assert_eq!(count(&pages), tabs + 1, "a new chat");
    pages.harness.state_mut().show_tab(left);
    pages.harness.run_steps(3);
    let presses = pages.fake.input(&target).split_off(before);
    assert!(
        presses.iter().all(|input| input["type"] == "keyUp"),
        "{presses:?}"
    );
    pages.press(CMD, Key::W);
    assert_eq!(count(&pages), tabs, "the page's tab closed");
    assert!(page_of(pages.harness.state(), left).is_none());
}

#[test]
fn resizing_the_split_resizes_both_pages() {
    let mut pages = side_by_side();
    let widths = |app: &OxiApp| {
        [pages.left, pages.right].map(|tab| {
            let page = page_of(app, tab).unwrap();
            let snapshot = app.browser_tabs.engine().page_snapshot(&page);
            snapshot.unwrap().viewport_w
        })
    };
    step_until(&mut pages.harness, "equal widths", |app| {
        let [left, right] = widths(app);
        left.abs_diff(right) < 40 && left < 700
    });
    let app = pages.harness.state_mut();
    let split = app.active_layout().unwrap().tree().split_id().unwrap();
    app.apply_layout(0, Command::Resize { split, ratio: 0.62 });
    step_until(&mut pages.harness, "the new widths", |app| {
        let [left, right] = widths(app);
        left > 720 && right < 520
    });
}

#[test]
fn a_click_only_the_os_saw_moves_the_keys_and_the_group() {
    let mut pages = side_by_side();
    // The chat has the keys, and a native page beside it is clicked.
    let layout = pages.harness.state().active_layout().unwrap();
    let group = layout.group(layout.group_of(pages.left).unwrap()).unwrap();
    let chat = group.tabs()[0];
    pages.harness.state_mut().show_tab(chat);
    pages.harness.run_steps(3);
    let page = page_of(pages.harness.state(), pages.right).unwrap();
    let ctx = pages.harness.ctx.clone();
    pages.harness.state_mut().page_clicked(&ctx, &page);
    pages.harness.run_steps(3);
    assert_eq!(pages.front(), Some(pages.right));
    assert_eq!(pages.harness.state().page_with_keys(&ctx), Some(page));

    // A dialog over it has the keys until it goes.
    pages.harness.state_mut().conv.shortcuts_query = Some(String::new());
    assert_eq!(pages.harness.state().page_with_keys(&ctx), None);
}

#[test]
fn a_page_whose_group_lost_the_front_gives_up_the_keys() {
    let mut pages = side_by_side();
    let ctx = pages.harness.ctx.clone();
    let left = page_of(pages.harness.state(), pages.left);
    assert_eq!(pages.harness.state().page_with_keys(&ctx), left);
    // Something comes to the front beside it that takes no keys itself.
    let right = Command::Focus(pages.right);
    pages.harness.state_mut().apply_layout(0, right);
    pages.harness.run_steps(2);
    assert_eq!(pages.harness.state().page_with_keys(&ctx), None);
}
