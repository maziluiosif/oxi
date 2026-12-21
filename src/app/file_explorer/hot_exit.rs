//! Hot exit: quitting never asks about unsaved files. An unsaved file or untitled buffer that is
//! a tab of its worktree's layout is kept as a draft, `drafts/<tab-id>` in the worktree's state
//! folder ([`persist::draft_file`]), and comes back unsaved on the next start.
//!
//! - The draft is written with the layout debounce and at quit, before `layout.json`. The tab
//!   records what its file was like on disk ([`Draft`]): the mtime and length of the text its
//!   unsaved changes are against.
//! - Saving or discarding the buffer deletes the draft.
//! - On the next start the buffer is restored as soon as its worktree's tabs load. If its file
//!   changed on disk meanwhile, the editor offers Compare, Keep mine or Reload from disk; if the
//!   file is gone, the buffer stays, unsaved, with a missing file.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::time::SystemTime;

use eframe::egui;

use super::super::OxiApp;
use super::super::layout::{DiskStamp, Draft, TabId, TabKey, persist};
use super::super::state::EditorDocument;
use super::EditorLayoutCache;
use super::file_tabs::document_key;
use super::untitled::untitled_name;

/// Which text of a document a draft holds: the document's revision and length.
type Revision = (u64, usize);

/// What the drafts of this session hold, kept beside the layouts.
#[derive(Default)]
pub(crate) struct FileDrafts {
    /// The text in each tab's draft file, by worktree root and tab.
    written: HashMap<(PathBuf, TabId), Revision>,
    /// Restored buffers whose file changed on disk while oxi was closed, by path: the editor
    /// asks what to do until the user picks.
    changed_on_disk: HashSet<PathBuf>,
    /// The unsaved buffers' revisions last frame, to notice an edit.
    seen: Option<u64>,
}

impl FileDrafts {
    /// Worktree `root` was removed and its state folder deleted: none of its drafts is written.
    pub(crate) fn forget_root(&mut self, root: &std::path::Path) {
        self.written.retain(|(r, _), _| r != root);
    }
}

impl OxiApp {
    /// The tab whose draft can keep `document` of workspace `wi`: an unsaved-able file or
    /// untitled buffer that is a tab of the worktree's layout, once that has loaded.
    fn draft_tab(&self, wi: usize, document: &EditorDocument) -> Option<TabId> {
        if document.is_scratchpad || document.media.is_some() {
            return None;
        }
        let root = self.layout_root(wi);
        if !self.layouts.is_loaded(&root) {
            return None;
        }
        self.layouts
            .store
            .layout(&root)?
            .find(&document_key(document))
    }

    /// The documents of workspace `wi` a draft can keep, with their tabs.
    fn keepable_documents(&self, wi: usize) -> Vec<(TabId, &EditorDocument)> {
        self.documents_of(wi)
            .iter()
            .filter_map(|d| Some((self.draft_tab(wi, d)?, d)))
            .collect()
    }

    /// Whether quitting would lose `document` of workspace `wi`: it has unsaved changes no
    /// draft keeps. That is the scratchpad when it could not save itself, and a document whose
    /// worktree's tabs have not loaded (a remote before its chat list) or that no file tab
    /// shows (only a diff).
    pub(crate) fn lost_on_quit(&self, wi: usize, document: &EditorDocument) -> bool {
        document.is_dirty() && self.draft_tab(wi, document).is_none()
    }

    /// Writes every unsaved file and untitled buffer of a worktree whose tabs have loaded to its
    /// tab's draft file, unless the file holds that text already, and records on the tab what
    /// the file was like on disk: at quit, before `layout.json` is flushed.
    pub(crate) fn save_file_drafts(&mut self) {
        if self.write_file_drafts() {
            self.layouts.changed();
        }
    }

    /// [`Self::save_file_drafts`], for a `layout.json` write that is due anyway. Returns whether
    /// a tab's record changed.
    pub(crate) fn write_file_drafts(&mut self) -> bool {
        let data_dir = crate::app_dirs::data_dir();
        let mut changed = false;
        for wi in 0..self.conv.workspaces.len() {
            let root = self.layout_root(wi);
            let layout = self.layouts.store.layout(&root);
            let drafts = &self.conv.editor.file_drafts;
            let due: Vec<(TabId, Option<String>, Draft, Revision)> = self
                .keepable_documents(wi)
                .into_iter()
                .filter(|(_, d)| d.is_dirty())
                .map(|(tab, d)| {
                    let kept = layout.and_then(|l| l.tab(tab)).and_then(|t| t.draft());
                    let revision = (d.content_revision, d.content.len());
                    let stale = kept.is_none()
                        || drafts.written.get(&(root.clone(), tab)) != Some(&revision);
                    let draft = match kept {
                        // Until the user picks, the draft stays against the file it was.
                        Some(kept) if drafts.changed_on_disk.contains(&d.path) => kept,
                        _ => draft_of(d),
                    };
                    (tab, stale.then(|| d.content.clone()), draft, revision)
                })
                .collect();
            for (tab, text, draft, revision) in due {
                if let Some(text) = text {
                    let file = persist::draft_file(&data_dir, &root, tab);
                    if let Err(e) = crate::fsutil::write_atomic_private(&file, text.as_bytes()) {
                        log::warn!("Could not keep an unsaved buffer: {e}");
                        continue;
                    }
                    let written = &mut self.conv.editor.file_drafts.written;
                    written.insert((root.clone(), tab), revision);
                }
                changed |= self.layouts.store.set_draft(&root, tab, Some(draft));
            }
        }
        changed
    }

    /// Every frame: a buffer that is no longer unsaved (saved, reloaded, its edits undone, merged
    /// into another tab) loses its draft at once, and an edit to an unsaved one is a change to
    /// save with the layout debounce.
    pub(crate) fn watch_file_drafts(&mut self) {
        let mut clean = Vec::new();
        let mut hasher = DefaultHasher::new();
        for wi in 0..self.conv.workspaces.len() {
            let root = self.layout_root(wi);
            let Some(layout) = self.layouts.store.layout(&root) else {
                continue;
            };
            for (tab, document) in self.keepable_documents(wi) {
                if document.is_dirty() {
                    (
                        &root,
                        tab,
                        document.content_revision,
                        document.content.len(),
                    )
                        .hash(&mut hasher);
                } else if layout.tab(tab).and_then(|t| t.draft()).is_some() {
                    clean.push((wi, tab));
                }
            }
        }
        for (wi, tab) in clean {
            self.delete_file_draft(wi, tab);
        }
        // A restored buffer that was saved, reloaded or closed has settled its change on disk.
        let editor = &mut self.conv.editor;
        if !editor.file_drafts.changed_on_disk.is_empty() {
            let unsaved: HashSet<PathBuf> = editor
                .all_documents()
                .filter(|d| d.is_dirty())
                .map(|d| d.path.clone())
                .collect();
            editor
                .file_drafts
                .changed_on_disk
                .retain(|path| unsaved.contains(path));
        }
        let seen = Some(hasher.finish());
        let drafts = &mut self.conv.editor.file_drafts;
        if drafts.seen != seen {
            if drafts.seen.is_some() {
                self.layouts.changed();
            }
            drafts.seen = seen;
        }
    }

    /// Deletes the draft of tab `tab` of workspace `wi`: its buffer was saved or discarded.
    pub(crate) fn delete_file_draft(&mut self, wi: usize, tab: TabId) {
        let root = self.layout_root(wi);
        let file = persist::draft_file(&crate::app_dirs::data_dir(), &root, tab);
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                log::warn!("Could not delete {}: {e}", file.display());
            }
            _ => {}
        }
        self.conv
            .editor
            .file_drafts
            .written
            .remove(&(root.clone(), tab));
        if self.layouts.store.set_draft(&root, tab, None) {
            self.layouts.changed();
        }
    }

    /// Worktree `wi`'s tabs have loaded: the buffers its tabs kept come back as unsaved
    /// documents, shown or parked with the worktree's other files. A tab whose draft file is
    /// gone keeps nothing.
    pub(crate) fn restore_file_drafts(&mut self, wi: usize) {
        let root = self.layout_root(wi);
        let Some(layout) = self.layouts.store.layout(&root) else {
            return;
        };
        let kept: Vec<(TabId, TabKey, Draft)> = layout
            .groups()
            .into_iter()
            .filter_map(|g| layout.group(g))
            .flat_map(|g| g.tabs().iter().copied())
            .filter_map(|id| {
                let tab = layout.tab(id)?;
                Some((id, tab.key().clone(), tab.draft()?))
            })
            .collect();
        let data_dir = crate::app_dirs::data_dir();
        let mut changed = false;
        for (tab, key, draft) in kept {
            let text = std::fs::read(persist::draft_file(&data_dir, &root, tab))
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok());
            let Some(text) = text else {
                changed |= self.layouts.store.set_draft(&root, tab, None);
                continue;
            };
            let Some((document, changed_on_disk)) = restored_document(&key, text, draft) else {
                continue;
            };
            let drafts = &mut self.conv.editor.file_drafts;
            let revision = (document.content_revision, document.content.len());
            drafts.written.insert((root.clone(), tab), revision);
            if changed_on_disk {
                drafts.changed_on_disk.insert(document.path.clone());
            }
            self.keep_restored_document(wi, document);
        }
        if changed {
            self.layouts.changed();
        }
    }

    /// Adds `document` to worktree `wi`'s open files without showing it, unless that worktree
    /// has it open already.
    fn keep_restored_document(&mut self, wi: usize, document: EditorDocument) {
        let key = document_key(&document);
        if self.documents_of(wi).iter().any(|d| document_key(d) == key) {
            return;
        }
        let editor = &mut self.conv.editor;
        if wi == self.conv.active_workspace {
            editor.documents.push(document);
        } else {
            let root_path = self.conv.workspaces[wi].root_path.clone();
            let parked = editor.parked_documents.entry(root_path).or_default();
            parked.documents.push(document);
        }
    }
}

impl OxiApp {
    /// Whether the shown document is a restored buffer whose file changed on disk while oxi was
    /// closed, and the user has not picked what to do yet.
    pub(crate) fn changed_on_disk_shown(&self) -> bool {
        self.conv.editor.active_document().is_some_and(|d| {
            d.is_dirty()
                && self
                    .conv
                    .editor
                    .file_drafts
                    .changed_on_disk
                    .contains(&d.path)
        })
    }

    /// Above the shown document when its file changed on disk while oxi was closed: Compare
    /// (the file on disk against the buffer), Keep mine (the buffer stays, unsaved, now against
    /// the file as it is) or Reload from disk (the buffer is discarded).
    pub(crate) fn render_changed_on_disk(&mut self, ui: &mut egui::Ui) {
        if !self.changed_on_disk_shown() {
            return;
        }
        let Some(index) = self.conv.editor.active else {
            return;
        };
        let (mut compare, mut keep, mut reload) = (false, false, false);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Changed on disk while oxi was closed.")
                    .size(crate::theme::FS_SMALL)
                    .color(crate::theme::c_warning_fg()),
            );
            compare = crate::ui::chrome::mini_button(ui, "Compare").clicked();
            keep = crate::ui::chrome::mini_button(ui, "Keep mine").clicked();
            reload = crate::ui::chrome::mini_button(ui, "Reload from disk").clicked();
        });
        let path = self.conv.editor.documents[index].path.clone();
        if compare {
            self.open_document_diff(index, super::DiffSource::Unsaved, None);
        } else if keep {
            self.conv.editor.file_drafts.changed_on_disk.remove(&path);
        } else if reload {
            self.conv.editor.file_drafts.changed_on_disk.remove(&path);
            self.reload_active_editor_file();
        }
    }
}

/// What a draft records about `document`'s file: its mtime and length on disk as the document
/// last saw them, which its unsaved changes are against.
fn draft_of(document: &EditorDocument) -> Draft {
    let disk = match document.untitled {
        Some(_) => None,
        None => document
            .disk_modified
            .map(|modified| DiskStamp::new(modified, document.saved_content.len() as u64)),
    };
    Draft { disk }
}

/// The document a tab with `key` comes back as from its draft, `text`, and whether its file
/// changed on disk while oxi was closed. A file that is gone comes back unsaved, with nothing on
/// disk to compare with.
fn restored_document(key: &TabKey, text: String, draft: Draft) -> Option<(EditorDocument, bool)> {
    let restored = match key {
        TabKey::Untitled(n) => {
            let path = PathBuf::from(untitled_name(*n));
            let dirty = !text.is_empty();
            (
                document(path, Some(*n), text, String::new(), None, dirty),
                false,
            )
        }
        TabKey::File(path) => match super::documents::load_document(path) {
            Ok((disk, None, modified)) => {
                let now = modified.map(|m| DiskStamp::new(m, disk.len() as u64));
                // A draft that matches the file is no longer unsaved: it goes next frame.
                let dirty = text != disk;
                let changed = dirty && draft.changed_on_disk(now);
                let document = document(path.clone(), None, text, disk, modified, dirty);
                (document, changed)
            }
            // The file is no longer text the editor can open: the buffer is all there is.
            Ok((_, Some(_), modified)) => {
                let document = document(path.clone(), None, text, String::new(), modified, true);
                (document, true)
            }
            Err(_) => {
                let document = document(path.clone(), None, text, String::new(), None, true);
                (document, false)
            }
        },
        _ => return None,
    };
    Some(restored)
}

/// A text document at `path` showing `content`, against `saved_content` on disk.
fn document(
    path: PathBuf,
    untitled: Option<u32>,
    content: String,
    saved_content: String,
    disk_modified: Option<SystemTime>,
    dirty: bool,
) -> EditorDocument {
    EditorDocument {
        preview: None,
        pinned: false,
        markdown_preview_open: false,
        path,
        is_scratchpad: false,
        untitled,
        content,
        saved_content,
        disk_modified,
        externally_modified: false,
        syntax_state: None,
        content_revision: 0,
        dirty,
        layout_cache: EditorLayoutCache::default(),
        minimap_cache: None,
        view: Default::default(),
        viewport_width_bits: None,
        viewport_anchor_line: 0,
        media: None,
        diff: None,
    }
}

#[cfg(test)]
mod tests;
