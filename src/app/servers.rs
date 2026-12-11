//! Saved SSH servers, the active server scope, and the Settings scope (App vs Server).
//!
//! Stored separately from `settings.json` in `<config_dir>/oxi/servers.json` so remote
//! settings sync, imports, or settings round-trips never overwrite the desktop's server
//! list or active selection.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::OxiApp;

/// Which machine the sidebar and workspace actions currently target.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerScope {
    #[default]
    Local,
    Remote {
        host: String,
    },
}

impl ServerScope {
    pub fn remote(host: impl Into<String>) -> Self {
        Self::Remote { host: host.into() }
    }

    pub fn host(&self) -> Option<&str> {
        match self {
            Self::Local => None,
            Self::Remote { host } => Some(host.as_str()),
        }
    }

    /// Stable key for per-server maps (`""` for local, host string for remote).
    pub fn map_key(&self) -> &str {
        match self {
            Self::Local => "",
            Self::Remote { host } => host.as_str(),
        }
    }
}

/// Which settings are open in the Settings page: this desktop app's own preferences, or
/// a specific server's agent/provider/tool configuration (either this computer or an SSH host).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsScope {
    /// Local desktop application settings (or all tabs when no remote servers are configured).
    #[default]
    App,
    /// Server-side settings for either this computer (`Local`) or a remote SSH host (`Remote`).
    Server(ServerScope),
}

impl SettingsScope {
    pub fn remote_host(&self) -> Option<&str> {
        match self {
            Self::Server(ServerScope::Remote { host }) => Some(host.as_str()),
            _ => None,
        }
    }

    pub fn is_remote(&self) -> bool {
        self.remote_host().is_some()
    }

    pub fn is_server(&self) -> bool {
        matches!(self, Self::Server(_))
    }
}

/// One saved remote SSH host shown in the server rail and server switcher.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedServer {
    /// SSH host or `user@host` destination (matches `ssh://<host>/...` roots).
    pub host: String,
    /// Optional human-friendly display name; falls back to `host`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Optional palette index (`0..8`) overriding the host-hashed avatar tint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u8>,
}

impl SavedServer {
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            label: None,
            color: None,
        }
    }

    pub fn display_name(&self) -> &str {
        self.label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(self.host.as_str())
    }

    pub fn tint_index(&self) -> usize {
        self.color
            .map(|c| (c as usize) % 8)
            .unwrap_or_else(|| host_tint_index(&self.host))
    }

    pub fn monogram(&self) -> String {
        server_monogram(self.display_name())
    }
}

/// Persistent desktop-owned server list and selection (`servers.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ServersStore {
    #[serde(default)]
    pub servers: Vec<SavedServer>,
    #[serde(default)]
    pub active: ServerScope,
    /// Last active workspace root per server key (`""` for local, host string for remote).
    #[serde(default)]
    pub last_root_by_server: HashMap<String, String>,
    /// `None` = auto (show rail when at least one remote server exists), `Some(bool)` = explicit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_rail: Option<bool>,
}

impl ServersStore {
    pub fn config_path() -> PathBuf {
        crate::app_dirs::config_dir().join("servers.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::config_path())
    }

    pub fn load_from(path: &std::path::Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let mut store: Self = serde_json::from_slice(&bytes).unwrap_or_default();
        store.dedup();
        store
    }

    pub fn save(&self) {
        let _ = self.save_to(&Self::config_path());
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::fsutil::write_atomic_private(path, json.as_bytes())
    }

    fn dedup(&mut self) {
        let mut seen = HashSet::new();
        self.servers.retain(|s| {
            let h = s.host.trim();
            !h.is_empty() && seen.insert(h.to_string())
        });
        if let ServerScope::Remote { host } = &self.active
            && !self.servers.iter().any(|s| s.host == *host)
        {
            self.active = ServerScope::Local;
        }
    }

    /// Seed any remote hosts already present in persisted workspace roots so existing users
    /// immediately get tiles for their SSH hosts. Returns true if anything was added.
    pub fn seed_from_roots<'a>(&mut self, roots: impl IntoIterator<Item = &'a str>) -> bool {
        let mut changed = false;
        for root in roots {
            if let Some(host) = crate::remote::host_of(root)
                && self.ensure_saved(host)
            {
                changed = true;
            }
        }
        changed
    }

    /// Add `host` if not already saved. Returns true when a new entry was inserted.
    pub fn ensure_saved(&mut self, host: &str) -> bool {
        let host = host.trim();
        if host.is_empty() || self.servers.iter().any(|s| s.host == host) {
            return false;
        }
        self.servers.push(SavedServer::new(host));
        true
    }

    pub fn find(&self, host: &str) -> Option<&SavedServer> {
        self.servers.iter().find(|s| s.host == host)
    }

    pub fn find_mut(&mut self, host: &str) -> Option<&mut SavedServer> {
        self.servers.iter_mut().find(|s| s.host == host)
    }

    pub fn display_name(&self, host: &str) -> String {
        self.find(host)
            .map(|s| s.display_name().to_string())
            .unwrap_or_else(|| host.to_string())
    }

    pub fn rename(&mut self, host: &str, label: Option<String>) -> bool {
        let Some(server) = self.find_mut(host) else {
            return false;
        };
        let cleaned = label
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s != host);
        if server.label == cleaned {
            return false;
        }
        server.label = cleaned;
        true
    }

    pub fn remove(&mut self, host: &str) -> bool {
        let before = self.servers.len();
        self.servers.retain(|s| s.host != host);
        self.last_root_by_server.remove(host);
        if self.active.host() == Some(host) {
            self.active = ServerScope::Local;
        }
        self.servers.len() != before
    }

    pub fn has_remote(&self) -> bool {
        !self.servers.is_empty()
    }

    pub fn should_show_rail(&self) -> bool {
        self.show_rail.unwrap_or(!self.servers.is_empty())
    }
}

/// Stable 0..8 palette index from a host name.
pub fn host_tint_index(host: &str) -> usize {
    let mut hash: u32 = 2166136261;
    for b in host.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    (hash as usize) % 8
}

/// 1–2 uppercase initials for a server's avatar tile (e.g. `dev-box` -> `DB`, `prod` -> `PR`).
pub fn server_monogram(name: &str) -> String {
    let clean = name.trim();
    // Drop leading `user@` for initials when no custom label is set.
    let base = clean.rsplit_once('@').map_or(clean, |(_, h)| h);
    let parts: Vec<&str> = base
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() >= 2 {
        let a = parts[0].chars().next().unwrap_or('S');
        let b = parts[1].chars().next().unwrap_or(' ');
        format!("{}{}", a.to_ascii_uppercase(), b.to_ascii_uppercase())
    } else if let Some(word) = parts.first() {
        word.chars()
            .take(2)
            .map(|c| c.to_ascii_uppercase())
            .collect()
    } else {
        "SV".to_string()
    }
}

impl OxiApp {
    /// True when the leftmost server rail is drawn this frame.
    pub(crate) fn server_rail_visible(&self, viewport_width: f32) -> bool {
        !self.distraction_free() && viewport_width >= 720.0 && self.conv.servers.should_show_rail()
    }

    /// True when workspace `wi` belongs to the currently active server scope.
    pub(crate) fn workspace_on_active_server(&self, wi: usize) -> bool {
        let Some(ws) = self.conv.workspaces.get(wi) else {
            return false;
        };
        match &self.conv.servers.active {
            ServerScope::Local => !crate::remote::is_remote(&ws.root_path),
            ServerScope::Remote { host } => {
                crate::remote::host_of(&ws.root_path) == Some(host.as_str())
            }
        }
    }

    /// The inbox, history, and direct folder opens can cross server boundaries
    /// without going through the server picker. Only switch after dirty-file checks.
    pub(super) fn align_server_to_workspace(&mut self, wi: usize) {
        if self.workspace_on_active_server(wi) {
            return;
        }
        let target = match crate::remote::host_of(&self.conv.workspaces[wi].root_path) {
            Some(host) => ServerScope::remote(host),
            None => ServerScope::Local,
        };
        self.select_server_scope(target);
    }

    /// Remember `host` in `servers.json` and persist immediately if new.
    pub(crate) fn ensure_server_saved(&mut self, host: &str) {
        if self.conv.servers.ensure_saved(host) {
            self.conv.servers.save();
        }
    }

    fn select_server_scope(&mut self, target: ServerScope) {
        // Record the current workspace root before leaving the old server.
        let prev_key = self.conv.servers.active.map_key().to_string();
        if !self.conv.no_workspace
            && let Some(ws) = self.conv.workspaces.get(self.conv.active_workspace)
            && self.workspace_on_active_server(self.conv.active_workspace)
        {
            self.conv
                .servers
                .last_root_by_server
                .insert(prev_key, ws.root_path.clone());
        }

        if let ServerScope::Remote { host } = &target {
            self.conv.servers.ensure_saved(host);
        }
        self.conv.servers.active = target;
        self.conv.sidebar.history_project = None;
        self.conv.servers.save();
    }

    /// Switch the active server scope (Local or a saved remote SSH host).
    /// Restores the last active workspace on that server, starts connecting if idle/failed,
    /// and lists chats on its workspaces.
    pub(crate) fn switch_server(&mut self, target: ServerScope) {
        if self.conv.servers.active == target {
            if let ServerScope::Remote { host } = &target {
                let host = host.clone();
                self.ensure_remote_connected(&host);
            }
            return;
        }
        if self.conv.editor.any_dirty_workspace_file()
            && self.workspace_on_active_server(self.conv.active_workspace)
        {
            self.conv.sidebar.notice = Some("Save the open file before switching servers.".into());
            return;
        }
        self.select_server_scope(target.clone());

        // Pick the last workspace on the target server, or its first listed project.
        let last_root = self
            .conv
            .servers
            .last_root_by_server
            .get(target.map_key())
            .cloned();
        let target_wi =
            last_root
                .as_deref()
                .and_then(|root| {
                    self.conv.workspaces.iter().enumerate().position(|(wi, w)| {
                        w.root_path == root && self.workspace_on_active_server(wi)
                    })
                })
                .or_else(|| self.sidebar_projects().first().copied());

        if let Some(wi) = target_wi
            && wi != self.conv.active_workspace
        {
            self.select_workspace(wi);
        }

        if let ServerScope::Remote { host } = &target {
            let host = host.clone();
            self.ensure_remote_connected(&host);
            let needs_settings =
                self.remote.settings.get(&host).is_none_or(|c| {
                    c.status != super::remote::RemoteSettingsStatus::Ready || c.stale
                });
            if needs_settings {
                self.remote_fetch_settings(&host);
            }
            for wi in 0..self.conv.workspaces.len() {
                if crate::remote::host_of(&self.conv.workspaces[wi].root_path) == Some(&host) {
                    self.remote_list_chats(wi);
                }
            }
        }
    }

    /// Switch to the 1-based slot in the server rail (`1` = Local, `2..` = saved remote servers).
    /// When Settings is open, switches the Settings scope instead of the chat server.
    pub(crate) fn switch_server_slot(&mut self, slot: usize) {
        let scope = if slot == 1 {
            ServerScope::Local
        } else if let Some(server) = self.conv.servers.servers.get(slot - 2) {
            ServerScope::remote(server.host.clone())
        } else {
            return;
        };
        if self.conv.settings_page.open {
            let target = match scope {
                ServerScope::Local => SettingsScope::App,
                ServerScope::Remote { host } => SettingsScope::Server(ServerScope::remote(host)),
            };
            self.switch_settings_scope(target);
        } else {
            self.switch_server(scope);
        }
    }

    /// Remove a saved server and all of its remote workspaces from the sidebar (files on the
    /// remote machine are untouched).
    pub(crate) fn remove_saved_server(&mut self, host: &str) {
        // Remove all workspaces belonging to this host from back to front so indices stay valid.
        let matching: Vec<usize> = self
            .conv
            .workspaces
            .iter()
            .enumerate()
            .filter_map(|(wi, w)| {
                (crate::remote::host_of(&w.root_path) == Some(host)).then_some(wi)
            })
            .collect();
        for wi in matching.into_iter().rev() {
            self.delete_workspace(wi);
        }
        self.conv.servers.remove(host);
        self.conv.servers.save();
        self.remote.settings.remove(host);
        if self.conv.settings_page.scope.remote_host() == Some(host) {
            self.switch_settings_scope(SettingsScope::App);
        }
    }

    /// Count chats waiting on the user (`Needs you`) for a given server scope, for rail badges.
    pub(crate) fn server_waiting_count(&self, scope: &ServerScope) -> usize {
        self.sidebar_offscreen_activity()
            .into_iter()
            .filter(|item| {
                item.activity.needs_you()
                    && self
                        .conv
                        .workspaces
                        .get(item.wi)
                        .is_some_and(|w| match scope {
                            ServerScope::Local => !crate::remote::is_remote(&w.root_path),
                            ServerScope::Remote { host } => {
                                crate::remote::host_of(&w.root_path) == Some(host.as_str())
                            }
                        })
            })
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monogram_uses_initials_or_two_letters() {
        assert_eq!(server_monogram("dev-box"), "DB");
        assert_eq!(server_monogram("manu@prod.server"), "PS");
        assert_eq!(server_monogram("workstation"), "WO");
        assert_eq!(server_monogram("My Lab Server"), "ML");
    }

    #[test]
    fn store_seeds_from_remote_roots_and_round_trips() {
        let dir = crate::app_dirs::test_root().join("servers_store_test");
        let path = dir.join("servers.json");
        let mut store = ServersStore::default();
        assert!(store.seed_from_roots([
            "/Users/manu/project",
            "ssh://devbox/home/manu/app",
            "ssh://devbox/home/manu/api",
            "ssh://gpu-1/srv/ml",
        ]));
        assert_eq!(store.servers.len(), 2);
        assert_eq!(store.servers[0].host, "devbox");
        assert_eq!(store.servers[1].host, "gpu-1");
        assert!(store.rename("devbox", Some("Dev Box".into())));
        assert_eq!(store.display_name("devbox"), "Dev Box");
        store.active = ServerScope::remote("devbox");
        store.save_to(&path).unwrap();

        let loaded = ServersStore::load_from(&path);
        assert_eq!(loaded.servers.len(), 2);
        assert_eq!(loaded.display_name("devbox"), "Dev Box");
        assert_eq!(loaded.active, ServerScope::remote("devbox"));

        let mut loaded = loaded;
        assert!(loaded.remove("devbox"));
        assert_eq!(loaded.active, ServerScope::Local);
        assert_eq!(loaded.servers.len(), 1);
    }
}
