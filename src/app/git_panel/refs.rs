//! Branches tab (list + create/checkout) and history tab (commit log + diff-on-click).

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, RichText, ScrollArea, Sense, Ui,
};

use crate::git::GitOp;
use crate::theme::*;

use super::super::OxiApp;

fn branch_matches(branch: &str, folded_query: &str) -> bool {
    branch.to_lowercase().contains(folded_query)
}

#[derive(Debug, PartialEq, Eq)]
enum BranchAction<'a> {
    Checkout(&'a str),
    Create(&'a str),
}

/// A nonempty name checks out an exact local branch or creates a new branch.
fn resolve_branch_enter<'a>(name: &'a str, branches: &[String]) -> Option<BranchAction<'a>> {
    if name.is_empty() {
        None
    } else if branches.iter().any(|branch| branch == name) {
        Some(BranchAction::Checkout(name))
    } else {
        Some(BranchAction::Create(name))
    }
}

impl OxiApp {
    pub(super) fn render_git_branches(&mut self, ui: &mut Ui) {
        // Fixed-height row: `with_layout(right_to_left(Center))` in a top-down parent would
        // claim the whole remaining height and center the field vertically in the panel.
        let field = ui
            .allocate_ui_with_layout(
                egui::vec2(ui.available_width(), CONTROL_HEIGHT),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let clear = !self.conv.git_ui.new_branch.is_empty()
                        && crate::ui::chrome::icon_button_plain(
                            ui,
                            ICON_CLOSE,
                            crate::app::right_sidebar::BUTTON,
                            false,
                        )
                        .on_hover_text("Clear branch filter")
                        .clicked();
                    if clear {
                        self.conv.git_ui.new_branch.clear();
                    }
                    let field = ui
                        .with_layout(Layout::left_to_right(Align::Center), |ui| {
                            crate::ui::chrome::sidebar_text_field(
                                ui,
                                &mut self.conv.git_ui.new_branch,
                                "Filter or create branch…",
                            )
                        })
                        .inner;
                    if clear {
                        field.request_focus();
                    }
                    field
                },
            )
            .inner
            .on_hover_text("Enter checks out an exact branch name or creates a new branch.");
        ui.add_space(crate::app::right_sidebar::LIST_GAP);

        let branches = self.conv.git.branches.clone();
        let current = self.conv.git.branch.clone();
        let name = self.conv.git_ui.new_branch.trim().to_owned();
        let folded_query = name.to_lowercase();
        let matches: Vec<_> = branches
            .iter()
            .map(String::as_str)
            .filter(|branch| branch_matches(branch, &folded_query))
            .collect();
        let enter_action = resolve_branch_enter(&name, &branches);
        let can_create = matches!(enter_action, Some(BranchAction::Create(_)));
        let enter = self.conv.confirm_prompt.is_none()
            && (field.has_focus() || field.lost_focus())
            && ui.input_mut(|input| {
                input.modifiers.is_none()
                    && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
            });
        let mut action = if enter { enter_action } else { None };
        if can_create {
            let from = if current.is_empty() { "HEAD" } else { &current };
            let label = format!("+ Create branch \"{name}\" from {from}");
            if ui
                .add(
                    egui::Button::new(RichText::new(&label).size(FS_SMALL).color(c_accent()))
                        .wrap_mode(egui::TextWrapMode::Truncate)
                        .frame(false),
                )
                .on_hover_text(&label)
                .clicked()
            {
                action = Some(BranchAction::Create(&name));
            }
        } else if matches.is_empty() {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(crate::ui::chrome::icon_glyph_rich(
                    ICON_BRANCH,
                    FS_SMALL,
                    c_text_faint(),
                ));
                ui.label(
                    RichText::new("No local branches")
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                );
            });
        }
        ScrollArea::vertical()
            .id_salt("git_branches_scroll")
            .max_height(ui.available_height())
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show_in_padding(ui, crate::app::right_sidebar::PADDING, |ui| {
                for branch in matches {
                    ui.push_id(("branch", branch), |ui| {
                        self.render_branch_row(ui, branch, branch == current);
                    });
                }
            });
        match action {
            Some(BranchAction::Create(name)) => {
                self.request(GitOp::NewBranch(name.to_owned()));
                self.conv.git_ui.new_branch.clear();
            }
            Some(BranchAction::Checkout(branch)) if branch != current => {
                self.request(GitOp::Checkout(branch.to_owned()));
            }
            _ if enter => field.request_focus(),
            _ => {}
        }
    }

    fn render_branch_row(&mut self, ui: &mut Ui, branch: &str, is_current: bool) {
        let full_w = ui.available_width();
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(full_w, SIDEBAR_ROW_H), Sense::click());
        // Geometric hover: the trash button on top of the row takes the pointer away from
        // the row response, which would otherwise hide the button under the cursor.
        let row_hot = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| rect.contains(p));
        let deleting = self.conv.git_ui.pending_branch_delete.as_deref() == Some(branch);
        let fill = if is_current {
            c_row_active()
        } else if row_hot {
            c_row_hover()
        } else {
            Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(crate::theme::RADIUS_ROW), fill);
        let inner = rect.shrink2(egui::vec2(6.0, 0.0));
        let (icon, icon_ink) = if is_current {
            (ICON_CHECK, c_accent())
        } else {
            (ICON_BRANCH, c_text_faint())
        };
        let icon_rect = ui.painter().text(
            egui::pos2(inner.left(), inner.center().y),
            egui::Align2::LEFT_CENTER,
            icon,
            FontId::new(FS_TINY, icon_font()),
            icon_ink,
        );
        let name_left = inner.left().max(icon_rect.right()) + 7.0;
        let action_w = 22.0;
        let name = single_line_galley(
            ui,
            branch,
            FontId::monospace(FS_SMALL),
            if is_current {
                c_text_strong()
            } else {
                c_text()
            },
            inner.right() - action_w - name_left,
        );
        let name_y = inner.center().y - name.size().y / 2.0;
        ui.painter()
            .galley(egui::pos2(name_left, name_y), name, c_text());

        let mut delete = false;
        if deleting {
            let spin = egui::Rect::from_center_size(
                egui::pos2(inner.right() - 8.0, inner.center().y),
                egui::vec2(12.0, 12.0),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(spin), |ui| {
                crate::theme::spinner(ui, 12.0, c_text_muted());
            });
        } else if row_hot && !is_current {
            let slot = egui::Rect::from_min_max(
                egui::pos2(inner.right() - action_w, rect.top()),
                egui::pos2(inner.right(), rect.bottom()),
            );
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(slot)
                    .layout(Layout::right_to_left(Align::Center)),
                |ui| {
                    delete = crate::ui::chrome::icon_button_inline_danger(
                        ui,
                        ICON_TRASH,
                        FS_TINY,
                        c_text_faint(),
                    )
                    .on_hover_text("Delete branch")
                    .clicked();
                },
            );
        }

        let mut force_delete = false;
        crate::ui::chrome::context_menu(&response, |ui| {
            if ui
                .add_enabled(!is_current, egui::Button::new("Checkout"))
                .clicked()
            {
                self.request(GitOp::Checkout(branch.to_string()));
                ui.close();
            }
            if ui.button("Copy name").clicked() {
                ui.ctx().copy_text(branch.to_string());
                crate::ui::chrome::show_toast(ui.ctx(), "Branch name copied");
                ui.close();
            }
            ui.separator();
            let delete_btn = ui
                .add_enabled(!is_current, egui::Button::new("Delete"))
                .on_disabled_hover_text("The checked-out branch can't be deleted");
            if delete_btn.clicked() {
                delete = true;
                ui.close();
            }
            if ui
                .add_enabled(!is_current, egui::Button::new("Force delete…"))
                .on_hover_text("Delete even if its commits are not merged")
                .clicked()
            {
                force_delete = true;
                ui.close();
            }
        });

        if delete {
            self.delete_branch(branch);
        } else if force_delete {
            self.request_confirm(crate::app::state::ConfirmAction::GitForceDeleteBranch {
                name: branch.to_string(),
            });
        } else if response.clicked() && !is_current {
            self.request(GitOp::Checkout(branch.to_string()));
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            response.on_hover_text(if is_current {
                "Current branch · Right-click for actions"
            } else {
                "Click: checkout · Right-click for actions"
            });
        }
    }

    /// Safe delete (`git branch -d`); an unmerged branch comes back as a force-delete
    /// confirmation (see `settle_branch_delete`).
    fn delete_branch(&mut self, branch: &str) {
        self.conv.git.error = None;
        self.conv.git_ui.pending_branch_delete = Some(branch.to_string());
        self.request(GitOp::DeleteBranch {
            name: branch.to_string(),
            force: false,
        });
    }

    pub(super) fn render_git_history(&mut self, ui: &mut Ui) {
        let log = self.conv.git.log.clone();
        ScrollArea::vertical()
            .id_salt("git_history_scroll")
            .max_height(ui.available_height())
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show_in_padding(ui, crate::app::right_sidebar::PADDING, |ui| {
                if log.is_empty() {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(crate::ui::chrome::icon_glyph_rich(
                            ICON_GIT,
                            FS_SMALL,
                            c_text_faint(),
                        ));
                        ui.label(
                            RichText::new("No commits yet")
                                .size(FS_SMALL)
                                .color(c_text_muted()),
                        );
                    });
                    return;
                }
                for (i, commit) in log.iter().enumerate() {
                    ui.push_id(("commit", i), |ui| {
                        self.render_commit_row(ui, commit);
                    });
                }
            });
    }

    pub(super) fn render_commit_row(&mut self, ui: &mut Ui, commit: &crate::git::GitCommit) {
        let full_w = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(egui::vec2(full_w, 40.0), Sense::click());
        let hovered = response.hovered();
        // The commit whose tab is in front.
        let selected = matches!(
            self.front_tab(),
            Some((_, crate::app::layout::TabKey::Commit(hash))) if *hash == commit.hash
        );
        let fill = if selected {
            c_row_active()
        } else if hovered {
            c_row_hover()
        } else {
            Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(crate::theme::RADIUS_ROW), fill);
        // Text is painted, not added as labels: labels sense the pointer themselves, which
        // dropped the row's hover fill and click whenever the pointer was over the text.
        let inner = rect.shrink2(egui::vec2(6.0, 4.0));
        let hash = &commit.hash[..7.min(commit.hash.len())];
        let hash_galley =
            ui.painter()
                .layout_no_wrap(hash.to_owned(), FontId::monospace(FS_TINY), c_accent());
        let line_h = inner.height() / 2.0;
        let first_y = inner.top() + line_h / 2.0;
        ui.painter().galley(
            egui::pos2(inner.left(), first_y - hash_galley.size().y / 2.0),
            hash_galley.clone(),
            c_accent(),
        );
        let message_left = inner.left() + hash_galley.size().x + 6.0;
        let message = single_line_galley(
            ui,
            &commit.message,
            FontId::proportional(FS_SMALL),
            if selected { c_text_strong() } else { c_text() },
            inner.right() - message_left,
        );
        ui.painter().galley(
            egui::pos2(message_left, first_y - message.size().y / 2.0),
            message,
            c_text(),
        );
        let meta = single_line_galley(
            ui,
            &format!("{} · {}", commit.author, commit.date),
            FontId::proportional(FS_TINY),
            c_text_muted(),
            inner.width(),
        );
        ui.painter().galley(
            egui::pos2(inner.left(), first_y + line_h - meta.size().y / 2.0),
            meta,
            c_text_muted(),
        );
        if response.clicked() {
            // A preview tab until double-clicked.
            self.open_commit_tab(&commit.hash, !response.double_clicked());
        } else if response.secondary_clicked() {
            let hash = commit.hash.clone();
            ui.ctx().copy_text(hash);
            crate::ui::chrome::show_toast(ui.ctx(), "Commit hash copied");
        }
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            response.on_hover_ui(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{}\n{} · {}\n\nClick: show full diff · Double-click: keep it open · \
                         Right-click: copy hash",
                        commit.message, commit.author, commit.date
                    ))
                    .size(FS_SMALL)
                    .color(c_text()),
                );
            });
        }
    }
}

/// One line of text elided with `…` to `max_width`.
pub(super) fn single_line_galley(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = max_width.max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    ui.fonts_mut(|f| f.layout_job(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_enter_checks_out_only_an_exact_match() {
        let branches = ["main", "maint", "hotfix-login", "feature/Polish"].map(str::to_owned);
        let resolve = |query: &'static str| resolve_branch_enter(query.trim(), &branches);
        assert_eq!(resolve(" main "), Some(BranchAction::Checkout("main")));
        assert_eq!(resolve(" fix "), Some(BranchAction::Create("fix")));
        assert_eq!(
            resolve("feature/polish"),
            Some(BranchAction::Create("feature/polish"))
        );
        assert_eq!(resolve("mai"), Some(BranchAction::Create("mai")));
        assert_eq!(
            resolve(" new-branch "),
            Some(BranchAction::Create("new-branch"))
        );
        assert_eq!(resolve("  "), None);
    }
}
