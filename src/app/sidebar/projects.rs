//! Project sections: Pinned (in drag order) and Projects; how projects, work trees and chats
//! sort (by date created or last activity), labels and the workspace actions.
//!
//! Order and pins are display only. Running chats, pending actions and every `SessionKey`
//! address a workspace by its index in `conv.workspaces`, so that vector and each workspace's
//! `sessions` are never reordered; the sidebar sorts its rows from `settings.pinned_projects`
//! and `settings.sidebar_sort`.

use std::cmp::Reverse;
use std::time::SystemTime;

use super::super::state::{HeldSidebarOrder, Workspace};
use super::*;
use crate::settings::SidebarSort;

/// Where [`OxiApp::place_pinned_project`] puts a project among the pinned ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ProjectSlot {
    Start,
    End,
    Before(String),
    After(String),
}

/// Drag payload of a project row being moved: reordered among the pinned projects, or
/// pinned or unpinned.
#[derive(Clone)]
pub(super) struct ProjectDrag {
    pub root: String,
    pub label: String,
    pub pinned: bool,
}

/// One of the sidebar's two project sections.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum ProjectSection {
    Pinned,
    Projects,
}

/// The main workspace each linked checkout is drawn under (`None` for top-level rows).
pub(super) fn sidebar_parents(workspaces: &[Workspace]) -> Vec<Option<usize>> {
    workspaces
        .iter()
        .map(|ws| {
            ws.worktree.as_ref().and_then(|info| {
                workspaces.iter().position(|candidate| {
                    candidate.worktree.is_none()
                        && std::path::Path::new(&candidate.root_path).starts_with(&info.main_root)
                })
            })
        })
        .collect()
}

/// Sidebar rows in display order, each with the project it is drawn under. Pinned projects
/// come first in pin order, then the others in `unpinned` order (sorted, or held while the
/// pointer is over the sidebar), then any missing from it in the order they were added;
/// linked checkouts follow their main workspace.
pub(super) fn sidebar_workspace_order(
    workspaces: &[Workspace],
    pinned: &[String],
    unpinned: &[String],
) -> Vec<(usize, Option<usize>)> {
    let parents = sidebar_parents(workspaces);
    let rank = |wi: usize| {
        let root = &workspaces[wi].root_path;
        match pinned.iter().position(|r| r == root) {
            Some(at) => (0, at),
            None => (
                1,
                unpinned
                    .iter()
                    .position(|r| r == root)
                    .unwrap_or(usize::MAX),
            ),
        }
    };
    let mut tops: Vec<usize> = (0..workspaces.len())
        .filter(|&wi| parents[wi].is_none())
        .collect();
    // Stable: projects missing from `unpinned` keep the order they were added in.
    tops.sort_by_key(|&wi| rank(wi));
    let mut order = Vec::with_capacity(workspaces.len());
    for wi in tops {
        order.push((wi, None));
        order.extend(
            parents
                .iter()
                .enumerate()
                .filter(|(_, parent)| **parent == Some(wi))
                .map(|(child, _)| (child, Some(wi))),
        );
    }
    order
}

/// Roots ordered newest `time` first, rows with no time last. Ties keep their given order.
pub(super) fn newest_first(mut rows: Vec<(String, Option<SystemTime>)>) -> Vec<String> {
    rows.sort_by_key(|(_, time)| Reverse(*time));
    rows.into_iter().map(|(root, _)| root).collect()
}

/// `added_at` (Unix seconds) as a time.
fn added_time(added_at: Option<i64>) -> Option<SystemTime> {
    let secs = u64::try_from(added_at?).ok()?;
    Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs))
}

/// When a chat was made: the time its file is named after (`session-<nanos>.jsonl`, named on
/// its first save), its last change for a file named otherwise (an imported one), and now
/// for one not saved yet.
pub(super) fn chat_created(session: &crate::model::Session) -> SystemTime {
    let Some(file) = &session.session_file else {
        return SystemTime::now();
    };
    std::path::Path::new(file)
        .file_stem()
        .and_then(|stem| stem.to_str()?.strip_prefix("session-")?.parse::<u64>().ok())
        .map_or(session.modified, |nanos| {
            SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(nanos)
        })
}

/// Where `id` sits in a `held` order: rows it has never seen (or with no id) first, at 0,
/// then held rows in held order. A stable sort by this keeps the live order among new rows.
fn held_rank(held: &[String], id: Option<&str>) -> usize {
    id.and_then(|id| held.iter().position(|h| h == id))
        .map_or(0, |at| at + 1)
}

/// `section` (root paths in display order) with `root` moved to `slot`.
fn placed(mut section: Vec<String>, root: &str, slot: &ProjectSlot) -> Vec<String> {
    section.retain(|r| r != root);
    let at = match slot {
        ProjectSlot::Start => 0,
        ProjectSlot::End => section.len(),
        ProjectSlot::Before(target) => section
            .iter()
            .position(|r| r == target)
            .unwrap_or(section.len()),
        ProjectSlot::After(target) => section
            .iter()
            .position(|r| r == target)
            .map_or(section.len(), |at| at + 1),
    };
    section.insert(at, root.to_owned());
    section
}

impl OxiApp {
    pub(crate) fn sidebar_order(&self) -> Vec<(usize, Option<usize>)> {
        let sorted;
        let unpinned = match &self.conv.sidebar.held_order {
            Some(held) => &held.projects,
            None => {
                sorted = self.sorted_unpinned_projects();
                &sorted
            }
        };
        sidebar_workspace_order(
            &self.conv.workspaces,
            &self.conv.settings.pinned_projects,
            unpinned,
        )
    }

    /// The unpinned project roots in the order `settings.sidebar_sort` puts them.
    fn sorted_unpinned_projects(&self) -> Vec<String> {
        let parents = sidebar_parents(&self.conv.workspaces);
        let projects = (0..self.conv.workspaces.len())
            .filter(|&wi| parents[wi].is_none() && !self.project_is_pinned(wi))
            .map(|wi| {
                let workspace = &self.conv.workspaces[wi];
                let time = match self.conv.settings.sidebar_sort {
                    SidebarSort::DateCreated => added_time(workspace.added_at),
                    SidebarSort::LastActivity => (0..parents.len())
                        .filter(|&w| w == wi || parents[w] == Some(wi))
                        .filter_map(|w| self.sidebar_row_activity(w))
                        .max(),
                };
                (workspace.root_path.clone(), time)
            })
            .collect();
        newest_first(projects)
    }

    /// Project `wi`'s work trees (`children`) in the order `settings.sidebar_sort` puts them.
    fn sorted_worktrees(&self, children: &[usize]) -> Vec<usize> {
        let mut children = children.to_vec();
        children.sort_by_cached_key(|&child| {
            Reverse(match self.conv.settings.sidebar_sort {
                SidebarSort::DateCreated => added_time(self.conv.workspaces[child].added_at),
                SidebarSort::LastActivity => self.sidebar_row_activity(child),
            })
        });
        children
    }

    /// The chats of checkout `wi` in sidebar order, each with its group: pinned first, then
    /// the rest, then archived ones (listed only in History and search). Within a group,
    /// newest first by `settings.sidebar_sort`, or as held under the pointer.
    pub(super) fn sidebar_session_order(&self, wi: usize) -> Vec<(usize, SidebarGroup)> {
        let ws = &self.conv.workspaces[wi];
        let mut order: Vec<(usize, SidebarGroup)> = (0..ws.sessions.len())
            .map(|si| (si, SidebarGroup::of(ws, si)))
            .collect();
        let sort = self.conv.settings.sidebar_sort;
        order.sort_by_cached_key(|&(si, group)| {
            let session = &ws.sessions[si];
            let time = match sort {
                SidebarSort::DateCreated => chat_created(session),
                SidebarSort::LastActivity => session.modified,
            };
            (group, Reverse(time))
        });
        if let Some(held) = self
            .conv
            .sidebar
            .held_order
            .as_ref()
            .and_then(|held| held.chats.get(&ws.root_path))
        {
            order.sort_by_key(|&(si, group)| {
                (
                    group,
                    held_rank(held, ws.sessions[si].session_file.as_deref()),
                )
            });
        }
        order
    }

    /// Holds the order of projects, work trees and chats while the pointer is over the
    /// sidebar or a project is dragged, so a row never moves away from under the pointer;
    /// the sort catches up once it leaves. Called at the top of each sidebar frame.
    pub(super) fn hold_sidebar_order(&mut self, hold: bool) {
        if !hold {
            self.conv.sidebar.held_order = None;
            return;
        }
        if self.conv.sidebar.held_order.is_some() {
            return;
        }
        let order = self.sidebar_order();
        let mut held = HeldSidebarOrder {
            projects: self.sorted_unpinned_projects(),
            ..Default::default()
        };
        let root = |w: usize| self.conv.workspaces[w].root_path.clone();
        for &(wi, parent) in &order {
            if parent.is_none() {
                let trees = self.sidebar_worktrees(&order, wi);
                held.worktrees
                    .insert(root(wi), trees.into_iter().map(root).collect());
            }
            let ws = &self.conv.workspaces[wi];
            let chats = self
                .sidebar_session_order(wi)
                .into_iter()
                .filter_map(|(si, _)| ws.sessions[si].session_file.clone())
                .collect();
            held.chats.insert(root(wi), chats);
        }
        self.conv.sidebar.held_order = Some(held);
    }

    /// When row `wi` (a project's own checkout or a work tree) was last active: its newest
    /// saved chat that isn't archived, now while a chat in it runs or needs you, and never
    /// earlier than when it was added.
    pub(super) fn sidebar_row_activity(&self, wi: usize) -> Option<SystemTime> {
        let workspace = &self.conv.workspaces[wi];
        let mut newest = added_time(workspace.added_at);
        for (si, session) in workspace.sessions.iter().enumerate() {
            let live = self.session_row_is_running(wi, si)
                || self
                    .run_state(self.session_key(wi, si))
                    .is_some_and(|run| run.completion_unseen || run.pending_approval.is_some());
            if live {
                return Some(SystemTime::now());
            }
            // The blank stand-in every checkout opens with says nothing about use.
            let Some(file) = &session.session_file else {
                continue;
            };
            if !workspace.archived.contains(file) {
                newest = newest.max(Some(session.modified));
            }
        }
        newest
    }

    /// Project roots in sidebar order, pinned first: the rows Ctrl+1…9 and "Go to Project…"
    /// pick from. The hidden scratch workspace is left out.
    pub(crate) fn sidebar_projects(&self) -> Vec<usize> {
        self.sidebar_order()
            .into_iter()
            .filter(|&(wi, parent)| parent.is_none() && !(self.conv.no_workspace && wi == 0))
            .map(|(wi, _)| wi)
            .collect()
    }

    /// The work trees under project `wi`, sorted by `settings.sidebar_sort` (or as held under
    /// the pointer); the daily list shows the first ten (`sidebar_row_worktrees`). An
    /// Orchestrator worker's work tree shows with its lead chat instead, unless it is the open
    /// checkout. The sidebar, ⌥⌘← / → and opening a project all use this, so they agree.
    pub(crate) fn sidebar_worktrees(
        &self,
        order: &[(usize, Option<usize>)],
        wi: usize,
    ) -> Vec<usize> {
        let children: Vec<usize> = order
            .iter()
            .filter(|(_, parent)| *parent == Some(wi))
            .map(|&(child, _)| child)
            .filter(|&child| {
                child == self.conv.active_workspace
                    || !self.hidden_worker_workspace(&self.conv.workspaces[child].root_path)
            })
            .collect();
        let mut children = self.sorted_worktrees(&children);
        if let Some(held) = self
            .conv
            .sidebar
            .held_order
            .as_ref()
            .and_then(|held| held.worktrees.get(&self.conv.workspaces[wi].root_path))
        {
            children.sort_by_key(|&child| {
                held_rank(held, Some(&self.conv.workspaces[child].root_path))
            });
        }
        children
    }

    /// Open project `wi` at the checkout last used in it and that checkout's last chat, unless
    /// the open chat is already in the project (or in one of its work trees).
    pub(crate) fn switch_to_project(&mut self, wi: usize) {
        if wi >= self.conv.workspaces.len()
            || self.sidebar_top_project(self.conv.active_workspace) == wi
        {
            return;
        }
        let remembered = self
            .conv
            .sidebar
            .last_checkout
            .get(&self.conv.workspaces[wi].root_path)
            .map(String::as_str);
        let worktrees = self.sidebar_worktrees(&self.sidebar_order(), wi);
        let target = project_checkout_to_open(&self.conv.workspaces, wi, &worktrees, remembered);
        self.select_workspace(target);
        // Switching is refused while a file has unsaved changes; the editor stays then.
        if self.conv.active_workspace == target {
            self.reveal_chat_view();
            self.focus_active_view_next_frame();
        }
    }

    /// Notes the open checkout as its project's last one. Called just before the open
    /// workspace changes, so every way of leaving a project (a chat click, Ctrl+Tab, Go to
    /// Chat, another project) is covered.
    pub(crate) fn remember_project_checkout(&mut self) {
        let wi = self.conv.active_workspace;
        let Some(checkout) = self.conv.workspaces.get(wi).map(|ws| ws.root_path.clone()) else {
            return;
        };
        let project = self.conv.workspaces[self.sidebar_top_project(wi)]
            .root_path
            .clone();
        self.conv.sidebar.last_checkout.insert(project, checkout);
    }

    pub(super) fn project_is_pinned(&self, wi: usize) -> bool {
        self.conv
            .settings
            .pinned_projects
            .contains(&self.conv.workspaces[wi].root_path)
    }

    /// The project row `wi` is listed under: itself for a project, its repository for a work
    /// tree.
    pub(crate) fn sidebar_top_project(&self, wi: usize) -> usize {
        // Only work trees have a parent row; skip the scan for everything else.
        if self
            .conv
            .workspaces
            .get(wi)
            .is_none_or(|ws| ws.worktree.is_none())
        {
            return wi;
        }
        sidebar_parents(&self.conv.workspaces)
            .get(wi)
            .copied()
            .flatten()
            .unwrap_or(wi)
    }

    /// Project roots in one sidebar section, in display order.
    fn sidebar_section_roots(&self, pinned: bool) -> Vec<String> {
        self.sidebar_order()
            .into_iter()
            .filter(|&(wi, parent)| {
                parent.is_none()
                    && !(self.conv.no_workspace && wi == 0)
                    && self.project_is_pinned(wi) == pinned
            })
            .map(|(wi, _)| self.conv.workspaces[wi].root_path.clone())
            .collect()
    }

    /// Pin project `root` at `slot` among the pinned projects.
    pub(super) fn place_pinned_project(&mut self, root: &str, slot: ProjectSlot) {
        self.conv.settings.pinned_projects = placed(self.sidebar_section_roots(true), root, &slot);
        self.sync_workspaces_to_settings();
    }

    pub(super) fn set_project_pinned(&mut self, wi: usize, pinned: bool) {
        let root = self.conv.workspaces[wi].root_path.clone();
        if pinned {
            self.place_pinned_project(&root, ProjectSlot::End);
        } else {
            // The sort decides where it goes among the other projects.
            self.conv.settings.pinned_projects.retain(|r| r != &root);
            self.sync_workspaces_to_settings();
        }
    }

    /// The project's name as the sidebar shows it: the folder name alone, like the breadcrumb,
    /// with its parent folder added only when another open project has the same name.
    pub(crate) fn sidebar_project_label(&self, wi: usize) -> String {
        let root = &self.conv.workspaces[wi].root_path;
        let short = workspace_short_label(root);
        let clash = self.conv.workspaces.iter().enumerate().any(|(other, ws)| {
            other != wi
                && ws.worktree.is_none()
                && !(self.conv.no_workspace && other == 0)
                && workspace_short_label(&ws.root_path) == short
        });
        if clash {
            workspace_sidebar_label(root)
        } else {
            short
        }
    }

    /// Project `wi`'s color. Projects claim their preferred hue in the order they were added;
    /// one already taken moves on to the next free hue, so up to eight open projects never
    /// share a color, and a project's color only changes if one added before it closes.
    pub(super) fn sidebar_project_color(&self, wi: usize) -> egui::Color32 {
        let colors = project_tag_colors();
        let mut taken = [false; 8];
        let mut mine = project_tag_slot(&self.conv.workspaces[wi].root_path);
        for (index, ws) in self.conv.workspaces.iter().enumerate() {
            if ws.worktree.is_some() && index != wi {
                continue;
            }
            let mut slot = project_tag_slot(&ws.root_path);
            if taken.iter().all(|&t| t) {
                taken = [false; 8];
            }
            while taken[slot] {
                slot = (slot + 1) % colors.len();
            }
            taken[slot] = true;
            if index == wi {
                mine = slot;
                break;
            }
        }
        colors[mine]
    }

    /// With "Collapse other projects when switching" on, opening a chat in another project
    /// folds the one left behind and unfolds the new one. Runs once per switch, so a project
    /// unfolded by hand stays open until the next switch away from it.
    pub(super) fn sidebar_follow_active_project(&mut self) {
        let Some(top) = self
            .conv
            .workspaces
            .get(self.conv.active_workspace)
            .map(|_| self.sidebar_top_project(self.conv.active_workspace))
        else {
            return;
        };
        let root = self.conv.workspaces[top].root_path.clone();
        let previous = self.conv.sidebar.focused_project.replace(root.clone());
        if !self.conv.settings.sidebar_focus_active_project {
            return;
        }
        let Some(previous) = previous.filter(|p| *p != root) else {
            return;
        };
        let mut changed = false;
        if let Some(left) = self
            .conv
            .workspaces
            .iter_mut()
            .find(|w| w.root_path == previous)
            && !left.sidebar_folded
        {
            left.sidebar_folded = true;
            changed = true;
        }
        if self.conv.workspaces[top].sidebar_folded {
            self.conv.workspaces[top].sidebar_folded = false;
            changed = true;
        }
        if changed {
            self.sync_workspaces_to_settings();
        }
    }

    /// A section title in small caps, like "Needs you" and "Running". Projects has its
    /// options button (Sort by) at the right edge. While a project is dragged and none is
    /// pinned yet, the Pinned title reads "Pinned · Drop here to pin". Returns the title
    /// row's rect, for the section's drop target.
    pub(super) fn render_sidebar_section_header(
        &mut self,
        ui: &mut Ui,
        section: ProjectSection,
        drop_hint: bool,
    ) -> egui::Rect {
        ui.add_space(SPACE_XS);
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), SIDEBAR_HEADER_H),
            Sense::hover(),
        );
        let title = match section {
            ProjectSection::Pinned => "Pinned",
            ProjectSection::Projects => "Projects",
        };
        response.widget_info(|| {
            let label = if drop_hint {
                format!("{title} · Drop here to pin")
            } else {
                title.to_owned()
            };
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label)
        });
        let painter = ui.painter();
        let title_galley = painter.layout_no_wrap(
            title.to_owned(),
            FontId::proportional(FS_TINY),
            c_sidebar_section(),
        );
        let text_y = rect.center().y - title_galley.size().y * 0.5;
        let title_w = title_galley.size().x;
        painter.galley(
            egui::pos2(rect.left() + 6.0, text_y),
            title_galley,
            c_sidebar_section(),
        );
        if drop_hint {
            painter.text(
                egui::pos2(rect.left() + 6.0 + title_w + 6.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                "Drop here to pin",
                FontId::proportional(FS_TINY),
                c_text_faint(),
            );
            return rect;
        }
        if section == ProjectSection::Projects {
            self.render_projects_options(ui, rect);
        }
        rect
    }

    /// The options button at the right of the Projects title, and its menu: "Sort by", which
    /// orders unpinned projects and every project's work trees and chats. It shows while the
    /// title is hovered or its menu is open.
    fn render_projects_options(&mut self, ui: &mut Ui, title: egui::Rect) {
        const BUTTON_W: f32 = 22.0;
        let rect = egui::Rect::from_min_max(
            egui::pos2(title.right() - 2.0 - BUTTON_W, title.top()),
            egui::pos2(title.right() - 2.0, title.bottom()),
        );
        let response = ui.interact(
            rect,
            ui.id().with("sidebar_projects_options"),
            Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                "Projects options",
            )
        });
        let popup_id = egui::Popup::default_response_id(&response);
        let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
        let dragging = egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx());
        let shown = open || (ui.rect_contains_pointer(title) && !dragging);
        if shown {
            if open || response.hovered() {
                ui.painter().rect_filled(
                    rect.shrink2(egui::vec2(0.0, 2.0)),
                    CornerRadius::same(RADIUS_CHIP),
                    if open { c_row_active() } else { c_row_hover() },
                );
            }
            crate::ui::chrome::keyboard_focus_ring(ui, &response, CornerRadius::same(RADIUS_CHIP));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                ICON_SLIDERS,
                FontId::new(FS_TINY, icon_font()),
                if open || response.hovered() {
                    c_accent()
                } else {
                    c_text_faint()
                },
            );
        }
        let response = if shown {
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Sort projects, work trees and chats")
        } else {
            response
        };
        egui::Popup::from_toggle_button_response(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(140.0);
                section_menu_title(ui, "Sort by");
                let sort = self.conv.settings.sidebar_sort;
                let mut picked = None;
                for option in SidebarSort::ALL {
                    if checked_menu_item(ui, option.label(), option == sort) {
                        picked = Some(option);
                    }
                }
                if let Some(sort) = picked {
                    self.conv.settings.sidebar_sort = sort;
                    // Show the new order now, not once the pointer leaves the sidebar.
                    self.conv.sidebar.held_order = None;
                    self.save_settings_quietly();
                    ui.close();
                }
            });
    }

    /// The Pinned title takes drops for the top of the pinned projects.
    pub(super) fn pinned_header_drop(&mut self, ui: &Ui, title: egui::Rect) -> bool {
        let target = ui.interact(title, ui.id().with("sidebar_pinned_drop"), Sense::hover());
        self.project_drop_target(ui, &target, title.bottom(), Some(ProjectSlot::Start))
    }

    /// Thin strip after the last pinned project, so a project can be pinned at the end. It
    /// keeps its height when nothing is dragged, so rows don't jump when a drag starts.
    pub(super) fn render_pinned_drop_end(&mut self, ui: &mut Ui) -> bool {
        let (rect, target) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), Sense::hover());
        if !egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx()) {
            return false;
        }
        self.project_drop_target(ui, &target, rect.top() + 1.0, Some(ProjectSlot::End))
    }

    /// The whole Projects section, title to end, takes a pinned project to unpin it, marked
    /// by a line under the title: the sort decides where it lands, so there is no slot.
    pub(super) fn projects_section_drop(&mut self, ui: &mut Ui, title: egui::Rect) -> bool {
        if !egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx()) {
            return false;
        }
        // Room below the last project, so the section is easy to hit.
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), Sense::hover());
        let section = egui::Rect::from_min_max(
            title.left_top(),
            egui::pos2(title.right(), ui.cursor().min.y),
        );
        let target = ui.interact(
            section,
            ui.id().with("sidebar_projects_drop"),
            Sense::hover(),
        );
        self.project_drop_target(ui, &target, title.bottom(), None)
    }

    /// Drop target over the chats of unfolded pinned project `wi`: a project released there
    /// goes right after it, marked by a line under its last row.
    pub(super) fn project_drop_after_block(
        &mut self,
        ui: &Ui,
        wi: usize,
        chats: egui::Rect,
    ) -> bool {
        let root = self.conv.workspaces[wi].root_path.clone();
        let target = ui.interact(
            chats,
            egui::Id::new(("sidebar_project_block_drop", wi)),
            Sense::hover(),
        );
        self.project_drop_target(
            ui,
            &target,
            chats.bottom() - 0.5,
            Some(ProjectSlot::After(root)),
        )
    }

    /// While a project is dragged near the top or bottom edge of the list, scroll toward it,
    /// faster the closer the pointer gets, so a long list never has to be dropped short.
    pub(super) fn project_drag_autoscroll(&self, ui: &mut Ui) {
        const EDGE: f32 = 28.0;
        const MAX_SPEED: f32 = 14.0;
        if !egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx()) {
            return;
        }
        let clip = ui.clip_rect();
        let Some(pos) = ui.ctx().pointer_hover_pos() else {
            return;
        };
        if !clip.x_range().contains(pos.x) {
            return;
        }
        // Positive delta scrolls the content down, revealing what is above.
        let delta = if pos.y < clip.top() + EDGE {
            (clip.top() + EDGE - pos.y).min(EDGE * 2.0) / EDGE * MAX_SPEED
        } else if pos.y > clip.bottom() - EDGE {
            -(pos.y - (clip.bottom() - EDGE)).min(EDGE * 2.0) / EDGE * MAX_SPEED
        } else {
            return;
        };
        ui.scroll_with_delta(egui::vec2(0.0, delta));
        ui.ctx().request_repaint();
    }

    /// Shared drop handling: an accent line at `line_y` while a project hovers `target`, and
    /// the move on release. `slot` places it among the pinned projects; `None` unpins it,
    /// and the Projects sort decides where it goes. Returns whether anything moved.
    pub(super) fn project_drop_target(
        &mut self,
        ui: &Ui,
        target: &egui::Response,
        line_y: f32,
        slot: Option<ProjectSlot>,
    ) -> bool {
        let excluded = |drag: &ProjectDrag| match &slot {
            Some(ProjectSlot::Before(root) | ProjectSlot::After(root)) => *root == drag.root,
            Some(ProjectSlot::Start | ProjectSlot::End) => false,
            // Projects has no order of its own to drop into.
            None => !drag.pinned,
        };
        if target
            .dnd_hover_payload::<ProjectDrag>()
            .is_some_and(|drag| !excluded(&drag))
        {
            ui.painter().hline(
                target.rect.x_range().shrink(2.0),
                line_y,
                Stroke::new(2.0, c_accent()),
            );
        }
        if let Some(drag) = target.dnd_release_payload::<ProjectDrag>()
            && !excluded(&drag)
        {
            match slot {
                Some(slot) => self.place_pinned_project(&drag.root, slot),
                None => {
                    self.conv
                        .settings
                        .pinned_projects
                        .retain(|r| *r != drag.root);
                    self.sync_workspaces_to_settings();
                }
            }
            return true;
        }
        false
    }

    /// The project name following the pointer while a project row is dragged.
    /// While the active project's header row is scrolled out of view and its chats are still
    /// on screen, a copy of the row stays pinned to the top of the list; clicking it scrolls
    /// back to the real one. The next project's rows push it off as they arrive.
    pub(super) fn render_sticky_project_header(
        &self,
        ui: &mut Ui,
        wi: usize,
        header: egui::Rect,
        block_bottom: f32,
    ) {
        let clip = ui.clip_rect();
        if header.top() >= clip.top()
            || block_bottom <= clip.top() + header.height()
            || egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx())
        {
            return;
        }
        let top = clip.top().min(block_bottom - header.height());
        let rect = egui::Rect::from_min_size(egui::pos2(header.left(), top), header.size());
        let label = self.sidebar_project_label(wi);
        let response = ui
            .interact(
                rect,
                egui::Id::new("sidebar_sticky_project"),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Scroll to the project");
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Scroll to project {label}"),
            )
        });
        let painter = ui.painter().with_clip_rect(clip);
        // Opaque, a little wider than the row so scrolled rows can't peek out at its sides.
        painter.rect_filled(rect.expand2(egui::vec2(2.0, 0.0)), 0.0, c_bg_sidebar());
        if response.hovered() {
            painter.rect_filled(rect, CornerRadius::same(RADIUS_ROW), c_row_hover());
        }
        painter.hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0, c_border_subtle()),
        );
        painter.rect_filled(
            egui::Rect::from_min_size(
                rect.left_top() + egui::vec2(0.0, 5.0),
                egui::vec2(2.0, rect.height() - 10.0),
            ),
            CornerRadius::same(1),
            c_accent(),
        );
        const GLYPH_W: f32 = 18.0;
        painter.text(
            egui::pos2(rect.left() + 4.0 + GLYPH_W * 0.5, rect.center().y),
            egui::Align2::CENTER_CENTER,
            if self.is_remote_workspace(wi) {
                ICON_SERVER
            } else {
                ICON_FOLDER_OPEN
            },
            FontId::new(FS_TINY, icon_font()),
            self.sidebar_project_color(wi),
        );
        let name = label
            .split_once(" · ")
            .map_or(label.as_str(), |(name, _)| name);
        let mut job = egui::text::LayoutJob::simple_singleline(
            name.to_string(),
            FontId::new(FS_SMALL, strong_font()),
            c_text_strong(),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - GLYPH_W - 16.0);
        let galley = painter.layout_job(job);
        painter.galley(
            egui::pos2(
                rect.left() + 4.0 + GLYPH_W + 4.0,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            c_text_strong(),
        );
        if response.clicked() {
            ui.scroll_to_rect(header, Some(egui::Align::TOP));
        }
    }

    pub(super) fn render_project_drag_preview(&self, ctx: &egui::Context) {
        let Some(drag) = egui::DragAndDrop::payload::<ProjectDrag>(ctx) else {
            return;
        };
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let Some(pos) = ctx.pointer_interact_pos() else {
            return;
        };
        egui::Area::new(egui::Id::new("sidebar_project_drag_preview"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos + egui::vec2(14.0, -8.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        // Extend: a floating area near the window edge would wrap the name.
                        ui.add(
                            egui::Label::new(strong_rich(
                                drag.label.as_str(),
                                FS_SMALL,
                                c_text_strong(),
                            ))
                            .wrap_mode(egui::TextWrapMode::Extend),
                        );
                    });
            });
    }
}

/// A group title inside a section's options menu.
fn section_menu_title(ui: &mut Ui, title: &str) {
    ui.add_space(2.0);
    ui.label(
        RichText::new(title)
            .size(FS_TINY)
            .color(c_sidebar_section()),
    );
}

/// A menu item with a check before it when it is the current choice. Returns whether it was
/// clicked.
fn checked_menu_item(ui: &mut Ui, label: &str, checked: bool) -> bool {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        // Unchecked items keep an invisible check, so every label starts at the same x.
        ICON_CHECK,
        0.0,
        egui::TextFormat {
            font_id: FontId::new(FS_TINY, icon_font()),
            color: if checked {
                c_accent()
            } else {
                Color32::TRANSPARENT
            },
            ..Default::default()
        },
    );
    job.append(
        label,
        8.0,
        egui::TextFormat {
            font_id: FontId::proportional(FS_SMALL),
            color: if checked { c_text_strong() } else { c_text() },
            ..Default::default()
        },
    );
    let response = ui.add(egui::Button::new(job).frame_when_inactive(false));
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::RadioButton,
            ui.is_enabled(),
            checked,
            label,
        )
    });
    response.clicked()
}

/// The checkout to open for project `wi`: the `remembered` one if it still exists, else the
/// one (project or one of its listed `worktrees`) with the newest saved chat, else the project
/// itself.
fn project_checkout_to_open(
    workspaces: &[Workspace],
    wi: usize,
    worktrees: &[usize],
    remembered: Option<&str>,
) -> usize {
    let checkouts = || std::iter::once(wi).chain(worktrees.iter().copied());
    if let Some(root) = remembered
        && let Some(w) = checkouts().find(|&w| workspaces[w].root_path == root)
    {
        return w;
    }
    // Unsaved chats (the empty stand-in every checkout has) say nothing about recent use.
    let newest = |w: usize| {
        workspaces[w]
            .sessions
            .iter()
            .filter(|s| s.session_file.is_some())
            .map(|s| s.modified)
            .max()
    };
    checkouts()
        .filter_map(|w| newest(w).map(|t| (t, w)))
        .reduce(|best, next| if next.0 > best.0 { next } else { best })
        .map_or(wi, |(_, w)| w)
}

#[cfg(test)]
mod tests {
    use super::super::super::state::Workspace;
    use super::*;
    use crate::git::worktree::WorktreeInfo;

    fn workspace(root: &str, main_root: Option<&str>) -> Workspace {
        Workspace {
            root_path: root.into(),
            sessions: Vec::new(),
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: None,
            worktree: main_root.map(|main| WorktreeInfo {
                branch: "oxi/task".into(),
                main_root: main.into(),
                main_branch: "dev".into(),
            }),
        }
    }

    fn saved_chat(age_secs: u64) -> crate::model::Session {
        let mut session = crate::app::OxiApp::blank_session("Saved");
        session.session_file = Some(format!("/chats/{age_secs}.jsonl"));
        session.modified = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
        session
    }

    #[test]
    fn a_project_reopens_the_checkout_last_used_in_it() {
        let mut workspaces = vec![
            workspace("/repo", None),
            workspace("/other", None),
            workspace("/trees/old", Some("/repo")),
            workspace("/trees/new", Some("/repo")),
            workspace("/trees/elsewhere", Some("/other")),
        ];
        let parents = sidebar_parents(&workspaces);
        let trees: Vec<usize> = (0..workspaces.len())
            .filter(|&w| parents[w] == Some(0) && w != 0)
            .collect();
        let pick =
            |ws: &[Workspace], remembered| project_checkout_to_open(ws, 0, &trees, remembered);
        assert_eq!(
            pick(&workspaces, None),
            0,
            "nothing saved: the project itself"
        );
        assert_eq!(
            pick(&workspaces, Some("/trees/old")),
            2,
            "the remembered work tree"
        );
        assert_eq!(
            pick(&workspaces, Some("/trees/elsewhere")),
            0,
            "another project's work tree is never picked"
        );
        workspaces[0].sessions.push(saved_chat(300));
        workspaces[2].sessions.push(saved_chat(200));
        workspaces[3].sessions.push(saved_chat(100));
        workspaces[4].sessions.push(saved_chat(10));
        let unsaved = crate::app::OxiApp::blank_session("New chat");
        workspaces[2].sessions.push(unsaved);
        assert_eq!(
            pick(&workspaces, None),
            3,
            "else the newest saved chat in the project"
        );
        assert_eq!(
            pick(&workspaces, Some("/trees/removed")),
            3,
            "a removed work tree falls back the same way"
        );
    }

    fn roots(list: &[&str]) -> Vec<String> {
        list.iter().map(|r| r.to_string()).collect()
    }

    #[test]
    fn linked_workspaces_follow_their_parent_without_changing_indices() {
        let workspaces = vec![
            workspace("/repo-a", None),
            workspace("/repo-b", None),
            workspace("/trees/b", Some("/repo-b")),
            workspace("/trees/a-one", Some("/repo-a")),
            workspace("/trees/a-two", Some("/repo-a")),
        ];
        assert_eq!(
            sidebar_workspace_order(&workspaces, &[], &[]),
            vec![
                (0, None),
                (3, Some(0)),
                (4, Some(0)),
                (1, None),
                (2, Some(1)),
            ]
        );
    }

    #[test]
    fn subfolder_parents_and_orphan_worktrees_remain_accessible() {
        let workspaces = vec![
            workspace("/trees/orphan", Some("/unopened")),
            workspace("/repo-extra", None),
            workspace("/trees/child", Some("/repo")),
            workspace("/repo/src", None),
        ];
        assert_eq!(
            sidebar_workspace_order(&workspaces, &[], &[]),
            vec![(0, None), (1, None), (3, None), (2, Some(3)),]
        );
    }

    #[test]
    fn pinned_projects_lead_then_manual_order_then_the_rest() {
        let workspaces = vec![
            workspace("/a", None),
            workspace("/b", None),
            workspace("/c", None),
            workspace("/trees/c", Some("/c")),
            workspace("/d", None),
        ];
        let pinned = roots(&["/d", "/c"]);
        // "/a" has no manual slot, so it follows the placed projects.
        let manual = roots(&["/b", "/d"]);
        assert_eq!(
            sidebar_workspace_order(&workspaces, &pinned, &manual),
            vec![(4, None), (2, None), (3, Some(2)), (1, None), (0, None)],
            "work trees travel with their pinned project; indices never change"
        );
    }

    #[test]
    fn rows_sort_newest_first_with_undated_ones_last() {
        let at = |secs: u64| Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs));
        assert_eq!(
            newest_first(vec![
                ("/b".into(), at(10)),
                ("/a".into(), None),
                ("/c".into(), at(20)),
                ("/d".into(), at(10)),
            ]),
            roots(&["/c", "/b", "/d", "/a"]),
            "ties keep their order"
        );
    }

    #[test]
    fn a_chat_dates_from_its_file_name() {
        let mut session = crate::app::OxiApp::blank_session("Saved");
        session.modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(99);
        session.session_file = Some("/chats/session-5000000000.jsonl".into());
        assert_eq!(
            chat_created(&session),
            SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(5)
        );
        session.session_file = Some("/chats/imported.jsonl".into());
        assert_eq!(
            chat_created(&session),
            session.modified,
            "named otherwise: its last change"
        );
        session.session_file = None;
        assert!(
            chat_created(&session) > session.modified,
            "not saved yet: now"
        );
    }

    #[test]
    fn held_rows_keep_their_place_and_new_ones_lead() {
        let held = roots(&["/b", "/a"]);
        assert_eq!(held_rank(&held, Some("/b")), 1);
        assert_eq!(held_rank(&held, Some("/a")), 2);
        assert_eq!(held_rank(&held, Some("/new")), 0);
        assert_eq!(held_rank(&held, None), 0);
    }

    #[test]
    fn placing_moves_one_root_within_its_section() {
        let section = roots(&["/a", "/b", "/c"]);
        let place = |root, slot| placed(section.clone(), root, &slot);
        assert_eq!(place("/c", ProjectSlot::Start), roots(&["/c", "/a", "/b"]));
        assert_eq!(place("/a", ProjectSlot::End), roots(&["/b", "/c", "/a"]));
        assert_eq!(
            place("/a", ProjectSlot::After("/b".into())),
            roots(&["/b", "/a", "/c"])
        );
        assert_eq!(
            place("/c", ProjectSlot::Before("/b".into())),
            roots(&["/a", "/c", "/b"])
        );
        // Dropped in from the other section: inserted, nothing else moves.
        assert_eq!(
            place("/x", ProjectSlot::Before("/b".into())),
            roots(&["/a", "/x", "/b", "/c"])
        );
    }
}
