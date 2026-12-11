//! Guided local setup helpers for the official Bitwarden MCP server (`@bitwarden/mcp-server`).
//!
//! Bitwarden keeps vault encryption local, so it has no browser OAuth flow. Instead of asking
//! users for `BW_SESSION` or organization API keys, oxi checks whether the Bitwarden CLI (`bw`)
//! is installed and signed in, and can run `bw login` with the master password passed only via a
//! single-process environment variable (never on the command line, never saved to settings).

use std::process::{Command, Stdio};

use serde::Deserialize;

use super::find_program;

/// Current local readiness of the Bitwarden CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BitwardenStatus {
    /// `bw` was not found on the user's PATH.
    MissingCli,
    /// `bw` is installed, but no Bitwarden account is signed in yet.
    SignedOut,
    /// `bw` is signed in (vault may be locked or unlocked; `@bitwarden/mcp-server` unlocks
    /// safely via the OS password dialog when needed).
    Ready { email: String, unlocked: bool },
    /// `bw status` failed with a readable message.
    Error(String),
}

/// Failure from `bw login`, distinguishing a missing 2FA code from other errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginError {
    pub message: String,
    pub needs_two_step: bool,
}

impl LoginError {
    fn plain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            needs_two_step: false,
        }
    }
}

const TWO_STEP_HINTS: &[&str] = &[
    "two-step",
    "two step",
    "2fa",
    "authenticator",
    "verification code",
    "two_factor",
];

#[derive(Debug, Deserialize)]
struct RawStatus {
    #[serde(default)]
    status: String,
    #[serde(default, rename = "userEmail")]
    user_email: Option<String>,
}

/// Parse the JSON output of `bw status`.
pub fn parse_status_json(raw: &str) -> BitwardenStatus {
    // `bw` occasionally prefixes warnings before the JSON object; slice from the first `{`.
    let json_slice = raw.find('{').map(|i| &raw[i..]).unwrap_or(raw).trim();
    let parsed: RawStatus = match serde_json::from_str(json_slice) {
        Ok(v) => v,
        Err(e) => return BitwardenStatus::Error(format!("Could not read Bitwarden status: {e}")),
    };
    match parsed.status.to_ascii_lowercase().as_str() {
        "unauthenticated" => BitwardenStatus::SignedOut,
        status @ ("locked" | "unlocked") => BitwardenStatus::Ready {
            email: parsed.user_email.unwrap_or_default(),
            unlocked: status == "unlocked",
        },
        other => BitwardenStatus::Error(format!("Unexpected Bitwarden status: {other}")),
    }
}

/// Classify a `bw login` stderr/stdout message so the UI can reveal the 2FA code field cleanly.
pub fn classify_login_error(combined: &str) -> LoginError {
    let lower = combined.to_ascii_lowercase();
    if TWO_STEP_HINTS.iter().any(|hint| lower.contains(hint)) {
        return LoginError {
            message:
                "Two-step verification is enabled on this account. Enter your 6-digit code below."
                    .into(),
            needs_two_step: true,
        };
    }
    let first_line = combined
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('?'))
        .unwrap_or("Could not sign in to Bitwarden.");
    LoginError::plain(first_line.chars().take(220).collect::<String>())
}

fn bw_command() -> Option<Command> {
    let bin = find_program("bw")?;
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null());
    if let Some(path) = crate::shell_env::vars().get("PATH") {
        cmd.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Some(cmd)
}

/// Inspect whether Bitwarden CLI is installed and signed in on this computer.
pub fn check_status() -> BitwardenStatus {
    let Some(mut cmd) = bw_command() else {
        return BitwardenStatus::MissingCli;
    };
    let output = match cmd.arg("status").output() {
        Ok(o) => o,
        Err(e) => return BitwardenStatus::Error(format!("Could not run `bw status`: {e}")),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    if output.status.success() && stdout.contains('{') {
        return parse_status_json(&stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = if !stderr.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    BitwardenStatus::Error(if detail.is_empty() {
        "Bitwarden CLI did not answer.".into()
    } else {
        detail.chars().take(200).collect()
    })
}

/// Sign the local Bitwarden CLI into `email` using `password` via a child-only env var.
/// `two_step_method`: `0` = Authenticator app, `1` = Email, `3` = YubiKey.
pub fn login(
    email: &str,
    password: &str,
    two_step_method: Option<u8>,
    two_step_code: &str,
) -> Result<BitwardenStatus, LoginError> {
    let email = email.trim();
    if email.is_empty() || password.is_empty() {
        return Err(LoginError::plain(
            "Enter your Bitwarden email and master password.",
        ));
    }
    let Some(mut cmd) = bw_command() else {
        return Err(LoginError::plain(
            "Bitwarden CLI (`bw`) was not found on this computer.",
        ));
    };
    cmd.args(["login", email, "--passwordenv", "OXI_BW_PASSWORD", "--raw"]);
    let code = two_step_code.trim();
    if !code.is_empty() {
        let method = two_step_method.unwrap_or(0).to_string();
        cmd.args(["--method", &method, "--code", code]);
    }
    cmd.env("OXI_BW_PASSWORD", password);
    let output = cmd
        .output()
        .map_err(|e| LoginError::plain(format!("Could not run `bw login`: {e}")))?;
    if output.status.success() {
        return Ok(check_status());
    }
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    Err(classify_login_error(&combined))
}

/// Human-friendly install hint for the current platform when `bw` is missing.
pub fn install_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "Install Bitwarden CLI with `brew install bitwarden-cli` or `npm install -g @bitwarden/cli`."
    } else if cfg!(windows) {
        "Install Bitwarden CLI with `winget install Bitwarden.CLI` or `npm install -g @bitwarden/cli`."
    } else {
        "Install Bitwarden CLI with `npm install -g @bitwarden/cli` or from bitwarden.com/help/cli."
    }
}
