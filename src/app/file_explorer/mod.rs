//! Workspace file explorer and multi-tab text editor.

use super::OxiApp;
use super::layout::GroupId;
use crate::text_find::{FindOptions, FindResults, find_matches};
use crate::theme::c_warning_fg;
use eframe::egui::{self, RichText, Ui};

mod code_navigation;
mod completion;
mod diff_editor;
mod diff_tabs;
mod document_view;
mod documents;
mod editor_body;
mod editor_commands;
mod editor_logic;
mod editor_paint;
mod editor_pane;
mod editor_prefs;
mod editor_tabs;
mod editor_text;
mod explorer_tree;
mod file_operations;
mod file_picker;
mod file_tabs;
mod files_to_chat;
mod find_replace;
mod folding;
mod hot_exit;
mod image_diff;
mod layout_cache;
mod line_layout;
mod markdown_preview;
mod media_view;
mod minimap;
mod multi_cursor;
mod navigation_diff;
mod project_search;
mod remote_io;
mod safety;
mod status_info;
mod support;
mod syntax_window;
mod untitled;
mod worktree_files;

#[cfg(test)]
mod no_tabs_tests;
#[cfg(test)]
mod tests;

pub(crate) use code_navigation::CodeNavState;
pub(crate) use document_view::DocumentPreview;
pub(crate) use editor_commands::chord_pending;
pub(crate) use editor_pane::DocumentTab;
pub(crate) use editor_pane::{EditorGroup, EditorPane, GroupEditor, OtherGroups};
pub(crate) use editor_tabs::digit;
pub(crate) use file_picker::{PickerCache, PickerOutline, workspace_file_list};
pub(crate) use file_tabs::{FileTabAction, FileTabLook, FileTabState};
pub(crate) use find_replace::{FindCache, find_field_id};
pub(crate) use hot_exit::FileDrafts;
pub(crate) use line_layout::hanging_paragraph;
pub(crate) use minimap::MinimapGeometry;
#[cfg(test)]
pub(crate) use multi_cursor::text_point;
pub(crate) use multi_cursor::{DocumentId, DocumentView};
pub(crate) use project_search::{FIND_REFERENCES_REQUEST, ProjectSearchState, search_json};
pub(crate) use remote_io::RemoteIo;
pub(crate) use support::{file_icon, fuzzy_path_score};
pub(crate) use untitled::untitled_name;
pub(crate) use worktree_files::ParkedDocuments;

pub(crate) use diff_editor::{Change as DiffChange, DiffSource, DocumentDiff};
pub(crate) use explorer_tree::{ExplorerCache, git_status_color};
pub(crate) use layout_cache::EditorLayoutCache;
pub(crate) use media_view::MediaKind;

impl OxiApp {
    /// The editor of `group`: its file, diff or commit tab in front.
    pub(crate) fn render_text_editor(&mut self, ui: &mut Ui, group: GroupId) {
        self.poll_code_navigation();
        self.forget_closed_texts(ui.ctx());
        self.follow_pane();
        let Some(pane) = self.editor_pane(group) else {
            return;
        };
        self.conv.editor.group_editor_mut(&pane).editor_area =
            Some((ui.ctx().cumulative_frame_nr(), ui.max_rect()));
        if let Some(index) = pane.document {
            self.bring_up_view(&pane.group.0, index, &pane.key);
        }
        let revision = |app: &Self| Some(app.conv.editor.document_of(&pane)?.content_revision);
        let before = revision(self);
        let id = self.pane_id(&pane);
        ui.scope_builder(egui::UiBuilder::new().id(id), |ui| {
            self.render_editor_pane(ui, &pane);
        });
        if revision(self) != before {
            // Another group may have drawn this document already.
            ui.ctx().request_repaint();
        }
        self.follow_pane();
    }

    fn render_editor_pane(&mut self, ui: &mut Ui, pane: &EditorPane) {
        self.render_editor_tabs(ui, pane);
        if self.shows_patch(&pane.key) {
            self.render_patch_tab(ui, pane);
            return;
        }
        let Some((index, document)) = pane.document.zip(self.conv.editor.document_of(pane)) else {
            self.render_unopened_file_tab(ui, pane);
            return;
        };
        if let Some(kind) = document.media {
            self.render_media_view(ui, index, kind);
            return;
        }

        // A restored buffer whose file changed while oxi was closed (hot exit).
        self.render_changed_on_disk(ui, index);
        // Changes to other lines merge in on their own (see `take_in_disk_text`); this is the
        // rest: a removed or unreadable file, or edits to the same lines on both sides.
        let external = self
            .conv
            .editor
            .document_of(pane)
            .filter(|document| document.externally_modified)
            .map(|document| (document.path.clone(), document.is_dirty()));
        if let Some((path, dirty)) = external {
            ui.horizontal(|ui| {
                let note = if dirty {
                    "File changed on disk in lines you also edited."
                } else {
                    "File changed on disk."
                };
                ui.label(
                    RichText::new(note)
                        .size(crate::theme::FS_SMALL)
                        .color(c_warning_fg()),
                );
                if crate::ui::chrome::mini_button(ui, "Reload from disk").clicked() {
                    self.request_reload_editor_file(index);
                }
                if dirty && crate::ui::chrome::mini_button(ui, "Keep mine").clicked() {
                    self.conv.editor.prompt = Some(super::state::EditorPrompt::Overwrite {
                        path,
                        close_after: false,
                    });
                }
            });
        }
        self.render_editor_error(ui, pane);

        if let Some(document) = self.conv.editor.document_of(pane)
            && document.shows_markdown_preview()
        {
            markdown_preview::render_preview(ui, &document.path, &document.content);
            return;
        }

        if self.conv.editor.group_editor(pane).find_open {
            // Find floats over the bottom of the editor instead of participating in layout.
            // Opening/closing it therefore cannot resize the editor viewport or alter its scroll.
            let editor_rect = ui.available_rect_before_wrap();
            self.render_editor_document(ui, pane);
            let panel_height = self.find_panel_height(pane);
            let panel_rect = egui::Rect::from_min_size(
                egui::pos2(editor_rect.left(), editor_rect.bottom() - panel_height),
                egui::vec2(editor_rect.width(), panel_height),
            );
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(panel_rect)
                    .sense(egui::Sense::hover()),
                |ui| self.render_find_replace(ui, pane),
            );
        } else {
            self.render_editor_document(ui, pane);
        }
    }

    /// The pane's document: its diff when diff mode is on, otherwise the plain editor.
    fn render_editor_document(&mut self, ui: &mut Ui, pane: &EditorPane) {
        if self
            .conv
            .editor
            .document_of(pane)
            .is_some_and(|document| document.tab.diff.is_some())
        {
            self.render_diff_editor(ui, pane);
        } else {
            self.render_editor_body(ui, pane, None);
        }
    }

    /// What went wrong last, above the editor the commands act on.
    fn render_editor_error(&mut self, ui: &mut Ui, pane: &EditorPane) {
        if self.conv.editor.follows(pane)
            && let Some(error) = self.conv.editor.error.clone()
            && crate::ui::chrome::dismissible_notice(ui, "editor_error", &error)
        {
            self.conv.editor.error = None;
        }
    }
}
