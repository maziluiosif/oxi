//! Where the groups are drawn, in centres of any size.

use eframe::egui::{Rect, pos2, vec2};

use super::{Arrangement, arrange, half, halves_fit};
use crate::app::layout::{GroupId, Side, SplitDir, SplitNode};

fn leaf(n: u32) -> SplitNode {
    SplitNode::Leaf(GroupId::for_test(n))
}

fn split(dir: SplitDir, ratio: f32, a: SplitNode, b: SplitNode) -> SplitNode {
    let (a, b) = (Box::new(a), Box::new(b));
    SplitNode::Split { dir, ratio, a, b }
}

/// `a` left of `b`.
fn row(ratio: f32, a: SplitNode, b: SplitNode) -> SplitNode {
    split(SplitDir::SideBySide, ratio, a, b)
}

/// `a` above `b`.
fn column(ratio: f32, a: SplitNode, b: SplitNode) -> SplitNode {
    split(SplitDir::TopBottom, ratio, a, b)
}

/// A centre beside a sidebar.
fn centre(width: f32, height: f32) -> Rect {
    Rect::from_min_size(pos2(240.0, 0.0), vec2(width, height))
}

fn widths(arrangement: &Arrangement) -> Vec<f32> {
    let groups = arrangement.groups.iter();
    groups.map(|(_, rect)| rect.width()).collect()
}

fn heights(arrangement: &Arrangement) -> Vec<f32> {
    let groups = arrangement.groups.iter();
    groups.map(|(_, rect)| rect.height()).collect()
}

/// Trees of several shapes: a grid, a row and a column of four, and mixed ones with uneven shares.
fn trees() -> Vec<SplitNode> {
    vec![
        leaf(0),
        row(0.3, leaf(0), leaf(1)),
        column(0.9, leaf(0), leaf(1)),
        row(
            0.5,
            column(0.5, leaf(0), leaf(1)),
            column(0.3, leaf(2), leaf(3)),
        ),
        row(0.5, leaf(0), row(0.5, leaf(1), row(0.5, leaf(2), leaf(3)))),
        column(
            0.2,
            leaf(0),
            column(0.5, leaf(1), column(0.95, leaf(2), leaf(3))),
        ),
        column(
            0.7,
            row(0.05, leaf(0), column(0.6, leaf(1), leaf(2))),
            row(0.8, leaf(3), leaf(4)),
        ),
    ]
}

#[test]
fn groups_and_dividers_fill_the_centre_on_whole_points_without_overlapping() {
    for tree in trees() {
        for (width, height) in [
            (1500.0, 900.0),
            (903.0, 501.0),
            (601.0, 401.0),
            (200.0, 200.0),
        ] {
            let area = centre(width, height);
            let drawn = arrange(&tree, area);
            let mut rects: Vec<Rect> = drawn.groups.iter().map(|(_, rect)| *rect).collect();
            rects.extend(drawn.dividers.iter().map(|divider| divider.line));
            let mut covered = 0.0;
            for (i, rect) in rects.iter().enumerate() {
                assert!(rect.width() > 0.0 && rect.height() > 0.0, "{rect:?}");
                assert!(area.contains_rect(*rect), "{rect:?} in {area:?}");
                for side in [rect.min.x, rect.min.y, rect.max.x, rect.max.y] {
                    assert_eq!(side, side.round(), "{rect:?}");
                }
                for other in &rects[i + 1..] {
                    let shared = rect.intersect(*other);
                    assert!(
                        shared.width() <= 0.0 || shared.height() <= 0.0,
                        "{rect:?} over {other:?}"
                    );
                }
                covered += rect.area();
            }
            assert_eq!(covered, area.area(), "{tree:?} in {width} x {height}");
        }
    }
}

#[test]
fn a_split_gives_each_side_its_share() {
    let tree = column(0.25, row(0.7, leaf(0), leaf(1)), leaf(2));
    let drawn = arrange(&tree, centre(1001.0, 1001.0));

    assert_eq!(widths(&drawn), [700.0, 300.0, 1001.0]);
    assert_eq!(heights(&drawn), [250.0, 250.0, 750.0]);
    assert_eq!(
        drawn
            .dividers
            .iter()
            .map(|d| d.line.size())
            .collect::<Vec<_>>(),
        [vec2(1.0, 250.0), vec2(1001.0, 1.0)]
    );
}

#[test]
fn no_group_gets_less_than_its_minimum_while_there_is_room() {
    for ratio in [0.05, 0.2, 0.8, 0.95, f32::NAN] {
        let two = arrange(&row(ratio, leaf(0), leaf(1)), centre(1000.0, 500.0));
        let two = widths(&two);
        assert!(two.iter().all(|w| *w >= 300.0), "{two:?} for {ratio}");
    }
    for tree in trees() {
        let drawn = arrange(&tree, centre(1204.0, 804.0));
        for (group, rect) in &drawn.groups {
            let size = rect.size();
            assert!(size.x >= 300.0 && size.y >= 200.0, "{group:?}: {size:?}");
        }
    }
    // Three in the least room there is for them.
    let three = row(0.8, leaf(0), row(0.5, leaf(1), leaf(2)));
    assert_eq!(
        widths(&arrange(&three, centre(902.0, 500.0))),
        [300.0, 300.0, 300.0]
    );
}

#[test]
fn in_a_centre_too_small_for_the_minimums_all_shrink_alike() {
    let three = row(0.8, leaf(0), row(0.5, leaf(1), leaf(2)));
    assert_eq!(
        widths(&arrange(&three, centre(602.0, 500.0))),
        [200.0, 200.0, 200.0]
    );
    let stacked = column(0.2, leaf(0), leaf(1));
    assert_eq!(
        heights(&arrange(&stacked, centre(800.0, 201.0))),
        [100.0, 100.0]
    );
    // Only along the side that is too small.
    let below = column(0.75, row(0.9, leaf(0), leaf(1)), leaf(2));
    let drawn = arrange(&below, centre(401.0, 1001.0));
    assert_eq!(widths(&drawn), [200.0, 200.0, 401.0]);
    assert_eq!(heights(&drawn), [750.0, 750.0, 250.0]);
}

/// The groups' sizes along `dir` after the outermost divider of `tree` is dragged to `to` points
/// from the centre's start. None when it doesn't move.
fn after_drag(tree: &SplitNode, area: Rect, to: f32) -> Option<Arrangement> {
    let drawn = arrange(tree, area);
    let divider = drawn.dividers.last().expect("a split");
    let ratio = divider.ratio_at(area.min + vec2(to, to))?;
    let SplitNode::Split { dir, a, b, .. } = tree.clone() else {
        unreachable!()
    };
    Some(arrange(&split(dir, ratio, *a, *b), area))
}

#[test]
fn a_divider_follows_the_pointer_until_a_group_would_get_too_small() {
    let area = centre(1001.0, 601.0);
    let two = row(0.5, leaf(0), leaf(1));
    let drag = |to| after_drag(&two, area, to).map(|drawn| widths(&drawn));
    assert_eq!(drag(620.0), Some(vec![620.0, 380.0]));
    assert_eq!(drag(420.4), Some(vec![420.0, 580.0]));
    assert_eq!(drag(10.0), Some(vec![300.0, 700.0]));
    assert_eq!(drag(-500.0), Some(vec![300.0, 700.0]));
    assert_eq!(drag(990.0), Some(vec![700.0, 300.0]));
    assert_eq!(drag(500.0), None, "already there");

    let stacked = column(0.5, leaf(0), leaf(1));
    let drag = |to| after_drag(&stacked, area, to).map(|drawn| heights(&drawn));
    assert_eq!(drag(350.0), Some(vec![350.0, 250.0]));
    assert_eq!(drag(10.0), Some(vec![200.0, 400.0]));
    assert_eq!(drag(590.0), Some(vec![400.0, 200.0]));
}

#[test]
fn groups_beside_a_divider_keep_their_shares_and_the_smallest_stops_it() {
    // The first of the left side's three quarters and one quarter is the smallest.
    let tree = row(0.75, row(0.25, leaf(0), leaf(1)), leaf(2));
    let area = centre(2002.0, 601.0);
    assert_eq!(widths(&arrange(&tree, area)), [375.0, 1125.0, 500.0]);
    let drag = |to| after_drag(&tree, area, to).map(|drawn| widths(&drawn));
    assert_eq!(drag(1401.0), Some(vec![350.0, 1050.0, 600.0]));
    assert_eq!(drag(900.0), Some(vec![300.0, 900.0, 800.0]));
    assert_eq!(drag(1990.0), Some(vec![425.0, 1275.0, 300.0]));

    // Groups above each other are each as wide as their side.
    let tree = row(0.5, column(0.1, leaf(0), leaf(1)), leaf(2));
    let drag = |to| after_drag(&tree, area, to).map(|drawn| widths(&drawn));
    assert_eq!(drag(100.0), Some(vec![300.0, 300.0, 1701.0]));
}

#[test]
fn a_drag_never_shrinks_a_group_that_is_too_small_already() {
    // Every group is narrower than its minimum: neither side has anything to give.
    let four = row(0.5, row(0.5, leaf(0), leaf(1)), row(0.5, leaf(2), leaf(3)));
    for to in [0.0, 150.0, 400.0, 799.0] {
        assert!(after_drag(&four, centre(800.0, 600.0), to).is_none());
    }
    // The first is held at its minimum, above its share. Its side can grow but not shrink.
    let tree = row(0.5, row(0.1, leaf(0), leaf(1)), leaf(2));
    let area = centre(1401.0, 600.0);
    assert_eq!(widths(&arrange(&tree, area)), [300.0, 399.0, 700.0]);
    let drag = |to| after_drag(&tree, area, to).map(|drawn| widths(&drawn));
    assert_eq!(drag(650.0), None);
    assert_eq!(drag(800.0), Some(vec![300.0, 499.0, 600.0]));

    // Too narrow for the top two, but not too low: their divider is stuck, the one below isn't.
    let tree = column(0.5, row(0.5, leaf(0), leaf(1)), leaf(2));
    let area = centre(401.0, 1001.0);
    let drawn = arrange(&tree, area);
    assert!(drawn.dividers[0].ratio_at(pos2(500.0, 100.0)).is_none());
    let lower = after_drag(&tree, area, 700.0).unwrap();
    assert_eq!(heights(&lower), [700.0, 700.0, 300.0]);
}

#[test]
fn a_new_group_gets_the_half_of_the_group_it_splits() {
    let group = Rect::from_min_size(pos2(240.0, 38.0), vec2(801.0, 601.0));
    let sizes = [
        (Side::Left, pos2(240.0, 38.0), vec2(400.0, 601.0)),
        (Side::Right, pos2(641.0, 38.0), vec2(400.0, 601.0)),
        (Side::Top, pos2(240.0, 38.0), vec2(801.0, 300.0)),
        (Side::Bottom, pos2(240.0, 339.0), vec2(801.0, 300.0)),
    ];
    for (side, min, size) in sizes {
        assert_eq!(
            half(group, side),
            Rect::from_min_size(min, size),
            "{side:?}"
        );
    }
    // The same as where the split draws it.
    let drawn = arrange(&column(0.5, leaf(0), leaf(1)), group);
    assert_eq!(drawn.groups[1].1, half(group, Side::Bottom));
}

#[test]
fn a_group_can_be_split_where_both_halves_have_the_minimum() {
    let fit = |width, height| {
        let group = centre(width, height);
        let across = halves_fit(group, Side::Left);
        assert_eq!(across, halves_fit(group, Side::Right));
        let down = halves_fit(group, Side::Top);
        assert_eq!(down, halves_fit(group, Side::Bottom));
        (across, down)
    };
    assert_eq!(fit(601.0, 401.0), (true, true));
    assert_eq!(fit(600.0, 401.0), (false, true));
    assert_eq!(fit(601.0, 400.0), (true, false));
    // Halves keep the group's other side, so that has to be enough too.
    assert_eq!(fit(2000.0, 199.0), (false, false));
    assert_eq!(fit(299.0, 2000.0), (false, false));
}

/// The groups that touch group `n` on `side`, by number.
fn touching(tree: &SplitNode, area: Rect, n: u32, side: Side) -> Vec<u32> {
    let touching = arrange(tree, area).touching(GroupId::for_test(n), side);
    let number = |group| (0..9).find(|n| GroupId::for_test(*n) == group).unwrap();
    touching.into_iter().map(number).collect()
}

#[test]
fn a_group_touches_the_groups_across_the_dividers_around_it() {
    let (left, right, top, bottom) = (Side::Left, Side::Right, Side::Top, Side::Bottom);
    // Two columns: 0 above 1, and 2 above 3 with the divider lower down.
    let tree = row(
        0.5,
        column(0.3, leaf(0), leaf(1)),
        column(0.7, leaf(2), leaf(3)),
    );
    let area = centre(1200.0, 1001.0);
    for (group, side, expected) in [
        (0, right, vec![2]),
        (1, right, vec![2, 3]),
        (2, left, vec![0, 1]),
        (3, left, vec![1]),
        (0, bottom, vec![1]),
        (1, top, vec![0]),
        (2, bottom, vec![3]),
        (3, top, vec![2]),
    ] {
        assert_eq!(
            touching(&tree, area, group, side),
            expected,
            "{group} {side:?}"
        );
    }
    for (group, sides) in [
        (0, [left, top]),
        (1, [left, bottom]),
        (2, [right, top]),
        (3, [right, bottom]),
    ] {
        for side in sides {
            let at_the_edge = touching(&tree, area, group, side);
            assert!(at_the_edge.is_empty(), "{group} {side:?}");
        }
    }
}

#[test]
fn a_group_behind_another_or_across_a_corner_is_not_touched() {
    let three = row(0.4, leaf(0), row(0.5, leaf(1), leaf(2)));
    assert_eq!(touching(&three, centre(1200.0, 500.0), 0, Side::Right), [1]);
    assert_eq!(touching(&three, centre(1200.0, 500.0), 2, Side::Left), [1]);

    // A grid whose four groups meet in one point.
    let grid = row(
        0.5,
        column(0.5, leaf(0), leaf(1)),
        column(0.5, leaf(2), leaf(3)),
    );
    for (width, height) in [(1200.0, 900.0), (200.0, 200.0)] {
        let area = centre(width, height);
        assert_eq!(touching(&grid, area, 0, Side::Right), [2]);
        assert_eq!(touching(&grid, area, 3, Side::Left), [1]);
    }
}
