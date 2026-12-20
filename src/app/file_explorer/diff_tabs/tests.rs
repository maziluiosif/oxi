//! Diff and commit tabs, driven through the app the way the UI drives them: clicks in Source
//! Control, the git log and a chat's changes card, single and double clicks, closing and
//! reopening. The tab rules themselves are covered in `layout/tests.rs`.

use super::super::file_tabs::tests::{Folder, app, edit, frame, shown, strip, tab};
use crate::app::layout::DiffSource;

fn compare(base: &str) -> DiffSource {
    DiffSource::Compare {
        base: base.into(),
        old_path: None,
    }
}

#[test]
fn diff_and_commit_tabs_are_labelled_by_what_they_compare() {
    let folder = Folder::new(&["x.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();

    for source in [
        DiffSource::WorkTree,
        DiffSource::Staged,
        compare("main"),
        compare("turn:4b825dc"),
        DiffSource::Unsaved,
    ] {
        app.open_diff_tab("x.rs", source, None, false);
    }
    app.open_commit_tab("a1b2c3d4e5f60718", false);
    frame(&mut app);

    assert_eq!(
        strip(&app),
        [
            "Chat 1",
            "x.rs (Working Tree)",
            "x.rs (Staged)",
            "x.rs (vs main)",
            "x.rs (turn)",
            "x.rs (unsaved vs disk)",
            "Commit a1b2c3d",
        ]
    );
    assert_eq!(shown(&app), "(no document)", "a commit shows its patch");
}

/// The source of the diff the shown document is in, if any.
fn shown_diff(app: &crate::app::OxiApp) -> Option<DiffSource> {
    let document = app.conv.editor.active_document()?;
    Some(document.diff.as_ref()?.source.clone())
}

#[test]
fn a_working_tree_diff_edits_the_document_its_file_tab_shows() {
    let folder = Folder::new(&["a.rs"]);
    let a = folder.join("a.rs");
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(a.clone());

    app.open_diff_tab("a.rs", DiffSource::WorkTree, None, false);
    frame(&mut app);
    assert_eq!(shown(&app), "a.rs");
    assert_eq!(shown_diff(&app), Some(DiffSource::WorkTree));
    edit(&mut app, &a);

    app.show_tab(tab(&app, "a.rs").tab());
    frame(&mut app);
    assert_eq!(shown_diff(&app), None, "the file's own tab shows its text");
    assert_eq!(app.conv.editor.documents.len(), 1, "one document");
    let document = app.conv.editor.active_document().unwrap();
    assert!(document.is_dirty());
    assert_eq!(document.content, "unsaved edits");

    app.show_tab(tab(&app, "a.rs (Working Tree)").tab());
    frame(&mut app);
    assert_eq!(shown_diff(&app), Some(DiffSource::WorkTree));
    assert_eq!(
        app.conv.editor.active_document().unwrap().content,
        "unsaved edits"
    );
}

#[test]
fn a_diff_tab_opens_its_files_document_without_opening_the_files_tab() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();

    app.open_diff_tab("a.rs", DiffSource::Staged, None, false);
    app.open_diff_tab("a.rs", DiffSource::WorkTree, None, false);
    frame(&mut app);

    assert_eq!(
        strip(&app),
        ["Chat 1", "a.rs (Staged)", "a.rs (Working Tree)"]
    );
    assert_eq!(shown_diff(&app), Some(DiffSource::WorkTree));
    app.show_tab(tab(&app, "a.rs (Staged)").tab());
    frame(&mut app);
    assert_eq!(shown_diff(&app), Some(DiffSource::Staged));
    assert_eq!(app.conv.editor.documents.len(), 1);

    // Closing the last tab of the file lets its document go.
    app.request_close_tab(tab(&app, "a.rs (Staged)").tab());
    app.request_close_tab(tab(&app, "a.rs (Working Tree)").tab());
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1"]);
    assert!(app.conv.editor.documents.is_empty());
}

#[test]
fn a_deleted_or_binary_file_and_a_commit_show_gits_patch_in_their_tab() {
    let folder = Folder::new(&["gone.rs", "data.zip"]);
    std::fs::remove_file(folder.join("gone.rs")).unwrap();
    let mut app = app(&[&folder]);
    app.restore_layouts();

    app.open_diff_tab("gone.rs", DiffSource::WorkTree, None, false);
    frame(&mut app);
    assert_eq!(shown(&app), "(no document)");
    assert_eq!(app.shown_patch(), None, "Git has not answered yet");
    // An answer for another view is not this tab's.
    app.conv.git.diff = Some(("Staged: gone.rs".into(), "staged patch".into()));
    frame(&mut app);
    assert_eq!(app.shown_patch(), None);
    app.conv.git.diff = Some(("gone.rs".into(), "-fn gone() {}".into()));
    frame(&mut app);
    assert_eq!(app.shown_patch(), Some("-fn gone() {}"));

    app.open_diff_tab("data.zip", DiffSource::Staged, None, false);
    app.conv.git.diff = Some(("Staged: data.zip".into(), "Binary files differ".into()));
    frame(&mut app);
    assert_eq!(app.shown_patch(), Some("Binary files differ"));
    assert!(app.conv.editor.documents.is_empty(), "no document to edit");

    app.open_commit_tab("a1b2c3d4", false);
    app.conv.git.diff = Some(("Commit a1b2c3d4".into(), "commit a1b2c3d4".into()));
    frame(&mut app);
    assert_eq!(app.shown_patch(), Some("commit a1b2c3d4"));

    // Each tab keeps its patch when it comes back to the front.
    app.show_tab(tab(&app, "gone.rs (Working Tree)").tab());
    frame(&mut app);
    assert_eq!(app.shown_patch(), Some("-fn gone() {}"));
}
