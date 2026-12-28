//! `oxi headless`: the chat engine without the window, driven over stdio by editor plugins
//! (the Sublime Text package in `editors/sublime`).
//!
//! One JSON object per line in each direction. The editor sends requests,
//! `{"id": 1, "method": "chats.list", "params": {...}}`, and gets
//! `{"id": 1, "result": ...}` or `{"id": 1, "error": "..."}` back. oxi pushes notifications
//! without an id, `{"method": "message", "params": {...}}`, while turns stream.
//!
//! Chats are the same session files the app uses, so a conversation started in the editor
//! shows up in oxi and the other way round. A chat's id is its session file path. Logs go to
//! stderr and `oxi.log`; stdout carries only the protocol.
//!
//! One server, the daemon in [`daemon`], serves every connected editor: replies go to the
//! editor that asked, notifications go to all of them, so each one viewing a chat sees it
//! stream. Chats changed on disk by the app are read again and announced (`chat_reloaded`).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::agent::acp::config_options::{self, AcpConfigOption};
use crate::agent::runner::{AgentExecutor, AgentRunRequest};
use crate::agent::{AgentEvent, AgentOutcome, ApprovalDecision};
use crate::model::{
    AssistantBlock, ChatMessage, MsgRole, RouteNote, Session, SessionConfig, ToolStatus,
    UserAttachment, make_session_title,
};
use crate::session_store;
use crate::settings::{AppSettings, LlmProviderKind};

mod assistant;
mod browser;
pub(crate) mod daemon;
mod delegation;
pub mod phone;
mod remote_app;
mod server_admin;
pub(crate) mod settings_api;
mod voice;
pub use remote_app::HISTORY_MISMATCH;

pub const SUBCOMMAND: &str = "headless";
/// Bumped when a request or notification changes shape incompatibly.
const PROTOCOL_VERSION: u32 = 1;
/// Streaming snapshots are coalesced to at most one per chat per interval.
const FLUSH_EVERY: Duration = Duration::from_millis(60);
/// Tool output sent to the editor: the tail, where the result and errors are.
const TOOL_OUTPUT_TAIL: usize = 4000;
const TOOL_ARGS_MAX: usize = 4000;
const DIFF_MAX: usize = 200_000;
/// How often chats loaded here are checked for changes the app wrote to their files.
const DISK_CHECK_EVERY: Duration = Duration::from_secs(1);

enum Input {
    /// An editor connected; what the server sends it goes through `writer`.
    Connected {
        client: u64,
        writer: Sender<Arc<str>>,
    },
    Disconnected {
        client: u64,
    },
    Request {
        client: u64,
        request: Value,
    },
    Agent {
        chat: String,
        run: u64,
        event: AgentEvent,
    },
    /// The run's worker hung up; after `Finished` this is a no-op.
    AgentGone {
        chat: String,
        run: u64,
    },
    /// Result of a request answered off the main thread.
    Reply {
        to: ReplyTo,
        result: Result<Value, String>,
    },
    /// An ACP agent started a turn on its own.
    Autonomous,
    /// An agent's options changed; clients show them in their composer.
    AgentOptions {
        chat: String,
        options: Vec<AcpConfigOption>,
    },
    /// Agent used a `browser_*` tool on this server.
    BrowserActivity {
        label: String,
    },
    /// Managed browser state changed (URL, tabs, errors, running flag).
    BrowserStateChanged,
    /// A coalesced JPEG frame is ready for subscribed remote browser tab clients.
    BrowserFrame {
        seq: u64,
        jpeg: Arc<Vec<u8>>,
    },
    /// Stop serving: a new build was installed and the server restarts into it.
    Exit,
}

/// Who a reply goes to: the editor that asked, and its request id.
struct ReplyTo {
    client: u64,
    id: Value,
}

struct Run {
    id: u64,
    approval_tx: Sender<ApprovalDecision>,
    cancel: Arc<AtomicBool>,
    usage_target: Option<(LlmProviderKind, String)>,
    steer: crate::agent::steer::SteerInbox,
    steer_available: bool,
}

/// Agent session key for chat `id`: lead and worker chats carry their orchestrator role.
pub(super) fn acp_session_key_for(id: &str, config: Option<&SessionConfig>) -> String {
    use crate::orchestrator::Role;
    match config {
        Some(c) if c.lead.is_some() => Role::Worker.session_key(id),
        Some(c) if c.provider == LlmProviderKind::Orchestrator => Role::Lead.session_key(id),
        _ => id.to_string(),
    }
}

/// Strip `#lead` / `#worker` role suffixes from an ACP session key to recover the chat file id.
pub(super) fn chat_id_from_acp(acp_key: &str) -> &str {
    crate::orchestrator::Role::plain_key(acp_key)
}

struct Prompt {
    text: String,
    attachments: Vec<UserAttachment>,
    plan: Option<bool>,
    evidence: Option<bool>,
    /// The client's id for this request, so a retransmission is recognized.
    request: Option<String>,
    /// Agent options picked in the client before this chat's agent was known to it.
    agent_options: Vec<(String, Value)>,
    origin: Origin,
}

impl Prompt {
    /// A prompt of oxi's own, not from a client.
    fn internal(text: String, origin: Origin) -> Self {
        Self {
            text,
            attachments: Vec::new(),
            plan: None,
            evidence: None,
            request: None,
            agent_options: Vec::new(),
            origin,
        }
    }
}

/// Who a prompt comes from: decides whether it survives when the turn before it fails or is
/// stopped, and what the turn may do without asking.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Origin {
    /// Sent from a client. The user is there and sees that it was not answered.
    #[default]
    User,
    /// A report or a scheduled run. Nobody would send it again, so it is never dropped.
    System,
    /// The prompt of delegated task `id`, kept in the queue until that task is stopped.
    Task {
        id: String,
        /// Started by the assistant: nobody watches the chat to answer approvals.
        unattended: bool,
    },
}

impl Origin {
    fn is_task(&self, task: &str) -> bool {
        matches!(self, Self::Task { id, .. } if id == task)
    }
}

/// How the turn that answers a delegated task's prompt went.
struct TaskTurn {
    task: String,
    /// Index of the task's prompt in the chat.
    prompt: usize,
    /// Set once the turn is over: whether it was stopped rather than ended.
    ended: Option<bool>,
}

struct Chat {
    root: String,
    session: Session,
    run: Option<Run>,
    queued: VecDeque<Prompt>,
    plan_mode: bool,
    evidence_mode: crate::evidence::Mode,
    pending_approval: Option<Value>,
    status: Option<String>,
    /// PTYs the agent opened; dropping one kills its command, so they live as long as it runs.
    terminals: Vec<crate::terminal::TerminalSession>,
    /// The streaming reply changed since the last snapshot was sent.
    dirty: bool,
    /// The session file's mtime when this process last read or wrote it.
    disk_mtime: Option<SystemTime>,
    /// What the running turn started, on disk (see `session_store::run_journal`).
    journal: Option<session_store::run_journal::TurnJournal>,
    /// The last turn was stopped, so what it left is not finished work.
    stopped: bool,
    /// The running (or last) turn works for the assistant and asks no approvals.
    unattended: bool,
    /// When the agent was last heard from, or the last turn ended.
    last_event: Instant,
    /// The latest turn that answered a delegated task's prompt.
    task_turn: Option<TaskTurn>,
}

impl Chat {
    fn new(root: String, session: Session) -> Self {
        Self {
            root,
            session,
            run: None,
            queued: VecDeque::new(),
            plan_mode: false,
            evidence_mode: false.into(),
            pending_approval: None,
            status: None,
            terminals: Vec::new(),
            dirty: false,
            disk_mtime: None,
            journal: None,
            stopped: false,
            unattended: false,
            last_event: Instant::now(),
            task_turn: None,
        }
    }

    fn id(&self) -> Option<&str> {
        self.session.session_file.as_deref()
    }

    fn last_assistant_mut(&mut self) -> Option<&mut ChatMessage> {
        self.session
            .messages
            .iter_mut()
            .rev()
            .find(|m| m.role == MsgRole::Assistant)
    }

    fn last_assistant_index(&self) -> Option<usize> {
        self.session
            .messages
            .iter()
            .rposition(|m| m.role == MsgRole::Assistant)
    }

    fn save(&mut self) -> Result<(), String> {
        let result = session_store::save_session_messages(&self.root, &mut self.session);
        self.disk_mtime = self.id().and_then(file_mtime);
        result
    }
}

/// The work tree folder `root` is (in), if it is one.
fn linked_worktree(root: &str) -> Option<crate::git::worktree::WorktreeInfo> {
    let path = Path::new(root);
    // A work tree's `.git` is a file. Checked first, since opening every folder's repository to
    // find out is slower.
    let candidate =
        path.join(".git").is_file() || path.starts_with(crate::git::worktree::worktrees_dir());
    candidate
        .then(|| crate::git::worktree::info(path))
        .flatten()
}

/// What to call the project folder `root` in a list: a work tree by its project and name.
fn place_label(root: &str) -> String {
    match linked_worktree(root) {
        Some(info) => info.label_in_project(),
        None => crate::theme::workspace_short_label(root),
    }
}

fn file_mtime(path: &str) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Show in `chat` (file `id`) a turn an earlier server process was running when it went away,
/// with what was queued behind it. Nothing is resent.
fn recover_interrupted(chat: &mut Chat, id: &str) {
    let Some(recovery) = session_store::run_journal::recover(id) else {
        return;
    };
    let Some(interrupted) = recovery.interrupted else {
        return;
    };
    let messages = &mut chat.session.messages;
    if !session_store::run_journal::mark_interrupted(messages, &interrupted) {
        return;
    }
    if !recovery.queued.is_empty()
        && let Some(reply) = messages.last_mut()
    {
        reply.append_answer(&format!(
            "*Interrupted: not sent: {}*\n",
            recovery.queued.join(" · ")
        ));
    }
    if let Err(e) = chat.save() {
        log::warn!("headless: saving the interrupted turn of {id}: {e}");
    }
}

fn empty_session(title: String, config: SessionConfig) -> Session {
    Session {
        chat_id: crate::model::ChatId::fresh(),
        delegated: Default::default(),
        title,
        messages: Vec::new(),
        config: Some(config),
        session_file: None,
        messages_loaded: true,
        modified: SystemTime::now(),
        chars_per_token: None,
        agent_context: None,
        wire_cache: None,
        disk_mtime: None,
        previous_chapter: None,
    }
}

/// Process entry point for `oxi headless`; returns the exit code.
///
/// - no option: relay stdio to the daemon, starting it if needed (what editors run);
/// - `--daemon`: be the daemon;
/// - `--stdio`: serve one editor on stdio in this process;
/// - `--status`, `--stop`: show or stop the running daemon.
pub fn run() -> i32 {
    crate::logging::init();
    if crate::remote::service::managed() {
        // Like the daemon `oxi server` runs: keys from its file, never a keychain prompt.
        // SAFETY: no other thread runs yet.
        unsafe { std::env::set_var(crate::secrets::SERVER_FILE_ENV, "1") };
    }
    match std::env::args().nth(2).as_deref() {
        None => daemon::bridge().unwrap_or_else(|| serve(false)),
        Some("--daemon") => {
            // `--keep`: run until stopped, for `oxi server`'s LaunchAgent.
            let keep = std::env::args().nth(3).as_deref() == Some("--keep");
            KEEP_RUNNING.store(keep, Ordering::Relaxed);
            serve(true)
        }
        Some("--stdio") => serve(false),
        Some("--status") => daemon::status(),
        Some("--stop") => daemon::stop(),
        Some(other) => {
            eprintln!("oxi headless: unknown option {other}");
            2
        }
    }
}

/// The daemon doesn't exit when idle (`oxi headless --daemon --keep`).
static KEEP_RUNNING: AtomicBool = AtomicBool::new(false);

/// Stop a daemon running now, if any (`oxi server install` replaces it).
pub fn stop_running_daemon() {
    let _ = daemon::stop_quietly();
}

/// The running daemon's `daemon.hello` answer (pid, version, clients, ...), if one runs.
pub fn daemon_hello() -> Option<Value> {
    daemon::hello()
}

/// Start a daemon detached from this process; `keep` keeps it running when idle.
pub fn start_daemon(keep: bool) -> std::io::Result<()> {
    daemon::spawn_daemon(keep)
}

/// Run the server: as the daemon, for every editor that connects, else for the one on stdio.
fn serve(as_daemon: bool) -> i32 {
    let (tx, rx) = mpsc::channel::<Input>();
    let _guard = if as_daemon {
        match daemon::listen(tx.clone()) {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                log::info!("headless: a daemon already runs");
                return 0;
            }
            Err(e) => {
                log::error!("headless: could not start the daemon: {e}");
                eprintln!("oxi headless: {e}");
                return 1;
            }
        }
    } else {
        daemon::add_stdio_client(&tx);
        None
    };
    let executor = match AgentExecutor::new() {
        Ok(executor) => executor,
        Err(e) => {
            eprintln!("oxi headless: {e}");
            return 1;
        }
    };
    {
        let tx = tx.clone();
        crate::agent::acp::set_autonomous_waker(move || {
            let _ = tx.send(Input::Autonomous);
        });
    }
    {
        let tx = tx.clone();
        config_options::set_listener(move |chat, options| {
            let _ = tx.send(Input::AgentOptions {
                chat: chat.to_owned(),
                options: options.to_vec(),
            });
        });
    }
    if as_daemon {
        log::info!("headless: daemon {} listening", std::process::id());
    }
    let _ = crate::browser::ipc::ensure_started_daemon();
    browser::install_listeners(tx.clone());
    let mut server = Server::new(tx, executor, as_daemon);
    server.run(&rx);
    0
}

struct Server {
    tx: Sender<Input>,
    settings: AppSettings,
    settings_mtime: Option<SystemTime>,
    secrets_mtime: Option<SystemTime>,
    executor: AgentExecutor,
    tunnels: crate::compute::TunnelManager,
    acp: crate::agent::acp::AcpManager,
    mcp: crate::agent::mcp::McpManager,
    chats: HashMap<String, Chat>,
    /// Provider/model last picked in the editor; new chats start with it.
    last_config: Option<SessionConfig>,
    /// Git requests run one after another on their own thread, in the order they came.
    git_jobs: Option<Sender<(ReplyTo, String, crate::git::GitOp)>>,
    next_run: u64,
    last_flush: Instant,
    /// Connected editors.
    clients: HashMap<u64, Sender<Arc<str>>>,
    /// Clients (the oxi app connected over SSH) that take raw agent events instead of the
    /// coalesced message snapshots; see `remote_app`.
    event_clients: std::collections::HashSet<u64>,
    /// Clients currently viewing this server's managed browser live (`browser.subscribe`).
    browser_clients: std::collections::HashSet<u64>,
    remote_browser: browser::RemoteBrowserHub,
    /// Some editor has connected, so the stdio server can stop once none is left.
    had_client: bool,
    daemon: bool,
    exe: Value,
    idle_since: Option<Instant>,
    last_disk_check: Instant,
    keep_awake: crate::keep_awake::KeepAwake,
    /// Recent `prompt.send` request ids and the chat each went to, newest last.
    receipts: VecDeque<(String, String)>,
    /// Chats whose work tree is gone, with the text and `requestId` of the message refused last
    /// (see [`Server::agree_on_folder`]).
    refused_folder: HashMap<String, (String, Option<String>)>,
    /// In-flight helper-model chat title completions `(root, chat_id, auto_title, rx)`.
    title_gen: Vec<(
        String,
        String,
        String,
        mpsc::Receiver<crate::agent::CompleteEvent>,
    )>,
    /// Titles written by the helper model so an ACP agent's own title can replace them.
    helper_titles: HashMap<String, String>,
    /// Delegated tasks and Orchestrator workers managed by this daemon.
    delegations: Vec<delegation::HeadlessDelegatedTask>,
    /// What each running task is doing, by task id.
    task_live: HashMap<String, delegation::TaskLive>,
    /// Lead-chat ownership leases held by this daemon.
    worker_owners: HashMap<String, std::fs::File>,
    /// Whether this server polls delegation mailboxes and runs Orchestrator workers.
    delegation_enabled: bool,
    last_delegation_check: Instant,
    /// Active phone / remote dictation sessions.
    voice: voice::VoiceSessions,
    /// Schedules and deliveries of oxi's assistant.
    assistant: assistant::AssistantState,
    /// Keep `settings` as a test set them. Tests share one settings file, and reloading it when
    /// another test saves would drop a fake agent for the default (real) one.
    #[cfg(test)]
    settings_pinned: bool,
}

/// `prompt.send` request ids remembered in memory.
const MAX_RECEIPTS: usize = 256;

/// Why a message to a chat whose work tree is gone was not sent, and what sending it does.
fn folder_gone_message(gone: &session_store::RemovedWorktree) -> String {
    format!(
        "The work tree this chat worked in was removed. To go on in the project's own folder, {}, \
         send the message again.",
        crate::agent::acp::cli_manage::shorten_home_path(&gone.project)
    )
}

impl Server {
    fn new(tx: Sender<Input>, executor: AgentExecutor, daemon: bool) -> Self {
        crate::agent::tools::cleanup_stale_spill_files();
        let settings = AppSettings::load();
        crate::agent::activity_log::set_enabled(settings.activity_log_enabled);
        let delegation_enabled = !cfg!(test);
        if delegation_enabled {
            crate::delegation::set_available();
            crate::delegation::prune_stale();
        }
        let mut server = Self {
            tx,
            settings_mtime: settings_mtime(),
            secrets_mtime: secrets_mtime(),
            settings,
            executor,
            tunnels: crate::compute::TunnelManager::spawn(),
            acp: crate::agent::acp::AcpManager::spawn(),
            mcp: crate::agent::mcp::McpManager::new(),
            chats: HashMap::new(),
            last_config: None,
            git_jobs: None,
            next_run: 1,
            last_flush: Instant::now(),
            clients: HashMap::new(),
            event_clients: Default::default(),
            browser_clients: Default::default(),
            remote_browser: browser::RemoteBrowserHub::default(),
            had_client: false,
            daemon,
            exe: daemon::exe_identity(),
            idle_since: None,
            last_disk_check: Instant::now(),
            keep_awake: Default::default(),
            receipts: VecDeque::new(),
            refused_folder: HashMap::new(),
            title_gen: Vec::new(),
            helper_titles: HashMap::new(),
            delegations: Vec::new(),
            task_live: HashMap::new(),
            worker_owners: HashMap::new(),
            delegation_enabled,
            last_delegation_check: Instant::now(),
            voice: voice::VoiceSessions::default(),
            assistant: assistant::AssistantState::load(),
            #[cfg(test)]
            settings_pinned: false,
        };
        if delegation_enabled {
            server.reconcile_delegated_tasks();
        }
        server
    }

    /// Pick up settings or secrets changed in the local app (keys, providers, approvals,
    /// workspaces) since the last check. Returns `true` when anything was reloaded from disk.
    fn refresh_settings(&mut self) -> bool {
        #[cfg(test)]
        if self.settings_pinned {
            return false;
        }
        let mtime = settings_mtime();
        let smtime = secrets_mtime();
        if mtime != self.settings_mtime || smtime != self.secrets_mtime {
            self.settings = AppSettings::load();
            self.settings_mtime = mtime;
            self.secrets_mtime = smtime;
            return true;
        }
        false
    }

    /// Change the settings file without clobbering edits the app made since it was read.
    fn try_update_settings(
        &mut self,
        change: impl FnOnce(&mut AppSettings) -> bool,
    ) -> Result<bool, String> {
        #[cfg(test)]
        if self.settings_pinned {
            return Ok(change(&mut self.settings));
        }
        let mut settings = AppSettings::load();
        let changed = change(&mut settings);
        if changed {
            settings.save()?;
        }
        self.settings = settings;
        self.settings_mtime = settings_mtime();
        self.secrets_mtime = secrets_mtime();
        Ok(changed)
    }

    /// Change the settings file without clobbering edits the app made since it was read.
    fn update_settings(&mut self, change: impl FnOnce(&mut AppSettings) -> bool) {
        if let Err(e) = self.try_update_settings(change) {
            log::warn!("headless: could not save settings: {e}");
        }
    }

    /// Serve until an editor stops the server or, see [`Self::should_exit`], it is done.
    fn run(&mut self, rx: &mpsc::Receiver<Input>) {
        loop {
            match rx.recv_timeout(FLUSH_EVERY) {
                Ok(input) => {
                    if !self.handle(input) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.flush_if_due();
            self.check_disk_if_due();
            self.drain_title_gen();
            self.drain_assistant_context();
            self.poll_delegations_if_due();
            self.watch_unattended_assistant();
            self.run_schedules_if_due();
            let working = self.settings.keep_awake_while_working && self.working();
            self.keep_awake.set(working);
            if self.should_exit() {
                break;
            }
        }
        self.shutdown();
    }

    /// Notifications go to every editor: any of them may be showing the chat.
    fn notify(&self, method: &str, params: Value) {
        let line: Arc<str> = json!({"method": method, "params": params})
            .to_string()
            .into();
        // Event clients rebuild the streaming reply from the events themselves.
        let snapshot = method == "message";
        for (client, writer) in &self.clients {
            if snapshot && self.event_clients.contains(client) {
                continue;
            }
            let _ = writer.send(line.clone());
        }
    }

    fn reply(&self, to: ReplyTo, result: Result<Value, String>) {
        let Some(writer) = self.clients.get(&to.client) else {
            return;
        };
        let message = match result {
            Ok(result) => json!({"id": to.id, "result": result}),
            Err(error) => json!({"id": to.id, "error": error}),
        };
        let _ = writer.send(message.to_string().into());
    }

    /// A chat runs, has prompts waiting, or has subagents/workers still working after its turn.
    fn busy(&self) -> bool {
        self.chats.values().any(|chat| {
            chat.run.is_some() || !chat.queued.is_empty() || chat.session.delegated.working()
        }) || self
            .delegations
            .iter()
            .any(delegation::HeadlessDelegatedTask::busy)
            || self.assistant.tool_jobs_running()
    }

    /// A turn or a chat's background subagents are running and not stopped on an approval
    /// prompt (see `OxiApp::agent_is_working`).
    fn working(&self) -> bool {
        self.chats.values().any(|chat| {
            (chat.run.is_some() || chat.session.delegated.working())
                && chat.pending_approval.is_none()
        }) || self
            .delegations
            .iter()
            .any(delegation::HeadlessDelegatedTask::busy)
    }

    /// The stdio server stops with its editor; the daemon once it was idle for a while.
    fn should_exit(&mut self) -> bool {
        if !self.clients.is_empty() || self.busy() {
            self.idle_since = None;
            return false;
        }
        if !self.daemon {
            return self.had_client;
        }
        if KEEP_RUNNING.load(Ordering::Relaxed) || self.assistant.waiting() {
            return false;
        }
        self.idle_since.get_or_insert_with(Instant::now).elapsed() >= daemon::IDLE_EXIT
    }

    /// Returns `false` when an editor asked the server to exit.
    fn handle(&mut self, input: Input) -> bool {
        match input {
            Input::Connected { client, writer } => {
                self.clients.insert(client, writer);
                self.had_client = true;
                log::info!(
                    "headless: editor {client} connected ({} now)",
                    self.clients.len()
                );
            }
            Input::Disconnected { client } => {
                self.event_clients.remove(&client);
                self.remove_browser_client(client);
                self.voice.remove_client(client);
                if self.clients.remove(&client).is_some() {
                    log::info!(
                        "headless: editor {client} left ({} now)",
                        self.clients.len()
                    );
                }
            }
            Input::Request { client, request } => return self.handle_request(client, request),
            Input::Agent { chat, run, event } => self.apply_event(&chat, run, event),
            Input::AgentGone { chat, run } => self.agent_gone(&chat, run),
            Input::Reply { to, result } => self.reply(to, result),
            Input::Autonomous => self.attach_autonomous_turns(),
            Input::AgentOptions { chat, options } => {
                let id = chat_id_from_acp(&chat);
                self.notify("agent_options", json!({"chat": id, "options": options}));
            }
            Input::BrowserActivity { label } => self.broadcast_browser_activity(&label),
            Input::BrowserStateChanged => self.broadcast_browser_state(),
            Input::BrowserFrame { seq, jpeg } => self.broadcast_browser_frame(seq, &jpeg),
            Input::Exit => return false,
        }
        true
    }

    fn handle_request(&mut self, client: u64, request: Value) -> bool {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let to = ReplyTo {
            client,
            id: id.clone(),
        };
        let method = request["method"].as_str().unwrap_or_default().to_string();
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        // File calls of a remote app can take a while (a search of a large tree): on a worker,
        // so turns keep streaming meanwhile.
        if method.starts_with("fs.") {
            let tx = self.tx.clone();
            let _ = std::thread::Builder::new()
                .name("oxi-headless-fs".into())
                .spawn(move || {
                    let result = remote_app::fs_request(&method, &params);
                    if !id.is_null() {
                        let _ = tx.send(Input::Reply { to, result });
                    }
                });
            return true;
        }
        let result = match method.as_str() {
            "daemon.hello" => Ok(self.hello(&params)),
            "initialize" => Ok(self.initialize()),
            "chats.list" => self.list_chats(&params),
            "workspaces.list" => Ok(self.list_workspaces()),
            "workspaces.removal_check" => self.rpc_removal_check(&params),
            "workspaces.remove" => self.rpc_remove_workspace(&params),
            // Phones check their connection with it; switching networks leaves dead sockets.
            "ping" => Ok(Value::Null),
            "chat.open" => self.open_chat(&params),
            "chat.set_config" => self.set_config(&params),
            "chat.set_option" => match self.set_agent_option(&params, to) {
                // Answered from a worker thread once the agent took it.
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "computer_use.sync" => match self.computer_use_sync(&params, to) {
                // Answered from a worker thread: it may download.
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "chat.rename" => self.rename_chat(&params),
            "chat.delete" => self.delete_chat(&params),
            "prompt.send" => self.send_prompt(&params),
            "prompt.steer" => self.steer_prompt(&params),
            "prompt.unsteer" => self.unsteer_prompt(&params),
            "approval.respond" => self.respond_to_approval(&params),
            "cancel" => self.cancel(&params),
            "subagent.cancel" => match self.cancel_subagent(&params, to) {
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "assistant.get" => self.assistant_get(),
            "assistant.route_task" | "assistant.route_report" => {
                self.assistant_route(&method, &params)
            }
            "assistant.cron_disable"
            | "assistant.sync_configure"
            | "assistant.sync_export"
            | "assistant.sync_import" => self.assistant_sync(&method, &params),
            "assistant.compact" => self.assistant_compact_request(),
            "assistant.rotate" => self.assistant_rotate_request(),
            "memory.save" | "memory.delete" => self.memory_request(&method, &params),
            "schedule.create" | "schedule.update" | "schedule.delete" | "schedule.run" => {
                self.schedule_request(&method, &params)
            }
            "delegations.list" => Ok(self.list_delegations(&params)),
            "delegation.cancel" => self.rpc_cancel_delegation(&params),
            "delegation.merge" => self.rpc_merge_delegation(&params),
            "delegation.discard" => self.rpc_discard_delegation(&params),
            "delegation.dismiss" => self.rpc_dismiss_delegation(&params),
            "delegation.resume" => self.rpc_resume_delegation(&params),
            "models.list" => match self.list_models(&params, to) {
                // Answered from a worker thread once the agent is up.
                Ok(None) => return true,
                Ok(Some(result)) => Ok(result),
                Err(e) => Err(e),
            },
            "chat.image" => self.chat_image(&params),
            "chat.file" => {
                let tx = self.tx.clone();
                let _ = std::thread::Builder::new()
                    .name("oxi-headless-chat-file".into())
                    .spawn(move || {
                        let home = crate::app_dirs::home_dir();
                        let extra = crate::chat_files::default_oxi_artifact_roots();
                        let cfg = crate::app_dirs::config_dir();
                        let result = crate::chat_files::read_chat_file_chunk(
                            &params,
                            home.as_deref(),
                            &extra,
                            Some(&cfg),
                        );
                        if !id.is_null() {
                            let _ = tx.send(Input::Reply { to, result });
                        }
                    });
                return true;
            }
            "clipboard.image" => clipboard_image(),
            "voice.status" => {
                self.refresh_settings();
                Ok(voice::info(&self.settings))
            }
            "voice.start" => {
                self.refresh_settings();
                let Some(writer) = self.clients.get(&client).cloned() else {
                    return true;
                };
                self.voice.start(client, writer, &self.settings, &params)
            }
            "voice.chunk" => self.voice.chunk(client, &params),
            "voice.stop" => {
                let tx = self.tx.clone();
                match self.voice.stop(client, &params, move |result| {
                    let _ = tx.send(Input::Reply { to, result });
                }) {
                    Ok(()) => return true,
                    Err(e) => Err(e),
                }
            }
            "voice.cancel" => self.voice.cancel(client, &params),
            // Answered from worker threads.
            "git" => match self.git(&params, to) {
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "git.commit_message" => match self.commit_message(&params, to) {
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "quota.get" => match self.quota(&params, to) {
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "quota.list" => match self.quota_list(&params, to) {
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "quota.clear_cooldown" => self.quota_clear_cooldown(&params),
            // The editor is leaving; the daemon carries on for the others and the turns running.
            "shutdown" => {
                self.reply(to, Ok(Value::Null));
                self.remove_browser_client(client);
                self.voice.remove_client(client);
                self.clients.remove(&client);
                return true;
            }
            "browser.subscribe" => Ok(self.browser_subscribe(client, &params)),
            "browser.unsubscribe" => Ok(self.browser_unsubscribe(client)),
            "browser.state" => Ok(self.browser_state()),
            "browser.action" => match self.browser_action(params, to) {
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "client.features" => Ok(self.client_features(client, &params)),
            "server.info" => Ok(remote_app::server_info()),
            "chat.get" => self.get_chat(&params),
            "settings.get" => self.settings_get(),
            "settings.set" => self.settings_set(&params),
            "settings.set_secret" => self.settings_set_secret(&params),
            "providers.cli_status" => match self.providers_cli_status(to) {
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "server.service_status" => Ok(self.server_service_status()),
            "server.check_update" => match self.server_check_update(to) {
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "server.update" => match self.server_update(&params, to) {
                // Answered from a worker once the new build is in place.
                Ok(()) => return true,
                Err(e) => Err(e),
            },
            "server.restart" => match self.server_restart(&params) {
                // Exit once the answer is out: the login service, or the next connection,
                // starts the server again from the binary now installed.
                Ok(result) => {
                    self.reply(to, Ok(result));
                    return false;
                }
                Err(e) => Err(e),
            },
            "chat.save" => self.save_chat(&params),
            "daemon.stop" => {
                log::info!("headless: editor {client} stopped the server");
                self.reply(to, Ok(Value::Null));
                return false;
            }
            other => Err(format!("unknown method: {other}")),
        };
        if !id.is_null() {
            self.reply(ReplyTo { client, id }, result);
        }
        true
    }

    fn hello(&self, params: &Value) -> Value {
        json!({
            "protocol": PROTOCOL_VERSION,
            "version": env!("CARGO_PKG_VERSION"),
            "pid": std::process::id(),
            "daemon": self.daemon,
            // Only a newer build replaces the daemon, and only while no other editor uses it:
            // editors running different oxi builds would otherwise take turns restarting it.
            "stale": self.daemon
                && self.clients.len() <= 1
                && params.get("exe").is_some_and(|exe| daemon::newer_build(exe, &self.exe)),
            "busy": self.busy(),
            "clients": self.clients.len(),
            "chats_running": self.chats.values().filter(|c| c.run.is_some()).count(),
        })
    }

    fn initialize(&mut self) -> Value {
        self.refresh_settings();
        let oauth = crate::oauth::load_oauth_store();
        let providers: Vec<Value> = self
            .settings
            .configured_provider_kinds(&oauth)
            .into_iter()
            .map(|kind| {
                json!({
                    "id": kind.slug(),
                    "label": crate::app::composer::composer_provider_label(kind),
                    "description": kind.label(),
                    "acp": kind.is_acp(),
                    "model": self.settings.provider(kind).model_id,
                })
            })
            .collect();
        json!({
            "protocol": PROTOCOL_VERSION,
            "version": env!("CARGO_PKG_VERSION"),
            "providers": providers,
            // `prompt.send` takes `{"name", "file"}` attachments (any file, as base64).
            // `workspace_remove`: `workspaces.removal_check` and `workspaces.remove`.
            "features": [
                "file_attachments",
                "voice",
                "assistant",
                "workspace_remove",
                crate::chat_files::CHAT_FILES_FEATURE,
            ],
            "voice": voice::info(&self.settings),
        })
    }

    /// Folders to pick from on a phone: the app's sidebar workspaces and every folder with
    /// chats, most recently used first.
    fn list_workspaces(&mut self) -> Value {
        self.refresh_settings();
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let settings = &self.settings;
        let mut push = |path: &str, modified: Option<SystemTime>, chats: usize| {
            if path.contains("://") || !seen.insert(path.to_string()) || !Path::new(path).is_dir() {
                return;
            }
            // Removed from oxi by the user; its chats are only kept for when it comes back.
            if crate::workspace_removal::is_removed(settings, path) {
                return;
            }
            let name = match linked_worktree(path) {
                Some(info) => info.label_in_project(),
                None => Path::new(path)
                    .file_name()
                    .map_or_else(|| path.to_string(), |n| n.to_string_lossy().to_string()),
            };
            out.push(json!({
                "path": path,
                "name": name,
                "modified": modified.map(unix_secs),
                "chats": chats,
            }));
        };
        for (path, modified, chats) in session_store::workspaces_with_chats() {
            push(&path, Some(modified), chats);
        }
        for entry in &self.settings.workspaces {
            push(&entry.root_path, None, 0);
        }
        json!(out)
    }

    fn list_chats(&mut self, params: &Value) -> Result<Value, String> {
        let root = root_param(params)?;
        // Only a deliberate selection in the folder picker may undo removal. Background
        // refreshes (including a reconnect with a previously open chat) must stay read-only.
        if params["reopen_removed"] == true {
            self.refresh_settings();
            if crate::workspace_removal::is_removed(&self.settings, &root) {
                self.create_project(&json!({"path": root, "git_init": false}))?;
            }
        }
        let own_dir = session_store::workspace_session_dir(&root);
        let chats: Vec<Value> = session_store::load_workspace_sessions(&root)
            .into_iter()
            .filter_map(|session| {
                let id = session.session_file.clone()?;
                let live = self.chats.get(&id);
                let title = live.map_or(&session.title, |c| &c.session.title);
                let config = live
                    .and_then(|c| c.session.config.as_ref())
                    .or(session.config.as_ref());
                let acp_key = acp_session_key_for(&id, config);
                let bg_tools = crate::agent::acp::has_background_tools(&acp_key);
                let elsewhere = Path::new(&id).parent() != Some(own_dir.as_path());
                let gone = elsewhere
                    .then(|| session_store::removed_worktree_of(&id))
                    .flatten();
                Some(json!({
                    "id": id,
                    // The work tree it ran in no longer exists; until the user agrees to go on
                    // in this folder (`continue_in` of `prompt.send`), a message is refused.
                    "removed_worktree": gone.as_ref().map(|g| &g.worktree),
                    "continued": gone.as_ref().is_some_and(|g| g.continued),
                    "title": title,
                    "modified": unix_secs(live.map_or(session.modified, |c| c.session.modified)),
                    "provider": config.map(|c| c.provider.slug()),
                    "lead": config.and_then(|c| c.lead.as_deref()),
                    "running": live.is_some_and(|c| c.run.is_some()),
                    "background_tools": bg_tools,
                    "approval": live.is_some_and(|c| c.pending_approval.is_some()),
                }))
            })
            .collect();
        Ok(json!(chats))
    }

    /// The chat with this id, read from disk on first use and again when the app changed it.
    fn load_chat(&mut self, root: &str, id: &str) -> Result<&mut Chat, String> {
        if self.chats.contains_key(id) {
            self.reload_if_changed(id);
        }
        if !self.chats.contains_key(id) {
            let session =
                session_store::load_session(id).ok_or_else(|| format!("Chat not found: {id}"))?;
            let mut chat = Chat::new(root.to_string(), session);
            chat.disk_mtime = file_mtime(id);
            recover_interrupted(&mut chat, id);
            self.chats.insert(id.to_string(), chat);
        }
        let chat = self.chats.get_mut(id).expect("chat just inserted");
        // Loaded while its work tree still existed: it belongs to the project now.
        if chat.run.is_none() && chat.root != root && !Path::new(&chat.root).is_dir() {
            chat.root = root.to_string();
        }
        Ok(chat)
    }

    /// Read an idle chat again when another process (the app) wrote its file, and tell the
    /// editors; forget it when the file is gone.
    fn reload_if_changed(&mut self, id: &str) {
        let Some(chat) = self.chats.get(id) else {
            return;
        };
        if chat.run.is_some() || !chat.queued.is_empty() {
            return;
        }
        let root = chat.root.clone();
        match std::fs::metadata(id) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.chats.remove(id);
                self.acp.close(id);
                self.notify("chat_removed", json!({"chat": id, "root": root}));
                self.notify("chats_changed", json!({"root": root}));
            }
            Ok(meta) => {
                let mtime = meta.modified().ok();
                if mtime == chat.disk_mtime {
                    return;
                }
                let Some(session) = session_store::load_session(id) else {
                    return;
                };
                log::info!("headless: {id} changed on disk; reading it again");
                let chat = self.chats.get_mut(id).expect("chat checked above");
                chat.session = session;
                chat.disk_mtime = mtime;
                chat.status = None;
                chat.dirty = false;
                chat.pending_approval = None;
                self.notify("chat_reloaded", json!({"chat": id}));
                self.notify("chats_changed", json!({"root": root}));
            }
            Err(_) => {}
        }
    }

    fn check_disk_if_due(&mut self) {
        if self.clients.is_empty() || self.last_disk_check.elapsed() < DISK_CHECK_EVERY {
            return;
        }
        self.last_disk_check = Instant::now();
        if self.refresh_settings() {
            self.notify("settings_changed", Value::Null);
        }
        let ids: Vec<String> = self.chats.keys().cloned().collect();
        for id in ids {
            self.reload_if_changed(&id);
        }
    }

    fn open_chat(&mut self, params: &Value) -> Result<Value, String> {
        let root = chat_root_param(params)?;
        let id = str_param(params, "chat")?;
        self.load_chat(&root, &id)?;
        let config = self.ensure_config(&id);
        let chat = &self.chats[&id];
        Ok(json!({
            "id": id,
            "title": chat.session.title,
            "config": config_json(&config),
            "plan": chat.plan_mode,
            "evidence": chat.evidence_mode.enabled(),
            "running": chat.run.is_some(),
            "queued": chat.queued.len(),
            "approval": chat.pending_approval,
            "status": chat.status,
            "context": chat.session.agent_context.map(|(_, used, size)| json!({"used": used, "size": size})),
            "previous_chapter": chat.session.previous_chapter,
            "messages": chat.session.messages.iter().map(message_json).collect::<Vec<_>>(),
        }))
    }

    /// What a new chat in `root` starts with: the editor's last pick, else the workspace's ACP
    /// agent, else the app's selected provider. The assistant starts with the Router.
    fn default_config(&self, root: &str) -> SessionConfig {
        if crate::assistant::is_chats_dir(root)
            && let Some(config) = self
                .assistant
                .config
                .clone()
                .or_else(|| crate::assistant::default_config(&self.settings))
        {
            return config;
        }
        self.settings
            .acp_workspace_preferences
            .get(root)
            .filter(|preference| preference.config.provider.is_acp())
            .map(|preference| preference.config.clone())
            .or_else(|| self.last_config.clone())
            .unwrap_or_else(|| SessionConfig::from_provider(self.settings.active_config()))
    }

    fn ensure_config(&mut self, id: &str) -> SessionConfig {
        let chat = &self.chats[id];
        if let Some(config) = chat.session.config.clone() {
            return config;
        }
        let config = self.default_config(&chat.root.clone());
        self.chats.get_mut(id).expect("chat exists").session.config = Some(config.clone());
        config
    }

    /// `config` with the provider/model/effort fields present in `params` applied.
    fn apply_config_params(
        &self,
        root: &str,
        mut config: SessionConfig,
        params: &Value,
    ) -> Result<SessionConfig, String> {
        if let Some(slug) = params["provider"].as_str() {
            let provider = provider_from_slug(slug)?;
            if provider != config.provider {
                config = self
                    .settings
                    .acp_workspace_preferences
                    .get(root)
                    .filter(|p| provider.is_acp() && p.config.provider == provider)
                    .map(|p| p.config.clone())
                    .unwrap_or_else(|| {
                        SessionConfig::from_provider(self.settings.provider(provider))
                    });
            }
        }
        if let Some(model) = params["model"].as_str() {
            config.model_id = model.trim().to_string();
        }
        if let Some(effort) = params["effort"].as_str() {
            config.effort = effort.trim().to_string();
        }
        Ok(config)
    }

    /// The pick for the next new chat; the assistant's is its own.
    fn remember_config(&mut self, root: &str, config: &SessionConfig) {
        if crate::assistant::is_chats_dir(root) {
            self.assistant.config = Some(config.clone());
        } else {
            self.last_config = Some(config.clone());
        }
    }

    fn set_config(&mut self, params: &Value) -> Result<Value, String> {
        self.set_config_scoped(params, true)
    }

    fn set_config_scoped(&mut self, params: &Value, remember: bool) -> Result<Value, String> {
        let root = chat_root_param(params)?;
        let Some(id) = params["chat"].as_str().map(str::to_string) else {
            // A chat not sent yet: remember the pick for when it is.
            let base = self.default_config(&root);
            let config = self.apply_config_params(&root, base, params)?;
            self.remember_config(&root, &config);
            return Ok(config_json(&config));
        };
        self.load_chat(&root, &id)?;
        let base = self.ensure_config(&id);
        let mut config = self.apply_config_params(&root, base.clone(), params)?;
        config.keep_worker_role(Some(&base));
        if remember {
            self.remember_config(&root, &config);
        }
        let chat = self.chats.get_mut(&id).expect("chat loaded");
        if config != base {
            chat.session.config = Some(config.clone());
            chat.session.wire_cache = None;
            if chat.run.is_none() {
                chat.save()?;
            }
            self.notify(
                "config",
                json!({"chat": id, "config": config_json(&config), "session_config": config}),
            );
        }
        Ok(config_json(&config))
    }

    /// Set one of the agent's options (permission mode, fast mode…) as the composer does for a
    /// local chat: on the running agent, else kept for its launch.
    fn set_agent_option(&mut self, params: &Value, to: ReplyTo) -> Result<(), String> {
        let root = chat_root_param(params)?;
        let id = str_param(params, "chat")?;
        let config_id = str_param(params, "configId")?;
        self.load_chat(&root, &id)?;
        let acp_key = acp_session_key_for(&id, self.chats[&id].session.config.as_ref());
        let command_line = self.agent_command(&id);
        let tx = self.tx.clone();
        self.apply_agent_option(
            &acp_key,
            &command_line,
            config_id,
            params["value"].clone(),
            move |result| {
                let _ = tx.send(Input::Reply {
                    to,
                    result: result.map(|()| Value::Null),
                });
            },
        );
        Ok(())
    }

    /// The command the chat's agent runs under, which keys its options.
    fn agent_command(&mut self, id: &str) -> String {
        let config = self.ensure_config(id);
        let mut settings = self.settings.clone();
        config.apply_to_settings(&mut settings);
        crate::orchestrator::apply_lead(&mut settings);
        settings.active_config().effective_acp_command()
    }

    fn apply_agent_option(
        &self,
        id: &str,
        command_line: &str,
        config_id: String,
        value: Value,
        done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        config_options::set_local(id, command_line, &config_id, &value);
        if config_options::is_permission_mode_option(id, command_line, &config_id) {
            config_options::remember_preferred(command_line, &config_id, &value);
        }
        let request = crate::agent::acp::AcpSetOption {
            session_key: id.to_owned(),
            command_line: command_line.to_owned(),
            config_id,
            value,
            model: None,
            effort: None,
        };
        let acp = self.acp.clone();
        std::thread::spawn(move || {
            done(crate::runtime::runtime().and_then(|rt| rt.block_on(acp.set_option(request))));
        });
    }

    fn rename_chat(&mut self, params: &Value) -> Result<Value, String> {
        let root = chat_root_param(params)?;
        let id = str_param(params, "chat")?;
        let title = str_param(params, "title")?.trim().to_string();
        if title.is_empty() {
            return Err("The title is empty".into());
        }
        let chat = self.load_chat(&root, &id)?;
        chat.session.title = title.clone();
        if chat.run.is_none() {
            chat.save()?;
        }
        self.notify("title", json!({"chat": id, "title": title}));
        self.notify("chats_changed", json!({"root": root}));
        Ok(Value::Null)
    }

    fn delete_chat(&mut self, params: &Value) -> Result<Value, String> {
        let root = chat_root_param(params)?;
        let id = str_param(params, "chat")?;
        let acp_key = self
            .chats
            .get(&id)
            .map(|c| acp_session_key_for(&id, c.session.config.as_ref()))
            .unwrap_or_else(|| id.clone());
        if let Some(chat) = self.chats.remove(&id)
            && let Some(run) = &chat.run
        {
            run.cancel.store(true, Ordering::SeqCst);
        }
        self.acp.close(&acp_key);
        self.acp.close(&id);
        self.cleanup_deleted_lead(&acp_key);
        crate::app::sessions::delete_session_file_from_disk(Path::new(&id))?;
        self.notify("chat_removed", json!({"chat": id, "root": root}));
        self.notify("chats_changed", json!({"root": root}));
        Ok(Value::Null)
    }

    fn send_prompt(&mut self, params: &Value) -> Result<Value, String> {
        self.refresh_settings();
        let root = chat_root_param(params)?;
        // Before anything is saved into that folder.
        if let Some(id) = params["chat"].as_str() {
            self.agree_on_folder(id, &root, params)?;
        }
        let mut attachments = Vec::new();
        for item in params["attachments"].as_array().into_iter().flatten() {
            if item.get("file").is_some() {
                attachments.push(file_attachment(&root, item)?);
            } else if let Some(attachment) = attachment_param(item) {
                attachments.push(attachment);
            }
        }
        let prompt = Prompt {
            text: params["text"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string(),
            attachments,
            plan: params["plan"].as_bool(),
            evidence: params["evidence"].as_bool(),
            request: params["requestId"]
                .as_str()
                .filter(|r| !r.is_empty())
                .map(str::to_owned),
            agent_options: params["agent_options"]
                .as_array()
                .map(|picks| {
                    picks
                        .iter()
                        .filter_map(|p| Some((p["id"].as_str()?.to_owned(), p["value"].clone())))
                        .collect()
                })
                .unwrap_or_default(),
            origin: Origin::User,
        };
        if prompt.text.is_empty() && prompt.attachments.is_empty() {
            return Err("Nothing to send".into());
        }
        // A retransmission of a prompt already accepted (the reply was lost with the
        // connection): report that chat instead of running the prompt a second time.
        if let Some(request) = prompt.request.as_deref()
            && let Some(chat) = self.received(request, params["chat"].as_str())
        {
            let state = self.chats.get(&chat);
            return Ok(json!({
                "chat": chat,
                "duplicate": true,
                "running": state.is_some_and(|c| c.run.is_some()),
                "queued": state.map_or(0, |c| c.queued.len()),
            }));
        }
        let chat = match params["chat"].as_str() {
            Some(id) => {
                self.load_chat(&root, id)?;
                let chat = self.chats.get_mut(id).expect("chat loaded");
                if crate::assistant::is_chats_dir(&root)
                    && !self.assistant.hub_hosts_empty()
                    && params["history_hash"].as_str().is_some_and(|hash| {
                        hash != crate::remote::protocol::messages_hash(&chat.session.messages)
                    })
                {
                    // Never automatically replay a stale client transcript over a synced one.
                    self.notify("chat_reloaded", json!({"chat":id}));
                    return Err(
                        "Assistant history changed. Reloading before sending. Please retry.".into(),
                    );
                }
                remote_app::check_app_history(chat, params)?;
                if chat.run.is_some() {
                    let request = prompt.request.clone();
                    chat.queued.push_back(prompt);
                    let queued = chat.queued.len();
                    if let Some(request) = request {
                        self.remember_request(request, id.to_string());
                    }
                    self.notify(
                        "turn",
                        json!({"chat": id, "running": true, "queued": queued}),
                    );
                    return Ok(json!({"chat": id, "queued": queued}));
                }
                self.chats.remove(id).expect("chat loaded")
            }
            None => {
                let base = self.default_config(&root);
                let config = self.apply_config_params(&root, base, params)?;
                Chat::new(root.clone(), empty_session(String::new(), config))
            }
        };
        let mut chat = chat;
        self.apply_app_prompt_params(&mut chat, params)?;
        let request = prompt.request.clone();
        let id = self.start_turn(chat, prompt)?;
        if let Some(request) = request {
            self.remember_request(request, id.clone());
        }
        let session = &self.chats[&id].session;
        let title = session.title.clone();
        // The prompt as stored here, with its @mentions expanded, for the app's copy.
        let user = session.messages.len().checked_sub(2);
        let stored =
            user.map(|i| crate::remote::protocol::messages_to_json(&session.messages[i..i + 1]));
        self.notify("chats_changed", json!({"root": root}));
        Ok(json!({"chat": id, "title": title, "queued": 0, "user_index": user, "user": stored}))
    }

    /// Chat `id` ran in a work tree that is gone, so a message would now run in the project's own
    /// folder: only once the user agreed to that. The app asks and says so (`continue_in`). Other
    /// clients show the refusal, which names the folder, and the same message sent again is the
    /// answer; one the client only retransmitted has the same `requestId`.
    fn agree_on_folder(&mut self, id: &str, root: &str, params: &Value) -> Result<(), String> {
        let Some(gone) = session_store::removed_worktree_of(id).filter(|gone| !gone.continued)
        else {
            self.refused_folder.remove(id);
            return Ok(());
        };
        let asked = (
            params["text"].as_str().unwrap_or_default().to_string(),
            params["requestId"].as_str().map(str::to_string),
        );
        let folder = |path: &str| Path::new(path).canonicalize().unwrap_or(path.into());
        let agreed = params["continue_in"]
            .as_str()
            .is_some_and(|path| folder(path) == folder(root))
            || self.refused_folder.get(id).is_some_and(|(text, request)| {
                *text == asked.0 && (request.is_none() || *request != asked.1)
            });
        if !agreed {
            self.refused_folder.insert(id.to_string(), asked);
            return Err(folder_gone_message(&gone));
        }
        session_store::continue_in_project(id)?;
        self.refused_folder.remove(id);
        Ok(())
    }

    /// The work tree at `path` was removed: its agents stop, and its chats are listed under its
    /// project from now on.
    fn worktree_removed(&mut self, path: &str) {
        self.close_worktree_sessions(path);
        self.notify("worktree_removed", json!({"path": path}));
        if let Some(project) = session_store::project_of_removed(Path::new(path)) {
            self.notify("chats_changed", json!({"root": project}));
        }
    }

    fn remember_request(&mut self, request: String, chat: String) {
        if self.receipts.len() == MAX_RECEIPTS {
            self.receipts.pop_front();
        }
        self.receipts.push_back((request, chat));
    }

    /// The chat request `request` already went to: remembered here, or (after a restart) in
    /// the journal of `chat`.
    fn received(&self, request: &str, chat: Option<&str>) -> Option<String> {
        if let Some((_, chat)) = self.receipts.iter().find(|(r, _)| r == request) {
            return Some(chat.clone());
        }
        let chat = chat?;
        let queued = self.chats.get(chat).is_some_and(|c| {
            c.queued
                .iter()
                .any(|p| p.request.as_deref() == Some(request))
        });
        (queued || session_store::run_journal::has_receipt(chat, request)).then(|| chat.to_string())
    }

    fn worker_channel(&self, chat: &str, run: u64) -> Sender<AgentEvent> {
        let (worker_tx, worker_rx) = mpsc::channel::<AgentEvent>();
        let tx = self.tx.clone();
        let chat = chat.to_string();
        std::thread::Builder::new()
            .name("oxi-headless-events".into())
            .spawn(move || {
                for event in worker_rx {
                    let input = Input::Agent {
                        chat: chat.clone(),
                        run,
                        event,
                    };
                    if tx.send(input).is_err() {
                        return;
                    }
                }
                let _ = tx.send(Input::AgentGone { chat, run });
            })
            .expect("spawn agent event relay");
        worker_tx
    }

    /// Append the prompt and an empty reply, save, and start the agent. Takes the chat out of
    /// the map and puts it back under its session file path, which a new chat only gets here.
    fn start_turn(&mut self, mut chat: Chat, prompt: Prompt) -> Result<String, String> {
        let gone = chat.id().and_then(session_store::removed_worktree_of);
        if let Some(gone) = gone.as_ref().filter(|gone| !gone.continued) {
            let id = chat.id().expect("a saved chat").to_string();
            self.chats.insert(id, chat);
            return Err(folder_gone_message(gone));
        }
        let config = match chat.session.config.clone() {
            Some(config) => config,
            None => {
                let config = self.default_config(&chat.root);
                chat.session.config = Some(config.clone());
                config
            }
        };
        if config.lead.is_some()
            && let Some(existing_id) = chat.id().map(str::to_string)
        {
            let root = chat.root.clone();
            if let Err(e) = self.admit_worker_turn(&existing_id, &root, &config) {
                self.chats.insert(existing_id, chat);
                return Err(e);
            }
        }
        if chat.session.messages.is_empty() && chat.session.session_file.is_none() {
            let image = prompt
                .attachments
                .iter()
                .any(|a| matches!(a, UserAttachment::Image { .. }));
            chat.session.title = if !prompt.text.is_empty() {
                make_session_title(&prompt.text)
            } else if image {
                "Image".to_string()
            } else {
                "Pasted text".to_string()
            };
        }
        if let Some(plan) = prompt.plan {
            chat.plan_mode = plan;
        }
        chat.plan_mode |=
            config.lead.is_some() && config.worker_access == crate::orchestrator::Access::ReadOnly;
        if let Some(evidence) = prompt.evidence {
            chat.evidence_mode.set(evidence);
        }
        let cwd = PathBuf::from(chat.root.trim());
        let mut expanded = if crate::orchestrator::is_worker_report(&prompt.text) {
            prompt.text.clone()
        } else {
            crate::app::mentions::expand_at_mentions(&prompt.text, &cwd)
        };
        let lead_chat = config.provider == LlmProviderKind::Orchestrator;
        if lead_chat && !self.delegation_enabled {
            expanded = format!("{}\n\n{expanded}", crate::orchestrator::SOLO_NOTICE);
        }
        if let Some(gone) = &gone {
            expanded = gone.tell_agent(expanded, &chat.session.messages);
        }
        let wire_candidate = chat.session.wire_cache.take();
        let mut settings = self.settings.clone();
        config.apply_to_settings(&mut settings);
        chat.stopped = false;
        chat.last_event = Instant::now();
        chat.unattended = matches!(
            prompt.origin,
            Origin::Task {
                unattended: true,
                ..
            }
        );
        if chat.unattended {
            crate::assistant::configure_task(&mut settings);
        }
        let assistant_chat = Self::is_assistant_chat(&chat.root, &config);
        if lead_chat && self.delegation_enabled {
            crate::orchestrator::apply_lead(&mut settings);
        }
        let effective = if lead_chat && self.delegation_enabled {
            settings.active_config().clone()
        } else {
            config.effective_config(&self.settings)
        };
        let direct = (config.provider != LlmProviderKind::Router).then(|| {
            Box::new(RouteNote::direct(
                effective.provider,
                &effective.model_id,
                &effective.effort,
            ))
        });
        let usage_target = direct
            .as_ref()
            .map(|note| (note.provider, note.model.clone()));
        chat.session
            .messages
            .push(ChatMessage::user(&expanded, &prompt.attachments));
        chat.session
            .messages
            .push(ChatMessage::streaming_assistant(direct));
        chat.status = None;
        if let Err(e) = chat.save() {
            // Without a session file there is no chat id; report the failure to the caller.
            if chat.session.session_file.is_none() {
                return Err(format!("Save session: {e}"));
            }
            log::warn!("headless: save session: {e}");
        }
        let id = chat.id().expect("saved chat has a file").to_string();
        if !config.provider.is_pseudo() && config.lead.is_none() {
            let file = chat.session.session_file.as_deref().unwrap_or(&id);
            crate::router::habits::record(config.provider, &config.model_id, file, &prompt.text);
        }
        chat.journal = session_store::run_journal::TurnJournal::start(
            &id,
            &prompt.text,
            prompt.request.as_deref(),
        );

        let acp_session_key = acp_session_key_for(&id, chat.session.config.as_ref());
        if lead_chat && self.delegation_enabled {
            self.write_orchestrator_team(&id, &acp_session_key, &chat.root);
        }
        if assistant_chat {
            let dir = crate::delegation::dir_for(&acp_session_key);
            if let Err(e) = crate::assistant::write_note(&dir, &self.assistant_note()) {
                log::warn!("assistant: {}: {e}", dir.display());
            }
        }
        let command_line = effective.effective_acp_command();
        let acp_options: Vec<crate::agent::acp::AcpSetOption> = prompt
            .agent_options
            .into_iter()
            .map(|(config_id, value)| {
                config_options::set_local(&acp_session_key, &command_line, &config_id, &value);
                if config_options::is_permission_mode_option(
                    &acp_session_key,
                    &command_line,
                    &config_id,
                ) {
                    config_options::remember_preferred(&command_line, &config_id, &value);
                }
                crate::agent::acp::AcpSetOption {
                    session_key: acp_session_key.clone(),
                    command_line: command_line.clone(),
                    config_id,
                    value,
                    model: None,
                    effort: None,
                }
            })
            .collect();
        let run_id = self.next_run;
        self.next_run += 1;
        let (approval_tx, approval_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let steer = crate::agent::steer::SteerInbox::default();
        let steer_available = !effective.is_acp() && config.provider != LlmProviderKind::Router;
        let undo_journal = Arc::new(std::sync::Mutex::new(
            crate::agent::tools::TurnUndoJournal::default(),
        ));
        let len = chat.session.messages.len();
        if let Origin::Task { id, .. } = &prompt.origin {
            chat.task_turn = Some(TaskTurn {
                task: id.clone(),
                prompt: len - 2,
                ended: None,
            });
        }
        let request = AgentRunRequest {
            settings,
            tunnels: self.tunnels.clone(),
            acp: self.acp.clone(),
            mcp: self.mcp.clone(),
            acp_session_key,
            cwd,
            chat_for_history: chat.session.messages[..len - 1].to_vec(),
            approval_rx,
            cancel: cancel.clone(),
            wire_candidate,
            chars_per_token: chat
                .session
                .chars_per_token
                .unwrap_or(crate::agent::DEFAULT_CHARS_PER_TOKEN),
            plan_mode: chat.plan_mode,
            evidence_mode: chat.evidence_mode.clone(),
            undo_journal,
            steer: steer.clone(),
        };
        let worker_tx = self.worker_channel(&id, run_id);
        let _join = if acp_options.is_empty() {
            crate::agent::spawn_agent_run(&self.executor, request, worker_tx)
        } else {
            let acp = self.acp.clone();
            let executor = self.executor.clone();
            match crate::runtime::runtime() {
                Ok(rt) => rt.spawn(async move {
                    for opt in acp_options {
                        if request.cancel.load(Ordering::SeqCst) {
                            break;
                        }
                        if let Err(e) = acp.set_option(opt).await {
                            log::warn!("headless: could not set an agent option: {e}");
                        }
                    }
                    drop(crate::agent::spawn_agent_run(&executor, request, worker_tx));
                }),
                Err(e) => {
                    log::warn!("headless: runtime unavailable for agent options: {e}");
                    crate::agent::spawn_agent_run(&self.executor, request, worker_tx)
                }
            }
        };
        chat.run = Some(Run {
            id: run_id,
            approval_tx,
            cancel,
            usage_target,
            steer,
            steer_available,
        });
        chat.pending_approval = None;
        self.chats.insert(id.clone(), chat);
        self.send_message_snapshot(&id, len - 2);
        self.send_message_snapshot(&id, len - 1);
        self.send_turn_state(&id, None);
        Ok(id)
    }

    /// Name chats with the titles their ACP agents generated, while a chat still has the
    /// automatic first-prompt title or a helper-generated title. A chat that is answering gets it
    /// after the turn.
    fn apply_agent_titles(&mut self) {
        for (acp_key, title) in crate::agent::acp::take_agent_titles() {
            let id = chat_id_from_acp(&acp_key).to_string();
            let Some(chat) = self.chats.get_mut(&id) else {
                continue;
            };
            if !self.settings.auto_title_chats {
                continue;
            }
            if chat.run.is_some() {
                crate::agent::acp::defer_title(&acp_key, title);
                continue;
            }
            let Some(first) = chat
                .session
                .messages
                .iter()
                .find(|m| m.role == MsgRole::User && !m.is_summary && !m.is_system_report())
            else {
                continue;
            };
            let prompt = crate::app::mentions::strip_mention_context(&first.text);
            let auto_title = make_session_title(prompt);
            let Some(title) = crate::app::title_gen::clean_title(&title) else {
                continue;
            };
            let current = match self.helper_titles.get(&id) {
                Some(helper) if *helper == chat.session.title => helper.clone(),
                _ => auto_title,
            };
            if chat.session.title != current || chat.session.title == title {
                continue;
            }
            chat.session.title = title.clone();
            if let Err(e) = chat.save() {
                log::warn!("saving the agent's chat title: {e}");
                continue;
            }
            self.helper_titles.remove(&id);
            let root = chat.root.clone();
            self.notify("title", json!({"chat": id, "title": title}));
            self.notify("chats_changed", json!({"root": root}));
        }
    }

    /// Start a helper-model title completion when `id` just finished its first turn and still
    /// carries the automatic first-prompt title.
    fn maybe_start_title_gen(&mut self, id: &str) {
        if !self.settings.auto_title_chats {
            return;
        }
        let config = self.settings.commit_msg_config();
        if config.is_acp() && !crate::agent::cli_complete::supports(config.provider) {
            return;
        }
        let Some(chat) = self.chats.get(id) else {
            return;
        };
        let mut users = chat
            .session
            .messages
            .iter()
            .filter(|m| m.role == MsgRole::User && !m.is_summary && !m.is_system_report());
        let (Some(first), None) = (users.next(), users.next()) else {
            return;
        };
        let prompt = crate::app::mentions::strip_mention_context(&first.text);
        let auto_title = make_session_title(prompt);
        if chat.session.title != auto_title || prompt.trim().is_empty() {
            return;
        }
        if auto_title.split_whitespace().count() <= 5 && auto_title.chars().count() <= 40 {
            return;
        }
        let acp_key = acp_session_key_for(id, chat.session.config.as_ref());
        if crate::agent::acp::has_agent_title(&acp_key) {
            return;
        }
        let root = chat.root.clone();
        if self
            .title_gen
            .iter()
            .any(|(r, f, _, _)| r == &root && f == id)
        {
            return;
        }
        let excerpt: String = prompt
            .chars()
            .take(crate::app::title_gen::TITLE_PROMPT_CHARS)
            .collect();
        let (rx, _handle) = crate::agent::spawn_completion(
            &self.settings,
            crate::agent::CompleteRequest {
                config,
                system_prompt: crate::app::title_gen::TITLE_SYSTEM_PROMPT.to_string(),
                user_prompt: format!("Title this request:\n\n{excerpt}"),
                max_chars: Some(120),
                effort_override: Some("low".to_string()),
            },
        );
        self.title_gen.push((root, id.to_string(), auto_title, rx));
    }

    fn drain_title_gen(&mut self) {
        if self.title_gen.is_empty() {
            return;
        }
        let mut finished = Vec::new();
        for (index, (_, _, _, rx)) in self.title_gen.iter().enumerate() {
            loop {
                match rx.try_recv() {
                    Ok(
                        crate::agent::CompleteEvent::Delta(_) | crate::agent::CompleteEvent::Reset,
                    ) => {}
                    Ok(crate::agent::CompleteEvent::Done(result)) => {
                        finished.push((index, result.ok()));
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        finished.push((index, None));
                        break;
                    }
                }
            }
        }
        for (index, result) in finished.into_iter().rev() {
            let (root, id, expected, _) = self.title_gen.remove(index);
            let Some(title) = result
                .as_deref()
                .and_then(crate::app::title_gen::clean_title)
            else {
                continue;
            };
            let Some(chat) = self.chats.get_mut(&id) else {
                continue;
            };
            if chat.run.is_some() || chat.session.title != expected {
                continue;
            }
            chat.session.title = title.clone();
            if let Err(e) = chat.save() {
                log::warn!("headless: saving generated chat title: {e}");
                continue;
            }
            self.helper_titles.insert(id.clone(), title.clone());
            self.notify("title", json!({"chat": id, "title": title}));
            self.notify("chats_changed", json!({"root": root}));
        }
    }

    /// Show the turns ACP agents started on their own, as soon as each chat is free.
    fn attach_autonomous_turns(&mut self) {
        self.apply_agent_titles();
        for (acp_key, root, params) in crate::agent::acp::take_delegated() {
            let id = chat_id_from_acp(&acp_key).to_string();
            self.forward_event(
                &id,
                &AgentEvent::Delegated {
                    root: root.clone(),
                    params: params.clone(),
                },
            );
            if let Some(chat) = self.chats.get_mut(&id)
                && chat.session.delegated.apply(&root, &params)
            {
                chat.session.delegated.mark_unsaved();
                chat.last_event = Instant::now();
            }
        }
        for acp_key in crate::agent::acp::pending_autonomous() {
            let id = chat_id_from_acp(&acp_key).to_string();
            // Agents of chats this process never ran belong to another oxi process.
            let Some(chat) = self.chats.get_mut(&id) else {
                crate::agent::acp::claim_autonomous(&acp_key);
                continue;
            };
            if chat.run.is_some() {
                continue;
            }
            crate::agent::acp::claim_autonomous(&acp_key);
            let route = chat
                .session
                .messages
                .iter()
                .rev()
                .find_map(|m| m.route.clone())
                .filter(|r| r.provider.is_acp());
            let usage_target = route.as_ref().map(|r| (r.provider, r.model.clone()));
            chat.session
                .messages
                .push(ChatMessage::streaming_assistant(route));
            chat.status = None;
            let mut settings = self.settings.clone();
            if let Some(config) = &chat.session.config {
                config.apply_to_settings(&mut settings);
            }
            crate::orchestrator::apply_lead(&mut settings);
            if chat.unattended {
                crate::assistant::configure_task(&mut settings);
            }
            chat.last_event = Instant::now();
            let run_id = self.next_run;
            self.next_run += 1;
            let (approval_tx, approval_rx) = mpsc::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            let run = crate::agent::AcpAttachRun {
                settings,
                acp: self.acp.clone(),
                acp_session_key: acp_key.clone(),
                cwd: PathBuf::from(chat.root.trim()),
                approval_rx,
                cancel: cancel.clone(),
                plan_mode: chat.plan_mode,
                undo_journal: Arc::new(std::sync::Mutex::new(
                    crate::agent::tools::TurnUndoJournal::default(),
                )),
            };
            chat.run = Some(Run {
                id: run_id,
                approval_tx,
                cancel,
                usage_target,
                steer: Default::default(),
                steer_available: false,
            });
            chat.pending_approval = None;
            let index = chat.session.messages.len() - 1;
            let worker_tx = self.worker_channel(&id, run_id);
            let _join = crate::agent::spawn_acp_attach(&self.executor, run, worker_tx);
            self.send_message_snapshot(&id, index);
            self.send_turn_state(&id, None);
        }
        self.reconcile_stopped_background_tools();
    }

    fn reconcile_stopped_background_tools(&mut self) {
        let pending_auto = crate::agent::acp::pending_autonomous();
        let mut reloaded = Vec::new();
        for (id, chat) in &mut self.chats {
            if chat.run.is_some() {
                continue;
            }
            let has_unfinished =
                chat.session.messages.iter().any(|m| {
                    m.role == MsgRole::Assistant && !m.streaming && m.blocks.iter().any(|b| {
                        matches!(
                            b,
                            AssistantBlock::Tool {
                                metadata: Some(meta),
                                ..
                            } if matches!(meta.status, ToolStatus::Pending | ToolStatus::InProgress)
                        )
                    })
                });
            if !has_unfinished {
                continue;
            }
            let acp_key = acp_session_key_for(id, chat.session.config.as_ref());
            if pending_auto.contains(&acp_key) {
                continue;
            }
            let active_bg: std::collections::HashSet<String> =
                crate::agent::acp::background_tools(&acp_key)
                    .into_iter()
                    .map(|t| t.tool_call_id)
                    .collect();
            let mut changed = false;
            for m in &mut chat.session.messages {
                if m.role != MsgRole::Assistant || m.streaming {
                    continue;
                }
                for block in &mut m.blocks {
                    if let AssistantBlock::Tool {
                        tool_call_id,
                        metadata: Some(meta),
                        ..
                    } = block
                        && !active_bg.contains(tool_call_id)
                        && matches!(meta.status, ToolStatus::Pending | ToolStatus::InProgress)
                    {
                        meta.interrupt_if_unfinished();
                        changed = true;
                    }
                }
            }
            if changed {
                let _ = chat.save();
                reloaded.push((id.clone(), chat.root.clone()));
            }
        }
        for (id, root) in reloaded {
            self.notify("chat_reloaded", json!({"chat": id}));
            self.notify("chats_changed", json!({"root": root}));
        }
    }

    fn apply_event(&mut self, id: &str, run_id: u64, event: AgentEvent) {
        let Some(chat) = self.chats.get_mut(id) else {
            return;
        };
        if chat.run.as_ref().is_none_or(|run| run.id != run_id) {
            return;
        }
        chat.last_event = Instant::now();
        if !matches!(event, AgentEvent::StreamRetry { .. }) && chat.status.take().is_some() {
            self.notify("status", json!({"chat": id, "text": null}));
        }
        let Some(chat) = self.chats.get_mut(id) else {
            return;
        };
        chat.terminals.retain(|t| t.is_alive());
        self.forward_event(id, &event);
        let Some(chat) = self.chats.get_mut(id) else {
            return;
        };
        match event {
            AgentEvent::Delegated { root, params } => {
                chat.session.delegated.apply(&root, &params);
                chat.dirty = true;
            }
            AgentEvent::AgentStart
            | AgentEvent::AssistantMessageDone
            | AgentEvent::SteerReturned => {}
            AgentEvent::SteerAvailable => {
                if let Some(run) = chat.run.as_mut() {
                    run.steer_available = true;
                }
            }
            AgentEvent::Steered(text) => {
                // The rest of the turn answers the message sent into it.
                let route = chat.last_assistant_mut().and_then(|m| {
                    m.finish_streaming();
                    m.route.clone()
                });
                chat.session.messages.push(ChatMessage::user(&text, &[]));
                chat.session
                    .messages
                    .push(ChatMessage::streaming_assistant(route));
                chat.dirty = true;
            }
            AgentEvent::AcpTerminal(pending) => {
                if let Some(terminal) = pending.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    chat.terminals.push(terminal);
                }
            }
            AgentEvent::TextStart => {
                if let Some(m) = chat.last_assistant_mut() {
                    m.begin_text_block();
                }
            }
            AgentEvent::TextDelta(delta) => {
                if let Some(m) = chat.last_assistant_mut() {
                    m.append_answer(&delta);
                }
            }
            AgentEvent::ThinkingDelta(delta) => {
                if let Some(m) = chat.last_assistant_mut() {
                    m.append_thinking(&delta);
                }
            }
            AgentEvent::ToolUpdate(update) => {
                if let Some(journal) = chat.journal.as_mut() {
                    use crate::model::ToolStatus;
                    match update.metadata.status {
                        ToolStatus::Completed | ToolStatus::Failed => journal.tool_done(
                            &update.tool_call_id,
                            update.metadata.status == ToolStatus::Failed,
                        ),
                        _ => journal.tool(
                            &update.tool_call_id,
                            &update.name,
                            &update
                                .args
                                .as_ref()
                                .map(|a| a.to_string())
                                .unwrap_or_default(),
                            session_store::run_journal::Effect::of(
                                &update.name,
                                Some(update.metadata.kind.as_str()),
                            ),
                        ),
                    }
                }
                if let Some(m) = chat.last_assistant_mut() {
                    crate::model::apply_tool_update(&mut m.blocks, *update);
                }
            }
            AgentEvent::ToolStart {
                name,
                tool_call_id,
                args,
            } => {
                if let Some(journal) = chat.journal.as_mut()
                    && !tool_call_id.is_empty()
                {
                    journal.tool(
                        &tool_call_id,
                        &name,
                        &args.as_ref().map(|a| a.to_string()).unwrap_or_default(),
                        session_store::run_journal::Effect::of(&name, None),
                    );
                }
                if let Some(m) = chat.last_assistant_mut() {
                    m.start_tool(&name, non_empty(&tool_call_id), args.as_ref());
                }
            }
            AgentEvent::ToolOutput {
                tool_call_id,
                text,
                truncated,
            } => {
                if let Some(m) = chat.last_assistant_mut() {
                    crate::model::set_tool_output_on_blocks(
                        &mut m.blocks,
                        non_empty(&tool_call_id),
                        &text,
                        truncated,
                    );
                }
            }
            AgentEvent::ToolEnd {
                tool_call_id,
                is_error,
                full_output_path,
                diff,
            } => {
                if let Some(journal) = chat.journal.as_mut()
                    && !tool_call_id.is_empty()
                {
                    journal.tool_done(&tool_call_id, is_error == Some(true));
                }
                if let Some(m) = chat.last_assistant_mut() {
                    m.finish_tool(non_empty(&tool_call_id), is_error, full_output_path, diff);
                }
            }
            AgentEvent::ApprovalResolved => {
                chat.pending_approval = None;
                self.notify("approval", json!({"chat":id,"approval":null}));
            }
            AgentEvent::ApprovalRequest { name, args } => {
                let summary = crate::agent::approval_summary(&name, &args);
                let allow_prefix = (name == "bash")
                    .then(|| crate::agent::suggest_bash_allow_prefix(&summary))
                    .flatten();
                let approval = json!({
                    "tool": name,
                    "summary": summary,
                    "allow_prefix": allow_prefix,
                });
                chat.pending_approval = Some(approval.clone());
                // Flush first so the tool the approval is about is on screen.
                self.flush_chat(id);
                self.notify("approval", json!({"chat": id, "approval": approval}));
                return;
            }
            AgentEvent::ElicitationRequest { params } => {
                // Clients that don't know elicitations show the question as an approval.
                let approval = json!({
                    "tool": "question",
                    "summary": params["message"],
                    "elicitation": params,
                });
                chat.pending_approval = Some(approval.clone());
                self.flush_chat(id);
                self.notify("approval", json!({"chat": id, "approval": approval}));
                return;
            }
            AgentEvent::StreamRetry { attempt, reason } => {
                log::info!("headless: stream retry (attempt {attempt}): {reason}");
                if let Some(m) = chat.last_assistant_mut() {
                    m.reset_streaming_tail();
                }
                let text = format!("Retrying (attempt {attempt}): {reason}");
                chat.status = Some(text.clone());
                chat.dirty = true;
                self.notify("status", json!({"chat": id, "text": text}));
                return;
            }
            AgentEvent::Routed(note) => {
                if let Some(run) = chat.run.as_mut() {
                    run.usage_target = Some((note.provider, note.model.clone()));
                }
                if let Some(m) = chat.last_assistant_mut() {
                    m.route = Some(note);
                }
            }
            AgentEvent::ContextUsage { used, size } => {
                let previous = chat.session.agent_context.map(|(_, u, s)| (u, s));
                let provider = chat
                    .run
                    .as_ref()
                    .and_then(|r| r.usage_target.as_ref().map(|(p, _)| *p))
                    .or_else(|| chat.session.config.as_ref().map(|c| c.provider))
                    .map(|p| {
                        if p == LlmProviderKind::Orchestrator {
                            crate::orchestrator::lead_config(&self.settings).provider
                        } else {
                            p
                        }
                    });
                if let Some(provider) = provider {
                    chat.session.agent_context = Some((provider, used, size));
                }
                // Agents repeat the figure after every update; only changes are worth sending.
                if previous != Some((used, size)) {
                    self.notify("context", json!({"chat": id, "used": used, "size": size}));
                }
                return;
            }
            AgentEvent::Usage(usage)
            | AgentEvent::SubagentUsage(usage)
            | AgentEvent::ExternalUsage(usage) => {
                if let Some((kind, model)) = chat.run.as_ref().and_then(|r| r.usage_target.as_ref())
                {
                    let billing = self.settings.router.billing(*kind);
                    crate::router::ledger::record(*kind, model, billing, &usage);
                }
                return;
            }
            AgentEvent::TurnChanges(changes) => {
                if let Some(m) = chat.last_assistant_mut() {
                    m.changes = Some(changes);
                }
            }
            AgentEvent::Evidence(report) => {
                if let Some(m) = chat.last_assistant_mut() {
                    m.evidence = Some(report);
                }
            }
            AgentEvent::Finished(outcome) => {
                self.finish_turn(id, outcome);
                return;
            }
        }
        if let Some(chat) = self.chats.get_mut(id) {
            chat.dirty = true;
        }
    }

    fn agent_gone(&mut self, id: &str, run_id: u64) {
        let running = self
            .chats
            .get(id)
            .and_then(|chat| chat.run.as_ref())
            .is_some_and(|run| run.id == run_id);
        if running {
            self.finish_turn(
                id,
                AgentOutcome::Failed {
                    error: "Agent stopped unexpectedly.".into(),
                },
            );
        }
    }

    fn finish_turn(&mut self, id: &str, outcome: AgentOutcome) {
        let Some(chat) = self.chats.get_mut(id) else {
            return;
        };
        let (label, error) = match outcome {
            AgentOutcome::Success { wire_cache } => {
                chat.session.wire_cache = wire_cache;
                ("success", None)
            }
            AgentOutcome::Failed { error } => {
                chat.session.wire_cache = None;
                if let Some(m) = chat.last_assistant_mut() {
                    m.append_answer(&format!("\n[Error] {error}\n"));
                }
                ("failed", Some(error))
            }
            AgentOutcome::Cancelled => {
                chat.session.wire_cache = None;
                ("cancelled", None)
            }
        };
        let acp_key = acp_session_key_for(id, chat.session.config.as_ref());
        let active_bg: std::collections::HashSet<String> =
            crate::agent::acp::background_tools(&acp_key)
                .into_iter()
                .map(|t| t.tool_call_id)
                .collect();
        if let Some(m) = chat.last_assistant_mut() {
            m.finish_streaming_preserving_tools(&active_bg);
        }
        if let Some(journal) = chat.journal.take() {
            journal.end(&[]);
        }
        chat.stopped = label == "cancelled";
        chat.last_event = Instant::now();
        if let Some(turn) = chat.task_turn.as_mut().filter(|t| t.ended.is_none()) {
            turn.ended = Some(chat.stopped);
        }
        // Reports sent into the turn that it ended without reading come next, first in line. What
        // the user sent into it is the client's to send again.
        let unread = chat.run.take().map(|run| run.steer.take());
        for text in unread.into_iter().flatten().rev() {
            if crate::delegation::is_report_message(&text) {
                chat.queued
                    .push_front(Prompt::internal(text, Origin::System));
            }
        }
        chat.pending_approval = None;
        chat.status = None;
        chat.dirty = true;
        if let Err(e) = chat.save() {
            log::warn!("headless: save session: {e}");
        }
        let root = chat.root.clone();
        self.record_delivery(id, label == "cancelled");
        let Some(chat) = self.chats.get_mut(id) else {
            return;
        };
        if label != "success" {
            // The user sees that their own messages were not answered; nobody would notice a lost
            // report, scheduled run or task.
            chat.queued.retain(|p| p.origin != Origin::User);
        }
        let next = chat.queued.pop_front();
        self.flush_chat(id);
        self.notify("approval", json!({"chat": id, "approval": null}));
        self.send_turn_state(id, Some((label, error)));
        if let Some(prompt) = next
            && let Some(chat) = self.chats.remove(id)
            && let Err(e) = self.start_turn(chat, prompt)
        {
            log::warn!("headless: queued prompt failed: {e}");
        }
        self.notify("chats_changed", json!({"root": root}));
        if label == "success" {
            self.maybe_start_title_gen(id);
            self.maybe_maintain_assistant_context(id);
        }
        self.attach_autonomous_turns();
    }

    fn steer_prompt(&mut self, params: &Value) -> Result<Value, String> {
        let id = str_param(params, "chat")?;
        let text = str_param(params, "text")?;
        let chat = self.chats.get(&id).ok_or("Chat is not running")?;
        let run = chat.run.as_ref().ok_or("Chat is not running")?;
        if !run.steer_available {
            return Err("This turn does not accept mid-turn messages".into());
        }
        let expanded = if crate::orchestrator::is_worker_report(&text) {
            text
        } else {
            crate::app::mentions::expand_at_mentions(&text, Path::new(chat.root.trim()))
        };
        run.steer.push(expanded);
        Ok(Value::Null)
    }

    fn unsteer_prompt(&mut self, params: &Value) -> Result<Value, String> {
        let id = str_param(params, "chat")?;
        let index = params["index"].as_u64().unwrap_or(0) as usize;
        let chat = self.chats.get(&id).ok_or("Chat is not running")?;
        let run = chat.run.as_ref().ok_or("Chat is not running")?;
        let removed = run.steer.remove(index).is_some();
        Ok(json!({"removed": removed}))
    }

    fn respond_to_approval(&mut self, params: &Value) -> Result<Value, String> {
        let id = str_param(params, "chat")?;
        let (root, tool) = {
            let chat = self.chats.get(&id).ok_or("Chat is not running")?;
            let tool = chat
                .pending_approval
                .as_ref()
                .and_then(|a| a["tool"].as_str())
                .unwrap_or_default()
                .to_string();
            (chat.root.clone(), tool)
        };
        let decision = match params["decision"].as_str().unwrap_or_default() {
            "approve" => ApprovalDecision::Approve,
            "approve_rest" => ApprovalDecision::ApproveRest,
            "deny" => ApprovalDecision::Deny,
            "elicitation" => ApprovalDecision::Elicitation(params["response"].clone()),
            "allow_prefix" => {
                let prefix = str_param(params, "prefix")?;
                self.update_settings(|settings| {
                    if settings.bash_allowlist.contains(&prefix) {
                        return false;
                    }
                    settings.bash_allowlist.push(prefix.clone());
                    true
                });
                ApprovalDecision::AllowPrefix(prefix)
            }
            "allow_tool" => {
                if tool.trim().is_empty() || tool == "bash" {
                    return Err("This tool can't be allowed for the whole workspace".into());
                }
                let root_path = PathBuf::from(root.trim());
                self.update_settings(|settings| settings.allow_tool_in(&root_path, &tool));
                ApprovalDecision::AllowTool(tool)
            }
            other => return Err(format!("unknown decision: {other}")),
        };
        let chat = self.chats.get_mut(&id).ok_or("Chat is not running")?;
        let run = chat.run.as_ref().ok_or("Chat is not running")?;
        let _ = run.approval_tx.send(decision);
        chat.pending_approval = None;
        self.notify("approval", json!({"chat": id, "approval": null}));
        Ok(Value::Null)
    }

    fn cancel(&mut self, params: &Value) -> Result<Value, String> {
        let id = str_param(params, "chat")?;
        if let Some(chat) = self.chats.get_mut(&id) {
            chat.queued.retain(|p| p.origin != Origin::User);
            if let Some(run) = &chat.run {
                run.cancel.store(true, Ordering::SeqCst);
            }
        }
        Ok(Value::Null)
    }

    /// Models the provider offers. ACP agents advertise theirs once launched, so this starts
    /// the chat's agent (which the next prompt then reuses) and answers from a worker thread.
    fn list_models(&mut self, params: &Value, to: ReplyTo) -> Result<Option<Value>, String> {
        self.refresh_settings();
        let root = root_param(params)?;
        let kind = provider_from_slug(&str_param(params, "provider")?)?;
        let cfg = self.settings.provider(kind).clone();
        if !kind.is_acp() {
            return Ok(Some(json!({"models": [], "current": cfg.model_id})));
        }
        let chat = params["chat"].as_str().map(str::to_string);
        let session_key = chat.unwrap_or_else(|| format!("mem:headless:{root}"));
        let request = crate::agent::acp::AcpWarm {
            session_key,
            cwd: PathBuf::from(root.trim()),
            command_line: cfg.effective_acp_command(),
            env: cfg.acp_env(),
            model: cfg.model_id.clone(),
            effort: cfg.effort.clone(),
            mcp_servers: self.settings.effective_mcp_servers(),
        };
        let acp = self.acp.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = crate::runtime::runtime()
                .and_then(|rt| rt.block_on(acp.warm(request)))
                .map(|models| json!({"models": models, "current": cfg.model_id}));
            let _ = tx.send(Input::Reply { to, result });
        });
        Ok(None)
    }

    /// An image attached to a user message, as base64.
    fn chat_image(&mut self, params: &Value) -> Result<Value, String> {
        use base64::Engine as _;
        let root = root_param(params)?;
        let id = str_param(params, "chat")?;
        let message = params["message"]
            .as_u64()
            .ok_or("missing parameter: message")? as usize;
        let index = params["index"].as_u64().ok_or("missing parameter: index")? as usize;
        let chat = self.load_chat(&root, &id)?;
        match chat
            .session
            .messages
            .get(message)
            .and_then(|m| m.attachments.get(index))
        {
            Some(UserAttachment::Image { mime, data }) => Ok(json!({
                "mime": mime,
                "data": base64::engine::general_purpose::STANDARD.encode(data),
            })),
            _ => Err("No image there".into()),
        }
    }

    fn cancel_subagent(&mut self, params: &Value, to: ReplyTo) -> Result<(), String> {
        let root = root_param(params)?;
        let id = str_param(params, "chat")?;
        let native = str_param(params, "sessionId")?;
        let child = str_param(params, "child")?;
        let task = params["task"].as_bool().unwrap_or(false);
        let chat = self.load_chat(&root, &id)?;
        if !chat
            .session
            .delegated
            .chats
            .iter()
            .any(|c| c.root == native && c.id == child && c.task == task)
        {
            return Err("Unknown subagent in this conversation".into());
        }
        let acp_key = acp_session_key_for(&id, self.chats[&id].session.config.as_ref());
        let acp = self.acp.clone();
        let tx = self.tx.clone();
        crate::runtime::runtime()?.spawn(async move {
            let result = acp
                .cancel_child(acp_key, native, child, task)
                .await
                .map(|_| Value::Null);
            let _ = tx.send(Input::Reply { to, result });
        });
        Ok(())
    }

    /// Queue a git operation on the workspace's repository; the reply is the repository
    /// state after it (see [`git_state_json`]).
    fn git(&mut self, params: &Value, to: ReplyTo) -> Result<(), String> {
        let root = root_param(params)?;
        let op = git_op_param(params)?;
        let jobs = match &self.git_jobs {
            Some(jobs) => jobs.clone(),
            None => {
                let (jobs, rx) = mpsc::channel::<(ReplyTo, String, crate::git::GitOp)>();
                let tx = self.tx.clone();
                std::thread::Builder::new()
                    .name("oxi-headless-git".into())
                    .spawn(move || {
                        for (to, root, op) in rx {
                            let state = crate::git::run_op(&root, op);
                            let result = Ok(git_state_json(&state));
                            if tx.send(Input::Reply { to, result }).is_err() {
                                return;
                            }
                        }
                    })
                    .map_err(|e| format!("Start the git worker: {e}"))?;
                self.git_jobs = Some(jobs.clone());
                jobs
            }
        };
        jobs.send((to, root, op))
            .map_err(|_| "The git worker stopped".to_string())
    }

    /// Write a commit message for the staged changes (or all of them when nothing is
    /// staged) with the model set for commit messages in the app.
    fn commit_message(&mut self, params: &Value, to: ReplyTo) -> Result<(), String> {
        self.refresh_settings();
        let root = root_param(params)?;
        let settings = self.settings.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let state = crate::git::run_op(&root, crate::git::GitOp::CollectCommitDiff);
                let diff = state.commit_diff.ok_or_else(|| {
                    state
                        .error
                        .unwrap_or_else(|| "No changes to summarize.".to_string())
                })?;
                let config = settings.commit_msg_config();
                let (rx, _handle) = crate::agent::spawn_completion(
                    &settings,
                    crate::agent::CompleteRequest {
                        config,
                        system_prompt: settings.commit_msg_system_prompt.clone(),
                        user_prompt: format!(
                            "Write a git commit message for the following diff.\n\n```diff\n{diff}\n```"
                        ),
                        max_chars: Some(1500),
                        effort_override: Some("low".to_string()),
                    },
                );
                for event in rx {
                    if let crate::agent::CompleteEvent::Done(result) = event {
                        return result.map(|text| json!({"message": text.trim()}));
                    }
                }
                Err("Generation stopped unexpectedly.".to_string())
            })();
            let _ = tx.send(Input::Reply { to, result });
        });
        Ok(())
    }

    /// The subscription usage windows (5h, weekly) of a provider whose usage oxi can read.
    fn quota(&mut self, params: &Value, to: ReplyTo) -> Result<(), String> {
        use crate::router::quota;
        self.refresh_settings();
        let kind = provider_from_slug(&str_param(params, "provider")?)?;
        let force = params["force"].as_bool() == Some(true);
        let enabled = quota_usage_enabled(&self.settings, kind);
        if enabled == Some(false) {
            self.reply(to, Ok(quota_json(kind, enabled, None)));
            return Ok(());
        }
        let settings = self.settings.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // Throttled inside unless `force` is true: a call soon after the last one only reads
            // the board.
            if let Ok(rt) = crate::runtime::runtime() {
                rt.block_on(quota::refresh(&settings, force));
            }
            let result = Ok(quota_json(kind, enabled, quota::snapshot(kind)));
            let _ = tx.send(Input::Reply { to, result });
        });
        Ok(())
    }

    /// Snapshot every subscription/credit provider's usage windows and cooldowns on this server
    /// in a single round-trip.
    fn quota_list(&mut self, params: &Value, to: ReplyTo) -> Result<(), String> {
        use crate::router::quota;
        self.refresh_settings();
        let force = params["force"].as_bool() == Some(true);
        let settings = self.settings.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Ok(rt) = crate::runtime::runtime() {
                rt.block_on(quota::refresh(&settings, force));
            }
            let quotas: Vec<Value> = [
                LlmProviderKind::ClaudeCodeAcp,
                LlmProviderKind::CodexAcp,
                LlmProviderKind::GptCodex,
                LlmProviderKind::AntigravityAcp,
                LlmProviderKind::OpenRouter,
            ]
            .into_iter()
            .map(|kind| {
                let enabled = quota_usage_enabled(&settings, kind);
                let snap = if enabled == Some(false) {
                    None
                } else {
                    quota::snapshot(kind)
                };
                quota_json(kind, enabled, snap)
            })
            .collect();
            let _ = tx.send(Input::Reply {
                to,
                result: Ok(json!({ "quotas": quotas })),
            });
        });
        Ok(())
    }

    fn quota_clear_cooldown(&mut self, params: &Value) -> Result<Value, String> {
        let kind = provider_from_slug(&str_param(params, "provider")?)?;
        crate::router::quota::clear_cooldown(kind);
        Ok(json!({ "ok": true }))
    }

    fn send_message_snapshot(&self, id: &str, index: usize) {
        if let Some(message) = self
            .chats
            .get(id)
            .and_then(|c| c.session.messages.get(index))
        {
            self.notify(
                "message",
                json!({"chat": id, "index": index, "message": message_json(message)}),
            );
        }
    }

    fn send_turn_state(&self, id: &str, finished: Option<(&str, Option<String>)>) {
        let Some(chat) = self.chats.get(id) else {
            return;
        };
        let mut params = json!({
            "chat": id,
            "running": chat.run.is_some(),
            "queued": chat.queued.len(),
            "plan": chat.plan_mode,
            "evidence": chat.evidence_mode.enabled(),
        });
        if let Some((outcome, error)) = finished {
            params["outcome"] = json!(outcome);
            params["error"] = json!(error);
        }
        self.notify("turn", params);
    }

    fn flush_chat(&mut self, id: &str) {
        let Some(chat) = self.chats.get_mut(id) else {
            return;
        };
        if !std::mem::take(&mut chat.dirty) {
            return;
        }
        if let Some(index) = chat.last_assistant_index() {
            self.send_message_snapshot(id, index);
        }
    }

    fn flush_if_due(&mut self) {
        if self.last_flush.elapsed() < FLUSH_EVERY {
            return;
        }
        self.last_flush = Instant::now();
        let dirty: Vec<String> = self
            .chats
            .iter()
            .filter(|(_, chat)| chat.dirty)
            .map(|(id, _)| id.clone())
            .collect();
        for id in dirty {
            self.flush_chat(&id);
        }
        // Subagent transcripts that changed between turns; a turn's own save covers the rest.
        for chat in self.chats.values_mut() {
            if chat
                .session
                .delegated
                .save_wait()
                .is_some_and(|w| w.is_zero())
                && let Err(e) = chat.save()
            {
                log::warn!("saving subagent transcript: {e}");
                chat.session.delegated.unsaved_since = None;
            }
        }
    }

    /// Stop running turns, keep what they produced, and let the agent subprocesses go.
    fn shutdown(&mut self) {
        self.browser_clients.clear();
        self.remote_browser.sync_streaming(false, &self.tx);
        crate::browser::BrowserManager::shared().clear_remote_listeners();
        if crate::browser::BrowserManager::shared().has_running_engine() {
            crate::browser::BrowserManager::shared().shutdown();
        }
        for (id, chat) in &mut self.chats {
            if let Some(run) = chat.run.take() {
                run.cancel.store(true, Ordering::SeqCst);
                if let Some(m) = chat.last_assistant_mut() {
                    m.finish_streaming();
                }
                if let Err(e) = chat.save() {
                    log::warn!("headless: save session on exit: {e}");
                }
            }
            self.acp.stop(id);
        }
        // Give the ACP manager a moment to stop the subprocesses before the process exits.
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn quota_usage_enabled(settings: &AppSettings, kind: LlmProviderKind) -> Option<bool> {
    let router = &settings.router;
    match kind {
        LlmProviderKind::ClaudeCodeAcp => Some(router.read_claude_code_usage),
        LlmProviderKind::CodexAcp => Some(router.read_codex_cli_usage),
        LlmProviderKind::AntigravityAcp => Some(router.read_antigravity_usage),
        LlmProviderKind::GptCodex | LlmProviderKind::OpenRouter => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests;

mod json;
mod params;
mod projects;
pub(crate) use json::quota_from_json;
use json::*;
use params::*;
