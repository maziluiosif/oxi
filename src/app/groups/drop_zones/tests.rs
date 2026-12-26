//! Which zone of a group a dragged tab is over, in groups of any size.

use eframe::egui::{Pos2, Rect, pos2, vec2};

use super::{Zone, zone};
use crate::app::layout::Side;

/// A group drawn at (240, 100), its content this large: from (240, 138), below its strip.
fn group(width: f32, height: f32) -> Rect {
    Rect::from_min_size(pos2(240.0, 100.0), vec2(width, height + 38.0))
}

/// The zone at `x`, `y` of that group's content, for a tab of another group that the layout lets
/// split it on any side.
fn over(group: Rect, x: f32, y: f32) -> Option<Zone> {
    zone(group, at(x, y), false, |_| true)
}

fn at(x: f32, y: f32) -> Pos2 {
    pos2(240.0 + x, 138.0 + y)
}

#[test]
fn the_outer_fifths_of_a_groups_content_split_it_and_the_rest_is_its_middle() {
    let group = group(1000.0, 500.0);
    let edge = |side| Some(Zone::Edge(side));
    for (x, y, expected) in [
        (2.0, 250.0, edge(Side::Left)),
        (199.0, 250.0, edge(Side::Left)),
        (201.0, 250.0, Some(Zone::Middle)),
        (799.0, 250.0, Some(Zone::Middle)),
        (801.0, 250.0, edge(Side::Right)),
        (998.0, 250.0, edge(Side::Right)),
        (500.0, 1.0, edge(Side::Top)),
        (500.0, 99.0, edge(Side::Top)),
        (500.0, 101.0, Some(Zone::Middle)),
        (500.0, 399.0, Some(Zone::Middle)),
        (500.0, 401.0, edge(Side::Bottom)),
        (500.0, 499.0, edge(Side::Bottom)),
        // Left and right win in the corners.
        (199.0, 1.0, edge(Side::Left)),
        (1.0, 499.0, edge(Side::Left)),
        (801.0, 1.0, edge(Side::Right)),
        (999.0, 499.0, edge(Side::Right)),
    ] {
        assert_eq!(over(group, x, y), expected, "at {x}, {y}");
    }
}

#[test]
fn the_strip_and_anything_outside_the_group_are_in_no_zone() {
    let group = group(1000.0, 500.0);
    for (x, y) in [
        (500.0, -1.0),
        // The strip takes this one, too.
        (500.0, 0.0),
        (500.0, -38.0),
        (10.0, -20.0),
        (-1.0, 250.0),
        (1001.0, 250.0),
        (500.0, 501.0),
    ] {
        assert_eq!(over(group, x, y), None, "at {x}, {y}");
    }
    // A group that is only a strip has no content.
    let low = Rect::from_min_size(group.min, vec2(1000.0, 30.0));
    assert_eq!(over(low, 500.0, -20.0), None);
    assert_eq!(over(low, 500.0, 0.0), None);
}

#[test]
fn an_edge_without_room_for_two_groups_is_part_of_the_middle() {
    // Each half needs 300 x 200, its strip included, and there is a line between them.
    let sides = [
        (Side::Left, 1.0, 250.0),
        (Side::Right, 598.0, 250.0),
        (Side::Top, 300.0, 1.0),
        (Side::Bottom, 300.0, 361.0),
    ];
    for (width, height, across, down) in [
        (601.0, 363.0, true, true),
        (600.0, 363.0, false, true),
        (601.0, 362.0, true, false),
        (600.0, 362.0, false, false),
    ] {
        for (side, x, y) in sides {
            let fits = match side {
                Side::Left | Side::Right => across,
                Side::Top | Side::Bottom => down,
            };
            let expected = if fits { Zone::Edge(side) } else { Zone::Middle };
            assert_eq!(
                over(group(width, height), x, y),
                Some(expected),
                "{side:?} of {width} x {height}"
            );
        }
    }
}

#[test]
fn an_edge_the_layout_does_not_let_the_tab_split_is_part_of_the_middle() {
    // As for the only tab of the group on the left: it is there already.
    let facing = |side| side != Side::Left;
    let group = group(1000.0, 500.0);
    let over = |x, y| zone(group, at(x, y), false, facing);
    assert_eq!(over(10.0, 250.0), Some(Zone::Middle));
    assert_eq!(over(10.0, 10.0), Some(Zone::Middle), "a corner, too");
    assert_eq!(over(500.0, 10.0), Some(Zone::Edge(Side::Top)));
    assert_eq!(over(990.0, 250.0), Some(Zone::Edge(Side::Right)));
}

#[test]
fn a_tab_can_split_its_own_group_but_not_from_its_middle_nor_just_below_its_strip() {
    let large = group(1000.0, 500.0);
    let over = |x, y| zone(large, at(x, y), true, |_| true);
    assert_eq!(over(500.0, 250.0), None);
    assert_eq!(over(10.0, 250.0), Some(Zone::Edge(Side::Left)));
    assert_eq!(over(500.0, 490.0), Some(Zone::Edge(Side::Bottom)));
    for (y, top, left) in [
        (1.0, None, None),
        (17.0, None, None),
        (
            19.0,
            Some(Zone::Edge(Side::Top)),
            Some(Zone::Edge(Side::Left)),
        ),
    ] {
        assert_eq!(over(500.0, y), top, "{y} below the strip");
        assert_eq!(over(10.0, y), left, "{y} below the strip");
    }
    // Its only tab can't, wherever it is.
    for (x, y) in [(10.0, 250.0), (990.0, 250.0), (500.0, 50.0), (500.0, 490.0)] {
        assert_eq!(zone(large, at(x, y), true, |_| false), None, "at {x}, {y}");
    }
    // An edge without room is part of the middle, which does nothing here.
    assert_eq!(
        zone(group(590.0, 500.0), at(10.0, 250.0), true, |_| true),
        None
    );
}
