//! The centre's tab strip: the active worktree's tabs, chats, files, diffs, commits,
//! terminals and web pages alike. At the top of the centre it fills the window's title-bar band
//! (there is no chat header above it), clear of the window controls at either edge; its empty
//! space still drags the window. A strip below another group has its full width and does neither.
//!
//! A chat tab shows its chat's provider icon, status glyph and title, bold while the chat is
//! unseen; a file, untitled buffer, diff or commit tab its icon and label (see [`file_tab`]); a
//! terminal tab what runs in it, with a small dot on its icon while a program runs; a browser
//! tab its page's title, how many errors the page has, and a marker while an agent works in it.
//! The tab in front is highlighted. The strip scrolls sideways
//! when the tabs overflow; "+", right after the last tab, opens a new chat, terminal, browser
//! tab or untitled file, and "⌄" at the strip's right end lists every tab. A tab's ✕, a middle click or its menu's Close closes it; a closed chat is stopped and
//! archived. Every tab's menu also has Close Others, Close to the Right and Pin / Unpin. A pinned
//! tab sits first and shows a pin in place of its ✕ (a click unpins it); no close reaches it,
//! single or bulk. Dragging a tab moves it among its group's pinned or other tabs, or onto a
//! tab of the other group's strip. Every tab's menu splits its group, moves it to the other group
//! and merges groups (see `groups/menu.rs`). A chat tab's menu also renames the chat (one name for
//! both), copies its session file's path, or marks it read or unread; a terminal tab's renames
//! the tab, as a double click on it does, restarts its shell, or adds its output to a chat.

mod file_tab;
mod strip_tabs;
mod tab_shell;

use eframe::egui::{self, CornerRadius, FontId, Sense, Ui};

use super::OxiApp;
use super::add_to_chat::add_to_chat_label;
use super::agent_status::{GLYPH, paint_status_glyph};
use super::browser_tabs::PageMarks;
use super::chat_tabs::ChatTab;
use super::commands::{Action, AppAction};
use super::file_explorer::FileTabAction;
use super::layout::{ChatStatus, Command, GroupId, Layout, Side, TabId};
use super::layouts::Renaming;
use super::sidebar::{RenameEdit, rename_field};
use crate::theme::*;
use crate::ui::provider_icon::{IconTone, paint_provider_icon};
pub(crate) use strip_tabs::StripTab;
use tab_shell::{CornerClick, TabShell, label_job};

/// The strip fills the window's title-bar band, beside the window controls.
const STRIP_H: f32 = crate::ui::window_chrome::TITLEBAR_H;
/// A tab's height, centred in the strip.
const TAB_H: f32 = 26.0;
const TAB_MAX_W: f32 = 200.0;
const TAB_PAD_X: f32 = 10.0;
const ICON: f32 = 14.0;
const GAP: f32 = 6.0;
/// The least room a terminal tab's rename field gets: most titles are as short as "zsh".
const RENAME_W: f32 = 110.0;
/// Allocates the title-bar band at the top of the centre, draws its bottom line, and returns the
/// part of it clear of the window controls: the traffic lights, sidebar toggle and back / forward
/// at the window's left edge, the right sidebar's toggle at its right edge. Empty band space
/// stays a title bar on macOS.
pub(super) fn title_band(ui: &mut Ui) -> egui::Rect {
    use crate::ui::window_chrome::{RIGHT_CONTROLS_W, WINDOW_CONTROLS_W};
    let band = strip_band(ui);
    let window = ui.ctx().content_rect();
    let left = band
        .left()
        .max(window.left() + WINDOW_CONTROLS_W + STRIP_GAP)
        .min(band.right());
    let right = band.right().min(window.right() - RIGHT_CONTROLS_W);
    egui::Rect::from_min_max(
        egui::pos2(left, band.top()),
        egui::pos2(right.max(left), band.bottom()),
    )
}

/// Allocates a strip's band and draws its bottom line. All of it is the strip's, below another
/// group: no window control is there, and it drags no window.
fn strip_band(ui: &mut Ui) -> egui::Rect {
    let (_, band) = ui.allocate_space(egui::vec2(ui.available_width(), STRIP_H));
    ui.painter().hline(
        band.x_range(),
        band.bottom() - 0.5,
        egui::Stroke::new(1.0, c_border_subtle()),
    );
    band
}

/// The "+" button after the last tab and the all-tabs one at the right of the strip.
const MENU_BUTTON: egui::Vec2 = egui::vec2(24.0, 22.0);
/// The room between two tabs, between the strip's buttons, and at both ends of the strip.
const STRIP_GAP: f32 = 4.0;
/// The widest a tab's name is drawn in the all-tabs menu.
const TAB_LIST_W: f32 = 360.0;

/// How a tab of the strip is drawn this frame.
#[derive(Clone, Copy)]
struct TabState {
    /// It is its group's tab in front.
    active: bool,
    /// It came to the front since the strip was last drawn: scroll it into view.
    reveal: bool,
}

/// What a terminal or browser tab says about itself.
struct TitledLabel<'a> {
    icon: &'a str,
    title: &'a str,
    marks: PageMarks,
    /// A program runs in the terminal.
    running: bool,
}

/// Ctrl+Tab and ⌘⇧] / [: which way to step through the strip's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabStep {
    Next,
    Previous,
}

impl TabStep {
    /// Stepping back, as the stepping functions take it.
    pub(crate) fn back(self) -> bool {
        self == Self::Previous
    }
}

/// What the strip asks for this frame.
enum StripAction {
    Show(usize),
    /// A terminal or browser tab.
    ShowTab(TabId),
    /// A tab's ✕, middle click or Close.
    Close(TabId),
    CloseOthers(TabId),
    CloseToRight(TabId),
    /// Pin or Unpin; a pinned tab's pin unpins it.
    Pin(TabId, bool),
    /// A tab dropped at `index` of its group.
    Reorder(TabId, usize),
    /// A tab of another group dropped at `index` of this one.
    Move(TabId, GroupId, usize),
    /// Split Right / Split Down.
    SplitGroup(TabId, Side),
    /// Move to Other Group.
    MoveToOther(TabId),
    /// Merge into Other Group.
    MergeIntoOther(GroupId),
    /// Merge Groups / Merge All Groups.
    MergeAll,
    /// Rename a chat.
    Rename(usize),
    /// Rename a terminal tab.
    RenameTerminal(TabId),
    /// A terminal tab's Restart Shell.
    RestartTerminal(TabId),
    CopyPath(String),
    /// Mark as Read (`false`) or Mark as Unread (`true`).
    MarkUnseen(usize, bool),
    /// A terminal tab's Add to Chat.
    AddToChat(TabId),
    NewChat,
    NewTerminal,
    NewBrowserTab,
    NewFile,
    /// A file, untitled buffer, the scratchpad, a diff or a commit's tab.
    File(TabId, FileTabAction),
}

impl OxiApp {
    /// Draws the tabs of `group` of the active worktree, before its chat list has loaded
    /// nothing. `at_top` says whether the group is at the top of the centre, in the title-bar
    /// band.
    pub(super) fn render_tab_strip(&mut self, ui: &mut Ui, group: GroupId, at_top: bool) {
        let strip = if at_top {
            title_band(ui)
        } else {
            strip_band(ui)
        };
        let wi = self.conv.active_workspace;
        let Some(layout) = self.active_layout() else {
            return;
        };
        let Some(group_tabs) = layout.group(group).map(|g| g.tabs().to_vec()) else {
            return;
        };
        let front = layout.group(group).and_then(|g| g.active());
        let Some(mut tabs) = self.strip_tabs(wi) else {
            return;
        };
        tabs.retain(|tab| group_tabs.contains(&tab.tab()));
        if tabs.is_empty() {
            return;
        }
        let shown = front.map(|tab| (self.layout_root(wi), tab));
        let reveal = self.layouts.strip_shown.get(&group) != shown.as_ref();
        match shown {
            Some(shown) => self.layouts.strip_shown.insert(group, shown),
            None => self.layouts.strip_shown.remove(&group),
        };
        let labels = self.file_tab_labels(&tabs);
        let mut action = None;
        let mut strip_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("chat_tab_strip_band", group))
                .max_rect(strip)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        {
            let ui = &mut strip_ui;
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(STRIP_GAP);
            // "+" and "⌄", with room before, between and after them.
            let buttons_w = 2.0 * MENU_BUTTON.x + 3.0 * STRIP_GAP;
            // As wide as its tabs, so "+" follows the last; when they overflow, it scrolls.
            let strip_w = (ui.available_width() - buttons_w).max(0.0);
            let scrolled = egui::ScrollArea::horizontal()
                .id_salt(("chat_tab_strip", group))
                .max_width(strip_w)
                .content_margin(egui::Margin::ZERO)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                // Dragging a tab moves it; the strip scrolls near its ends meanwhile.
                .scroll_source(egui::scroll_area::ScrollSource {
                    drag: egui::scroll_area::DragScroll::Never,
                    ..Default::default()
                })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = STRIP_GAP;
                        let mut last_right = ui.cursor().left();
                        for (tab, label) in tabs.iter().zip(&labels) {
                            let state = TabState {
                                active: Some(tab.tab()) == front,
                                reveal,
                            };
                            let picked = match (tab, label) {
                                (StripTab::Chat(chat), _) => self.chat_tab(ui, wi, *chat, state),
                                (StripTab::Terminal(id, n), _) => {
                                    let title = self.terminal_tab_title(wi, *id, *n);
                                    let root = self.layout_root(wi);
                                    let label = TitledLabel {
                                        icon: ICON_TERMINAL,
                                        title: &title,
                                        marks: PageMarks::default(),
                                        running: self.terminal_tabs.shows_running(&root, *id),
                                    };
                                    self.titled_tab(ui, wi, tab, label, state)
                                }
                                (StripTab::Browser(id), _) => {
                                    let title = self.browser_tab_title(wi, *id);
                                    let label = TitledLabel {
                                        icon: ICON_GLOBE,
                                        title: &title,
                                        marks: self.browser_tabs.marks(&self.layout_root(wi), *id),
                                        running: false,
                                    };
                                    self.titled_tab(ui, wi, tab, label, state)
                                }
                                (_, Some(label)) => self.file_tab(ui, tab, label, state),
                                (_, None) => None,
                            };
                            if let Some(a) = picked {
                                action = Some(a);
                            }
                            last_right = ui.min_rect().right();
                        }
                        scroll_while_dragging_tabs(ui);
                        last_right
                    })
                    .inner
                });
            // Past the last tab, or past the strip's visible end once the tabs overflow.
            let tabs_end = scrolled.inner.min(scrolled.inner_rect.right());
            ui.add_space(STRIP_GAP);
            if let Some(a) = new_tab_menu(ui) {
                action = Some(a);
            }
            let dropdown_left = strip.right() - MENU_BUTTON.x - STRIP_GAP;
            ui.add_space((dropdown_left - ui.cursor().left()).max(0.0));
            if let Some(picked) = self.tab_dropdown(ui, wi, &tabs, &labels, front) {
                action = Some(match picked {
                    StripTab::Chat(chat) => StripAction::Show(chat.si),
                    StripTab::Terminal(id, _) | StripTab::Browser(id) => StripAction::ShowTab(id),
                    other => StripAction::File(other.tab(), FileTabAction::Show),
                });
            }
            // Half the gap after the last tab is that tab's own drop zone.
            let after_tabs = egui::Rect::from_min_max(
                egui::pos2(tabs_end + STRIP_GAP / 2.0, strip.top()),
                strip.max,
            );
            if let Some(dropped) = self.drop_after_last_tab(ui, group, after_tabs) {
                action = Some(dropped);
            }
        }
        drop(strip_ui);
        match action {
            Some(StripAction::Show(si)) => {
                self.select_session_in_workspace(wi, si);
                self.reveal_chat_view();
            }
            Some(StripAction::ShowTab(tab)) => self.show_tab(tab),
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
            Some(StripAction::SplitGroup(tab, side)) => self.split_tab(tab, side),
            Some(StripAction::MoveToOther(tab)) => {
                self.apply_layout(wi, Command::MoveToOther(tab));
                self.show_tab(tab);
            }
            Some(StripAction::MergeIntoOther(group)) => self.merge_into_other_group(group),
            Some(StripAction::MergeAll) => self.merge_groups(),
            Some(StripAction::Rename(si)) => {
                let session = &self.conv.workspaces[wi].sessions[si];
                self.layouts.renaming =
                    Some((Renaming::Chat(session.chat_id), session.title.clone()));
            }
            Some(StripAction::RenameTerminal(tab)) => self.start_terminal_rename(tab),
            Some(StripAction::RestartTerminal(tab)) => {
                self.request_terminal_restart(ui.ctx(), wi, tab);
            }
            Some(StripAction::CopyPath(path)) => ui.ctx().copy_text(path),
            Some(StripAction::MarkUnseen(si, unseen)) => {
                self.set_chat_unseen(self.session_key(wi, si), unseen);
            }
            Some(StripAction::AddToChat(tab)) => self.add_terminal_tab_to_chat(ui.ctx(), tab),
            Some(StripAction::NewChat) => {
                self.new_chat();
                self.reveal_chat_view();
            }
            Some(StripAction::NewTerminal) => self.open_terminal_tab(),
            Some(StripAction::NewBrowserTab) => self.new_browser_tab(),
            Some(StripAction::NewFile) => self.new_untitled_file(),
            Some(StripAction::File(tab, action)) => self.file_tab_action(ui.ctx(), tab, action),
            None => {}
        }
    }

    /// The focused group's strip, for tests that draw a strip alone.
    #[cfg(test)]
    pub(super) fn render_focused_tab_strip(&mut self, ui: &mut Ui) {
        if let Some(group) = self.active_layout().map(|layout| layout.active_group()) {
            self.render_tab_strip(ui, group, true);
        }
    }

    /// Go Back and Go Forward, at the right of the sidebar's header, or beside the sidebar
    /// toggle while the sidebar is hidden. Not over Settings, which is no stop on the way.
    pub(super) fn render_history_buttons(&mut self, ui: &mut Ui) {
        if self.conv.settings_page.open {
            return;
        }
        let store = &self.layouts.store;
        let can_go = [store.can_go(true), store.can_go(false)];
        if let Some(back) =
            crate::ui::window_chrome::history_buttons(ui, self.conv.sidebar.drawn_right, can_go)
        {
            self.go_through_tabs(back);
        }
    }

    /// Back (`true`) or forward through the tabs shown, in any worktree: the tab comes to the
    /// front as a click on it would bring it, its worktree with it. A closed file, diff or
    /// commit comes back as a preview.
    pub(crate) fn go_through_tabs(&mut self, back: bool) {
        // A click earlier this frame may have changed what is in front.
        self.watch_front_tab();
        let Some((root, command)) = self.layouts.store.go(back) else {
            return;
        };
        let Some(wi) = self.workspace_at(&root) else {
            return;
        };
        if wi != self.conv.active_workspace {
            self.select_workspace(wi);
            let host = crate::remote::host_of(&self.conv.workspaces[wi].root_path);
            if let Some(host) = host.map(str::to_owned) {
                self.ensure_remote_connected(&host);
            }
        }
        self.apply_layout(wi, command);
        if let Some((tab, _)) = self.front_tab() {
            self.show_tab(tab);
        }
    }

    /// One terminal or browser tab: its icon (with the running dot), its page's marks, its title,
    /// and ✕ (a pin when pinned), and a terminal's inline rename field. A middle click closes it
    /// too.
    fn titled_tab(
        &mut self,
        ui: &mut Ui,
        wi: usize,
        shown: &StripTab,
        TitledLabel {
            icon,
            title,
            marks,
            running,
        }: TitledLabel<'_>,
        state: TabState,
    ) -> Option<StripAction> {
        let tab = shown.tab();
        let text_color = if state.active {
            c_text()
        } else {
            c_text_muted()
        };
        let font = FontId::proportional(FS_SMALL);
        let errors = (marks.errors > 0).then(|| {
            let count = marks.errors.to_string();
            ui.painter()
                .layout_no_wrap(count, FontId::proportional(FS_TINY), c_error_fg())
        });
        let glyph_w = if marks.agent_active { GLYPH + GAP } else { 0.0 };
        let marks_w = glyph_w + errors.as_ref().map_or(0.0, |count| count.size().x + GAP);
        let galley = ui
            .painter()
            .layout_job(label_job(title, font, text_color, marks_w));
        let cut_short = galley.elided;
        let announced = match marks.errors {
            0 if running => format!("{title}, program running"),
            0 => title.to_owned(),
            1 => format!("{title}, 1 error"),
            n => format!("{title}, {n} errors"),
        };
        let renaming = self.renaming_terminal(wi, tab);
        let label_w = if renaming {
            galley.size().x.max(RENAME_W)
        } else {
            galley.size().x
        };
        let shell = TabShell::new(ui, marks_w + label_w, &announced, state);
        crate::ui::chrome::paint_icon_glyph(
            ui.painter(),
            shell.icon_center(),
            icon,
            FS_SMALL,
            text_color,
        );
        if running {
            let icon = egui::Rect::from_center_size(shell.icon_center(), egui::vec2(ICON, ICON));
            let response = ui.interact(icon, shell.response.id.with("running"), Sense::hover());
            paint_running_dot(ui, response);
        }
        let mut left = shell.after_icon();
        if marks.agent_active {
            let glyph = egui::Rect::from_center_size(
                egui::pos2(left + GLYPH / 2.0, shell.rect.center().y),
                egui::vec2(GLYPH, GLYPH),
            );
            let response = ui.interact(glyph, shell.response.id.with("agent"), Sense::hover());
            paint_status_glyph(ui, response, ChatStatus::Working);
            left += glyph_w;
        }
        if let Some(count) = errors {
            let next = left + count.size().x + GAP;
            shell.paint_label(ui, left, count, c_error_fg());
            left = next;
        }
        if renaming {
            self.terminal_rename_field(ui, shell.rename_area(left), tab);
            return None;
        }
        shell.paint_label(ui, left, galley, text_color);
        let pinned = self.tab_pinned(wi, tab);
        let mut action = shell
            .corner(ui, title, pinned, false)
            .map(|click| corner_action(click, tab, StripAction::Close(tab)));
        let mut response = shell.response;
        if cut_short {
            response = response.on_hover_text(title);
        }
        if action.is_none() && response.clicked() {
            let rename = response.double_clicked() && matches!(shown, StripTab::Terminal(..));
            action = Some(if rename {
                StripAction::RenameTerminal(tab)
            } else {
                StripAction::ShowTab(tab)
            });
        }
        if let Some(dropped) = self.tab_drop(ui, &response, tab, title) {
            action = Some(dropped);
        }
        crate::ui::chrome::context_menu(&response, |ui| {
            let picked = self.tab_menu(ui, tab, pinned).or_else(|| match shown {
                StripTab::Terminal(..) => self.terminal_tab_menu(ui, wi, tab),
                _ => None,
            });
            if let Some(picked) = picked {
                action = Some(picked);
                ui.close();
            }
        });
        action
    }

    /// A terminal tab's own menu items, after the ones every tab has.
    fn terminal_tab_menu(&self, ui: &mut Ui, wi: usize, tab: TabId) -> Option<StripAction> {
        ui.separator();
        if ui.button("Rename…").clicked() {
            return Some(StripAction::RenameTerminal(tab));
        }
        let root = self.layout_root(wi);
        let session = self.terminal_tabs.session(&root, tab);
        // An agent owns its terminal's command.
        if !self.is_agents_terminal(&root, tab)
            && ui
                .add_enabled(
                    self.terminal_tabs.tried_to_start(&root, tab),
                    egui::Button::new("Restart Shell"),
                )
                .on_disabled_hover_text("The tab's shell hasn't started")
                .clicked()
        {
            return Some(StripAction::RestartTerminal(tab));
        }
        let selected = session.is_some_and(|session| session.selected_text().is_some());
        ui.add_enabled(
            session.is_some(),
            egui::Button::new(add_to_chat_label(selected)),
        )
        .on_disabled_hover_text("The tab's shell hasn't started")
        .clicked()
        .then_some(StripAction::AddToChat(tab))
    }

    /// One chat tab: provider icon, status glyph, title and ✕ (a pin when pinned), its menu, and
    /// its inline rename field. A middle click closes it too.
    fn chat_tab(
        &mut self,
        ui: &mut Ui,
        wi: usize,
        tab: ChatTab,
        state: TabState,
    ) -> Option<StripAction> {
        let active = state.active;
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
        let galley = ui
            .painter()
            .layout_job(label_job(&title, font, text_color, glyph_w));
        let cut_short = galley.elided;
        let shell = TabShell::new(ui, glyph_w + galley.size().x, &title, state);
        let icon = egui::Rect::from_center_size(shell.icon_center(), egui::vec2(ICON, ICON));
        let tone = if active {
            IconTone::Active
        } else {
            IconTone::Subtle
        };
        paint_provider_icon(ui.ctx(), ui.painter(), icon, provider, tone);
        if glyph_w > 0.0 {
            let glyph = egui::Rect::from_center_size(
                egui::pos2(shell.after_icon() + GLYPH / 2.0, shell.rect.center().y),
                egui::vec2(GLYPH, GLYPH),
            );
            let response = ui.interact(glyph, ui.id().with(("tab_status", chat)), Sense::hover());
            paint_status_glyph(ui, response, status);
        }
        let text_left = shell.after_icon() + glyph_w;

        if let Some((renaming, draft)) = self.layouts.renaming.as_mut()
            && *renaming == Renaming::Chat(chat)
        {
            let field = shell.rename_area(text_left);
            match rename_field(ui, field, draft) {
                RenameEdit::Confirmed => {
                    let title = draft.clone();
                    self.layouts.renaming = None;
                    // Renaming the tab renames the chat.
                    let key = self.session_key(wi, tab.si);
                    self.rename_session(key, title);
                }
                RenameEdit::Cancelled | RenameEdit::Left => self.layouts.renaming = None,
                RenameEdit::Editing => {}
            }
            return None;
        }
        shell.paint_label(ui, text_left, galley, text_color);
        let pinned = self.tab_pinned(wi, tab.tab);
        let mut action = shell
            .corner(ui, &title, pinned, false)
            .map(|click| corner_action(click, tab.tab, StripAction::Close(tab.tab)));
        let mut response = shell.response;
        if cut_short {
            response = response.on_hover_text(&title);
        }
        if action.is_none() && response.clicked() {
            action = Some(StripAction::Show(tab.si));
        }
        if let Some(dropped) = self.tab_drop(ui, &response, tab.tab, &title) {
            action = Some(dropped);
        }
        let file = self.conv.workspaces[wi].sessions[tab.si]
            .session_file
            .clone();
        crate::ui::chrome::context_menu(&response, |ui| {
            if let Some(picked) = self.tab_menu(ui, tab.tab, pinned) {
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
        let button = menu_button(ui, ICON_ANGLE_DOWN, "All tabs");
        crate::ui::chrome::button_menu(&button).show(|ui| {
            ui.set_max_width(TAB_LIST_W);
            for (tab, label) in tabs.iter().zip(labels) {
                let title = match (tab, label) {
                    (StripTab::Chat(chat), _) => sidebar_session_title_display(
                        &self.conv.workspaces[wi].sessions[chat.si].title,
                    ),
                    (StripTab::Terminal(id, n), _) => self.terminal_tab_title(wi, *id, *n),
                    (StripTab::Browser(id), _) => self.browser_tab_title(wi, *id),
                    (_, Some(label)) => label.clone(),
                    (_, None) => continue,
                };
                let label: egui::WidgetText = match tab {
                    StripTab::Browser(_) => {
                        crate::ui::chrome::icon_label_job(ICON_GLOBE, &title, FS_SMALL, c_text())
                    }
                    _ => title.into(),
                };
                if ui
                    .add(egui::Button::selectable(Some(tab.tab()) == front, label).truncate())
                    .clicked()
                {
                    picked = Some(tab.clone());
                    ui.close();
                }
            }
        });
        picked
    }

    /// A tab dropped on `zone`, `group`'s strip past its last tab, goes last in that strip
    /// among its own section (pinned or not): a reorder in its own strip, a move from the other
    /// group's. While it would move the tab, a line shows after the last tab.
    fn drop_after_last_tab(
        &self,
        ui: &Ui,
        group: GroupId,
        zone: egui::Rect,
    ) -> Option<StripAction> {
        let drag = egui::DragAndDrop::payload::<TabDrag>(ui.ctx())?;
        let pointer = ui.input(|input| input.pointer.hover_pos())?;
        if !zone.contains(pointer) {
            return None;
        }
        let tab = drag.0;
        let layout = self.active_layout()?;
        let action = if layout.group_of(tab)? == group {
            let pinned = layout.tab(tab)?.pinned();
            let last_of_section = layout
                .group(group)?
                .tabs()
                .iter()
                .rev()
                .find(|t| layout.tab(**t).is_some_and(|t| t.pinned() == pinned));
            (last_of_section != Some(&tab)).then_some(StripAction::Reorder(tab, usize::MAX))?
        } else {
            StripAction::Move(tab, group, usize::MAX)
        };
        if ui.input(|input| input.pointer.any_released()) {
            egui::DragAndDrop::clear_payload(ui.ctx());
            return Some(action);
        }
        ui.painter().vline(
            zone.left(),
            zone.y_range().shrink((zone.height() - TAB_H) / 2.0 + 7.0),
            egui::Stroke::new(2.0, c_accent()),
        );
        None
    }
}

/// Marks the terminal icon in `response`'s rect as running a program: a small dot at its top
/// right, named for screen readers and explained on hover. A chat's status glyph is bigger and
/// sits after the icon.
fn paint_running_dot(ui: &Ui, response: egui::Response) {
    let center = response.rect.right_top() + egui::vec2(-0.5, 1.5);
    ui.painter().circle_filled(center, 2.5, c_accent());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Image, true, "Program running")
    });
    response.on_hover_text("A program is running in this terminal");
}

/// A semi-transparent copy of the tab at `rect`, named `label`, kept under the pointer where it
/// was grabbed, over everything else; the pointer is a grabbing hand meanwhile.
fn paint_dragged_tab(ui: &Ui, rect: egui::Rect, label: &str) {
    let Some(pointer) = ui.input(|input| input.pointer.hover_pos()) else {
        return;
    };
    let grabbed = ui
        .input(|input| input.pointer.press_origin())
        .unwrap_or(rect.center());
    let ghost = rect.translate(pointer - grabbed);
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("dragged_tab"),
    ));
    painter.rect(
        ghost,
        egui::CornerRadius::same(RADIUS_CHIP),
        c_bg_elevated().gamma_multiply(0.85),
        egui::Stroke::new(1.0, c_border_subtle()),
        egui::StrokeKind::Inside,
    );
    let color = c_text().gamma_multiply(0.85);
    let galley = painter.layout_job(label_job(label, FontId::proportional(FS_SMALL), color, 0.0));
    let at = egui::pos2(
        ghost.left() + TAB_PAD_X,
        ghost.center().y - galley.size().y / 2.0,
    );
    painter.galley(at, galley, color);
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
}

/// What a tab carries while it is dragged.
pub(super) struct TabDrag(pub(super) TabId);

impl OxiApp {
    /// Dragging tabs: `tab` starts a drag, or takes a dragged tab before or after itself,
    /// whichever half it is dropped on: one of its group and section (pinned or not), or any
    /// tab of the other group, which moves over. While a drop would move the tab, a line shows
    /// where it goes. A copy of the dragged tab, named `label`, follows the pointer.
    fn tab_drop(
        &self,
        ui: &Ui,
        response: &egui::Response,
        tab: TabId,
        label: &str,
    ) -> Option<StripAction> {
        if response.drag_started_by(egui::PointerButton::Primary) {
            response.dnd_set_drag_payload(TabDrag(tab));
        }
        if egui::DragAndDrop::payload::<TabDrag>(ui.ctx()).is_some_and(|drag| drag.0 == tab) {
            paint_dragged_tab(ui, response.rect, label);
        }
        let root = self.layout_root(self.conv.active_workspace);
        let layout = self.layouts.store.layout(&root)?;
        let group = layout.group_of(tab)?;
        let tabs = layout.group(group)?.tabs();
        let index = tabs.iter().position(|t| *t == tab)?;
        let pinned = layout.tab(tab)?.pinned();
        // A tab takes drops over itself and half the gap on either side, so the strip has no
        // dead space between tabs; never where the scrolled strip hides it.
        let drag = egui::DragAndDrop::payload::<TabDrag>(ui.ctx())?;
        let pointer = ui.input(|input| input.pointer.hover_pos())?;
        let half_gap = STRIP_GAP / 2.0;
        let view = ui.clip_rect();
        let zone = response
            .rect
            .expand2(egui::vec2(half_gap, 0.0))
            .intersect(view.expand2(egui::vec2(half_gap, 0.0)));
        // Half-open, so the point midway between two tabs belongs to one of them.
        if !zone.contains(pointer) || pointer.x >= zone.right() {
            return None;
        }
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
        if ui.input(|input| input.pointer.any_released()) {
            egui::DragAndDrop::clear_payload(ui.ctx());
            return destination(&drag);
        }
        if destination(&drag).is_some() {
            // In the middle of the gap the tab would land in, reaching into the strip's end
            // gaps when the tab sits at the scrolled view's edge.
            let x = if before {
                response.rect.left() - half_gap
            } else {
                response.rect.right() + half_gap
            };
            // Set, not narrowed: `with_clip_rect` would keep it inside the scrolled view.
            let mut painter = ui.painter().clone();
            painter.set_clip_rect(view.expand2(egui::vec2(STRIP_GAP, 0.0)));
            painter.vline(
                x.clamp(view.left() - half_gap, view.right() + half_gap),
                response.rect.y_range().shrink(7.0),
                egui::Stroke::new(2.0, c_accent()),
            );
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

/// What a click on a tab's corner asks: `close`, or unpinning `tab`.
fn corner_action(click: CornerClick, tab: TabId, close: StripAction) -> StripAction {
    match click {
        CornerClick::Close => close,
        CornerClick::Unpin => StripAction::Pin(tab, false),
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

impl OxiApp {
    /// The items every tab's menu starts with: the closes, Pin or Unpin, then what it does with
    /// the groups. A pinned tab can't be closed; the bulk closes leave pinned tabs alone.
    fn tab_menu(&self, ui: &mut Ui, tab: TabId, pinned: bool) -> Option<StripAction> {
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
        for (label, side) in [("Split Right", Side::Right), ("Split Down", Side::Bottom)] {
            let refusal = self.split_refusal(tab, side);
            let split = ui.add_enabled(refusal.is_none(), egui::Button::new(label));
            if split.clicked() {
                picked = Some(StripAction::SplitGroup(tab, side));
            }
            if let Some(why) = refusal {
                split.on_disabled_hover_text(why);
            }
        }
        let split = self.active_layout().is_some_and(Layout::is_split);
        if split && ui.button("Move to Other Group").clicked() {
            picked = Some(StripAction::MoveToOther(tab));
        }
        if self.offers(Action::Run(AppAction::MergeGroups)) && ui.button("Merge Groups").clicked() {
            picked = Some(StripAction::MergeAll);
        }
        if self.offers(Action::Run(AppAction::MergeAllGroups)) {
            if ui.button("Merge into Other Group").clicked() {
                let group = self.active_layout().and_then(|l| l.group_of(tab));
                picked = group.map(StripAction::MergeIntoOther);
            }
            if ui.button("Merge All Groups").clicked() {
                picked = Some(StripAction::MergeAll);
            }
        }
        picked
    }
}

/// "+", after the last tab: a new chat, terminal, browser or untitled file tab.
fn new_tab_menu(ui: &mut Ui) -> Option<StripAction> {
    let mut picked = None;
    let button = menu_button(ui, ICON_PLUS, "New tab");
    let shortcut = |key| super::commands::shortcut_label(eframe::egui::Modifiers::COMMAND, key);
    crate::ui::chrome::button_menu(&button).show(|ui| {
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
        let browser = egui::Button::new("Browser").shortcut_text(super::commands::shortcut_label(
            egui::Modifiers::COMMAND
                .plus(egui::Modifiers::ALT)
                .plus(egui::Modifiers::SHIFT),
            egui::Key::B,
        ));
        if ui.add(browser).clicked() {
            picked = Some(StripAction::NewBrowserTab);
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
    });
    picked
}

/// A framed button at the right of the strip that opens a menu.
fn menu_button(ui: &mut Ui, icon: &str, label: &str) -> egui::Response {
    let response = crate::ui::chrome::icon_button_framed(ui, icon, MENU_BUTTON, false);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response.on_hover_text(label)
}

/// Takes ⌘⇧] / ⌘⇧[ (macOS) out of this frame's input: the step through the tabs it asks for.
pub(crate) fn take_tab_bracket(input: &mut egui::InputState) -> Option<TabStep> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let position = input
        .events
        .iter()
        .position(|e| bracket_step(e).is_some())?;
    bracket_step(&input.events.remove(position))
}

pub(super) fn bracket_step(event: &egui::Event) -> Option<TabStep> {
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
        egui::Key::CloseBracket => Some(TabStep::Next),
        egui::Key::OpenBracket => Some(TabStep::Previous),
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

pub(super) fn tab_digit(event: &egui::Event, mac: bool) -> Option<usize> {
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

#[cfg(test)]
mod tests {
    use super::{TabStep, bracket_step, tab_digit};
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
            Some(TabStep::Next)
        );
        assert_eq!(
            bracket_step(&press(Key::OpenBracket, None, shifted)),
            Some(TabStep::Previous)
        );
        assert_eq!(
            bracket_step(&press(Key::CloseBracket, None, cmd)),
            None,
            "⌘] is Indent"
        );
    }
}
