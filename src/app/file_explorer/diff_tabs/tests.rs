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
    Some(document.tab.diff.as_ref()?.source.clone())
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

/// The labels of the strip's preview tabs.
fn previews(app: &crate::app::OxiApp) -> Vec<String> {
    let root = app.layout_root(app.conv.active_workspace);
    let layout = app.layouts.store.layout(&root).unwrap();
    let labels = strip(app);
    app.strip_tabs(app.conv.active_workspace)
        .unwrap()
        .iter()
        .zip(labels)
        .filter(|(tab, _)| layout.tab(tab.tab()).is_some_and(|t| t.preview()))
        .map(|(_, label)| label)
        .collect()
}

#[test]
fn a_single_click_opens_a_preview_the_next_one_replaces_and_a_double_click_or_edit_keeps() {
    let folder = Folder::new(&["a.rs", "b.rs", "c.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();

    // Explorer: a single click previews, the next replaces it, a double click keeps it.
    app.preview_editor_file(folder.join("a.rs"));
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1", "a.rs"]);
    assert_eq!(previews(&app), ["a.rs"]);
    app.preview_editor_file(folder.join("b.rs"));
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1", "b.rs"]);
    assert_eq!(app.conv.editor.documents.len(), 1, "a.rs went with its tab");
    app.open_editor_file(folder.join("b.rs"));
    frame(&mut app);
    assert!(previews(&app).is_empty());

    // Editing a preview keeps it.
    app.preview_editor_file(folder.join("c.rs"));
    frame(&mut app);
    assert_eq!(previews(&app), ["c.rs"]);
    edit(&mut app, &folder.join("c.rs"));
    frame(&mut app);
    assert!(previews(&app).is_empty());

    // Source Control and Git History: a click previews a diff or commit in the same slot.
    app.open_diff_tab("a.rs", DiffSource::WorkTree, None, true);
    frame(&mut app);
    assert_eq!(previews(&app), ["a.rs (Working Tree)"]);
    app.open_commit_tab("a1b2c3d4", true);
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1", "b.rs", "c.rs", "Commit a1b2c3d"]);
    app.open_commit_tab("a1b2c3d4", false);
    frame(&mut app);
    assert!(previews(&app).is_empty(), "a double click keeps it");
}

/// Seam 3: back / forward in the window's top-left corner retrace chats, files, diffs and commits; a
/// preview tab reads as one, and a double click keeps it.
#[test]
fn the_window_goes_back_and_forward_and_the_strip_keeps_a_double_clicked_preview() {
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new(&["a.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_commit_tab("a1b2c3d4", true);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(900.0, 200.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut crate::app::OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => {
                    frame(app);
                    ui.add_space(crate::ui::window_chrome::TITLEBAR_H);
                    app.render_focused_tab_strip(ui);
                    app.render_history_buttons(ui);
                }
            },
            app,
        );
    harness.run_steps(3);

    harness.get_by_label("Go Back").click();
    harness.run_steps(2);
    assert_eq!(shown(harness.state()), "a.rs");
    harness.get_by_label("Go Back").click();
    harness.run_steps(2);
    assert_eq!(shown(harness.state()), "Chat 1");
    harness.get_by_label("Go Forward").click();
    harness.run_steps(2);
    assert_eq!(shown(harness.state()), "a.rs");
    harness.get_by_label("Go Forward").click();
    harness.run_steps(2);
    assert!(matches!(
        harness.state().patch_in_front(),
        Some(crate::app::layout::TabKey::Commit(_))
    ));

    // A double click, well after the last click so that it isn't a triple click. The harness
    // takes a press or a release per frame; a frame is a sixtieth of a second here.
    harness.run_steps(60);
    let preview = harness.get_by_label("Commit a1b2c3d, preview");
    preview.click();
    preview.click();
    harness.run_steps(6);
    assert!(harness.query_by_label("Commit a1b2c3d, preview").is_none());
    assert!(harness.query_by_label("Commit a1b2c3d").is_some());
}

/// ⌘⇧T brings closed files, diffs and commits back.
#[test]
fn reopening_brings_back_closed_files_diffs_and_commits() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_diff_tab("a.rs", DiffSource::Staged, None, false);
    app.open_commit_tab("a1b2c3d4", false);
    frame(&mut app);
    for name in ["Commit a1b2c3d", "a.rs (Staged)", "a.rs"] {
        app.request_close_tab(tab(&app, name).tab());
    }
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1"]);
    assert!(app.conv.editor.documents.is_empty());

    for _ in 0..3 {
        app.reopen_closed_tab();
        frame(&mut app);
    }
    assert_eq!(
        strip(&app),
        ["Chat 1", "a.rs", "a.rs (Staged)", "Commit a1b2c3d"]
    );
    app.show_tab(tab(&app, "a.rs (Staged)").tab());
    frame(&mut app);
    assert_eq!(shown(&app), "a.rs");
    assert_eq!(shown_diff(&app), Some(DiffSource::Staged));
}

#[test]
fn diff_and_commit_tabs_are_not_saved_and_their_neighbour_shows_after_a_restart() {
    let folder = Folder::new(&["a.rs", "chat.jsonl"]);
    let layout_json = folder.join("layout.json");
    let started = || {
        let mut app = app(&[&folder]);
        app.conv.workspaces[0].sessions[0].session_file =
            Some(folder.join("chat.jsonl").to_string_lossy().into_owned());
        app.layouts = crate::app::layouts::Layouts::load_from(layout_json.clone());
        app.restore_layouts();
        frame(&mut app);
        app
    };

    let mut first = started();
    first.open_editor_file(folder.join("a.rs"));
    first.open_diff_tab("a.rs", DiffSource::WorkTree, None, false);
    first.open_commit_tab("a1b2c3d4", false);
    frame(&mut first);
    first.flush_layout_json();

    let second = started();
    assert_eq!(strip(&second), ["Chat 1", "a.rs"]);
    assert_eq!(shown(&second), "a.rs");
}

/// The files, chats and terminals of each worktree come back with it.
#[test]
fn going_back_and_forward_switches_worktree() {
    let (one, two) = (Folder::new(&["a.rs", "b.rs"]), Folder::new(&["x.rs"]));
    let mut app = app(&[&one, &two]);
    app.restore_layouts();
    frame(&mut app);
    assert!(!app.layouts.store.can_go(true), "startup is no step");
    app.open_editor_file(one.join("a.rs"));
    frame(&mut app);
    app.select_workspace(1);
    frame(&mut app);
    app.open_editor_file(two.join("x.rs"));
    frame(&mut app);
    // Straight from the file to a chat of the other worktree, as a click in the sidebar does.
    app.select_session_in_workspace(0, 0);
    frame(&mut app);

    let mut went = Vec::new();
    for back in [true, true, true, true, true, false, false, false, false] {
        app.go_through_tabs(back);
        frame(&mut app);
        went.push((app.conv.active_workspace, shown(&app)));
    }

    let expected = [
        (1, "x.rs"),
        (1, "Chat 2"),
        (0, "a.rs"),
        (0, "Chat 1"),
        (0, "Chat 1"), // nothing further back
        (0, "a.rs"),
        (1, "Chat 2"),
        (1, "x.rs"),
        (0, "Chat 1"),
    ];
    assert_eq!(went, expected.map(|(wi, name)| (wi, name.to_string())));
    assert!(!app.layouts.store.can_go(false));
}

#[test]
fn going_back_to_a_file_closed_in_another_worktree_reopens_it_there() {
    let (one, two) = (Folder::new(&["a.rs"]), Folder::new(&["x.rs"]));
    let mut app = app(&[&one, &two]);
    app.restore_layouts();
    app.open_editor_file(one.join("a.rs"));
    frame(&mut app);
    app.request_close_tab(tab(&app, "a.rs").tab());
    frame(&mut app);
    app.select_workspace(1);
    frame(&mut app);

    app.go_through_tabs(true);
    frame(&mut app);
    assert_eq!(app.conv.active_workspace, 0);
    assert_eq!(shown(&app), "Chat 1");
    app.go_through_tabs(true);
    frame(&mut app);
    assert_eq!(shown(&app), "a.rs");
    assert_eq!(previews(&app), ["a.rs"]);
}

/// The buttons are in the window's corner, so an empty worktree has them too; Settings hides
/// them.
#[test]
fn back_leaves_an_empty_worktree_and_settings_hides_the_buttons() {
    use egui_kittest::kittest::Queryable as _;

    let (one, two) = (Folder::new(&[]), Folder::new(&[]));
    let mut app = app(&[&one, &two]);
    app.conv.workspaces[1].sessions[0].session_file = None;
    app.restore_layouts();
    frame(&mut app);
    app.select_workspace(1);
    frame(&mut app);
    assert!(app.front_tab().is_none(), "the landing view");
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(900.0, 200.0))
        .build_ui_state(
            |ui, app: &mut crate::app::OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => {
                    frame(app);
                    app.render_history_buttons(ui);
                }
            },
            app,
        );
    harness.run_steps(3);

    harness.get_by_label("Go Back").click();
    harness.run_steps(2);
    assert_eq!(harness.state().conv.active_workspace, 0);
    assert_eq!(shown(harness.state()), "Chat 1");
    harness.get_by_label("Go Forward").click();
    harness.run_steps(2);
    assert_eq!(harness.state().conv.active_workspace, 0, "nowhere to go");

    harness.state_mut().conv.settings_page.open = true;
    harness.run_steps(2);
    assert!(harness.query_by_label("Go Back").is_none());
}

#[test]
fn going_back_to_a_closed_file_or_diff_brings_it_back_as_a_preview() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_diff_tab("b.rs", DiffSource::WorkTree, None, false);
    frame(&mut app);
    app.request_close_tab(tab(&app, "a.rs").tab());
    app.request_close_tab(tab(&app, "b.rs (Working Tree)").tab());
    frame(&mut app);
    assert!(app.conv.editor.documents.is_empty());

    app.go_through_tabs(true);
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1", "b.rs (Working Tree)"]);
    assert_eq!(shown_diff(&app), Some(DiffSource::WorkTree));
    assert_eq!(previews(&app), ["b.rs (Working Tree)"]);

    app.go_through_tabs(true);
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1", "a.rs"], "in place of the preview");
    assert_eq!(shown(&app), "a.rs");
    assert_eq!(previews(&app), ["a.rs"]);
}

#[test]
fn a_patch_tab_asks_git_again_only_when_another_view_took_its_place() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_commit_tab("a1b2c3d4", false);
    frame(&mut app);
    let asked_at = |app: &crate::app::OxiApp| {
        let key = app.patch_in_front().unwrap();
        let slot = (app.layout_root(0), key);
        app.conv.editor.file_tabs.diffs.patches[&slot].asked_at
    };
    assert_eq!(asked_at(&app), Some(0));

    // Git failed: no patch, a newer view. The failure shows; Git is not asked again.
    app.conv.git.view_generation = 1;
    app.conv.git.error = Some("bad revision".into());
    frame(&mut app);
    assert_eq!(asked_at(&app), Some(0));

    // Another view's answer came in after the ask: ask once more.
    app.conv.git.view_generation = 2;
    app.conv.git.diff = Some(("Staged: a.rs".into(), "patch".into()));
    frame(&mut app);
    assert_eq!(asked_at(&app), Some(2));
    frame(&mut app);
    assert_eq!(asked_at(&app), Some(2));
}
