//! Where the centre's groups and the dividers between them are: the layout's split tree, placed.
//!
//! - Every group is drawn, on whole points, and the dividers fill the gaps between them.
//! - A split's sides get their shares, but no group gets less than [`PANE_MIN`] while there is
//!   room for all. Where there isn't, every group shrinks from that minimum by the same factor.
//!   Neither is stored: the layout's shares come back with the space.
//! - A divider goes as far as every group on the side it shrinks keeps its minimum, with the
//!   groups in it keeping their shares. A group that has less already never gets smaller.

use eframe::egui::{Pos2, Rect, Vec2};

use super::super::layout::{GroupId, Side, SplitDir, SplitId, SplitNode};

/// The smallest a group gets by dragging a divider or by a split the user places.
pub(crate) const PANE_MIN: Vec2 = Vec2::new(300.0, 200.0);

/// The gap between two sides of a split: the divider's line, with no margin beside it.
const GAP: f32 = 1.0;
/// How far a divider can be grabbed over the group before it and the one after it. Less over the
/// first, where the group's scroll bar is.
const GRAB: [f32; 2] = [2.0, 6.0];

/// The groups and dividers of a layout, placed.
#[derive(Default)]
pub(crate) struct Arrangement {
    /// Each group's rect, its tab strip included, in reading order.
    pub(crate) groups: Vec<(GroupId, Rect)>,
    /// A split's divider comes after those inside its sides.
    pub(crate) dividers: Vec<Divider>,
}

/// The divider between the two sides of a split.
pub(crate) struct Divider {
    pub(crate) split: SplitId,
    pub(crate) dir: SplitDir,
    /// The gap it fills.
    pub(crate) line: Rect,
    /// What the split divides.
    area: Rect,
    /// How far it can go back and forward.
    room: [f32; 2],
}

impl Divider {
    /// Where it can be grabbed, over the groups beside it too.
    pub(crate) fn grab(&self) -> Rect {
        let axis = axis(self.dir);
        let mut grab = self.line;
        grab.min[axis] -= GRAB[0];
        grab.max[axis] += GRAB[1];
        grab
    }

    /// The ratio that puts it under `pointer`, or as near as it can go. None when it is there.
    pub(crate) fn ratio_at(&self, pointer: Pos2) -> Option<f32> {
        let axis = axis(self.dir);
        let (start, at) = (self.area.min[axis], self.line.min[axis]);
        let to = pointer[axis].round();
        let to = to.max(at - self.room[0]).min(at + self.room[1]);
        let usable = self.area.size()[axis] - GAP;
        (to != at).then(|| (to - start) / usable)
    }
}

/// The coordinate `dir`'s splits divide: 0 is x, 1 is y.
fn axis(dir: SplitDir) -> usize {
    match dir {
        SplitDir::SideBySide => 0,
        SplitDir::TopBottom => 1,
    }
}

/// Places `tree` in `area`.
pub(crate) fn arrange(tree: &SplitNode, area: Rect) -> Arrangement {
    let mut arrangement = Arrangement::default();
    arrangement.place(tree, area);
    arrangement
}

impl Arrangement {
    /// The groups next to `group` on `side`, with only a divider in between, in reading order.
    pub(crate) fn touching(&self, group: GroupId, side: Side) -> Vec<GroupId> {
        let mut groups = self.groups.iter();
        let Some((_, from)) = groups.find(|(g, _)| *g == group) else {
            return Vec::new();
        };
        let along = axis(side.dir());
        let across = 1 - along;
        let touches = |rect: &Rect| {
            let (first, second) = if side.is_first() {
                (rect, from)
            } else {
                (from, rect)
            };
            let gap = second.min[along] - first.max[along];
            (0.0..=GAP).contains(&gap)
                && first.min[across] < second.max[across]
                && second.min[across] < first.max[across]
        };
        let others = self.groups.iter().filter(|(g, _)| *g != group);
        others
            .filter_map(|(g, rect)| touches(rect).then_some(*g))
            .collect()
    }

    fn place(&mut self, node: &SplitNode, area: Rect) {
        let (dir, ratio, a, b) = match node {
            SplitNode::Leaf(group) => return self.groups.push((*group, area)),
            SplitNode::Split { dir, ratio, a, b } => (*dir, *ratio, a, b),
        };
        let [first, line, second] = cut(area, dir, ratio, [least(a, dir), least(b, dir)]);
        self.place(a, first);
        self.place(b, second);
        if let Some(split) = node.split_id() {
            let room = [(first, a), (second, b)].map(|(rect, side)| {
                let spare = rect.size()[axis(dir)] - least_keeping_shares(side, dir);
                spare.round().max(0.0)
            });
            self.dividers.push(Divider {
                split,
                dir,
                line,
                area,
                room,
            });
        }
    }
}

/// What a new group on `side` of the group drawn at `group` gets: half of it.
pub(crate) fn half(group: Rect, side: Side) -> Rect {
    let [first, _, second] = halves(group, side);
    if side.is_first() { first } else { second }
}

/// Whether both groups have their minimum ([`PANE_MIN`]) once the one drawn at `group` is split
/// on `side`.
pub(crate) fn halves_fit(group: Rect, side: Side) -> bool {
    let [first, _, second] = halves(group, side);
    [first, second]
        .iter()
        .all(|half| half.width() >= PANE_MIN.x && half.height() >= PANE_MIN.y)
}

fn halves(group: Rect, side: Side) -> [Rect; 3] {
    let least = PANE_MIN[axis(side.dir())];
    cut(group, side.dir(), 0.5, [least, least])
}

/// `area` split in direction `dir`: the first side, which gets `ratio` of it, the gap and the
/// second side. Each side gets what it needs (`least`), or both the same part of it.
fn cut(area: Rect, dir: SplitDir, ratio: f32, least: [f32; 2]) -> [Rect; 3] {
    let axis = axis(dir);
    let (start, end) = (area.min[axis], area.max[axis]);
    let usable = (end - start - GAP).max(0.0);
    let scale = (usable / (least[0] + least[1])).min(1.0);
    let first = (usable * ratio)
        .max(least[0] * scale)
        .min(usable - least[1] * scale);
    // Whole points, so the line is sharp and the sides meet it exactly.
    let line = (start + first).round();
    let [mut a, mut gap, mut b] = [area; 3];
    a.max[axis] = line;
    gap.min[axis] = line;
    gap.max[axis] = (line + GAP).min(end);
    b.min[axis] = gap.max[axis];
    [a, gap, b]
}

/// The least room along `dir` that has every group of `node` at its minimum.
fn least(node: &SplitNode, dir: SplitDir) -> f32 {
    match node {
        SplitNode::Leaf(_) => PANE_MIN[axis(dir)],
        SplitNode::Split { dir: d, a, b, .. } => {
            let (a, b) = (least(a, dir), least(b, dir));
            if *d == dir { a + GAP + b } else { a.max(b) }
        }
    }
}

/// The same with every split in `node` keeping its ratio.
fn least_keeping_shares(node: &SplitNode, dir: SplitDir) -> f32 {
    match node {
        SplitNode::Leaf(_) => PANE_MIN[axis(dir)],
        SplitNode::Split {
            dir: d,
            ratio,
            a,
            b,
        } => {
            let (a, b) = (least_keeping_shares(a, dir), least_keeping_shares(b, dir));
            if *d == dir {
                (a / ratio).max(b / (1.0 - ratio)) + GAP
            } else {
                a.max(b)
            }
        }
    }
}

#[cfg(test)]
mod tests;
