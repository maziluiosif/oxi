//! Untitled buffers: New File (⌥⌘N on macOS, the palette, "+" › New File) opens an empty
//! buffer as a tab of the worktree, `Untitled-n`, numbered per worktree from the lowest free
//! number (the layout picks it, [`Command::NewUntitled`]).
//!
//! An untitled document has no file: its `path` is only its name, which never matches a real
//! (absolute) path, and nothing reads or writes it on disk. Saving asks for a path and turns
//! the tab into that file's tab ([`Command::SaveUntitled`]), merging into the file's tab and
//! document when it is open already. Closing asks about an unsaved one as it does about a file;
//! quitting keeps it as a draft, and it comes back unsaved on the next start (`hot_exit.rs`).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::super::OxiApp;
use super::super::layout::{Command, TabKey};
use super::super::state::{EditorDocument, EditorState};
use super::EditorLayoutCache;

/// What untitled buffer `n` is called: in its tab, the header and the unsaved prompts.
pub(crate) fn untitled_name(n: u32) -> String {
    format!("Untitled-{n}")
}

impl OxiApp {
    /// New File: an untitled buffer at the end of the active group, in front, its editor
    /// focused.
    pub(crate) fn new_untitled_file(&mut self) {
        let wi = self.conv.active_workspace;
        let n = if self.layouts.is_loaded(&self.layout_root(wi)) {
            self.apply_layout(wi, Command::NewUntitled);
            match self.front_tab() {
                Some((_, TabKey::Untitled(n))) => *n,
                _ => return,
            }
        } else {
            // Before the worktree's tabs have loaded, its open documents are all there is.
            let documents = &self.conv.editor.documents;
            (1..)
                .find(|n| !documents.iter().any(|d| d.untitled == Some(*n)))
                .unwrap_or(1)
        };
        self.push_untitled_document(n);
    }

    /// Opens an empty document for untitled buffer `n` of the shown worktree and shows it.
    pub(super) fn push_untitled_document(&mut self, n: u32) {
        let editor = &mut self.conv.editor;
        editor.documents.push(EditorDocument {
            preview: None,
            pinned: false,
            markdown_preview_open: false,
            path: PathBuf::from(untitled_name(n)),
            is_scratchpad: false,
            untitled: Some(n),
            content: String::new(),
            saved_content: String::new(),
            disk_modified: None,
            externally_modified: false,
            syntax_state: None,
            content_revision: 0,
            dirty: false,
            layout_cache: EditorLayoutCache::default(),
            minimap_cache: None,
            view: Default::default(),
            viewport_width_bits: None,
            viewport_anchor_line: 0,
            media: None,
            diff: None,
        });
        self.show_document(self.conv.editor.documents.len() - 1);
        let editor = &mut self.conv.editor;
        editor.diff_tab_active = false;
        editor.markdown_preview_active = false;
        editor.focus_editor_next_frame = true;
        editor.error = None;
    }

    /// Asks where untitled buffer `n` of workspace `wi` goes: a save dialog that starts in the
    /// worktree root. `None` when the user cancels.
    pub(super) fn ask_where_to_save(&self, wi: usize, n: u32) -> Option<PathBuf> {
        let root = PathBuf::from(&self.conv.workspaces[wi].root_path);
        ask_for_path(&root, &untitled_name(n))
    }

    /// Save (⌘S, the tab's menu) on untitled buffer `n` of workspace `wi`: asks for a path and
    /// saves it there ([`Self::save_untitled_as`]). `false` when the user cancelled or the save
    /// failed, which leaves the error in the editor.
    pub(super) fn save_untitled(&mut self, wi: usize, n: u32) -> bool {
        let Some(path) = self.ask_where_to_save(wi, n) else {
            return false;
        };
        match self.save_untitled_as(wi, n, &path) {
            Ok(()) => true,
            Err(error) => {
                self.conv.editor.error = Some(error);
                false
            }
        }
    }

    /// Writes the text of untitled document `index` of the shown worktree to `path`, before it
    /// closes: Save & close.
    pub(super) fn write_untitled(&mut self, index: usize, path: &Path) -> Result<(), String> {
        let prefs = self.conv.settings.editor.clone();
        write_document(&prefs, &mut self.conv.editor.documents[index], path)?;
        self.refresh_git_after_save();
        Ok(())
    }

    /// Saves untitled buffer `n` of workspace `wi`, shown or not, as `path`: its text goes
    /// there, and its tab becomes the file's tab, or merges into the file's tab if it has one.
    /// Its document becomes the file's, or gives way to the file's document when the worktree
    /// has that open already, which then reads the new text from disk.
    pub(crate) fn save_untitled_as(
        &mut self,
        wi: usize,
        n: u32,
        path: &Path,
    ) -> Result<(), String> {
        let root_path = self.conv.workspaces[wi].root_path.clone();
        let shown = wi == self.conv.active_workspace;
        let prefs = self.conv.settings.editor.clone();
        let editor = &mut self.conv.editor;
        let Some(document) = worktree_documents(editor, &root_path, shown)
            .and_then(|documents| documents.iter_mut().find(|d| d.untitled == Some(n)))
        else {
            return Ok(());
        };
        let (written, path, modified) = write_document(&prefs, document, path)?;
        self.refresh_git_after_save();
        if self.layouts.is_loaded(&self.layout_root(wi)) {
            let path = path.clone();
            self.apply_layout(wi, Command::SaveUntitled { n, path });
        }
        let editor = &mut self.conv.editor;
        editor.text_edit_ids.remove(Path::new(&untitled_name(n)));
        if let Some(documents) = worktree_documents(editor, &root_path, shown) {
            let untitled = documents.iter().position(|d| d.untitled == Some(n));
            let open = documents
                .iter()
                .position(|d| !d.is_scratchpad && d.untitled.is_none() && d.path == path);
            match (untitled, open) {
                (Some(untitled), Some(open)) => {
                    documents[open].sync_from_disk();
                    if shown {
                        editor.remove_document(untitled);
                    } else if let Some(parked) = editor.parked_documents.get_mut(&root_path) {
                        parked.remove(untitled);
                    }
                }
                (Some(untitled), None) => {
                    let document = &mut documents[untitled];
                    document.untitled = None;
                    document.path = path;
                    document.mark_saved(written, modified);
                    // Its name has an extension now: highlight it as such.
                    document.content_revision = document.content_revision.wrapping_add(1);
                    document.syntax_state = None;
                    document.layout_cache = EditorLayoutCache::default();
                    document.minimap_cache = None;
                }
                (None, _) => {}
            }
        }
        if shown {
            let focused = self.conv.editor.file_tabs.window_focused;
            self.follow_file_tabs(focused);
        }
        Ok(())
    }

    fn refresh_git_after_save(&self) {
        if let Some(tx) = &self.conv.git_ui.tx {
            let _ = tx.send(crate::git::GitOp::Refresh);
        }
    }
}

/// Writes `document`'s text to `path`, tidied as on any save. Returns the text written, the
/// path resolved and its modification time.
fn write_document(
    prefs: &crate::settings::EditorSettings,
    document: &mut EditorDocument,
    path: &Path,
) -> Result<(String, PathBuf, Option<SystemTime>), String> {
    super::editor_prefs::tidy_document(prefs, document);
    let written = document.content.clone();
    crate::vfs::write(path, written.as_bytes())
        .map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    let path = crate::vfs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let modified = crate::vfs::modified(&path);
    Ok((written, path, modified))
}

/// The open files of the worktree at `root_path`: the editor's when it is the one `shown`.
fn worktree_documents<'a>(
    editor: &'a mut EditorState,
    root_path: &str,
    shown: bool,
) -> Option<&'a mut Vec<EditorDocument>> {
    if shown {
        Some(&mut editor.documents)
    } else {
        editor
            .parked_documents
            .get_mut(root_path)
            .map(|parked| &mut parked.documents)
    }
}

/// The native save dialog, named `name`, in `root` when it is a local folder (the dialog can't
/// browse an SSH host).
#[cfg(not(test))]
fn ask_for_path(root: &Path, name: &str) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new()
        .set_title("Save As")
        .set_file_name(name);
    if !crate::vfs::is_remote(root) && root.is_dir() {
        dialog = dialog.set_directory(root);
    }
    dialog.save_file()
}

#[cfg(test)]
thread_local! {
    static SAVE_DIALOG_ANSWERS: std::cell::RefCell<std::collections::VecDeque<Option<PathBuf>>> =
        Default::default();
}

/// Tests answer the save dialog ahead of it: the path picked, or `None` for Cancel. An
/// unanswered dialog is cancelled.
#[cfg(test)]
pub(crate) fn answer_save_dialog(answer: Option<PathBuf>) {
    SAVE_DIALOG_ANSWERS.with(|answers| answers.borrow_mut().push_back(answer));
}

#[cfg(test)]
fn ask_for_path(_root: &Path, _name: &str) -> Option<PathBuf> {
    SAVE_DIALOG_ANSWERS.with(|answers| answers.borrow_mut().pop_front().flatten())
}
