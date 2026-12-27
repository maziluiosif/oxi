//! A file is only open where it has a tab: nothing opens with no project open, or before a
//! remote worktree's tabs have loaded.

use std::path::Path;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::DiffSource;
use super::file_tabs::tests::{Folder, app, frame, shown, strip};
use crate::app::OxiApp;
use crate::app::commands::AppAction;

/// The app with no project open: the hidden scratch workspace, rooted at `home`, is in front.
pub(super) fn app_without_project(home: &Folder) -> OxiApp {
    let mut app = app(&[home]);
    app.conv.no_workspace = true;
    app
}

/// The app showing a project of a remote host that has not listed its chats yet.
fn app_on_connecting_remote() -> OxiApp {
    let folder = Folder::new(&[]);
    let mut app = app(&[&folder]);
    app.conv.workspaces[0].root_path = crate::remote::location("devbox", "/srv/project");
    app
}

fn open_folder(app: &mut OxiApp, folder: &Path) {
    app.open_workspace_path(folder.to_string_lossy().into_owned());
}

/// Tries every way to open a file, `file` where it takes one, and says which ones opened
/// something.
fn ways_that_open(app: &mut OxiApp, file: &Path) -> Vec<&'static str> {
    type Opener = (&'static str, fn(&mut OxiApp, &Path));
    let ways: [Opener; 15] = [
        ("New File", |app, _| app.new_untitled_file()),
        ("New File in the palette", |app, _| {
            app.pending_app_actions.push(AppAction::NewFile);
            app.run_pending_app_actions(&egui::Context::default());
        }),
        ("scratchpad", |app, _| app.open_scratchpad()),
        ("file picker", |app, _| app.open_file_picker()),
        ("project symbols", |app, _| {
            app.open_project_symbol_picker(&egui::Context::default())
        }),
        ("Explorer click", |app, file| {
            app.preview_editor_file(file.into())
        }),
        ("Explorer ⌥-click", |app, file| {
            app.preview_editor_file_beside(file.into())
        }),
        ("Explorer double click", |app, file| {
            app.open_editor_file(file.into())
        }),
        ("open without revealing", |app, file| {
            app.open_editor_file_only(file.into())
        }),
        ("link", |app, file| {
            app.open_file_at_line(file.into(), Some(1));
        }),
        ("outside file", |app, file| {
            app.open_external_preview_file(file.into(), None)
        }),
        ("diff", |app, _| {
            app.open_diff_tab("a.rs", DiffSource::WorkTree, None, false)
        }),
        ("diff beside", |app, _| {
            app.preview_diff_beside("a.rs", DiffSource::WorkTree)
        }),
        ("commit", |app, _| app.open_commit_tab("a1b2c3d", false)),
        ("late remote file", |app, file| {
            app.finish_remote_open(file.into(), false, Ok(("text".into(), None, None)))
        }),
    ];
    let mut opened = Vec::new();
    for (name, open) in ways {
        open(app, file);
        let editor = &mut app.conv.editor;
        let picker = std::mem::take(&mut editor.file_picker_open);
        if picker || editor.active.is_some() || !editor.documents.is_empty() {
            opened.push(name);
        }
    }
    opened
}

/// The centre and the sidebar's edge as the window draws them, the sidebar hidden so its own
/// "Open folder…" is not on screen too.
fn render(mut app: OxiApp) -> Harness<'static, OxiApp> {
    app.conv.sidebar.open = false;
    app.conv.right_sidebar.open = false;
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => app.render_main_area(ui),
            },
            app,
        );
    harness.run_steps(6);
    harness
}

fn assert_start_screen(harness: &Harness<'_, OxiApp>) {
    harness.get_by_label("Open folder…");
    harness.get_by_label("Start a general chat");
    assert_eq!(
        harness
            .query_all_by_role(egui::accesskit::Role::MultilineTextInput)
            .count(),
        0,
        "no composer"
    );
}

#[test]
fn with_no_project_nothing_opens_a_file_until_a_folder_is_opened() {
    let home = Folder::new(&["a.rs"]);
    let project = Folder::new(&["b.rs"]);
    let mut app = app_without_project(&home);

    assert_eq!(
        ways_that_open(&mut app, &home.join("a.rs")),
        [""; 0],
        "with no project"
    );

    open_folder(&mut app, &project.0);
    app.open_editor_file(project.join("b.rs"));
    frame(&mut app);
    assert_eq!(shown(&app), "b.rs");
}

#[test]
fn the_start_screen_shows_with_no_project_and_after_removing_the_last_one() {
    let home = Folder::new(&[]);
    assert_start_screen(&render(app_without_project(&home)));

    let mut app = app(&[&home]);
    app.restore_layouts();
    app.delete_workspace(0);
    assert!(app.conv.no_workspace);
    assert_start_screen(&render(app));
}

#[test]
fn the_home_folder_can_be_the_project_opened_first_and_removed_last() {
    let home = Folder::new(&["a.rs"]);
    let mut app = app_without_project(&home);
    open_folder(&mut app, &home.0);
    assert!(!app.no_project_open());
    app.open_editor_file(home.join("a.rs"));
    assert!(strip(&app).contains(&"a.rs".to_owned()));

    app.conv.editor.documents[0].content = "edits the removal discards".into();
    app.conv.editor.documents[0].dirty = true;

    // The scratch workspace stands in the user's home folder.
    app.conv.workspaces[0].root_path = OxiApp::scratch_workspace().root_path;
    app.restore_layouts();
    app.delete_workspace(0);
    assert!(app.no_project_open());
    assert!(app.active_layout().is_none(), "no tabs behind it");
    assert!(app.conv.editor.documents.is_empty(), "nor files");
    assert!(app.conv.editor.active.is_none());
}

#[test]
fn before_a_remotes_tabs_load_opening_is_refused_and_works_once_they_load() {
    let mut app = app_on_connecting_remote();
    let file = Path::new(&app.conv.workspaces[0].root_path).join("a.rs");

    assert_eq!(ways_that_open(&mut app, &file), [""; 0], "while connecting");
    let notice = app
        .current_composer_mut()
        .notice
        .take()
        .map(|(text, _)| text);
    assert_eq!(notice.as_deref(), Some("Connecting to server…"));

    app.layout_chats_changed(0);
    assert!(app.conv.editor.documents.is_empty(), "none without a tab");
    app.new_untitled_file();
    frame(&mut app);
    assert_eq!(shown(&app), "Untitled-1");
    assert!(app.current_composer().notice.is_none());
}

#[test]
fn a_local_worktree_added_while_running_never_waits_for_a_server() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = app(&[&folder]);
    assert!(app.active_layout().is_none(), "not loaded yet");

    app.open_editor_file(folder.join("a.rs"));
    frame(&mut app);

    assert_eq!(strip(&app), ["Chat 1", "a.rs"]);
    assert!(app.current_composer().notice.is_none());
}

#[test]
fn close_all_tabs_leaves_a_connecting_remotes_saved_tabs_alone() {
    let mut app = app_on_connecting_remote();
    app.layout_chats_changed(0);
    app.new_untitled_file();
    let saved = app.layouts.snapshot_for_test();
    let mut app = app_on_connecting_remote();
    app.layouts.store = crate::app::layout::LayoutStore::from_file(&saved);

    app.request_close_all_editor_tabs();

    app.layout_chats_changed(0);
    assert!(strip(&app).contains(&"Untitled-1".to_owned()));
}

#[test]
fn with_no_project_a_dropped_file_is_refused_not_attached_out_of_sight() {
    let home = Folder::new(&["a.rs"]);
    let mut app = app_without_project(&home);
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        dropped_files: vec![egui::DroppedFile {
            path: Some(home.join("a.rs")),
            ..Default::default()
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(input, |ui| app.consume_dropped_files(ui.ctx()));

    assert!(app.current_composer().input.is_empty());
    assert!(app.current_composer().pending_texts.is_empty());
    let notice = app.current_composer().notice.as_ref();
    assert_eq!(
        notice.map(|(text, _)| text.as_str()),
        Some("Open a folder to attach files.")
    );
}
