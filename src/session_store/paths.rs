use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::Session;

pub fn configured_session_dir(root_path: &Path, agent_dir: &Path) -> Option<PathBuf> {
    let project = read_session_dir_setting(&root_path.join(".pi/settings.json"));
    let global = read_session_dir_setting(&agent_dir.join("settings.json"));
    project
        .or(global)
        .map(|value| resolve_session_dir(root_path, &value))
}

/// Keep `sessions/--<dir>--` short enough that session files (`.oxi-session-<pid>-<rand>.tmp`,
/// `.jsonl.bak-...`) stay comfortably under Windows's 260-char `MAX_PATH` limit even for
/// nested work trees under long user profiles.
const MAX_SESSION_DIR_LEN: usize = 180;

pub fn default_session_dir(root_path: &Path, agent_dir: &Path) -> PathBuf {
    let sessions_root = agent_dir.join("sessions");
    let safe_path = sanitized_workspace_key(root_path);
    let full = sessions_root.join(format!("--{safe_path}--"));
    if full.as_os_str().len() <= MAX_SESSION_DIR_LEN {
        return full;
    }
    sessions_root.join(bounded_session_dir_name(&sessions_root, &safe_path))
}

/// Unshortened legacy session directory name, used only as a read fallback for workspaces whose
/// paths exceeded [`MAX_SESSION_DIR_LEN`] on Unix before shortening was introduced.
pub fn legacy_unshortened_session_dir(root_path: &Path, agent_dir: &Path) -> PathBuf {
    let safe_path = sanitized_workspace_key(root_path);
    agent_dir.join("sessions").join(format!("--{safe_path}--"))
}

fn sanitized_workspace_key(root_path: &Path) -> String {
    let cwd = root_path.to_string_lossy();
    let trimmed = cwd.trim_start_matches(['/', '\\']);
    sanitize_path_component(trimmed)
}

fn bounded_session_dir_name(sessions_root: &Path, safe_path: &str) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(safe_path.as_bytes());
    let hash: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    // Reserve space for `sessions_root` + path separator.
    let budget = MAX_SESSION_DIR_LEN.saturating_sub(sessions_root.as_os_str().len() + 1);
    // `--{tail}-{hash}--` uses `tail.len() + 21` bytes (`--` + `-` + 16 hex + `--`).
    let tail_budget = budget.saturating_sub(21);
    if tail_budget > 0 {
        let mut start = safe_path.len().saturating_sub(tail_budget);
        while start < safe_path.len() && !safe_path.is_char_boundary(start) {
            start += 1;
        }
        let tail = safe_path[start..].trim_matches('-');
        if !tail.is_empty() {
            return format!("--{tail}-{hash}--");
        }
    }
    format!("--{hash}--")
}

fn sanitize_path_component(raw: &str) -> String {
    let safe: String = raw
        .chars()
        .map(|ch| {
            if is_invalid_path_component_char(ch) {
                '-'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = safe.trim_matches([' ', '.']);
    if trimmed.is_empty() {
        "workspace".to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_invalid_path_component_char(ch: char) -> bool {
    // Windows rejects these characters in path components; replacing them is safe on Unix too.
    matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control()
}

pub fn session_file_path(root_path: &str, session: &Session) -> Result<PathBuf, String> {
    if let Some(existing) = session.session_file.as_deref() {
        return Ok(PathBuf::from(existing));
    }
    let dir = configured_session_dir(Path::new(root_path), &agent_dir())
        .unwrap_or_else(|| default_session_dir(Path::new(root_path), &agent_dir()));
    Ok(dir.join(format!("{}.jsonl", generate_session_id())))
}

pub fn generate_session_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("session-{nanos}")
}

pub fn agent_dir() -> PathBuf {
    if let Ok(value) = std::env::var("PI_CODING_AGENT_DIR") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return expand_tilde(trimmed);
        }
    }

    crate::app_dirs::home_config_dir()
}

fn read_session_dir_setting(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let value = serde_json::from_str::<Value>(&content).ok()?;
    value
        .get("sessionDir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn resolve_session_dir(root_path: &Path, raw: &str) -> PathBuf {
    let expanded = expand_tilde(raw);
    if expanded.is_absolute() {
        expanded
    } else {
        root_path.join(expanded)
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return crate::app_dirs::home_dir().unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = crate::app_dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_else(|_| Duration::from_secs(0))
            .as_nanos();
        let path = std::env::temp_dir().join(format!("oxi-paths-{name}-{nanos}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn generate_session_id_unique() {
        let a = generate_session_id();
        std::thread::sleep(Duration::from_millis(1));
        let b = generate_session_id();
        assert_ne!(a, b);
        assert!(a.starts_with("session-"));
    }

    #[test]
    fn default_session_dir_under_agent_dir() {
        let root = Path::new("/tmp/my-project");
        let agent = Path::new("/home/user/.config/oxi");
        let dir = default_session_dir(root, agent);
        assert!(dir.starts_with(agent.join("sessions")));
        // Should contain sanitized path
        let dir_str = dir.to_string_lossy();
        assert!(dir_str.contains("tmp-my-project"));
    }

    #[test]
    fn default_session_dir_sanitizes_slashes() {
        let root = Path::new("/a/b/c");
        let agent = Path::new("/agent");
        let dir = default_session_dir(root, agent);
        let name = dir.file_name().unwrap().to_string_lossy();
        assert!(!name.contains('/'));
        assert!(name.starts_with("--"));
        assert!(name.ends_with("--"));
    }

    #[test]
    fn default_session_dir_sanitizes_windows_invalid_chars() {
        let root = Path::new(r#"C:\Users\Manu\Project<Name>|bad?*"#);
        let agent = Path::new("/agent");
        let dir = default_session_dir(root, agent);
        let name = dir.file_name().unwrap().to_string_lossy();
        for ch in ['<', '>', ':', '"', '/', '\\', '|', '?', '*'] {
            assert!(!name.contains(ch), "name should not contain {ch:?}: {name}");
        }
    }

    #[test]
    fn default_session_dir_bounds_long_worktree_paths_for_windows_max_path() {
        let agent = Path::new(
            r#"C:\Users\runneradmin\AppData\Local\Temp\oxi-test-dirs-12345\home-config\oxi"#,
        );
        let wt1 = Path::new(
            r#"C:\Users\runneradmin\AppData\Local\Temp\oxi-test-dirs-12345\data\oxi\worktrees\oxi-orch-app-12345-0123456789abcdef.d-20261218-151133"#,
        );
        let wt2 = Path::new(
            r#"C:\Users\runneradmin\AppData\Local\Temp\oxi-test-dirs-12345\data\oxi\worktrees\oxi-orch-app-12345-0123456789abcdef.d-20261218-151133-2"#,
        );
        let dir1 = default_session_dir(wt1, agent);
        let dir2 = default_session_dir(wt2, agent);
        assert!(
            dir1.as_os_str().len() <= MAX_SESSION_DIR_LEN,
            "too long ({}): {}",
            dir1.as_os_str().len(),
            dir1.display()
        );
        assert!(
            dir2.as_os_str().len() <= MAX_SESSION_DIR_LEN,
            "too long ({}): {}",
            dir2.as_os_str().len(),
            dir2.display()
        );
        assert_ne!(
            dir1, dir2,
            "distinct work trees must not share a session dir"
        );
        let name = dir2.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("--") && name.ends_with("--"), "{name}");
    }

    #[test]
    fn configured_session_dir_returns_none_without_settings() {
        let root = temp_dir("no-settings");
        let agent = temp_dir("agent-no-settings");
        assert!(configured_session_dir(&root, &agent).is_none());
    }

    #[test]
    fn configured_session_dir_reads_project_setting() {
        let root = temp_dir("with-settings");
        let agent = temp_dir("agent-with-settings");
        let pi_dir = root.join(".pi");
        fs::create_dir_all(&pi_dir).unwrap();
        fs::write(
            pi_dir.join("settings.json"),
            r#"{"sessionDir": ".sessions"}"#,
        )
        .unwrap();
        let dir = configured_session_dir(&root, &agent);
        assert!(dir.is_some());
        assert!(dir.unwrap().ends_with(".sessions"));
    }

    #[test]
    fn expand_tilde_home() {
        let expanded = expand_tilde("~");
        if std::env::var_os("HOME").is_some() {
            assert_ne!(expanded, PathBuf::from("~"));
        }
    }

    #[test]
    fn expand_tilde_with_path() {
        let expanded = expand_tilde("~/projects");
        if std::env::var_os("HOME").is_some() {
            assert!(expanded.to_string_lossy().contains("projects"));
            assert!(!expanded.to_string_lossy().starts_with('~'));
        }
    }

    #[test]
    fn expand_tilde_absolute() {
        let expanded = expand_tilde("/absolute/path");
        assert_eq!(expanded, PathBuf::from("/absolute/path"));
    }
}
