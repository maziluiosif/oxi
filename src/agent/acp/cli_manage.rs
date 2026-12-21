//! External coding-agent CLI inspection, updates, and account sign-in/sign-out.
//!
//! All functions here are async and safe to call off the UI thread. Probing never installs
//! packages or mutates auth; updates and sign-in/sign-out only run when triggered explicitly
//! from Settings.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use super::backend::{resolve_cli_binary, split_shell_words};
use super::{antigravity, install};
use crate::settings::{LlmProviderKind, ProviderConfig};

/// Canonical order for the Coding agents list in Settings.
pub const CODING_AGENTS: [LlmProviderKind; 7] = [
    LlmProviderKind::ClaudeCodeAcp,
    LlmProviderKind::CodexAcp,
    LlmProviderKind::AntigravityAcp,
    LlmProviderKind::CursorAcp,
    LlmProviderKind::CopilotAcp,
    LlmProviderKind::OpenCodeAcp,
    LlmProviderKind::MuseCodeAcp,
];

const PROBE_TIMEOUT: Duration = Duration::from_secs(6);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(180);
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(30);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

/// Account sign-in state reported by an external coding-agent CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliAuthState {
    SignedIn {
        /// Compact tag for the list row subline (e.g. "pro", "ChatGPT").
        short: String,
        /// Full human-readable status for the detail card (e.g. "user@example.com · pro").
        detail: String,
    },
    SignedOut,
    /// The CLI does not expose a non-interactive status check.
    Unknown,
}

/// How oxi updates a detected external CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliUpdateMethod {
    ClaudeSelfUpdate(PathBuf),
    CodexSelfUpdate(PathBuf),
    AntigravitySelfUpdate(PathBuf),
    BrewCask { cask: &'static str },
    BrewFormula { formula: &'static str },
    NpmGlobal { package: &'static str },
    ManagedNpmAdapter,
}

impl CliUpdateMethod {
    /// Human-readable command description shown in tooltips and status banners.
    pub fn command_hint(&self) -> String {
        match self {
            Self::ClaudeSelfUpdate(_) => "claude update".to_owned(),
            Self::CodexSelfUpdate(_) => "codex update".to_owned(),
            Self::AntigravitySelfUpdate(_) => "agy update".to_owned(),
            Self::BrewCask { cask } => format!("brew upgrade --cask {cask}"),
            Self::BrewFormula { formula } => format!("brew upgrade {formula}"),
            Self::NpmGlobal { package } => format!("npm install -g {package}@latest"),
            Self::ManagedNpmAdapter => "update managed ACP adapter".to_owned(),
        }
    }
}

/// Snapshot of one external coding-agent CLI on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliProbeInfo {
    pub kind: LlmProviderKind,
    /// Expected executable name shown when not found on PATH.
    pub expected_binary: &'static str,
    /// Resolved executable path on disk when detected.
    pub binary_path: Option<PathBuf>,
    /// Detected version without leading `v`, e.g. `2.1.331` or `0.172.0`.
    pub version: Option<String>,
    /// Login state for CLIs that support non-interactive auth status.
    pub auth: CliAuthState,
    /// Supported update mechanism for this install, if any.
    pub update_method: Option<CliUpdateMethod>,
    /// Whether oxi can run browser login / logout directly for this CLI.
    pub supports_login: bool,
}

impl CliProbeInfo {
    pub fn installed(&self) -> bool {
        self.binary_path.is_some()
    }

    /// Shortened path with `$HOME` collapsed to `~`, suitable for compact UI sublines.
    pub fn display_path(&self) -> Option<String> {
        self.binary_path.as_deref().map(shorten_home_path)
    }
}

/// Expected primary binary name for each external coding agent.
pub fn expected_binary(kind: LlmProviderKind) -> &'static str {
    match kind {
        LlmProviderKind::ClaudeCodeAcp => "claude",
        LlmProviderKind::CodexAcp => "codex",
        LlmProviderKind::AntigravityAcp => "agy",
        LlmProviderKind::CursorAcp => "agent",
        LlmProviderKind::CopilotAcp => "copilot",
        LlmProviderKind::OpenCodeAcp => "opencode",
        LlmProviderKind::MuseCodeAcp => "muse",
        _ => "",
    }
}

/// Installation hint shown when an external CLI is not detected on PATH.
pub fn install_hint(kind: LlmProviderKind) -> &'static str {
    match kind {
        LlmProviderKind::ClaudeCodeAcp => {
            "Install Claude Code: curl -fsSL https://claude.ai/install.sh | bash"
        }
        LlmProviderKind::CodexAcp => {
            "Install Codex CLI: brew install --cask codex  or  npm i -g @openai/codex"
        }
        LlmProviderKind::AntigravityAcp => {
            "Install Antigravity CLI: brew install --cask antigravity-cli"
        }
        LlmProviderKind::CursorAcp => "Install Cursor CLI (`agent`) from cursor.com/cli",
        LlmProviderKind::CopilotAcp => "Install GitHub Copilot CLI: npm i -g @github/copilot",
        LlmProviderKind::OpenCodeAcp => {
            "Install OpenCode: brew install opencode  or  npm i -g opencode-ai"
        }
        LlmProviderKind::MuseCodeAcp => "Install Muse Code CLI (`muse`) and run `muse login`",
        _ => "",
    }
}

/// The one command that installs `kind`'s CLI on this platform, from [`install_hint`]: the
/// text after "Install …: ", the first of its "or" choices on macOS and the last elsewhere
/// (Homebrew casks are macOS-only). None when the hint names no command (a web page instead).
pub fn install_command(kind: LlmProviderKind) -> Option<&'static str> {
    install_command_from(install_hint(kind), cfg!(target_os = "macos"))
}

/// [`install_command`] for another machine: `macos` says whether it runs macOS.
pub fn install_command_for(kind: LlmProviderKind, macos: bool) -> Option<&'static str> {
    install_command_from(install_hint(kind), macos)
}

fn install_command_from(hint: &'static str, macos: bool) -> Option<&'static str> {
    let (_, commands) = hint.split_once(": ")?;
    let mut choices = commands.split("  or  ").map(str::trim);
    let command = if macos {
        choices.next()?
    } else {
        choices.last()?
    };
    if !macos && command.contains("--cask") {
        return None;
    }
    (!command.is_empty() && !command.contains('`')).then_some(command)
}

/// Whether oxi supports direct `Sign in` / `Sign out` actions for this CLI.
pub fn supports_cli_login(kind: LlmProviderKind) -> bool {
    matches!(
        kind,
        LlmProviderKind::ClaudeCodeAcp
            | LlmProviderKind::CodexAcp
            | LlmProviderKind::AntigravityAcp
    )
}

fn is_antigravity_cli_binary(bin: &Path) -> bool {
    let stem = super::backend::binary_stem(&bin.to_string_lossy());
    matches!(stem.as_str(), "agy" | "antigravity")
}

/// Probe every coding agent concurrently so Settings → Refresh stays fast.
pub async fn probe_all_agents(
    configs: Vec<(LlmProviderKind, ProviderConfig)>,
) -> Vec<CliProbeInfo> {
    let futs = configs
        .into_iter()
        .map(|(kind, cfg)| async move { probe_agent(kind, &cfg).await });
    futures_util::future::join_all(futs).await
}

/// Probe one coding agent: binary path, version, auth status, and update method.
pub async fn probe_agent(kind: LlmProviderKind, cfg: &ProviderConfig) -> CliProbeInfo {
    let expected = expected_binary(kind);
    let binary_path = resolve_agent_binary(kind, cfg).await;
    let Some(bin) = binary_path else {
        let managed = install::adapter_for(&cfg.effective_acp_command()).is_some()
            && install::installed_launch(&cfg.effective_acp_command()).is_some();
        return CliProbeInfo {
            kind,
            expected_binary: expected,
            binary_path: None,
            version: None,
            auth: CliAuthState::Unknown,
            update_method: managed.then_some(CliUpdateMethod::ManagedNpmAdapter),
            supports_login: supports_cli_login(kind),
        };
    };

    let (version, auth) = tokio::join!(probe_version(&bin), probe_auth(kind, &bin));
    let update_method = detect_update_method(kind, cfg, &bin);
    CliProbeInfo {
        kind,
        expected_binary: expected,
        binary_path: Some(bin),
        version,
        auth,
        update_method,
        supports_login: supports_cli_login(kind),
    }
}

async fn resolve_agent_binary(kind: LlmProviderKind, cfg: &ProviderConfig) -> Option<PathBuf> {
    let custom = cfg.acp_command.trim();
    if !custom.is_empty() && custom != cfg.default_acp_command() {
        let words = split_shell_words(custom);
        if let Some(program) = words.first() {
            let stem = Path::new(program)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if !matches!(stem, "npx" | "npm" | "uvx") {
                return resolve_cli_binary(program, &[".local/bin"], None).await;
            }
        }
    }

    match kind {
        LlmProviderKind::ClaudeCodeAcp => {
            resolve_cli_binary(
                "claude",
                &[".local/bin", ".claude/local"],
                install::bundled_claude_cli(),
            )
            .await
        }
        LlmProviderKind::CodexAcp => {
            resolve_cli_binary("codex", &[".local/bin", ".codex/bin"], None).await
        }
        LlmProviderKind::AntigravityAcp => {
            for prog in ["agy", "antigravity", "agy_acp_server.par", "agy_acp_server"] {
                if let Some(p) = resolve_cli_binary(prog, &[".local/bin"], None).await {
                    return Some(p);
                }
            }
            antigravity::managed_binary_if_installed()
        }
        LlmProviderKind::CursorAcp => {
            for prog in ["agent", "cursor-agent"] {
                if let Some(p) = resolve_cli_binary(prog, &[".local/bin"], None).await {
                    return Some(p);
                }
            }
            None
        }
        LlmProviderKind::CopilotAcp => resolve_cli_binary("copilot", &[".local/bin"], None).await,
        LlmProviderKind::OpenCodeAcp => {
            resolve_cli_binary("opencode", &[".local/bin", ".opencode/bin"], None).await
        }
        LlmProviderKind::MuseCodeAcp => resolve_cli_binary("muse", &[".local/bin"], None).await,
        _ => None,
    }
}

async fn probe_version(bin: &Path) -> Option<String> {
    let out = run_capture(bin, &["--version"], PROBE_TIMEOUT).await.ok()?;
    let combined = if out.stdout.trim().is_empty() {
        out.stderr
    } else {
        out.stdout
    };
    extract_version(&combined)
}

async fn probe_auth(kind: LlmProviderKind, bin: &Path) -> CliAuthState {
    match kind {
        LlmProviderKind::ClaudeCodeAcp => {
            let Ok(out) = run_capture(bin, &["auth", "status"], PROBE_TIMEOUT).await else {
                return CliAuthState::Unknown;
            };
            let text = if out.stdout.trim().is_empty() {
                &out.stderr
            } else {
                &out.stdout
            };
            parse_claude_auth_status(text)
        }
        LlmProviderKind::CodexAcp => {
            let Ok(out) = run_capture(bin, &["login", "status"], PROBE_TIMEOUT).await else {
                return CliAuthState::Unknown;
            };
            let combined = format!("{}\n{}", out.stdout.trim(), out.stderr.trim());
            parse_codex_login_status(out.success, &combined)
        }
        LlmProviderKind::AntigravityAcp if is_antigravity_cli_binary(bin) => {
            antigravity_cli_auth(bin)
                .await
                .unwrap_or(CliAuthState::Unknown)
        }
        _ => CliAuthState::Unknown,
    }
}

/// Whether the Antigravity CLI is signed in. Never opens a browser, unlike `agy --print`.
pub(crate) async fn antigravity_cli_auth(bin: &Path) -> Result<CliAuthState, String> {
    let out = run_capture(bin, &["login", "--status"], PROBE_TIMEOUT)
        .await
        .map_err(|e| format!("agy login --status: {e}"))?;
    let combined = format!("{}\n{}", out.stdout.trim(), out.stderr.trim());
    Ok(parse_antigravity_login_status(out.success, &combined))
}

/// Detect the safest non-interactive update strategy for an installed CLI binary.
pub fn detect_update_method(
    kind: LlmProviderKind,
    cfg: &ProviderConfig,
    bin: &Path,
) -> Option<CliUpdateMethod> {
    let canonical = std::fs::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf());
    detect_update_method_for_paths(kind, cfg, bin, &canonical)
}

fn detect_update_method_for_paths(
    kind: LlmProviderKind,
    cfg: &ProviderConfig,
    bin: &Path,
    canonical: &Path,
) -> Option<CliUpdateMethod> {
    let canon = canonical.to_string_lossy().replace('\\', "/");
    match kind {
        LlmProviderKind::ClaudeCodeAcp => {
            if canon.contains("/Caskroom/claude-code/") {
                Some(CliUpdateMethod::BrewCask {
                    cask: "claude-code",
                })
            } else if canon.contains("/node_modules/") {
                Some(CliUpdateMethod::NpmGlobal {
                    package: "@anthropic-ai/claude-code",
                })
            } else {
                Some(CliUpdateMethod::ClaudeSelfUpdate(bin.to_path_buf()))
            }
        }
        LlmProviderKind::CodexAcp => {
            if canon.contains("/Caskroom/codex/") {
                Some(CliUpdateMethod::BrewCask { cask: "codex" })
            } else if canon.contains("/Cellar/codex/") {
                Some(CliUpdateMethod::BrewFormula { formula: "codex" })
            } else if canon.contains("/node_modules/") {
                Some(CliUpdateMethod::NpmGlobal {
                    package: "@openai/codex",
                })
            } else {
                Some(CliUpdateMethod::CodexSelfUpdate(bin.to_path_buf()))
            }
        }
        LlmProviderKind::AntigravityAcp => {
            if canon.contains("/Caskroom/antigravity-cli/") {
                Some(CliUpdateMethod::BrewCask {
                    cask: "antigravity-cli",
                })
            } else if canon.contains("/Caskroom/antigravity/") {
                Some(CliUpdateMethod::BrewCask {
                    cask: "antigravity",
                })
            } else if is_antigravity_cli_binary(bin) {
                Some(CliUpdateMethod::AntigravitySelfUpdate(bin.to_path_buf()))
            } else {
                None
            }
        }
        LlmProviderKind::OpenCodeAcp => {
            if canon.contains("/Cellar/opencode/") {
                Some(CliUpdateMethod::BrewFormula {
                    formula: "opencode",
                })
            } else if canon.contains("/node_modules/") {
                Some(CliUpdateMethod::NpmGlobal {
                    package: "opencode-ai",
                })
            } else if install::adapter_for(&cfg.effective_acp_command()).is_some() {
                Some(CliUpdateMethod::ManagedNpmAdapter)
            } else {
                None
            }
        }
        LlmProviderKind::CopilotAcp => {
            if canon.contains("/node_modules/") {
                Some(CliUpdateMethod::NpmGlobal {
                    package: "@github/copilot",
                })
            } else if install::adapter_for(&cfg.effective_acp_command()).is_some() {
                Some(CliUpdateMethod::ManagedNpmAdapter)
            } else {
                None
            }
        }
        LlmProviderKind::MuseCodeAcp => install::adapter_for(&cfg.effective_acp_command())
            .map(|_| CliUpdateMethod::ManagedNpmAdapter),
        _ => None,
    }
}

/// Run the detected updater for an agent CLI and return a summary plus the refreshed probe.
pub async fn update_agent_cli(
    kind: LlmProviderKind,
    cfg: &ProviderConfig,
    previous: Option<&CliProbeInfo>,
) -> (Result<String, String>, CliProbeInfo) {
    let before_probe = match previous {
        Some(p) => p.clone(),
        None => probe_agent(kind, cfg).await,
    };
    let Some(method) = before_probe.update_method.clone() else {
        return (
            Err(format!(
                "No automatic updater for {}. Update it with its own package manager.",
                kind.label()
            )),
            before_probe,
        );
    };

    let old_version = before_probe.version.clone();
    let run_res = match &method {
        CliUpdateMethod::ClaudeSelfUpdate(bin) => {
            run_capture(bin, &["update"], UPDATE_TIMEOUT).await
        }
        CliUpdateMethod::CodexSelfUpdate(bin) => {
            run_capture(bin, &["update"], UPDATE_TIMEOUT).await
        }
        CliUpdateMethod::AntigravitySelfUpdate(bin) => {
            run_capture(bin, &["update"], UPDATE_TIMEOUT).await
        }
        CliUpdateMethod::BrewCask { cask } => {
            run_program_capture("brew", &["upgrade", "--cask", cask], UPDATE_TIMEOUT).await
        }
        CliUpdateMethod::BrewFormula { formula } => {
            run_program_capture("brew", &["upgrade", formula], UPDATE_TIMEOUT).await
        }
        CliUpdateMethod::NpmGlobal { package } => {
            let spec = format!("{package}@latest");
            let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
            run_program_capture(npm, &["install", "-g", &spec], UPDATE_TIMEOUT).await
        }
        CliUpdateMethod::ManagedNpmAdapter => {
            let changed = install::update_installed(true, true).await;
            Ok(CmdOutput {
                success: true,
                stdout: if changed {
                    "Updated managed ACP adapter.".to_owned()
                } else {
                    "Managed ACP adapter is already up to date.".to_owned()
                },
                stderr: String::new(),
            })
        }
    };

    let after_probe = probe_agent(kind, cfg).await;
    let outcome = match run_res {
        Ok(out) if out.success => {
            let summary = match (&old_version, &after_probe.version) {
                (Some(old), Some(new)) if old != new => {
                    format!("Updated {} from v{old} to v{new}.", kind.label())
                }
                (_, Some(cur)) => {
                    let combined = format!("{}\n{}", out.stdout, out.stderr).to_ascii_lowercase();
                    if combined.contains("up to date")
                        || combined.contains("already installed")
                        || combined.contains("already on")
                        || combined.contains("latest")
                    {
                        format!("{} is already up to date (v{cur}).", kind.label())
                    } else {
                        format!("{} is on v{cur}.", kind.label())
                    }
                }
                _ => last_non_empty_line(&out.stdout)
                    .or_else(|| last_non_empty_line(&out.stderr))
                    .unwrap_or_else(|| format!("Updated {}.", kind.label())),
            };
            Ok(summary)
        }
        Ok(out) => {
            let detail = last_non_empty_line(&out.stderr)
                .or_else(|| last_non_empty_line(&out.stdout))
                .unwrap_or_else(|| "update command exited with an error".to_owned());
            Err(format!("`{}` failed: {detail}", method.command_hint()))
        }
        Err(e) => Err(format!("`{}` failed: {e}", method.command_hint())),
    };
    (outcome, after_probe)
}

/// Launch the CLI's browser sign-in flow (`claude auth login` or `codex login`), forwarding any
/// printed login URL via `on_url` and honouring `cancel`. Returns the outcome and refreshed probe.
pub async fn login_agent_cli(
    kind: LlmProviderKind,
    cfg: &ProviderConfig,
    cancel: Arc<AtomicBool>,
    mut on_url: impl FnMut(String),
) -> (Result<String, String>, CliProbeInfo) {
    let probe = probe_agent(kind, cfg).await;
    let Some(bin) = probe.binary_path.clone() else {
        return (
            Err(format!(
                "{} CLI is not installed. {}",
                kind.label(),
                install_hint(kind)
            )),
            probe,
        );
    };

    let args: &[&str] = match kind {
        LlmProviderKind::ClaudeCodeAcp => &["auth", "login"],
        LlmProviderKind::CodexAcp => &["login"],
        LlmProviderKind::AntigravityAcp if is_antigravity_cli_binary(&bin) => &["login"],
        LlmProviderKind::AntigravityAcp => {
            return (
                Err("Install the Antigravity CLI (`agy`) to sign in from Settings.".to_owned()),
                probe,
            );
        }
        _ => {
            return (
                Err(format!(
                    "{} does not support in-app CLI login yet.",
                    kind.label()
                )),
                probe,
            );
        }
    };

    let mut cmd = Command::new(&bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_no_window(&mut cmd);
    crate::shell_env::apply_async(&mut cmd).await;

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                Err(format!("Could not start `{}`: {e}", bin.display())),
                probe,
            );
        }
    };

    let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    if let Some(stdout) = child.stdout.take() {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(line);
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(line);
            }
        });
    }
    drop(line_tx);

    let deadline = tokio::time::Instant::now() + LOGIN_TIMEOUT;
    let mut recent_lines: Vec<String> = Vec::new();
    let mut seen_url = false;
    let status_result: Result<std::process::ExitStatus, String> = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill().await;
            break Err("Sign-in cancelled.".to_owned());
        }
        tokio::select! {
            maybe_line = line_rx.recv() => {
                if let Some(line) = maybe_line {
                    let clean = strip_ansi(&line);
                    let trimmed = clean.trim();
                    if !trimmed.is_empty() {
                        if !seen_url && let Some(url) = extract_https_url(trimmed) {
                            seen_url = true;
                            on_url(url);
                        }
                        if recent_lines.len() >= 12 {
                            recent_lines.remove(0);
                        }
                        recent_lines.push(trimmed.to_owned());
                    }
                }
            }
            wait = child.wait() => {
                // Drain any remaining buffered lines.
                while let Ok(line) = line_rx.try_recv() {
                    let clean = strip_ansi(&line);
                    let trimmed = clean.trim();
                    if !trimmed.is_empty() {
                        if recent_lines.len() >= 12 {
                            recent_lines.remove(0);
                        }
                        recent_lines.push(trimmed.to_owned());
                    }
                }
                break wait.map_err(|e| format!("Wait failed: {e}"));
            }
            _ = tokio::time::sleep(Duration::from_millis(200)) => {
                if tokio::time::Instant::now() >= deadline {
                    let _ = child.kill().await;
                    break Err("Timed out waiting for browser sign-in. Try again.".to_owned());
                }
            }
        }
    };

    let after_probe = probe_agent(kind, cfg).await;
    let outcome = match status_result {
        Ok(status) if status.success() => match &after_probe.auth {
            CliAuthState::SignedIn { detail, .. } => {
                Ok(format!("Signed in to {} ({detail}).", kind.label()))
            }
            _ => Ok(format!("Signed in to {}.", kind.label())),
        },
        Ok(_) => {
            let detail = recent_lines
                .last()
                .cloned()
                .unwrap_or_else(|| "login command exited with an error".to_owned());
            Err(format!("Sign-in failed: {detail}"))
        }
        Err(e) => Err(e),
    };
    (outcome, after_probe)
}

/// Sign out of the external CLI (`claude auth logout` or `codex logout`) and refresh probe state.
pub async fn logout_agent_cli(
    kind: LlmProviderKind,
    cfg: &ProviderConfig,
) -> (Result<String, String>, CliProbeInfo) {
    let probe = probe_agent(kind, cfg).await;
    let Some(bin) = probe.binary_path.clone() else {
        return (
            Err(format!("{} CLI is not installed.", kind.label())),
            probe,
        );
    };
    let args: &[&str] = match kind {
        LlmProviderKind::ClaudeCodeAcp => &["auth", "logout"],
        LlmProviderKind::CodexAcp => &["logout"],
        LlmProviderKind::AntigravityAcp if is_antigravity_cli_binary(&bin) => &["logout"],
        _ => {
            return (
                Err(format!("{} does not support CLI sign-out.", kind.label())),
                probe,
            );
        }
    };
    let res = run_capture(&bin, args, LOGOUT_TIMEOUT).await;
    let after_probe = probe_agent(kind, cfg).await;
    let outcome = match res {
        Ok(out) if out.success => Ok(format!("Signed out of {}.", kind.label())),
        Ok(out) => {
            let detail = last_non_empty_line(&out.stderr)
                .or_else(|| last_non_empty_line(&out.stdout))
                .unwrap_or_else(|| "logout command failed".to_owned());
            Err(format!("Sign-out failed: {detail}"))
        }
        Err(e) => Err(format!("Sign-out failed: {e}")),
    };
    (outcome, after_probe)
}

struct CmdOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

async fn run_program_capture(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<CmdOutput, String> {
    let bin = resolve_cli_binary(program, &[".local/bin"], None)
        .await
        .unwrap_or_else(|| PathBuf::from(program));
    run_capture(&bin, args, timeout).await
}

async fn run_capture(bin: &Path, args: &[&str], timeout: Duration) -> Result<CmdOutput, String> {
    super::refuse_real_agent_cli_in_tests(bin)?;
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_no_window(&mut cmd);
    crate::shell_env::apply_async(&mut cmd).await;

    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| "command timed out".to_owned())?
        .map_err(|e| e.to_string())?;
    Ok(CmdOutput {
        success: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Collapse the user's home directory prefix into `~` for compact display.
pub fn shorten_home_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        let rel_str = rel.display().to_string();
        if rel_str.is_empty() {
            return "~".to_owned();
        }
        let sep = std::path::MAIN_SEPARATOR;
        return format!("~{sep}{rel_str}");
    }
    path.display().to_string()
}

/// Extract a semver-like version string (`2.1.331`, `0.172.0`, `1.5.13`) from `--version` output.
pub fn extract_version(output: &str) -> Option<String> {
    let cleaned = strip_ansi(output);
    for token in cleaned.split_whitespace() {
        let trimmed = token.trim_matches(['(', ')', ',', ';', ':', '"']);
        let candidate = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        if is_semver_like(candidate) {
            return Some(candidate.to_owned());
        }
    }
    None
}

fn is_semver_like(s: &str) -> bool {
    let core = s.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    (2..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Parse JSON output of `claude auth status`.
pub fn parse_claude_auth_status(output: &str) -> CliAuthState {
    let cleaned = strip_ansi(output);
    let Some(start) = cleaned.find('{') else {
        return CliAuthState::Unknown;
    };
    let Some(end) = cleaned.rfind('}') else {
        return CliAuthState::Unknown;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&cleaned[start..=end]) else {
        return CliAuthState::Unknown;
    };
    let Some(logged_in) = val.get("loggedIn").and_then(|v| v.as_bool()) else {
        return CliAuthState::Unknown;
    };
    if !logged_in {
        return CliAuthState::SignedOut;
    }
    let email = val
        .get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let plan = val
        .get("planTier")
        .or_else(|| val.get("subscriptionType"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let method = val
        .get("authMethod")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let short = match (method, plan) {
        (Some(m), Some(p)) => format!("{m} ({p})"),
        (None, Some(p)) => p.to_owned(),
        (Some(m), None) => m.to_owned(),
        (None, None) => "Signed in".to_owned(),
    };
    let detail = match (email, plan, method) {
        (Some(e), Some(p), _) => format!("{e} · {p}"),
        (Some(e), None, Some(m)) => format!("{e} · {m}"),
        (Some(e), None, None) => e.to_owned(),
        (None, Some(p), Some(m)) => format!("{m} · {p}"),
        (None, Some(p), None) => p.to_owned(),
        (None, None, Some(m)) => m.to_owned(),
        (None, None, None) => "Signed in".to_owned(),
    };
    CliAuthState::SignedIn { short, detail }
}

/// Parse output of `codex login status`.
pub fn parse_codex_login_status(exit_ok: bool, output: &str) -> CliAuthState {
    let cleaned = strip_ansi(output);
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("not logged in") || lower.contains("logged out") {
        return CliAuthState::SignedOut;
    }
    if lower.contains("logged in") {
        let first_line = cleaned
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("Logged in")
            .to_owned();
        let short = if lower.contains("chatgpt") {
            "ChatGPT".to_owned()
        } else if lower.contains("api key") {
            "API key".to_owned()
        } else {
            "Signed in".to_owned()
        };
        return CliAuthState::SignedIn {
            short,
            detail: first_line,
        };
    }
    if !exit_ok {
        CliAuthState::SignedOut
    } else {
        CliAuthState::Unknown
    }
}

/// Parse output of `agy login --status` (exits `0` when signed in, `1` when signed out).
pub fn parse_antigravity_login_status(exit_ok: bool, output: &str) -> CliAuthState {
    let cleaned = strip_ansi(output);
    let lower = cleaned.to_ascii_lowercase();
    // Older `agy` builds without `login --status` or sandboxed/permission-denied probes must not
    // be misreported as signed out.
    if lower.contains("unknown subcommand")
        || lower.contains("unknown flag")
        || lower.contains("flag provided but not defined")
        || lower.contains("operation not permitted")
        || lower.contains("permission denied")
    {
        return CliAuthState::Unknown;
    }
    if lower.contains("not signed in")
        || lower.contains("not logged in")
        || lower.contains("not authenticated")
        || lower.contains("logged out")
        || lower.contains("signed out")
    {
        return CliAuthState::SignedOut;
    }
    if exit_ok {
        let line = cleaned
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !is_glog_line(l) && !l.contains("[Admin Control]"))
            .unwrap_or("Signed in to Google");
        let short = if lower.contains("api key") {
            "API key".to_owned()
        } else {
            "Google".to_owned()
        };
        return CliAuthState::SignedIn {
            short,
            detail: line.to_owned(),
        };
    }
    CliAuthState::SignedOut
}

fn is_glog_line(line: &str) -> bool {
    let b = line.as_bytes();
    b.len() >= 6
        && matches!(b[0], b'W' | b'I' | b'E' | b'F')
        && b[1..5].iter().all(u8::is_ascii_digit)
        && b[5] == b' '
}

fn extract_https_url(line: &str) -> Option<String> {
    let idx = line.find("https://")?;
    let rest = &line[idx..];
    let url = rest
        .split_whitespace()
        .next()?
        .trim_end_matches([')', ']', '.', ',', ';', '"', '\'']);
    (url.len() > "https://".len()).then(|| url.to_owned())
}

fn last_non_empty_line(text: &str) -> Option<String> {
    strip_ansi(text)
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(ToOwned::to_owned)
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if matches!(chars.peek(), Some('[')) {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn install_commands_are_one_runnable_line_per_platform() {
        use LlmProviderKind::*;
        let mac = |k| install_command_from(install_hint(k), true);
        let other = |k| install_command_from(install_hint(k), false);
        assert_eq!(
            mac(ClaudeCodeAcp),
            Some("curl -fsSL https://claude.ai/install.sh | bash")
        );
        assert_eq!(mac(CodexAcp), Some("brew install --cask codex"));
        assert_eq!(other(CodexAcp), Some("npm i -g @openai/codex"));
        assert_eq!(other(AntigravityAcp), None, "a Homebrew cask is macOS-only");
        assert_eq!(other(CopilotAcp), Some("npm i -g @github/copilot"));
        // Hints that point at a web page, not a command.
        assert_eq!(mac(CursorAcp), None);
        assert_eq!(mac(MuseCodeAcp), None);
        assert_eq!(mac(OpenAi), None);
    }

    use super::*;

    #[test]
    fn extracts_versions_from_real_cli_outputs() {
        assert_eq!(
            extract_version("2.1.331 (Claude Code)\n"),
            Some("2.1.331".to_owned())
        );
        assert_eq!(
            extract_version("codex-cli 0.172.0\n"),
            Some("0.172.0".to_owned())
        );
        assert_eq!(extract_version("1.5.13\n"), Some("1.5.13".to_owned()));
        assert_eq!(
            extract_version("opencode v0.14.2-beta.1"),
            Some("0.14.2-beta.1".to_owned())
        );
        assert_eq!(extract_version("no version here"), None);
    }

    #[test]
    fn parses_claude_auth_status_json() {
        let logged_in = r#"{
            "loggedIn": true,
            "authMethod": "claude.ai",
            "email": "user@example.com",
            "planTier": "pro"
        }"#;
        assert_eq!(
            parse_claude_auth_status(logged_in),
            CliAuthState::SignedIn {
                short: "claude.ai (pro)".to_owned(),
                detail: "user@example.com · pro".to_owned(),
            }
        );
        assert_eq!(
            parse_claude_auth_status(r#"{"loggedIn":false}"#),
            CliAuthState::SignedOut
        );
        assert_eq!(parse_claude_auth_status("not json"), CliAuthState::Unknown);
    }

    #[test]
    fn parses_codex_login_status_text() {
        assert_eq!(
            parse_codex_login_status(true, "Logged in using ChatGPT\n"),
            CliAuthState::SignedIn {
                short: "ChatGPT".to_owned(),
                detail: "Logged in using ChatGPT".to_owned(),
            }
        );
        assert_eq!(
            parse_codex_login_status(true, "Logged in using API key"),
            CliAuthState::SignedIn {
                short: "API key".to_owned(),
                detail: "Logged in using API key".to_owned(),
            }
        );
        assert_eq!(
            parse_codex_login_status(false, "Not logged in"),
            CliAuthState::SignedOut
        );
    }

    #[test]
    fn detects_update_methods_from_install_paths() {
        let codex_cfg = ProviderConfig::new(LlmProviderKind::CodexAcp);
        assert_eq!(
            detect_update_method_for_paths(
                LlmProviderKind::CodexAcp,
                &codex_cfg,
                Path::new("/opt/homebrew/bin/codex"),
                Path::new("/opt/homebrew/Caskroom/codex/0.172.0/bin/codex"),
            ),
            Some(CliUpdateMethod::BrewCask { cask: "codex" })
        );
        assert_eq!(
            detect_update_method_for_paths(
                LlmProviderKind::CodexAcp,
                &codex_cfg,
                Path::new("/usr/local/bin/codex"),
                Path::new("/usr/local/lib/node_modules/@openai/codex/bin/codex.js"),
            ),
            Some(CliUpdateMethod::NpmGlobal {
                package: "@openai/codex"
            })
        );

        let claude_cfg = ProviderConfig::new(LlmProviderKind::ClaudeCodeAcp);
        assert_eq!(
            detect_update_method_for_paths(
                LlmProviderKind::ClaudeCodeAcp,
                &claude_cfg,
                Path::new("/Users/u/.local/bin/claude"),
                Path::new("/Users/u/.local/share/claude/versions/2.1.331"),
            ),
            Some(CliUpdateMethod::ClaudeSelfUpdate(PathBuf::from(
                "/Users/u/.local/bin/claude"
            )))
        );

        let agy_cfg = ProviderConfig::new(LlmProviderKind::AntigravityAcp);
        assert_eq!(
            detect_update_method_for_paths(
                LlmProviderKind::AntigravityAcp,
                &agy_cfg,
                Path::new("/opt/homebrew/bin/agy"),
                Path::new("/opt/homebrew/Caskroom/antigravity-cli/1.5.13/agy"),
            ),
            Some(CliUpdateMethod::BrewCask {
                cask: "antigravity-cli"
            })
        );
        assert_eq!(
            detect_update_method_for_paths(
                LlmProviderKind::AntigravityAcp,
                &agy_cfg,
                Path::new("/Users/u/.local/bin/agy"),
                Path::new("/Users/u/.local/bin/agy"),
            ),
            Some(CliUpdateMethod::AntigravitySelfUpdate(PathBuf::from(
                "/Users/u/.local/bin/agy"
            )))
        );
        assert_eq!(
            detect_update_method_for_paths(
                LlmProviderKind::AntigravityAcp,
                &agy_cfg,
                Path::new("/Users/u/.local/share/oxi/acp/antigravity/1.4.0/agy_acp_server.par"),
                Path::new("/Users/u/.local/share/oxi/acp/antigravity/1.4.0/agy_acp_server.par"),
            ),
            None
        );
        assert!(supports_cli_login(LlmProviderKind::AntigravityAcp));
    }

    #[test]
    fn parses_antigravity_login_status() {
        assert_eq!(
            parse_antigravity_login_status(
                true,
                "W1217 12:00:00.000000 1 admin_settings.go:10] [Admin Control] note\nSigned in as dev@example.com\n"
            ),
            CliAuthState::SignedIn {
                short: "Google".to_owned(),
                detail: "Signed in as dev@example.com".to_owned(),
            }
        );
        assert_eq!(
            parse_antigravity_login_status(false, "Not signed in\n"),
            CliAuthState::SignedOut
        );
        assert_eq!(
            parse_antigravity_login_status(false, "Error: unknown subcommand: login\n"),
            CliAuthState::Unknown
        );
        assert_eq!(
            parse_antigravity_login_status(
                false,
                "Error: open /Users/u/.gemini/antigravity-cli/token: operation not permitted\n"
            ),
            CliAuthState::Unknown
        );
    }

    #[test]
    fn extracts_https_urls_from_login_output() {
        assert_eq!(
            extract_https_url("Open https://auth.openai.com/authorize?foo=bar in your browser."),
            Some("https://auth.openai.com/authorize?foo=bar".to_owned())
        );
        assert_eq!(extract_https_url("Waiting for sign-in..."), None);
    }
}
