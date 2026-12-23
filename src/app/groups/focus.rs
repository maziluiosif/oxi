//! Moving the focus from group to group without the pointer.

use super::super::OxiApp;
use super::super::layout::Side;

impl OxiApp {
    /// ⌘\, "Focus Next Group": the next group in reading order comes to the front; after the
    /// last, the first.
    pub(crate) fn focus_next_group(&mut self) {
        let Some(layout) = self.active_layout() else {
            return;
        };
        if let Some(next) = layout.next_group(layout.active_group()) {
            self.focus_group(next);
        }
    }

    /// "Focus Group Left", "Right", "Above" and "Below": the group that touches the focused one
    /// on `side` comes to the front, of several the one focused last. At the edge, none.
    pub(crate) fn focus_group_on(&mut self, side: Side) {
        let Some(layout) = self.active_layout() else {
            return;
        };
        let touching = self.arrangement().touching(layout.active_group(), side);
        let mut recent = layout.groups_by_recency().into_iter();
        if let Some(group) = recent.find(|group| touching.contains(group)) {
            self.focus_group(group);
        }
    }
}
