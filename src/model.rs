//! Domain types and pure helpers (no egui).

use serde::{Deserialize, Serialize};

pub mod delegated;
mod tool;
pub use tool::{
    ToolLocation, ToolMetadata, ToolStatus, ToolUpdate, apply_tool_update, merge_tool_update,
};

use crate::settings::{AppSettings, LlmProviderKind, ProviderConfig};

/// Provider/model choices that belong to one chat rather than to the application globally.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfig {
    pub provider: LlmProviderKind,
    pub model_id: String,
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub context_window: Option<usize>,
    /// Set on an orchestrator worker's chat: its lead chat's agent session key (see
    /// `crate::orchestrator`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// Access assigned by the lead, enforced again when each turn starts.
    #[serde(default)]
    pub worker_access: crate::orchestrator::Access,
}

impl SessionConfig {
    pub fn from_provider(config: &ProviderConfig) -> Self {
        Self {
            provider: config.provider,
            model_id: config.model_id.clone(),
            effort: config.effort.clone(),
            context_window: config.context_window,
            lead: None,
            worker_access: Default::default(),
        }
    }

    pub fn keep_worker_role(&mut self, previous: Option<&Self>) {
        if let Some(worker) = previous.filter(|c| c.lead.is_some()) {
            self.lead.clone_from(&worker.lead);
            self.worker_access = worker.worker_access;
        }
    }

    pub fn effective_config(&self, settings: &AppSettings) -> ProviderConfig {
        if self.provider == LlmProviderKind::Orchestrator {
            return crate::orchestrator::lead_config(settings);
        }
        let mut cfg = settings.provider(self.provider).clone();
        self.copy_model_to(&mut cfg);
        cfg
    }

    fn copy_model_to(&self, config: &mut ProviderConfig) {
        config.model_id.clone_from(&self.model_id);
        config.effort.clone_from(&self.effort);
        config.context_window = self.context_window;
    }

    pub fn apply_to_settings(&self, settings: &mut AppSettings) {
        settings.active_provider = self.provider;
        self.copy_model_to(settings.provider_mut(self.provider));
    }
}

/// Which provider/model answered an assistant turn: the Router's pick and why, or (`direct`) the
/// one chosen in the composer. Persisted with the message so the explanation survives a reload,
/// the next turn can stay on the same model, and an agent resuming its own session knows which
/// turns it missed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RouteNote {
    pub provider: LlmProviderKind,
    pub model: String,
    #[serde(default)]
    pub effort: String,
    /// `light` / `standard` / `heavy`.
    #[serde(default)]
    pub tier: String,
    /// Kind of task (`chat`, `code`, …; see `router::bench::TaskKind`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task: String,
    /// Strategy label at decision time.
    #[serde(default)]
    pub strategy: String,
    /// One or two sentences: the task signals and why this candidate won.
    #[serde(default)]
    pub reason: String,
    /// Runner-up and skipped candidates, for the hover details.
    #[serde(default)]
    pub alternatives: Vec<String>,
    /// Set when this route replaced a provider that failed mid-turn (rate limit / quota).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failover_from: Option<String>,
    /// All providers interrupted during this reply, retained across multiple switches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interrupted_providers: Vec<LlmProviderKind>,
    /// Chosen in the composer rather than by the Router.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
}

impl RouteNote {
    /// A turn sent to the provider picked in the composer.
    pub fn direct(provider: LlmProviderKind, model: &str, effort: &str) -> Self {
        Self {
            provider,
            model: model.to_string(),
            effort: effort.to_string(),
            tier: String::new(),
            task: String::new(),
            strategy: String::new(),
            reason: String::new(),
            alternatives: Vec::new(),
            failover_from: None,
            interrupted_providers: Vec::new(),
            direct: true,
        }
    }
}

/// Provider-native conversation cache. The transcript remains the source of truth; this cache is
/// reused only when its stable fingerprint matches the complete current request environment.
#[derive(Clone, Debug)]
pub struct WireCache {
    pub fingerprint: String,
    pub messages: Vec<serde_json::Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MsgRole {
    User,
    Assistant,
}

/// User message attachment; pasted text remains separate from the visible prompt.
#[derive(Clone)]
pub enum UserAttachment {
    Image { mime: String, data: Vec<u8> },
    Text { name: String, text: String },
}

/// The last non-empty answer text of an assistant run, trimmed.
pub fn last_answer(run: &[ChatMessage]) -> Option<&str> {
    run.iter()
        .rev()
        .flat_map(|m| m.blocks.iter().rev())
        .find_map(|b| match b {
            AssistantBlock::Answer(text) if !text.trim().is_empty() => Some(text.trim()),
            _ => None,
        })
}

/// Whether an assistant run ended on the error note oxi appends when a turn fails.
pub fn reply_failed(run: &[ChatMessage]) -> bool {
    last_answer(run).is_some_and(|text| {
        text.starts_with("[Error]")
            || text.starts_with("[Send error]")
            || text.contains("\n[Error] ")
    })
}

impl ChatMessage {
    /// Synthetic [`MsgRole::User`] message generated by oxi to hand worker or delegated task
    /// results back to the lead/parent agent. Rendered as a collapsible system card rather than
    /// a user bubble.
    pub fn is_system_report(&self) -> bool {
        self.role == MsgRole::User && crate::delegation::is_report_message(&self.text)
    }

    /// Complete text sent to text-only providers and compaction, including pasted files.
    pub fn user_prompt_text(&self) -> String {
        let mut text = self.text.clone();
        for attachment in &self.attachments {
            if let UserAttachment::Text {
                name,
                text: content,
            } = attachment
            {
                text.push_str(&format!("\n\n[Attached text: {name}]\n{content}"));
            }
        }
        text
    }
}

/// Segments streamed from the provider loop (`thinking_*` / `text_*` / tool events).
#[derive(Clone)]
pub enum AssistantBlock {
    /// Extended reasoning (`thinking_delta`); shown in a collapsible, distinct from the answer.
    Thinking(String),
    /// Main reply (`text_delta`); rendered as Markdown.
    Answer(String),
    /// Tool run keyed by provider/tool-call id.
    Tool {
        tool_call_id: String,
        name: String,
        /// JSON args from `tool_execution_start` (truncated for display).
        args_summary: Option<String>,
        /// Cumulative output from pi (partial updates replace this).
        output: String,
        /// Unified diff for edit-like tools when provided in `result.details.diff`.
        diff: Option<String>,
        is_error: Option<bool>,
        full_output_path: Option<String>,
        output_truncated: bool,
        metadata: Option<Box<ToolMetadata>>,
    },
}

/// Workspace snapshots (git tree ids) taken right before and after one assistant turn, so the
/// turn's file changes can be reviewed and reverted. Persisted with the message; equal trees
/// record a turn that changed nothing (one without this had no snapshot taken).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnChanges {
    /// Work tree of the repository the trees were written to.
    pub repo: String,
    pub before: String,
    pub after: String,
    /// The files that differ, with line counts, computed when the turn's snapshot was taken.
    /// Missing for turns saved before oxi stored it; those are diffed when shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<crate::git::CompareFile>>,
}

pub fn new_message_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

#[derive(Clone)]
pub struct ChatMessage {
    pub msg_id: String,
    /// UTC Unix microseconds. Legacy messages use their ordinal near the epoch.
    pub created_at: i64,
    pub role: MsgRole,
    /// User message only.
    pub text: String,
    /// `true` for a synthetic [`MsgRole::User`] message holding an LLM-generated summary of
    /// earlier turns (context compaction). Rendered as a distinct "Conversation summary" card
    /// and sent to the model with a summary preamble. Older builds that don't know the flag
    /// load it as a plain user message (graceful degradation).
    pub is_summary: bool,
    /// User only: images and similar (empty for assistant).
    pub attachments: Vec<UserAttachment>,
    /// Assistant only: ordered thinking / answer / tool segments.
    pub blocks: Vec<AssistantBlock>,
    /// Assistant message still receiving stream.
    pub streaming: bool,
    /// Assistant only: wall-clock time this message started streaming. Not persisted
    /// (session save/load never touches this field), so history loaded from disk has
    /// `None` here. Used to show a live "Working for..." timer.
    pub started_at: Option<std::time::Instant>,
    /// Assistant only: elapsed time frozen once streaming finishes, for the collapsed
    /// "Worked for Xm Ys" summary. Set once by [`ChatMessage::finish_streaming`].
    pub worked_duration: Option<std::time::Duration>,
    /// Assistant only: the Router's choice for this turn (`None` for a directly chosen model).
    pub route: Option<Box<RouteNote>>,
    /// Assistant only: what the turn changed in the workspace, when a snapshot was possible.
    pub changes: Option<Box<TurnChanges>>,
    /// Assistant only: before/after captures, checks and claims the turn proved.
    pub evidence: Option<Box<crate::evidence::EvidenceReport>>,
}

impl ChatMessage {
    /// Marks the message as done streaming and freezes [`ChatMessage::worked_duration`]
    /// from [`ChatMessage::started_at`] (a no-op if already frozen).
    pub fn finish_streaming(&mut self) {
        self.finish_streaming_preserving_tools(&std::collections::HashSet::new());
    }

    /// Like [`Self::finish_streaming`], but keeps tool calls in `active_tool_ids` in their
    /// running state (e.g. an ACP background command that outlived `end_turn` and will report
    /// completion in a later autonomous wakeup).
    pub fn finish_streaming_preserving_tools(
        &mut self,
        active_tool_ids: &std::collections::HashSet<String>,
    ) {
        self.streaming = false;
        for block in &mut self.blocks {
            if let AssistantBlock::Tool {
                tool_call_id,
                metadata: Some(meta),
                ..
            } = block
                && !active_tool_ids.contains(tool_call_id)
            {
                meta.interrupt_if_unfinished();
            }
        }
        if self.worked_duration.is_none() {
            self.worked_duration = Some(self.started_at.map(|t| t.elapsed()).unwrap_or_default());
        }
    }

    /// A sent prompt.
    pub fn user(text: &str, attachments: &[UserAttachment]) -> Self {
        Self {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            text: text.to_string(),
            is_summary: false,
            attachments: attachments.to_vec(),
            blocks: vec![],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        }
    }

    /// The empty reply a turn streams into.
    pub fn streaming_assistant(route: Option<Box<RouteNote>>) -> Self {
        Self {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::Assistant,
            text: String::new(),
            is_summary: false,
            attachments: vec![],
            blocks: vec![],
            streaming: true,
            started_at: Some(std::time::Instant::now()),
            worked_duration: None,
            route,
            changes: None,
            evidence: None,
        }
    }

    /// `TextStart`: open a new answer segment unless an empty one is already waiting.
    pub fn begin_text_block(&mut self) {
        if let Some(AssistantBlock::Answer(s)) = self.blocks.last()
            && s.is_empty()
        {
            return;
        }
        self.blocks.push(AssistantBlock::Answer(String::new()));
    }

    /// Append to the current answer segment (also used for error notes).
    pub fn append_answer(&mut self, delta: &str) {
        match self.blocks.last_mut() {
            Some(AssistantBlock::Answer(s)) => s.push_str(delta),
            _ => self.blocks.push(AssistantBlock::Answer(delta.to_string())),
        }
    }

    pub fn append_thinking(&mut self, delta: &str) {
        // TextStart creates an empty Answer before any SSE deltas; reasoning often streams first.
        // Keep Thinking before that placeholder so the collapsible block is not hidden after an empty answer.
        if let Some(AssistantBlock::Thinking(s)) = self.blocks.last_mut() {
            s.push_str(delta);
            return;
        }
        if matches!(self.blocks.last(), Some(AssistantBlock::Answer(s)) if s.is_empty()) {
            let n = self.blocks.len();
            if n >= 2 {
                let i = n - 2;
                if let AssistantBlock::Thinking(s) = &mut self.blocks[i] {
                    s.push_str(delta);
                    return;
                }
            }
            if let Some(empty) = self.blocks.pop() {
                self.blocks
                    .push(AssistantBlock::Thinking(delta.to_string()));
                self.blocks.push(empty);
            }
            return;
        }
        self.blocks
            .push(AssistantBlock::Thinking(delta.to_string()));
    }

    /// Drop the partial text/thinking of the round being retried after a mid-stream
    /// failure, so the regenerated round is not shown twice. Tool blocks from
    /// completed rounds are kept; in-flight tools (early `ToolStart` before args
    /// finished / execution began) are dropped so they don't linger as ghost pills.
    pub fn reset_streaming_tail(&mut self) {
        if !self.streaming {
            return;
        }
        while matches!(
            self.blocks.last(),
            Some(
                AssistantBlock::Answer(_)
                    | AssistantBlock::Thinking(_)
                    | AssistantBlock::Tool { is_error: None, .. }
            )
        ) {
            self.blocks.pop();
        }
    }

    /// `ToolStart`: add a tool block, or fill in the args of the one already started.
    pub fn start_tool(
        &mut self,
        name: &str,
        tool_call_id: Option<&str>,
        args: Option<&serde_json::Value>,
    ) {
        let id = tool_call_id.unwrap_or("").to_string();
        let args_summary = args.map(|a| {
            // The scratchpad pill needs only the mode, not the potentially large global notes.
            if name == "scratchpad" {
                return serde_json::json!({"mode": a.get("mode")}).to_string();
            }
            let s = a.to_string();
            // Edit/write arguments are also the live diff preview. Keep enough of them for the
            // UI to parse the replacement while the filesystem operation runs; other tools only
            // need a compact one-line summary.
            // The checklist panel rebuilds `todo_write` lists from here, so keep them whole too.
            let limit = if name.eq_ignore_ascii_case("edit")
                || name.eq_ignore_ascii_case("write")
                || name == "todo_write"
            {
                crate::agent::tools::MAX_TOOL_OUTPUT_CHARS
            } else {
                800
            };
            s.chars().take(limit).collect::<String>()
        });
        // Providers may emit an early ToolStart (name+id, args still streaming) and a
        // second ToolStart with full args right before execution. Update the existing
        // block's summary instead of creating a duplicate pill.
        if !id.is_empty() {
            for b in self.blocks.iter_mut().rev() {
                if let AssistantBlock::Tool {
                    tool_call_id: tid,
                    args_summary: existing,
                    ..
                } = b
                    && tid == &id
                {
                    if args_summary.is_some() {
                        *existing = args_summary;
                    }
                    return;
                }
            }
        } else if let Some(AssistantBlock::Tool {
            name: n,
            output,
            args_summary: existing,
            ..
        }) = self.blocks.last_mut()
            && n == name
            && output.is_empty()
        {
            if args_summary.is_some() {
                *existing = args_summary;
            }
            return;
        }
        self.blocks.push(AssistantBlock::Tool {
            tool_call_id: id,
            name: name.to_string(),
            args_summary,
            output: String::new(),
            diff: None,
            is_error: None,
            full_output_path: None,
            output_truncated: false,
            metadata: None,
        });
    }

    /// `ToolEnd`: record the result of the matching (or, without an id, the latest) tool.
    pub fn finish_tool(
        &mut self,
        tool_call_id: Option<&str>,
        is_error: Option<bool>,
        full_output_path: Option<String>,
        diff: Option<String>,
    ) {
        let tid = tool_call_id.unwrap_or("");
        for b in self.blocks.iter_mut().rev() {
            if let AssistantBlock::Tool {
                tool_call_id: id,
                diff: d,
                is_error: ie,
                full_output_path: fp,
                ..
            } = b
                && (tid.is_empty() || id == tid)
            {
                *d = diff;
                *ie = is_error;
                *fp = full_output_path;
                return;
            }
        }
    }
}

/// Starts every [`ChatId::unsaved_key`] of this run.
fn unsaved_prefix() -> &'static str {
    static PREFIX: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PREFIX.get_or_init(|| format!("mem:{:016x}:", rand::random::<u64>()))
}

/// One chat for the life of the process. Unlike its row index it stays put while chats are
/// added or removed around it, and unlike its session file it exists before the first message.
/// Never saved: each run hands out new ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChatId(u64);

impl ChatId {
    /// An id no other chat of this process has.
    pub fn fresh() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    /// The id as a number: a new chat's tab names it this way (`layout::ChatRef::InMemory`).
    pub fn raw(self) -> u64 {
        self.0
    }

    /// Names the chat while it has no session file, to its agent and in what the agent sends
    /// back. No other chat, of this run or another, ever has the same one.
    pub fn unsaved_key(self) -> String {
        format!("{}{}", unsaved_prefix(), self.0)
    }

    /// The chat an [`Self::unsaved_key`] of this run names.
    pub fn from_unsaved_key(key: &str) -> Option<Self> {
        key.strip_prefix(unsaved_prefix())?.parse().ok().map(Self)
    }
}

/// Link from an Assistant chapter to the chapter that preceded it after a rotation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterLink {
    pub id: String,
    pub title: String,
    pub rotated_at: i64,
}

pub struct Session {
    /// Identifies this chat in per-chat state kept outside it (see [`ChatId`]).
    pub chat_id: ChatId,
    /// Provider-owned child conversations, saved with their parent rather than independent agents.
    pub delegated: delegated::DelegatedChats,
    pub title: String,
    pub messages: Vec<ChatMessage>,
    /// Provider/model choices pinned to this chat. Legacy sessions without this metadata inherit
    /// the current application selection once, then persist it on their next save.
    pub config: Option<SessionConfig>,
    /// Local session file when persistence is enabled.
    pub session_file: Option<String>,
    /// `true` once this tab's transcript was loaded from disk or created locally in-memory.
    pub messages_loaded: bool,
    /// Per-session composer text (swapped in/out when switching tabs).
    pub input_text: String,
    /// Per-session staged image attachments.
    pub pending_images: Vec<(String, Vec<u8>)>,
    pub pending_texts: Vec<UserAttachment>,
    /// Last activity: file mtime at load time, bumped to `now` on every save.
    /// Drives the relative "6h" age label on sidebar rows.
    pub modified: std::time::SystemTime,
    /// Measured chars-per-token from the most recent provider `Usage` event
    /// (estimated prompt chars ÷ reported prompt tokens), clamped to `[2.0, 6.0]`. In-memory
    /// only (not persisted), used to calibrate the context trim budget and the composer
    /// context indicator. `None` until the first turn reports usage.
    pub chars_per_token: Option<f32>,
    /// Context occupancy last reported by an ACP agent for this chat: provider, tokens in use,
    /// window size. In-memory only; the composer indicator prefers it over oxi's estimate.
    pub agent_context: Option<(LlmProviderKind, u64, u64)>,
    /// Derived, dispensable provider-native history persisted for prompt-cache hits. The
    /// transcript in `messages` is authoritative and can rebuild this cache at any time.
    pub wire_cache: Option<WireCache>,
    /// The session file's mtime when this process last read or wrote it. A different mtime
    /// on disk means another oxi process (the `oxi headless` daemon editors share) changed it.
    pub disk_mtime: Option<std::time::SystemTime>,
    /// Previous Assistant chapter metadata after a chapter rotation (UI-only continuity;
    /// never concatenated into `messages`).
    pub previous_chapter: Option<ChapterLink>,
}

pub fn make_session_title(text: &str) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        "New chat".to_string()
    } else {
        normalized
    }
}

/// Assistant message has nothing to render yet (no text, no tool I/O).
/// While `streaming` is true, any tool call in flight counts as content so Worked / Explored can appear.
pub fn assistant_is_effectively_empty(blocks: &[AssistantBlock], streaming: bool) -> bool {
    if streaming
        && blocks
            .iter()
            .any(|b| matches!(b, AssistantBlock::Tool { .. }))
    {
        return false;
    }
    blocks.iter().all(|b| match b {
        AssistantBlock::Thinking(s) | AssistantBlock::Answer(s) => s.trim().is_empty(),
        AssistantBlock::Tool {
            output,
            diff,
            metadata,
            ..
        } => {
            metadata.is_none()
                && output.trim().is_empty()
                && diff
                    .as_deref()
                    .is_none_or(|diff_text| diff_text.trim().is_empty())
        }
    })
}

/// Tools that produce edits/diffs or are the `edit` tool end an "explore" run (Cursor-style).
pub fn tool_breaks_explore_cluster(block: &AssistantBlock) -> bool {
    matches!(
        block,
        AssistantBlock::Tool { name, diff, .. }
            if matches!(
                name.to_ascii_lowercase().as_str(),
                "edit" | "write" | "delete" | "move" | "mkdir"
            ) || diff
                    .as_deref()
                    .is_some_and(|diff_text| !diff_text.trim().is_empty())
    )
}

pub fn is_explore_groupable_tool(block: &AssistantBlock) -> bool {
    matches!(block, AssistantBlock::Tool { .. } if !tool_breaks_explore_cluster(block))
}

#[derive(Debug, Clone)]
pub enum AssistantBlockGroup {
    Thinking(Vec<usize>),
    Answer(usize),
    ExploringTools {
        range_start: usize,
        range_end: usize,
    },
    Tool(usize),
}

/// Group assistant blocks for rendering: merges 3+ consecutive explore tools (possibly separated by
/// thinking segments or empty answers) into [`AssistantBlockGroup::ExploringTools`].
pub fn build_assistant_block_groups(blocks: &[AssistantBlock]) -> Vec<AssistantBlockGroup> {
    let mut i = 0;
    let mut out = Vec::new();
    while i < blocks.len() {
        if matches!(
            &blocks[i],
            AssistantBlock::Thinking(_) | AssistantBlock::Tool { .. }
        ) {
            let cluster_start = i;
            let mut j = i;
            let mut tool_indices = Vec::new();
            while j < blocks.len() {
                match &blocks[j] {
                    AssistantBlock::Thinking(_) => j += 1,
                    AssistantBlock::Tool { .. } if tool_breaks_explore_cluster(&blocks[j]) => break,
                    AssistantBlock::Tool { .. } if is_explore_groupable_tool(&blocks[j]) => {
                        tool_indices.push(j);
                        j += 1;
                    }
                    AssistantBlock::Answer(text) if text.trim().is_empty() => j += 1,
                    _ => break,
                }
            }
            if tool_indices.len() >= 3 {
                out.push(AssistantBlockGroup::ExploringTools {
                    range_start: cluster_start,
                    range_end: j,
                });
                i = j;
                continue;
            }
        }

        match &blocks[i] {
            AssistantBlock::Thinking(_) => {
                let start = i;
                while i < blocks.len() && matches!(blocks[i], AssistantBlock::Thinking(_)) {
                    i += 1;
                }
                out.push(AssistantBlockGroup::Thinking((start..i).collect()));
            }
            AssistantBlock::Answer(_) => {
                out.push(AssistantBlockGroup::Answer(i));
                i += 1;
            }
            AssistantBlock::Tool { .. } => {
                out.push(AssistantBlockGroup::Tool(i));
                i += 1;
            }
        }
    }
    out
}

pub fn concat_thinking_blocks(blocks: &[AssistantBlock], indices: &[usize]) -> String {
    let mut s = String::new();
    for &i in indices {
        if let AssistantBlock::Thinking(t) = &blocks[i] {
            // Agents often open a reasoning chunk with blank lines (Codex summaries start
            // "\n\n**Title**"); untrimmed they render as empty rows at the top of the body.
            let t = t.trim();
            if t.is_empty() {
                continue;
            }
            if !s.is_empty() {
                s.push_str("\n\n");
            }
            s.push_str(t);
        }
    }
    s
}

/// Apply tool output to the last assistant message blocks (same routing as live RPC).
pub fn set_tool_output_on_blocks(
    blocks: &mut Vec<AssistantBlock>,
    tool_call_id: Option<&str>,
    text: &str,
    truncated: bool,
) {
    if let Some(id) = tool_call_id
        && !id.is_empty()
    {
        for b in blocks.iter_mut() {
            if let AssistantBlock::Tool {
                tool_call_id: tid,
                output,
                output_truncated,
                ..
            } = b
                && tid == id
            {
                *output = text.to_string();
                *output_truncated = truncated;
                return;
            }
        }
    }
    if tool_call_id.is_none_or(str::is_empty)
        && let Some(AssistantBlock::Tool {
            output,
            output_truncated,
            ..
        }) = blocks.last_mut()
    {
        *output = text.to_string();
        *output_truncated = truncated;
        return;
    }
    blocks.push(AssistantBlock::Tool {
        tool_call_id: tool_call_id.unwrap_or("").to_string(),
        name: "tool".to_string(),
        args_summary: None,
        output: text.to_string(),
        diff: None,
        is_error: None,
        full_output_path: None,
        output_truncated: truncated,
        metadata: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(id: &str, name: &str) -> AssistantBlock {
        AssistantBlock::Tool {
            tool_call_id: id.to_string(),
            name: name.to_string(),
            args_summary: None,
            output: String::new(),
            diff: None,
            is_error: None,
            full_output_path: None,
            output_truncated: false,
            metadata: None,
        }
    }

    #[test]
    fn build_assistant_block_groups_empty() {
        assert!(build_assistant_block_groups(&[]).is_empty());
    }

    #[test]
    fn build_assistant_block_groups_two_tools_stay_individual() {
        let blocks = vec![tool("a", "read"), tool("b", "bash")];
        let g = build_assistant_block_groups(&blocks);
        assert_eq!(g.len(), 2);
        assert!(matches!(&g[0], AssistantBlockGroup::Tool(0)));
        assert!(matches!(&g[1], AssistantBlockGroup::Tool(1)));
    }

    #[test]
    fn build_assistant_block_groups_three_tools_become_exploring() {
        let blocks = vec![tool("a", "read"), tool("b", "bash"), tool("c", "grep")];
        let g = build_assistant_block_groups(&blocks);
        assert_eq!(g.len(), 1);
        match &g[0] {
            AssistantBlockGroup::ExploringTools {
                range_start,
                range_end,
            } => {
                assert_eq!(*range_start, 0);
                assert_eq!(*range_end, 3);
            }
            _ => panic!("expected ExploringTools group"),
        }
    }

    #[test]
    fn build_assistant_block_groups_exploring_skips_thinking_between_tools() {
        let blocks = vec![
            tool("a", "read"),
            AssistantBlock::Thinking("reasoning".into()),
            tool("b", "bash"),
            tool("c", "grep"),
        ];
        let g = build_assistant_block_groups(&blocks);
        assert_eq!(g.len(), 1);
        match &g[0] {
            AssistantBlockGroup::ExploringTools {
                range_start,
                range_end,
            } => {
                assert_eq!(*range_start, 0);
                assert_eq!(*range_end, 4);
            }
            _ => panic!("expected ExploringTools group"),
        }
    }

    #[test]
    fn build_assistant_block_groups_diff_tool_breaks_exploring() {
        let mut edit = tool("c", "edit");
        if let AssistantBlock::Tool { diff, .. } = &mut edit {
            *diff = Some("+1 new".into());
        }
        let blocks = vec![tool("a", "read"), tool("b", "bash"), edit];
        let g = build_assistant_block_groups(&blocks);
        assert_eq!(g.len(), 3);
        assert!(matches!(&g[0], AssistantBlockGroup::Tool(0)));
        assert!(matches!(&g[1], AssistantBlockGroup::Tool(1)));
        assert!(matches!(&g[2], AssistantBlockGroup::Tool(2)));
    }

    #[test]
    fn set_tool_output_routes_by_id() {
        let mut blocks = vec![tool("call_1", "bash"), tool("call_2", "bash")];
        set_tool_output_on_blocks(&mut blocks, Some("call_2"), "out", false);
        match &blocks[1] {
            AssistantBlock::Tool { output, .. } => assert_eq!(output, "out"),
            _ => panic!(),
        }
    }

    #[test]
    fn unknown_output_id_does_not_overwrite_another_tool() {
        let mut blocks = vec![tool("a", "read")];
        set_tool_output_on_blocks(&mut blocks, Some("b"), "second", false);
        assert_eq!(blocks.len(), 2);
        assert!(matches!(&blocks[0], AssistantBlock::Tool { output, .. } if output.is_empty()));
        assert!(
            matches!(&blocks[1], AssistantBlock::Tool { tool_call_id, output, .. } if tool_call_id == "b" && output == "second")
        );
    }

    #[test]
    fn set_tool_output_falls_back_to_last_block() {
        let mut blocks = vec![tool("call_1", "read")];
        set_tool_output_on_blocks(&mut blocks, None, "fallback", false);
        match &blocks[0] {
            AssistantBlock::Tool { output, .. } => assert_eq!(output, "fallback"),
            _ => panic!(),
        }
    }

    #[test]
    fn set_tool_output_creates_new_block_when_no_match() {
        let mut blocks: Vec<AssistantBlock> = vec![AssistantBlock::Answer("text".into())];
        set_tool_output_on_blocks(&mut blocks, Some("no_match"), "orphan", true);
        assert_eq!(blocks.len(), 2);
        match &blocks[1] {
            AssistantBlock::Tool {
                output,
                output_truncated,
                ..
            } => {
                assert_eq!(output, "orphan");
                assert!(*output_truncated);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn make_session_title_keeps_full_text() {
        let long = "a ".repeat(50);
        let title = make_session_title(&long);
        assert_eq!(title, long.split_whitespace().collect::<Vec<_>>().join(" "));
        assert!(!title.ends_with('…'));
    }

    #[test]
    fn make_session_title_empty_returns_default() {
        assert_eq!(make_session_title(""), "New chat");
        assert_eq!(make_session_title("   "), "New chat");
    }

    #[test]
    fn make_session_title_normalizes_whitespace() {
        let title = make_session_title("  hello   world  ");
        assert_eq!(title, "hello world");
    }

    #[test]
    fn assistant_is_effectively_empty_streaming_with_tool() {
        let blocks = vec![tool("id", "read")];
        assert!(!assistant_is_effectively_empty(&blocks, true));
    }

    #[test]
    fn assistant_is_effectively_empty_no_content() {
        let blocks = vec![
            AssistantBlock::Thinking("".into()),
            AssistantBlock::Answer("  ".into()),
        ];
        assert!(assistant_is_effectively_empty(&blocks, false));
    }

    #[test]
    fn assistant_is_effectively_empty_with_answer() {
        let blocks = vec![AssistantBlock::Answer("hello".into())];
        assert!(!assistant_is_effectively_empty(&blocks, false));
    }

    #[test]
    fn tool_breaks_explore_cluster_edit_tool() {
        let edit = AssistantBlock::Tool {
            tool_call_id: "id".into(),
            name: "edit".into(),
            args_summary: None,
            output: String::new(),
            diff: None,
            is_error: None,
            full_output_path: None,
            output_truncated: false,
            metadata: None,
        };
        assert!(tool_breaks_explore_cluster(&edit));
    }

    #[test]
    fn tool_breaks_explore_cluster_diff_tool() {
        let mut t = tool("id", "write");
        if let AssistantBlock::Tool { diff, .. } = &mut t {
            *diff = Some("+line".into());
        }
        assert!(tool_breaks_explore_cluster(&t));
    }

    #[test]
    fn tool_breaks_explore_cluster_non_edit() {
        let t = tool("id", "read");
        assert!(!tool_breaks_explore_cluster(&t));
    }

    #[test]
    fn concat_thinking_blocks_merges() {
        let blocks = vec![
            AssistantBlock::Thinking("first".into()),
            AssistantBlock::Answer("skip".into()),
            AssistantBlock::Thinking("second".into()),
        ];
        let result = concat_thinking_blocks(&blocks, &[0, 2]);
        assert_eq!(result, "first\n\nsecond");
    }

    #[test]
    fn concat_thinking_blocks_trims_blank_lines() {
        let blocks = vec![
            AssistantBlock::Thinking("\n\n**Polling test run**\n".into()),
            AssistantBlock::Thinking("\n \n".into()),
            AssistantBlock::Thinking("next".into()),
        ];
        let result = concat_thinking_blocks(&blocks, &[0, 1, 2]);
        assert_eq!(result, "**Polling test run**\n\nnext");
    }

    #[test]
    fn concat_thinking_blocks_empty() {
        let result = concat_thinking_blocks(&[], &[]);
        assert!(result.is_empty());
    }
}
