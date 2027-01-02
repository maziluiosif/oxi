//! Folders of their own stand in for oxi's: chats, work trees and settings.

use super::*;
use crate::model::ChatMessage;

struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Home {
    fn new() -> Self {
        // Short: a long path is cut in the name of a session folder.
        let base = std::env::temp_dir().canonicalize().unwrap();
        let home = base.join(format!("ox{:x}", rand::random::<u32>()));
        fs::create_dir_all(home.join("oxi/worktrees")).unwrap();
        fs::create_dir_all(home.join("agent")).unwrap();
        Self(home)
    }

    fn store(&self) -> Store {
        Store {
            agent_dir: self.0.join("agent"),
            worktrees: self.0.join("oxi/worktrees"),
            settings: self.0.join("settings.json"),
        }
    }

    /// A project folder oxi has in its settings.
    fn project(&self, path: &str) -> PathBuf {
        let root = self.0.join(path);
        fs::create_dir_all(&root).unwrap();
        let mut saved: serde_json::Value = fs::read(self.0.join("settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| serde_json::json!({"workspaces": []}));
        let list = saved["workspaces"].as_array_mut().unwrap();
        list.push(serde_json::json!({"root_path": root}));
        fs::write(self.0.join("settings.json"), saved.to_string()).unwrap();
        root
    }

    fn worktree(&self, name: &str) -> PathBuf {
        self.0.join("oxi/worktrees").join(name)
    }

    /// A chat saved in `folder`'s session folder, as oxi did before it noted the project.
    fn chat(&self, folder: &Path, seconds: u64) -> PathBuf {
        let dir = default_session_dir(folder, &self.0.join("agent"));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("session-{}.jsonl", seconds * 1_000_000_000));
        fs::write(&file, "{\"type\":\"session\"}\n").unwrap();
        file
    }
}

#[test]
fn chats_of_a_removed_work_tree_are_found_for_the_project_it_was_made_from() {
    let home = Home::new();
    let (shop, other) = (home.project("code/shop"), home.project("code/other"));
    let worktree = home.worktree("shop-20260102-030405");
    fs::create_dir_all(&worktree).unwrap();
    let file = home.chat(&worktree, 1);
    let store = home.store();
    assert!(store.files_of(&shop).is_empty(), "it still exists");

    fs::remove_dir_all(&worktree).unwrap();
    assert_eq!(store.files_of(&shop), std::slice::from_ref(&file));
    assert!(store.files_of(&other).is_empty());
    let gone = store.of_chat(&file).unwrap();
    assert_eq!((&gone.worktree, &gone.project), (&worktree, &shop));
    assert!(!gone.continued);
    assert!(file.is_file(), "no chat file is moved");

    // Known from now on, also when another project of that name comes along.
    home.project("clients/shop");
    assert_eq!(store.files_of(&shop), [file]);
}

#[test]
fn a_project_is_never_guessed() {
    let home = Home::new();
    let (one, two) = (home.project("a/shop"), home.project("b/shop"));
    let file = home.chat(&home.worktree("shop-20260102-030405"), 1);
    let unknown = home.chat(&home.worktree("elsewhere-20260102-030405"), 1);
    let store = home.store();
    assert!(store.of_chat(&file).is_none());
    assert!(store.of_chat(&unknown).is_none());
    assert!(store.files_of(&one).is_empty() && store.files_of(&two).is_empty());
}

#[test]
fn the_repository_tells_projects_of_one_name_apart() {
    let home = Home::new();
    let (one, two) = (home.project("a/shop"), home.project("b/shop"));
    for root in [&one, &two] {
        let repo = git2::Repository::init(root).unwrap();
        let who = git2::Signature::now("t", "t@example.com").unwrap();
        let tree = repo.treebuilder(None).unwrap().write().unwrap();
        let tree = repo.find_tree(tree).unwrap();
        let commit = repo
            .commit(Some("HEAD"), &who, &who, "one", &tree, &[])
            .unwrap();
        if root == &two {
            let commit = repo.find_commit(commit).unwrap();
            repo.branch("oxi/20260102-030405", &commit, false).unwrap();
        }
    }
    let file = home.chat(&home.worktree("shop-20260102-030405"), 1);
    assert_eq!(home.store().of_chat(&file).unwrap().project, two);
}

#[test]
fn a_chat_that_ran_in_a_subfolder_belongs_to_that_folder_of_the_project() {
    let home = Home::new();
    home.project("code/shop");
    let web = home.project("code/shop/apps/web");
    let file = home.chat(&home.worktree("shop-20260102-030405").join("apps/web"), 1);
    assert_eq!(home.store().of_chat(&file).unwrap().project, web);
}

#[test]
fn what_was_noted_wins_over_the_name_and_going_on_is_remembered() {
    let home = Home::new();
    home.project("code/shop");
    let real = home.project("code/renamed");
    let worktree = home.worktree("shop-20260102-030405");
    let store = home.store();
    store.remember(&worktree, &real).unwrap();
    let (first, second) = (home.chat(&worktree, 1), home.chat(&worktree, 2));
    assert_eq!(store.of_chat(&first).unwrap().project, real);

    store.continue_in_project(&first).unwrap();
    store.remember(&worktree, &real).unwrap();
    assert!(store.of_chat(&first).unwrap().continued);
    assert!(
        !store.of_chat(&second).unwrap().continued,
        "agreed per chat"
    );
}

#[test]
fn ordinary_projects_are_left_alone() {
    let home = Home::new();
    let shop = home.project("code/shop");
    let file = home.chat(&shop, 1);
    assert!(home.store().of_chat(&file).is_none());
    for name in ["--Users-me-code-shop--", "--x-oxi-worktrees-shop--", "x"] {
        assert_eq!(WorktreeFolder::of_session_dir(name), None, "{name}");
    }
}

#[test]
fn the_name_of_a_session_folder_is_read_back() {
    let read = |name: &str| {
        let folder = WorktreeFolder::of_session_dir(name).unwrap();
        (folder.name, folder.project, folder.stamp, folder.subfolder)
    };
    let s = str::to_string;
    assert_eq!(
        read("--Users-me-oxi-worktrees-my-shop-20260102-030405-2--"),
        (
            s("my-shop-20260102-030405-2"),
            s("my-shop"),
            s("20260102-030405-2"),
            None
        )
    );
    // Opened as `…/shop-20260102-030405/`.
    assert_eq!(
        read("--Users-me-oxi-worktrees-shop-20260102-030405---").3,
        None
    );
}

#[test]
fn the_agent_hears_once_that_the_folder_changed() {
    let gone = RemovedWorktree {
        worktree: "/w/shop-1".into(),
        project: "/code/shop".into(),
        continued: true,
    };
    let sent = gone.tell_agent("Go on".into(), &[]);
    let note = moved_note(&sent).unwrap();
    assert!(note.contains("/w/shop-1") && note.contains("/code/shop"));
    assert_eq!(
        crate::app::mentions::strip_mention_context(&sent),
        "Go on",
        "not shown as the user's words"
    );
    let sent = ChatMessage::user(&sent, &[]);
    assert_eq!(gone.tell_agent("More".into(), &[sent]), "More");
}
