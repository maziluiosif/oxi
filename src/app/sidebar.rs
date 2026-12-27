//! Sidebar: workspace list and session rows. Chat search and History are the right sidebar's
//! (`chat_history.rs`).

mod inbox;
pub(super) mod navigation;
mod projects;
pub(super) mod stepping;
mod workspace_list;

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, RichText, ScrollArea, Sense, Stroke, Ui,
};

use crate::theme::*;

use super::OxiApp;
use projects::{ProjectDrag, ProjectSlot};

/// What the sidebar's 8 px of padding leaves for the list's scroll bar: the strip that resizes the
/// sidebar reaches into it.
const SCROLLBAR_ROOM: f32 = 8.0 - SIDEBAR_RESIZE_SEP_W / 2.0;
pub(super) use workspace_list::{RenameEdit, rename_field};

impl OxiApp {
    /// Sidebar list and controls.
    pub(crate) fn render_sidebar(&mut self, ui: &mut Ui) {
        ui.set_min_width(ui.max_rect().width());
        self.poll_sidebar_branches(ui.ctx());
        self.sidebar_follow_active_project();
        // The clip rect is the whole column, margins included.
        let hold = ui.rect_contains_pointer(ui.clip_rect())
            || egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx());
        self.hold_sidebar_order(hold);

        self.render_assistant_row(ui);
        ui.add_space(SPACE_SM);

        if let Some(notice) = self.conv.sidebar.notice.clone() {
            use super::state::NoticeDoes;
            use crate::ui::chrome::NoticeOutcome;
            let action = super::state::NoticeAction::for_notice(
                self.conv.sidebar.notice_action.as_ref(),
                &notice,
            );
            let outcome = crate::ui::chrome::dismissible_notice_with_action(
                ui,
                "sidebar_notice",
                &notice,
                action.as_ref().map(|a| a.label),
            );
            if outcome == NoticeOutcome::Action
                && let Some(action) = action
            {
                match action.does {
                    NoticeDoes::Open(path) => crate::os_open::open_path(&path),
                    NoticeDoes::Reveal(path) => crate::os_open::reveal_path(&path),
                    NoticeDoes::ShowHistory => self.show_all_history(),
                }
            }
            if outcome != NoticeOutcome::Shown {
                self.conv.sidebar.notice = None;
                self.conv.sidebar.notice_action = None;
            }
            ui.add_space(8.0);
        }

        ScrollArea::vertical()
            .id_salt("sidebar_main_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
            .show_in_padding(ui, SCROLLBAR_ROOM, |ui| {
                self.render_sidebar_session_list(ui);
            });
        // Drawn this frame, or not listed at all (a hidden worker's work tree).
        self.conv.sidebar.reveal_active = false;
        self.render_project_drag_preview(ui.ctx());
        // No History entry here: it is the right sidebar's (⌘⇧H). No Settings entry here: the
        // status bar's gear is always there, even with the
        // sidebar hidden, and a second one only added a row.

        // The outer sidebar allocation already owns the full fixed width/height. Expanding
        // again from content made Conversations report a subtly different size than Explorer.
    }

    fn render_sidebar_session_list(&mut self, ui: &mut Ui) {
        // Workspace headers sit a step above the chat rows' default size, matching
        // the app-wide type scale (theme.rs) so it still tracks the UI density zoom.
        #[cfg(test)]
        self.conv.sidebar.drawn_stops.clear();

        let active_remote = self.conv.servers.active.host().map(str::to_string);
        // Only the hidden scratch workspace, or nothing but the assistant's.
        let no_projects = (self.conv.no_workspace && self.conv.workspaces.len() == 1)
            || (0..self.conv.workspaces.len()).all(|wi| self.is_assistant_workspace(wi));
        if active_remote.is_none() && no_projects {
            self.render_projects_header(ui, false, false);
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new("No projects yet. Open a folder to start.")
                    .size(FS_SMALL)
                    .color(c_text_muted()),
            );
            ui.add_space(6.0);
            if crate::ui::chrome::primary_button(ui, "Open folder…").clicked() {
                self.open_workspace_folder();
            }
            if crate::ui::chrome::ghost_button(ui, "Start a general chat", false)
                .on_hover_text("A chat that isn't about any project, run in ~/oxi-general")
                .clicked()
            {
                self.new_general_chat();
            }
            return;
        }
        if self.render_sidebar_inbox(ui) {
            return;
        }
        let tops = self.sidebar_projects();
        if tops.is_empty()
            && let Some(host) = active_remote
        {
            let name = self.conv.servers.display_name(&host);
            let conn = self.remote.state(&host);
            self.render_projects_header(ui, false, false);
            ui.add_space(12.0);
            match conn {
                Some(crate::remote::client::ConnState::Connecting) => {
                    ui.horizontal(|ui| {
                        crate::theme::small_spinner(ui);
                        ui.label(
                            RichText::new(format!("Connecting to {name}…"))
                                .size(FS_SMALL)
                                .color(c_text_muted()),
                        );
                    });
                }
                Some(crate::remote::client::ConnState::Failed(err)) => {
                    ui.label(
                        RichText::new(format!("Could not reach {name}"))
                            .size(FS_SMALL)
                            .color(c_error_fg()),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).size(FS_TINY).color(c_text_muted()));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if crate::ui::chrome::primary_button(ui, "Retry").clicked() {
                            self.retry_remote_host(&host);
                        }
                        if crate::ui::chrome::ghost_button(ui, "Server settings", false).clicked() {
                            self.open_settings_for(super::servers::SettingsScope::Server(
                                super::servers::ServerScope::remote(host.clone()),
                            ));
                        }
                        if crate::ui::chrome::ghost_button(ui, "This computer", false).clicked() {
                            self.switch_server(super::servers::ServerScope::Local);
                        }
                    });
                }
                _ => {
                    ui.label(
                        RichText::new(format!("No folders open on {name} yet."))
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                    );
                    ui.add_space(8.0);
                    if crate::ui::chrome::primary_button(ui, &format!("Open folder on {name}…"))
                        .clicked()
                    {
                        self.open_remote_dialog_for(&host);
                    }
                    ui.add_space(4.0);
                    if crate::ui::chrome::ghost_button(ui, "Server settings", false).clicked() {
                        self.open_settings_for(super::servers::SettingsScope::Server(
                            super::servers::ServerScope::remote(host),
                        ));
                    }
                }
            }
            return;
        }
        let dragging = egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx());
        let any_pinned = tops.iter().any(|&wi| self.project_is_pinned(wi));
        // One list under one title: pinned projects in drag order, then the others, sorted.
        let title = self.render_projects_header(ui, !tops.is_empty(), dragging && !any_pinned);
        if self.projects_header_drop(ui, title) {
            return;
        }
        // Where the unpinned projects start.
        let mut unpinned_top = None;
        // The active project's header row and where its block ends, for the sticky copy.
        let mut sticky = None;
        for &wi in &tops {
            let pinned = self.project_is_pinned(wi);
            if unpinned_top.is_none() && !pinned {
                if any_pinned && self.render_pinned_drop_end(ui) {
                    return;
                }
                unpinned_top = Some(ui.cursor().min.y);
            }
            let children = self.sidebar_worktrees(wi);
            let top = ui.cursor().min;
            let width = ui.available_width();
            #[cfg(test)]
            let drawn_before = self.conv.sidebar.drawn_stops.len();
            if self.render_sidebar_workspace(ui, wi, None, false, &children) {
                return;
            }
            // A project row with no chats under it is a stop of its own (`sidebar_stops`).
            #[cfg(test)]
            if self.conv.sidebar.drawn_stops.len() == drawn_before {
                self.conv
                    .sidebar
                    .drawn_stops
                    .push(stepping::SidebarStop::Project(wi));
            }
            // A pinned project's header row takes drops above it; the chats under it, if
            // unfolded, take drops after it, so it never has to be folded first.
            let chats = egui::Rect::from_min_max(
                top + egui::vec2(0.0, 1.0 + SIDEBAR_ROW_H),
                egui::pos2(top.x + width, ui.cursor().min.y),
            );
            if dragging
                && pinned
                && chats.height() > 4.0
                && self.project_drop_after_block(ui, wi, chats)
            {
                return;
            }
            if self.sidebar_top_project(self.conv.active_workspace) == wi {
                // `render_sidebar_workspace` leads with 1px of space before the header row.
                let header = egui::Rect::from_min_size(
                    top + egui::vec2(0.0, 1.0),
                    egui::vec2(width, SIDEBAR_ROW_H),
                );
                sticky = Some((wi, header, ui.cursor().min.y));
            }
        }
        if unpinned_top.is_none() && any_pinned && self.render_pinned_drop_end(ui) {
            return;
        }
        let unpinned_top = unpinned_top.unwrap_or(ui.cursor().min.y);
        if self.unpinned_projects_drop(ui, unpinned_top) {
            return;
        }
        self.project_drag_autoscroll(ui);
        if let Some((wi, header, block_bottom)) = sticky {
            self.render_sticky_project_header(ui, wi, header, block_bottom);
        }
    }

    /// Linked checkout `wi` of workspace `parent`, indented under it with a tree guide.
    fn render_sidebar_worktree_child(
        &mut self,
        ui: &mut egui::Ui,
        wi: usize,
        parent: usize,
        parent_folded: bool,
    ) -> bool {
        let mut sidebar_changed = false;
        ui.horizontal(|ui| {
            let (guide, _) = ui.allocate_exact_size(egui::vec2(16.0, 22.0), Sense::hover());
            ui.painter().line_segment(
                [
                    guide.left_top() + egui::vec2(8.0, 0.0),
                    guide.left_bottom() + egui::vec2(8.0, 0.0),
                ],
                Stroke::new(1.0, c_border_subtle()),
            );
            ui.painter().line_segment(
                [
                    guide.left_center() + egui::vec2(8.0, 0.0),
                    guide.right_center(),
                ],
                Stroke::new(1.0, c_border_subtle()),
            );
            ui.vertical(|ui| {
                sidebar_changed =
                    self.render_sidebar_workspace(ui, wi, Some(parent), parent_folded, &[]);
            });
        });
        sidebar_changed
    }
}

/// Where a chat sorts in its list: pinned ones lead, archived ones (listed only in History)
/// trail.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum SidebarGroup {
    Pinned,
    Chats,
    Archived,
}

impl SidebarGroup {
    /// The group of chat `si` of `ws`, `pinned` as [`OxiApp::chat_pinned`] says.
    fn of(ws: &super::state::Workspace, si: usize, pinned: bool) -> Self {
        match &ws.sessions[si].session_file {
            Some(file) if ws.archived.contains(file) => Self::Archived,
            _ if pinned => Self::Pinned,
            _ => Self::Chats,
        }
    }
}

impl OxiApp {
    /// Ctrl+Tab / Ctrl+Shift+Tab: the next or previous chat of the active workspace, in the
    /// order the sidebar lists them, wrapping around.
    pub(crate) fn cycle_chat(&mut self, back: bool) {
        if self.no_project_open() {
            return;
        }
        let wi = self.conv.active_workspace;
        let Some(workspace) = self.conv.workspaces.get(wi) else {
            return;
        };
        let order: Vec<usize> = self
            .sidebar_session_order(wi)
            .into_iter()
            .map(|(si, _)| si)
            .filter(|&si| !self.sidebar_hides_placeholder(wi, si))
            .collect();
        let Some(next) = stepping::stepped(&order, workspace.active, back) else {
            return;
        };
        self.select_session_in_workspace(wi, next);
        self.reveal_chat_view();
    }
}

/// A narrow icon button that opens a menu, highlighted while its menu is open.
pub(super) fn menu_toggle(
    ui: &mut Ui,
    size: egui::Vec2,
    icon: &str,
    label: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let radius = CornerRadius::same(RADIUS_CHIP);
    if open || resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(
            rect,
            radius,
            if open { c_row_active() } else { c_row_hover() },
        );
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &resp, radius);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::new(FS_TINY, icon_font()),
        if open || resp.hovered() {
            c_accent()
        } else {
            c_text_muted()
        },
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}
