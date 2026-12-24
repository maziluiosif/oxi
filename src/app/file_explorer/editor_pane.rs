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
use std::ops::Range;
use std::path::PathBuf;
use std::sync::LazyLock;

use eframe::egui::text_edit::TextEditState;
use eframe::egui::{Context, Id, Rect};

use crate::ui::find_bar::FindBarState;

use super::super::OxiApp;
use super::super::layout::{GroupId, TabId, TabKey};
use super::super::state::{EditorDocument, EditorState};
use super::file_tabs::document_key;
use super::{DocumentDiff, DocumentId, EditorLayoutCache, FindCache, FindOptions, FindView};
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

/// A group's find bar, and what its editor last drew.
#[derive(Default)]
pub struct GroupEditor {
    /// The bar, with the query and the replacement.
    pub find: FindBarState,
    /// Regex / case-sensitive / whole-word toggles.
    pub find_options: FindOptions,
    /// The document searched last. The rest is about its matches.
    pub find_document: Option<DocumentId>,
    /// Selected occurrence in the document's current search results.
    pub find_active_match: usize,
    /// Byte offset the incremental search starts from: the editor selection when Find opened.
    pub find_origin_byte: usize,
    /// Matches for the document, reused until its text, the query or the options change.
    pub find_cache: Option<FindCache>,
    /// Whether the search or the user went to `find_active_match`: closing Find selects it.
    pub find_has_navigated: bool,
    /// Whether `find_active_match` was in view when Find opened, or was gone to since. The next
    /// step goes on from it, and otherwise to it.
    pub find_seen: bool,
    /// The bar or its Replace row just opened: see on the next frame where the match shows.
    pub find_look: bool,
    /// The bar is at the bottom until the next match: it opened over the current one.
    pub find_at_bottom: bool,
    /// Where the text was drawn, for the bar that is drawn over it next.
    pub find_view: Option<FindView>,
    /// Move the editor caret to `find_active_match` on the next render of this document. In
    /// another one, which came to the front since, it is another text.
    pub find_select_pending: Option<DocumentId>,
    /// Reveal `find_active_match` without moving the editor caret or taking focus from Find.
    pub find_reveal_pending: bool,
    /// Return keyboard focus to the editor after Find is closed, preserving its current match.
    pub find_focus_editor_pending: bool,
    /// Primary editor selection (sorted char indices) as of the last editor frame.
    pub editor_selection_chars: Option<(usize, usize)>,
    /// Last caret char index observed in the document, resolved to a byte offset only when a
    /// navigation jump records it (avoids a per-frame walk of the whole file).
    pub navigation_cursor_char: usize,
    /// Editor column rect and the frame it was drawn in; the picker centers over it instead
    /// of over the whole window (where it spilled into the git panel).
    pub editor_area: Option<(u64, Rect)>,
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
            let editor = self.other_groups.remove(&group).unwrap_or_default();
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
            self.other_groups.entry(pane.group.clone()).or_default()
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

/// What each tab of a document keeps for itself. A field here follows its tab; what the tabs
/// share goes in [`DocumentView`](super::DocumentView).
#[derive(Default)]
pub(crate) struct DocumentTab {
    /// The tab shows the document's changes against a base (see `file_explorer::diff_editor`).
    pub diff: Option<DocumentDiff>,
    /// Cached full editor layouts. Selection-only frames reuse the existing galleys directly,
    /// bypassing LayoutJob construction and egui's whole-text cache hashing.
    pub layout_cache: EditorLayoutCache,
    /// Cached minimap silhouette, rebuilt only when the content or palette changes so
    /// idle and scrolling frames no longer rescan the whole file.
    pub minimap_cache: Option<MinimapGeometry>,
    /// Width the previous editor layout wrapped at (infinite unwrapped). A change, from a resize
    /// or from toggling wrap, re-anchors the scroll position to `viewport_anchor_line` so soft
    /// wrapping cannot move the document.
    pub viewport_width_bits: Option<u32>,
    /// First logical source line visible in the editor viewport on the previous frame.
    pub viewport_anchor_line: usize,
    /// The `TextEdit` the document was last drawn with, so edits made from outside the editor
    /// (diff block reverts) join its undo history.
    pub text_edit: Option<egui::Id>,
    /// The text as this tab last had it, once another tab of the document changed it: the
    /// change joins this one's undo history when it gets the keys.
    pub unseen: Option<String>,
    /// Selections besides `TextEdit`'s own (the primary), valid for `extra_revision`.
    pub extra: Vec<super::multi_cursor::Sel>,
    pub extra_revision: u64,
    /// The word Cmd+D selected from a bare caret: adding occurrences of it matches whole words.
    pub whole_word_from: Option<Range<usize>>,
    /// Whether the current run of Cmd+D presses matches whole words.
    pub whole_word: bool,
    /// Where an Alt+drag (column selection) started, in galley coordinates.
    pub column_drag: Option<egui::Vec2>,
    /// The open word completion list, and an item clicked in it.
    pub completion: Option<super::completion::Completion>,
    pub completion_pick: Option<String>,
    /// Where the text was laid out on screen last frame (for tests that point at text).
    pub galley_pos: egui::Pos2,
}

/// What a tab keeps of its document while another tab of the same document has it.
#[derive(Default)]
pub(crate) struct TabView {
    /// The document's revision when this view gave way. None before it was ever drawn.
    revision: Option<u64>,
    pub(super) tab: DocumentTab,
}

impl TabView {
    pub(super) fn of_diff(diff: DocumentDiff) -> Self {
        Self {
            tab: DocumentTab {
                diff: Some(diff),
                ..DocumentTab::default()
            },
            ..Self::default()
        }
    }

    /// Trades places with the view `document` has now.
    pub(super) fn swap(&mut self, document: &mut EditorDocument) {
        std::mem::swap(&mut self.tab, &mut document.tab);
        let revision = document.content_revision;
        if self
            .revision
            .replace(revision)
            .is_some_and(|r| r != revision)
        {
            // The text changed under this view: what it last laid out is what it knew.
            if document.tab.unseen.is_none() {
                let known = document.tab.layout_cache.lines.as_ref();
                document.tab.unseen = known.map(|lines| lines.text().to_owned());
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
