//! Backend protocol selection and command-line parsing for external coding agents.
//!
//! Claude Code (`claude`) and Codex (`codex app-server`) speak their official structured
//! protocols directly over stdio; all other external agents (Antigravity, Cursor, Copilot,
//! OpenCode, Muse, or any custom ACP adapter including an explicit `npx … claude-agent-acp`
//! or `codex-acp` override) use the Agent Client Protocol (ACP).

use std::path::{Path, PathBuf};

/// Transport protocol spoken with the external agent subprocess.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BackendKind {
    /// Generic Agent Client Protocol (JSON-RPC 2.0 `initialize`/`session/*`).
    Acp,
    /// OpenAI Codex CLI official app-server (`codex app-server --stdio`).
    CodexNative,
    /// Anthropic Claude Code CLI official `stream-json` + `control_request` protocol.
    ClaudeNative,
}

impl BackendKind {
    /// Classify a configured launch command into its wire protocol.
    pub(super) fn detect(command_line: &str) -> Self {
        let words = split_shell_words(command_line);
        let Some(first) = words.first() else {
            return Self::Acp;
        };
        let args = &words[1..];
        let stem = binary_stem(first);
        if stem == "claude"
            && !args
                .iter()
                .any(|a| a.eq_ignore_ascii_case("acp") || a == "--acp")
        {
            return Self::ClaudeNative;
        }
        if stem == "codex"
            && (args.is_empty() || args.iter().any(|a| a == "app-server"))
            && !args
                .iter()
                .any(|a| a.eq_ignore_ascii_case("acp") || a == "--acp")
        {
            return Self::CodexNative;
        }
        Self::Acp
    }
}

/// Lowercased executable stem (without directory or `.exe`/`.cmd`/`.bat` extension).
pub(super) fn binary_stem(program: &str) -> String {
    let file_name = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(stripped) = file_name.strip_suffix(ext) {
            return stripped.to_owned();
        }
    }
    file_name
}

/// Minimal POSIX/Windows-friendly shell-word splitter preserving single/double quotes and
/// backslash escapes outside single quotes.
pub(super) fn split_shell_words(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut token_started = false;

    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            current.push(ch);
            escaped = false;
            token_started = true;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            token_started = true;
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' if matches!(chars.peek(), Some('"' | '\\')) => escaped = true,
                _ => current.push(ch),
            }
            token_started = true;
            continue;
        }
        match ch {
            '\'' => {
                in_single = true;
                token_started = true;
            }
            '"' => {
                in_double = true;
                token_started = true;
            }
            '\\' if !cfg!(windows) => {
                escaped = true;
                token_started = true;
            }
            c if c.is_whitespace() => {
                if token_started {
                    out.push(std::mem::take(&mut current));
                    token_started = false;
                }
            }
            c => {
                current.push(c);
                token_started = true;
            }
        }
    }
    if token_started {
        out.push(current);
    }
    out
}

/// Resolve a native CLI executable on the login-shell `PATH` plus common install directories.
pub(super) async fn resolve_cli_binary(
    program: &str,
    extra_home_dirs: &[&str],
    fallback: Option<PathBuf>,
) -> Option<PathBuf> {
    let program = program.trim();
    if program.is_empty() {
        return None;
    }
    if program.contains('/') || program.contains('\\') {
        let p = PathBuf::from(program);
        return p.is_file().then_some(p);
    }
    let path_env = super::install::shell_path()
        .await
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let exts = candidate_exts(program);
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path_env).collect();
    if let Some(home) = dirs::home_dir() {
        for rel in extra_home_dirs {
            dirs.push(home.join(rel));
        }
    }
    #[cfg(unix)]
    for sys in ["/opt/homebrew/bin", "/usr/local/bin"] {
        dirs.push(PathBuf::from(sys));
    }
    for dir in dirs {
        for ext in exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if is_runnable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    fallback.filter(|p| is_runnable_file(p))
}

/// Extensions to try for a bare program name. On Windows the extensionless file is only a
/// candidate when the name already carries an extension: npm installs an extensionless POSIX
/// shell shim next to `codex.cmd`, and spawning it fails with "not a valid Win32 application".
fn candidate_exts(program: &str) -> &'static [&'static str] {
    if !cfg!(windows) {
        return &[""];
    }
    let has_ext = Path::new(program)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            ["exe", "cmd", "bat", "com"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        });
    if has_ext {
        &[""]
    } else {
        &[".exe", ".cmd", ".bat", ".com"]
    }
}

fn is_runnable_file(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Programs that run a real coding agent on the developer's own sign-in, or fetch one (`npx`).
/// Tests talk to fake agents: Python scripts run by `crate::agent::test_python_executable`.
#[cfg(test)]
const REAL_AGENT_PROGRAMS: &[&str] = &[
    "claude",
    "claude-agent-acp",
    "claude-code-acp",
    "codex",
    "codex-acp",
    "agent",
    "cursor-agent",
    "agy",
    "antigravity",
    "agy_acp_server",
    "agy_acp_server.par",
    "copilot",
    "opencode",
    "gemini",
    "npx",
    "npm",
    "pnpm",
    "bunx",
    "yarn",
];

#[cfg(test)]
static REAL_AGENTS_ALLOWED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Let this test process launch real agents. Only for `#[ignore]`d live tests, which are run
/// on purpose and spend real prompts.
#[cfg(test)]
pub(super) fn allow_real_agents() {
    REAL_AGENTS_ALLOWED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Under `cfg(test)`, refuse to launch a real agent. A test that forgot its fake agent, or whose
/// settings were reloaded under it, falls back to the default command, which would otherwise
/// start the developer's Claude Code (or Codex…) and send it the test's prompts. A fake CLI
/// written into the temp folder (a `claude` script, so the native backend is picked) is fine.
pub(super) fn refuse_real_agent_in_tests(command_line: &str) -> Result<(), String> {
    let words = split_shell_words(command_line);
    refuse_real_program_in_tests(words.first().map(String::as_str).unwrap_or_default())
}

/// [`refuse_real_agent_in_tests`] for a program alone (a name or a resolved path), as the
/// one-shot helper CLIs run it.
pub(super) fn refuse_real_program_in_tests(program: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        if REAL_AGENTS_ALLOWED.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        let stem = binary_stem(program);
        let temp = std::env::temp_dir();
        let in_temp = |path: &Path| {
            path.starts_with(&temp) || temp.canonicalize().is_ok_and(|t| path.starts_with(t))
        };
        let fixture = Path::new(program).is_absolute()
            && Path::new(program)
                .canonicalize()
                .is_ok_and(|path| in_temp(&path));
        if !fixture && REAL_AGENT_PROGRAMS.contains(&stem.as_str()) {
            return Err(format!(
                "Tests must not launch a real agent (`{}`): give the test a fake agent, \
                 or call `allow_real_agents()` in an #[ignore]d live test",
                program.trim()
            ));
        }
    }
    let _ = program;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_cannot_launch_real_agents() {
        for command in [
            crate::settings::ProviderConfig::DEFAULT_ACP_COMMAND,
            crate::settings::ProviderConfig::LEGACY_CLAUDE_ACP_COMMAND,
            crate::settings::ProviderConfig::DEFAULT_CODEX_ACP_COMMAND,
            crate::settings::ProviderConfig::LEGACY_CODEX_ACP_COMMAND,
            crate::settings::ProviderConfig::DEFAULT_CURSOR_ACP_COMMAND,
            crate::settings::ProviderConfig::DEFAULT_MUSE_ACP_COMMAND,
            crate::settings::ProviderConfig::DEFAULT_COPILOT_ACP_COMMAND,
            crate::settings::ProviderConfig::DEFAULT_OPENCODE_ACP_COMMAND,
            crate::settings::ProviderConfig::DEFAULT_ANTIGRAVITY_ACP_COMMAND,
            "/Users/u/.local/bin/claude --chrome",
            r#""C:\Program Files\Claude\claude.exe""#,
        ] {
            assert!(refuse_real_agent_in_tests(command).is_err(), "{command}");
        }
        let fake = format!(
            "{} agent.py",
            crate::agent::test_python_executable().display()
        );
        assert!(refuse_real_agent_in_tests(&fake).is_ok());
        // A fake `claude` CLI in the temp folder stands in for the real one.
        let dir = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-fake-cli", "d");
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("claude");
        std::fs::write(&fake_cli, "").unwrap();
        let line = format!("\"{}\" --verbose", fake_cli.display());
        assert!(refuse_real_agent_in_tests(&line).is_ok(), "{line}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_native_and_acp_backends() {
        assert_eq!(BackendKind::detect("claude"), BackendKind::ClaudeNative);
        assert_eq!(
            BackendKind::detect("/Users/u/.local/bin/claude --chrome"),
            BackendKind::ClaudeNative
        );
        assert_eq!(
            BackendKind::detect(r#""C:\Program Files\Claude\claude.exe""#),
            BackendKind::ClaudeNative
        );
        assert_eq!(
            BackendKind::detect("codex app-server"),
            BackendKind::CodexNative
        );
        assert_eq!(
            BackendKind::detect("/opt/homebrew/bin/codex app-server -c model_verbosity=low"),
            BackendKind::CodexNative
        );
        assert_eq!(BackendKind::detect("codex"), BackendKind::CodexNative);

        // Explicit ACP commands stay on ACP.
        assert_eq!(
            BackendKind::detect("npx -y @agentclientprotocol/claude-agent-acp"),
            BackendKind::Acp
        );
        assert_eq!(
            BackendKind::detect("npx -y @agentclientprotocol/codex-acp"),
            BackendKind::Acp
        );
        assert_eq!(BackendKind::detect("codex-acp"), BackendKind::Acp);
        assert_eq!(BackendKind::detect("claude-agent-acp"), BackendKind::Acp);
        assert_eq!(BackendKind::detect("agy acp"), BackendKind::Acp);
        assert_eq!(BackendKind::detect("agent acp"), BackendKind::Acp);
        assert_eq!(BackendKind::detect("codex acp"), BackendKind::Acp);
    }

    #[test]
    fn splits_quoted_and_unquoted_shell_words() {
        assert_eq!(
            split_shell_words(r#""/path with spaces/claude" --flag 'a b'"#),
            vec!["/path with spaces/claude", "--flag", "a b"]
        );
        assert_eq!(
            split_shell_words("  codex   app-server "),
            vec!["codex", "app-server"]
        );
    }
}
