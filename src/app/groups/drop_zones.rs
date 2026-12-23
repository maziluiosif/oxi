//! Dragging a tab over the groups: where it goes when it is dropped.
//!
//! - A group's content has five zones. Its outer fifths split the group on that side, and the tab
//!   gets the new half; the middle moves the tab into the group, last in its section (pinned or
//!   not). The middle of the tab's own group does nothing.
//! - An edge splits only if both halves have room and the layout would change
//!   ([`halves_fit`], `Layout::can_split`). Otherwise it is part of the middle.
//! - What the tab would take lights up, measured on the groups as they are drawn. A group that the
//!   drag empties goes away only with the drop.
//! - The strips have their own drops, which order tabs: see `tab_strip.rs`. Esc ends the drag, as
//!   egui forgets what is dragged then.

use eframe::egui::{CornerRadius, DragAndDrop, Pos2, Rect, Ui};

use super::super::OxiApp;
use super::super::layout::{Command, GroupId, Side};
use super::super::tab_strip::TabDrag;
use super::arrangement::{half, halves_fit};
use crate::theme::*;
use crate::ui::window_chrome::TITLEBAR_H;

/// How much of a group's content splits it along each edge.
const EDGE: f32 = 0.2;
/// How far below its own group's strip a tab splits nothing: a click on it may slip that far.
const SLIP: f32 = 18.0;

/// What dropping a tab on a group's content does with it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Zone {
    /// Splits the group: the tab gets a new group on this side of it.
    Edge(Side),
    /// Moves the tab into the group.
    Middle,
}

impl OxiApp {
    /// While a tab is dragged over one of the `groups`, each with its rect, what it would take
    /// there lights up. A drop puts it there, in front and focused.
    pub(super) fn drop_tab_on_a_group(&mut self, ui: &Ui, groups: &[(GroupId, Rect)]) {
        let Some(drag) = DragAndDrop::payload::<TabDrag>(ui.ctx()) else {
            return;
        };
        let tab = drag.0;
        let Some(pointer) = ui.input(|input| input.pointer.hover_pos()) else {
            return;
        };
        let Some(layout) = self.active_layout() else {
            return;
        };
        let Some(from) = layout.group_of(tab) else {
            return;
        };
        let over = groups.iter().find_map(|(group, rect)| {
            let can_split = |side| layout.can_split(tab, *group, side);
            let zone = zone(*rect, pointer, *group == from, can_split)?;
            Some((*group, *rect, zone))
        });
        let Some((group, rect, zone)) = over else {
            return;
        };
        let (takes, command) = match zone {
            Zone::Edge(side) => (half(rect, side), Command::SplitGroup { tab, group, side }),
            Zone::Middle => {
                let index = usize::MAX;
                (content(rect), Command::Move { tab, group, index })
            }
        };
        ui.painter().rect_filled(
            takes,
            CornerRadius::same(RADIUS_ROW),
            c_accent().gamma_multiply(0.12),
        );
        if ui.input(|input| input.pointer.any_released()) {
            DragAndDrop::clear_payload(ui.ctx());
            self.apply_layout(self.conv.active_workspace, command);
            self.show_tab(tab);
        }
    }
}

/// The zone of the group drawn at `group` that `pointer` is over. `own` says whether the tab is
/// in that group, and `can_split` on which sides the layout lets it split the group. An edge that
/// doesn't split is part of the middle. None where a drop does nothing.
fn zone(group: Rect, pointer: Pos2, own: bool, can_split: impl Fn(Side) -> bool) -> Option<Zone> {
    let content = content(group);
    // The strip takes what is on its bottom edge, too.
    let not_yet = if own { SLIP } else { 0.0 };
    if !content.contains(pointer) || pointer.y <= content.top() + not_yet {
        return None;
    }
    let at = (pointer - content.min) / content.size();
    // Left and right win in the corners.
    let edge = if at.x < EDGE {
        Some(Side::Left)
    } else if at.x > 1.0 - EDGE {
        Some(Side::Right)
    } else if at.y < EDGE {
        Some(Side::Top)
    } else if at.y > 1.0 - EDGE {
        Some(Side::Bottom)
    } else {
        None
    };
    match edge.filter(|side| can_split(*side) && halves_fit(group, *side)) {
        Some(side) => Some(Zone::Edge(side)),
        None => (!own).then_some(Zone::Middle),
    }
}

/// The group drawn at `group` without its strip.
fn content(group: Rect) -> Rect {
    group.with_min_y(group.top() + TITLEBAR_H)
}

#[cfg(test)]
mod tests;
