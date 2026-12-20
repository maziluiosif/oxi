//! Open files kept per worktree. The shown worktree's files are `EditorState.documents`; the
//! others wait in `EditorState.parked_documents`, unsaved buffers included, until their
//! worktree is shown again.

use std::path::Path;

use super::super::OxiApp;
use super::super::state::{EditorDocument, EditorState};

/// The working directory of the agents of the worktree at `root_path` (see `streaming.rs`),
/// which is how [`crate::open_buffers`] tells the worktrees' open files apart.
pub(super) fn agent_root(root_path: &str) -> &Path {
    Path::new(root_path.trim())
}

/// One worktree's open files while another worktree is shown.
#[derive(Default)]
pub(crate) struct ParkedDocuments {
    pub(crate) documents: Vec<EditorDocument>,
    active: Option<usize>,
    hidden_active: Option<usize>,
    markdown_preview_active: bool,
}

impl ParkedDocuments {
    /// Closes document `index`; the selected tabs stay on the same documents.
    pub(super) fn remove(&mut self, index: usize) {
        if index >= self.documents.len() {
            return;
        }
        self.documents.remove(index);
        let remap = |selected: Option<usize>| match selected? {
            i if i == index => None,
            i if i > index => Some(i - 1),
            i => Some(i),
        };
        self.active = remap(self.active);
        self.hidden_active = remap(self.hidden_active);
    }
}

impl EditorState {
    /// Every open file: the shown worktree's, then the other worktrees' by root.
    pub(crate) fn all_documents(&self) -> impl Iterator<Item = &EditorDocument> {
        self.documents.iter().chain(
            self.parked_documents
                .values()
                .flat_map(|parked| parked.documents.iter()),
        )
    }

    /// Put the open files of worktree `from` away and bring back those of worktree `to`, each
    /// with its selected tab. The scratchpad belongs to no worktree and stays open.
    pub(crate) fn switch_worktree(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        let parked = self.park();
        if !parked.documents.is_empty() {
            self.parked_documents.insert(from.to_owned(), parked);
        }
        let restored = self.parked_documents.remove(to).unwrap_or_default();
        self.restore(restored);
    }

    /// Take every document but the scratchpad out of the editor, with the tabs selected.
    fn park(&mut self) -> ParkedDocuments {
        let mut parked = Vec::new();
        let mut kept = Vec::new();
        let mut parked_index = Vec::with_capacity(self.documents.len());
        for document in self.documents.drain(..) {
            if document.is_scratchpad {
                parked_index.push(None);
                kept.push(document);
            } else {
                parked_index.push(Some(parked.len()));
                parked.push(document);
            }
        }
        self.documents = kept;
        let remap = |index: Option<usize>| index.and_then(|i| parked_index.get(i).copied()?);
        let active = remap(self.active.take());
        ParkedDocuments {
            documents: parked,
            active,
            hidden_active: remap(self.hidden_active.take()),
            markdown_preview_active: active.is_some() && self.markdown_preview_active,
        }
    }

    /// Show `restored` with the scratchpad still open: in the pinned tabs if it is pinned,
    /// else last.
    fn restore(&mut self, restored: ParkedDocuments) {
        let scratchpads = std::mem::replace(&mut self.documents, restored.documents);
        let mut active = restored.active;
        let mut hidden_active = restored.hidden_active;
        for scratchpad in scratchpads {
            let at = if scratchpad.pinned {
                self.documents.partition_point(|d| d.pinned)
            } else {
                self.documents.len()
            };
            for index in [&mut active, &mut hidden_active].into_iter().flatten() {
                if *index >= at {
                    *index += 1;
                }
            }
            self.documents.insert(at, scratchpad);
        }
        if active.is_none() && hidden_active.is_none() {
            hidden_active = self.documents.iter().position(|d| d.is_scratchpad);
        }
        self.active = active;
        self.hidden_active = hidden_active;
        self.markdown_preview_active = restored.markdown_preview_active;
        self.file_picker_previous_active = None;
    }
}

impl OxiApp {
    /// The files open in workspace `wi`, shown or not.
    pub(crate) fn documents_of(&self, wi: usize) -> &[EditorDocument] {
        let Some(workspace) = self.conv.workspaces.get(wi) else {
            return &[];
        };
        let editor = &self.conv.editor;
        if wi == self.conv.active_workspace {
            editor.documents.as_slice()
        } else {
            editor
                .parked_documents
                .get(&workspace.root_path)
                .map_or(&[][..], |parked| parked.documents.as_slice())
        }
    }

    /// The files with unsaved changes open in workspace `wi`, shown or not.
    pub(crate) fn unsaved_files_in_workspace(&self, wi: usize) -> Vec<std::path::PathBuf> {
        self.documents_of(wi)
            .iter()
            .filter(|d| !d.is_scratchpad && d.is_dirty())
            .map(|d| d.path.clone())
            .collect()
    }

    /// Save the unsaved files of the worktrees not shown, stopping on the first failure.
    pub(super) fn save_parked_documents(&mut self) -> bool {
        let mut saved = false;
        let documents = self
            .conv
            .editor
            .parked_documents
            .values_mut()
            .flat_map(|parked| parked.documents.iter_mut());
        // Untitled buffers were saved first: they ask where they go.
        for document in documents.filter(|d| d.is_dirty() && d.untitled.is_none()) {
            super::editor_prefs::tidy_document(&self.conv.settings.editor, document);
            if let Err(error) = document.save_to_disk(false) {
                self.conv.editor.error = Some(format!(
                    "{}: {error} Cancel, then open its work tree to review this file.",
                    document.path.display()
                ));
                return false;
            }
            saved = true;
        }
        if saved && let Some(tx) = &self.conv.git_ui.tx {
            let _ = tx.send(crate::git::GitOp::Refresh);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::state::EditorDocument;
    use super::super::EditorLayoutCache;
    use crate::app::{OxiApp, Workspace};
    use egui_kittest::kittest::Queryable;
    use std::path::{Path, PathBuf};

    fn document(path: PathBuf, dirty: bool) -> EditorDocument {
        EditorDocument {
            preview: None,
            pinned: false,
            markdown_preview_open: false,
            path,
            is_scratchpad: false,
            untitled: None,
            content: if dirty { "my edits" } else { "original" }.into(),
            saved_content: "original".into(),
            disk_modified: None,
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

    /// Worktree folders on disk, resolved the way opened documents store their paths.
    struct Folders(Vec<PathBuf>);
    impl Folders {
        fn new(count: usize) -> Self {
            Self(
                (0..count)
                    .map(|i| {
                        let root = std::env::temp_dir().join(format!(
                            "oxi-worktree-files-{i}-{}-{}",
                            std::process::id(),
                            rand::random::<u64>()
                        ));
                        std::fs::create_dir_all(&root).unwrap();
                        std::fs::canonicalize(root).unwrap()
                    })
                    .collect(),
            )
        }
    }
    impl Drop for Folders {
        fn drop(&mut self) {
            for root in &self.0 {
                let _ = std::fs::remove_dir_all(root);
            }
        }
    }

    /// An app with one workspace per folder, the first one shown.
    fn app_with_worktrees(roots: &[PathBuf]) -> OxiApp {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.workspaces = roots
            .iter()
            .map(|root| Workspace {
                root_path: root.to_string_lossy().into_owned(),
                sessions: vec![OxiApp::blank_session("Chat")],
                active: 0,
                sidebar_folded: false,
                pinned: vec![],
                archived: Vec::new(),
                folded_groups: vec![],
                added_at: None,
                worktree: None,
            })
            .collect();
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        app.flow.sessions.clear();
        app
    }

    fn open_paths(app: &OxiApp) -> Vec<PathBuf> {
        app.conv
            .editor
            .documents
            .iter()
            .map(|d| d.path.clone())
            .collect()
    }

    fn active_path(app: &OxiApp) -> Option<&Path> {
        app.conv.editor.active_document().map(|d| d.path.as_path())
    }

    #[test]
    fn switching_worktree_keeps_its_unsaved_files_and_switching_back_restores_them() {
        let folders = Folders::new(2);
        let [first, second] = [&folders.0[0], &folders.0[1]];
        let mut app = app_with_worktrees(&folders.0);
        app.conv.editor.documents = vec![
            document(first.join("a.rs"), false),
            document(first.join("b.rs"), true),
        ];
        app.conv.editor.active = Some(1);

        app.select_workspace(1);
        assert_eq!(app.conv.active_workspace, 1);
        assert!(open_paths(&app).is_empty());
        assert_eq!(active_path(&app), None);
        app.conv.editor.documents = vec![document(second.join("c.rs"), false)];
        app.conv.editor.active = Some(0);

        app.select_workspace(0);
        assert_eq!(open_paths(&app), [first.join("a.rs"), first.join("b.rs")]);
        assert_eq!(active_path(&app), Some(first.join("b.rs").as_path()));
        let kept = &app.conv.editor.documents[1];
        assert!(kept.is_dirty());
        assert_eq!(kept.content, "my edits");

        app.select_workspace(1);
        assert_eq!(open_paths(&app), [second.join("c.rs")]);
        assert_eq!(active_path(&app), Some(second.join("c.rs").as_path()));
    }

    #[test]
    fn opening_a_chat_in_another_worktree_keeps_its_files_behind_the_chat() {
        let folders = Folders::new(2);
        let first = &folders.0[0];
        let mut app = app_with_worktrees(&folders.0);
        app.conv.editor.documents = vec![document(first.join("a.rs"), true)];
        app.conv.editor.active = Some(0);

        app.select_session_in_workspace(1, 0);
        assert_eq!(app.conv.active_workspace, 1);
        assert!(open_paths(&app).is_empty());

        app.select_session_in_workspace(0, 0);
        assert_eq!(open_paths(&app), [first.join("a.rs")]);
        // The chat comes forward; the file is one tab click away.
        assert_eq!(active_path(&app), None);
        assert_eq!(app.conv.editor.hidden_active, Some(0));
        assert!(app.conv.editor.documents[0].is_dirty());
    }

    #[test]
    fn agents_read_and_write_the_open_files_of_their_worktree_in_the_background() {
        use crate::open_buffers;
        let _guard = open_buffers::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let folders = Folders::new(2);
        let [first, second] = [&folders.0[0], &folders.0[1]];
        let file = first.join("a.rs");
        std::fs::write(&file, "original").unwrap();
        let mut app = app_with_worktrees(&folders.0);
        app.conv.editor.documents = vec![document(file.clone(), true)];
        app.conv.editor.active = Some(0);
        app.select_workspace(1);
        let ctx = eframe::egui::Context::default();
        app.check_external_file_changes(&ctx);

        assert_eq!(
            open_buffers::unsaved(first, &file).as_deref(),
            Some("my edits")
        );
        assert_eq!(open_buffers::unsaved(second, &file), None);
        open_buffers::write_text(first, &file, "my edits + agent").unwrap();
        app.check_external_file_changes(&ctx);
        assert!(open_buffers::take_agent_writes().is_empty());

        app.select_workspace(0);
        let document = &app.conv.editor.documents[0];
        assert_eq!(document.content, "my edits + agent");
        assert!(!document.is_dirty());
        open_buffers::publish(std::iter::empty());
    }

    /// Run `app` frame by frame with the window's close button pressed once the theme is in.
    fn quit_harness(app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
        use eframe::egui;
        let mut frame = 0;
        egui_kittest::Harness::builder().build_ui_state(
            move |ui, app: &mut OxiApp| {
                frame += 1;
                if frame == 1 {
                    crate::theme::apply_theme(ui.ctx(), "dark");
                    return;
                }
                if frame == 2 {
                    ui.ctx().input_mut(|i| {
                        i.raw
                            .viewports
                            .entry(egui::ViewportId::ROOT)
                            .or_default()
                            .events
                            .push(egui::ViewportEvent::Close);
                    });
                }
                app.guard_editor_exit(ui.ctx());
                app.render_editor_prompt(ui.ctx());
            },
            app,
        )
    }

    #[test]
    fn quitting_asks_once_about_unsaved_files_in_every_worktree_and_saves_them_all() {
        let folders = Folders::new(2);
        let [first, second] = [&folders.0[0], &folders.0[1]];
        let (a, b) = (first.join("a.rs"), second.join("b.rs"));
        std::fs::write(&a, "original").unwrap();
        std::fs::write(&b, "original").unwrap();
        let mut app = app_with_worktrees(&folders.0);
        app.conv.editor.documents = vec![document(a.clone(), true)];
        app.conv.editor.active = Some(0);
        app.select_workspace(1);
        app.conv.editor.documents = vec![document(b.clone(), true)];

        let mut harness = quit_harness(app);
        harness.run_steps(3);
        assert!(matches!(
            harness.state().conv.editor.prompt,
            Some(super::super::super::state::EditorPrompt::Exit)
        ));
        for path in [&a, &b] {
            assert!(
                harness
                    .query_by_label(&path.display().to_string())
                    .is_some(),
                "{} is not listed",
                path.display()
            );
        }
        harness.get_by_label("Save all & quit").click();
        harness.run_steps(2);
        assert!(harness.state().conv.editor.allow_exit);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "my edits");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "my edits");
    }

    #[test]
    fn removing_a_worktree_lists_its_unsaved_files_then_drops_them() {
        use crate::app::state::ConfirmAction;
        let folders = Folders::new(2);
        let [first, second] = [&folders.0[0], &folders.0[1]];
        let (a, b) = (first.join("a.rs"), second.join("b.rs"));
        let mut app = app_with_worktrees(&folders.0);
        app.conv.editor.documents = vec![document(a.clone(), true)];
        app.select_workspace(1);
        app.conv.editor.documents = vec![document(b.clone(), true)];
        app.request_confirm(ConfirmAction::DeleteWorkspace {
            wi: 0,
            remove_worktree: false,
        });

        let mut frame = 0;
        let mut harness = egui_kittest::Harness::builder().build_ui_state(
            move |ui, app: &mut OxiApp| {
                frame += 1;
                if frame == 1 {
                    crate::theme::apply_theme(ui.ctx(), "dark");
                    return;
                }
                app.render_confirm_prompt(ui.ctx());
            },
            app,
        );
        harness.run_steps(3);
        assert!(
            harness
                .query_by_label_contains("unsaved changes that will be lost")
                .is_some()
        );
        assert!(harness.query_by_label(&a.display().to_string()).is_some());
        assert!(harness.query_by_label(&b.display().to_string()).is_none());
        harness.get_by_label("Remove").click();
        harness.run_steps(2);

        let app = harness.state();
        assert_eq!(app.conv.workspaces.len(), 1);
        let open: Vec<_> = app.conv.editor.all_documents().map(|d| &d.path).collect();
        assert_eq!(open, [&b]);
    }

    #[test]
    fn removing_the_shown_worktree_drops_its_files_and_shows_the_next_ones() {
        let folders = Folders::new(2);
        let [first, second] = [&folders.0[0], &folders.0[1]];
        let mut app = app_with_worktrees(&folders.0);
        app.conv.editor.documents = vec![document(first.join("a.rs"), false)];
        app.select_workspace(1);
        app.conv.editor.documents = vec![document(second.join("b.rs"), true)];
        app.conv.editor.active = Some(0);
        app.select_workspace(0);

        app.delete_workspace(0);
        assert_eq!(app.conv.workspaces.len(), 1);
        assert_eq!(open_paths(&app), [second.join("b.rs")]);
        assert_eq!(active_path(&app), Some(second.join("b.rs").as_path()));
        assert!(app.conv.editor.parked_documents.is_empty());
    }

    #[test]
    fn the_scratchpad_stays_open_in_every_worktree() {
        let folders = Folders::new(2);
        let [first, second] = [&folders.0[0], &folders.0[1]];
        let mut app = app_with_worktrees(&folders.0);
        let mut scratchpad = document(PathBuf::from("scratchpad.md"), true);
        scratchpad.is_scratchpad = true;
        scratchpad.pinned = true;
        let mut pinned = document(first.join("pinned.rs"), false);
        pinned.pinned = true;
        app.conv.editor.documents = vec![scratchpad, pinned, document(first.join("a.rs"), true)];
        app.conv.editor.active = Some(2);

        app.select_workspace(1);
        assert_eq!(open_paths(&app), [PathBuf::from("scratchpad.md")]);
        assert_eq!(active_path(&app), None);
        assert_eq!(app.conv.editor.hidden_active, Some(0));
        app.conv
            .editor
            .documents
            .push(document(second.join("b.rs"), false));

        app.select_workspace(0);
        // Pinned tabs stay in front, the scratchpad among them.
        assert_eq!(
            open_paths(&app),
            [
                first.join("pinned.rs"),
                PathBuf::from("scratchpad.md"),
                first.join("a.rs")
            ]
        );
        assert_eq!(active_path(&app), Some(first.join("a.rs").as_path()));
        app.select_workspace(1);
        assert_eq!(
            open_paths(&app),
            [PathBuf::from("scratchpad.md"), second.join("b.rs")]
        );
    }
}
