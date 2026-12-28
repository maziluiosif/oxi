//! Orchestrator worker spawning, admission and follow-ups, worktree preparation, merge/discard
//! handoff, and cleanup on lead chat deletion.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use super::team::{checkout_path, worker_prompt};
use super::{Cleanup, DelegatedTask, Prepared, orchestrator_team};
use crate::app::state::Workspace;
use crate::app::{OxiApp, SessionKey};
use crate::delegation::{Status, TaskState};
use crate::orchestrator::{Access, WorkerInfo, WorkerRequest};

impl OxiApp {
    pub(super) fn prepare_in_background(
        &self,
        work: impl FnOnce() -> Result<Prepared, String> + Send + 'static,
    ) -> Receiver<Result<Prepared, String>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.conv.git_ctx.clone();
        // Workers of one batch prepare one at a time: parallel snapshots (`git add -A`,
        // `write-tree`) and work tree checkouts write and read the same objects, which fails
        // now and then on Windows ("Permission denied" on an object file). Each takes a moment.
        static PREPARING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        std::thread::spawn(move || {
            let prepared = {
                let _turn = PREPARING.lock().unwrap_or_else(|e| e.into_inner());
                work()
            };
            if let Err(std::sync::mpsc::SendError(Ok(Prepared {
                worktree: Some(path),
                ..
            }))) = tx.send(prepared)
                && let Err(e) = crate::orchestrator::remove_worker_tree(&path)
            {
                log::warn!("cleaning up abandoned worker preparation: {e}");
            }
            ctx.request_repaint();
        });
        rx
    }

    /// A lead's `spawn_workers`: check the team's limits, decide where each worker runs, and
    /// start them. Several editing workers at once each get a work tree; a single one edits the
    /// workspace.
    pub(super) fn spawn_workers(&mut self, dir: &Path, batch: &str, workers: Vec<WorkerRequest>) {
        let parent = self.delegation_parent(dir);
        let ownership_error = parent
            .as_ref()
            .and_then(|(_, id)| self.claim_lead(id).err());
        let remote = parent
            .as_ref()
            .is_some_and(|(key, _)| self.is_remote_key(*key));
        let max = self.conv.settings.orchestrator.max_workers();
        let running = self.running_workers(dir, None);
        let editing_now = self
            .conv
            .delegations
            .iter()
            .filter(|t| {
                t.dir == dir
                    && !t.status.state.ended()
                    && t.status
                        .worker
                        .as_ref()
                        .is_some_and(|w| w.access == Access::Edit)
            })
            .count();
        let new_edits = workers.iter().filter(|w| w.access == Access::Edit).count();
        let isolate_all = !remote && editing_now + new_edits >= 2;
        let mut accepted = 0;
        let mut edits_accepted = 0;
        let mut live_team: Option<crate::orchestrator::Team> = None;
        let mut reroute_index = 0usize;
        for mut w in workers {
            let mut kind =
                crate::delegation::parse_provider(&w.provider).filter(|k| !k.is_pseudo());
            // Live quota check: if the chosen subscription hit 0% quota since team.json was
            // written (or on a custom model override), fall back to another team subscription
            // with quota left, regardless of its specialization note in Settings.
            if let Some(k) = kind {
                let effective_model = if w.model.trim().is_empty() {
                    self.conv.settings.provider(k).model_id.trim().to_string()
                } else {
                    w.model.trim().to_string()
                };
                if crate::router::quota::is_exhausted(k, &effective_model) {
                    let team = live_team.get_or_insert_with(|| {
                        let configured = self.cached_configured_providers(&self.conv.git_ctx);
                        let t = orchestrator_team(&self.conv.settings, &configured, remote);
                        crate::orchestrator::write_team(dir, &t);
                        t
                    });
                    if let Some(fallback) = team.fallback_member_for(reroute_index)
                        && (fallback.provider != w.provider
                            || !fallback.model.eq_ignore_ascii_case(&w.model))
                    {
                        reroute_index += 1;
                        if w.rerouted_from.is_none() {
                            w.rerouted_from =
                                Some(crate::app::composer::composer_provider_label(k).to_string());
                        }
                        w.provider = fallback.provider.clone();
                        w.model = fallback.model.clone();
                        kind = crate::delegation::parse_provider(&w.provider)
                            .filter(|k| !k.is_pseudo());
                    }
                }
            }
            let mut status = Status {
                task: w.task.clone(),
                state: TaskState::Starting,
                provider: w.provider.clone(),
                model: w.model.clone(),
                title: w.title.clone(),
                chat: None,
                worktree: None,
                result: None,
                error: None,
                worker: Some(WorkerInfo {
                    batch: batch.to_string(),
                    access: w.access,
                    rerouted_from: w.rerouted_from.clone(),
                    ..Default::default()
                }),
            };
            let problem = match (&parent, kind) {
                _ if ownership_error.is_some() => ownership_error.clone(),
                (None, _) => Some("The lead's chat is not open in oxi.".to_string()),
                (_, None) => Some(format!("Unknown agent `{}`.", w.provider)),
                _ if running + accepted >= max => Some(format!(
                    "At most {max} workers run at once (Settings → Providers → Orchestrator); wait for one to end."
                )),
                _ if remote && w.access == Access::Edit && editing_now + edits_accepted >= 1 => {
                    Some("Remote workspace: one editing worker at a time.".into())
                }
                _ => None,
            };
            if let Some(problem) = problem {
                status.state = TaskState::Rejected;
                status.error = Some(problem);
                crate::delegation::write_status(dir, &status);
                continue;
            }
            let (Some((parent_key, parent_acp)), Some(kind)) = (parent.clone(), kind) else {
                continue;
            };
            let mut own_tree = w.access == Access::Edit && !remote && (isolate_all || w.isolate);
            let root = self.conv.workspaces[parent_key.workspace_idx]
                .root_path
                .clone();
            let mut checkout_lease = None;
            if w.access == Access::Edit && !own_tree {
                match crate::delegation::reserve_checkout(&checkout_path(&root)) {
                    Ok(Some(lease)) => checkout_lease = Some(lease),
                    Ok(None) if !remote => own_tree = true,
                    result => {
                        status.state = TaskState::Rejected;
                        status.error = Some(result.err().unwrap_or_else(|| {
                            "Another worker is directly editing this checkout.".into()
                        }));
                        crate::delegation::write_status(dir, &status);
                        continue;
                    }
                }
            }
            accepted += 1;
            if w.access == Access::Edit {
                edits_accepted += 1;
            }
            if let Some(info) = status.worker.as_mut() {
                info.root = root.clone();
                info.cwd = root.clone();
            }
            let lead = self.parent_label(parent_key);
            let plan_mode = w.access == Access::ReadOnly
                || self.run_state(parent_key).is_some_and(|r| r.plan_mode);
            let mut task = DelegatedTask {
                dir: dir.to_path_buf(),
                parent: parent_acp,
                status,
                prompt: worker_prompt(&lead, w.access, own_tree, &w.prompt),
                plan_mode,
                prep_rx: None,
                ended_at: None,
                delivered: false,
                discard_pending: false,
                cleanup: None,
                checkout_lease,
                parent_deleted: false,
            };
            if remote {
                // Git runs on the other machine: no snapshot, no change summary.
                task.save();
                let mut config = self.conv.settings.provider(kind).clone();
                if !task.status.model.is_empty() {
                    config.model_id = task.status.model.clone();
                }
                self.start_delegated_chat(&mut task, parent_key.workspace_idx, &config);
            } else {
                let root = PathBuf::from(root);
                let title = task.status.title.clone();
                task.prep_rx = Some(self.prepare_in_background(move || {
                    // Not a git repository: the worker still runs, without a change summary.
                    let base = crate::git::handoff::snapshot(&root).ok();
                    let worktree = if own_tree {
                        let base = base.as_deref().ok_or(
                            "The workspace is not a git repository with commits, so workers cannot get work trees",
                        )?;
                        Some(crate::git::worktree::create(
                            &root,
                            &crate::git::worktree::NewWorktree::for_task(&title, Some(base)),
                        )?)
                    } else {
                        None
                    };
                    Ok(Prepared { worktree, base })
                }));
                task.save();
            }
            self.conv.delegations.push(task);
        }
    }

    fn reserve_followup(&mut self, index: usize) -> Result<(), String> {
        let t = &self.conv.delegations[index];
        let w = t.status.worker.as_ref().ok_or("Not a worker.")?;
        let max = self.conv.settings.orchestrator.max_workers();
        if self.running_workers(&t.dir, Some(index)) >= max {
            return Err(format!(
                "At most {max} workers run at once. Wait for one to end."
            ));
        }
        if w.access == Access::Edit && w.root == w.cwd && t.checkout_lease.is_none() {
            let lease = crate::delegation::reserve_checkout(&checkout_path(&w.root))?
                .ok_or("Another worker is directly editing this checkout. Wait for it to end.")?;
            self.conv.delegations[index].checkout_lease = Some(lease);
        }
        Ok(())
    }

    /// The worker chat can also be opened directly in the UI. Check the same reservation at
    /// dispatch, including retries and manually submitted turns.
    pub(in crate::app) fn admit_worker_turn(&mut self, key: SessionKey) -> Result<(), String> {
        if let Some(parent) = self
            .session_by_key(key)
            .config
            .as_ref()
            .and_then(|c| c.lead.clone())
        {
            self.claim_lead(&parent)?;
        }
        let Some(file) = self.session_by_key(key).session_file.as_deref() else {
            return Ok(());
        };
        let Some(index) = self
            .conv
            .delegations
            .iter()
            .position(|t| t.is_worker() && t.status.chat.as_deref() == Some(file))
        else {
            return Ok(());
        };
        let t = &self.conv.delegations[index];
        if t.cleanup.is_some()
            || t.discard_pending
            || t.status.worker.as_ref().is_some_and(|w| w.released)
        {
            return Err("This worker is reserved for cleanup or has been released.".into());
        }
        if t.status.state.ended() {
            self.reserve_followup(index)?;
            self.resume_worker(index);
        }
        Ok(())
    }

    fn resume_worker(&mut self, index: usize) {
        let t = &mut self.conv.delegations[index];
        let _ = std::fs::remove_file(crate::delegation::fetched_path(&t.dir, &t.status.task));
        t.status.state = TaskState::Running;
        t.status.result = None;
        t.status.error = None;
        t.ended_at = None;
        t.delivered = false;
        if let Some(w) = t.status.worker.as_mut() {
            w.turns += 1;
            w.activity = None;
        }
        t.save();
    }

    /// A lead's follow-up for one of its workers, sent into the worker's chat.
    pub(super) fn message_worker(
        &mut self,
        dir: &Path,
        task: &str,
        text: String,
    ) -> Result<String, String> {
        let index = self.task_index(dir, task).ok_or("Unknown worker.")?;
        let t = &self.conv.delegations[index];
        let w = t.status.worker.as_ref().ok_or("Not a worker.")?;
        if w.released || t.discard_pending || t.cleanup.is_some() {
            return Err(
                "Its work tree is being merged, discarded, or has already been released.".into(),
            );
        }
        let key = t
            .status
            .chat
            .as_deref()
            .and_then(|f| self.chat_by_file(f))
            .ok_or("Its chat is gone.")?;
        if !t.status.state.ended() || self.chat_is_busy(key) {
            return Err("The worker is still running.".into());
        }
        if self.setup_holding_agent(key.workspace_idx).is_some() {
            return Err("Work tree setup is holding the worker.".into());
        }
        let access = w.access;
        self.reserve_followup(index)?;
        if access == Access::ReadOnly {
            self.run_state_mut(key).plan_mode = true;
        }
        self.resume_worker(index);
        self.start_delegated_prompt(key, &text);
        Ok(format!(
            "Sent to {task}. Its new report comes back when it ends."
        ))
    }

    /// Cancel running workers, trigger discard/cleanup for unreleased work trees, and remove
    /// persisted worker records when an orchestrator lead chat is deleted. Entries with an active
    /// background cleanup, pending discard, or worktree preparation stay in `self.conv.delegations`
    /// until removal finishes cleanly.
    pub(in crate::app) fn cleanup_deleted_lead(&mut self, parent_acp_key: &str) {
        let indices: Vec<usize> = self
            .conv
            .delegations
            .iter()
            .enumerate()
            .filter(|(_, t)| t.parent == parent_acp_key)
            .map(|(i, _)| i)
            .collect();
        for i in indices {
            self.conv.delegations[i].parent_deleted = true;
            self.conv.delegations[i].delivered = true;
            self.cancel_delegation(i);
            let chat = self.conv.delegations[i].status.chat.clone();
            if let Some(key) = chat.as_deref().and_then(|f| self.chat_by_file(f)) {
                let worker_acp = self.acp_session_key(key);
                self.acp.close(&worker_acp);
            }
            let has_unreleased_tree = {
                let t = &self.conv.delegations[i];
                t.status
                    .worker
                    .as_ref()
                    .is_some_and(|w| !w.released && w.cwd != w.root)
                    || (t.status.worktree.is_some()
                        && t.status.worker.as_ref().is_none_or(|w| !w.released))
            };
            if has_unreleased_tree {
                self.discard_worker(i);
            }
        }
        self.conv.worker_owners.remove(parent_acp_key);
        let _ = std::fs::remove_dir_all(crate::delegation::worker_records(parent_acp_key));
        self.conv.delegations.retain(|t| {
            t.parent != parent_acp_key
                || t.cleanup.is_some()
                || t.discard_pending
                || t.prep_rx.is_some()
        });
    }

    /// Remove worker `index`'s work tree (its changes were merged, or are dropped); a running
    /// worker is stopped first.
    pub(super) fn discard_worker(&mut self, index: usize) {
        if self.conv.delegations[index].cleanup.is_some() {
            return;
        }
        self.cancel_delegation(index);
        let t = &mut self.conv.delegations[index];
        if t.status.worker.as_ref().is_some_and(|w| w.released) {
            return;
        }
        t.discard_pending = true;
        self.finish_discards();
    }

    pub(super) fn begin_merge(
        &mut self,
        dir: &Path,
        id: &str,
        reply: Option<u64>,
    ) -> Result<(), String> {
        let i = self.task_index(dir, id).ok_or("Unknown worker.")?;
        let t = &self.conv.delegations[i];
        let w = t.status.worker.as_ref().ok_or("Not a worker.")?.clone();
        if self.active_worker(t)
            || t.discard_pending
            || t.cleanup.is_some()
            || w.released
            || t.prep_rx.is_some()
        {
            return Err(format!(
                "Worker {id} is active, being cleaned up, or already released."
            ));
        }
        if self
            .conv
            .worktree_setups
            .iter()
            .any(|s| s.root == w.cwd && s.state == crate::app::worktree_setup::SetupState::Running)
        {
            return Err("Work tree setup is still running.".into());
        }
        if let Some(answer) = crate::orchestrator::merge_without_tree(id, &t.status) {
            let msg = answer?;
            if let Some(reply) = reply {
                crate::orchestrator::reply(dir, reply, &Ok(msg));
            }
            return Ok(());
        }
        let id = id.to_string();
        self.start_cleanup(i, reply, move || {
            crate::orchestrator::merge_worktree(&id, &w)
        });
        Ok(())
    }

    fn start_cleanup(
        &mut self,
        index: usize,
        reply: Option<u64>,
        work: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.conv.delegations[index].cleanup = Some(Cleanup { rx, reply });
        let ctx = self.conv.git_ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }

    pub(super) fn finish_discards(&mut self) {
        for i in 0..self.conv.delegations.len() {
            let t = &self.conv.delegations[i];
            if let Some(op) = &t.cleanup {
                let result = match op.rx.try_recv() {
                    Ok(r) => r,
                    Err(TryRecvError::Empty) => continue,
                    Err(TryRecvError::Disconnected) => {
                        Err("Worker cleanup was interrupted.".into())
                    }
                };
                let reply = op.reply;
                let root = t.status.worktree.clone();
                let parent_deleted = t.parent_deleted;
                let t = &mut self.conv.delegations[i];
                t.cleanup = None;
                t.discard_pending = false;
                crate::orchestrator::record_cleanup(&mut t.status, &result);
                t.save();
                if let Some(reply) = reply {
                    crate::orchestrator::reply(&t.dir, reply, &result);
                }
                if result.is_ok()
                    && let Some(wi) = self
                        .conv
                        .workspaces
                        .iter()
                        .position(|w| Some(&w.root_path) == root.as_ref())
                {
                    for si in 0..self.conv.workspaces[wi].sessions.len() {
                        self.acp
                            .close(&self.acp_session_key(self.session_key(wi, si)));
                    }
                    self.delete_workspace(wi);
                    // Not removed while a chat in it still runs: look again next frame.
                    self.conv.sidebar.vanished_check = None;
                }
                self.request(crate::git::GitOp::Refresh);
                self.conv.explorer.cache.invalidate();
                if !parent_deleted || result.is_err() {
                    self.notify_composer(result.unwrap_or_else(|e| e));
                }
            } else if t.discard_pending
                && t.prep_rx.is_none()
                && !self.conv.worktree_setups.iter().any(|s| {
                    Some(&s.root) == t.status.worktree.as_ref()
                        && s.state == crate::app::worktree_setup::SetupState::Running
                })
                && t.status
                    .chat
                    .as_deref()
                    .and_then(|f| self.chat_by_file(f))
                    .is_none_or(|k| !self.chat_is_busy(k))
            {
                let path = t.status.worktree.clone();
                self.start_cleanup(i, None, move || {
                    if let Some(path) = path {
                        crate::orchestrator::remove_worker_tree(Path::new(&path))?;
                    }
                    Ok("Worker released.".into())
                });
            }
        }
        self.conv.delegations.retain(|t| {
            !t.parent_deleted || t.cleanup.is_some() || t.discard_pending || t.prep_rx.is_some()
        });
    }

    /// Add the work tree at `path` to the sidebar without switching to it, and run the
    /// repository's setup script there. Returns its workspace index.
    pub(in crate::app) fn add_background_worktree(&mut self, path: &Path) -> usize {
        let root = path.to_string_lossy().into_owned();
        self.conv.workspaces.push(Workspace {
            root_path: root.clone(),
            sessions: Vec::new(),
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: Some(crate::settings::unix_now()),
            worktree: crate::git::worktree::info(path),
        });
        self.sync_workspaces_to_settings();
        self.start_worktree_setup(&root);
        self.conv.workspaces.len() - 1
    }
}
