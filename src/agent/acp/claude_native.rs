//! Official native Claude Code CLI client over `claude --output-format stream-json --input-format stream-json`.
//!
//! Talks directly to the user's installed `claude` CLI instead of an npm ACP bridge:
//! - Control handshake (`control_request` / `control_response` `initialize`) for live models,
//!   effort levels, slash commands, fast mode, and permission mode.
//! - Live `set_model`, `set_permission_mode`, `apply_flag_settings`, and `interrupt` without
//!   restarting the subprocess.
//! - Real-time `stream_event` deltas (text, thinking, tool calls), `assistant`/`user` tool
//!   results with live diffs, exact `usage`/`modelUsage`/cost reporting, and rate-limit events.
//! - Bidirectional `can_use_tool` permission prompts, `AskUserQuestion` -> oxi elicitation UI,
//!   `ExitPlanMode`, MCP `elicitation`, and `control_cancel_request`.
//! - Native mid-turn steering by writing follow-up `user` frames to stdin.
//! - Instant external session listing and import from `~/.claude/projects/<slug>/*.jsonl`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver as StdReceiver, Sender as StdSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

use super::backend::{resolve_cli_binary, split_shell_words};
use super::commands::AcpSlashCommand;
use super::config_options::{self, AcpConfigKind, AcpConfigOption};
use super::import::{AcpImport, ExternalSession, without_oxi_preamble};
use super::permissions::{effective_policy_for_mode, wait_decision};
use super::rpc::{drain_stderr, write_line};
use super::{
    ACP_PLAN_MODE_PREFIX, AcpPrompt, AcpSetOption, CANCEL_WAIT_LIMIT, LaunchSpec, autonomous,
    chat_archive, commands, install, is_advertised_command, learned_rules, mcp_servers, oxi_mcp,
    reaper, session_info, sessions, with_history, with_missed, workflows,
};
use crate::agent::activity_log::{self, ActivityKind};
use crate::agent::approval::{ApprovalDecision, ApprovalPolicy, PLAN_MODE_REFUSAL};
use crate::agent::events::{AgentEvent, TokenUsage};
use crate::model::{
    ChatMessage, ToolLocation, ToolMetadata, ToolStatus, ToolUpdate, apply_tool_update,
    merge_tool_update,
};
use crate::settings::{McpServerConfig, McpTransport, ProviderConfig};

#[path = "claude_native/history.rs"]
mod history;
#[path = "claude_native/parse.rs"]
mod parse;
#[path = "claude_native/turn.rs"]
mod turn;
pub(super) use history::{list_sessions, load_session};
#[cfg(test)]
pub(super) use history::{list_sessions_from_project_dir, load_session_from_jsonl};
use parse::*;
pub(super) use parse::{
    build_claude_args, claude_questions_to_elicitation, elicitation_to_claude_answers,
    write_claude_mcp_config,
};

type PendingControl = Arc<AsyncMutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;

#[derive(Clone, Debug)]
struct ClaudeModel {
    value: String,
    display_name: String,
    description: String,
    efforts: Vec<String>,
    supports_fast: bool,
    supports_auto: bool,
}

struct ClaudeState {
    models: Vec<ClaudeModel>,
    model: String,
    effort: String,
    mode: String,
    restore_mode: Option<String>,
    fast: bool,
    session_key: String,
    command_line: String,
}

impl ClaudeState {
    fn active_model(&self) -> Option<&ClaudeModel> {
        self.models
            .iter()
            .find(|m| m.value == self.model)
            .or_else(|| self.models.first())
    }

    fn supports_fast(&self) -> bool {
        self.active_model().is_some_and(|m| m.supports_fast)
    }

    fn supports_auto_mode(&self) -> bool {
        self.active_model().is_some_and(|m| m.supports_auto)
    }

    fn available_model_ids(&self) -> Vec<String> {
        self.models.iter().map(|m| m.value.clone()).collect()
    }

    fn to_config_options(&self) -> Value {
        let mut options = Vec::new();
        let mut mode_opts = vec![
            json!({ "value": "default", "name": "Ask permissions", "description": "Prompt before edits and commands" }),
            json!({ "value": "acceptEdits", "name": "Accept edits", "description": "Automatically accept file edits" }),
            json!({ "value": "plan", "name": "Plan mode", "description": "Read-only exploration and planning" }),
        ];
        if self.supports_auto_mode() {
            mode_opts.push(json!({
                "value": "auto",
                "name": "Auto mode",
                "description": "Classifier-assisted permission approvals"
            }));
        }
        mode_opts.push(json!({
            "value": "bypassPermissions",
            "name": "Bypass permissions",
            "description": "Skip permission prompts"
        }));
        options.push(json!({
            "id": "mode",
            "name": "Mode",
            "description": "Claude Code permission mode",
            "category": "mode",
            "type": "select",
            "currentValue": self.mode,
            "options": mode_opts,
        }));

        let mut model_opts: Vec<Value> = self
            .models
            .iter()
            .map(|m| {
                json!({
                    "value": m.value,
                    "name": m.display_name,
                    "description": m.description,
                })
            })
            .collect();
        if !self.model.is_empty()
            && self.model != "default"
            && !self.models.iter().any(|m| m.value == self.model)
        {
            model_opts.push(json!({
                "value": self.model,
                "name": self.model,
                "description": "Custom model",
            }));
        }
        if !model_opts.is_empty() {
            options.push(json!({
                "id": "model",
                "name": "Model",
                "description": "AI model to use",
                "category": "model",
                "type": "select",
                "currentValue": if self.model.is_empty() { "default" } else { &self.model },
                "options": model_opts,
            }));
        }

        let efforts = self
            .active_model()
            .map(|m| m.efforts.as_slice())
            .unwrap_or(&[]);
        if !efforts.is_empty() {
            let mut effort_opts = vec![json!({ "value": "default", "name": "Default" })];
            for e in efforts {
                effort_opts.push(json!({
                    "value": e,
                    "name": title_case(e),
                }));
            }
            let current = if self.effort.is_empty() || !efforts.iter().any(|e| e == &self.effort) {
                "default"
            } else {
                self.effort.as_str()
            };
            options.push(json!({
                "id": "effort",
                "name": "Effort",
                "description": "Available effort levels for this model",
                "category": "thought_level",
                "type": "select",
                "currentValue": current,
                "options": effort_opts,
            }));
        }

        if self.supports_fast() {
            options.push(json!({
                "id": "fast",
                "name": "Fast mode",
                "description": "Faster output generation when supported",
                "category": "model_config",
                "type": "boolean",
                "currentValue": self.fast,
            }));
        }

        Value::Array(options)
    }

    fn publish(&self) {
        if !self.session_key.is_empty() {
            config_options::publish(
                &self.session_key,
                &self.command_line,
                &self.to_config_options(),
            );
        }
    }

    fn restore_previous(&mut self, previous: &[AcpConfigOption]) {
        for opt in previous {
            if opt.id == "mode"
                && let AcpConfigKind::Select { current, .. } = &opt.kind
                && !current.is_empty()
                && current != "plan"
            {
                self.mode = current.clone();
            } else if opt.id == "fast"
                && let AcpConfigKind::Boolean(on) = opt.kind
            {
                self.fast = on;
            }
        }
    }
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// Incoming `control_request` from Claude CLI requiring a `control_response`.
struct ClaudeControlReq {
    request_id: String,
    request: Value,
    withdrawn: Arc<AtomicBool>,
}

/// Completion delivered when Claude emits a `type: "result"` frame.
struct ClaudeTurnResult {
    ok: bool,
    error: Option<String>,
    stop_notice: Option<&'static str>,
}

#[derive(Default, Clone)]
struct ClaudeToolState {
    name: String,
    raw_name: String,
    kind: String,
    title: String,
    input_buf: String,
    input: Option<Value>,
    output: String,
    diff: Option<String>,
    locations: Vec<ToolLocation>,
    status: ToolStatus,
    plan_emitted: bool,
}

struct ClaudeTurnCtx {
    event_tx: StdSender<AgentEvent>,
    ctrl_tx: mpsc::UnboundedSender<ClaudeControlReq>,
    done_tx: Option<oneshot::Sender<ClaudeTurnResult>>,
    withdrawn_map: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    /// Map content block index -> tool_use_id for the current streaming assistant message.
    block_tools: HashMap<usize, String>,
    tools: HashMap<String, ClaudeToolState>,
    /// True once `stream_event` emitted text/thinking deltas for the current assistant message.
    streamed_text: bool,
    streamed_thinking: bool,
    /// Cumulative answer text so far (to avoid duplicating `ExitPlanMode` plan text).
    answer_text: String,
    last_checklist: Option<Value>,
    last_error: Option<String>,
    /// The model's window, learned from the first `result` and kept on the connection, so
    /// later turns can show context live after each API call.
    context_window: Arc<AtomicU64>,
    /// Prompt side (`input` + cache read + cache write) and output of the main agent's latest
    /// API call: the context the next call starts from. `result` only has turn totals.
    last_call: Option<(u64, u64)>,
    session_key: String,
    command_line: String,
    cwd: PathBuf,
    session_id: Arc<Mutex<String>>,
    /// Tools whose work moved to a background task (`task_started` with `is_backgrounded`).
    backgrounded: std::collections::HashSet<String>,
    /// Background tools of this connection, kept across turns so a later turn can finish them.
    bg_tools: BgTools,
    /// `result` frames that close a cycle the agent started itself before this turn's prompt
    /// was read, rather than this turn.
    skip_results: usize,
}

/// Background tools by `tool_use_id`, with what their pill showed when the turn moved on.
type BgTools = Arc<Mutex<HashMap<String, ClaudeToolState>>>;

/// What Claude Code streamed with no turn in flight, oldest first: a turn it started itself
/// (a background command finished, a wake-up fired), held until the UI attaches a turn.
type IdleQueue = Arc<Mutex<VecDeque<Value>>>;

/// More held frames than this drops the oldest, so a cycle nobody attaches to stays bounded.
const MAX_IDLE_FRAMES: usize = 20_000;

/// An attached turn that hears nothing from Claude Code for this long is taken as over.
const ATTACH_QUIET_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Whether a frame received between turns means Claude Code is running a turn of its own.
fn starts_cycle(msg: &Value) -> bool {
    match msg["type"].as_str().unwrap_or("") {
        "assistant" | "stream_event" | "user" | "control_request" => true,
        "system" => msg["subtype"].as_str() == Some("task_notification"),
        _ => false,
    }
}

/// Keep a frame that arrived with no turn in flight. Only one that starts a cycle opens the
/// queue; anything else (rate limits, task bookkeeping) is kept only behind it.
fn hold_idle(idle: &IdleQueue, session_key: &str, msg: &Value) {
    let starts = starts_cycle(msg);
    {
        let mut queue = idle.lock().unwrap_or_else(|e| e.into_inner());
        if !starts && queue.is_empty() {
            return;
        }
        if queue.len() >= MAX_IDLE_FRAMES {
            queue.pop_front();
        }
        queue.push_back(msg.clone());
    }
    if starts {
        autonomous::announce(session_key);
    }
}

/// Deliver one frame to the turn in flight.
fn route(ctx: &mut ClaudeTurnCtx, msg: &Value) {
    match msg["type"].as_str().unwrap_or("") {
        "control_request" => {
            let rid = msg["request_id"].as_str().unwrap_or("").to_owned();
            let request = msg.get("request").cloned().unwrap_or(Value::Null);
            let withdrawn = Arc::new(AtomicBool::new(false));
            ctx.withdrawn_map
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(rid.clone(), withdrawn.clone());
            let _ = ctx.ctrl_tx.send(ClaudeControlReq {
                request_id: rid,
                request,
                withdrawn,
            });
        }
        "control_cancel_request" => {
            if let Some(rid) = msg["request_id"].as_str()
                && let Some(flag) = ctx
                    .withdrawn_map
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(rid)
            {
                flag.store(true, Ordering::SeqCst);
            }
        }
        _ => ctx.handle_message(msg),
    }
}

/// Replay frames held between turns into `ctx`. Their `result` frames close cycles that are
/// already over and do not end `ctx`'s turn. Returns whether the last held cycle is still open.
fn replay_idle(ctx: &mut ClaudeTurnCtx, held: Vec<Value>) -> bool {
    let mut open = false;
    for msg in held {
        if msg["type"].as_str() == Some("result") {
            open = false;
            if let Some(usage) = parse_claude_usage(&msg["usage"]) {
                let _ = ctx.event_tx.send(AgentEvent::ExternalUsage(usage));
            }
            continue;
        }
        if starts_cycle(&msg) {
            open = true;
        }
        route(ctx, &msg);
    }
    open
}

/// Live native Claude Code CLI connection for one oxi session.
pub(super) struct ClaudeConn {
    pub(super) command_line: String,
    pub(super) cwd: PathBuf,
    pub(super) mcp_servers: Vec<McpServerConfig>,
    pub(super) alive: Arc<AtomicBool>,
    pub(super) handles: ClaudeHandles,
    _child: Child,
    _read_task: tokio::task::JoinHandle<()>,
    _stderr_task: tokio::task::JoinHandle<()>,
}

#[derive(Clone)]
pub(super) struct ClaudeHandles {
    stdin: Arc<AsyncMutex<ChildStdin>>,
    next_id: Arc<AtomicI64>,
    pending_ctrl: PendingControl,
    turn_ctx: Arc<AsyncMutex<Option<ClaudeTurnCtx>>>,
    workflow_tx: Arc<AsyncMutex<Option<StdSender<AgentEvent>>>>,
    held: Arc<autonomous::Held>,
    /// Frames of a turn Claude Code started itself, until a turn is attached to show them.
    idle: IdleQueue,
    bg_tools: BgTools,
    context_window: Arc<AtomicU64>,
    session_id: Arc<Mutex<String>>,
    state: Arc<Mutex<ClaudeState>>,
    needs_history: Arc<AtomicBool>,
    needs_rules: Arc<AtomicBool>,
    pub(super) turn_lock: Arc<AsyncMutex<()>>,
    pub(super) alive: Arc<AtomicBool>,
    pub(super) activity: Arc<reaper::Activity>,
    evidence_dir: PathBuf,
}

impl ClaudeHandles {
    /// Stop a native workflow (`stop_task`) started by this connection's session. Workflow
    /// agents have no stop of their own in Claude Code; only the whole workflow does.
    pub(super) async fn stop_child(
        &self,
        root: &str,
        child: &str,
        task: bool,
    ) -> Result<(), String> {
        let sid = self
            .session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !self.alive.load(Ordering::SeqCst)
            || sid != root
            || !task
            || !self.held.can_cancel(child)
        {
            return Err("This subagent is disconnected or does not allow stopping".into());
        }
        self.held.cancel_permissions(child);
        control_request_within(
            &self.stdin,
            &self.next_id,
            &self.pending_ctrl,
            json!({ "subtype": "stop_task", "task_id": child }),
            Duration::from_secs(15),
        )
        .await
        .map(|_| ())
    }

    pub(super) fn busy(&self) -> bool {
        self.turn_lock.try_lock().is_err()
            || !self.held.is_empty()
            || !self
                .idle
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
            || self.pending_ctrl.try_lock().map_or(true, |p| !p.is_empty())
    }

    pub(super) fn available_models(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .available_model_ids()
    }

    pub(super) async fn sync_model_effort(&self, model: &str, effort: &str) {
        let (model_changed, effort_changed) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mc = {
                let m = model.trim();
                if !m.is_empty() && m != st.model {
                    st.model = m.to_owned();
                    if st.mode == "auto" && !st.supports_auto_mode() {
                        st.mode = "default".to_owned();
                    }
                    true
                } else {
                    false
                }
            };
            let ec = {
                let e = effort.trim();
                let normalized = if e.is_empty() { "default" } else { e };
                if normalized != st.effort {
                    st.effort = normalized.to_owned();
                    true
                } else {
                    false
                }
            };
            if mc || ec {
                st.publish();
            }
            (mc, ec)
        };
        if model_changed {
            let target = if model.trim() == "default" {
                Value::Null
            } else {
                json!(model.trim())
            };
            let _ = control_request(
                &self.stdin,
                &self.next_id,
                &self.pending_ctrl,
                json!({ "subtype": "set_model", "model": target }),
            )
            .await;
        }
        if effort_changed {
            let val = effort.trim();
            let setting = if val.is_empty() || val == "default" {
                Value::Null
            } else {
                json!(val)
            };
            let _ = control_request(
                &self.stdin,
                &self.next_id,
                &self.pending_ctrl,
                json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": setting } }),
            )
            .await;
        }
    }

    pub(super) async fn apply_option(&self, req: &AcpSetOption) -> Result<(), String> {
        match req.config_id.as_str() {
            "model" => {
                let val = req.value.as_str().unwrap_or("default");
                let wire = if val == "default" {
                    Value::Null
                } else {
                    json!(val)
                };
                control_request(
                    &self.stdin,
                    &self.next_id,
                    &self.pending_ctrl,
                    json!({ "subtype": "set_model", "model": wire }),
                )
                .await?;
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.model = val.to_owned();
                if st.mode == "auto" && !st.supports_auto_mode() {
                    st.mode = "default".to_owned();
                }
                st.publish();
            }
            "mode" => {
                let val = req.value.as_str().unwrap_or("default");
                control_request(
                    &self.stdin,
                    &self.next_id,
                    &self.pending_ctrl,
                    json!({ "subtype": "set_permission_mode", "mode": val }),
                )
                .await?;
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.mode = val.to_owned();
                st.restore_mode = None;
                st.publish();
            }
            "effort" | "thought_level" => {
                let val = req.value.as_str().unwrap_or("default");
                let setting = if val.is_empty() || val == "default" {
                    Value::Null
                } else {
                    json!(val)
                };
                control_request(
                    &self.stdin,
                    &self.next_id,
                    &self.pending_ctrl,
                    json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": setting } }),
                )
                .await?;
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.effort = val.to_owned();
                st.publish();
            }
            "fast" => {
                let on = req.value.as_bool().unwrap_or(false);
                control_request(
                    &self.stdin,
                    &self.next_id,
                    &self.pending_ctrl,
                    json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": on } }),
                )
                .await?;
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.fast = on;
                st.publish();
            }
            _ => {}
        }
        Ok(())
    }
}

/// Spawn and initialize a native Claude Code CLI connection.
pub(super) async fn spawn_conn(
    spec: &LaunchSpec<'_>,
    mcp_servers: Vec<McpServerConfig>,
) -> Result<ClaudeConn, String> {
    super::backend::refuse_real_agent_in_tests(spec.command_line)?;
    if !spec.cwd.is_dir() {
        return Err(format!(
            "Claude Code workspace does not exist or is not a directory: {}",
            spec.cwd.display()
        ));
    }
    let existing_id = sessions::lookup_with_fallbacks(
        spec.session_key,
        spec.command_line,
        spec.cwd,
        &[ProviderConfig::LEGACY_CLAUDE_ACP_COMMAND],
    );
    if let Some(resume_id) = existing_id.as_deref() {
        match spawn_attempt(spec, &mcp_servers, Some(resume_id)).await {
            Ok(conn) => return Ok(conn),
            Err(e) => {
                log::warn!("claude --resume {resume_id} failed, starting fresh session: {e}");
                super::note_resume_failed(
                    spec.session_key,
                    super::resume_notice("Claude Code", &e),
                );
            }
        }
    }
    spawn_attempt(spec, &mcp_servers, None).await
}

async fn spawn_attempt(
    spec: &LaunchSpec<'_>,
    mcp_servers: &[McpServerConfig],
    resume_id: Option<&str>,
) -> Result<ClaudeConn, String> {
    let evidence_dir = crate::evidence::new_conn_dir();
    let delegation_dir =
        crate::delegation::available().then(|| crate::delegation::dir_for(spec.session_key));
    let mcp_config_path = write_claude_mcp_config(
        &evidence_dir,
        mcp_servers,
        Some(&evidence_dir),
        delegation_dir.as_deref(),
        Some(&crate::browser::chat_identity::ChatIdentity::new(
            spec.session_key,
            spec.cwd,
        )),
    )?;

    let words = split_shell_words(spec.command_line);
    let program_word = words.first().map(String::as_str).unwrap_or("claude");
    let bin = resolve_cli_binary(
        program_word,
        &[".local/bin", ".claude/local"],
        install::bundled_claude_cli(),
    )
    .await
    .ok_or_else(|| {
        format!(
            "Could not find `{program_word}` in PATH. Install Claude Code (`curl -fsSL https://claude.ai/install.sh | bash` or `npm i -g @anthropic-ai/claude-code`) and sign in."
        )
    })?;

    let extra_args: &[String] = words.get(1..).unwrap_or(&[]);
    let args = build_claude_args(
        extra_args,
        &mcp_config_path,
        resume_id,
        spec.model,
        spec.effort,
    );

    let mut cmd = Command::new(&bin);
    cmd.args(&args);
    cmd.current_dir(spec.cwd);
    crate::shell_env::apply_async(&mut cmd).await;
    // Strip nested-session guard so oxi works even if launched from a Claude Code terminal.
    cmd.env_remove("CLAUDECODE");
    for (k, v) in spec.env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not launch Claude Code `{}`: {e}", bin.display()))?;
    let stdin = child.stdin.take().ok_or("Claude: child has no stdin")?;
    let stdout = child.stdout.take().ok_or("Claude: child has no stdout")?;
    let stderr = child.stderr.take().ok_or("Claude: child has no stderr")?;

    let stdin = Arc::new(AsyncMutex::new(stdin));
    let pending_ctrl: PendingControl = Arc::new(AsyncMutex::new(HashMap::new()));
    let turn_ctx: Arc<AsyncMutex<Option<ClaudeTurnCtx>>> = Arc::new(AsyncMutex::new(None));
    let workflow_tx: Arc<AsyncMutex<Option<StdSender<AgentEvent>>>> =
        Arc::new(AsyncMutex::new(None));
    let next_id = Arc::new(AtomicI64::new(1));
    let alive = Arc::new(AtomicBool::new(true));
    let activity = Arc::new(reaper::Activity::new());
    let held = Arc::new(autonomous::Held::new(spec.session_key));
    let idle: IdleQueue = Arc::default();
    let session_id = Arc::new(Mutex::new(resume_id.unwrap_or("").to_owned()));
    let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));

    let stderr_task = tokio::spawn(drain_stderr(stderr, stderr_tail.clone()));
    let read_task = tokio::spawn(read_loop(
        stdout,
        pending_ctrl.clone(),
        turn_ctx.clone(),
        alive.clone(),
        activity.clone(),
        session_id.clone(),
        (idle.clone(), spec.session_key.to_owned()),
    ));

    let init = tokio::time::timeout(
        Duration::from_secs(30),
        control_request(
            &stdin,
            &next_id,
            &pending_ctrl,
            json!({ "subtype": "initialize" }),
        ),
    )
    .await
    .map_err(|_| "Claude Code did not initialize within 30 seconds.".to_string())?;
    let init = match init {
        Ok(v) => v,
        Err(e) => {
            let _ = child.kill().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let tail = stderr_tail.lock().unwrap_or_else(|e| e.into_inner());
            if tail.is_empty() {
                return Err(format!("Claude Code initialize failed: {e}"));
            }
            let lines: Vec<&str> = tail.iter().map(String::as_str).collect();
            return Err(format!(
                "Claude Code initialize failed: {e}\n{}",
                lines.join("\n")
            ));
        }
    };

    let models = parse_claude_models(&init["models"]);
    let cmds = parse_claude_commands(&init["commands"]);
    if !cmds.is_empty() {
        commands::store(spec.command_line, spec.cwd, cmds);
    }

    let initial_mode = init["current_permission_mode"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_owned();
    let initial_fast = init["fast_mode_state"].as_str() == Some("on");
    let requested_model = spec.model.trim();
    let initial_model = if requested_model.is_empty() {
        "default".to_owned()
    } else {
        requested_model.to_owned()
    };
    let requested_effort = spec.effort.trim();
    let initial_effort = if requested_effort.is_empty() {
        "default".to_owned()
    } else {
        requested_effort.to_owned()
    };

    let mut state = ClaudeState {
        models,
        model: initial_model,
        effort: initial_effort,
        mode: initial_mode,
        restore_mode: None,
        fast: initial_fast,
        session_key: spec.session_key.to_owned(),
        command_line: spec.command_line.to_owned(),
    };

    let needs_history = resume_id.is_none();
    if needs_history {
        let defaults_json = state.to_config_options();
        config_options::remember_defaults(spec.command_line, &defaults_json);
    }

    let previous = config_options::options_for_launch(spec.session_key, spec.command_line);
    let prev_mode = state.mode.clone();
    let prev_fast = state.fast;
    if !previous.is_empty() {
        state.restore_previous(&previous);
    }
    if state.mode != prev_mode
        && control_request(
            &stdin,
            &next_id,
            &pending_ctrl,
            json!({ "subtype": "set_permission_mode", "mode": state.mode }),
        )
        .await
        .is_err()
    {
        state.mode = prev_mode;
    }
    if state.fast != prev_fast
        && control_request(
            &stdin,
            &next_id,
            &pending_ctrl,
            json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": state.fast } }),
        )
        .await
        .is_err()
    {
        state.fast = prev_fast;
    }

    let sid = session_id.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if !sid.is_empty() {
        sessions::remember(spec.session_key, spec.command_line, spec.cwd, &sid);
        held.set_root(&sid);
        workflows::watch_native(
            alive.clone(),
            sid,
            spec.cwd,
            held.clone(),
            workflow_tx.clone(),
        );
    }
    held.arm();

    state.publish();

    let handles = ClaudeHandles {
        stdin,
        next_id,
        pending_ctrl,
        turn_ctx,
        workflow_tx,
        held,
        idle,
        bg_tools: Arc::default(),
        context_window: Arc::default(),
        session_id,
        state: Arc::new(Mutex::new(state)),
        needs_history: Arc::new(AtomicBool::new(needs_history)),
        needs_rules: Arc::new(AtomicBool::new(true)),
        turn_lock: Arc::new(AsyncMutex::new(())),
        alive: alive.clone(),
        activity,
        evidence_dir,
    };
    Ok(ClaudeConn {
        command_line: spec.command_line.to_owned(),
        cwd: spec.cwd.to_path_buf(),
        mcp_servers: mcp_servers.to_vec(),
        alive,
        handles,
        _child: child,
        _read_task: read_task,
        _stderr_task: stderr_task,
    })
}

/// Drive one prompt turn on a live native Claude Code connection.
pub(super) async fn run_prompt(
    handles: ClaudeHandles,
    req: AcpPrompt,
    reply: oneshot::Sender<Result<(), String>>,
) {
    let AcpPrompt {
        session_key,
        cwd,
        command_line,
        text,
        history,
        missed,
        archive,
        images,
        resources,
        event_tx,
        mut approval_rx,
        approval_policy,
        mut bash_allowlist,
        mut allowed_tools,
        cancel,
        plan_mode,
        evidence_policy,
        evidence_base,
        steer,
        ..
    } = req;

    let _turn = handles.turn_lock.clone().lock_owned().await;
    handles.activity.touch();
    if cancel.load(Ordering::SeqCst) {
        let _ = reply.send(Ok(()));
        return;
    }

    if let Err(e) = chat_archive::write(&handles.evidence_dir, &archive, &session_key, &cwd) {
        log::warn!("chat_read: could not save the conversation: {e}");
    }
    let evidence_turn = format!("t{}", crate::evidence::now_ms());
    let evidence_ready = crate::evidence::begin_turn(
        &handles.evidence_dir,
        &crate::evidence::TurnMarker {
            baseline: evidence_base
                .as_ref()
                .map(|(repo, tree)| crate::evidence::WorkspaceState {
                    root: repo.to_string_lossy().into_owned(),
                    tree: tree.clone(),
                })
                .or_else(|| crate::evidence::WorkspaceState::capture(&cwd).ok()),
            turn: evidence_turn.clone(),
            started_ms: crate::evidence::now_ms(),
            cwd: cwd.to_string_lossy().into_owned(),
            repo: evidence_base
                .as_ref()
                .map(|(repo, _)| repo.to_string_lossy().into_owned()),
            base_tree: evidence_base.map(|(_, tree)| tree),
        },
    )
    .inspect_err(|e| log::warn!("evidence: could not start the turn: {e}"))
    .is_ok();
    let evidence_enabled = || evidence_policy.mode.enabled() && evidence_ready && !plan_mode;

    // Sync native Claude plan mode.
    let text = learned_rules::expand(&text, &cwd).unwrap_or(text);
    let slash_command = is_advertised_command(&text, &command_line, &cwd);
    let native_plan = if !slash_command {
        sync_claude_plan_mode(&handles, plan_mode).await
    } else {
        false
    };
    let effective_plan_mode =
        plan_mode || handles.state.lock().unwrap_or_else(|e| e.into_inner()).mode == "plan";

    let text = if plan_mode && !slash_command && !native_plan {
        format!("{ACP_PLAN_MODE_PREFIX}\n\n{text}")
    } else if evidence_enabled() && !slash_command {
        format!("{}\n\n{text}", crate::evidence::PROMPT_PREFIX)
    } else {
        text
    };
    let send_history = !slash_command && handles.needs_history.load(Ordering::SeqCst);
    let send_rules = !slash_command && handles.needs_rules.load(Ordering::SeqCst);
    let text = if slash_command {
        text
    } else if send_history {
        with_history(&history, &text)
    } else {
        with_missed(&missed, &text)
    };
    let text = if send_rules {
        super::with_session_rules(&cwd, &text)
    } else {
        text
    };

    let mut content_blocks = build_claude_user_content(&text, &images, &resources);

    let _ = event_tx.send(AgentEvent::AgentStart);
    let _ = event_tx.send(AgentEvent::SteerAvailable);
    *handles.workflow_tx.lock().await = Some(event_tx.clone());
    // Replay any workflow updates held between turns.
    for params in handles.held.drain() {
        let root = handles
            .session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let _ = event_tx.send(AgentEvent::Delegated { root, params });
    }

    let mut auto_approve = false;
    let mut followups = 0;

    let final_result: Result<(), String> = loop {
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ClaudeControlReq>();
        let (done_tx, mut done_rx) = oneshot::channel::<ClaudeTurnResult>();
        {
            let mut slot = handles.turn_ctx.lock().await;
            let mut ctx = ClaudeTurnCtx::new(
                &handles,
                event_tx.clone(),
                ctrl_tx,
                done_tx,
                session_key.clone(),
                command_line.clone(),
                cwd.clone(),
            );
            // A turn the agent started itself shows here when this prompt overtook it; a cycle
            // still running ends with a `result` of its own before this prompt's.
            if replay_idle(&mut ctx, take_idle(&handles)) {
                ctx.skip_results = 1;
            }
            *slot = Some(ctx);
        }

        let sid = handles
            .session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut user_frame = json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": content_blocks,
            }
        });
        if !sid.is_empty() {
            user_frame["session_id"] = json!(sid);
        }
        if let Err(e) = write_line(&handles.stdin, &user_frame).await {
            *handles.turn_ctx.lock().await = None;
            break Err(e);
        }

        let mut cancel_sent_at: Option<std::time::Instant> = None;
        let turn_outcome: Result<ClaudeTurnResult, String> = loop {
            tokio::select! {
                biased;
                done = &mut done_rx => {
                    break done.map_err(|_| "Claude Code closed the connection.".to_string());
                }
                maybe_req = ctrl_rx.recv() => {
                    if let Some(creq) = maybe_req {
                        let current_mode = {
                            let st = handles.state.lock().unwrap_or_else(|e| e.into_inner());
                            if st.mode == "plan" {
                                st.restore_mode.clone()
                            } else {
                                Some(st.mode.clone())
                            }
                        };
                        handle_control_request(
                            &handles.stdin,
                            &event_tx,
                            &mut approval_rx,
                            approval_policy,
                            &mut bash_allowlist,
                            &mut allowed_tools,
                            effective_plan_mode,
                            current_mode.as_deref(),
                            &cancel,
                            &mut auto_approve,
                            creq,
                        )
                        .await;
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(150)) => {
                    if !handles.alive.load(Ordering::SeqCst) {
                        break Err("Claude Code exited unexpectedly.".to_string());
                    }
                    if let Some(sent_at) = cancel_sent_at {
                        if sent_at.elapsed() >= CANCEL_WAIT_LIMIT {
                            handles.alive.store(false, Ordering::SeqCst);
                            break Err("Claude Code did not respond to interruption.".to_string());
                        }
                    } else if cancel.load(Ordering::SeqCst) {
                        cancel_sent_at = Some(std::time::Instant::now());
                        // Fire and forget: awaiting the ack here would stop this loop from
                        // seeing the turn end or the CANCEL_WAIT_LIMIT deadline.
                        let h = handles.clone();
                        tokio::spawn(async move {
                            let _ = control_request_within(
                                &h.stdin,
                                &h.next_id,
                                &h.pending_ctrl,
                                json!({ "subtype": "interrupt" }),
                                CANCEL_WAIT_LIMIT,
                            )
                            .await;
                        });
                    } else if let Some(inbox) = steer.as_ref() {
                        for msg in inbox.take() {
                            let sid = handles
                                .session_id
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .clone();
                            let mut frame = json!({
                                "type": "user",
                                "message": {
                                    "role": "user",
                                    "content": [{ "type": "text", "text": msg }],
                                }
                            });
                            if !sid.is_empty() {
                                frame["session_id"] = json!(sid);
                            }
                            if write_line(&handles.stdin, &frame).await.is_ok() {
                                let _ = event_tx.send(AgentEvent::Steered(msg));
                            } else {
                                let _ = event_tx.send(AgentEvent::SteerReturned);
                            }
                        }
                    }
                }
            }
        };

        *handles.turn_ctx.lock().await = None;
        let result = match turn_outcome {
            Ok(r) => r,
            Err(e) => break Err(e),
        };
        if let Some(notice) = result.stop_notice {
            let _ = event_tx.send(AgentEvent::TextDelta(notice.to_owned()));
        }
        if !result.ok {
            if cancel.load(Ordering::SeqCst) {
                if send_history {
                    handles.needs_history.store(false, Ordering::SeqCst);
                }
                if send_rules {
                    handles.needs_rules.store(false, Ordering::SeqCst);
                }
                break Ok(());
            }
            break Err(result
                .error
                .unwrap_or_else(|| "Claude Code turn failed.".to_string()));
        }
        if send_history {
            handles.needs_history.store(false, Ordering::SeqCst);
        }
        if send_rules {
            handles.needs_rules.store(false, Ordering::SeqCst);
        }

        if evidence_enabled()
            && followups < crate::evidence::MAX_FOLLOWUPS
            && !cancel.load(Ordering::SeqCst)
        {
            let decision = evidence_policy.inspect(&handles.evidence_dir, &evidence_turn);
            let problems = decision.problems;
            if !problems.is_empty() {
                followups += 1;
                let _ = event_tx.send(AgentEvent::TextDelta(format!(
                    "\n\n*oxi asked the agent for the missing evidence ({}).*\n\n",
                    problems.len()
                )));
                content_blocks = vec![json!({
                    "type": "text",
                    "text": format!(
                        "{}\n\n{}",
                        crate::evidence::PROMPT_PREFIX,
                        crate::evidence::followup_prompt(&problems)
                    ),
                })];
                continue;
            }
        }
        break Ok(());
    };

    *handles.workflow_tx.lock().await = None;
    handles.activity.touch();
    if evidence_ready {
        let mut policy = evidence_policy.clone();
        if effective_plan_mode {
            policy.mode = false.into();
        }
        let report = policy.inspect(&handles.evidence_dir, &evidence_turn).report;
        if report.requested || !report.is_empty() {
            let _ = event_tx.send(AgentEvent::Evidence(Box::new(report)));
        }
    }
    let _ = reply.send(final_result);
}

/// Show a turn Claude Code started on its own (a background command finished, a wake-up fired)
/// the way a prompted one is shown, without sending anything: ends with that cycle's `result`.
pub(super) async fn run_attach(
    handles: ClaudeHandles,
    req: super::AcpAttach,
    reply: oneshot::Sender<Result<(), String>>,
) {
    let super::AcpAttach {
        session_key,
        cwd,
        event_tx,
        mut approval_rx,
        approval_policy,
        mut bash_allowlist,
        mut allowed_tools,
        cancel,
        plan_mode,
    } = req;
    let _turn = handles.turn_lock.clone().lock_owned().await;
    handles.activity.touch();
    let command_line = handles
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .command_line
        .clone();
    let effective_plan_mode =
        plan_mode || handles.state.lock().unwrap_or_else(|e| e.into_inner()).mode == "plan";

    let _ = event_tx.send(AgentEvent::AgentStart);
    *handles.workflow_tx.lock().await = Some(event_tx.clone());
    for params in handles.held.drain() {
        let root = handles
            .session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let _ = event_tx.send(AgentEvent::Delegated { root, params });
    }

    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ClaudeControlReq>();
    let (done_tx, mut done_rx) = oneshot::channel::<ClaudeTurnResult>();
    let open = {
        let mut slot = handles.turn_ctx.lock().await;
        let mut ctx = ClaudeTurnCtx::new(
            &handles,
            event_tx.clone(),
            ctrl_tx,
            done_tx,
            session_key,
            command_line,
            cwd,
        );
        let open = replay_idle(&mut ctx, take_idle(&handles));
        // Nothing left running (the cycle was over, or a prompt already showed it): no turn.
        if open {
            *slot = Some(ctx);
        }
        open
    };

    if open {
        let mut auto_approve = false;
        let mut cancel_sent_at: Option<std::time::Instant> = None;
        let outcome = loop {
            tokio::select! {
                biased;
                done = &mut done_rx => break done.ok(),
                maybe_req = ctrl_rx.recv() => {
                    if let Some(creq) = maybe_req {
                        let current_mode = {
                            let st = handles.state.lock().unwrap_or_else(|e| e.into_inner());
                            if st.mode == "plan" {
                                st.restore_mode.clone()
                            } else {
                                Some(st.mode.clone())
                            }
                        };
                        handle_control_request(
                            &handles.stdin,
                            &event_tx,
                            &mut approval_rx,
                            approval_policy,
                            &mut bash_allowlist,
                            &mut allowed_tools,
                            effective_plan_mode,
                            current_mode.as_deref(),
                            &cancel,
                            &mut auto_approve,
                            creq,
                        )
                        .await;
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(150)) => {
                    if !handles.alive.load(Ordering::SeqCst) {
                        break None;
                    }
                    if let Some(sent_at) = cancel_sent_at {
                        if sent_at.elapsed() >= CANCEL_WAIT_LIMIT {
                            handles.alive.store(false, Ordering::SeqCst);
                            break None;
                        }
                    } else if cancel.load(Ordering::SeqCst) {
                        cancel_sent_at = Some(std::time::Instant::now());
                        let h = handles.clone();
                        tokio::spawn(async move {
                            let _ = control_request_within(
                                &h.stdin,
                                &h.next_id,
                                &h.pending_ctrl,
                                json!({ "subtype": "interrupt" }),
                                CANCEL_WAIT_LIMIT,
                            )
                            .await;
                        });
                    } else if handles.activity.quiet_for() >= ATTACH_QUIET_LIMIT {
                        break None;
                    }
                }
            }
        };
        *handles.turn_ctx.lock().await = None;
        if let Some(notice) = outcome.and_then(|r| r.stop_notice) {
            let _ = event_tx.send(AgentEvent::TextDelta(notice.to_owned()));
        }
    }
    *handles.workflow_tx.lock().await = None;
    handles.activity.touch();
    let _ = reply.send(Ok(()));
}

async fn sync_claude_plan_mode(handles: &ClaudeHandles, plan_mode: bool) -> bool {
    let target = {
        let mut st = handles.state.lock().unwrap_or_else(|e| e.into_inner());
        if plan_mode {
            if st.mode == "plan" {
                return true;
            }
            st.restore_mode = Some(st.mode.clone());
            Some("plan".to_owned())
        } else if st.mode == "plan" {
            st.restore_mode.take()
        } else {
            None
        }
    };
    let Some(target) = target else {
        return false;
    };
    let ok = control_request(
        &handles.stdin,
        &handles.next_id,
        &handles.pending_ctrl,
        json!({ "subtype": "set_permission_mode", "mode": target }),
    )
    .await
    .is_ok();
    if ok {
        let mut st = handles.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mode = target;
        st.publish();
    }
    ok
}

#[allow(clippy::too_many_arguments)]
async fn handle_control_request(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    event_tx: &StdSender<AgentEvent>,
    approval_rx: &mut StdReceiver<ApprovalDecision>,
    approval_policy: ApprovalPolicy,
    bash_allowlist: &mut Vec<String>,
    allowed_tools: &mut Vec<String>,
    plan_mode: bool,
    current_mode: Option<&str>,
    cancel: &Arc<AtomicBool>,
    auto_approve: &mut bool,
    req: ClaudeControlReq,
) {
    let subtype = req.request["subtype"].as_str().unwrap_or("");
    match subtype {
        "can_use_tool" => {
            let tool_name = req.request["tool_name"].as_str().unwrap_or("");
            let input = req
                .request
                .get("input")
                .cloned()
                .unwrap_or_else(|| json!({}));

            // 1) AskUserQuestion -> oxi elicitation form UI.
            if tool_name == "AskUserQuestion" {
                let questions = input["questions"].as_array().cloned().unwrap_or_default();
                if !questions.is_empty() {
                    let elicit_params = claude_questions_to_elicitation(&questions);
                    let _ = event_tx.send(AgentEvent::ElicitationRequest {
                        params: elicit_params,
                    });
                    let decision =
                        wait_decision(approval_rx, cancel, None, Some(&req.withdrawn)).await;
                    let _ = event_tx.send(AgentEvent::ApprovalResolved);
                    let resp = match elicitation_to_claude_answers(&questions, decision) {
                        Some(answers) => {
                            let mut updated = input.clone();
                            if let Some(obj) = updated.as_object_mut() {
                                obj.insert("answers".into(), answers);
                            }
                            json!({ "behavior": "allow", "updatedInput": updated })
                        }
                        None => {
                            json!({ "behavior": "deny", "message": "User cancelled the question." })
                        }
                    };
                    send_control_response(stdin, &req.request_id, resp).await;
                    return;
                }
            }

            // 2) Standard tool permission check.
            let (mapped_name, _kind, is_read_only) = map_claude_tool_name(tool_name);
            let oxi_name = oxi_mcp::oxi_tool_name(tool_name);
            let (effective_name, effective_args) = match oxi_name {
                Some(name) => {
                    if let Some(cmd_args) = crate::evidence::tools::command_args(name, &input) {
                        ("bash".to_owned(), cmd_args)
                    } else {
                        (name.to_owned(), input.clone())
                    }
                }
                None => (mapped_name, input.clone()),
            };

            // oxi's own tools ask per Settings > Agent > "Ask before oxi tools" (through
            // `requires_approval`); its read-only ones may run in plan mode.
            let (effective_policy, bypass_external) =
                effective_policy_for_mode(approval_policy, current_mode);
            let oxi_read_only = oxi_name.is_some_and(|tool| {
                tool == effective_name && crate::settings::oxi_tool_is_read_only(tool)
            });
            let bash_read_only = effective_name == "bash"
                && crate::agent::approval::bash_command_arg(&effective_args)
                    .is_some_and(crate::agent::approval::bash_command_is_read_only);
            let decision = if plan_mode
                && (is_claude_plan_file_edit(tool_name, &input) || bash_read_only)
            {
                Some(ApprovalDecision::Approve)
            } else if plan_mode && !is_read_only && !oxi_read_only && tool_name != "ExitPlanMode" {
                Some(ApprovalDecision::Deny)
            } else if *auto_approve
                || (bypass_external && oxi_name.is_none())
                || is_computer_use_tool(tool_name)
                || !effective_policy.requires_approval(&effective_name)
                || crate::agent::approval::tool_allowed(&effective_name, allowed_tools)
                || (effective_name == "bash"
                    && crate::agent::approval::bash_command_arg(&effective_args).is_some_and(|c| {
                        crate::agent::approval::bash_command_allowlisted(c, bash_allowlist)
                    }))
            {
                Some(ApprovalDecision::Approve)
            } else {
                let _ = event_tx.send(AgentEvent::ApprovalRequest {
                    name: effective_name.clone(),
                    args: Some(effective_args.clone()),
                });
                let d = wait_decision(approval_rx, cancel, None, Some(&req.withdrawn)).await;
                let _ = event_tx.send(AgentEvent::ApprovalResolved);
                d
            };

            let resp = match decision {
                Some(ApprovalDecision::Approve) => {
                    json!({ "behavior": "allow", "updatedInput": input })
                }
                Some(ApprovalDecision::ApproveRest) => {
                    *auto_approve = true;
                    json!({ "behavior": "allow", "updatedInput": input })
                }
                Some(ApprovalDecision::AllowPrefix(prefix)) => {
                    bash_allowlist.push(prefix);
                    json!({ "behavior": "allow", "updatedInput": input })
                }
                Some(ApprovalDecision::AllowTool(tool)) => {
                    allowed_tools.push(tool);
                    json!({ "behavior": "allow", "updatedInput": input })
                }
                Some(ApprovalDecision::Deny | ApprovalDecision::Elicitation(_)) => {
                    let msg = if plan_mode {
                        PLAN_MODE_REFUSAL
                    } else {
                        "Denied by user."
                    };
                    json!({ "behavior": "deny", "message": msg })
                }
                None => {
                    json!({ "behavior": "deny", "message": "Cancelled by user.", "interrupt": true })
                }
            };
            send_control_response(stdin, &req.request_id, resp).await;
        }
        "elicitation" => {
            let mut params = req.request.clone();
            if params.get("mode").is_none() {
                params["mode"] = json!("form");
            }
            let _ = event_tx.send(AgentEvent::ElicitationRequest { params });
            let decision = wait_decision(approval_rx, cancel, None, Some(&req.withdrawn)).await;
            let _ = event_tx.send(AgentEvent::ApprovalResolved);
            let resp = crate::agent::elicitation::response(decision);
            send_control_response(stdin, &req.request_id, resp).await;
        }
        other => {
            let _ = write_line(
                stdin,
                &json!({
                    "type": "control_response",
                    "response": {
                        "subtype": "error",
                        "request_id": req.request_id,
                        "error": format!("Unsupported control request subtype: {other}"),
                    }
                }),
            )
            .await;
        }
    }
}

async fn send_control_response(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    request_id: &str,
    response: Value,
) {
    let _ = write_line(
        stdin,
        &json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": response,
            }
        }),
    )
    .await;
}

async fn control_request(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    next_id: &Arc<AtomicI64>,
    pending: &PendingControl,
    request: Value,
) -> Result<Value, String> {
    let (_, rx) = send_control(stdin, next_id, pending, request).await?;
    match rx.await {
        Ok(r) => r,
        Err(_) => Err("Claude Code closed the connection.".to_string()),
    }
}

/// [`control_request`] bounded by `limit`; on timeout the pending slot is dropped so an
/// unanswered request does not keep the connection looking busy to the idle reaper.
async fn control_request_within(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    next_id: &Arc<AtomicI64>,
    pending: &PendingControl,
    request: Value,
    limit: Duration,
) -> Result<Value, String> {
    let (id, rx) = send_control(stdin, next_id, pending, request).await?;
    match tokio::time::timeout(limit, rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => Err("Claude Code closed the connection.".to_string()),
        Err(_) => {
            pending.lock().await.remove(&id);
            Err("Claude Code did not answer in time.".to_string())
        }
    }
}

async fn send_control(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    next_id: &Arc<AtomicI64>,
    pending: &PendingControl,
    request: Value,
) -> Result<(String, oneshot::Receiver<Result<Value, String>>), String> {
    let id = format!("oxi_ctrl_{}", next_id.fetch_add(1, Ordering::SeqCst));
    let (tx, rx) = oneshot::channel();
    pending.lock().await.insert(id.clone(), tx);
    if let Err(e) = write_line(
        stdin,
        &json!({
            "type": "control_request",
            "request_id": id,
            "request": request,
        }),
    )
    .await
    {
        pending.lock().await.remove(&id);
        return Err(e);
    }
    Ok((id, rx))
}

/// Take the frames held between turns, which also settles their announcement.
fn take_idle(handles: &ClaudeHandles) -> Vec<Value> {
    let held: Vec<Value> = handles
        .idle
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain(..)
        .collect();
    autonomous::claim(handles.held.session_key());
    held
}

/// Keep the connection's running background commands current, so the chat shows it waits on
/// them after the turn ended. Returns `true` when one finished.
fn track_background_task(
    msg: &Value,
    activity: &reaper::Activity,
    tasks: &mut HashMap<String, String>,
) -> bool {
    match msg["subtype"].as_str() {
        Some("task_started") if msg["is_backgrounded"].as_bool() == Some(true) => {
            if let (Some(task), Some(tool)) = (
                msg["task_id"].as_str().filter(|s| !s.is_empty()),
                msg["tool_use_id"].as_str().filter(|s| !s.is_empty()),
            ) {
                tasks.insert(task.to_owned(), tool.to_owned());
                activity.add_background_tools(vec![reaper::BackgroundTool {
                    tool_call_id: tool.to_owned(),
                    label: msg["description"].as_str().unwrap_or("").trim().to_owned(),
                    started_at: std::time::Instant::now(),
                }]);
            }
            false
        }
        Some("task_notification") => {
            let tool = msg["task_id"]
                .as_str()
                .and_then(|task| tasks.remove(task))
                .or_else(|| msg["tool_use_id"].as_str().map(str::to_owned));
            tool.is_some_and(|tool| activity.finish_background_tool(&tool))
        }
        // The full list of running tasks: anything missing ended (e.g. stopped with TaskStop).
        Some("background_tasks_changed") => {
            let running: std::collections::HashSet<&str> = msg["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t["task_id"].as_str())
                .collect();
            let mut finished = false;
            tasks.retain(|task, tool| {
                let keep = running.contains(task.as_str());
                if !keep {
                    finished |= activity.finish_background_tool(tool);
                }
                keep
            });
            finished
        }
        _ => false,
    }
}

async fn read_loop(
    stdout: tokio::process::ChildStdout,
    pending_ctrl: PendingControl,
    turn_ctx: Arc<AsyncMutex<Option<ClaudeTurnCtx>>>,
    alive: Arc<AtomicBool>,
    activity: Arc<reaper::Activity>,
    session_id: Arc<Mutex<String>>,
    idle: (IdleQueue, String),
) {
    let (idle, session_key) = idle;
    // Background task id -> the tool call that started it.
    let mut tasks: HashMap<String, String> = HashMap::new();
    let mut lines = BufReader::new(stdout).lines();
    let mut chunks = String::new();
    let mut chunk_count = 0usize;
    let flush_chunks = |chunks: &mut String, count: &mut usize| {
        if *count > 0 {
            activity_log::log(
                ActivityKind::Acp,
                format!("← claude · {count} stream events"),
                &*chunks,
            );
            chunks.clear();
            *count = 0;
        }
    };

    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let msg_type = msg["type"].as_str().unwrap_or("");
        if activity_log::is_enabled() {
            if msg_type == "stream_event" {
                chunks.push_str(&line);
                chunks.push('\n');
                chunk_count += 1;
            } else {
                flush_chunks(&mut chunks, &mut chunk_count);
                let title = match msg["subtype"].as_str() {
                    Some(sub) => format!("← claude {msg_type}/{sub}"),
                    None => format!("← claude {msg_type}"),
                };
                activity_log::log_json(ActivityKind::Acp, title, &msg);
            }
        }
        activity.touch();

        if let Some(sid) = msg["session_id"].as_str().filter(|s| !s.is_empty()) {
            let mut slot = session_id.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_empty() {
                *slot = sid.to_owned();
            }
        }

        match msg_type {
            "control_response" => {
                let resp = &msg["response"];
                let rid = resp["request_id"].as_str().unwrap_or("");
                if let Some(tx) = pending_ctrl.lock().await.remove(rid) {
                    if resp["subtype"].as_str() == Some("error") {
                        let err = resp["error"]
                            .as_str()
                            .unwrap_or("Claude control request failed")
                            .to_owned();
                        let _ = tx.send(Err(err));
                    } else {
                        let _ = tx.send(Ok(resp.get("response").cloned().unwrap_or(Value::Null)));
                    }
                }
            }
            "keep_alive" => {}
            _ => {
                let mut slot = turn_ctx.lock().await;
                match slot.as_mut() {
                    Some(ctx) => route(ctx, &msg),
                    None => hold_idle(&idle, &session_key, &msg),
                }
            }
        }
        // After routing: a finished task is held for the turn that shows it before the UI
        // stops showing the command as running.
        if msg_type == "system" && track_background_task(&msg, &activity, &mut tasks) {
            autonomous::wake();
        }
    }

    flush_chunks(&mut chunks, &mut chunk_count);
    alive.store(false, Ordering::SeqCst);
    let mut p = pending_ctrl.lock().await;
    for (_, tx) in p.drain() {
        let _ = tx.send(Err("Claude Code closed the connection.".to_string()));
    }
    drop(p);
    if let Some(ctx) = turn_ctx.lock().await.as_mut()
        && let Some(done) = ctx.done_tx.take()
    {
        let _ = done.send(ClaudeTurnResult {
            ok: false,
            error: crate::router::quota::turn_error(
                ctx.last_error.take(),
                Some("Claude Code closed the connection.".into()),
            ),
            stop_notice: None,
        });
    }
}
