//! Chats of work trees that are gone. A chat is kept under the folder it ran in, so once a
//! work tree was merged or discarded and its folder removed, its chats belonged to no project
//! anyone could open. Here they go back to the project the work tree was made from.
//!
//! Nothing is moved: links to a chat are its file's path. Which project it is comes from a small
//! file next to the chats ([`FILE`]), written when the work tree is made and again when it is
//! removed. Work trees from before that are told by their folder's name (`<project>-<time>`),
//! and by what the project's repository remembers when several projects have that name.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::paths::{agent_dir, configured_session_dir, default_session_dir};
use crate::fsutil::sanitize_path_component;

/// The note in a work tree's session folder. Not a `.jsonl`: it is never listed as a chat.
const FILE: &str = "work-tree.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Note {
    worktree: PathBuf,
    /// The folder the work tree was made from.
    project: PathBuf,
    /// Chats (file names) the user agreed to go on with in the project's own folder.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    continued: BTreeSet<String>,
}

/// Where a chat whose work tree is gone belongs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedWorktree {
    /// The folder it worked in, which no longer exists.
    pub worktree: PathBuf,
    /// The project it was made from.
    pub project: PathBuf,
    /// The user already agreed to go on with this chat in the project's folder.
    pub continued: bool,
}

impl RemovedWorktree {
    /// `prompt` with a note for the agent that the chat moved to the project's folder, unless
    /// `messages` have it already: the transcript is full of paths in the old one. The note is
    /// context like that of @mentions, which the chat doesn't show as the user's words.
    pub fn tell_agent(&self, prompt: String, messages: &[crate::model::ChatMessage]) -> String {
        if messages.iter().any(|m| moved_note(&m.text).is_some()) {
            return prompt;
        }
        crate::app::mentions::add_context(
            &prompt,
            &format!(
                "{MOVED_NOTE}, {}, was removed. From now on you work directly in {}. Do not recreate \
                 or use the old folder, and look at the files again before relying on what was \
                 said about them.",
                self.worktree.display(),
                self.project.display()
            ),
        )
    }
}

const MOVED_NOTE: &str = "[oxi] The work tree this chat worked in";

/// The note [`RemovedWorktree::tell_agent`] put into `prompt`: it must reach agents that get
/// their messages without the context oxi adds for @mentions.
pub fn moved_note(prompt: &str) -> Option<&str> {
    prompt.lines().find(|line| line.starts_with(MOVED_NOTE))
}

/// Where oxi keeps chats, work trees and its list of projects; tests use folders of their own.
struct Store {
    agent_dir: PathBuf,
    worktrees: PathBuf,
    settings: PathBuf,
}

impl Store {
    fn new(agent_dir: &Path) -> Self {
        Self {
            agent_dir: agent_dir.to_path_buf(),
            worktrees: crate::git::worktree::worktrees_dir(),
            settings: crate::settings::AppSettings::config_path(),
        }
    }

    /// The session folder's note: the saved one, else worked out from its name and then saved,
    /// so that a second project of that name doesn't make it ambiguous later.
    fn note(&self, dir: &Path) -> Option<Note> {
        if let Some(note) = read(dir) {
            return Some(note);
        }
        let folder = WorktreeFolder::of_session_dir(&dir.file_name()?.to_string_lossy())?;
        let worktree = self.worktrees.join(&folder.name);
        if !self.is_gone(&worktree) {
            return None;
        }
        let note = Note {
            worktree,
            project: self.project_of(dir, &folder)?,
            continued: BTreeSet::new(),
        };
        // It may be read-only here; then it is worked out again next time.
        if let Err(e) = write(dir, &note) {
            log::warn!("Could not save which project {} is of: {e}", dir.display());
        }
        Some(note)
    }

    /// The note of `dir` when its work tree no longer exists.
    fn removed(&self, dir: &Path) -> Option<Note> {
        self.note(dir).filter(|note| self.is_gone(&note.worktree))
    }

    /// Whether `worktree` was removed, rather than on a drive that is not there right now.
    fn is_gone(&self, worktree: &Path) -> bool {
        matches!(worktree.try_exists(), Ok(false))
            && (worktree.starts_with(&self.worktrees)
                || worktree.parent().is_some_and(Path::is_dir))
    }

    /// The project a work tree without a note was made from: the only one with that name, or of
    /// several the only one whose repository knows it. `None` rather than a guess.
    fn project_of(&self, dir: &Path, folder: &WorktreeFolder) -> Option<PathBuf> {
        let projects = self.projects();
        let named = |sub: Option<&str>| -> Vec<&PathBuf> {
            projects
                .iter()
                .filter(|root| is_project(root, &folder.project, sub))
                .collect()
        };
        let mut found = named(folder.subfolder.as_deref());
        if found.is_empty() {
            found = named(None);
        }
        if let [only] = found.as_slice() {
            return Some((*only).clone());
        }
        let started: Vec<u64> = chat_files(dir).iter().filter_map(|f| started(f)).collect();
        found.retain(|root| crate::git::worktree::made_here(root, &folder.stamp, &started));
        match found.as_slice() {
            [only] => Some((*only).clone()),
            _ => None,
        }
    }

    /// Existing folders oxi knows as projects: those with chats, and those in its settings.
    fn projects(&self) -> BTreeSet<PathBuf> {
        let saved = fs::read(&self.settings)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .unwrap_or_default();
        let list = |name: &str| saved[name].as_array().cloned().unwrap_or_default();
        let open = list("workspaces")
            .into_iter()
            .map(|w| w["root_path"].clone());
        let known = open
            .chain(list("removed_workspaces"))
            .filter_map(|root| root.as_str().map(PathBuf::from));
        session_dirs(&self.agent_dir)
            .iter()
            .filter(|dir| {
                let name = dir.file_name().unwrap_or_default().to_string_lossy();
                WorktreeFolder::of_session_dir(&name).is_none()
            })
            .filter_map(|dir| super::session_dir_workspace(dir).map(PathBuf::from))
            .chain(known)
            .filter(|root| root.is_dir() && !root.starts_with(&self.worktrees))
            .map(|root| root.canonicalize().unwrap_or(root))
            .collect()
    }

    fn files_of(&self, project: &Path) -> Vec<PathBuf> {
        let same = |a: &Path| canonical(a) == canonical(project);
        session_dirs(&self.agent_dir)
            .iter()
            .filter(|dir| self.removed(dir).is_some_and(|note| same(&note.project)))
            .flat_map(|dir| chat_files(dir))
            .collect()
    }

    fn of_chat(&self, file: &Path) -> Option<RemovedWorktree> {
        let note = self.removed(file.parent()?)?;
        let name = file.file_name()?.to_string_lossy();
        Some(RemovedWorktree {
            continued: note.continued.contains(name.as_ref()),
            worktree: note.worktree,
            project: note.project,
        })
    }

    fn continue_in_project(&self, file: &Path) -> Result<(), String> {
        let dir = file.parent().ok_or("Not a chat file")?;
        let mut note = self.note(dir).ok_or("Its project is not known")?;
        let name = file.file_name().ok_or("Not a chat file")?;
        if note.continued.insert(name.to_string_lossy().into_owned()) {
            write(dir, &note)?;
        }
        Ok(())
    }

    fn remember(&self, worktree: &Path, project: &Path) -> Result<(), String> {
        // Chats kept in a folder the user chose are not under the work tree's name.
        if configured_session_dir(worktree, &self.agent_dir).is_some() {
            return Ok(());
        }
        let dir = default_session_dir(worktree, &self.agent_dir);
        let before = read(&dir);
        let note = Note {
            worktree: worktree.to_path_buf(),
            project: project.to_path_buf(),
            continued: before.clone().unwrap_or_default().continued,
        };
        if before.as_ref() == Some(&note) {
            return Ok(());
        }
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        write(&dir, &note)
    }
}

/// Note that `worktree` was made from `project`, for when its folder is gone.
pub fn remember_worktree(worktree: &Path, project: &Path) {
    for path in spellings(worktree) {
        if let Err(e) = Store::new(&agent_dir()).remember(&path, project) {
            log::warn!("Could not save which project {} is of: {e}", path.display());
        }
    }
}

/// `worktree` as given and with symlinks resolved: the app and its server name the folder of
/// its chats after one or the other.
fn spellings(worktree: &Path) -> BTreeSet<PathBuf> {
    let real = worktree.canonicalize().ok();
    real.into_iter().chain([worktree.to_path_buf()]).collect()
}

/// Work tree `worktree` of `project` is about to be removed: note where its chats, if it has any,
/// belong. One made before oxi noted that has nothing else to say so.
pub fn keep_chats_of(worktree: &Path, project: &Path) {
    let has_chats = |path: &PathBuf| default_session_dir(path, &agent_dir()).is_dir();
    if spellings(worktree).iter().any(has_chats) {
        remember_worktree(worktree, project);
    }
}

/// The project of work tree `worktree`, when that is gone.
pub fn project_of_removed(worktree: &Path) -> Option<PathBuf> {
    let agent_dir = agent_dir();
    project_of_dir(&default_session_dir(worktree, &agent_dir), &agent_dir)
}

/// The work tree chat `file` ran in and its project, when that work tree is gone.
pub fn removed_worktree_of(file: &str) -> Option<RemovedWorktree> {
    Store::new(&agent_dir()).of_chat(Path::new(file))
}

/// The user agreed that chat `file` goes on in its project's own folder.
pub fn continue_in_project(file: &str) -> Result<(), String> {
    Store::new(&agent_dir()).continue_in_project(Path::new(file))
}

/// The chat files of `project`'s work trees that are gone.
pub fn removed_worktree_files(project: &Path) -> Vec<PathBuf> {
    files_in(project, &agent_dir())
}

pub(super) fn files_in(project: &Path, agent_dir: &Path) -> Vec<PathBuf> {
    Store::new(agent_dir).files_of(project)
}

/// The project of session folder `dir`, when that is one of a work tree that is gone.
pub(super) fn project_of_dir(dir: &Path, agent_dir: &Path) -> Option<PathBuf> {
    Some(Store::new(agent_dir).removed(dir)?.project)
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| path.components().collect())
}

fn read(dir: &Path) -> Option<Note> {
    let bytes = fs::read(dir.join(FILE)).ok()?;
    serde_json::from_slice::<Note>(&bytes)
        .inspect_err(|e| log::warn!("{}: {e}", dir.join(FILE).display()))
        .ok()
        .filter(|note| note.worktree.is_absolute() && note.project.is_absolute())
}

fn write(dir: &Path, note: &Note) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(note).map_err(|e| e.to_string())?;
    crate::fsutil::write_atomic(&dir.join(FILE), &json)
}

fn session_dirs(agent_dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(agent_dir.join("sessions"))
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect()
}

fn chat_files(dir: &Path) -> Vec<PathBuf> {
    super::list_session_files(dir)
        .unwrap_or_default()
        .into_iter()
        .map(|(file, _)| PathBuf::from(file))
        .collect()
}

/// When a chat was started (unix seconds), from its file's name.
fn started(file: &Path) -> Option<u64> {
    let nanos: u64 = file
        .file_stem()?
        .to_str()?
        .strip_prefix("session-")?
        .parse()
        .ok()?;
    Some(nanos / 1_000_000_000)
}

/// Whether `root` is the project called `name`, or with `sub` that folder inside it.
fn is_project(root: &Path, name: &str, sub: Option<&str>) -> bool {
    let parts: Vec<String> = root
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .map(|c| sanitize_path_component(&c.as_os_str().to_string_lossy()))
        .collect();
    // The ends of a name lose dots and spaces when it is made into a folder's.
    let name = sanitize_path_component(name);
    match sub {
        None => parts.last() == Some(&name),
        Some(sub) => (1..parts.len()).any(|i| parts[i - 1] == name && parts[i..].join("-") == sub),
    }
}

/// What the name of an oxi work tree's folder says.
#[derive(Debug, PartialEq, Eq)]
struct WorktreeFolder {
    /// The folder: `<project>-<date>-<time>[-<n>]`.
    name: String,
    /// The folder name of the project it was made from.
    project: String,
    /// `<date>-<time>[-<n>]`.
    stamp: String,
    /// The folder inside it the chats ran in, with dashes for separators.
    subfolder: Option<String>,
}

impl WorktreeFolder {
    /// Read from the name of the session folder of a work tree oxi made.
    fn of_session_dir(name: &str) -> Option<Self> {
        let inner = name.strip_prefix("--")?.strip_suffix("--")?;
        let (_, rest) = inner.rsplit_once("oxi-worktrees-")?;
        let digits = |s: &str, len: std::ops::RangeInclusive<usize>| {
            len.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
        };
        let mut parts: Vec<&str> = rest.split('-').collect();
        // The hash that ends a name too long to keep whole.
        if parts.last().is_some_and(|p| {
            p.len() == 16 && p.bytes().all(|b| b.is_ascii_hexdigit()) && !digits(p, 16..=16)
        }) {
            parts.pop();
        }
        let at = (1..parts.len().checked_sub(1)?)
            .find(|&i| digits(parts[i], 8..=8) && digits(parts[i + 1], 6..=6))?;
        let mut end = at + 2;
        if parts.get(end).is_some_and(|n| digits(n, 1..=2)) {
            end += 1;
        }
        // Work trees used to be opened as `/a/b/`: that ends in a dash.
        let subfolder = parts[end..].join("-");
        Some(Self {
            name: parts[..end].join("-"),
            project: parts[..at].join("-"),
            stamp: parts[at..end].join("-"),
            subfolder: (!subfolder.is_empty()).then_some(subfolder),
        })
    }
}

#[cfg(test)]
#[path = "removed_worktrees/tests.rs"]
mod tests;
