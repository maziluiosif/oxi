//! Supporting settings value types embedded in [`super::AppSettings`].

use serde::{Deserialize, Serialize};

/// Shell hosted by the embedded terminal on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowsTerminal {
    #[default]
    Cmd,
    PowerShell,
    Wsl,
}

#[cfg(windows)]
impl WindowsTerminal {
    pub const ALL: [Self; 3] = [Self::Cmd, Self::PowerShell, Self::Wsl];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cmd => "Command Prompt",
            Self::PowerShell => "PowerShell",
            Self::Wsl => "WSL",
        }
    }
}

/// How oxi reaches an MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    /// Spawn `command` and speak newline-delimited JSON-RPC over its stdin/stdout.
    #[default]
    Stdio,
    /// POST JSON-RPC to `url` (MCP "Streamable HTTP"; responses may be JSON or SSE).
    Http,
}

/// One MCP server entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpServerConfig {
    /// Short id used in tool names (e.g. `filesystem`).
    pub name: String,
    #[serde(default)]
    pub transport: McpTransport,
    /// Executable to spawn (e.g. `npx`) for [`McpTransport::Stdio`].
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Endpoint for [`McpTransport::Http`], e.g. `https://example.com/mcp`.
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_mcp_enabled")]
    pub enabled: bool,
    /// Per-call timeout in seconds for `tools/call`. `None` = [`DEFAULT_MCP_TIMEOUT_SECS`].
    #[serde(default)]
    pub timeout_secs: Option<u32>,
    /// Bearer token sent to HTTP servers. Lives in the OS keychain, never in `settings.json`.
    #[serde(default, skip_serializing)]
    pub bearer_token: String,
    /// Extra environment for stdio servers, one `KEY=VALUE` per line. Often holds API keys,
    /// so it lives in the OS keychain too.
    #[serde(default, skip_serializing)]
    pub env: String,
    /// Extra headers for HTTP servers, one `Name: value` per line. Some carry API keys, so
    /// they live in the OS keychain too.
    #[serde(default, skip_serializing)]
    pub headers: String,
    /// Signed in through the server's own OAuth (Settings → Connectors). The tokens live in
    /// `crate::oauth::mcp`; agents reach the server through `oxi mcp-bridge`, which keeps
    /// them fresh.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub oauth: bool,
    /// MCP Registry name of the connector this server was added from (e.g.
    /// `com.notion/mcp`), empty for servers set up by hand.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub catalog_id: String,
}

pub const DEFAULT_MCP_TIMEOUT_SECS: u32 = 120;

fn default_mcp_enabled() -> bool {
    true
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            transport: McpTransport::Stdio,
            command: String::new(),
            args: Vec::new(),
            url: String::new(),
            enabled: true,
            timeout_secs: None,
            bearer_token: String::new(),
            env: String::new(),
            headers: String::new(),
            oauth: false,
            catalog_id: String::new(),
        }
    }
}

impl McpServerConfig {
    /// Enabled and filled in enough to attempt a connection.
    pub fn is_usable(&self) -> bool {
        self.enabled
            && !self.name.trim().is_empty()
            && match self.transport {
                McpTransport::Stdio => !self.command.trim().is_empty(),
                McpTransport::Http => !self.url.trim().is_empty(),
            }
    }

    pub fn call_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            self.timeout_secs
                .filter(|s| *s > 0)
                .unwrap_or(DEFAULT_MCP_TIMEOUT_SECS) as u64,
        )
    }

    /// `Name: value` lines from [`Self::headers`]; blank lines and `#` comments are skipped.
    pub fn header_pairs(&self) -> Vec<(String, String)> {
        self.headers
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| {
                let (k, v) = l.split_once(':')?;
                let k = k.trim();
                (!k.is_empty()).then(|| (k.to_string(), v.trim().to_string()))
            })
            .collect()
    }

    /// An HTTP server whose credentials oxi has to manage (OAuth sign-in or extra headers):
    /// agents reach it through `oxi mcp-bridge` instead of directly.
    pub fn needs_bridge(&self) -> bool {
        self.transport == McpTransport::Http && (self.oauth || !self.header_pairs().is_empty())
    }

    /// `KEY=VALUE` lines from [`Self::env`]; blank lines and `#` comments are skipped.
    pub fn env_pairs(&self) -> Vec<(String, String)> {
        self.env
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| {
                let (k, v) = l.split_once('=')?;
                let k = k.trim();
                (!k.is_empty()).then(|| (k.to_string(), v.trim().to_string()))
            })
            .collect()
    }
}

/// Persisted Local HF runtime parameters (port / context / GPU offload).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalHfSettings {
    #[serde(default = "default_local_hf_port")]
    pub runtime_port: u16,
    #[serde(default = "default_local_hf_context")]
    pub context_size: usize,
    #[serde(default = "default_local_hf_gpu_layers")]
    pub gpu_layers: i32,
}

pub(super) fn default_local_hf_port() -> u16 {
    18080
}

pub(super) fn default_local_hf_context() -> usize {
    32768
}

fn default_local_hf_gpu_layers() -> i32 {
    999
}

impl Default for LocalHfSettings {
    fn default() -> Self {
        Self {
            runtime_port: default_local_hf_port(),
            context_size: default_local_hf_context(),
            gpu_layers: default_local_hf_gpu_layers(),
        }
    }
}

/// Which engine turns dictated speech into text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationBackend {
    /// Whisper on this machine (`crate::voice_engine`).
    #[default]
    Local,
    /// Claude's speech-to-text with Claude Code's sign-in (`crate::voice_stream`): live text,
    /// no model download. Not a public API, so it stays opt-in.
    Claude,
    /// OpenAI Codex / ChatGPT's speech-to-text (`crate::voice_codex`): uploads WAV on stop using
    /// oxi's Codex OAuth or `~/.codex/auth.json`. Not a public API, so it stays opt-in.
    Codex,
}

/// Settings for speech-to-text dictation. The whisper model itself is loaded lazily
/// by `crate::voice_engine::VoiceManager`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DictationSettings {
    /// Master on/off switch.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub backend: DictationBackend,
    /// Catalog id of the selected downloaded model.
    #[serde(default)]
    pub model_id: Option<String>,
    /// Keep the whisper model resident after transcription.
    #[serde(default)]
    pub keep_loaded: bool,
    /// Whisper language hint, or `"auto"` for detection.
    #[serde(default = "default_dictation_language")]
    pub language: String,
}

fn default_dictation_language() -> String {
    "auto".to_string()
}

impl Default for DictationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            backend: DictationBackend::Local,
            model_id: None,
            keep_loaded: false,
            language: default_dictation_language(),
        }
    }
}

/// The `folded_groups` key of a project's main checkout row.
pub const CHECKOUT_FOLD: &str = "checkout";

/// One persisted sidebar workspace and its folded state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceEntry {
    pub root_path: String,
    #[serde(default)]
    pub folded: bool,
    /// Session files pinned to the top of this workspace's chat list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<String>,
    /// Session files archived: listed only in History and search.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archived: Vec<String>,
    /// Sidebar folds: [`CHECKOUT_FOLD`] when the main checkout beside work trees is folded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folded_groups: Vec<String>,
    /// When the project or work tree was added to oxi, in Unix seconds: the sidebar's "Date
    /// created" sort, and a floor under its last activity so a new one sorts near the top.
    /// Entries saved before this existed are filled in from the folder's creation time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_at: Option<i64>,
}

/// How the sidebar orders unpinned projects, the work trees under every project, and the
/// chats under every checkout. Each runs newest first; pinned projects keep their drag order
/// and pinned chats lead their list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SidebarSort {
    /// When it was made: `WorkspaceEntry::added_at` for projects and work trees, the
    /// timestamp in a chat's file name for chats.
    DateCreated,
    /// Most recent chat first (a running chat counts as now).
    #[default]
    LastActivity,
    /// What needs attention first: needs-you, then unseen failures, then working or
    /// monitoring, then done-unseen, then last activity. Chats sort by last activity.
    Smart,
}

impl SidebarSort {
    pub const ALL: [Self; 3] = [Self::DateCreated, Self::LastActivity, Self::Smart];

    pub fn label(self) -> &'static str {
        match self {
            Self::DateCreated => "Date created",
            Self::LastActivity => "Last activity",
            Self::Smart => "Smart",
        }
    }
}

/// A tab of the right sidebar. The projects share one choice; the assistant's chat has its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RightSidebarTab {
    /// What the assistant works on and how full its conversation is.
    Home,
    /// What the assistant remembers between chats.
    Memory,
    /// What the assistant does on its own, and when.
    Scheduled,
    /// The active worktree's files.
    #[default]
    Explorer,
    /// Find in Files and Find References.
    Search,
    /// Changes, Branches, Git History and Compare for the active worktree.
    SourceControl,
    /// Every chat of the worktrees in oxi, archived ones included.
    History,
}

impl RightSidebarTab {
    /// The tabs in tab-bar order.
    pub const ALL: [Self; 7] = [
        Self::Home,
        Self::Memory,
        Self::Scheduled,
        Self::Explorer,
        Self::Search,
        Self::SourceControl,
        Self::History,
    ];

    /// Whether the tab belongs to the assistant's chat.
    pub fn is_assistants(self) -> bool {
        matches!(self, Self::Home | Self::Memory | Self::Scheduled)
    }

    /// The tab the first launch after the upgrade opens on.
    pub const FIRST_LAUNCH: Self = Self::Explorer;

    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Memory => "Memory",
            Self::Scheduled => "Scheduled",
            Self::Explorer => "Explorer",
            Self::Search => "Search",
            Self::SourceControl => "Source Control",
            Self::History => "History",
        }
    }
}

/// What the editor draws for spaces and tabs (Sublime's `draw_white_space`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DrawWhiteSpace {
    /// Only inside the selection.
    #[default]
    Selection,
    /// Everywhere on screen.
    All,
    /// Never.
    None,
}

impl DrawWhiteSpace {
    pub const ALL: [Self; 3] = [Self::Selection, Self::All, Self::None];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Selection => "In the selection",
            Self::All => "Always",
            Self::None => "Never",
        }
    }
}

/// Editor preferences, named after their Sublime Text counterparts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    /// Code font size in points (`font_size`). Cmd/Ctrl +/- change it while an editor is open.
    pub font_size: f32,
    /// Soft-wrap long lines at the window edge (`word_wrap`).
    pub word_wrap: bool,
    /// Wrapped rows start at their line's indentation (`indent_subsequent_lines`).
    pub wrap_indent: bool,
    /// Show the minimap beside the text.
    pub minimap: bool,
    /// Tint the caret's line (`highlight_line`).
    pub highlight_line: bool,
    pub draw_white_space: DrawWhiteSpace,
    /// Keep scrolling past the last line so it can sit at the top (`scroll_past_end`).
    pub scroll_past_end: bool,
    pub trim_trailing_white_space_on_save: bool,
    pub ensure_newline_at_eof_on_save: bool,
    /// Offer words from the file while typing (`auto_complete`).
    pub auto_complete: bool,
}

/// The same size as code in chat and the terminal ([`crate::theme::FS_CODE`]).
pub const EDITOR_FONT_SIZE_DEFAULT: f32 = crate::theme::FS_CODE;
pub const EDITOR_FONT_SIZE_MIN: f32 = 8.0;
pub const EDITOR_FONT_SIZE_MAX: f32 = 32.0;

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            font_size: EDITOR_FONT_SIZE_DEFAULT,
            word_wrap: true,
            wrap_indent: true,
            minimap: true,
            highlight_line: false,
            draw_white_space: DrawWhiteSpace::Selection,
            scroll_past_end: true,
            trim_trailing_white_space_on_save: false,
            ensure_newline_at_eof_on_save: false,
            auto_complete: true,
        }
    }
}
