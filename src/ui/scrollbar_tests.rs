use eframe::egui::{Pos2, Vec2, Widget as _};
use egui_kittest::Harness;

use super::*;

const VIEW: Rect = Rect {
    min: Pos2::ZERO,
    max: Pos2::new(200.0, 100.0),
};
const CONTENT_H: f32 = 1000.0;

/// Runs `add` in a bare 200×100 area with the app's style, and keeps what it returns.
fn harness<'a, T: Default + 'a>(mut add: impl FnMut(&mut Ui, &mut T) + 'a) -> Harness<'a, T> {
    let mut styled = false;
    Harness::builder().with_size(VIEW.size()).build_ui_state(
        move |ui, state| {
            if !std::mem::replace(&mut styled, true) {
                crate::theme::setup_style(ui.ctx());
                return;
            }
            let mut ui = ui.new_child(UiBuilder::new().max_rect(VIEW));
            ui.set_clip_rect(VIEW);
            add(&mut ui, state);
        },
        T::default(),
    )
}

/// The same content behind a hand-drawn bar.
fn drawn(content: f32) -> Harness<'static, f32> {
    harness(move |ui, offset: &mut f32| {
        let bar = Bar {
            axis: Axis::Y,
            lane: VIEW.with_min_x(VIEW.right() - LANE),
            area: VIEW,
            content,
            viewport: VIEW.height(),
            offset: *offset,
        };
        if let Some(y) = bar
            .show(ui, Id::new("bar"))
            .or_else(|| bar.wheel_over(ui, bar.lane))
        {
            *offset = y;
        }
    })
}

/// The same content in egui's `ScrollArea`.
fn native() -> Harness<'static, f32> {
    harness(|ui, offset: &mut f32| {
        let output = ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| ui.allocate_space(vec2(10.0, CONTENT_H)));
        *offset = output.state.offset.y;
    })
}

fn press(harness: &mut Harness<'_, f32>, pos: Pos2, pressed: bool) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(2);
}

fn move_to(harness: &mut Harness<'_, f32>, pos: Pos2) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.run_steps(2);
}

#[test]
fn a_drawn_bar_scrolls_like_the_one_egui_draws() {
    let x = VIEW.right() - 3.0;
    // On the handle, which stays under the pointer, and beside it, where it comes to the pointer.
    for (from, to) in [(5.0, 45.0), (20.0, 21.0), (70.0, 70.0), (90.0, 30.0)] {
        let offsets = [drawn(CONTENT_H), native()].map(|mut harness| {
            harness.run_steps(3);
            move_to(&mut harness, pos2(x, from));
            press(&mut harness, pos2(x, from), true);
            let pressed = *harness.state();
            move_to(&mut harness, pos2(x, to));
            let dragged = *harness.state();
            press(&mut harness, pos2(x, to), false);
            (pressed, dragged, *harness.state())
        });
        let [(a, b, c), (d, e, f)] = offsets;
        assert!(
            (a - d).abs() < 0.5 && (b - e).abs() < 0.5 && (c - f).abs() < 0.5,
            "pressed at {from} and dragged to {to}: {offsets:?}"
        );
    }
}

#[test]
fn the_handle_does_not_jump_when_grabbed() {
    let mut harness = drawn(CONTENT_H);
    harness.run_steps(3);
    let x = VIEW.right() - 3.0;
    move_to(&mut harness, pos2(x, 20.0));
    press(&mut harness, pos2(x, 20.0), true);
    assert_eq!(*harness.state(), 0.0);
    // The handle is at its shortest, 24, so it travels 76 for the 900 there are to scroll.
    move_to(&mut harness, pos2(x, 39.0));
    assert!((*harness.state() - 900.0 * 19.0 / 76.0).abs() < 0.5);
}

#[test]
fn there_is_no_bar_when_nothing_scrolls() {
    let mut harness = drawn(VIEW.height());
    harness.run_steps(3);
    let at = pos2(VIEW.right() - 3.0, 80.0);
    move_to(&mut harness, at);
    press(&mut harness, at, true);
    assert_eq!(*harness.state(), 0.0);
    assert!(harness.ctx.read_response(Id::new("bar")).is_none());
}

#[test]
fn the_wheel_scrolls_over_the_lane() {
    let mut harness = drawn(CONTENT_H);
    harness.run_steps(3);
    move_to(&mut harness, pos2(VIEW.right() - 3.0, 50.0));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -40.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(20);
    assert!(*harness.state() > 30.0, "{}", harness.state());
}

#[test]
fn a_list_keeps_the_lane_free_even_when_it_is_short() {
    for rows in [1, 100] {
        let mut harness = harness(move |ui, width: &mut f32| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                *width = ui.available_width();
                for _ in 0..rows {
                    egui::Label::new("row").ui(ui);
                }
            });
        });
        harness.run_steps(3);
        assert_eq!(*harness.state(), VIEW.width() - LANE);
    }
}

#[test]
fn padding_beside_a_list_counts_towards_the_lane() {
    for (padding, lost) in [(0.0, 8.0), (4.0, 4.0), (8.0, 0.0), (16.0, 0.0)] {
        let mut harness = harness(move |ui, widths: &mut Vec2| {
            let mut ui =
                ui.new_child(UiBuilder::new().max_rect(VIEW.with_max_x(VIEW.right() - padding)));
            let output =
                ScrollArea::vertical()
                    .auto_shrink(false)
                    .show_in_padding(&mut ui, padding, |ui| ui.available_width());
            *widths = vec2(output.inner, ui.min_rect().width());
        });
        harness.run_steps(3);
        let width = VIEW.width() - padding;
        // The list's own room, and what it takes of the layout around it.
        assert_eq!(*harness.state(), vec2(width - lost, width), "{padding}");
    }
}

#[test]
fn an_area_that_scrolls_both_ways_has_a_lane_on_both_sides() {
    let mut harness = harness(|ui, state: &mut (Vec2, Vec2)| {
        let output = ScrollArea::both()
            .auto_shrink(false)
            .show_both_ways(ui, |ui, _| ui.allocate_space(vec2(2000.0, CONTENT_H)));
        *state = (output.inner_rect.size(), output.state.offset);
    });
    harness.run_steps(3);
    assert_eq!(harness.state().0, VIEW.size() - vec2(LANE, LANE));
    let at = pos2(150.0, VIEW.bottom() - 3.0);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerMoved(at));
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(2);
    }
    let offset = harness.state().1;
    assert!(offset.x > 1000.0 && offset.y == 0.0, "{offset:?}");
}
