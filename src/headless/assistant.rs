//! The server's side of oxi's assistant (see [`crate::assistant`]): answers its tools, runs its
//! schedules, and keeps what it delivered while nobody was looking for the phone to pick up.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::delegation::AssistantWork;
use super::{Chat, Origin, Prompt, Server, acp_session_key_for, empty_session, str_param};
use crate::agent::{CompleteEvent, CompleteRequest, spawn_completion};
use crate::assistant::context::{self, MetaStore};
use crate::assistant::memory::{self, Section, Store as MemoryStore};
use crate::assistant::runs::Runs;
use crate::assistant::schedule::{self, Change, Schedule, Store};
use crate::model::{ChatMessage, MsgRole};
use crate::session_store;
use crate::settings::ProviderConfig;

pub(super) mod routes;
mod settings;
mod sync;
const CHECK_EVERY: Duration = Duration::from_secs(2);
/// How often the assistant's tasks are moved onto its current chat.
const FOLLOW_EVERY: Duration = Duration::from_secs(2);
/// A summarizer for compaction or a new chapter that takes longer is given up on.
const CONTEXT_JOB_TIMEOUT: Duration = Duration::from_secs(180);
/// How often an idle conversation is looked at for a new chapter.
const ROTATE_CHECK_EVERY: Duration = Duration::from_secs(60);
/// How often turns nobody watches are checked for being stuck.
const WATCH_EVERY: Duration = Duration::from_secs(5);
/// A question in a scheduled run or a report's turn waits this long for the user; then the
/// assistant goes on without an answer, so what comes after it is not held up for hours.
const QUESTION_LIMIT: Duration = Duration::from_secs(10 * 60);
/// Such a turn that shows no sign of life for this long is given up on.
const SILENCE_LIMIT: Duration = Duration::from_secs(30 * 60);
/// Longest a tool call waits for work on another thread, below what the caller waits
/// ([`crate::delegation::TAKEN_TIMEOUT`]). The work goes on and reports back when it ends.
const TOOL_JOB_WAIT: Duration = Duration::from_secs(90);
/// Projects named in front of each message; `list_projects` has them all.
const PROJECTS_IN_NOTE: usize = 12;
const CHATS_DEFAULT: usize = 15;
const CHATS_MAX: usize = 50;
/// Deliveries kept for clients that were away.
const MAX_DELIVERIES: usize = 20;
const PREVIEW_CHARS: usize = 400;

/// An answer the assistant gave to something the user did not just type: a schedule's run, or
/// the report of work it started. Clients show a notification for those they have not seen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Delivery {
    /// Grows by one with each delivery.
    seq: u64,
    at: i64,
    title: String,
    text: String,
    failed: bool,
    chat: String,
}

enum ContextJobKind {
    Compact { split_len: usize },
    Rotate { prev_title: String },
}

struct ContextJob {
    chat: String,
    kind: ContextJobKind,
    rx: std::sync::mpsc::Receiver<CompleteEvent>,
    started: Instant,
}

/// The last step of a tool, on the server's thread, once its slow part is over.
type FinishTool = Box<dyn FnOnce(&mut Server) -> Result<String, String> + Send>;

/// A tool whose slow part (a clone, a merge and its check) runs on a thread of its own: done on
/// the server's thread, every chat of every client would stand still meanwhile.
struct ToolJob {
    dir: PathBuf,
    /// The call waiting for the answer; `None` once it was told that the work goes on.
    reply: Option<u64>,
    what: String,
    started: Instant,
    rx: std::sync::mpsc::Receiver<FinishTool>,
}

pub(super) struct AssistantState {
    hub: sync::Hub,
    routes: routes::Routes,
    schedules: Store,
    memory: MemoryStore,
    context_meta: MetaStore,
    context_job: Option<ContextJob>,
    deliveries: Vec<Delivery>,
    last_check: Instant,
    /// Last time its tasks were checked against its current chat.
    last_follow: Instant,
    last_rotate_check: Option<Instant>,
    last_watch: Instant,
    /// Scheduled runs not answered yet, and the one that runs now: its chat and its schedule.
    runs: Runs,
    running_schedule: Option<(String, String)>,
    tool_jobs: Vec<ToolJob>,
    /// Provider/model picked for an assistant chat not sent yet. Apart from the picks for other
    /// chats, which it must not change.
    pub(super) config: Option<crate::model::SessionConfig>,
}

fn deliveries_path() -> PathBuf {
    crate::assistant::data_dir().join("deliveries.json")
}

impl AssistantState {
    pub(super) fn load() -> Self {
        let deliveries = std::fs::read(deliveries_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            hub: sync::Hub::load(),
            routes: Default::default(),
            schedules: Store::load(Store::default_path()),
            memory: MemoryStore::load(MemoryStore::default_path()),
            context_meta: MetaStore::load(MetaStore::default_path()),
            context_job: None,
            deliveries,
            last_check: Instant::now(),
            last_follow: Instant::now(),
            last_rotate_check: None,
            last_watch: Instant::now(),
            runs: Runs::load(runs_path(), Local::now().timestamp()),
            running_schedule: None,
            tool_jobs: Vec::new(),
            config: None,
        }
    }

    /// Start with none, whatever another test in this process left in the shared file.
    #[cfg(test)]
    pub(super) fn forget_deliveries(&mut self) {
        self.deliveries.clear();
    }

    /// A schedule still has to run, so the server has to stay up.
    pub(super) fn waiting(&self) -> bool {
        self.schedules.waiting() || !self.runs.is_empty()
    }

    pub(super) fn tool_jobs_running(&self) -> bool {
        !self.tool_jobs.is_empty()
    }

    fn wire_schedules(&self) -> Value {
        json!(
            self.schedules
                .items()
                .iter()
                .map(|s| {
                    let mut wire = s.to_wire();
                    wire["retry_at"] = json!(self.runs.retry_at(&s.id));
                    wire
                })
                .collect::<Vec<_>>()
        )
    }
}

#[cfg(not(test))]
fn runs_path() -> PathBuf {
    crate::assistant::data_dir().join("runs.json")
}

/// Tests in one process share the data folder and must not take up each other's runs.
#[cfg(test)]
fn runs_path() -> PathBuf {
    crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "runs", "json")
}

/// A project folder to make or register, checked and not touched yet.
struct ProjectPlan {
    target: PathBuf,
    existed: bool,
    clone_url: Option<String>,
    git_init: Option<bool>,
}

impl ProjectPlan {
    /// Clone it, when it comes from a git URL.
    fn fetch(&self) -> Result<(), String> {
        let Some(url) = &self.clone_url else {
            return Ok(());
        };
        if let Some(parent) = self.target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Create {}: {e}", parent.display()))?;
        }
        run_git_clone(url, &self.target)
    }
}

/// A work tree about to be merged, holding its project's main checkout until it is dropped.
struct MergePlan {
    target: OxiWorktree,
    base: String,
    _lease: std::fs::File,
}

impl MergePlan {
    fn run(
        &self,
        check: impl FnOnce(&Path) -> super::delegation::PostMergeCheck,
    ) -> Result<String, String> {
        super::delegation::auto_merge_assistant_worktree_with_check(
            &self.target.branch,
            &self.target.main_root,
            &self.target.path,
            &self.base,
            check,
        )
    }
}

struct Project {
    root: String,
    name: String,
    modified: Option<u64>,
    chats: u64,
}

/// The assistant's folder as the other requests name it (canonical); made on first use.
fn assistant_root() -> Result<String, String> {
    let dir = crate::assistant::chats_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Create {}: {e}", dir.display()))?;
    Ok(dir
        .canonicalize()
        .unwrap_or(dir)
        .to_string_lossy()
        .to_string())
}

/// The id `chat_read` and `chat_search` know a chat file by.
fn short_id(file: &str) -> &str {
    Path::new(file)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file)
}

impl Server {
    /// Whether chats in `root` are the assistant's, with no other role in the way.
    pub(super) fn is_assistant_chat(root: &str, config: &crate::model::SessionConfig) -> bool {
        config.lead.is_none()
            && config.provider != crate::settings::LlmProviderKind::Orchestrator
            && crate::assistant::is_chats_dir(root)
    }

    /// The assistant's conversation: its most recently used chat.
    fn assistant_chat(&self, root: &str) -> Option<String> {
        session_store::list_session_files(&session_store::workspace_session_dir(root))?
            .into_iter()
            .filter(|(id, _)| !short_id(id).starts_with("session-sync-"))
            .max_by_key(|(_, modified)| *modified)
            .map(|(file, _)| file)
    }

    /// The assistant's current conversation, loaded: its chat id and ACP session key.
    pub(super) fn current_assistant_parent(&mut self) -> Option<(String, String)> {
        let root = assistant_root().ok()?;
        let id = self.assistant_chat(&root)?;
        let chat = self.load_chat(&root, &id).ok()?;
        let key = acp_session_key_for(&id, chat.session.config.as_ref());
        Some((id, key))
    }

    /// Now and then, move the assistant's tasks onto its current chat (a new chapter, a fresh
    /// conversation), so their tray and reports stay with what the user looks at.
    pub(super) fn follow_assistant_chapter(&mut self) {
        if self.assistant.last_follow.elapsed() < FOLLOW_EVERY {
            return;
        }
        self.assistant.last_follow = Instant::now();
        if !self.delegations.iter().any(|t| t.follows_assistant()) {
            return;
        }
        if let Some((chat, parent)) = self.current_assistant_parent() {
            self.rehome_assistant_tasks(&chat, &parent);
        }
    }

    /// `assistant.get`: what a client needs to open the assistant.
    pub(super) fn assistant_get(&mut self) -> Result<Value, String> {
        let root = assistant_root()?;
        let chat = self.assistant_chat(&root);
        let live = chat.as_ref().and_then(|id| self.chats.get(id));
        let context = self.assistant_context_wire(&root, chat.as_deref());
        Ok(json!({
            "root": root,
            "chat": chat,
            "running": live.is_some_and(|c| c.run.is_some()),
            "approval": live.and_then(|c| c.pending_approval.clone()),
            "schedules": self.assistant.wire_schedules(),
            "memory": self.assistant.memory.to_wire(),
            "context": context,
            "activity": self.activity(),
            "deliveries": self.assistant.deliveries,
            "hub_host": self.assistant_hosts().first(),
            "assistant_hosts": self.assistant_hosts(),
            "fallback_mode":self.fallback_mode(),
            "host_id":self.assistant.hub.host_id,
            "assistant_host":self.assistant.hub.alias(),
            "sync_version":1,
        }))
    }

    fn assistant_context_wire(&self, root: &str, chat_id: Option<&str>) -> Value {
        let compacting = self.assistant.context_job.is_some();
        if let Some(id) = chat_id {
            if let Some(chat) = self.chats.get(id) {
                return context::stats_wire(
                    &chat.session.messages,
                    self.assistant.context_meta.meta(),
                    compacting,
                );
            }
            if let Some((loaded, _)) = session_store::load_session_messages_with_wire(id) {
                return context::stats_wire(
                    &loaded.messages,
                    self.assistant.context_meta.meta(),
                    compacting,
                );
            }
        }
        let _ = root;
        context::stats_wire(&[], self.assistant.context_meta.meta(), compacting)
    }

    /// Chats of every project that run or wait for the user, except the assistant's own.
    fn activity(&self) -> Vec<Value> {
        let mut active: Vec<(&String, &Chat)> = self
            .chats
            .iter()
            .filter(|(_, c)| {
                c.run.is_some() || c.pending_approval.is_some() || c.session.delegated.working()
            })
            .filter(|(_, c)| !crate::assistant::is_chats_dir(&c.root))
            .collect();
        active.sort_by(|a, b| a.0.cmp(b.0));
        active
            .into_iter()
            .map(|(id, c)| {
                json!({
                    "chat": id,
                    "root": c.root,
                    "project": super::place_label(&c.root),
                    "title": c.session.title,
                    "approval": c.pending_approval.is_some(),
                    // Handed over by the assistant, not started by the user elsewhere.
                    "mine": self.is_assistant_work(id),
                })
            })
            .collect()
    }

    fn projects(&mut self) -> Vec<Project> {
        let worktrees = crate::app_dirs::data_dir().join("worktrees");
        let home = dirs::home_dir();
        self.list_workspaces()
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| {
                let root = w["path"].as_str()?.to_string();
                (!is_excluded_project_root(&root, home.as_deref(), &worktrees)).then(|| Project {
                    name: crate::theme::workspace_short_label(&root),
                    modified: w["modified"].as_u64(),
                    chats: w["chats"].as_u64().unwrap_or(0),
                    root,
                })
            })
            .collect()
    }

    /// The project `query` means: its folder, its name, or part of the name when only one fits.
    fn find_project(&mut self, query: &str) -> Result<Project, String> {
        let projects = self.projects();
        let path = session_store::normalize_root(query.trim());
        // Spoken names come without the dashes and capitals.
        let plain = |s: &str| -> String {
            s.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect()
        };
        let wanted = plain(query);
        let tests: [&dyn Fn(&Project) -> bool; 3] = [
            &|p| p.root == path,
            &|p| !wanted.is_empty() && plain(&p.name) == wanted,
            &|p| !wanted.is_empty() && plain(&p.name).contains(&wanted),
        ];
        let list = |found: &[&Project]| {
            found
                .iter()
                .take(30)
                .map(|p| format!("{} ({})", p.name, p.root))
                .collect::<Vec<_>>()
                .join(", ")
        };
        for test in tests {
            let found: Vec<&Project> = projects.iter().filter(|p| test(p)).collect();
            match found.len() {
                0 => {}
                1 => {
                    let root = found[0].root.clone();
                    return Ok(projects
                        .into_iter()
                        .find(|p| p.root == root)
                        .expect("found above"));
                }
                _ => {
                    return Err(format!(
                        "Several projects match `{query}`: {}. Give the folder.",
                        list(&found)
                    ));
                }
            }
        }
        Err(format!(
            "No project `{query}`. There are: {}.",
            list(&projects.iter().collect::<Vec<_>>())
        ))
    }

    /// How things stand, for the note in front of the user's message.
    pub(super) fn assistant_note(&mut self) -> String {
        let mut note = format!(
            "Host: {}.\nNow: {}.\n",
            super::remote_app::host_name(),
            Local::now().format("%A %Y-%m-%d %H:%M (UTC%:z)")
        );
        let projects = self.projects();
        if let Some(target) = self.assistant.routes.target() {
            note.push_str(&format!("The user selected {target} for start_work on the desktop. Tasks run there. Use the project name on that server. Listed projects below are local.\n"));
        }
        note.push_str("Projects, most recently used first:\n");
        for p in projects.iter().take(PROJECTS_IN_NOTE) {
            note.push_str(&format!("- {}: {}\n", p.name, p.root));
        }
        match projects.len() {
            0 => note.push_str("- none yet\n"),
            n if n > PROJECTS_IN_NOTE => note.push_str(&format!(
                "- and {} more (list_projects)\n",
                n - PROJECTS_IN_NOTE
            )),
            _ => {}
        }
        let activity = self.activity();
        if !activity.is_empty() {
            note.push_str("Chats at work now:\n");
            for a in &activity {
                note.push_str(&format!("- {}\n", activity_line(a)));
            }
        }
        let interrupted = self.interrupted_assistant_tasks_note();
        if !interrupted.is_empty() {
            note.push_str(&interrupted);
        }
        note.push_str("Your schedules:\n");
        if self.assistant.schedules.items().is_empty() {
            note.push_str("- none\n");
        }
        for s in self.assistant.schedules.items() {
            note.push_str(&format!("- {}\n", s.line()));
        }
        note.push_str(&self.assistant.memory.preamble_section());
        note
    }

    /// A tool call from the mailbox `dir`, answered at `reply`: at once, or once its slow part
    /// is over (see [`ToolJob`]).
    pub(super) fn assistant_request(&mut self, dir: &Path, tool: &str, args: &Value, reply: u64) {
        let started = match tool {
            _ if !crate::assistant::is_mailbox(dir) => None,
            crate::assistant::CREATE_PROJECT
                if crate::delegation::string_arg(args, "clone_url").is_some() =>
            {
                Some(self.clone_in_background(args))
            }
            crate::assistant::WORKTREE_MERGE => Some(self.merge_in_background(args)),
            _ => None,
        };
        let result = match started {
            Some(Ok((what, rx))) => {
                self.assistant.tool_jobs.push(ToolJob {
                    dir: dir.to_path_buf(),
                    reply: Some(reply),
                    what,
                    started: Instant::now(),
                    rx,
                });
                return;
            }
            Some(Err(e)) => Err(e),
            None => self.assistant_call(dir, tool, args),
        };
        crate::orchestrator::reply(dir, reply, &result);
    }

    fn clone_in_background(
        &mut self,
        args: &Value,
    ) -> Result<(String, std::sync::mpsc::Receiver<FinishTool>), String> {
        let home = dirs::home_dir();
        let worktrees = crate::app_dirs::data_dir().join("worktrees");
        let assistant_dir = crate::assistant::chats_dir();
        let plan = plan_project(args, home.as_deref(), &worktrees, &assistant_dir)?;
        let what = format!("Cloning into {}", plan.target.display());
        Ok((
            what,
            tool_job(move || {
                let fetched = plan.fetch();
                Box::new(move |server| {
                    fetched?;
                    server.finish_project(plan, home.as_deref(), &worktrees, &assistant_dir)
                })
            }),
        ))
    }

    fn merge_in_background(
        &mut self,
        args: &Value,
    ) -> Result<(String, std::sync::mpsc::Receiver<FinishTool>), String> {
        let worktrees = crate::git::worktree::worktrees_dir();
        let plan = self.plan_worktree_merge(args, &worktrees, dirs::home_dir().as_deref())?;
        let what = format!(
            "Merging \"{}\" into {}",
            plan.target.name, plan.target.project
        );
        Ok((
            what,
            tool_job(move || {
                let merged = plan.run(|dir| {
                    super::delegation::run_post_merge_check(dir, Duration::from_secs(60))
                });
                Box::new(move |server| {
                    let message = merged?;
                    server.worktree_removed(&plan.target.path);
                    Ok(message)
                })
            }),
        ))
    }

    /// Answer the tool calls whose work is over, and those that waited long enough.
    pub(super) fn poll_tool_jobs(&mut self) {
        let mut i = 0;
        while i < self.assistant.tool_jobs.len() {
            let job = &mut self.assistant.tool_jobs[i];
            let finish: FinishTool = match job.rx.try_recv() {
                Ok(finish) => finish,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Box::new(|_| Err("It stopped unexpectedly.".into()))
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    if job.started.elapsed() > TOOL_JOB_WAIT
                        && let Some(reply) = job.reply.take()
                    {
                        let text = format!(
                            "{} takes longer, so it goes on in the background. Its result comes \
                             back to this chat; do not start it again. Tell the user and end \
                             your turn.",
                            job.what
                        );
                        crate::orchestrator::reply(&job.dir, reply, &Ok(text));
                    }
                    i += 1;
                    continue;
                }
            };
            let job = self.assistant.tool_jobs.remove(i);
            let result = finish(self);
            match job.reply {
                Some(reply) => crate::orchestrator::reply(&job.dir, reply, &result),
                None => self.report_tool_job(&job.what, result),
            }
        }
    }

    /// Tell the assistant how work went whose tool call is long over.
    fn report_tool_job(&mut self, what: &str, result: Result<String, String>) {
        let failed = result.is_err();
        let text = result.unwrap_or_else(|e| e);
        let state = if failed { "failed" } else { "completed" };
        let report = format!("[Delegated task] {what}: {state}.\n\nReport:\n{text}");
        let sent = self
            .current_assistant_parent()
            .ok_or_else(|| "The assistant has no conversation.".to_string())
            .and_then(|(chat, _)| self.deliver_to_chat(&chat, &assistant_root()?, report));
        if let Err(e) = sent {
            log::warn!("assistant: result of \"{what}\" kept as a notice: {e}");
            self.deliver(what, &text, failed, "");
        }
    }

    /// Get turns nobody watches (a schedule's, a report's) going again when they are stuck: the
    /// schedules and reports behind them would wait as long.
    pub(super) fn watch_unattended_assistant(&mut self) {
        if self.assistant.last_watch.elapsed() < WATCH_EVERY {
            return;
        }
        self.assistant.last_watch = Instant::now();
        self.unstick_assistant(QUESTION_LIMIT, SILENCE_LIMIT);
    }

    fn unstick_assistant(&mut self, question_limit: Duration, silence_limit: Duration) {
        let stuck: Vec<(String, bool)> = self
            .chats
            .iter()
            .filter(|(_, c)| c.run.is_some() && crate::assistant::is_chats_dir(&c.root))
            .filter(|(_, c)| {
                let asked = c.session.messages.iter().rev();
                asked
                    .clone()
                    .find(|m| m.role == MsgRole::User)
                    .is_some_and(ChatMessage::is_system_report)
            })
            .filter_map(|(id, c)| {
                let asks = c.pending_approval.is_some();
                let limit = if asks { question_limit } else { silence_limit };
                (c.last_event.elapsed() >= limit).then(|| (id.clone(), asks))
            })
            .collect();
        for (id, asks) in stuck {
            let Some(chat) = self.chats.get_mut(&id) else {
                continue;
            };
            let Some(run) = &chat.run else {
                continue;
            };
            if asks {
                log::info!("assistant: nobody answered its question; going on without");
                let _ = run.approval_tx.send(crate::agent::elicitation::declined());
                chat.pending_approval = None;
                chat.last_event = Instant::now();
                self.notify("approval", json!({"chat": id, "approval": null}));
            } else {
                log::warn!("assistant: giving up on a silent turn in {id}");
                run.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                let key = acp_session_key_for(&id, chat.session.config.as_ref());
                self.acp.close(&key);
                self.finish_turn(
                    &id,
                    crate::agent::AgentOutcome::Failed {
                        error: "The agent stopped responding.".into(),
                    },
                );
            }
        }
    }

    /// One of the assistant's tools, from the mailbox `dir`.
    pub(super) fn assistant_call(
        &mut self,
        dir: &Path,
        tool: &str,
        args: &Value,
    ) -> Result<String, String> {
        if !crate::assistant::is_mailbox(dir) {
            return Err("Only oxi's assistant chat has this tool.".into());
        }
        self.refresh_settings();
        let text = |key: &str| {
            crate::delegation::string_arg(args, key)
                .map(str::to_string)
                .ok_or_else(|| format!("{key} is required"))
        };
        match tool {
            crate::assistant::LIST_PROJECTS => Ok(self.list_projects_text()),
            crate::assistant::CREATE_PROJECT => self.create_project(args),
            crate::assistant::REMOVE_PROJECT => self.remove_project(args),
            crate::assistant::WORKTREE_LIST => self.worktree_list(args),
            crate::assistant::WORKTREE_DISCARD => self.worktree_discard(args),
            crate::assistant::WORKTREE_MERGE => self.worktree_merge(args),
            crate::assistant::LIST_CHATS => {
                let project = self.find_project(&text("project")?)?;
                let limit = args["limit"].as_u64().map_or(CHATS_DEFAULT, |n| n as usize);
                self.list_chats_text(&project, limit.clamp(1, CHATS_MAX))
            }
            crate::assistant::START_WORK => {
                if self.fallback_mode() && self.assistant.routes.target().is_some() {
                    return self.assistant.routes.enqueue(args);
                }
                let project = self.find_project(&text("project")?)?;
                let prompt = text("prompt")?;
                let config = self.work_config(&project.root, args)?;
                let title =
                    text("title").unwrap_or_else(|_| crate::model::make_session_title(&prompt));
                let worktree = args["worktree"].as_bool().unwrap_or(false);
                let agent = config.provider.label();
                let (task, note) = self.start_assistant_task(
                    dir,
                    AssistantWork {
                        root: project.root,
                        config,
                        title: title.clone(),
                        prompt: work_prompt(&prompt),
                        worktree,
                        existing: None,
                    },
                )?;
                let mut answer = format!(
                    "Started task {task} in {}: chat \"{title}\" ({agent}). Its report comes back \
                     to this chat when it ends.",
                    project.name
                );
                if let Some(note) = note {
                    answer.push(' ');
                    answer.push_str(&note);
                }
                Ok(answer)
            }
            crate::assistant::MESSAGE_CHAT => {
                let in_project = args["continue_in_project"].as_bool().unwrap_or(false);
                self.message_chat(dir, &text("chat")?, text("text")?, in_project)
            }
            crate::assistant::SCHEDULE_CREATE => {
                let made = self
                    .assistant
                    .schedules
                    .create(Change::from_args(args), Local::now())?;
                self.notify_schedules();
                let mut answer = format!("Scheduled: {}", made.line());
                if !crate::remote::service::managed() {
                    answer.push_str(
                        "\nNote for the user: this computer's oxi server does not start by itself \
                         after a restart, so schedules wait until oxi is opened. Settings > Server \
                         can turn that on.",
                    );
                }
                Ok(answer)
            }
            crate::assistant::SCHEDULE_UPDATE => {
                let change = Change::from_args(args);
                let updated =
                    self.assistant
                        .schedules
                        .update(&text("id")?, change, Local::now())?;
                self.notify_schedules();
                Ok(format!("Updated: {}", updated.line()))
            }
            crate::assistant::SCHEDULE_DELETE => {
                let removed = self.assistant.schedules.delete(&text("id")?)?;
                self.notify_schedules();
                Ok(format!("Deleted schedule \"{}\".", removed.title))
            }
            crate::assistant::MEMORY_SAVE => {
                let draft = memory::draft_from_tool_args(args)?;
                let (saved, created) = self.assistant.memory.upsert(draft, memory::now_secs())?;
                self.notify_memory();
                let verb = if created { "Saved" } else { "Updated" };
                Ok(format!(
                    "{verb} memory [{}] ({}) {}",
                    saved.id,
                    saved.section.slug(),
                    saved.key
                ))
            }
            crate::assistant::MEMORY_FORGET => {
                let section = crate::delegation::string_arg(args, "section")
                    .map(Section::parse)
                    .transpose()?;
                let removed = self.assistant.memory.delete(
                    crate::delegation::string_arg(args, "id"),
                    crate::delegation::string_arg(args, "key"),
                    section,
                )?;
                self.notify_memory();
                Ok(format!("Deleted memory [{}] {}.", removed.id, removed.key))
            }
            crate::assistant::MEMORY_SEARCH => {
                let query = crate::delegation::string_arg(args, "query").unwrap_or_default();
                let section = crate::delegation::string_arg(args, "section")
                    .map(Section::parse)
                    .transpose()?;
                let limit = args["limit"].as_u64().map(|n| n as usize);
                Ok(self.assistant.memory.search(query, section, limit))
            }
            crate::assistant::MEMORY_READ => {
                let section = crate::delegation::string_arg(args, "section")
                    .map(Section::parse)
                    .transpose()?;
                let entry = self.assistant.memory.read(
                    crate::delegation::string_arg(args, "id"),
                    crate::delegation::string_arg(args, "key"),
                    section,
                )?;
                Ok(entry.full_text())
            }
            crate::assistant::SETTINGS_LIST
            | crate::assistant::SETTINGS_SET
            | crate::assistant::MODELS_LIST
            | crate::assistant::MODEL_SET => self.assistant_settings_call(tool, args),
            other => Err(format!("unknown tool {other}")),
        }
    }

    pub(super) fn create_project(&mut self, args: &Value) -> Result<String, String> {
        let home = dirs::home_dir();
        let worktrees = crate::app_dirs::data_dir().join("worktrees");
        let assistant_dir = crate::assistant::chats_dir();
        self.create_project_in(args, home.as_deref(), &worktrees, &assistant_dir)
    }

    fn create_project_in(
        &mut self,
        args: &Value,
        home: Option<&Path>,
        worktrees: &Path,
        assistant_dir: &Path,
    ) -> Result<String, String> {
        let plan = plan_project(args, home, worktrees, assistant_dir)?;
        plan.fetch()?;
        self.finish_project(plan, home, worktrees, assistant_dir)
    }

    /// Make the folder of `plan` if needed (a clone is there by now) and register it.
    fn finish_project(
        &mut self,
        plan: ProjectPlan,
        home: Option<&Path>,
        worktrees: &Path,
        assistant_dir: &Path,
    ) -> Result<String, String> {
        let ProjectPlan {
            target,
            existed,
            clone_url,
            git_init: git_init_arg,
        } = plan;
        if !existed && clone_url.is_none() {
            std::fs::create_dir_all(&target)
                .map_err(|e| format!("Create {}: {e}", target.display()))?;
        }

        let effective_git_init = git_init_arg.unwrap_or(!existed && clone_url.is_none());
        let mut git_initialized = false;
        let mut git_note = None;
        if effective_git_init && !target.join(".git").exists() {
            match run_git_init(&target) {
                Ok(()) => git_initialized = true,
                Err(e) => git_note = Some(format!("Warning: could not initialize git ({e}).")),
            }
        }

        let canonical = target
            .canonicalize()
            .map_err(|e| format!("Resolve {}: {e}", target.display()))?;
        let root = session_store::normalize_root(&canonical.to_string_lossy());
        if path_is_same_or_inside(&canonical, assistant_dir)
            || path_is_same_or_inside(&canonical, worktrees)
            || is_excluded_project_root(&root, home, worktrees)
        {
            return Err(format!("Refusing to use `{root}` as a project directory."));
        }

        let added = self.try_update_settings(|settings| {
            let was_removed = crate::workspace_removal::forget_removed(settings, &root);
            let already_registered = settings.workspaces.iter().any(|entry| {
                let entry_norm = session_store::normalize_root(&entry.root_path);
                if entry_norm == root {
                    return true;
                }
                Path::new(&entry_norm)
                    .canonicalize()
                    .ok()
                    .is_some_and(|c| c == canonical)
            });
            if already_registered {
                return was_removed;
            }
            settings.workspaces.push(crate::settings::WorkspaceEntry {
                root_path: root.clone(),
                folded: false,
                pinned: Vec::new(),
                archived: Vec::new(),
                folded_groups: Vec::new(),
                added_at: Some(Local::now().timestamp()),
            });
            true
        })?;
        if added {
            self.notify("settings_changed", Value::Null);
            // The app shows it in the sidebar right away (and stops hiding it if it was removed).
            self.notify("workspace_added", json!({"path": root}));
        }

        let project_name = crate::theme::workspace_short_label(&root);
        let action = if clone_url.is_some() {
            "Cloned"
        } else if existed {
            "Registered existing"
        } else {
            "Created"
        };
        let mut msg = format!("{action} project \"{project_name}\" at {root}");
        if git_initialized {
            msg.push_str(" (git initialized)");
        }
        if added {
            msg.push_str(" and registered it in oxi");
        } else {
            msg.push_str("; it was already registered in oxi");
        }
        msg.push('.');
        if let Some(note) = git_note {
            msg.push(' ');
            msg.push_str(&note);
        }
        Ok(msg)
    }

    fn worktree_list(&self, args: &Value) -> Result<String, String> {
        let worktrees = crate::git::worktree::worktrees_dir();
        self.worktree_list_in(args, &worktrees)
    }

    fn worktree_list_in(&self, args: &Value, worktrees_root: &Path) -> Result<String, String> {
        let project = crate::delegation::string_arg(args, "project");
        let items = oxi_worktrees_in(worktrees_root, project)?;
        if items.is_empty() {
            return Ok(match project {
                Some(p) => format!("No oxi-managed worktrees found for project `{p}`."),
                None => "No oxi-managed worktrees found on disk.".into(),
            });
        }
        let mut out = String::new();
        for wt in items {
            let active = self.worktree_has_active_chat(&wt.path);
            let state = match crate::git::worktree::removal_risk(Path::new(&wt.path)) {
                Ok(risk) => {
                    let dirty = risk.modified.len() + risk.untracked.len();
                    let commits = risk.unmerged.len();
                    let more = if risk.more_unmerged { "+" } else { "" };
                    format!("{dirty} uncommitted change(s), {commits}{more} commit(s) ahead")
                }
                Err(e) => format!("status unavailable: {e}"),
            };
            out.push_str(&format!(
                "- {}: \"{}\" [branch {}] at {} ({state}{})\n",
                wt.project,
                wt.name,
                wt.branch,
                wt.path,
                if active { ", active chat" } else { "" }
            ));
        }
        Ok(out)
    }

    fn worktree_discard(&mut self, args: &Value) -> Result<String, String> {
        let worktrees = crate::git::worktree::worktrees_dir();
        let home = dirs::home_dir();
        self.worktree_discard_in(args, &worktrees, home.as_deref())
    }

    fn worktree_discard_in(
        &mut self,
        args: &Value,
        worktrees_root: &Path,
        home: Option<&Path>,
    ) -> Result<String, String> {
        let target = resolve_oxi_worktree(args, worktrees_root, home)?;
        if self.worktree_has_active_chat(&target.path) {
            return Err(format!(
                "Cannot discard worktree `{}` ({}): it has an active running chat.",
                target.branch, target.path
            ));
        }
        let removed = crate::orchestrator::remove_worker_tree(Path::new(&target.path))?;
        self.worktree_removed(&target.path);
        Ok(format!(
            "Discarded worktree \"{}\" in {} ({}) {}.",
            target.name,
            target.project,
            target.path,
            removed.branch_note()
        ))
    }

    fn worktree_merge(&mut self, args: &Value) -> Result<String, String> {
        let worktrees = crate::git::worktree::worktrees_dir();
        let home = dirs::home_dir();
        self.worktree_merge_in(args, &worktrees, home.as_deref(), |dir| {
            super::delegation::run_post_merge_check(dir, Duration::from_secs(60))
        })
    }

    fn worktree_merge_in(
        &mut self,
        args: &Value,
        worktrees_root: &Path,
        home: Option<&Path>,
        check: impl FnOnce(&Path) -> super::delegation::PostMergeCheck,
    ) -> Result<String, String> {
        let plan = self.plan_worktree_merge(args, worktrees_root, home)?;
        let message = plan.run(check)?;
        self.worktree_removed(&plan.target.path);
        Ok(message)
    }

    fn plan_worktree_merge(
        &self,
        args: &Value,
        worktrees_root: &Path,
        home: Option<&Path>,
    ) -> Result<MergePlan, String> {
        let target = resolve_oxi_worktree(args, worktrees_root, home)?;
        if self.worktree_has_active_chat(&target.path) {
            return Err(format!(
                "Cannot merge worktree `{}` ({}): it has an active running chat.",
                target.branch, target.path
            ));
        }
        if let Some(start) = &target.started_from
            && args["confirm"].as_bool() != Some(true)
        {
            let preview = crate::git::worktree::merge_preview(Path::new(&target.path))?;
            return Err(format!(
                "Worktree \"{}\" was started from branch `{start}`, so merging it can bring commits \
                 the main checkout was not meant to get: {} commit(s){} would go into `{}`. Nothing \
                 was changed. Tell the user exactly that, and call this again with confirm: true \
                 only once they agree.",
                target.name,
                preview.commits,
                if preview.uncommitted {
                    " and its uncommitted changes"
                } else {
                    ""
                },
                preview.target,
            ));
        }
        let checkout = crate::app::delegation::team::checkout_path(&target.main_root);
        let lease = crate::delegation::reserve_checkout(&checkout)?.ok_or_else(|| {
            format!(
                "Another task or merge currently holds the main checkout of {}; try again when it ends.",
                target.project
            )
        })?;
        let base = match self.recorded_worktree_base(&target.path) {
            Some(base) => base,
            None => worktree_merge_base(Path::new(&target.main_root), Path::new(&target.path))?,
        };
        Ok(MergePlan {
            target,
            base,
            _lease: lease,
        })
    }

    /// Titles of the assistant's schedules whose prompt names project `root` or `name`.
    pub(super) fn schedules_mentioning(&self, root: &str, name: &str) -> Vec<String> {
        let name = name.to_lowercase();
        self.assistant
            .schedules
            .items()
            .iter()
            .filter(|s| {
                let text = format!("{}\n{}", s.title, s.prompt).to_lowercase();
                text.contains(&root.to_lowercase()) || (name.len() >= 3 && text.contains(&name))
            })
            .map(|s| format!("\"{}\" ({})", s.title, s.id))
            .collect()
    }

    fn remove_project(&mut self, args: &Value) -> Result<String, String> {
        let query = crate::delegation::string_arg(args, "project")
            .ok_or("project is required: its name or folder, from list_projects")?;
        let delete = match args.get("delete_from_disk") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("`delete_from_disk` must be a boolean.".into()),
        };
        let project = self.find_project(query)?;
        if project.root != session_store::normalize_root(query.trim())
            && !project.name.eq_ignore_ascii_case(query.trim())
        {
            return Err(
                "Use the exact project name or folder from list_projects to remove a project."
                    .into(),
            );
        }
        if delete && args["confirm"].as_bool() != Some(true) {
            return Err(format!(
                "Ask the user before moving {} to the Trash. Pass confirm: true only after they agree.",
                project.root
            ));
        }
        // Never on the assistant's own say: a folder outside git has no other copy.
        Ok(self
            .remove_project_root(&project.root, delete, false)?
            .message)
    }

    fn list_projects_text(&mut self) -> String {
        let projects = self.projects();
        if projects.is_empty() {
            return "No projects yet: none was opened in oxi on this computer.".into();
        }
        let activity = self.activity();
        let mut out = String::new();
        for p in &projects {
            out.push_str(&format!("- {}: {} ({} chats", p.name, p.root, p.chats));
            if let Some(at) = p.modified {
                out.push_str(&format!(", last used {}", schedule::local_time(at as i64)));
            }
            out.push_str(")\n");
            for a in activity.iter().filter(|a| a["root"] == p.root.as_str()) {
                out.push_str(&format!("  - {}\n", activity_line(a)));
            }
        }
        out
    }

    fn list_chats_text(&mut self, project: &Project, limit: usize) -> Result<String, String> {
        let chats = self.list_chats(&json!({"root": project.root}))?;
        let mut chats: Vec<&Value> = chats.as_array().into_iter().flatten().collect();
        chats.sort_by_key(|c| std::cmp::Reverse(c["modified"].as_u64()));
        if chats.is_empty() {
            return Ok(format!("{} has no chats yet.", project.name));
        }
        let mut out = format!("{} ({} chats):\n", project.name, chats.len());
        for c in chats.into_iter().take(limit) {
            let state = if c["approval"] == true {
                ", waiting for the user's approval"
            } else if c["running"] == true {
                ", running"
            } else {
                ""
            };
            out.push_str(&format!(
                "- [{}] {} (last used {}{state})\n",
                short_id(c["id"].as_str().unwrap_or_default()),
                c["title"].as_str().unwrap_or_default(),
                schedule::local_time(c["modified"].as_u64().unwrap_or(0) as i64),
            ));
        }
        Ok(out)
    }

    /// The agent for work in `root`: the one asked for, else the Router, else the project's own.
    fn work_config(&self, root: &str, args: &Value) -> Result<ProviderConfig, String> {
        let mut config = match crate::delegation::string_arg(args, "provider") {
            Some(name) => {
                let kind = crate::delegation::parse_provider(name)
                    .ok_or_else(|| format!("Unknown provider `{name}`."))?;
                let oauth = crate::oauth::load_oauth_store();
                if !self.settings.provider_is_configured(kind, &oauth) {
                    return Err(format!("{} is not set up in oxi.", kind.label()));
                }
                self.settings.provider(kind).clone()
            }
            None => match crate::assistant::default_config(&self.settings) {
                Some(config) => config.effective_config(&self.settings),
                None => self
                    .settings
                    .acp_workspace_preferences
                    .get(root)
                    .map(|p| p.config.effective_config(&self.settings))
                    .unwrap_or_else(|| self.settings.active_config().clone()),
            },
        };
        if let Some(model) = crate::delegation::string_arg(args, "model")
            && !config.provider.is_pseudo()
        {
            config.model_id = model.to_string();
        }
        Ok(config)
    }

    fn message_chat(
        &mut self,
        dir: &Path,
        id: &str,
        text: String,
        in_project: bool,
    ) -> Result<String, String> {
        let (file, root) = self.chat_location(id)?;
        if crate::assistant::is_chats_dir(&root) {
            return Err("That is a chat with you, not a project's.".into());
        }
        let gone = session_store::removed_worktree_of(&file).filter(|gone| !gone.continued);
        if gone.is_some() && !in_project {
            return Err(format!(
                "The worktree of that chat was removed, so it would go on directly in {root}, not \
                 in a worktree of its own. If that is fine, pass continue_in_project: true and tell \
                 the user where it works; else start_work with what it needs to know."
            ));
        }
        if let Some(t) = self.delegations.iter().find(|t| {
            !t.status.state.ended()
                && t.status.chat.as_deref() == Some(file.as_str())
                && t.follows_assistant()
        }) {
            // Two reports from one chat would mix; the first comes back on its own.
            return Err(format!(
                "Your task {} is still running in that chat. Its report comes back here; send this \
                 after it, or start_work for something separate.",
                t.status.task
            ));
        }
        let chat = self.load_chat(&root, &file)?;
        if chat
            .session
            .config
            .as_ref()
            .is_some_and(|c| c.lead.is_some())
        {
            return Err("That chat belongs to an orchestrator; write to its lead instead.".into());
        }
        let title = chat.session.title.clone();
        if gone.is_some() {
            session_store::continue_in_project(&file)?;
        }
        let config = self.ensure_config(&file).effective_config(&self.settings);
        let project = super::place_label(&root);
        let (task, note) = self.start_assistant_task(
            dir,
            AssistantWork {
                root,
                config,
                title: title.clone(),
                prompt: text,
                worktree: false,
                existing: Some(file),
            },
        )?;
        let mut answer = format!(
            "Sent to \"{title}\" in {project} as task {task}. Its answer comes back to this chat \
             when it ends."
        );
        if let Some(note) = note {
            answer.push(' ');
            answer.push_str(&note);
        }
        Ok(answer)
    }

    fn notify_schedules(&self) {
        self.notify(
            "schedules",
            json!({"schedules": self.assistant.wire_schedules()}),
        );
    }

    fn notify_memory(&self) {
        self.notify(
            "assistant_memory",
            json!({"memory": self.assistant.memory.to_wire()}),
        );
    }

    fn notify_assistant_context(&self, root: &str, chat_id: Option<&str>) {
        self.notify_assistant_chapter(root, chat_id, None);
    }

    /// The same, saying that `chat_id` is a new chapter that takes over from `rotated_from`.
    /// Compacting a chat names that chat too, so clients can't tell from `chat` alone.
    fn notify_assistant_chapter(
        &self,
        root: &str,
        chat_id: Option<&str>,
        rotated_from: Option<&str>,
    ) {
        self.notify(
            "assistant_context",
            json!({
                "chat": chat_id,
                "rotated_from": rotated_from,
                "context": self.assistant_context_wire(root, chat_id),
            }),
        );
    }

    /// `memory.save` and `memory.delete` from a client (desktop / mobile UI).
    pub(super) fn memory_request(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let result = match method {
            "memory.save" => {
                let draft = memory::draft_from_rpc_args(params)?;
                let (saved, _) = self.assistant.memory.upsert(draft, memory::now_secs())?;
                saved.to_wire()
            }
            "memory.delete" => {
                let id = str_param(params, "id")?;
                self.assistant.memory.delete(Some(&id), None, None)?;
                Value::Null
            }
            other => return Err(format!("unknown method: {other}")),
        };
        self.notify_memory();
        Ok(result)
    }

    /// `assistant.compact`: manually summarize older turns of the active assistant chat.
    pub(super) fn assistant_compact_request(&mut self) -> Result<Value, String> {
        if self.assistant.context_job.is_some() {
            return Err("Assistant compaction or rotation is already running.".into());
        }
        let root = assistant_root()?;
        let id = self
            .assistant_chat(&root)
            .ok_or("No assistant conversation yet.")?;
        if self.chat_is_busy(&id) {
            return Err("The assistant is busy; try again when the turn finishes.".into());
        }
        self.start_assistant_compaction(&root, &id)?;
        self.notify_assistant_context(&root, Some(&id));
        Ok(json!({"started": true, "chat": id}))
    }

    /// `assistant.rotate`: manually archive the active assistant chat and open a fresh chapter
    /// seeded with a compact handoff summary.
    pub(super) fn assistant_rotate_request(&mut self) -> Result<Value, String> {
        if self.assistant.context_job.is_some() {
            return Err("Assistant compaction or rotation is already running.".into());
        }
        let root = assistant_root()?;
        let id = self
            .assistant_chat(&root)
            .ok_or("No assistant conversation yet.")?;
        if self.chat_is_busy(&id) {
            return Err("The assistant is busy; try again when the turn finishes.".into());
        }
        self.start_assistant_rotation(&root, &id)?;
        self.notify_assistant_context(&root, Some(&id));
        Ok(json!({"started": true, "chat": id}))
    }

    /// Called after an assistant turn finishes successfully: records activity and starts
    /// background compaction or chapter rotation when thresholds are crossed.
    pub(super) fn maybe_maintain_assistant_context(&mut self, id: &str) {
        if self.fallback_mode() {
            return;
        }
        let Some((root, messages, window)) = self.chats.get(id).map(|c| {
            let window = c
                .session
                .config
                .as_ref()
                .and_then(|cfg| cfg.effective_config(&self.settings).context_window)
                .filter(|&w| w > 0);
            (c.root.clone(), c.session.messages.clone(), window)
        }) else {
            return;
        };
        if !crate::assistant::is_chats_dir(&root) || self.chat_is_busy(id) {
            return;
        }
        let now = Local::now().timestamp();
        self.assistant.context_meta.record_activity(id, now);
        if self.assistant.context_job.is_some() {
            return;
        }
        if context::should_rotate(&messages, self.assistant.context_meta.meta(), now) {
            if let Err(e) = self.start_assistant_rotation(&root, id) {
                log::warn!("assistant: auto-rotation skipped: {e}");
            } else {
                self.notify_assistant_context(&root, Some(id));
            }
            return;
        }
        if context::should_auto_compact(&messages, window) {
            if let Err(e) = self.start_assistant_compaction(&root, id) {
                log::warn!("assistant: auto-compaction skipped: {e}");
            } else {
                self.notify_assistant_context(&root, Some(id));
            }
        }
    }

    fn assistant_helper_config(
        &self,
        session_config: Option<&crate::model::SessionConfig>,
    ) -> ProviderConfig {
        let base = session_config
            .map(|c| c.effective_config(&self.settings))
            .unwrap_or_else(|| self.settings.commit_msg_config());
        if base.is_acp() && !crate::agent::cli_complete::supports(base.provider) {
            self.settings.commit_msg_config()
        } else {
            base
        }
    }

    fn start_assistant_compaction(&mut self, root: &str, id: &str) -> Result<(), String> {
        let (messages, session_config) = {
            let chat = self.load_chat(root, id)?;
            (chat.session.messages.clone(), chat.session.config.clone())
        };
        let split_len = context::split_len(&messages, context::KEEP_RECENT_TURNS)
            .ok_or("Not enough conversation to compact yet.")?;
        let keys = self.assistant.memory.keys_summary();
        let transcript = context::render_transcript(&messages[..split_len], &keys);
        let config = self.assistant_helper_config(session_config.as_ref());
        let (rx, _handle) = spawn_completion(
            &self.settings,
            CompleteRequest {
                config,
                system_prompt: context::COMPACTION_SYSTEM_PROMPT.to_string(),
                user_prompt: transcript,
                max_chars: Some(context::SUMMARY_MAX_CHARS),
                effort_override: Some("low".to_string()),
            },
        );
        self.assistant.context_job = Some(ContextJob {
            chat: id.to_string(),
            kind: ContextJobKind::Compact { split_len },
            rx,
            started: Instant::now(),
        });
        log::info!("assistant: started compaction on {id} (split={split_len})");
        Ok(())
    }

    fn start_assistant_rotation(&mut self, root: &str, id: &str) -> Result<(), String> {
        let (prev_title, messages, session_config) = {
            let chat = self.load_chat(root, id)?;
            if chat.session.messages.is_empty() {
                return Err("Nothing to archive in this chapter yet.".into());
            }
            let title = if chat.session.title.trim().is_empty() {
                "Assistant".to_string()
            } else {
                chat.session.title.clone()
            };
            (
                title,
                chat.session.messages.clone(),
                chat.session.config.clone(),
            )
        };
        let keys = self.assistant.memory.keys_summary();
        let transcript = context::render_transcript(&messages, &keys);
        let config = self.assistant_helper_config(session_config.as_ref());
        let (rx, _handle) = spawn_completion(
            &self.settings,
            CompleteRequest {
                config,
                system_prompt: context::HANDOFF_SYSTEM_PROMPT.to_string(),
                user_prompt: transcript,
                max_chars: Some(context::SUMMARY_MAX_CHARS),
                effort_override: Some("low".to_string()),
            },
        );
        self.assistant.context_job = Some(ContextJob {
            chat: id.to_string(),
            kind: ContextJobKind::Rotate { prev_title },
            rx,
            started: Instant::now(),
        });
        log::info!("assistant: started chapter rotation from {id}");
        Ok(())
    }

    /// Poll any in-flight assistant compaction or chapter rotation.
    pub(super) fn drain_assistant_context(&mut self) {
        let Some(job) = self.assistant.context_job.as_ref() else {
            return;
        };
        let result: Result<String, String> = loop {
            match job.rx.try_recv() {
                Ok(CompleteEvent::Delta(_) | CompleteEvent::Reset) => {}
                Ok(CompleteEvent::Done(r)) => break r,
                // A summarizer that never answers must not block compaction and new chapters
                // for good: a rotation goes on with the plain handoff, a compaction is retried.
                Err(std::sync::mpsc::TryRecvError::Empty)
                    if job.started.elapsed() > CONTEXT_JOB_TIMEOUT =>
                {
                    break Err("summarizer timed out".into());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    break Err("summarizer disconnected".into());
                }
            }
        };
        let job = self.assistant.context_job.take().expect("job present");
        let Ok(root) = assistant_root() else {
            return;
        };
        if self.chat_is_busy(&job.chat) {
            log::info!("assistant: discarding context job result because chat is busy");
            self.notify_assistant_context(&root, Some(&job.chat));
            return;
        }
        match job.kind {
            ContextJobKind::Compact { split_len } => {
                self.finish_assistant_compaction(&root, &job.chat, split_len, result);
            }
            ContextJobKind::Rotate { prev_title } => {
                self.finish_assistant_rotation(&root, &job.chat, &prev_title, result);
            }
        }
    }

    fn finish_assistant_compaction(
        &mut self,
        root: &str,
        id: &str,
        split_len: usize,
        result: Result<String, String>,
    ) {
        let summary = match result {
            Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
            Ok(_) => {
                log::warn!("assistant: compaction produced an empty summary");
                self.notify_assistant_context(root, Some(id));
                return;
            }
            Err(e) => {
                log::warn!("assistant: compaction failed: {e}");
                self.notify_assistant_context(root, Some(id));
                return;
            }
        };
        let Ok(chat) = self.load_chat(root, id) else {
            return;
        };
        let split = split_len.min(chat.session.messages.len());
        if split == 0 {
            return;
        }
        let summary = crate::router::preference::preserve_in_summary(
            summary,
            &chat.session.messages[..split],
        );
        chat.session.messages.drain(..split);
        chat.session.messages.insert(
            0,
            ChatMessage {
                msg_id: crate::model::new_message_id(),
                created_at: chrono::Utc::now().timestamp_micros(),
                role: MsgRole::User,
                text: summary,
                is_summary: true,
                attachments: vec![],
                blocks: vec![],
                streaming: false,
                started_at: None,
                worked_duration: None,
                route: None,
                changes: None,
                evidence: None,
            },
        );
        // Drop both OpenAI wire cache and ACP agent session so the compacted transcript takes
        // effect on the very next turn.
        chat.session.wire_cache = None;
        let acp_key = acp_session_key_for(id, chat.session.config.as_ref());
        if let Err(e) = chat.save() {
            log::warn!("assistant: saving compacted chat: {e}");
        }
        self.acp.close(&acp_key);
        let now = Local::now().timestamp();
        self.assistant.context_meta.record_compaction(id, now);
        self.flush_chat(id);
        self.notify("chats_changed", json!({"root": root}));
        self.notify_assistant_context(root, Some(id));
        log::info!("assistant: compacted {id} (dropped {split} messages)");
    }

    pub(super) fn finish_assistant_rotation(
        &mut self,
        root: &str,
        prev_id: &str,
        prev_title: &str,
        result: Result<String, String>,
    ) {
        let (prev_messages, prev_config) = {
            let Ok(prev_chat) = self.load_chat(root, prev_id) else {
                return;
            };
            (
                prev_chat.session.messages.clone(),
                prev_chat.session.config.clone(),
            )
        };
        let body = match result {
            Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
            _ => context::fallback_handoff(&prev_messages),
        };
        let config = prev_config.unwrap_or_else(|| self.default_config(root));
        let prev_short = short_id(prev_id).to_string();
        let handoff = context::chapter_handoff_message(prev_title, &prev_short, &body);
        let now = Local::now().timestamp();
        let mut session = empty_session(context::chapter_title(now), config);
        session.previous_chapter = Some(crate::model::ChapterLink {
            id: prev_id.to_string(),
            title: prev_title.to_string(),
            rotated_at: now,
        });
        session.messages.push(ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            text: handoff,
            is_summary: true,
            attachments: vec![],
            blocks: vec![],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        });
        let mut next_chat = Chat::new(root.to_string(), session);
        if let Err(e) = next_chat.save() {
            log::warn!("assistant: failed to save rotated chapter: {e}");
            self.notify_assistant_context(root, Some(prev_id));
            return;
        }
        let Some(new_id) = next_chat.id().map(str::to_string) else {
            return;
        };
        let new_parent = acp_session_key_for(&new_id, next_chat.session.config.as_ref());
        self.chats.insert(new_id.clone(), next_chat);
        self.assistant.context_meta.record_rotation(&new_id, now);
        // Work still running for the old chapter reports to the new one.
        self.rehome_assistant_tasks(&new_id, &new_parent);
        self.notify("chats_changed", json!({"root": root}));
        self.notify_assistant_chapter(root, Some(&new_id), Some(prev_id));
        log::info!("assistant: rotated chapter {prev_id} -> {new_id}");
    }

    /// `schedule.create`, `schedule.update`, `schedule.delete`, `schedule.run` from a client.
    pub(super) fn schedule_request(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        self.refresh_settings();
        let now = Local::now();
        let result = match method {
            "schedule.create" => {
                let made = self
                    .assistant
                    .schedules
                    .create(Change::from_args(params), now)?;
                made.to_wire()
            }
            "schedule.update" => {
                let id = str_param(params, "id")?;
                let change = Change::from_args(params);
                self.assistant.schedules.update(&id, change, now)?.to_wire()
            }
            "schedule.delete" => {
                self.assistant.schedules.delete(&str_param(params, "id")?)?;
                Value::Null
            }
            "schedule.run" => {
                let item = self.assistant.schedules.get(&str_param(params, "id")?)?;
                let chat = self.send_scheduled(&item, now.timestamp())?;
                return Ok(json!({"chat": chat}));
            }
            other => return Err(format!("unknown method: {other}")),
        };
        self.notify_schedules();
        Ok(result)
    }

    /// Run the schedule that is due, if any. One at a time: the next waits for the chat to be
    /// free, so two reports never mix.
    pub(super) fn run_schedules_if_due(&mut self) {
        if !self.daemon || self.assistant.last_check.elapsed() < CHECK_EVERY {
            return;
        }
        let gap = self.assistant.last_check.elapsed();
        self.assistant.last_check = Instant::now();
        if self.fallback_mode() || self.assistant.hub.primary_ready(gap) {
            self.run_due_schedule();
        }
        if !self.fallback_mode() {
            self.maybe_rotate_idle_assistant();
        }
    }

    fn maybe_rotate_idle_assistant(&mut self) {
        if self.assistant.context_job.is_some()
            || (self.assistant.last_rotate_check)
                .is_some_and(|at| at.elapsed() < ROTATE_CHECK_EVERY)
        {
            return;
        }
        self.assistant.last_rotate_check = Some(Instant::now());
        let Ok(root) = assistant_root() else {
            return;
        };
        let Some(id) = self.assistant_chat(&root) else {
            return;
        };
        if self.chat_is_busy(&id) {
            return;
        }
        let now = Local::now().timestamp();
        self.assistant.context_meta.sync_active(&id, now);
        let meta = self.assistant.context_meta.meta();
        if !context::rotation_due(meta, now) {
            return;
        }
        let rotate = match self.chats.get(&id) {
            Some(chat) => context::should_rotate(&chat.session.messages, meta, now),
            None => session_store::load_session_messages_with_wire(&id)
                .is_some_and(|(chat, _)| context::should_rotate(&chat.messages, meta, now)),
        };
        if rotate {
            if let Err(e) = self.start_assistant_rotation(&root, &id) {
                log::warn!("assistant: idle rotation skipped: {e}");
            } else {
                self.notify_assistant_context(&root, Some(&id));
            }
        }
    }

    pub(super) fn run_due_schedule(&mut self) {
        self.refresh_settings();
        if self.fallback_mode()
            && !self.assistant.hub.allow_cron(
                self.assistant
                    .schedules
                    .due(Local::now().timestamp())
                    .is_some(),
            )
        {
            // A remote primary assistant hub owns schedules; never fire local copies here.
            return;
        }
        let now = Local::now();
        let next = self.assistant.schedules.due(now.timestamp());
        let retry = self.assistant.runs.ready(now.timestamp());
        if next.is_none() && retry.is_none() {
            return;
        }
        let busy = assistant_root()
            .ok()
            .and_then(|root| self.assistant_chat(&root))
            .is_some_and(|chat| self.chat_is_busy(&chat));
        if busy {
            return;
        }
        let Some((item, due)) = next else {
            if let Some(run) = retry {
                self.retry_scheduled_run(run);
            }
            return;
        };
        // Noted before it starts, so a run that brings the server down is not repeated forever.
        if let Err(e) = self.assistant.schedules.ran(&item.id, now) {
            log::warn!("assistant: saving schedules: {e}");
            return;
        }
        log::info!("assistant: running schedule {} ({})", item.id, item.title);
        self.start_scheduled_run(&item, due);
        self.notify_schedules();
    }

    /// Start the run of `item` that was due at `due`, and keep an eye on how it goes.
    fn start_scheduled_run(&mut self, item: &Schedule, due: i64) {
        self.assistant.runs.begin(&item.id, &item.title, due);
        match self.send_scheduled(item, due) {
            Ok(chat) => self.assistant.running_schedule = Some((chat, item.id.clone())),
            Err(e) => {
                log::warn!("assistant: schedule {} did not start: {e}", item.id);
                self.scheduled_run_failed(
                    &item.id,
                    &item.title,
                    &format!("Could not start: {e}"),
                    "",
                );
            }
        }
    }

    /// Another try at a run that failed or that a restart cut short.
    fn retry_scheduled_run(&mut self, run: crate::assistant::runs::Run) {
        let item = self.assistant.schedules.get(&run.schedule);
        // Deleted or paused meanwhile. A one-time schedule is off once it ran.
        let Some(item) = item.ok().filter(|s| s.enabled || s.cron.is_none()) else {
            self.assistant.runs.finish(&run.schedule);
            return;
        };
        if run.is_over(Local::now().timestamp()) {
            self.assistant.runs.finish(&run.schedule);
            self.deliver(
                &run.title,
                "It was interrupted by a restart and did not finish.",
                true,
                "",
            );
        } else {
            log::info!(
                "assistant: schedule {} again, after {} tries",
                item.id,
                run.attempts
            );
            self.start_scheduled_run(&item, run.due);
        }
        self.notify_schedules();
    }

    /// Try the run again later, or tell the user when that was the last try.
    fn scheduled_run_failed(&mut self, schedule: &str, title: &str, why: &str, chat: &str) {
        let now = Local::now().timestamp();
        match self.assistant.runs.failed(schedule, now) {
            Some(at) => log::info!(
                "assistant: schedule {schedule} failed ({why}); again at {}",
                schedule::local_time(at)
            ),
            None => self.deliver(
                title,
                &format!(
                    "Did not work after {} tries. {why}",
                    crate::assistant::runs::MAX_ATTEMPTS
                ),
                true,
                chat,
            ),
        }
        self.notify_schedules();
    }

    /// Put the schedule's prompt in the assistant's conversation and start the turn.
    fn send_scheduled(&mut self, item: &Schedule, due: i64) -> Result<String, String> {
        self.refresh_settings();
        let root = assistant_root()?;
        let prompt = Prompt {
            // Nobody is there to go from a plan to doing it.
            plan: Some(false),
            ..Prompt::internal(
                schedule::due_message(item, due, Local::now().timestamp()),
                Origin::System,
            )
        };
        let chat = match self.assistant_chat(&root) {
            Some(id) => {
                let chat = self.load_chat(&root, &id)?;
                if chat.run.is_some() || !chat.queued.is_empty() {
                    // "Run now" while it answers: right after, not an error.
                    chat.queued.push_back(prompt);
                    let queued = chat.queued.len();
                    self.notify(
                        "turn",
                        json!({"chat": id, "running": true, "queued": queued}),
                    );
                    return Ok(id);
                }
                self.chats.remove(&id).ok_or("The chat is gone.")?
            }
            None => {
                let config = self.default_config(&root);
                Chat::new(root.clone(), empty_session(String::new(), config))
            }
        };
        let id = self.start_turn(chat, prompt)?;
        self.notify("chats_changed", json!({"root": root}));
        Ok(id)
    }

    /// A turn of chat `id` ended: when it was the assistant's answer to something nobody just
    /// typed, keep it for the clients.
    pub(super) fn record_delivery(&mut self, id: &str, cancelled: bool) {
        // "Run now" may put a scheduled run behind another turn: this is about its own.
        let answered = self.chats.get(id).and_then(|c| {
            let mut asked = c.session.messages.iter().rev();
            asked.find(|m| m.role == MsgRole::User)
        });
        let of_schedule =
            answered.is_some_and(|m| crate::assistant::scheduled_title(&m.text).is_some());
        let scheduled = self
            .assistant
            .running_schedule
            .take_if(|(chat, _)| of_schedule && chat == id)
            .map(|(_, schedule)| schedule);
        if cancelled && let Some(schedule) = &scheduled {
            // The user does not want it; the next one comes at its time.
            self.assistant.runs.finish(schedule);
        }
        let Some(chat) = self.chats.get(id) else {
            return;
        };
        if cancelled || !crate::assistant::is_chats_dir(&chat.root) {
            return;
        }
        let messages = &chat.session.messages;
        let Some(asked) = messages.iter().rposition(|m| m.role == MsgRole::User) else {
            return;
        };
        if !messages[asked].is_system_report() {
            return;
        }
        let reply_len = messages.len() - asked - 1;
        let asked = &messages[asked];
        let title = self.delivery_title(asked);
        let reply = &messages[messages.len() - reply_len..];
        let answer = crate::model::last_answer(reply).map(str::to_string);
        let failed = answer.is_none() || crate::model::reply_failed(reply);
        if let Some(schedule) = scheduled {
            if failed {
                let why = answer.unwrap_or_else(|| "It ended without an answer.".into());
                self.scheduled_run_failed(&schedule, &title, &why, id);
                return;
            }
            self.assistant.runs.finish(&schedule);
            self.notify_schedules();
        } else if failed && let Some(report) = asked.text.strip_prefix(TASK_REPORT_PREFIX) {
            // The work is done even if the assistant could not say so: pass on what came back.
            let report = report.to_string();
            self.deliver(&title, &report, true, id);
            return;
        }
        if let Some(text) = answer {
            self.deliver(&title, &text, failed, id);
        }
    }

    /// What a delivery is about: the schedule, or the task that reported.
    fn delivery_title(&self, asked: &ChatMessage) -> String {
        if let Some(title) = crate::assistant::scheduled_title(&asked.text) {
            return title.to_string();
        }
        self.reported_task_title(&asked.text)
            .unwrap_or_else(|| "Work finished".to_string())
    }

    pub(super) fn deliver(&mut self, title: &str, text: &str, failed: bool, chat: &str) {
        let list = &mut self.assistant.deliveries;
        let mut preview: String = text.trim().chars().take(PREVIEW_CHARS).collect();
        if preview.len() < text.trim().len() {
            preview.push('\u{2026}');
        }
        let delivery = Delivery {
            seq: list.last().map_or(1, |d| d.seq + 1),
            at: Local::now().timestamp(),
            title: title.to_string(),
            text: preview,
            failed,
            chat: chat.to_string(),
        };
        list.push(delivery.clone());
        let extra = list.len().saturating_sub(MAX_DELIVERIES);
        list.drain(..extra);
        let saved = std::fs::create_dir_all(crate::assistant::data_dir())
            .map_err(|e| e.to_string())
            .and_then(|()| serde_json::to_vec(&*list).map_err(|e| e.to_string()))
            .and_then(|bytes| {
                crate::fsutil::write_atomic(&deliveries_path(), &bytes).map_err(|e| e.to_string())
            });
        if let Err(e) = saved {
            log::warn!("assistant: saving deliveries: {e}");
        }
        self.notify("assistant_delivery", json!(delivery));
    }
}

/// How the report of a task starts (see `crate::app::delegation::team::report_message`).
const TASK_REPORT_PREFIX: &str = "[Delegated task] ";

/// Run the slow part of a tool on a thread of its own.
fn tool_job(
    work: impl FnOnce() -> FinishTool + Send + 'static,
) -> std::sync::mpsc::Receiver<FinishTool> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx
}

/// Check what `create_project` was asked for, without touching the disk.
fn plan_project(
    args: &Value,
    home: Option<&Path>,
    worktrees: &Path,
    assistant_dir: &Path,
) -> Result<ProjectPlan, String> {
    let opt_str = |key: &str| -> Result<Option<&str>, String> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.as_str())),
            Some(_) => Err(format!("`{key}` must be a string.")),
        }
    };
    let name = opt_str("name")?.map(validate_project_name).transpose()?;
    let raw_path = opt_str("path")?;
    let clone_url = opt_str("clone_url")?.map(validate_clone_url).transpose()?;
    let git_init = match args.get("git_init") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("`git_init` must be a boolean.".into()),
    };
    let candidate = match (raw_path, name.as_deref()) {
        (Some(path), _) => expand_tilde(path, home)?,
        (None, Some(name)) => {
            let home = home.ok_or_else(|| {
                "Could not determine the home directory for ~/Projects.".to_string()
            })?;
            home.join("Projects").join(name)
        }
        (None, None) => {
            return Err("Provide either `name` (for ~/Projects/<name>) or `path`.".into());
        }
    };
    let target = validate_project_path(&candidate, home, worktrees, assistant_dir)?;
    let existed = target.exists();
    if existed && !target.is_dir() {
        return Err(format!(
            "`{}` already exists and is not a directory.",
            target.display()
        ));
    }
    if clone_url.is_some()
        && existed
        && std::fs::read_dir(&target)
            .map_err(|e| format!("Read {}: {e}", target.display()))?
            .next()
            .is_some()
    {
        return Err(format!(
            "Cannot clone into `{}`: the folder already exists and is not empty.",
            target.display()
        ));
    }
    Ok(ProjectPlan {
        target,
        existed,
        clone_url,
        git_init,
    })
}

fn activity_line(a: &Value) -> String {
    format!(
        "\"{}\" in {}: {} [{}]",
        a["title"].as_str().unwrap_or_default(),
        a["project"].as_str().unwrap_or_default(),
        if a["approval"] == true {
            "waiting for the user's approval"
        } else {
            "running"
        },
        short_id(a["chat"].as_str().unwrap_or_default()),
    )
}

fn validate_project_name(raw: &str) -> Result<String, String> {
    if raw.chars().any(char::is_control) {
        return Err(format!(
            "Invalid project name `{raw}`: control characters are not allowed."
        ));
    }
    let name = raw.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Err(format!(
            "Invalid project name `{raw}`: use a single folder name without path separators."
        ));
    }
    Ok(name.to_string())
}

fn validate_clone_url(raw: &str) -> Result<String, String> {
    if raw.chars().any(char::is_control) {
        return Err(format!(
            "Invalid clone_url `{raw}`: control characters are not allowed."
        ));
    }
    let url = raw.trim();
    if url.is_empty() || url.starts_with('-') || url.chars().any(char::is_whitespace) {
        return Err(format!(
            "Invalid clone_url `{raw}`: must be a non-empty git URL without whitespace or leading `-`."
        ));
    }
    Ok(url.to_string())
}

fn expand_tilde(raw: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("Project path cannot be empty.".into());
    }
    if trimmed == "~" {
        return home
            .map(Path::to_path_buf)
            .ok_or_else(|| "Could not determine the home directory to expand `~`.".into());
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = home
            .ok_or_else(|| "Could not determine the home directory to expand `~/`.".to_string())?;
        return Ok(home.join(rest));
    }
    Ok(PathBuf::from(trimmed))
}

/// Resolve symlinks on existing prefixes and fold `.`/`..` components, so validation catches
/// escapes into excluded roots even before the target folder exists.
fn resolve_candidate_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(p) => resolved.push(p.as_os_str()),
            Component::RootDir => resolved.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if let Ok(canon) = resolved.canonicalize() {
                    resolved = canon;
                }
                resolved.pop();
            }
            Component::Normal(part) => {
                resolved.push(part);
                if let Ok(canon) = resolved.canonicalize() {
                    resolved = canon;
                }
            }
        }
    }
    resolved
}

fn path_is_same(candidate: &Path, dir: &Path) -> bool {
    let dir_norm_str = session_store::normalize_root(&dir.to_string_lossy());
    let dir_norm = Path::new(&dir_norm_str);
    let dir_resolved = resolve_candidate_path(dir);
    candidate == dir || candidate == dir_norm || candidate == dir_resolved
}

fn path_is_same_or_inside(candidate: &Path, dir: &Path) -> bool {
    let dir_norm_str = session_store::normalize_root(&dir.to_string_lossy());
    let dir_norm = Path::new(&dir_norm_str);
    let dir_resolved = resolve_candidate_path(dir);
    candidate.starts_with(dir)
        || candidate.starts_with(dir_norm)
        || candidate.starts_with(&dir_resolved)
}

fn validate_project_path(
    raw: &Path,
    home: Option<&Path>,
    worktrees: &Path,
    assistant_dir: &Path,
) -> Result<PathBuf, String> {
    if !raw.is_absolute() {
        return Err(format!(
            "Project path `{}` must be absolute (or start with `~/`).",
            raw.display()
        ));
    }
    let resolved = resolve_candidate_path(raw);
    if resolved.parent().is_none() {
        return Err("Refusing to use the filesystem root as a project.".into());
    }
    if home.is_some_and(|h| path_is_same(&resolved, h)) {
        return Err("Refusing to use the home directory as a project.".into());
    }
    if path_is_same_or_inside(&resolved, assistant_dir) {
        return Err("Refusing to use oxi's assistant folder as a project.".into());
    }
    if path_is_same_or_inside(&resolved, worktrees) {
        return Err("Refusing to use oxi's internal worktrees folder as a project.".into());
    }
    if is_excluded_project_root(&resolved.to_string_lossy(), home, worktrees) {
        return Err(format!(
            "Refusing to use `{}` as a project directory.",
            resolved.display()
        ));
    }
    Ok(resolved)
}

fn git_command_error(action: &str, output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if !stderr.trim().is_empty() {
        stderr.trim()
    } else if !stdout.trim().is_empty() {
        stdout.trim()
    } else {
        "no output"
    };
    format!("{action} failed ({}): {detail}", output.status)
}

fn git_command() -> std::process::Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = std::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn run_git_clone(url: &str, dest: &Path) -> Result<(), String> {
    let output = git_command()
        // A connection that hangs ends the clone instead of keeping it waiting.
        .args([
            "-c",
            "http.lowSpeedLimit=1000",
            "-c",
            "http.lowSpeedTime=60",
        ])
        .args(["clone", "--", url])
        .arg(dest)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("Failed to run git clone: {e}"))?;
    if !output.status.success() {
        return Err(git_command_error("git clone", &output));
    }
    Ok(())
}

fn run_git_init(dir: &Path) -> Result<(), String> {
    let output = git_command()
        .arg("init")
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("Failed to run git init: {e}"))?;
    if !output.status.success() {
        return Err(git_command_error("git init", &output));
    }
    Ok(())
}

struct OxiWorktree {
    project: String,
    main_root: String,
    /// What the app shows it as.
    name: String,
    branch: String,
    /// The branch the user picked to start it from.
    started_from: Option<String>,
    path: String,
}

fn plain_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn project_matches_filter(main_root: &str, project_name: &str, filter: &str) -> bool {
    let trimmed = filter.trim();
    if trimmed.is_empty() {
        return true;
    }
    let norm_filter = session_store::normalize_root(trimmed);
    if main_root == norm_filter {
        return true;
    }
    if let Ok(canon) = Path::new(&norm_filter).canonicalize()
        && session_store::normalize_root(&canon.to_string_lossy()) == main_root
    {
        return true;
    }
    let wanted = plain_name(trimmed);
    !wanted.is_empty() && plain_name(project_name).contains(&wanted)
}

/// The work trees in oxi's own folder, whatever branch they are on: that, not the branch's
/// name, is what makes them oxi's.
fn oxi_worktrees_in(
    worktrees_root: &Path,
    project_filter: Option<&str>,
) -> Result<Vec<OxiWorktree>, String> {
    if !worktrees_root.is_dir() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    let entries = std::fs::read_dir(worktrees_root)
        .map_err(|e| format!("Read {}: {e}", worktrees_root.display()))?;
    for entry in entries.flatten() {
        let raw_path = entry.path();
        if !raw_path.is_dir() {
            continue;
        }
        let resolved = resolve_candidate_path(&raw_path);
        if !path_is_same_or_inside(&resolved, worktrees_root)
            || path_is_same(&resolved, worktrees_root)
        {
            continue;
        }
        let Some(info) = crate::git::worktree::info(&resolved) else {
            continue;
        };
        let main_canon = info
            .main_root
            .canonicalize()
            .unwrap_or_else(|_| info.main_root.clone());
        let main_root = session_store::normalize_root(&main_canon.to_string_lossy());
        let project = crate::theme::workspace_short_label(&main_root);
        if let Some(filter) = project_filter
            && !project_matches_filter(&main_root, &project, filter)
        {
            continue;
        }
        let path = session_store::normalize_root(&resolved.to_string_lossy());
        items.push(OxiWorktree {
            project,
            main_root,
            name: info.label(),
            branch: info.branch,
            started_from: info.record.started_from,
            path,
        });
    }
    items.sort_by(|a, b| (&a.project, &a.branch, &a.path).cmp(&(&b.project, &b.branch, &b.path)));
    Ok(items)
}

fn resolve_oxi_worktree(
    args: &Value,
    worktrees_root: &Path,
    home: Option<&Path>,
) -> Result<OxiWorktree, String> {
    let project_filter = crate::delegation::string_arg(args, "project");
    if let Some(raw_path) = crate::delegation::string_arg(args, "path") {
        let expanded = expand_tilde(raw_path, home)?;
        if !expanded.is_absolute() {
            return Err(format!(
                "Worktree path `{raw_path}` must be absolute (or start with `~/`)."
            ));
        }
        let resolved = resolve_candidate_path(&expanded);
        if !path_is_same_or_inside(&resolved, worktrees_root)
            || path_is_same(&resolved, worktrees_root)
        {
            return Err(format!(
                "Refusing `{}`: only oxi-managed worktrees inside {} are allowed.",
                resolved.display(),
                worktrees_root.display()
            ));
        }
        if !resolved.is_dir() {
            return Err(format!("Worktree `{}` does not exist.", resolved.display()));
        }
        let info = crate::git::worktree::info(&resolved)
            .ok_or_else(|| format!("`{}` is not a linked git worktree.", resolved.display()))?;
        let main_canon = info
            .main_root
            .canonicalize()
            .unwrap_or_else(|_| info.main_root.clone());
        let main_root = session_store::normalize_root(&main_canon.to_string_lossy());
        let project = crate::theme::workspace_short_label(&main_root);
        if let Some(filter) = project_filter
            && !project_matches_filter(&main_root, &project, filter)
        {
            return Err(format!(
                "Worktree `{}` belongs to project `{project}`, not `{filter}`.",
                resolved.display()
            ));
        }
        return Ok(OxiWorktree {
            project,
            main_root,
            name: info.label(),
            branch: info.branch,
            started_from: info.record.started_from,
            path: session_store::normalize_root(&resolved.to_string_lossy()),
        });
    }
    if let Some(branch) = crate::delegation::string_arg(args, "branch") {
        let matches: Vec<OxiWorktree> = oxi_worktrees_in(worktrees_root, project_filter)?
            .into_iter()
            .filter(|wt| wt.branch == branch)
            .collect();
        return match matches.len() {
            0 => Err(format!(
                "No oxi-managed worktree found for branch `{branch}`."
            )),
            1 => Ok(matches.into_iter().next().expect("checked len == 1")),
            _ => Err(format!(
                "Multiple worktrees match branch `{branch}`; pass `path` or `project`."
            )),
        };
    }
    Err("Provide either `path` or `branch` (from worktree_list).".into())
}

fn worktree_merge_base(main_root: &Path, wt_path: &Path) -> Result<String, String> {
    let wt_head = git_command()
        .args(["rev-parse", "HEAD"])
        .current_dir(wt_path)
        .output()
        .map_err(|e| format!("Failed to read worktree HEAD: {e}"))?;
    if !wt_head.status.success() {
        return Err(git_command_error("git rev-parse HEAD", &wt_head));
    }
    let wt_commit = String::from_utf8_lossy(&wt_head.stdout).trim().to_string();
    let mb = git_command()
        .args(["merge-base", "HEAD", &wt_commit])
        .current_dir(main_root)
        .output()
        .map_err(|e| format!("Failed to compute merge-base: {e}"))?;
    if !mb.status.success() {
        return Err(git_command_error("git merge-base", &mb));
    }
    let base = String::from_utf8_lossy(&mb.stdout).trim().to_string();
    if base.is_empty() {
        return Err("Could not determine merge-base for worktree.".into());
    }
    Ok(base)
}

/// Exclude the filesystem root, the user's home directory (raw or canonicalized), the assistant's
/// own folder, and internal worktree directories from the project list exposed to the assistant.
fn is_excluded_project_root(root: &str, home: Option<&Path>, worktrees: &Path) -> bool {
    let normalized = session_store::normalize_root(root);
    let path = Path::new(&normalized);
    let canon = path.canonicalize().ok();
    let is_fs_root =
        path.parent().is_none() || canon.as_deref().is_some_and(|c| c.parent().is_none());
    let is_home = home.is_some_and(|h| {
        let h_norm_str = session_store::normalize_root(&h.to_string_lossy());
        let h_norm = Path::new(&h_norm_str);
        let h_canon = h.canonicalize().ok();
        path == h
            || path == h_norm
            || h_canon
                .as_deref()
                .is_some_and(|hc| path == hc || canon.as_deref() == Some(hc))
            || canon.as_deref().is_some_and(|c| c == h || c == h_norm)
    });
    is_fs_root || is_home || crate::assistant::is_chats_dir(root) || path.starts_with(worktrees)
}

/// The first prompt of a chat the assistant starts.
pub(super) fn work_prompt(prompt: &str) -> String {
    format!(
        "{prompt}\n\n(Handed over by the user's oxi assistant. End with a concise summary of \
         what changed, verification results, and any open issues — no long dumps or full file \
         contents: it goes back into the assistant's context.)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_root_and_home_directories_from_projects() {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "asst_proj", "d");
        let real_home = dir.join("real_home");
        let project = real_home.join("Projects").join("oxi");
        let worktrees = dir.join("worktrees");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&worktrees).unwrap();

        assert!(is_excluded_project_root("/", Some(&real_home), &worktrees));
        assert!(is_excluded_project_root(
            "///",
            Some(&real_home),
            &worktrees
        ));
        assert!(is_excluded_project_root(
            &real_home.to_string_lossy(),
            Some(&real_home),
            &worktrees
        ));
        assert!(is_excluded_project_root(
            &format!("{}/", real_home.to_string_lossy()),
            Some(&real_home),
            &worktrees
        ));
        assert!(is_excluded_project_root(
            &worktrees.join("wt1").to_string_lossy(),
            Some(&real_home),
            &worktrees
        ));
        assert!(!is_excluded_project_root(
            &project.to_string_lossy(),
            Some(&real_home),
            &worktrees
        ));

        #[cfg(unix)]
        {
            let link_home = dir.join("link_home");
            std::os::unix::fs::symlink(&real_home, &link_home).unwrap();
            assert!(is_excluded_project_root(
                &link_home.to_string_lossy(),
                Some(&real_home),
                &worktrees
            ));
            assert!(is_excluded_project_root(
                &real_home.to_string_lossy(),
                Some(&link_home),
                &worktrees
            ));
        }

        // Raw comparison still works when the path does not exist on disk.
        let missing_home = dir.join("missing_home");
        assert!(is_excluded_project_root(
            &missing_home.to_string_lossy(),
            Some(&missing_home),
            &worktrees
        ));
    }

    pub(super) fn test_server() -> Server {
        crate::secrets::use_mock_store();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut server = Server::new(tx, crate::headless::AgentExecutor::new().unwrap(), false);
        server.settings_pinned = true;
        server.settings.workspaces.clear();
        server
    }

    #[test]
    fn validates_project_names() {
        for bad in [
            "",
            "   ",
            ".",
            "..",
            "a/b",
            "a\\b",
            "bad\0name",
            "bad\nname",
        ] {
            assert!(
                validate_project_name(bad).is_err(),
                "expected err for {bad:?}"
            );
        }
        assert_eq!(validate_project_name("my-cli").unwrap(), "my-cli");
        assert_eq!(validate_project_name("  my_app  ").unwrap(), "my_app");
    }

    #[test]
    fn validates_project_paths_and_rejects_excluded_roots() {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "asst_path", "d");
        let home = dir.join("home");
        let worktrees = dir.join("worktrees");
        let assistant_dir = home.join("oxi-assistant");
        let ok_dir = home.join("Projects").join("demo");
        std::fs::create_dir_all(&assistant_dir).unwrap();
        std::fs::create_dir_all(&worktrees).unwrap();
        std::fs::create_dir_all(&ok_dir).unwrap();

        for bad in [
            PathBuf::from("/"),
            PathBuf::from("///"),
            PathBuf::from("relative/path"),
            home.clone(),
            assistant_dir.clone(),
            assistant_dir.join("nested"),
            worktrees.clone(),
            worktrees.join("wt1"),
            home.join("Projects").join(".."),
        ] {
            assert!(
                validate_project_path(&bad, Some(&home), &worktrees, &assistant_dir).is_err(),
                "expected err for {}",
                bad.display()
            );
        }

        // Rejects real oxi-assistant directory too.
        let real_asst = crate::assistant::chats_dir();
        assert!(validate_project_path(&real_asst, Some(&home), &worktrees, &real_asst).is_err());

        // Tilde expansion works and rejects bare `~`.
        let bare_home = expand_tilde("~", Some(&home)).unwrap();
        assert!(
            validate_project_path(&bare_home, Some(&home), &worktrees, &assistant_dir).is_err()
        );
        let expanded = expand_tilde("~/Projects/demo", Some(&home)).unwrap();
        let validated =
            validate_project_path(&expanded, Some(&home), &worktrees, &assistant_dir).unwrap();
        assert_eq!(validated, ok_dir.canonicalize().unwrap());
    }

    #[test]
    fn rejects_invalid_clone_urls() {
        for bad in [
            "",
            "   ",
            "-u/tmp/evil",
            "--upload-pack=sh",
            "https://example.com/a repo.git",
            "https://example.com/repo.git\n",
        ] {
            assert!(validate_clone_url(bad).is_err(), "expected err for {bad:?}");
        }
        assert_eq!(
            validate_clone_url("https://github.com/org/repo.git").unwrap(),
            "https://github.com/org/repo.git"
        );
    }

    #[test]
    fn creates_new_project_with_git_init_and_avoids_duplicates() {
        let dir =
            crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "asst_create", "d");
        let home = dir.join("home");
        let worktrees = dir.join("worktrees");
        let assistant_dir = home.join("oxi-assistant");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&worktrees).unwrap();
        std::fs::create_dir_all(&assistant_dir).unwrap();

        let mut server = test_server();
        let msg = server
            .create_project_in(
                &json!({"name": "my-cli"}),
                Some(&home),
                &worktrees,
                &assistant_dir,
            )
            .unwrap();
        let created = home.join("Projects").join("my-cli").canonicalize().unwrap();
        assert!(created.is_dir());
        assert!(
            created.join(".git").exists(),
            "git init runs by default: {msg}"
        );
        assert!(msg.contains("Created project \"my-cli\""), "{msg}");
        assert!(msg.contains("git initialized"), "{msg}");
        assert_eq!(server.settings.workspaces.len(), 1);
        assert_eq!(
            server.settings.workspaces[0].root_path,
            session_store::normalize_root(&created.to_string_lossy())
        );

        // `find_project` and `list_projects_text` see it immediately.
        let found = server.find_project("my-cli").unwrap();
        assert_eq!(found.root, server.settings.workspaces[0].root_path);
        let err = server
            .remove_project(&json!({"project":"my-cli", "delete_from_disk":true, "confirm":"true"}))
            .unwrap_err();
        assert!(err.contains("confirm: true"));
        assert!(created.is_dir());
        assert!(server.list_projects_text().contains("my-cli"));

        // Registering again (even via explicit path) does not duplicate.
        let again = server
            .create_project_in(
                &json!({"path": created.to_string_lossy()}),
                Some(&home),
                &worktrees,
                &assistant_dir,
            )
            .unwrap();
        assert!(again.contains("already registered"), "{again}");
        assert_eq!(server.settings.workspaces.len(), 1);

        // Empty string name is rejected even when path is present.
        assert!(
            server
                .create_project_in(
                    &json!({"name": "", "path": created.to_string_lossy()}),
                    Some(&home),
                    &worktrees,
                    &assistant_dir,
                )
                .is_err()
        );
    }

    #[test]
    fn registers_existing_folder_without_touching_files() {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "asst_exist", "d");
        let home = dir.join("home");
        let worktrees = dir.join("worktrees");
        let assistant_dir = home.join("oxi-assistant");
        let existing = home.join("code").join("notes");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::create_dir_all(&worktrees).unwrap();
        std::fs::create_dir_all(&assistant_dir).unwrap();
        let file = existing.join("hello.txt");
        std::fs::write(&file, "keep me").unwrap();

        let mut server = test_server();
        let msg = server
            .create_project_in(
                &json!({"path": existing.to_string_lossy()}),
                Some(&home),
                &worktrees,
                &assistant_dir,
            )
            .unwrap();
        assert!(msg.contains("Registered existing"), "{msg}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep me");
        assert!(
            !existing.join(".git").exists(),
            "git_init defaults to false for existing folders"
        );
        assert_eq!(server.settings.workspaces.len(), 1);

        // Cloning into a non-empty existing folder is refused without deleting files.
        let err = server
            .create_project_in(
                &json!({
                    "path": existing.to_string_lossy(),
                    "clone_url": "https://example.com/repo.git"
                }),
                Some(&home),
                &worktrees,
                &assistant_dir,
            )
            .unwrap_err();
        assert!(err.contains("not empty"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep me");
    }

    #[test]
    fn create_project_is_registered_in_names_and_tool_definitions() {
        assert!(crate::assistant::NAMES.contains(&crate::assistant::CREATE_PROJECT));
        let defined: Vec<String> = crate::assistant::tool_definitions()
            .into_iter()
            .map(|d| d["function"]["name"].as_str().unwrap().to_string())
            .collect();
        let defined_refs: Vec<&str> = defined.iter().map(String::as_str).collect();
        assert!(defined_refs.contains(&crate::assistant::CREATE_PROJECT));
        assert!(defined_refs.contains(&crate::assistant::WORKTREE_LIST));
        assert!(defined_refs.contains(&crate::assistant::WORKTREE_DISCARD));
        assert!(defined_refs.contains(&crate::assistant::WORKTREE_MERGE));
        assert_eq!(defined_refs.as_slice(), crate::assistant::NAMES.as_slice());
    }

    fn git_run(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_wt_repo(name: &str) -> PathBuf {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), name, "d");
        std::fs::create_dir_all(&dir).unwrap();
        git_run(&dir, &["init"]);
        git_run(&dir, &["config", "core.autocrlf", "false"]);
        git_run(&dir, &["config", "user.name", "Test"]);
        git_run(&dir, &["config", "user.email", "test@example.com"]);
        std::fs::write(dir.join("file.txt"), "base\n").unwrap();
        git_run(&dir, &["add", "file.txt"]);
        git_run(&dir, &["commit", "-m", "init"]);
        dir.canonicalize().unwrap()
    }

    fn create_linked_wt(repo: &Path, worktrees_root: &Path, branch: &str) -> PathBuf {
        std::fs::create_dir_all(worktrees_root).unwrap();
        let wt = worktrees_root.join(branch.replace('/', "-"));
        git_run(
            repo,
            &["worktree", "add", "-b", branch, &wt.to_string_lossy()],
        );
        wt.canonicalize().unwrap()
    }

    #[test]
    fn worktree_list_and_discard_enforce_oxi_boundaries() {
        let repo = init_wt_repo("wt_tool_list");
        let worktrees =
            crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "wt_root", "d");
        let wt = create_linked_wt(&repo, &worktrees, "oxi/test-one");
        let made = Some("oxi/test-one".to_string());
        crate::git::worktree::update_record(&wt, |r| r.created_branch = made).unwrap();
        std::fs::write(wt.join("extra.txt"), "dirty\n").unwrap();

        let mut server = test_server();
        let listed = server.worktree_list_in(&json!({}), &worktrees).unwrap();
        assert!(listed.contains("oxi/test-one"), "{listed}");
        assert!(listed.contains("1 uncommitted change(s)"), "{listed}");

        // Refuses main project checkout and non-oxi (.claude/worktrees) paths.
        assert!(
            server
                .worktree_discard_in(&json!({"path": repo.to_string_lossy()}), &worktrees, None)
                .is_err()
        );
        let claude_wt = repo.join(".claude").join("worktrees").join("other");
        std::fs::create_dir_all(&claude_wt).unwrap();
        assert!(
            server
                .worktree_discard_in(
                    &json!({"path": claude_wt.to_string_lossy()}),
                    &worktrees,
                    None
                )
                .is_err()
        );

        // Discarding the oxi worktree removes folder and branch.
        let discarded = server
            .worktree_discard_in(&json!({"branch": "oxi/test-one"}), &worktrees, None)
            .unwrap();
        assert!(
            discarded.contains("Discarded worktree \"oxi/test-one\"")
                && discarded.ends_with("and its branch."),
            "{discarded}"
        );
        assert!(
            git2::Repository::open(&repo)
                .unwrap()
                .find_branch("oxi/test-one", git2::BranchType::Local)
                .is_err()
        );
        assert!(!wt.exists());
    }

    /// A branch of the user's checked out in an oxi work tree: the tools see the work tree by
    /// its folder, and leave the branch alone.
    #[test]
    fn worktree_tools_keep_a_branch_oxi_did_not_make() {
        let repo = init_wt_repo("wt_tool_user");
        let worktrees =
            crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "wt_uroot", "d");
        let branches = || {
            let out = std::process::Command::new("git")
                .args(["branch", "--format=%(refname:short)"])
                .current_dir(&repo)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let mut server = test_server();

        let wt = create_linked_wt(&repo, &worktrees, "feature/one");
        crate::git::worktree::update_record(&wt, |r| r.name = Some("Login work".into())).unwrap();
        let listed = server.worktree_list_in(&json!({}), &worktrees).unwrap();
        assert!(
            listed.contains("\"Login work\" [branch feature/one]"),
            "{listed}"
        );
        let discarded = server
            .worktree_discard_in(&json!({"branch": "feature/one"}), &worktrees, None)
            .unwrap();
        assert!(
            discarded.contains("`feature/one` was kept") && discarded.contains("Login work"),
            "{discarded}"
        );
        assert!(!wt.exists() && branches().contains("feature/one"));

        let wt = create_linked_wt(&repo, &worktrees, "feature/two");
        std::fs::write(wt.join("file.txt"), "base\nmore\n").unwrap();
        let merged = server
            .worktree_merge_in(
                &json!({"path": wt.to_string_lossy()}),
                &worktrees,
                None,
                |_| super::super::delegation::PostMergeCheck::NotApplicable,
            )
            .unwrap();
        assert!(merged.contains("`feature/two` was kept"), "{merged}");
        assert!(!wt.exists() && branches().contains("feature/two"));
    }

    #[test]
    fn merging_a_worktree_started_from_a_picked_branch_needs_the_users_word() {
        let repo = init_wt_repo("wt_tool_picked");
        git_run(&repo, &["checkout", "-q", "-B", "main"]);
        git_run(&repo, &["checkout", "-q", "-b", "release"]);
        for n in 0..2 {
            std::fs::write(repo.join("release.txt"), format!("{n}\n")).unwrap();
            git_run(&repo, &["add", "."]);
            git_run(&repo, &["commit", "-q", "-m", "release"]);
        }
        git_run(&repo, &["checkout", "-q", "main"]);
        let new = crate::git::worktree::NewWorktree {
            start: Some(crate::git::worktree::Start {
                branch: "release".into(),
                remote: false,
                work_on_it: true,
            }),
            ..Default::default()
        };
        let wt = crate::git::worktree::create(&repo, &new).unwrap();
        let worktrees = wt.parent().unwrap().canonicalize().unwrap();
        let mut server = test_server();
        let mut merge = |confirm: bool| {
            server.worktree_merge_in(
                &json!({"path": wt.to_string_lossy(), "confirm": confirm}),
                &worktrees,
                None,
                |_| super::super::delegation::PostMergeCheck::NotApplicable,
            )
        };
        let asked = merge(false).unwrap_err();
        assert!(
            asked.contains("`release`") && asked.contains("2 commit(s) would go into `main`"),
            "{asked}"
        );
        assert!(wt.exists() && !repo.join("release.txt").exists());
        let merged = merge(true).unwrap();
        assert!(merged.contains("`release` was kept"), "{merged}");
        assert!(!wt.exists() && repo.join("release.txt").exists());
    }

    #[test]
    fn work_trees_are_listed_by_project_and_name() {
        let repo = init_wt_repo("wt_place");
        let wt = crate::git::worktree::create(
            &repo,
            &crate::git::worktree::NewWorktree::for_task("Fix login", None),
        )
        .unwrap();
        let project = repo.file_name().unwrap().to_string_lossy().into_owned();
        let place = format!("{project} · Fix login");
        assert_eq!(super::super::place_label(&wt.to_string_lossy()), place);
        assert_eq!(super::super::place_label(&repo.to_string_lossy()), project);

        // What phones and other computers list.
        let mut server = test_server();
        let entry = |path: &Path| crate::settings::WorkspaceEntry {
            root_path: path.to_string_lossy().into_owned(),
            folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: None,
        };
        server.settings.workspaces = vec![entry(&repo), entry(&wt)];
        let rows = server.list_workspaces();
        let name_of = |path: &Path| {
            let row = rows.as_array().unwrap().iter();
            row.clone()
                .find(|row| row["path"] == path.to_string_lossy().as_ref())
                .unwrap()["name"]
                .clone()
        };
        assert_eq!(name_of(&wt), json!(place));
        assert_eq!(name_of(&repo), json!(project));
        crate::orchestrator::remove_worker_tree(&wt).unwrap();
    }

    #[test]
    fn worktree_merge_handles_clean_and_conflict() {
        let repo = init_wt_repo("wt_tool_merge");
        let worktrees =
            crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "wt_mroot", "d");
        let wt_clean = create_linked_wt(&repo, &worktrees, "oxi/clean-one");
        std::fs::write(wt_clean.join("file.txt"), "base\nclean\n").unwrap();

        let mut server = test_server();
        let merged = server
            .worktree_merge_in(
                &json!({"branch": "oxi/clean-one"}),
                &worktrees,
                None,
                |_| super::super::delegation::PostMergeCheck::NotApplicable,
            )
            .unwrap();
        assert!(merged.contains("Merged"), "{merged}");
        assert!(!wt_clean.exists());
        assert_eq!(
            std::fs::read_to_string(repo.join("file.txt")).unwrap(),
            "base\nclean\n"
        );

        // Reset main checkout and test conflict keeps worktree intact.
        std::fs::write(repo.join("file.txt"), "base\n").unwrap();
        let wt_conflict = create_linked_wt(&repo, &worktrees, "oxi/conflict-one");
        std::fs::write(repo.join("file.txt"), "main change\n").unwrap();
        std::fs::write(wt_conflict.join("file.txt"), "worker change\n").unwrap();

        let err = server
            .worktree_merge_in(
                &json!({"path": wt_conflict.to_string_lossy()}),
                &worktrees,
                None,
                |_| super::super::delegation::PostMergeCheck::Passed,
            )
            .unwrap_err();
        assert!(
            err.contains("conflict") && err.contains("file.txt"),
            "{err}"
        );
        assert!(
            wt_conflict.exists(),
            "conflicting worktree must stay intact"
        );
        let _ = crate::orchestrator::remove_worker_tree(&wt_conflict);
    }

    #[test]
    fn fallback_allows_manual_schedule_changes() {
        let mut server = test_server();
        server.assistant.schedules =
            Store::load(crate::app_dirs::test_root().join("manual-only.json"));
        server
            .settings
            .set_primary_assistant_host(Some("manus-mac-mini".into()));

        server
            .schedule_request(
                "schedule.create",
                &json!({"title": "Morning", "prompt": "hi", "cron": "0 8 * * *"}),
            )
            .unwrap();
        assert!(server.fallback_mode());

        let note = server.assistant_note();
        assert!(
            note.starts_with("Host: "),
            "note should identify host: {note}"
        );

        let payload = server.assistant_get().unwrap();
        assert_eq!(payload["hub_host"], json!("manus-mac-mini"));
    }

    /// A scheduled run that fails is tried again before the user hears about it.
    #[test]
    fn a_failed_scheduled_run_is_retried_then_reported() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (mut server, _, chat, dir) =
            crate::headless::tests::assistant_server(tx, &rx, "headless-schedule-retry");
        let titles = |s: &Server| -> Vec<String> {
            let list = s.assistant.deliveries.iter();
            list.map(|d| d.title.clone()).collect()
        };
        server.assistant.forget_deliveries();
        let args = json!({"title": "Flaky", "prompt": "What changed?", "cron": "0 8 * * *"});
        server
            .assistant_call(&dir, crate::assistant::SCHEDULE_CREATE, &args)
            .unwrap();
        let items = server.assistant.schedules.items();
        let item = items.iter().find(|s| s.title == "Flaky").unwrap().clone();
        let due = Local::now().timestamp();
        server.start_scheduled_run(&item, due);
        for attempt in 1..=crate::assistant::runs::MAX_ATTEMPTS {
            assert!(server.chats[&chat].run.is_some(), "try {attempt}");
            assert!(titles(&server).is_empty(), "try {attempt}");
            server.finish_turn(
                &chat,
                crate::agent::AgentOutcome::Failed {
                    error: "no network".into(),
                },
            );
            assert!(server.chats[&chat].run.is_none());
            if let Some(at) = server.assistant.runs.retry_at(&item.id) {
                server.retry_scheduled_run(server.assistant.runs.ready(at).unwrap());
            }
        }
        assert_eq!(titles(&server), ["Flaky"]);
        assert!(server.assistant.deliveries[0].text.contains("3 tries"));
        assert!(server.assistant.runs.is_empty());

        // One that the user stops is not tried again.
        server.assistant.forget_deliveries();
        server.start_scheduled_run(&item, due);
        server.finish_turn(&chat, crate::agent::AgentOutcome::Cancelled);
        assert!(titles(&server).is_empty() && server.assistant.runs.is_empty());
        server
            .schedule_request("schedule.delete", &json!({"id": item.id}))
            .unwrap();
    }

    /// Nobody is there to answer in a scheduled run: it goes on without, and one that hangs ends.
    #[test]
    fn unattended_turns_do_not_wait_forever() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (mut server, _, chat, _) =
            crate::headless::tests::assistant_server(tx, &rx, "headless-unstick");
        let report = "[Delegated task] Task t1 (x): completed.\n\nReport:\nAll good";
        let start = |server: &mut Server, text: &str, origin: Origin| {
            let c = server.chats.remove(&chat).unwrap();
            server
                .start_turn(c, Prompt::internal(text.into(), origin))
                .unwrap();
        };
        // What the user asked themself waits for them.
        start(&mut server, "typed", Origin::User);
        server.unstick_assistant(Duration::ZERO, Duration::ZERO);
        assert!(server.chats[&chat].run.is_some());
        server.finish_turn(&chat, crate::agent::AgentOutcome::Cancelled);

        server.assistant.forget_deliveries();
        start(&mut server, report, Origin::System);
        server.unstick_assistant(QUESTION_LIMIT, SILENCE_LIMIT);
        assert!(server.chats[&chat].run.is_some(), "it only just started");
        server.unstick_assistant(QUESTION_LIMIT, Duration::ZERO);
        assert!(server.chats[&chat].run.is_none());
        let delivery = &server.assistant.deliveries[0];
        assert!(delivery.failed && delivery.text.contains("All good"));
    }

    /// A slow tool leaves the server free, tells its caller that it goes on, and reports.
    #[test]
    fn a_slow_tool_reports_back_to_the_conversation() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (mut server, _, chat, dir) =
            crate::headless::tests::assistant_server(tx, &rx, "headless-slow-tool");
        let (done, finished) = std::sync::mpsc::channel::<()>();
        server.assistant.tool_jobs.push(ToolJob {
            dir: dir.clone(),
            reply: Some(7),
            what: "Cloning into /x".into(),
            started: Instant::now() - TOOL_JOB_WAIT - Duration::from_secs(1),
            rx: tool_job(move || {
                let _ = finished.recv();
                Box::new(|_| Ok("Cloned.".into()))
            }),
        });
        server.poll_tool_jobs();
        assert!(server.busy() && server.assistant.tool_jobs[0].reply.is_none());
        done.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while server.assistant.tool_jobs_running() {
            assert!(Instant::now() < deadline);
            server.poll_tool_jobs();
            std::thread::sleep(Duration::from_millis(5));
        }
        let messages = &server.chats[&chat].session.messages;
        let asked = messages.iter().rfind(|m| m.role == MsgRole::User).unwrap();
        assert!(asked.is_system_report() && asked.text.contains("Cloned."));
    }

    #[test]
    fn a_summarizer_that_never_answers_is_given_up_on() {
        let mut server = test_server();
        // The sender stays alive: nothing is ever sent, nothing disconnects.
        let (_tx, rx) = std::sync::mpsc::channel();
        server.assistant.context_job = Some(ContextJob {
            chat: "/nowhere/session-stuck.json".into(),
            kind: ContextJobKind::Compact { split_len: 2 },
            rx,
            started: Instant::now() - CONTEXT_JOB_TIMEOUT - Duration::from_secs(1),
        });
        server.drain_assistant_context();
        assert!(server.assistant.context_job.is_none());

        let (_tx, rx) = std::sync::mpsc::channel();
        server.assistant.context_job = Some(ContextJob {
            chat: "/nowhere/session-fresh.json".into(),
            kind: ContextJobKind::Compact { split_len: 2 },
            rx,
            started: Instant::now(),
        });
        server.drain_assistant_context();
        assert!(
            server.assistant.context_job.is_some(),
            "a job within its time keeps running"
        );
    }
}
