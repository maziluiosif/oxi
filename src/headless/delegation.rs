//! Daemon-side delegation and Orchestrator coordination.
//!
//! Runs the exact same mailbox-based delegation and Orchestrator worker lifecycle that used to
//! live in `OxiApp`, inside `oxi headless` so both local desktop windows and remote SSH clients
//! share one unified implementation and see live worker status, work trees, and reports across
//! every connected window.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Chat, Prompt, Server, acp_session_key_for, empty_session, str_param};
use crate::app::delegation::team::{
    activity_of, checkout_path, orchestrator_team, report_message, sync_worker_route_status,
    task_prompt, worker_prompt, workers_report,
};
use crate::delegation::{Request, Status, TaskState};
use crate::model::{AssistantBlock, MsgRole, SessionConfig};
use crate::orchestrator::{Access, WorkerInfo, WorkerRequest};
use crate::settings::ProviderConfig;

/// Wait briefly after a task finishes before delivering its report, in case the parent agent
/// reads it directly with `task_status`.
const DELIVERY_DELAY: Duration = Duration::from_secs(2);
pub(super) const CHECK_EVERY: Duration = Duration::from_millis(200);

struct Prepared {
    worktree: Option<PathBuf>,
    base: Option<String>,
}

struct Cleanup {
    rx: Receiver<Result<String, String>>,
    reply: Option<u64>,
}

pub(super) struct HeadlessDelegatedTask {
    dir: PathBuf,
    /// Parent chat's ACP session key (with `#lead` when the parent is an orchestrator lead).
    parent: String,
    /// Parent chat's file path (without role suffix).
    parent_chat: String,
    /// Parent workspace root path.
    parent_root: String,
    pub(super) status: Status,
    prompt: String,
    plan_mode: bool,
    prep_rx: Option<Receiver<Result<Prepared, String>>>,
    ended_at: Option<Instant>,
    pub(super) delivered: bool,
    discard_pending: bool,
    cleanup: Option<Cleanup>,
    checkout_lease: Option<std::fs::File>,
    parent_deleted: bool,
}

impl HeadlessDelegatedTask {
    fn is_worker(&self) -> bool {
        self.status.worker.is_some()
    }

    fn worker_in_use(&self) -> bool {
        self.status
            .worker
            .as_ref()
            .is_some_and(|w| !self.status.state.ended() || (!w.released && w.cwd != w.root))
    }

    pub(super) fn busy(&self) -> bool {
        !self.status.state.ended()
            || self.prep_rx.is_some()
            || self.cleanup.is_some()
            || self.discard_pending
    }

    fn save(&self) {
        crate::delegation::write_status(&self.dir, &self.status);
        if self.is_worker() && !self.parent.starts_with("mem:") && !self.parent_deleted {
            let path = crate::delegation::status_path(
                &crate::delegation::worker_records(&self.parent),
                &self.status.task,
            );
            if let Err(e) = crate::delegation::write_json(
                &path,
                &crate::delegation::WorkerRecord {
                    status: self.status.clone(),
                    delivered: self.delivered,
                },
            ) {
                log::warn!(
                    "headless delegation: saving worker {}: {e}",
                    self.status.task
                );
            }
        }
    }

    fn to_wire_json(&self) -> Value {
        let discardable = self
            .status
            .worker
            .as_ref()
            .is_some_and(|w| !w.released && w.cwd != w.root)
            && !self.discard_pending
            && self.cleanup.is_none();
        json!({
            "parent": self.parent,
            "parent_chat": self.parent_chat,
            "parent_root": self.parent_root,
            "status": self.status,
            "delivered": self.delivered,
            "discardable": discardable,
            "in_use": self.worker_in_use(),
            "preparing": self.prep_rx.is_some(),
            "cleaning_up": self.cleanup.is_some() || self.discard_pending,
        })
    }
}

fn prepare_in_background(
    work: impl FnOnce() -> Result<Prepared, String> + Send + 'static,
) -> Receiver<Result<Prepared, String>> {
    let (tx, rx) = mpsc::channel();
    static PREPARING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    std::thread::spawn(move || {
        let prepared = {
            let _turn = PREPARING.lock().unwrap_or_else(|e| e.into_inner());
            work()
        };
        if let Err(mpsc::SendError(Ok(Prepared {
            worktree: Some(path),
            ..
        }))) = tx.send(prepared)
            && let Err(e) = crate::orchestrator::remove_worker_tree(&path)
        {
            log::warn!("headless delegation: cleaning up abandoned worker preparation: {e}");
        }
    });
    rx
}

impl Server {
    /// Poll mailboxes and follow running delegated tasks & orchestrator workers.
    pub(super) fn poll_delegations_if_due(&mut self) {
        if !self.delegation_enabled || self.last_delegation_check.elapsed() < CHECK_EVERY {
            return;
        }
        self.last_delegation_check = Instant::now();
        self.take_delegation_requests();
        if !self.delegations.is_empty() {
            self.follow_delegations();
        }
    }

    /// Take requests from every mailbox owned by this daemon process.
    pub(super) fn take_delegation_requests(&mut self) {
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

    /// Broadcast the current task list for `parent` (ACP session key) to all connected clients.
    pub(super) fn notify_delegations_for(&self, parent: &str) {
        let parent_chat = super::chat_id_from_acp(parent);
        let tasks: Vec<Value> = self
            .delegations
            .iter()
            .filter(|t| t.parent == parent && !t.parent_deleted)
            .map(HeadlessDelegatedTask::to_wire_json)
            .collect();
        self.notify(
            "delegations",
            json!({
                "parent": parent,
                "parent_chat": parent_chat,
                "tasks": tasks,
            }),
        );
    }

    /// `delegations.list`: return all active/ended delegated tasks (optionally filtered by `parent`).
    pub(super) fn list_delegations(&mut self, params: &Value) -> Value {
        if let Some(chat) = params["chat"].as_str().filter(|s| !s.is_empty())
            && let Some(root) = params["root"].as_str().filter(|s| !s.is_empty())
        {
            self.restore_lead_if_present(chat, root);
        }
        let filter_parent = params["parent"].as_str().filter(|s| !s.is_empty());
        let tasks: Vec<Value> = self
            .delegations
            .iter()
            .filter(|t| !t.parent_deleted && filter_parent.is_none_or(|p| t.parent == p))
            .map(HeadlessDelegatedTask::to_wire_json)
            .collect();
        json!({ "tasks": tasks })
    }

    /// `delegation.cancel`
    pub(super) fn rpc_cancel_delegation(&mut self, params: &Value) -> Result<Value, String> {
        let parent = str_param(params, "parent")?;
        let task = str_param(params, "task")?;
        let index = self
            .task_index_by_parent(&parent, &task)
            .ok_or("Unknown task.")?;
        self.cancel_delegation(index);
        self.notify_delegations_for(&parent);
        Ok(Value::Null)
    }

    /// `delegation.merge`
    pub(super) fn rpc_merge_delegation(&mut self, params: &Value) -> Result<Value, String> {
        let parent = str_param(params, "parent")?;
        let task = str_param(params, "task")?;
        let dir = crate::delegation::dir_for(&parent);
        self.begin_merge(&dir, &task, None)?;
        self.notify_delegations_for(&parent);
        Ok(Value::Null)
    }

    /// `delegation.discard`
    pub(super) fn rpc_discard_delegation(&mut self, params: &Value) -> Result<Value, String> {
        let parent = str_param(params, "parent")?;
        let task = str_param(params, "task")?;
        let index = self
            .task_index_by_parent(&parent, &task)
            .ok_or("Unknown task.")?;
        self.discard_worker(index);
        self.notify_delegations_for(&parent);
        Ok(Value::Null)
    }

    /// `delegation.dismiss`
    pub(super) fn rpc_dismiss_delegation(&mut self, params: &Value) -> Result<Value, String> {
        let parent = str_param(params, "parent")?;
        let task = str_param(params, "task")?;
        let index = self
            .task_index_by_parent(&parent, &task)
            .ok_or("Unknown task.")?;
        if !self.delegations[index].delivered || !self.delegations[index].status.state.ended() {
            return Err("This task cannot be dismissed yet.".into());
        }
        let t = self.delegations.remove(index);
        let _ = std::fs::remove_file(crate::delegation::status_path(
            &crate::delegation::worker_records(&t.parent),
            &t.status.task,
        ));
        let _ = std::fs::remove_file(crate::delegation::status_path(&t.dir, &t.status.task));
        self.notify_delegations_for(&parent);
        Ok(Value::Null)
    }

    /// Restore persisted worker records for `chat_id` if it has a worker-records folder.
    pub(super) fn restore_lead_if_present(&mut self, chat_id: &str, root: &str) {
        let parent = crate::orchestrator::Role::Lead.session_key(chat_id);
        if crate::delegation::worker_records(&parent)
            .join("status")
            .is_dir()
            && self.claim_lead(&parent, chat_id, root).is_ok()
        {
            self.notify_delegations_for(&parent);
        }
    }

    /// Write `team.json` before a lead chat's turn so the lead's MCP tools know who is on the
    /// team and what quota each member has left.
    pub(super) fn write_orchestrator_team(&mut self, chat_id: &str, acp_key: &str, root: &str) {
        if !self.delegation_enabled {
            return;
        }
        let dir = crate::delegation::dir_for(acp_key);
        if crate::delegation::worker_records(acp_key)
            .join("status")
            .is_dir()
        {
            let _ = self.claim_lead(acp_key, chat_id, root);
        }
        let oauth = crate::oauth::load_oauth_store();
        let configured = self.settings.configured_provider_kinds(&oauth);
        let team = orchestrator_team(&self.settings, &configured, false);
        crate::orchestrator::write_team(&dir, &team);
    }

    /// Enforce worker reservations before dispatching a turn in a worker chat (including manual
    /// follow-ups sent from any GUI window).
    pub(super) fn admit_worker_turn(
        &mut self,
        chat_id: &str,
        root: &str,
        config: &SessionConfig,
    ) -> Result<(), String> {
        if let Some(parent) = config.lead.as_deref() {
            let parent_chat = super::chat_id_from_acp(parent).to_string();
            self.claim_lead(parent, &parent_chat, root)?;
        }
        let Some(index) = self
            .delegations
            .iter()
            .position(|t| t.is_worker() && t.status.chat.as_deref() == Some(chat_id))
        else {
            return Ok(());
        };
        let t = &self.delegations[index];
        if t.cleanup.is_some()
            || t.discard_pending
            || t.status.worker.as_ref().is_some_and(|w| w.released)
        {
            return Err("This worker is reserved for cleanup or has been released.".into());
        }
        if t.status.state.ended() {
            self.reserve_followup(index)?;
            let parent = self.delegations[index].parent.clone();
            self.resume_worker(index);
            self.notify_delegations_for(&parent);
        }
        Ok(())
    }

    /// Clean up workers and worktrees when a lead chat is deleted.
    pub(super) fn cleanup_deleted_lead(&mut self, parent_acp_key: &str) {
        let indices: Vec<usize> = self
            .delegations
            .iter()
            .enumerate()
            .filter(|(_, t)| t.parent == parent_acp_key)
            .map(|(i, _)| i)
            .collect();
        for i in indices {
            self.delegations[i].parent_deleted = true;
            self.delegations[i].delivered = true;
            self.cancel_delegation(i);
            let chat = self.delegations[i].status.chat.clone();
            if let Some(file) = chat.as_deref() {
                let worker_acp = self
                    .chats
                    .get(file)
                    .map(|c| acp_session_key_for(file, c.session.config.as_ref()))
                    .unwrap_or_else(|| crate::orchestrator::Role::Worker.session_key(file));
                self.acp.close(&worker_acp);
            }
            let has_unreleased_tree = {
                let t = &self.delegations[i];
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
        self.worker_owners.remove(parent_acp_key);
        let _ = std::fs::remove_dir_all(crate::delegation::worker_records(parent_acp_key));
        self.delegations.retain(|t| {
            t.parent != parent_acp_key
                || t.cleanup.is_some()
                || t.discard_pending
                || t.prep_rx.is_some()
        });
        self.notify_delegations_for(parent_acp_key);
    }

    fn claim_lead(
        &mut self,
        parent: &str,
        parent_chat: &str,
        parent_root: &str,
    ) -> Result<(), String> {
        if parent.starts_with("mem:") || self.worker_owners.contains_key(parent) {
            return Ok(());
        }
        let lease = crate::delegation::reserve_lead(parent)?
            .ok_or("Another oxi process owns the workers of this lead chat.")?;
        self.worker_owners.insert(parent.to_owned(), lease);
        let dir = crate::delegation::dir_for(parent);
        let records = crate::delegation::worker_records(parent).join("status");
        for entry in std::fs::read_dir(records).into_iter().flatten().flatten() {
            let Some(mut record) = std::fs::read(entry.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<crate::delegation::WorkerRecord>(&b).ok())
            else {
                continue;
            };
            if !crate::delegation::safe_task_id(&record.status.task)
                || self.task_index(&dir, &record.status.task).is_some()
                || record.status.worker.is_none()
            {
                continue;
            }
            if !record.status.state.ended() {
                record.status.state = TaskState::Failed;
                record.status.error =
                    Some("The worker was interrupted by a daemon restart.".into());
                record.delivered = false;
            }
            if let Some(w) = record.status.worker.as_mut() {
                w.activity = None;
                w.needs_approval = false;
                if !w.released
                    && record
                        .status
                        .worktree
                        .as_ref()
                        .is_some_and(|p| matches!(Path::new(p).try_exists(), Ok(false)))
                {
                    record.status.error = Some(format!("Its work tree is missing at {}.", w.cwd));
                }
            }
            let task = HeadlessDelegatedTask {
                dir: dir.clone(),
                parent: parent.to_string(),
                parent_chat: parent_chat.to_string(),
                parent_root: parent_root.to_string(),
                status: record.status,
                prompt: String::new(),
                plan_mode: false,
                prep_rx: None,
                ended_at: None,
                delivered: record.delivered,
                discard_pending: false,
                cleanup: None,
                checkout_lease: None,
                parent_deleted: false,
            };
            task.save();
            self.delegations.push(task);
        }
        Ok(())
    }

    fn delegation_parent(&self, dir: &Path) -> Option<(String, String, String)> {
        self.chats.iter().find_map(|(id, chat)| {
            let acp_key = acp_session_key_for(id, chat.session.config.as_ref());
            (crate::delegation::dir_for(&acp_key) == dir)
                .then(|| (id.clone(), acp_key, chat.root.clone()))
        })
    }

    fn task_index(&self, dir: &Path, task: &str) -> Option<usize> {
        self.delegations
            .iter()
            .position(|t| t.status.task == task && t.dir == dir)
    }

    fn task_index_by_parent(&self, parent: &str, task: &str) -> Option<usize> {
        self.delegations
            .iter()
            .position(|t| t.parent == parent && t.status.task == task)
    }

    fn parent_label(&self, chat_id: &str) -> String {
        self.chats
            .get(chat_id)
            .and_then(|c| c.session.config.as_ref())
            .map(|c| {
                if c.provider == crate::settings::LlmProviderKind::Orchestrator {
                    crate::app::composer::composer_provider_label(
                        self.settings.orchestrator.lead_provider,
                    )
                } else {
                    crate::app::composer::composer_provider_label(c.provider)
                }
            })
            .unwrap_or("an agent")
            .to_string()
    }

    fn chat_is_busy(&self, chat_id: &str) -> bool {
        self.chats
            .get(chat_id)
            .is_some_and(|c| c.run.is_some() || !c.queued.is_empty())
    }

    fn active_worker(&self, t: &HeadlessDelegatedTask) -> bool {
        t.is_worker()
            && (!t.status.state.ended()
                || t.status
                    .chat
                    .as_deref()
                    .is_some_and(|f| self.chat_is_busy(f)))
    }

    fn running_workers(&self, dir: &Path, except: Option<usize>) -> usize {
        self.delegations
            .iter()
            .enumerate()
            .filter(|(i, t)| Some(*i) != except && t.dir == dir && self.active_worker(t))
            .count()
    }

    pub(super) fn handle_delegation_request(&mut self, dir: &Path, request: Request) {
        self.refresh_settings();
        match request {
            Request::Cancel { task } => {
                if let Some(index) = self.task_index(dir, &task) {
                    let parent = self.delegations[index].parent.clone();
                    self.cancel_delegation(index);
                    self.notify_delegations_for(&parent);
                }
            }
            Request::Spawn { batch, workers } => self.spawn_workers(dir, &batch, workers),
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
                    let parent = self.delegations[index].parent.clone();
                    self.discard_worker(index);
                    self.notify_delegations_for(&parent);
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
                let Some((parent_chat, parent, parent_root)) = self.delegation_parent(dir) else {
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
                let mut config = self.settings.provider(kind).clone();
                if let Some(model) = model.as_deref() {
                    config.model_id = model.to_string();
                }
                let title = title.unwrap_or_else(|| crate::model::make_session_title(&prompt));
                let parent_label = self.parent_label(&parent_chat);
                let status = Status {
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
                let plan_mode = self.chats.get(&parent_chat).is_some_and(|c| c.plan_mode);
                let prep_rx = worktree.then(|| {
                    let root = PathBuf::from(&parent_root);
                    prepare_in_background(move || {
                        Ok(Prepared {
                            worktree: Some(crate::git::worktree::create(&root)?),
                            base: None,
                        })
                    })
                });
                let mut delegated = HeadlessDelegatedTask {
                    dir: dir.to_path_buf(),
                    parent: parent.clone(),
                    parent_chat,
                    parent_root: parent_root.clone(),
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
                delegated.save();
                if delegated.prep_rx.is_none() {
                    self.start_delegated_chat(&mut delegated, &parent_root, &config);
                }
                self.delegations.push(delegated);
                self.notify_delegations_for(&parent);
            }
        }
    }

    fn spawn_workers(&mut self, dir: &Path, batch: &str, workers: Vec<WorkerRequest>) {
        let parent = self.delegation_parent(dir);
        let ownership_error = parent
            .as_ref()
            .and_then(|(chat_id, acp, root)| self.claim_lead(acp, chat_id, root).err());
        let max = self.settings.orchestrator.max_workers();
        let running = self.running_workers(dir, None);
        let editing_now = self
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
        let isolate_all = editing_now + new_edits >= 2;
        let mut accepted = 0usize;
        let mut live_team: Option<crate::orchestrator::Team> = None;
        let mut reroute_index = 0usize;
        let mut touched_parent: Option<String> = None;

        for mut w in workers {
            let mut kind =
                crate::delegation::parse_provider(&w.provider).filter(|k| !k.is_pseudo());
            if let Some(k) = kind {
                let effective_model = if w.model.trim().is_empty() {
                    self.settings.provider(k).model_id.trim().to_string()
                } else {
                    w.model.trim().to_string()
                };
                if crate::router::quota::is_exhausted(k, &effective_model) {
                    let team = live_team.get_or_insert_with(|| {
                        let oauth = crate::oauth::load_oauth_store();
                        let configured = self.settings.configured_provider_kinds(&oauth);
                        let t = orchestrator_team(&self.settings, &configured, false);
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
                _ => None,
            };
            if let Some(problem) = problem {
                status.state = TaskState::Rejected;
                status.error = Some(problem);
                crate::delegation::write_status(dir, &status);
                continue;
            }
            let (Some((parent_chat, parent_acp, root)), Some(_kind)) = (parent.clone(), kind)
            else {
                continue;
            };
            let mut own_tree = w.access == Access::Edit && (isolate_all || w.isolate);
            let mut checkout_lease = None;
            if w.access == Access::Edit && !own_tree {
                match crate::delegation::reserve_checkout(&checkout_path(&root)) {
                    Ok(Some(lease)) => checkout_lease = Some(lease),
                    Ok(None) => own_tree = true,
                    Err(e) => {
                        status.state = TaskState::Rejected;
                        status.error = Some(e);
                        crate::delegation::write_status(dir, &status);
                        continue;
                    }
                }
            }
            accepted += 1;
            if let Some(info) = status.worker.as_mut() {
                info.root = root.clone();
                info.cwd = root.clone();
            }
            let lead = self.parent_label(&parent_chat);
            let plan_mode = w.access == Access::ReadOnly
                || self.chats.get(&parent_chat).is_some_and(|c| c.plan_mode);
            let root_path = PathBuf::from(&root);
            let prep_rx = prepare_in_background(move || {
                let base = crate::git::handoff::snapshot(&root_path).ok();
                let worktree = if own_tree {
                    let base = base.as_deref().ok_or(
                        "The workspace is not a git repository with commits, so workers cannot get work trees",
                    )?;
                    Some(crate::git::worktree::create_at(&root_path, Some(base))?)
                } else {
                    None
                };
                Ok(Prepared { worktree, base })
            });
            let task = HeadlessDelegatedTask {
                dir: dir.to_path_buf(),
                parent: parent_acp.clone(),
                parent_chat,
                parent_root: root,
                status,
                prompt: worker_prompt(&lead, w.access, own_tree, &w.prompt),
                plan_mode,
                prep_rx: Some(prep_rx),
                ended_at: None,
                delivered: false,
                discard_pending: false,
                cleanup: None,
                checkout_lease,
                parent_deleted: false,
            };
            task.save();
            touched_parent = Some(parent_acp);
            self.delegations.push(task);
        }
        if let Some(parent) = touched_parent {
            self.notify_delegations_for(&parent);
        }
    }

    fn start_delegated_chat(
        &mut self,
        task: &mut HeadlessDelegatedTask,
        root: &str,
        config: &ProviderConfig,
    ) {
        let mut session_config = SessionConfig::from_provider(config);
        if task.is_worker() {
            session_config.lead = Some(task.parent.clone());
            session_config.worker_access = task.status.worker.as_ref().expect("worker").access;
        }
        let session = empty_session(task.status.title.clone(), session_config);
        let chat = Chat::new(root.to_string(), session);
        let prompt = Prompt {
            text: task.prompt.clone(),
            attachments: Vec::new(),
            plan: Some(task.plan_mode),
            evidence: None,
            request: None,
            agent_options: Vec::new(),
        };
        match self.start_turn(chat, prompt) {
            Ok(id) => {
                if let Some(chat) = self.chats.get_mut(&id) {
                    chat.session.title = task.status.title.clone();
                    let _ = chat.save();
                }
                task.status.chat = Some(id.clone());
                task.status.state = TaskState::Running;
                if let Some(w) = task.status.worker.as_mut() {
                    w.turns = 1;
                }
                task.save();
                self.notify("chats_changed", json!({"root": root}));
            }
            Err(e) => {
                task.status.state = TaskState::Failed;
                task.status.error = Some(e);
                task.ended_at = Some(Instant::now());
                task.save();
            }
        }
    }

    fn start_prepared(&mut self, task: &mut HeadlessDelegatedTask, prepared: Prepared) {
        let root = match &prepared.worktree {
            Some(path) => {
                let wt = crate::session_store::normalize_root(&path.to_string_lossy());
                task.status.worktree = Some(wt.clone());
                self.notify(
                    "worktree_added",
                    json!({"path": wt, "parent_root": task.parent_root}),
                );
                wt
            }
            None => task
                .status
                .worker
                .as_ref()
                .map(|w| w.root.clone())
                .unwrap_or_else(|| task.parent_root.clone()),
        };
        if let Some(w) = task.status.worker.as_mut() {
            w.base = prepared.base;
            if let Some(path) = &prepared.worktree {
                w.cwd = crate::session_store::normalize_root(&path.to_string_lossy());
            }
        }
        let kind = crate::delegation::parse_provider(&task.status.provider).unwrap_or_default();
        let mut config = self.settings.provider(kind).clone();
        if !task.status.model.is_empty() {
            config.model_id = task.status.model.clone();
        }
        self.start_delegated_chat(task, &root, &config);
    }

    fn follow_delegations(&mut self) {
        let mut tasks = std::mem::take(&mut self.delegations);
        let mut dirty_parents: Vec<String> = Vec::new();
        let mut mark_dirty = |parent: &str| {
            if !dirty_parents.iter().any(|p| p == parent) {
                dirty_parents.push(parent.to_string());
            }
        };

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
                                    let path = crate::session_store::normalize_root(
                                        &path.to_string_lossy(),
                                    );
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
                        mark_dirty(&task.parent);
                    }
                }
            }
            if task.status.state == TaskState::Running && self.check_delegated_chat(task) {
                mark_dirty(&task.parent);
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
                    let chat_id = tasks[i].parent_chat.clone();
                    let root = tasks[i].parent_root.clone();
                    let text = report_message(&tasks[i].status);
                    self.deliver_to_chat(&chat_id, &root, text);
                }
                mark_dirty(&tasks[i].parent);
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
                .filter(|t| t.status.state != TaskState::Cancelled)
                .map(|t| &t.status)
                .collect();
            if !unread.is_empty() {
                let text = workers_report(&unread);
                let chat_id = tasks[i].parent_chat.clone();
                let root = tasks[i].parent_root.clone();
                self.deliver_to_chat(&chat_id, &root, text);
            }
            for j in mates {
                tasks[j].delivered = true;
                tasks[j].save();
            }
            mark_dirty(&tasks[i].parent);
        }

        self.delegations = tasks;
        self.finish_discards(&mut dirty_parents);
        for parent in dirty_parents {
            self.notify_delegations_for(&parent);
        }
    }

    fn check_delegated_chat(&mut self, task: &mut HeadlessDelegatedTask) -> bool {
        let Some(file) = task.status.chat.clone() else {
            return false;
        };
        let Some(chat) = self.chats.get(&file) else {
            task.status.state = TaskState::Failed;
            task.status.error = Some("Its chat was deleted.".into());
            task.ended_at = Some(Instant::now());
            task.save();
            return true;
        };
        if chat.run.is_some() || !chat.queued.is_empty() {
            if task.is_worker() {
                let messages = &chat.session.messages;
                let activity = activity_of(messages);
                let routed = messages
                    .last()
                    .filter(|m| m.role == MsgRole::Assistant)
                    .and_then(|m| m.route.as_deref())
                    .map(|r| (r.provider, r.model.clone()));
                let needs_approval = chat.pending_approval.is_some();
                let mut changed = sync_worker_route_status(&mut task.status, routed);
                let w = task.status.worker.as_mut().expect("a worker");
                if w.activity != activity || w.needs_approval != needs_approval {
                    w.activity = activity;
                    w.needs_approval = needs_approval;
                    changed = true;
                }
                if changed {
                    task.save();
                    return true;
                }
            }
            return false;
        }
        let messages = &chat.session.messages;
        let Some(start) = messages.iter().rposition(|m| m.role == MsgRole::User) else {
            return false;
        };
        let reply = &messages[start + 1..];
        if reply.is_empty() || reply.iter().any(|m| m.streaming) {
            return false;
        }
        let routed = reply
            .iter()
            .rev()
            .find_map(|m| m.route.as_deref().map(|r| (r.provider, r.model.clone())));
        let rerouted = sync_worker_route_status(&mut task.status, routed);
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
            let oauth = crate::oauth::load_oauth_store();
            let configured = self.settings.configured_provider_kinds(&oauth);
            let team = orchestrator_team(&self.settings, &configured, false);
            crate::orchestrator::write_team(&task.dir, &team);
        }
        true
    }

    fn deliver_to_chat(&mut self, chat_id: &str, root: &str, text: String) {
        if self.load_chat(root, chat_id).is_err() {
            return;
        }
        let is_running = self.chats.get(chat_id).is_some_and(|c| c.run.is_some());
        if is_running {
            if let Some(chat) = self.chats.get_mut(chat_id) {
                if let Some(run) = &chat.run
                    && run.steer_available
                {
                    run.steer.push(text);
                    return;
                }
                chat.queued.push_back(Prompt {
                    text,
                    attachments: Vec::new(),
                    plan: None,
                    evidence: None,
                    request: None,
                    agent_options: Vec::new(),
                });
                let queued = chat.queued.len();
                self.notify(
                    "turn",
                    json!({"chat": chat_id, "running": true, "queued": queued}),
                );
            }
            return;
        }
        let Some(chat) = self.chats.remove(chat_id) else {
            return;
        };
        let prompt = Prompt {
            text,
            attachments: Vec::new(),
            plan: None,
            evidence: None,
            request: None,
            agent_options: Vec::new(),
        };
        if let Err(e) = self.start_turn(chat, prompt) {
            log::warn!("headless delegation: delivering report to {chat_id}: {e}");
        }
    }

    fn reserve_followup(&mut self, index: usize) -> Result<(), String> {
        let t = &self.delegations[index];
        let w = t.status.worker.as_ref().ok_or("Not a worker.")?;
        let max = self.settings.orchestrator.max_workers();
        if self.running_workers(&t.dir, Some(index)) >= max {
            return Err(format!(
                "At most {max} workers run at once. Wait for one to end."
            ));
        }
        if w.access == Access::Edit && w.root == w.cwd && t.checkout_lease.is_none() {
            let lease = crate::delegation::reserve_checkout(&checkout_path(&w.root))?
                .ok_or("Another worker is directly editing this checkout. Wait for it to end.")?;
            self.delegations[index].checkout_lease = Some(lease);
        }
        Ok(())
    }

    fn resume_worker(&mut self, index: usize) {
        let t = &mut self.delegations[index];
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

    fn message_worker(&mut self, dir: &Path, task: &str, text: String) -> Result<String, String> {
        let index = self.task_index(dir, task).ok_or("Unknown worker.")?;
        let t = &self.delegations[index];
        let w = t.status.worker.as_ref().ok_or("Not a worker.")?;
        if w.released || t.discard_pending || t.cleanup.is_some() {
            return Err(
                "Its work tree is being merged, discarded, or has already been released.".into(),
            );
        }
        let file = t.status.chat.clone().ok_or("Its chat is gone.")?;
        let root = w.cwd.clone();
        let access = w.access;
        let parent = t.parent.clone();
        if !t.status.state.ended() || self.chat_is_busy(&file) {
            return Err("The worker is still running.".into());
        }
        self.load_chat(&root, &file)?;
        self.reserve_followup(index)?;
        self.resume_worker(index);
        let Some(mut chat) = self.chats.remove(&file) else {
            return Err("Its chat is gone.".into());
        };
        if access == Access::ReadOnly {
            chat.plan_mode = true;
        }
        let prompt = Prompt {
            text,
            attachments: Vec::new(),
            plan: (access == Access::ReadOnly).then_some(true),
            evidence: None,
            request: None,
            agent_options: Vec::new(),
        };
        self.start_turn(chat, prompt)?;
        self.notify_delegations_for(&parent);
        Ok(format!(
            "Sent to {task}. Its new report comes back when it ends."
        ))
    }

    fn cancel_delegation(&mut self, index: usize) {
        let task = &self.delegations[index];
        if task.status.state.ended() {
            return;
        }
        let chat_file = task.status.chat.clone();
        if let Some(file) = chat_file.as_deref()
            && let Some(chat) = self.chats.get_mut(file)
        {
            chat.queued.clear();
            if let Some(run) = &chat.run {
                run.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let task = &mut self.delegations[index];
        task.status.state = TaskState::Cancelled;
        task.ended_at = Some(Instant::now());
        task.delivered = true;
        if let Some(w) = task.status.worker.as_mut() {
            w.activity = None;
            w.needs_approval = false;
        }
        task.save();
    }

    fn discard_worker(&mut self, index: usize) {
        if self.delegations[index].cleanup.is_some() {
            return;
        }
        self.cancel_delegation(index);
        let t = &mut self.delegations[index];
        if t.status.worker.as_ref().is_some_and(|w| w.released) {
            return;
        }
        t.discard_pending = true;
        let mut dirty = Vec::new();
        self.finish_discards(&mut dirty);
    }

    fn begin_merge(&mut self, dir: &Path, id: &str, reply: Option<u64>) -> Result<(), String> {
        let i = self.task_index(dir, id).ok_or("Unknown worker.")?;
        let t = &self.delegations[i];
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
        if w.cwd == w.root {
            let msg = format!(
                "Worker {id} worked in the workspace itself. Its changes are already there."
            );
            if let Some(reply) = reply {
                crate::orchestrator::reply(dir, reply, &Ok(msg));
            } else {
                self.notify(
                    "delegation_notice",
                    json!({"chat": t.parent_chat, "text": msg}),
                );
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
        let (tx, rx) = mpsc::channel();
        self.delegations[index].cleanup = Some(Cleanup { rx, reply });
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }

    fn finish_discards(&mut self, dirty_parents: &mut Vec<String>) {
        for i in 0..self.delegations.len() {
            let t = &self.delegations[i];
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
                let parent = t.parent.clone();
                let parent_chat = t.parent_chat.clone();
                let t = &mut self.delegations[i];
                t.cleanup = None;
                t.discard_pending = false;
                if let Some(w) = t.status.worker.as_mut() {
                    w.released = result.is_ok();
                }
                if let Err(e) = &result {
                    t.status.error = Some(e.clone());
                }
                t.save();
                if let Some(reply) = reply {
                    crate::orchestrator::reply(&t.dir, reply, &result);
                }
                if result.is_ok()
                    && let Some(wt) = root.as_deref()
                {
                    let to_close: Vec<String> = self
                        .chats
                        .iter()
                        .filter(|(_, c)| c.root == wt)
                        .map(|(id, c)| acp_session_key_for(id, c.session.config.as_ref()))
                        .collect();
                    for acp_key in to_close {
                        self.acp.close(&acp_key);
                    }
                    self.notify("worktree_removed", json!({"path": wt}));
                }
                if !parent_deleted || result.is_err() {
                    let text = result.unwrap_or_else(|e| e);
                    self.notify(
                        "delegation_notice",
                        json!({"chat": parent_chat, "text": text}),
                    );
                }
                if !dirty_parents.iter().any(|p| p == &parent) {
                    dirty_parents.push(parent);
                }
            } else if t.discard_pending
                && t.prep_rx.is_none()
                && t.status
                    .chat
                    .as_deref()
                    .is_none_or(|f| !self.chat_is_busy(f))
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
        self.delegations.retain(|t| {
            !t.parent_deleted || t.cleanup.is_some() || t.discard_pending || t.prep_rx.is_some()
        });
    }
}
