//! The "New work tree" and "Rename work tree" dialogs.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::{self, Align, Align2, Layout, RichText, Vec2};

use super::OxiApp;
use crate::git::worktree::{NewWorktree, Start, StartBranch};
use crate::theme::{FS_SMALL, c_error_fg, c_text_muted};
use crate::ui::select_menu::{SelectMenu, SelectOption};

pub(crate) enum WorktreeDialog {
    New(NewDraft),
    Rename(RenameDraft),
}

/// What "New work tree" makes.
pub(crate) struct NewDraft {
    /// The main checkout it is made from.
    pub root: PathBuf,
    /// That project's name in the sidebar.
    pub project: String,
    pub name: String,
    /// The branch it starts from; `None` for what the main checkout is on.
    pub start: Option<Start>,
    pub branches: Vec<StartBranch>,
    /// What the main checkout is on.
    checked_out: String,
    /// Listing the branches, after a fetch when the user asked for one.
    listing: Option<Receiver<BranchList>>,
    fetching: bool,
    error: Option<String>,
}

/// The branches, and why fetching first failed.
type BranchList = (Result<Vec<StartBranch>, String>, Option<String>);

impl NewDraft {
    /// List the branches in the background, with `fetch` after fetching.
    fn list_branches(&mut self, ctx: &egui::Context, fetch: bool) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (root, ctx) = (self.root.clone(), ctx.clone());
        std::thread::spawn(move || {
            let failed = fetch
                .then(|| crate::git::worktree::fetch(&root).err())
                .flatten();
            let _ = tx.send((crate::git::worktree::start_branches(&root), failed));
            ctx.request_repaint();
        });
        self.listing = Some(rx);
        self.fetching = fetch;
        self.error = None;
    }

    /// Pick up a finished listing.
    pub(crate) fn poll(&mut self) {
        let Some(rx) = &self.listing else {
            return;
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.error = Some("Listing the branches stopped unexpectedly".into());
            }
            Ok((branches, fetch_error)) => {
                self.error = fetch_error;
                match branches {
                    Ok(branches) => self.branches = branches,
                    Err(e) => self.error = Some(e),
                }
            }
        }
        self.listing = None;
        self.fetching = false;
        // The picked one may be gone, or in use by now.
        match self.picked().map(|branch| branch.blocked.is_some()) {
            None => self.start = None,
            Some(true) => self.work_on_it(false),
            Some(false) => {}
        }
    }

    pub(crate) fn is_listing(&self) -> bool {
        self.listing.is_some()
    }

    /// How the list shows starting from what the main checkout is on.
    pub(crate) fn current_label(&self) -> String {
        format!("Current checkout ({})", self.checked_out)
    }

    fn picked(&self) -> Option<&StartBranch> {
        let start = self.start.as_ref()?;
        self.branches
            .iter()
            .find(|b| b.name == start.branch && b.remote == start.remote)
    }

    /// Start from `branches[index]`: on a new branch, until the user says otherwise.
    pub(crate) fn pick(&mut self, index: usize) {
        self.start = self.branches.get(index).map(|branch| Start {
            branch: branch.name.clone(),
            remote: branch.remote,
            work_on_it: false,
        });
    }

    /// Commit onto the picked branch itself, if that is possible.
    pub(crate) fn work_on_it(&mut self, on: bool) {
        let possible = self.picked().is_some_and(|b| b.blocked.is_none());
        if let Some(start) = &mut self.start {
            start.work_on_it = on && possible;
        }
    }
}

pub(crate) struct RenameDraft {
    /// Root of the work tree workspace.
    pub root: String,
    pub name: String,
    /// What it is called without a name of its own.
    default: String,
    branch: String,
}

/// What the user did with the dialog this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Open,
    Cancelled,
    Confirmed,
}

impl OxiApp {
    /// Ask what to call a new work tree of workspace `wi`'s project.
    pub(crate) fn open_new_worktree_dialog(&mut self, wi: usize) {
        let project = self.sidebar_top_project(wi);
        let (root, checked_out) = match &self.conv.workspaces[wi].worktree {
            Some(info) => (info.main_root.clone(), info.main_branch.clone()),
            None => (
                PathBuf::from(&self.conv.workspaces[wi].root_path),
                self.sidebar_branch_label(wi),
            ),
        };
        if self.is_remote_workspace(wi) {
            self.notify_composer("Work trees are not available in remote projects");
            return;
        }
        let mut draft = NewDraft {
            root,
            project: self.sidebar_project_label(project),
            name: String::new(),
            start: None,
            branches: Vec::new(),
            checked_out,
            listing: None,
            fetching: false,
            error: None,
        };
        draft.list_branches(&self.conv.git_ctx, false);
        self.conv.worktree_dialog = Some(WorktreeDialog::New(draft));
    }

    /// Ask for another name for work tree workspace `wi`.
    pub(crate) fn open_rename_worktree_dialog(&mut self, wi: usize) {
        let Some(info) = &self.conv.workspaces[wi].worktree else {
            return;
        };
        self.conv.worktree_dialog = Some(WorktreeDialog::Rename(RenameDraft {
            root: self.conv.workspaces[wi].root_path.clone(),
            name: self.worktree_name(wi),
            default: super::worktrees::default_worktree_name(info),
            branch: self.sidebar_branch_label(wi),
        }));
    }

    pub(crate) fn render_worktree_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.conv.worktree_dialog.take() else {
            return;
        };
        let mut outcome = if crate::ui::chrome::modal_backdrop(ctx, "worktree_dialog_backdrop") {
            Outcome::Cancelled
        } else {
            Outcome::Open
        };
        egui::Area::new(egui::Id::new("worktree_dialog"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_frame(ui).show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 64.0).clamp(200.0, 380.0));
                    let drawn = match &mut dialog {
                        WorktreeDialog::New(draft) => render_new(ui, draft),
                        WorktreeDialog::Rename(draft) => render_rename(ui, draft),
                    };
                    if drawn != Outcome::Open {
                        outcome = drawn;
                    }
                });
            });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            outcome = Outcome::Cancelled;
        }
        if outcome == Outcome::Open {
            self.conv.worktree_dialog = Some(dialog);
            return;
        }
        ctx.data_mut(|d| d.remove::<bool>(focused_id()));
        if outcome == Outcome::Confirmed {
            self.confirm_worktree_dialog(ctx, dialog);
        }
    }

    fn confirm_worktree_dialog(&mut self, ctx: &egui::Context, dialog: WorktreeDialog) {
        match dialog {
            WorktreeDialog::New(draft) => {
                let new = NewWorktree {
                    name: Some(draft.name.clone()),
                    start: draft.start.clone(),
                    ..Default::default()
                };
                if !self.start_worktree_chat_at(draft.root.clone(), new) {
                    // Another one is being made: what was typed is not lost.
                    self.conv.worktree_dialog = Some(WorktreeDialog::New(draft));
                }
            }
            WorktreeDialog::Rename(draft) => {
                if let Err(e) = self.rename_worktree(&draft.root, &draft.name) {
                    crate::ui::chrome::show_error_toast(
                        ctx,
                        format!("Could not rename the work tree: {e}"),
                    );
                }
            }
        }
    }
}

fn focused_id() -> egui::Id {
    egui::Id::new("worktree_dialog_focused")
}

fn muted(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).size(FS_SMALL).color(c_text_muted()));
}

fn render_new(ui: &mut egui::Ui, draft: &mut NewDraft) -> Outcome {
    draft.poll();
    if draft.is_listing() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
    crate::ui::chrome::modal_title(ui, "New work tree");
    ui.add_space(4.0);
    muted(
        ui,
        format!(
            "A chat in its own branch and folder of {}, so your checkout stays untouched.",
            draft.project
        ),
    );
    ui.add_space(10.0);
    muted(ui, "Name");
    ui.add_space(4.0);
    let on_it = draft.start.as_ref().is_some_and(|start| start.work_on_it);
    let hint = if on_it {
        "Optional: named after the branch"
    } else {
        "Optional: named after its chat"
    };
    let entered = name_field(ui, &mut draft.name, hint);
    ui.add_space(10.0);
    muted(ui, "Start from");
    ui.add_space(4.0);
    start_field(ui, draft);
    if let Some(error) = &draft.error {
        ui.add_space(4.0);
        ui.label(RichText::new(error).size(FS_SMALL).color(c_error_fg()));
    }
    start_choice(ui, draft);
    ui.add_space(12.0);
    buttons(ui, "Create", entered)
}

/// The branch to start from, and Fetch.
fn start_field(ui: &mut egui::Ui, draft: &mut NewDraft) {
    let current = draft.current_label();
    let shown = match &draft.start {
        Some(start) => start.branch.clone(),
        None => current.clone(),
    };
    let row = egui::vec2(ui.available_width(), 28.0);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
        let label = if draft.fetching {
            "Fetching…"
        } else {
            "Fetch"
        };
        let fetch = ui.add_enabled_ui(!draft.is_listing(), |ui| {
            crate::ui::chrome::ghost_button(ui, label, false)
                .on_hover_text("Get the newest branches and commits from origin")
        });
        if fetch.inner.clicked() {
            let ctx = ui.ctx().clone();
            draft.list_branches(&ctx, true);
        }
        let width = ui.available_width();
        let picked = SelectMenu::new("worktree_start", &shown)
            .framed(width)
            .show(ui, || {
                let mut options = vec![SelectOption::new(current, draft.start.is_none())];
                options.extend(draft.branches.iter().map(|branch| {
                    let selected = draft
                        .start
                        .as_ref()
                        .is_some_and(|s| s.branch == branch.name && s.remote == branch.remote);
                    let group = if branch.remote { "Remote" } else { "Local" };
                    let option = SelectOption::new(branch.name.clone(), selected)
                        .group(Some(group.to_string()));
                    // Open in another work tree or the main checkout.
                    if branch.blocked.is_some() && !branch.remote {
                        option.badge("in use")
                    } else {
                        option
                    }
                }));
                options
            });
        match picked {
            Some(0) => draft.start = None,
            Some(n) => draft.pick(n - 1),
            None => {}
        }
    });
}

/// For a picked branch: a new branch from it, or work on it; and what that means.
fn start_choice(ui: &mut egui::Ui, draft: &mut NewDraft) {
    let Some(start) = draft.start.clone() else {
        return;
    };
    ui.add_space(8.0);
    let branch = &start.branch;
    if let Some(reason) = draft.picked().and_then(|b| b.blocked.as_deref()) {
        muted(ui, format!("Starts a new branch from {branch}. {reason}"));
        return;
    }
    let choice = crate::ui::chrome::segmented_control(
        ui,
        "worktree_start_mode",
        &["New branch from it", "Work on it"],
        usize::from(start.work_on_it),
        None,
    );
    if let Some(choice) = choice {
        draft.work_on_it(choice == 1);
    }
    ui.add_space(6.0);
    muted(
        ui,
        match (start.work_on_it, start.remote) {
            (false, _) => format!("Commits go onto a new branch; {branch} stays as it is."),
            (true, false) => format!("Commits go onto {branch} itself."),
            (true, true) => {
                format!("Commits go onto a new local branch that tracks {branch}.")
            }
        },
    );
}

fn render_rename(ui: &mut egui::Ui, draft: &mut RenameDraft) -> Outcome {
    crate::ui::chrome::modal_title(ui, "Rename work tree");
    ui.add_space(4.0);
    muted(
        ui,
        format!(
            "Changes the name oxi shows. Its branch stays {}. Empty: the default name.",
            draft.branch
        ),
    );
    ui.add_space(10.0);
    let entered = name_field(ui, &mut draft.name, &draft.default);
    ui.add_space(12.0);
    buttons(ui, "Save", entered)
}

/// The name, focused with its text selected when the dialog opens. True when Enter was pressed.
fn name_field(ui: &mut egui::Ui, name: &mut String, hint: &str) -> bool {
    let id = egui::Id::new("worktree_dialog_name");
    let width = ui.available_width();
    let (_, field) = crate::ui::chrome::framed_singleline_input(ui, id, name, hint, width, 8);
    let ctx = ui.ctx().clone();
    if !ctx.data(|d| d.get_temp::<bool>(focused_id()).unwrap_or(false)) {
        field.request_focus();
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(name.chars().count()),
            )));
        state.store(&ctx, id);
        ctx.data_mut(|d| d.insert_temp(focused_id(), true));
    }
    field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

fn buttons(ui: &mut egui::Ui, confirm: &str, entered: bool) -> Outcome {
    let mut outcome = if entered {
        Outcome::Confirmed
    } else {
        Outcome::Open
    };
    let row = egui::vec2(ui.available_width(), 28.0);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
        if crate::ui::chrome::primary_button(ui, confirm)
            .on_hover_text("Enter")
            .clicked()
        {
            outcome = Outcome::Confirmed;
        }
        if crate::ui::chrome::ghost_button(ui, "Cancel", false)
            .on_hover_text("Esc")
            .clicked()
        {
            outcome = Outcome::Cancelled;
        }
    });
    outcome
}
