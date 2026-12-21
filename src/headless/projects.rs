//! Removing a project through the server: `workspaces.removal_check` / `workspaces.remove` for
//! phones and other computers, and the assistant's `remove_project` tool. The rules are in
//! [`crate::workspace_removal`]; this adds what only the server knows (what runs where).

use std::path::Path;

use serde_json::{Value, json};

use super::Server;
use crate::session_store::normalize_root;
use crate::workspace_removal::{self, DiskCheck};

/// How a removal went.
#[derive(Debug)]
pub(super) struct Removal {
    pub root: String,
    pub trashed: bool,
    pub message: String,
}

/// The project folder a request names, as the server's other requests name it. Unlike
/// `root_param` it may be gone already: a moved folder can still be removed from oxi.
fn removal_root(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains('\0') || raw.contains("://") {
        return Err("Give the project's folder on this computer.".into());
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(format!("`{raw}` is not an absolute path."));
    }
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    Ok(normalize_root(&resolved.to_string_lossy()))
}

impl Server {
    /// A chat in `root` runs or waits for an answer, or a task the assistant started works in it.
    pub(super) fn project_busy(&self, root: &str) -> bool {
        let root = normalize_root(root);
        self.chats.values().any(|c| {
            normalize_root(&c.root) == root && (c.run.is_some() || c.pending_approval.is_some())
        }) || self.project_has_active_task(&root)
    }

    /// `workspaces.removal_check`: what deleting the folder would lose, for the confirmation.
    pub(super) fn rpc_removal_check(&mut self, params: &Value) -> Result<Value, String> {
        let root = removal_root(&super::str_param(params, "root")?)?;
        let mut answer = workspace_removal::check_disk_removal(Path::new(&root)).to_json();
        answer["root"] = json!(root);
        answer["busy"] = json!(self.project_busy(&root));
        Ok(answer)
    }

    /// `workspaces.remove {root, delete_from_disk?, allow_unversioned?}`.
    pub(super) fn rpc_remove_workspace(&mut self, params: &Value) -> Result<Value, String> {
        let root = removal_root(&super::str_param(params, "root")?)?;
        let removal = self.remove_project_root(
            &root,
            params["delete_from_disk"].as_bool().unwrap_or(false),
            params["allow_unversioned"].as_bool().unwrap_or(false),
        )?;
        Ok(json!({
            "root": removal.root,
            "trashed": removal.trashed,
            "message": removal.message,
        }))
    }

    /// Unregister `root` from oxi, and with `delete` also move its folder to the Trash when
    /// nothing exists only there. A folder outside git goes only with `allow_unversioned`, which
    /// a person sets after seeing the warning; the assistant never does.
    pub(super) fn remove_project_root(
        &mut self,
        root: &str,
        delete: bool,
        allow_unversioned: bool,
    ) -> Result<Removal, String> {
        self.refresh_settings();
        let root = normalize_root(root);
        let name = crate::theme::workspace_short_label(&root);
        if crate::assistant::is_assistant_workspace(&root)
            || crate::app_dirs::is_general_chats_dir(&root)
        {
            return Err(format!(
                "{name} is oxi's own folder, not a project to remove."
            ));
        }
        if self.project_busy(&root) {
            return Err(format!(
                "A chat in {name} is still running or waiting for an answer; stop it first. \
                 Nothing was changed."
            ));
        }
        let mut trashed = false;
        if delete {
            let check: DiskCheck = workspace_removal::check_disk_removal(Path::new(&root));
            if !check.allows_trash() {
                return Err(format!(
                    "Not deleting {root} from disk: {}. Nothing was changed; commit and push, \
                     or remove it from oxi only.",
                    check.reason()
                ));
            }
            if check.unversioned && !allow_unversioned {
                return Err(format!(
                    "Not deleting {root} from disk: it is not a git repository, so nothing else \
                     keeps a copy of its files. Nothing was changed. The user can remove it from \
                     oxi only, or delete the folder themselves."
                ));
            }
            if !self
                .list_workspaces()
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["path"] == root))
            {
                return Err("Only a listed project can be moved to the Trash.".into());
            }
            workspace_removal::move_to_trash(Path::new(&root))?;
            trashed = true;
        }
        // Idle agents of its chats would otherwise keep running in a folder oxi forgot.
        self.close_worktree_sessions(&root);
        let saved =
            self.try_update_settings(|settings| workspace_removal::unregister(settings, &root));
        // The app drops the sidebar row (and keeps the project hidden) when it hears this.
        self.notify(
            "workspace_removed",
            json!({"path": root, "trashed": trashed}),
        );
        self.notify("settings_changed", Value::Null);
        let mut message = if trashed {
            format!("Moved {root} to the Trash and removed \"{name}\" from oxi.")
        } else {
            format!(
                "Removed \"{name}\" from oxi; its folder {root} was not touched. Its chats are \
                 kept: adding the folder again brings them back."
            )
        };
        if let Err(e) = saved {
            message.push_str(&format!(" Warning: could not save oxi's settings ({e})."));
        }
        let schedules = self.schedules_mentioning(&root, &name);
        if !schedules.is_empty() {
            message.push_str(&format!(
                " Schedules that mention it (update or delete them): {}.",
                schedules.join(", ")
            ));
        }
        Ok(Removal {
            root,
            trashed,
            message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_server() -> Server {
        crate::secrets::use_mock_store();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut server = Server::new(tx, crate::headless::AgentExecutor::new().unwrap(), false);
        server.settings_pinned = true;
        server.settings.workspaces.clear();
        server.settings.removed_workspaces.clear();
        server
    }

    fn project(name: &str) -> String {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), name, "d");
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.canonicalize().unwrap().to_string_lossy().to_string();
        normalize_root(&root)
    }

    fn listed(server: &mut Server, root: &str) -> bool {
        server
            .list_workspaces()
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["path"] == root)
    }

    #[test]
    fn removing_unregisters_hides_and_keeps_the_folder_by_default() {
        let mut server = test_server();
        let root = project("rm-default");
        std::fs::write(Path::new(&root).join("keep.txt"), "keep").unwrap();
        server
            .settings
            .workspaces
            .push(crate::settings::WorkspaceEntry {
                root_path: root.clone(),
                ..Default::default()
            });
        assert!(listed(&mut server, &root));

        let answer = server.rpc_remove_workspace(&json!({"root": root})).unwrap();
        assert_eq!(answer["trashed"], false);
        assert!(
            answer["message"]
                .as_str()
                .unwrap()
                .contains("was not touched")
        );
        assert!(Path::new(&root).join("keep.txt").is_file());
        assert!(server.settings.workspaces.is_empty());
        assert!(!listed(&mut server, &root));
    }

    #[test]
    fn deleting_from_disk_refuses_dirty_and_unversioned_folders() {
        let mut server = test_server();
        let root = project("rm-dirty");
        // Not under git: only a person who saw the warning may delete it.
        let err = server.remove_project_root(&root, true, false).unwrap_err();
        assert!(err.contains("not a git repository"), "{err}");
        let out = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(out.status.success());
        std::fs::write(Path::new(&root).join("wip.txt"), "wip").unwrap();
        let err = server.remove_project_root(&root, true, false).unwrap_err();
        assert!(err.contains("1 uncommitted change"), "{err}");
        assert!(err.contains("Nothing was changed"), "{err}");
        assert!(Path::new(&root).join("wip.txt").is_file());
        // Nothing was unregistered either.
        assert!(server.settings.removed_workspaces.is_empty());
    }

    #[test]
    fn oxi_s_own_folders_cannot_be_removed() {
        let mut server = test_server();
        let general = crate::app_dirs::general_chats_dir();
        std::fs::create_dir_all(&general).unwrap();
        let err = server
            .remove_project_root(&general.to_string_lossy(), false, false)
            .unwrap_err();
        assert!(err.contains("oxi's own folder"), "{err}");
    }

    #[test]
    fn registering_again_lists_a_removed_project_again() {
        let mut server = test_server();
        let root = project("rm-again");
        server.remove_project_root(&root, false, false).unwrap();
        assert!(!listed(&mut server, &root));
        server.create_project(&json!({"path": root})).unwrap();
        assert!(listed(&mut server, &root));
        assert!(server.settings.removed_workspaces.is_empty());
    }

    #[test]
    fn only_explicitly_reopening_a_folder_restores_its_listing() {
        let mut server = test_server();
        let root = project("rm-open");
        server.remove_project_root(&root, false, false).unwrap();
        server.list_chats(&json!({"root": root})).unwrap();
        assert!(!listed(&mut server, &root));
        server
            .list_chats(&json!({"root": root, "reopen_removed": true}))
            .unwrap();
        assert!(listed(&mut server, &root));
    }

    #[test]
    fn removal_roots_must_be_local_absolute_folders() {
        assert!(removal_root("").is_err());
        assert!(removal_root("relative/dir").is_err());
        assert!(removal_root("ssh://host/home/me/p").is_err());
        // A folder that is gone can still be removed from oxi.
        let missing = crate::app_dirs::test_root().join("no-such-oxi-project");
        let path = missing.to_string_lossy();
        assert_eq!(removal_root(&format!("{path}/")).unwrap(), path);
    }
}
