//! A project with a chat of its own and one whose work tree is gone, on disk where oxi keeps
//! them, driven the way the app is.

use std::path::{Path, PathBuf};

use egui_kittest::kittest::Queryable as _;

use crate::app::state::ConfirmAction;
use crate::app::{OxiApp, SessionKey};
use crate::model::ChatMessage;
use crate::session_store;

struct Project {
    root: String,
    worktree: PathBuf,
    own: String,
    task: String,
}

impl Drop for Project {
    fn drop(&mut self) {
        for file in [&self.own, &self.task] {
            let _ = std::fs::remove_dir_all(Path::new(file).parent().unwrap());
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.worktree);
    }
}

fn save(root: &str, title: &str) -> String {
    let mut session = OxiApp::blank_session(title);
    let mut answer = ChatMessage::streaming_assistant(None);
    answer.append_answer("Done.");
    session.messages = vec![ChatMessage::user(title, &[]), answer];
    session_store::save_session_messages(root, &mut session).unwrap();
    session.session_file.unwrap()
}

impl Project {
    /// The work tree's folder still exists.
    fn new() -> Self {
        crate::secrets::use_mock_store();
        let name = format!("rw{:x}", rand::random::<u32>());
        let root = crate::app_dirs::test_root().join(&name);
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap().to_string_lossy().into_owned();
        let worktree =
            crate::git::worktree::worktrees_dir().join(format!("{name}-20260102-030405"));
        std::fs::create_dir_all(&worktree).unwrap();
        session_store::remember_worktree(&worktree, Path::new(&root));
        Self {
            own: save(&root, "Own chat"),
            task: save(&worktree.to_string_lossy(), "Task chat"),
            root,
            worktree,
        }
    }

    fn removed() -> Self {
        let project = Self::new();
        std::fs::remove_dir(&project.worktree).unwrap();
        project
    }

    fn app(&self) -> OxiApp {
        let mut app = OxiApp::new();
        app.conv.workspaces = vec![crate::app::chat_tabs::tests::workspace(
            &self.root,
            session_store::load_workspace_sessions(&self.root),
        )];
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        app.conv.settings.last_active_session_file = None;
        app.conv.sidebar.open = false;
        app.conv.right_sidebar.open = false;
        app.flow.sessions.clear();
        app.layout_chats_changed(0);
        app
    }

    fn worktree(&self) -> String {
        self.worktree.to_string_lossy().into_owned()
    }
}

fn row(app: &OxiApp, file: &str) -> Option<SessionKey> {
    app.key_for_file(file)
}

fn listed(app: &OxiApp, file: &str) -> usize {
    let sessions = app.conv.workspaces.iter().flat_map(|ws| &ws.sessions);
    sessions
        .filter(|s| s.session_file.as_deref() == Some(file))
        .count()
}

#[test]
fn a_chat_whose_work_tree_is_gone_is_in_the_projects_history_without_a_tab() {
    let project = Project::removed();
    let mut app = project.app();
    assert_eq!(listed(&app, &project.task), 1);
    let archived = &app.conv.workspaces[0].archived;
    assert!(archived.contains(&project.task));
    assert!(!archived.contains(&project.own), "a chat of its own is not");
    app.conv.history = Default::default();
    let shown = app.history_chats();
    let key = row(&app, &project.task).unwrap();
    assert!(shown.iter().any(|chat| chat.key == key), "History lists it");
}

#[test]
fn it_opens_from_a_link_to_the_folder_that_is_gone() {
    let project = Project::removed();
    let mut app = project.app();
    app.open_chat_in(&project.task, Some(&project.worktree()));
    assert_eq!(app.active_workspace().root_path, project.root);
    assert_eq!(
        app.active_session().session_file.as_deref(),
        Some(&*project.task)
    );
    assert_eq!(app.active_session().messages.len(), 2, "it can be read");
    // It keeps its tab when the list changes.
    app.layout_chats_changed(0);
    assert!(!app.conv.workspaces[0].archived.contains(&project.task));

    // Also when its project is not in the sidebar, or listed before the chat was its own.
    let mut app = project.app();
    let si = row(&app, &project.task).unwrap().session_idx;
    app.conv.workspaces[0].sessions.remove(si);
    app.open_chat_in(&project.task, None);
    assert_eq!(
        app.active_session().session_file.as_deref(),
        Some(&*project.task)
    );
}

#[test]
fn a_message_there_is_sent_only_after_agreeing_to_the_projects_folder() {
    let project = Project::removed();
    let mut app = project.app();
    app.open_chat_in(&project.task, Some(&project.worktree()));
    let key = app.active_session_key();
    app.composer_mut(key).input = "And the tests".into();
    app.send_message_for(key, false);
    assert_eq!(app.composer(key).input, "And the tests", "the draft stays");
    assert_eq!(
        app.session_by_key(key).messages.len(),
        2,
        "nothing was sent"
    );
    let asked = app.conv.confirm_prompt.take().unwrap();
    assert!(matches!(asked, ConfirmAction::ContinueInProject { .. }));
    let (_, text, _, _) = app.continue_in_project_texts(0);
    let folder = Path::new(&project.root).file_name().unwrap();
    assert!(text.contains(&*folder.to_string_lossy()), "{text}");

    // Other ways to send don't go around it, and take nothing out of the chat.
    app.retry_last_prompt();
    assert_eq!(app.session_by_key(key).messages.len(), 2);
    assert!(
        !session_store::removed_worktree_of(&project.task)
            .unwrap()
            .continued
    );

    app.agree_to_project_folder(key);
    assert!(!app.needs_folder_consent(key));
    let mut again = project.app();
    let key = row(&again, &project.task).unwrap();
    again.settle_removed_worktree_chats(0);
    assert!(!again.needs_folder_consent(key), "asked once per chat");
}

#[test]
fn chats_move_to_the_project_when_their_work_tree_goes() {
    let project = Project::new();
    let mut app = project.app();
    assert_eq!(listed(&app, &project.task), 0);
    let mut worktree = crate::app::chat_tabs::tests::workspace(
        &project.worktree(),
        session_store::load_workspace_sessions(&project.worktree()),
    );
    worktree.worktree = Some(crate::git::worktree::WorktreeInfo {
        main_root: PathBuf::from(&project.root),
        ..Default::default()
    });
    app.conv.workspaces.push(worktree);
    app.layout_chats_changed(1);
    app.select_session_in_workspace(1, 0);
    let front = app.active_session().session_file.clone();
    assert_eq!(front.as_deref(), Some(&*project.task));

    std::fs::remove_dir(&project.worktree).unwrap();
    let worktrees = crate::git::worktree::worktrees_dir();
    app.drop_vanished_worktrees(&worktrees);
    assert_eq!(app.conv.workspaces.len(), 1);
    assert_eq!(listed(&app, &project.task), 1);
    assert_eq!(app.active_session().session_file, front, "still in front");
}

#[test]
fn a_chat_is_listed_once_while_its_work_tree_stays_for_unsaved_work() {
    let project = Project::removed();
    let sessions = |root: &str| session_store::load_workspace_sessions(root);
    let mut workspaces = vec![
        crate::app::chat_tabs::tests::workspace(&project.root, sessions(&project.root)),
        crate::app::chat_tabs::tests::workspace(&project.worktree(), sessions(&project.worktree())),
    ];
    super::list_chats_once(&mut workspaces);
    let has = |wi: usize| {
        let mut files = workspaces[wi].sessions.iter().map(|s| &s.session_file);
        files.any(|file| file.as_deref() == Some(&*project.task))
    };
    assert!(!has(0) && has(1));
}

#[test]
fn the_chat_says_where_it_would_go_on() {
    let project = Project::removed();
    let mut app = project.app();
    app.open_chat_in(&project.task, None);
    let key = app.active_session_key();
    let mut harness = crate::app::add_to_chat::tests::window(app);
    harness.get_by_label_contains("This chat's work tree was removed");
    harness.get_by_label("Continue in project").click();
    harness.run_steps(3);
    assert!(!harness.state().needs_folder_consent(key));
    assert!(harness.query_by_label("Continue in project").is_none());
}
