//! Hot exit, driven through the app the way a session drives it: edit, quit, start again. The
//! draft stamp's round trip through `layout.json` and the changed-on-disk rule are covered in
//! `layout/persist.rs`; closing and saving untitled buffers in `layout/tests.rs`.

use std::path::PathBuf;

use super::super::super::OxiApp;
use super::super::super::state::Workspace;
use crate::app::layout::{Command, DiffSource, TabKey, persist};
use crate::app::tab_strip::StripTab;

/// A worktree folder on disk with some files and a chat, resolved the way open documents store
/// paths. Its `layout.json` lives in it, and its state folder goes with it.
struct Folder(PathBuf);

impl Folder {
    fn new(files: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "oxi-hot-exit-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        for file in files {
            std::fs::write(root.join(file), format!("{file} on disk")).unwrap();
        }
        std::fs::write(root.join("chat.jsonl"), "").unwrap();
        Self(root)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn state_dir(&self) -> PathBuf {
        persist::workspace_state_dir(&crate::app_dirs::data_dir(), &self.0)
    }

    /// The draft files kept for the worktree's tabs.
    fn drafts(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.state_dir().join("drafts")) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.state_dir());
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// oxi started on `folder`'s worktree, its layouts kept in the folder, one frame in.
fn launch(folder: &Folder) -> OxiApp {
    launch_all(&[folder])
}

/// oxi started on one worktree per folder, the first shown, its layouts kept in the first
/// folder, one frame in.
fn launch_all(folders: &[&Folder]) -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = folders
        .iter()
        .enumerate()
        .map(|(i, folder)| {
            let mut session = OxiApp::blank_session(format!("Chat {}", i + 1));
            session.session_file = Some(folder.join("chat.jsonl").to_string_lossy().into_owned());
            Workspace {
                root_path: folder.0.to_string_lossy().into_owned(),
                sessions: vec![session],
                active: 0,
                sidebar_folded: false,
                pinned: Vec::new(),
                archived: Vec::new(),
                folded_groups: Vec::new(),
                added_at: None,
                worktree: None,
            }
        })
        .collect();
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.flow.sessions.clear();
    app.layouts = crate::app::layouts::Layouts::load_from(folders[0].join("layout.json"));
    app.restore_layouts();
    frame(&mut app);
    app
}

/// What quitting saves for the next start (`on_exit`).
fn quit(app: &mut OxiApp) {
    app.save_file_drafts();
    app.flush_layout_json();
}

/// One frame's worth of following the layout and saving it, with the window focused.
fn frame(app: &mut OxiApp) {
    app.follow_layout();
    app.follow_file_tabs(true);
    app.poll_layout_json(&eframe::egui::Context::default());
}

/// The index of the open document of `name` in the shown worktree.
fn document_index(app: &OxiApp, name: &str) -> usize {
    app.conv
        .editor
        .documents
        .iter()
        .position(|d| d.path.file_name().is_some_and(|n| n == name))
        .unwrap_or_else(|| panic!("{name} is not open"))
}

fn label(app: &OxiApp, tab: &StripTab) -> String {
    match tab {
        StripTab::Chat(chat) => {
            let wi = app.conv.active_workspace;
            app.conv.workspaces[wi].sessions[chat.si].title.clone()
        }
        StripTab::File { path, .. } => path.file_name().unwrap().to_string_lossy().into_owned(),
        StripTab::Scratchpad(_) => "Scratchpad".into(),
        StripTab::Untitled(_, n) => format!("Untitled-{n}"),
        StripTab::Diff { path, .. } => {
            format!("{} (diff)", path.file_name().unwrap().to_string_lossy())
        }
        StripTab::Commit { hash, .. } => format!("Commit {hash}"),
        StripTab::Terminal(..) => "Terminal".into(),
        StripTab::Browser(_) => "Browser".into(),
    }
}

fn strip(app: &OxiApp) -> Vec<String> {
    app.strip_tabs(app.conv.active_workspace)
        .unwrap()
        .iter()
        .map(|tab| label(app, tab))
        .collect()
}

/// Brings the tab labelled `name` to the front.
fn show(app: &mut OxiApp, name: &str) {
    let tab = app
        .strip_tabs(app.conv.active_workspace)
        .unwrap()
        .into_iter()
        .find(|tab| label(app, tab) == name)
        .unwrap_or_else(|| panic!("no tab {name}"));
    app.show_tab(tab.tab());
    frame(app);
}

/// The shown document: its text, and whether it is unsaved.
fn shown(app: &OxiApp) -> (String, bool) {
    let document = app
        .conv
        .editor
        .active_document()
        .expect("a document is shown");
    (document.content.clone(), document.is_dirty())
}

/// Types `text` into the shown document, as the editor does.
fn type_text(app: &mut OxiApp, text: &str) {
    let document = app
        .conv
        .editor
        .active_document_mut()
        .expect("a document is shown");
    document.replace_content(text.into());
    document.dirty = document.content != document.saved_content;
}

#[test]
fn unsaved_file_and_untitled_buffers_come_back_unsaved_after_a_restart() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut first = launch(&folder);
    first.open_editor_file(folder.join("a.rs"));
    type_text(&mut first, "my edits");
    first.open_editor_file(folder.join("b.rs"));
    first.new_untitled_file();
    frame(&mut first);
    type_text(&mut first, "notes");
    quit(&mut first);

    let mut second = launch(&folder);

    assert_eq!(strip(&second), ["Chat 1", "a.rs", "b.rs", "Untitled-1"]);
    assert_eq!(shown(&second), ("notes".into(), true));
    show(&mut second, "a.rs");
    assert_eq!(shown(&second), ("my edits".into(), true));
    show(&mut second, "b.rs");
    assert_eq!(shown(&second), ("b.rs on disk".into(), false));
    assert_eq!(
        std::fs::read_to_string(folder.join("a.rs")).unwrap(),
        "a.rs on disk",
        "nothing was written to the file"
    );
}

#[test]
fn saving_or_discarding_an_unsaved_buffer_deletes_its_draft() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = launch(&folder);
    app.open_editor_file(folder.join("a.rs"));
    type_text(&mut app, "saved soon");
    app.open_editor_file(folder.join("b.rs"));
    type_text(&mut app, "thrown away");
    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "thrown away too");
    app.save_file_drafts();
    assert_eq!(folder.drafts().len(), 3);

    show(&mut app, "a.rs");
    app.save_editor_file(&eframe::egui::Context::default());
    frame(&mut app);
    assert_eq!(folder.drafts().len(), 2, "saving a.rs deleted its draft");

    // Don't Save closes through `drop_document`.
    for name in ["b.rs", "Untitled-1"] {
        let index = document_index(&app, name);
        app.drop_document(index);
        frame(&mut app);
    }
    assert_eq!(folder.drafts(), Vec::<String>::new());

    quit(&mut app);
    let mut again = launch(&folder);
    assert_eq!(strip(&again), ["Chat 1", "a.rs"]);
    show(&mut again, "a.rs");
    assert_eq!(shown(&again), ("saved soon".into(), false));
}

#[test]
fn an_edit_is_kept_as_a_draft_with_the_layouts_debounced_write() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = launch(&folder);
    app.open_editor_file(folder.join("a.rs"));
    frame(&mut app);

    type_text(&mut app, "typed");
    frame(&mut app);
    assert!(folder.drafts().is_empty(), "not at once");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    frame(&mut app);

    assert_eq!(folder.drafts().len(), 1);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join("layout.json")).unwrap()).unwrap();
    let tabs = saved["worktrees"][folder.0.to_str().unwrap()]["tabs"]
        .as_object()
        .unwrap();
    let file = tabs
        .values()
        .find(|tab| tab["kind"] == "file")
        .expect("a.rs is saved");
    assert_eq!(
        file["draft"]["disk_len"],
        "a.rs on disk".len(),
        "with its file's length on disk"
    );
}

#[test]
fn a_file_deleted_while_oxi_was_closed_comes_back_as_an_unsaved_buffer_with_a_missing_file() {
    let folder = Folder::new(&["a.rs"]);
    let mut first = launch(&folder);
    first.open_editor_file(folder.join("a.rs"));
    type_text(&mut first, "my edits");
    quit(&mut first);
    std::fs::remove_file(folder.join("a.rs")).unwrap();

    let mut second = launch(&folder);

    assert_eq!(strip(&second), ["Chat 1", "a.rs"]);
    show(&mut second, "a.rs");
    assert_eq!(shown(&second), ("my edits".into(), true));
    assert!(second.file_tab_gone(&folder.join("a.rs")), "struck through");
    assert!(!second.changed_on_disk_shown());
}

/// Runs `app` frame by frame, drawing only the changed-on-disk banner of the shown document.
fn banner(app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
    egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(800.0, 200.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => {
                    frame(app);
                    app.render_changed_on_disk(ui, app.conv.editor.active.unwrap());
                }
            },
            app,
        )
}

const CHANGED: &str = "Changed on disk while oxi was closed.";

#[test]
fn a_file_changed_on_disk_while_oxi_was_closed_offers_compare_keep_mine_or_reload() {
    use egui_kittest::kittest::Queryable as _;

    let names = ["a.rs", "b.rs", "c.rs", "d.rs"];
    let folder = Folder::new(&names);
    let mut first = launch(&folder);
    for name in names {
        first.open_editor_file(folder.join(name));
        type_text(&mut first, &format!("mine in {name}"));
    }
    quit(&mut first);
    for name in ["a.rs", "b.rs", "c.rs"] {
        std::fs::write(folder.join(name), format!("theirs in {name}")).unwrap();
    }

    let mut second = launch(&folder);
    show(&mut second, "d.rs");
    assert!(!second.changed_on_disk_shown(), "d.rs did not change");
    show(&mut second, "a.rs");
    let mut harness = banner(second);
    harness.run_steps(2);
    assert!(harness.query_by_label(CHANGED).is_some());

    harness.get_by_label("Compare").click();
    harness.run_steps(2);
    let front = harness.state().front_tab().map(|(_, key)| key.clone());
    assert_eq!(
        front,
        Some(TabKey::Diff {
            path: folder.join("a.rs"),
            source: DiffSource::Unsaved,
        }),
        "theirs on disk against mine"
    );
    let document = harness.state().conv.editor.active_document().unwrap();
    assert_eq!(document.saved_content, "theirs in a.rs");
    assert!(harness.query_by_label(CHANGED).is_some(), "still to pick");

    harness.get_by_label("Keep mine").click();
    harness.run_steps(2);
    assert!(harness.query_by_label(CHANGED).is_none());
    assert_eq!(shown(harness.state()), ("mine in a.rs".into(), true));

    show(harness.state_mut(), "b.rs");
    harness.run_steps(2);
    harness.get_by_label("Reload from disk").click();
    harness.run_steps(2);
    assert!(harness.query_by_label(CHANGED).is_none());
    assert_eq!(shown(harness.state()), ("theirs in b.rs".into(), false));
    assert_eq!(folder.drafts().len(), 3, "b.rs's draft is gone");

    // c.rs is left to pick: it still asks after another restart; a.rs and d.rs don't.
    let mut second = harness.into_state();
    quit(&mut second);
    let mut third = launch(&folder);
    for (name, asks) in [("a.rs", false), ("c.rs", true), ("d.rs", false)] {
        show(&mut third, name);
        assert_eq!(third.changed_on_disk_shown(), asks, "{name}");
        assert_eq!(shown(&third), (format!("mine in {name}"), true), "{name}");
    }
}

#[test]
fn saving_a_buffer_whose_file_changed_while_oxi_was_closed_settles_it() {
    let folder = Folder::new(&["a.rs"]);
    let mut first = launch(&folder);
    first.open_editor_file(folder.join("a.rs"));
    type_text(&mut first, "mine");
    quit(&mut first);
    std::fs::write(folder.join("a.rs"), "theirs, longer").unwrap();
    let mut second = launch(&folder);
    show(&mut second, "a.rs");
    assert!(second.changed_on_disk_shown());

    second.save_editor_file(&eframe::egui::Context::default());
    frame(&mut second);
    type_text(&mut second, "mine, edited again");
    frame(&mut second);

    assert_eq!(
        std::fs::read_to_string(folder.join("a.rs")).unwrap(),
        "mine"
    );
    assert!(!second.changed_on_disk_shown());
}

/// Runs `app` frame by frame with the window's close button pressed once the theme is in.
fn quit_harness(app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
    use eframe::egui;
    egui_kittest::Harness::builder().build_ui_state(
        |ui, app: &mut OxiApp| {
            match ui.ctx().cumulative_frame_nr() {
                0 => return crate::theme::apply_theme(ui.ctx(), "dark"),
                1 => ui.ctx().input_mut(|i| {
                    i.raw
                        .viewports
                        .entry(egui::ViewportId::ROOT)
                        .or_default()
                        .events
                        .push(egui::ViewportEvent::Close);
                }),
                _ => {}
            }
            app.guard_editor_exit(ui.ctx());
            app.render_editor_prompt(ui.ctx());
        },
        app,
    )
}

#[test]
fn quitting_does_not_ask_about_unsaved_buffers_and_keeps_them_for_the_next_start() {
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new(&["a.rs"]);
    let mut app = launch(&folder);
    app.open_editor_file(folder.join("a.rs"));
    type_text(&mut app, "my edits");
    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "notes");

    let mut harness = quit_harness(app);
    harness.run_steps(3);

    assert!(harness.state().conv.editor.prompt.is_none());
    assert!(harness.query_by_label("Save before quitting?").is_none());
    let mut app = harness.into_state();
    quit(&mut app);
    let mut again = launch(&folder);
    assert_eq!(shown(&again), ("notes".into(), true));
    show(&mut again, "a.rs");
    assert_eq!(shown(&again), ("my edits".into(), true));
}

#[test]
fn a_worktree_in_the_background_gets_its_unsaved_buffers_back_too() {
    let (a, b) = (Folder::new(&[]), Folder::new(&["b.rs"]));
    let mut first = launch_all(&[&a, &b]);
    first.select_session_in_workspace(1, 0);
    frame(&mut first);
    first.open_editor_file(b.join("b.rs"));
    type_text(&mut first, "edited in b");
    first.new_untitled_file();
    frame(&mut first);
    type_text(&mut first, "notes in b");
    first.select_session_in_workspace(0, 0);
    frame(&mut first);
    quit(&mut first);

    let mut second = launch_all(&[&a, &b]);
    assert!(second.conv.editor.documents.is_empty(), "a has none");
    assert_eq!(
        second.unsaved_files_in_workspace(1).len(),
        2,
        "b's wait with its tabs"
    );
    second.select_session_in_workspace(1, 0);
    frame(&mut second);
    assert_eq!(strip(&second), ["Chat 2", "b.rs", "Untitled-1"]);
    show(&mut second, "b.rs");
    assert_eq!(shown(&second), ("edited in b".into(), true));
    show(&mut second, "Untitled-1");
    assert_eq!(shown(&second), ("notes in b".into(), true));
}

/// oxi stopped right after a save, before the draft went: the file holds the draft's text.
#[test]
fn a_draft_the_file_on_disk_already_holds_comes_back_saved_and_goes() {
    let folder = Folder::new(&["a.rs"]);
    let mut first = launch(&folder);
    first.open_editor_file(folder.join("a.rs"));
    type_text(&mut first, "mine, saved");
    quit(&mut first);
    std::fs::write(folder.join("a.rs"), "mine, saved").unwrap();

    let mut second = launch(&folder);
    show(&mut second, "a.rs");

    assert_eq!(shown(&second), ("mine, saved".into(), false));
    assert!(!second.changed_on_disk_shown());
    assert!(folder.drafts().is_empty());
}

#[test]
fn quitting_with_a_file_in_each_group_keeps_the_edits_of_both() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut first = launch(&folder);
    first.open_editor_file(folder.join("a.rs"));
    first.preview_editor_file_beside(folder.join("b.rs"));
    frame(&mut first);
    type_text(&mut first, "right edits");
    first.focus_next_group();
    frame(&mut first);
    type_text(&mut first, "left edits");
    frame(&mut first);
    assert_eq!(first.unsaved_files_in_workspace(0).len(), 2);
    quit(&mut first);
    assert_eq!(folder.drafts().len(), 2);
    assert!(
        first
            .conv
            .editor
            .documents
            .iter()
            .all(|d| !first.lost_on_quit(0, d)),
        "nothing to ask about"
    );
    drop(first);

    let mut second = launch(&folder);
    let panes: Vec<_> = second
        .editor_panes()
        .iter()
        .map(|pane| second.conv.editor.document_of(pane).expect("it is open"))
        .map(|d| (d.content.clone(), d.is_dirty()))
        .collect();
    assert_eq!(
        panes,
        [("left edits".into(), true), ("right edits".into(), true)]
    );
    assert_eq!(shown(&second), ("left edits".into(), true));
    second.focus_next_group();
    assert_eq!(shown(&second), ("right edits".into(), true));
    let on_disk = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    assert_eq!(on_disk("a.rs"), "a.rs on disk");
    assert_eq!(on_disk("b.rs"), "b.rs on disk");
}

#[test]
fn quitting_asks_about_the_edits_of_both_groups_diffs_and_saves_both() {
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = launch(&folder);
    app.open_diff_tab("a.rs", DiffSource::WorkTree, None, false);
    app.preview_diff_beside("b.rs", DiffSource::WorkTree);
    frame(&mut app);
    type_text(&mut app, "right edits");
    app.focus_next_group();
    type_text(&mut app, "left edits");
    frame(&mut app);

    let mut harness = quit_harness(app);
    harness.run_steps(3);
    assert!(harness.query_by_label("Save before quitting?").is_some());
    for name in ["a.rs", "b.rs"] {
        assert!(harness.query_by_label_contains(name).is_some(), "{name}");
    }
    harness.get_by_label("Save all & quit").click();
    harness.run_steps(3);
    assert!(harness.state().conv.editor.allow_exit);
    let on_disk = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    assert_eq!(on_disk("a.rs"), "left edits");
    assert_eq!(on_disk("b.rs"), "right edits");
}

#[test]
fn a_restart_loads_the_file_of_every_group_and_leaves_the_focus_where_it_was() {
    let folder = Folder::new(&["a.rs"]);
    let mut first = launch(&folder);
    first.open_editor_file(folder.join("a.rs"));
    first.new_untitled_file();
    let (untitled, _) = first.front_tab().unwrap();
    first.apply_layout(0, Command::MoveToOther(untitled));
    first.focus_next_group();
    frame(&mut first);
    quit(&mut first);
    drop(first);

    let second = launch(&folder);
    assert_eq!(shown(&second), ("a.rs on disk".into(), false));
    let panes = second.editor_panes();
    assert_eq!(panes.len(), 2);
    assert!(panes.iter().all(|pane| pane.document.is_some()));
    assert!(
        second.conv.editor.follows(&panes[0]),
        "the left one, as before"
    );
}

#[test]
fn a_remote_file_that_arrives_for_its_tab_does_not_take_the_focus() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = launch(&folder);
    // Not on disk, so its tab waits, as one of a remote file does.
    let late = folder.join("late.rs");
    let place = crate::app::layout::Place::Other;
    let key = TabKey::File(late.clone());
    app.open_editor_file(folder.join("a.rs"));
    app.apply_layout(0, Command::Open { key, place });
    app.focus_next_group();
    frame(&mut app);
    assert_eq!(app.editor_panes()[1].document, None);

    app.finish_tab_load(late, Ok(("late text".into(), None, None)));
    assert_eq!(shown(&app), ("a.rs on disk".into(), false));
    let right = &app.editor_panes()[1];
    let document = app.conv.editor.document_of(right).unwrap();
    assert_eq!(document.content, "late text");

    app.finish_tab_load(folder.join("closed.rs"), Ok(("gone".into(), None, None)));
    assert_eq!(app.conv.editor.documents.len(), 2, "no tab wants it");
}
