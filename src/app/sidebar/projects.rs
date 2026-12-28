//! The Projects list: pinned projects (in drag order), then the others; its title row; how projects, work trees and chats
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

/// An icon button on the Projects title row, `slot` places from its right end: faint until the
/// row is hovered or its menu is open.
fn title_button(
    ui: &Ui,
    title: egui::Rect,
    slot: usize,
    icon: &str,
    label: &str,
    tip: &str,
) -> egui::Response {
    const BUTTON_W: f32 = 22.0;
    let right = title.right() - 2.0 - BUTTON_W * slot as f32;
    let rect = egui::Rect::from_min_max(
        egui::pos2(right - BUTTON_W, title.top()),
        egui::pos2(right, title.bottom()),
    );
    let response = ui.interact(
        rect,
        ui.id().with(("sidebar_projects_button", label)),
        Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
    let dragging = egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx());
    let highlighted = open || response.hovered() || response.has_focus();
    let row_hovered = ui.rect_contains_pointer(title) && !dragging;
    if highlighted {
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
        icon,
        FontId::new(FS_TINY, icon_font()),
        if highlighted {
            c_accent()
        } else if row_hovered {
            c_text_muted()
        } else {
            c_text_faint().gamma_multiply(0.65)
        },
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
}

/// The main workspace linked checkout `wi` is drawn under (`None` for a top-level row).
pub(super) fn sidebar_parent(workspaces: &[Workspace], wi: usize) -> Option<usize> {
    let info = workspaces.get(wi)?.worktree.as_ref()?;
    workspaces.iter().position(|candidate| {
        candidate.worktree.is_none()
            && std::path::Path::new(&candidate.root_path).starts_with(&info.main_root)
    })
}

/// `added_at` (Unix seconds) as a time.
fn added_time(added_at: Option<i64>) -> Option<SystemTime> {
    let secs = u64::try_from(added_at?).ok()?;
    Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs))
}

/// When a chat was made: the time its file is named after (`session-<nanos>.jsonl`, named on
/// its first save), its last change for a file named otherwise (an imported one), and `now`
/// for one not saved yet.
pub(super) fn chat_created(session: &crate::model::Session, now: SystemTime) -> SystemTime {
    let Some(file) = &session.session_file else {
        return now;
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
    /// Projects in sidebar order, by workspace index: pinned ones in pin order, then the
    /// others by `settings.sidebar_sort` (or as held under the pointer). Ctrl+1…9 and "Go to
    /// Project…" pick from these. The hidden scratch workspace is left out, and so is the
    /// assistant's, which has a row of its own.
    pub(crate) fn sidebar_projects(&self) -> Vec<usize> {
        let workspaces = &self.conv.workspaces;
        let parents: Vec<Option<usize>> = (0..workspaces.len())
            .map(|wi| sidebar_parent(workspaces, wi))
            .collect();
        let mut projects: Vec<usize> = (0..workspaces.len())
            .filter(|&wi| {
                parents[wi].is_none()
                    && !self.is_scratch_workspace(wi)
                    && !self.is_assistant_workspace(wi)
                    && self.workspace_on_active_server(wi)
                    && !self.sidebar_hides_vanished(wi)
            })
            .collect();
        let now = SystemTime::now();
        // A project's rows: its own checkout and its work trees.
        let parents = &parents;
        let rows =
            |wi: usize| (0..parents.len()).filter(move |&w| w == wi || parents[w] == Some(wi));
        let activity = |wi: usize| {
            rows(wi)
                .filter_map(|w| self.sidebar_row_activity(w, now))
                .max()
        };
        // Every sort is stable: ties keep the order projects were added in.
        match self.conv.settings.sidebar_sort {
            SidebarSort::DateCreated => {
                projects.sort_by_cached_key(|&wi| Reverse(added_time(workspaces[wi].added_at)));
            }
            SidebarSort::LastActivity => projects.sort_by_cached_key(|&wi| Reverse(activity(wi))),
            SidebarSort::Smart => projects.sort_by_cached_key(|&wi| {
                Reverse(self.roll_up_rows(rows(wi)).smart_key(activity(wi)))
            }),
        }
        if let Some(held) = &self.conv.sidebar.held_order {
            projects.sort_by_key(|&wi| held_rank(&held.projects, Some(&workspaces[wi].root_path)));
        }
        let pinned = &self.conv.settings.pinned_projects;
        projects.sort_by_key(|&wi| {
            pinned
                .iter()
                .position(|root| *root == workspaces[wi].root_path)
                .unwrap_or(usize::MAX)
        });
        projects
    }

    /// The chats of checkout `wi` in sidebar order, each with its group: pinned first, then
    /// the rest, then archived ones (listed only in History and search). Within a group,
    /// newest first by `settings.sidebar_sort`, or as held under the pointer.
    pub(super) fn sidebar_session_order(&self, wi: usize) -> Vec<(usize, SidebarGroup)> {
        let ws = &self.conv.workspaces[wi];
        let mut order: Vec<(usize, SidebarGroup)> = (0..ws.sessions.len())
            .map(|si| (si, SidebarGroup::of(ws, si, self.chat_pinned(wi, si))))
            .collect();
        let sort = self.conv.settings.sidebar_sort;
        let now = SystemTime::now();
        order.sort_by_cached_key(|&(si, group)| {
            let session = &ws.sessions[si];
            let time = match sort {
                SidebarSort::DateCreated => chat_created(session, now),
                SidebarSort::LastActivity | SidebarSort::Smart => session.modified,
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
        let root = |w: usize| self.conv.workspaces[w].root_path.clone();
        let projects = self.sidebar_projects();
        let mut held = HeldSidebarOrder::default();
        for &wi in &projects {
            let trees = self.sidebar_worktrees(wi);
            held.worktrees
                .insert(root(wi), trees.into_iter().map(root).collect());
        }
        held.projects = projects.into_iter().map(root).collect();
        for (wi, ws) in self.conv.workspaces.iter().enumerate() {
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
    /// `now` is read once per sort, so rows that are live tie and keep their order.
    fn sidebar_row_activity(&self, wi: usize, now: SystemTime) -> Option<SystemTime> {
        let workspace = &self.conv.workspaces[wi];
        let mut newest = added_time(workspace.added_at);
        for (si, session) in workspace.sessions.iter().enumerate() {
            let live = self.session_row_is_running(wi, si)
                || self.chat_unseen(wi, si)
                || self
                    .run_state(self.session_key(wi, si))
                    .is_some_and(|run| run.pending_approval.is_some());
            if live {
                return Some(now);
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

    /// The work trees drawn under project `wi`, unsorted. An Orchestrator worker's work tree
    /// shows with its lead chat instead, unless it is the open checkout.
    fn sidebar_worktree_rows(&self, wi: usize) -> impl Iterator<Item = usize> + '_ {
        let workspaces = &self.conv.workspaces;
        let root = std::path::Path::new(&workspaces[wi].root_path);
        (0..workspaces.len()).filter(move |&child| {
            // Cheap check first: only a work tree of this repository can have `wi` as parent.
            workspaces[child]
                .worktree
                .as_ref()
                .is_some_and(|info| root.starts_with(&info.main_root))
                && sidebar_parent(workspaces, child) == Some(wi)
                && !self.sidebar_hides_worktree(child)
                && !self.sidebar_hides_vanished(child)
        })
    }

    /// Whether `wi` is a work tree whose folder is gone, waiting to be removed (see
    /// `OxiApp::drop_vanished_worktrees`).
    fn sidebar_hides_vanished(&self, wi: usize) -> bool {
        let vanished = &self.conv.sidebar.vanished_worktrees;
        !vanished.is_empty() && vanished.contains(&self.conv.workspaces[wi].root_path)
    }

    /// Whether `wi` is an Orchestrator worker's work tree that gets no row under its project.
    pub(super) fn sidebar_hides_worktree(&self, wi: usize) -> bool {
        wi != self.conv.active_workspace
            && self.hidden_worker_workspace(&self.conv.workspaces[wi].root_path)
            && sidebar_parent(&self.conv.workspaces, wi).is_some()
    }

    /// The work trees under project `wi`, sorted by `settings.sidebar_sort` (or as held under
    /// the pointer); the daily list shows the first five (`sidebar_row_worktrees`). The
    /// sidebar, ⌥⌘← / → and opening a project all use this, so they agree.
    pub(crate) fn sidebar_worktrees(&self, wi: usize) -> Vec<usize> {
        let workspaces = &self.conv.workspaces;
        let now = SystemTime::now();
        let mut children: Vec<usize> = self.sidebar_worktree_rows(wi).collect();
        let activity = |child: usize| self.sidebar_row_activity(child, now);
        match self.conv.settings.sidebar_sort {
            SidebarSort::DateCreated => {
                children
                    .sort_by_cached_key(|&child| Reverse(added_time(workspaces[child].added_at)));
            }
            SidebarSort::LastActivity => {
                children.sort_by_cached_key(|&child| Reverse(activity(child)))
            }
            SidebarSort::Smart => children.sort_by_cached_key(|&child| {
                Reverse(self.roll_up_rows([child]).smart_key(activity(child)))
            }),
        }
        if let Some(held) = self
            .conv
            .sidebar
            .held_order
            .as_ref()
            .and_then(|held| held.worktrees.get(&workspaces[wi].root_path))
        {
            children.sort_by_key(|&child| held_rank(held, Some(&workspaces[child].root_path)));
        }
        children
    }

    /// Where workspace `wi` is listed: the project row above it (itself for a project), and
    /// whether its chats sit under a checkout row of their own there: a project's main checkout
    /// always has one.
    pub(super) fn sidebar_row_place(&self, wi: usize) -> (usize, bool) {
        let top = self.sidebar_top_project(wi);
        let checkout_row = wi == top && self.conv.workspaces[wi].worktree.is_none();
        (top, checkout_row)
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
        let worktrees = self.sidebar_worktrees(wi);
        let target = project_checkout_to_open(&self.conv.workspaces, wi, &worktrees, remembered);
        self.open_checkout(target);
    }

    /// Open checkout `wi` at its last chat, as clicking its row does.
    pub(super) fn open_checkout(&mut self, wi: usize) {
        self.select_workspace(wi);
        self.reveal_chat_view();
        self.focus_active_view_next_frame();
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
        sidebar_parent(&self.conv.workspaces, wi).unwrap_or(wi)
    }

    /// Pin project `root` at `slot` among the pinned projects.
    pub(super) fn place_pinned_project(&mut self, root: &str, slot: ProjectSlot) {
        let pinned = std::mem::take(&mut self.conv.settings.pinned_projects);
        self.conv.settings.pinned_projects = placed(pinned, root, &slot);
        self.sync_workspaces_to_settings();
    }

    pub(super) fn set_project_pinned(&mut self, wi: usize, pinned: bool) {
        let root = self.conv.workspaces[wi].root_path.clone();
        if pinned {
            self.place_pinned_project(&root, ProjectSlot::End);
        } else {
            self.unpin_project(&root);
        }
    }

    /// Unpin project `root`: the sort decides where it goes among the other projects.
    fn unpin_project(&mut self, root: &str) {
        self.conv.settings.pinned_projects.retain(|r| r != root);
        // Place it now: held, it would jump once the pointer leaves the sidebar.
        self.conv.sidebar.held_order = None;
        self.sync_workspaces_to_settings();
    }

    /// The project's name as the sidebar shows it: the folder name alone, like the breadcrumb,
    /// with its parent folder added only when another open project has the same name. Remote
    /// projects include their server's display name (e.g. `oxi · mac-mini`). A work tree listed
    /// on its own, because its project is not open, is named after both.
    pub(crate) fn sidebar_project_label(&self, wi: usize) -> String {
        if let Some(info) = &self.conv.workspaces[wi].worktree {
            return info.label_in_project();
        }
        let root = &self.conv.workspaces[wi].root_path;
        let host_label = |path: &str, base: String| match crate::remote::host_of(path) {
            Some(host) => {
                let display = self.conv.servers.display_name(host);
                let raw_suffix = format!(" · {host}");
                if let Some(prefix) = base.strip_suffix(&raw_suffix) {
                    format!("{prefix} · {display}")
                } else {
                    base
                }
            }
            None => base,
        };
        let short = workspace_short_label(root);
        let clash = self.conv.workspaces.iter().enumerate().any(|(other, ws)| {
            other != wi
                && ws.worktree.is_none()
                && !self.is_scratch_workspace(other)
                && workspace_short_label(&ws.root_path) == short
        });
        let label = if clash {
            workspace_sidebar_label(root)
        } else {
            short
        };
        host_label(root, label)
    }

    /// Project `wi`'s color. Projects claim their preferred hue in the order they were added;
    /// one already taken moves on to the next free hue, so up to eight open projects never
    /// share a color, and a project's color only changes if one added before it closes.
    pub(crate) fn sidebar_project_color(&self, wi: usize) -> egui::Color32 {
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
        let top = self.sidebar_top_project(self.conv.active_workspace);
        // A look at the assistant leaves the projects as they are.
        if top >= self.conv.workspaces.len() || self.is_assistant_workspace(top) {
            return;
        }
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

    /// The Projects title in small caps, like "Needs you" and "Running", with its buttons at
    /// the right edge: sort (`sortable`: with projects to sort), then add a project. While a
    /// project is dragged and none is pinned yet (`drop_hint`), it reads "Projects · Drop here
    /// to pin" instead. Returns the title row's rect, for its drop target.
    pub(super) fn render_projects_header(
        &mut self,
        ui: &mut Ui,
        sortable: bool,
        drop_hint: bool,
    ) -> egui::Rect {
        ui.add_space(SPACE_XS);
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), SIDEBAR_HEADER_H),
            Sense::hover(),
        );
        let title = "Projects";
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
            FontId::new(FS_TINY, strong_font()),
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
        self.render_add_project(ui, rect);
        if sortable {
            self.render_projects_options(ui, rect);
        }
        rect
    }

    /// "Add a project" at the right end of the Projects title, and its menu: a folder on the
    /// current server, or another machine.
    fn render_add_project(&mut self, ui: &mut Ui, title: egui::Rect) {
        let response = title_button(
            ui,
            title,
            0,
            ICON_FOLDER_PLUS,
            "Add a project",
            "Add a project: a folder here, or one on another machine",
        );
        crate::ui::chrome::button_menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                        let active_remote = self.conv.servers.active.host().map(str::to_string);
                        if let Some(host) = active_remote {
                            let label = self.conv.servers.display_name(&host);
                            if ui
                                .button(format!("Open folder on {label}…"))
                                .on_hover_text("Browse folders on this remote server")
                                .clicked()
                            {
                                self.open_remote_dialog_for(&host);
                                ui.close();
                            }
                            if ui
                                .button("Add another server (SSH)…")
                                .on_hover_text(
                                    "Connect to another machine over SSH; its oxi server runs the agents there.",
                                )
                                .clicked()
                            {
                                self.open_remote_dialog();
                                ui.close();
                            }
                        } else {
                            if ui
                                .button("Open folder…")
                                .on_hover_text(
                                    "Add a project folder. Each project has its own chats; \
                                     tools run with that folder as cwd.",
                                )
                                .clicked()
                            {
                                self.open_workspace_folder();
                                ui.close();
                            }
                            if ui
                                .button("Connect to remote host (SSH)…")
                                .on_hover_text(
                                    "Open a folder on another machine over SSH; \
                                     its oxi server runs the agents there.",
                                )
                                .clicked()
                            {
                                self.open_remote_dialog();
                                ui.close();
                            }
                        }
            });
    }

    /// The options button left of "Add a project", and its menu: "Sort by", which orders
    /// unpinned projects and every project's work trees and chats.
    fn render_projects_options(&mut self, ui: &mut Ui, title: egui::Rect) {
        let response = title_button(
            ui,
            title,
            1,
            ICON_SLIDERS,
            "Projects options",
            "Sort projects, work trees and chats",
        );
        crate::ui::chrome::button_menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(140.0);
                crate::ui::chrome::menu_caption(ui, "Sort by");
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

    /// The Projects title takes drops for the top of the pinned projects.
    pub(super) fn projects_header_drop(&mut self, ui: &Ui, title: egui::Rect) -> bool {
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

    /// The unpinned projects, from `top` to the end of the list, take a pinned project to
    /// unpin it, marked by a line above them: the sort decides where it lands, so there is no
    /// slot.
    pub(super) fn unpinned_projects_drop(&mut self, ui: &mut Ui, top: f32) -> bool {
        if !egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx()) {
            return false;
        }
        // Room below the last project, so the area is easy to hit.
        let (room, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), Sense::hover());
        let section = egui::Rect::from_min_max(
            egui::pos2(room.left(), top),
            egui::pos2(room.right(), ui.cursor().min.y),
        );
        let target = ui.interact(
            section,
            ui.id().with("sidebar_projects_drop"),
            Sense::hover(),
        );
        self.project_drop_target(ui, &target, top, None)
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
    /// and the sort decides where it goes. Returns whether anything moved.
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
            // Unpinned projects have no order of their own to drop into.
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
                None => self.unpin_project(&drag.root),
            }
            return true;
        }
        false
    }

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
        let (name, _) = split_project_label(&label, self.is_remote_workspace(wi));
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

    /// The project name following the pointer while a project row is dragged.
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

/// A project label as its name and, for a remote project, its host.
pub(super) fn split_project_label(label: &str, remote: bool) -> (&str, Option<&str>) {
    match label.split_once(" · ") {
        Some((name, host)) if remote => (name, Some(host)),
        _ => (label, None),
    }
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
                ..Default::default()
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
        let trees: Vec<usize> = (0..workspaces.len())
            .filter(|&w| sidebar_parent(&workspaces, w) == Some(0))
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

    fn parents(workspaces: &[Workspace]) -> Vec<Option<usize>> {
        (0..workspaces.len())
            .map(|wi| sidebar_parent(workspaces, wi))
            .collect()
    }

    #[test]
    fn linked_workspaces_are_drawn_under_their_main_checkout() {
        let workspaces = vec![
            workspace("/repo-a", None),
            workspace("/repo-b", None),
            workspace("/trees/b", Some("/repo-b")),
            workspace("/trees/a", Some("/repo-a")),
        ];
        assert_eq!(parents(&workspaces), [None, None, Some(1), Some(0)]);
    }

    #[test]
    fn subfolder_parents_and_orphan_worktrees_remain_accessible() {
        let workspaces = vec![
            workspace("/trees/orphan", Some("/unopened")),
            workspace("/repo-extra", None),
            workspace("/trees/child", Some("/repo")),
            workspace("/repo/src", None),
        ];
        assert_eq!(parents(&workspaces), [None, None, Some(3), None]);
    }

    #[test]
    fn only_a_remote_label_splits_off_its_host() {
        assert_eq!(split_project_label("api · box", true), ("api", Some("box")));
        assert_eq!(split_project_label("api · box", false), ("api · box", None));
        assert_eq!(split_project_label("api", true), ("api", None));
    }

    #[test]
    fn a_chat_dates_from_its_file_name() {
        let now = SystemTime::now();
        let mut session = crate::app::OxiApp::blank_session("Saved");
        session.modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(99);
        session.session_file = Some("/chats/session-5000000000.jsonl".into());
        assert_eq!(
            chat_created(&session, now),
            SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(5)
        );
        session.session_file = Some("/chats/imported.jsonl".into());
        assert_eq!(
            chat_created(&session, now),
            session.modified,
            "named otherwise: its last change"
        );
        session.session_file = None;
        assert_eq!(chat_created(&session, now), now, "not saved yet: now");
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
