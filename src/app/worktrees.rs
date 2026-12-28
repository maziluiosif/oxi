//! Chats in git work trees: "New chat in a work tree" makes a branch + folder and opens it as a
//! workspace, so the agent works away from the main checkout; "Merge" brings the result back.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui;

use super::OxiApp;
use super::state::Workspace;
use crate::git::worktree::{MergePreview, NewWorktree};

/// The check behind a confirmation that would delete a work tree: what would be lost
/// (see [`crate::git::worktree::removal_risk`]) and how the user chose to handle it.
pub(crate) struct WorktreeRiskCheck {
    /// Root of the work tree workspace being checked.
    pub root: String,
    /// `None` while the check runs.
    pub result: Option<Result<crate::git::worktree::RemovalRisk, String>>,
    rx: Option<Receiver<Result<crate::git::worktree::RemovalRisk, String>>>,
    /// Keep the branch, and so its commits; the default when it has commits no other branch has.
    pub keep_branch: bool,
    /// Remove even though the listed work is lost. Only ever set by the user.
    pub force: bool,
}

impl WorktreeRiskCheck {
    pub(crate) fn options(&self) -> crate::git::worktree::RemoveOptions {
        crate::git::worktree::RemoveOptions {
            keep_branch: self.keep_branch,
            force: self.force,
        }
    }

    /// Whether removing now is allowed: the check found nothing that would be lost with these
    /// options, or the user chose to delete it anyway.
    pub(crate) fn allows_removal(&self) -> bool {
        match &self.result {
            None => false,
            Some(Ok(risk)) => self.force || !risk.blocks(self.options()),
            Some(Err(_)) => self.force,
        }
    }
}

/// The check behind the merge prompt: what the merge would bring.
pub(crate) struct MergeCheck {
    /// `None` while it runs.
    pub result: Option<Result<MergePreview, String>>,
    rx: Receiver<Result<MergePreview, String>>,
}

impl MergeCheck {
    /// Pick up the result; whether it is there.
    pub(crate) fn poll(&mut self) -> bool {
        if self.result.is_none() {
            self.result = match self.rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err("the check stopped unexpectedly".into()))
                }
            };
        }
        self.result.is_some()
    }

    /// What the user agrees to by confirming; `None` when there is nothing to merge.
    pub(crate) fn agreed(&self) -> Option<&MergePreview> {
        self.result
            .as_ref()?
            .as_ref()
            .ok()
            .filter(|preview| !preview.is_empty())
    }
}

/// Result of a background work tree operation, applied on the UI thread.
pub(crate) enum WorktreeResult {
    Created(Result<PathBuf, String>),
    Merged(Result<String, String>),
}

impl OxiApp {
    /// "New work tree chat": a work tree off the active project's main checkout, then a chat in
    /// it, which becomes the active worktree. Splits stay within one worktree.
    pub(crate) fn new_worktree_chat(&mut self) {
        let workspace = self.active_workspace();
        let root = match &workspace.worktree {
            Some(info) => info.main_root.clone(),
            None => PathBuf::from(&workspace.root_path),
        };
        self.start_worktree_chat_at(root, NewWorktree::default());
    }

    /// Create a work tree off workspace `wi`'s repository in the background, then open a chat
    /// in it.
    pub(crate) fn start_worktree_chat(&mut self, wi: usize) {
        self.conv.workspaces[wi].sidebar_folded = false;
        let root = PathBuf::from(&self.conv.workspaces[wi].root_path);
        if self.start_worktree_chat_at(root, NewWorktree::default()) {
            self.sync_workspaces_to_settings();
        }
    }

    /// Create a work tree off the repository at `root`; false when another operation runs.
    pub(crate) fn start_worktree_chat_at(&mut self, root: PathBuf, new: NewWorktree) -> bool {
        if !self.conv.worktree_ops.is_empty() {
            self.notify_composer("A work tree operation is already in progress…");
            return false;
        }
        self.spawn_worktree_op(move || {
            WorktreeResult::Created(crate::git::worktree::create(&root, &new))
        });
        self.notify_composer("Creating a work tree…");
        true
    }

    /// Merge work tree `wi`, asking first when the user started it from a branch they picked:
    /// that branch can hold commits the main checkout should not get.
    pub(crate) fn request_merge_worktree(&mut self, wi: usize) {
        let asks = self.conv.workspaces[wi]
            .worktree
            .as_ref()
            .is_some_and(|info| info.record.started_from.is_some());
        if asks {
            self.request_confirm(super::state::ConfirmAction::MergeWorktree { wi });
        } else {
            self.merge_worktree(wi, None);
        }
    }

    /// Find out, in the background, what merging work tree `wi` would bring.
    pub(crate) fn start_merge_check(&self, wi: usize) -> Option<MergeCheck> {
        let path = PathBuf::from(&self.conv.workspaces.get(wi)?.root_path);
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.conv.git_ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::git::worktree::merge_preview(&path));
            ctx.request_repaint();
        });
        Some(MergeCheck { result: None, rx })
    }

    /// Commit the work tree's changes and merge its branch into the main checkout, if that is
    /// still what the user `agreed` to.
    pub(crate) fn merge_worktree(&mut self, wi: usize, agreed: Option<MergePreview>) {
        let root = PathBuf::from(&self.conv.workspaces[wi].root_path);
        let title = self.conv.workspaces[wi]
            .sessions
            .get(self.conv.workspaces[wi].active)
            .map(|s| s.title.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Agent work".to_string());
        self.spawn_worktree_op(move || {
            WorktreeResult::Merged(crate::git::worktree::merge_into_main(
                &root,
                &title,
                agreed.as_ref(),
            ))
        });
    }

    /// Find out, in the background, what removing work tree workspace `wi` would lose.
    pub(crate) fn start_worktree_risk_check(&mut self, wi: usize) {
        let Some(workspace) = self.conv.workspaces.get(wi) else {
            return;
        };
        if workspace.worktree.is_none() {
            self.conv.worktree_risk = None;
            return;
        }
        let root = workspace.root_path.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.conv.git_ctx.clone();
        let path = PathBuf::from(&root);
        std::thread::spawn(move || {
            let _ = tx.send(crate::git::worktree::removal_risk(&path));
            ctx.request_repaint();
        });
        self.conv.worktree_risk = Some(WorktreeRiskCheck {
            root,
            result: None,
            rx: Some(rx),
            keep_branch: false,
            force: false,
        });
    }

    /// Pick up a finished removal check.
    pub(crate) fn poll_worktree_risk(&mut self) {
        let Some(check) = self.conv.worktree_risk.as_mut() else {
            return;
        };
        let Some(rx) = check.rx.as_ref() else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("The check stopped unexpectedly".to_string())
            }
        };
        if let Ok(risk) = &result {
            check.keep_branch = risk.loses_commits() && !risk.detached;
        }
        check.result = Some(result);
        check.rx = None;
    }

    /// Delete work tree workspace `wi` (folder and, unless `opts.keep_branch`, its branch) and
    /// drop it from the sidebar. The removal itself checks again for work that would be lost.
    pub(crate) fn remove_worktree(&mut self, wi: usize, opts: crate::git::worktree::RemoveOptions) {
        let Some(workspace) = self.conv.workspaces.get(wi) else {
            return;
        };
        let launch_dir = std::env::current_dir()
            .ok()
            .and_then(|dir| std::fs::canonicalize(dir).ok());
        if launch_dir.is_some_and(|dir| dir.starts_with(&workspace.root_path)) {
            self.notify_composer("oxi was opened in this work tree; remove it from another window");
            return;
        }
        let root = PathBuf::from(&workspace.root_path);
        // Its running chats and terminal programs stop first: the prompt named them.
        self.stop_workspace(wi);
        for si in 0..self.conv.workspaces[wi].sessions.len() {
            let key = self.session_key(wi, si);
            let acp_key = self.acp_session_key(key);
            self.acp.close(&acp_key);
        }
        self.drop_workspace(wi);
        self.conv.sidebar.removing_worktrees.push(root.clone());
        // Deleting the folder can take seconds (build output, node_modules).
        self.spawn_chore("Could not remove the work tree", move || {
            crate::git::worktree::remove(&root, opts).map(drop)
        });
    }

    fn spawn_worktree_op(&mut self, op: impl FnOnce() -> WorktreeResult + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.conv.git_ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(op());
            ctx.request_repaint();
        });
        self.conv.worktree_ops.push(rx);
    }

    pub(crate) fn drain_worktree_ops(&mut self, ctx: &egui::Context) {
        if self.conv.worktree_ops.is_empty() {
            return;
        }
        let mut done = Vec::new();
        let ops: Vec<Receiver<WorktreeResult>> = std::mem::take(&mut self.conv.worktree_ops);
        for rx in ops {
            match rx.try_recv() {
                Ok(result) => done.push(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => self.conv.worktree_ops.push(rx),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
        }
        for result in done {
            match result {
                WorktreeResult::Created(Ok(path)) => self.open_worktree_workspace(path),
                WorktreeResult::Created(Err(e)) => {
                    self.notify_composer(format!("Could not create a work tree: {e}"));
                }
                WorktreeResult::Merged(Ok(summary)) => {
                    self.request(crate::git::GitOp::Refresh);
                    self.conv.explorer.cache.invalidate();
                    self.notify_composer(summary);
                }
                WorktreeResult::Merged(Err(e)) => {
                    self.notify_composer(format!("Merge failed: {e}"));
                }
            }
            ctx.request_repaint();
        }
    }

    fn open_worktree_workspace(&mut self, path: PathBuf) {
        let path = path.to_string_lossy().into_owned();
        // A newly created checkout starts with exactly one fresh chat.
        let sessions = vec![Self::blank_session("New chat")];
        let worktree = crate::git::worktree::info(std::path::Path::new(&path));
        if let Some(info) = &worktree {
            for ws in &mut self.conv.workspaces {
                if ws.worktree.is_none()
                    && std::path::Path::new(&ws.root_path).starts_with(&info.main_root)
                {
                    ws.sidebar_folded = false;
                }
            }
        }
        self.conv.workspaces.push(Workspace {
            root_path: path,
            sessions,
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: Some(crate::settings::unix_now()),
            worktree,
        });
        let wi = self.conv.workspaces.len() - 1;
        self.current_composer_mut().notice = None;
        self.new_worktree_layout(wi);
        self.select_workspace(wi);
        self.sync_workspaces_to_settings();
        let root = self.conv.workspaces[wi].root_path.clone();
        self.start_worktree_setup(&root);
        if self.conv.active_workspace == wi {
            self.reveal_chat_view();
            self.conv.composers.focus_next_frame = true;
        }
    }
}

impl OxiApp {
    /// The name of work tree workspace `wi`, wherever it is listed: the one the user gave it,
    /// its task's or chat's title, or its branch. "Checkout" for a checkout with no branch.
    pub(crate) fn worktree_name(&self, wi: usize) -> String {
        match &self.conv.workspaces[wi].worktree {
            Some(info) if info.record.is_named() => info.label(),
            _ => self.sidebar_branch_label(wi),
        }
    }

    /// The name of workspace `wi`: a work tree's own, else the project's folder.
    pub(crate) fn workspace_name(&self, wi: usize) -> String {
        if self.conv.workspaces[wi].worktree.is_some() {
            self.worktree_name(wi)
        } else {
            crate::theme::workspace_sidebar_label(&self.conv.workspaces[wi].root_path)
        }
    }

    /// Where a chat of workspace `wi` lives: `project` (the name of its project `top`), and the
    /// work tree's name.
    pub(crate) fn place_in_project(&self, wi: usize, top: usize, project: String) -> String {
        if top != wi && self.conv.workspaces[wi].worktree.is_some() {
            format!("{project} · {}", self.worktree_name(wi))
        } else {
            project
        }
    }

    /// Name each work tree made without a name after its first chat, once that has a title, and
    /// again when the title changes. Saved with the work tree, for the server and other windows.
    /// Called each frame; it writes only when a title changed.
    pub(crate) fn follow_chat_titles(&mut self) {
        for ws in &mut self.conv.workspaces {
            let Some(info) = ws.worktree.as_mut().filter(|i| i.record.follows_chat) else {
                continue;
            };
            let Some((file, title)) = naming_chat(&ws.sessions, &info.record) else {
                continue;
            };
            if info.record.title.as_ref() == Some(&title) {
                continue;
            }
            info.record.title = Some(title.clone());
            info.record.title_chat = Some(file.clone());
            let saved = crate::git::worktree::update_record(Path::new(&ws.root_path), |record| {
                record.title = Some(title);
                record.title_chat = Some(file);
            });
            if let Err(e) = saved {
                log::warn!("Could not save the name of {}: {e}", ws.root_path);
            }
        }
    }

    /// Call work tree `root` `name`; an empty one goes back to its default.
    pub(crate) fn rename_worktree(&mut self, root: &str, name: &str) -> Result<(), String> {
        let Some(ws) = self
            .conv
            .workspaces
            .iter_mut()
            .find(|ws| ws.root_path == root)
        else {
            return Err("It is no longer in the sidebar".into());
        };
        let Some(info) = ws.worktree.as_mut() else {
            return Err("Not a work tree".into());
        };
        // Saved as it was: it keeps following the default.
        let name = crate::git::worktree::clean_label(name)
            .filter(|name| *name != default_worktree_name(info));
        info.record = crate::git::worktree::update_record(Path::new(root), |record| {
            record.name = name;
        })?;
        Ok(())
    }
}

/// What work tree `info` is called unless the user names it.
pub(crate) fn default_worktree_name(info: &crate::git::worktree::WorktreeInfo) -> String {
    let unnamed = crate::git::worktree::Record {
        name: None,
        ..info.record.clone()
    };
    unnamed.label(&info.branch)
}

/// The chat a work tree is named after, as its transcript and title: the one it was named after
/// before, else its first one with a title.
fn naming_chat(
    sessions: &[crate::model::Session],
    record: &crate::git::worktree::Record,
) -> Option<(String, String)> {
    let titled = |s: &crate::model::Session| {
        let title = crate::git::worktree::clean_label(&s.title)?;
        (title != UNTITLED_CHAT).then_some((s.session_file.clone()?, title))
    };
    if let Some(chat) = &record.title_chat {
        // Deleted: the work is still what it was about.
        let session = sessions
            .iter()
            .find(|s| s.session_file.as_ref() == Some(chat))?;
        return titled(session);
    }
    sessions
        .iter()
        // A worker's chat is about its part of the work.
        .filter(|s| s.config.as_ref().is_none_or(|c| c.lead.is_none()))
        .filter_map(titled)
        // Transcripts are named by the time they were started.
        .min_by(|a, b| a.0.cmp(&b.0))
}

/// The title of a chat nothing was sent in yet.
const UNTITLED_CHAT: &str = "New chat";

/// How often the sidebar looks for work trees whose folder was removed.
const VANISHED_WORKTREE_CHECK_EVERY: Duration = Duration::from_secs(2);

/// Whether `ws` is a work tree on this computer whose folder is gone: removed with
/// `git worktree remove`, deleted by hand, or cleaned up after a worker or the assistant
/// merged it. A project's own checkout never counts (a missing project folder keeps its row
/// and says so in the composer, see `missing_workspace_folder`), nor does a remote one, nor one
/// on a drive that is not there right now: the folder it was in is gone too, or can't be read.
fn is_vanished_worktree(ws: &Workspace, worktrees_dir: &Path) -> bool {
    if ws.root_path.is_empty() || crate::remote::is_remote(&ws.root_path) {
        return false;
    }
    let root = Path::new(&ws.root_path);
    (ws.worktree.is_some() || root.starts_with(worktrees_dir))
        && matches!(root.try_exists(), Ok(false))
        && if root.starts_with(worktrees_dir) {
            // The workspace can be a subfolder of its work tree, so its parent went with it.
            worktrees_dir.is_dir()
        } else {
            root.parent().is_some_and(Path::is_dir)
        }
}

impl OxiApp {
    /// Every couple of seconds, drop the work trees whose folder is gone from the sidebar
    /// (see [`Self::drop_vanished_worktrees`]). Called each frame.
    pub(crate) fn prune_vanished_worktrees(&mut self) {
        if self
            .conv
            .sidebar
            .vanished_check
            .is_some_and(|at| at.elapsed() < VANISHED_WORKTREE_CHECK_EVERY)
        {
            return;
        }
        self.conv.sidebar.vanished_check = Some(Instant::now());
        let worktrees_dir = crate::app_dirs::data_dir().join("worktrees");
        self.drop_vanished_worktrees(&worktrees_dir);
    }

    /// Remove every work tree whose folder is gone from the sidebar (and so from the saved
    /// workspace list). Its chats stay on disk. One that can't go yet, because a chat in it is
    /// still running, is hidden from the sidebar and removed on a later check. One holding
    /// unsaved work stays listed until the user removes it: dropping it deletes its drafts.
    pub(crate) fn drop_vanished_worktrees(&mut self, worktrees_dir: &Path) {
        let mut hidden = HashSet::new();
        // Last first: removing a workspace shifts the indices after it.
        for wi in (0..self.conv.workspaces.len()).rev() {
            if !is_vanished_worktree(&self.conv.workspaces[wi], worktrees_dir) {
                continue;
            }
            if self.has_unsaved_work(wi) {
                continue;
            }
            let root = self.conv.workspaces[wi].root_path.clone();
            self.drop_removed_worktree(wi);
            if self
                .conv
                .workspaces
                .get(wi)
                .is_some_and(|w| w.root_path == root)
            {
                hidden.insert(root);
            }
        }
        self.conv.sidebar.vanished_worktrees = hidden;
        let removing = std::mem::take(&mut self.conv.sidebar.removing_worktrees);
        let (there, gone): (Vec<_>, Vec<_>) = removing.into_iter().partition(|root| root.exists());
        self.conv.sidebar.removing_worktrees = there;
        for root in gone {
            if let Some(project) = crate::session_store::project_of_removed(&root) {
                self.list_chats_again(&project);
            }
        }
    }

    /// Whether dropping workspace `wi` would lose something the user wrote or runs: a file with
    /// unsaved changes, an unsent message, or a program in a terminal tab.
    pub(super) fn has_unsaved_work(&self, wi: usize) -> bool {
        !self.unsaved_files_in_workspace(wi).is_empty()
            || self.removal_stops(wi, None).terminals > 0
            || self.conv.workspaces[wi]
                .sessions
                .iter()
                .any(|session| self.composer_of(session).has_draft())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod vanished_tests {
    use std::path::{Path, PathBuf};

    use super::super::state::{SessionKey, Workspace};
    use super::OxiApp;

    /// A scratch folder of this test: `main` (the project), `worktrees/kept` (a work tree still
    /// on disk) and `worktrees/gone` (one that was made, then removed).
    struct Dirs {
        base: PathBuf,
    }

    impl Dirs {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir().join(format!("oxi-{name}-{}", rand::random::<u64>()));
            for dir in ["main", "worktrees/kept", "worktrees/gone"] {
                std::fs::create_dir_all(base.join(dir)).unwrap();
            }
            std::fs::remove_dir_all(base.join("worktrees/gone")).unwrap();
            Self { base }
        }
        fn path(&self, rel: &str) -> String {
            self.base.join(rel).to_string_lossy().into_owned()
        }
        fn worktrees(&self) -> PathBuf {
            self.base.join("worktrees")
        }
    }

    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn workspace(root: &str, main_root: Option<&str>, chats: &[&str]) -> Workspace {
        Workspace {
            root_path: root.into(),
            sessions: chats
                .iter()
                .map(|title| {
                    let mut s = OxiApp::blank_session(*title);
                    s.session_file = Some(format!("{root}/{title}.jsonl"));
                    s
                })
                .collect(),
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: Some(1),
            worktree: main_root.map(|main| crate::git::worktree::WorktreeInfo {
                branch: "oxi/task".into(),
                main_root: PathBuf::from(main),
                main_branch: "main".into(),
                ..Default::default()
            }),
        }
    }

    /// The project at 0 with chats, a work tree still on disk at 1 and one whose folder is
    /// gone at 2, both with saved chats.
    fn app(dirs: &Dirs) -> OxiApp {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let main = dirs.path("main");
        app.conv.workspaces = vec![
            workspace(&main, None, &["Main 1", "Main 2"]),
            workspace(&dirs.path("worktrees/kept"), Some(&main), &["Kept"]),
            workspace(
                &dirs.path("worktrees/gone"),
                Some(&main),
                &["Gone 1", "Gone 2"],
            ),
        ];
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        app.conv.settings.pinned_projects.clear();
        app.flow.sessions.clear();
        app
    }

    fn roots(app: &OxiApp, indices: &[usize]) -> Vec<String> {
        indices
            .iter()
            .map(|&wi| app.conv.workspaces[wi].root_path.clone())
            .collect()
    }

    #[test]
    fn a_work_tree_removed_from_disk_leaves_the_sidebar_and_the_rest_stay() {
        let dirs = Dirs::new("vanished-worktree");
        let mut app = app(&dirs);
        assert_eq!(
            app.sidebar_worktrees(0).len(),
            2,
            "both listed before the check"
        );

        app.drop_vanished_worktrees(&dirs.worktrees());

        let gone = dirs.path("worktrees/gone");
        assert!(app.conv.workspaces.iter().all(|w| w.root_path != gone));
        assert!(app.conv.sidebar.vanished_worktrees.is_empty());
        assert!(
            app.conv
                .settings
                .workspaces
                .iter()
                .all(|e| e.root_path != gone),
            "nor is it saved to come back on restart"
        );
        assert_eq!(roots(&app, &app.sidebar_projects()), [dirs.path("main")]);
        assert_eq!(
            roots(&app, &app.sidebar_worktrees(0)),
            [dirs.path("worktrees/kept")],
            "the work tree still on disk stays listed"
        );
        let titles = |wi: usize| -> Vec<String> {
            app.conv.workspaces[wi]
                .sessions
                .iter()
                .map(|s| s.title.clone())
                .collect()
        };
        assert_eq!(
            titles(0),
            ["Main 1", "Main 2"],
            "the project's chats are untouched"
        );
        assert_eq!(titles(1), ["Kept"]);
    }

    #[test]
    fn a_vanished_work_tree_with_a_running_chat_is_hidden_until_it_can_go() {
        let dirs = Dirs::new("vanished-worktree-running");
        let mut app = app(&dirs);
        let running = SessionKey {
            workspace_idx: 2,
            session_idx: 1,
        };
        app.run_state_mut(running).waiting_response = true;

        app.drop_vanished_worktrees(&dirs.worktrees());
        let gone = dirs.path("worktrees/gone");
        assert_eq!(
            app.conv.workspaces[2].root_path, gone,
            "kept while its chat runs"
        );
        assert_eq!(
            roots(&app, &app.sidebar_worktrees(0)),
            [dirs.path("worktrees/kept")],
            "but not listed"
        );
        assert_eq!(roots(&app, &app.sidebar_projects()), [dirs.path("main")]);

        app.run_state_mut(running).waiting_response = false;
        app.drop_vanished_worktrees(&dirs.worktrees());
        assert!(app.conv.workspaces.iter().all(|w| w.root_path != gone));
        assert!(app.conv.sidebar.vanished_worktrees.is_empty());
    }

    #[test]
    fn a_vanished_work_tree_with_an_unsent_message_stays_until_the_user_removes_it() {
        let dirs = Dirs::new("vanished-worktree-draft");
        let mut app = app(&dirs);
        let gone = dirs.path("worktrees/gone");
        app.composer_mut(app.session_key(2, 0)).input = "not sent yet".into();

        app.drop_vanished_worktrees(&dirs.worktrees());
        assert_eq!(app.conv.workspaces[2].root_path, gone);
        assert!(
            roots(&app, &app.sidebar_worktrees(0)).contains(&gone),
            "listed, so the user can get at the draft"
        );

        app.composer_mut(app.session_key(2, 0)).input.clear();
        app.drop_vanished_worktrees(&dirs.worktrees());
        assert!(app.conv.workspaces.iter().all(|w| w.root_path != gone));
    }

    #[test]
    fn only_work_trees_count_as_vanished() {
        let dirs = Dirs::new("vanished-worktree-kinds");
        let worktrees = dirs.worktrees();
        let gone = dirs.path("worktrees/gone");
        // A project folder that is gone keeps its row (the composer says it's missing).
        let missing_project = dirs.path("missing-project");
        assert!(!super::is_vanished_worktree(
            &workspace(&missing_project, None, &["Chat"]),
            &worktrees
        ));
        assert!(!super::is_vanished_worktree(
            &workspace(&dirs.path("main"), None, &["Chat"]),
            &worktrees
        ));
        assert!(!super::is_vanished_worktree(
            &workspace(&dirs.path("worktrees/kept"), Some("/x"), &["Chat"]),
            &worktrees
        ));
        assert!(super::is_vanished_worktree(
            &workspace(&gone, Some("/x"), &[]),
            &worktrees
        ));
        // Opened after its folder was gone, so git couldn't say it's a work tree.
        assert!(super::is_vanished_worktree(
            &workspace(&gone, None, &[]),
            &worktrees
        ));
        // A project in a subfolder of its repository: the folder it was in went with it.
        assert!(super::is_vanished_worktree(
            &workspace(&dirs.path("worktrees/gone/sub/dir"), Some("/x"), &[]),
            &worktrees
        ));
        // Its drive is not mounted.
        assert!(!super::is_vanished_worktree(
            &workspace(&dirs.path("no-volume/tree"), Some("/x"), &[]),
            &worktrees
        ));
        // A remote one lives on another machine.
        assert!(!super::is_vanished_worktree(
            &workspace("ssh://host/no/such/tree", Some("/x"), &[]),
            Path::new("/no/such")
        ));
    }

    #[test]
    fn a_restart_does_not_bring_back_a_removed_work_tree() {
        let dirs = Dirs::new("vanished-worktree-restart");
        let entry = |root: String| crate::settings::WorkspaceEntry {
            root_path: root,
            folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: Some(1),
        };
        let mut settings = crate::settings::AppSettings {
            workspaces: vec![
                entry(dirs.path("main")),
                entry(dirs.path("worktrees/kept")),
                entry(dirs.path("worktrees/gone")),
            ],
            ..Default::default()
        };
        settings.normalize();
        let saved: Vec<&str> = settings
            .workspaces
            .iter()
            .map(|e| e.root_path.as_str())
            .collect();
        assert_eq!(saved, [dirs.path("main"), dirs.path("worktrees/kept")]);
    }
}
