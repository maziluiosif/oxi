//! Dragging a tab over the groups, in the window: what lights up, and what a drop there does.

use eframe::egui::{self, Rect, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::pane_tests::{app, chat, group_rects, groups, one_group, render, two_by_two};
use crate::app::OxiApp;
use crate::app::layout::{Command, Side};
use crate::ui::window_chrome::TITLEBAR_H;

type Window = Harness<'static, OxiApp>;

/// Drags the tab labelled `tab` over `onto` and holds it there.
fn hold(window: &mut Window, tab: &str, onto: egui::Pos2) {
    let from = window.get_by_label(tab).rect().center();
    hold_from(window, from, onto);
}

/// Drags the tab at `from` over `onto` and holds it there.
pub(super) fn hold_from(window: &mut Window, from: egui::Pos2, onto: egui::Pos2) {
    window.hover_at(from);
    window.run_steps(1);
    window.drag_at(from);
    window.run_steps(1);
    // Not in one leap: what is under the tab could notice it moving.
    window.hover_at(onto - vec2(0.0, 5.0));
    window.run_steps(1);
    window.hover_at(onto);
    window.run_steps(2);
}

/// Drops what is held at `at`.
pub(super) fn let_go(window: &mut Window, at: egui::Pos2) {
    window.drop_at(at);
    window.run_steps(4);
}

/// The area lit up as where the held tab goes, if any.
fn lit(window: &Window) -> Option<Rect> {
    let fill = crate::theme::c_accent().gamma_multiply(0.12);
    let shapes = window.output().shapes.iter();
    let lit: Vec<Rect> = shapes
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(shape) if shape.fill == fill => Some(shape.rect),
            _ => None,
        })
        .collect();
    assert!(lit.len() < 2, "{lit:?}");
    lit.first().copied()
}

/// A group drawn at `rect` without its strip.
fn content(rect: Rect) -> Rect {
    rect.with_min_y(rect.top() + TITLEBAR_H)
}

/// The point this far (0 to 1) across and down the content of the group drawn at `rect`.
fn within(rect: Rect, x: f32, y: f32) -> egui::Pos2 {
    content(rect).lerp_inside(vec2(x, y))
}

/// The middle of the zone at `side` of the group drawn at `rect`.
fn edge(rect: Rect, side: Side) -> egui::Pos2 {
    let at: Vec2 = match side {
        Side::Left => vec2(0.1, 0.5),
        Side::Right => vec2(0.9, 0.5),
        Side::Top => vec2(0.5, 0.1),
        Side::Bottom => vec2(0.5, 0.9),
    };
    within(rect, at.x, at.y)
}

/// Adds a chat named `name` behind the tabs of the group of chat `beside`, which stays in front.
fn add_behind(app: &mut OxiApp, name: &str, beside: usize) {
    let current = app.conv.workspaces[0].active;
    let group = app.chat_group(0, beside).expect("a tab");
    let front = app.group_front(group).expect("a tab").0;
    let root = app.conv.workspaces[0].root_path.clone();
    let chats = &mut app.conv.workspaces[0].sessions;
    chats.push(chat(&root, name, name));
    let si = chats.len() - 1;
    app.layout_chats_changed(0);
    let tab = app.chat_tab_of(0, si).expect("a tab for the chat");
    let index = usize::MAX;
    app.apply_layout(0, Command::Move { tab, group, index });
    app.show_tab(front);
    app.select_session_in_workspace(0, current);
}

/// The chat in front of the focused group, which is the current one.
fn front(window: &Window) -> String {
    let app = window.state();
    let layout = app.active_layout().unwrap();
    let front = app.group_front(layout.active_group()).unwrap().0;
    let current = app.current_chat_key().expect("a chat").session_idx;
    assert_eq!(app.chat_tab_of(0, current), Some(front));
    app.conv.workspaces[0].sessions[current].title.clone()
}

const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

#[test]
fn a_tab_dropped_on_an_edge_of_its_own_group_gets_the_half_that_lit_up() {
    for side in SIDES {
        let mut window = render(one_group().0);
        let whole = group_rects(&window)[0];
        let onto = edge(whole, side);

        hold(&mut window, "Right", onto);
        let shown = lit(&window).expect("lit up");
        assert_eq!(groups(window.state()), [["Left", "Right"]], "not yet");
        let_go(&mut window, onto);

        let (at, order) = if side.is_first() {
            (0, [["Right"], ["Left"]])
        } else {
            (1, [["Left"], ["Right"]])
        };
        assert_eq!(groups(window.state()), order, "{side:?}");
        assert_eq!(group_rects(&window)[at], shown, "{side:?}");
        assert_eq!(lit(&window), None, "nothing is held any more");
    }
}

/// [`two_by_two`] with a fifth chat, "Spare" (about epsilon), behind Left. Large enough for each
/// quarter to be split either way.
fn quarters() -> Window {
    let mut app = two_by_two();
    add_behind(&mut app, "Spare", 0);
    let mut window = render(app);
    window.set_size(vec2(1600.0, 1000.0));
    window.run_steps(4);
    window
}

#[test]
fn a_tab_of_another_group_splits_the_group_whose_edge_it_is_dropped_on_and_no_other() {
    for side in SIDES {
        let mut window = quarters();
        let before = group_rects(&window);
        let [left, under_left, right, under_right] = before[..] else {
            panic!("{before:?}")
        };
        let onto = edge(under_right, side);

        hold(&mut window, "Spare", onto);
        let shown = lit(&window).expect("lit up");
        let_go(&mut window, onto);

        let [new, old] = if side.is_first() { [3, 4] } else { [4, 3] };
        let after = groups(window.state());
        assert_eq!(after.len(), 5, "{side:?}");
        assert_eq!(after[..3], [["Left"], ["Under Left"], ["Right"]]);
        assert_eq!(after[new], ["Spare"], "{side:?}");
        assert_eq!(after[old], ["Under Right"], "{side:?}");
        let rects = group_rects(&window);
        assert_eq!(rects[..3], [left, under_left, right], "{side:?}");
        assert_eq!(rects[new], shown, "{side:?}");
        assert_eq!(rects[new].union(rects[old]), under_right, "{side:?}");
        assert_eq!(front(&window), "Spare");
    }
}

#[test]
fn a_tab_dropped_on_the_middle_of_another_group_moves_there() {
    let mut window = quarters();
    let onto = within(group_rects(&window)[3], 0.5, 0.5);

    hold(&mut window, "Left", onto);
    assert_eq!(lit(&window), Some(content(group_rects(&window)[3])));
    let_go(&mut window, onto);

    let after = groups(window.state());
    assert_eq!(after[..3], [["Spare"], ["Under Left"], ["Right"]]);
    assert_eq!(after[3], ["Under Right", "Left"]);
    assert_eq!(front(&window), "Left");
}

#[test]
fn a_groups_only_tab_splits_another_group_but_not_its_own() {
    // Left beside Right: nothing of its own group takes it.
    let mut window = render(app().0);
    let [left, right] = group_rects(&window)[..] else {
        panic!("two groups")
    };
    for side in SIDES {
        hold(&mut window, "Left", edge(left, side));
        assert_eq!(lit(&window), None, "{side:?}");
        let_go(&mut window, edge(left, side));
        assert_eq!(groups(window.state()), [["Left"], ["Right"]], "{side:?}");
    }

    // On the edge of Right that faces it, it is there already: that is part of the middle.
    let facing = edge(right, Side::Left);
    hold(&mut window, "Left", facing);
    assert_eq!(lit(&window), Some(content(right)));

    // On the other side of Right, they swap.
    let far = edge(right, Side::Right);
    window.hover_at(far);
    window.run_steps(2);
    let shown = lit(&window).expect("lit up");
    assert_eq!(shown.right(), right.right());
    assert_eq!(shown.width(), (right.width() / 2.0).floor());
    let_go(&mut window, far);
    assert_eq!(groups(window.state()), [["Right"], ["Left"]]);
    assert_eq!(front(&window), "Left");

    // And back again, onto the middle's side.
    let [right, left] = group_rects(&window)[..] else {
        panic!("two groups")
    };
    let facing = edge(right, Side::Right);
    assert!(left.left() > right.right());
    hold(&mut window, "Left", facing);
    assert_eq!(lit(&window), Some(content(right)));
    let_go(&mut window, facing);
    assert_eq!(groups(window.state()), [["Right", "Left"]]);
}

#[test]
fn an_edge_without_room_for_two_groups_acts_as_the_middle() {
    // The harness leaves 8 points on either side of the centre: two groups need 601.
    for (width, splits) in [(616.0, false), (617.0, true)] {
        let mut window = render(one_group().0);
        window.set_size(vec2(width, 720.0));
        window.run_steps(4);
        let onto = edge(group_rects(&window)[0], Side::Right);
        hold(&mut window, "Right", onto);
        assert_eq!(lit(&window).is_some(), splits, "at {width}");
        let_go(&mut window, onto);
        assert_eq!(groups(window.state()).len() == 2, splits, "at {width}");
    }

    // Over another group, the middle takes it.
    let mut window = quarters();
    window.set_size(vec2(1000.0, 1000.0));
    window.run_steps(4);
    let right = group_rects(&window)[2];
    let onto = edge(right, Side::Left);
    hold(&mut window, "Spare", onto);
    assert_eq!(lit(&window), Some(content(right)));
    let_go(&mut window, onto);
    assert_eq!(groups(window.state())[2], ["Right", "Spare"]);
}

#[test]
fn esc_or_a_drop_outside_every_zone_changes_nothing() {
    let mut window = quarters();
    let before = groups(window.state());
    let rects = group_rects(&window);
    let zone = edge(rects[3], Side::Right);

    hold(&mut window, "Spare", zone);
    assert!(lit(&window).is_some());
    window.key_press(egui::Key::Escape);
    window.run_steps(2);
    assert_eq!(lit(&window), None, "Esc ends the drag");
    // Still pressed, over other zones too.
    window.hover_at(edge(rects[2], Side::Top));
    window.run_steps(2);
    assert_eq!(lit(&window), None);
    let_go(&mut window, zone);
    assert_eq!(groups(window.state()), before);

    let outside = [
        // Beside the centre.
        egui::pos2(rects[0].left() - 4.0, 500.0),
        // Its own strip, where it is the last tab already.
        egui::pos2(rects[0].right() - 60.0, rects[0].top() + 19.0),
        // Just below that.
        content(rects[0]).center_top() + vec2(0.0, 9.0),
        // The middle of its own group.
        content(rects[0]).center(),
    ];
    for onto in outside {
        hold(&mut window, "Spare", onto);
        assert_eq!(lit(&window), None, "at {onto:?}");
        let_go(&mut window, onto);
        assert_eq!(groups(window.state()), before, "at {onto:?}");
        assert_eq!(group_rects(&window), rects, "at {onto:?}");
    }
}

#[test]
fn tabs_are_ordered_in_lower_strips_and_moved_between_them() {
    let mut app = two_by_two();
    add_behind(&mut app, "Spare", 2);
    let mut window = render(app);
    window.set_size(vec2(1600.0, 1000.0));
    window.run_steps(4);
    let lower = |window: &Window| groups(window.state())[1].clone();
    let tab = |window: &Window, name: &str| window.get_by_label(name).rect();
    assert_eq!(lower(&window), ["Under Left", "Spare"]);

    // On the first half of a tab of the same strip.
    let onto = tab(&window, "Under Left").left_center() + vec2(3.0, 0.0);
    hold(&mut window, "Spare", onto);
    assert_eq!(lit(&window), None, "a strip lights nothing up");
    let_go(&mut window, onto);
    assert_eq!(lower(&window), ["Spare", "Under Left"]);

    // After the last tab, in the empty part of the strip.
    let strip = group_rects(&window)[1];
    let onto = egui::pos2(strip.right() - 60.0, strip.top() + 19.0);
    hold(&mut window, "Spare", onto);
    let_go(&mut window, onto);
    assert_eq!(lower(&window), ["Under Left", "Spare"]);

    // To the other lower strip, before its tab, and to an upper one, after its last tab.
    let onto = tab(&window, "Under Right").left_center() + vec2(3.0, 0.0);
    hold(&mut window, "Spare", onto);
    let_go(&mut window, onto);
    assert_eq!(lower(&window), ["Under Left"]);
    assert_eq!(groups(window.state())[3], ["Spare", "Under Right"]);
    assert_eq!(front(&window), "Spare");
    let strip = group_rects(&window)[2];
    let onto = egui::pos2(strip.right() - 60.0, strip.top() + 19.0);
    hold(&mut window, "Spare", onto);
    let_go(&mut window, onto);
    assert_eq!(groups(window.state())[2], ["Right", "Spare"]);
    assert_eq!(groups(window.state())[3], ["Under Right"]);
    assert_eq!(front(&window), "Spare");
}
