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

use super::{Chat, Origin, Prompt, Server, acp_session_key_for, empty_session, str_param};
use crate::app::delegation::team::{
    activity_of, checkout_path, orchestrator_team, report_message, sync_worker_route_status,
    task_prompt, worker_prompt, workers_report,
};
use crate::delegation::{Request, Status, TaskState};
use crate::git::worktree::NewWorktree;
use crate::model::{AssistantBlock, MsgRole, SessionConfig};
use crate::orchestrator::{Access, WorkerInfo, WorkerRequest};
use crate::settings::ProviderConfig;

/// Wait briefly after a task finishes before delivering its report, in case the parent agent
/// reads it directly with `task_status`.
const DELIVERY_DELAY: Duration = Duration::from_secs(2);
pub(super) const CHECK_EVERY: Duration = Duration::from_millis(200);
/// After the user stops a task in its own chat, how long it stays open: a stop is often followed
/// by a message that sends the work in another direction.
const STOP_GRACE: Duration = Duration::from_secs(20);
/// A chat whose subagents worked in the background may speak once more after they end.
const BACKGROUND_SETTLE: Duration = Duration::from_secs(5);
/// How long the assistant's finished tasks stay in its task list; their reports are in the chat.
const KEEP_COMPLETED: Duration = Duration::from_secs(30 * 60);
const KEEP_UNFINISHED: Duration = Duration::from_secs(24 * 3600);
/// What a task that was cut short is asked when the user resumes it.
const RESUME_PROMPT: &str = "Go on with the task you were working on in this chat; it was cut short. \
Check what is already done first, then finish the rest.";

struct Prepared {
    worktree: Option<PathBuf>,
    base: Option<String>,
}

/// What a running task shows in task lists. Not saved: it only says how things stand now.
pub(super) struct TaskLive {
    /// Its latest tool call.
    activity: Option<String>,
    /// Its chat waits for the user: an approval or a question.
    needs_approval: bool,
    /// Unix seconds when it was first seen running.
    since: i64,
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
    /// Project the task works in: the parent's, except for work the assistant starts.
    work_root: String,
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
    /// Snapshot commit for assistant-started worktrees that auto-merge on completion.
    base: Option<String>,
    /// True for assistant `start_work` tasks created in a worktree that auto-merges on completion.
    auto_merge: bool,
    /// Summary of auto-merge / cleanup appended to the assistant's delivery report.
    merge_note: Option<String>,
}

impl HeadlessDelegatedTask {
    fn is_worker(&self) -> bool {
        self.status.worker.is_some()
    }

    /// Work the assistant started (`start_work`, `message_chat`): it belongs to the assistant's
    /// conversation as a whole, not to the chapter that happened to be open when it began.
    pub(super) fn follows_assistant(&self) -> bool {
        !self.is_worker()
            && !self.parent_deleted
            && !self.parent.starts_with("mem:")
            && !self.parent_chat.starts_with("mem:")
            && crate::assistant::is_chats_dir(&self.parent_root)
    }

    /// Hand the task to another chat of the same parent (a newer assistant chapter): its status
    /// moves to that chat's mailbox, so the task tray, `task_status` and the report follow.
    fn rehome(&mut self, chat: &str, parent: &str) {
        let new_dir = crate::delegation::dir_for(parent);
        let task = self.status.task.clone();
        if new_dir != self.dir {
            let _ = std::fs::remove_file(crate::delegation::status_path(&self.dir, &task));
            let old_fetched = crate::delegation::fetched_path(&self.dir, &task);
            if old_fetched.exists() {
                let new_fetched = crate::delegation::fetched_path(&new_dir, &task);
                let moved = new_fetched
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::rename(&old_fetched, &new_fetched));
                if let Err(e) = moved {
                    log::warn!("headless delegation: moving read marker of {task}: {e}");
                }
            }
            self.dir = new_dir;
        }
        self.parent = parent.to_string();
        self.parent_chat = chat.to_string();
        self.save();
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
        if self.parent.starts_with("mem:") || self.parent_deleted {
            return;
        }
        if self.is_worker() {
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
        } else {
            save_task_record(&crate::delegation::task_records_dir(), self);
        }
    }

    /// It ended early and its chat can go on with it.
    fn resumable(&self) -> bool {
        self.follows_assistant()
            && !self.busy()
            && self.status.chat.is_some()
            && matches!(
                self.status.state,
                TaskState::Interrupted | TaskState::Failed | TaskState::Cancelled
            )
    }

    /// Remove what is kept on disk about it.
    fn forget(&self) {
        let record = if self.is_worker() {
            crate::delegation::status_path(
                &crate::delegation::worker_records(&self.parent),
                &self.status.task,
            )
        } else {
            crate::delegation::task_record_path(
                &crate::delegation::task_records_dir(),
                &self.status.task,
            )
        };
        let _ = std::fs::remove_file(record);
        let _ = std::fs::remove_file(crate::delegation::status_path(&self.dir, &self.status.task));
    }

    /// The folder its chat is listed under: its work tree, or its project once that is gone.
    fn chat_root(&self) -> String {
        let worktree = self.status.worktree.as_ref();
        worktree
            .filter(|path| Path::new(path).is_dir())
            .unwrap_or(&self.work_root)
            .clone()
    }

    fn to_wire_json(&self, live: Option<&TaskLive>) -> Value {
        let live = live.filter(|_| !self.status.state.ended());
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
            "work_root": self.work_root,
            "chat_root": self.chat_root(),
            "status": self.status,
            "delivered": self.delivered,
            "discardable": discardable,
            "in_use": self.worker_in_use(),
            "preparing": self.prep_rx.is_some(),
            "cleaning_up": self.cleanup.is_some() || self.discard_pending,
            "activity": live.and_then(|l| l.activity.as_deref()),
            "needs_approval": live.is_some_and(|l| l.needs_approval),
            "started_at": live.map(|l| l.since),
            "resumable": self.resumable(),
        })
    }
}

/// See [`Server::start_assistant_task`].
pub(super) struct AssistantWork {
    pub root: String,
    pub config: ProviderConfig,
    pub title: String,
    pub prompt: String,
    pub worktree: bool,
    pub existing: Option<String>,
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
        self.poll_tool_jobs();
        if !self.delegations.is_empty() {
            self.follow_assistant_chapter();
            self.follow_delegations();
            self.retire_finished_tasks();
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
            .map(|t| t.to_wire_json(self.task_live.get(&t.status.task)))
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
            .map(|t| t.to_wire_json(self.task_live.get(&t.status.task)))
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
        self.notify_delegations_of(index, &parent);
        Ok(Value::Null)
    }

    /// `delegation.resume`: go on with a task of the assistant that was interrupted, failed or
    /// was stopped, in the chat (and work tree) it already has.
    pub(super) fn rpc_resume_delegation(&mut self, params: &Value) -> Result<Value, String> {
        self.refresh_settings();
        let parent = str_param(params, "parent")?;
        let task = str_param(params, "task")?;
        let index = self
            .task_index_by_parent(&parent, &task)
            .ok_or("Unknown task.")?;
        let t = &self.delegations[index];
        if !t.resumable() {
            return Err("This task cannot be resumed.".into());
        }
        let chat = t.status.chat.clone().ok_or("It never started.")?;
        let root = t
            .status
            .worktree
            .clone()
            .unwrap_or_else(|| t.work_root.clone());
        if !Path::new(&root).is_dir() {
            return Err(format!("Its folder {root} is gone."));
        }
        let title = t.status.title.clone();
        let mut dir = t.dir.clone();
        if self.delegation_parent(&dir).is_none() {
            // After a restart nothing has opened the assistant's chat yet.
            let (_, key) = self
                .current_assistant_parent()
                .ok_or("The assistant has no conversation.")?;
            dir = crate::delegation::dir_for(&key);
        }
        self.load_chat(&root, &chat)?;
        let config = self.ensure_config(&chat).effective_config(&self.settings);
        let (task, _) = self.start_assistant_task(
            &dir,
            AssistantWork {
                root,
                config,
                title,
                prompt: super::assistant::work_prompt(RESUME_PROMPT),
                worktree: false,
                existing: Some(chat),
            },
        )?;
        self.notify_delegations_for(&parent);
        Ok(json!({"task": task}))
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
        t.forget();
        self.notify_delegations_for(&t.parent);
        if t.parent != parent {
            self.notify_delegations_for(&parent);
        }
        Ok(Value::Null)
    }

    /// Tell clients about the task list task `index` is in, and the one a client still had it in
    /// (`parent`) when the assistant moved to a new chapter meanwhile.
    fn notify_delegations_of(&self, index: usize, parent: &str) {
        let current = &self.delegations[index].parent;
        self.notify_delegations_for(current);
        if current != parent {
            self.notify_delegations_for(parent);
        }
    }

    /// Take the assistant's finished tasks off its list after a while: the conversation goes on
    /// for weeks, and each report is in it already. Interrupted ones wait for the user.
    fn retire_finished_tasks(&mut self) {
        if !self.task_live.is_empty() {
            let running = |id: &String| {
                self.delegations
                    .iter()
                    .any(|t| t.status.task == *id && !t.status.state.ended())
            };
            self.task_live.retain(|id, _| running(id));
        }
        let done = |t: &HeadlessDelegatedTask| {
            let keep = if t.status.state == TaskState::Completed {
                KEEP_COMPLETED
            } else {
                KEEP_UNFINISHED
            };
            t.follows_assistant()
                && t.delivered
                && t.status.state.ended()
                && !t.busy()
                && t.ended_at.is_some_and(|at| at.elapsed() > keep)
        };
        if !self.delegations.iter().any(done) {
            return;
        }
        let (old, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.delegations)
            .into_iter()
            .partition(done);
        self.delegations = kept;
        let mut parents: Vec<String> = Vec::new();
        for t in old {
            t.forget();
            if !parents.contains(&t.parent) {
                parents.push(t.parent);
            }
        }
        for parent in parents {
            self.notify_delegations_for(&parent);
        }
    }

    /// Move every task the assistant started onto its current chat (`chat`, ACP key `parent`),
    /// e.g. after a chapter rotation, and tell the clients about both task lists.
    pub(super) fn rehome_assistant_tasks(&mut self, chat: &str, parent: &str) {
        let mut previous: Vec<String> = Vec::new();
        for t in &mut self.delegations {
            if t.follows_assistant() && t.parent != parent {
                if !previous.contains(&t.parent) {
                    previous.push(t.parent.clone());
                }
                log::info!(
                    "headless delegation: task {} follows the assistant to {chat}",
                    t.status.task
                );
                t.rehome(chat, parent);
            }
        }
        if previous.is_empty() {
            return;
        }
        for p in previous {
            self.notify_delegations_for(&p);
        }
        self.notify_delegations_for(parent);
    }

    /// Reconcile non-worker delegated tasks persisted on disk across daemon restarts.
    pub(super) fn reconcile_delegated_tasks(&mut self) {
        let dir = crate::delegation::task_records_dir();
        self.reconcile_delegated_tasks_in(&dir);
    }

    pub(super) fn reconcile_delegated_tasks_in(&mut self, records_dir: &Path) {
        let mut dirty_parents: Vec<String> = Vec::new();
        for entry in std::fs::read_dir(records_dir)
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(mut record) = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<crate::delegation::TaskRecord>(&b).ok())
            else {
                continue;
            };
            if !crate::delegation::safe_task_id(&record.status.task)
                || record.status.worker.is_some()
                || record.parent.starts_with("mem:")
                || self
                    .delegations
                    .iter()
                    .any(|t| t.status.task == record.status.task)
            {
                continue;
            }
            if record.status.state == TaskState::Rejected
                || (record.delivered && record.status.state.ended())
            {
                let stale = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| t.elapsed().unwrap_or_default() > KEEP_UNFINISHED);
                if stale {
                    let _ = std::fs::remove_file(&path);
                }
                // One that was cut short stays on the assistant's list for the user to resume.
                let unfinished = record.status.state == TaskState::Interrupted
                    && record.status.chat.is_some()
                    && crate::assistant::is_chats_dir(&record.parent_root);
                if stale || !unfinished {
                    continue;
                }
            }
            let was_interrupted = !record.status.state.ended();
            if was_interrupted {
                record.status.state = TaskState::Interrupted;
                record.status.error = Some(interrupted_task_error(&record.status));
                record.delivered = false;
            }
            let dir = crate::delegation::dir_for(&record.parent);
            let parent = record.parent.clone();
            let task = HeadlessDelegatedTask {
                dir,
                parent: record.parent,
                parent_chat: record.parent_chat,
                parent_root: record.parent_root,
                work_root: record.work_root,
                status: record.status,
                prompt: String::new(),
                plan_mode: false,
                prep_rx: None,
                ended_at: record.delivered.then(Instant::now),
                delivered: record.delivered,
                discard_pending: false,
                cleanup: None,
                checkout_lease: None,
                parent_deleted: false,
                base: record.base,
                auto_merge: record.auto_merge,
                merge_note: record.merge_note,
            };
            crate::delegation::write_status(&task.dir, &task.status);
            if was_interrupted {
                save_task_record(records_dir, &task);
            }
            self.delegations.push(task);
            if !dirty_parents.iter().any(|p| p == &parent) {
                dirty_parents.push(parent);
            }
        }
        for parent in dirty_parents {
            self.notify_delegations_for(&parent);
        }
    }

    /// Brief preamble section listing interrupted delegated tasks owned by the assistant so they
    /// stay visible until resumed or dismissed.
    pub(super) fn interrupted_assistant_tasks_note(&self) -> String {
        let items: Vec<&HeadlessDelegatedTask> = self
            .delegations
            .iter()
            .filter(|t| {
                !t.is_worker()
                    && !t.parent_deleted
                    && matches!(
                        t.status.state,
                        TaskState::Interrupted | TaskState::Cancelled
                    )
                    && crate::assistant::is_chats_dir(&t.parent_root)
            })
            .collect();
        if items.is_empty() {
            return String::new();
        }
        let mut out = String::from(
            "Unfinished tasks (nothing resumes them on its own; message_chat goes on in the same chat. Leave the ones the user stopped alone unless they ask):\n",
        );
        for t in items {
            let chat_note = t
                .status
                .chat
                .as_deref()
                .map(|c| format!(", chat \"{}\"", short_chat_id(c)))
                .unwrap_or_default();
            let wt_note = t
                .status
                .worktree
                .as_deref()
                .map(|wt| format!(", worktree at {wt}"))
                .unwrap_or_default();
            let state = if t.status.state == TaskState::Cancelled {
                "stopped"
            } else {
                "interrupted"
            };
            out.push_str(&format!(
                "- [{}] \"{}\" {state}{chat_note}{wt_note}\n",
                t.status.task, t.status.title
            ));
        }
        out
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
                work_root: parent_root.to_string(),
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
                base: None,
                auto_merge: false,
                merge_note: None,
            };
            task.save();
            self.delegations.push(task);
        }
        Ok(())
    }

    pub(super) fn delegation_parent(&self, dir: &Path) -> Option<(String, String, String)> {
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

    /// `task` of `parent`. The assistant's tasks move to its newest chapter, so a client may still
    /// name the chapter before; their ids are unique without it.
    fn task_index_by_parent(&self, parent: &str, task: &str) -> Option<usize> {
        self.delegations
            .iter()
            .position(|t| t.parent == parent && t.status.task == task)
            .or_else(|| {
                self.delegations
                    .iter()
                    .position(|t| t.status.task == task && t.follows_assistant())
            })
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

    pub(super) fn chat_is_busy(&self, chat_id: &str) -> bool {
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

    fn holds_checkout(&self, t: &HeadlessDelegatedTask) -> bool {
        self.active_worker(t)
            || t.cleanup.is_some()
            || (!t.is_worker() && t.status.worktree.is_none() && !t.status.state.ended())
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
            Request::Assistant { tool, args, reply } => {
                self.assistant_request(dir, &tool, &args, reply);
            }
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
                    let new = NewWorktree::for_task(&status.title, None);
                    prepare_in_background(move || {
                        Ok(Prepared {
                            worktree: Some(crate::git::worktree::create(&root, &new)?),
                            base: None,
                        })
                    })
                });
                let mut delegated = HeadlessDelegatedTask {
                    dir: dir.to_path_buf(),
                    parent: parent.clone(),
                    parent_chat,
                    parent_root: parent_root.clone(),
                    work_root: parent_root.clone(),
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
                    base: None,
                    auto_merge: false,
                    merge_note: None,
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
            let title = status.title.clone();
            let prep_rx = prepare_in_background(move || {
                let base = crate::git::handoff::snapshot(&root_path).ok();
                let worktree = if own_tree {
                    let base = base.as_deref().ok_or(
                        "The workspace is not a git repository with commits, so workers cannot get work trees",
                    )?;
                    Some(crate::git::worktree::create(
                        &root_path,
                        &NewWorktree::for_task(&title, Some(base)),
                    )?)
                } else {
                    None
                };
                Ok(Prepared { worktree, base })
            });
            let task = HeadlessDelegatedTask {
                dir: dir.to_path_buf(),
                parent: parent_acp.clone(),
                parent_chat,
                work_root: root.clone(),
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
                base: None,
                auto_merge: false,
                merge_note: None,
            };
            task.save();
            touched_parent = Some(parent_acp);
            self.delegations.push(task);
        }
        if let Some(parent) = touched_parent {
            self.notify_delegations_for(&parent);
        }
    }

    /// Chat `id` is doing something the assistant handed it.
    pub(super) fn is_assistant_work(&self, id: &str) -> bool {
        self.delegations.iter().any(|t| {
            !t.status.state.ended()
                && t.status.chat.as_deref() == Some(id)
                && crate::assistant::is_chats_dir(&t.parent_root)
        })
    }

    /// A task the assistant hands to `work_root`: a new chat there, or (`existing`) one more
    /// turn of a chat it already has. Reports back like any delegated task.
    ///
    /// Returns the task id and an optional short note explaining worktree / fallback placement.
    pub(super) fn start_assistant_task(
        &mut self,
        dir: &Path,
        work: AssistantWork,
    ) -> Result<(String, Option<String>), String> {
        let (parent_chat, parent, parent_root) = self
            .delegation_parent(dir)
            .ok_or("The assistant's chat is not open in oxi.")?;
        let task = format!("d{:08x}", rand::random::<u32>());
        let mut delegated = HeadlessDelegatedTask {
            dir: dir.to_path_buf(),
            parent: parent.clone(),
            parent_chat,
            parent_root,
            work_root: work.root.clone(),
            status: Status {
                task: task.clone(),
                state: TaskState::Starting,
                provider: work.config.provider.slug().to_string(),
                model: work.config.model_id.clone(),
                title: work.title,
                chat: work.existing.clone(),
                worktree: None,
                result: None,
                error: None,
                worker: None,
            },
            prompt: work.prompt,
            plan_mode: false,
            prep_rx: None,
            ended_at: None,
            delivered: false,
            discard_pending: false,
            cleanup: None,
            checkout_lease: None,
            parent_deleted: false,
            base: None,
            auto_merge: false,
            merge_note: None,
        };
        let mut note = None;
        if let Some(id) = work.existing {
            let prompt = Prompt::internal(
                delegated.prompt.clone(),
                Origin::Task {
                    id: task.clone(),
                    unattended: true,
                },
            );
            let chat = self.load_chat(&work.root, &id)?;
            if chat.run.is_some() {
                // Busy with the user's own turn: wait behind it instead of refusing, like a
                // message the user types while it works.
                chat.queued.push_back(prompt);
                let queued = chat.queued.len();
                self.notify(
                    "turn",
                    json!({"chat": id, "running": true, "queued": queued}),
                );
                note = Some(
                    "That chat was busy, so the message waits in its queue and runs as soon as the current turn ends."
                        .to_string(),
                );
            } else {
                let chat = self.chats.remove(&id).ok_or("That chat is gone.")?;
                self.start_turn(chat, prompt)?;
            }
            delegated.status.state = TaskState::Running;
            self.continue_unfinished_task(&mut delegated, &id);
            if delegated.status.worktree.is_none() {
                // Held while it works, so another task meanwhile gets a work tree of its own.
                delegated.checkout_lease =
                    crate::delegation::reserve_checkout(&checkout_path(&work.root))
                        .ok()
                        .flatten();
            }
            self.notify("chats_changed", json!({"root": work.root}));
        } else {
            let root = PathBuf::from(&work.root);
            if git_has_commits(&root) {
                let mut own_tree = work.worktree;
                if !own_tree {
                    match crate::delegation::reserve_checkout(&checkout_path(&work.root))? {
                        Some(lease) => delegated.checkout_lease = Some(lease),
                        None => {
                            own_tree = true;
                            note = Some(
                                "Started in an isolated git worktree because another task holds the main checkout; it will auto-merge when done cleanly."
                                    .to_string(),
                            );
                        }
                    }
                } else {
                    note = Some(
                        "Started in an isolated git worktree; it will auto-merge when done cleanly."
                            .to_string(),
                    );
                }
                if own_tree {
                    delegated.auto_merge = true;
                    let title = delegated.status.title.clone();
                    delegated.prep_rx = Some(prepare_in_background(move || {
                        let base = crate::git::handoff::snapshot(&root)?;
                        let worktree = crate::git::worktree::create(
                            &root,
                            &NewWorktree::for_task(&title, Some(&base)),
                        )?;
                        Ok(Prepared {
                            worktree: Some(worktree),
                            base: Some(base),
                        })
                    }));
                } else {
                    self.start_delegated_chat(&mut delegated, &work.root, &work.config);
                    if delegated.status.state == TaskState::Failed {
                        return Err(delegated
                            .status
                            .error
                            .unwrap_or_else(|| "The chat did not start.".into()));
                    }
                }
            } else {
                if let Ok(Some(lease)) =
                    crate::delegation::reserve_checkout(&checkout_path(&work.root))
                {
                    delegated.checkout_lease = Some(lease);
                    note = Some(
                        "Started directly in the project folder: not a git repository with commits yet, so no worktree was created."
                            .to_string(),
                    );
                } else {
                    note = Some(
                        "Started directly in the project folder: not a git repository with commits yet, so no worktree was created (another task may be active in this folder)."
                            .to_string(),
                    );
                }
                self.start_delegated_chat(&mut delegated, &work.root, &work.config);
                if delegated.status.state == TaskState::Failed {
                    return Err(delegated
                        .status
                        .error
                        .unwrap_or_else(|| "The chat did not start.".into()));
                }
            }
        }
        delegated.save();
        self.delegations.push(delegated);
        self.notify_delegations_for(&parent);
        Ok((task, note))
    }

    /// `task` goes on in chat `id`, where an earlier task was cut short: it takes that one's place,
    /// and its work tree, so the work is still merged when it ends.
    fn continue_unfinished_task(&mut self, task: &mut HeadlessDelegatedTask, id: &str) {
        let Some(index) = self
            .delegations
            .iter()
            .position(|t| t.resumable() && t.delivered && t.status.chat.as_deref() == Some(id))
        else {
            return;
        };
        let earlier = self.delegations.remove(index);
        earlier.forget();
        if earlier.auto_merge && earlier.status.worktree.is_some() && earlier.base.is_some() {
            task.status.worktree = earlier.status.worktree;
            task.base = earlier.base;
            task.work_root = earlier.work_root;
            task.auto_merge = true;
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
            plan: Some(task.plan_mode),
            ..Prompt::internal(
                task.prompt.clone(),
                Origin::Task {
                    id: task.status.task.clone(),
                    unattended: !task.is_worker()
                        && crate::assistant::is_chats_dir(&task.parent_root),
                },
            )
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
                    json!({"path": wt, "parent_root": task.work_root}),
                );
                wt
            }
            None => task
                .status
                .worker
                .as_ref()
                .map(|w| w.root.clone())
                .unwrap_or_else(|| task.work_root.clone()),
        };
        if !task.is_worker() {
            task.base = prepared.base.clone();
        }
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

    pub(super) fn follow_delegations(&mut self) {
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
            if task.checkout_lease.is_some() && !self.holds_checkout(task) {
                task.checkout_lease = None;
            }
        }

        drop(mark_dirty);
        self.delegations = tasks;
        self.finish_discards(&mut dirty_parents);
        self.start_assistant_auto_merges(&mut dirty_parents);
        let mut tasks = std::mem::take(&mut self.delegations);
        let mut mark_dirty = |parent: &str| {
            if !dirty_parents.iter().any(|p| p == parent) {
                dirty_parents.push(parent.to_string());
            }
        };

        // Reports: a plain task's as soon as it ended (and any auto-merge finished); a worker's
        // once its batch ended.
        for i in 0..tasks.len() {
            let task = &tasks[i];
            if !task.status.state.ended() || task.delivered {
                continue;
            }
            if task.cleanup.is_some() || needs_auto_merge(task) {
                continue;
            }
            if task
                .ended_at
                .is_some_and(|at| at.elapsed() < DELIVERY_DELAY)
            {
                continue;
            }
            let Some(batch) = task.status.worker.as_ref().map(|w| w.batch.clone()) else {
                // The report goes to the conversation the user is in now, not to a chapter
                // that was rotated out (or replaced) while the work ran.
                if tasks[i].follows_assistant()
                    && let Some((chat, parent)) = self.current_assistant_parent()
                    && tasks[i].parent != parent
                {
                    mark_dirty(&tasks[i].parent);
                    tasks[i].rehome(&chat, &parent);
                }
                tasks[i].delivered = true;
                if !crate::delegation::fetched(&tasks[i].dir, &tasks[i].status.task) {
                    let chat_id = tasks[i].parent_chat.clone();
                    let root = tasks[i].parent_root.clone();
                    let is_interrupted = tasks[i].status.state == TaskState::Interrupted;
                    let kept_note = tasks[i]
                        .status
                        .worktree
                        .as_deref()
                        .filter(|_| {
                            tasks[i].auto_merge
                                && tasks[i].merge_note.is_none()
                                && matches!(
                                    tasks[i].status.state,
                                    TaskState::Failed | TaskState::Cancelled | TaskState::Interrupted
                                )
                        })
                        .map(|wt| {
                            format!(
                                "Worktree kept intact at {wt} (no auto-merge was run because the task did not complete cleanly)."
                            )
                        });
                    let text = format_assistant_report(
                        &tasks[i].status,
                        tasks[i].merge_note.as_deref(),
                        kept_note.as_deref(),
                    );
                    if let Some(token) = crate::headless::assistant::routes::token_for(&chat_id) {
                        // This request has its parent on another host. Return only the report.
                        if let Err(e) = crate::headless::assistant::routes::finish(token, &text) {
                            log::warn!("Saving routed report: {e}");
                            tasks[i].delivered = false;
                        }
                    } else if is_interrupted {
                        // Never silently wake the LLM after a restart/crash: persist an
                        // actionable notification instead.
                        if crate::assistant::is_chats_dir(&root) {
                            let title = if tasks[i].status.title.trim().is_empty() {
                                "Task interrupted".to_string()
                            } else {
                                format!("Interrupted: {}", tasks[i].status.title)
                            };
                            self.deliver(&title, &text, true, &chat_id);
                        } else {
                            self.notify(
                                "delegation_notice",
                                json!({"chat": chat_id, "text": text}),
                            );
                        }
                    } else if let Err(e) = self.deliver_to_chat(&chat_id, &root, text.clone()) {
                        // The parent could not take it (chat gone, turn refused): keep the
                        // report where the user sees it rather than dropping it.
                        log::warn!(
                            "headless delegation: report of {} kept as a notice: {e}",
                            tasks[i].status.task
                        );
                        let status = &tasks[i].status;
                        if crate::assistant::is_chats_dir(&root) {
                            let title = if status.title.trim().is_empty() {
                                "Work finished".to_string()
                            } else {
                                status.title.clone()
                            };
                            let failed = status.state != TaskState::Completed;
                            self.deliver(&title, &text, failed, &chat_id);
                        } else {
                            self.notify(
                                "delegation_notice",
                                json!({"chat": chat_id, "text": text}),
                            );
                        }
                    }
                }
                if tasks[i].delivered {
                    tasks[i].save();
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
                if let Err(e) = self.deliver_to_chat(&chat_id, &root, text.clone()) {
                    log::warn!("headless delegation: workers' report kept as a notice: {e}");
                    self.notify("delegation_notice", json!({"chat": chat_id, "text": text}));
                }
            }
            for j in mates {
                tasks[j].delivered = true;
                tasks[j].save();
            }
            mark_dirty(&tasks[i].parent);
        }

        self.delegations = tasks;
        for parent in dirty_parents {
            self.notify_delegations_for(&parent);
        }
    }

    fn start_assistant_auto_merges(&mut self, dirty_parents: &mut Vec<String>) {
        for i in 0..self.delegations.len() {
            if !needs_auto_merge(&self.delegations[i]) {
                continue;
            }
            let root = self.delegations[i].work_root.clone();
            let wt = self.delegations[i].status.worktree.clone().unwrap();
            let base = self.delegations[i].base.clone().unwrap();
            let id = self.delegations[i].status.task.clone();
            let parent = self.delegations[i].parent.clone();
            match crate::delegation::reserve_checkout(&checkout_path(&root)) {
                Ok(Some(lease)) => {
                    self.delegations[i].checkout_lease = Some(lease);
                    self.start_cleanup(i, None, move || {
                        auto_merge_assistant_worktree(&id, &root, &wt, &base)
                    });
                    if !dirty_parents.iter().any(|p| p == &parent) {
                        dirty_parents.push(parent);
                    }
                }
                Ok(None) => {
                    // Serialized behind an active direct task or another merge on this project.
                }
                Err(e) => {
                    let msg =
                        format!("Auto-merge skipped for task {id}; worktree kept at {wt}: {e}");
                    let t = &mut self.delegations[i];
                    t.auto_merge = false;
                    t.merge_note = Some(msg.clone());
                    t.status.error = Some(msg);
                    t.save();
                    if !dirty_parents.iter().any(|p| p == &parent) {
                        dirty_parents.push(parent);
                    }
                }
            }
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
        // The turn that answered this task's prompt ended on its own. The chat may go on with what
        // the user sent after it; a work tree can only be merged once nothing runs in it.
        let own_turn = chat
            .task_turn
            .as_ref()
            .filter(|t| t.task == task.status.task && t.ended == Some(false))
            .filter(|_| !task.is_worker() && task.status.worktree.is_none())
            .map(|t| t.prompt);
        let idle = chat.run.is_none() && chat.queued.is_empty();
        // It said its piece but left subagents working: their results are still to come.
        let background = !task.is_worker()
            && !chat.session.delegated.chats.is_empty()
            && (chat.session.delegated.working() || chat.last_event.elapsed() < BACKGROUND_SETTLE);
        if (!idle && own_turn.is_none()) || background {
            if !task.is_worker() {
                return self.note_task_activity(&task.status.task, &file);
            }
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
        let is_user = |m: &crate::model::ChatMessage| m.role == MsgRole::User;
        let Some(start) = own_turn
            .filter(|&i| messages.get(i).is_some_and(is_user))
            .or_else(|| messages.iter().rposition(is_user))
        else {
            return false;
        };
        let reply = &messages[start + 1..];
        let reply = &reply[..reply.iter().position(is_user).unwrap_or(reply.len())];
        if reply.is_empty() || reply.iter().any(|m| m.streaming) {
            return false;
        }
        if !task.is_worker() && own_turn.is_none() && chat.stopped {
            if chat.last_event.elapsed() < STOP_GRACE {
                return false;
            }
            // Half-done work: not a result, and never merged on its own.
            task.status.state = TaskState::Cancelled;
            task.status.error = Some("The user stopped it in its chat.".into());
            task.status.result = crate::model::last_answer(reply).map(str::to_owned);
            task.ended_at = Some(Instant::now());
            // The assistant reads about it before its next turn; the user knows already.
            task.delivered = task.follows_assistant();
            task.save();
            return true;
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

    /// Title of the task whose report `text` is.
    pub(super) fn reported_task_title(&self, text: &str) -> Option<String> {
        self.delegations
            .iter()
            .find(|t| text.contains(&format!(" {} (", t.status.task)))
            .map(|t| t.status.title.trim().to_string())
            .filter(|title| !title.is_empty())
    }

    /// Remember what running task `id` in chat `file` is doing. Returns whether that changed.
    fn note_task_activity(&mut self, id: &str, file: &str) -> bool {
        let Some(chat) = self.chats.get(file) else {
            return false;
        };
        let activity = if chat.queued.iter().any(|p| p.origin.is_task(id)) {
            Some("waiting for the chat to be free".to_string())
        } else {
            activity_of(&chat.session.messages)
        };
        let needs_approval = chat.pending_approval.is_some();
        match self.task_live.get_mut(id) {
            Some(live) if live.activity == activity && live.needs_approval == needs_approval => {
                false
            }
            Some(live) => {
                live.activity = activity;
                live.needs_approval = needs_approval;
                true
            }
            None => {
                self.task_live.insert(
                    id.to_string(),
                    TaskLive {
                        activity,
                        needs_approval,
                        since: chrono::Local::now().timestamp(),
                    },
                );
                true
            }
        }
    }

    /// Hand a report to chat `chat_id` as its next prompt: steered into the running turn, queued
    /// behind it, or as a new turn. `Err` when the chat could not take it.
    pub(super) fn deliver_to_chat(
        &mut self,
        chat_id: &str,
        root: &str,
        text: String,
    ) -> Result<(), String> {
        self.load_chat(root, chat_id)?;
        let is_running = self.chats.get(chat_id).is_some_and(|c| c.run.is_some());
        if is_running {
            if let Some(chat) = self.chats.get_mut(chat_id) {
                if let Some(run) = &chat.run
                    && run.steer_available
                {
                    run.steer.push(text);
                    return Ok(());
                }
                chat.queued
                    .push_back(Prompt::internal(text, Origin::System));
                let queued = chat.queued.len();
                self.notify(
                    "turn",
                    json!({"chat": chat_id, "running": true, "queued": queued}),
                );
            }
            return Ok(());
        }
        let chat = self.chats.remove(chat_id).ok_or("The chat is gone.")?;
        self.start_turn(chat, Prompt::internal(text, Origin::System))
            .map(|_| ())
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
            plan: (access == Access::ReadOnly).then_some(true),
            ..Prompt::internal(text, Origin::User)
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
        let (id, worker) = (task.status.task.clone(), task.is_worker());
        let chat_file = task.status.chat.clone();
        if let Some(file) = chat_file.as_deref()
            && let Some(chat) = self.chats.get_mut(file)
        {
            if !worker && chat.queued.iter().any(|p| p.origin.is_task(&id)) {
                // It still waits behind something else, which is not this task's to stop.
                chat.queued.retain(|p| !p.origin.is_task(&id));
                let (running, queued) = (chat.run.is_some(), chat.queued.len());
                self.notify(
                    "turn",
                    json!({"chat": file, "running": running, "queued": queued}),
                );
            } else {
                chat.queued.retain(|p| p.origin == Origin::System);
                if let Some(run) = &chat.run {
                    run.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                }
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
        if let Some(answer) = crate::orchestrator::merge_without_tree(id, &t.status) {
            let msg = answer?;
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
                let was_assistant_auto_merge = t.auto_merge && !t.is_worker();
                let t = &mut self.delegations[i];
                t.cleanup = None;
                t.discard_pending = false;
                if was_assistant_auto_merge {
                    t.checkout_lease = None;
                    t.auto_merge = false;
                    let note = match &result {
                        Ok(msg) | Err(msg) => msg.clone(),
                    };
                    t.merge_note = Some(note);
                }
                crate::orchestrator::record_cleanup(&mut t.status, &result);
                t.save();
                if let Some(reply) = reply {
                    crate::orchestrator::reply(&t.dir, reply, &result);
                }
                if result.is_ok()
                    && let Some(wt) = root.as_deref()
                {
                    self.worktree_removed(wt);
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

    pub(super) fn close_worktree_sessions(&mut self, wt: &str) {
        let wt_norm = crate::session_store::normalize_root(wt);
        let wt_canon = Path::new(&wt_norm).canonicalize().ok();
        let to_close: Vec<String> = self
            .chats
            .iter()
            .filter(|(_, c)| {
                let root_norm = crate::session_store::normalize_root(&c.root);
                root_norm == wt_norm
                    || wt_canon.as_deref().is_some_and(|wc| {
                        Path::new(&root_norm)
                            .canonicalize()
                            .ok()
                            .is_some_and(|rc| rc == wc)
                    })
            })
            .map(|(id, c)| acp_session_key_for(id, c.session.config.as_ref()))
            .collect();
        for acp_key in to_close {
            self.acp.close(&acp_key);
        }
    }

    pub(super) fn recorded_worktree_base(&self, wt: &str) -> Option<String> {
        let wt_norm = crate::session_store::normalize_root(wt);
        self.delegations.iter().rev().find_map(|t| {
            let task_wt = t.status.worktree.as_deref()?;
            (crate::session_store::normalize_root(task_wt) == wt_norm)
                .then(|| {
                    t.base
                        .clone()
                        .or_else(|| t.status.worker.as_ref()?.base.clone())
                })
                .flatten()
        })
    }

    /// A task that has not ended works in project `root` (its own folder, not a work tree).
    pub(super) fn project_has_active_task(&self, root: &str) -> bool {
        self.delegations.iter().any(|t| {
            !t.status.state.ended()
                && t.status.worktree.is_none()
                && crate::session_store::normalize_root(&t.work_root) == root
        })
    }

    pub(super) fn worktree_has_active_chat(&self, wt: &str) -> bool {
        let wt_norm = crate::session_store::normalize_root(wt);
        let wt_canon = Path::new(&wt_norm).canonicalize().ok();
        let same = |candidate: &str| {
            let norm = crate::session_store::normalize_root(candidate);
            norm == wt_norm
                || wt_canon.as_deref().is_some_and(|wc| {
                    Path::new(&norm)
                        .canonicalize()
                        .ok()
                        .is_some_and(|rc| rc == wc)
                })
        };
        let active_chat = self
            .chats
            .iter()
            .any(|(_, c)| same(&c.root) && (c.run.is_some() || c.pending_approval.is_some()));
        let active_task = self.delegations.iter().any(|t| {
            t.status.worktree.as_deref().is_some_and(same)
                && (!t.status.state.ended() || t.cleanup.is_some())
        });
        active_chat || active_task
    }
}

fn short_chat_id(file: &str) -> &str {
    Path::new(file)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file)
}

fn save_task_record(dir: &Path, task: &HeadlessDelegatedTask) {
    if !crate::delegation::safe_task_id(&task.status.task) {
        return;
    }
    let path = crate::delegation::task_record_path(dir, &task.status.task);
    let record = crate::delegation::TaskRecord {
        status: task.status.clone(),
        parent: task.parent.clone(),
        parent_chat: task.parent_chat.clone(),
        parent_root: task.parent_root.clone(),
        work_root: task.work_root.clone(),
        delivered: task.delivered,
        auto_merge: task.auto_merge,
        base: task.base.clone(),
        merge_note: task.merge_note.clone(),
    };
    if let Err(e) = crate::delegation::write_json(&path, &record) {
        log::warn!("headless delegation: saving task {}: {e}", task.status.task);
    }
}

fn interrupted_task_error(status: &Status) -> String {
    let mut msg = match status.chat.as_deref() {
        Some(chat) => format!(
            "Interrupted by a server restart before finishing. Resume with message_chat on \"{}\" or inspect its chat.",
            short_chat_id(chat)
        ),
        None => "Interrupted by a server restart before it finished starting.".to_string(),
    };
    if let Some(wt) = status.worktree.as_deref() {
        if matches!(Path::new(wt).try_exists(), Ok(false)) {
            msg.push_str(&format!(" Its work tree is missing at {wt}."));
        } else {
            msg.push_str(&format!(" Worktree kept intact at {wt}."));
        }
    }
    msg
}

const MAX_DELEGATED_REPORT_CHARS: usize = 1500;
const POST_MERGE_CHECK_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PostMergeCheck {
    Passed,
    Failed(String),
    NotApplicable,
    Unavailable(String),
}

/// Truncate `text` to at most `max_chars` Unicode scalar values, preferring a line boundary in the
/// last third of the window so reports stay readable and never split UTF-8 characters.
fn truncate_utf8(text: &str, max_chars: usize) -> (String, bool) {
    if text.chars().count() <= max_chars {
        return (text.to_string(), false);
    }
    let byte_limit = text
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(idx, _)| idx);
    let slice = &text[..byte_limit];
    let min_nl = byte_limit * 2 / 3;
    let cut = slice
        .rfind('\n')
        .filter(|&pos| pos >= min_nl)
        .unwrap_or(byte_limit);
    (text[..cut].trim_end().to_string(), true)
}

fn format_assistant_report(
    status: &Status,
    merge_note: Option<&str>,
    kept_worktree_note: Option<&str>,
) -> String {
    let mut bounded = status.clone();
    let mut truncated = false;
    if let Some(result) = bounded.result.as_deref() {
        let (short, did_truncate) = truncate_utf8(result.trim(), MAX_DELEGATED_REPORT_CHARS);
        bounded.result = Some(short);
        truncated = did_truncate;
    }
    let mut text = report_message(&bounded);
    if truncated {
        let chat_ref = status
            .chat
            .as_deref()
            .map(|c| {
                Path::new(c)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(c)
            })
            .unwrap_or("unknown");
        text.push_str(&format!(
            "\n\n[Report truncated at {MAX_DELEGATED_REPORT_CHARS} chars; use chat_read on \"{chat_ref}\" for full details.]"
        ));
    }
    if let Some(note) = merge_note
        && status.error.as_deref() != Some(note)
    {
        text.push_str(&format!("\n\nWorktree: {note}"));
    } else if let Some(note) = kept_worktree_note {
        text.push_str(&format!("\n\n{note}"));
    }
    text
}

fn summarize_check_error(stderr: &str, stdout: &str) -> String {
    let source = if !stderr.trim().is_empty() {
        stderr
    } else {
        stdout
    };
    let error_lines: Vec<&str> = source
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter(|l| l.contains("error") || l.contains("-->"))
        .take(6)
        .collect();
    let chosen: Vec<&str> = if error_lines.is_empty() {
        source
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(5)
            .collect()
    } else {
        error_lines
    };
    truncate_utf8(&chosen.join("\n"), 500).0
}

pub(super) fn run_post_merge_check(root: &Path, timeout: Duration) -> PostMergeCheck {
    if !root.join("Cargo.toml").is_file() {
        return PostMergeCheck::NotApplicable;
    }
    let mut cmd = std::process::Command::new("cargo");
    cmd.args(["check", "--lib", "--message-format=short"])
        .current_dir(root)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return PostMergeCheck::Unavailable(format!("could not run cargo check: {e}")),
    };
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut s) = stdout_pipe {
            let _ = std::io::Read::read_to_string(&mut s, &mut buf);
        }
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut s) = stderr_pipe {
            let _ = std::io::Read::read_to_string(&mut s, &mut buf);
        }
        buf
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_reader.join();
                    let _ = stderr_reader.join();
                    return PostMergeCheck::Unavailable(format!(
                        "cargo check timed out after {}s",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return PostMergeCheck::Unavailable(format!("cargo check wait error: {e}"));
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    if status.success() {
        PostMergeCheck::Passed
    } else {
        PostMergeCheck::Failed(summarize_check_error(&stderr, &stdout))
    }
}

fn git_has_commits(root: &Path) -> bool {
    git2::Repository::discover(root)
        .and_then(|repo| {
            repo.head()
                .and_then(|head| head.peel_to_commit())
                .map(|_| ())
        })
        .is_ok()
}

fn needs_auto_merge(t: &HeadlessDelegatedTask) -> bool {
    t.auto_merge
        && t.status.state == TaskState::Completed
        && t.status.worktree.is_some()
        && t.base.is_some()
        && t.cleanup.is_none()
}

fn auto_merge_assistant_worktree(
    id: &str,
    root: &str,
    wt: &str,
    base: &str,
) -> Result<String, String> {
    auto_merge_assistant_worktree_with_check(id, root, wt, base, |dir| {
        run_post_merge_check(dir, POST_MERGE_CHECK_TIMEOUT)
    })
}

pub(super) fn auto_merge_assistant_worktree_with_check(
    id: &str,
    root: &str,
    wt: &str,
    base: &str,
    check: impl FnOnce(&Path) -> PostMergeCheck,
) -> Result<String, String> {
    let applied = crate::git::handoff::apply_onto(Path::new(root), Path::new(wt), base)
        .map_err(|e| format!("Auto-merge skipped for task {id}; worktree kept at {wt}: {e}"))?;
    // Read before the work tree goes, and its name with it.
    let shown = match crate::git::worktree::info(Path::new(wt)) {
        Some(info) => format!("\"{}\" ({wt})", info.label()),
        None => wt.to_string(),
    };
    if !applied.conflicts.is_empty() || !applied.unresolved.is_empty() {
        let mut parts = Vec::new();
        if !applied.conflicts.is_empty() {
            parts.push(format!(
                "conflict markers left in: {}",
                applied.conflicts.join(", ")
            ));
        }
        if !applied.unresolved.is_empty() {
            parts.push(format!(
                "unresolved binary/deleted paths (main checkout kept its version): {}",
                applied.unresolved.join(", ")
            ));
        }
        return Err(format!(
            "Auto-merge stopped with conflicts ({}). Worktree {shown} kept intact.",
            parts.join("; ")
        ));
    }
    if applied.files.is_empty() {
        let removed = crate::orchestrator::remove_applied_tree(Path::new(wt), &applied.tree)?;
        return Ok(format!(
            "No file changes were made; removed worktree {shown} {}.",
            removed.branch_note()
        ));
    }
    let files = applied.files.join(", ");
    let count = applied.files.len();
    match check(Path::new(root)) {
        PostMergeCheck::Passed => {
            let removed = crate::orchestrator::remove_applied_tree(Path::new(wt), &applied.tree)?;
            Ok(format!(
                "Merged {count} file(s) cleanly into the main checkout as uncommitted changes ({files}), `cargo check --lib` passed, and removed worktree {shown} {}.",
                removed.branch_note()
            ))
        }
        PostMergeCheck::Failed(err) => Err(format!(
            "Merged {count} file(s) cleanly into the main checkout ({files}), but `cargo check --lib` failed. Worktree {shown} kept for inspection.\n{err}"
        )),
        PostMergeCheck::NotApplicable => {
            let removed = crate::orchestrator::remove_applied_tree(Path::new(wt), &applied.tree)?;
            Ok(format!(
                "Merged {count} file(s) cleanly into the main checkout as uncommitted changes ({files}); merged without conflicts, but not tested together with the rest. Removed worktree {shown} {}.",
                removed.branch_note()
            ))
        }
        PostMergeCheck::Unavailable(reason) => {
            let removed = crate::orchestrator::remove_applied_tree(Path::new(wt), &applied.tree)?;
            Ok(format!(
                "Merged {count} file(s) cleanly into the main checkout as uncommitted changes ({files}); merged without conflicts, but not tested together with the rest ({reason}). Removed worktree {shown} {}.",
                removed.branch_note()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo(name: &str) -> PathBuf {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), name, "d");
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init"]);
        git(&dir, &["config", "core.autocrlf", "false"]);
        git(&dir, &["config", "user.name", "Test"]);
        git(&dir, &["config", "user.email", "test@example.com"]);
        std::fs::write(dir.join("a.txt"), "line1\n").unwrap();
        git(&dir, &["add", "a.txt"]);
        git(&dir, &["commit", "-m", "init"]);
        dir.canonicalize().unwrap()
    }

    fn branch_exists(repo: &Path, branch: &str) -> bool {
        Command::new("git")
            .args([
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ])
            .current_dir(repo)
            .status()
            .is_ok_and(|s| s.success())
    }

    fn current_branch(dir: &Path) -> String {
        let out = Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn test_server_with_assistant(name: &str) -> (Server, String, String, PathBuf) {
        crate::secrets::use_mock_store();
        let (tx, _rx) = mpsc::channel();
        let mut server = Server::new(tx, crate::headless::AgentExecutor::new().unwrap(), false);
        server.settings_pinned = true;
        // Isolate assistant chat files per test so parallel tests sharing `chats_dir()` stay clean.
        let asst_dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), name, "asst")
            .join("oxi-assistant");
        std::fs::create_dir_all(&asst_dir).unwrap();
        let asst_root = crate::session_store::normalize_root(
            &asst_dir.canonicalize().unwrap().to_string_lossy(),
        );
        let config = SessionConfig::from_provider(server.settings.active_config());
        let mut chat = Chat::new(asst_root.clone(), empty_session("Assistant".into(), config));
        chat.save().unwrap();
        let chat_id = chat.id().unwrap().to_string();
        let acp_key = acp_session_key_for(&chat_id, chat.session.config.as_ref());
        let mailbox = crate::delegation::dir_for(&acp_key);
        std::fs::create_dir_all(&mailbox).unwrap();
        server.chats.insert(chat_id.clone(), chat);
        (server, chat_id, asst_root, mailbox)
    }

    fn pump_until(server: &mut Server, mut done: impl FnMut(&Server) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(server) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for delegation"
            );
            server.follow_delegations();
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn make_worktree_task(
        server: &Server,
        parent_chat: &str,
        parent_root: &str,
        mailbox: &Path,
        repo: &Path,
    ) -> (HeadlessDelegatedTask, PathBuf, String) {
        let base = crate::git::handoff::snapshot(repo).unwrap();
        let wt = crate::git::worktree::create(repo, &NewWorktree::for_task("Do it", Some(&base)))
            .unwrap();
        let wt_norm = crate::session_store::normalize_root(&wt.to_string_lossy());
        let branch = current_branch(&wt);
        let parent_acp = acp_session_key_for(
            parent_chat,
            server.chats[parent_chat].session.config.as_ref(),
        );
        let task = HeadlessDelegatedTask {
            dir: mailbox.to_path_buf(),
            parent: parent_acp,
            parent_chat: parent_chat.to_string(),
            parent_root: parent_root.to_string(),
            work_root: crate::session_store::normalize_root(&repo.to_string_lossy()),
            status: Status {
                task: format!("t{:08x}", rand::random::<u32>()),
                state: TaskState::Completed,
                provider: "openai".into(),
                model: "test".into(),
                title: "WT task".into(),
                chat: None,
                worktree: Some(wt_norm),
                result: Some("Done concisely.".into()),
                error: None,
                worker: None,
            },
            prompt: "task".into(),
            plan_mode: false,
            prep_rx: None,
            ended_at: Some(Instant::now() - Duration::from_secs(5)),
            delivered: false,
            discard_pending: false,
            cleanup: None,
            checkout_lease: None,
            parent_deleted: false,
            base: Some(base),
            auto_merge: true,
            merge_note: None,
        };
        (task, wt, branch)
    }

    #[test]
    fn assistant_second_concurrent_task_gets_auto_worktree_with_snapshot() {
        let repo = init_repo("asst_wt_select");
        std::fs::write(repo.join("a.txt"), "uncommitted\n").unwrap();
        let repo_str = crate::session_store::normalize_root(&repo.to_string_lossy());
        let (mut server, _chat_id, _asst_root, mailbox) =
            test_server_with_assistant("asst_wt_select");
        let cfg = server.settings.active_config().clone();

        // First task acquires the main checkout lease (will fail to hit a real API, so construct
        // an active direct task holding the lease directly).
        let lease = crate::delegation::reserve_checkout(&checkout_path(&repo_str))
            .unwrap()
            .expect("first lease must succeed");
        let parent_acp =
            acp_session_key_for(&_chat_id, server.chats[&_chat_id].session.config.as_ref());
        server.delegations.push(HeadlessDelegatedTask {
            dir: mailbox.clone(),
            parent: parent_acp,
            parent_chat: _chat_id.clone(),
            parent_root: _asst_root.clone(),
            work_root: repo_str.clone(),
            status: Status {
                task: "t_direct".into(),
                state: TaskState::Running,
                provider: "openai".into(),
                model: "test".into(),
                title: "Direct".into(),
                chat: None,
                worktree: None,
                result: None,
                error: None,
                worker: None,
            },
            prompt: "direct".into(),
            plan_mode: false,
            prep_rx: None,
            ended_at: None,
            delivered: false,
            discard_pending: false,
            cleanup: None,
            checkout_lease: Some(lease),
            parent_deleted: false,
            base: None,
            auto_merge: false,
            merge_note: None,
        });

        // Second simultaneous task with worktree=false automatically gets a worktree + snapshot.
        let (task_id, note) = server
            .start_assistant_task(
                &mailbox,
                AssistantWork {
                    root: repo_str.clone(),
                    config: cfg,
                    title: "Second".into(),
                    prompt: "Edit in isolation".into(),
                    worktree: false,
                    existing: None,
                },
            )
            .unwrap();
        assert!(
            note.as_deref().is_some_and(|n| n.contains("worktree")),
            "expected auto-worktree note: {note:?}"
        );
        let idx = server
            .delegations
            .iter()
            .position(|t| t.status.task == task_id)
            .unwrap();
        assert!(server.delegations[idx].auto_merge);
        let rx = server.delegations[idx].prep_rx.take().expect("prep_rx set");
        let prepared = rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .expect("worktree prepared");
        let wt = prepared.worktree.expect("worktree path");
        assert!(prepared.base.is_some(), "snapshot base saved");
        assert_eq!(
            std::fs::read_to_string(wt.join("a.txt")).unwrap(),
            "uncommitted\n",
            "worktree snapshot must include uncommitted changes"
        );
        let _ = crate::orchestrator::remove_worker_tree(&wt);
    }

    #[test]
    fn auto_merge_cleanup_keeps_a_branch_the_agent_switched_to() {
        let repo = init_repo("asst_wt_user_branch");
        git(&repo, &["branch", "feature"]);
        let base = crate::git::handoff::snapshot(&repo).unwrap();
        let new = NewWorktree::for_task("Fix login", Some(&base));
        let wt = crate::git::worktree::create(&repo, &new).unwrap();
        assert_eq!(current_branch(&wt), "oxi/fix-login");
        git(&wt, &["checkout", "-q", "feature"]);
        std::fs::write(wt.join("added.txt"), "new\n").unwrap();
        let report = auto_merge_assistant_worktree_with_check(
            "t1",
            &repo.to_string_lossy(),
            &wt.to_string_lossy(),
            &base,
            |_| PostMergeCheck::NotApplicable,
        )
        .unwrap();
        assert!(
            report.contains("\"Fix login\"") && report.contains("`feature` was kept"),
            "{report}"
        );
        assert!(!wt.exists() && branch_exists(&repo, "feature"));
    }

    #[test]
    fn assistant_auto_merge_clean_merges_and_removes_worktree() {
        let repo = init_repo("asst_wt_clean");
        let (mut server, chat_id, asst_root, mailbox) = test_server_with_assistant("asst_wt_clean");
        let (task, wt, branch) = make_worktree_task(&server, &chat_id, &asst_root, &mailbox, &repo);
        std::fs::write(wt.join("a.txt"), "line1\nline2\n").unwrap();
        std::fs::write(wt.join("added.txt"), "new file\n").unwrap();
        server.delegations.push(task);

        pump_until(&mut server, |s| s.delegations[0].delivered);

        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "line1\nline2\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("added.txt")).unwrap(),
            "new file\n"
        );
        assert!(!wt.exists(), "worktree should be removed");
        assert!(
            !branch_exists(&repo, &branch),
            "oxi branch should be removed"
        );
        let note = server.delegations[0].merge_note.as_deref().unwrap_or("");
        assert!(
            note.contains("Merged")
                && note.contains("Removed")
                && note.contains("merged without conflicts, but not tested together with the rest"),
            "{note}"
        );
        assert!(server.delegations[0].checkout_lease.is_none());
    }

    #[test]
    fn assistant_auto_merge_no_changes_removes_worktree() {
        let repo = init_repo("asst_wt_empty");
        let (mut server, chat_id, asst_root, mailbox) = test_server_with_assistant("asst_wt_empty");
        let (task, wt, branch) = make_worktree_task(&server, &chat_id, &asst_root, &mailbox, &repo);
        server.delegations.push(task);

        pump_until(&mut server, |s| s.delegations[0].delivered);

        assert!(!wt.exists(), "empty worktree should be removed");
        assert!(
            !branch_exists(&repo, &branch),
            "oxi branch should be removed"
        );
        let note = server.delegations[0].merge_note.as_deref().unwrap_or("");
        assert!(note.contains("No file changes"), "{note}");
    }

    #[test]
    fn assistant_auto_merge_conflict_keeps_worktree_and_reports_files() {
        let repo = init_repo("asst_wt_conflict");
        let (mut server, chat_id, asst_root, mailbox) =
            test_server_with_assistant("asst_wt_conflict");
        let (task, wt, branch) = make_worktree_task(&server, &chat_id, &asst_root, &mailbox, &repo);
        std::fs::write(repo.join("a.txt"), "main edit\n").unwrap();
        std::fs::write(wt.join("a.txt"), "worker edit\n").unwrap();
        server.delegations.push(task);

        pump_until(&mut server, |s| s.delegations[0].delivered);

        assert!(wt.exists(), "conflicting worktree must be kept");
        assert!(
            branch_exists(&repo, &branch),
            "conflicting branch must be kept"
        );
        let note = server.delegations[0].merge_note.as_deref().unwrap_or("");
        assert!(
            note.contains("a.txt") && note.contains("conflict"),
            "expected conflict report with filename: {note}"
        );
        assert_eq!(server.delegations[0].status.error.as_deref(), Some(note));
        let _ = crate::orchestrator::remove_worker_tree(&wt);
    }

    #[test]
    fn assistant_failed_task_keeps_worktree_untouched() {
        let repo = init_repo("asst_wt_failed");
        let (mut server, chat_id, asst_root, mailbox) =
            test_server_with_assistant("asst_wt_failed");
        let (mut task, wt, branch) =
            make_worktree_task(&server, &chat_id, &asst_root, &mailbox, &repo);
        std::fs::write(wt.join("a.txt"), "partial work\n").unwrap();
        task.status.state = TaskState::Failed;
        task.status.error = Some("agent failed".into());
        server.delegations.push(task);

        pump_until(&mut server, |s| s.delegations[0].delivered);

        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "line1\n",
            "main checkout must stay untouched on failure"
        );
        assert!(wt.exists(), "failed worktree must be kept");
        assert!(branch_exists(&repo, &branch), "failed branch must be kept");
        assert!(server.delegations[0].merge_note.is_none());
        let _ = crate::orchestrator::remove_worker_tree(&wt);
    }

    #[test]
    fn post_merge_check_passed_removes_worktree() {
        let repo = init_repo("asst_wt_chk_ok");
        let base = crate::git::handoff::snapshot(&repo).unwrap();
        let wt = crate::git::worktree::create(&repo, &NewWorktree::for_task("Do it", Some(&base)))
            .unwrap();
        let branch = current_branch(&wt);
        std::fs::write(wt.join("a.txt"), "line1\nok\n").unwrap();

        let msg = auto_merge_assistant_worktree_with_check(
            "t1",
            &repo.to_string_lossy(),
            &wt.to_string_lossy(),
            &base,
            |_| PostMergeCheck::Passed,
        )
        .unwrap();
        assert!(msg.contains("cargo check --lib` passed"), "{msg}");
        assert!(!wt.exists());
        assert!(!branch_exists(&repo, &branch));
    }

    #[test]
    fn post_merge_check_failed_keeps_worktree_and_summarizes_error() {
        let repo = init_repo("asst_wt_chk_fail");
        let base = crate::git::handoff::snapshot(&repo).unwrap();
        let wt = crate::git::worktree::create(&repo, &NewWorktree::for_task("Do it", Some(&base)))
            .unwrap();
        let branch = current_branch(&wt);
        std::fs::write(wt.join("a.txt"), "line1\nbroken\n").unwrap();

        let err = auto_merge_assistant_worktree_with_check(
            "t2",
            &repo.to_string_lossy(),
            &wt.to_string_lossy(),
            &base,
            |_| PostMergeCheck::Failed("error[E0425]: cannot find value `x`".into()),
        )
        .unwrap_err();
        assert!(err.contains("cargo check --lib` failed"), "{err}");
        assert!(err.contains("E0425"), "{err}");
        assert!(wt.exists(), "worktree must be kept when build check fails");
        assert!(branch_exists(&repo, &branch));
        let _ = crate::orchestrator::remove_worker_tree(&wt);
    }

    #[test]
    fn post_merge_check_not_applicable_and_unavailable_finalize_with_note() {
        for (tag, result) in [
            ("asst_wt_chk_na", PostMergeCheck::NotApplicable),
            (
                "asst_wt_chk_to",
                PostMergeCheck::Unavailable("cargo check timed out after 60s".into()),
            ),
        ] {
            let repo = init_repo(tag);
            let base = crate::git::handoff::snapshot(&repo).unwrap();
            let wt =
                crate::git::worktree::create(&repo, &NewWorktree::for_task("Do it", Some(&base)))
                    .unwrap();
            let branch = current_branch(&wt);
            std::fs::write(wt.join("a.txt"), "line1\nupdated\n").unwrap();

            let msg = auto_merge_assistant_worktree_with_check(
                "t3",
                &repo.to_string_lossy(),
                &wt.to_string_lossy(),
                &base,
                |_| result.clone(),
            )
            .unwrap();
            assert!(
                msg.contains("merged without conflicts, but not tested together with the rest"),
                "{msg}"
            );
            assert!(!wt.exists());
            assert!(!branch_exists(&repo, &branch));
        }
    }

    #[test]
    fn delegated_report_short_is_unmodified() {
        let status = Status {
            task: "d1".into(),
            state: TaskState::Completed,
            provider: "openai".into(),
            model: "test".into(),
            title: "Short".into(),
            chat: Some("/tmp/session-short123.json".into()),
            worktree: None,
            result: Some("All tests passed.".into()),
            error: None,
            worker: None,
        };
        let out = format_assistant_report(&status, Some("Merged cleanly."), None);
        assert!(out.contains("All tests passed."));
        assert!(!out.contains("truncated"));
        assert!(out.contains("Worktree: Merged cleanly."));
    }

    #[test]
    fn delegated_report_long_utf8_truncates_cleanly_with_chat_id() {
        let line = "Modificare finalizată cu succes — verificări ✅ șțâîă\n";
        let long_report = line.repeat(60);
        assert!(long_report.chars().count() > MAX_DELEGATED_REPORT_CHARS);
        let status = Status {
            task: "d2".into(),
            state: TaskState::Completed,
            provider: "openai".into(),
            model: "test".into(),
            title: "Long".into(),
            chat: Some("/tmp/ws/session-abc123.json".into()),
            worktree: None,
            result: Some(long_report),
            error: None,
            worker: None,
        };
        let out = format_assistant_report(&status, Some("Merged 2 file(s)."), None);
        assert!(out.contains("Task d2"));
        assert!(out.contains("chat_read on \"session-abc123\""), "{out}");
        assert!(out.contains("Worktree: Merged 2 file(s)."), "{out}");
        assert!(
            out.chars().count() < 1900,
            "unexpected length: {}",
            out.chars().count()
        );
    }

    #[test]
    fn reconcile_marks_inflight_tasks_interrupted_and_is_idempotent() {
        let records_dir =
            crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "reconcile_tasks", "d");
        std::fs::create_dir_all(&records_dir).unwrap();
        let existing_wt =
            crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "reconcile_wt", "d");
        std::fs::create_dir_all(&existing_wt).unwrap();
        let missing_wt = existing_wt.with_file_name("does-not-exist-wt");
        let real_asst_dir = crate::assistant::chats_dir();
        std::fs::create_dir_all(&real_asst_dir).unwrap();
        let real_asst_root = crate::session_store::normalize_root(
            &real_asst_dir.canonicalize().unwrap().to_string_lossy(),
        );
        let (mut server, chat_id, _asst_root, _mailbox) =
            test_server_with_assistant("reconcile_asst");
        let parent_acp =
            acp_session_key_for(&chat_id, server.chats[&chat_id].session.config.as_ref());

        let write_rec =
            |id: &str, state: TaskState, delivered: bool, chat: Option<&str>, wt: Option<&Path>| {
                let rec = crate::delegation::TaskRecord {
                    status: Status {
                        task: id.into(),
                        state,
                        provider: "openai".into(),
                        model: "test".into(),
                        title: format!("Task {id}"),
                        chat: chat.map(str::to_string),
                        worktree: wt
                            .map(|p| crate::session_store::normalize_root(&p.to_string_lossy())),
                        result: (state == TaskState::Completed).then(|| "finished".into()),
                        error: None,
                        worker: None,
                    },
                    parent: parent_acp.clone(),
                    parent_chat: chat_id.clone(),
                    parent_root: real_asst_root.clone(),
                    work_root: real_asst_root.clone(),
                    delivered,
                    auto_merge: true,
                    base: Some("abc123".into()),
                    merge_note: None,
                };
                crate::delegation::write_json(
                    &crate::delegation::task_record_path(&records_dir, id),
                    &rec,
                )
                .unwrap();
            };

        write_rec(
            "d0000001",
            TaskState::Running,
            false,
            Some("/tmp/ws/session-resume1.json"),
            Some(&existing_wt),
        );
        write_rec(
            "d0000002",
            TaskState::Starting,
            false,
            None,
            Some(&missing_wt),
        );
        write_rec("d0000003", TaskState::Completed, false, None, None);
        write_rec("d0000004", TaskState::Completed, true, None, None);
        write_rec("d0000005", TaskState::Rejected, false, None, None);

        server.reconcile_delegated_tasks_in(&records_dir);
        // Calling twice must not duplicate tasks.
        server.reconcile_delegated_tasks_in(&records_dir);

        assert_eq!(server.delegations.len(), 3);

        let running = server
            .delegations
            .iter()
            .find(|t| t.status.task == "d0000001")
            .unwrap();
        assert_eq!(running.status.state, TaskState::Interrupted);
        assert!(!running.delivered);
        let err = running.status.error.as_deref().unwrap_or("");
        assert!(err.contains("session-resume1"), "{err}");
        assert!(err.contains("message_chat"), "{err}");
        assert!(err.contains("Worktree kept intact"), "{err}");
        assert_eq!(running.base.as_deref(), Some("abc123"));
        assert!(running.auto_merge);
        // Reconciled state was persisted back to disk.
        let disk: crate::delegation::TaskRecord = serde_json::from_slice(
            &std::fs::read(crate::delegation::task_record_path(
                &records_dir,
                "d0000001",
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(disk.status.state, TaskState::Interrupted);
        assert_eq!(
            serde_json::to_value(disk.status.state).unwrap(),
            json!("interrupted")
        );
        assert!(crate::delegation::describe(&disk.status).contains("interrupted"));

        let starting = server
            .delegations
            .iter()
            .find(|t| t.status.task == "d0000002")
            .unwrap();
        assert_eq!(starting.status.state, TaskState::Interrupted);
        let s_err = starting.status.error.as_deref().unwrap_or("");
        assert!(s_err.contains("before it finished starting"), "{s_err}");
        assert!(s_err.contains("missing at"), "{s_err}");

        let undelivered = server
            .delegations
            .iter()
            .find(|t| t.status.task == "d0000003")
            .unwrap();
        assert_eq!(undelivered.status.state, TaskState::Completed);
        assert!(!undelivered.delivered);

        assert!(
            server
                .interrupted_assistant_tasks_note()
                .contains("d0000001")
        );
        let _ = std::fs::remove_dir_all(&records_dir);
        let _ = std::fs::remove_dir_all(&existing_wt);
    }

    #[test]
    fn interrupted_assistant_task_records_delivery_without_running_turn_or_merging() {
        let repo = init_repo("asst_wt_interrupted");
        let real_asst_dir = crate::assistant::chats_dir();
        std::fs::create_dir_all(&real_asst_dir).unwrap();
        let real_asst_root = crate::session_store::normalize_root(
            &real_asst_dir.canonicalize().unwrap().to_string_lossy(),
        );
        let (mut server, chat_id, _asst_root, mailbox) =
            test_server_with_assistant("asst_wt_interrupted");
        let (mut task, wt, branch) =
            make_worktree_task(&server, &chat_id, &real_asst_root, &mailbox, &repo);
        std::fs::write(wt.join("a.txt"), "partial\n").unwrap();
        task.status.task = "d1111111".into();
        task.status.state = TaskState::Interrupted;
        task.status.title = "Refactor auth".into();
        task.status.chat = Some("/tmp/ws/session-auth1.json".into());
        task.status.error = Some(interrupted_task_error(&task.status));
        task.ended_at = None;
        let deliveries_before = server.assistant_get().unwrap()["deliveries"]
            .as_array()
            .map_or(0, Vec::len);
        server.delegations.push(task);

        server.follow_delegations();

        assert!(server.delegations[0].delivered);
        assert!(
            server.chats[&chat_id].run.is_none(),
            "must not auto-run LLM"
        );
        let deliveries = server.assistant_get().unwrap()["deliveries"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(deliveries.len(), deliveries_before + 1);
        let delivery = deliveries.last().unwrap();
        assert_eq!(delivery["failed"], json!(true));
        let title = delivery["title"].as_str().unwrap_or("");
        let text = delivery["text"].as_str().unwrap_or("");
        assert!(title.contains("Interrupted: Refactor auth"), "{delivery}");
        assert!(text.contains("session-auth1"), "{delivery}");
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "line1\n",
            "main checkout must remain untouched"
        );
        assert!(wt.exists(), "interrupted worktree must be kept");
        assert!(branch_exists(&repo, &branch));

        // Delivered state persisted in task_records_dir and cleaned up on dismiss.
        let rec_path =
            crate::delegation::task_record_path(&crate::delegation::task_records_dir(), "d1111111");
        let persisted: crate::delegation::TaskRecord =
            serde_json::from_slice(&std::fs::read(&rec_path).unwrap()).unwrap();
        assert!(persisted.delivered);
        assert_eq!(persisted.status.state, TaskState::Interrupted);

        let parent = server.delegations[0].parent.clone();
        server
            .rpc_dismiss_delegation(&json!({"parent": parent, "task": "d1111111"}))
            .unwrap();
        assert!(server.delegations.is_empty());
        assert!(!rec_path.exists());
        let _ = crate::orchestrator::remove_worker_tree(&wt);
    }

    #[test]
    fn assistant_tasks_follow_it_to_a_new_chapter() {
        let real_asst_dir = crate::assistant::chats_dir();
        std::fs::create_dir_all(&real_asst_dir).unwrap();
        let real_asst_root = crate::session_store::normalize_root(
            &real_asst_dir.canonicalize().unwrap().to_string_lossy(),
        );
        let (mut server, chat_id, asst_root, mailbox) =
            test_server_with_assistant("asst_follow_chapter");
        let old_parent =
            acp_session_key_for(&chat_id, server.chats[&chat_id].session.config.as_ref());
        let task_id = format!("f{:08x}", rand::random::<u32>());
        let task = HeadlessDelegatedTask {
            dir: mailbox.clone(),
            parent: old_parent.clone(),
            parent_chat: chat_id.clone(),
            parent_root: real_asst_root.clone(),
            work_root: "/tmp/some-project".into(),
            status: Status {
                task: task_id.clone(),
                state: TaskState::Running,
                provider: "openai".into(),
                model: "test".into(),
                title: "Long job".into(),
                chat: Some("/tmp/ws/session-work1.json".into()),
                worktree: None,
                result: None,
                error: None,
                worker: None,
            },
            prompt: String::new(),
            plan_mode: false,
            prep_rx: None,
            ended_at: None,
            delivered: false,
            discard_pending: false,
            cleanup: None,
            checkout_lease: None,
            parent_deleted: false,
            base: None,
            auto_merge: false,
            merge_note: None,
        };
        assert!(task.follows_assistant());
        task.save();
        std::fs::write(crate::delegation::fetched_path(&mailbox, &task_id), b"").unwrap();
        server.delegations.push(task);

        // A new chapter of the same conversation (saved apart from the shared assistant folder,
        // which other tests expect empty).
        let config = server.chats[&chat_id].session.config.clone().unwrap();
        let mut next = Chat::new(asst_root.clone(), empty_session("Chapter 2".into(), config));
        next.save().unwrap();
        let next_id = next.id().unwrap().to_string();
        let next_parent = acp_session_key_for(&next_id, next.session.config.as_ref());
        server.chats.insert(next_id.clone(), next);

        server.rehome_assistant_tasks(&next_id, &next_parent);
        let t = &server.delegations[0];
        assert_eq!(t.parent, next_parent);
        assert_eq!(t.parent_chat, next_id);
        let new_dir = crate::delegation::dir_for(&next_parent);
        assert_eq!(t.dir, new_dir);
        assert!(crate::delegation::read_status(&new_dir, &task_id).is_some());
        assert!(crate::delegation::read_status(&mailbox, &task_id).is_none());
        assert!(
            crate::delegation::fetched(&new_dir, &task_id),
            "what the old chapter read stays read"
        );
        // Moving again to the same chat changes nothing.
        server.rehome_assistant_tasks(&next_id, &next_parent);
        assert_eq!(server.delegations[0].dir, new_dir);

        // A project chat's own tasks never move.
        server.delegations[0].parent_root = "/tmp/some-project".into();
        assert!(!server.delegations[0].follows_assistant());
        let _ = std::fs::remove_file(crate::delegation::task_record_path(
            &crate::delegation::task_records_dir(),
            &task_id,
        ));
    }

    #[test]
    fn a_report_for_a_chat_that_is_gone_is_an_error_not_silence() {
        let (mut server, _chat_id, asst_root, _mailbox) =
            test_server_with_assistant("asst_report_gone");
        let gone = format!("{asst_root}/no-such-session.json");
        assert!(
            server
                .deliver_to_chat(&gone, &asst_root, "report".into())
                .is_err()
        );
    }
}
