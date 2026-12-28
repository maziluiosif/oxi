//! Names, removal and merging of work trees, on real repositories in scratch folders.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use super::super::OxiApp;
use super::super::state::ConfirmAction;
use super::super::worktree_dialog::{NewDraft, WorktreeDialog};
use crate::git::worktree::{NewWorktree, RemoveOptions, Start};

pub(super) struct Project {
    pub app: OxiApp,
    pub root: PathBuf,
    folders: Vec<PathBuf>,
}

impl Drop for Project {
    fn drop(&mut self) {
        for folder in &self.folders {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false"])
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

impl Project {
    /// The app with one project open: a repository with one commit on `main`.
    pub fn new(name: &str) -> Self {
        crate::app_dirs::isolate_config_dir(name);
        crate::secrets::use_mock_store();
        let root = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), name, "d");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        for (key, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.com"),
            ("core.autocrlf", "false"),
        ] {
            git(&root, &["config", key, value]);
        }
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let mut app = OxiApp::new();
        app.conn.no_session = true;
        let ws = &mut app.conv.workspaces[0];
        ws.root_path = root.to_string_lossy().into_owned();
        ws.sessions = vec![OxiApp::blank_session("New chat")];
        ws.worktree = None;
        app.conv.workspaces.truncate(1);
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        Self {
            app,
            folders: vec![root.clone()],
            root,
        }
    }

    /// Make a work tree the way the app does; its workspace index.
    pub fn create(&mut self, new: NewWorktree) -> usize {
        let before = self.app.conv.workspaces.len();
        assert!(self.app.start_worktree_chat_at(self.root.clone(), new));
        self.finish_operation();
        assert_eq!(self.app.conv.workspaces.len(), before + 1);
        let path = PathBuf::from(&self.app.conv.workspaces[before].root_path);
        self.folders.push(path);
        before
    }

    pub fn finish_operation(&mut self) {
        let ctx = egui::Context::default();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.app.conv.worktree_ops.is_empty() {
            assert!(Instant::now() < deadline);
            self.app.drain_worktree_ops(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn path(&self, wi: usize) -> PathBuf {
        PathBuf::from(&self.app.conv.workspaces[wi].root_path)
    }

    pub fn branches(&self) -> Vec<String> {
        git(&self.root, &["branch", "--format=%(refname:short)"])
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// Give chat `si` of workspace `wi` a transcript started at `at`, and a title.
    fn title_chat(&mut self, wi: usize, si: usize, at: u32, title: &str) {
        let session = &mut self.app.conv.workspaces[wi].sessions[si];
        session.session_file = Some(format!("/chats/session-{at}.jsonl"));
        session.title = title.into();
    }

    fn saved_label(&self, wi: usize) -> String {
        crate::git::worktree::info(&self.path(wi)).unwrap().label()
    }
}

fn named(name: &str) -> NewWorktree {
    NewWorktree {
        name: Some(name.into()),
        ..Default::default()
    }
}

#[test]
fn an_unnamed_work_tree_takes_its_first_chats_title() {
    let mut p = Project::new("wt-follow");
    let wi = p.create(NewWorktree::default());
    let branch = p.app.conv.workspaces[wi]
        .worktree
        .as_ref()
        .unwrap()
        .branch
        .clone();
    let words = branch.strip_prefix("oxi/").unwrap().to_string();
    p.app.follow_chat_titles();
    assert_eq!(p.app.worktree_name(wi), words, "nothing was said yet");

    p.title_chat(wi, 0, 2, "Please fix the login redirect");
    p.app.follow_chat_titles();
    assert_eq!(p.app.worktree_name(wi), "Please fix the login redirect");
    p.title_chat(wi, 0, 2, "Fix login redirect");
    // An older transcript turning up does not take over.
    let mut other = OxiApp::blank_session("Something else");
    other.session_file = Some("/chats/session-1.jsonl".into());
    p.app.conv.workspaces[wi].sessions.push(other);
    p.app.follow_chat_titles();
    assert_eq!(p.app.worktree_name(wi), "Fix login redirect");
    assert_eq!(
        p.saved_label(wi),
        "Fix login redirect",
        "for the server too"
    );

    // Its chat deleted: the name stays.
    p.app.conv.workspaces[wi].sessions.remove(0);
    p.app.follow_chat_titles();
    assert_eq!(p.app.worktree_name(wi), "Fix login redirect");
    assert_eq!(
        p.branches(),
        ["main", branch.as_str()],
        "the branch kept the words"
    );
}

#[test]
fn a_name_the_user_gave_wins_over_the_chat() {
    let mut p = Project::new("wt-named");
    let wi = p.create(named("Login"));
    p.title_chat(wi, 0, 1, "Fix login redirect");
    p.app.follow_chat_titles();
    assert_eq!(p.app.worktree_name(wi), "Login");

    let root = p.app.conv.workspaces[wi].root_path.clone();
    p.app.rename_worktree(&root, "  Sign-in ").unwrap();
    p.app.follow_chat_titles();
    assert_eq!(p.app.worktree_name(wi), "Sign-in");
    assert_eq!(p.saved_label(wi), "Sign-in");
    // Empty: the default again.
    p.app.rename_worktree(&root, " ").unwrap();
    assert_eq!(p.app.worktree_name(wi), "Fix login redirect");
    // Saving the default as it was does not pin it.
    p.app.rename_worktree(&root, "Fix login redirect").unwrap();
    p.title_chat(wi, 0, 1, "Fix sign-in");
    p.app.follow_chat_titles();
    assert_eq!(p.app.worktree_name(wi), "Fix sign-in");
    assert_eq!(p.branches(), ["main", "oxi/login"]);

    // Everywhere it is listed.
    let project = p.app.sidebar_project_label(0);
    assert_eq!(
        p.app.place_in_project(wi, 0, project.clone()),
        format!("{project} · Fix sign-in")
    );
    assert_eq!(p.app.workspace_name(wi), "Fix sign-in");
}

#[test]
fn removing_from_the_sidebar_deletes_only_oxis_branch() {
    let mut p = Project::new("wt-sidebar-remove");
    let force = RemoveOptions {
        keep_branch: false,
        force: true,
    };
    let wait_gone = |path: &Path| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while path.exists() || crate::git::worktree::info(path).is_some() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let settle = |p: &mut Project| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !p.app.conv.chores.is_empty() {
            assert!(Instant::now() < deadline);
            p.app.drain_chores(&egui::Context::default());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let wi = p.create(named("Mine"));
    let path = p.path(wi);
    p.app.remove_worktree(wi, force);
    settle(&mut p);
    wait_gone(&path);
    assert_eq!(p.branches(), ["main"]);

    let wi = p.create(named("Theirs"));
    let path = p.path(wi);
    git(&path, &["checkout", "-q", "-b", "feature"]);
    p.app.remove_worktree(wi, force);
    settle(&mut p);
    wait_gone(&path);
    assert_eq!(p.branches(), ["feature", "main"]);
}

/// The prompt names the work tree, and the branch with what happens to it.
#[test]
fn the_removal_prompt_names_the_branch_and_says_if_it_stays() {
    let mut p = Project::new("wt-prompt");
    let wi = p.create(named("Fix login"));
    let body = |p: &mut Project| {
        p.app.request_confirm(ConfirmAction::RemoveWorktree { wi });
        let deadline = Instant::now() + Duration::from_secs(20);
        while p.app.conv.worktree_risk.as_ref().unwrap().result.is_none() {
            assert!(Instant::now() < deadline);
            p.app.poll_worktree_risk();
            std::thread::sleep(Duration::from_millis(5));
        }
        p.app.confirm_texts(&ConfirmAction::RemoveWorktree { wi }).1
    };
    assert_eq!(
        body(&mut p),
        "The work tree “Fix login” will be deleted, with its branch “oxi/fix-login”."
    );
    git(&p.path(wi), &["checkout", "-q", "-b", "feature"]);
    assert_eq!(
        body(&mut p),
        "The work tree “Fix login” will be deleted. Its branch “feature” is kept."
    );
}

fn wait_for_merge_check(p: &mut Project) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !p.app.conv.merge_check.as_mut().unwrap().poll() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn merging_work_from_a_picked_branch_asks_with_the_target_and_the_commits() {
    let mut p = Project::new("wt-merge-ask");
    git(&p.root, &["checkout", "-q", "-b", "release"]);
    for n in 0..3 {
        std::fs::write(p.root.join("release.txt"), format!("{n}\n")).unwrap();
        git(&p.root, &["add", "."]);
        git(&p.root, &["commit", "-q", "-m", "release"]);
    }
    git(&p.root, &["checkout", "-q", "main"]);
    let wi = p.create(NewWorktree {
        start: Some(Start {
            branch: "release".into(),
            remote: false,
            work_on_it: false,
        }),
        ..named("Fix login")
    });
    let action = ConfirmAction::MergeWorktree { wi };
    p.app.request_merge_worktree(wi);
    assert!(p.app.conv.worktree_ops.is_empty(), "it asks first");
    assert!(p.app.conv.merge_check.as_ref().unwrap().agreed().is_none());
    wait_for_merge_check(&mut p);
    let (title, body, ..) = p.app.confirm_texts(&action);
    assert_eq!(title, "Merge into “main”?");
    assert_eq!(
        body,
        "“Fix login” started from “release”. Merging it brings 3 commits into “main”."
    );
    std::fs::write(p.path(wi).join("new.txt"), "new\n").unwrap();
    p.app.request_merge_worktree(wi);
    wait_for_merge_check(&mut p);
    let body = p.app.confirm_texts(&action).1;
    assert!(
        body.contains("3 commits and its uncommitted changes, as 1 more, into “main”"),
        "{body}"
    );
    let agreed = p.app.conv.merge_check.as_ref().unwrap().agreed().cloned();
    p.app.merge_worktree(wi, agreed);
    p.finish_operation();
    assert!(p.root.join("release.txt").is_file() && p.root.join("new.txt").is_file());

    p.app.request_merge_worktree(wi);
    wait_for_merge_check(&mut p);
    assert_eq!(p.app.confirm_texts(&action).0, "Nothing to merge");
    assert!(p.app.conv.merge_check.as_ref().unwrap().agreed().is_none());
}

#[test]
fn merging_ordinary_work_does_not_ask() {
    let mut p = Project::new("wt-merge-plain");
    let wi = p.create(named("Fix login"));
    std::fs::write(p.path(wi).join("new.txt"), "new\n").unwrap();
    p.app.request_merge_worktree(wi);
    assert!(p.app.conv.confirm_prompt.is_none());
    p.finish_operation();
    assert!(p.root.join("new.txt").is_file());
}

#[test]
fn the_dialog_offers_work_on_a_branch_only_when_it_is_free() {
    let mut p = Project::new("wt-dialog");
    git(&p.root, &["branch", "feature"]);
    p.app.open_new_worktree_dialog(0);
    let Some(WorktreeDialog::New(mut draft)) = p.app.conv.worktree_dialog.take() else {
        panic!("no dialog");
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while draft.is_listing() {
        assert!(Instant::now() < deadline);
        draft.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    let index = |draft: &NewDraft, name: &str| {
        let found = draft.branches.iter().position(|b| b.name == name);
        found.unwrap()
    };
    draft.pick(index(&draft, "main"));
    draft.work_on_it(true);
    assert!(
        !draft.start.as_ref().unwrap().work_on_it,
        "the project has it open"
    );
    draft.pick(index(&draft, "feature"));
    assert!(!draft.start.as_ref().unwrap().work_on_it, "until chosen");
    draft.work_on_it(true);
    let start = draft.start.clone().unwrap();
    assert!(start.work_on_it);
    let wi = p.create(NewWorktree {
        start: Some(start),
        ..Default::default()
    });
    assert_eq!(p.app.worktree_name(wi), "feature");
    assert_eq!(p.branches(), ["feature", "main"]);
}
