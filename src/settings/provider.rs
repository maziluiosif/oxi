//! Provider domain types: which LLM backend a config talks to, where its runtime lives
//! (local vs. an SSH-tunneled remote), and the per-provider configuration itself.

use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "lowercase")]
pub enum LlmProviderKind {
    #[default]
    OpenAi,
    OpenRouter,
    /// Azure OpenAI deployment endpoint.
    AzureOpenAi,
    /// User-configured Anthropic Messages-compatible endpoint.
    CustomAnthropic,
    /// GPT Codex family via OpenAI Chat Completions (`api.openai.com`).
    GptCodex,
    /// OpenCode Go subscription models (OpenAI/Anthropic-compatible endpoints).
    OpenCodeGo,
    /// Meta Model API (Muse models) via its OpenAI-compatible Chat Completions endpoint.
    MetaMuse,
    /// LM Studio local server (OpenAI-compatible API, on this machine or a LAN host).
    LmStudio,
    /// A plain llama.cpp `llama-server` (or any other OpenAI-compatible local server) the user
    /// runs themselves. Same wire protocol as LM Studio; separate so the defaults (port 8080)
    /// and labels match what people actually run.
    #[serde(rename = "llamacpp")]
    LlamaCpp,
    /// Ollama local server (OpenAI-compatible API at `/v1`, on this machine or a LAN host).
    Ollama,
    /// oxi-managed HuggingFace GGUF models run via a local llama.cpp `llama-server` process.
    LocalHf,
    /// oxi-managed HuggingFace GGUF models run on an SSH host via `llama-server`.
    RemoteHf,
    /// Claude Code driven over the Agent Client Protocol (ACP): oxi spawns the
    /// `claude-code-acp` adapter as a subprocess and speaks JSON-RPC over stdio, letting
    /// Claude Code run its own agent loop and tools. Unlike every other provider, oxi is an
    /// ACP *client* here rather than the agent. See `crate::agent::acp`.
    ClaudeCodeAcp,
    /// Cursor CLI's built-in ACP server (`agent acp`).
    CursorAcp,
    /// OpenAI Codex CLI through the official ACP adapter.
    CodexAcp,
    /// Meta's Muse Code CLI through the community `muse-acp` adapter (BrokkAi), which bridges
    /// ACP to Muse's own session protocol (`muse serve`) and so runs on the Muse Code login.
    MuseCodeAcp,
    /// GitHub Copilot CLI's built-in ACP server (`copilot --acp`), on the user's Copilot plan.
    CopilotAcp,
    /// OpenCode's built-in ACP server (`opencode acp`), on whatever providers OpenCode is logged
    /// into.
    OpenCodeAcp,
    /// Google Antigravity through its official native ACP server.
    AntigravityAcp,
    /// Not a backend: picks one of the other configured providers (and a model + effort) per
    /// turn. Its `model_id` holds the routing strategy. See `crate::router`.
    Router,
    /// Not a backend: the user talks to one lead agent (see `AppSettings::orchestrator`), which
    /// hands work to worker agents on the user's other providers and merges their changes. See
    /// `crate::orchestrator`.
    Orchestrator,
}

impl LlmProviderKind {
    /// Order here drives the provider pill-tab order in Settings → Providers. Ollama and
    /// LM Studio lead the list since they're the local/self-hosted runtimes oxi is built
    /// around; the hosted API providers follow.
    pub const ALL: [LlmProviderKind; 21] = [
        LlmProviderKind::Router,
        LlmProviderKind::Orchestrator,
        LlmProviderKind::LocalHf,
        LlmProviderKind::RemoteHf,
        LlmProviderKind::Ollama,
        LlmProviderKind::LmStudio,
        LlmProviderKind::LlamaCpp,
        LlmProviderKind::ClaudeCodeAcp,
        LlmProviderKind::CursorAcp,
        LlmProviderKind::CodexAcp,
        LlmProviderKind::MuseCodeAcp,
        LlmProviderKind::CopilotAcp,
        LlmProviderKind::OpenCodeAcp,
        LlmProviderKind::AntigravityAcp,
        LlmProviderKind::AzureOpenAi,
        LlmProviderKind::CustomAnthropic,
        LlmProviderKind::OpenAi,
        LlmProviderKind::OpenRouter,
        LlmProviderKind::GptCodex,
        LlmProviderKind::OpenCodeGo,
        LlmProviderKind::MetaMuse,
    ];

    /// Canonical string id for this provider. Matches the serde `lowercase` variant names
    /// exactly, so the `settings.json` map key, the keychain account (`api-key:{slug}`),
    /// and the SSH-credential key are all the same string.
    pub fn slug(&self) -> &'static str {
        match self {
            LlmProviderKind::OpenAi => "openai",
            LlmProviderKind::OpenRouter => "openrouter",
            LlmProviderKind::AzureOpenAi => "azureopenai",
            LlmProviderKind::CustomAnthropic => "customanthropic",
            LlmProviderKind::GptCodex => "gptcodex",
            LlmProviderKind::OpenCodeGo => "opencodego",
            LlmProviderKind::MetaMuse => "metamuse",
            LlmProviderKind::LmStudio => "lmstudio",
            LlmProviderKind::LlamaCpp => "llamacpp",
            LlmProviderKind::Ollama => "ollama",
            LlmProviderKind::LocalHf => "localhf",
            LlmProviderKind::RemoteHf => "remotehf",
            LlmProviderKind::ClaudeCodeAcp => "claudecodeacp",
            LlmProviderKind::CursorAcp => "cursoracp",
            LlmProviderKind::CodexAcp => "codexacp",
            LlmProviderKind::MuseCodeAcp => "musecodeacp",
            LlmProviderKind::CopilotAcp => "copilotacp",
            LlmProviderKind::OpenCodeAcp => "opencodeacp",
            LlmProviderKind::AntigravityAcp => "antigravityacp",
            LlmProviderKind::Router => "router",
            LlmProviderKind::Orchestrator => "orchestrator",
        }
    }

    /// Picks other providers instead of talking to a backend itself.
    pub fn is_pseudo(self) -> bool {
        matches!(
            self,
            LlmProviderKind::Router | LlmProviderKind::Orchestrator
        )
    }

    pub fn is_acp(self) -> bool {
        matches!(
            self,
            LlmProviderKind::ClaudeCodeAcp
                | LlmProviderKind::CursorAcp
                | LlmProviderKind::CodexAcp
                | LlmProviderKind::MuseCodeAcp
                | LlmProviderKind::AntigravityAcp
                | LlmProviderKind::CopilotAcp
                | LlmProviderKind::OpenCodeAcp
        )
    }

    /// GGUF models that oxi downloads and serves itself through llama-server.
    pub fn is_managed_hf(self) -> bool {
        matches!(self, LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf)
    }

    pub fn default_base_url(&self) -> &'static str {
        match self {
            LlmProviderKind::OpenAi | LlmProviderKind::GptCodex => "https://api.openai.com/v1",
            LlmProviderKind::OpenRouter => "https://openrouter.ai/api/v1",
            LlmProviderKind::AzureOpenAi => {
                "https://YOUR_RESOURCE.openai.azure.com/openai/deployments/YOUR_DEPLOYMENT"
            }
            LlmProviderKind::CustomAnthropic => "http://localhost:8000",
            LlmProviderKind::OpenCodeGo => "https://opencode.ai/zen/go",
            LlmProviderKind::MetaMuse => "https://api.meta.ai/v1",
            // LM Studio's built-in server speaks plain HTTP on port 1234 by default.
            // (HTTPS would need a separate reverse proxy.)
            LlmProviderKind::LmStudio => "http://localhost:1234/v1",
            // `llama-server` listens on 8080 by default and serves the OpenAI API under `/v1`.
            LlmProviderKind::LlamaCpp => "http://localhost:8080/v1",
            // Ollama's OpenAI-compatible API lives under `/v1` on its default port 11434.
            LlmProviderKind::Ollama => "http://localhost:11434/v1",
            LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf => "http://127.0.0.1:18080/v1",
            // ACP does not use an HTTP base URL; it launches a subprocess (see `acp_command`).
            LlmProviderKind::ClaudeCodeAcp
            | LlmProviderKind::CursorAcp
            | LlmProviderKind::CodexAcp
            | LlmProviderKind::MuseCodeAcp
            | LlmProviderKind::AntigravityAcp
            | LlmProviderKind::CopilotAcp
            | LlmProviderKind::OpenCodeAcp
            | LlmProviderKind::Router
            | LlmProviderKind::Orchestrator => "",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            LlmProviderKind::OpenAi => "OpenAI Compatible",
            LlmProviderKind::OpenRouter => "OpenRouter",
            LlmProviderKind::AzureOpenAi => "Azure OpenAI",
            LlmProviderKind::CustomAnthropic => "Anthropic Compatible",
            LlmProviderKind::GptCodex => "GPT Codex",
            LlmProviderKind::OpenCodeGo => "OpenCode Go",
            LlmProviderKind::MetaMuse => "Meta Muse",
            LlmProviderKind::LmStudio => "LM Studio",
            LlmProviderKind::LlamaCpp => "llama.cpp / local server",
            LlmProviderKind::Ollama => "Ollama",
            LlmProviderKind::LocalHf => "Local HF",
            LlmProviderKind::RemoteHf => "Remote HF",
            LlmProviderKind::ClaudeCodeAcp => "Claude Code",
            LlmProviderKind::CursorAcp => "Cursor (ACP)",
            LlmProviderKind::CodexAcp => "Codex",
            LlmProviderKind::MuseCodeAcp => "Muse Code (ACP)",
            LlmProviderKind::CopilotAcp => "GitHub Copilot (ACP)",
            LlmProviderKind::OpenCodeAcp => "OpenCode (ACP)",
            LlmProviderKind::AntigravityAcp => "Antigravity (ACP)",
            LlmProviderKind::Router => "Router (auto)",
            LlmProviderKind::Orchestrator => "Orchestrator",
        }
    }

    pub fn default_model_id(&self) -> &'static str {
        match self {
            LlmProviderKind::OpenAi => "gpt-4o-mini",
            LlmProviderKind::OpenRouter => "openai/gpt-4o-mini",
            LlmProviderKind::AzureOpenAi => "gpt-4o-mini",
            LlmProviderKind::CustomAnthropic => "claude-sonnet-4-5",
            LlmProviderKind::GptCodex => "gpt-4o-mini",
            LlmProviderKind::OpenCodeGo => "kimi-k2.7-code",
            LlmProviderKind::MetaMuse => "muse-wonder-1.0",
            // LM Studio / Ollama model ids depend on what's loaded/pulled; fetch the real
            // list from the dropdown.
            LlmProviderKind::LmStudio | LlmProviderKind::LlamaCpp => "local-model",
            LlmProviderKind::Ollama => "qwen2.5-coder:7b",
            LlmProviderKind::LocalHf => "local-hf-model",
            LlmProviderKind::RemoteHf => "remote-hf-model",
            // Informational only: Claude Code picks the model from its own config/login.
            LlmProviderKind::ClaudeCodeAcp => "sonnet",
            LlmProviderKind::CursorAcp
            | LlmProviderKind::CodexAcp
            | LlmProviderKind::MuseCodeAcp
            | LlmProviderKind::AntigravityAcp
            | LlmProviderKind::CopilotAcp
            | LlmProviderKind::OpenCodeAcp => "default",
            LlmProviderKind::Router => "balanced",
            LlmProviderKind::Orchestrator => "lead",
        }
    }

    /// Default port for a `RemoteSsh` compute target's runtime, i.e. the port the runtime
    /// listens on locally on the remote host. Used to pre-fill [`SshConfig`] when a provider
    /// config is switched to Remote, so e.g. LM Studio defaults to `1234` instead of
    /// Ollama's `11434`.
    pub fn default_remote_runtime_port(&self) -> u16 {
        match self {
            LlmProviderKind::LmStudio => 1234,
            LlmProviderKind::LlamaCpp => 8080,
            LlmProviderKind::LocalHf => 18080,
            // Different from Local HF so Remote HF can safely target this same machine over SSH.
            LlmProviderKind::RemoteHf => 18081,
            _ => 11434,
        }
    }

    /// Whether HTTP clients for this provider accept self-signed / invalid TLS certs when the
    /// user hasn't chosen (see [`ProviderConfig::allows_self_signed_tls`]).
    ///
    /// On for the self-hosted runtimes, which often run on a trusted LAN host behind HTTPS with
    /// a self-signed cert — same trust model as a local SearXNG instance. Off for everything
    /// that carries an API key to a hosted service (Azure, Anthropic-compatible proxies, …):
    /// accepting any certificate there hands the key to whoever sits on the network path.
    pub fn self_signed_tls_by_default(&self) -> bool {
        matches!(
            self,
            LlmProviderKind::LmStudio
                | LlmProviderKind::LlamaCpp
                | LlmProviderKind::Ollama
                | LlmProviderKind::LocalHf
                | LlmProviderKind::RemoteHf
        )
    }

    /// Providers whose endpoint the user types in, so a self-signed certificate is plausible
    /// and the Settings form offers the TLS override. The rest talk to fixed official
    /// endpoints (or launch a subprocess) and always validate certificates.
    pub fn has_custom_endpoint(&self) -> bool {
        matches!(
            self,
            LlmProviderKind::OpenAi
                | LlmProviderKind::CustomAnthropic
                | LlmProviderKind::AzureOpenAi
                | LlmProviderKind::LmStudio
                | LlmProviderKind::LlamaCpp
                | LlmProviderKind::Ollama
                | LlmProviderKind::LocalHf
                | LlmProviderKind::RemoteHf
        )
    }
}

/// Where the model server for a provider actually runs.
///
/// `Local` covers the common case (the runtime listens on this machine, or on a LAN host
/// reachable directly via `base_url`). `RemoteSsh` tunnels the connection through SSH port
/// forwarding so a runtime bound to `127.0.0.1` on a remote host (reachable only over SSH)
/// can still be reached as if it were local. See `crate::compute`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComputeLocation {
    #[default]
    Local,
    RemoteSsh(SshConfig),
}

/// SSH connection details for a remote compute target. The password itself is **not**
/// stored here — it lives in the OS keychain (see `crate::compute::store`), keyed by
/// [`LlmProviderKind::slug`], so it never ends up in `settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshConfig {
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub user: String,
    /// Port the model runtime (Ollama/LM Studio) listens on on the remote host.
    pub remote_runtime_port: u16,
    /// SHA-256 host key fingerprint ("SHA256:&lt;base64&gt;") pinned on the first successful
    /// connection (trust-on-first-use). `None` = not yet pinned; the next successful
    /// connect records it. A later connection presenting a different key is refused until
    /// the user accepts the new key. Not a secret, so it lives here in `settings.json`.
    #[serde(default)]
    pub pinned_host_key: Option<String>,
}

fn default_ssh_port() -> u16 {
    22
}

impl Default for SshConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: default_ssh_port(),
            user: String::new(),
            remote_runtime_port: 11434,
            pinned_host_key: None,
        }
    }
}

/// Connection/model configuration for one provider. Exactly one exists per
/// [`LlmProviderKind`], stored as the values of `AppSettings::providers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProviderConfig {
    /// Duplicated from the map key in `AppSettings::providers` so a config can be passed
    /// around as one self-contained value. `#[serde(skip)]` keeps it out of the JSON —
    /// the map key is the on-disk source of truth — and `AppSettings::normalize`
    /// re-stamps it after every load.
    #[serde(skip)]
    pub provider: LlmProviderKind,
    #[serde(default)]
    pub model_id: String,
    /// Override base URL (empty = use default for provider).
    #[serde(default)]
    pub base_url: String,
    /// Never written to `settings.json` — persisted in the OS keychain instead, keyed
    /// `api-key:{provider.slug()}`. See `AppSettings::migrate_secrets_to_keychain`.
    #[serde(default, skip_serializing)]
    pub api_key: String,
    #[serde(default)]
    pub openrouter_http_referer: String,
    #[serde(default)]
    pub openrouter_title: String,
    /// Optional explicit context window in tokens for this provider's model.
    /// `None` (or `0`) = auto: look it up from the built-in model catalog, then fall
    /// back to a conservative default. Set to a number to override the history trim budget.
    #[serde(default)]
    pub context_window: Option<usize>,
    /// Claude 4.6+ adaptive thinking effort. Empty = provider default (high).
    #[serde(default)]
    pub effort: String,
    /// Where the model server for this provider runs. Defaults to [`ComputeLocation::Local`]
    /// so existing/older settings files (no `location` field) behave exactly as before.
    #[serde(default)]
    pub location: ComputeLocation,
    /// Command line used to launch an ACP agent subprocess. Empty = that provider's
    /// built-in default. Run through the platform shell so `npx`,
    /// PATH lookup, and arguments all work as typed.
    #[serde(default)]
    pub acp_command: String,
    /// Accept self-signed / invalid TLS certificates from this provider's endpoint.
    /// `None` = the provider's default ([`LlmProviderKind::self_signed_tls_by_default`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_self_signed_tls: Option<bool>,
    /// Auto-approve all commands, file changes, MCP tools, and built-in oxi tools for this
    /// provider without interrupting the turn. Interactive questions and plan mode keep their
    /// normal behavior.
    #[serde(default)]
    pub allow_all_permissions: bool,
}

impl ProviderConfig {
    pub fn new(provider: LlmProviderKind) -> Self {
        Self {
            provider,
            model_id: provider.default_model_id().to_string(),
            location: if provider == LlmProviderKind::RemoteHf {
                ComputeLocation::RemoteSsh(SshConfig {
                    remote_runtime_port: provider.default_remote_runtime_port(),
                    ..SshConfig::default()
                })
            } else {
                ComputeLocation::Local
            },
            ..Self::default()
        }
    }

    /// `Some(&SshConfig)` when this provider's runtime is reached over an SSH tunnel.
    pub fn ssh_config(&self) -> Option<&SshConfig> {
        match &self.location {
            ComputeLocation::Local => None,
            ComputeLocation::RemoteSsh(cfg) => Some(cfg),
        }
    }

    /// Whether HTTP clients for this provider accept self-signed / invalid TLS certificates:
    /// the user's explicit choice, else the provider default. Fixed official endpoints never do.
    pub fn allows_self_signed_tls(&self) -> bool {
        self.provider.has_custom_endpoint()
            && self
                .allow_self_signed_tls
                .unwrap_or_else(|| self.provider.self_signed_tls_by_default())
    }

    pub fn effective_base_url(&self) -> String {
        let t = self.base_url.trim();
        if !t.is_empty() {
            t.trim_end_matches('/').to_string()
        } else {
            self.provider.default_base_url().to_string()
        }
    }

    /// Common mistakes in a user-typed base URL, as a one-line hint for the settings form.
    /// `None` when the field is empty (the default is used) or looks fine. Only covers the
    /// OpenAI Chat Completions providers, where oxi appends `/chat/completions` itself.
    pub fn base_url_warning(&self) -> Option<&'static str> {
        let url = self.base_url.trim().trim_end_matches('/');
        if url.is_empty() {
            return None;
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Some("The URL needs a scheme, e.g. http://localhost:8080/v1");
        }
        let openai_style = matches!(
            self.provider,
            LlmProviderKind::OpenAi
                | LlmProviderKind::LmStudio
                | LlmProviderKind::LlamaCpp
                | LlmProviderKind::Ollama
        );
        if !openai_style {
            return None;
        }
        if url.ends_with("/chat/completions") || url.ends_with("/completions") {
            return Some(
                "Drop the /chat/completions suffix: oxi appends it. Use the API prefix, e.g. …/v1",
            );
        }
        let path = url
            .split_once("://")
            .map(|(_, rest)| rest.split_once('/').map(|(_, p)| p).unwrap_or(""))
            .unwrap_or("");
        if path.is_empty() {
            return Some(
                "No API prefix: most OpenAI-compatible servers expect …/v1 (oxi appends /chat/completions).",
            );
        }
        None
    }

    /// Default command line for Claude Code (official native `claude` CLI over stream-json).
    pub const DEFAULT_ACP_COMMAND: &'static str = "claude";
    /// Legacy npm ACP adapter command, kept so existing chats resume seamlessly on upgrade.
    pub const LEGACY_CLAUDE_ACP_COMMAND: &'static str =
        "npx -y @agentclientprotocol/claude-agent-acp";
    pub const DEFAULT_CURSOR_ACP_COMMAND: &'static str = "agent acp";
    /// Default command line for Codex (official native `codex app-server` over stdio JSON-RPC).
    pub const DEFAULT_CODEX_ACP_COMMAND: &'static str = "codex app-server";
    /// Legacy npm ACP adapter command, kept so existing chats resume seamlessly on upgrade.
    pub const LEGACY_CODEX_ACP_COMMAND: &'static str = "npx -y @agentclientprotocol/codex-acp";
    /// Scoped package: the unscoped `muse-acp` on npm is an unrelated project.
    pub const DEFAULT_MUSE_ACP_COMMAND: &'static str = "npx -y @brokkai/muse-acp";
    /// The Copilot CLI is its own ACP server; `--acp` serves it over stdio.
    pub const DEFAULT_COPILOT_ACP_COMMAND: &'static str = "npx -y @github/copilot --acp";
    /// The OpenCode CLI is its own ACP server too; `acp` serves it over stdio.
    pub const DEFAULT_OPENCODE_ACP_COMMAND: &'static str = "npx -y opencode-ai acp";

    /// Native server from the official ACP registry. Linux requires an empty uid argument.
    pub const DEFAULT_ANTIGRAVITY_ACP_COMMAND: &'static str = if cfg!(windows) {
        "agy_acp_server.exe"
    } else if cfg!(target_os = "linux") {
        "agy_acp_server.par --uid="
    } else {
        "agy_acp_server.par"
    };

    /// Assumed window for an ACP agent that hasn't reported one yet.
    pub const ACP_CONTEXT_WINDOW: usize = 1_000_000;

    pub fn is_acp(&self) -> bool {
        self.provider.is_acp()
    }

    pub fn default_acp_command(&self) -> &'static str {
        match self.provider {
            LlmProviderKind::CursorAcp => Self::DEFAULT_CURSOR_ACP_COMMAND,
            LlmProviderKind::CodexAcp => Self::DEFAULT_CODEX_ACP_COMMAND,
            LlmProviderKind::MuseCodeAcp => Self::DEFAULT_MUSE_ACP_COMMAND,
            LlmProviderKind::CopilotAcp => Self::DEFAULT_COPILOT_ACP_COMMAND,
            LlmProviderKind::OpenCodeAcp => Self::DEFAULT_OPENCODE_ACP_COMMAND,
            LlmProviderKind::AntigravityAcp => Self::DEFAULT_ANTIGRAVITY_ACP_COMMAND,
            _ => Self::DEFAULT_ACP_COMMAND,
        }
    }

    /// Model ids the Claude Code adapter always advertises itself. Anything else is a custom id
    /// (`claude-opus-5`, a dated snapshot, …) that the adapter only offers once `ANTHROPIC_MODEL`
    /// names it — see [`Self::acp_env`].
    const CLAUDE_ACP_BUILTIN_MODELS: [&'static str; 4] = ["default", "opus", "sonnet", "haiku"];

    /// Environment variables for the ACP agent subprocess: the provider's API key (when set) plus,
    /// for Claude Code, `ANTHROPIC_MODEL` when the configured model is not one of the adapter's
    /// built-in aliases. The adapter validates `session/set_config_option` against its advertised
    /// list, so without this a custom id is silently ignored and the session stays on whatever the
    /// `opus`/`sonnet` aliases currently resolve to. With it, the adapter exposes the id as a
    /// "Custom model" option *and* makes it the session default.
    pub fn acp_env(&self) -> Vec<(String, String)> {
        let mut env = Vec::new();
        let key = self.api_key.trim();
        if !key.is_empty() {
            match self.provider {
                LlmProviderKind::ClaudeCodeAcp => {
                    env.push(("ANTHROPIC_API_KEY".to_string(), key.to_string()));
                }
                LlmProviderKind::CodexAcp => {
                    env.push(("CODEX_API_KEY".to_string(), key.to_string()));
                    env.push(("OPENAI_API_KEY".to_string(), key.to_string()));
                }
                // Takes priority over the `muse login` account, i.e. bills pay-as-you-go.
                LlmProviderKind::MuseCodeAcp => {
                    env.push(("META_API_KEY".to_string(), key.to_string()));
                }
                // A token with the "Copilot Requests" permission; first in the CLI's lookup order.
                LlmProviderKind::CopilotAcp => {
                    env.push(("COPILOT_GITHUB_TOKEN".to_string(), key.to_string()));
                }
                LlmProviderKind::AntigravityAcp => {
                    env.push(("GEMINI_API_KEY".to_string(), key.to_string()));
                }
                _ => {}
            }
        }
        let model = self.model_id.trim();
        if self.provider == LlmProviderKind::ClaudeCodeAcp
            && !model.is_empty()
            && !Self::CLAUDE_ACP_BUILTIN_MODELS.contains(&model)
        {
            env.push(("ANTHROPIC_MODEL".to_string(), model.to_string()));
        }
        env
    }

    /// The command line used to spawn the ACP agent, falling back to that agent's built-in default.
    pub fn effective_acp_command(&self) -> String {
        let t = self.acp_command.trim();
        if t.is_empty() {
            self.default_acp_command().to_string()
        } else {
            t.to_string()
        }
    }

    /// Resolve the effective context window in tokens for this provider.
    ///
    /// Order: explicit override > built-in catalog > provider/model default.
    /// Router defaults to 1M for transcript management; selected models keep their own limits.
    /// ACP agents report their real window in `usage_update`; until the first one arrives they get
    /// [`Self::ACP_CONTEXT_WINDOW`], and overrides don't apply (the agent manages its context).
    pub fn effective_context_window(&self, fallback_default: usize) -> usize {
        if self.provider == LlmProviderKind::Router {
            return self.context_window.filter(|w| *w > 0).unwrap_or(1_000_000);
        }
        if self.is_acp() {
            return Self::ACP_CONTEXT_WINDOW;
        }
        if let Some(cw) = self.context_window
            && cw > 0
        {
            return cw;
        }
        crate::agent::models::context_window_for_model(&self.model_id).unwrap_or(fallback_default)
    }
}

/// Legacy per-profile shape from the profiles era (multiple named profiles per provider).
/// Only used to migrate old `settings.json` files — see `AppSettings::load`. Must keep
/// deserializing a plaintext `api_key` so pre-keychain files still migrate their secrets.
#[derive(Debug, Clone, Deserialize)]
pub struct ProviderProfile {
    #[serde(default)]
    pub id: String,
    pub provider: LlmProviderKind,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub openrouter_http_referer: String,
    #[serde(default)]
    pub openrouter_title: String,
    #[serde(default)]
    pub context_window: Option<usize>,
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub location: ComputeLocation,
}

impl From<ProviderProfile> for ProviderConfig {
    fn from(p: ProviderProfile) -> Self {
        Self {
            provider: p.provider,
            model_id: p.model_id,
            base_url: p.base_url,
            api_key: p.api_key,
            openrouter_http_referer: p.openrouter_http_referer,
            openrouter_title: p.openrouter_title,
            context_window: p.context_window,
            effort: p.effort,
            location: p.location,
            acp_command: String::new(),
            allow_self_signed_tls: None,
            allow_all_permissions: false,
        }
    }
}

/// Which web search backend the `web_search` tool uses. DuckDuckGo is the zero-config
/// default; its HTML endpoint rate-limits bursts of requests with an anomaly challenge, in
/// which case the search falls back to Bing's RSS feed (also zero-config). Bing can be picked
/// explicitly to skip DuckDuckGo entirely. SearXNG routes through a user-configured instance
/// (see `searxng_url`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WebSearchBackend {
    #[default]
    DuckDuckGo,
    Bing,
    SearXng,
}

impl WebSearchBackend {
    pub const ALL: [WebSearchBackend; 3] = [
        WebSearchBackend::DuckDuckGo,
        WebSearchBackend::Bing,
        WebSearchBackend::SearXng,
    ];

    pub fn label(self) -> &'static str {
        match self {
            WebSearchBackend::Bing => "Bing",
            WebSearchBackend::DuckDuckGo => "DuckDuckGo",
            WebSearchBackend::SearXng => "SearXNG",
        }
    }
}

/// Overall text/UI density. Applied via egui's zoom factor so fonts and spacing scale together
/// and the layout stays coherent at every step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UiDensity {
    Compact,
    #[default]
    Normal,
    Comfortable,
}

impl UiDensity {
    pub const ALL: [UiDensity; 3] = [
        UiDensity::Compact,
        UiDensity::Normal,
        UiDensity::Comfortable,
    ];

    pub fn label(self) -> &'static str {
        match self {
            UiDensity::Compact => "Compact",
            UiDensity::Normal => "Normal",
            UiDensity::Comfortable => "Comfortable",
        }
    }

    /// egui zoom factor relative to the base 14px scale (Normal = 1.0).
    pub fn zoom_factor(self) -> f32 {
        match self {
            UiDensity::Compact => 0.96,
            UiDensity::Normal => 1.0,
            UiDensity::Comfortable => 1.04,
        }
    }
}

/// How much of each tool call the chat transcript shows unprompted. Any pill still unfolds on
/// click in every mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ToolDetail {
    /// Only the pills: running commands and edits stay folded too.
    Minimal,
    /// Pills fold; the running command, sub-agent and newest edit show their output.
    #[default]
    Balanced,
    /// Every tool call shows its output or diff.
    Expanded,
}

impl ToolDetail {
    pub const ALL: [ToolDetail; 3] = [
        ToolDetail::Minimal,
        ToolDetail::Balanced,
        ToolDetail::Expanded,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ToolDetail::Minimal => "Minimal",
            ToolDetail::Balanced => "Balanced",
            ToolDetail::Expanded => "Expanded",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ToolDetail::Minimal => "Just the tool pills. Click one to see its output.",
            ToolDetail::Balanced => {
                "Pills stay folded; the running command and the newest edit show their output."
            }
            ToolDetail::Expanded => "Every tool call shows its output or diff.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `settings.json` written by a pre-keychain version of oxi still has a plaintext
    /// `api_key` in its profiles; deserializing the legacy shape must still read that
    /// value so migration has something to move into the keychain on first load.
    #[test]
    fn legacy_plaintext_api_key_still_deserializes() {
        let json = r#"{"id":"t","name":"t","provider":"openai","model_id":"gpt-4o-mini","base_url":"","api_key":"sk-legacy","openrouter_http_referer":"","openrouter_title":""}"#;
        let p: ProviderProfile = serde_json::from_str(json).unwrap();
        assert_eq!(p.api_key, "sk-legacy");
    }

    #[test]
    fn new_config_defaults_to_local_compute() {
        let c = ProviderConfig::new(LlmProviderKind::Ollama);
        assert_eq!(c.location, ComputeLocation::Local);
        assert!(c.ssh_config().is_none());
    }

    #[test]
    fn ssh_config_returns_some_for_remote() {
        let mut c = ProviderConfig::new(LlmProviderKind::Ollama);
        c.location = ComputeLocation::RemoteSsh(SshConfig {
            host: "test-host".to_string(),
            port: 22,
            user: "testuser".to_string(),
            remote_runtime_port: 11434,
            pinned_host_key: None,
        });
        let cfg = c.ssh_config().expect("remote ssh config");
        assert_eq!(cfg.host, "test-host");
        assert_eq!(cfg.remote_runtime_port, 11434);
    }

    #[test]
    fn provider_config_missing_location_deserializes_to_local() {
        // Settings files written before compute targets existed have no `location` field.
        let json = r#"{"model_id":"x","base_url":""}"#;
        let c: ProviderConfig = serde_json::from_str(json).unwrap();
        assert_eq!(c.location, ComputeLocation::Local);
    }

    #[test]
    fn ssh_config_serde_roundtrip() {
        let loc = ComputeLocation::RemoteSsh(SshConfig {
            host: "test-host.local".to_string(),
            port: 2222,
            user: "testuser".to_string(),
            remote_runtime_port: 1234,
            pinned_host_key: Some("SHA256:abc123".to_string()),
        });
        let json = serde_json::to_string(&loc).unwrap();
        let back: ComputeLocation = serde_json::from_str(&json).unwrap();
        assert_eq!(loc, back);
    }

    #[test]
    fn ssh_config_missing_pinned_host_key_deserializes_to_none() {
        // Settings files written before host-key pinning existed have no field.
        let json =
            r#"{"kind":"remote_ssh","host":"h","port":22,"user":"u","remote_runtime_port":11434}"#;
        let loc: ComputeLocation = serde_json::from_str(json).unwrap();
        match loc {
            ComputeLocation::RemoteSsh(cfg) => assert_eq!(cfg.pinned_host_key, None),
            _ => panic!("expected remote ssh"),
        }
    }

    #[test]
    fn effective_base_url_uses_default_when_empty() {
        let c = ProviderConfig::new(LlmProviderKind::OpenAi);
        assert_eq!(c.effective_base_url(), "https://api.openai.com/v1");
    }

    #[test]
    fn effective_base_url_uses_override() {
        let mut c = ProviderConfig::new(LlmProviderKind::OpenAi);
        c.base_url = "http://localhost:8080/v1/".to_string();
        assert_eq!(c.effective_base_url(), "http://localhost:8080/v1");
    }

    #[test]
    fn base_url_warning_flags_common_mistakes() {
        let warn = |kind, url: &str| {
            let mut c = ProviderConfig::new(kind);
            c.base_url = url.to_string();
            c.base_url_warning()
        };
        assert!(warn(LlmProviderKind::LlamaCpp, "").is_none());
        assert!(warn(LlmProviderKind::LlamaCpp, "http://localhost:8080/v1").is_none());
        assert!(warn(LlmProviderKind::LlamaCpp, "http://localhost:8080/v1/").is_none());
        assert!(warn(LlmProviderKind::LlamaCpp, "http://localhost:8080").is_some());
        assert!(warn(LlmProviderKind::LlamaCpp, "localhost:8080/v1").is_some());
        assert!(warn(LlmProviderKind::OpenAi, "http://h/v1/chat/completions").is_some());
        // Azure / Anthropic endpoints have their own URL shapes; don't second-guess them.
        assert!(warn(LlmProviderKind::CustomAnthropic, "http://localhost:8000").is_none());
    }

    #[test]
    fn llamacpp_defaults_match_llama_server() {
        let c = ProviderConfig::new(LlmProviderKind::LlamaCpp);
        assert_eq!(c.effective_base_url(), "http://localhost:8080/v1");
        assert_eq!(
            LlmProviderKind::LlamaCpp.default_remote_runtime_port(),
            8080
        );
        assert!(c.allows_self_signed_tls());
    }

    #[test]
    fn hosted_providers_validate_tls_unless_the_user_opts_out() {
        for kind in [
            LlmProviderKind::AzureOpenAi,
            LlmProviderKind::CustomAnthropic,
        ] {
            let mut c = ProviderConfig::new(kind);
            assert!(
                !c.allows_self_signed_tls(),
                "{kind:?} must validate certs by default"
            );
            c.allow_self_signed_tls = Some(true);
            assert!(c.allows_self_signed_tls());
        }
        let mut ollama = ProviderConfig::new(LlmProviderKind::Ollama);
        assert!(ollama.allows_self_signed_tls());
        ollama.allow_self_signed_tls = Some(false);
        assert!(!ollama.allows_self_signed_tls());
        // Official endpoints ignore a stray override.
        let mut openrouter = ProviderConfig::new(LlmProviderKind::OpenRouter);
        openrouter.allow_self_signed_tls = Some(true);
        assert!(!openrouter.allows_self_signed_tls());
    }

    #[test]
    fn tls_override_round_trips_and_stays_out_of_json_when_unset() {
        let c = ProviderConfig::new(LlmProviderKind::AzureOpenAi);
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("allow_self_signed_tls"));
        let mut c = c;
        c.allow_self_signed_tls = Some(true);
        let back: ProviderConfig =
            serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.allow_self_signed_tls, Some(true));
    }

    #[test]
    fn router_context_defaults_to_one_million_with_optional_override() {
        let mut cfg = ProviderConfig::new(LlmProviderKind::Router);
        assert_eq!(cfg.effective_context_window(128_000), 1_000_000);
        cfg.context_window = Some(256_000);
        assert_eq!(cfg.effective_context_window(128_000), 256_000);
        cfg.context_window = Some(0);
        assert_eq!(cfg.effective_context_window(128_000), 1_000_000);
    }

    #[test]
    fn provider_labels_not_empty() {
        for kind in LlmProviderKind::ALL {
            assert!(!kind.label().is_empty());
            assert!(!kind.default_model_id().is_empty());
            // ACP providers launch subprocesses and the Router delegates; neither has a URL.
            if !ProviderConfig::new(kind).is_acp() && !kind.is_pseudo() {
                assert!(!kind.default_base_url().is_empty());
            }
        }
    }

    /// The slug must match the serde `lowercase` rename exactly — it's used as the
    /// `settings.json` map key, so a mismatch would silently break round-tripping.
    #[test]
    fn slug_matches_serde_name() {
        for kind in LlmProviderKind::ALL {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.slug()));
        }
    }
}
