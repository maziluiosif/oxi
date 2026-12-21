//! File tabs, driven through the app the way the UI drives it: opening files from anywhere,
//! clicking tabs, closing them and restarting. The tab rules themselves are covered in
//! `layout/tests.rs`.

use std::path::{Path, PathBuf};

use super::super::super::OxiApp;
use super::super::super::state::Workspace;
use super::StripTab;
use crate::app::layout::Command;

/// A worktree folder on disk with some files, resolved the way open documents store paths.
pub(in crate::app::file_explorer) struct Folder(pub(in crate::app::file_explorer) PathBuf);

impl Folder {
    pub(in crate::app::file_explorer) fn new(files: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "oxi-file-tabs-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        for file in files {
            std::fs::write(root.join(file), format!("{file} on disk")).unwrap();
        }
        Self(root)
    }

    pub(in crate::app::file_explorer) fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A worktree with one saved chat (a never-sent one has no tab: the landing view shows).
fn workspace(root: &Path, chat: &str) -> Workspace {
    let mut session = OxiApp::blank_session(chat);
    session.session_file = Some(root.join(format!("{chat}.jsonl")).to_string_lossy().into());
    Workspace {
        root_path: root.to_string_lossy().into_owned(),
        sessions: vec![session],
        active: 0,
        sidebar_folded: false,
        pinned: Vec::new(),
        archived: Vec::new(),
        folded_groups: Vec::new(),
        added_at: None,
        worktree: None,
    }
}

/// An app with one worktree per folder, each with one chat, the first shown. Layouts are not
/// loaded yet.
pub(in crate::app::file_explorer) fn app(folders: &[&Folder]) -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = folders
        .iter()
        .enumerate()
        .map(|(i, folder)| workspace(&folder.0, &format!("Chat {}", i + 1)))
        .collect();
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.flow.sessions.clear();
    app
}

/// What a strip tab shows: a chat's title, "Terminal", or a file, untitled, diff or commit tab's
/// label.
fn label(app: &OxiApp, wi: usize, tab: &StripTab) -> String {
    match tab {
        StripTab::Chat(chat) => app.conv.workspaces[wi].sessions[chat.si].title.clone(),
        StripTab::Terminal(..) => "Terminal".into(),
        other => app.file_tab_labels(std::slice::from_ref(other))[0]
            .clone()
            .expect("a file, untitled, diff or commit tab has a label"),
    }
}

/// The active worktree's strip, in order.
pub(in crate::app::file_explorer) fn strip(app: &OxiApp) -> Vec<String> {
    let wi = app.conv.active_workspace;
    app.strip_tabs(wi)
        .expect("the worktree's layout is loaded")
        .iter()
        .map(|tab| label(app, wi, tab))
        .collect()
}

/// The strip tab labelled `name` in the active worktree.
pub(in crate::app::file_explorer) fn tab(app: &OxiApp, name: &str) -> StripTab {
    let wi = app.conv.active_workspace;
    app.strip_tabs(wi)
        .unwrap()
        .into_iter()
        .find(|tab| label(app, wi, tab) == name)
        .unwrap_or_else(|| panic!("no tab {name}"))
}

/// What the centre shows: the shown document's name, or the current chat's title.
pub(in crate::app::file_explorer) fn shown(app: &OxiApp) -> String {
    if app.editor_in_front() {
        match app.conv.editor.active_document() {
            Some(doc) if doc.is_scratchpad => "Scratchpad".into(),
            Some(doc) => doc.path.file_name().unwrap().to_string_lossy().into_owned(),
            None => "(no document)".into(),
        }
    } else {
        app.active_session().title.clone()
    }
}

/// One frame's worth of following the layout, with the window focused.
pub(in crate::app::file_explorer) fn frame(app: &mut OxiApp) {
    app.follow_layout();
    app.follow_file_tabs(true);
}

#[test]
fn opening_a_file_from_anywhere_opens_or_focuses_its_tab_in_the_current_worktree() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    assert_eq!(strip(&app), ["Chat 1"]);

    app.open_editor_file(folder.join("a.rs"));
    app.open_editor_file_only(folder.join("b.rs"));
    app.open_external_preview_file(folder.join("a.rs"), Some(1));
    frame(&mut app);

    assert_eq!(strip(&app), ["Chat 1", "a.rs", "b.rs"]);
    assert_eq!(shown(&app), "a.rs");
    assert_eq!(app.conv.editor.documents.len(), 2, "one document per path");
}

#[test]
fn clicking_a_tab_shows_its_chat_or_file_and_the_editor_stays_behind_the_chat() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_editor_file(folder.join("b.rs"));

    app.show_tab(tab(&app, "Chat 1").tab());
    frame(&mut app);
    assert_eq!(shown(&app), "Chat 1");
    assert_eq!(strip(&app), ["Chat 1", "a.rs", "b.rs"], "files stay open");

    app.show_tab(tab(&app, "a.rs").tab());
    frame(&mut app);
    assert_eq!(shown(&app), "a.rs");

    // Anything that brings the chat forward (a sidebar click, ⌘N, the terminal) does so in
    // the strip too, so the next frame keeps it there.
    app.select_session_in_workspace(0, 0);
    frame(&mut app);
    assert_eq!(shown(&app), "Chat 1");
    assert_eq!(
        app.front_tab().map(|(tab, _)| tab),
        Some(tab(&app, "Chat 1").tab())
    );
}

/// Edits the document of `path` without saving.
pub(in crate::app::file_explorer) fn edit(app: &mut OxiApp, path: &Path) {
    let document = app
        .conv
        .editor
        .documents
        .iter_mut()
        .find(|d| d.path == path)
        .expect("open");
    document.replace_content("unsaved edits".into());
    document.dirty = true;
}

#[test]
fn closing_a_file_tab_closes_its_document_and_shows_its_neighbour() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_editor_file(folder.join("b.rs"));

    app.request_close_tab(tab(&app, "b.rs").tab());
    frame(&mut app);

    assert_eq!(strip(&app), ["Chat 1", "a.rs"]);
    assert_eq!(shown(&app), "a.rs");
    assert_eq!(app.conv.editor.documents.len(), 1);
    assert!(app.conv.editor.prompt.is_none());
}

#[test]
fn closing_an_unsaved_file_asks_save_dont_save_or_cancel() {
    use crate::app::state::EditorPrompt;
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new(&["a.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    edit(&mut app, &folder.join("a.rs"));

    app.request_close_tab(tab(&app, "a.rs").tab());
    assert!(
        matches!(&app.conv.editor.prompt, Some(EditorPrompt::Close(path)) if *path == folder.join("a.rs"))
    );
    assert_eq!(
        strip(&app),
        ["Chat 1", "a.rs"],
        "nothing closes before the answer"
    );

    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(800.0, 600.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_editor_prompt(ui.ctx()),
            },
            app,
        );
    harness.run_steps(3);
    harness.get_by_label("Don't save").click();
    harness.run_steps(2);
    let app = harness.state_mut();
    frame(app);

    assert_eq!(strip(app), ["Chat 1"]);
    assert_eq!(shown(app), "Chat 1");
    assert!(app.conv.editor.documents.is_empty());
    assert_eq!(
        std::fs::read_to_string(folder.join("a.rs")).unwrap(),
        "a.rs on disk",
        "nothing was saved"
    );
}

#[test]
fn closing_an_unsaved_file_does_not_ask_while_another_tab_shows_its_document() {
    use crate::app::layout::DiffSource;

    let folder = Folder::new(&["a.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    edit(&mut app, &folder.join("a.rs"));
    // A Working Tree diff shares the file's document.
    app.open_diff_tab("a.rs", DiffSource::WorkTree, None, false);

    app.request_close_tab(tab(&app, "a.rs").tab());

    assert!(app.conv.editor.prompt.is_none());
    assert_eq!(strip(&app), ["Chat 1", "a.rs (Working Tree)"]);
    assert_eq!(
        app.conv.editor.documents.len(),
        1,
        "the diff still shows it"
    );
    assert!(app.conv.editor.documents[0].is_dirty());
}

#[test]
fn the_scratchpad_is_one_document_any_worktree_can_have_as_a_tab() {
    let (a, b) = (Folder::new(&[]), Folder::new(&[]));
    let mut app = app(&[&a, &b]);
    app.restore_layouts();

    app.open_scratchpad();
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1", "Scratchpad"]);
    assert_eq!(shown(&app), "Scratchpad");
    // Something only this document has, to recognise it elsewhere.
    app.conv
        .editor
        .active_document_mut()
        .unwrap()
        .viewport_anchor_line = 42;

    app.select_session_in_workspace(1, 0);
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 2"], "a tab of the first worktree only");
    app.open_scratchpad();
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 2", "Scratchpad"]);
    assert_eq!(shown(&app), "Scratchpad");
    let scratchpads = || app.conv.editor.documents.iter().filter(|d| d.is_scratchpad);
    assert_eq!(scratchpads().count(), 1);
    assert_eq!(scratchpads().next().unwrap().viewport_anchor_line, 42);

    app.request_close_tab(tab(&app, "Scratchpad").tab());
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 2"]);

    app.select_session_in_workspace(0, 0);
    app.show_tab(tab(&app, "Scratchpad").tab());
    frame(&mut app);
    assert_eq!(shown(&app), "Scratchpad");
    assert_eq!(
        app.conv
            .editor
            .active_document()
            .unwrap()
            .viewport_anchor_line,
        42,
        "still the same document"
    );
}

#[test]
fn file_tabs_survive_a_restart_and_load_from_disk_when_shown() {
    let folder = Folder::new(&["a.rs", "b.rs", "chat.jsonl"]);
    let layout_json = folder.join("layout.json");
    // Reconcile drops a chat tab whose session file is gone, so the chat has a real one.
    let started = || {
        let mut app = app(&[&folder]);
        app.conv.workspaces[0].sessions[0].session_file =
            Some(folder.join("chat.jsonl").to_string_lossy().into_owned());
        app.layouts = crate::app::chat_tabs::Layouts::load_from(layout_json.clone());
        app.restore_layouts();
        frame(&mut app);
        app
    };

    let mut first = started();
    first.open_editor_file(folder.join("a.rs"));
    first.open_editor_file(folder.join("b.rs"));
    first.show_tab(tab(&first, "a.rs").tab());
    first.flush_layout_json();
    std::fs::write(folder.join("a.rs"), "a.rs changed while closed").unwrap();

    let mut second = started();
    assert_eq!(strip(&second), ["Chat 1", "a.rs", "b.rs"]);
    assert_eq!(shown(&second), "a.rs");
    assert_eq!(
        second.conv.editor.active_document().unwrap().content,
        "a.rs changed while closed"
    );
    assert_eq!(
        second.conv.editor.documents.len(),
        1,
        "b.rs loads when shown"
    );

    second.show_tab(tab(&second, "b.rs").tab());
    frame(&mut second);
    assert_eq!(shown(&second), "b.rs");
    assert_eq!(
        second.conv.editor.active_document().unwrap().content,
        "b.rs on disk"
    );
}

#[test]
fn a_file_deleted_while_open_is_noticed_when_the_window_or_its_tab_gains_focus() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let (a, b) = (folder.join("a.rs"), folder.join("b.rs"));
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(a.clone());
    app.open_editor_file(b.clone());
    frame(&mut app);

    std::fs::remove_file(&a).unwrap();
    frame(&mut app);
    assert!(
        !app.file_tab_gone(&a),
        "not looked for while nothing gains focus"
    );

    app.follow_file_tabs(false);
    app.follow_file_tabs(true);
    assert!(app.file_tab_gone(&a), "the window regained focus");
    assert!(!app.file_tab_gone(&b));
    assert_eq!(strip(&app), ["Chat 1", "a.rs", "b.rs"], "the tab stays");

    std::fs::remove_file(&b).unwrap();
    std::fs::write(&a, "back").unwrap();
    app.show_tab(tab(&app, "Chat 1").tab());
    frame(&mut app);
    app.show_tab(tab(&app, "b.rs").tab());
    frame(&mut app);
    assert!(app.file_tab_gone(&b), "its tab came to the front");
    assert_eq!(shown(&app), "b.rs", "its text is still open");

    app.show_tab(tab(&app, "a.rs").tab());
    frame(&mut app);
    assert!(!app.file_tab_gone(&a), "back on disk");
}

#[test]
fn tab_keys_step_and_pick_chats_and_files_in_strip_order() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_editor_file(folder.join("b.rs"));

    assert!(app.step_tab(false));
    frame(&mut app);
    assert_eq!(shown(&app), "Chat 1", "wraps around");
    app.step_tab(false);
    frame(&mut app);
    assert_eq!(shown(&app), "a.rs");
    app.step_tab(true);
    frame(&mut app);
    assert_eq!(shown(&app), "Chat 1");

    app.select_tab(3);
    frame(&mut app);
    assert_eq!(shown(&app), "b.rs");
    app.select_tab(1);
    frame(&mut app);
    assert_eq!(shown(&app), "Chat 1");
    app.select_tab(9);
    frame(&mut app);
    assert_eq!(shown(&app), "b.rs", "9 is the last tab");
    app.select_tab(5);
    frame(&mut app);
    assert_eq!(shown(&app), "b.rs", "no fifth tab");
}

/// Seam 3: the strip draws file tabs beside the chat's, with their state, and acts on them.
#[test]
fn the_tab_strip_shows_file_tabs_with_their_state_beside_the_chats() {
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new(&["a.rs", "b.rs", "c.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    for name in ["a.rs", "b.rs", "c.rs"] {
        app.open_editor_file(folder.join(name));
    }
    edit(&mut app, &folder.join("b.rs"));
    std::fs::remove_file(folder.join("c.rs")).unwrap();
    app.show_tab(tab(&app, "Chat 1").tab());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(700.0, 200.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => {
                    // The window gains focus on the first frame: deleted files are noticed.
                    app.follow_file_tabs(true);
                    app.render_focused_tab_strip(ui);
                }
            },
            app,
        );
    harness.run_steps(3);

    let chat = harness.get_by_label("Chat 1").rect();
    let a = harness.get_by_label("a.rs").rect();
    let b = harness.get_by_label("b.rs, unsaved").rect();
    let c = harness.get_by_label("c.rs, deleted").rect();
    assert!(chat.left() < a.left() && a.left() < b.left() && b.left() < c.left());

    harness.get_by_label("b.rs, unsaved").click();
    harness.run_steps(2);
    assert_eq!(shown(harness.state()), "b.rs");

    harness.get_by_label("Close a.rs").click();
    harness.run_steps(2);
    assert_eq!(strip(harness.state()), ["Chat 1", "b.rs", "c.rs"]);
    assert!(harness.query_by_label("a.rs").is_none());

    // Its menu stays compact.
    harness.get_by_label("b.rs, unsaved").click_secondary();
    harness.run_steps(3);
    let reveal = harness.get_by_label("Reveal in Explorer").rect();
    assert!(reveal.width() < 260.0, "menu {:.1}px wide", reveal.width());
}

#[test]
fn each_file_tab_keeps_its_own_document_preview() {
    let folder = Folder::new(&[]);
    for name in ["a.rtf", "b.rtf"] {
        std::fs::write(folder.join(name), format!("{{\\rtf1\\ansi {name} text}}")).unwrap();
    }
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rtf"));
    app.open_editor_file(folder.join("b.rtf"));
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(800.0, 600.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => {
                    app.follow_file_tabs(true);
                    app.render_text_editor(ui);
                }
            },
            app,
        );
    let previewed = |app: &OxiApp, name: &str| {
        app.conv
            .editor
            .documents
            .iter()
            .find(|d| d.path.ends_with(name))
            .is_some_and(|d| d.preview.is_some())
    };
    harness.run_steps(2);
    assert!(previewed(harness.state(), "b.rtf"));
    assert!(!previewed(harness.state(), "a.rtf"), "not shown yet");

    let a = tab(harness.state(), "a.rtf").tab();
    harness.state_mut().show_tab(a);
    harness.run_steps(2);
    assert_eq!(shown(harness.state()), "a.rtf");
    assert!(previewed(harness.state(), "a.rtf"));
    assert!(previewed(harness.state(), "b.rtf"), "kept by its own tab");

    let b = tab(harness.state(), "b.rtf").tab();
    harness.state_mut().request_close_tab(b);
    harness.run_steps(2);
    assert_eq!(strip(harness.state()), ["Chat 1", "a.rtf"]);
    assert!(previewed(harness.state(), "a.rtf"));
}

/// One strip, one close path: ⌘W (Ctrl+Shift+W in a focused shell off macOS) closes the
/// terminal tab in front, and then ⌘W / Ctrl+W the file tab that comes to the front, its
/// document with it.
#[test]
fn the_close_keys_close_terminal_and_file_tabs_alike() {
    use eframe::egui::{self, Key, Modifiers};

    let folder = Folder::new(&["a.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    frame(&mut app);
    app.open_terminal_tab();
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1", "a.rs", "Terminal"]);

    let mac = cfg!(target_os = "macos");
    let cmd = Modifiers::MAC_CMD.plus(Modifiers::COMMAND);
    let (close, close_terminal) = if mac {
        (cmd, cmd)
    } else {
        (Modifiers::CTRL, Modifiers::CTRL.plus(Modifiers::SHIFT))
    };
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => {
                    frame(app);
                    app.handle_tab_command_keys(ui.ctx());
                    app.render_main_area(ui);
                }
            },
            app,
        );
    harness.run_steps(4);
    assert!(harness.state().terminal_tab_focused(&harness.ctx));

    harness.key_press_modifiers(close_terminal, Key::W);
    harness.run_steps(3);
    assert_eq!(strip(harness.state()), ["Chat 1", "a.rs"]);
    assert!(
        harness.state().conv.confirm_prompt.is_none(),
        "an idle shell"
    );
    assert_eq!(shown(harness.state()), "a.rs");

    harness.key_press_modifiers(close, Key::W);
    harness.run_steps(3);
    assert_eq!(strip(harness.state()), ["Chat 1"]);
    assert!(harness.state().conv.editor.documents.is_empty());
    assert_eq!(shown(harness.state()), "Chat 1");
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
fn new_file_opens_an_empty_untitled_buffer_numbered_per_worktree() {
    let (a, b) = (Folder::new(&[]), Folder::new(&[]));
    let mut app = app(&[&a, &b]);
    app.restore_layouts();

    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "draft one");
    app.new_untitled_file();
    frame(&mut app);

    assert_eq!(strip(&app), ["Chat 1", "Untitled-1", "Untitled-2"]);
    assert_eq!(shown(&app), "Untitled-2");
    assert_eq!(app.conv.editor.active_document().unwrap().content, "");
    assert_eq!(app.editor_title(), "Untitled-2");

    app.select_session_in_workspace(1, 0);
    frame(&mut app);
    app.new_untitled_file();
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 2", "Untitled-1"], "its own numbers");
    assert_eq!(app.conv.editor.active_document().unwrap().content, "");

    app.select_session_in_workspace(0, 0);
    app.show_tab(tab(&app, "Untitled-1").tab());
    frame(&mut app);
    assert_eq!(shown(&app), "Untitled-1");
    assert_eq!(
        app.conv.editor.active_document().unwrap().content,
        "draft one",
        "each worktree keeps its own buffers"
    );
}

#[test]
fn saving_an_untitled_buffer_writes_the_path_picked_and_turns_its_tab_into_the_files() {
    let folder = Folder::new(&["b.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "fn main() {}\n");
    app.open_editor_file(folder.join("b.rs"));
    let untitled = tab(&app, "Untitled-1").tab();
    app.show_tab(untitled);
    frame(&mut app);

    app.save_untitled_as(0, 1, &folder.join("a.rs")).unwrap();
    frame(&mut app);

    assert_eq!(
        std::fs::read_to_string(folder.join("a.rs")).unwrap(),
        "fn main() {}\n"
    );
    assert_eq!(strip(&app), ["Chat 1", "a.rs", "b.rs"]);
    assert_eq!(tab(&app, "a.rs").tab(), untitled, "the same tab, in place");
    assert_eq!(shown(&app), "a.rs");
    assert_eq!(app.editor_title(), "a.rs");
    let document = app.conv.editor.active_document().unwrap();
    assert!(!document.is_dirty());
    assert_eq!(document.content, "fn main() {}\n");
    assert_eq!(app.conv.editor.documents.len(), 2);

    // A file now: the next save writes it without asking.
    type_text(&mut app, "fn main() { run() }\n");
    let ctx = eframe::egui::Context::default();
    app.save_editor_file(&ctx);
    assert_eq!(
        std::fs::read_to_string(folder.join("a.rs")).unwrap(),
        "fn main() { run() }\n"
    );
}

#[test]
fn saving_an_untitled_buffer_as_an_open_file_merges_it_into_that_files_tab() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "replaced");

    app.save_untitled_as(0, 1, &folder.join("a.rs")).unwrap();
    frame(&mut app);

    assert_eq!(strip(&app), ["Chat 1", "a.rs"]);
    assert_eq!(shown(&app), "a.rs");
    assert_eq!(app.conv.editor.documents.len(), 1, "one document per path");
    let document = app.conv.editor.active_document().unwrap();
    assert_eq!(document.content, "replaced");
    assert!(!document.is_dirty());
}

/// Runs `app` frame by frame, drawing only the unsaved-changes prompt.
fn prompt_harness(app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
    egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(800.0, 600.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_editor_prompt(ui.ctx()),
            },
            app,
        )
}

#[test]
fn closing_an_unsaved_untitled_buffer_asks_and_dont_save_discards_it() {
    use crate::app::state::EditorPrompt;
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new(&[]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.new_untitled_file();
    frame(&mut app);
    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "draft");

    app.request_close_tab(tab(&app, "Untitled-1").tab());
    frame(&mut app);
    assert!(
        app.conv.editor.prompt.is_none(),
        "an empty buffer just closes"
    );
    assert_eq!(strip(&app), ["Chat 1", "Untitled-2"]);

    // ⌘W on the buffer in front.
    app.close_active_editor_tab();
    assert!(matches!(
        app.conv.editor.prompt,
        Some(EditorPrompt::Close(_))
    ));
    let mut harness = prompt_harness(app);
    harness.run_steps(3);
    assert!(
        harness
            .query_by_label("Untitled-2 has unsaved changes.")
            .is_some()
    );
    harness.get_by_label("Don't save").click();
    harness.run_steps(2);
    let app = harness.state_mut();
    frame(app);

    assert_eq!(strip(app), ["Chat 1"]);
    assert!(app.conv.editor.documents.is_empty());
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 0);
}

#[test]
fn save_and_close_on_an_untitled_buffer_asks_for_a_path_and_writes_it() {
    use crate::app::file_explorer::untitled::answer_save_dialog;
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new(&[]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "keep me");
    app.request_close_tab(tab(&app, "Untitled-1").tab());
    let mut harness = prompt_harness(app);
    harness.run_steps(3);

    answer_save_dialog(None);
    harness.get_by_label("Save & close").click();
    harness.run_steps(2);
    assert!(harness.state().conv.editor.prompt.is_none());
    assert_eq!(
        strip(harness.state()),
        ["Chat 1", "Untitled-1"],
        "cancelling the dialog keeps the tab"
    );

    let untitled = tab(harness.state(), "Untitled-1").tab();
    harness.state_mut().request_close_tab(untitled);
    harness.run_steps(2);
    answer_save_dialog(Some(folder.join("notes.md")));
    harness.get_by_label("Save & close").click();
    harness.run_steps(2);
    let app = harness.state_mut();
    frame(app);

    assert_eq!(
        std::fs::read_to_string(folder.join("notes.md")).unwrap(),
        "keep me"
    );
    assert_eq!(strip(app), ["Chat 1"]);
    assert!(app.conv.editor.documents.is_empty());
    assert!(app.conv.editor.prompt.is_none());
}

#[test]
fn save_on_an_untitled_buffer_asks_for_a_path_and_cancel_keeps_it_untitled() {
    use crate::app::file_explorer::untitled::answer_save_dialog;

    let folder = Folder::new(&[]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "first draft");
    let ctx = eframe::egui::Context::default();

    answer_save_dialog(None);
    app.save_editor_file(&ctx);
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1", "Untitled-1"]);
    assert!(app.conv.editor.active_document().unwrap().is_dirty());

    answer_save_dialog(Some(folder.join("draft.md")));
    let untitled = tab(&app, "Untitled-1").tab();
    app.file_tab_action(&ctx, untitled, super::FileTabAction::Save);
    frame(&mut app);
    assert_eq!(strip(&app), ["Chat 1", "draft.md"]);
    assert_eq!(
        std::fs::read_to_string(folder.join("draft.md")).unwrap(),
        "first draft"
    );
}

/// Until hot exit, quitting asks about unsaved untitled buffers in every worktree, and Save
/// all asks where each one goes: it comes back as that file's tab.
#[test]
fn quitting_lists_untitled_buffers_of_every_worktree_and_save_all_asks_for_their_paths() {
    use crate::app::file_explorer::untitled::answer_save_dialog;
    use crate::app::layout::TabKey;
    use crate::app::state::EditorPrompt;
    use eframe::egui;
    use egui_kittest::kittest::Queryable as _;

    let (a, b) = (Folder::new(&[]), Folder::new(&[]));
    let mut app = app(&[&a, &b]);
    app.restore_layouts();
    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "in a");
    app.new_untitled_file();
    frame(&mut app);
    app.select_session_in_workspace(1, 0);
    frame(&mut app);
    app.new_untitled_file();
    frame(&mut app);
    type_text(&mut app, "in b");

    let mut frames = 0;
    let mut harness = egui_kittest::Harness::builder().build_ui_state(
        move |ui, app: &mut OxiApp| {
            frames += 1;
            match frames {
                1 => return crate::theme::apply_theme(ui.ctx(), "dark"),
                2 => ui.ctx().input_mut(|i| {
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
    );
    harness.run_steps(3);
    assert!(matches!(
        harness.state().conv.editor.prompt,
        Some(EditorPrompt::Exit)
    ));
    assert_eq!(
        harness.query_all_by_label("Untitled-1").count(),
        2,
        "one per worktree; the empty Untitled-2 is not listed"
    );

    answer_save_dialog(None);
    harness.get_by_label("Save all & quit").click();
    harness.run_steps(2);
    assert!(
        !harness.state().conv.editor.allow_exit,
        "a dialog was cancelled"
    );

    answer_save_dialog(Some(a.join("a.md")));
    answer_save_dialog(Some(b.join("b.md")));
    // The error banner moved the button down: the pointer gets there first.
    harness.get_by_label("Save all & quit").hover();
    harness.run_steps(2);
    harness.get_by_label("Save all & quit").click();
    harness.run_steps(2);
    let app = harness.state();
    assert!(app.conv.editor.allow_exit);
    assert_eq!(std::fs::read_to_string(a.join("a.md")).unwrap(), "in a");
    assert_eq!(std::fs::read_to_string(b.join("b.md")).unwrap(), "in b");
    let saved = app.layouts.snapshot_for_test();
    let keys = |folder: &Folder| -> Vec<TabKey> {
        let layout = &saved.worktrees[&folder.0];
        let group = layout.group(layout.active_group()).unwrap();
        group
            .tabs()
            .iter()
            .map(|t| layout.tab(*t).unwrap().key().clone())
            .filter(|key| key.chat().is_none())
            .collect()
    };
    assert_eq!(
        keys(&a),
        [TabKey::File(a.join("a.md")), TabKey::Untitled(2)],
        "they come back as files"
    );
    assert_eq!(keys(&b), [TabKey::File(b.join("b.md"))]);
}

/// Seam 3: "+" › New File opens an untitled tab, drawn like a file tab, whose menu offers
/// Save As… and nothing that needs a file.
#[test]
fn plus_new_file_opens_an_untitled_tab_in_the_strip() {
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new(&[]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(700.0, 300.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => {
                    frame(app);
                    app.render_focused_tab_strip(ui);
                }
            },
            app,
        );
    harness.run_steps(3);

    harness.get_by_label("+").click();
    harness.run_steps(2);
    harness.get_by_label_contains("New File").click();
    harness.run_steps(3);
    assert_eq!(strip(harness.state()), ["Chat 1", "Untitled-1"]);
    assert_eq!(shown(harness.state()), "Untitled-1");

    type_text(harness.state_mut(), "draft");
    harness.run_steps(2);
    harness
        .get_by_label("Untitled-1, unsaved")
        .click_secondary();
    harness.run_steps(3);
    assert!(harness.query_by_label("Save As…").is_some());
    for missing in ["Reveal in Explorer", "Copy Path", "Show Git changes"] {
        assert!(harness.query_by_label(missing).is_none(), "{missing}");
    }
}

/// Until hot exit keeps their text, untitled tabs come back from a restart as empty buffers,
/// and New File numbers past them.
#[test]
fn untitled_tabs_come_back_empty_after_a_restart() {
    let folder = Folder::new(&["chat.jsonl"]);
    let layout_json = folder.join("layout.json");
    let started = || {
        let mut app = app(&[&folder]);
        app.conv.workspaces[0].sessions[0].session_file =
            Some(folder.join("chat.jsonl").to_string_lossy().into_owned());
        app.layouts = crate::app::chat_tabs::Layouts::load_from(layout_json.clone());
        app.restore_layouts();
        frame(&mut app);
        app
    };
    let mut first = started();
    first.new_untitled_file();
    frame(&mut first);
    type_text(&mut first, "lost on quit");
    first.flush_layout_json();

    let mut second = started();
    assert_eq!(strip(&second), ["Chat 1", "Untitled-1"]);
    assert_eq!(shown(&second), "Untitled-1");
    let document = second.conv.editor.active_document().unwrap();
    assert_eq!(document.content, "");
    assert!(!document.is_dirty());

    second.new_untitled_file();
    frame(&mut second);
    assert_eq!(strip(&second), ["Chat 1", "Untitled-1", "Untitled-2"]);
}

#[test]
fn a_bulk_close_names_its_unsaved_untitled_buffers() {
    use crate::app::state::ConfirmAction;

    let folder = Folder::new(&[]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    for text in ["one", "two"] {
        app.new_untitled_file();
        frame(&mut app);
        type_text(&mut app, text);
    }

    app.close_tabs(0, Command::close_others(tab(&app, "Chat 1").tab()));

    let Some(ConfirmAction::CloseTabs { wi, confirm }) = app.conv.confirm_prompt.clone() else {
        panic!("asks first");
    };
    let (_, body, _, _) = app.close_confirm_texts(wi, &confirm);
    assert!(body.contains("Untitled-1 has unsaved changes"), "{body}");
    assert!(body.contains("Untitled-2 has unsaved changes"), "{body}");
    assert_eq!(strip(&app), ["Chat 1", "Untitled-1", "Untitled-2"]);
}

/// The Markdown preview is a toggle in the file tab's header, kept per document, not a tab.
#[test]
fn the_markdown_preview_is_a_toggle_in_the_file_tabs_header() {
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new(&["a.md", "b.rs"]);
    let mut app = app(&[&folder]);
    app.restore_layouts();
    app.open_editor_file(folder.join("b.rs"));
    app.open_editor_file(folder.join("a.md"));
    let mut harness = egui_kittest::Harness::builder()
        .with_size(eframe::egui::vec2(900.0, 500.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => {
                    frame(app);
                    app.render_text_editor(ui);
                }
            },
            app,
        );
    let previewing = |app: &OxiApp| {
        app.conv
            .editor
            .active_document()
            .is_some_and(|d| d.markdown_preview_open)
    };
    harness.run_steps(2);
    assert!(!previewing(harness.state()));

    harness.get_by_label("Preview").click();
    harness.run_steps(2);
    assert!(previewing(harness.state()));
    assert!(
        harness.query_by_label("a.md (Preview)").is_none(),
        "no pseudo-tab"
    );
    assert_eq!(strip(harness.state()), ["Chat 1", "b.rs", "a.md"]);

    let b = tab(harness.state(), "b.rs").tab();
    harness.state_mut().show_tab(b);
    harness.run_steps(2);
    assert!(harness.query_by_label("Preview").is_none(), "not Markdown");
    let a = tab(harness.state(), "a.md").tab();
    harness.state_mut().show_tab(a);
    harness.run_steps(2);
    assert!(previewing(harness.state()), "kept for the document");

    harness.get_by_label("Preview").click();
    harness.run_steps(2);
    assert!(!previewing(harness.state()));
}
