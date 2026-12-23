//! Editor definition/history navigation, and what the diff views ask for (open a file at a
//! line, stage / unstage / revert a block).

use std::path::PathBuf;

use eframe::egui;

use super::super::OxiApp;
use super::editor_logic::char_index_to_byte;

impl OxiApp {
    pub(super) fn navigate_editor_history(&mut self, forward: bool) {
        let target = if forward {
            self.conv.editor.navigation_forward.pop()
        } else {
            self.conv.editor.navigation_back.pop()
        };
        let Some((path, range)) = target else {
            return;
        };
        if let Some(current) = self.conv.editor.active_document() {
            // The caret is tracked as a char index each frame; resolve it to a byte offset only
            // here, when a jump actually records the current location.
            let byte = char_index_to_byte(
                &current.content,
                self.conv.editor.side.navigation_cursor_char,
            );
            let current_location = (current.path.clone(), byte..byte);
            if forward {
                self.conv.editor.navigation_back.push(current_location);
            } else {
                self.conv.editor.navigation_forward.push(current_location);
            }
        }
        self.open_editor_file(path.clone());
        self.conv.editor.navigation_target = Some((path, range));
        // History jumps land on a selection like definition jumps; keep the caret live.
        self.conv.editor.focus_editor_next_frame = true;
    }

    /// What a diff view asked for: open a file at a line, stage / unstage / revert a block.
    pub(crate) fn apply_diff_action(&mut self, action: crate::ui::diff_view::DiffAction) {
        let (path, line) = match action {
            crate::ui::diff_view::DiffAction::OpenFile { path, line } => (path, line),
            crate::ui::diff_view::DiffAction::Block { action, block } => {
                self.apply_git_block(action, block);
                return;
            }
            crate::ui::diff_view::DiffAction::ToggleWrap => {
                self.toggle_word_wrap();
                return;
            }
        };
        let path = PathBuf::from(&self.active_workspace().root_path).join(path);
        if let Some(document_path) = self.open_file_at_line(path, line) {
            self.conv.editor.git_full_highlight_path = Some(document_path);
        }
    }

    /// Open `path` in the editor (without revealing it in the Explorer) with the caret at the
    /// start of 1-based `line`. Returns the opened document's path, `None` when it could not
    /// be opened (outside the workspace, unreadable).
    pub(crate) fn open_file_at_line(
        &mut self,
        path: PathBuf,
        line: Option<usize>,
    ) -> Option<PathBuf> {
        let wanted = crate::vfs::canonicalize(&path).ok()?;
        self.open_editor_file_only(path);
        let document = self
            .conv
            .editor
            .active_document()
            .filter(|document| document.path == wanted)?;
        let document_path = document.path.clone();
        if let Some(line) = line {
            let byte = line_start_byte(&document.content, line.saturating_sub(1));
            self.conv.editor.navigation_target = Some((document_path.clone(), byte..byte));
        }
        self.conv.editor.focus_editor_next_frame = true;
        Some(document_path)
    }
}

impl OxiApp {
    /// A per-block action from the git diff view, run by the git worker.
    fn apply_git_block(
        &mut self,
        action: crate::ui::diff_view::BlockAction,
        block: crate::ui::diff_view::DiffBlock,
    ) {
        use crate::git::{BlockEdit, BlockTarget};
        use crate::ui::diff_view::BlockAction;
        let edit = match action {
            BlockAction::Revert => revert_edit(block, BlockTarget::WorkTree),
            BlockAction::Unstage => revert_edit(block, BlockTarget::Index),
            BlockAction::Stage => BlockEdit {
                path: block.path,
                target: BlockTarget::Index,
                start: block.old_start,
                expected: block.old_lines,
                replacement: block.new_lines,
            },
        };
        if edit.target == BlockTarget::WorkTree {
            let path = PathBuf::from(&self.active_workspace().root_path).join(&edit.path);
            let dirty = self
                .conv
                .editor
                .documents
                .iter()
                .any(|document| document.path == path && document.is_dirty());
            if dirty {
                self.conv.git.error = Some(format!(
                    "{} has unsaved edits in the editor; save it first",
                    edit.path
                ));
                return;
            }
        }
        self.request(crate::git::GitOp::ApplyBlock(edit));
    }

    /// Splice a block edit into an open document as one undoable step.
    pub(crate) fn edit_document_block(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        edit: &crate::git::BlockEdit,
    ) -> Result<(), String> {
        let Some(document) = self.conv.editor.documents.get_mut(index) else {
            return Ok(());
        };
        let updated = crate::git::splice_lines(&document.content, edit)?;
        let caret_byte = line_start_byte(&updated, edit.start.saturating_sub(1));
        let caret = egui::text::CCursor::new(updated[..caret_byte].chars().count());
        let id = self.conv.editor.text_edit_ids.get(&document.path).copied();
        if let Some(id) = id
            && let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id)
        {
            let mut undoer = state.undoer();
            let before = state.cursor.char_range().unwrap_or_default();
            undoer.add_undo(&(before, document.content.clone()));
            let after = egui::text::CCursorRange::one(caret);
            undoer.add_undo(&(after, updated.clone()));
            state.set_undoer(undoer);
            state.cursor.set_char_range(Some(after));
            state.store(ctx, id);
        }
        document.content = updated;
        let _ = super::editor_body::mark_document_edited(document);
        Ok(())
    }
}

/// Put a block's old lines back in place of its new ones, in `target`.
fn revert_edit(
    block: crate::ui::diff_view::DiffBlock,
    target: crate::git::BlockTarget,
) -> crate::git::BlockEdit {
    crate::git::BlockEdit {
        path: block.path,
        target,
        start: block.new_start,
        expected: block.new_lines,
        replacement: block.old_lines,
    }
}

/// Byte offset where 0-based `line` starts (end of text past the last line).
pub(super) fn line_start_byte_pub(content: &str, line: usize) -> usize {
    line_start_byte(content, line)
}

fn line_start_byte(content: &str, line: usize) -> usize {
    content.split_inclusive('\n').take(line).map(str::len).sum()
}
