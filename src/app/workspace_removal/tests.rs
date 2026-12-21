//! Removing a worktree or project, driven through the app the way the prompt's OK drives it:
//! what goes with it, what stays, what stops and what comes to the front. The prompt itself is
//! rendered once. Which side files clearing the workspace state deletes is covered in
//! `layout/persist.rs`.

use std::path::PathBuf;

use egui_kittest::kittest::Queryable;

use super::*;
use crate::app::layouts::Layouts;
use crate::app::state::{ConfirmAction, Workspace};

/// A worktree folder on disk with one saved chat, resolved the way workspace roots are. Its
/// state folder goes with it.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "oxi-removal-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        std::fs::write(root.join("chat.jsonl"), "").unwrap();
        Self(root)
    }

    fn root(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    fn chat(&self) -> PathBuf {
        self.0.join("chat.jsonl")
    }

    fn state_dir(&self) -> PathBuf {
        persist::workspace_state_dir(&crate::app_dirs::data_dir(), &self.0)
    }

    /// Keeps a side file in the worktree's state folder, as a terminal tab's scrollback is.
    fn keep_state(&self) {
        let file = self.state_dir().join("terminals").join("t9.bin");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "scrollback").unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.state_dir());
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// oxi started on one worktree per folder, the first shown, its layouts kept in `saved`.
fn launch(folders: &[&Folder], saved: &Folder) -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = folders
        .iter()
        .enumerate()
        .map(|(i, folder)| {
            let mut session = OxiApp::blank_session(format!("Chat {}", i + 1));
            session.session_file = Some(folder.chat().to_string_lossy().into_owned());
            session.messages_loaded = false;
            Workspace {
                root_path: folder.root(),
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
    app.conv.history.project = crate::app::chat_history::HistoryProject::All;
    app.flow.sessions.clear();
    app.layouts = Layouts::load_from(saved.0.join("layout.json"));
    app.restore_layouts();
    app.follow_layout();
    app
}

/// What the next start reads from `layout.json`.
fn saved_layouts(saved: &Folder) -> crate::app::layout::persist::LayoutFile {
    Layouts::load_from(saved.0.join("layout.json")).snapshot_for_test()
}

/// The root of the workspace shown.
fn shown(app: &OxiApp) -> String {
    app.conv.workspaces[app.conv.active_workspace]
        .root_path
        .clone()
}

/// Chat `si` of workspace `wi` is mid-turn: its answer so far is on screen, not saved yet.
fn mid_turn(app: &mut OxiApp, wi: usize, answer: &str) {
    let key = app.session_key(wi, 0);
    let mut reply = crate::model::ChatMessage::streaming_assistant(None);
    reply
        .blocks
        .push(crate::model::AssistantBlock::Answer(answer.to_string()));
    let session = app.session_mut_by_key(key);
    session.messages = vec![crate::model::ChatMessage::user("Fix the build", &[]), reply];
    session.messages_loaded = true;
    app.run_state_mut(key).waiting_response = true;
}

#[test]
fn removing_a_worktree_deletes_its_side_folder_and_its_saved_layout() {
    let (a, b, saved) = (Folder::new(), Folder::new(), Folder::new());
    let mut app = launch(&[&a, &b], &saved);
    app.select_workspace(1);
    app.follow_layout();
    app.select_workspace(0);
    app.follow_layout();
    a.keep_state();
    b.keep_state();
    app.flush_layout_json();
    assert!(saved_layouts(&saved).worktrees.contains_key(&b.0));

    app.remove_workspace(1);
    app.flush_layout_json();

    assert!(!b.state_dir().exists(), "its side folder is deleted");
    assert!(a.state_dir().exists(), "the other worktree keeps its own");
    let file = saved_layouts(&saved);
    assert!(!file.worktrees.contains_key(&b.0), "its layout is gone");
    assert!(!file.last_visited.contains_key(&b.0), "so is its visit");
    assert!(file.worktrees.contains_key(&a.0));
}

#[test]
fn removing_the_shown_worktree_shows_the_most_recently_visited_remaining_one() {
    let (a, b, c, saved) = (Folder::new(), Folder::new(), Folder::new(), Folder::new());
    let mut app = launch(&[&a, &b, &c], &saved);
    // c was visited after b; a is shown.
    app.layouts
        .meta
        .last_visited
        .insert(b.0.clone(), 1_765_000_100);
    app.layouts
        .meta
        .last_visited
        .insert(c.0.clone(), 1_765_000_200);

    app.remove_workspace(0);

    assert_eq!(shown(&app), c.root());
}

#[test]
fn removing_a_worktree_that_is_not_shown_keeps_the_shown_one() {
    let (a, b, c, saved) = (Folder::new(), Folder::new(), Folder::new(), Folder::new());
    let mut app = launch(&[&a, &b, &c], &saved);
    app.select_workspace(2);
    app.follow_layout();

    app.remove_workspace(1);

    assert_eq!(shown(&app), c.root());
}

#[cfg(unix)]
#[test]
fn removing_a_worktree_stops_its_running_chats_and_terminal_programs() {
    let (a, b, saved) = (Folder::new(), Folder::new(), Folder::new());
    let mut app = launch(&[&a, &b], &saved);
    mid_turn(&mut app, 1, "Looking at the failing test");
    app.select_workspace(1);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().expect("a terminal tab");
    let program = run_sleep(&mut app, 1, tab);
    app.select_workspace(0);

    assert_eq!(
        app.removal_stops(1, None),
        RemovalStops {
            chats: vec!["Chat 2".to_string()],
            terminals: 1,
        },
        "the prompt names what removing it stops"
    );
    assert!(app.removal_stops(0, None).is_empty());

    app.remove_workspace(1);

    assert_eq!(
        app.conv.workspaces.len(),
        1,
        "a running chat doesn't block it"
    );
    assert!(ended(&program), "the terminal's program was stopped");
    let transcript = std::fs::read_to_string(b.chat()).unwrap();
    assert!(
        transcript.contains("Looking at the failing test"),
        "the chat's turn was stopped and its answer so far saved: {transcript}"
    );
}

#[test]
fn a_worktree_whose_folder_vanished_keeps_its_layout_and_side_folder_until_removed_in_oxi() {
    let (a, b, saved) = (Folder::new(), Folder::new(), Folder::new());
    let mut first = launch(&[&a, &b], &saved);
    b.keep_state();
    first.flush_layout_json();
    drop(first);
    std::fs::remove_dir_all(&b.0).unwrap();

    let mut second = launch(&[&a, &b], &saved);
    second.flush_layout_json();

    assert!(
        second.layouts.store.layout(&b.0).is_some(),
        "its layout stays"
    );
    assert!(saved_layouts(&saved).worktrees.contains_key(&b.0));
    assert!(b.state_dir().exists(), "and so does its side folder");

    second.remove_workspace(1);
    second.flush_layout_json();

    assert!(!saved_layouts(&saved).worktrees.contains_key(&b.0));
    assert!(!b.state_dir().exists());
}

#[test]
fn removing_a_worktree_leaves_its_chat_files_and_history_stops_listing_its_chats() {
    let (a, b, saved) = (Folder::new(), Folder::new(), Folder::new());
    let mut app = launch(&[&a, &b], &saved);
    let listed = |app: &mut OxiApp| -> Vec<PathBuf> {
        let chats = app.history_chats();
        chats
            .iter()
            .filter_map(|chat| app.session_by_key(chat.key).session_file.as_deref())
            .map(PathBuf::from)
            .collect()
    };
    assert!(listed(&mut app).contains(&b.chat()));

    app.remove_workspace(1);

    assert_eq!(listed(&mut app), [a.chat()]);
    assert!(b.chat().exists(), "its session file stays");
}

#[test]
fn the_removal_prompt_names_the_running_chats_and_its_ok_stops_them_and_removes_the_worktree() {
    let (a, b, saved) = (Folder::new(), Folder::new(), Folder::new());
    let mut app = launch(&[&a, &b], &saved);
    b.keep_state();
    mid_turn(&mut app, 1, "Halfway there");
    app.request_confirm(ConfirmAction::DeleteWorkspace {
        wi: 1,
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
    assert!(harness.query_by_label("Removing it stops:").is_some());
    assert!(
        harness
            .query_by_label_contains("1 running chat: \u{201c}Chat 2\u{201d}")
            .is_some()
    );
    harness.get_by_label("Remove").click();
    harness.run_steps(2);

    let app = harness.state();
    assert_eq!(app.conv.workspaces.len(), 1);
    assert!(!b.state_dir().exists());
    assert!(
        std::fs::read_to_string(b.chat())
            .unwrap()
            .contains("Halfway there")
    );
}

/// Gives terminal tab `tab` of workspace `wi` a shell busy running `sleep`. Returns the program,
/// to see it end.
#[cfg(unix)]
fn run_sleep(
    app: &mut OxiApp,
    wi: usize,
    tab: crate::app::layout::TabId,
) -> crate::terminal::TerminalProcess {
    let mut sleep = portable_pty::CommandBuilder::new("sleep");
    sleep.arg("30");
    let (session, process) = crate::terminal::TerminalSession::spawn_command(
        &eframe::egui::Context::default(),
        sleep,
        1024,
    )
    .expect("sleep starts");
    let root = app.layout_root(wi);
    app.terminal_tabs.insert_for_test(&root, tab, session);
    process
}

#[cfg(unix)]
fn ended(process: &crate::terminal::TerminalProcess) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if process.exit_status().is_some() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}
