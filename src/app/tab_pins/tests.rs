//! Pinning tabs and closing them in bulk, driven through the app the way the UI drives it. The
//! rules themselves (pinned tabs first, Close on a pinned tab does nothing, which tabs a bulk
//! close covers, asking again about new items) are covered in `layout/tests.rs`.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use eframe::egui;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use crate::app::OxiApp;
use crate::app::layout::{Busy, ChatRef, Command, Confirm, ConfirmItem, DiffSource, DocRef, TabId};
use crate::app::state::{ConfirmAction, Workspace};
use crate::app::tab_strip::StripTab;

const HOUR: u64 = 3600;
const WEEK: u64 = 7 * 24 * HOUR;

/// A saved chat changed `age_secs` ago.
fn chat(title: &str, file: &str, age_secs: u64) -> crate::model::Session {
    let mut session = OxiApp::blank_session(title);
    session.session_file = Some(format!("/chats/{file}.jsonl"));
    session.modified = SystemTime::now() - Duration::from_secs(age_secs);
    session.messages_loaded = false;
    session
}

fn workspace(root: &str, sessions: Vec<crate::model::Session>) -> Workspace {
    Workspace {
        root_path: root.into(),
        sessions,
        active: 0,
        sidebar_folded: false,
        pinned: Vec::new(),
        archived: Vec::new(),
        folded_groups: Vec::new(),
        added_at: None,
        worktree: None,
    }
}

/// `/a` with chats from an hour ago (A1), two hours ago (A2) and last week (Old), Old pinned in
/// the sidebar the way pins were kept before tabs. Nothing loaded yet.
fn app() -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    let mut a = workspace(
        "/tmp/oxi-pins-a",
        vec![
            chat("A1", "a1", HOUR),
            chat("A2", "a2", 2 * HOUR),
            chat("Old", "a3", WEEK),
        ],
    );
    a.pinned = vec!["/chats/a3.jsonl".into()];
    app.conv.workspaces = vec![a];
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.conv.settings.pinned_projects.clear();
    app.conv.sidebar.notice = None;
    app.current_composer_mut().input.clear();
    app.flow.sessions.clear();
    app
}

/// The row of the chat titled `title` in workspace `wi`.
fn row(app: &OxiApp, wi: usize, title: &str) -> usize {
    app.conv.workspaces[wi]
        .sessions
        .iter()
        .position(|s| s.title == title)
        .unwrap_or_else(|| panic!("no chat {title}"))
}

/// The tab of the chat titled `title` in workspace `wi`.
fn chat_tab(app: &OxiApp, wi: usize, title: &str) -> TabId {
    app.chat_tab_of(wi, row(app, wi, title))
        .unwrap_or_else(|| panic!("{title} has a tab"))
}

/// Worktree `wi`'s chat tabs in strip order, each with whether it is pinned.
fn chat_strip(app: &OxiApp, wi: usize) -> Vec<(String, bool)> {
    app.chat_tabs(wi)
        .expect("the chat list has loaded")
        .iter()
        .map(|tab| {
            let title = app.conv.workspaces[wi].sessions[tab.si].title.clone();
            (title, app.tab_pinned(wi, tab.tab))
        })
        .collect()
}

fn pinned(title: &str) -> (String, bool) {
    (title.to_owned(), true)
}

fn unpinned(title: &str) -> (String, bool) {
    (title.to_owned(), false)
}

#[test]
fn sidebar_chat_pins_become_pinned_tabs_once_and_the_old_list_is_not_read_afterwards() {
    let mut app = app();
    // Before the chat list loads the worktree has no tabs: the old list still says.
    assert!(app.chat_pinned(0, row(&app, 0, "Old")));

    app.restore_layouts();
    assert_eq!(
        chat_strip(&app, 0),
        [pinned("Old"), unpinned("A1"), unpinned("A2")],
        "the pinned chat keeps a tab, pinned and first, however old"
    );
    assert!(app.chat_pinned(0, row(&app, 0, "Old")));
    assert!(!app.chat_pinned(0, row(&app, 0, "A1")));

    // From now on the tab says, whatever the old list holds.
    app.pin_tab(0, chat_tab(&app, 0, "Old"), false);
    app.conv.workspaces[0]
        .pinned
        .push("/chats/a1.jsonl".to_owned());
    app.layout_chats_changed(0);
    assert_eq!(
        chat_strip(&app, 0),
        [unpinned("Old"), unpinned("A1"), unpinned("A2")]
    );
    assert!(!app.chat_pinned(0, row(&app, 0, "Old")));
    assert!(!app.chat_pinned(0, row(&app, 0, "A1")));

    app.pin_tab(0, chat_tab(&app, 0, "A2"), true);
    assert_eq!(
        chat_strip(&app, 0),
        [pinned("A2"), unpinned("Old"), unpinned("A1")]
    );
    assert!(app.chat_pinned(0, row(&app, 0, "A2")));
    assert_eq!(
        app.conv.workspaces[0].pinned,
        ["/chats/a3.jsonl", "/chats/a1.jsonl"],
        "pinning a tab leaves the old list alone"
    );
}

/// A worktree folder on disk with some files, resolved the way open documents store paths.
struct Folder(PathBuf);

impl Folder {
    fn new(files: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "oxi-tab-pins-{}-{}",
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

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One worktree on `folder` whose chats, the first the newest, are saved in it. Nothing loaded.
fn folder_app(folder: &Folder, chats: &[&str]) -> OxiApp {
    let sessions = chats
        .iter()
        .zip(1..)
        .map(|(title, age)| {
            let file = folder.join(&format!("{title}.jsonl"));
            std::fs::write(&file, "").unwrap();
            let mut session = chat(title, title, age * HOUR);
            session.session_file = Some(file.to_string_lossy().into_owned());
            session
        })
        .collect();
    let mut app = app();
    app.conv.workspaces = vec![workspace(&folder.0.to_string_lossy(), sessions)];
    app
}

/// What a strip tab shows: a chat's title, "Terminal", or a file, scratchpad, untitled, diff or
/// commit tab's label, with a `*` when pinned.
fn label(app: &OxiApp, wi: usize, tab: &StripTab) -> String {
    let name = match tab {
        StripTab::Chat(chat) => app.conv.workspaces[wi].sessions[chat.si].title.clone(),
        StripTab::Terminal(..) => "Terminal".into(),
        other => app.file_tab_labels(std::slice::from_ref(other))[0]
            .clone()
            .expect("a file, scratchpad, untitled, diff or commit tab has a label"),
    };
    if app.tab_pinned(wi, tab.tab()) {
        format!("{name}*")
    } else {
        name
    }
}

/// The active worktree's strip, in order.
fn strip(app: &OxiApp) -> Vec<String> {
    let wi = app.conv.active_workspace;
    app.strip_tabs(wi)
        .expect("the worktree's layout is loaded")
        .iter()
        .map(|tab| label(app, wi, tab))
        .collect()
}

/// The tab of the active worktree's strip labelled `name` (without its `*`).
fn tab(app: &OxiApp, name: &str) -> TabId {
    let wi = app.conv.active_workspace;
    app.strip_tabs(wi)
        .unwrap()
        .into_iter()
        .find(|tab| label(app, wi, tab).trim_end_matches('*') == name)
        .unwrap_or_else(|| panic!("no tab {name}"))
        .tab()
}

/// One frame's worth of following the layout, with the window focused.
fn frame(app: &mut OxiApp) {
    app.follow_layout();
    app.follow_file_tabs(true);
}

/// Gives open file `name` unsaved edits.
fn edit(app: &mut OxiApp, folder: &Folder, name: &str) {
    let path = folder.join(name);
    let document = app
        .conv
        .editor
        .documents
        .iter_mut()
        .find(|d| d.path == path)
        .expect("open");
    document.content = "unsaved edits".into();
    document.dirty = true;
}

/// The chat titled `title` is answering: a prompt went out and its reply streams in.
fn start_turn(app: &mut OxiApp, title: &str) {
    let key = app.session_key(0, row(app, 0, title));
    let session = app.session_mut_by_key(key);
    session.messages_loaded = true;
    session
        .messages
        .push(crate::model::ChatMessage::user("Go", &[]));
    session
        .messages
        .push(crate::model::ChatMessage::streaming_assistant(None));
    app.run_state_mut(key).waiting_response = true;
}

/// The close question on screen, if any.
fn asked(app: &OxiApp) -> Option<Confirm> {
    match app.conv.confirm_prompt.clone()? {
        ConfirmAction::CloseTabs { confirm, .. } => Some(confirm),
        _ => None,
    }
}

/// Answers the close question with OK, as `confirm.rs` does.
fn agree(app: &mut OxiApp) {
    let confirm = asked(app).expect("a close question");
    app.conv.confirm_prompt = None;
    app.close_tabs(0, confirm.then);
    frame(app);
}

fn archived(app: &OxiApp, folder: &Folder, title: &str) -> bool {
    let file = folder.join(&format!("{title}.jsonl"));
    app.conv.workspaces[0]
        .archived
        .iter()
        .any(|f| Path::new(f) == file)
}

#[test]
fn close_others_skips_pinned_tabs_archives_the_chats_and_asks_once_then_only_about_new_items() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = folder_app(&folder, &["A1", "A2", "A3"]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_editor_file(folder.join("b.rs"));
    edit(&mut app, &folder, "a.rs");
    app.pin_tab(0, tab(&app, "A1"), true);
    start_turn(&mut app, "A2");
    frame(&mut app);
    assert_eq!(strip(&app), ["A1*", "A2", "A3", "a.rs", "b.rs"]);

    app.request_close_tabs(Command::close_others(tab(&app, "b.rs")));
    let confirm = asked(&app).expect("asks first");
    assert_eq!(
        confirm.items,
        [
            ConfirmItem::BusyChat {
                chat: ChatRef::SessionFile(folder.join("A2.jsonl")),
                busy: Busy::Working,
            },
            ConfirmItem::UnsavedDocument(DocRef::Path(folder.join("a.rs"))),
        ],
        "one question for the busy chat and the unsaved file"
    );
    assert_eq!(confirm.archives.len(), 2, "A2 and A3 move to History");
    assert!(
        app.conv.editor.prompt.is_none(),
        "not the one-file question"
    );
    assert_eq!(strip(&app), ["A1*", "A2", "A3", "a.rs", "b.rs"]);

    // While the question is open, A3 starts working too: OK asks about it alone.
    start_turn(&mut app, "A3");
    agree(&mut app);
    let confirm = asked(&app).expect("asks again");
    assert_eq!(
        confirm.items,
        [ConfirmItem::BusyChat {
            chat: ChatRef::SessionFile(folder.join("A3.jsonl")),
            busy: Busy::Working,
        }]
    );
    assert_eq!(strip(&app), ["A1*", "A2", "A3", "a.rs", "b.rs"]);

    agree(&mut app);
    assert!(asked(&app).is_none());
    assert_eq!(strip(&app), ["A1*", "b.rs"]);
    assert!(archived(&app, &folder, "A2") && archived(&app, &folder, "A3"));
    assert!(!archived(&app, &folder, "A1"));
    let open: Vec<&Path> = app
        .conv
        .editor
        .documents
        .iter()
        .map(|d| d.path.as_path())
        .collect();
    assert_eq!(open, [folder.join("b.rs")], "a.rs's edits were dropped");
    assert_eq!(
        app.conv.editor.active_document().map(|d| d.path.clone()),
        Some(folder.join("b.rs")),
        "the tab Close Others was run on is in front"
    );
}

#[test]
fn close_to_the_right_with_one_unsaved_file_asks_once_for_everything_it_closes() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = folder_app(&folder, &["A1", "A2", "A3"]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    edit(&mut app, &folder, "a.rs");
    app.pin_tab(0, tab(&app, "A3"), true);
    frame(&mut app);
    assert_eq!(strip(&app), ["A3*", "A1", "A2", "a.rs"]);

    app.request_close_tabs(Command::close_to_right(tab(&app, "A1")));
    let confirm = asked(&app).expect("asks first");
    assert_eq!(
        confirm.items,
        [ConfirmItem::UnsavedDocument(DocRef::Path(
            folder.join("a.rs")
        ))]
    );
    assert!(
        app.conv.editor.prompt.is_none(),
        "Save / Don't Save would close a.rs alone"
    );

    agree(&mut app);
    assert_eq!(strip(&app), ["A3*", "A1"]);
    assert!(archived(&app, &folder, "A2"));
    assert!(app.conv.editor.documents.is_empty());
    assert_eq!(
        std::fs::read_to_string(folder.join("a.rs")).unwrap(),
        "a.rs on disk",
        "nothing was saved"
    );
}

#[test]
fn cmd_w_middle_click_and_close_leave_a_pinned_tab_alone() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = folder_app(&folder, &["A1", "A2"]);
    app.restore_layouts();
    app.pin_tab(0, tab(&app, "A1"), true);
    app.select_session_in_workspace(0, row(&app, 0, "A1"));
    frame(&mut app);

    // ⌘W with the pinned chat in front.
    app.close_current_chat_tab();
    frame(&mut app);
    assert_eq!(strip(&app), ["A1*", "A2"]);
    assert!(!archived(&app, &folder, "A1"));
    assert!(asked(&app).is_none());

    // ⌘W with a pinned file in front, even with unsaved edits.
    app.open_editor_file(folder.join("a.rs"));
    edit(&mut app, &folder, "a.rs");
    app.pin_tab(0, tab(&app, "a.rs"), true);
    frame(&mut app);
    assert_eq!(strip(&app), ["A1*", "a.rs*", "A2"]);
    app.close_active_editor_tab();
    frame(&mut app);
    assert_eq!(strip(&app), ["A1*", "a.rs*", "A2"]);
    assert!(app.conv.editor.prompt.is_none() && asked(&app).is_none());
    assert!(
        app.conv
            .editor
            .active_document()
            .is_some_and(|d| d.is_dirty())
    );

    // ✕, a middle click and the menu's Close all go through the same close.
    app.request_close_tab(tab(&app, "A1"));
    frame(&mut app);
    assert_eq!(strip(&app), ["A1*", "a.rs*", "A2"]);
}

#[test]
fn pins_survive_a_restart() {
    let folder = Folder::new(&["a.rs"]);
    let layout_json = folder.join("layout.json");
    let started = || {
        let mut app = folder_app(&folder, &["A1", "A2"]);
        app.layouts = crate::app::layouts::Layouts::load_from(layout_json.clone());
        app.restore_layouts();
        frame(&mut app);
        app
    };

    let mut first = started();
    first.open_editor_file(folder.join("a.rs"));
    first.pin_tab(0, tab(&first, "a.rs"), true);
    first.pin_tab(0, tab(&first, "A2"), true);
    assert_eq!(strip(&first), ["a.rs*", "A2*", "A1"]);
    first.flush_layout_json();

    let second = started();
    assert_eq!(strip(&second), ["a.rs*", "A2*", "A1"]);
    assert!(second.chat_pinned(0, row(&second, 0, "A2")));
}

/// Seam 3: `draw` alone in a window, each frame following the layout first as the app does,
/// its fonts installed before it first draws.
fn harness(
    app: OxiApp,
    size: egui::Vec2,
    draw: fn(&mut OxiApp, &mut egui::Ui),
) -> egui_kittest::Harness<'static, OxiApp> {
    let mut harness = egui_kittest::Harness::builder()
        .with_size(size)
        .build_ui_state(
            move |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    frame(app);
                    draw(app, ui);
                }
            },
            app,
        );
    harness.run_steps(4);
    harness
}

fn strip_harness(app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
    harness(app, egui::vec2(900.0, 200.0), |app, ui| {
        app.render_focused_tab_strip(ui)
    })
}

/// Picks `item` from the menu of the tab labelled `tab`.
fn menu(harness: &mut egui_kittest::Harness<'static, OxiApp>, tab: &str, item: &str) {
    harness.get_by_label(tab).click_secondary();
    harness.run_steps(3);
    harness.get_by_label(item).click();
    harness.run_steps(3);
}

#[test]
fn a_pinned_tab_shows_a_pin_in_place_of_its_close_button_and_its_menu_pins_and_closes_in_bulk() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = folder_app(&folder, &["A1", "A2", "A3"]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.select_session_in_workspace(0, row(&app, 0, "A2"));
    let mut harness = strip_harness(app);
    assert_eq!(strip(harness.state()), ["A1", "A2", "A3", "a.rs"]);

    menu(&mut harness, "A3", "Pin");
    assert_eq!(strip(harness.state()), ["A3*", "A1", "A2", "a.rs"]);
    assert!(harness.query_by_label("Close A3").is_none(), "no ✕");
    harness.get_by_label("Unpin A3");

    // A middle click closes other tabs, not a pinned one.
    harness
        .get_by_label("A3")
        .click_button(egui::PointerButton::Middle);
    harness.run_steps(3);
    assert_eq!(strip(harness.state()), ["A3*", "A1", "A2", "a.rs"]);
    harness
        .get_by_label("A1")
        .click_button(egui::PointerButton::Middle);
    harness.run_steps(3);
    assert_eq!(strip(harness.state()), ["A3*", "A2", "a.rs"]);

    menu(&mut harness, "a.rs", "Pin");
    assert_eq!(strip(harness.state()), ["A3*", "a.rs*", "A2"]);
    harness.get_by_label("Unpin a.rs");

    menu(&mut harness, "A3", "Close to the Right");
    assert_eq!(strip(harness.state()), ["A3*", "a.rs*"], "pinned tabs stay");
    menu(&mut harness, "a.rs", "Close Others");
    assert_eq!(strip(harness.state()), ["A3*", "a.rs*"]);
    assert!(archived(harness.state(), &folder, "A1") && archived(harness.state(), &folder, "A2"));

    harness.get_by_label("Unpin A3").click();
    harness.run_steps(3);
    assert_eq!(strip(harness.state()), ["a.rs*", "A3"]);
    menu(&mut harness, "a.rs", "Unpin");
    assert_eq!(strip(harness.state()), ["a.rs", "A3"]);
    menu(&mut harness, "a.rs", "Close Others");
    assert_eq!(strip(harness.state()), ["a.rs"]);
}

#[test]
fn dragging_a_tab_reorders_it_among_the_pinned_or_the_other_tabs() {
    let folder = Folder::new(&[]);
    let mut app = folder_app(&folder, &["A1", "A2", "A3", "A4"]);
    app.restore_layouts();
    app.pin_tab(0, tab(&app, "A1"), true);
    app.pin_tab(0, tab(&app, "A2"), true);
    let mut harness = strip_harness(app);
    assert_eq!(strip(harness.state()), ["A1*", "A2*", "A3", "A4"]);

    let mut drag = |from: &str, onto: &str, side: f32| {
        let from = harness.get_by_label(from).rect().center();
        let onto = harness.get_by_label(onto).rect();
        let onto = onto.center() + egui::vec2(side * onto.width() / 4.0, 0.0);
        harness.hover_at(from);
        harness.run_steps(1);
        harness.drag_at(from);
        harness.run_steps(1);
        harness.hover_at(onto);
        harness.run_steps(2);
        harness.drop_at(onto);
        harness.run_steps(3);
        strip(harness.state())
    };
    assert_eq!(
        drag("A4", "A3", -1.0),
        ["A1*", "A2*", "A4", "A3"],
        "before A3"
    );
    assert_eq!(
        drag("A1", "A2", 1.0),
        ["A2*", "A1*", "A4", "A3"],
        "after A2"
    );
    assert_eq!(
        drag("A3", "A2", -1.0),
        ["A2*", "A1*", "A4", "A3"],
        "a tab stays out of the pinned tabs"
    );
}

#[test]
fn a_tab_dropped_after_the_last_tab_goes_last_among_its_own_section() {
    let folder = Folder::new(&[]);
    let mut app = folder_app(&folder, &["A1", "A2", "A3", "A4"]);
    app.restore_layouts();
    app.pin_tab(0, tab(&app, "A1"), true);
    app.pin_tab(0, tab(&app, "A2"), true);
    let mut harness = strip_harness(app);
    let mut drop_at_end = |from: &str| {
        let from = harness.get_by_label(from).rect().center();
        let end = egui::pos2(600.0, from.y);
        harness.hover_at(from);
        harness.run_steps(1);
        harness.drag_at(from);
        harness.run_steps(1);
        harness.hover_at(end);
        harness.run_steps(2);
        harness.drop_at(end);
        harness.run_steps(3);
        strip(harness.state())
    };
    assert_eq!(drop_at_end("A3"), ["A1*", "A2*", "A4", "A3"]);
    assert_eq!(
        drop_at_end("A1"),
        ["A2*", "A1*", "A4", "A3"],
        "a pinned tab goes last among the pinned"
    );
}

#[test]
fn a_pinned_chats_sidebar_row_shows_a_pin_in_place_of_its_close_button() {
    let mut app = app();
    app.restore_layouts();
    let mut harness = harness(app, egui::vec2(320.0, 600.0), |app, ui| {
        app.render_sidebar(ui)
    });
    let hover = |harness: &mut egui_kittest::Harness<'static, OxiApp>, title: &str| {
        let row = harness.query_all_by_label(title).next().unwrap().rect();
        harness.hover_at(row.left_center() + egui::vec2(20.0, 0.0));
        harness.run_steps(3);
    };
    let count = |harness: &egui_kittest::Harness<'static, OxiApp>, label: &str| {
        harness.query_all_by_label(label).count()
    };

    // Old was pinned before tabs: its row shows the pin, hovered or not, and never ✕.
    hover(&mut harness, "A1");
    assert_eq!(count(&harness, "Close chat"), 1, "A1's");
    assert_eq!(count(&harness, "Unpin chat"), 1, "Old's");
    hover(&mut harness, "Old");
    assert_eq!(count(&harness, "Close chat"), 0);
    assert_eq!(count(&harness, "Unpin chat"), 1);

    // The pin unpins.
    harness.get_by_label("Unpin chat").click();
    harness.run_steps(3);
    let old = row(harness.state(), 0, "Old");
    assert!(!harness.state().chat_pinned(0, old));
    hover(&mut harness, "Old");
    assert_eq!(count(&harness, "Close chat"), 1);
    assert_eq!(count(&harness, "Unpin chat"), 0);

    // Pinned from its row's menu; archiving it waits until it is unpinned.
    hover(&mut harness, "A1");
    harness
        .query_all_by_label("A1")
        .next()
        .unwrap()
        .click_secondary();
    harness.run_steps(3);
    harness.get_by_label("Pin chat").click();
    harness.run_steps(3);
    let a1 = row(harness.state(), 0, "A1");
    assert!(harness.state().chat_pinned(0, a1));
    hover(&mut harness, "A1");
    assert_eq!(count(&harness, "Close chat"), 0);
    assert_eq!(count(&harness, "Unpin chat"), 1);
    harness
        .query_all_by_label("A1")
        .next()
        .unwrap()
        .click_secondary();
    harness.run_steps(3);
    assert!(
        harness
            .get_by_label("Archive chat")
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn the_bulk_close_question_names_the_busy_chats_and_unsaved_files() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = folder_app(&folder, &["A1", "A2", "A3"]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_editor_file(folder.join("b.rs"));
    edit(&mut app, &folder, "a.rs");
    start_turn(&mut app, "A2");
    frame(&mut app);
    app.request_close_tabs(Command::close_to_right(tab(&app, "A1")));
    assert!(asked(&app).is_some());

    let prompt = harness(app, egui::vec2(800.0, 600.0), |app, ui| {
        app.render_confirm_prompt(ui.ctx())
    });
    prompt.get_by_label("Close 2 chats?");
    prompt.get_by_label_contains("Closing stops what is still running and drops unsaved changes");
    prompt.get_by_label_contains("\u{201c}A2\u{201d} is working");
    prompt.get_by_label_contains("a.rs has unsaved changes");
    prompt.get_by_label_contains("Closed chats move to History");

    // Files alone: the same question, about tabs.
    let mut app = folder_app(&folder, &["A1"]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_editor_file(folder.join("b.rs"));
    edit(&mut app, &folder, "a.rs");
    edit(&mut app, &folder, "b.rs");
    frame(&mut app);
    app.request_close_tabs(Command::close_others(tab(&app, "A1")));
    let prompt = harness(app, egui::vec2(800.0, 600.0), |app, ui| {
        app.render_confirm_prompt(ui.ctx())
    });
    prompt.get_by_label("Close tabs?");
    prompt.get_by_label_contains("Closing drops unsaved changes");
    prompt.get_by_label_contains("b.rs has unsaved changes");
    assert!(
        prompt
            .query_by_label_contains("Closed chats move to History")
            .is_none()
    );
}

#[test]
fn close_all_tabs_closes_the_unpinned_files_and_leaves_pinned_tabs_and_chats() {
    let folder = Folder::new(&["a.rs", "b.rs", "p.rs"]);
    let mut app = folder_app(&folder, &["A1"]);
    app.restore_layouts();
    for name in ["a.rs", "b.rs", "p.rs"] {
        app.open_editor_file(folder.join(name));
    }
    app.pin_tab(0, tab(&app, "p.rs"), true);
    edit(&mut app, &folder, "p.rs");
    edit(&mut app, &folder, "a.rs");
    frame(&mut app);
    assert_eq!(strip(&app), ["p.rs*", "A1", "a.rs", "b.rs"]);

    app.request_close_all_editor_tabs();
    assert!(
        matches!(
            app.conv.editor.prompt,
            Some(crate::app::state::EditorPrompt::CloseAll)
        ),
        "a.rs asks Save all / Don't save / Cancel"
    );
    let mut prompt = harness(app, egui::vec2(800.0, 600.0), |app, ui| {
        app.render_editor_prompt(ui.ctx())
    });
    assert!(
        prompt
            .query_by_label(&folder.join("a.rs").display().to_string())
            .is_some()
    );
    assert!(
        prompt
            .query_by_label(&folder.join("p.rs").display().to_string())
            .is_none(),
        "a pinned file is not closing"
    );
    prompt.get_by_label("Don't save").click();
    prompt.run_steps(3);
    let app = prompt.state_mut();
    frame(app);

    assert_eq!(strip(app), ["p.rs*", "A1"]);
    assert!(asked(app).is_none() && app.conv.editor.prompt.is_none());
    let open: Vec<&Path> = app
        .conv
        .editor
        .documents
        .iter()
        .map(|d| d.path.as_path())
        .collect();
    assert_eq!(open, [folder.join("p.rs")]);
    assert!(app.conv.editor.documents[0].is_dirty(), "its edits stay");
    assert_eq!(
        std::fs::read_to_string(folder.join("a.rs")).unwrap(),
        "a.rs on disk"
    );
}

#[test]
fn close_all_tabs_asks_once_about_an_unsaved_untitled_buffer() {
    let folder = Folder::new(&[]);
    let mut app = folder_app(&folder, &["A1"]);
    app.restore_layouts();
    app.new_untitled_file();
    let untitled = app.conv.editor.active_document().unwrap();
    assert!(untitled.untitled.is_some());
    let name = untitled.path.clone();
    let document = app
        .conv
        .editor
        .documents
        .iter_mut()
        .find(|d| d.path == name)
        .unwrap();
    document.content = "a draft".into();
    document.dirty = true;
    frame(&mut app);
    assert_eq!(strip(&app), ["A1", "Untitled-1"]);

    app.request_close_all_editor_tabs();
    let mut prompt = harness(app, egui::vec2(800.0, 600.0), |app, ui| {
        app.render_editor_prompt(ui.ctx())
    });
    prompt.get_by_label("Don't save").click();
    prompt.run_steps(3);
    let app = prompt.state_mut();
    frame(app);

    assert!(asked(app).is_none(), "not asked a second time");
    assert_eq!(strip(app), ["A1"]);
    assert!(app.conv.editor.documents.is_empty());
}

#[test]
fn diff_and_commit_tabs_pin_from_their_menu_and_bulk_closes_cover_them() {
    let folder = Folder::new(&["a.rs", "b.rs"]);
    let mut app = folder_app(&folder, &["A1"]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_diff_tab("a.rs", DiffSource::WorkTree, None, true);
    app.open_commit_tab("a1b2c3d4e5f60718", false);
    app.open_diff_tab("b.rs", DiffSource::Staged, None, false);
    let mut harness = strip_harness(app);
    assert_eq!(
        strip(harness.state()),
        [
            "A1",
            "a.rs",
            "a.rs (Working Tree)",
            "Commit a1b2c3d",
            "b.rs (Staged)"
        ]
    );

    // Pinning a preview keeps it open.
    menu(&mut harness, "a.rs (Working Tree), preview", "Pin");
    harness.get_by_label("a.rs (Working Tree)");
    harness.get_by_label("Unpin a.rs (Working Tree)");
    assert!(
        harness
            .query_by_label("Close a.rs (Working Tree)")
            .is_none()
    );
    menu(&mut harness, "Commit a1b2c3d", "Pin");
    assert_eq!(
        strip(harness.state()),
        [
            "a.rs (Working Tree)*",
            "Commit a1b2c3d*",
            "A1",
            "a.rs",
            "b.rs (Staged)"
        ]
    );

    menu(&mut harness, "A1", "Close Others");
    assert_eq!(
        strip(harness.state()),
        ["a.rs (Working Tree)*", "Commit a1b2c3d*", "A1"],
        "the unpinned file and diff close, the pinned diff and commit stay"
    );

    harness.get_by_label("Unpin Commit a1b2c3d").click();
    harness.run_steps(3);
    let app = harness.state_mut();
    app.request_close_all_editor_tabs();
    frame(app);
    assert_eq!(strip(app), ["a.rs (Working Tree)*", "A1"]);
    let open: Vec<&Path> = app
        .conv
        .editor
        .documents
        .iter()
        .map(|d| d.path.as_path())
        .collect();
    assert_eq!(
        open,
        [folder.join("a.rs")],
        "the pinned diff keeps its file"
    );
}

#[test]
fn close_all_tabs_does_not_ask_about_a_file_a_pinned_diff_keeps_open() {
    let folder = Folder::new(&["a.rs"]);
    let mut app = folder_app(&folder, &["A1"]);
    app.restore_layouts();
    app.open_editor_file(folder.join("a.rs"));
    app.open_diff_tab("a.rs", DiffSource::WorkTree, None, false);
    frame(&mut app);
    app.pin_tab(0, tab(&app, "a.rs (Working Tree)"), true);
    edit(&mut app, &folder, "a.rs");
    frame(&mut app);
    assert_eq!(strip(&app), ["a.rs (Working Tree)*", "A1", "a.rs"]);

    app.request_close_all_editor_tabs();
    frame(&mut app);
    assert!(app.conv.editor.prompt.is_none() && asked(&app).is_none());
    assert_eq!(strip(&app), ["a.rs (Working Tree)*", "A1"]);
    assert_eq!(app.conv.editor.documents.len(), 1);
    assert!(app.conv.editor.documents[0].is_dirty(), "its edits stay");

    // Unpinned, the diff is the last tab showing the file: Close All asks.
    app.pin_tab(0, tab(&app, "a.rs (Working Tree)"), false);
    app.request_close_all_editor_tabs();
    assert!(matches!(
        app.conv.editor.prompt,
        Some(crate::app::state::EditorPrompt::CloseAll)
    ));
}
