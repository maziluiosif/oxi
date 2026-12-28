//! Starting a work tree from a branch the user picked: which there are, and which of them can
//! be worked on directly.

use std::collections::HashMap;
use std::path::Path;

use git2::{Branch, BranchType, Repository};

use super::super::{err, network, open_repo};
use super::record;

/// The branch a new work tree starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// `feature`, or `origin/feature` with `remote`.
    pub branch: String,
    pub remote: bool,
    /// Commit onto the branch itself (for a remote one: a local branch that tracks it) rather
    /// than onto a new branch from it.
    pub work_on_it: bool,
}

/// A branch a work tree can start from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartBranch {
    /// `feature`, or `origin/feature` with `remote`.
    pub name: String,
    pub remote: bool,
    /// Why no work tree can work on it directly, as a sentence. A new branch from it is always
    /// possible.
    pub blocked: Option<String>,
}

/// The local, then the remote branches of the repository containing `path`, those with the
/// newest commits first.
pub fn start_branches(path: &Path) -> Result<Vec<StartBranch>, String> {
    let repo = open_repo(&path.to_string_lossy())?;
    let open = open_branches(&repo);
    let mut found = Vec::new();
    for (branch, kind) in repo.branches(None).map_err(err)?.flatten() {
        let Some(name) = branch.name().ok().flatten().map(str::to_owned) else {
            continue;
        };
        // `origin/HEAD` only points at another one.
        if branch.get().kind() == Some(git2::ReferenceType::Symbolic) {
            continue;
        }
        let Ok(commit) = branch.get().peel_to_commit() else {
            continue;
        };
        let remote = kind == BranchType::Remote;
        let blocked = blocked(&repo, &open, &branch, &name, remote);
        found.push((
            (remote, std::cmp::Reverse(commit.time().seconds())),
            StartBranch {
                name,
                remote,
                blocked,
            },
        ));
    }
    found.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.name.cmp(&y.name)));
    Ok(found.into_iter().map(|(_, branch)| branch).collect())
}

/// Fetch from `origin` for the repository containing `path`.
pub fn fetch(path: &Path) -> Result<(), String> {
    network::fetch(&open_repo(&path.to_string_lossy())?)
}

fn blocked(
    repo: &Repository,
    open: &HashMap<String, String>,
    branch: &Branch<'_>,
    name: &str,
    remote: bool,
) -> Option<String> {
    if !remote {
        return open
            .get(name)
            .map(|place| format!("{name} is already open in {place}."));
    }
    let local = match local_name(repo, branch) {
        Ok(local) => local,
        Err(e) => return Some(e),
    };
    repo.find_branch(&local, BranchType::Local)
        .is_ok()
        .then(|| format!("You already have a local branch {local}: pick that one to work on it."))
}

/// What the remote branch `branch` is called locally.
fn local_name(repo: &Repository, branch: &Branch<'_>) -> Result<String, String> {
    let reference = branch.get().name().map_err(err)?;
    // Left over from a remote that was removed, or fetched by more than one.
    let remote = repo.branch_remote_name(reference).map_err(|_| {
        "It belongs to no single remote of this project, so a local branch cannot track it."
            .to_string()
    })?;
    let remote = remote.as_str().map_err(err)?;
    reference
        .strip_prefix(&format!("refs/remotes/{remote}/"))
        .map(str::to_owned)
        .ok_or_else(|| format!("{reference} is not a branch of {remote}"))
}

/// The branch to check out to work on `start` itself, and whether this just made it. Refuses one
/// that is open elsewhere: git allows a branch in one work tree at a time.
pub(super) fn check_out<'r>(
    repo: &'r Repository,
    start: &Start,
) -> Result<(Branch<'r>, bool), String> {
    let branch = find(repo, start)?;
    let problem = blocked(
        repo,
        &open_branches(repo),
        &branch,
        &start.branch,
        start.remote,
    );
    if let Some(problem) = problem {
        return Err(problem);
    }
    if !start.remote {
        return Ok((branch, false));
    }
    let tip = branch.get().peel_to_commit().map_err(err)?;
    let mut local = repo
        .branch(&local_name(repo, &branch)?, &tip, false)
        .map_err(err)?;
    if let Err(e) = local.set_upstream(Some(&start.branch)) {
        let _ = local.delete();
        return Err(err(e));
    }
    Ok((local, true))
}

pub(super) fn find<'r>(repo: &'r Repository, start: &Start) -> Result<Branch<'r>, String> {
    let kind = if start.remote {
        BranchType::Remote
    } else {
        BranchType::Local
    };
    repo.find_branch(&start.branch, kind)
        .map_err(|_| format!("There is no branch {} any more", start.branch))
}

/// The branches in use by a checkout, with what to call it. Read from git's files, so that a
/// work tree whose folder is not there right now counts, as it does for git.
fn open_branches(repo: &Repository) -> HashMap<String, String> {
    let main = repo.commondir().to_path_buf();
    let mut open = HashMap::new();
    let mut add = |git_dir: &Path, place: String| {
        // While rebasing, HEAD is detached and git moves the branch at the end.
        for file in ["HEAD", "rebase-merge/head-name", "rebase-apply/head-name"] {
            let Ok(text) = std::fs::read_to_string(git_dir.join(file)) else {
                continue;
            };
            let text = text.trim();
            let reference = text.strip_prefix("ref: ").unwrap_or(text);
            if let Some(branch) = reference.strip_prefix("refs/heads/") {
                open.insert(branch.to_string(), place.clone());
            }
        }
    };
    for entry in std::fs::read_dir(main.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let git_dir = entry.path();
        let record = record::read(&git_dir);
        let place = if record.is_named() {
            format!("the work tree “{}”", record.label(""))
        } else {
            // The file holds `<folder>/.git`.
            let folder = std::fs::read_to_string(git_dir.join("gitdir"))
                .ok()
                .and_then(|file| {
                    let folder = Path::new(file.trim()).parent()?.file_name()?;
                    Some(folder.to_string_lossy().into_owned())
                });
            match folder {
                Some(folder) => format!("the work tree {folder}"),
                None => "another work tree".to_string(),
            }
        };
        add(&git_dir, place);
    }
    add(&main, "the main checkout".into());
    open
}
