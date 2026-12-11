//! Thin wrapper around the OS credential store — macOS Keychain Services, Windows
//! Credential Manager, or the Linux Secret Service (via D-Bus) — used for everything
//! that used to live as plaintext JSON on disk: provider API keys, OAuth tokens, and
//! SSH passwords. See `oauth::store`, `compute::store`, and `settings::ProviderProfile`
//! for the call sites.
//!
//! This talks to `keyring-core` directly instead of going through the `keyring` crate's
//! `v1` compatibility shim. That shim lazily installs the platform-native store on first
//! `Entry::new`, gated by `AtomicBool::compare_exchange(false, true, ..) == Ok(true)` — but
//! a successful compare-exchange returns `Ok(false)` (the *previous* value), so that
//! condition is never true and the store never gets installed (as of keyring 4.1.3; every
//! `Entry::new` then fails with `NoDefaultStore`, which reads as "the keychain isn't
//! saving anything"). Installing the store ourselves at first use sidesteps the bug.

use std::collections::HashMap;
use std::sync::{Mutex, Once};

use keyring_core::Entry;

/// Keychain "service" name under which all oxi credentials are grouped.
const SERVICE: &str = "oxi";

static INIT_STORE: Once = Once::new();

/// Install the platform-native credential store as the `keyring-core` default, once per
/// process. Best-effort: if it fails (headless CI, no Secret Service session, etc.) every
/// subsequent `Entry::new` will surface `NoDefaultStore`, which callers already treat as a
/// best-effort failure.
fn ensure_default_store() {
    INIT_STORE.call_once(|| {
        #[cfg(target_os = "macos")]
        let store = apple_native_keyring_store::keychain::Store::new();
        #[cfg(target_os = "windows")]
        let store = windows_native_keyring_store::Store::new();
        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        let store = zbus_secret_service_keyring_store::Store::new();

        match store {
            Ok(store) => keyring_core::set_default_store(store),
            Err(e) => log::error!("failed to initialize OS credential store: {e}"),
        }
    });
}

/// Keep this process's secrets in an in-memory mock store, so it neither reads nor writes the
/// real OS keychain. Must run before any other secrets call. Used by the demo recorder, whose
/// throwaway settings would otherwise clear the user's saved API keys on save.
#[cfg(test)]
pub(crate) fn use_mock_store() {
    INIT_STORE.call_once(|| match keyring_core::mock::Store::new() {
        Ok(store) => keyring_core::set_default_store(store),
        Err(e) => panic!("mock credential store: {e}"),
    });
}

/// account -> last value this process wrote, so re-saving unrelated settings fields
/// (which re-touches every profile) doesn't re-hit the OS keychain for secrets that
/// haven't actually changed.
static WRITE_CACHE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Store `value` under `account`. An empty value deletes the entry instead (so clearing
/// a field in the UI removes the credential rather than leaving an empty string behind).
/// Best-effort: failures (locked keychain, no backend available, headless CI) are
/// returned but callers generally shouldn't let them block saving the rest of settings.
pub fn store(account: &str, value: &str) -> Result<(), String> {
    {
        let mut cache = WRITE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if cache
            .get_or_insert_with(HashMap::new)
            .get(account)
            .map(String::as_str)
            == Some(value)
        {
            return Ok(());
        }
    }
    ensure_default_store();
    let result = if value.is_empty() {
        delete(account)
    } else {
        Entry::new(SERVICE, account)
            .and_then(|e| e.set_password(value))
            .map_err(|e| e.to_string())
    };
    if result.is_ok() {
        let mut cache = WRITE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .get_or_insert_with(HashMap::new)
            .insert(account.to_string(), value.to_string());
    }
    result
}

/// Load the value stored under `account`, or `""` if there is none (never set, deleted,
/// or the platform credential store isn't available).
pub fn load(account: &str) -> String {
    ensure_default_store();
    Entry::new(SERVICE, account)
        .and_then(|e| e.get_password())
        .unwrap_or_default()
}

/// Remove the entry for `account`. Missing entries are not an error.
pub fn delete(account: &str) -> Result<(), String> {
    ensure_default_store();
    let result = match Entry::new(SERVICE, account) {
        Ok(entry) => match entry.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        },
        Err(e) => Err(e.to_string()),
    };
    if result.is_ok()
        && let Some(cache) = WRITE_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
    {
        cache.remove(account);
    }
    result
}

/// Single keychain item that holds every secret oxi manages — provider API keys, the
/// Codex OAuth record, and SSH passwords. Before this existed, each of those lived under
/// its own account (`api-key:<slug>` x6, `oauth-codex`, `ssh-credentials`), and macOS
/// shows one authorization prompt per distinct item the first time a process touches it,
/// so a single launch could rack up several separate prompts. Collapsing them into one
/// JSON blob under one account means at most one prompt, ever, per signed build.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct UnifiedSecrets {
    #[serde(default)]
    pub provider_api_keys: HashMap<String, String>,
    #[serde(default)]
    pub oauth: crate::oauth::OAuthStore,
    #[serde(default)]
    pub ssh: crate::compute::store::SshCredentialStore,
    /// GitHub personal access token used by the native Git HTTPS transport.
    #[serde(default)]
    pub github_token: String,
    /// Per MCP server (by name): bearer token and `KEY=VALUE` environment lines.
    #[serde(default)]
    pub mcp: HashMap<String, McpSecrets>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct McpSecrets {
    #[serde(default)]
    pub bearer_token: String,
    #[serde(default)]
    pub env: String,
    /// Extra HTTP headers, one `Name: value` per line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub headers: String,
}

const UNIFIED_ACCOUNT: &str = "oxi-secrets";

static UNIFIED_CACHE: Mutex<Option<UnifiedSecrets>> = Mutex::new(None);
/// Serializes the first keychain read so concurrent callers (the startup prefetch and the
/// settings load) wait for one read instead of each hitting the keychain, which could also
/// raise a second authorization prompt.
static UNIFIED_LOAD: Mutex<()> = Mutex::new(());

/// Warm the secrets cache in the background. The first keychain access costs ~150 ms on
/// macOS; started at launch it overlaps window and GPU setup instead of delaying them.
pub fn prefetch_unified() {
    std::thread::spawn(|| {
        load_unified();
    });
}

/// Load the unified secrets blob, migrating from the old per-item accounts on first read
/// if the unified item doesn't exist yet. Cached for the rest of the process.
pub fn load_unified() -> UnifiedSecrets {
    let cached = || {
        UNIFIED_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    };
    if let Some(path) = server_file() {
        let mtime = file_mtime(&path);
        let mut seen = SERVER_FILE_MTIME.lock().unwrap_or_else(|e| e.into_inner());
        if mtime.is_some() && *seen != mtime {
            *seen = mtime;
            *UNIFIED_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
    if let Some(s) = cached() {
        return s;
    }
    let _loading = UNIFIED_LOAD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = cached() {
        return s;
    }
    if let Some(path) = server_file() {
        let unified = load_server_file(&path);
        return UNIFIED_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(unified)
            .clone();
    }
    let stored = load_blob(UNIFIED_ACCOUNT);
    let unified = if !stored.is_empty() {
        serde_json::from_str(&stored).unwrap_or_default()
    } else {
        migrate_legacy_accounts()
    };
    // A save that landed while this read was in flight is newer; keep it.
    UNIFIED_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert(unified)
        .clone()
}

pub fn save_unified(unified: &UnifiedSecrets) -> Result<(), String> {
    let json = serde_json::to_string(unified).map_err(|e| e.to_string())?;
    match server_file() {
        Some(path) => write_server_file(&path, &json)?,
        None => {
            store_blob(UNIFIED_ACCOUNT, &json)?;
            // An `oxi server` on this machine reads its own copy: keep it current, so keys
            // changed here reach it.
            let copy = server_file_path();
            if copy.exists()
                && let Err(e) = write_server_file(&copy, &json)
            {
                log::warn!("secrets: could not update {}: {e}", copy.display());
            }
        }
    }
    // Never let the in-process cache claim a failed keychain write succeeded. Callers can now
    // surface the error and retry without silently diverging from what survives a restart.
    *UNIFIED_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some(unified.clone());
    Ok(())
}

/// Set by `oxi server`'s LaunchAgent (see `remote::service`): keep the secrets in a file only
/// this user can read instead of the keychain.
pub const SERVER_FILE_ENV: &str = "OXI_SECRETS_FILE";

/// The keychain asks again for every new oxi build (oxi is ad-hoc signed), and a server
/// waiting on that prompt serves nobody until someone walks to its screen. So a server copies
/// the secrets out of the keychain once and then uses the file.
///
/// On macOS the desktop app uses the file too: the keychain prompt came back after every
/// update (twice per launch), which was more in the way than it helped.
fn server_file() -> Option<std::path::PathBuf> {
    if cfg!(all(target_os = "macos", not(test))) {
        return Some(server_file_path());
    }
    let path = server_file_path();
    let env_set = std::env::var_os(SERVER_FILE_ENV).is_some_and(|v| !v.is_empty());
    if env_set || (!cfg!(test) && path.exists()) {
        return Some(path);
    }
    None
}

/// Last modification time of `server-secrets.json`, if it exists on disk.
/// Used by the headless daemon to reload secrets when the local desktop app updates them.
pub fn server_file_mtime() -> Option<std::time::SystemTime> {
    if cfg!(test) {
        return None;
    }
    file_mtime(&server_file_path())
}

fn server_file_path() -> std::path::PathBuf {
    crate::app_dirs::config_dir().join("server-secrets.json")
}

/// The server file's mtime when it was last read, so the server picks up keys the app wrote.
static SERVER_FILE_MTIME: Mutex<Option<std::time::SystemTime>> = Mutex::new(None);

fn file_mtime(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn load_server_file(path: &std::path::Path) -> UnifiedSecrets {
    if let Ok(text) = std::fs::read_to_string(path) {
        return serde_json::from_str(&text).unwrap_or_default();
    }
    // First start: the one keychain read (and prompt) this server needs.
    let stored = load_blob(UNIFIED_ACCOUNT);
    let unified: UnifiedSecrets = if stored.is_empty() {
        migrate_legacy_accounts()
    } else {
        serde_json::from_str(&stored).unwrap_or_default()
    };
    match serde_json::to_string(&unified) {
        Ok(json) => {
            if let Err(e) = write_server_file(path, &json) {
                log::warn!("secrets: could not write {}: {e}", path.display());
            }
        }
        Err(e) => log::warn!("secrets: {e}"),
    }
    unified
}

fn write_server_file(path: &std::path::Path, json: &str) -> Result<(), String> {
    // A unique, owner-only temporary file renamed into place: the app, the headless daemon
    // and `oxi server` all write this file, and a shared temporary name could mix their writes.
    crate::fsutil::write_atomic_private(path, json.as_bytes())
}

/// Windows Credential Manager caps a single credential blob at
/// `CRED_MAX_CREDENTIAL_BLOB_SIZE` (2560 bytes), and the native store encodes the value as
/// UTF-16 (2 bytes/char), so one entry holds at most ~1280 chars. The unified secrets blob
/// carries a large Codex OAuth JWT and blows past that, so `set_password` fails with
/// "too long" and the login never persists (this is the "have to sign in to ChatGPT every
/// launch" bug). To stay under the cap we split the blob across numbered sibling entries on
/// Windows; other platforms have no such limit (and macOS charges one auth prompt per item)
/// so they keep a single entry.
#[cfg(windows)]
const CHUNK_CHARS: usize = 1000;

/// Store a possibly-large value, transparently splitting it on Windows (see [`CHUNK_CHARS`]).
fn store_blob(account: &str, value: &str) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        store(account, value)
    }
    #[cfg(windows)]
    {
        // Split on char boundaries so a multi-byte char never straddles two entries.
        let chars: Vec<char> = value.chars().collect();
        let chunks: Vec<String> = chars
            .chunks(CHUNK_CHARS)
            .map(|c| c.iter().collect())
            .collect();
        // The base entry holds the chunk count; chunk `i` lives under `account.i`. A count
        // header is always numeric, which is how [`load_blob`] tells chunked writes apart
        // from a legacy single-item JSON blob.
        store(account, &chunks.len().to_string())?;
        for (i, ch) in chunks.iter().enumerate() {
            store(&format!("{account}.{i}"), ch)?;
        }
        // Drop any higher-index chunks left over from a previously longer value.
        let mut i = chunks.len();
        while !load(&format!("{account}.{i}")).is_empty() {
            let _ = delete(&format!("{account}.{i}"));
            i += 1;
        }
        Ok(())
    }
}

/// Load a value written by [`store_blob`], reassembling Windows chunks. Falls back to
/// treating the base entry as the whole value, so pre-chunking single-item blobs still load.
fn load_blob(account: &str) -> String {
    #[cfg(not(windows))]
    {
        load(account)
    }
    #[cfg(windows)]
    {
        let header = load(account);
        // A legacy blob is JSON (starts with `{`) and won't parse as a count; return it
        // as-is. An absent entry is "" → also not a count → returns "" (empty/default).
        let Ok(count) = header.parse::<usize>() else {
            return header;
        };
        let mut out = String::new();
        for i in 0..count {
            out.push_str(&load(&format!("{account}.{i}")));
        }
        out
    }
}

/// One-time migration: pulls whatever exists under the old per-item accounts into a
/// fresh [`UnifiedSecrets`] and persists it under [`UNIFIED_ACCOUNT`], so every later
/// launch reads only that one item. The old accounts are deliberately left in place
/// (orphaned but recoverable) rather than deleted, matching this codebase's existing
/// migration convention (see `AppSettings::from_profiles_era`).
fn migrate_legacy_accounts() -> UnifiedSecrets {
    let mut unified = UnifiedSecrets::default();
    let oauth_json = load("oauth-codex");
    if !oauth_json.is_empty() {
        unified.oauth = serde_json::from_str(&oauth_json).unwrap_or_default();
    }
    let ssh_json = load("ssh-credentials");
    if !ssh_json.is_empty() {
        unified.ssh = serde_json::from_str(&ssh_json).unwrap_or_default();
    }
    for kind in crate::settings::LlmProviderKind::ALL {
        let key = load(&format!("api-key:{}", kind.slug()));
        if !key.is_empty() {
            unified
                .provider_api_keys
                .insert(kind.slug().to_string(), key);
        }
    }
    let _ = save_unified(&unified);
    unified
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exercises the real OS credential store, so it's `#[ignore]`d by default (CI/sandboxed
    /// environments may have no keychain/Secret Service session available). Run explicitly
    /// with `cargo test -- --ignored secrets::`. Uses a throwaway account and always cleans
    /// up, even on assertion failure, so it never leaves test data behind.
    #[test]
    #[ignore]
    fn store_load_delete_roundtrip() {
        let account = "test-roundtrip-account";
        let cleanup = || {
            let _ = delete(account);
        };
        cleanup();
        let result = std::panic::catch_unwind(|| {
            store(account, "hunter2").unwrap();
            assert_eq!(load(account), "hunter2");
            store(account, "").unwrap();
            assert_eq!(load(account), "");
        });
        cleanup();
        result.unwrap();
    }
}
