//! What oxi remembers about a work tree it made: how to show it and which branch is oxi's to
//! delete. Kept as a small file in git's own record of the work tree (`.git/worktrees/<id>/`),
//! so the app and the headless server read the same thing, `git worktree move` keeps it and it
//! goes when the work tree does.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::super::{err, open_repo};

const FILE: &str = "oxi.json";

/// Longest label kept: a chat's title can be its whole first prompt.
const MAX_LABEL_CHARS: usize = 80;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// What the user typed, on create or with Rename. Always wins.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The title of the task it was made for, or of the chat it is named after.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// It takes its title from its first chat (see [`Self::title_chat`]).
    pub follows_chat: bool,
    /// The transcript [`Self::title`] comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_chat: Option<String>,
    /// The branch oxi made for this work tree: the only one removing it may delete.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_branch: Option<String>,
    /// The branch the user picked to start it from, or to work on in it. Such work can hold
    /// commits the main checkout was never meant to get, so merging it asks first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_from: Option<String>,
}

impl Record {
    /// The name to show for a work tree on `branch`: the user's, else its task's or chat's
    /// title, else the words its branch was made from, else the branch.
    pub fn label(&self, branch: &str) -> String {
        let made_from = || {
            self.follows_chat
                .then_some(self.created_branch.as_deref())
                .flatten()
                .and_then(|b| b.strip_prefix(super::BRANCH_PREFIX))
        };
        self.name
            .as_deref()
            .or(self.title.as_deref())
            .or_else(made_from)
            .unwrap_or(branch)
            .to_string()
    }

    /// Whether [`Self::label`] shows a name rather than the plain branch.
    pub fn is_named(&self) -> bool {
        self.name.is_some()
            || self.title.is_some()
            || (self.follows_chat && self.created_branch.is_some())
    }
}

/// `text` as a label: one line, trimmed and of a bearable length. `None` when nothing is left.
pub(crate) fn clean_label(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return None;
    }
    if line.chars().count() <= MAX_LABEL_CHARS {
        return Some(line);
    }
    let cut: String = line.chars().take(MAX_LABEL_CHARS - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// The record of the linked work tree git keeps in `git_dir` (`.git/worktrees/<id>`). One made before oxi kept records has none: its
/// branch is known from git's name for the work tree, which oxi made from the same time.
pub(super) fn read(git_dir: &Path) -> Record {
    let file = git_dir.join(FILE);
    match std::fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            // Nothing in it can be trusted, least of all which branch may be deleted.
            log::warn!("{}: {e}", file.display());
            Record::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Record {
            created_branch: git_dir
                .file_name()
                .and_then(|id| id.to_str())
                .and_then(timestamp_branch),
            ..Default::default()
        },
        Err(e) => {
            log::warn!("{}: {e}", file.display());
            Record::default()
        }
    }
}

pub(super) fn write(git_dir: &Path, record: &Record) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(record).map_err(err)?;
    crate::fsutil::write_atomic(&git_dir.join(FILE), &json)
}

/// Change the record of the work tree containing `path`, and return what it is now.
pub fn update(path: &Path, change: impl FnOnce(&mut Record)) -> Result<Record, String> {
    let wt = open_repo(&path.to_string_lossy())?;
    if !wt.is_worktree() {
        return Err("Not a work tree".into());
    }
    let mut record = read(wt.path());
    let before = record.clone();
    change(&mut record);
    if record != before {
        write(wt.path(), &record)?;
    }
    Ok(record)
}

/// The branch oxi used to make together with a work tree git knows as `id`
/// (`oxi-<repo>-<date>-<time>[-<n>]`): `oxi/<date>-<time>[-<n>]`.
fn timestamp_branch(id: &str) -> Option<String> {
    let parts: Vec<&str> = id.strip_prefix("oxi-")?.split('-').collect();
    let digits = |s: &str, len: std::ops::RangeInclusive<usize>| {
        len.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
    };
    let stamp = match parts.as_slice() {
        [_, .., date, time] if digits(date, 8..=8) && digits(time, 6..=6) => {
            format!("{date}-{time}")
        }
        [_, .., date, time, n]
            if digits(date, 8..=8) && digits(time, 6..=6) && digits(n, 1..=2) =>
        {
            format!("{date}-{time}-{n}")
        }
        _ => return None,
    };
    Some(format!("{}{stamp}", super::BRANCH_PREFIX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_name_wins_then_the_title_then_the_words_then_the_branch() {
        let mut record = Record {
            name: Some("Mine".into()),
            title: Some("Fix login".into()),
            follows_chat: true,
            title_chat: None,
            created_branch: Some("oxi/calm-otter".into()),
            started_from: None,
        };
        assert_eq!(record.label("oxi/calm-otter"), "Mine");
        record.name = None;
        assert_eq!(record.label("oxi/calm-otter"), "Fix login");
        record.title = None;
        assert_eq!(record.label("oxi/calm-otter"), "calm-otter");
        assert!(record.is_named());
        // One from before names: its branch, in full.
        record.follows_chat = false;
        record.created_branch = Some("oxi/20261228-192714".into());
        assert_eq!(record.label("oxi/20261228-192714"), "oxi/20261228-192714");
        assert!(!record.is_named());
    }

    #[test]
    fn labels_are_one_line_and_not_a_whole_prompt() {
        assert_eq!(clean_label("  Fix \n login "), Some("Fix login".into()));
        assert_eq!(clean_label(" \n "), None);
        let long = clean_label(&"word ".repeat(100)).unwrap();
        assert!(long.chars().count() <= MAX_LABEL_CHARS && long.ends_with('…'));
    }

    #[test]
    fn only_oxis_own_timestamps_name_a_branch() {
        let branch = |id: &str| timestamp_branch(id);
        assert_eq!(
            branch("oxi-my-app-20261228-192714").as_deref(),
            Some("oxi/20261228-192714")
        );
        assert_eq!(
            branch("oxi-oxi-20261228-192714-2").as_deref(),
            Some("oxi/20261228-192714-2")
        );
        for other in [
            "my-app-20261228-192714",
            "oxi-20261228-192714",
            "oxi-app-feature",
            "oxi-app-2026122-192714",
            "feature",
        ] {
            assert_eq!(branch(other), None, "{other}");
        }
    }
}
