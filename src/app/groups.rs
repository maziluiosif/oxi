//! The centre's groups: any number, side by side and above each other, each with its own tab
//! strip, all within the active worktree: a tab is open in one group of one worktree. The layout
//! module keeps which tabs are in which group, which group has focus and how the groups share
//! the centre; [`arrangement`] says where that puts them. This file draws them and turns clicks,
//! drags and keys into layout commands.
//!
//! - **What a group shows.** Its active tab. A chat shows its transcript and its own composer,
//!   whether or not it is the current one. A file, diff or commit shows in the group's own
//!   editor. Commands and keys act on the focused group's, or on the one last used while the
//!   focused group shows none ([`OxiApp::editor_tab`]).
//! - **Splitting and merging** from a tab's menu and the palette is in [`menu`].
//! - **Focus.** A press anywhere in a group focuses it, and does what it was made on; ⌘\ focuses
//!   the next group, and the palette the one on a side ([`focus`]).
//! - **Dragging a tab** over a group's content shows where it goes: an edge splits the group, the
//!   middle moves the tab into it ([`drop_zones`]).
//! - **Small windows.** Every group shows, however small the centre is. What doesn't fit in a
//!   group is cut off at its edges and never drawn over its strip or another group.
//! - **The other group** is the one focused last, apart from the one something is opened from
//!   ([`Layout::other_group`]). Nothing that opens in it adds a third group.
//! - **Links from a chat** open in the other group while split, so the chat stays in view: see
//!   [`OxiApp::routed_from_chat`].
//! - **⌥-click** on a file in Explorer or a change in Source Control previews it in the other
//!   group, splitting the view if there is one group; a tab open in the focused group moves
//!   there ([`OxiApp::preview_editor_file_beside`], [`OxiApp::preview_diff_beside`]).
//! - **Send to all** ([`send_to_all`]) sends each prompt to every chat on screen that takes one.

mod arrangement;
mod drop_zones;
mod focus;
mod menu;
pub(crate) mod send_to_all;

use eframe::egui::{self, PointerButton, Rect, Stroke, Ui};

use crate::theme::*;

use super::OxiApp;
use super::layout::{Command, GroupId, Layout, Place, SplitDir, TabId, TabKey};
use super::state::SessionKey;
use crate::ui::chrome::SplitterAction;
use arrangement::{Arrangement, Divider, arrange};

/// The groups' state beside the layout, not saved.
#[derive(Default)]
pub(crate) struct GroupsView {
    /// Prompts sent in the current chat go to the other chats on screen too, while that is
    /// offered.
    send_to_all: bool,
    /// The composer had no room to show that, so they go to the current chat only.
    send_to_all_hidden: bool,
    /// Where the centre was last drawn.
    centre: Option<Rect>,
    /// While set, an open goes through [`Command::Route`] from this chat tab.
    route_from: Option<TabId>,
    /// Escape was pressed this frame, and only a search whose bar has no room to show may be left
    /// to close with it.
    pub(super) escape_left: bool,
    /// The links the chats' transcripts opened this frame, each with its chat's tab.
    pub(crate) chat_links: Vec<(String, Option<TabId>)>,
}

/// What a group's body shows.
enum Body {
    /// The only group, empty: the landing view.
    Landing,
    Chat(SessionKey),
    Terminal(TabId),
    /// A web page.
    Browser(TabId),
    /// A file, diff or commit.
    Editor,
}

impl OxiApp {
    /// The active worktree's layout, once its chat list has loaded.
    pub(crate) fn active_layout(&self) -> Option<&Layout> {
        let root = self.layout_root(self.conv.active_workspace);
        if !self.layouts.is_loaded(&root) {
            return None;
        }
        self.layouts.store.layout(&root)
    }

    /// The groups the centre shows: all of the active worktree's, in reading order. None before
    /// its layout has loaded.
    pub(crate) fn shown_groups(&self) -> Vec<GroupId> {
        self.active_layout().map_or_else(Vec::new, Layout::groups)
    }

    /// Where each group and divider is, in the centre as last drawn. Empty before that.
    pub(crate) fn arrangement(&self) -> Arrangement {
        match (self.active_layout(), self.layouts.groups.centre) {
            (Some(layout), Some(centre)) => arrange(layout.tree(), centre),
            _ => Arrangement::default(),
        }
    }

    /// `group`'s active tab and what it shows.
    pub(crate) fn group_front(&self, group: GroupId) -> Option<(TabId, &TabKey)> {
        let layout = self.active_layout()?;
        let tab = layout.group(group)?.active()?;
        Some((tab, layout.tab(tab)?.key()))
    }

    /// The chat `group`'s active tab shows, if it is a listed chat.
    /// The chat that shows in the group at `pos`.
    pub(crate) fn chat_at(&self, pos: egui::Pos2) -> Option<SessionKey> {
        let groups = self.arrangement().groups;
        let (group, _) = groups.iter().find(|(_, rect)| rect.contains(pos))?;
        self.group_chat(*group)
    }

    fn group_chat(&self, group: GroupId) -> Option<SessionKey> {
        let (_, TabKey::Chat(chat)) = self.group_front(group)? else {
            return None;
        };
        let wi = self.conv.active_workspace;
        Some(self.session_key(wi, self.session_of_chat(wi, chat)?))
    }

    /// The group that has the tab of chat `si` of workspace `wi`.
    pub(crate) fn chat_group(&self, wi: usize, si: usize) -> Option<GroupId> {
        let tab = self.status_tab(wi, si)?;
        let layout = self.layouts.store.layout(&self.layout_root(wi))?;
        layout.group_of(tab)
    }

    /// The chats on screen: each shown group's active chat tab. They count as looked at.
    pub(crate) fn shown_chats(&self) -> Vec<SessionKey> {
        self.shown_groups()
            .into_iter()
            .filter_map(|group| self.group_chat(group))
            .collect()
    }

    /// The tab whose document the editor's commands act on: the focused group's active tab, or,
    /// when that is no file, diff or commit, that of the group that has one and had the focus
    /// last. Otherwise the focused group's tab, which leaves them nothing to act on.
    pub(crate) fn editor_tab(&self) -> Option<(TabId, &TabKey)> {
        let front = self.front_tab()?;
        if front.1.in_editor() {
            return Some(front);
        }
        self.active_layout()?
            .groups_by_recency()
            .into_iter()
            .find_map(|group| self.group_front(group).filter(|(_, key)| key.in_editor()))
            .or(Some(front))
    }

    /// A press in `group`, or a click on its chat: its active tab comes to the front the way a
    /// click on that tab brings it.
    pub(crate) fn focus_group(&mut self, group: GroupId) {
        let Some((tab, _)) = self.group_front(group) else {
            return;
        };
        self.show_tab(tab);
        self.refollow_file_tabs();
    }

    /// "New chat side by side": a new chat in the other group, splitting the view if there is
    /// one group.
    pub(crate) fn new_chat_beside(&mut self) {
        self.new_chat_at(Place::Other);
        self.reveal_chat_view();
    }

    /// "Open in split view": chat `key` of the active worktree in the other group, splitting the
    /// view if there is one group. The tab in front keeps the focus. A chat open in another group
    /// stays there. A chat of another worktree is never split in: every tab belongs to the
    /// worktree of its group.
    pub(crate) fn open_chat_beside(&mut self, key: SessionKey) {
        let wi = self.conv.active_workspace;
        if key.workspace_idx != wi || Some(key) == self.current_chat_key() {
            return;
        }
        let Some(layout) = self.active_layout() else {
            return;
        };
        let active = layout.active_group();
        let front = layout.active_tab();
        let command = match self.chat_tab_of(wi, key.session_idx) {
            Some(tab) if layout.group_of(tab) == Some(active) => Command::MoveToOther(tab),
            Some(_) => return,
            None => Command::Open {
                key: TabKey::Chat(self.tab_chat_ref(wi, key.session_idx)),
                place: Place::Other,
            },
        };
        self.apply_layout(wi, command);
        if let Some(front) = front {
            self.apply_layout(wi, Command::Focus(front));
        }
        self.ensure_session_loaded(key);
        self.transcript_mut(key).scroll_to_bottom_once = true;
        self.follow_layout();
    }

    /// Make the chat at `key` the current one before acting on it from a group that shows it,
    /// where no press has done so: actions that work through the composer act on the current
    /// chat. Its tab comes to the front where it is, so both groups stay on screen. False when
    /// the switch was refused.
    pub(crate) fn focus_chat(&mut self, key: SessionKey) -> bool {
        if self.current_chat_key() == Some(key) && self.active_session_key() == key {
            return true;
        }
        self.select_session_in_workspace(key.workspace_idx, key.session_idx);
        self.active_session_key() == key
    }

    /// Runs `open` as a link clicked in the current chat: what it opens goes to the other group
    /// while split, moving there if it is open beside the chat, so the chat stays in view next
    /// to what it points at.
    pub(crate) fn routed_from_chat(&mut self, open: impl FnOnce(&mut Self)) {
        let tab = self
            .current_chat_key()
            .and_then(|key| self.chat_tab_of(key.workspace_idx, key.session_idx));
        self.routed_from(tab, open);
    }

    /// The same for a link of chat tab `from`, which can have been clicked a while ago; without
    /// one, as opened from anywhere else.
    pub(crate) fn routed_from(&mut self, from: Option<TabId>, open: impl FnOnce(&mut Self)) {
        let before = std::mem::replace(&mut self.layouts.groups.route_from, from);
        open(self);
        self.layouts.groups.route_from = before;
    }

    /// The chat tab whose link is being opened, inside [`OxiApp::routed_from_chat`]. For what
    /// arrives later, to open through [`OxiApp::routed_from`].
    pub(crate) fn route_source(&self) -> Option<TabId> {
        self.layouts.groups.route_from
    }

    /// How a file, diff or commit tab opens from here: routed from a chat inside
    /// [`OxiApp::routed_from_chat`], else at `place` (the focused group, or the other group for
    /// an ⌥-click).
    pub(crate) fn open_command(&self, key: TabKey, preview: bool, place: Place) -> Command {
        match self.layouts.groups.route_from {
            Some(from) if !preview => Command::Route { key, from },
            _ if preview => Command::Preview { key, place },
            _ => Command::Open { key, place },
        }
    }

    /// Beside `source`: the end of the other group as seen from there, whichever has the focus.
    /// Without a `source`, beside the focused group. Never splits the view.
    pub(crate) fn place_beside(&self, source: Option<GroupId>) -> Place {
        let other = source.and_then(|source| self.active_layout()?.other_group(source));
        other.map_or(Place::Beside, Place::In)
    }

    /// Where a web page with an address opens from here: beside the chat inside
    /// [`OxiApp::routed_from_chat`], else beside the focused group.
    pub(crate) fn page_place(&self) -> Place {
        let from = self.layouts.groups.route_from;
        self.place_beside(from.and_then(|chat| self.active_layout()?.group_of(chat)))
    }

    /// The centre: each group with its strip, and the dividers between them. False before the
    /// worktree's layout has loaded, when the caller draws the old single view.
    pub(crate) fn render_groups(&mut self, ui: &mut Ui) -> bool {
        if self.active_layout().is_none() {
            return false;
        }
        let area = ui.available_rect_before_wrap();
        self.layouts.groups.centre = Some(area);
        let Arrangement { groups, dividers } = self.arrangement();
        // A press anywhere in an unfocused group focuses it, before anything in it reacts; a
        // right press too, as its menu acts on the focused group. Not where a divider is
        // grabbed, nor on a prompt or menu over it, which can belong to the group in focus. A
        // find bar is always over the group it searches.
        let pressed = ui.input(|input| {
            input.pointer.primary_pressed()
                || input.pointer.button_pressed(PointerButton::Secondary)
        });
        let on_divider = || {
            let mut grabs = dividers.iter().map(Divider::grab);
            grabs.any(|grab| ui.rect_contains_pointer(grab))
        };
        if pressed && !on_divider() {
            let on_find_bar = crate::ui::find_bar::pointer_on_a_bar(ui.ctx());
            let under = |(_, rect): &&(GroupId, Rect)| {
                ui.rect_contains_pointer(*rect) || on_find_bar.is_some_and(|at| rect.contains(at))
            };
            let focused = self.active_layout().map(Layout::active_group);
            if let Some((group, _)) = groups.iter().find(under)
                && Some(*group) != focused
            {
                self.focus_group(*group);
            }
        }
        for (group, rect) in &groups {
            // What was clicked in a group drawn before may have closed this one.
            if self.shown_groups().contains(group) {
                self.render_group(ui, *group, *rect, area);
            }
        }
        // Last, to be on top where they can be grabbed over the groups.
        for divider in &dividers {
            self.render_divider(ui, divider);
        }
        self.drop_tab_on_a_group(ui, &groups);
        ui.advance_cursor_after_rect(area);
        true
    }

    /// The gap between two sides of a split is its divider: drag to resize them, double-click to
    /// even out the row or column.
    fn render_divider(&mut self, ui: &Ui, divider: &Divider) {
        let split = divider.split;
        let id = egui::Id::new(("group_divider", split));
        let stacked = divider.dir == SplitDir::TopBottom;
        let used = crate::ui::chrome::splitter(ui, id, divider.line, divider.grab(), stacked);
        let command = match used {
            Some(SplitterAction::Drag(pointer)) => divider
                .ratio_at(pointer)
                .map(|ratio| Command::Resize { split, ratio }),
            Some(SplitterAction::DoubleClick) => Some(Command::EvenOut(split)),
            None => None,
        };
        if let Some(command) = command {
            self.apply_layout(self.conv.active_workspace, command);
        }
    }

    /// One group in `rect` of the `centre`: its strip, then its active tab.
    fn render_group(&mut self, ui: &mut Ui, group: GroupId, rect: Rect, centre: Rect) {
        let mut group_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("group", group))
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        group_ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        let ui = &mut group_ui;
        let strip_top = ui.cursor().min.y;
        self.render_tab_strip(ui, group, rect.top() == centre.top());
        if self
            .active_layout()
            .is_some_and(|layout| layout.is_split() && layout.active_group() == group)
        {
            ui.painter().hline(
                rect.x_range(),
                strip_top + 0.5,
                Stroke::new(2.0, c_accent()),
            );
        }
        // What doesn't fit in a small group is cut off, and never over its strip.
        ui.set_clip_rect(ui.available_rect_before_wrap().intersect(ui.clip_rect()));
        match self.group_body(group) {
            Body::Editor => self.render_text_editor(ui, group),
            Body::Browser(tab) => self.render_browser_tab(ui, tab),
            body => {
                egui::Frame::new()
                    .fill(c_bg_main())
                    .inner_margin(egui::Margin {
                        left: CHAT_VIEW_MARGIN_LEFT as i8,
                        right: CHAT_VIEW_MARGIN_RIGHT_CHAT as i8,
                        top: CHAT_FRAME_TOP as i8,
                        bottom: CHAT_FRAME_BOTTOM as i8,
                    })
                    .show(ui, |ui| match body {
                        Body::Terminal(tab) => self.render_terminal_tab(ui, tab),
                        Body::Chat(key) => self.render_chat(ui, key),
                        _ => self.render_landing_view(ui),
                    });
            }
        }
    }

    /// What `group` shows now.
    fn group_body(&self, group: GroupId) -> Body {
        let Some((tab, key)) = self.group_front(group) else {
            return Body::Landing;
        };
        match key {
            TabKey::Terminal => Body::Terminal(tab),
            TabKey::Browser => Body::Browser(tab),
            TabKey::Chat(_) => self.group_chat(group).map_or(Body::Landing, Body::Chat),
            TabKey::File(_)
            | TabKey::Untitled(_)
            | TabKey::Scratchpad
            | TabKey::Diff { .. }
            | TabKey::Commit(_) => Body::Editor,
        }
    }
}

// Two of the kinds are terminals.
#[cfg(all(test, unix))]
#[path = "groups/content_tests.rs"]
mod content_tests;

#[cfg(test)]
#[path = "groups/composer_tests.rs"]
mod composer_tests;

#[cfg(test)]
#[path = "groups/drop_tests.rs"]
mod drop_tests;

#[cfg(test)]
#[path = "groups/editor_tests.rs"]
mod editor_tests;

#[cfg(test)]
#[path = "groups/focus_tests.rs"]
mod focus_tests;

#[cfg(test)]
#[path = "groups/other_group_tests.rs"]
mod other_group_tests;

#[cfg(test)]
#[path = "groups/pane_tests.rs"]
mod pane_tests;

#[cfg(test)]
#[path = "groups/scrollbar_tests.rs"]
mod scrollbar_tests;

#[cfg(test)]
#[path = "groups/tests.rs"]
mod tests;
