//! Project and checkout headers, daily chat rows and their context menus.

use super::projects::split_project_label;
use super::stepping::more_link_label;
use super::*;
use crate::app::agent_status::{GLYPH, paint_status_glyph};
use crate::app::layout::ChatStatus;

impl OxiApp {
    pub(super) fn render_sidebar_workspace(
        &mut self,
        ui: &mut Ui,
        wi: usize,
        parent: Option<usize>,
        parent_folded: bool,
        search: &mut SidebarSearch<'_>,
        worktrees: &[usize],
    ) -> bool {
        let q = search.query;
        let mut sidebar_changed = false;
        let checkout_row = parent == Some(wi);
        let project_header = parent.is_none();
        let is_main = self.conv.workspaces[wi].worktree.is_none();
        let root_path = self.conv.workspaces[wi].root_path.clone();
        // Work trees need a repository; the general chats folder never is one.
        let can_worktree = project_header
            && is_main
            && !crate::app_dirs::is_general_chats_dir(&root_path)
            && !self.is_remote_workspace(wi);
        let remote_status = self.remote_status(wi);
        // Moved or deleted since it was added: dimmed, and says so on hover.
        let missing_folder = self.missing_workspace_folder(wi);
        // No row is selected while the active worktree shows its landing view.
        let active_si = if wi == self.conv.active_workspace {
            self.current_chat_key()
                .map_or(usize::MAX, |key| key.session_idx)
        } else {
            self.conv.workspaces[wi].active
        };
        let n_sessions = self.conv.workspaces[wi].sessions.len();
        let split_partner = self.split_partner_peek();
        // The main checkout reads as its branch with a "main" badge, or as its folder when
        // it is not a repository (Q2).
        let checkout_branch = checkout_row
            .then(|| self.sidebar_branch_label(wi))
            .filter(|label| label != "Checkout");
        let root_label = match &self.conv.workspaces[wi].worktree {
            Some(_) if parent.is_some() => self.sidebar_branch_label(wi),
            Some(info) => crate::app::worktrees::worktree_label(info),
            None if checkout_row => checkout_branch
                .clone()
                .unwrap_or_else(|| self.sidebar_project_label(wi)),
            None => self.sidebar_project_label(wi),
        };
        let kind = if !is_main {
            "Work tree"
        } else if checkout_row {
            "Checkout"
        } else {
            "Project"
        };
        let searching_all = !q.is_empty() || self.conv.sidebar.history;
        let own_folded = self.sidebar_row_own_folded(wi, checkout_row);
        let folded = !searching_all && (own_folded || parent_folded);
        // The project holding the open chat gets the accent bar; the open checkout or work
        // tree under it gets the strongest branch text.
        let active_project =
            project_header && self.sidebar_top_project(self.conv.active_workspace) == wi;
        let active_checkout = !project_header && wi == self.conv.active_workspace;
        let pinned = project_header && self.project_is_pinned(wi);
        let main_badge = checkout_branch.is_some();
        // A folded row summarizes the chats it hides: (need you, running).
        let (needs_you, running_hidden) = if folded {
            let hidden = &self.conv.sidebar.hidden_activity;
            std::iter::once(wi)
                .chain(worktrees.iter().copied())
                .filter_map(|w| hidden.get(&w))
                .fold((0, 0), |(needs, running), &(n, r)| (needs + n, running + r))
        } else {
            (0, 0)
        };
        // Checkout and work tree rows, and a project row once folded, show the most urgent
        // status of their chats, and are bold while one of them is unseen (Q50).
        let roll_up = (!project_header || folded)
            .then(|| self.roll_up_rows(std::iter::once(wi).chain(worktrees.iter().copied())));
        let rolled_up = roll_up.map_or(ChatStatus::Idle, |r| r.status);
        let unseen = roll_up.is_some_and(|r| r.unseen);
        ui.add_space(1.0);

        const ROW_H: f32 = SIDEBAR_ROW_H;
        const ACTION_W: f32 = 22.0;
        const GLYPH_W: f32 = 18.0;
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), Sense::hover());
        // Project rows drag to pin, unpin or reorder pinned ones; a click opens the project,
        // the leading chevron folds it.
        let sense = if project_header {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let response = ui.interact(
            rect,
            egui::Id::new(("sidebar_workspace_row", wi, checkout_row)),
            sense,
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("{kind} {root_label}"),
            )
        });
        let dragging_any = egui::DragAndDrop::has_payload_of_type::<ProjectDrag>(ui.ctx());
        if project_header && response.drag_started() {
            egui::DragAndDrop::set_payload(
                ui.ctx(),
                ProjectDrag {
                    root: root_path.clone(),
                    label: root_label.clone(),
                    pinned,
                },
            );
        }
        let dragging_this = egui::DragAndDrop::payload::<ProjectDrag>(ui.ctx())
            .is_some_and(|drag| drag.root == root_path);
        // `rect_contains_pointer` instead of `response.hovered()`: the in-place actions
        // below steal hover from the row response, which would flicker the fill.
        let row_hovered = ui.rect_contains_pointer(rect)
            || response.has_focus()
            || response.context_menu_opened();
        if (row_hovered && !dragging_any) || dragging_this {
            if !dragging_any {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            ui.painter()
                .rect_filled(rect, CornerRadius::same(RADIUS_ROW), c_row_hover());
        }
        if active_project {
            let bar = egui::Rect::from_min_size(
                rect.left_top() + egui::vec2(0.0, 5.0),
                egui::vec2(2.0, rect.height() - 10.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(1), c_accent());
        }
        // Leading glyph: branch for checkouts, folder (in the project's color) for projects;
        // on hover it turns into the fold chevron, its own click target so the rest of the row
        // can open the project.
        let remote = self.is_remote_workspace(wi);
        let show_actions = row_hovered && !dragging_any;
        // Search and History always show the matches, regardless of the daily list's folds.
        let show_fold = show_actions && !searching_all;
        let fold_rect = egui::Rect::from_min_max(
            rect.left_top(),
            egui::pos2(rect.left() + 4.0 + GLYPH_W + 2.0, rect.bottom()),
        );
        let fold_toggle = show_fold.then(|| {
            let toggle = ui.interact(
                fold_rect,
                ui.id().with(("ws_fold", wi, checkout_row)),
                Sense::click(),
            );
            toggle.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    format!("{} {root_label}", if folded { "Unfold" } else { "Fold" }),
                )
            });
            toggle
        });
        let fold_hovered = fold_toggle.as_ref().is_some_and(egui::Response::hovered);
        let glyph = match (show_fold, folded) {
            (false, _) if !is_main || checkout_row => ICON_BRANCH,
            (true, true) => ICON_CHEVRON_RIGHT,
            (true, false) => ICON_ANGLE_DOWN,
            (false, _) if remote => ICON_SERVER,
            (false, true) => ICON_FOLDER,
            (false, false) => ICON_FOLDER_OPEN,
        };
        let glyph_color = if fold_hovered {
            c_text_strong()
        } else if show_fold {
            c_text_muted()
        } else if project_header {
            self.sidebar_project_color(wi)
        } else if active_checkout {
            c_accent()
        } else {
            c_sidebar_section()
        };
        ui.painter().text(
            egui::pos2(rect.left() + 4.0 + GLYPH_W * 0.5, rect.center().y),
            egui::Align2::CENTER_CENTER,
            glyph,
            FontId::new(FS_TINY, icon_font()),
            glyph_color,
        );
        let n_actions = 1 + usize::from(can_worktree) + usize::from(project_header);
        // Pinned projects keep a quiet pin at the right edge.
        let badge_w = if pinned { 14.0 } else { 0.0 }
            + if rolled_up == ChatStatus::Idle {
                0.0
            } else {
                GLYPH + 6.0
            };
        let actions_reserve = if show_actions {
            ACTION_W * n_actions as f32 + 2.0
        } else {
            badge_w + 4.0
        };
        let label_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 4.0 + GLYPH_W + 4.0, rect.top()),
            egui::pos2(rect.right() - actions_reserve, rect.bottom()),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(label_rect), |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let style = ui.style().clone();
                let mut job = egui::text::LayoutJob::default();
                let mut append = |text: RichText| {
                    text.append_to(
                        &mut job,
                        &style,
                        egui::FontSelection::Default,
                        Align::Center,
                    );
                };
                // A remote workspace: its folder name, then the host in muted type.
                let (name, host) = split_project_label(&root_label, remote);
                if project_header {
                    let color = if remote_status.is_some() || missing_folder.is_some() {
                        c_text_faint()
                    } else if active_project || unseen {
                        c_text_strong()
                    } else {
                        c_text()
                    };
                    append(strong_rich(name, FS_SMALL, color));
                } else if unseen {
                    append(strong_rich(name, FS_TINY, c_text_strong()));
                } else {
                    // Branches read as code: small monospace, quieter than the project.
                    append(RichText::new(name).font(FontId::monospace(FS_TINY)).color(
                        if active_checkout {
                            c_text_strong()
                        } else {
                            c_text_muted()
                        },
                    ));
                }
                if main_badge {
                    append(RichText::new("  main").size(FS_TINY).color(c_text_faint()));
                }
                if let Some(host) = host {
                    append(
                        RichText::new(format!("  {host}"))
                            .size(FS_TINY)
                            .color(c_text_faint()),
                    );
                }
                let label = ui.add(
                    egui::Label::new(job)
                        .truncate()
                        .halign(Align::LEFT)
                        .selectable(false),
                );
                if let Some(status) = &remote_status {
                    label.on_hover_text(format!("{status}\nClick the folder row to retry now."));
                } else if let Some(path) = &missing_folder {
                    label.on_hover_text(format!(
                        "Folder not found: {path}\nIt was moved or deleted. Right-click to \
                         remove it, or add it again from its new place."
                    ));
                }
            });
        });
        crate::ui::chrome::keyboard_focus_ring(ui, &response, CornerRadius::same(RADIUS_ROW));

        // At the right edge: the roll-up's glyph, after a pinned project's pin. The hover
        // actions take their place.
        if !show_actions && badge_w > 0.0 {
            let cy = rect.center().y;
            let mut x = rect.right() - 6.0;
            if pinned {
                ui.painter().text(
                    egui::pos2(x, cy),
                    egui::Align2::RIGHT_CENTER,
                    ICON_PIN,
                    FontId::new(FS_TINY, icon_font()),
                    c_text_faint(),
                );
                x -= 14.0;
            }
            if rolled_up != ChatStatus::Idle {
                let glyph = egui::Rect::from_center_size(
                    egui::pos2(x - GLYPH / 2.0, cy),
                    egui::vec2(GLYPH, GLYPH),
                );
                let id = ui.id().with(("row_status", wi, checkout_row));
                paint_status_glyph(ui, ui.interact(glyph, id, Sense::hover()), rolled_up);
            }
        }

        // Hover-only actions at the right edge ("+", work tree, pin), painted and interacted
        // in place (never allocated) so their appearance can't shift the layout.
        let action_rect = |slot: usize| {
            egui::Rect::from_min_max(
                egui::pos2(
                    rect.right() - 2.0 - ACTION_W * (slot + 1) as f32,
                    rect.top(),
                ),
                egui::pos2(rect.right() - 2.0 - ACTION_W * slot as f32, rect.bottom()),
            )
        };
        let mut action_hovered = fold_hovered;
        let fold_clicked = fold_toggle.as_ref().is_some_and(egui::Response::clicked);
        if let Some(toggle) = fold_toggle {
            toggle.on_hover_text(if folded { "Show chats" } else { "Hide chats" });
        }
        let (mut plus_clicked, mut worktree_clicked, mut pin_clicked) = (false, false, false);
        if show_actions {
            let mut slot = 0;
            let new_chat_key =
                super::super::commands::shortcut_label(egui::Modifiers::COMMAND, egui::Key::N);
            let plus = row_action(
                ui,
                action_rect(slot),
                ui.id().with(("ws_plus", wi)),
                ICON_PLUS,
                false,
                &format!("New chat in {root_label}"),
                &format!("New chat in this project ({new_chat_key})"),
            );
            slot += 1;
            action_hovered |= plus.hovered();
            plus_clicked = plus.clicked();
            if can_worktree {
                let action = row_action(
                    ui,
                    action_rect(slot),
                    ui.id().with(("ws_worktree", wi)),
                    ICON_BRANCH,
                    false,
                    &format!("New work tree for {root_label}"),
                    "Start a chat in a new work tree: its own branch and folder, so your checkout stays untouched",
                );
                slot += 1;
                action_hovered |= action.hovered();
                worktree_clicked = action.clicked();
            }
            if project_header {
                let pin = row_action(
                    ui,
                    action_rect(slot),
                    ui.id().with(("ws_pin", wi)),
                    ICON_PIN,
                    pinned,
                    &format!("{} {root_label}", if pinned { "Unpin" } else { "Pin" }),
                    if pinned {
                        "Unpin project"
                    } else {
                        "Pin project to the top of the sidebar"
                    },
                );
                action_hovered |= pin.hovered();
                pin_clicked = pin.clicked();
            }
        }
        if plus_clicked {
            if wi != self.conv.active_workspace {
                self.select_workspace(wi);
            }
            if self.conv.active_workspace == wi {
                self.new_chat();
                sidebar_changed = true;
            }
        } else if worktree_clicked {
            self.start_worktree_chat(wi);
            sidebar_changed = true;
        } else if pin_clicked {
            self.set_project_pinned(wi, !pinned);
            sidebar_changed = true;
        } else if fold_clicked || (response.clicked() && !action_hovered) {
            if remote_status.is_some() {
                self.retry_remote(wi);
            }
            // A project row folds and unfolds (US 11); search and History unfold every row,
            // so there it opens the project instead.
            let opens = if project_header {
                searching_all && !self.sidebar_row_is_open(wi, true)
            } else {
                !self.sidebar_row_is_open(wi, false)
            };
            if !fold_clicked && opens {
                // A project opens its last chat, a checkout row opens that checkout's active tab.
                if project_header {
                    self.switch_to_project(wi);
                } else {
                    self.open_checkout(wi);
                }
                sidebar_changed = true;
            } else if !searching_all {
                // The chevron and the already-open row toggle the daily list's fold.
                if let Some(pi) = parent
                    && folded
                {
                    self.conv.workspaces[pi].sidebar_folded = false;
                }
                self.set_sidebar_row_folded(wi, checkout_row, !folded);
            }
        }
        // Dropping another project on a pinned one pins it above, or below a folded one when
        // released over its lower half (an unfolded project's chats follow its row). Unpinned
        // projects have no order to drop into: their section takes the drop as a whole.
        if project_header && pinned && !dragging_this && !sidebar_changed {
            let after = folded
                && ui
                    .ctx()
                    .pointer_interact_pos()
                    .is_some_and(|pos| pos.y > rect.center().y);
            let (line_y, slot) = if after {
                (rect.bottom() + 0.5, ProjectSlot::After(root_path.clone()))
            } else {
                (rect.top() - 0.5, ProjectSlot::Before(root_path.clone()))
            };
            if self.project_drop_target(ui, &response, line_y, Some(slot)) {
                return true;
            }
        }
        let ws_running = (0..n_sessions).any(|si| self.session_row_is_running(wi, si));
        let worktree = self.conv.workspaces[wi].worktree.clone();
        let mut tip: Vec<String> = match &worktree {
            Some(info) => vec![format!(
                "Work tree · {}\nProject: {}\nMerge into: {}\nFolder: {}\nRight-click for merge and removal",
                info.branch,
                info.main_root.display(),
                info.main_branch,
                root_path,
            )],
            None if project_header => vec![root_path.clone()],
            None => Vec::new(),
        };
        if needs_you + running_hidden > 0 {
            let mut parts = Vec::new();
            if needs_you > 0 {
                parts.push(format!("{needs_you} need you"));
            }
            if running_hidden > 0 {
                parts.push(format!("{running_hidden} running"));
            }
            tip.push(parts.join(" · "));
        }
        if project_header {
            let hint = if pinned {
                "Click to open · drag to reorder or unpin · right-click for more"
            } else {
                "Click to open · drag to pin · right-click for more"
            };
            tip.push(hint.into());
        }
        let response = if tip.is_empty() || dragging_any {
            response
        } else {
            response.on_hover_text(tip.join("\n"))
        };
        response.context_menu(|ui| {
            sidebar_menu_heading(ui, kind, &root_label, &root_path);
            if ui.button("New chat here").clicked() {
                self.select_workspace(wi);
                if self.conv.active_workspace == wi {
                    self.new_chat();
                }
                ui.close();
            }
            match &worktree {
                None if !can_worktree => {}
                None => {
                    if ui
                        .button("New chat in a work tree")
                        .on_hover_text(
                            "Make a new branch in its own folder and chat there, so the agent's changes stay off this checkout until you merge them",
                        )
                        .clicked()
                    {
                        self.start_worktree_chat(wi);
                        ui.close();
                    }
                    let has_setup = self
                        .conv
                        .settings
                        .worktree_setup_scripts
                        .contains_key(&root_path);
                    if ui
                        .button(if has_setup {
                            "Edit work tree setup…"
                        } else {
                            "Set up new work trees…"
                        })
                        .on_hover_text(
                            "A script run in each new work tree before its agent starts, e.g. installing dependencies",
                        )
                        .clicked()
                    {
                        self.edit_worktree_setup(wi);
                        ui.close();
                    }
                    if wi == self.conv.active_workspace
                        && ui
                            .button("New work tree chat side by side")
                            .on_hover_text(
                                "Open a work tree chat next to the current chat, e.g. to give the same task to a second agent",
                            )
                            .clicked()
                    {
                        self.start_worktree_split();
                        ui.close();
                    }
                }
                Some(info) => {
                    let merge = ui
                        .add_enabled(
                            !ws_running,
                            egui::Button::new(format!("Merge into {}", info.main_branch)),
                        )
                        .on_hover_text(
                            "Commit everything in this work tree and merge its branch into the main checkout",
                        );
                    if merge.clicked() {
                        self.merge_worktree(wi);
                        ui.close();
                    }
                    let remove = ui.add_enabled(
                        !ws_running,
                        egui::Button::new(
                            RichText::new("Remove work tree…").color(if ws_running {
                                c_text_faint()
                            } else {
                                c_danger()
                            }),
                        ),
                    );
                    if ws_running {
                        remove.on_disabled_hover_text("A chat in this work tree is still running");
                    } else if remove.clicked() {
                        self.request_confirm(crate::app::state::ConfirmAction::RemoveWorktree {
                            wi,
                        });
                        ui.close();
                    }
                }
            }
            if ui
                .button("Import agent session…")
                .on_hover_text(
                    "Continue a session an agent like Claude Code ran in this folder outside oxi",
                )
                .clicked()
            {
                self.open_session_import(ui.ctx(), wi);
                ui.close();
            }
            // The nested main checkout is part of the project, not a separate workspace.
            if checkout_row {
                return;
            }
            if project_header {
                ui.separator();
                if ui
                    .button(if pinned { "Unpin project" } else { "Pin project" })
                    .on_hover_text("Pinned projects stay in their own section at the top")
                    .clicked()
                {
                    self.set_project_pinned(wi, !pinned);
                    ui.close();
                }
            }
            ui.separator();
            let resp = ui.add_enabled(
                !ws_running,
                egui::Button::new(
                    RichText::new("Remove from sidebar…").color(if ws_running {
                        c_text_faint()
                    } else {
                        c_danger()
                    }),
                ),
            );
            if ws_running {
                resp.on_disabled_hover_text("A chat in this project is still running");
            } else if resp.clicked() {
                self.request_confirm(crate::app::state::ConfirmAction::DeleteWorkspace {
                    wi,
                    remove_worktree: false,
                });
                ui.close();
            }
        });
        ui.add_space(1.0);
        if sidebar_changed {
            return true;
        }
        // A project lists its main checkout and its linked checkouts at one level (Q2).
        if project_header && is_main {
            // Folding keeps only checkouts with the open chat.
            if (q.is_empty() || search.matches.contains_key(&wi))
                && (!folded || self.sidebar_workspace_has_kept_chats(wi))
            {
                ui.push_id(("main_checkout", wi), |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.vertical(|ui| {
                            sidebar_changed = self.render_sidebar_workspace(
                                ui,
                                wi,
                                Some(wi),
                                folded,
                                search,
                                &[],
                            );
                        });
                    });
                });
            }
            let trees = self.sidebar_row_worktrees(worktrees, folded, q, ui.ctx());
            for child in trees.rows {
                if !q.is_empty() && !search.matches.contains_key(&child) {
                    continue;
                }
                if self.render_sidebar_worktree_child(ui, child, wi, folded, search) {
                    return true;
                }
            }
            if trees.more > 0
                && sidebar_quiet_link(ui, &more_link_label(trees.more, "work tree"))
                    .on_hover_text("Open the project in History")
                    .clicked()
            {
                self.open_project_history(wi);
            }
            return sidebar_changed;
        }
        let mut row_advance: Option<f32> = None;
        let row = search
            .matches
            .remove(&wi)
            .unwrap_or_else(|| self.sidebar_row_chats(wi, folded, q, ui.ctx()));
        let searching = !q.is_empty();
        // A checkout or work tree row with no chats under it is a stop of its own
        // (`sidebar_stops`).
        #[cfg(test)]
        if row.rows.is_empty() && parent.is_some() && !searching && !self.conv.sidebar.history {
            self.conv
                .sidebar
                .drawn_stops
                .push(super::stepping::SidebarStop::Row(wi));
        }
        for si in row.rows {
            if sidebar_changed || self.conv.workspaces[wi].sessions.get(si).is_none() {
                return true;
            }
            #[cfg(test)]
            self.conv
                .sidebar
                .drawn_stops
                .push(super::stepping::SidebarStop::Chat(self.session_key(wi, si)));
            // A shortcut just opened this chat: lay it out even off screen, to scroll to it.
            let reveal = self.conv.sidebar.reveal_active
                && wi == self.conv.active_workspace
                && si == active_si;
            // Rows are all the same height: once one has been measured, a row scrolled out
            // of view only reserves its space. Long histories otherwise cost a full layout
            // of every row on every frame (~1.5 ms at 400 chats).
            // Search results show an excerpt under some rows, so they are laid out in full.
            if let Some(advance) = row_advance
                && !searching
                && !reveal
                && self.conv.sidebar.renaming_session != Some((wi, si))
                && !ui.is_rect_visible(egui::Rect::from_min_size(
                    ui.cursor().min,
                    egui::vec2(ui.available_width(), advance),
                ))
            {
                ui.add_space(advance);
                continue;
            }
            let row_top = ui.cursor().min.y;
            let session = &self.conv.workspaces[wi].sessions[si];
            let row_title = sidebar_session_title_display(&session.title);
            ui.horizontal(|ui| {
                ui.add_space(7.0);
                ui.vertical(|ui| {
                    let row_w = ui.available_width();
                    // Explicit id: rows scrolled out of view are skipped, and a
                    // `push_id` child's widget ids would shift with every skipped row
                    // (egui salts them with the parent's child count), dropping the
                    // rename field's focus or an open context menu while scrolling.
                    let row_id = egui::Id::new(("sidebar_session_row", wi, si));
                    ui.scope_builder(egui::UiBuilder::new().id(row_id), |ui| {
                        let selected = (wi == self.conv.active_workspace && si == active_si)
                            || split_partner == Some(self.session_key(wi, si));
                        let running = self.session_row_is_running(wi, si);
                        let key = self.session_key(wi, si);
                        let run_state = self.run_state(key);
                        let needs_approval = run_state.is_some_and(|run| {
                            run.pending_approval.is_some()
                                && (key != self.active_session_key()
                                    || !self.active_chat_is_visible(ui.ctx()))
                        });
                        let unseen = self.chat_unseen(wi, si);
                        let needs_attention = needs_approval || unseen;
                        let title = row_title.clone();
                        const ROW_INNER_H: f32 = 22.0;
                        const ROW_VMARGIN: f32 = 2.0;
                        let row_outer_h = ROW_INNER_H + ROW_VMARGIN * 2.0;
                        let (rect, response) =
                            ui.allocate_exact_size(egui::vec2(row_w, row_outer_h), Sense::click());
                        if reveal {
                            ui.scroll_to_rect(rect, None);
                            self.conv.sidebar.reveal_active = false;
                        }
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::SelectableLabel,
                                ui.is_enabled(),
                                selected,
                                &title,
                            )
                        });
                        // Keep the row hovered while the pointer is over an
                        // overlapping action such as the hover-only trash button.
                        let hovered = ui.rect_contains_pointer(rect)
                            || response.has_focus()
                            || response.context_menu_opened();
                        if hovered {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        // Only a pending approval pulses (it blocks the run); an unseen
                        // completion keeps a static highlight. Animate only in a focused
                        // window, and ask for frames only while a pulse is on screen.
                        let attention_pulse = if needs_approval && ui.input(|input| input.focused) {
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_millis(50));
                            let time = ui.input(|input| input.time);
                            (0.5 + 0.5 * (time * 3.6).sin()) as f32
                        } else if needs_attention {
                            0.6
                        } else {
                            0.0
                        };
                        let fill = if needs_attention {
                            blend_color(
                                if selected {
                                    c_row_active()
                                } else {
                                    c_info_bg()
                                },
                                c_accent(),
                                0.10 + attention_pulse * 0.14,
                            )
                        } else if selected {
                            c_row_active()
                        } else if hovered {
                            c_row_hover()
                        } else {
                            Color32::TRANSPARENT
                        };
                        let radius = CornerRadius::same(RADIUS_ROW);
                        ui.painter().rect_filled(rect, radius, fill);
                        // Selection is a fill plus a short accent bar, never bold type,
                        // so the open chat can't be mistaken for a project or branch header.
                        if selected {
                            paint_selection_bar(ui, rect);
                        }
                        crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);
                        if needs_attention {
                            ui.painter().rect_stroke(
                                rect,
                                radius,
                                Stroke::new(
                                    1.0,
                                    c_accent().gamma_multiply(0.45 + attention_pulse * 0.55),
                                ),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if self.conv.sidebar.renaming_session == Some((wi, si)) {
                            match session_rename_field(
                                ui,
                                rect.shrink2(egui::vec2(4.0, 2.0)),
                                &mut self.conv.sidebar.rename_draft,
                            ) {
                                Some(true) => {
                                    let draft = self.conv.sidebar.rename_draft.clone();
                                    self.rename_session(self.session_key(wi, si), draft);
                                    self.conv.sidebar.renaming_session = None;
                                    sidebar_changed = true;
                                }
                                Some(false) => self.conv.sidebar.renaming_session = None,
                                None => {}
                            }
                        } else {
                            if response.clicked() {
                                self.close_subagent(ui.ctx(), self.active_session_key());
                                if split_partner == Some(self.session_key(wi, si)) {
                                    self.focus_split_partner();
                                } else {
                                    self.select_session_in_workspace(wi, si);
                                    // Opened from a search: show where it matched.
                                    if searching && self.sidebar_search_preview(wi, si, q).is_some() {
                                        self.find_in_chat(q);
                                    }
                                }
                            }
                            response.context_menu(|ui| {
                                sidebar_menu_heading(ui, "Chat", &title, &root_label);
                                let row_key = self.session_key(wi, si);
                                if row_key != self.active_session_key()
                                    && ui
                                        .button("Open in split view")
                                        .on_hover_text("Show this chat next to the current one")
                                        .clicked()
                                {
                                    self.open_split_with(row_key);
                                    ui.close();
                                }
                                // Pinning a chat pins its tab (Q7): the only pin there is.
                                let pinned = self.chat_pinned(wi, si);
                                if let Some(tab) = self.chat_tab_of(wi, si) {
                                    let label = if pinned { "Unpin chat" } else { "Pin chat" };
                                    if ui.button(label).clicked() {
                                        self.pin_tab(wi, tab, !pinned);
                                        ui.close();
                                    }
                                }
                                if let Some(file) =
                                    self.conv.workspaces[wi].sessions[si].session_file.clone()
                                {
                                    let archived =
                                        self.conv.workspaces[wi].archived.contains(&file);
                                    let label = if archived {
                                        "Unarchive chat"
                                    } else {
                                        "Archive chat"
                                    };
                                    // Archiving closes the tab, which a pin forbids (Q57).
                                    if ui
                                        .add_enabled(archived || !pinned, egui::Button::new(label))
                                        .on_hover_text(
                                            "Archived chats stay in History and search; sending a message brings one back",
                                        )
                                        .on_disabled_hover_text("Unpin the chat to archive it")
                                        .clicked()
                                    {
                                        // Archiving is closing: the chat stops and its tab
                                        // goes. Unarchiving opens one.
                                        if archived {
                                            self.unarchive_chat(row_key);
                                        } else {
                                            self.close_chat_row(wi, si);
                                        }
                                        sidebar_changed = true;
                                        ui.close();
                                    }
                                }
                                if wi == self.conv.active_workspace {
                                    if !running {
                                        if ui.button("Rename chat").clicked() {
                                            self.conv.sidebar.renaming_session = Some((wi, si));
                                            self.conv.sidebar.rename_draft =
                                                self.conv.workspaces[wi].sessions[si].title.clone();
                                            ui.close();
                                        }
                                        if ui.button("Export as Markdown…").clicked() {
                                            self.select_session_in_workspace(wi, si);
                                            self.export_active_session_markdown();
                                            ui.close();
                                        }
                                    }
                                    ui.separator();
                                    // Deleting a running chat stops it first (Q64).
                                    let del = ui.button(
                                        RichText::new("Delete chat…").color(c_danger()),
                                    );
                                    if del.clicked() {
                                        self.request_confirm(
                                            crate::app::state::ConfirmAction::DeleteSession {
                                                wi,
                                                si,
                                                remove_worktree: false,
                                            },
                                        );
                                        ui.close();
                                    }
                                }
                            });
                            // Hover-only ✕ that closes the chat, as its tab's ✕ does. A
                            // pinned chat shows its pin there instead (Q57), and in place of
                            // its age ("328d" is only noise for a chat kept on purpose).
                            // `rect_contains_pointer`, not `response.hovered()`: the
                            // button interacted below overlaps this rect and would
                            // otherwise steal hover from the row response, flickering
                            // show/hide every other frame.
                            let pinned = self.chat_pinned(wi, si);
                            let row_hovered = ui.rect_contains_pointer(rect);
                            let show_trash = !pinned && row_hovered;
                            let show_pin = pinned && (row_hovered || !running);
                            self.render_session_row_inner(
                                ui,
                                rect,
                                wi,
                                si,
                                running,
                                selected,
                                title,
                                show_trash || show_pin,
                            );
                            // Flush against the same right edge the time label sits at,
                            // so it swaps in instead of crowding it.
                            const TIME_W: f32 = 34.0;
                            let trash_rect = egui::Rect::from_min_max(
                                egui::pos2(rect.right() - 3.0 - TIME_W, rect.top() + 2.0),
                                egui::pos2(rect.right() - 3.0, rect.bottom() - 2.0),
                            );
                            if show_pin {
                                self.sidebar_row_pin(ui, trash_rect, wi, si, selected, row_hovered);
                            }

                            if show_trash {
                                // Backing fill keeps the icon legible over long titles.
                                ui.painter().rect_filled(
                                    trash_rect,
                                    CornerRadius::same(RADIUS_ROW),
                                    if selected {
                                        c_row_active()
                                    } else {
                                        c_row_hover()
                                    },
                                );
                                // Painted + interacted in place, never allocated: a
                                // hover-only widget that allocates nudges the layout
                                // every time it appears.
                                let close_resp = ui
                                    .interact(trash_rect, ui.id().with("row_close"), Sense::click())
                                    .on_hover_text("Close chat");
                                close_resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        "Close chat",
                                    )
                                });
                                crate::ui::chrome::paint_close_mark(
                                    ui.painter(),
                                    trash_rect.center(),
                                    3.5,
                                    if close_resp.hovered() {
                                        c_text_strong()
                                    } else {
                                        c_text_faint()
                                    },
                                );
                                if close_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if close_resp.clicked() {
                                    self.close_chat_row(wi, si);
                                    sidebar_changed = true;
                                }
                            }
                        } // end else not renaming
                    });
                });
            });
            row_advance.get_or_insert(ui.cursor().min.y - row_top);
            if searching && let Some(excerpt) = self.sidebar_search_preview(wi, si, q) {
                let response = ui
                    .horizontal(|ui| {
                        ui.add_space(14.0);
                        let font = FontId::proportional(FS_TINY);
                        // A narrow checkout can truncate the entire highlighted word.
                        // Drop the lead-in when needed, keeping the full context on hover.
                        let mut visible = excerpt;
                        let shortened;
                        if let Some(hit) = find_ignore_case(excerpt, q)
                            && hit.start > 0
                            && ui
                                .painter()
                                .layout_no_wrap(
                                    format!("{}…", &excerpt[..hit.end]),
                                    font.clone(),
                                    c_text_muted(),
                                )
                                .size()
                                .x
                                > ui.available_width()
                        {
                            shortened = format!("…{}", &excerpt[hit.start..]);
                            visible = &shortened;
                        }
                        ui.add(
                            egui::Label::new(search_highlight_job(
                                visible,
                                q,
                                font,
                                c_text_muted(),
                            ))
                            .truncate()
                            .show_tooltip_when_elided(false)
                            .sense(Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(excerpt)
                    })
                    .inner;
                if response.clicked() {
                    self.select_session_in_workspace(wi, si);
                    self.find_in_chat(q);
                    return true;
                }
            }
            self.render_sidebar_subagents(ui, self.session_key(wi, si));
            if sidebar_changed {
                return true;
            }
        }
        if row.more > 0
            && sidebar_quiet_link(ui, &more_link_label(row.more, "chat"))
                .on_hover_text("Open the project in History")
                .clicked()
        {
            self.open_project_history(parent.unwrap_or(wi));
        }
        sidebar_changed
    }

    /// History, showing only project `wi`'s chats, of any age: where "Show N more…" leads.
    fn open_project_history(&mut self, wi: usize) {
        self.conv.sidebar.history = true;
        self.conv.sidebar.history_project = Some(self.conv.workspaces[wi].root_path.clone());
        self.conv.sidebar.history_days = None;
    }

    /// Whether clicking this project, checkout or work tree row would land where you already
    /// are: the open chat is in the project (or one of its work trees), or in that checkout.
    fn sidebar_row_is_open(&self, wi: usize, project_header: bool) -> bool {
        if project_header {
            self.sidebar_top_project(self.conv.active_workspace) == wi
        } else {
            self.conv.active_workspace == wi
        }
    }

    /// Every project holds at least one chat, so one with none saved gets an unsaved, empty
    /// "New chat" stand-in. Listing it under every project only adds a row that opens an empty
    /// chat; it shows once it is the open chat, or once it has a draft or messages.
    pub(in crate::app) fn sidebar_hides_placeholder(&self, wi: usize, si: usize) -> bool {
        let session = &self.conv.workspaces[wi].sessions[si];
        let untouched = session.session_file.is_none()
            && session.messages.is_empty()
            && session.input_text.trim().is_empty()
            && session.pending_images.is_empty()
            && session.pending_texts.is_empty();
        if !untouched {
            return false;
        }
        let key = self.session_key(wi, si);
        let open = key == self.active_session_key() || self.split_partner_peek() == Some(key);
        let busy = self
            .run_state(key)
            .is_some_and(|state| state.waiting_response);
        !open && !busy
    }

    /// A pinned chat row's pin, in `slot` where an unpinned row shows ✕ on hover (Q57): a click
    /// unpins the chat's tab. Before the worktree has tabs, the old pin only shows.
    fn sidebar_row_pin(
        &mut self,
        ui: &mut Ui,
        slot: egui::Rect,
        wi: usize,
        si: usize,
        selected: bool,
        row_hovered: bool,
    ) {
        let tab = self.chat_tab_of(wi, si);
        let sense = if tab.is_some() {
            Sense::click()
        } else {
            Sense::hover()
        };
        let label = if tab.is_some() {
            "Unpin chat"
        } else {
            "Pinned chat"
        };
        let pin = ui
            .interact(slot, ui.id().with("row_pin"), sense)
            .on_hover_text(label);
        pin.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        if row_hovered {
            // Backing fill keeps the icon legible over long titles.
            ui.painter().rect_filled(
                slot,
                CornerRadius::same(RADIUS_ROW),
                if selected {
                    c_row_active()
                } else {
                    c_row_hover()
                },
            );
        }
        crate::ui::chrome::paint_icon_glyph(
            ui.painter(),
            slot.center(),
            ICON_PIN,
            FS_TINY,
            if pin.hovered() {
                c_text_strong()
            } else {
                c_text_faint()
            },
        );
        if let Some(tab) = tab {
            if pin.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if pin.clicked() {
                self.pin_tab(wi, tab, false);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_session_row_inner(
        &self,
        ui: &mut Ui,
        rect: egui::Rect,
        wi: usize,
        si: usize,
        running: bool,
        selected: bool,
        title: String,
        hide_time: bool,
    ) {
        const ROW_INNER_H: f32 = 22.0;
        const ROW_VMARGIN: f32 = 2.0;
        const BULLET_GAP: f32 = 4.0;
        const SPINNER_GAP: f32 = 4.0;

        let inner = rect.shrink2(egui::vec2(4.0, ROW_VMARGIN));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            ui.set_min_width(inner.width());
            let lead_w = if running { 0.0 } else { 10.0 };
            let mut time_w: f32 = if running { 40.0 } else { 32.0 };
            let spin_reserve = if running { 14.0 } else { 0.0 };
            let sx = ui.spacing().item_spacing.x;
            // Space is always reserved for the time label so the title never
            // reflows; when hidden the delete button is painted over that
            // same slot instead.
            let time_label = if hide_time {
                None
            } else if running {
                self.stream_started_at_for(wi, si)
                    .map(|t| format_stream_elapsed(t.elapsed()))
            } else {
                Some(format_relative_time(
                    self.conv.workspaces[wi].sessions[si].modified,
                ))
            };
            // Nudged left off the flush-right edge (~2 monospace chars)
            // so it doesn't sit exactly under the trash icon's center.
            const TEXT_NUDGE: f32 = 7.0;
            // Gap kept between the title's "…" and the time label.
            const TIME_GAP: f32 = 6.0;
            let time_galley = time_label.map(|s| {
                ui.painter()
                    .layout_no_wrap(s, FontId::proportional(FS_TINY), c_text_faint())
            });
            // Long labels ("12m 34s" while running, "120d") are wider than the default
            // slot; widen it so the truncated title stops before the label instead of
            // running underneath it.
            if let Some(galley) = &time_galley {
                time_w = time_w.max(galley.size().x + TEXT_NUDGE + TIME_GAP);
            }
            let fixed = lead_w
                + if running { 0.0 } else { BULLET_GAP }
                + if running { SPINNER_GAP } else { 0.0 }
                + time_w
                + spin_reserve
                + sx * if running { 4.0 } else { 3.0 };
            let title_w = (ui.available_width() - fixed).max(24.0);
            let status = self.chat_status(wi, si);

            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = sx;
                // The chat's status glyph (a pinned chat's pin is at the right). A running
                // chat's slot is wider, for its spinner.
                let slot_w = if running { spin_reserve } else { lead_w };
                ui.allocate_ui_with_layout(
                    egui::vec2(slot_w, ROW_INNER_H),
                    egui::Layout::left_to_right(Align::Center),
                    |ui| {
                        // A silent agent gets a still warning dot instead of a spinner, so the
                        // sidebar does not claim progress the chat itself would deny.
                        let stall = (status == ChatStatus::Working)
                            .then(|| self.stall_for(self.session_key(wi, si)))
                            .flatten();
                        if let Some(quiet) = stall {
                            ui.label(RichText::new("•").size(FS_SMALL).color(c_warning_fg()))
                                .on_hover_text(format!(
                                    "No updates from the agent for {}",
                                    format_stream_elapsed(quiet)
                                ));
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_secs(1));
                        } else if status != ChatStatus::Idle {
                            let size = egui::vec2(slot_w, GLYPH);
                            let (_, response) = ui.allocate_exact_size(size, Sense::hover());
                            paint_status_glyph(ui, response, status);
                        }
                    },
                );
                ui.add_space(if running { SPINNER_GAP } else { BULLET_GAP });
                ui.allocate_ui_with_layout(
                    egui::vec2(title_w, ROW_INNER_H),
                    egui::Layout::left_to_right(Align::Center),
                    |ui| {
                        use eframe::egui::Label;
                        let q = self.conv.sidebar.search.trim();
                        // `Label::truncate` already provides the complete text on hover.
                        // Adding another tooltip here caused two differently styled tooltip
                        // layers, especially when the hover-only delete action overlapped it.
                        if !q.is_empty() && find_ignore_case(&title, q).is_some() {
                            let (font, color) = if selected {
                                (FontId::proportional(FS_SMALL), c_text_strong())
                            } else {
                                (FontId::proportional(FS_SMALL), c_text_muted())
                            };
                            let job = search_highlight_job(&title, q, font, color);
                            ui.add(Label::new(job).truncate().halign(Align::LEFT));
                        } else if self.chat_unseen(wi, si) {
                            // It finished, failed or needs you while nobody looked.
                            let title_text = strong_rich(title.as_str(), FS_SMALL, c_text_strong());
                            ui.add(Label::new(title_text).truncate().halign(Align::LEFT));
                        } else {
                            let title_text =
                                RichText::new(title.as_str())
                                    .size(FS_SMALL)
                                    .color(if selected {
                                        c_text_strong()
                                    } else {
                                        c_text_muted()
                                    });
                            ui.add(Label::new(title_text).truncate().halign(Align::LEFT));
                        }
                    },
                );
            });
            // Painted at an absolute rect (flush against `inner`'s right edge)
            // rather than placed in the sequential layout, so it lines up
            // pixel-for-pixel with the hover-only trash button that swaps
            // into this same spot.
            if let Some(galley) = time_galley {
                let anchor = egui::pos2(inner.right() - TEXT_NUDGE, inner.center().y);
                ui.painter().galley(
                    anchor - egui::vec2(galley.size().x, galley.size().y / 2.0),
                    galley,
                    c_text_muted(),
                );
            }
        });
    }
}

/// A quiet link row under a list ("Show 4 more chats…"): small faint text that only
/// brightens on hover, so it never reads as a section header.
fn sidebar_quiet_link(ui: &mut Ui, label: &str) -> egui::Response {
    const INDENT: f32 = 12.0;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, ui.is_enabled(), label));
    let hovered = response.hovered() || response.has_focus();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &response, CornerRadius::same(RADIUS_ROW));
    ui.painter().text(
        egui::pos2(rect.left() + INDENT, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(FS_TINY),
        if hovered {
            c_text_muted()
        } else {
            c_text_faint()
        },
    );
    response
}

/// Inline rename field for a sidebar chat row. `Some(true)` commits on Enter,
/// `Some(false)` cancels on Escape or when focus moves elsewhere.
pub(in crate::app) fn session_rename_field(
    ui: &mut Ui,
    rect: egui::Rect,
    draft: &mut String,
) -> Option<bool> {
    let id = ui.id().with("sidebar_session_rename");
    let resp = ui
        .scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::Frame::new()
                .fill(c_bg_input())
                .stroke(Stroke::new(1.0, c_composer_focus_border()))
                .corner_radius(RADIUS_ROW)
                .inner_margin(egui::Margin::symmetric(6, 2))
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(draft)
                            .id(id)
                            .frame(egui::Frame::NONE)
                            .font(FontId::proportional(FS_SMALL))
                            .desired_width((rect.width() - 14.0).max(24.0)),
                    )
                })
                .inner
        })
        .inner;
    // Focus only until the field holds it: re-requesting every frame undoes the
    // TextEdit's own surrender on Enter, so `lost_focus` never fired and Enter
    // could not commit.
    if !resp.has_focus() && !resp.lost_focus() {
        resp.request_focus();
    }
    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if !(enter || escape || resp.lost_focus()) {
        return None;
    }
    // Take the key the field let go on, or the approval card drawn later this frame reads
    // it as Approve / Deny.
    ui.input_mut(|i| {
        i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
    });
    Some(enter)
}

/// Keep the origin visible even when the menu covers the clicked row.
fn sidebar_menu_heading(ui: &mut Ui, kind: &str, title: &str, detail: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(format!("{kind} · {title}"))
                .size(FS_SMALL)
                .color(c_text_muted()),
        )
        .truncate(),
    )
    .on_hover_text(detail);
    ui.separator();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(harness: &mut egui_kittest::Harness<'_, (String, Option<bool>)>, key: egui::Key) {
        harness.key_press(key);
        harness.step();
    }

    fn rename_harness() -> egui_kittest::Harness<'static, (String, Option<bool>)> {
        egui_kittest::Harness::builder()
            .with_size(egui::vec2(240.0, 60.0))
            .build_ui_state(
                |ui, state: &mut (String, Option<bool>)| {
                    if state.1.is_some() {
                        return;
                    }
                    let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(200.0, 24.0));
                    state.1 = session_rename_field(ui, rect, &mut state.0);
                },
                ("Old title".to_string(), None),
            )
    }

    #[test]
    fn rename_field_commits_on_enter() {
        let mut harness = rename_harness();
        harness.run_steps(3);
        harness.event(egui::Event::Text(" 2".into()));
        harness.step();
        press(&mut harness, egui::Key::Enter);
        assert_eq!(harness.state().1, Some(true));
        assert_eq!(harness.state().0, "Old title 2");
    }

    #[test]
    fn rename_field_cancels_on_escape() {
        let mut harness = rename_harness();
        harness.run_steps(3);
        press(&mut harness, egui::Key::Escape);
        assert_eq!(harness.state().1, Some(false));
    }

    /// What the approval card, drawn after the sidebar, would see of the key that ended the
    /// rename: it answers only when no field has focus.
    #[test]
    fn the_key_that_ends_a_rename_does_not_reach_widgets_drawn_later() {
        for key in [egui::Key::Enter, egui::Key::Escape] {
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(240.0, 60.0))
                .build_ui_state(
                    |ui, state: &mut (String, Option<bool>, bool)| {
                        if state.1.is_none() {
                            let rect =
                                egui::Rect::from_min_size(ui.cursor().min, egui::vec2(200.0, 24.0));
                            state.1 = session_rename_field(ui, rect, &mut state.0);
                        }
                        let free = !ui.ctx().egui_wants_keyboard_input();
                        let pressed = ui.input(|i| {
                            i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Escape)
                        });
                        state.2 |= free && pressed;
                    },
                    ("Old title".to_string(), None, false),
                );
            harness.run_steps(3);
            harness.key_press(key);
            harness.step();
            assert!(harness.state().1.is_some(), "{key:?} should end the rename");
            assert!(!harness.state().2, "{key:?} leaked past the rename field");
        }
    }
}

/// Byte range of the first case-insensitive occurrence of `needle` in `haystack`, on char
/// boundaries of `haystack` (lowercasing can change byte lengths, so no index arithmetic on a
/// lowercased copy).
pub(super) fn find_ignore_case(haystack: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let lower = |c: char| c.to_lowercase();
    haystack.char_indices().find_map(|(start, _)| {
        let mut rest = haystack[start..].char_indices();
        let mut end = start;
        let mut wanted = needle.chars().flat_map(lower);
        let mut pending = None::<char>;
        loop {
            let next_wanted = pending.take().or_else(|| wanted.next());
            let Some(w) = next_wanted else {
                return Some(start..end);
            };
            let (offset, c) = rest.next()?;
            let mut got = lower(c);
            if got.next() != Some(w) {
                return None;
            }
            // Multi-char lowercase forms must match the following needle chars too.
            for g in got {
                if wanted.next() != Some(g) {
                    return None;
                }
            }
            end = start + offset + c.len_utf8();
        }
    })
}

/// `text` laid out in `font`/`color`, with every case-insensitive match of `query` marked like
/// the project search marks its hits.
pub(super) fn search_highlight_job(
    text: &str,
    query: &str,
    font: FontId,
    color: Color32,
) -> egui::text::LayoutJob {
    let plain = egui::text::TextFormat::simple(font.clone(), color);
    let mut marked = egui::text::TextFormat::simple(font, c_text_strong());
    marked.background = crate::theme::blend_color(c_bg_sidebar(), c_warning_fg(), 0.38);
    let mut job = egui::text::LayoutJob::default();
    let mut rest = 0;
    while let Some(hit) = find_ignore_case(&text[rest..], query) {
        let (start, end) = (rest + hit.start, rest + hit.end);
        if end == start {
            break;
        }
        job.append(&text[rest..start], 0.0, plain.clone());
        job.append(&text[start..end], 0.0, marked.clone());
        rest = end;
    }
    job.append(&text[rest..], 0.0, plain);
    job
}

#[cfg(test)]
mod search_highlight_tests {
    use super::find_ignore_case;

    #[test]
    fn finds_case_insensitive_ranges_on_original_boundaries() {
        assert_eq!(find_ignore_case("Add CSV export", "csv"), Some(4..7));
        assert_eq!(find_ignore_case("Ștergere ȘIR", "șir"), Some(10..14));
        assert_eq!(find_ignore_case("abc", "abcd"), None);
        assert_eq!(find_ignore_case("abc", ""), None);
        assert_eq!(find_ignore_case("xx İstanbul", "i̇st"), Some(3..7));
    }
}

/// A hover-only icon action on a sidebar row, painted and interacted in place.
fn row_action(
    ui: &mut Ui,
    rect: egui::Rect,
    id: egui::Id,
    icon: &str,
    on: bool,
    label: &str,
    tooltip: &str,
) -> egui::Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let hovered = response.hovered() || response.has_focus();
    let radius = CornerRadius::same(RADIUS_ROW);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, radius, c_row_active());
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::new(FS_TINY, icon_font()),
        if hovered || on {
            c_accent()
        } else {
            c_text_faint()
        },
    );
    response.on_hover_text(tooltip)
}

/// The selected chat's marker: a 2px accent bar inset at the row's left edge.
pub(super) fn paint_selection_bar(ui: &Ui, rect: egui::Rect) {
    let bar = egui::Rect::from_min_size(
        rect.left_top() + egui::vec2(1.0, 6.0),
        egui::vec2(2.0, (rect.height() - 12.0).max(4.0)),
    );
    ui.painter()
        .rect_filled(bar, CornerRadius::same(1), c_accent());
}
