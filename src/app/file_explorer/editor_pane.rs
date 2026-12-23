//! The editor of one group: which tab and document it draws ([`EditorPane`]), and what it keeps
//! beside them ([`EditorSide`]). Everything that draws the editor is told its pane; commands act
//! on the followed one ([`OxiApp::followed_pane`]).

use eframe::egui::Rect;

use super::super::OxiApp;
use super::super::layout::{GroupId, TabKey};
use super::super::state::{EditorDocument, EditorState};
use super::file_tabs::document_key;
use super::{FindCache, FindOptions};

/// What a group's editor draws: the file, diff or commit tab in front there. Taken afresh each
/// frame, since `document` is a place in a list that closing a file shifts.
#[derive(Clone, Debug)]
pub(crate) struct EditorPane {
    pub(crate) key: TabKey,
    /// Its document in `EditorState.documents`. None for Git's patch, and for a file that is not
    /// open (yet).
    pub(crate) document: Option<usize>,
}

/// A group's Find panel, and what its editor last drew.
#[derive(Default)]
pub struct EditorSide {
    pub find_open: bool,
    /// Whether the bottom search panel also shows replacement controls.
    pub find_replace_open: bool,
    pub find_query: String,
    /// Regex / case-sensitive / whole-word toggles.
    pub find_options: FindOptions,
    pub replace_query: String,
    /// Selected occurrence in the document's current search results.
    pub find_active_match: usize,
    pub find_last_query: String,
    pub find_last_options: FindOptions,
    /// Byte offset the incremental search starts from: the editor selection when Find opened.
    pub find_origin_byte: usize,
    /// Matches for the document, reused until its text, the query or the options change.
    pub find_cache: Option<FindCache>,
    /// Select the whole Find query on its next render, so typing replaces it.
    pub find_select_query_next_frame: bool,
    /// Whether the current query has already navigated to its first match.
    pub find_has_navigated: bool,
    /// Move the editor caret to `find_active_match` on the next render.
    pub find_select_pending: bool,
    /// Reveal `find_active_match` without moving the editor caret or taking focus from Find.
    pub find_reveal_pending: bool,
    /// Return keyboard focus to the editor after Find is closed, preserving its current match.
    pub find_focus_editor_pending: bool,
    /// Move keyboard focus into the Find input on its next render.
    pub focus_find_next_frame: bool,
    /// Primary editor selection (sorted char indices) as of the last editor frame.
    pub editor_selection_chars: Option<(usize, usize)>,
    /// Last caret char index observed in the document, resolved to a byte offset only when a
    /// navigation jump records it (avoids a per-frame walk of the whole file).
    pub navigation_cursor_char: usize,
    /// Editor column rect and the frame it was drawn in; the picker centers over it instead
    /// of over the whole window (where it spilled into the git panel).
    pub editor_area: Option<(u64, Rect)>,
}

impl EditorState {
    /// The state of `pane`'s group.
    pub(crate) fn side_of(&self, _pane: &EditorPane) -> &EditorSide {
        &self.side
    }

    pub(crate) fn side_of_mut(&mut self, _pane: &EditorPane) -> &mut EditorSide {
        &mut self.side
    }

    pub(crate) fn document_of(&self, pane: &EditorPane) -> Option<&EditorDocument> {
        self.documents.get(pane.document?)
    }

    /// The state of `pane`'s group and its document, both to change.
    pub(super) fn parts_of(
        &mut self,
        pane: &EditorPane,
    ) -> (&mut EditorSide, Option<&mut EditorDocument>) {
        let document = pane
            .document
            .and_then(|index| self.documents.get_mut(index));
        (&mut self.side, document)
    }
}

impl OxiApp {
    /// What `group`'s editor draws. None when its tab in front is no file, diff or commit.
    pub(crate) fn editor_pane(&self, group: GroupId) -> Option<EditorPane> {
        let (_, key) = self.group_front(group)?;
        key.in_editor().then(|| EditorPane {
            key: key.clone(),
            document: self.document_of_tab(key),
        })
    }

    /// The pane the editor's commands act on ([`OxiApp::editor_tab`]).
    pub(crate) fn followed_pane(&self) -> Option<EditorPane> {
        let (tab, _) = self.editor_tab()?;
        self.editor_pane(self.active_layout()?.group_of(tab)?)
    }

    /// The open document a tab with `key` draws. None when it shows Git's patch.
    fn document_of_tab(&self, key: &TabKey) -> Option<usize> {
        if self.shows_patch(key) {
            return None;
        }
        let shown = key.shown_document()?;
        self.conv
            .editor
            .documents
            .iter()
            .position(|document| document_key(document) == shown)
    }
}
