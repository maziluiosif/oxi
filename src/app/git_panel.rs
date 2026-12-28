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

use eframe::egui::{self, Ui};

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
        let key = self.active_session_key();
        let draft = self.composer_mut(key).take_draft();
        self.composer_mut(key).input = prompt.to_owned();
        self.send_message_opts(false);
        self.composer_mut(key).put_draft(draft);
        ctx.request_repaint();
    }

    /// The Source Control tab of the right sidebar, below its tab bar. It is hidden outside a git
    /// repository.
    pub(crate) fn render_source_control(&mut self, ui: &mut Ui) {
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
