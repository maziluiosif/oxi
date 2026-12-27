//! What a tab's menu and the palette do with the groups: split a tab's own group, and merge
//! groups.

use eframe::egui;

use super::super::OxiApp;
use super::super::commands::{Action, AppAction};
use super::super::layout::{Command, GroupId, Layout, Side, TabId};
use super::arrangement::halves_fit;

impl OxiApp {
    /// Why `tab` can't split its own group on `side`; None when it can. A group gone from the
    /// layout or not drawn yet has no size to object to.
    pub(crate) fn split_refusal(&self, tab: TabId, side: Side) -> Option<&'static str> {
        let layout = self.active_layout()?;
        let group = layout.group_of(tab)?;
        if !layout.can_split(tab, group, side) {
            return Some("A group's only tab can't split it");
        }
        let groups = self.arrangement().groups;
        let (_, rect) = groups.iter().find(|(shown, _)| *shown == group)?;
        (!halves_fit(*rect, side)).then_some("This group is too small to split this way")
    }

    /// Split Right and Split Down: `tab` moves to a new group on `side` of its own, in front.
    pub(crate) fn split_tab(&mut self, tab: TabId, side: Side) {
        let Some(group) = self.active_layout().and_then(|layout| layout.group_of(tab)) else {
            return;
        };
        let command = Command::SplitGroup { tab, group, side };
        self.apply_layout(self.conv.active_workspace, command);
        self.show_tab(tab);
    }

    /// The palette's Split Right and Split Down: the same for the tab in front. When it can't
    /// split its group, a toast says why.
    pub(crate) fn split_front_tab(&mut self, ctx: &egui::Context, side: Side) {
        let Some((tab, _)) = self.front_tab() else {
            return;
        };
        match self.split_refusal(tab, side) {
            Some(why) => crate::ui::chrome::show_error_toast(ctx, why),
            None => self.split_tab(tab, side),
        }
    }

    /// Whether `action` makes sense with the groups there are. A tab's menu and the palette leave
    /// out one that doesn't, and the macOS menu bar greys it out.
    pub(crate) fn offers(&self, action: Action) -> bool {
        let Action::Run(action) = action else {
            return true;
        };
        match action {
            AppAction::SplitRight | AppAction::SplitDown => self.front_tab().is_some(),
            AppAction::FocusNextGroup | AppAction::FocusGroup(_) => self.shown_groups().len() > 1,
            AppAction::MergeGroups => self.shown_groups().len() == 2,
            AppAction::MergeIntoOtherGroup | AppAction::MergeAllGroups => {
                self.shown_groups().len() > 2
            }
            _ => true,
        }
    }

    /// The palette's Merge into Other Group.
    pub(crate) fn merge_focused_group(&mut self) {
        if let Some(group) = self.active_layout().map(Layout::active_group) {
            self.merge_into_other_group(group);
        }
    }

    /// Merge into Other Group: `group`'s tabs go to the end of the group that had the focus
    /// before it, and `group` goes away.
    pub(crate) fn merge_into_other_group(&mut self, group: GroupId) {
        self.merge(Command::MergeIntoOther(group));
    }

    /// Merge Groups and Merge All Groups: every other group's tabs go to the end of the first, in
    /// reading order.
    pub(crate) fn merge_groups(&mut self) {
        self.merge(Command::MergeAll);
    }

    /// The tab in front stays in front, wherever it goes.
    fn merge(&mut self, command: Command) {
        self.apply_layout(self.conv.active_workspace, command);
        self.follow_layout();
        self.refollow_file_tabs();
    }
}

#[cfg(test)]
mod tests;
