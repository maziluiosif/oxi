//! The top-level [`AppSettings`] struct: defaults, on-disk load/save, migration from
//! older settings shapes, and per-provider config accessors.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::provider::{LlmProviderKind, ProviderConfig, ToolDetail, UiDensity, WebSearchBackend};

pub const ALL_TOOL_NAMES: [&str; 34] = [
    "read",
    "write",
    "edit",
    "bash",
    "grep",
    "find",
    "ls",
    "codebase_search",
    "git_status",
    "git_diff",
    "web_search",
    "web_fetch",
    // Keep new tools appended so persisted positional enable flags retain their meaning.
    "delete",
    "move",
    "mkdir",
    "todo_write",
    "diagnostics",
    "task",
    "scratchpad",
    "delegate_task",
    "task_status",
    "task_cancel",
    "generate_image",
    "browser_navigate",
    "browser_snapshot",
    "browser_click",
    "browser_type",
    "browser_press",
    "browser_scroll",
    "browser_eval",
    "browser_screenshot",
    "browser_tabs",
    "browser_console",
    "browser_wait",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserBackend {
    /// Embedded native OS WebView (`WKWebView` on macOS, `WebView2` on Windows) with direct OS
    /// input for the user and a JS+IPC bridge for agent tools. Automatically falls back to
    /// [`Self::ChromiumCdp`] on headless/SSH servers or platforms without native WebView support.
    #[default]
    NativeWebView,
    /// Managed headless Chromium controlled over Chrome DevTools Protocol (CDP) and streamed
    /// into the browser tab.
    ChromiumCdp,
}

impl BrowserBackend {
    pub const ALL: [Self; 2] = [Self::NativeWebView, Self::ChromiumCdp];

    pub fn label(self) -> &'static str {
        match self {
            Self::NativeWebView => "Native WebView",
            Self::ChromiumCdp => "Chromium (CDP)",
        }
    }

    pub fn native_supported() -> bool {
        cfg!(any(target_os = "macos", target_os = "windows"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpWorkspacePreference {
    pub config: crate::model::SessionConfig,
    #[serde(default)]
    pub plan_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    /// Which provider the composer currently talks to.
    #[serde(default)]
    pub active_provider: LlmProviderKind,
    /// Last ACP model, effort and planning choice in each workspace.
    #[serde(default)]
    pub acp_workspace_preferences: BTreeMap<String, AcpWorkspacePreference>,
    /// One config per provider kind. Serialized as a JSON object keyed by
    /// [`LlmProviderKind::slug`]; `AppSettings::normalize` guarantees every kind has an
    /// entry, so lookups through [`AppSettings::provider`] are infallible.
    #[serde(default)]
    pub providers: BTreeMap<LlmProviderKind, ProviderConfig>,
    /// Providers explicitly toggled off in Settings → Models. Hidden from composer/router
    /// pickers while preserving their configuration and detection state.
    #[serde(default)]
    pub disabled_providers: Vec<LlmProviderKind>,
    /// Models starred in the composer's model picker, as `<provider slug>/<model id>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub favorite_models: Vec<String>,
    /// Single editable system prompt template.
    pub system_prompt: String,
    /// Include root-level `AGENTS.md` project instructions in the agent system prompt when present.
    #[serde(default = "default_include_agents_md")]
    pub include_agents_md: bool,
    /// Include `.oxi/rules/` and `.cursor/rules/` markdown files in the agent system prompt.
    #[serde(default = "default_include_oxi_rules")]
    pub include_oxi_rules: bool,
    /// One flag per entry in [`ALL_TOOL_NAMES`]. Stored as a `Vec` so older settings files
    /// with fewer tools still deserialize; `AppSettings::normalize` resizes it to the
    /// current tool count, enabling any newly-added tools by default.
    #[serde(default = "default_tools_enabled")]
    pub tools_enabled: Vec<bool>,
    /// Which web search backend the `web_search` tool uses. See [`WebSearchBackend`].
    #[serde(default)]
    pub web_search_backend: WebSearchBackend,
    /// Base URL of the SearXNG instance used by the `web_search` tool when
    /// [`AppSettings::web_search_backend`] is [`WebSearchBackend::SearXng`]. If the backend
    /// is set to SearXNG but this is empty, `web_search` returns a configuration error rather
    /// than falling back to another provider.
    #[serde(default = "default_searxng_url")]
    pub searxng_url: String,
    /// Require explicit user approval before each built-in filesystem-changing tool.
    #[serde(default = "default_require_approval")]
    pub require_write_edit_approval: bool,
    /// Require explicit user approval before each `bash` tool call.
    #[serde(default = "default_require_approval")]
    pub require_bash_approval: bool,
    /// `bash` command prefixes (`cargo test`, `git status`) that run without the approval
    /// prompt. Only simple commands match; see `bash_command_allowlisted`.
    #[serde(default)]
    pub bash_allowlist: Vec<String>,
    /// Tools (other than `bash`, which has [`Self::bash_allowlist`]) that run without the
    /// approval prompt, by workspace root path.
    #[serde(default)]
    pub workspace_tool_allowlist: BTreeMap<String, Vec<String>>,
    /// Whether each of oxi's own tools (see [`super::oxi_tools::OXI_TOOLS`]) asks before it
    /// runs, by tool name. Missing entries take the tool's default; `normalize` fills them in.
    #[serde(default, deserialize_with = "super::oxi_tools::deserialize_choices")]
    pub oxi_tool_confirmation: BTreeMap<String, bool>,
    /// Shell script run in each new work tree of a repository before its agent starts, by the
    /// main checkout's root path.
    #[serde(default)]
    pub worktree_setup_scripts: BTreeMap<String, String>,
    /// Minutes an ACP agent may sit idle before its subprocess is stopped; `0` never stops it.
    /// The next prompt relaunches it and resumes the agent's session.
    #[serde(default = "default_acp_idle_minutes")]
    pub acp_idle_minutes: u32,
    /// Most ACP agent subprocesses kept running at once; `0` is no limit.
    #[serde(default = "default_acp_max_live_agents")]
    pub acp_max_live_agents: u32,
    /// Desktop notification (and a dock/taskbar nudge) when a response finishes or the agent
    /// asks for approval while oxi is in the background.
    #[serde(default = "default_true")]
    pub notify_in_background: bool,
    /// Hold off idle sleep while an agent works, so a long unattended turn is not frozen.
    #[serde(default = "default_true")]
    pub keep_awake_while_working: bool,
    /// A message sent while the chat answers goes into the running turn (when its agent takes
    /// messages mid-turn) instead of waiting for the response to finish. Cmd/Ctrl+Enter does the
    /// other.
    #[serde(default = "default_true")]
    pub steer_follow_ups: bool,
    /// Legacy single approval switch. Migrated in `AppSettings::normalize` and no longer saved.
    #[serde(default, skip_serializing)]
    pub require_approval: Option<bool>,
    /// Persisted width of the main app/sidebar split.
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    /// Shell used by the embedded terminal on Windows.
    #[serde(default)]
    pub windows_terminal: WindowsTerminal,
    /// Whether the right sidebar is shown. Global, like its width and tab.
    #[serde(default)]
    pub right_sidebar_open: bool,
    /// Persisted width of the right sidebar.
    #[serde(default = "default_right_sidebar_width")]
    pub right_sidebar_width: f32,
    /// The right sidebar's selected tab in the projects.
    #[serde(default)]
    pub right_sidebar_tab: RightSidebarTab,
    /// The right sidebar's selected tab in the assistant's chat.
    #[serde(default = "default_right_sidebar_assistant_tab")]
    pub right_sidebar_assistant_tab: RightSidebarTab,
    /// The global settings migration of the tabbed layout has run: the git panel's state moved
    /// into the right sidebar keys. A file without this key predates it (see
    /// `AppSettings::from_current_value`); a fresh install starts migrated.
    #[serde(default)]
    pub layout_v1_migrated: bool,
    /// The git panel's width before the right sidebar replaced it. Read once by the layout
    /// migration in `AppSettings::normalize`, never saved. (Its `git_open` needs no field: the
    /// first launch after the upgrade opens the right sidebar either way.)
    #[serde(default, skip_serializing)]
    pub(crate) git_width: Option<f32>,
    /// Preferred engine backend for browser tabs.
    #[serde(default)]
    pub browser_backend: BrowserBackend,
    /// Optional custom path to a Chromium-based browser binary for the built-in browser.
    #[serde(default)]
    pub browser_binary_path: String,
    /// Bring a page an agent opens to the front of the group its chat isn't in.
    #[serde(default = "default_browser_auto_open")]
    pub browser_auto_open: bool,
    /// Max width of the chat message/composer column. Wider than the sidebar/git panel
    /// split above, this lets the transcript use more of a large screen (or the space
    /// freed by hiding side panels) instead of staying pinned to a fixed column.
    #[serde(default = "default_chat_column_max_width")]
    pub chat_column_max_width: f32,
    /// Active color theme id (see `crate::theme`: `dark`, `light`, `midnight`, or
    /// `custom:<name>`). Falls back to the default theme if unknown.
    #[serde(default = "default_theme_id")]
    pub theme_id: String,
    /// Overall text/UI density (zoom). Defaults to [`UiDensity::Normal`].
    #[serde(default)]
    pub ui_density: UiDensity,
    /// How much tool output the transcript shows without a click.
    #[serde(default)]
    pub tool_detail: ToolDetail,
    /// Interface font id — `"default"` uses Inter; `bundled:<id>` or `system:<family>` selects a face.
    /// Fresh installs start on Zed's IBM Plex Sans to match the default Zed theme.
    #[serde(default = "default_ui_font")]
    pub ui_font: String,
    /// Code (monospace) font id — see `crate::theme::mono_font_options`.
    #[serde(default = "default_mono_font")]
    pub mono_font: String,
    /// Maximum number of agent tool rounds per run. `0` means unlimited. Default unlimited.
    #[serde(default = "default_max_tool_rounds")]
    pub max_tool_rounds: u32,
    /// Upper bound (seconds) for a single `bash` tool call. The model's own `timeout`
    /// argument is clamped to this. Default 300.
    #[serde(default = "default_bash_timeout_cap_secs")]
    pub bash_timeout_cap_secs: u32,
    /// Fallback context window in tokens used when no per-profile override and no catalog
    /// match is found. Defaults to 128k (safe across all current providers).
    #[serde(default = "default_context_window")]
    pub context_window_default: usize,
    /// Provider pinned for the "generate commit message" feature. `None` = use the
    /// active provider.
    #[serde(default)]
    pub commit_msg_provider: Option<LlmProviderKind>,
    /// Model pinned for the "generate commit message" feature. Empty = use the pinned
    /// (or active) provider's selected model.
    #[serde(default)]
    pub commit_msg_model_id: String,
    /// System prompt for the "generate commit message" feature.
    #[serde(default = "default_commit_msg_system_prompt")]
    pub commit_msg_system_prompt: String,
    /// After a chat's first successful reply, ask the commit-message helper model for a short
    /// title instead of keeping the first prompt verbatim.
    #[serde(default = "default_auto_title_chats")]
    pub auto_title_chats: bool,
    /// Sidebar workspaces (project folders) and their fold state, restored on startup.
    /// Launching from a project folder adds it at runtime even if missing here.
    #[serde(default)]
    pub workspaces: Vec<WorkspaceEntry>,
    /// Project roots in the sidebar's Pinned section, in their drag order. Display only:
    /// chats keep addressing workspaces by their index in `workspaces`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_projects: Vec<String>,
    /// Project roots the user removed from oxi. Their chats stay on disk, so without this the
    /// server would keep listing them (to phones and the assistant) as folders with chats.
    /// Adding the folder again takes it off this list. See [`crate::workspace_removal`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_workspaces: Vec<String>,
    /// Order of the sidebar's unpinned projects, work trees and chats.
    #[serde(default)]
    pub sidebar_sort: SidebarSort,
    /// Collapse the previously active project in the sidebar when switching to another one.
    #[serde(default = "default_true")]
    pub sidebar_focus_active_project: bool,
    /// Last active workspace root path, used to reopen the conversation the user last had open.
    #[serde(default)]
    pub last_active_workspace_root_path: Option<String>,
    /// Last active chat file inside the active workspace, if the chat has been saved to disk.
    #[serde(default)]
    pub last_active_session_file: Option<String>,
    /// Local voice dictation (see `crate::voice_engine`).
    #[serde(default)]
    pub dictation: DictationSettings,
    /// Local HF (`llama-server`) runtime tuning: port, context size, GPU layers.
    #[serde(default)]
    pub local_hf: LocalHfSettings,
    /// Author identity used for commits created by the native Git engine. When empty, libgit2
    /// falls back to the repository/global Git configuration.
    #[serde(default)]
    pub git_author_name: String,
    #[serde(default)]
    pub git_author_email: String,
    /// GitHub account name used as the HTTPS username. The PAT remains the actual credential.
    #[serde(default)]
    pub github_username: String,
    /// GitHub token is held in memory for editing but never serialized to settings.json.
    /// [`Self::load`] hydrates it from the OS keychain and [`Self::save`] writes it back.
    #[serde(default, skip_serializing)]
    pub github_token: String,
    /// Run Git network operations (fetch, pull, push) through the installed `git` executable and
    /// its own credentials (credential helper, SSH keys) instead of libgit2 + `github_token`.
    #[serde(default)]
    pub git_use_system_cli: bool,
    /// Path to the `git` executable used when [`Self::git_use_system_cli`] is on. Empty means
    /// auto-detect: `git` on `PATH`, then common install locations.
    #[serde(default)]
    pub git_executable: String,
    /// MCP servers to spawn (stdio). Tools appear as `mcp_<server>_<tool>`.
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    /// Give agents desktop control through agent-desktop, without asking (see
    /// `crate::computer_use`). The app sends this to the SSH servers it connects to.
    #[serde(default)]
    pub computer_use: bool,
    /// Let oxi's assistant use a password vault connector (Bitwarden) too. Off by default: it
    /// reads email and web pages on its own (see `crate::assistant::limit_connectors`).
    #[serde(default)]
    pub assistant_vault_access: bool,
    /// Work the assistant hands to projects runs without approval prompts, like the assistant
    /// itself: nobody watches those chats (see `crate::assistant::configure_task`).
    #[serde(default = "default_true")]
    pub assistant_tasks_auto_approve: bool,
    /// Optional SSH host (e.g. `"manus-mac-mini"`) that owns this client's primary assistant
    /// (conversation, memory, open loops, and schedules). `None` means use the local assistant
    /// (or the active server's assistant when viewing a remote host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_assistant_host: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistant_hosts: Vec<String>,
    #[serde(default)]
    pub assistant_manual_failover: bool,
    #[serde(default)]
    pub assistant_cron_secondary: Option<String>,
    /// An offline secondary keeps its last role. Revoke it before arming another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_cron_retiring: Option<String>,
    #[serde(default)]
    pub assistant_primary_probe: String,
    /// Record raw provider/agent traffic for the Activity window (see
    /// `crate::agent::activity_log`). Off by default; the log itself is never written to disk.
    #[serde(default)]
    pub activity_log_enabled: bool,
    /// Download and install new releases in the background (see `crate::update`).
    #[serde(default = "default_true")]
    pub auto_update: bool,
    /// Preferences for the Router pseudo-provider (see `crate::router`).
    #[serde(default)]
    pub router: super::router::RouterSettings,
    /// The Orchestrator pseudo-provider's lead agent and worker pool (see `crate::orchestrator`).
    #[serde(default)]
    pub orchestrator: super::orchestrator::OrchestratorSettings,
    /// Text editor preferences.
    #[serde(default)]
    pub editor: EditorSettings,
    /// Image generation (`/image`, the `generate_image` tool). See [`super::ImageGenSettings`].
    #[serde(default)]
    pub image_gen: super::ImageGenSettings,
    /// Parts of `settings.json` this version could not read (usually written by a newer oxi):
    /// kept aside and written back on save, so an older binary never erases them.
    #[serde(skip)]
    pub(crate) unreadable: persistence::UnreadableSettings,
}

fn default_require_approval() -> bool {
    true
}

fn default_acp_idle_minutes() -> u32 {
    15
}

fn default_acp_max_live_agents() -> u32 {
    4
}

fn default_max_tool_rounds() -> u32 {
    0
}

fn default_bash_timeout_cap_secs() -> u32 {
    300
}

fn default_context_window() -> usize {
    128_000
}

fn default_commit_msg_system_prompt() -> String {
    DEFAULT_COMMIT_MSG_SYSTEM_PROMPT.to_string()
}

/// Default system prompt for the "generate commit message" feature.
pub const DEFAULT_COMMIT_MSG_SYSTEM_PROMPT: &str = "You generate concise, well-formed git commit messages from a staged/unstaged diff. \
     Rules:\n\
     - Output ONLY the commit message, no preamble, no code fences, no explanations.\n\
     - Start with a single imperative subject line up to ~50 characters, lowercase where natural.\n\
     - If the change is non-trivial, add a blank line then a short body (bullet points OK) wrapping at ~72 chars.\n\
     - Do not mention the diff itself, file counts, or that this was AI-generated.\n\
     - Follow Conventional Commits (e.g. feat:, fix:, refactor:, docs:, chore:) when it fits.";

fn default_tools_enabled() -> Vec<bool> {
    vec![true; ALL_TOOL_NAMES.len()]
}

fn default_oxi_tool_confirmation() -> BTreeMap<String, bool> {
    let file_edit = default_require_approval();
    super::oxi_tools::OXI_TOOLS
        .iter()
        .map(|info| {
            (
                info.name.to_owned(),
                super::oxi_tools::oxi_tool_default(info, file_edit),
            )
        })
        .collect()
}

fn default_searxng_url() -> String {
    // No universal public SearXNG instance exists (public ones rate-limit and rarely
    // expose the JSON API), so this ships empty. When SearXNG is selected, the user must
    // configure an instance URL; web_search will not fall back to another provider.
    String::new()
}

fn default_sidebar_width() -> f32 {
    168.0
}

fn default_right_sidebar_width() -> f32 {
    360.0
}

fn default_right_sidebar_assistant_tab() -> RightSidebarTab {
    RightSidebarTab::Home
}

/// Clamp bounds for the right sidebar width.
pub const RIGHT_SIDEBAR_W_MIN: f32 = 240.0;
pub const RIGHT_SIDEBAR_W_MAX: f32 = 640.0;

fn default_browser_auto_open() -> bool {
    true
}

fn default_chat_column_max_width() -> f32 {
    crate::theme::CHAT_COLUMN_MAX_DEFAULT
}

fn default_auto_title_chats() -> bool {
    true
}

fn default_include_agents_md() -> bool {
    true
}

fn default_include_oxi_rules() -> bool {
    true
}

fn default_theme_id() -> String {
    crate::theme::DEFAULT_THEME_ID.to_string()
}

fn default_font_id() -> String {
    "default".to_string()
}

fn default_ui_font() -> String {
    crate::theme::DEFAULT_UI_FONT.to_string()
}

fn default_mono_font() -> String {
    crate::theme::DEFAULT_MONO_FONT.to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        let providers = LlmProviderKind::ALL
            .into_iter()
            .map(|kind| (kind, ProviderConfig::new(kind)))
            .collect();
        Self {
            active_provider: LlmProviderKind::OpenAi,
            acp_workspace_preferences: BTreeMap::new(),
            providers,
            disabled_providers: Vec::new(),
            favorite_models: Vec::new(),
            system_prompt: crate::agent::prompt::DEFAULT_AGENT_SYSTEM_PROMPT.to_string(),
            include_agents_md: default_include_agents_md(),
            include_oxi_rules: default_include_oxi_rules(),
            tools_enabled: default_tools_enabled(),
            web_search_backend: WebSearchBackend::default(),
            searxng_url: default_searxng_url(),
            require_write_edit_approval: default_require_approval(),
            require_bash_approval: default_require_approval(),
            bash_allowlist: Vec::new(),
            workspace_tool_allowlist: BTreeMap::new(),
            oxi_tool_confirmation: default_oxi_tool_confirmation(),
            worktree_setup_scripts: BTreeMap::new(),
            acp_idle_minutes: default_acp_idle_minutes(),
            acp_max_live_agents: default_acp_max_live_agents(),
            notify_in_background: true,
            keep_awake_while_working: true,
            steer_follow_ups: true,
            require_approval: None,
            sidebar_width: default_sidebar_width(),
            windows_terminal: WindowsTerminal::default(),
            right_sidebar_open: false,
            right_sidebar_width: default_right_sidebar_width(),
            right_sidebar_tab: RightSidebarTab::default(),
            right_sidebar_assistant_tab: default_right_sidebar_assistant_tab(),
            layout_v1_migrated: true,
            git_width: None,
            browser_backend: BrowserBackend::default(),
            browser_binary_path: String::new(),
            browser_auto_open: default_browser_auto_open(),
            chat_column_max_width: default_chat_column_max_width(),
            theme_id: default_theme_id(),
            ui_density: UiDensity::Normal,
            tool_detail: ToolDetail::Balanced,
            ui_font: default_ui_font(),
            mono_font: default_mono_font(),
            max_tool_rounds: default_max_tool_rounds(),
            bash_timeout_cap_secs: default_bash_timeout_cap_secs(),
            context_window_default: default_context_window(),
            commit_msg_provider: None,
            commit_msg_model_id: String::new(),
            commit_msg_system_prompt: default_commit_msg_system_prompt(),
            auto_title_chats: default_auto_title_chats(),
            workspaces: Vec::new(),
            pinned_projects: Vec::new(),
            removed_workspaces: Vec::new(),
            sidebar_sort: SidebarSort::default(),
            sidebar_focus_active_project: true,
            last_active_workspace_root_path: None,
            last_active_session_file: None,
            dictation: DictationSettings::default(),
            local_hf: LocalHfSettings::default(),
            git_author_name: String::new(),
            git_author_email: String::new(),
            github_username: String::new(),
            github_token: String::new(),
            git_use_system_cli: false,
            git_executable: String::new(),
            mcp_servers: Vec::new(),
            computer_use: false,
            assistant_vault_access: false,
            assistant_tasks_auto_approve: true,
            primary_assistant_host: None,
            assistant_hosts: vec![],
            assistant_manual_failover: false,
            assistant_cron_secondary: None,
            assistant_cron_retiring: None,
            assistant_primary_probe: String::new(),
            activity_log_enabled: false,
            auto_update: true,
            router: super::router::RouterSettings::default(),
            orchestrator: super::orchestrator::OrchestratorSettings::default(),
            editor: EditorSettings::default(),
            image_gen: super::ImageGenSettings::default(),
            unreadable: Default::default(),
        }
    }
}

impl AppSettings {
    /// The normalized remote SSH host pinned as the primary assistant hub, or `None` when
    /// using the default local/per-server assistant.
    pub fn assistant_hub_host(&self) -> Option<&str> {
        self.assistant_hosts
            .first()
            .map(String::as_str)
            .or(self.primary_assistant_host.as_deref())
            .map(str::trim)
            .filter(|h| !h.is_empty() && !h.eq_ignore_ascii_case("local"))
    }

    /// Set or clear the primary assistant hub host, normalizing empty/`"local"` values to `None`.
    pub fn set_primary_assistant_host(&mut self, host: Option<String>) {
        self.assistant_hosts.clear();
        self.primary_assistant_host = host
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty() && !h.eq_ignore_ascii_case("local"));
    }
}

mod migration;
mod persistence;
pub(crate) use migration::unix_now;
pub use persistence::save_error_message;
mod query;
mod types;

pub use types::{
    CHECKOUT_FOLD, DEFAULT_MCP_TIMEOUT_SECS, DictationBackend, DictationSettings, DrawWhiteSpace,
    EDITOR_FONT_SIZE_DEFAULT, EDITOR_FONT_SIZE_MAX, EDITOR_FONT_SIZE_MIN, EditorSettings,
    LocalHfSettings, McpServerConfig, McpTransport, RightSidebarTab, SidebarSort, WindowsTerminal,
    WorkspaceEntry,
};

#[cfg(test)]
mod tests;

fn default_true() -> bool {
    true
}
