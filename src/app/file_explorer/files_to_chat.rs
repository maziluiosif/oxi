//! Add to Chat on files: Explorer's files and folders, the file tabs and the editor. A file of the
//! worktree is mentioned as `@path`; what a mention can't give, such as unsaved changes, goes
//! along as text or as an image, by the rules for dropped files (`attachments.rs`).

use std::path::Path;

use eframe::egui;

use super::super::OxiApp;
use super::super::attachments::check_text_size;
use super::super::layout::{DiffSource, TabKey};
use super::super::selection_to_chat::{ChatContent, ChatText, selection_text};
use super::super::state::EditorDocument;
use super::file_tabs::document_key;
use super::untitled::untitled_name;

impl OxiApp {
    /// Adds what the editor shows to a chat: its menu's item and Cmd/Ctrl+Alt+L (Cmd+Shift+L is
    /// Sublime's Split into Lines).
    pub(crate) fn add_editor_to_chat(&mut self, ctx: &egui::Context) {
        self.add_to_chat(ctx, self.editor_content());
    }

    /// What Add to Chat takes from the editor: the selection, else what its tab shows. The
    /// selection is the one drawn last, which the editor only has while it has the keys.
    pub(crate) fn editor_content(&self) -> Result<ChatContent, String> {
        let editor = &self.conv.editor;
        let selection = editor.editor_selection_chars;
        if let Some(document) = editor.active_document().filter(|d| takes_selection(d))
            && let Some((start, end)) = selection.filter(|(start, end)| start < end)
        {
            let name = self.document_name(document);
            let text = selection_text(&document.content, start, end, &name);
            return Ok(ChatContent::Text(text));
        }
        match self.editor_tab() {
            Some((_, key)) => self.tab_content(key),
            None => Err(NOTHING_OPEN.to_owned()),
        }
    }

    /// What Add to Chat takes from the file or folder at `path`: its open buffer while that has
    /// unsaved changes, or when the file itself can't be added (it is gone from disk, or a
    /// server's with a space in its path).
    pub(super) fn file_content(&self, path: &Path) -> Result<ChatContent, String> {
        let resolved = crate::vfs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let buffer = self
            .open_document(&TabKey::File(resolved))
            .filter(|document| document.media.is_none());
        match buffer {
            Some(document) if document.is_dirty() => self.buffer_content(document),
            Some(document) => self
                .path_content(path)
                .or_else(|_| self.buffer_content(document)),
            None => self.path_content(path),
        }
    }

    /// What Add to Chat takes from an editor tab showing `key`. A diff or commit has nothing to
    /// add as a whole.
    pub(super) fn tab_content(&self, key: &TabKey) -> Result<ChatContent, String> {
        if let TabKey::File(path) = key {
            return self.file_content(path);
        }
        match (self.open_document(key), key) {
            (Some(document), _) => self.buffer_content(document),
            // A restored tab that hasn't been shown yet.
            (None, TabKey::Scratchpad) => {
                let path = crate::scratchpad::path();
                let text = crate::scratchpad::read_locked(&path)?;
                whole_text(SCRATCHPAD.to_owned(), &path, &text)
            }
            (None, TabKey::Untitled(n)) => Err(nothing_in(&untitled_name(*n))),
            (None, TabKey::Commit(_)) => Err(READ_ONLY.to_owned()),
            (None, TabKey::Diff { source, .. }) => Err(match source {
                DiffSource::Staged => READ_ONLY.to_owned(),
                _ => "Select the lines of the diff to add first.".to_owned(),
            }),
            _ => Err(NOTHING_OPEN.to_owned()),
        }
    }

    fn open_document(&self, key: &TabKey) -> Option<&EditorDocument> {
        let mut documents = self.conv.editor.documents.iter();
        documents.find(|document| document_key(document) == *key)
    }

    /// All of `document`'s text, as the editor has it.
    fn buffer_content(&self, document: &EditorDocument) -> Result<ChatContent, String> {
        let name = if document.is_scratchpad {
            SCRATCHPAD.to_owned()
        } else {
            self.document_name(document)
        };
        whole_text(name, &document.path, &document.content)
    }

    /// What a text attachment calls `document`: its path from the worktree's root, or all of it
    /// outside; an untitled buffer's name.
    fn document_name(&self, document: &EditorDocument) -> String {
        let root = Path::new(self.active_workspace().root_path.trim());
        super::editor_tabs::copy_path_label(root, &document.path).replace('\\', "/")
    }
}

const SCRATCHPAD: &str = "Scratchpad";
const NOTHING_OPEN: &str = "The editor shows nothing to add.";
const READ_ONLY: &str = "Staged changes and commits can't be added to a chat.";

/// Whether the editor draws `document`'s own text, where it can be selected. Otherwise the last
/// selection it noted is another document's.
fn takes_selection(document: &EditorDocument) -> bool {
    document.media.is_none()
        && !document.shows_markdown_preview()
        && document
            .diff
            .as_ref()
            .is_none_or(|diff| diff.source.editable())
}

fn nothing_in(name: &str) -> String {
    format!("{name} is empty, so there is nothing to add.")
}

/// The text of the buffer or file at `path`, fenced and called `name`.
fn whole_text(name: String, path: &Path, text: &str) -> Result<ChatContent, String> {
    if text.trim().is_empty() {
        return Err(nothing_in(&name));
    }
    check_text_size(&name, text.len() as u64)?;
    let lang = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    Ok(ChatContent::Text(ChatText::fenced(name, lang, text)))
}

#[cfg(test)]
mod tests;
