//! Source-control panel (right side): changes, commit, branch switching, history, diff.
//!
//! Split by responsibility: [`commit_gen`] (git worker channel plumbing + the AI
//! commit-message generator), [`changes`] (header, tabs, the Changes tab, and the diff
//! viewer), [`refs`] (branches + history tabs) and [`compare`] (branch comparison). This
//! file keeps the shared `GitTab` type, panel width bounds, and the top-level
//! [`OxiApp::render_git_panel`] orchestrator that dispatches into the tabs.

mod changes;
mod commit_gen;
mod compare;
mod refs;

pub use compare::CompareView;

use eframe::egui::{self, Margin, RichText, Ui};

use crate::git::GitOp;
use crate::theme::*;

use super::OxiApp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitTab {
    #[default]
    Changes,
    Branches,
    History,
    /// The current branch against a base branch, like a pull request.
    Compare,
}

pub const GIT_W_MIN: f32 = 240.0;
pub const GIT_W_MAX: f32 = 640.0;

impl OxiApp {
    /// Send a working-tree review in the active chat, keeping the composer's draft.
    fn review_working_tree(&mut self, ctx: &egui::Context) {
        let prompt = concat!(
            "Review the current uncommitted changes in this workspace. Check the staged and ",
            "unstaged diffs and any untracked files. Look for bugs, regressions, and missed cases. ",
            "Do not edit files. List findings most severe first, with file and line references ",
            "and suggested fixes. If you find no issues, say so.",
        );
        self.reveal_chat_view();
        self.focus_active_view_next_frame();
        let draft = std::mem::replace(&mut self.conv.composer.input, prompt.to_owned());
        let images = std::mem::take(&mut self.conv.composer.pending_images);
        let texts = std::mem::take(&mut self.conv.composer.pending_texts);
        self.send_message_opts(false);
        self.conv.composer.input = draft;
        self.conv.composer.pending_images = images;
        self.conv.composer.pending_texts = texts;
        ctx.request_repaint();
    }

    /// Render the right-side git column (allocated after the chat area).
    pub(crate) fn render_git_panel(&mut self, ui: &mut Ui, full_h: f32) {
        let _ = full_h;

        // The panel can come up open straight from settings (git_open persisted), so
        // make sure the worker exists and we don't sit on a stale "Not a git repository"
        // default state.
        if self.conv.git_ui.rx.is_none() {
            self.ensure_git_channels();
            let _ = self.conv.git_ui.tx.as_ref().map(|t| t.send(GitOp::Refresh));
        }
        ui.set_min_width(ui.max_rect().width());
        ui.set_min_height(ui.max_rect().height());

        egui::Frame::new()
            .fill(c_bg_sidebar())
            .inner_margin(Margin {
                left: 8,
                right: 8,
                top: 8,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.set_min_width(ui.max_rect().width());
                ui.set_min_height(ui.max_rect().height());

                self.render_git_header(ui);

                if !self.conv.git.repo && !self.conv.git.busy {
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(crate::ui::chrome::icon_glyph_rich(
                            ICON_GIT,
                            FS_SMALL,
                            c_text_faint(),
                        ));
                        ui.label(
                            RichText::new("Not a git repository")
                                .size(FS_SMALL)
                                .color(c_text_muted()),
                        );
                    });
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "Workspace root isn't inside a git worktree:\n{}",
                                self.active_workspace().root_path
                            ))
                            .size(FS_TINY)
                            .color(c_text_faint()),
                        )
                        .wrap(),
                    );
                    return;
                }

                ui.add_space(8.0);
                self.render_git_tabs(ui);
                ui.add_space(6.0);

                if let Some(err) = self.conv.git.error.clone() {
                    if crate::ui::chrome::dismissible_notice(ui, "git_error", &err) {
                        self.conv.git.error = None;
                    }
                    ui.add_space(6.0);
                }

                match self.conv.git_ui.tab {
                    GitTab::Changes => self.render_git_changes(ui),
                    GitTab::Branches => self.render_git_branches(ui),
                    GitTab::History => self.render_git_history(ui),
                    GitTab::Compare => self.render_git_compare(ui),
                }
            });
        ui.expand_to_include_rect(ui.max_rect());
    }
}
