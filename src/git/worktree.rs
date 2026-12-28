//! Linked work trees for agent chats: each one gets its own branch and folder, so an agent can
//! work there while the main checkout stays untouched, and the result is merged back later.

use std::path::{Path, PathBuf};

use git2::{
    BranchType, IndexAddOption, MergeAnalysis, Repository, WorktreeAddOptions,
    build::CheckoutBuilder,
};

use super::{current_branch, err, open_repo, repo_root};

#[path = "worktree/branches.rs"]
mod branches;
#[path = "worktree/naming.rs"]
mod naming;
#[path = "worktree/record.rs"]
mod record;

pub use branches::{Start, StartBranch, fetch, start_branches};
pub(crate) use record::clean_label;
pub use record::{Record, update as update_record};

/// What the branches oxi makes for its work trees start with.
const BRANCH_PREFIX: &str = "oxi/";

/// Where oxi keeps the work trees it creates.
pub(crate) fn worktrees_dir() -> PathBuf {
    crate::app_dirs::data_dir().join("worktrees")
}

/// A linked work tree and the checkout it branches from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeInfo {
    /// The work tree's branch.
    pub branch: String,
    /// The main checkout's root.
    pub main_root: PathBuf,
    /// The branch checked out in the main checkout (what "Merge" merges into).
    pub main_branch: String,
    /// Its name and the branch oxi made for it.
    pub record: Record,
}

impl WorktreeInfo {
    /// The name to show for it wherever it is listed (see [`Record::label`]).
    pub fn label(&self) -> String {
        self.record.label(&self.branch)
    }

    /// [`Self::label`] after the project's folder, for a list without its project above it.
    pub fn label_in_project(&self) -> String {
        let repo = self
            .main_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{repo} · {}", self.label())
    }

    /// Whether oxi made its branch, so that removing the work tree deletes the branch too.
    pub fn owns_branch(&self) -> bool {
        self.record.created_branch.as_ref() == Some(&self.branch)
    }
}

/// What a new work tree starts from and is called.
#[derive(Debug, Clone, Default)]
pub struct NewWorktree {
    /// Commit its branch starts at (e.g. a [`super::handoff::snapshot`]) instead of `HEAD`.
    pub base: Option<String>,
    /// What the user called it.
    pub name: Option<String>,
    /// The title of the task it is for. Without this and a name it gets two random words, and
    /// then the title of its first chat.
    pub title: Option<String>,
    /// The branch the user picked to start from, instead of the main checkout's `HEAD`.
    pub start: Option<Start>,
}

impl NewWorktree {
    /// For a task called `title`, starting at commit `base` or `HEAD`.
    pub fn for_task(title: &str, base: Option<&str>) -> Self {
        Self {
            base: base.map(str::to_string),
            title: Some(title.to_string()),
            ..Default::default()
        }
    }
}

/// Create a work tree with a new branch `oxi/<name>` in the repository containing `cwd`, or on
/// the branch [`NewWorktree::start`] says to work on.
/// Returns the work tree folder; when `cwd` is a subfolder of the repository, the same subfolder
/// inside the new work tree.
pub fn create(cwd: &Path, new: &NewWorktree) -> Result<PathBuf, String> {
    // Work trees made at once (orchestrator workers) take turns, so each sees the others'
    // folders and branches and picks the next free name.
    static CREATING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = CREATING.lock().unwrap_or_else(|e| e.into_inner());
    let repo = open_repo(&cwd.to_string_lossy())?;
    if repo.is_worktree() {
        return Err("This folder is already a work tree; create it from the main checkout".into());
    }
    let root = repo_root(&repo)?.to_path_buf();
    let head = match (&new.base, &new.start) {
        (None, Some(start)) => branches::find(&repo, start)?
            .get()
            .peel_to_commit()
            .map_err(err)?,
        (Some(base), _) => git2::Oid::from_str(base)
            .and_then(|id| repo.find_commit(id))
            .map_err(|e| format!("Base commit {base}: {e}"))?,
        (None, None) => repo
            .head()
            .and_then(|h| h.peel_to_commit())
            .map_err(|_| "The repository has no commits yet".to_string())?,
    };
    let repo_name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    // The folder is the work tree's identity (chats and settings go by it), so it is named by
    // the time: unlike the branch, it never repeats one of a work tree that is gone.
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let (id, folder) = (1..100)
        .map(|n| {
            let name = if n == 1 {
                format!("{repo_name}-{stamp}")
            } else {
                format!("{repo_name}-{stamp}-{n}")
            };
            (worktree_id(&name), worktrees_dir().join(name))
        })
        .find(|(id, folder)| !folder.exists() && repo.find_worktree(id).is_err())
        .ok_or("Could not pick a free work tree name")?;
    let name = new.name.as_deref().and_then(clean_label);
    let title = new.title.as_deref().and_then(clean_label);
    std::fs::create_dir_all(worktrees_dir()).map_err(|e| e.to_string())?;
    let (mut branch, just_made, created_branch) = match &new.start {
        // The user's branch, also when it was made just now to track a remote one.
        Some(start) if start.work_on_it => {
            let (branch, just_made) = branches::check_out(&repo, start)?;
            (branch, just_made, None)
        }
        _ => {
            let made = naming::free_branch(&repo, name.as_deref().or(title.as_deref()))
                .ok_or("Could not pick a free branch name")?;
            let branch = repo.branch(&made, &head, false).map_err(err)?;
            (branch, true, Some(made))
        }
    };
    let mut opts = WorktreeAddOptions::new();
    opts.reference(Some(branch.get()));
    if let Err(e) = repo.worktree(&id, &folder, Some(&opts)) {
        if just_made {
            let _ = branch.delete();
        }
        return Err(err(e));
    }
    let record = Record {
        name,
        // On a branch the user picked, that is the name that says what the work is.
        follows_chat: title.is_none() && created_branch.is_some(),
        title,
        title_chat: None,
        created_branch,
        started_from: new.start.as_ref().map(|start| start.branch.clone()),
    };
    // Without it the work tree still works: it shows its branch, which removing it then keeps.
    if let Err(e) = Repository::open(&folder)
        .map_err(err)
        .and_then(|wt| record::write(wt.path(), &record))
    {
        log::warn!("Could not save the name of {}: {e}", folder.display());
    }
    let relative = cwd
        .canonicalize()
        .ok()
        .and_then(|c| {
            root.canonicalize()
                .ok()
                .and_then(|r| c.strip_prefix(r).ok().map(Path::to_path_buf))
        })
        .unwrap_or_default();
    // `join("")` would add a trailing separator, and `/a/b/` is not the workspace `/a/b`.
    let made = if relative.as_os_str().is_empty() {
        folder
    } else {
        folder.join(relative)
    };
    crate::session_store::remember_worktree(&made, cwd);
    Ok(made)
}

/// Whether the repository of project `root` remembers the work tree oxi made at `stamp`
/// (`<date>-<time>[-<n>]`), which is gone: its branch, here or on a remote, or a snapshot taken
/// as one of its chats, started at `chats` (unix seconds), began. Snapshots are kept in the
/// repository all its work trees share.
pub(crate) fn made_here(root: &Path, stamp: &str, chats: &[u64]) -> bool {
    let Ok(repo) = open_repo(&root.to_string_lossy()) else {
        return false;
    };
    let branch = format!("{BRANCH_PREFIX}{stamp}");
    if repo.find_branch(&branch, BranchType::Local).is_ok()
        || repo
            .references_glob(&format!("refs/remotes/*/{branch}"))
            .is_ok_and(|mut refs| refs.next().is_some())
    {
        return true;
    }
    super::checkpoint::taken_at(&repo)
        .iter()
        .any(|taken| chats.iter().any(|chat| taken.abs_diff(*chat) <= 2))
}

/// Git's name for the work tree in folder `name`.
fn worktree_id(name: &str) -> String {
    format!("oxi-{name}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// Details of the linked work tree containing `path`; `None` for a main checkout or no repo.
pub fn info(path: &Path) -> Option<WorktreeInfo> {
    let repo = open_repo(&path.to_string_lossy()).ok()?;
    if !repo.is_worktree() {
        return None;
    }
    let main_root = repo.commondir().parent()?.to_path_buf();
    let main = Repository::open(&main_root).ok()?;
    Some(WorktreeInfo {
        branch: current_branch(&repo),
        main_root,
        main_branch: current_branch(&main),
        record: record::read(repo.path()),
    })
}

/// What [`merge_into_main`] would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergePreview {
    /// The branch checked out in the main checkout; `HEAD` when it is on none.
    pub target: String,
    /// Commits of the work tree that the target does not have.
    pub commits: usize,
    /// The work tree has uncommitted changes, which are committed first: one more commit.
    pub uncommitted: bool,
}

impl MergePreview {
    pub fn is_empty(&self) -> bool {
        self.commits == 0 && !self.uncommitted
    }
}

/// What merging the work tree at `path` into the main checkout would bring.
pub fn merge_preview(path: &Path) -> Result<MergePreview, String> {
    let wt = open_repo(&path.to_string_lossy())?;
    if !wt.is_worktree() {
        return Err("Not a work tree".into());
    }
    let main_root = wt
        .commondir()
        .parent()
        .ok_or("Cannot find the main checkout")?;
    let main = Repository::open(main_root).map_err(err)?;
    let head_of = |repo: &Repository| {
        repo.head()
            .and_then(|h| h.peel_to_commit())
            .map(|c| c.id())
            .map_err(err)
    };
    let mut walk = wt.revwalk().map_err(err)?;
    walk.push(head_of(&wt)?).map_err(err)?;
    walk.hide(head_of(&main)?).map_err(err)?;
    let mut opts = git2::StatusOptions::new();
    opts.include_untracked(true).include_ignored(false);
    Ok(MergePreview {
        target: current_branch(&main),
        commits: walk.count(),
        uncommitted: wt
            .statuses(Some(&mut opts))
            .map_err(err)?
            .iter()
            .any(|s| s.status() != git2::Status::CURRENT),
    })
}

/// Commit everything in the work tree at `path` (if anything changed), then merge its branch
/// into the branch checked out in the main checkout. The main checkout must have no uncommitted
/// changes to tracked files. With `agreed`, what the user was shown, it refuses when that is no
/// longer what would happen. Returns a short summary for the user.
pub fn merge_into_main(
    path: &Path,
    message: &str,
    agreed: Option<&MergePreview>,
) -> Result<String, String> {
    if let Some(agreed) = agreed
        && merge_preview(path)? != *agreed
    {
        return Err(
            "the work tree or the main checkout changed since you were asked; nothing was merged"
                .into(),
        );
    }
    let wt = open_repo(&path.to_string_lossy())?;
    if !wt.is_worktree() {
        return Err("Not a work tree".into());
    }
    let committed = commit_all(&wt, message)?;
    let theirs_id = wt
        .head()
        .and_then(|h| h.peel_to_commit())
        .map_err(err)?
        .id();
    let main_root = wt
        .commondir()
        .parent()
        .ok_or("Cannot find the main checkout")?
        .to_path_buf();
    let main = Repository::open(&main_root).map_err(err)?;
    let dirty = main
        .statuses(Some(git2::StatusOptions::new().include_untracked(false)))
        .map_err(err)?
        .iter()
        .any(|s| s.status() != git2::Status::CURRENT);
    if dirty {
        return Err(format!(
            "{} has uncommitted changes; commit or stash them before merging",
            main_root.display()
        ));
    }
    let main_branch = current_branch(&main);
    // Objects are tied to the handle that loaded them; work through the main checkout's.
    let theirs = main.find_commit(theirs_id).map_err(err)?;
    let ours = main.head().and_then(|h| h.peel_to_commit()).map_err(err)?;
    let annotated = main.find_annotated_commit(theirs.id()).map_err(err)?;
    let (analysis, _) = main.merge_analysis(&[&annotated]).map_err(err)?;
    let prefix = if committed {
        "Committed the work tree's changes and merged"
    } else {
        "Merged"
    };
    if analysis.contains(MergeAnalysis::ANALYSIS_UP_TO_DATE) {
        return Ok(format!("{main_branch} already contains this work"));
    }
    let (tree, message) = if analysis.contains(MergeAnalysis::ANALYSIS_FASTFORWARD) {
        (theirs.tree().map_err(err)?, None)
    } else {
        let mut index = main.merge_commits(&ours, &theirs, None).map_err(err)?;
        if index.has_conflicts() {
            return Err(format!(
                "Merging into {main_branch} has conflicts; resolve them from a terminal (git merge {})",
                current_branch(&wt)
            ));
        }
        let tree_id = index.write_tree_to(&main).map_err(err)?;
        (
            main.find_tree(tree_id).map_err(err)?,
            Some(format!("Merge branch '{}'", current_branch(&wt))),
        )
    };
    // Update the files first (relative to the current HEAD), then move the branch.
    main.checkout_tree(tree.as_object(), Some(CheckoutBuilder::new().safe()))
        .map_err(err)?;
    let new_head = match message {
        None => theirs.id(),
        Some(message) => {
            let sig = main.signature().map_err(err)?;
            main.commit(None, &sig, &sig, &message, &tree, &[&ours, &theirs])
                .map_err(err)?
        }
    };
    main.head()
        .map_err(err)?
        .set_target(new_head, "oxi: merge work tree")
        .map_err(err)?;
    Ok(format!("{prefix} into {main_branch}"))
}

/// Stage and commit every change in `repo`'s work tree. Returns whether a commit was made.
fn commit_all(repo: &Repository, message: &str) -> Result<bool, String> {
    let mut index = repo.index().map_err(err)?;
    index
        .add_all(["*"], IndexAddOption::DEFAULT, None)
        .map_err(err)?;
    index.update_all(["*"], None).map_err(err)?;
    let tree_id = index.write_tree().map_err(err)?;
    let parent = repo.head().and_then(|h| h.peel_to_commit()).map_err(err)?;
    if parent.tree_id() == tree_id {
        return Ok(false);
    }
    index.write().map_err(err)?;
    let tree = repo.find_tree(tree_id).map_err(err)?;
    let sig = repo.signature().map_err(err)?;
    repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &[&parent])
        .map_err(err)?;
    Ok(true)
}

/// What removing a work tree would lose, so the user can see it before confirming.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemovalRisk {
    /// The work tree's branch (`HEAD` when it is detached).
    pub branch: String,
    /// oxi made the branch for this work tree, so removing it deletes the branch. Any other
    /// branch checked out there is the user's and stays, with its commits.
    pub owns_branch: bool,
    /// Tracked files with uncommitted changes, staged or not.
    pub modified: Vec<String>,
    /// Untracked files (folders as one entry); ignored files are not counted.
    pub untracked: Vec<String>,
    /// Commits on the branch that no other branch, remote branch or tag contains, newest first,
    /// as "<short id> <summary>". At most [`MAX_UNMERGED_LISTED`].
    pub unmerged: Vec<String>,
    /// More unmerged commits than are listed.
    pub more_unmerged: bool,
    /// `HEAD` is detached: its commits have no branch to keep them.
    pub detached: bool,
}

/// Unmerged commits listed by [`removal_risk`]; more are only flagged.
pub const MAX_UNMERGED_LISTED: usize = 20;

impl RemovalRisk {
    /// Deleting the folder loses uncommitted or untracked files.
    pub fn loses_files(&self) -> bool {
        !self.modified.is_empty() || !self.untracked.is_empty()
    }

    /// Deleting the branch (or a detached `HEAD`) loses commits.
    pub fn loses_commits(&self) -> bool {
        !self.unmerged.is_empty() && (self.owns_branch || self.detached)
    }

    /// Whether removing with `opts` (without `force`) would lose anything.
    pub fn blocks(&self, opts: RemoveOptions) -> bool {
        self.loses_files() || (self.loses_commits() && (!opts.keep_branch || self.detached))
    }
}

/// How [`remove`] treats a work tree with work that would be lost.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemoveOptions {
    /// Keep the branch (only the folder and git's record of it go), so its commits stay.
    pub keep_branch: bool,
    /// Remove even when uncommitted files or unmerged commits would be lost.
    pub force: bool,
}

/// What removing the work tree at `path` would lose (see [`RemovalRisk`]).
pub fn removal_risk(path: &Path) -> Result<RemovalRisk, String> {
    let wt = open_repo(&path.to_string_lossy())?;
    if !wt.is_worktree() {
        return Err("Not a work tree".into());
    }
    let mut risk = RemovalRisk {
        branch: current_branch(&wt),
        detached: wt.head_detached().unwrap_or(false),
        ..Default::default()
    };
    risk.owns_branch =
        !risk.detached && record::read(wt.path()).created_branch.as_ref() == Some(&risk.branch);
    let mut opts = git2::StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(false)
        .include_ignored(false)
        .exclude_submodules(true);
    for entry in wt.statuses(Some(&mut opts)).map_err(err)?.iter() {
        let Ok(file) = entry.path().map(str::to_owned) else {
            continue;
        };
        let status = entry.status();
        if status == git2::Status::WT_NEW {
            risk.untracked.push(file);
        } else if !status.is_ignored() && status != git2::Status::CURRENT {
            risk.modified.push(file);
        }
    }
    let Ok(head) = wt.head().and_then(|h| h.peel_to_commit()) else {
        return Ok(risk);
    };
    // Commits only this branch keeps: everything reachable from no other ref.
    let mut walk = wt.revwalk().map_err(err)?;
    walk.push(head.id()).map_err(err)?;
    let own_ref = wt
        .head()
        .ok()
        .and_then(|h| h.name().ok().map(str::to_owned));
    for reference in wt.references().map_err(err)?.flatten() {
        let Ok(name) = reference.name() else {
            continue;
        };
        let other_branch = name.starts_with("refs/heads/") && Some(name) != own_ref.as_deref();
        let keeps =
            other_branch || name.starts_with("refs/remotes/") || name.starts_with("refs/tags/");
        if keeps && let Ok(commit) = reference.peel_to_commit() {
            walk.hide(commit.id()).map_err(err)?;
        }
    }
    // The main checkout's HEAD may be detached on a commit no branch names.
    if let Some(main_root) = wt.commondir().parent()
        && let Ok(main) = Repository::open(main_root)
        && let Ok(main_head) = main.head().and_then(|h| h.peel_to_commit())
    {
        walk.hide(main_head.id()).map_err(err)?;
    }
    for (i, oid) in walk.enumerate() {
        if i == MAX_UNMERGED_LISTED {
            risk.more_unmerged = true;
            break;
        }
        let oid = oid.map_err(err)?;
        let commit = wt.find_commit(oid).map_err(err)?;
        let id = oid.to_string();
        risk.unmerged.push(format!(
            "{} {}",
            &id[..7.min(id.len())],
            commit.summary().ok().flatten().unwrap_or("").trim()
        ));
    }
    Ok(risk)
}

/// What [`remove`] did with the branch that was checked out in the work tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub branch: String,
    pub branch_deleted: bool,
}

impl Removed {
    /// How a report goes on after "removed the work tree".
    pub fn branch_note(&self) -> String {
        if self.branch_deleted {
            "and its branch".into()
        } else if self.branch == "HEAD" {
            "(it had no branch checked out)".into()
        } else {
            format!("(its branch `{}` was kept)", self.branch)
        }
    }
}

/// Delete the work tree at `path` (its folder and git's record of it) and, unless
/// `opts.keep_branch`, the branch oxi made for it. A branch oxi did not make is never deleted,
/// whatever the options: every way of removing a work tree ends here. Without `opts.force` it
/// refuses, checking again at this moment, when that would lose uncommitted files or commits no
/// other branch contains.
pub fn remove(path: &Path, opts: RemoveOptions) -> Result<Removed, String> {
    if !opts.force {
        let risk = removal_risk(path)?;
        if risk.blocks(opts) {
            return Err(if risk.loses_files() {
                format!(
                    "{} has uncommitted or untracked files ({}); the work tree was kept",
                    path.display(),
                    risk.modified.len() + risk.untracked.len()
                )
            } else {
                format!(
                    "{} has commits that are on no other branch; the work tree was kept",
                    risk.branch
                )
            });
        }
    }
    let wt = open_repo(&path.to_string_lossy())?;
    if !wt.is_worktree() {
        return Err("Not a work tree".into());
    }
    let folder = repo_root(&wt)?.to_path_buf();
    let branch = current_branch(&wt);
    let created = record::read(wt.path()).created_branch;
    let main_root = wt
        .commondir()
        .parent()
        .ok_or("Cannot find the main checkout")?
        .to_path_buf();
    drop(wt);
    let main = Repository::open(&main_root).map_err(err)?;
    let folder_canon = folder.canonicalize().unwrap_or_else(|_| folder.clone());
    let names = main.worktrees().map_err(err)?;
    for name in names.iter().flatten().flatten() {
        let Ok(worktree) = main.find_worktree(name) else {
            continue;
        };
        let same = worktree
            .path()
            .canonicalize()
            .is_ok_and(|p| p == folder_canon);
        if same {
            // Its chats stay, and belong to the project from now on. `path` can be a folder in
            // it, or another spelling of it.
            let inside = path
                .canonicalize()
                .ok()
                .and_then(|p| p.strip_prefix(&folder_canon).ok().map(Path::to_path_buf))
                .filter(|sub| !sub.as_os_str().is_empty());
            let project = inside.map_or_else(|| main_root.clone(), |sub| main_root.join(sub));
            crate::session_store::keep_chats_of(&folder, &main_root);
            crate::session_store::keep_chats_of(path, &project);
            std::fs::remove_dir_all(&folder).map_err(|e| e.to_string())?;
            worktree
                .prune(Some(
                    git2::WorktreePruneOptions::new()
                        .valid(true)
                        .working_tree(true),
                ))
                .map_err(err)?;
            break;
        }
    }
    let mut branch_deleted = false;
    if !opts.keep_branch
        && let Some(created) = created
        && let Ok(mut made) = main.find_branch(&created, BranchType::Local)
    {
        let checked_out = created == branch;
        // Another branch was checked out over it: nobody was told about commits only it has.
        if checked_out || is_contained_elsewhere(&main, &made) {
            // Git refuses when it is open in another work tree.
            match made.delete() {
                Ok(()) => branch_deleted = checked_out,
                Err(e) => log::warn!("Could not delete branch {created}: {e}"),
            }
        }
    }
    Ok(Removed {
        branch,
        branch_deleted,
    })
}

/// Whether another branch, remote branch or tag has every commit of `branch`.
fn is_contained_elsewhere(repo: &Repository, branch: &git2::Branch<'_>) -> bool {
    let Ok(tip) = branch.get().peel_to_commit() else {
        return false;
    };
    let own = branch.get().name_bytes();
    repo.references().is_ok_and(|refs| {
        refs.flatten()
            .filter(|r| r.name_bytes() != own && (r.is_branch() || r.is_remote() || r.is_tag()))
            .filter_map(|r| r.peel_to_commit().ok())
            .any(|c| {
                c.id() == tip.id() || repo.graph_descendant_of(c.id(), tip.id()).unwrap_or(false)
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempRepo(PathBuf);

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn init() -> (TempRepo, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "oxi-worktree-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let repo = Repository::init(&root).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Oxi Test").unwrap();
        config.set_str("user.email", "oxi@example.com").unwrap();
        // Windows runners default to core.autocrlf=true, which would turn the
        // merged checkout into CRLF.
        config.set_bool("core.autocrlf", false).unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        commit_all(&repo, "initial").unwrap_or_else(|_| {
            // First commit has no parent.
            let mut index = repo.index().unwrap();
            index.add_all(["*"], IndexAddOption::DEFAULT, None).unwrap();
            index.write().unwrap();
            let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
            let sig = repo.signature().unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
                .unwrap();
            true
        });
        (TempRepo(root.clone()), root)
    }

    #[test]
    fn create_merge_and_remove_a_work_tree() {
        let (_guard, root) = init();
        let folder = create(&root, &NewWorktree::default()).unwrap();
        let _cleanup = TempRepo(folder.clone());
        // The sidebar tells workspaces apart by this string: `/x/` would list `/x` twice.
        assert!(
            !folder.to_string_lossy().ends_with(std::path::is_separator),
            "{}",
            folder.display()
        );
        let info = info(&folder).unwrap();
        assert!(info.branch.starts_with("oxi/"), "{}", info.branch);
        assert_eq!(
            info.main_root.canonicalize().unwrap(),
            root.canonicalize().unwrap()
        );
        assert!(super::info(&root).is_none());

        std::fs::write(folder.join("a.txt"), "two\n").unwrap();
        std::fs::write(folder.join("b.txt"), "new\n").unwrap();
        let summary = merge_into_main(&folder, "agent work", None).unwrap();
        assert!(summary.contains("Committed"), "{summary}");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "two\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.txt")).unwrap(),
            "new\n"
        );

        assert_eq!(
            removal_risk(&folder).unwrap().unmerged,
            Vec::<String>::new()
        );
        remove(&folder, RemoveOptions::default()).unwrap();
        assert!(!folder.exists());
        let main = Repository::open(&root).unwrap();
        assert!(main.find_branch(&info.branch, BranchType::Local).is_err());
    }

    #[test]
    fn removal_lists_what_would_be_lost_and_refuses_without_force() {
        let (_guard, root) = init();
        let folder = create(&root, &NewWorktree::default()).unwrap();
        let _cleanup = TempRepo(folder.clone());
        let branch = info(&folder).unwrap().branch;
        assert_eq!(
            removal_risk(&folder).unwrap(),
            RemovalRisk {
                branch: branch.clone(),
                owns_branch: true,
                ..Default::default()
            },
            "a fresh work tree loses nothing"
        );

        std::fs::write(folder.join("a.txt"), "edited\n").unwrap();
        std::fs::write(folder.join("new.txt"), "new\n").unwrap();
        std::fs::write(folder.join(".gitignore"), "build/\n").unwrap();
        std::fs::create_dir_all(folder.join("build")).unwrap();
        std::fs::write(folder.join("build/out"), "x").unwrap();
        let risk = removal_risk(&folder).unwrap();
        assert_eq!(risk.modified, ["a.txt"]);
        let mut untracked = risk.untracked.clone();
        untracked.sort();
        assert_eq!(
            untracked,
            [".gitignore", "new.txt"],
            "ignored files are not listed"
        );
        let error = remove(&folder, RemoveOptions::default()).unwrap_err();
        assert!(error.contains("uncommitted"), "{error}");
        assert!(folder.join("new.txt").exists(), "nothing was deleted");

        // Committed on the branch only: deleting the branch would lose it.
        let wt = Repository::open(&folder).unwrap();
        commit_all(&wt, "agent work").unwrap();
        let risk = removal_risk(&folder).unwrap();
        assert!(!risk.loses_files());
        assert_eq!(risk.unmerged.len(), 1);
        assert!(
            risk.unmerged[0].ends_with(" agent work"),
            "{:?}",
            risk.unmerged
        );
        assert!(remove(&folder, RemoveOptions::default()).is_err());

        // Keeping the branch keeps the commit, so nothing is lost.
        remove(
            &folder,
            RemoveOptions {
                keep_branch: true,
                force: false,
            },
        )
        .unwrap();
        assert!(!folder.exists());
        let main = Repository::open(&root).unwrap();
        assert!(main.find_branch(&branch, BranchType::Local).is_ok());
    }

    #[test]
    fn forced_removal_deletes_a_dirty_work_tree_and_its_branch() {
        let (_guard, root) = init();
        let folder = create(&root, &NewWorktree::default()).unwrap();
        let _cleanup = TempRepo(folder.clone());
        let branch = info(&folder).unwrap().branch;
        std::fs::write(folder.join("scratch.txt"), "unsaved\n").unwrap();
        remove(
            &folder,
            RemoveOptions {
                keep_branch: false,
                force: true,
            },
        )
        .unwrap();
        assert!(!folder.exists());
        let main = Repository::open(&root).unwrap();
        assert!(main.find_branch(&branch, BranchType::Local).is_err());
    }

    #[test]
    fn merge_refuses_a_dirty_main_checkout() {
        let (_guard, root) = init();
        let folder = create(&root, &NewWorktree::default()).unwrap();
        let _cleanup = TempRepo(folder.clone());
        std::fs::write(folder.join("a.txt"), "agent\n").unwrap();
        std::fs::write(root.join("a.txt"), "local edit\n").unwrap();
        let error = merge_into_main(&folder, "agent work", None).unwrap_err();
        assert!(error.contains("uncommitted"), "{error}");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "local edit\n"
        );
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn has_branch(root: &Path, name: &str) -> bool {
        Repository::open(root)
            .unwrap()
            .find_branch(name, BranchType::Local)
            .is_ok()
    }

    fn named(name: &str) -> NewWorktree {
        NewWorktree {
            name: Some(name.into()),
            ..Default::default()
        }
    }

    const FORCE: RemoveOptions = RemoveOptions {
        keep_branch: false,
        force: true,
    };

    /// A work tree as oxi made them before it kept records.
    fn create_old(root: &Path, stamp: &str) -> TempRepo {
        let folder = worktrees_dir().join(format!("old-{}-{stamp}", rand::random::<u64>()));
        std::fs::create_dir_all(worktrees_dir()).unwrap();
        let repo = Repository::open(root).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        let branch = repo.branch(&format!("oxi/{stamp}"), &head, false).unwrap();
        let mut opts = WorktreeAddOptions::new();
        opts.reference(Some(branch.get()));
        repo.worktree(&format!("oxi-old-{stamp}"), &folder, Some(&opts))
            .unwrap();
        TempRepo(folder)
    }

    #[test]
    fn a_name_makes_the_branch_and_stays_the_label() {
        let (_guard, root) = init();
        let first = TempRepo(create(&root, &named("Fix login")).unwrap());
        let info = super::info(&first.0).unwrap();
        assert_eq!(info.branch, "oxi/fix-login");
        assert_eq!(info.label(), "Fix login");
        assert!(info.owns_branch());

        // The same name again: another branch, the same label.
        let second = TempRepo(create(&root, &named("Fix  login!")).unwrap());
        let info = super::info(&second.0).unwrap();
        assert_eq!(info.branch, "oxi/fix-login-2");
        assert_eq!(info.label(), "Fix login!");

        // A task's title, one a branch can't sit next to, and one a colleague pushed.
        git(&root, &["branch", "oxi/api/v2"]);
        git(
            &root,
            &["update-ref", "refs/remotes/origin/oxi/css", "HEAD"],
        );
        for (title, branch) in [("API", "oxi/api-2"), ("CSS", "oxi/css-2")] {
            let task = TempRepo(create(&root, &NewWorktree::for_task(title, None)).unwrap());
            let info = super::info(&task.0).unwrap();
            assert_eq!(
                (info.branch.as_str(), info.label().as_str()),
                (branch, title)
            );
            assert!(!info.record.follows_chat);
        }
    }

    #[test]
    fn no_usable_name_gives_readable_words() {
        let (_guard, root) = init();
        for (new, label) in [
            (NewWorktree::default(), None),
            (named("  "), None),
            (named("修复登录 🎉"), Some("修复登录 🎉")),
        ] {
            let tree = TempRepo(create(&root, &new).unwrap());
            let info = super::info(&tree.0).unwrap();
            let words = info.branch.strip_prefix("oxi/").unwrap();
            let parts: Vec<&str> = words.split('-').collect();
            assert!(
                parts.len() == 2
                    && parts
                        .iter()
                        .all(|p| p.bytes().all(|b| b.is_ascii_lowercase())),
                "{words}"
            );
            assert_eq!(info.label(), label.unwrap_or(words));
            assert!(info.record.follows_chat);
        }
    }

    #[test]
    fn renaming_changes_only_the_label() {
        let (_guard, root) = init();
        let tree = TempRepo(create(&root, &NewWorktree::for_task("Fix login", None)).unwrap());
        update_record(&tree.0, |r| r.name = Some("Login".into())).unwrap();
        let info = super::info(&tree.0).unwrap();
        assert_eq!(
            (info.label(), info.branch),
            ("Login".into(), "oxi/fix-login".into())
        );
        assert!(tree.0.is_dir());
        update_record(&tree.0, |r| r.name = None).unwrap();
        assert_eq!(super::info(&tree.0).unwrap().label(), "Fix login");
        assert!(
            update_record(&root, |_| ()).is_err(),
            "a main checkout has none"
        );
    }

    /// The record lives in git's own folder for the work tree: git has to leave it alone.
    #[test]
    fn git_keeps_the_record() {
        let (_guard, root) = init();
        let tree = TempRepo(create(&root, &named("Fix login")).unwrap());
        let label = |path: &Path| super::info(path).unwrap().label();
        git(&root, &["worktree", "prune", "--expire", "now"]);
        git(&root, &["gc", "--prune=now", "--quiet"]);
        git(&root, &["worktree", "repair"]);
        git(&root, &["worktree", "lock", &tree.0.to_string_lossy()]);
        git(&root, &["worktree", "unlock", &tree.0.to_string_lossy()]);
        assert_eq!(label(&tree.0), "Fix login");

        let moved = TempRepo(tree.0.with_extension("moved"));
        let (from, to) = (tree.0.to_string_lossy(), moved.0.to_string_lossy());
        git(&root, &["worktree", "move", &from, &to]);
        assert_eq!(label(&moved.0), "Fix login");

        // Moved behind git's back, then repaired.
        let again = TempRepo(tree.0.with_extension("again"));
        std::fs::rename(&moved.0, &again.0).unwrap();
        git(&root, &["worktree", "repair", &again.0.to_string_lossy()]);
        assert_eq!(label(&again.0), "Fix login");
        git(&root, &["worktree", "prune", "--expire", "now"]);
        assert_eq!(label(&again.0), "Fix login");

        // And it goes with the work tree.
        let record = Repository::open(&again.0).unwrap().path().to_path_buf();
        assert!(record.join("oxi.json").is_file());
        git(&root, &["worktree", "remove", &again.0.to_string_lossy()]);
        assert!(!record.exists());
    }

    #[test]
    fn a_users_branch_checked_out_in_the_work_tree_is_never_deleted() {
        for force in [false, true] {
            let (_guard, root) = init();
            let tree = TempRepo(create(&root, &named("Work")).unwrap());
            // An agent goes on on the user's own branch, which has commits nothing else has.
            git(&root, &["branch", "feature"]);
            git(
                &root,
                &["update-ref", "refs/remotes/origin/feature", "HEAD"],
            );
            git(&root, &["config", "branch.feature.remote", "origin"]);
            git(
                &root,
                &["config", "branch.feature.merge", "refs/heads/feature"],
            );
            git(&tree.0, &["checkout", "-q", "feature"]);
            std::fs::write(tree.0.join("a.txt"), "mine\n").unwrap();
            commit_all(&Repository::open(&tree.0).unwrap(), "mine").unwrap();
            assert!(!super::info(&tree.0).unwrap().owns_branch());

            let risk = removal_risk(&tree.0).unwrap();
            assert!(!risk.owns_branch);
            assert_eq!(risk.unmerged.len(), 1);
            assert!(!risk.loses_commits(), "its branch stays, and so do they");
            let removed = remove(
                &tree.0,
                RemoveOptions {
                    keep_branch: false,
                    force,
                },
            )
            .unwrap();
            assert_eq!(removed.branch, "feature");
            assert!(!removed.branch_deleted);
            assert!(!tree.0.exists() && has_branch(&root, "feature"));
            assert!(
                !has_branch(&root, "oxi/work"),
                "oxi's own, with nothing on it"
            );
        }
    }

    #[test]
    fn oxis_branch_left_behind_with_commits_is_kept() {
        let (_guard, root) = init();
        let tree = TempRepo(create(&root, &named("Work")).unwrap());
        std::fs::write(tree.0.join("a.txt"), "work\n").unwrap();
        commit_all(&Repository::open(&tree.0).unwrap(), "work").unwrap();
        git(&tree.0, &["checkout", "-q", "-b", "elsewhere", "HEAD~1"]);
        // The removal prompt speaks of what is checked out, so nobody agreed to lose these.
        remove(&tree.0, FORCE).unwrap();
        assert!(has_branch(&root, "oxi/work") && has_branch(&root, "elsewhere"));
    }

    #[test]
    fn a_branch_the_user_renamed_is_theirs() {
        let (_guard, root) = init();
        let tree = TempRepo(create(&root, &named("Work")).unwrap());
        git(&tree.0, &["branch", "-m", "feat/work"]);
        assert!(!remove(&tree.0, FORCE).unwrap().branch_deleted);
        assert!(has_branch(&root, "feat/work"));
    }

    #[test]
    fn work_trees_from_before_records_clean_up_only_their_timestamp_branch() {
        let (_guard, root) = init();
        let own = "oxi/20261127-001041";
        let tree = create_old(&root, "20261127-001041");
        let info = super::info(&tree.0).unwrap();
        assert_eq!(info.label(), own, "shown by its branch, as before");
        assert!(info.owns_branch() && !info.record.is_named());
        // A name keeps what is known about the branch.
        update_record(&tree.0, |r| r.name = Some("Old work".into())).unwrap();
        assert_eq!(super::info(&tree.0).unwrap().label(), "Old work");
        assert!(remove(&tree.0, FORCE).unwrap().branch_deleted);
        assert!(!has_branch(&root, own));

        // One whose agent moved to another branch, even one that looks like oxi's.
        for other in ["feature", "oxi/mine", "oxi/20250101-000000"] {
            let tree = create_old(&root, "20261127-001042-2");
            git(&tree.0, &["checkout", "-q", "-b", other]);
            assert!(!remove(&tree.0, FORCE).unwrap().branch_deleted);
            assert!(has_branch(&root, other), "{other}");
            assert!(!has_branch(&root, "oxi/20261127-001042-2"));
        }

        // An unreadable record: nothing is known, so nothing is deleted.
        let tree = create_old(&root, "20261127-001043");
        let file = Repository::open(&tree.0).unwrap().path().join("oxi.json");
        std::fs::write(file, "{ not json").unwrap();
        assert!(!remove(&tree.0, FORCE).unwrap().branch_deleted);
        assert!(has_branch(&root, "oxi/20261127-001043"));
    }

    #[test]
    fn a_failed_creation_leaves_no_branch_behind() {
        let (_guard, root) = init();
        // Git can't make its record of the work tree: a file is where its folder goes.
        std::fs::write(root.join(".git/worktrees"), "").unwrap();
        assert!(create(&root, &named("Fix login")).is_err());
        assert!(!has_branch(&root, "oxi/fix-login"));
    }

    fn from(branch: &str, remote: bool, work_on_it: bool) -> NewWorktree {
        NewWorktree {
            start: Some(Start {
                branch: branch.into(),
                remote,
                work_on_it,
            }),
            ..Default::default()
        }
    }

    /// A commit on `branch` only, made without checking it out.
    fn commit_on(root: &Path, branch: &str, file: &str) {
        let repo = Repository::open(root).unwrap();
        let name = format!("refs/heads/{branch}");
        let parent = repo
            .find_reference(&name)
            .and_then(|r| r.peel_to_commit())
            .or_else(|_| repo.head().and_then(|h| h.peel_to_commit()))
            .unwrap();
        let blob = repo.blob(file.as_bytes()).unwrap();
        let mut tree = repo.treebuilder(Some(&parent.tree().unwrap())).unwrap();
        tree.insert(file, blob, 0o100644).unwrap();
        let tree = repo.find_tree(tree.write().unwrap()).unwrap();
        let sig = repo.signature().unwrap();
        if repo.find_reference(&name).is_err() {
            repo.reference(&name, parent.id(), false, "test").unwrap();
        }
        repo.commit(Some(&name), &sig, &sig, file, &tree, &[&parent])
            .unwrap();
    }

    fn choice(root: &Path, name: &str) -> StartBranch {
        start_branches(root)
            .unwrap()
            .into_iter()
            .find(|b| b.name == name)
            .unwrap()
    }

    #[test]
    fn a_new_branch_from_a_picked_one_leaves_that_alone() {
        let (_guard, root) = init();
        commit_on(&root, "release", "release.txt");
        let tree = TempRepo(
            create(
                &root,
                &NewWorktree {
                    name: Some("Fix login".into()),
                    ..from("release", false, false)
                },
            )
            .unwrap(),
        );
        let info = super::info(&tree.0).unwrap();
        assert_eq!(info.branch, "oxi/fix-login");
        assert_eq!(info.record.started_from.as_deref(), Some("release"));
        assert!(info.owns_branch() && tree.0.join("release.txt").is_file());
        assert!(remove(&tree.0, FORCE).unwrap().branch_deleted);
        assert!(has_branch(&root, "release"));
    }

    #[test]
    fn working_on_a_picked_branch_never_deletes_it() {
        let (_guard, root) = init();
        commit_on(&root, "feature", "feature.txt");
        let tree = TempRepo(create(&root, &from("feature", false, true)).unwrap());
        let info = super::info(&tree.0).unwrap();
        assert_eq!(
            (info.branch.as_str(), info.label().as_str()),
            ("feature", "feature")
        );
        assert!(!info.owns_branch() && !info.record.follows_chat);
        assert!(!remove(&tree.0, FORCE).unwrap().branch_deleted);
        assert!(has_branch(&root, "feature"));
    }

    #[test]
    fn a_remote_branch_is_worked_on_in_a_local_one_that_tracks_it() {
        let (_guard, root) = init();
        let origin = TempRepo(root.with_extension("origin"));
        git(
            &root,
            &["init", "-q", "--bare", &origin.0.to_string_lossy()],
        );
        git(
            &root,
            &["remote", "add", "origin", &origin.0.to_string_lossy()],
        );
        commit_on(&root, "team/login", "login.txt");
        git(&root, &["push", "-q", "origin", "team/login"]);
        git(&root, &["branch", "-D", "team/login"]);
        git(
            &root,
            &["update-ref", "-d", "refs/remotes/origin/team/login"],
        );
        assert!(start_branches(&root).unwrap().iter().all(|b| !b.remote));
        fetch(&root).unwrap();
        assert_eq!(choice(&root, "origin/team/login").blocked, None);

        let tree = TempRepo(create(&root, &from("origin/team/login", true, true)).unwrap());
        let info = super::info(&tree.0).unwrap();
        assert_eq!(info.branch, "team/login");
        assert!(!info.owns_branch() && tree.0.join("login.txt").is_file());
        {
            let repo = Repository::open(&root).unwrap();
            let local = repo.find_branch("team/login", BranchType::Local).unwrap();
            let upstream = local.upstream().unwrap();
            assert_eq!(upstream.name().unwrap(), Some("origin/team/login"));
        }
        // Now there is a local one: that is the one to work on.
        let blocked = choice(&root, "origin/team/login").blocked.unwrap();
        assert!(blocked.contains("local branch team/login"), "{blocked}");
        let error = create(&root, &from("origin/team/login", true, true)).unwrap_err();
        assert_eq!(error, blocked);
        assert!(!remove(&tree.0, FORCE).unwrap().branch_deleted);
        assert!(has_branch(&root, "team/login"));

        // A new branch from it tracks nothing.
        let tree = TempRepo(create(&root, &from("origin/team/login", true, false)).unwrap());
        let made = super::info(&tree.0).unwrap().branch;
        let repo = Repository::open(&root).unwrap();
        let made = repo.find_branch(&made, BranchType::Local).unwrap();
        assert!(made.upstream().is_err());

        // Its remote is gone, but the branch git fetched is still there.
        git(&root, &["branch", "-D", "team/login"]);
        git(&root, &["update-ref", "refs/remotes/old/x", "HEAD"]);
        let blocked = choice(&root, "old/x").blocked.unwrap();
        assert!(blocked.contains("no single remote"), "{blocked}");
    }

    #[test]
    fn a_branch_open_elsewhere_only_gives_a_new_branch() {
        let (_guard, root) = init();
        let main = current_branch(&Repository::open(&root).unwrap());
        git(&root, &["branch", "feature"]);
        git(&root, &["branch", "rebasing"]);
        let tree = TempRepo(
            create(
                &root,
                &NewWorktree {
                    name: Some("Login".into()),
                    ..from("feature", false, true)
                },
            )
            .unwrap(),
        );
        let blocked = |name: &str| choice(&root, name).blocked;
        assert!(blocked(&main).unwrap().contains("the main checkout"));
        assert!(
            blocked("feature")
                .unwrap()
                .contains("the work tree “Login”")
        );
        assert_eq!(blocked("rebasing"), None);
        for branch in [main.as_str(), "feature"] {
            assert!(
                create(&root, &from(branch, false, true)).is_err(),
                "{branch}"
            );
            let other = TempRepo(create(&root, &from(branch, false, false)).unwrap());
            assert!(super::info(&other.0).unwrap().owns_branch());
        }
        // Detached for a rebase, which moves its branch at the end.
        let git_dir = Repository::open(&tree.0).unwrap().path().to_path_buf();
        git(&tree.0, &["checkout", "-q", "--detach"]);
        std::fs::create_dir(git_dir.join("rebase-merge")).unwrap();
        std::fs::write(
            git_dir.join("rebase-merge/head-name"),
            "refs/heads/rebasing\n",
        )
        .unwrap();
        assert!(blocked("rebasing").is_some());
        assert_eq!(blocked("feature"), None);
        // Gone since it was picked.
        assert!(create(&root, &from("gone", false, false)).is_err());
    }

    #[test]
    fn the_merge_preview_counts_what_the_target_lacks() {
        let (_guard, root) = init();
        let main = current_branch(&Repository::open(&root).unwrap());
        commit_on(&root, "release", "one.txt");
        commit_on(&root, "release", "two.txt");
        let tree = TempRepo(create(&root, &from("release", false, false)).unwrap());
        let preview = |commits, uncommitted| MergePreview {
            target: main.clone(),
            commits,
            uncommitted,
        };
        assert_eq!(merge_preview(&tree.0).unwrap(), preview(2, false));
        std::fs::write(tree.0.join("three.txt"), "3\n").unwrap();
        let agreed = merge_preview(&tree.0).unwrap();
        assert_eq!(agreed, preview(2, true));

        // The main checkout moves to another branch while the prompt is open.
        git(&root, &["checkout", "-q", "-b", "other"]);
        let error = merge_into_main(&tree.0, "work", Some(&agreed)).unwrap_err();
        assert!(error.contains("nothing was merged"), "{error}");
        assert_eq!(merge_preview(&tree.0).unwrap().commits, 2, "nor committed");
        git(&root, &["checkout", "-q", &main]);
        merge_into_main(&tree.0, "work", Some(&agreed)).unwrap();
        assert!(root.join("one.txt").is_file() && root.join("three.txt").is_file());
        assert!(merge_preview(&tree.0).unwrap().is_empty());
    }
}
