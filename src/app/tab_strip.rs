//! The centre's tab strip: the active worktree's tabs, chats, files, diffs, commits and
//! terminals alike.
//!
//! A chat tab shows its chat's provider icon, status glyph and title, bold while the chat is
//! unseen; a file, untitled buffer, diff or commit tab its icon and label (see [`file_tab`]); a
//! terminal tab what runs in it. The tab in front is highlighted. Back / forward at the left
//! retrace the tabs shown, in any group, one history per worktree. The strip scrolls sideways
//! when the tabs overflow, "+" opens a new chat, terminal or untitled file, and "⌄" lists every
//! tab. A tab's ✕, a middle click or its menu's Close closes it; a closed chat is stopped and
//! archived. Every tab's menu also has Close Others, Close to the Right and Pin / Unpin. A pinned
//! tab sits first and shows a pin in place of its ✕ (a click unpins it); no close reaches it,
//! single or bulk. Dragging a tab moves it among its group's pinned or other tabs, or onto a
//! tab of the other group's strip. Split Right / Move to Other Group and Merge Groups are in
//! every tab's menu (see `groups.rs`). A chat tab's menu also renames the chat (one name for
//! both), copies its session file's path, or marks it read or unread.

mod file_tab;

use eframe::egui::{self, CornerRadius, FontId, Sense, Ui};

use super::OxiApp;
use super::agent_status::{GLYPH, paint_status_glyph};
use super::chat_tabs::ChatTab;
use super::file_explorer::{FileTabAction, StripTab};
use super::layout::{ChatStatus, Command, GroupId, TabId};
use crate::theme::*;
use crate::ui::provider_icon::{IconTone, paint_provider_icon};

const STRIP_H: f32 = 30.0;
const TAB_MAX_W: f32 = 200.0;
const TAB_PAD_X: f32 = 10.0;
const ICON: f32 = 14.0;
const GAP: f32 = 6.0;
const DROPDOWN_W: f32 = 26.0;
const CLOSE_W: f32 = 16.0;
const NAV_W: f32 = 22.0;

/// What the strip asks for this frame.
enum StripAction {
    Show(usize),
    ShowTerminal(TabId),
    /// A tab's ✕, middle click or Close.
    Close(TabId),
    CloseOthers(TabId),
    CloseToRight(TabId),
    /// Pin or Unpin; a pinned tab's pin unpins it.
    Pin(TabId, bool),
    /// A tab dropped at `index` of its group.
    Reorder(TabId, usize),
    /// A tab of the other group dropped at `index` of this one.
    Move(TabId, GroupId, usize),
    /// Split Right / Move to Other Group.
    Split(TabId),
    /// Merge Groups.
    Merge,
    Rename(usize),
    CopyPath(String),
    /// Mark as Read (`false`) or Mark as Unread (`true`).
    MarkUnseen(usize, bool),
    NewChat,
    NewTerminal,
    NewFile,
    /// A file, untitled buffer, the scratchpad, a diff or a commit's tab.
    File(TabId, FileTabAction),
    /// Back (`true`) or forward through the tabs shown.
    Go(bool),
}

impl OxiApp {
    /// Draws the tabs of `group` of the active worktree, before its chat list has loaded
    /// nothing.
    pub(super) fn render_tab_strip(&mut self, ui: &mut Ui, group: GroupId) {
        let wi = self.conv.active_workspace;
        let Some(layout) = self.active_layout() else {
            return;
        };
        let Some(group_tabs) = layout.group(group).map(|g| g.tabs().to_vec()) else {
            return;
        };
        let front = layout.group(group).and_then(|g| g.active());
        let split = layout.is_split();
        let Some(mut tabs) = self.strip_tabs(wi) else {
            return;
        };
        tabs.retain(|tab| group_tabs.contains(&tab.tab()));
        if tabs.is_empty() {
            return;
        }
        let can_split = split || tabs.len() > 1;
        let shown = front.map(|tab| (self.layout_root(wi), tab));
        let reveal = self.layouts.strip_shown.get(&group) != shown.as_ref();
        match shown {
            Some(shown) => self.layouts.strip_shown.insert(group, shown),
            None => self.layouts.strip_shown.remove(&group),
        };
        let labels = self.file_tab_labels(&tabs);
        let root = self.layout_root(wi);
        let can_go = [
            self.layouts.store.can_go_back(&root),
            self.layouts.store.can_go_forward(&root),
        ];
        let mut action = None;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), STRIP_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (back, icon, label) in [
                    (true, ICON_CHEVRON_LEFT, "Go Back"),
                    (false, ICON_CHEVRON_RIGHT, "Go Forward"),
                ] {
                    let enabled = can_go[usize::from(!back)];
                    if nav_button(ui, icon, label, enabled).clicked() {
                        action = Some(StripAction::Go(back));
                    }
                }
                let strip_w = (ui.available_width() - 2.0 * DROPDOWN_W).max(0.0);
                egui::ScrollArea::horizontal()
                    .id_salt(("chat_tab_strip", group))
                    .max_width(strip_w)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    // Dragging a tab moves it; the strip scrolls near its ends meanwhile.
                    .scroll_source(egui::scroll_area::ScrollSource {
                        drag: egui::scroll_area::DragScroll::Never,
                        ..Default::default()
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for (tab, label) in tabs.iter().zip(&labels) {
                                let active = Some(tab.tab()) == front;
                                let picked = match (tab, label) {
                                    (StripTab::Chat(chat), _) => self.chat_tab(
                                        ui,
                                        wi,
                                        *chat,
                                        active,
                                        reveal,
                                        (can_split, split),
                                    ),
                                    (StripTab::Terminal(id, n), _) => self.terminal_tab(
                                        ui,
                                        wi,
                                        *id,
                                        *n,
                                        (active, reveal),
                                        (can_split, split),
                                    ),
                                    (_, Some(label)) => self.file_tab(
                                        ui,
                                        tab,
                                        label,
                                        (active, reveal),
                                        (can_split, split),
                                    ),
                                    (_, None) => None,
                                };
                                if let Some(a) = picked {
                                    action = Some(a);
                                }
                            }
                            scroll_while_dragging_tabs(ui);
                        });
                    });
                ui.add_space((strip_w - ui.min_rect().width()).max(0.0));
                if let Some(a) = new_tab_menu(ui) {
                    action = Some(a);
                }
                if let Some(picked) = self.tab_dropdown(ui, wi, &tabs, &labels, front) {
                    action = Some(match picked {
                        StripTab::Chat(chat) => StripAction::Show(chat.si),
                        StripTab::Terminal(id, _) => StripAction::ShowTerminal(id),
                        other => StripAction::File(other.tab(), FileTabAction::Show),
                    });
                }
            },
        );
        match action {
            Some(StripAction::Show(si)) => {
                self.select_session_in_workspace(wi, si);
                self.reveal_chat_view();
            }
            Some(StripAction::ShowTerminal(tab)) => self.show_terminal_tab(tab),
            Some(StripAction::Close(tab)) => self.request_close_tab(tab),
            Some(StripAction::CloseOthers(tab)) => {
                self.request_close_tabs(Command::close_others(tab));
            }
            Some(StripAction::CloseToRight(tab)) => {
                self.request_close_tabs(Command::close_to_right(tab));
            }
            Some(StripAction::Pin(tab, pinned)) => self.pin_tab(wi, tab, pinned),
            Some(StripAction::Reorder(tab, index)) => {
                self.apply_layout(wi, Command::Reorder { tab, index });
            }
            Some(StripAction::Move(tab, group, index)) => {
                self.apply_layout(wi, Command::Move { tab, group, index });
                self.show_tab(tab);
            }
            Some(StripAction::Split(tab)) => {
                self.apply_layout(wi, Command::Split(tab));
                self.show_tab(tab);
            }
            Some(StripAction::Merge) => self.merge_groups(),
            Some(StripAction::Rename(si)) => {
                let session = &self.conv.workspaces[wi].sessions[si];
                self.layouts.renaming = Some((session.chat_id, session.title.clone()));
            }
            Some(StripAction::CopyPath(path)) => ui.ctx().copy_text(path),
            Some(StripAction::MarkUnseen(si, unseen)) => {
                self.set_chat_unseen(self.session_key(wi, si), unseen);
            }
            Some(StripAction::NewChat) => {
                self.new_chat();
                self.reveal_chat_view();
            }
            Some(StripAction::NewTerminal) => self.open_terminal_tab(),
            Some(StripAction::NewFile) => self.new_untitled_file(),
            Some(StripAction::File(tab, action)) => self.file_tab_action(ui.ctx(), tab, action),
            Some(StripAction::Go(back)) => self.go_through_tabs(back),
            None => {}
        }
    }

    /// The focused group's strip, for tests that draw a strip alone.
    #[cfg(test)]
    pub(super) fn render_focused_tab_strip(&mut self, ui: &mut Ui) {
        if let Some(group) = self.active_layout().map(|layout| layout.active_group()) {
            self.render_tab_strip(ui, group);
        }
    }

    /// Back (`true`) or forward through the tabs the active worktree showed: the tab comes to
    /// the front as a click on it would bring it. A closed file, diff or commit comes back as a
    /// preview.
    pub(crate) fn go_through_tabs(&mut self, back: bool) {
        let wi = self.conv.active_workspace;
        let command = if back {
            super::layout::Command::Back
        } else {
            super::layout::Command::Forward
        };
        self.apply_layout(wi, command);
        if let Some((tab, _)) = self.front_tab() {
            self.show_tab(tab);
        }
    }

    /// One terminal tab: a terminal glyph, what runs in it, and ✕ (a pin when pinned). A middle
    /// click closes it too.
    fn terminal_tab(
        &self,
        ui: &mut Ui,
        wi: usize,
        tab: TabId,
        n: usize,
        (active, reveal): (bool, bool),
        splits: (bool, bool),
    ) -> Option<StripAction> {
        let title = self.terminal_tab_title(wi, tab, n);
        let font = FontId::proportional(FS_SMALL);
        let text_color = if active { c_text() } else { c_text_muted() };
        let galley = ui.painter().layout(
            title.clone(),
            font,
            text_color,
            TAB_MAX_W - ICON - GAP - CLOSE_W - TAB_PAD_X * 2.0,
        );
        let width = TAB_PAD_X * 2.0 + ICON + GAP + galley.size().x.min(TAB_MAX_W) + CLOSE_W;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, STRIP_H - 4.0), Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, &title)
        });
        if active && reveal {
            response.scroll_to_me(None);
        }
        let hovered = response.hovered() || response.context_menu_opened();
        let fill = if active {
            c_row_active()
        } else if hovered {
            c_row_hover()
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(RADIUS_ROW), fill);
        if active {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
                egui::vec2(rect.width() - 8.0, 2.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(1), c_accent());
        }
        let icon = egui::pos2(rect.left() + TAB_PAD_X + ICON / 2.0, rect.center().y);
        crate::ui::chrome::paint_icon_glyph(
            ui.painter(),
            icon,
            ICON_TERMINAL,
            FS_SMALL,
            text_color,
        );
        ui.painter().galley(
            egui::pos2(
                icon.x + ICON / 2.0 + GAP,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            text_color,
        );
        let close_rect = egui::Rect::from_center_size(
            egui::pos2(
                rect.right() - TAB_PAD_X / 2.0 - CLOSE_W / 2.0,
                rect.center().y,
            ),
            egui::vec2(CLOSE_W, CLOSE_W),
        );
        let pinned = self.tab_pinned(wi, tab);
        let mut action = if pinned {
            pin_button(ui, response.id.with("pin"), close_rect, &title, true)
                .clicked()
                .then_some(StripAction::Pin(tab, false))
        } else {
            let close = ui.interact(close_rect, response.id.with("close"), Sense::click());
            close.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Close")
            });
            if active || hovered || close.hovered() {
                let color = if close.hovered() {
                    c_text()
                } else {
                    c_text_muted()
                };
                crate::ui::chrome::paint_icon_glyph(
                    ui.painter(),
                    close_rect.center(),
                    ICON_CLOSE,
                    FS_SMALL,
                    color,
                );
            }
            (close.clicked() || response.middle_clicked()).then_some(StripAction::Close(tab))
        };
        if action.is_none() && response.clicked() {
            action = Some(StripAction::ShowTerminal(tab));
        }
        if let Some(dropped) = self.tab_drop(ui, &response, tab) {
            action = Some(dropped);
        }
        response.context_menu(|ui| {
            if let Some(picked) = tab_menu(ui, tab, pinned, splits) {
                action = Some(picked);
                ui.close();
            }
        });
        action
    }

    /// One chat tab: provider icon, status glyph, title and ✕ (a pin when pinned), its menu, and
    /// its inline rename field. A middle click closes it too.
    fn chat_tab(
        &mut self,
        ui: &mut Ui,
        wi: usize,
        tab: ChatTab,
        active: bool,
        reveal: bool,
        splits: (bool, bool),
    ) -> Option<StripAction> {
        let session = &self.conv.workspaces[wi].sessions[tab.si];
        let chat = session.chat_id;
        let title = sidebar_session_title_display(&session.title);
        let provider = session
            .config
            .as_ref()
            .map_or(self.conv.settings.active_provider, |c| c.provider);
        let status = self.chat_status(wi, tab.si);
        let glyph_w = if status == ChatStatus::Idle {
            0.0
        } else {
            GLYPH + GAP
        };
        // An unseen chat finished, failed or needs you while nobody looked: bold until it is.
        let unseen = self.chat_unseen(wi, tab.si);
        let font = if unseen {
            FontId::new(FS_SMALL, strong_font())
        } else {
            FontId::proportional(FS_SMALL)
        };
        let text_color = if active || unseen {
            c_text()
        } else {
            c_text_muted()
        };
        let galley = ui.painter().layout(
            title.clone(),
            font,
            text_color,
            TAB_MAX_W - ICON - GAP - glyph_w - CLOSE_W - TAB_PAD_X * 2.0,
        );
        let width =
            TAB_PAD_X * 2.0 + ICON + GAP + glyph_w + galley.size().x.min(TAB_MAX_W) + CLOSE_W;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, STRIP_H - 4.0), Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, &title)
        });
        if active && reveal {
            response.scroll_to_me(None);
        }
        let hovered = response.hovered() || response.context_menu_opened();
        let fill = if active {
            c_row_active()
        } else if hovered {
            c_row_hover()
        } else {
            egui::Color32::TRANSPARENT
        };
        let radius = CornerRadius::same(RADIUS_ROW);
        ui.painter().rect_filled(rect, radius, fill);
        if active {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
                egui::vec2(rect.width() - 8.0, 2.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(1), c_accent());
        }
        let icon = egui::Rect::from_center_size(
            egui::pos2(rect.left() + TAB_PAD_X + ICON / 2.0, rect.center().y),
            egui::vec2(ICON, ICON),
        );
        let tone = if active {
            IconTone::Active
        } else {
            IconTone::Subtle
        };
        paint_provider_icon(ui.ctx(), ui.painter(), icon, provider, tone);
        if glyph_w > 0.0 {
            let glyph = egui::Rect::from_center_size(
                egui::pos2(icon.right() + GAP + GLYPH / 2.0, rect.center().y),
                egui::vec2(GLYPH, GLYPH),
            );
            let response = ui.interact(glyph, ui.id().with(("tab_status", chat)), Sense::hover());
            paint_status_glyph(ui, response, status);
        }
        let text_left = icon.right() + GAP + glyph_w;

        if let Some((renaming, draft)) = self.layouts.renaming.as_mut()
            && *renaming == chat
        {
            let field = egui::Rect::from_min_max(
                egui::pos2(text_left, rect.top() + 3.0),
                egui::pos2(rect.right() - 4.0, rect.bottom() - 3.0),
            );
            match super::sidebar::session_rename_field(ui, field, draft) {
                Some(true) => {
                    let title = draft.clone();
                    self.layouts.renaming = None;
                    // Renaming the tab renames the chat.
                    let key = self.session_key(wi, tab.si);
                    self.rename_session(key, title);
                }
                Some(false) => self.layouts.renaming = None,
                None => {}
            }
            return None;
        }
        ui.painter().galley(
            egui::pos2(text_left, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
        let close_rect = egui::Rect::from_center_size(
            egui::pos2(
                rect.right() - TAB_PAD_X / 2.0 - CLOSE_W / 2.0,
                rect.center().y,
            ),
            egui::vec2(CLOSE_W, CLOSE_W),
        );
        let pinned = self.tab_pinned(wi, tab.tab);
        let mut action = if pinned {
            pin_button(ui, response.id.with("pin"), close_rect, &title, true)
                .clicked()
                .then_some(StripAction::Pin(tab.tab, false))
        } else {
            let close = ui.interact(close_rect, response.id.with("close"), Sense::click());
            close.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    format!("Close {title}"),
                )
            });
            if active || hovered || close.hovered() {
                let color = if close.hovered() {
                    c_text()
                } else {
                    c_text_muted()
                };
                crate::ui::chrome::paint_icon_glyph(
                    ui.painter(),
                    close_rect.center(),
                    ICON_CLOSE,
                    FS_SMALL,
                    color,
                );
            }
            (close.clicked() || response.middle_clicked()).then_some(StripAction::Close(tab.tab))
        };
        if action.is_none() && response.clicked() {
            action = Some(StripAction::Show(tab.si));
        }
        if let Some(dropped) = self.tab_drop(ui, &response, tab.tab) {
            action = Some(dropped);
        }
        let file = self.conv.workspaces[wi].sessions[tab.si]
            .session_file
            .clone();
        response.context_menu(|ui| {
            if let Some(picked) = tab_menu(ui, tab.tab, pinned, splits) {
                action = Some(picked);
                ui.close();
            }
            ui.separator();
            if ui.button("Rename…").clicked() {
                action = Some(StripAction::Rename(tab.si));
                ui.close();
            }
            let copy = ui.add_enabled(file.is_some(), egui::Button::new("Copy Path"));
            if copy.clicked()
                && let Some(file) = &file
            {
                action = Some(StripAction::CopyPath(file.clone()));
                ui.close();
            }
            copy.on_disabled_hover_text("This chat is saved once its first message is sent");
            // An owned chat is never unseen: its lead shows it.
            if !tab.view_only {
                let label = if unseen {
                    "Mark as Read"
                } else {
                    "Mark as Unread"
                };
                if ui.button(label).clicked() {
                    action = Some(StripAction::MarkUnseen(tab.si, !unseen));
                    ui.close();
                }
            }
        });
        action
    }

    /// "⌄": every tab of the strip, the one in front checked. Returns the tab picked.
    fn tab_dropdown(
        &self,
        ui: &mut Ui,
        wi: usize,
        tabs: &[StripTab],
        labels: &[Option<String>],
        front: Option<TabId>,
    ) -> Option<StripTab> {
        let mut picked = None;
        let button = egui::Button::new(
            egui::RichText::new("⌄")
                .size(FS_SMALL)
                .color(c_text_muted()),
        )
        .frame(false)
        .min_size(egui::vec2(DROPDOWN_W, STRIP_H - 4.0));
        egui::containers::menu::MenuButton::from_button(button)
            .ui(ui, |ui| {
                for (tab, label) in tabs.iter().zip(labels) {
                    let title = match (tab, label) {
                        (StripTab::Chat(chat), _) => sidebar_session_title_display(
                            &self.conv.workspaces[wi].sessions[chat.si].title,
                        ),
                        (StripTab::Terminal(id, n), _) => self.terminal_tab_title(wi, *id, *n),
                        (_, Some(label)) => label.clone(),
                        (_, None) => continue,
                    };
                    if ui
                        .add(egui::Button::selectable(Some(tab.tab()) == front, title))
                        .clicked()
                    {
                        picked = Some(tab.clone());
                        ui.close();
                    }
                }
            })
            .0
            .on_hover_text("All tabs");
        picked
    }
}

/// What a tab carries while it is dragged.
pub(super) struct TabDrag(pub(super) TabId);

impl OxiApp {
    /// Dragging tabs: `tab` starts a drag, or takes a dragged tab before or after itself,
    /// whichever half it is dropped on: one of its group and section (pinned or not), or any
    /// tab of the other group, which moves over. While a drop would move the tab, a line shows
    /// where it goes.
    fn tab_drop(&self, ui: &Ui, response: &egui::Response, tab: TabId) -> Option<StripAction> {
        if response.drag_started_by(egui::PointerButton::Primary) {
            response.dnd_set_drag_payload(TabDrag(tab));
        }
        let root = self.layout_root(self.conv.active_workspace);
        let layout = self.layouts.store.layout(&root)?;
        let group = layout.group_of(tab)?;
        let tabs = layout.group(group)?.tabs();
        let index = tabs.iter().position(|t| *t == tab)?;
        let pinned = layout.tab(tab)?.pinned();
        let pointer = ui.input(|input| input.pointer.interact_pos())?;
        let before = pointer.x < response.rect.center().x;
        let insertion = if before { index } else { index + 1 };
        let destination = |drag: &TabDrag| {
            if layout.group_of(drag.0).is_some_and(|g| g != group) {
                return Some(StripAction::Move(drag.0, group, insertion));
            }
            let from = tabs.iter().position(|t| *t == drag.0)?;
            let to = insertion - usize::from(from < insertion);
            let same_section = layout.tab(drag.0)?.pinned() == pinned;
            (from != to && same_section).then_some(StripAction::Reorder(drag.0, to))
        };
        if let Some(drag) = response.dnd_release_payload::<TabDrag>() {
            return destination(&drag);
        }
        if response
            .dnd_hover_payload::<TabDrag>()
            .is_some_and(|drag| destination(&drag).is_some())
        {
            let clip = ui.clip_rect();
            let x = if before {
                response.rect.left() + 1.0
            } else {
                response.rect.right() - 1.0
            };
            if clip.width() >= 2.0 {
                ui.painter().vline(
                    x.clamp(clip.left() + 1.0, clip.right() - 1.0),
                    response.rect.y_range().shrink(7.0),
                    egui::Stroke::new(2.0, c_accent()),
                );
            }
        }
        None
    }
}

/// While a tab is dragged near either end of the strip, the strip scrolls that way.
fn scroll_while_dragging_tabs(ui: &Ui) {
    if !egui::DragAndDrop::has_payload_of_type::<TabDrag>(ui.ctx()) {
        return;
    }
    let Some(pointer) = ui.input(|input| input.pointer.hover_pos()) else {
        return;
    };
    let clip = ui.clip_rect();
    if !clip.contains(pointer) {
        return;
    }
    const EDGE: f32 = 18.0;
    let left = (EDGE - (pointer.x - clip.left())).max(0.0);
    let right = (EDGE - (clip.right() - pointer.x)).max(0.0);
    if left != right {
        ui.scroll_with_delta_animation(
            egui::vec2((left - right) * 0.6, 0.0),
            egui::style::ScrollAnimation::none(),
        );
        ui.ctx().request_repaint();
    }
}

/// A pinned tab's pin, in its ✕'s place: a click unpins the tab. `glyph` false leaves the slot
/// to the caller's painting (a file's unsaved dot).
fn pin_button(
    ui: &mut Ui,
    id: egui::Id,
    slot: egui::Rect,
    title: &str,
    glyph: bool,
) -> egui::Response {
    let pin = ui.interact(slot, id, Sense::click());
    pin.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("Unpin {title}"),
        )
    });
    if pin.hovered() {
        ui.painter()
            .rect_filled(slot, CornerRadius::same(4), c_row_hover());
    }
    if glyph || pin.hovered() {
        crate::ui::chrome::paint_icon_glyph(
            ui.painter(),
            slot.center(),
            ICON_PIN,
            FS_TINY,
            if pin.hovered() {
                c_text()
            } else {
                c_text_muted()
            },
        );
    }
    pin.on_hover_text("Unpin")
}

/// The items every tab's menu starts with: the closes, Pin or Unpin, then Split Right (Move to
/// Other Group while split) and Merge Groups. A pinned tab can't be closed; the bulk closes
/// leave pinned tabs alone. `(can_split, split)`: whether the tab can go to the other group,
/// and whether there is one.
fn tab_menu(
    ui: &mut Ui,
    tab: TabId,
    pinned: bool,
    (can_split, split): (bool, bool),
) -> Option<StripAction> {
    let mut picked = None;
    if ui
        .add_enabled(!pinned, egui::Button::new("Close"))
        .on_disabled_hover_text("Unpin the tab to close it")
        .clicked()
    {
        picked = Some(StripAction::Close(tab));
    }
    if ui.button("Close Others").clicked() {
        picked = Some(StripAction::CloseOthers(tab));
    }
    if ui.button("Close to the Right").clicked() {
        picked = Some(StripAction::CloseToRight(tab));
    }
    ui.separator();
    if ui.button(if pinned { "Unpin" } else { "Pin" }).clicked() {
        picked = Some(StripAction::Pin(tab, !pinned));
    }
    ui.separator();
    let label = if split {
        "Move to Other Group"
    } else {
        "Split Right"
    };
    if ui
        .add_enabled(can_split, egui::Button::new(label))
        .on_disabled_hover_text("The only tab can't leave its group")
        .clicked()
    {
        picked = Some(StripAction::Split(tab));
    }
    if split && ui.button("Merge Groups").clicked() {
        picked = Some(StripAction::Merge);
    }
    picked
}

/// "+": a new chat, terminal or untitled file tab.
fn new_tab_menu(ui: &mut Ui) -> Option<StripAction> {
    let mut picked = None;
    let button = egui::Button::new(
        egui::RichText::new("+")
            .size(FS_SMALL)
            .color(c_text_muted()),
    )
    .frame(false)
    .min_size(egui::vec2(DROPDOWN_W, STRIP_H - 4.0));
    let shortcut = |key| super::commands::shortcut_label(eframe::egui::Modifiers::COMMAND, key);
    egui::containers::menu::MenuButton::from_button(button)
        .ui(ui, |ui| {
            let chat = egui::Button::new("Chat").shortcut_text(shortcut(egui::Key::N));
            if ui.add(chat).clicked() {
                picked = Some(StripAction::NewChat);
                ui.close();
            }
            let terminal = egui::Button::new("Terminal").shortcut_text(shortcut(egui::Key::T));
            if ui.add(terminal).clicked() {
                picked = Some(StripAction::NewTerminal);
                ui.close();
            }
            // ⌥⌘N on macOS only: Ctrl+Alt+N is AltGr+N on some layouts.
            let mut file = egui::Button::new("New File");
            if cfg!(target_os = "macos") {
                file = file.shortcut_text(super::commands::shortcut_label(
                    egui::Modifiers::COMMAND.plus(egui::Modifiers::ALT),
                    egui::Key::N,
                ));
            }
            if ui.add(file).clicked() {
                picked = Some(StripAction::NewFile);
                ui.close();
            }
        })
        .0
        .on_hover_text("New tab");
    picked
}

/// Takes ⌘⇧] / ⌘⇧[ (macOS) out of this frame's input: `Some(back)` steps the tabs.
pub(crate) fn take_tab_bracket(input: &mut egui::InputState) -> Option<bool> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let position = input
        .events
        .iter()
        .position(|e| bracket_step(e).is_some())?;
    bracket_step(&input.events.remove(position))
}

fn bracket_step(event: &egui::Event) -> Option<bool> {
    let egui::Event::Key {
        key,
        physical_key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    if !(modifiers.mac_cmd && modifiers.shift && !modifiers.alt && !modifiers.ctrl) {
        return None;
    }
    // Shift+] arrives as `}` on a US layout; the physical key is still `]`.
    match physical_key.unwrap_or(*key) {
        egui::Key::CloseBracket => Some(false),
        egui::Key::OpenBracket => Some(true),
        _ => None,
    }
}

/// Takes ⌘1–9 (Alt+1–9 elsewhere) out of this frame's input: the tab to select, 9 being the
/// last.
pub(crate) fn take_tab_digit(input: &mut egui::InputState) -> Option<usize> {
    let mac = cfg!(target_os = "macos");
    let position = input
        .events
        .iter()
        .position(|e| tab_digit(e, mac).is_some())?;
    tab_digit(&input.events.remove(position), mac)
}

fn tab_digit(event: &egui::Event, mac: bool) -> Option<usize> {
    let egui::Event::Key {
        key,
        physical_key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    let held = if mac {
        modifiers.mac_cmd && !modifiers.ctrl && !modifiers.alt && !modifiers.shift
    } else {
        modifiers.alt && !modifiers.ctrl && !modifiers.shift
    };
    if !held {
        return None;
    }
    super::file_explorer::digit(physical_key.unwrap_or(*key))
}

/// Back or forward at the left of the strip: a chevron, faint while there is nowhere to go.
fn nav_button(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(NAV_W, STRIP_H - 4.0), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hovered = enabled && response.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(RADIUS_ROW), c_row_hover());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let color = match (enabled, hovered) {
        (false, _) => c_text_faint(),
        (true, true) => c_text(),
        (true, false) => c_text_muted(),
    };
    crate::ui::chrome::paint_icon_glyph(ui.painter(), rect.center(), icon, FS_SMALL, color);
    response.on_hover_text(label)
}

#[cfg(test)]
mod tests {
    use super::{bracket_step, tab_digit};
    use eframe::egui::{Event, Key, Modifiers};

    fn press(key: Key, physical: Option<Key>, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: physical,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn tab_keys_leave_the_project_server_and_fold_digits_alone() {
        let cmd = Modifiers::MAC_CMD.plus(Modifiers::COMMAND);
        let mac = |key, modifiers| tab_digit(&press(key, None, modifiers), true);
        assert_eq!(mac(Key::Num3, cmd), Some(3));
        assert_eq!(mac(Key::Num3, Modifiers::CTRL), None, "⌃3 is project 3");
        assert_eq!(
            mac(Key::Num3, cmd.plus(Modifiers::CTRL)),
            None,
            "⌃⌘3 is server 3"
        );
        let other = |key, modifiers| tab_digit(&press(key, None, modifiers), false);
        assert_eq!(other(Key::Num9, Modifiers::ALT), Some(9));
        assert_eq!(other(Key::Num1, Modifiers::CTRL), None, "project 1");
        assert_eq!(
            other(Key::Num1, Modifiers::CTRL.plus(Modifiers::ALT)),
            None,
            "AltGr+1 types a character"
        );
        assert_eq!(
            other(Key::Num1, Modifiers::CTRL.plus(Modifiers::SHIFT)),
            None,
            "server 1"
        );

        let shifted = cmd.plus(Modifiers::SHIFT);
        // Shift+] arrives as `}` on a US layout; the physical key is still `]`.
        assert_eq!(
            bracket_step(&press(
                Key::CloseCurlyBracket,
                Some(Key::CloseBracket),
                shifted
            )),
            Some(false)
        );
        assert_eq!(
            bracket_step(&press(Key::OpenBracket, None, shifted)),
            Some(true)
        );
        assert_eq!(
            bracket_step(&press(Key::CloseBracket, None, cmd)),
            None,
            "⌘] is Indent"
        );
    }
}
