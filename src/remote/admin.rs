//! Administering a remote oxi server from the desktop app over plain SSH: what the headless
//! protocol cannot do for itself.
//!
//! - Updating a server too old to answer `server.update` (it fails the `client.features`
//!   handshake, so the app has no protocol connection to it at all), and restarting it after.
//! - Installing or removing the login service (`oxi server install|uninstall`), which
//!   replaces the very daemon the app is talking to.
//! - Signing coding-agent CLIs in on the server: their sign-ins are interactive, so they run
//!   in a terminal (`ssh -t`) where the user sees the sign-in link and pastes a code back.
//!
//! Scripts are built for the server's OS (`server.info`'s `os`; older servers are assumed to
//! be Unix, as the SSH command they run is `sh`). Nothing here runs on this machine except
//! `ssh` itself.

use std::process::{Command, Stdio};
use std::time::Duration;

use crate::settings::LlmProviderKind;

/// Where the desktop app looks for oxi on a server, in order (see
/// [`super::client::default_remote_command`]).
pub const REMOTE_OXI_CANDIDATES: [&str; 6] = [
    "$HOME/.local/bin/oxi-server",
    "$HOME/.local/bin/oxi",
    "/Applications/oxi.app/Contents/MacOS/oxi",
    "/opt/homebrew/bin/oxi",
    "/usr/local/bin/oxi",
    "/usr/bin/oxi",
];

const INSTALL_SH_URL: &str = "https://maziluiosif.github.io/oxi/install.sh";
const INSTALL_PS1_URL: &str = "https://maziluiosif.github.io/oxi/install.ps1";
/// Plain SSH jobs (an update downloads a release) get this long before they count as stuck.
pub const SSH_JOB_TIMEOUT: Duration = Duration::from_secs(600);

/// The server's platform, from `server.info`'s `os` (Rust's `std::env::consts::OS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteOs {
    Mac,
    Linux,
    Windows,
}

impl RemoteOs {
    /// Unknown and missing count as Linux: the app's SSH command already assumes `sh`.
    pub fn from_info(os: Option<&str>) -> Self {
        match os.unwrap_or_default() {
            "macos" => Self::Mac,
            "windows" => Self::Windows,
            _ => Self::Linux,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mac => "macOS",
            Self::Linux => "Linux",
            Self::Windows => "Windows",
        }
    }
}

/// What a plain-SSH server job does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerJob {
    /// Install the newest release, then restart the server into it.
    UpdateAndRestart,
    Restart,
    InstallService,
    UninstallService,
}

impl ServerJob {
    pub fn label(self) -> &'static str {
        match self {
            Self::UpdateAndRestart => "Update",
            Self::Restart => "Restart",
            Self::InstallService => "Install service",
            Self::UninstallService => "Remove service",
        }
    }
}

/// Quote `s` for a POSIX shell.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Sets `$o` to the server's oxi (empty when none is installed).
fn locate_oxi_sh() -> String {
    let candidates = REMOTE_OXI_CANDIDATES
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "o=''; for c in {candidates}; do if [ -x \"$c\" ]; then o=\"$c\"; break; fi; done; \
         if [ -z \"$o\" ]; then o=\"$(command -v oxi 2>/dev/null || true)\"; fi"
    )
}

/// Sets `$o` to oxi.exe on a Windows server: on `PATH`, else where install.ps1 puts it.
const LOCATE_OXI_PS: &str = "$o = (Get-Command oxi -ErrorAction SilentlyContinue).Source; \
     if (-not $o) { $o = Join-Path $env:LOCALAPPDATA 'Programs\\oxi\\oxi.exe' }";

/// The command line `ssh` runs on the server for `job`.
pub fn server_job_script(job: ServerJob, os: RemoteOs) -> String {
    match os {
        RemoteOs::Windows => {
            let body = match job {
                ServerJob::UpdateAndRestart => {
                    format!("irm {INSTALL_PS1_URL} | iex; {LOCATE_OXI_PS}; & $o server restart")
                }
                ServerJob::Restart => format!("{LOCATE_OXI_PS}; & $o server restart"),
                ServerJob::InstallService => format!("{LOCATE_OXI_PS}; & $o server install"),
                ServerJob::UninstallService => {
                    format!("{LOCATE_OXI_PS}; & $o server uninstall")
                }
            };
            format!(
                "powershell -NoProfile -ExecutionPolicy Bypass -Command {}",
                ps_command_arg(&body)
            )
        }
        RemoteOs::Mac | RemoteOs::Linux => {
            let locate = locate_oxi_sh();
            let missing = "echo 'oxi is not installed on this host' >&2; exit 127";
            let body = match job {
                // `oxi update` reinstalls where the running copy lives (an app bundle in a
                // custom folder, `~/.local/bin`); with no oxi at all, the script's defaults.
                // A server older than `oxi server restart` is stopped instead, and the next
                // connection starts the new build.
                ServerJob::UpdateAndRestart => format!(
                    "{locate}; if [ -n \"$o\" ]; then \"$o\" update || exit $?; \
                     else curl -fsSL {INSTALL_SH_URL} | sh || exit $?; fi; {locate}; \
                     if [ -z \"$o\" ]; then {missing}; fi; \
                     \"$o\" server restart 2>&1 || \"$o\" headless --stop 2>&1 || true"
                ),
                ServerJob::Restart => format!(
                    "{locate}; if [ -z \"$o\" ]; then {missing}; fi; \
                     \"$o\" server restart 2>&1 || \"$o\" headless --stop 2>&1"
                ),
                ServerJob::InstallService => format!(
                    "{locate}; if [ -z \"$o\" ]; then {missing}; fi; \"$o\" server install 2>&1"
                ),
                ServerJob::UninstallService => format!(
                    "{locate}; if [ -z \"$o\" ]; then {missing}; fi; \"$o\" server uninstall 2>&1"
                ),
            };
            format!("sh -c {}", sh_quote(&body))
        }
    }
}

/// A PowerShell `-Command` argument as one token for cmd.exe or PowerShell, the shells
/// Windows' OpenSSH server starts.
fn ps_command_arg(body: &str) -> String {
    format!("\"{}\"", body.replace('"', "\\\""))
}

/// The terminal command that signs `kind` in on the server, or `None` when the agent has no
/// sign-in command of its own. `binary` is the CLI's path on the server when a probe found it
/// (a non-interactive SSH shell may not have the folder on `PATH`); on Windows the name is
/// used, as PowerShell runs a quoted path only behind `&`.
pub fn cli_login_command(
    kind: LlmProviderKind,
    binary: Option<&str>,
    os: RemoteOs,
) -> Option<String> {
    let bin = |name: &str| {
        binary
            .filter(|b| !b.trim().is_empty() && os != RemoteOs::Windows)
            .map(sh_quote)
            .unwrap_or_else(|| name.to_string())
    };
    let name = crate::agent::acp::cli_manage::expected_binary(kind);
    Some(match kind {
        // Prints a sign-in link and waits for the code shown after signing in.
        LlmProviderKind::ClaudeCodeAcp => format!("{} auth login", bin(name)),
        // Device code flow: works without a browser on the server.
        LlmProviderKind::CodexAcp => format!("{} login --device-auth", bin(name)),
        LlmProviderKind::OpenCodeAcp => format!("{} auth login", bin(name)),
        LlmProviderKind::CursorAcp => format!("{} login", bin(name)),
        LlmProviderKind::MuseCodeAcp => format!("{} login", bin(name)),
        // Sign-in happens inside their interactive session (`/login` for Copilot).
        LlmProviderKind::CopilotAcp | LlmProviderKind::AntigravityAcp => bin(name),
        _ => return None,
    })
}

/// What the user does in the terminal after [`cli_login_command`] starts.
pub fn cli_login_hint(kind: LlmProviderKind) -> &'static str {
    match kind {
        LlmProviderKind::ClaudeCodeAcp => {
            "Open the link, sign in, then paste the code here and press Enter."
        }
        LlmProviderKind::CodexAcp => {
            "Open the link, sign in, and enter the one-time code shown here."
        }
        LlmProviderKind::CopilotAcp => {
            "Type /login and press Enter, follow the link, then type /exit when signed in."
        }
        LlmProviderKind::AntigravityAcp => {
            "Follow the sign-in prompts, then quit the CLI when it says you are signed in."
        }
        _ => "Open the link shown here and finish signing in; paste a code back if asked.",
    }
}

/// The command that installs `kind`'s CLI on a server running `os`.
pub fn cli_install_command(kind: LlmProviderKind, os: RemoteOs) -> Option<String> {
    if kind == LlmProviderKind::CursorAcp && os != RemoteOs::Windows {
        return Some("curl https://cursor.com/install -fsS | bash".into());
    }
    if os == RemoteOs::Windows && kind == LlmProviderKind::ClaudeCodeAcp {
        return Some("irm https://claude.ai/install.ps1 | iex".into());
    }
    crate::agent::acp::cli_manage::install_command_for(kind, os == RemoteOs::Mac)
        .map(str::to_string)
}

/// The command line `ssh -t` runs for an interactive job: in a login shell, so the user's
/// `PATH` (Homebrew, npm globals, `~/.local/bin`) is the one their own terminal has.
pub fn interactive_remote_command(command: &str, os: RemoteOs) -> String {
    match os {
        RemoteOs::Windows => format!(
            "powershell -NoProfile -ExecutionPolicy Bypass -Command {}",
            ps_command_arg(command)
        ),
        RemoteOs::Mac | RemoteOs::Linux => {
            format!("exec \"${{SHELL:-/bin/sh}}\" -lc {}", sh_quote(command))
        }
    }
}

/// `ssh` arguments for an interactive job in a terminal on this machine.
pub fn interactive_ssh_args(host: &str, command: &str, os: RemoteOs) -> Vec<String> {
    vec![
        "-t".into(),
        "-o".into(),
        "ServerAliveInterval=15".into(),
        "--".into(),
        host.into(),
        interactive_remote_command(command, os),
    ]
}

/// `https://` links in terminal output, in order and without repeats, with trailing
/// punctuation and line-wrap artifacts trimmed: the sign-in link a CLI prints.
pub fn extract_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text
        .split(|c: char| c.is_whitespace() || c.is_control() || c == '"' || c == '<' || c == '>')
    {
        let Some(start) = word.find("https://") else {
            continue;
        };
        let link = word[start..].trim_end_matches(['.', ',', ')', ']', ';', '\'', '`']);
        if link.len() > "https://".len() && !out.iter().any(|l| l == link) {
            out.push(link.to_string());
        }
    }
    out
}

/// Run `script` on `host` over plain SSH (no terminal, no password prompt) and return its
/// output; an error carries the output's tail.
pub fn run_ssh_job(host: &str, script: &str) -> Result<String, String> {
    let mut command = Command::new("ssh");
    command
        .args([
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=15",
            "-o",
            "ServerAliveInterval=15",
            "--",
            host,
            script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::shell_env::apply(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not run ssh: {e}"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>, tx: std::sync::mpsc::Sender<_>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let _ = std::io::Read::read_to_string(&mut pipe, &mut text);
            }
            let _ = tx.send(text);
        })
    };
    read(
        stdout.map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        tx.clone(),
    );
    read(
        stderr.map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        tx,
    );
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > SSH_JOB_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{host} did not finish within {} minutes",
                    SSH_JOB_TIMEOUT.as_secs() / 60
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(format!("ssh: {e}")),
        }
    };
    let output: String = rx
        .iter()
        .take(2)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    let tail = crate::update::tail_lines(&output, 12);
    if status.success() {
        Ok(tail)
    } else if tail.is_empty() {
        Err(format!("ssh exited with {status}"))
    } else {
        Err(tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_comes_from_server_info() {
        assert_eq!(RemoteOs::from_info(Some("macos")), RemoteOs::Mac);
        assert_eq!(RemoteOs::from_info(Some("windows")), RemoteOs::Windows);
        assert_eq!(RemoteOs::from_info(Some("linux")), RemoteOs::Linux);
        assert_eq!(RemoteOs::from_info(Some("freebsd")), RemoteOs::Linux);
        assert_eq!(RemoteOs::from_info(None), RemoteOs::Linux);
    }

    #[test]
    fn shell_quoting_survives_single_quotes() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn unix_update_runs_oxi_update_then_restarts_the_server() {
        let script = server_job_script(ServerJob::UpdateAndRestart, RemoteOs::Linux);
        assert!(script.starts_with("sh -c '"), "{script}");
        assert!(script.contains("\"$o\" update"), "{script}");
        // Falls back to the install script when no oxi is found.
        assert!(script.contains(&format!("curl -fsSL {INSTALL_SH_URL} | sh")));
        // Restarts with the new build, or stops an older daemon for the next bridge.
        assert!(script.contains("\"$o\" server restart"));
        assert!(script.contains("\"$o\" headless --stop"));
        for candidate in REMOTE_OXI_CANDIDATES {
            assert!(script.contains(candidate), "{candidate} missing");
        }
        // The body is one single-quoted argument: no stray quote ends it early.
        let body = script.strip_prefix("sh -c ").unwrap();
        assert!(body.starts_with('\'') && body.ends_with('\''));
        let inner = &body[1..body.len() - 1];
        assert!(!inner.replace(r"'\''", "").contains('\''), "{body}");
        assert_eq!(
            server_job_script(ServerJob::UpdateAndRestart, RemoteOs::Mac),
            script
        );
    }

    #[test]
    fn unix_service_jobs_call_oxi_server() {
        let install = server_job_script(ServerJob::InstallService, RemoteOs::Mac);
        assert!(install.contains("\"$o\" server install"));
        let uninstall = server_job_script(ServerJob::UninstallService, RemoteOs::Linux);
        assert!(uninstall.contains("\"$o\" server uninstall"));
        let restart = server_job_script(ServerJob::Restart, RemoteOs::Linux);
        assert!(restart.contains("\"$o\" server restart"));
        assert!(restart.contains("exit 127"), "reports a missing oxi");
    }

    #[test]
    fn windows_jobs_run_in_powershell() {
        let update = server_job_script(ServerJob::UpdateAndRestart, RemoteOs::Windows);
        assert!(update.starts_with("powershell -NoProfile -ExecutionPolicy Bypass -Command \""));
        assert!(update.contains(&format!("irm {INSTALL_PS1_URL} | iex")));
        assert!(update.contains("& $o server restart"));
        assert!(update.contains("Programs\\oxi\\oxi.exe"));
        let install = server_job_script(ServerJob::InstallService, RemoteOs::Windows);
        assert!(install.contains("& $o server install"));
        assert!(!install.contains("sh -c"));
    }

    #[test]
    fn cli_logins_use_headless_flows() {
        use LlmProviderKind::*;
        assert_eq!(
            cli_login_command(ClaudeCodeAcp, None, RemoteOs::Linux).as_deref(),
            Some("claude auth login")
        );
        assert_eq!(
            cli_login_command(CodexAcp, None, RemoteOs::Linux).as_deref(),
            Some("codex login --device-auth")
        );
        assert_eq!(
            cli_login_command(OpenCodeAcp, None, RemoteOs::Linux).as_deref(),
            Some("opencode auth login")
        );
        assert_eq!(
            cli_login_command(CursorAcp, None, RemoteOs::Linux).as_deref(),
            Some("agent login")
        );
        assert_eq!(
            cli_login_command(MuseCodeAcp, None, RemoteOs::Linux).as_deref(),
            Some("muse login")
        );
        assert_eq!(
            cli_login_command(CopilotAcp, None, RemoteOs::Linux).as_deref(),
            Some("copilot")
        );
        assert_eq!(
            cli_login_command(AntigravityAcp, None, RemoteOs::Linux).as_deref(),
            Some("agy")
        );
        assert_eq!(cli_login_command(OpenAi, None, RemoteOs::Linux), None);
        // PowerShell can't run a quoted path without `&`: Windows uses the name on PATH.
        assert_eq!(
            cli_login_command(ClaudeCodeAcp, Some("C:\\x\\claude.exe"), RemoteOs::Windows)
                .as_deref(),
            Some("claude auth login")
        );
        // A probed path is used as is, quoted.
        assert_eq!(
            cli_login_command(
                ClaudeCodeAcp,
                Some("/home/me/.local/bin/claude"),
                RemoteOs::Linux
            )
            .as_deref(),
            Some("'/home/me/.local/bin/claude' auth login")
        );
        assert_eq!(
            cli_login_command(CodexAcp, Some("  "), RemoteOs::Linux).as_deref(),
            Some("codex login --device-auth")
        );
        assert!(cli_login_hint(CopilotAcp).contains("/login"));
    }

    #[test]
    fn cli_installs_follow_the_server_os() {
        use LlmProviderKind::*;
        assert_eq!(
            cli_install_command(CodexAcp, RemoteOs::Mac).as_deref(),
            Some("brew install --cask codex")
        );
        assert_eq!(
            cli_install_command(CodexAcp, RemoteOs::Linux).as_deref(),
            Some("npm i -g @openai/codex")
        );
        assert_eq!(cli_install_command(AntigravityAcp, RemoteOs::Linux), None);
        assert_eq!(
            cli_install_command(CursorAcp, RemoteOs::Linux).as_deref(),
            Some("curl https://cursor.com/install -fsS | bash")
        );
        assert_eq!(
            cli_install_command(ClaudeCodeAcp, RemoteOs::Windows).as_deref(),
            Some("irm https://claude.ai/install.ps1 | iex")
        );
        assert_eq!(cli_install_command(MuseCodeAcp, RemoteOs::Mac), None);
    }

    #[test]
    fn interactive_commands_run_in_a_login_shell() {
        let args = interactive_ssh_args("mini", "claude auth login", RemoteOs::Mac);
        assert_eq!(
            &args[..5],
            ["-t", "-o", "ServerAliveInterval=15", "--", "mini"]
        );
        assert_eq!(
            args[5],
            "exec \"${SHELL:-/bin/sh}\" -lc 'claude auth login'"
        );
        assert_eq!(
            interactive_remote_command(
                "irm https://claude.ai/install.ps1 | iex",
                RemoteOs::Windows
            ),
            "powershell -NoProfile -ExecutionPolicy Bypass -Command \"irm https://claude.ai/install.ps1 | iex\""
        );
        assert_eq!(
            interactive_remote_command("'/x y/claude' auth login", RemoteOs::Linux),
            r#"exec "${SHELL:-/bin/sh}" -lc ''\''/x y/claude'\'' auth login'"#
        );
    }

    #[test]
    fn sign_in_links_are_found_in_terminal_output() {
        let text = "Browser didn't open? Use the url below to sign in:\n\n\
                    https://claude.ai/oauth/authorize?code=true&client_id=abc.\n\
                    Visit https://github.com/login/device and enter ABCD-1234,\n\
                    again https://github.com/login/device";
        assert_eq!(
            extract_links(text),
            vec![
                "https://claude.ai/oauth/authorize?code=true&client_id=abc",
                "https://github.com/login/device",
            ]
        );
        assert!(extract_links("no links, just http://insecure.example").is_empty());
        // Raw terminal output: colour codes and OSC 8 hyperlinks around the link.
        let raw = "\x1b[1mOpen\x1b[0m \x1b]8;;https://auth.openai.com/codex/device\x1b\\here\x1b]8;;\x1b\\";
        assert_eq!(
            extract_links(raw),
            vec!["https://auth.openai.com/codex/device"]
        );
    }
}
