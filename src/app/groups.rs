//! The centre's groups: any number, side by side and above each other, each with its own tab
//! strip, all within the active worktree: a tab is open in one group of one worktree. The layout
//! module keeps which tabs are in which group, which group has focus and how the groups share
//! the centre; [`arrangement`] says where that puts them. This file draws them and turns clicks,
//! drags and keys into layout commands.
//!
//! - **What a group shows.** Its active tab. A chat that is the current chat shows with
//!   the composer, wherever it is; another chat shows its transcript under a header naming its
//!   agent and model, and a click focuses it. A file, diff or commit shows in the group's own
//!   editor. Commands and keys act on the focused group's, or on the one last used while the
//!   focused group shows none ([`OxiApp::editor_tab`]).
//! - **Focus.** A press anywhere in a group focuses it; ⌘\ focuses the next group, and the
//!   palette the one on a side ([`focus`]).
//! - **Small windows.** Every group shows, however small the centre is. What doesn't fit in a
//!   group is cut off at its edges and never drawn over its strip or another group.
//! - **The other group** is the one focused last, apart from the one something is opened from
//!   ([`Layout::other_group`]). Nothing that opens in it adds a third group.
//! - **Links from a chat** open in the other group while split, so the chat stays in view: see
//!   [`OxiApp::routed_from_chat`].
//! - **⌥-click** on a file in Explorer or a change in Source Control previews it in the other
//!   group, splitting the view if there is one group; a tab open in the focused group moves
//!   there ([`OxiApp::preview_editor_file_beside`], [`OxiApp::preview_diff_beside`]).
//! - **Send to both** mirrors each prompt into the other group's chat while both groups' active
//!   tabs are chats you can send to.

mod arrangement;
mod focus;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, PointerButton, Rect, Sense, Stroke, Ui,
};

use crate::theme::*;

use super::OxiApp;
use super::layout::{Command, GroupId, Layout, Place, Side, SplitDir, TabId, TabKey};
use super::state::SessionKey;
use crate::ui::chrome::SplitterAction;
use arrangement::{Arrangement, Divider, arrange, half, halves_fit};

const HEADER_H: f32 = 26.0;
const FOOTER_H: f32 = 46.0;

/// The groups' state beside the layout, not saved.
#[derive(Default)]
pub(crate) struct GroupsView {
    /// Prompts sent in the current chat go to the other group's chat too.
    pub(crate) send_to_both: bool,
    /// Where the centre was last drawn.
    centre: Option<Rect>,
    /// While set, an open goes through [`Command::Route`] from this chat tab.
    route_from: Option<TabId>,
    /// The links the current chat's transcript opened this frame.
    pub(crate) chat_links: Vec<String>,
}

/// What a group's body shows.
enum Body {
    /// The only group, empty: the landing view.
    Landing,
    /// The current chat, with the composer.
    Chat,
    /// Another chat: its transcript, and a click focuses it.
    OtherChat(SessionKey),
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
            Some(tab) if layout.group_of(tab) == Some(active) => Command::Split(tab),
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

    /// "Merge groups": the second group's tabs go to the end of the first.
    pub(crate) fn merge_groups(&mut self) {
        self.apply_layout(self.conv.active_workspace, Command::MergeAll);
        self.follow_layout();
        self.refollow_file_tabs();
    }

    /// Make the chat at `key` the current one before acting on it from a group that shows it
    /// unfocused: actions that work through the composer act on the current chat. Its tab
    /// comes to the front where it is, so both groups stay on screen. False when the switch was
    /// refused.
    pub(crate) fn focus_chat(&mut self, key: SessionKey) -> bool {
        if self.current_chat_key() == Some(key) && self.active_session_key() == key {
            return true;
        }
        self.select_session_in_workspace(key.workspace_idx, key.session_idx);
        self.active_session_key() == key
    }

    /// The two chats Send to both would reach: both groups' active tabs, each a chat you can
    /// send to (not a view-only owned chat, which its lead drives).
    fn send_to_both_chats(&self) -> Option<[SessionKey; 2]> {
        let layout = self.active_layout()?;
        let [a, b] = layout.groups()[..] else {
            return None;
        };
        let sendable = |group: GroupId| {
            let tab = layout.group(group)?.active()?;
            if layout.tab(tab)?.view_only() {
                return None;
            }
            self.group_chat(group)
        };
        Some([sendable(a)?, sendable(b)?])
    }

    /// Whether Send to both is offered: both groups' active tabs are chats you can send to.
    pub(crate) fn send_to_both_offered(&self) -> bool {
        self.send_to_both_chats().is_some()
    }

    /// Whether prompts go to both chats now.
    pub(crate) fn sending_to_both(&self) -> bool {
        self.layouts.groups.send_to_both && self.send_to_both_offered()
    }

    pub(crate) fn toggle_send_to_both(&mut self) {
        let groups = &mut self.layouts.groups;
        groups.send_to_both = !groups.send_to_both;
    }

    /// The chat beside the current one that Send to both reaches.
    fn other_chat(&self) -> Option<SessionKey> {
        let current = self.current_chat_key()?;
        let [a, b] = self.send_to_both_chats()?;
        match current {
            c if c == a => Some(b),
            c if c == b => Some(a),
            _ => None,
        }
    }

    /// The composer contents to send to the other chat too, taken before a send consumes them.
    pub(crate) fn mirror_payload(&self) -> Option<MirrorPayload> {
        if !self.sending_to_both() {
            return None;
        }
        let composer = &self.conv.composer;
        let text = composer.input.trim();
        // Slash commands act on one chat (and `/new` adds one).
        if text.starts_with('/') {
            return None;
        }
        if text.is_empty()
            && composer.pending_images.is_empty()
            && composer.pending_texts.is_empty()
        {
            return None;
        }
        Some(MirrorPayload {
            input: composer.input.clone(),
            images: composer.pending_images.clone(),
            texts: composer.pending_texts.clone(),
        })
    }

    /// Send `payload` into the other group's chat, with that chat's own agent and model.
    pub(crate) fn send_to_other_chat(&mut self, payload: MirrorPayload) {
        let Some(key) = self.other_chat() else {
            return;
        };
        // The composer carries the payload into the send, then gets the current chat's draft
        // back.
        let composer = &mut self.conv.composer;
        let input = std::mem::replace(&mut composer.input, payload.input);
        let images = std::mem::replace(&mut composer.pending_images, payload.images);
        let texts = std::mem::replace(&mut composer.pending_texts, payload.texts);
        self.send_message_for(key, false);
        self.transcript_mut(key).scroll_to_bottom_once = true;
        let composer = &mut self.conv.composer;
        composer.input = input;
        composer.pending_images = images;
        composer.pending_texts = texts;
    }

    /// Runs `open` as a link clicked in the current chat: what it opens goes to the other group
    /// while split, moving there if it is open beside the chat, so the chat stays in view next
    /// to what it points at.
    pub(crate) fn routed_from_chat(&mut self, open: impl FnOnce(&mut Self)) {
        let tab = self
            .current_chat_key()
            .and_then(|key| self.chat_tab_of(key.workspace_idx, key.session_idx));
        let before = std::mem::replace(&mut self.layouts.groups.route_from, tab);
        open(self);
        self.layouts.groups.route_from = before;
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
        // grabbed, nor on a prompt or menu over it, which can belong to the group in focus.
        let pressed = ui.input(|input| {
            input.pointer.primary_pressed()
                || input.pointer.button_pressed(PointerButton::Secondary)
        });
        let on_divider = || {
            let mut grabs = dividers.iter().map(Divider::grab);
            grabs.any(|grab| ui.rect_contains_pointer(grab))
        };
        if pressed && !on_divider() {
            let under = |(_, rect): &&(GroupId, Rect)| ui.rect_contains_pointer(*rect);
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
        self.drop_tab_on_a_group(ui, area, &groups);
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
            Body::OtherChat(key) => self.render_other_chat(ui, key),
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
                        _ => self.render_chat_column(ui),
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
            TabKey::Chat(_) => match self.group_chat(group) {
                Some(chat) if Some(chat) != self.current_chat_key() => Body::OtherChat(chat),
                _ => Body::Chat,
            },
            TabKey::File(_)
            | TabKey::Untitled(_)
            | TabKey::Scratchpad
            | TabKey::Diff { .. }
            | TabKey::Commit(_) => Body::Editor,
        }
    }

    /// Another chat beside the current one: its transcript under a header naming its agent and
    /// model, and a footer saying what it waits for. A click makes it the current chat.
    fn render_other_chat(&mut self, ui: &mut Ui, key: SessionKey) {
        let rect = ui.available_rect_before_wrap();
        let header = Rect::from_min_size(rect.min, egui::vec2(rect.width(), HEADER_H));
        // A chat never opened yet gets the agent and model it will run with, for the header.
        self.ensure_session_config(key);
        let label = self.pane_label(key);
        paint_pane_header(ui, header, &label);

        let body = Rect::from_min_max(
            egui::pos2(rect.left() + CHAT_VIEW_MARGIN_LEFT, header.bottom()),
            egui::pos2(rect.right(), rect.bottom() - FOOTER_H),
        );
        let footer = Rect::from_min_max(egui::pos2(rect.left(), body.bottom()), rect.max);
        // The chat's own id, as when it is current: its scroll position follows it.
        let id = super::transcripts::transcript_ui_id(self.session_by_key(key).chat_id);
        let mut body_ui = ui.new_child(egui::UiBuilder::new().id(id).max_rect(body));
        body_ui.set_clip_rect(body.intersect(ui.clip_rect()));
        let style = (*body_ui.style()).clone();
        let column_w = crate::theme::chat_column_center_width(body.width(), &style);
        self.ensure_session_loaded(key);
        self.render_conversation(&mut body_ui, key, column_w, body.height(), 12.0, true);
        self.take_terminal_command(ui.ctx(), key);

        // The transcript is a preview until focused: this catches clicks (and hover) above it.
        // The scroll bar strip is left out so it can still be dragged through.
        let catch = Rect::from_min_max(rect.min, egui::pos2(rect.right() - 12.0, rect.bottom()));
        let click = ui
            .interact(catch, ui.id().with("other_chat_focus"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let status = self.pane_status(key);
        paint_pane_footer(ui, footer, &status, click.hovered());
        if click.clicked() {
            self.focus_chat(key);
        }
        ui.advance_cursor_after_rect(rect);
    }

    /// While a tab is dragged over the content of a group it can move to, that content lights
    /// up, and a drop moves the tab there, last among its section (pinned or not). In a split
    /// that is the other group's content, never the tab's own; with one group, the right
    /// quarter of the centre, which splits the view (never for the only tab, nor without room
    /// for two groups). `shown` holds each group and its rect, strip included.
    fn drop_tab_on_a_group(&mut self, ui: &Ui, area: Rect, shown: &[(GroupId, Rect)]) {
        let Some(drag) = egui::DragAndDrop::payload::<super::tab_strip::TabDrag>(ui.ctx()) else {
            return;
        };
        let tab = drag.0;
        let Some(pointer) = ui.input(|input| input.pointer.hover_pos()) else {
            return;
        };
        let wi = self.conv.active_workspace;
        let Some(layout) = self.active_layout() else {
            return;
        };
        let Some(from) = layout.group_of(tab) else {
            return;
        };
        let content = |rect: Rect| {
            Rect::from_min_max(
                egui::pos2(
                    rect.left(),
                    rect.top() + crate::ui::window_chrome::TITLEBAR_H,
                ),
                rect.max,
            )
        };
        let target = match shown {
            [(only, _)] => {
                let quarter = Rect::from_min_max(
                    egui::pos2(area.right() - area.width() * 0.25, area.top()),
                    area.max,
                );
                let side = Side::Right;
                let splits = layout.can_split(tab, *only, side) && halves_fit(area, side);
                (splits && content(quarter).contains(pointer)).then(|| (None, half(area, side)))
            }
            _ => shown
                .iter()
                .map(|(group, rect)| (*group, content(*rect)))
                .find(|(group, body)| *group != from && body.contains(pointer))
                .map(|(group, body)| (Some(group), body)),
        };
        let Some((group, lit)) = target else {
            return;
        };
        ui.painter().rect_filled(
            lit,
            CornerRadius::same(RADIUS_ROW),
            c_accent().gamma_multiply(0.12),
        );
        if ui.input(|input| input.pointer.any_released()) {
            egui::DragAndDrop::clear_payload(ui.ctx());
            let command = match group {
                Some(group) => Command::Move {
                    tab,
                    group,
                    index: usize::MAX,
                },
                None => Command::Split(tab),
            };
            self.apply_layout(wi, command);
            self.show_tab(tab);
        }
    }

    /// "workspace · Agent · model" for a chat's header.
    pub(crate) fn pane_label(&self, key: SessionKey) -> String {
        let workspace = &self.conv.workspaces[key.workspace_idx];
        let place = match &workspace.worktree {
            Some(info) => crate::app::worktrees::worktree_label(info),
            None => workspace_sidebar_label(&workspace.root_path),
        };
        match &self.session_by_key(key).config {
            Some(config) => {
                let agent = super::composer::composer_provider_label(config.provider);
                if config.model_id.is_empty() {
                    format!("{place} · {agent}")
                } else {
                    format!("{place} · {agent} · {}", config.model_id)
                }
            }
            None => place,
        }
    }

    fn pane_status(&self, key: SessionKey) -> String {
        let run = self.run_state(key);
        if run.is_some_and(|run| run.pending_approval.is_some()) {
            "Waiting for your approval · click to answer".into()
        } else if run.is_some_and(|run| run.waiting_response) {
            "Working… · click to focus".into()
        } else if run.is_some_and(|run| run.stream_error.is_some()) {
            "Stopped with an error · click to see".into()
        } else {
            "Click to reply in this chat".into()
        }
    }
}

/// The composer contents mirrored into the other chat.
pub(crate) struct MirrorPayload {
    input: String,
    images: Vec<(String, Vec<u8>)>,
    texts: Vec<crate::model::UserAttachment>,
}

fn paint_pane_header(ui: &Ui, rect: Rect, label: &str) {
    let painter = ui.painter();
    painter.hline(
        rect.x_range(),
        rect.bottom() - 1.0,
        Stroke::new(1.0, c_border_subtle()),
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        FontId::proportional(FS_SMALL),
        c_text_muted(),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 16.0).max(40.0));
    let galley = painter.layout_job(job);
    painter.galley(
        egui::pos2(
            rect.left() + CHAT_VIEW_MARGIN_LEFT,
            rect.center().y - galley.size().y * 0.5 - 1.0,
        ),
        galley,
        Color32::PLACEHOLDER,
    );
}

fn paint_pane_footer(ui: &Ui, rect: Rect, status: &str, hovered: bool) {
    let card = rect.shrink2(egui::vec2(4.0, 6.0));
    let painter = ui.painter();
    painter.rect(
        card,
        CornerRadius::same(RADIUS_ROW),
        c_bg_elevated(),
        Stroke::new(1.0, if hovered { c_accent() } else { c_border() }),
        egui::StrokeKind::Inside,
    );
    painter.text(
        egui::pos2(card.left() + 12.0, card.center().y),
        Align2::LEFT_CENTER,
        status,
        FontId::proportional(FS_SMALL),
        c_text_muted(),
    );
}

// Two of the kinds are terminals.
#[cfg(all(test, unix))]
#[path = "groups/content_tests.rs"]
mod content_tests;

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
#[path = "groups/tests.rs"]
mod tests;
