//! Read the Claude subscription sign-in that Claude Code keeps on this machine, for features
//! that talk to claude.ai services directly (Claude dictation, see [`crate::voice_stream`]).
//!
//! Claude Code stores its OAuth credentials as JSON (`{"claudeAiOauth": {"accessToken": …}}`):
//! in `~/.claude/.credentials.json` (or `$CLAUDE_CONFIG_DIR`) on Linux and Windows, and in the
//! login keychain item `Claude Code-credentials` on macOS. Claude Code writes that item with
//! `/usr/bin/security`, so reading it through the same tool needs no keychain prompt.
//!
//! Both can exist on one Mac: a Claude Code run without keychain access (over SSH) writes the
//! file, which then goes stale while the keychain item keeps being refreshed. The sign-in that
//! expires last wins.
//!
//! oxi never refreshes the token itself: refreshing rotates the refresh token, and writing the
//! new pair back is Claude Code's job. [`fresh_access_token`] has Claude Code do it.

use serde_json::Value;
use std::time::Duration;

const NOT_FOUND: &str =
    "Claude Code's sign-in was not found. Sign in to Claude Code with a Claude subscription first.";
const EXPIRED: &str = "Claude Code's sign-in has expired. Run Claude Code once to refresh it.";

/// The longest [`fresh_access_token`] waits for Claude Code to refresh its sign-in.
pub const REFRESH_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, PartialEq)]
struct SignIn {
    token: String,
    /// `None`: no expiry was stored.
    expires_ms: Option<u64>,
    /// Claude Code can still get a new access token without the user.
    refreshable: bool,
}

impl SignIn {
    fn parse(raw: &str, now_ms: u64) -> Result<Self, String> {
        let v: Value = serde_json::from_str(raw.trim())
            .map_err(|_| "Claude Code's sign-in could not be read".to_string())?;
        let o = &v["claudeAiOauth"];
        let token = o["accessToken"]
            .as_str()
            .filter(|t| !t.is_empty())
            .ok_or("Claude Code is not signed in with a Claude subscription")?;
        let refreshable = o["refreshToken"].as_str().is_some_and(|t| !t.is_empty())
            && o["refreshTokenExpiresAt"]
                .as_f64()
                .is_none_or(|ms| ms as u64 > now_ms);
        Ok(Self {
            token: token.to_string(),
            expires_ms: o["expiresAt"].as_f64().map(|ms| ms as u64),
            refreshable,
        })
    }

    fn is_valid(&self, now_ms: u64) -> bool {
        self.expires_ms.is_none_or(|ms| ms > now_ms)
    }
}

/// Whether Claude Code is signed in here with a Claude subscription. An expired access token
/// counts while Claude Code can refresh it.
pub fn check_signed_in() -> Result<(), String> {
    let now = now_ms();
    let sign_in = current(now)?;
    if sign_in.is_valid(now) || sign_in.refreshable {
        Ok(())
    } else {
        Err(EXPIRED.to_string())
    }
}

/// The access token of Claude Code's Claude subscription sign-in. When it has expired, Claude
/// Code is run once (without a prompt, so it costs nothing) to refresh it.
pub async fn fresh_access_token() -> Result<String, String> {
    let now = now_ms();
    let sign_in = current(now)?;
    if sign_in.is_valid(now) {
        return Ok(sign_in.token);
    }
    if !sign_in.refreshable {
        return Err(EXPIRED.to_string());
    }
    let refresh = crate::router::quota::refresh_claude_code_login();
    match tokio::time::timeout(REFRESH_TIMEOUT, refresh).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::warn!("refreshing Claude Code's sign-in: {e}"),
        Err(_) => log::warn!("refreshing Claude Code's sign-in timed out"),
    }
    let now = now_ms();
    current(now)
        .ok()
        .filter(|s| s.is_valid(now))
        .map(|s| s.token)
        .ok_or_else(|| EXPIRED.to_string())
}

fn current(now_ms: u64) -> Result<SignIn, String> {
    pick(file_credentials(), keychain_credentials, now_ms)
}

/// The file's sign-in while it is valid; otherwise the one of the two that expires last. The
/// keychain is only read when the file is not enough.
fn pick(
    file: Option<String>,
    keychain: impl FnOnce() -> Option<String>,
    now_ms: u64,
) -> Result<SignIn, String> {
    let file = file.map(|raw| SignIn::parse(&raw, now_ms));
    if let Some(Ok(sign_in)) = &file
        && sign_in.is_valid(now_ms)
    {
        return Ok(sign_in.clone());
    }
    let keychain = keychain().map(|raw| SignIn::parse(&raw, now_ms));
    match (file, keychain) {
        (Some(Ok(f)), Some(Ok(k))) => {
            let expiry = |s: &SignIn| s.expires_ms.unwrap_or(u64::MAX);
            Ok(if expiry(&k) >= expiry(&f) { k } else { f })
        }
        (_, Some(Ok(s))) | (Some(Ok(s)), _) => Ok(s),
        (Some(Err(e)), _) | (None, Some(Err(e))) => Err(e),
        (None, None) => Err(NOT_FOUND.to_string()),
    }
}

fn file_credentials() -> Option<String> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))?;
    std::fs::read_to_string(dir.join(".credentials.json"))
        .ok()
        .filter(|raw| !raw.trim().is_empty())
}

#[cfg(target_os = "macos")]
fn keychain_credentials() -> Option<String> {
    let out = std::process::Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            "Claude Code-credentials",
            "-w",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !raw.is_empty()).then_some(raw)
}

#[cfg(not(target_os = "macos"))]
fn keychain_credentials() -> Option<String> {
    None
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds(token: &str, expires: u64) -> String {
        format!(
            r#"{{"claudeAiOauth":{{"accessToken":"{token}","refreshToken":"r","expiresAt":{expires}}}}}"#
        )
    }

    #[test]
    fn a_valid_file_is_used_without_reading_the_keychain() {
        let picked = pick(
            Some(creds("file", 2000)),
            || panic!("the keychain must not be read"),
            1000,
        );
        assert_eq!(picked.unwrap().token, "file");
    }

    #[test]
    fn a_stale_file_does_not_hide_the_keychain_sign_in() {
        let picked = pick(
            Some(creds("file", 500)),
            || Some(creds("keychain", 2000)),
            1000,
        );
        assert_eq!(picked.unwrap().token, "keychain");
        // Both expired: the later one, which Claude Code is still refreshing.
        let picked = pick(
            Some(creds("file", 500)),
            || Some(creds("keychain", 900)),
            1000,
        );
        assert_eq!(picked.unwrap().token, "keychain");
        let garbage = pick(Some("nope".into()), || Some(creds("keychain", 2000)), 1000);
        assert_eq!(garbage.unwrap().token, "keychain");
    }

    #[test]
    fn an_expired_sign_in_is_refreshable_only_with_a_live_refresh_token() {
        let expired = SignIn::parse(&creds("tok", 500), 1000).unwrap();
        assert!(!expired.is_valid(1000) && expired.refreshable);
        let dead = r#"{"claudeAiOauth":{"accessToken":"t","refreshToken":"r","expiresAt":500,"refreshTokenExpiresAt":900}}"#;
        assert!(!SignIn::parse(dead, 1000).unwrap().refreshable);
        let none = r#"{"claudeAiOauth":{"accessToken":"t","expiresAt":500}}"#;
        assert!(!SignIn::parse(none, 1000).unwrap().refreshable);
    }

    #[test]
    fn missing_and_garbage_sign_ins_are_errors() {
        let api_key_only = r#"{"primaryApiKey":"sk"}"#;
        let e = pick(Some(api_key_only.into()), || None, 0).unwrap_err();
        assert!(e.contains("not signed in"), "{e}");
        assert!(pick(Some("nope".into()), || None, 0).is_err());
        assert_eq!(pick(None, || None, 0).unwrap_err(), NOT_FOUND);
    }
}
