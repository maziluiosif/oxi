//! Removing a project from oxi, shared by the sidebar, the server (`workspaces.remove`, used by
//! phones and other computers) and the assistant's `remove_project` tool.
//!
//! Removing always means unregistering: the project leaves the sidebar and the server's project
//! list ([`unregister`]). Its chats stay where oxi keeps them, so adding the folder again brings
//! them back ([`forget_removed`]). Deleting the folder too is a separate, explicit choice: it is
//! moved to the Trash ([`move_to_trash`], never deleted outright), and only when
//! [`check_disk_removal`] finds nothing that exists only there.

use std::path::{Path, PathBuf};

use crate::session_store::normalize_root;
use crate::settings::AppSettings;

/// Files or commits listed in a blocker before "and N more".
const LISTED: usize = 5;

/// What moving a project folder to the Trash would lose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiskCheck {
    /// The folder is the top of a git repository (not a linked work tree).
    pub git: bool,
    /// The folder is not under git: nothing else keeps a copy of its files. Moving it to the
    /// Trash is still allowed when the user confirms it themselves.
    pub unversioned: bool,
    /// Why the folder must not go: uncommitted changes, unpushed commits, stashes, work trees,
    /// a protected or missing folder.
    pub blockers: Vec<String>,
}

impl DiskCheck {
    pub fn allows_trash(&self) -> bool {
        self.blockers.is_empty()
    }

    /// The blockers as one sentence for an error message.
    pub fn reason(&self) -> String {
        self.blockers.join("; ")
    }

    /// What a server answered to `workspaces.removal_check`.
    pub fn from_json(value: &serde_json::Value) -> Self {
        Self {
            git: value["git"].as_bool().unwrap_or(false),
            unversioned: value["unversioned"].as_bool().unwrap_or(false),
            blockers: value["blockers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| b.as_str().map(str::to_owned))
                .collect(),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "git": self.git,
            "unversioned": self.unversioned,
            "blockers": self.blockers,
        })
    }
}

/// Folders that must survive a project's removal.
struct Protected {
    /// oxi's own folders: never deleted, nor anything inside or above them.
    oxi: Vec<PathBuf>,
    /// The home folder: never deleted, nor anything above it. A folder right inside it is only
    /// deleted when it is a git repository (`~/Documents` is no project to lose).
    home: Option<PathBuf>,
}

fn protected_dirs() -> Protected {
    Protected {
        oxi: vec![
            crate::app_dirs::config_dir(),
            crate::app_dirs::data_dir(),
            crate::app_dirs::cache_dir(),
            crate::app_dirs::general_chats_dir(),
            crate::app_dirs::assistant_chats_dir(),
        ],
        home: crate::app_dirs::home_dir(),
    }
}

/// Both spellings of `path`: as given and with symlinks resolved.
fn spellings(path: &Path) -> [PathBuf; 2] {
    [
        path.to_path_buf(),
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
    ]
}

/// The protected folder `path` is, is inside of (oxi's folders) or holds.
fn overlaps_protected(path: &Path, protected: &Protected) -> Option<PathBuf> {
    let paths = spellings(path);
    let oxi = protected.oxi.iter().find(|dir| {
        spellings(dir)
            .iter()
            .any(|d| paths.iter().any(|p| p.starts_with(d) || d.starts_with(p)))
    });
    if let Some(dir) = oxi {
        return Some(dir.clone());
    }
    let home = protected.home.as_ref()?;
    spellings(home)
        .iter()
        .any(|h| paths.iter().any(|p| h.starts_with(p)))
        .then(|| home.clone())
}

/// `path` sits right inside the home folder.
fn directly_in_home(path: &Path, protected: &Protected) -> bool {
    let Some(home) = protected.home.as_ref() else {
        return false;
    };
    let homes = spellings(home);
    spellings(path).iter().any(|p| {
        p.parent()
            .is_some_and(|parent| homes.iter().any(|h| h == parent))
    })
}

/// What moving `root` to the Trash would lose; empty blockers when nothing.
pub fn check_disk_removal(root: &Path) -> DiskCheck {
    check_disk_removal_with(root, &protected_dirs())
}

fn check_disk_removal_with(root: &Path, protected: &Protected) -> DiskCheck {
    let mut check = DiskCheck::default();
    if !root.is_absolute() || root.parent().is_none() {
        check
            .blockers
            .push("not a project folder that can be deleted".into());
        return check;
    }
    if !root.is_dir() {
        check
            .blockers
            .push("the folder does not exist any more".into());
        return check;
    }
    if let Some(dir) = overlaps_protected(root, protected) {
        check.blockers.push(format!(
            "it is or contains a folder oxi or your account needs ({})",
            dir.display()
        ));
        return check;
    }
    let repo = match git2::Repository::open(root) {
        Ok(repo) => repo,
        Err(e)
            if e.code() != git2::ErrorCode::NotFound
                || root.join(".git").try_exists().unwrap_or(true) =>
        {
            check
                .blockers
                .push(format!("could not inspect Git repository: {e}"));
            return check;
        }
        Err(_) => {
            if let Ok(outer) = git2::Repository::discover(root)
                && let Some(workdir) = outer.workdir()
            {
                check.blockers.push(format!(
                    "it is inside the git repository {}; deleting it would change that repository",
                    workdir.display()
                ));
            } else if directly_in_home(root, protected) {
                check.blockers.push(
                    "it is a folder right in your home folder and not a git repository".into(),
                );
            } else {
                check.unversioned = true;
            }
            return check;
        }
    };
    if repo.is_worktree() {
        check.blockers.push(
            "it is a linked git work tree; remove it with the work tree actions instead".into(),
        );
        return check;
    }
    if repo.is_bare() || repo.workdir().is_none() {
        check.blockers.push("it is a bare git repository".into());
        return check;
    }
    check.git = true;

    let mut opts = git2::StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(false)
        .include_ignored(false)
        .exclude_submodules(false);
    match repo.statuses(Some(&mut opts)) {
        Ok(statuses) => {
            let files: Vec<String> = statuses
                .iter()
                .filter(|e| e.status() != git2::Status::CURRENT && !e.status().is_ignored())
                .map(|e| String::from_utf8_lossy(e.path_bytes()).into_owned())
                .collect();
            if !files.is_empty() {
                check.blockers.push(format!(
                    "{} uncommitted {} ({})",
                    files.len(),
                    if files.len() == 1 {
                        "change"
                    } else {
                        "changes"
                    },
                    listed(&files)
                ));
            }
        }
        Err(e) => check
            .blockers
            .push(format!("could not read its git status: {}", e.message())),
    }

    if repo.head_detached().unwrap_or(true) && repo.head().is_ok() {
        check
            .blockers
            .push("HEAD is detached; check out a branch and push any local commits first".into());
    }
    if repo.find_reference("refs/stash").is_ok() {
        check.blockers.push("it has stashed changes".into());
    }

    match unpushed_commits(&repo) {
        Ok((0, _)) => {}
        Ok((n, branches)) => {
            let has_remote = repo.remotes().is_ok_and(|r| !r.is_empty());
            check.blockers.push(format!(
                "{n} {} on {} {} not on any remote{}",
                if n == 1 { "commit" } else { "commits" },
                if branches.len() == 1 {
                    "branch"
                } else {
                    "branches"
                },
                listed(&branches),
                if has_remote {
                    ""
                } else {
                    " (the repository has no remote)"
                }
            ));
        }
        Err(e) => check
            .blockers
            .push(format!("could not check for unpushed commits: {e}")),
    }

    if let Ok(names) = repo.worktrees() {
        let live: Vec<String> = names
            .iter()
            .flatten()
            .filter_map(|name| {
                let wt = repo.find_worktree(name?).ok()?;
                wt.path().is_dir().then(|| wt.path().display().to_string())
            })
            .collect();
        if !live.is_empty() {
            check.blockers.push(format!(
                "it has {} work {} ({}); merge or discard them first",
                live.len(),
                if live.len() == 1 { "tree" } else { "trees" },
                listed(&live)
            ));
        }
    }
    check
}

/// Commits on local branches that no remote-tracking branch contains, and the branches they
/// are on.
fn unpushed_commits(repo: &git2::Repository) -> Result<(usize, Vec<String>), String> {
    let err = |e: git2::Error| e.message().to_string();
    let mut branches = Vec::new();
    let mut total = 0;
    for branch in repo.branches(Some(git2::BranchType::Local)).map_err(err)? {
        let (branch, _) = branch.map_err(err)?;
        let Some(target) = branch.get().target() else {
            continue;
        };
        let mut walk = repo.revwalk().map_err(err)?;
        walk.push(target).map_err(err)?;
        // Tags keep commits too, but only remotes count as a copy somewhere else.
        walk.hide_glob("refs/remotes/*").map_err(err)?;
        let count = walk.count();
        if count > 0 {
            total += count;
            branches.push(branch.name().ok().flatten().unwrap_or("?").to_string());
        }
    }
    // Commits shared by several branches are counted once per branch; good enough to say
    // "there is work here", and the count is only shown.
    Ok((total, branches))
}

fn listed(items: &[String]) -> String {
    let mut text = items
        .iter()
        .take(LISTED)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > LISTED {
        text.push_str(&format!(" and {} more", items.len() - LISTED));
    }
    text
}

/// Move `path` to the Trash (Recycle Bin on Windows). Never deletes outright: when the system
/// has no Trash for it, this fails and the folder stays.
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("{} does not exist", path.display()));
    }
    trash_impl(path)
}

#[cfg(target_os = "macos")]
fn trash_impl(path: &Path) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let path_str = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&path_str);
    let manager = NSFileManager::defaultManager();
    manager
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| format!("Could not move to the Trash: {}", e.localizedDescription()))
}

#[cfg(target_os = "windows")]
fn trash_impl(path: &Path) -> Result<(), String> {
    // The shell's Recycle Bin through .NET: no extra crate, and it refuses rather than deletes
    // when the drive has no Recycle Bin.
    let script = "param($p) Add-Type -AssemblyName Microsoft.VisualBasic; \
        if (Test-Path -LiteralPath $p -PathType Container) { \
          [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory($p, 'OnlyErrorDialogs', 'SendToRecycleBin') \
        } else { \
          [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($p, 'OnlyErrorDialogs', 'SendToRecycleBin') \
        }";
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!(
            "& {{ {script} }} '{}'",
            path.display().to_string().replace('\'', "''")
        ))
        .output()
        .map_err(|e| format!("Could not move to the Recycle Bin: {e}"))?;
    if out.status.success() && !path.exists() {
        Ok(())
    } else {
        Err(format!(
            "Could not move to the Recycle Bin: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn trash_impl(path: &Path) -> Result<(), String> {
    // The desktop's own tool first: it knows about Trash folders on other drives.
    if let Ok(status) = std::process::Command::new("gio")
        .args(["trash", "--"])
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        && status.success()
        && !path.exists()
    {
        return Ok(());
    }
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| crate::app_dirs::home_dir().map(|h| h.join(".local/share")))
        .ok_or("Could not find the Trash folder")?;
    freedesktop_trash(path, &data_home.join("Trash"))
}

/// The freedesktop.org Trash: a rename into `trash/files` plus an info file. A rename only works
/// on the same file system; across devices this fails instead of copying and deleting.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn freedesktop_trash(path: &Path, trash: &Path) -> Result<(), String> {
    let files = trash.join("files");
    let info = trash.join("info");
    std::fs::create_dir_all(&files).map_err(|e| format!("Create {}: {e}", files.display()))?;
    std::fs::create_dir_all(&info).map_err(|e| format!("Create {}: {e}", info.display()))?;
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or("Nothing to move to the Trash")?;
    let absolute = path
        .canonicalize()
        .map_err(|e| format!("Resolve {}: {e}", path.display()))?;
    for n in 0..1000 {
        let name = if n == 0 {
            base.clone()
        } else {
            format!("{base}.{n}")
        };
        let info_path = info.join(format!("{name}.trashinfo"));
        // Claim the name first, as the spec asks, so two removals never share one.
        let claimed = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_path);
        let mut file = match claimed {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Write {}: {e}", info_path.display())),
        };
        if files.join(&name).exists() {
            let _ = std::fs::remove_file(&info_path);
            continue;
        }
        let encoded: String = absolute
            .to_string_lossy()
            .split('/')
            .map(|part| url::form_urlencoded::byte_serialize(part.as_bytes()).collect::<String>())
            .collect::<Vec<_>>()
            .join("/")
            .replace('+', "%20");
        let stamp = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
        use std::io::Write;
        file.write_all(format!("[Trash Info]\nPath={encoded}\nDeletionDate={stamp}\n").as_bytes())
            .map_err(|e| format!("Write {}: {e}", info_path.display()))?;
        drop(file);
        return match std::fs::rename(&absolute, files.join(&name)) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(&info_path);
                Err(format!(
                    "Could not move {} to the Trash ({e}); it was left in place",
                    path.display()
                ))
            }
        };
    }
    Err("The Trash has too many items with this name".into())
}

fn same_root(a: &str, b: &str) -> bool {
    let (a, b) = (normalize_root(a), normalize_root(b));
    a == b
        || Path::new(&a)
            .canonicalize()
            .ok()
            .zip(Path::new(&b).canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

/// Take `root` out of the sidebar's workspaces and pins and remember it as removed, so the
/// server stops listing it even though its chats remain. Returns whether anything changed.
pub fn unregister(settings: &mut AppSettings, root: &str) -> bool {
    let before = (
        settings.workspaces.len(),
        settings.pinned_projects.len(),
        settings.removed_workspaces.len(),
    );
    settings
        .workspaces
        .retain(|w| !same_root(&w.root_path, root));
    settings.pinned_projects.retain(|p| !same_root(p, root));
    if settings
        .last_active_workspace_root_path
        .as_deref()
        .is_some_and(|p| same_root(p, root))
    {
        settings.last_active_workspace_root_path = None;
        settings.last_active_session_file = None;
    }
    let normalized = normalize_root(root);
    if !settings
        .removed_workspaces
        .iter()
        .any(|r| same_root(r, &normalized))
    {
        settings.removed_workspaces.push(normalized);
    }
    before
        != (
            settings.workspaces.len(),
            settings.pinned_projects.len(),
            settings.removed_workspaces.len(),
        )
}

/// `root` was added to oxi again: list it like any other folder. Returns whether it was removed.
pub fn forget_removed(settings: &mut AppSettings, root: &str) -> bool {
    let before = settings.removed_workspaces.len();
    settings.removed_workspaces.retain(|r| !same_root(r, root));
    before != settings.removed_workspaces.len()
}

/// The user removed `root` from oxi (and has not added it again).
pub fn is_removed(settings: &AppSettings, root: &str) -> bool {
    settings
        .removed_workspaces
        .iter()
        .any(|r| same_root(r, root))
        && !settings
            .workspaces
            .iter()
            .any(|w| same_root(&w.root_path, root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn none() -> Protected {
        Protected {
            oxi: Vec::new(),
            home: None,
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), name, "d");
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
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

    /// A repository with one commit pushed to a bare remote.
    fn pushed_repo() -> (PathBuf, PathBuf) {
        let base = temp("rm-project");
        let remote = base.join("remote.git");
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        git(&base, &["init", "-q", "--bare", "remote.git"]);
        git(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join("a.txt"), "a").unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "one"]);
        git(
            &work,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&work, &["push", "-q", "origin", "main"]);
        (base, work)
    }

    #[test]
    fn a_clean_pushed_repository_may_go_to_the_trash() {
        let (_base, work) = pushed_repo();
        let check = check_disk_removal_with(&work, &none());
        assert!(check.git && check.allows_trash(), "{check:?}");
    }

    #[test]
    fn uncommitted_changes_unpushed_commits_and_stashes_block_it() {
        let (_base, work) = pushed_repo();
        std::fs::write(work.join("new.txt"), "n").unwrap();
        let check = check_disk_removal_with(&work, &none());
        assert!(!check.allows_trash());
        assert!(
            check.reason().contains("1 uncommitted change (new.txt)"),
            "{}",
            check.reason()
        );

        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "two"]);
        let check = check_disk_removal_with(&work, &none());
        assert!(
            check
                .reason()
                .contains("1 commit on branch main not on any remote"),
            "{}",
            check.reason()
        );

        git(&work, &["push", "-q", "origin", "main"]);
        std::fs::write(work.join("a.txt"), "changed").unwrap();
        git(&work, &["stash", "-q"]);
        let check = check_disk_removal_with(&work, &none());
        assert_eq!(check.blockers, vec!["it has stashed changes".to_string()]);
    }

    #[test]
    fn detached_local_commit_blocks_removal() {
        let (_, work) = pushed_repo();
        git(&work, &["checkout", "--detach"]);
        git(&work, &["commit", "--allow-empty", "-m", "local"]);
        assert!(
            check_disk_removal_with(&work, &none())
                .reason()
                .contains("detached")
        );
    }

    #[test]
    fn a_repository_without_a_remote_has_only_local_commits() {
        let dir = temp("rm-local");
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a"), "a").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "one"]);
        let check = check_disk_removal_with(&dir, &none());
        assert!(
            check.reason().contains("(the repository has no remote)"),
            "{}",
            check.reason()
        );
    }

    #[test]
    fn work_trees_subfolders_and_protected_folders_are_refused() {
        let (base, work) = pushed_repo();
        git(
            &work,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "side",
                base.join("side").to_str().unwrap(),
            ],
        );
        assert!(
            check_disk_removal_with(&work, &none())
                .reason()
                .contains("1 work tree")
        );
        assert!(
            check_disk_removal_with(&base.join("side"), &none())
                .reason()
                .contains("linked git work tree")
        );
        let (_base, work) = pushed_repo();
        std::fs::create_dir_all(work.join("sub")).unwrap();
        assert!(
            check_disk_removal_with(&work.join("sub"), &none())
                .reason()
                .contains("inside the git repository")
        );
        // Holding a protected folder counts as much as being one.
        let oxi_inside = Protected {
            oxi: vec![work.join("inner")],
            home: None,
        };
        assert!(!check_disk_removal_with(&work, &oxi_inside).allows_trash());
        // Projects inside the home folder are fine; the home folder and plain folders right in
        // it are not.
        let home = Protected {
            oxi: Vec::new(),
            home: Some(work.parent().unwrap().to_path_buf()),
        };
        assert!(check_disk_removal_with(&work, &home).allows_trash());
        assert!(!check_disk_removal_with(work.parent().unwrap(), &home).allows_trash());
        let plain = work.parent().unwrap().join("Documents");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(
            check_disk_removal_with(&plain, &home)
                .reason()
                .contains("right in your home")
        );
        assert!(!check_disk_removal_with(&work.join("x"), &none()).allows_trash());
        assert!(!check_disk_removal_with(Path::new("/"), &none()).allows_trash());
    }

    #[test]
    fn a_plain_folder_is_unversioned_not_blocked() {
        let dir = temp("rm-plain");
        let check = check_disk_removal_with(&dir, &none());
        assert!(check.unversioned && !check.git && check.allows_trash());
    }

    #[test]
    fn the_freedesktop_trash_moves_the_folder_and_records_where_it_was() {
        let base = temp("rm-trash");
        let project = base.join("my project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("f"), "x").unwrap();
        let trash = base.join("Trash");
        freedesktop_trash(&project, &trash).unwrap();
        assert!(!project.exists());
        assert!(trash.join("files/my project/f").is_file());
        let info = std::fs::read_to_string(trash.join("info/my project.trashinfo")).unwrap();
        assert!(info.contains("my%20project"), "{info}");
        // A second one with the same name gets its own slot.
        std::fs::create_dir_all(&project).unwrap();
        freedesktop_trash(&project, &trash).unwrap();
        assert!(trash.join("files/my project.1").is_dir());
    }

    #[test]
    fn unregistering_hides_a_project_until_it_is_added_again() {
        let mut settings = AppSettings::default();
        settings.workspaces.push(crate::settings::WorkspaceEntry {
            root_path: "/tmp/oxi-x/proj".into(),
            ..Default::default()
        });
        settings.pinned_projects.push("/tmp/oxi-x/proj".into());
        assert!(unregister(&mut settings, "/tmp/oxi-x/proj/"));
        assert!(settings.workspaces.is_empty() && settings.pinned_projects.is_empty());
        assert!(is_removed(&settings, "/tmp/oxi-x/proj"));
        assert!(!unregister(&mut settings, "/tmp/oxi-x/proj"));
        assert!(forget_removed(&mut settings, "/tmp/oxi-x/proj"));
        assert!(!is_removed(&settings, "/tmp/oxi-x/proj"));
    }
}
