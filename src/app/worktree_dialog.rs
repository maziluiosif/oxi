//! The "New work tree" and "Rename work tree" dialogs.

use std::path::PathBuf;

use eframe::egui::{self, Align, Align2, Layout, RichText, Vec2};

use super::OxiApp;
use crate::git::worktree::NewWorktree;
use crate::theme::{FS_SMALL, c_text_muted};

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
        let root = match &self.conv.workspaces[wi].worktree {
            Some(info) => info.main_root.clone(),
            None => PathBuf::from(&self.conv.workspaces[wi].root_path),
        };
        if self.is_remote_workspace(wi) {
            self.notify_composer("Work trees are not available in remote projects");
            return;
        }
        self.conv.worktree_dialog = Some(WorktreeDialog::New(NewDraft {
            root,
            project: self.sidebar_project_label(project),
            name: String::new(),
        }));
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
    let entered = name_field(ui, &mut draft.name, "Optional: named after its chat");
    ui.add_space(12.0);
    buttons(ui, "Create", entered)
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
