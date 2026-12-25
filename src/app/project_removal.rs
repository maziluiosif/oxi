//! Removing a project from the sidebar's "Remove…" dialog: from oxi only, or with its folder
//! moved to the Trash. The rules are in [`crate::workspace_removal`]; a project on a server is
//! checked and deleted there (`workspaces.removal_check` / `workspaces.remove`).

use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use serde_json::json;

use super::OxiApp;
use super::remote::Asked;
use crate::workspace_removal::{self, DiskCheck};

enum Source {
    Local(Receiver<DiskCheck>),
    Server(crate::remote::client::Pending),
}

/// How long moving a project to the Trash waits for its chats to stop.
const STOP_WAIT: Duration = Duration::from_secs(15);

/// A project whose folder goes to the Trash once its chats have stopped.
pub(crate) struct TrashWhenStopped {
    root: String,
    allow_unversioned: bool,
    /// The unsaved work the user agreed to lose ([`OxiApp::unsaved_state`]).
    agreed: u64,
    until: Instant,
}

/// What moving the folder of the project in the confirmation dialog to the Trash would lose.
pub(crate) struct ProjectRemovalCheck {
    /// The workspace's root as the sidebar names it (`ssh://…` on a server).
    pub root: String,
    /// `None` while the check runs.
    pub result: Option<Result<DiskCheck, String>>,
    source: Option<Source>,
    /// The folder is not under git and the user chose to delete it anyway.
    pub allow_unversioned: bool,
}

impl ProjectRemovalCheck {
    /// Deleting the folder may go ahead.
    pub(crate) fn allows_trash(&self) -> bool {
        matches!(&self.result, Some(Ok(check))
            if check.allows_trash() && (!check.unversioned || self.allow_unversioned))
    }
}

impl OxiApp {
    /// The folder of workspace `wi` can be offered for deletion: a project of its own (not a work
    /// tree, the assistant's or the general chats folder) that still exists, or one on a server.
    pub(crate) fn project_folder_deletable(&self, wi: usize) -> bool {
        let Some(ws) = self.conv.workspaces.get(wi) else {
            return false;
        };
        if ws.worktree.is_some()
            || (self.conv.no_workspace && wi == 0)
            || crate::assistant::is_assistant_workspace(&ws.root_path)
            || crate::app_dirs::is_general_chats_dir(&ws.root_path)
        {
            return false;
        }
        crate::remote::is_remote(&ws.root_path) || Path::new(&ws.root_path).is_dir()
    }

    /// Start finding out what deleting workspace `wi`'s folder would lose.
    pub(crate) fn start_project_removal_check(&mut self, wi: usize) {
        self.conv.project_removal = None;
        if !self.project_folder_deletable(wi) {
            return;
        }
        let root = self.conv.workspaces[wi].root_path.clone();
        let (source, result) = match crate::remote::split(&root) {
            Some((host, path)) => match self.remote.connected(host) {
                Some(client) => (
                    Some(Source::Server(client.request(
                        "workspaces.removal_check",
                        json!({ "root": path }),
                    ))),
                    None,
                ),
                None => (None, Some(Err(format!("Not connected to {host}")))),
            },
            None => {
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = self.conv.git_ctx.clone();
                let path = root.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(workspace_removal::check_disk_removal(Path::new(&path)));
                    ctx.request_repaint();
                });
                (Some(Source::Local(rx)), None)
            }
        };
        self.conv.project_removal = Some(ProjectRemovalCheck {
            root,
            result,
            source,
            allow_unversioned: false,
        });
    }

    /// Pick up a finished check.
    pub(crate) fn poll_project_removal_check(&mut self) {
        let Some(check) = self.conv.project_removal.as_mut() else {
            return;
        };
        let result = match &check.source {
            None => return,
            Some(Source::Local(rx)) => match rx.try_recv() {
                Ok(found) => Ok(found),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("The check stopped unexpectedly".into()),
            },
            Some(Source::Server(rx)) => match rx.try_recv() {
                Ok(Ok(value)) if value["busy"] == true => {
                    Err("A chat or task is still running in this project.".into())
                }
                Ok(Ok(value)) => Ok(DiskCheck::from_json(&value)),
                Ok(Err(e)) if e.contains("unknown method") => Err(
                    "The oxi on this server is too old to delete folders; update it first".into(),
                ),
                Ok(Err(e)) => Err(e),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("The server went away".into()),
            },
        };
        check.result = Some(result);
        check.source = None;
    }

    /// Remove workspace `wi` from oxi. With `delete_folder` its folder goes to the Trash first,
    /// here or on its server, and only when the check (run again now) finds nothing to lose.
    pub(crate) fn remove_project(
        &mut self,
        wi: usize,
        delete_folder: bool,
        allow_unversioned: bool,
    ) {
        let Some(root) = self.conv.workspaces.get(wi).map(|w| w.root_path.clone()) else {
            return;
        };
        if self.workspace_running(wi) {
            self.conv.sidebar.notice =
                Some("A chat in this project is still running; stop it first.".into());
            return;
        }
        let name = crate::theme::workspace_sidebar_label(&root);
        if let Some((host, path)) = crate::remote::split(&root) {
            let (host, path) = (host.to_string(), path.to_string());
            if delete_folder {
                let Some(client) = self.remote.connected(&host) else {
                    self.conv.sidebar.notice = Some(format!(
                        "Not connected to {host}; the folder of \u{201c}{name}\u{201d} was kept."
                    ));
                    return;
                };
                let pending = client.request(
                    "workspaces.remove",
                    json!({
                        "root": path,
                        "delete_from_disk": true,
                        "allow_unversioned": allow_unversioned,
                    }),
                );
                let agreed = self.unsaved_state(wi);
                self.remote
                    .asked
                    .push((Asked::RemoveProject { root, agreed }, pending));
                return;
            }
            self.delete_workspace(wi);
            return;
        }
        if delete_folder {
            let check = workspace_removal::check_disk_removal(Path::new(&root));
            let refused = if !check.allows_trash() {
                Some(check.reason())
            } else if check.unversioned && !allow_unversioned {
                Some("it is not a git repository".to_string())
            } else {
                workspace_removal::move_to_trash(Path::new(&root)).err()
            };
            if let Some(reason) = refused {
                self.conv.sidebar.notice =
                    Some(format!("\u{201c}{name}\u{201d} was not deleted: {reason}."));
                return;
            }
        }
        self.delete_workspace(wi);
        if self.conv.workspaces.iter().any(|w| w.root_path == root) {
            return;
        }
        // Phones and the assistant list folders with chats too: keep it hidden there.
        workspace_removal::unregister(&mut self.conv.settings, &root);
        self.sync_workspaces_to_settings();
        if delete_folder {
            self.conv.sidebar.notice = Some(format!(
                "Moved \u{201c}{name}\u{201d} to the Trash and removed it from oxi."
            ));
        }
    }

    /// A chat in workspace `wi` is answering.
    pub(crate) fn workspace_running(&self, wi: usize) -> bool {
        self.conv.workspaces.get(wi).is_some_and(|w| {
            (0..w.sessions.len()).any(|si| {
                self.run_state(self.session_key(wi, si))
                    .is_some_and(|state| state.waiting_response)
            })
        })
    }

    /// A server removed project `path` (the assistant or a phone asked it to): drop its row,
    /// and for this computer remember it as removed, or the next save would bring it back.
    pub(crate) fn on_workspace_removed(&mut self, location: &str, local: bool) {
        // This app asked for it: the answer removes the row, with what the user agreed to lose.
        let asked_here = self.remote.asked.iter().any(
            |(asked, _)| matches!(asked, Asked::RemoveProject { root, .. } if root == location),
        );
        if asked_here {
            return;
        }
        if local {
            workspace_removal::unregister(&mut self.conv.settings, location);
        }
        match self
            .conv
            .workspaces
            .iter()
            .position(|w| w.root_path == location)
        {
            Some(wi) if !self.workspace_running(wi) => self.delete_workspace_removed_elsewhere(wi),
            _ => {}
        }
        if local {
            // Also when the row stays, so it is still there after a restart.
            self.sync_workspaces_to_settings();
        }
    }

    /// Workspace `wi` was removed by the assistant, a phone or a server, so nobody was asked
    /// about unsaved work in it here: with any, it stays until the user removes it.
    pub(super) fn delete_workspace_removed_elsewhere(&mut self, wi: usize) {
        if self.has_unsaved_work(wi) {
            let name = crate::theme::workspace_sidebar_label(&self.conv.workspaces[wi].root_path);
            self.conv.sidebar.notice = Some(format!(
                "\u{201c}{name}\u{201d} was removed elsewhere. It stays open here because it has \
                 unsaved files, an unsent message or a running program."
            ));
            return;
        }
        self.delete_workspace(wi);
    }

    /// Stop what runs in workspace `wi`, then move its folder to the Trash. A server ends a
    /// chat's turn a moment after it is asked to, so this may wait for it
    /// ([`Self::poll_trash_when_stopped`]).
    pub(super) fn stop_and_trash_project(&mut self, wi: usize, allow_unversioned: bool) {
        self.stop_workspace(wi);
        if self.workspace_running(wi) {
            let root = self.conv.workspaces[wi].root_path.clone();
            let name = crate::theme::workspace_sidebar_label(&root);
            self.conv.sidebar.notice = Some(format!(
                "Stopping the chats in \u{201c}{name}\u{201d} before moving it to the Trash\u{2026}"
            ));
            let agreed = self.unsaved_state(wi);
            self.conv.trash_when_stopped.retain(|w| w.root != root);
            self.conv.trash_when_stopped.push(TrashWhenStopped {
                root,
                allow_unversioned,
                agreed,
                until: Instant::now() + STOP_WAIT,
            });
            return;
        }
        self.remove_project(wi, true, allow_unversioned);
    }

    /// Go on with the removals that wait for their chats to stop. Called each frame.
    pub(crate) fn poll_trash_when_stopped(&mut self, ctx: &eframe::egui::Context) {
        for waiting in std::mem::take(&mut self.conv.trash_when_stopped) {
            let Some(wi) = self
                .conv
                .workspaces
                .iter()
                .position(|w| w.root_path == waiting.root)
            else {
                continue;
            };
            if self.workspace_running(wi) && Instant::now() < waiting.until {
                ctx.request_repaint_after(Duration::from_millis(100));
                self.conv.trash_when_stopped.push(waiting);
                continue;
            }
            self.conv.sidebar.notice = None;
            if self.has_new_unsaved_work(wi, waiting.agreed) {
                let name = crate::theme::workspace_sidebar_label(&waiting.root);
                self.conv.sidebar.notice = Some(format!(
                    "\u{201c}{name}\u{201d} was not deleted: it has new unsaved work since you \
                     confirmed."
                ));
                continue;
            }
            // Still running after the wait: this says so and keeps the project.
            self.remove_project(wi, true, waiting.allow_unversioned);
        }
    }

    /// The server moved the folder of project `root` to its Trash, as asked here. `agreed` is
    /// the unsaved work the dialog listed: anything newer keeps the project open.
    pub(super) fn on_project_trashed(&mut self, root: &str, agreed: u64) {
        let Some(wi) = self
            .conv
            .workspaces
            .iter()
            .position(|w| w.root_path == root)
        else {
            return;
        };
        if self.has_new_unsaved_work(wi, agreed) {
            self.delete_workspace_removed_elsewhere(wi);
        } else {
            self.delete_workspace(wi);
        }
    }

    /// Whether workspace `wi` holds unsaved files or messages other than those `agreed` to.
    fn has_new_unsaved_work(&self, wi: usize, agreed: u64) -> bool {
        let now = self.unsaved_state(wi);
        now != 0 && now != agreed
    }

    /// Identifies the unsaved files and unsent messages of workspace `wi`; 0 without any.
    fn unsaved_state(&self, wi: usize) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        let mut any = false;
        for document in self.documents_of(wi) {
            if !document.is_scratchpad && document.is_dirty() {
                any = true;
                (&document.path, &document.content).hash(&mut hasher);
            }
        }
        for (si, session) in self.conv.workspaces[wi].sessions.iter().enumerate() {
            let key = self.session_key(wi, si);
            if !self.chat_has_draft(key) {
                continue;
            }
            any = true;
            let composer = &self.conv.composer;
            let (text, images, texts) = if key == self.active_session_key() {
                (
                    &composer.input,
                    composer.pending_images.len(),
                    composer.pending_texts.len(),
                )
            } else {
                (
                    &session.input_text,
                    session.pending_images.len(),
                    session.pending_texts.len(),
                )
            };
            (&session.session_file, text, images, texts).hash(&mut hasher);
        }
        if any { hasher.finish().max(1) } else { 0 }
    }

    /// The local server registered project `path` (the assistant's `create_project`): show it,
    /// so the next save keeps it.
    pub(crate) fn on_workspace_added(&mut self, path: &str) {
        let path = crate::session_store::normalize_root(path);
        workspace_removal::forget_removed(&mut self.conv.settings, &path);
        if self.conv.workspaces.iter().any(|w| w.root_path == path) || !Path::new(&path).is_dir() {
            self.sync_workspaces_to_settings();
            return;
        }
        let sessions = Self::initial_workspace_sessions(&path, self.conn.no_session);
        self.conv.workspaces.push(super::state::Workspace {
            worktree: crate::git::worktree::info(Path::new(&path)),
            root_path: path,
            sessions,
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: Some(crate::settings::unix_now()),
        });
        // Its tabs, as for a project opened in the sidebar. Before the scratch workspace goes,
        // which shifts the indices.
        let added = self.conv.workspaces.len() - 1;
        self.layout_chats_loaded(added);
        if self.is_daemon_workspace(added) {
            self.remote_list_chats(added);
        }
        self.drop_scratch_workspace();
        self.sync_workspaces_to_settings();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with(name: &str) -> (OxiApp, String) {
        crate::secrets::use_mock_store();
        crate::app_dirs::isolate_config_dir(name);
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), name, "d");
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.canonicalize().unwrap().to_string_lossy().to_string();
        let mut app = OxiApp::new();
        app.conv.no_workspace = false;
        app.flow.sessions.clear();
        let workspace = app.active_workspace_mut();
        workspace.root_path = root.clone();
        workspace.worktree = None;
        workspace.active = 0;
        workspace.sessions = vec![OxiApp::blank_session("First")];
        app.conv.workspaces.truncate(1);
        app.conv.active_workspace = 0;
        (app, root)
    }

    #[test]
    fn removing_keeps_the_folder_and_hides_the_project_from_the_server_list() {
        let (mut app, root) = app_with("app-rm-keep");
        assert!(app.project_folder_deletable(0));
        app.remove_project(0, false, false);
        assert!(!app.conv.workspaces.iter().any(|w| w.root_path == root));
        assert!(Path::new(&root).is_dir());
        assert!(workspace_removal::is_removed(&app.conv.settings, &root));
        // Added again from the sidebar or by the assistant: listed again.
        app.on_workspace_added(&root);
        assert!(app.conv.workspaces.iter().any(|w| w.root_path == root));
        assert!(!workspace_removal::is_removed(&app.conv.settings, &root));
    }

    #[test]
    fn a_dirty_repository_is_not_deleted_and_stays_in_the_sidebar() {
        let (mut app, root) = app_with("app-rm-dirty");
        let out = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(out.status.success());
        std::fs::write(Path::new(&root).join("wip.txt"), "wip").unwrap();
        app.remove_project(0, true, true);
        assert!(Path::new(&root).join("wip.txt").is_file());
        assert!(app.conv.workspaces.iter().any(|w| w.root_path == root));
        let notice = app.conv.sidebar.notice.clone().unwrap_or_default();
        assert!(
            notice.contains("was not deleted") && notice.contains("uncommitted"),
            "{notice}"
        );
    }

    #[test]
    fn a_removal_elsewhere_keeps_a_project_with_an_unsent_message() {
        let (mut app, root) = app_with("app-rm-draft");
        app.conv.composer.input = "not sent yet".into();
        app.on_workspace_removed(&root, true);
        assert!(app.conv.workspaces.iter().any(|w| w.root_path == root));
        assert_eq!(app.conv.composer.input, "not sent yet");
        assert!(app.conv.sidebar.notice.is_some());
    }

    #[test]
    fn moving_to_the_trash_waits_for_a_chat_that_is_still_stopping() {
        let (mut app, root) = app_with("app-rm-wait");
        let ctx = eframe::egui::Context::default();
        let key = app.session_key(0, 0);
        app.run_state_mut(key).waiting_response = true;
        // As left by a stop the server has not carried out yet. Not a git repository and not
        // allowed as such, so the folder is never really trashed here.
        app.conv.trash_when_stopped.push(TrashWhenStopped {
            root,
            allow_unversioned: false,
            agreed: 0,
            until: Instant::now() + STOP_WAIT,
        });
        app.poll_trash_when_stopped(&ctx);
        assert_eq!(app.conv.trash_when_stopped.len(), 1, "still waiting");
        assert!(app.conv.sidebar.notice.is_none());

        app.run_state_mut(key).waiting_response = false;
        app.poll_trash_when_stopped(&ctx);
        assert!(app.conv.trash_when_stopped.is_empty());
        let notice = app.conv.sidebar.notice.clone().unwrap_or_default();
        assert!(notice.contains("not a git repository"), "{notice}");
    }

    #[test]
    fn a_message_typed_while_the_chats_stop_keeps_the_project() {
        let (mut app, root) = app_with("app-rm-typed");
        app.conv.composer.input = "the dialog said this goes".into();
        let agreed = app.unsaved_state(0);
        assert!(!app.has_new_unsaved_work(0, agreed));
        app.conv.composer.input = "typed since".into();
        // Allowed as an unversioned folder: only the new message keeps it from the Trash.
        app.conv.trash_when_stopped.push(TrashWhenStopped {
            root: root.clone(),
            allow_unversioned: true,
            agreed,
            until: Instant::now() + STOP_WAIT,
        });
        app.poll_trash_when_stopped(&eframe::egui::Context::default());
        assert!(Path::new(&root).is_dir());
        assert!(app.conv.workspaces.iter().any(|w| w.root_path == root));
        assert_eq!(app.conv.composer.input, "typed since");
        let notice = app.conv.sidebar.notice.clone().unwrap_or_default();
        assert!(notice.contains("new unsaved work"), "{notice}");
    }

    #[test]
    fn an_open_dialog_follows_its_project_when_another_one_goes() {
        use crate::app::state::ConfirmAction;
        let (mut app, first) = app_with("app-rm-dialog");
        let mut add = |name: &str| {
            let mut workspace = OxiApp::scratch_workspace();
            workspace.root_path = format!("/gone/{name}");
            workspace.sessions = vec![OxiApp::blank_session(name)];
            app.conv.workspaces.push(workspace);
        };
        add("second");
        add("third");
        let ask = |wi| ConfirmAction::DeleteWorkspace {
            wi,
            remove_folder: false,
        };
        app.conv.confirm_prompt = Some(ask(1));
        app.on_workspace_removed(&first, true);
        let Some(ConfirmAction::DeleteWorkspace { wi, .. }) = app.conv.confirm_prompt else {
            panic!("the dialog stays");
        };
        assert_eq!(app.conv.workspaces[wi].root_path, "/gone/second");

        app.drop_workspace(wi);
        assert!(app.conv.confirm_prompt.is_none(), "its project is gone");
    }

    #[test]
    fn a_project_added_by_the_assistant_has_its_tabs_at_once() {
        let (mut app, _) = app_with("app-add-one");
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "app-add", "d");
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.canonicalize().unwrap().to_string_lossy().to_string();
        app.on_workspace_added(&root);
        assert!(app.layouts.is_loaded(Path::new(&root)));
    }

    #[test]
    fn a_removal_on_the_local_server_drops_the_row_and_is_remembered() {
        let (mut app, root) = app_with("app-rm-note");
        app.on_workspace_removed(&root, true);
        assert!(!app.conv.workspaces.iter().any(|w| w.root_path == root));
        assert!(workspace_removal::is_removed(&app.conv.settings, &root));
    }
}
