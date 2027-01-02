//! Mailbox request polling and dispatch, delegated chat startup, progress watching, report
//! delivery, and cancellation.

use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use eframe::egui;

use super::team::{activity_of, report_message, sync_worker_route, task_prompt, workers_report};
use super::{DELIVERY_DELAY, DelegatedTask, Prepared, REQUESTS_WAITING, orchestrator_team};
use crate::app::compaction::QueuedSend;
use crate::app::{OxiApp, SessionKey};
use crate::delegation::{Request, Status, TaskState};
use crate::model::{AssistantBlock, MsgRole};

impl OxiApp {
    /// Pick up requests, follow running tasks and hand finished reports to their parents.
    pub(crate) fn poll_delegations(&mut self, ctx: &egui::Context) {
        if REQUESTS_WAITING.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.take_delegation_requests();
        }
        if self.conv.delegations.is_empty() {
            return;
        }
        self.follow_delegations();
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    /// Handle the requests waiting in this process's mailboxes.
    fn take_delegation_requests(&mut self) {
        let own = format!("{}-", std::process::id());
        let dirs: Vec<PathBuf> = std::fs::read_dir(crate::delegation::root())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&own))
            .map(|e| e.path())
            .collect();
        for dir in dirs {
            for request in crate::delegation::take_requests(&dir) {
                self.handle_delegation_request(&dir, request);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn poll_delegations_now(&mut self, _ctx: &egui::Context) {
        // Other test apps share this process. Only take this fixture's requests.
        let dir = crate::delegation::dir_for(&self.acp_session_key(self.active_session_key()));
        for request in crate::delegation::take_requests(&dir) {
            self.handle_delegation_request(&dir, request);
        }
        self.follow_delegations();
    }

    pub(super) fn handle_delegation_request(&mut self, dir: &Path, request: Request) {
        match request {
            Request::Cancel { task } => {
                if let Some(index) = self.task_index(dir, &task) {
                    self.cancel_delegation(index);
                }
            }
            Request::Spawn { batch, workers } => self.spawn_workers(dir, &batch, workers),
            // Only the server marks a chat as the assistant's.
            Request::Assistant { reply, .. } => crate::orchestrator::reply(
                dir,
                reply,
                &Err("The assistant's tools need the oxi server.".into()),
            ),
            Request::Message { task, text, reply } => {
                let result = self.message_worker(dir, &task, text);
                crate::orchestrator::reply(dir, reply, &result);
            }
            Request::Merge { task, reply } => {
                if let Err(e) = self.begin_merge(dir, &task, Some(reply)) {
                    crate::orchestrator::reply(dir, reply, &Err(e));
                }
            }
            Request::Discard { task } => {
                if let Some(index) = self.task_index(dir, &task) {
                    self.discard_worker(index);
                }
            }
            Request::Delegate {
                task,
                provider,
                model,
                prompt,
                title,
                worktree,
            } => {
                let reject = |error: String| {
                    crate::delegation::write_status(
                        dir,
                        &Status {
                            task: task.clone(),
                            state: TaskState::Rejected,
                            provider: provider.clone(),
                            model: model.clone().unwrap_or_default(),
                            title: title.clone().unwrap_or_default(),
                            chat: None,
                            worktree: None,
                            result: None,
                            error: Some(error),
                            worker: None,
                        },
                    );
                };
                let Some((parent_key, parent)) = self.delegation_parent(dir) else {
                    reject("The chat that asked is not open in oxi.".into());
                    return;
                };
                let Some(kind) = crate::delegation::parse_provider(&provider) else {
                    reject(format!("Unknown provider `{provider}`."));
                    return;
                };
                if kind.is_pseudo() {
                    reject("Pick a provider, not the Router or the Orchestrator.".into());
                    return;
                }
                let mut config = self.conv.settings.provider(kind).clone();
                if let Some(model) = model.as_deref() {
                    config.model_id = model.to_string();
                }
                let title = title.unwrap_or_else(|| crate::model::make_session_title(&prompt));
                let parent_label = self.parent_label(parent_key);
                let mut status = Status {
                    task,
                    state: TaskState::Starting,
                    provider: kind.slug().to_string(),
                    model: config.model_id.clone(),
                    title,
                    chat: None,
                    worktree: None,
                    result: None,
                    error: None,
                    worker: None,
                };
                let plan_mode = self.run_state(parent_key).is_some_and(|r| r.plan_mode);
                let mut prep_rx = None;
                if worktree {
                    let root = &self.conv.workspaces[parent_key.workspace_idx].root_path;
                    if self.is_remote_key(parent_key) {
                        status.state = TaskState::Rejected;
                        status.error =
                            Some("Work trees are not available in remote workspaces.".into());
                        crate::delegation::write_status(dir, &status);
                        return;
                    }
                    let root = PathBuf::from(root);
                    let new = crate::git::worktree::NewWorktree::for_task(&status.title, None);
                    prep_rx = Some(self.prepare_in_background(move || {
                        Ok(Prepared {
                            worktree: Some(crate::git::worktree::create(&root, &new)?),
                            base: None,
                        })
                    }));
                }
                let mut task = DelegatedTask {
                    dir: dir.to_path_buf(),
                    parent,
                    status,
                    prompt: task_prompt(&parent_label, &prompt),
                    plan_mode,
                    prep_rx,
                    ended_at: None,
                    delivered: false,
                    discard_pending: false,
                    cleanup: None,
                    checkout_lease: None,
                    parent_deleted: false,
                };
                task.save();
                if task.prep_rx.is_none() {
                    self.start_delegated_chat(&mut task, parent_key.workspace_idx, &config);
                }
                self.conv.delegations.push(task);
            }
        }
    }

    /// Open the task's chat in workspace `wi` and send it the task.
    pub(super) fn start_delegated_chat(
        &mut self,
        task: &mut DelegatedTask,
        wi: usize,
        config: &crate::settings::ProviderConfig,
    ) {
        let mut session = Self::blank_session(task.status.title.clone());
        let mut session_config = crate::model::SessionConfig::from_provider(config);
        if task.is_worker() {
            session_config.lead = Some(task.parent.clone());
            session_config.worker_access = task.status.worker.as_ref().expect("worker").access;
        }
        session.config = Some(session_config);
        // Appended, so no other chat's key moves.
        self.conv.workspaces[wi].sessions.push(session);
        let key = self.session_key(wi, self.conv.workspaces[wi].sessions.len() - 1);
        // A held prompt has not materialized a transcript yet. Give it an identity before
        // queueing it so cancellation and restart recovery own the same chat and queue.
        if self.setup_holding_agent(wi).is_some() {
            let root = self.conv.workspaces[wi].root_path.clone();
            if let Err(e) =
                crate::session_store::save_session_messages(&root, self.session_mut_by_key(key))
            {
                task.status.state = TaskState::Rejected;
                task.status.error =
                    Some(format!("Could not save the worker chat before setup: {e}"));
                task.ended_at = Some(Instant::now());
                task.save();
                return;
            }
        }
        self.run_state_mut(key).plan_mode = task.plan_mode;
        self.send_queued(
            key,
            QueuedSend {
                text: task.prompt.clone(),
                images: Vec::new(),
                texts: Vec::new(),
            },
            true,
        );
        // The first prompt names a new chat; the task's own title is clearer.
        self.session_mut_by_key(key).title = task.status.title.clone();
        if !self.conn.no_session && !self.is_remote_key(key) {
            let root = self.conv.workspaces[wi].root_path.clone();
            if let Err(e) =
                crate::session_store::save_session_messages(&root, self.session_mut_by_key(key))
            {
                log::warn!("saving a delegated chat: {e}");
            }
        }
        task.status.chat = self.session_by_key(key).session_file.clone();
        if task.status.chat.is_none() && !self.is_daemon_key(key) {
            let reason = self
                .run_state(key)
                .and_then(|r| r.stream_error.clone())
                .unwrap_or_else(|| "Could not save the worker chat.".into());
            task.status.state = TaskState::Failed;
            task.status.error = Some(reason);
            task.ended_at = Some(Instant::now());
            task.save();
            return;
        }
        task.status.state = TaskState::Running;
        if let Some(w) = task.status.worker.as_mut() {
            w.turns = 1;
        }
        task.save();
    }

    /// Advance tasks: work trees that finished being created, chats that ended, reports due.
    pub(super) fn follow_delegations(&mut self) {
        let mut tasks = std::mem::take(&mut self.conv.delegations);
        for task in &mut tasks {
            if let Some(rx) = task.prep_rx.as_ref() {
                match rx.try_recv() {
                    Err(TryRecvError::Empty) => continue,
                    result => {
                        task.prep_rx = None;
                        match result.unwrap_or_else(|_| Err("the work tree was not created".into()))
                        {
                            Ok(prepared) if task.status.state == TaskState::Cancelled => {
                                if let Some(path) = prepared.worktree {
                                    let path = path.to_string_lossy().into_owned();
                                    task.status.worktree = Some(path.clone());
                                    if let Some(w) = task.status.worker.as_mut() {
                                        w.cwd = path;
                                        w.base = prepared.base;
                                    }
                                    task.discard_pending = true;
                                    task.save();
                                }
                            }
                            Err(_) if task.status.state == TaskState::Cancelled => {}
                            Ok(prepared) => self.start_prepared(task, prepared),
                            Err(e) => {
                                task.status.state = TaskState::Rejected;
                                task.status.error = Some(if task.is_worker() {
                                    e
                                } else {
                                    format!("Could not create a work tree: {e}")
                                });
                                task.save();
                                task.ended_at = Some(Instant::now());
                            }
                        }
                    }
                }
            }
            if task.status.state == TaskState::Running {
                self.check_delegated_chat(task);
            }
            if task.checkout_lease.is_some() && !self.active_worker(task) {
                task.checkout_lease = None;
            }
        }
        // Reports: a plain task's as soon as it ended; a worker's once its batch ended.
        for i in 0..tasks.len() {
            let task = &tasks[i];
            if !task.status.state.ended() || task.delivered {
                continue;
            }
            if task
                .ended_at
                .is_some_and(|at| at.elapsed() < DELIVERY_DELAY)
            {
                continue;
            }
            let Some(batch) = task.status.worker.as_ref().map(|w| w.batch.clone()) else {
                tasks[i].delivered = true;
                if !crate::delegation::fetched(&tasks[i].dir, &tasks[i].status.task) {
                    self.deliver_text(&tasks[i].parent, report_message(&tasks[i].status));
                }
                continue;
            };
            let dir = task.dir.clone();
            let mates: Vec<usize> = (0..tasks.len())
                .filter(|&j| {
                    tasks[j].dir == dir
                        && tasks[j]
                            .status
                            .worker
                            .as_ref()
                            .is_some_and(|w| w.batch == batch)
                        && !tasks[j].delivered
                })
                .collect();
            let waiting = mates.iter().any(|&j| {
                !tasks[j].status.state.ended()
                    || tasks[j]
                        .ended_at
                        .is_some_and(|at| at.elapsed() < DELIVERY_DELAY)
            });
            if waiting {
                continue;
            }
            let unread: Vec<&Status> = mates
                .iter()
                .map(|&j| &tasks[j])
                .filter(|t| !crate::delegation::fetched(&t.dir, &t.status.task))
                // Stopped by the lead itself: nothing to tell it.
                .filter(|t| t.status.state != TaskState::Cancelled)
                .map(|t| &t.status)
                .collect();
            if !unread.is_empty() {
                let text = workers_report(&unread);
                let parent = tasks[i].parent.clone();
                let Some(key) = self.session_key_for_acp(&parent) else {
                    continue;
                };
                self.deliver_to_chat(key, text);
            }
            for j in mates {
                tasks[j].delivered = true;
                tasks[j].save();
            }
        }
        // Ended and reported tasks stay listed with their parent until the app restarts.
        self.conv.delegations = tasks;
        self.finish_discards();
    }

    /// Start a task whose work tree / snapshot is ready.
    fn start_prepared(&mut self, task: &mut DelegatedTask, prepared: Prepared) {
        let wi = match &prepared.worktree {
            Some(path) => {
                let wi = self.add_background_worktree(path);
                task.status.worktree = Some(path.to_string_lossy().into_owned());
                wi
            }
            None => {
                let root = task.status.worker.as_ref().map(|w| w.root.clone());
                match root.and_then(|r| self.conv.workspaces.iter().position(|w| w.root_path == r))
                {
                    Some(wi) => wi,
                    None => {
                        task.status.state = TaskState::Rejected;
                        task.status.error = Some("Its workspace is no longer open.".into());
                        task.save();
                        task.ended_at = Some(Instant::now());
                        return;
                    }
                }
            }
        };
        if let Some(w) = task.status.worker.as_mut() {
            w.base = prepared.base;
            if let Some(path) = &prepared.worktree {
                w.cwd = path.to_string_lossy().into_owned();
            }
        }
        let kind = crate::delegation::parse_provider(&task.status.provider).unwrap_or_default();
        let mut config = self.conv.settings.provider(kind).clone();
        if !task.status.model.is_empty() {
            config.model_id = task.status.model.clone();
        }
        self.start_delegated_chat(task, wi, &config);
    }

    /// Whether the task's chat has answered; record how it ended. A running worker's current
    /// activity is recorded for its lead.
    pub(super) fn check_delegated_chat(&mut self, task: &mut DelegatedTask) {
        let Some(file) = task.status.chat.clone() else {
            return;
        };
        let Some(key) = self.chat_by_file(&file) else {
            task.status.state = TaskState::Failed;
            task.status.error = Some("Its chat was deleted.".into());
            task.ended_at = Some(Instant::now());
            task.save();
            return;
        };
        if self.chat_is_busy(key) || self.setup_holding_agent(key.workspace_idx).is_some() {
            if task.is_worker() {
                let messages = &self.session_by_key(key).messages;
                let activity = activity_of(messages);
                let routed = messages
                    .last()
                    .filter(|m| m.role == MsgRole::Assistant)
                    .and_then(|m| m.route.as_deref())
                    .map(|r| (r.provider, r.model.clone()));
                let needs_approval = self
                    .run_state(key)
                    .is_some_and(|r| r.pending_approval.is_some());
                let mut changed = sync_worker_route(task, routed);
                let w = task.status.worker.as_mut().expect("a worker");
                if w.activity != activity || w.needs_approval != needs_approval {
                    w.activity = activity;
                    w.needs_approval = needs_approval;
                    changed = true;
                }
                if changed {
                    task.save();
                }
            }
            return;
        }
        let messages = &self.session_by_key(key).messages;
        let Some(start) = messages.iter().rposition(|m| m.role == MsgRole::User) else {
            return;
        };
        let reply = &messages[start + 1..];
        if reply.is_empty() || reply.iter().any(|m| m.streaming) {
            return;
        }
        let routed = reply
            .iter()
            .rev()
            .find_map(|m| m.route.as_deref().map(|r| (r.provider, r.model.clone())));
        let rerouted = sync_worker_route(task, routed);
        let answer = crate::model::last_answer(reply).map(str::to_owned);
        let any_tool_failed = reply.iter().any(|m| {
            m.blocks.iter().any(|b| match b {
                AssistantBlock::Tool {
                    is_error, metadata, ..
                } => {
                    *is_error == Some(true)
                        || metadata
                            .as_deref()
                            .is_some_and(|meta| meta.status == crate::model::ToolStatus::Failed)
                }
                _ => false,
            })
        });
        let failed = crate::model::reply_failed(reply) || answer.is_none();
        task.status.state = if failed {
            if task.status.error.is_none() {
                task.status.error = Some(if answer.is_none() && any_tool_failed {
                    "Ended without a report after a tool call failed; open its chat for details."
                        .into()
                } else if answer.is_none() {
                    "Ended without a report; open its chat for details.".into()
                } else {
                    "Its response failed; open its chat for details.".into()
                });
            }
            TaskState::Failed
        } else {
            TaskState::Completed
        };
        task.status.result = answer;
        if let Some(w) = task.status.worker.as_mut() {
            w.activity = None;
            w.needs_approval = false;
        }
        task.ended_at = Some(Instant::now());
        task.save();
        if task.is_worker() && (rerouted || failed) {
            let remote = self.is_remote_key(key);
            let configured = self.cached_configured_providers(&self.conv.git_ctx);
            let team = orchestrator_team(&self.conv.settings, &configured, remote);
            crate::orchestrator::write_team(&task.dir, &team);
        }
    }

    /// Send `text` into the chat whose agent session key is `parent`: right away when it is
    /// idle, into the running turn when it can take it, else after the turn.
    fn deliver_text(&mut self, parent: &str, text: String) {
        let Some(parent) = self.conv.workspaces.iter().enumerate().find_map(|(wi, w)| {
            (0..w.sessions.len())
                .map(|si| self.session_key(wi, si))
                .find(|key| self.acp_session_key(*key) == parent)
        }) else {
            return;
        };
        self.deliver_to_chat(parent, text);
    }

    fn deliver_to_chat(&mut self, parent: SessionKey, text: String) {
        if !self.chat_is_busy(parent) {
            self.send_queued(
                parent,
                QueuedSend {
                    text,
                    images: Vec::new(),
                    texts: Vec::new(),
                },
                false,
            );
            return;
        }
        let run = self.run_state_mut(parent);
        if run.waiting_response
            && let Some(inbox) = run.steer.clone()
        {
            run.steer_pending.push(text.clone());
            inbox.push(text);
            return;
        }
        run.queued.push_back(QueuedSend {
            text,
            images: Vec::new(),
            texts: Vec::new(),
        });
        self.persist_queue(parent);
    }

    pub(super) fn cancel_delegation(&mut self, index: usize) {
        let task = &self.conv.delegations[index];
        if task.status.state.ended() {
            return;
        }
        let chat = task.status.chat.clone();
        if let Some(key) = chat.as_deref().and_then(|f| self.chat_by_file(f)) {
            if let Some(root) = task.status.worktree.as_deref() {
                self.cancel_worker_setup(root);
            }
            if self.chat_is_busy(key) {
                self.stop_agent_run(key);
            }
            self.run_state_mut(key).queued.clear();
            self.persist_queue(key);
        }
        let task = &mut self.conv.delegations[index];
        task.status.state = TaskState::Cancelled;
        task.ended_at = Some(Instant::now());
        // The parent asked for it (or the user stopped it here): nothing to report back.
        task.delivered = true;
        if let Some(w) = task.status.worker.as_mut() {
            w.activity = None;
            w.needs_approval = false;
        }
        task.save();
    }
}
