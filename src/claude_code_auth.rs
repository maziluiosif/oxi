//! Read the Claude subscription sign-in that Claude Code keeps on this machine, for features
//! that talk to claude.ai services directly (Claude dictation, see [`crate::voice_stream`]).
//!
//! Claude Code stores its OAuth credentials as JSON (`{"claudeAiOauth": {"accessToken": …}}`):
//! in `~/.claude/.credentials.json` (or `$CLAUDE_CONFIG_DIR`) on Linux and Windows, and in the
//! login keychain item `Claude Code-credentials` on macOS. Claude Code writes that item with
//! `/usr/bin/security`, so reading it through the same tool needs no keychain prompt.
//!
//! oxi never refreshes the token itself: refreshing rotates the refresh token, and writing the
//! new pair back is Claude Code's job. An expired token is reported so the user can run Claude
//! Code once, which refreshes it.

use serde_json::Value;

/// The access token of Claude Code's Claude subscription sign-in.
pub fn access_token() -> Result<String, String> {
    let raw = credentials_json()?;
    token_from_credentials(&raw, now_ms())
}

fn token_from_credentials(raw: &str, now_ms: u64) -> Result<String, String> {
    let v: Value = serde_json::from_str(raw.trim())
        .map_err(|_| "Claude Code's sign-in could not be read".to_string())?;
    let o = &v["claudeAiOauth"];
    let token = o["accessToken"]
        .as_str()
        .filter(|t| !t.is_empty())
        .ok_or("Claude Code is not signed in with a Claude subscription")?;
    if let Some(expires_ms) = o["expiresAt"].as_f64()
        && expires_ms as u64 <= now_ms
    {
        return Err(
            "Claude Code's sign-in has expired. Run Claude Code once to refresh it.".to_string(),
        );
    }
    Ok(token.to_string())
}

fn credentials_json() -> Result<String, String> {
    let file = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
        .map(|d| d.join(".credentials.json"));
    if let Some(raw) = file.and_then(|p| std::fs::read_to_string(p).ok())
        && !raw.trim().is_empty()
    {
        return Ok(raw);
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/bin/security")
            .args([
                "find-generic-password",
                "-s",
                "Claude Code-credentials",
                "-w",
            ])
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("Could not read the keychain: {e}"))?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Ok(s);
            }
        }
    }
    Err("Claude Code's sign-in was not found. Sign in to Claude Code with a Claude subscription first.".to_string())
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

    #[test]
    fn reads_a_valid_token() {
        let raw = r#"{"claudeAiOauth":{"accessToken":"tok","expiresAt":2000}}"#;
        assert_eq!(token_from_credentials(raw, 1000).unwrap(), "tok");
    }

    #[test]
    fn rejects_expired_missing_and_garbage() {
        let expired = r#"{"claudeAiOauth":{"accessToken":"tok","expiresAt":1000}}"#;
        assert!(
            token_from_credentials(expired, 1000)
                .unwrap_err()
                .contains("expired")
        );
        let api_key_only = r#"{"primaryApiKey":"sk"}"#;
        assert!(
            token_from_credentials(api_key_only, 0)
                .unwrap_err()
                .contains("not signed in")
        );
        assert!(token_from_credentials("nope", 0).is_err());
    }
}
