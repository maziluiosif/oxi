//! Source Control, the right sidebar's first tab: changes, commit, branch switching, the git
//! log (Git History), comparison and diffs.
//!
//! Split by responsibility: [`commit_gen`] (git worker channel plumbing + the AI
//! commit-message generator), [`changes`] (header, tabs, the Changes tab, and the diff
//! viewer), [`refs`] (branches + history tabs) and [`compare`] (branch comparison). This
//! file keeps the shared `GitTab` type and the top-level [`OxiApp::render_source_control`]
//! orchestrator that dispatches into the tabs.

mod changes;
mod commit_gen;
mod compare;
mod refs;

pub use compare::CompareView;

use eframe::egui::{self, RichText, Ui};

use crate::theme::*;

use super::OxiApp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitTab {
    #[default]
    Changes,
    Branches,
    /// The git log, labelled "Git History" so it isn't confused with chat History.
    History,
    /// The current branch against a base branch, like a pull request.
    Compare,
}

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

    /// The Source Control tab of the right sidebar, below its tab bar. A root outside any git
    /// repository gets a notice instead.
    pub(crate) fn render_source_control(&mut self, ui: &mut Ui) {
        if !self.conv.git.repo && !self.conv.git.busy {
            ui.add_space(super::right_sidebar::CONTENT_GAP);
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
                        "Source Control needs a git worktree. This root isn't inside one:\n{}",
                        self.active_workspace().root_path
                    ))
                    .size(FS_TINY)
                    .color(c_text_faint()),
                )
                .wrap(),
            );
            return;
        }

        ui.add_space(super::right_sidebar::CONTENT_GAP);
        self.render_git_header(ui);
        ui.add_space(8.0);
        self.render_git_tabs(ui);
        ui.add_space(super::right_sidebar::LIST_GAP);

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
    }
}
