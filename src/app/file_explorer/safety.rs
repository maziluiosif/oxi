//! Guard document loss at tab close, reload, and application exit. Quitting keeps unsaved
//! files and untitled buffers as drafts (`hot_exit.rs`): it asks only about what no draft can
//! keep, and about settings that could not be saved.

use std::path::PathBuf;

use eframe::egui::{self, Align, Layout, RichText};

use super::super::{
    OxiApp,
    layout::{Command, ConfirmItem},
    state::{EditorDocument, EditorPrompt},
};
use crate::theme::*;
use crate::ui::chrome::{ghost_button, primary_button};

impl OxiApp {
    /// Whether the prompt asks about `document`: a dirty one, unless Close All leaves it.
    fn dirty_document_in_prompt(&self, document: &EditorDocument, prompt: &EditorPrompt) -> bool {
        document.is_dirty()
            && (!matches!(prompt, EditorPrompt::CloseAll) || !self.document_pinned(document))
    }

    /// Whether a pinned tab shows `document` (its file's tab, or a diff of it), so Close All
    /// leaves it. Without a strip, the old editor tab's own pin.
    fn document_pinned(&self, document: &EditorDocument) -> bool {
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        if !self.layouts.is_loaded(&root) {
            return document.pinned;
        }
        let Some(layout) = self.layouts.store.layout(&root) else {
            return false;
        };
        let key = super::file_tabs::document_key(document);
        let doc = key.document();
        layout
            .groups()
            .into_iter()
            .filter_map(|group| layout.group(group))
            .flat_map(|group| group.tabs().iter().copied())
            .filter(|&tab| self.tab_pinned(wi, tab))
            .any(|tab| {
                layout.tab(tab).is_some_and(|t| {
                    *t.key() == key || (doc.is_some() && t.key().document() == doc)
                })
            })
    }

    pub(crate) fn request_close_editor_tab(&mut self, index: usize) {
        if self.conv.editor.documents[index].is_scratchpad {
            self.autosave_scratchpad(index);
        }
        let document = &self.conv.editor.documents[index];
        if document.is_dirty() {
            self.conv.editor.prompt = Some(EditorPrompt::Close(document.path.clone()));
        } else {
            self.close_editor_document(index);
        }
    }

    /// Close every unpinned editor tab, diff and commit tabs included; unsaved documents ask first
    /// (Save all / Don't save / Cancel).
    pub(crate) fn request_close_all_editor_tabs(&mut self) {
        if let Some(index) = self
            .conv
            .editor
            .documents
            .iter()
            .position(|d| d.is_scratchpad && !self.document_pinned(d))
        {
            self.autosave_scratchpad(index);
        }
        if self
            .conv
            .editor
            .documents
            .iter()
            .any(|d| self.dirty_document_in_prompt(d, &EditorPrompt::CloseAll))
        {
            self.conv.editor.prompt = Some(EditorPrompt::CloseAll);
        } else {
            self.close_all_editor_documents();
        }
    }

    /// Closes every unpinned editor tab, the user having answered for the unsaved ones. With a
    /// strip, that is the layout's Close All, which also closes the tabs whose file has not
    /// loaded yet and asks again about files that got unsaved changes meanwhile (Q52).
    fn close_all_editor_documents(&mut self) {
        let wi = self.conv.active_workspace;
        if self.layouts.is_loaded(&self.layout_root(wi)) {
            let confirmed = self
                .conv
                .editor
                .documents
                .iter()
                .filter(|d| self.dirty_document_in_prompt(d, &EditorPrompt::CloseAll))
                .filter_map(|d| super::file_tabs::document_key(d).document())
                .map(ConfirmItem::UnsavedDocument)
                .collect();
            self.request_close_tabs(Command::CloseEditorTabs { confirmed });
            return;
        }
        self.close_diff_tabs();
        for index in (0..self.conv.editor.documents.len()).rev() {
            if !self.conv.editor.documents[index].pinned {
                self.close_editor_document(index);
            }
        }
    }

    /// Save the dirty documents covered by the prompt, stopping on the first failure. Quitting
    /// covers those no draft keeps, in every worktree. Untitled buffers ask where they go first.
    fn save_dirty_editor_documents(&mut self, prompt: &EditorPrompt) -> bool {
        if matches!(prompt, EditorPrompt::Exit) {
            return self.save_documents_lost_on_quit();
        }
        if !self.save_untitled_documents() {
            return false;
        }
        for index in 0..self.conv.editor.documents.len() {
            if !self.dirty_document_in_prompt(&self.conv.editor.documents[index], prompt) {
                continue;
            }
            if self.conv.editor.documents[index].is_scratchpad {
                self.autosave_scratchpad(index);
                if self.conv.editor.documents[index].is_dirty() {
                    return false;
                }
            } else if let Err(error) = self.save_editor_document(index, false) {
                self.conv.editor.error = Some(format!(
                    "{}: {error} Cancel to review this file.",
                    self.conv.editor.documents[index].path.display()
                ));
                return false;
            }
        }
        true
    }

    /// Asks where each unsaved untitled buffer Close All covers goes and saves it there,
    /// stopping when one is not saved.
    fn save_untitled_documents(&mut self) -> bool {
        let wi = self.conv.active_workspace;
        let untitled: Vec<u32> = self
            .documents_of(wi)
            .iter()
            .filter(|d| self.dirty_document_in_prompt(d, &EditorPrompt::CloseAll))
            .filter_map(|d| d.untitled)
            .collect();
        untitled
            .into_iter()
            .all(|n| self.save_untitled_or_say(wi, n))
    }

    /// Saves untitled buffer `n` of workspace `wi` where the user says. `false`, with the error
    /// in the editor, when it was not saved.
    fn save_untitled_or_say(&mut self, wi: usize, n: u32) -> bool {
        if self.save_untitled(wi, n) {
            return true;
        }
        if self.conv.editor.error.is_none() {
            self.conv.editor.error = Some(format!(
                "{} was not saved. Cancel to review it.",
                super::untitled::untitled_name(n)
            ));
        }
        false
    }

    /// The unsaved documents quitting would lose, in every worktree, by workspace.
    fn documents_lost_on_quit(&self) -> Vec<(usize, &EditorDocument)> {
        (0..self.conv.workspaces.len())
            .flat_map(|wi| {
                self.documents_of(wi)
                    .iter()
                    .filter(move |d| self.lost_on_quit(wi, d))
                    .map(move |d| (wi, d))
            })
            .collect()
    }

    /// Saves the documents quitting would lose, stopping on the first failure. Untitled buffers
    /// ask where they go.
    fn save_documents_lost_on_quit(&mut self) -> bool {
        let lost: Vec<(usize, PathBuf, Option<u32>)> = self
            .documents_lost_on_quit()
            .into_iter()
            .map(|(wi, d)| (wi, d.path.clone(), d.untitled))
            .collect();
        let mut saved_parked = false;
        for (wi, path, untitled) in lost {
            if let Some(n) = untitled {
                if !self.save_untitled_or_say(wi, n) {
                    return false;
                }
                continue;
            }
            if wi == self.conv.active_workspace {
                let Some(index) = self
                    .conv
                    .editor
                    .documents
                    .iter()
                    .position(|d| d.path == path)
                else {
                    continue;
                };
                if self.conv.editor.documents[index].is_scratchpad {
                    self.autosave_scratchpad(index);
                    if self.conv.editor.documents[index].is_dirty() {
                        return false;
                    }
                } else if let Err(error) = self.save_editor_document(index, false) {
                    self.conv.editor.error = Some(format!(
                        "{}: {error} Cancel to review this file.",
                        path.display()
                    ));
                    return false;
                }
                continue;
            }
            let root_path = &self.conv.workspaces[wi].root_path;
            let editor = &mut self.conv.editor;
            let Some(document) = editor
                .parked_documents
                .get_mut(root_path)
                .and_then(|parked| parked.documents.iter_mut().find(|d| d.path == path))
            else {
                continue;
            };
            super::editor_prefs::tidy_document(&self.conv.settings.editor, document);
            if let Err(error) = document.save_to_disk(false) {
                editor.error = Some(format!(
                    "{}: {error} Cancel, then open its work tree to review this file.",
                    path.display()
                ));
                return false;
            }
            saved_parked = true;
        }
        if saved_parked && let Some(tx) = &self.conv.git_ui.tx {
            let _ = tx.send(crate::git::GitOp::Refresh);
        }
        true
    }

    /// Drop a tab and focus the remaining document or the chat composer.
    fn close_editor_document(&mut self, index: usize) {
        self.drop_document(index);
        if self.conv.editor.active.is_some() {
            self.conv.editor.focus_editor_next_frame = true;
        } else if self.conv.editor.documents.is_empty() && !self.editor_in_front() {
            self.focus_active_view_next_frame();
        }
    }

    pub(super) fn request_reload_editor_file(&mut self) {
        if let Some(document) = self.conv.editor.active_document() {
            if document.is_dirty() {
                self.conv.editor.prompt = Some(EditorPrompt::Reload(document.path.clone()));
            } else {
                self.reload_active_editor_file();
            }
        }
    }

    pub(crate) fn guard_editor_exit(&mut self, ctx: &egui::Context) {
        let closing = ctx.input(|i| i.viewport().close_requested());
        // Settings save as they change; write anything still pending before quitting, so
        // only a failed write needs to ask.
        if closing && self.settings_dirty() {
            self.save_settings_page();
        }
        if !closing || self.conv.editor.allow_exit {
            return;
        }
        if let Some(index) = self
            .conv
            .editor
            .documents
            .iter()
            .position(|d| d.is_scratchpad)
        {
            self.autosave_scratchpad(index);
        }
        // Unsaved files and untitled buffers are kept as drafts (hot exit); only what no draft
        // keeps asks.
        if !self.documents_lost_on_quit().is_empty() || self.settings_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.conv.editor.prompt = Some(EditorPrompt::Exit);
        }
    }

    pub(crate) fn render_editor_prompt(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.conv.editor.prompt.clone() else {
            return;
        };
        let (title, description, primary, destructive) = match &prompt {
            EditorPrompt::Close(path) => (
                "Save changes before closing?",
                format!("{} has unsaved changes.", path.display()),
                "Save & close",
                Some("Don't save"),
            ),
            EditorPrompt::Reload(path) => (
                "Reload from disk?",
                format!(
                    "Your unsaved edits to {} will be replaced by the version on disk.",
                    path.display()
                ),
                "Reload",
                None,
            ),
            EditorPrompt::Overwrite { path, .. } => (
                "File changed on disk",
                format!(
                    "{} was changed or removed outside the editor. Overwrite replaces the disk version with your edits.",
                    path.display()
                ),
                "Overwrite",
                None,
            ),
            EditorPrompt::CloseAll => (
                "Save changes before closing?",
                "Some open files have unsaved changes.".into(),
                "Save all & close",
                Some("Don't save"),
            ),
            EditorPrompt::Exit => (
                "Save before quitting?",
                "These have unsaved changes oxi can't keep until it starts again. Save them before closing oxi.".into(),
                "Save all & quit",
                Some("Quit without saving"),
            ),
        };
        let mut save = false;
        let mut discard = false;
        let mut cancel = false;
        crate::ui::chrome::mark_modal_shown(ctx);
        let modal = egui::Modal::new(egui::Id::new("editor_unsaved_prompt"))
            .frame(egui::Frame::NONE)
            .backdrop_color(c_modal_backdrop())
            .show(ctx, |ui| {
                crate::ui::chrome::modal_frame(ui).show(ui, |ui| {
                    ui.set_width(460.0_f32.min(ctx.content_rect().width() - 48.0));
                    crate::ui::chrome::modal_title(ui, title);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(description)
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                    );
                    if matches!(prompt, EditorPrompt::Exit | EditorPrompt::CloseAll) {
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical()
                            .max_height(140.0)
                            .show(ui, |ui| {
                                // Quitting covers what no draft keeps, in every worktree.
                                let documents: Vec<&EditorDocument> = match prompt {
                                    EditorPrompt::Exit => self
                                        .documents_lost_on_quit()
                                        .into_iter()
                                        .map(|(_, d)| d)
                                        .collect(),
                                    _ => self
                                        .conv
                                        .editor
                                        .documents
                                        .iter()
                                        .filter(|d| self.dirty_document_in_prompt(d, &prompt))
                                        .collect(),
                                };
                                for document in documents {
                                    ui.label(
                                        RichText::new(document.path.display().to_string())
                                            .size(FS_SMALL)
                                            .color(c_text()),
                                    );
                                }
                                if matches!(prompt, EditorPrompt::Exit) && self.settings_dirty() {
                                    ui.label(
                                        RichText::new("Settings").size(FS_SMALL).color(c_text()),
                                    );
                                }
                            });
                    }
                    if let Some(error) = &self.conv.editor.error {
                        ui.add_space(8.0);
                        crate::ui::chrome::alert_banner(ui, error, true);
                    }
                    ui.add_space(14.0);
                    let row = egui::vec2(ui.available_width(), 28.0);
                    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                        save = primary_button(ui, primary).clicked();
                        if let Some(label) = destructive {
                            discard = ghost_button(ui, label, true).clicked();
                        }
                        cancel = ghost_button(ui, "Cancel", false)
                            .on_hover_text("Esc")
                            .clicked();
                    });
                });
            });
        // Enter is intentionally left to the focused button; it never silently discards edits.
        if cancel || modal.should_close() {
            if matches!(prompt, EditorPrompt::Exit) {
                // A "Restart to update" was waiting on this quit.
                crate::update::cancel_relaunch();
            }
            self.conv.editor.prompt = None;
            return;
        }
        if !save && !discard {
            return;
        }
        if matches!(prompt, EditorPrompt::CloseAll) {
            if save && !self.save_dirty_editor_documents(&prompt) {
                return;
            }
            self.conv.editor.prompt = None;
            self.conv.editor.error = None;
            self.close_all_editor_documents();
            return;
        }
        if matches!(prompt, EditorPrompt::Exit) {
            if save {
                if !self.save_dirty_editor_documents(&prompt) {
                    return;
                }
                if self.settings_dirty()
                    && let Err(error) = self.conv.settings.save()
                {
                    self.conv.editor.error = Some(crate::settings::save_error_message(&error));
                    return;
                }
            }
            self.conv.editor.allow_exit = true;
            self.conv.editor.prompt = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let path = match &prompt {
            EditorPrompt::Close(path)
            | EditorPrompt::Reload(path)
            | EditorPrompt::Overwrite { path, .. } => path,
            EditorPrompt::CloseAll | EditorPrompt::Exit => unreachable!(),
        };
        let Some(index) = self
            .conv
            .editor
            .documents
            .iter()
            .position(|d| &d.path == path)
        else {
            self.conv.editor.prompt = None;
            return;
        };
        match prompt {
            EditorPrompt::Close(path) => {
                if save {
                    if let Some(n) = self.conv.editor.documents[index].untitled {
                        let wi = self.conv.active_workspace;
                        let Some(target) = self.ask_where_to_save(wi, n) else {
                            // The dialog was cancelled, and so is the close.
                            self.conv.editor.prompt = None;
                            return;
                        };
                        if let Err(error) = self.write_untitled(index, &target) {
                            self.conv.editor.error = Some(error);
                            return;
                        }
                    } else if self.conv.editor.documents[index].is_scratchpad {
                        self.autosave_scratchpad(index);
                        if self.conv.editor.documents[index].is_dirty() {
                            return;
                        }
                    } else if let Err(error) = self.save_editor_document(index, false) {
                        self.conv.editor.error = Some(error);
                        if self.conv.editor.documents[index].externally_modified {
                            self.conv.editor.prompt = Some(EditorPrompt::Overwrite {
                                path,
                                close_after: true,
                            });
                        }
                        return;
                    }
                }
                self.close_editor_document(index);
            }
            EditorPrompt::Reload(_) => {
                self.show_document(index);
                self.reload_active_editor_file();
                if self.conv.editor.error.is_some() {
                    return;
                }
            }
            EditorPrompt::Overwrite { close_after, .. } => {
                if let Err(error) = self.save_editor_document(index, true) {
                    self.conv.editor.error = Some(error);
                    return;
                }
                if close_after {
                    self.close_editor_document(index);
                }
            }
            EditorPrompt::CloseAll | EditorPrompt::Exit => unreachable!(),
        }
        self.conv.editor.prompt = None;
        self.conv.editor.error = None;
    }
}
