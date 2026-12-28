//! Shared confirmation flow for destructive actions: one pending [`ConfirmAction`]
//! app-wide, rendered as a centered modal over everything (see `chrome::confirm_modal`).

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui;

use eframe::egui::RichText;

use crate::git::worktree::RemovalRisk;
use crate::theme::{FS_SMALL, FS_TINY, c_error_fg, c_text, c_text_muted, c_warning_fg};
use crate::ui::chrome::{ModalOutcome, confirm_modal};

use super::OxiApp;
use super::layout::ConfirmItem;
use super::rewind::RewindCheck;
use super::state::ConfirmAction;
use super::workspace_removal::RemovalStops;
use super::worktrees::WorktreeRiskCheck;

impl OxiApp {
    /// Queue a destructive action for confirmation. The modal renders on top of the
    /// whole window at the end of the frame.
    pub(crate) fn request_confirm(&mut self, mut action: ConfirmAction) {
        // Removing the work tree too is the default when nothing else in it would go: its
        // last chat, or the whole work tree workspace.
        let default_remove = match action {
            ConfirmAction::DeleteSession { wi, .. } => self
                .conv
                .workspaces
                .get(wi)
                .is_some_and(|w| w.worktree.is_some() && w.sessions.len() == 1),
            ConfirmAction::DeleteWorkspace { wi, .. } => self
                .conv
                .workspaces
                .get(wi)
                .is_some_and(|w| w.worktree.is_some()),
            _ => false,
        };
        if let Some(flag) = remove_worktree_flag(&mut action) {
            *flag = default_remove;
        }
        // Find out what removing the work tree would lose while the user reads the dialog.
        match action {
            ConfirmAction::DeleteSession { wi, .. }
            | ConfirmAction::DeleteWorkspace { wi, .. }
            | ConfirmAction::RemoveWorktree { wi } => self.start_worktree_risk_check(wi),
            _ => self.conv.worktree_risk = None,
        }
        self.conv.merge_check = match action {
            ConfirmAction::MergeWorktree { wi } => self.start_merge_check(wi),
            _ => None,
        };
        // And what deleting a project's folder would lose, in case the user ticks that.
        match action {
            ConfirmAction::DeleteWorkspace { wi, .. } => self.start_project_removal_check(wi),
            _ => self.conv.project_removal = None,
        }
        self.conv.rewind_check = None;
        if let ConfirmAction::Rewind {
            wi,
            si,
            index,
            ref mut restore_files,
        } = action
        {
            let ctx = self.conv.git_ctx.clone();
            let key = self.session_key(wi, si);
            self.start_rewind_check(&ctx, key, index);
            *restore_files = self
                .conv
                .rewind_check
                .as_ref()
                .is_some_and(|c| c.files.any());
        }
        self.conv.confirm_prompt = Some(action);
    }

    /// Workspace `gone` was removed, which shifts the ones after it: the open dialog stays on
    /// the workspace it names, and closes if that is the one that went.
    pub(super) fn confirm_after_workspace_removed(&mut self, gone: usize) {
        if let Some(check) = &mut self.conv.rewind_check
            && check.key.workspace_idx > gone
        {
            check.key.workspace_idx -= 1;
        }
        let Some(wi) = self
            .conv
            .confirm_prompt
            .as_mut()
            .and_then(ConfirmAction::workspace_mut)
        else {
            return;
        };
        if *wi > gone {
            *wi -= 1;
        } else if *wi == gone {
            self.conv.confirm_prompt = None;
            self.conv.worktree_risk = None;
            self.conv.merge_check = None;
            self.conv.project_removal = None;
            self.conv.rewind_check = None;
        }
    }

    /// True while the confirmation modal is up — used to suppress Enter-to-send in
    /// the composer, which would otherwise fire together with Enter-to-confirm.
    pub(crate) fn confirm_prompt_open(&self) -> bool {
        self.conv.confirm_prompt.is_some() || self.conv.editor.prompt.is_some()
    }

    /// True while any modal dialog covers the window so global shortcuts, Escape, and composer
    /// keys never leak behind an active dialog.
    pub(crate) fn any_modal_open(&self, ctx: &egui::Context) -> bool {
        self.confirm_prompt_open()
            || self.conv.settings_page.connectors.has_install_modal()
            || self.remote.dialog.is_some()
            || self.conv.sidebar.renaming_server.is_some()
            || self.conv.setup_script_editor.is_some()
            || self.conv.worktree_dialog.is_some()
            || self.pull_requests.dialog.is_some()
            || self.conv.import_sessions.is_some()
            || self.remote.admin.terminal_job.is_some()
            || self.conv.comment_draft.is_some()
            || crate::ui::chrome::modal_shown_recently(ctx)
    }

    /// Whether a dialog, a picker or the shortcuts sheet is open: nothing else may open over it.
    pub(crate) fn dialog_or_picker_open(&self, ctx: &egui::Context) -> bool {
        self.any_modal_open(ctx)
            || self.conv.editor.file_picker_open
            || self.conv.shortcuts_query.is_some()
    }

    pub(crate) fn render_confirm_prompt(&mut self, ctx: &egui::Context) {
        let Some(action) = self.conv.confirm_prompt.clone() else {
            return;
        };
        self.poll_worktree_risk();
        if self
            .conv
            .merge_check
            .as_mut()
            .is_some_and(|check| !check.poll())
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.poll_project_removal_check();
        self.poll_rewind_check();

        let (title, body, note, confirm_label) = self.confirm_texts(&action);
        let option_label = self.confirm_option_label(&action);
        let mut option_value = matches!(
            action,
            ConfirmAction::DeleteSession {
                remove_worktree: true,
                ..
            } | ConfirmAction::DeleteWorkspace {
                remove_folder: true,
                ..
            } | ConfirmAction::Rewind {
                restore_files: true,
                ..
            }
        );
        let rewind = self.conv.rewind_check.take().filter(|c| match action {
            ConfirmAction::Rewind { wi, si, index, .. } => {
                c.key == self.session_key(wi, si) && c.index == index
            }
            _ => false,
        });
        let rewind_ready =
            |restore: bool| !restore || rewind.as_ref().is_some_and(|c| c.files_ready());
        let worktree_option = match action {
            ConfirmAction::DeleteSession { .. } => true,
            ConfirmAction::DeleteWorkspace { wi, .. } => self
                .conv
                .workspaces
                .get(wi)
                .is_some_and(|w| w.worktree.is_some()),
            _ => false,
        };
        // The checkbox of a project (not a work tree) moves its folder to the Trash.
        let project_option =
            matches!(action, ConfirmAction::DeleteWorkspace { .. }) && !worktree_option;
        let removes_worktree = matches!(action, ConfirmAction::RemoveWorktree { .. })
            || (worktree_option && option_value && option_label.is_some());
        let check_root = match action {
            ConfirmAction::DeleteSession { wi, .. }
            | ConfirmAction::DeleteWorkspace { wi, .. }
            | ConfirmAction::RemoveWorktree { wi } => {
                self.conv.workspaces.get(wi).map(|w| w.root_path.clone())
            }
            _ => None,
        };
        let mut check = self
            .conv
            .worktree_risk
            .take()
            .filter(|c| Some(&c.root) == check_root.as_ref());
        let unsaved_files = self.unsaved_files_removed_by(&action);
        let stops = self.removal_stops_of(&action);
        let mut project = self
            .conv
            .project_removal
            .take()
            .filter(|c| Some(&c.root) == check_root.as_ref());
        let restores_files = matches!(action, ConfirmAction::Rewind { .. }) && option_value;
        let deletes_folder = project_option && option_value && option_label.is_some();
        let confirm_enabled = (!removes_worktree
            || check.as_ref().is_some_and(|c| c.allows_removal()))
            && (!deletes_folder || project.as_ref().is_some_and(|c| c.allows_trash()))
            && rewind_ready(restores_files && option_label.is_some())
            && (!matches!(action, ConfirmAction::MergeWorktree { .. })
                || self
                    .conv
                    .merge_check
                    .as_ref()
                    .is_some_and(|check| check.agreed().is_some()));
        let outcome = confirm_modal(
            ctx,
            "app_confirm_prompt",
            &title,
            &body,
            note.as_deref(),
            |ui| {
                if let Some(label) = option_label.as_deref() {
                    ui.add_space(10.0);
                    crate::ui::chrome::checkbox(
                        ui,
                        &mut option_value,
                        RichText::new(label).size(FS_SMALL).color(c_text()),
                    );
                }
                if let Some(rewind) = rewind.as_ref() {
                    render_rewind_files(ui, rewind, option_value);
                    return;
                }
                // Deleting a chat drops its workspace only with the work tree.
                let drops_workspace = !matches!(action, ConfirmAction::DeleteSession { .. })
                    || (option_value && option_label.is_some());
                if drops_workspace && !unsaved_files.is_empty() {
                    render_unsaved_files(ui, &unsaved_files);
                }
                if drops_workspace && !stops.is_empty() {
                    render_removal_stops(ui, &stops);
                }
                let removing = matches!(action, ConfirmAction::RemoveWorktree { .. })
                    || (worktree_option && option_value && option_label.is_some());
                if removing && let Some(check) = check.as_mut() {
                    render_worktree_risk(ui, check);
                }
                if project_option && option_value && option_label.is_some() {
                    render_project_removal(ui, project.as_mut());
                }
            },
            &confirm_label,
            confirm_enabled,
        );
        if check.as_ref().is_some_and(|c| c.result.is_none())
            || project.as_ref().is_some_and(|c| c.result.is_none())
            || rewind
                .as_ref()
                .is_some_and(|c| c.plan.is_none() && !c.files.turns.is_empty())
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let options = check.as_ref().map(|c| c.options()).unwrap_or_default();
        let allow_unversioned = project.as_ref().is_some_and(|c| c.allow_unversioned);
        self.conv.worktree_risk = check;
        self.conv.project_removal = project;
        self.conv.rewind_check = rewind;
        if let Some(flag) = self.conv.confirm_prompt.as_mut().and_then(option_flag) {
            *flag = option_value && option_label.is_some();
        }
        match outcome {
            ModalOutcome::Open => {}
            ModalOutcome::Cancelled => {
                self.conv.confirm_prompt = None;
                self.conv.worktree_risk = None;
                self.conv.merge_check = None;
                self.conv.project_removal = None;
                self.conv.rewind_check = None;
            }
            ModalOutcome::Confirmed => {
                if let Some(action) = self.conv.confirm_prompt.take() {
                    self.conv.worktree_risk = None;
                    self.conv.project_removal = None;
                    self.conv.rewind_check = None;
                    self.execute_confirmed(ctx, action, options, allow_unversioned);
                }
            }
        }
    }

    /// Removes project `wi`, stopping what runs in it, and keeps it off the lists of the phone
    /// app and the assistant, which show folders with chats too. Its folder stays.
    fn remove_project_from_oxi(&mut self, wi: usize) {
        let Some(root) = self.conv.workspaces.get(wi).map(|w| w.root_path.clone()) else {
            return;
        };
        self.remove_workspace(wi);
        if crate::remote::is_remote(&root)
            || self.conv.workspaces.iter().any(|w| w.root_path == root)
        {
            return;
        }
        crate::workspace_removal::unregister(&mut self.conv.settings, &root);
        self.sync_workspaces_to_settings();
    }

    /// The unsaved files open in the workspaces the action would remove.
    fn unsaved_files_removed_by(&self, action: &ConfirmAction) -> Vec<std::path::PathBuf> {
        match action {
            ConfirmAction::DeleteSession { wi, .. }
            | ConfirmAction::DeleteWorkspace { wi, .. }
            | ConfirmAction::RemoveWorktree { wi } => self.unsaved_files_in_workspace(*wi),
            ConfirmAction::RemoveServer { host } => (0..self.conv.workspaces.len())
                .filter(|&wi| {
                    crate::remote::host_of(&self.conv.workspaces[wi].root_path)
                        == Some(host.as_str())
                })
                .flat_map(|wi| self.unsaved_files_in_workspace(wi))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// What removing the workspace the action removes stops: its running chats (but the one a
    /// Delete removes anyway) and terminal programs.
    fn removal_stops_of(&self, action: &ConfirmAction) -> RemovalStops {
        match *action {
            ConfirmAction::DeleteSession { wi, si, .. } => self.removal_stops(wi, Some(si)),
            ConfirmAction::DeleteWorkspace { wi, .. } | ConfirmAction::RemoveWorktree { wi } => {
                self.removal_stops(wi, None)
            }
            _ => RemovalStops::default(),
        }
    }

    /// Checkbox offered next to the action, if any: deleting a chat in a work tree can take
    /// the work tree with it, unless another of its chats is still running; so can removing
    /// the work tree workspace, which stops its running chats.
    fn confirm_option_label(&self, action: &ConfirmAction) -> Option<String> {
        if let ConfirmAction::Rewind { .. } = action {
            let check = self.conv.rewind_check.as_ref()?;
            if !check.files.any() {
                return None;
            }
            return Some(match check.files.files {
                0 => "Also restore the files these responses changed".to_string(),
                1 => "Also restore the 1 file these responses changed".to_string(),
                n => format!("Also restore the {n} files these responses changed"),
            });
        }
        if let ConfirmAction::DeleteWorkspace { wi, .. } = action {
            let workspace = self.conv.workspaces.get(*wi)?;
            let Some(info) = workspace.worktree.as_ref() else {
                if !self.project_folder_deletable(*wi) {
                    return None;
                }
                return Some(match crate::remote::host_of(&workspace.root_path) {
                    Some(host) => format!("Also move its folder to the Trash on {host}"),
                    None => "Also move its folder to the Trash".to_string(),
                });
            };
            let (branch, deleted) = self.removed_branch(*wi, info);
            return Some(if deleted {
                format!("Also delete the work tree folder and branch \u{201c}{branch}\u{201d}")
            } else {
                format!(
                    "Also delete the work tree folder (branch \u{201c}{branch}\u{201d} is kept)"
                )
            });
        }
        let ConfirmAction::DeleteSession { wi, si, .. } = action else {
            return None;
        };
        let workspace = self.conv.workspaces.get(*wi)?;
        let info = workspace.worktree.as_ref()?;
        let others = workspace.sessions.len().saturating_sub(1);
        if (0..workspace.sessions.len()).any(|i| i != *si && self.session_row_is_running(*wi, i)) {
            return None;
        }
        let name = self.worktree_name(*wi);
        let chats = match others {
            0 => String::new(),
            1 => " and its other chat".into(),
            n => format!(" and its {n} other chats"),
        };
        let (branch, deleted) = self.removed_branch(*wi, info);
        let branch = match (branch == name, deleted) {
            (true, true) => String::new(),
            (false, true) => format!(" (branch {branch})"),
            (_, false) => format!(" (branch {branch} is kept)"),
        };
        Some(format!(
            "Also remove the work tree \u{201c}{name}\u{201d}{branch}{chats}"
        ))
    }

    /// The branch checked out in work tree `wi`, and whether removing the work tree deletes it:
    /// from the check behind the dialog, once it is done.
    fn removed_branch(
        &self,
        wi: usize,
        info: &crate::git::worktree::WorktreeInfo,
    ) -> (String, bool) {
        let checked = self
            .conv
            .worktree_risk
            .as_ref()
            .filter(|check| check.root == self.conv.workspaces[wi].root_path)
            .and_then(|check| Some((check.result.as_ref()?.as_ref().ok()?, check.keep_branch)));
        match checked {
            Some((risk, keep)) => (risk.branch.clone(), risk.owns_branch && !keep),
            None => (info.branch.clone(), info.owns_branch()),
        }
    }

    /// The merge prompt: where the work goes and how many commits come with it.
    fn merge_texts(&self, wi: usize) -> (String, String, Option<String>, String) {
        let started_from = self
            .conv
            .workspaces
            .get(wi)
            .and_then(|w| w.worktree.as_ref()?.record.started_from.clone())
            .unwrap_or_default();
        let result = self
            .conv
            .merge_check
            .as_ref()
            .and_then(|check| check.result.as_ref());
        let (title, body) = match result {
            None => (
                "Merge work tree?".to_string(),
                "Counting the commits it would bring\u{2026}".to_string(),
            ),
            Some(Err(e)) => (
                "Merge work tree?".to_string(),
                format!("Could not find out what merging brings: {e}"),
            ),
            Some(Ok(preview)) => {
                let target = match preview.target.as_str() {
                    // On no branch.
                    "HEAD" => "the main checkout".to_string(),
                    branch => format!("\u{201c}{branch}\u{201d}"),
                };
                let commits = match (preview.commits, preview.uncommitted) {
                    (0, false) => {
                        return (
                            "Nothing to merge".to_string(),
                            format!("{target} already contains this work."),
                            None,
                            "Merge".to_string(),
                        );
                    }
                    (0, true) => "its uncommitted changes, as 1 commit,".to_string(),
                    (n, false) => plural(n, "commit", "commits"),
                    (n, true) => format!(
                        "{} and its uncommitted changes, as 1 more,",
                        plural(n, "commit", "commits")
                    ),
                };
                (
                    format!("Merge into {target}?"),
                    format!(
                        "\u{201c}{}\u{201d} started from \u{201c}{started_from}\u{201d}. Merging \
                         it brings {commits} into {target}.",
                        self.worktree_name(wi)
                    ),
                )
            }
        };
        (title, body, None, "Merge".to_string())
    }

    pub(super) fn confirm_texts(
        &self,
        action: &ConfirmAction,
    ) -> (String, String, Option<String>, String) {
        match action {
            ConfirmAction::DeleteSession {
                wi,
                si,
                remove_worktree,
            } => {
                let name = self
                    .conv
                    .workspaces
                    .get(*wi)
                    .and_then(|w| w.sessions.get(*si))
                    .map(|s| s.title.clone())
                    .unwrap_or_else(|| "this chat".to_string());
                let body = if *remove_worktree {
                    format!(
                        "\u{201c}{name}\u{201d} and its history will be deleted, together with \
                         the work tree."
                    )
                } else {
                    format!("\u{201c}{name}\u{201d} and its history will be deleted.")
                };
                (
                    "Delete chat?".to_string(),
                    body,
                    Some("This action cannot be undone.".to_string()),
                    "Delete".to_string(),
                )
            }
            ConfirmAction::DeleteWorkspace { wi, remove_folder } => {
                let workspace = self.conv.workspaces.get(*wi);
                let name = workspace
                    .map(|_| self.workspace_name(*wi))
                    .unwrap_or_else(|| "this project".to_string());
                let project = workspace.is_some_and(|w| w.worktree.is_none());
                let host = workspace.and_then(|w| crate::remote::host_of(&w.root_path));
                if project && *remove_folder {
                    return (
                        "Delete project?".to_string(),
                        format!(
                            "\u{201c}{name}\u{201d} will be removed from oxi and its folder \
                             moved to the Trash{}. Its chats are kept: put the folder back and \
                             add it again to see them.",
                            host.map(|h| format!(" on {h}")).unwrap_or_default()
                        ),
                        None,
                        "Move to Trash".to_string(),
                    );
                }
                if project && host.is_none() {
                    return (
                        "Remove project?".to_string(),
                        format!(
                            "\u{201c}{name}\u{201d} will be removed from oxi: the sidebar, the \
                             phone app and the assistant stop listing it. Files on disk are \
                             kept; add the folder again to see its chats."
                        ),
                        None,
                        "Remove".to_string(),
                    );
                }
                if *remove_folder {
                    return (
                        "Remove work tree?".to_string(),
                        format!(
                            "\u{201c}{name}\u{201d} will be removed from the sidebar, and its \
                             work tree deleted."
                        ),
                        Some("This action cannot be undone.".to_string()),
                        "Remove".to_string(),
                    );
                }
                (
                    "Remove from sidebar?".to_string(),
                    format!(
                        "\u{201c}{name}\u{201d} will be removed from the sidebar. Files on \
                         disk are kept; re-add the folder to see its chats again."
                    ),
                    None,
                    "Remove".to_string(),
                )
            }
            ConfirmAction::RemoveWorktree { wi } => {
                let info = self
                    .conv
                    .workspaces
                    .get(*wi)
                    .and_then(|w| w.worktree.as_ref());
                let body = match info {
                    Some(info) => {
                        let name = self.worktree_name(*wi);
                        let (branch, deleted) = self.removed_branch(*wi, info);
                        format!(
                            "The work tree \u{201c}{name}\u{201d} will be deleted{} \
                             \u{201c}{branch}\u{201d}{}.",
                            if deleted {
                                ", with its branch"
                            } else {
                                ". Its branch"
                            },
                            if deleted { "" } else { " is kept" },
                        )
                    }
                    None => "The work tree will be deleted.".to_string(),
                };
                (
                    "Remove work tree?".to_string(),
                    body,
                    Some("This action cannot be undone.".to_string()),
                    "Remove".to_string(),
                )
            }
            ConfirmAction::MergeWorktree { wi } => self.merge_texts(*wi),
            ConfirmAction::ContinueInProject { wi, .. } => self.continue_in_project_texts(*wi),
            ConfirmAction::Rewind { wi, si, index, .. } => {
                let later = self
                    .conv
                    .workspaces
                    .get(*wi)
                    .and_then(|w| w.sessions.get(*si))
                    .map_or(0, |s| s.messages.len().saturating_sub(*index + 1));
                (
                    "Rewind chat?".to_string(),
                    format!(
                        "The chat goes back to before this message: it and {} after it are \
                         removed, and the message returns to the composer to edit and send again.",
                        if later == 1 {
                            "the reply".to_string()
                        } else {
                            format!("{later} messages")
                        }
                    ),
                    None,
                    "Rewind".to_string(),
                )
            }
            ConfirmAction::GitDiscard { paths } => {
                let body = if let [path] = paths.as_slice() {
                    format!("This will permanently discard changes in {path}.")
                } else {
                    format!(
                        "This will permanently discard changes in {} files.",
                        paths.len()
                    )
                };
                (
                    "Discard changes?".to_string(),
                    body,
                    Some("This action cannot be undone.".to_string()),
                    "Discard".to_string(),
                )
            }
            ConfirmAction::GitForceDeleteBranch { name } => (
                "Delete unmerged branch?".to_string(),
                format!(
                    "\u{201c}{name}\u{201d} has commits that are not in the current branch \
                     or its upstream. Deleting it drops them."
                ),
                Some("This action cannot be undone.".to_string()),
                "Delete".to_string(),
            ),
            ConfirmAction::DeleteLocalModel { id } => (
                "Delete model?".to_string(),
                format!("{id} will be deleted from disk."),
                None,
                "Delete".to_string(),
            ),
            ConfirmAction::DeleteRemoteModel { id, .. } => (
                "Delete remote model?".to_string(),
                format!("{id} will be deleted from the SSH host."),
                None,
                "Delete".to_string(),
            ),
            ConfirmAction::DeleteVoiceModel { id } => (
                "Delete voice model?".to_string(),
                format!("{id} will be deleted from disk."),
                None,
                "Delete".to_string(),
            ),
            ConfirmAction::ReplaceInFiles { matches, files } => (
                "Replace in files?".to_string(),
                format!(
                    "Replace {matches} {} in {files} {}. Files open in the editor are changed \
                     there and left unsaved; the others are written to disk.",
                    if *matches == 1 { "match" } else { "matches" },
                    if *files == 1 { "file" } else { "files" },
                ),
                Some("Files written to disk cannot be restored with Undo.".to_string()),
                "Replace".to_string(),
            ),
            ConfirmAction::RemoveServer { host } => {
                let name = self.conv.servers.display_name(host);
                let folders = self
                    .conv
                    .workspaces
                    .iter()
                    .filter(|w| crate::remote::host_of(&w.root_path) == Some(host.as_str()))
                    .count();
                let folder_note = match folders {
                    0 => String::new(),
                    1 => " Its 1 folder will also be removed from the sidebar.".to_string(),
                    n => format!(" Its {n} folders will also be removed from the sidebar."),
                };
                (
                    format!("Remove server \u{201c}{name}\u{201d}?"),
                    format!(
                        "Disconnects from {host} and removes it from your server list.{folder_note} \
                         Files and chats on the server are kept."
                    ),
                    None,
                    "Remove".to_string(),
                )
            }
            ConfirmAction::CloseTabs { wi, confirm } => {
                // Terminals alone get 18's wording; chats, files and bulk closes, 10's and 11's.
                let terminals_only = confirm.archives.is_empty()
                    && confirm
                        .items
                        .iter()
                        .all(|item| matches!(item, ConfirmItem::RunningTerminal(_)));
                if terminals_only {
                    close_terminals_texts(confirm.items.len())
                } else {
                    self.close_confirm_texts(*wi, confirm)
                }
            }
            ConfirmAction::RestartTerminal { .. } => (
                "Restart terminal?".to_string(),
                "A program is still running in this terminal. Restarting the shell stops it."
                    .to_string(),
                None,
                "Restart".to_string(),
            ),
        }
    }

    fn execute_confirmed(
        &mut self,
        ctx: &egui::Context,
        action: ConfirmAction,
        worktree: crate::git::worktree::RemoveOptions,
        allow_unversioned: bool,
    ) {
        match action {
            ConfirmAction::DeleteSession {
                wi,
                si,
                remove_worktree,
            } => {
                // History deletes chats of any worktree; the sidebar, those of the active one.
                // The work tree goes only with its chat: a chat that started a turn meanwhile
                // stays.
                if self.delete_chat(self.session_key(wi, si)) && remove_worktree {
                    self.remove_worktree(wi, worktree);
                }
            }
            ConfirmAction::DeleteWorkspace { wi, remove_folder } => {
                let is_worktree = self
                    .conv
                    .workspaces
                    .get(wi)
                    .is_some_and(|w| w.worktree.is_some());
                match (is_worktree, remove_folder) {
                    (true, true) => self.remove_worktree(wi, worktree),
                    (true, false) => self.remove_workspace(wi),
                    // The dialog named what these stop.
                    (false, true) => self.stop_and_trash_project(wi, allow_unversioned),
                    (false, false) => self.remove_project_from_oxi(wi),
                }
            }
            ConfirmAction::RemoveWorktree { wi } => self.remove_worktree(wi, worktree),
            ConfirmAction::MergeWorktree { wi } => {
                let agreed = self.conv.merge_check.take();
                if let Some(agreed) = agreed.as_ref().and_then(|check| check.agreed()) {
                    self.merge_worktree(wi, Some(agreed.clone()));
                }
            }
            ConfirmAction::ContinueInProject { wi, si } => {
                let key = self.session_key(wi, si);
                self.agree_to_project_folder(key);
                self.send_message_for(key, false);
            }
            ConfirmAction::Rewind {
                wi,
                si,
                index,
                restore_files,
            } => {
                let key = self.session_key(wi, si);
                self.start_rewind(ctx, key, index, restore_files);
            }
            ConfirmAction::GitDiscard { paths } => {
                self.request(crate::git::GitOp::Discard(paths));
            }
            ConfirmAction::GitForceDeleteBranch { name } => {
                self.request(crate::git::GitOp::DeleteBranch { name, force: true });
            }
            ConfirmAction::DeleteLocalModel { id } => {
                if let Err(e) = crate::local_models::remove_downloaded(&id) {
                    self.conv.local_models.runtime_status = Some(format!("Delete failed: {e}"));
                }
                self.conv.local_models.downloaded = crate::local_models::load_manifest().models;
            }
            ConfirmAction::DeleteRemoteModel { id, path } => {
                self.spawn_remote_model_delete(ctx, id, path);
            }
            ConfirmAction::DeleteVoiceModel { id } => {
                if let Err(e) = crate::voice_models::remove_downloaded(&id) {
                    self.conv.voice_ui.download_error = Some(format!("Delete failed: {e}"));
                }
                self.conv.voice_ui.downloaded = crate::voice_models::load_manifest().models;
                if self.conv.settings.dictation.model_id.as_deref() == Some(id.as_str()) {
                    self.conv.settings.dictation.model_id = None;
                }
            }
            ConfirmAction::ReplaceInFiles { .. } => self.replace_in_files(),
            ConfirmAction::RemoveServer { host } => self.remove_saved_server(&host),
            ConfirmAction::CloseTabs { wi, confirm } => self.close_tabs(wi, confirm.then),
            ConfirmAction::RestartTerminal { wi, tab } => self.restart_terminal_tab(ctx, wi, tab),
        }
    }
}

/// The prompt before closing `terminals` terminal tabs that run a program.
fn close_terminals_texts(terminals: usize) -> (String, String, Option<String>, String) {
    let body = if terminals == 1 {
        "A program is still running in this terminal. Closing the tab stops it.".to_string()
    } else {
        format!("Programs are still running in {terminals} terminals. Closing stops them.")
    };
    (
        "Close terminal?".to_string(),
        body,
        None,
        "Close".to_string(),
    )
}

/// The "also remove the work tree" flag of actions that offer it.
fn remove_worktree_flag(action: &mut ConfirmAction) -> Option<&mut bool> {
    match action {
        ConfirmAction::DeleteSession {
            remove_worktree, ..
        }
        | ConfirmAction::DeleteWorkspace {
            remove_folder: remove_worktree,
            ..
        } => Some(remove_worktree),
        _ => None,
    }
}

/// The checkbox value of actions that offer one.
fn option_flag(action: &mut ConfirmAction) -> Option<&mut bool> {
    match action {
        ConfirmAction::Rewind { restore_files, .. } => Some(restore_files),
        other => remove_worktree_flag(other),
    }
}

/// What deleting the project's folder would lose, and the choice to delete a folder outside git.
fn render_project_removal(
    ui: &mut egui::Ui,
    check: Option<&mut super::project_removal::ProjectRemovalCheck>,
) {
    ui.add_space(8.0);
    let note = |ui: &mut egui::Ui, text: String, color: egui::Color32| {
        ui.label(RichText::new(text).size(FS_SMALL).color(color));
    };
    let Some(check) = check else {
        note(ui, "Could not check the folder.".into(), c_error_fg());
        return;
    };
    match &check.result {
        None => {
            ui.horizontal(|ui| {
                crate::theme::small_spinner(ui);
                note(
                    ui,
                    "Checking the folder for work that exists only there\u{2026}".into(),
                    c_text_muted(),
                );
            });
        }
        Some(Err(e)) => note(ui, format!("Could not check the folder: {e}"), c_error_fg()),
        Some(Ok(found)) if !found.allows_trash() => {
            note(ui, "The folder can't be deleted:".into(), c_error_fg());
            for reason in &found.blockers {
                note(ui, format!("\u{2022} {reason}"), c_error_fg());
            }
            note(
                ui,
                "Commit and push first, or remove the project from oxi only.".into(),
                c_text_muted(),
            );
        }
        Some(Ok(found)) if found.unversioned => {
            note(
                ui,
                "This folder is not a git repository: nothing else keeps a copy of its files."
                    .into(),
                c_warning_fg(),
            );
            crate::ui::chrome::checkbox(
                ui,
                &mut check.allow_unversioned,
                RichText::new("Move it to the Trash anyway")
                    .size(FS_SMALL)
                    .color(c_text()),
            );
        }
        Some(Ok(_)) => note(
            ui,
            "Git reports no pending changes or unpushed branch commits. Ignored files will move too.".into(),
            c_text_muted(),
        ),
    }
}

/// What restoring the files of a rewind does, and why it can't when it can't.
fn render_rewind_files(ui: &mut egui::Ui, check: &RewindCheck, restore: bool) {
    let note = |ui: &mut egui::Ui, text: String, color: egui::Color32| {
        ui.add_space(6.0);
        ui.label(RichText::new(text).size(FS_TINY).color(color));
    };
    if check.files.unrestorable > 0 {
        note(
            ui,
            format!(
                "{} changed files with no snapshot to restore from; those changes stay.",
                if check.files.unrestorable == 1 {
                    "1 later response".to_string()
                } else {
                    format!("{} later responses", check.files.unrestorable)
                }
            ),
            c_warning_fg(),
        );
    }
    if !restore || check.files.turns.is_empty() {
        return;
    }
    match &check.plan {
        None => {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                crate::theme::small_spinner(ui);
                ui.label(
                    RichText::new("Checking the files for later edits\u{2026}")
                        .size(FS_TINY)
                        .color(c_text_muted()),
                );
            });
        }
        Some(Err(e)) => note(
            ui,
            format!("The files can't be restored: {e}"),
            c_error_fg(),
        ),
        Some(Ok(plan)) if !plan.conflicts.is_empty() => note(
            ui,
            format!(
                "Changed since, so restoring would overwrite them: {}. Rewind the chat only, \
                 or undo those edits first.",
                names(&plan.conflicts)
            ),
            c_error_fg(),
        ),
        Some(Ok(plan)) => note(
            ui,
            format!(
                "{} back to how {} before this message: {}.",
                plural(plan.paths.len(), "file goes", "files go"),
                if plan.paths.len() == 1 {
                    "it was"
                } else {
                    "they were"
                },
                names(&plan.paths)
            ),
            c_text_muted(),
        ),
    }
}

/// The open files whose unsaved changes removing a workspace drops.
fn render_unsaved_files(ui: &mut egui::Ui, files: &[std::path::PathBuf]) {
    ui.add_space(8.0);
    ui.label(
        RichText::new(format!(
            "{} unsaved changes that will be lost:",
            plural(files.len(), "open file has", "open files have")
        ))
        .size(FS_SMALL)
        .color(c_warning_fg()),
    );
    egui::ScrollArea::vertical()
        .id_salt("confirm_unsaved_files")
        .max_height(120.0)
        .show_in_padding(ui, crate::ui::chrome::MODAL_PADDING, |ui| {
            for path in files {
                ui.label(
                    RichText::new(path.display().to_string())
                        .size(FS_TINY)
                        .color(c_text()),
                );
            }
        });
}

/// The chats and terminal programs removing a workspace stops.
fn render_removal_stops(ui: &mut egui::Ui, stops: &RemovalStops) {
    ui.add_space(8.0);
    ui.label(
        RichText::new("Removing it stops:")
            .size(FS_SMALL)
            .color(c_warning_fg()),
    );
    let line = |ui: &mut egui::Ui, text: String| {
        ui.label(
            RichText::new(format!("\u{2022} {text}"))
                .size(FS_TINY)
                .color(c_text()),
        );
    };
    if !stops.chats.is_empty() {
        let titles: Vec<String> = stops
            .chats
            .iter()
            .map(|title| format!("\u{201c}{title}\u{201d}"))
            .collect();
        line(
            ui,
            format!(
                "{}: {}",
                plural(titles.len(), "running chat", "running chats"),
                names(&titles)
            ),
        );
    }
    if stops.terminals > 0 {
        line(
            ui,
            format!(
                "the {} running in {}",
                if stops.terminals == 1 {
                    "program"
                } else {
                    "programs"
                },
                plural(stops.terminals, "terminal", "terminals")
            ),
        );
    }
}

/// Names listed per kind of lost work before "and N more".
const RISK_NAMES_SHOWN: usize = 4;

fn names(items: &[String]) -> String {
    let mut shown = items
        .iter()
        .take(RISK_NAMES_SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > RISK_NAMES_SHOWN {
        shown.push_str(&format!(", and {} more", items.len() - RISK_NAMES_SHOWN));
    }
    shown
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What deleting the work tree loses, with the explicit choices to keep the branch or to
/// delete anyway.
fn render_worktree_risk(ui: &mut egui::Ui, check: &mut WorktreeRiskCheck) {
    ui.add_space(8.0);
    let risk = match &check.result {
        None => {
            ui.horizontal(|ui| {
                crate::theme::small_spinner(ui);
                ui.label(
                    RichText::new("Checking the work tree for unsaved work\u{2026}")
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                );
            });
            return;
        }
        Some(Err(e)) => {
            ui.label(
                RichText::new(format!("Could not check what would be lost: {e}"))
                    .size(FS_SMALL)
                    .color(c_error_fg()),
            );
            crate::ui::chrome::checkbox(
                ui,
                &mut check.force,
                RichText::new("Delete the work tree anyway")
                    .size(FS_SMALL)
                    .color(c_text()),
            );
            return;
        }
        Some(Ok(risk)) => risk.clone(),
    };
    if !risk.loses_files() && !risk.loses_commits() {
        ui.label(
            RichText::new(
                "Nothing would be lost: no uncommitted files, and every commit of the branch \
                 is on another branch.",
            )
            .size(FS_SMALL)
            .color(c_text_muted()),
        );
        return;
    }
    let commits_lost = risk.loses_commits() && (!check.keep_branch || risk.detached);
    if risk.loses_files() || commits_lost {
        ui.label(
            RichText::new("Deleting it loses:")
                .size(FS_SMALL)
                .color(c_warning_fg()),
        );
    }
    let line = |ui: &mut egui::Ui, text: String| {
        ui.label(
            RichText::new(format!("\u{2022} {text}"))
                .size(FS_TINY)
                .color(c_text()),
        );
    };
    if !risk.modified.is_empty() {
        line(
            ui,
            format!(
                "{} with uncommitted changes: {}",
                plural(risk.modified.len(), "file", "files"),
                names(&risk.modified)
            ),
        );
    }
    if !risk.untracked.is_empty() {
        line(
            ui,
            format!(
                "{}: {}",
                plural(risk.untracked.len(), "untracked file", "untracked files"),
                names(&risk.untracked)
            ),
        );
    }
    if commits_lost {
        line(ui, unmerged_line(&risk));
    }
    if risk.loses_commits() && !risk.detached {
        ui.add_space(4.0);
        crate::ui::chrome::checkbox(
            ui,
            &mut check.keep_branch,
            RichText::new(format!(
                "Keep the branch \u{201c}{}\u{201d} and its commits",
                risk.branch
            ))
            .size(FS_SMALL)
            .color(c_text()),
        );
        if check.keep_branch {
            ui.label(
                RichText::new(format!("Kept: {}", unmerged_line(&risk)))
                    .size(FS_TINY)
                    .color(c_text_muted()),
            );
        }
    }
    if risk.blocks(check.options()) {
        ui.add_space(4.0);
        crate::ui::chrome::checkbox(
            ui,
            &mut check.force,
            RichText::new("Delete anyway and lose the work listed above")
                .size(FS_SMALL)
                .color(c_text()),
        );
    } else {
        check.force = false;
    }
}

fn unmerged_line(risk: &RemovalRisk) -> String {
    let count = if risk.more_unmerged {
        format!("{}+ commits", risk.unmerged.len())
    } else {
        plural(risk.unmerged.len(), "commit", "commits")
    };
    let place = if risk.detached {
        "on a detached HEAD".to_string()
    } else {
        format!("only on \u{201c}{}\u{201d}", risk.branch)
    };
    format!("{count} {place}: {}", names(&risk.unmerged))
}
