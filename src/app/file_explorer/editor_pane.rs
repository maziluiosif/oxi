//! The editors of the groups: every group with a file, diff or commit in front draws one, any
//! number of them at once.
//!
//! - [`EditorPane`] is what one of them draws: the group's tab and that tab's document.
//!   Everything that draws the editor is told its pane.
//! - Commands and keys act on the *followed* pane ([`OxiApp::followed_pane`]): the focused
//!   group's, or while a chat has focus the one that had it last. `EditorState.active` is its
//!   document and `EditorState.followed` its group's state. The other panes only draw, and never
//!   take a key.
//! - [`GroupEditor`] is what a group keeps beside its tab's document: Find, and what its editor
//!   last drew.
//! - [`TabView`] is what a tab keeps of its document. A file and its diffs are one document, so
//!   the views of its tabs take turns on it ([`OxiApp::bring_up_view`]): each while its tab is
//!   drawn, the followed one's in between.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::LazyLock;

use eframe::egui::text_edit::TextEditState;
use eframe::egui::{Context, Id, Rect};

use super::super::OxiApp;
use super::super::layout::{GroupId, TabId, TabKey};
use super::super::state::{EditorDocument, EditorState};
use super::file_tabs::document_key;
use super::{DocumentDiff, DocumentId, DocumentView, EditorLayoutCache, FindCache, FindOptions};
use super::{MinimapGeometry, editor_body::forget_layout};

/// A group of a worktree, by the worktree's layout root.
pub(crate) type EditorGroup = (PathBuf, GroupId);

/// What a group's editor draws: the file, diff or commit tab in front there. Taken afresh each
/// frame, since `document` is a place in a list that closing a file shifts.
#[derive(Clone, Debug)]
pub(crate) struct EditorPane {
    pub(crate) group: EditorGroup,
    pub(crate) tab: TabId,
    pub(crate) key: TabKey,
    /// Its document in `EditorState.documents`. None for Git's patch, and for a file that is not
    /// open (yet).
    pub(crate) document: Option<usize>,
}

/// A group's Find panel, and what its editor last drew.
#[derive(Default)]
pub struct GroupEditor {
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

impl GroupEditor {
    /// The state of a group whose editor shows for the first time: Find is closed, with the
    /// query last searched for.
    fn beside(&self) -> Self {
        Self {
            find_query: self.find_query.clone(),
            find_options: self.find_options,
            replace_query: self.replace_query.clone(),
            ..Self::default()
        }
    }
}

/// Those of the groups but the followed one, whose is `EditorState.followed`.
pub(crate) type OtherGroups = HashMap<EditorGroup, GroupEditor>;

impl EditorState {
    /// Whether commands and keys act on `pane`.
    pub(crate) fn follows(&self, pane: &EditorPane) -> bool {
        self.group.as_ref() == Some(&pane.group)
    }

    /// The editor follows `group` from now on.
    pub(super) fn follow_group(&mut self, group: EditorGroup) {
        if self.group.as_ref() == Some(&group) {
            return;
        }
        // The first group followed takes what was there before it.
        if let Some(before) = self.group.take() {
            let editor = self.other_groups.remove(&group);
            let editor = editor.unwrap_or_else(|| self.followed.beside());
            let editor = std::mem::replace(&mut self.followed, editor);
            self.other_groups.insert(before, editor);
        }
        self.group = Some(group);
    }

    /// The state of `pane`'s group.
    pub(crate) fn group_editor(&self, pane: &EditorPane) -> &GroupEditor {
        static NOT_DRAWN_YET: LazyLock<GroupEditor> = LazyLock::new(GroupEditor::default);
        if self.follows(pane) {
            return &self.followed;
        }
        self.other_groups.get(&pane.group).unwrap_or(&NOT_DRAWN_YET)
    }

    pub(crate) fn group_editor_mut(&mut self, pane: &EditorPane) -> &mut GroupEditor {
        self.parts_of(pane).0
    }

    pub(crate) fn document_of(&self, pane: &EditorPane) -> Option<&EditorDocument> {
        self.documents.get(pane.document?)
    }

    /// The state of `pane`'s group and its document, both to change.
    pub(super) fn parts_of(
        &mut self,
        pane: &EditorPane,
    ) -> (&mut GroupEditor, Option<&mut EditorDocument>) {
        let editor = if self.follows(pane) {
            &mut self.followed
        } else {
            self.other_groups
                .entry(pane.group.clone())
                .or_insert_with(|| self.followed.beside())
        };
        let document = pane
            .document
            .and_then(|index| self.documents.get_mut(index));
        (editor, document)
    }

    /// The editors on screen as of frame `frame` or the one before, each with its group and
    /// where it was drawn: the followed one first.
    pub(crate) fn drawn_editors(&self, frame: u64) -> impl Iterator<Item = (GroupId, Rect)> {
        let followed = self.group.iter().map(|group| (group, &self.followed));
        followed
            .chain(&self.other_groups)
            .filter_map(move |((_, group), editor)| {
                let (drawn, area) = editor.editor_area?;
                (frame.saturating_sub(drawn) <= 1).then_some((*group, area))
            })
    }
}

/// What a tab keeps of its document while another tab of the same document has it.
#[derive(Default)]
pub(crate) struct TabView {
    /// The diff the tab shows the document in, for a diff tab.
    pub(super) diff: Option<DocumentDiff>,
    /// The document's revision when this view gave way. None before it was ever drawn.
    revision: Option<u64>,
    layout_cache: EditorLayoutCache,
    minimap_cache: Option<MinimapGeometry>,
    viewport_width_bits: Option<u32>,
    viewport_anchor_line: usize,
    /// Only what `swap` takes: the rest of a [`DocumentView`] is the document's.
    view: DocumentView,
}

impl TabView {
    pub(super) fn of_diff(diff: DocumentDiff) -> Self {
        Self {
            diff: Some(diff),
            ..Self::default()
        }
    }

    /// Trades places with the view `document` has now.
    pub(super) fn swap(&mut self, document: &mut EditorDocument) {
        use std::mem::swap;
        swap(&mut self.diff, &mut document.diff);
        swap(&mut self.layout_cache, &mut document.layout_cache);
        swap(&mut self.minimap_cache, &mut document.minimap_cache);
        swap(
            &mut self.viewport_width_bits,
            &mut document.viewport_width_bits,
        );
        swap(
            &mut self.viewport_anchor_line,
            &mut document.viewport_anchor_line,
        );
        self.view.swap_tab_state(&mut document.view);
        let revision = document.content_revision;
        if self
            .revision
            .replace(revision)
            .is_some_and(|r| r != revision)
        {
            // The text changed under this view: what it last laid out is what it knew.
            if document.view.unseen.is_none() {
                let known = document.layout_cache.lines.as_ref();
                document.view.unseen = known.map(|lines| lines.text().to_owned());
            }
            let _ = forget_layout(document);
        }
    }
}

impl OxiApp {
    /// What `group`'s editor draws. None when its tab in front is no file, diff or commit.
    pub(crate) fn editor_pane(&self, group: GroupId) -> Option<EditorPane> {
        let (tab, key) = self.group_front(group)?;
        key.in_editor().then(|| EditorPane {
            group: (self.layout_root(self.conv.active_workspace), group),
            tab,
            key: key.clone(),
            document: self.document_of_tab(key),
        })
    }

    /// The editors on screen, in the groups' reading order.
    pub(crate) fn editor_panes(&self) -> Vec<EditorPane> {
        self.shown_groups()
            .into_iter()
            .filter_map(|group| self.editor_pane(group))
            .collect()
    }

    /// The pane the editor's commands act on ([`OxiApp::editor_tab`]).
    pub(crate) fn followed_pane(&self) -> Option<EditorPane> {
        let (tab, _) = self.editor_tab()?;
        self.editor_pane(self.active_layout()?.group_of(tab)?)
    }

    /// The open document a tab with `key` draws. None when it shows Git's patch.
    pub(super) fn document_of_tab(&self, key: &TabKey) -> Option<usize> {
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

    /// The id `pane` is drawn under. It goes by the document and which of its tabs this is, so
    /// the caret, the undo history and the scroll position stay with the tab when it moves to
    /// another group or other files close.
    pub(super) fn pane_id(&self, pane: &EditorPane) -> Id {
        let source = match &pane.key {
            TabKey::Diff { source, .. } => Some(source),
            _ => None,
        };
        match self.conv.editor.document_of(pane) {
            Some(document) => Id::new(("editor_pane", document.view.id, source)),
            None => Id::new(("editor_pane", &pane.group.0, &pane.key)),
        }
    }

    /// Drops the carets and undo histories of closed documents, which hold copies of their text.
    pub(super) fn forget_closed_texts(&mut self, ctx: &Context) {
        let editor = &mut self.conv.editor;
        let mut texts = std::mem::take(&mut editor.text_edits);
        let open: HashSet<DocumentId> = editor.all_documents().map(|d| d.view.id).collect();
        texts.retain(|id, document| {
            let keep = open.contains(document);
            if !keep {
                ctx.data_mut(|data| data.remove::<TextEditState>(*id));
            }
            keep
        });
        editor.text_edits = texts;
    }

    /// Commands act on the pane the layout says they do ([`OxiApp::editor_tab`]) from now on:
    /// `EditorState.active` is its document, with this tab's view. A patch, or a chat with no
    /// editor beside it, hides the document there was.
    pub(super) fn follow_pane(&mut self) {
        let Some(pane) = self.followed_pane() else {
            self.hide_editor();
            return;
        };
        let patch = self.shows_patch(&pane.key);
        let editor = &mut self.conv.editor;
        editor.follow_group(pane.group.clone());
        match pane.document {
            Some(index) => {
                if editor.active != Some(index) {
                    editor.active = Some(index);
                    editor.hidden_active = None;
                }
                self.bring_up_view(&pane.group.0, index, &pane.key);
            }
            None if patch => self.hide_editor(),
            None => editor.active = None,
        }
    }

    /// The shown document waits behind what is in front.
    fn hide_editor(&mut self) {
        let editor = &mut self.conv.editor;
        if let Some(index) = editor.active.take() {
            editor.hidden_active = Some(index);
        }
    }
}
