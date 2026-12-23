//! Splitting and merging groups from a tab's menu and from the palette.

use eframe::egui::{self, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::super::pane_tests::{chat, group_rects, groups, one_group, render, three_groups};
use crate::app::OxiApp;
use crate::app::add_to_chat::tests::shortcut::whole_window;
use crate::app::add_to_chat::tests::{Folder, app, choose_chat, picker_rows, search_chats};
use crate::app::layout::Command;

const ONLY_TAB: &str = "A group's only tab can't split it";
const TOO_SMALL: &str = "This group is too small to split this way";

type Window = Harness<'static, OxiApp>;

/// Opens the menu of the tab named `tab`.
fn open_menu(window: &mut Window, tab: &str) {
    window.get_by_label(tab).click_secondary();
    window.run_steps(3);
}

/// Picks `item` from the menu of the tab named `tab`.
fn pick(window: &mut Window, tab: &str, item: &str) {
    open_menu(window, tab);
    window.get_by_label(item).click();
    window.run_steps(4);
}

/// `item` of the menu of the tab named `tab` can't be chosen, and hovering it says why.
#[track_caller]
fn assert_refused(window: &mut Window, tab: &str, item: &str, why: &str) {
    let before = groups(window.state());
    open_menu(window, tab);
    let row = window.get_by_label(item);
    assert!(row.accesskit_node().is_disabled(), "{tab}: {item}");
    row.hover();
    window.run_steps(4);
    assert!(window.query_by_label(why).is_some(), "{tab}: {item}: {why}");
    window.get_by_label(item).click();
    window.run_steps(4);
    assert_eq!(groups(window.state()), before, "{tab}: {item}");
    window.key_press(egui::Key::Escape);
    window.run_steps(3);
}

/// Left beside Right, which is above Below and More, two tabs of one group. Left is focused.
fn three_groups_and_a_spare_tab() -> OxiApp {
    let mut app = three_groups();
    let root = app.conv.workspaces[0].root_path.clone();
    let chats = &mut app.conv.workspaces[0].sessions;
    chats.push(chat(&root, "More", "delta"));
    app.layout_chats_changed(0);
    let tab = app.chat_tab_of(0, 3).expect("a tab for More");
    let group = *app.shown_groups().last().unwrap();
    let index = usize::MAX;
    app.apply_layout(0, Command::Move { tab, group, index });
    app.select_session_in_workspace(0, 0);
    assert_eq!(
        groups(&app),
        [vec!["Left"], vec!["Right"], vec!["Below", "More"]]
    );
    app
}

/// The two rects differ by less than the divider between groups.
#[track_caller]
fn assert_same_size(a: Rect, b: Rect) {
    let differ = (a.size() - b.size()).abs();
    assert!(differ.max_elem() <= 1.0, "{a} and {b}");
}

#[test]
fn split_right_and_split_down_give_a_tab_half_of_its_group() {
    for (item, right) in [("Split Right", true), ("Split Down", false)] {
        let (app, _, _) = one_group();
        let mut window = render(app);
        let whole = group_rects(&window)[0];

        pick(&mut window, "Left", item);

        assert_eq!(groups(window.state()), [["Right"], ["Left"]], "{item}");
        let [stays, new] = group_rects(&window)[..] else {
            panic!("two groups")
        };
        assert_same_size(stays, new);
        assert_eq!(stays.union(new), whole);
        let beside = egui::pos2(whole.right() - 1.0, whole.top() + 1.0);
        assert_eq!(new.contains(beside), right, "{item}: {new}");
        let front = window.state().active_layout().unwrap().active_group();
        assert_eq!(window.state().shown_groups()[1], front, "{item}");
    }
}

#[test]
fn a_tab_of_a_nested_group_splits_that_group_where_both_halves_have_room() {
    let mut window = render(three_groups_and_a_spare_tab());
    let before = group_rects(&window);
    assert!(before[2].width() > 601.0 && before[2].height() < 401.0);

    assert_refused(&mut window, "More", "Split Down", TOO_SMALL);
    pick(&mut window, "More", "Split Right");

    assert_eq!(
        groups(window.state()),
        [["Left"], ["Right"], ["Below"], ["More"]]
    );
    let after = group_rects(&window);
    assert_eq!(after[..2], before[..2], "the other groups keep their size");
    assert_same_size(after[2], after[3]);
    assert_eq!(after[2].union(after[3]), before[2]);
}

#[test]
fn a_file_split_down_shows_under_the_chat_and_has_the_focus() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    let file = app.front_tab().unwrap().0;
    let mut window = whole_window(app);

    pick(&mut window, "a.rs", "Split Down");

    let [chats, below] = group_rects(&window)[..] else {
        panic!("two groups")
    };
    assert!(below.top() > chats.bottom());
    let app = window.state();
    let group = app.shown_groups()[1];
    assert_eq!(app.group_front(group).map(|(tab, _)| tab), Some(file));
    assert!(app.editor_in_front());
    assert_eq!(app.shown_chats().len(), 1);
}

#[test]
fn a_groups_only_tab_cannot_split_it() {
    let mut window = render(three_groups());
    for tab in ["Left", "Below"] {
        for item in ["Split Right", "Split Down"] {
            assert_refused(&mut window, tab, item, ONLY_TAB);
        }
    }
}

#[test]
fn a_group_too_small_for_two_halves_cannot_be_split() {
    let (app, _, _) = one_group();
    let mut window = render(app);
    // The harness leaves 8 points on either side of the centre: it is 600 by 400, one point
    // short of two groups and the divider between them in both directions.
    window.set_size(egui::vec2(616.0, 416.0));
    window.run_steps(4);

    assert_refused(&mut window, "Left", "Split Right", TOO_SMALL);
    assert_refused(&mut window, "Left", "Split Down", TOO_SMALL);

    window.set_size(egui::vec2(616.0, 417.0));
    window.run_steps(4);
    assert_refused(&mut window, "Left", "Split Right", TOO_SMALL);
    pick(&mut window, "Left", "Split Down");
    assert_eq!(groups(window.state()), [["Right"], ["Left"]]);
}

/// What the menu of the tab named `tab` offers to do with the groups.
fn offered(window: &mut Window, tab: &str) -> Vec<&'static str> {
    open_menu(window, tab);
    let items = [
        "Split Right",
        "Split Down",
        "Move to Other Group",
        "Merge Groups",
        "Merge into Other Group",
        "Merge All Groups",
    ];
    let shown = items
        .into_iter()
        .filter(|item| window.query_by_label(item).is_some())
        .collect();
    window.key_press(egui::Key::Escape);
    window.run_steps(3);
    shown
}

/// The title of the chat in front.
fn front(window: &Window) -> String {
    let app = window.state();
    let key = app.current_chat_key().expect("a chat is in front");
    app.session_by_key(key).title.clone()
}

/// Every chat is still there, and none is archived.
#[track_caller]
fn assert_nothing_archived(window: &Window, chats: usize) {
    let workspace = &window.state().conv.workspaces[0];
    assert_eq!(workspace.sessions.len(), chats);
    assert_eq!(workspace.archived, Vec::<String>::new());
}

#[test]
fn a_tabs_menu_offers_what_makes_sense_with_that_many_groups() {
    let mut window = render(three_groups());
    let splits = ["Split Right", "Split Down"];
    assert_eq!(
        offered(&mut window, "Left"),
        [
            &splits[..],
            &[
                "Move to Other Group",
                "Merge into Other Group",
                "Merge All Groups"
            ]
        ]
        .concat()
    );

    pick(&mut window, "Below", "Move to Other Group");
    assert_eq!(groups(window.state()).len(), 2);
    assert_eq!(
        offered(&mut window, "Left"),
        [&splits[..], &["Move to Other Group", "Merge Groups"]].concat()
    );

    pick(&mut window, "Left", "Merge Groups");
    assert_eq!(groups(window.state()).len(), 1);
    assert_eq!(offered(&mut window, "Left"), splits);
    assert_nothing_archived(&window, 3);
}

#[test]
fn the_other_group_of_a_menu_is_the_one_focused_before_the_tabs_own() {
    for (before, item, expected) in [
        (
            0,
            "Move to Other Group",
            vec![vec!["Left", "More"], vec!["Right"], vec!["Below"]],
        ),
        (
            1,
            "Move to Other Group",
            vec![vec!["Left"], vec!["Right", "More"], vec!["Below"]],
        ),
        (
            0,
            "Merge into Other Group",
            vec![vec!["Left", "Below", "More"], vec!["Right"]],
        ),
        (
            1,
            "Merge into Other Group",
            vec![vec!["Left"], vec!["Right", "Below", "More"]],
        ),
    ] {
        let mut app = three_groups_and_a_spare_tab();
        app.select_session_in_workspace(0, 2);
        app.select_session_in_workspace(0, before);
        let mut window = render(app);

        pick(&mut window, "More", item);

        assert_eq!(groups(window.state()), expected, "{item}");
        // A move brings its tab along in front; a merge leaves the one the group showed.
        let shown = if item.starts_with("Move") {
            "More"
        } else {
            "Below"
        };
        assert_eq!(front(&window), shown, "{item}");
        assert_nothing_archived(&window, 4);
    }
}

#[test]
fn merging_all_groups_keeps_every_tab_in_reading_order_and_the_one_in_front() {
    for title in ["Left", "Right", "Below"] {
        let mut app = three_groups_and_a_spare_tab();
        app.select_session_in_workspace(0, 2);
        let mut window = render(app);

        pick(&mut window, title, "Merge All Groups");

        assert_eq!(groups(window.state()), [["Left", "Right", "Below", "More"]]);
        assert_eq!(front(&window), title);
        assert_nothing_archived(&window, 4);
    }
}

/// The palette's commands about the groups that `query` finds, by name.
fn palette(window: &mut Window, query: &str) -> Vec<String> {
    window.state_mut().open_file_picker_with(">");
    window.run_steps(3);
    search_chats(window, query);
    let mut rows = picker_rows(window);
    rows.sort();
    rows.retain(|row| row.starts_with("Chat: Split") || row.starts_with("Chat: Merge"));
    rows
}

/// Runs `command` from the palette.
fn run(window: &mut Window, command: &str) {
    assert!(!palette(window, command).is_empty(), "{command} is listed");
    choose_chat(window, command);
    window.run_steps(6);
}

#[test]
fn the_palette_splits_the_group_of_the_tab_in_front_or_says_why_not() {
    let (app, _, _) = one_group();
    let mut window = whole_window(app);
    let whole = group_rects(&window)[0];

    run(&mut window, "Chat: Split Down");
    assert_eq!(groups(window.state()), [["Right"], ["Left"]]);
    assert_eq!(group_rects(&window)[1].width(), whole.width());
    assert_eq!(front(&window), "Left");

    run(&mut window, "Chat: Split Right");
    assert_eq!(groups(window.state()), [["Right"], ["Left"]]);
    assert!(window.query_by_label_contains(ONLY_TAB).is_some());

    window.state_mut().merge_groups();
    window.run_steps(3);
    run(&mut window, "Chat: Split Right");
    assert_eq!(groups(window.state()), [["Right"], ["Left"]]);
    assert_eq!(group_rects(&window)[1].height(), whole.height());
}

#[test]
fn the_palette_offers_the_merges_that_make_sense_with_that_many_groups() {
    let mut app = three_groups_and_a_spare_tab();
    app.select_session_in_workspace(0, 1);
    app.select_session_in_workspace(0, 2);
    let mut window = whole_window(app);
    let merges = ["Chat: Merge All Groups", "Chat: Merge into Other Group"];
    assert_eq!(palette(&mut window, "merge"), merges);
    window.key_press(egui::Key::Escape);
    window.run_steps(3);

    run(&mut window, "Chat: Merge into Other Group");
    assert_eq!(
        groups(window.state()),
        [vec!["Left"], vec!["Right", "Below", "More"]]
    );
    assert_eq!(front(&window), "Below");
    assert_eq!(palette(&mut window, "merge"), ["Chat: Merge Groups"]);
    window.key_press(egui::Key::Escape);
    window.run_steps(3);

    run(&mut window, "Chat: Merge Groups");
    assert_eq!(groups(window.state()), [["Left", "Right", "Below", "More"]]);
    assert_eq!(front(&window), "Below");
    assert_eq!(palette(&mut window, "merge"), Vec::<String>::new());
    assert_nothing_archived(&window, 4);
}
