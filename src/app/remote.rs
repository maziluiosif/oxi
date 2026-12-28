//! Remote workspaces: folders on another machine whose chats an oxi server there runs (see
//! [`crate::remote`]). Their roots are `ssh://host/path`.
//!
//! The app keeps a copy of each remote chat like a local one, so the transcript, composer and
//! approvals work unchanged; what differs is where it comes from and goes to. The chat list and
//! transcripts are asked for over the connection, a prompt starts the turn on the server, and
//! the turn's events arrive on the same channel a local turn feeds. The server saves the chats;
//! the app only sends its changes (a rename, a rewound transcript) and its history with a prompt
//! when the server's differs.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use eframe::egui;
use serde_json::{Value, json};

use super::layout::Place;
use super::{OxiApp, PendingApproval, SessionKey};
use crate::agent::AgentEvent;
use crate::agent::acp::config_options::AcpConfigKind;
use crate::model::{MsgRole, Session, UserAttachment};
use crate::remote::client::{Client, ConnState, Note, Pending};
use crate::remote::protocol;

/// What an answer is for.
pub(super) enum Asked {
    /// A form of the assistant's tabs, by the number of its save.
    AssistantForm(u64),
    List {
        root: String,
    },
    /// Opening a chat: its snapshot, and the events after it if a turn runs.
    Load {
        file: String,
        rx: Receiver<AgentEvent>,
    },
    RemoveProject {
        root: String,
        /// The unsaved work the user agreed to lose (`OxiApp::unsaved_state`).
        agreed: u64,
    },
    /// `prompt.send` of the run whose cancel flag this is.
    Turn {
        cancel: Arc<AtomicBool>,
        host: String,
        /// The chat and the prompt it sent: given back to the composer if the server never
        /// took it.
        key: SessionKey,
        text: String,
    },
    /// The finished turn's messages as the server stored them, from `from` on.
    Reconcile {
        file: String,
        from: usize,
    },
    /// What the server reports about computer use on its machine.
    ComputerUse {
        host: String,
    },
    /// `settings.get` for remote Server Settings.
    SettingsGet {
        host: String,
    },
    /// `settings.set` patch write; `before` is restored on failure so the tab stays dirty.
    SettingsSet {
        host: String,
        before: Box<crate::settings::AppSettings>,
    },
    /// `settings.set_secret` write for a remote server's keychain.
    SettingsSecret {
        host: String,
        label: String,
    },
    /// `providers.cli_status` probe of coding-agent CLIs installed on the server.
    CliStatus {
        host: String,
    },
    /// `quota.list` snapshot of all subscription/credit providers on `host`.
    QuotaList {
        host: String,
        force: bool,
    },
    /// Fallback `quota.get` for one provider when an older server lacks `quota.list`.
    QuotaGet {
        host: String,
    },
    /// `quota.clear_cooldown` for one provider on `host`.
    QuotaClearCooldown {
        host: String,
    },
    /// `delegations.list` snapshot of delegated tasks & Orchestrator workers on `host`.
    DelegationsList {
        host: String,
    },
    /// `prompt.unsteer` reply so `steer_pending` only moves back when the daemon hadn't read it.
    Unsteer {
        file: String,
        index: usize,
    },
    /// `assistant.get`: the server's assistant (`super::assistant`).
    Assistant {
        host: String,
    },
    /// `chat.get` for an archived Assistant chapter (UI-only history, never attached live).
    ArchivedChapter {
        active_file: String,
        link: crate::model::ChapterLink,
        host: String,
    },
    /// `browser.subscribe` / `browser.state` / `browser.action` reply for a remote server.
    BrowserState {
        host: String,
    },
    /// Shown as a sidebar notice when it fails.
    Action(&'static str),
}

/// One delegated task or Orchestrator worker reported by a daemon (local or SSH).
#[derive(Clone, Debug)]
pub(crate) struct DaemonDelegationRow {
    pub host: String,
    pub parent: String,
    /// Workspace of the chat that started it, as the daemon names it.
    pub parent_root: String,
    pub status: crate::delegation::Status,
    pub delivered: bool,
    pub discardable: bool,
    pub in_use: bool,
    pub preparing: bool,
    pub cleaning_up: bool,
    /// Project it works in, as the daemon names it (its work tree, if any, is in `status`).
    pub work_root: String,
    /// The folder its chat is listed under now, when the daemon says so: its work tree can be
    /// gone.
    pub chat_root: Option<String>,
    /// What a running task does now, and since when it runs (unix seconds). Workers say it in
    /// `status`.
    pub activity: Option<String>,
    pub needs_approval: bool,
    pub started_at: Option<i64>,
    /// It ended early, and its chat can go on with it.
    pub resumable: bool,
}

impl DaemonDelegationRow {
    pub(crate) fn is_worker(&self) -> bool {
        self.status.worker.is_some()
    }

    pub(crate) fn chat_location(&self) -> Option<String> {
        self.status
            .chat
            .as_deref()
            .map(|c| daemon_location(&self.host, c))
    }

    pub(crate) fn worktree_location(&self) -> Option<String> {
        self.status
            .worktree
            .as_deref()
            .map(|w| daemon_location(&self.host, w))
    }

    /// The folder its chat runs in.
    pub(crate) fn chat_root(&self) -> Option<String> {
        if let Some(root) = &self.chat_root {
            return Some(daemon_location(&self.host, root));
        }
        self.worktree_location().or_else(|| {
            (!self.work_root.is_empty()).then(|| daemon_location(&self.host, &self.work_root))
        })
    }

    /// "4m", since it started.
    pub(crate) fn running_for(&self) -> Option<String> {
        let secs = crate::settings::unix_now() - self.started_at?;
        (secs >= 60).then(|| crate::router::decide::short_duration(secs as u64))
    }

    pub(crate) fn from_wire(host: &str, v: &Value) -> Option<Self> {
        let status: crate::delegation::Status = serde_json::from_value(v["status"].clone()).ok()?;
        let parent = v["parent"].as_str()?.to_string();
        Some(Self {
            host: host.to_string(),
            parent,
            parent_root: v["parent_root"].as_str().unwrap_or_default().to_string(),
            status,
            delivered: v["delivered"].as_bool().unwrap_or(false),
            discardable: v["discardable"].as_bool().unwrap_or(false),
            in_use: v["in_use"].as_bool().unwrap_or(false),
            preparing: v["preparing"].as_bool().unwrap_or(false),
            cleaning_up: v["cleaning_up"].as_bool().unwrap_or(false),
            work_root: v["work_root"].as_str().unwrap_or_default().to_string(),
            chat_root: v["chat_root"].as_str().map(str::to_string),
            activity: v["activity"].as_str().map(str::to_string),
            needs_approval: v["needs_approval"].as_bool().unwrap_or(false),
            started_at: v["started_at"].as_i64(),
            resumable: v["resumable"].as_bool().unwrap_or(false),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RemoteSettingsStatus {
    Loading,
    Ready,
    Failed(String),
}

pub(crate) struct RemoteSettingsCache {
    pub status: RemoteSettingsStatus,
    pub current: crate::settings::AppSettings,
    pub original: crate::settings::AppSettings,
    /// Metadata returned by `settings.get`: `providers`, `codex_oauth_signed_in`,
    /// `has_github_token`, `has_image_gen_key`, `mcp_secrets`, `path`.
    pub meta: Value,
    /// True when a `settings_changed` notification arrived while the user had local unsaved edits.
    pub stale: bool,
    pub saving: bool,
    /// True while a `settings.get` request is currently in flight for this host.
    pub fetching: bool,
    /// Coding-agent CLI probes reported by the remote host via `providers.cli_status`.
    pub cli_probes:
        HashMap<crate::settings::LlmProviderKind, crate::agent::acp::cli_manage::CliProbeInfo>,
    pub cli_probing: bool,
    pub cli_checked_at: Option<std::time::Instant>,
    /// True when the remote daemon is too old to implement `providers.cli_status`.
    pub cli_unsupported: bool,
}

impl RemoteSettingsCache {
    fn loading() -> Self {
        Self {
            status: RemoteSettingsStatus::Loading,
            current: crate::settings::AppSettings::default(),
            original: crate::settings::AppSettings::default(),
            meta: Value::Null,
            stale: false,
            saving: false,
            fetching: false,
            cli_probes: HashMap::new(),
            cli_probing: false,
            cli_checked_at: None,
            cli_unsupported: false,
        }
    }

    pub(crate) fn apply_snapshot(&mut self, snapshot: &Value) -> Result<(), String> {
        let settings_val = snapshot
            .get("settings")
            .cloned()
            .ok_or_else(|| "missing settings payload".to_string())?;
        let (mut parsed, _) = crate::settings::AppSettings::from_current_value(settings_val);
        parsed.normalize_remote();
        self.current = parsed.clone();
        self.original = parsed;
        self.meta = snapshot.clone();
        self.status = RemoteSettingsStatus::Ready;
        self.stale = false;
        self.saving = false;
        self.fetching = false;
        Ok(())
    }

    pub(crate) fn update_meta_from_snapshot(&mut self, snapshot: &Value) {
        self.meta = snapshot.clone();
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.status == RemoteSettingsStatus::Ready && self.current != self.original
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RemoteQuotaCache {
    /// Latest quota snapshots reported by the remote server.
    pub snapshots: HashMap<crate::settings::LlmProviderKind, crate::router::quota::QuotaSnapshot>,
    /// Active cooldowns reported by the remote server: `(model_scope, local_unix_until)`.
    pub cooldowns: HashMap<crate::settings::LlmProviderKind, Vec<(Option<String>, u64)>>,
    /// True while a quota RPC (`quota.list` or fallback `quota.get` chain) is in flight.
    pub refreshing: bool,
    /// Monotonic timestamp of the last refresh start (throttles background polling).
    pub last_requested: Option<std::time::Instant>,
    /// True when the remote daemon predates `quota.list`; use sequential `quota.get` instead.
    pub list_unsupported: bool,
    /// Remaining providers queued in the sequential `quota.get` fallback chain.
    pub pending_fallback: Vec<crate::settings::LlmProviderKind>,
    /// Whether the current fallback chain was triggered with `force = true`.
    pub fallback_force: bool,
}

pub(crate) struct RemoteState {
    clients: HashMap<String, Client>,
    notes_tx: Sender<Note>,
    notes_rx: Receiver<Note>,
    /// Set on the first frame; the connection threads wake the UI through it.
    ctx: Arc<Mutex<Option<egui::Context>>>,
    pub(super) asked: Vec<(Asked, Pending)>,
    /// Chat files being loaded, and those whose load failed (tried again on reconnect).
    loading: HashSet<String>,
    load_failed: HashSet<String>,
    /// Roots being listed, and those to list again once that answer is in.
    listing: HashSet<String>,
    relist: HashSet<String>,
    /// Hosts connected at least once: connecting again is a reconnect.
    was_connected: HashSet<String>,
    pub(crate) dialog: Option<ConnectDialog>,
    /// Computer use on each machine, by host; [`LOCAL_MACHINE`] is this one.
    pub(crate) computer_use: Arc<Mutex<BTreeMap<String, Result<Value, String>>>>,
    /// Per-host cached remote settings for Server Settings and active remote sessions.
    pub(crate) settings: HashMap<String, RemoteSettingsCache>,
    /// Per-host cached subscription/credit quota snapshots and cooldowns.
    pub(crate) quotas: HashMap<String, RemoteQuotaCache>,
    /// Remote workspace roots the user explicitly removed this session, so a background
    /// `settings.get` sync does not immediately re-add them.
    pub(crate) dismissed_roots: HashSet<String>,
    /// Updating, restarting and signing in on each server (`super::remote_admin`).
    pub(crate) admin: super::remote_admin::RemoteAdminState,
    /// Live delegated tasks & Orchestrator workers reported by connected daemons (local + SSH).
    pub(crate) delegations: Vec<DaemonDelegationRow>,
    /// Chat to show once its project's chats are listed, and when that was asked for.
    awaited_chat: Option<(String, std::time::Instant)>,
    /// Each server's assistant, by host; none for a server too old to have one.
    pub(super) hub: super::assistant::HubState,
    pub(crate) assistants: HashMap<String, super::assistant::AssistantInfo>,
    /// Per-host cached remote browser state and decoded frame slot.
    pub(crate) browser: HashMap<String, RemoteBrowserCache>,
    /// Last `assistant.get` error per host, so the UI can distinguish an older server
    /// (`unknown method: assistant.get`) from an offline or still-loading hub.
    pub(crate) assistant_errors: HashMap<String, String>,
}

/// Decoded remote JPEG frame posted by a background worker thread.
pub(crate) type DecodedRemoteFrame = (u64, Arc<crate::browser::FrameImage>);

#[derive(Clone, Debug, Default)]
pub(crate) struct RemoteBrowserCache {
    pub state: crate::remote::protocol::RemoteBrowserState,
    pub activity_at: Option<std::time::Instant>,
    pub decoded_frame: Option<Arc<crate::browser::FrameImage>>,
    pub decoded_seq: u64,
    pub unsupported: bool,
    pub frame_slot: Arc<Mutex<Option<DecodedRemoteFrame>>>,
}

impl RemoteBrowserCache {
    pub(crate) fn apply_state(&mut self, state: crate::remote::protocol::RemoteBrowserState) {
        if state.agent_activity.is_some() && state.agent_activity != self.state.agent_activity {
            self.activity_at = Some(std::time::Instant::now());
        } else if state.agent_activity.is_none() {
            self.activity_at = None;
        }
        self.state = state;
    }

    pub(crate) fn absorb_decoded_frame(&mut self) {
        let taken = self
            .frame_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((seq, frame)) = taken
            && seq >= self.decoded_seq
        {
            self.decoded_seq = seq;
            self.decoded_frame = Some(frame);
        }
    }

    pub(crate) fn current_activity(&self) -> Option<&str> {
        match (&self.state.agent_activity, self.activity_at) {
            (Some(label), Some(ts)) if ts.elapsed() <= Duration::from_secs(8) => {
                Some(label.as_str())
            }
            _ => None,
        }
    }
}

/// [`RemoteState::computer_use`] key of the machine running the app (and the local daemon host key).
pub(crate) const LOCAL_MACHINE: &str = crate::remote::client::LOCAL_HOST;

/// Turn a daemon-side path on `host` into the app's workspace/session path (`ssh://host/...` for
/// remote servers, or the plain local path for [`LOCAL_MACHINE`]).
pub(super) fn parse_chapter_link(value: &Value, host: &str) -> Option<crate::model::ChapterLink> {
    let mut link: crate::model::ChapterLink = serde_json::from_value(value.clone()).ok()?;
    if link.id.is_empty() {
        return None;
    }
    link.id = daemon_location(host, &link.id);
    Some(link)
}

pub(crate) fn daemon_location(host: &str, path: &str) -> String {
    if host == LOCAL_MACHINE {
        path.to_string()
    } else {
        crate::remote::location(host, path)
    }
}

fn daemon_host_label(host: &str) -> &str {
    if host == LOCAL_MACHINE {
        "the local oxi daemon"
    } else {
        host
    }
}

/// The button that asks for computer use's Accessibility access; on a Mac it opens System
/// Settings at that list.
pub(crate) const GRANT_ACCESS_LABEL: &str = if cfg!(target_os = "macos") {
    "Open System Settings"
} else {
    "Grant access"
};

impl Default for RemoteState {
    fn default() -> Self {
        let (notes_tx, notes_rx) = std::sync::mpsc::channel();
        Self {
            clients: HashMap::new(),
            notes_tx,
            notes_rx,
            ctx: Arc::new(Mutex::new(None)),
            asked: Vec::new(),
            loading: HashSet::new(),
            load_failed: HashSet::new(),
            listing: HashSet::new(),
            relist: HashSet::new(),
            was_connected: HashSet::new(),
            dialog: None,
            computer_use: Arc::default(),
            settings: HashMap::new(),
            quotas: HashMap::new(),
            dismissed_roots: HashSet::new(),
            admin: Default::default(),
            delegations: Vec::new(),
            awaited_chat: None,
            hub: Default::default(),
            assistants: HashMap::new(),
            browser: HashMap::new(),
            assistant_errors: HashMap::new(),
        }
    }
}

mod dialog;
pub(crate) use dialog::ConnectDialog;

impl RemoteState {
    pub(super) fn client(&mut self, host: &str) -> &Client {
        if !self.clients.contains_key(host) {
            let ctx = Arc::clone(&self.ctx);
            let waker: crate::remote::client::Waker = Arc::new(move || {
                if let Some(ctx) = ctx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    ctx.request_repaint();
                }
            });
            let client = if host == LOCAL_MACHINE {
                Client::connect_local(self.notes_tx.clone(), waker)
            } else {
                Client::connect(host, None, self.notes_tx.clone(), waker)
            };
            self.clients.insert(host.to_string(), client);
        }
        &self.clients[host]
    }

    pub(super) fn connected(&self, host: &str) -> Option<&Client> {
        self.clients
            .get(host)
            .filter(|c| c.state() == ConnState::Connected)
    }

    /// The window's context, once it drew a frame.
    pub(super) fn ui_context(&self) -> Option<egui::Context> {
        self.ctx.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn state(&self, host: &str) -> Option<ConnState> {
        self.clients.get(host).map(Client::state)
    }
}

fn str_of(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

fn snapshot_approval(snapshot: &Value) -> Option<PendingApproval> {
    snapshot["approval"].as_object().map(|a| {
        if let Some(params) = a.get("elicitation").filter(|p| !p.is_null()) {
            return PendingApproval::for_elicitation(params);
        }
        PendingApproval {
            name: a
                .get("tool")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            summary: a
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            allow_prefix: a
                .get("allow_prefix")
                .and_then(Value::as_str)
                .map(str::to_string),
            elicitation: None,
        }
    })
}

fn modified_from(v: &Value) -> SystemTime {
    v["modified"]
        .as_u64()
        .map(|secs| SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap_or_else(SystemTime::now)
}

fn attachment_json(attachment: &UserAttachment) -> Value {
    use base64::Engine as _;
    match attachment {
        UserAttachment::Image { mime, data } => json!({
            "mime": mime,
            "data": base64::engine::general_purpose::STANDARD.encode(data),
        }),
        UserAttachment::Text { name, text } => json!({"name": name, "text": text}),
    }
}

impl OxiApp {
    pub(crate) fn is_remote_workspace(&self, wi: usize) -> bool {
        self.conv
            .workspaces
            .get(wi)
            .is_some_and(|w| crate::remote::is_remote(&w.root_path))
    }

    /// Where a turn's snapshot repository is from here: a remote chat's repository path is
    /// one on its host.
    pub(crate) fn turn_repo(&self, repo: &str) -> std::path::PathBuf {
        match crate::remote::host_of(&self.active_workspace().root_path) {
            Some(host) if !crate::remote::is_remote(repo) => {
                std::path::PathBuf::from(crate::remote::location(host, repo))
            }
            _ => std::path::PathBuf::from(repo),
        }
    }

    pub(crate) fn uses_local_daemon(&self) -> bool {
        self.conn.local_daemon && !self.conn.no_session
    }

    pub(crate) fn local_daemon_connected(&self) -> bool {
        self.uses_local_daemon() && self.remote.connected(LOCAL_MACHINE).is_some()
    }

    /// The daemon host serving workspace `wi`: an SSH host alias for remote workspaces,
    /// [`LOCAL_MACHINE`] (`""`) for local workspaces when the local daemon is enabled, or `None`
    /// in in-process fallback mode (`--no-session` / tests).
    pub(crate) fn daemon_host_of_workspace(&self, wi: usize) -> Option<&str> {
        let root = &self.conv.workspaces.get(wi)?.root_path;
        if let Some(host) = crate::remote::host_of(root) {
            Some(host)
        } else if self.uses_local_daemon() {
            Some(LOCAL_MACHINE)
        } else {
            None
        }
    }

    pub(crate) fn is_daemon_workspace(&self, wi: usize) -> bool {
        self.daemon_host_of_workspace(wi).is_some()
    }

    pub(crate) fn is_daemon_key(&self, key: SessionKey) -> bool {
        self.is_daemon_workspace(key.workspace_idx)
    }

    pub(crate) fn daemon_split_path(&self, path: &str) -> Option<(String, String)> {
        if let Some((host, p)) = crate::remote::split(path) {
            Some((host.to_string(), p.to_string()))
        } else if self.uses_local_daemon() {
            Some((LOCAL_MACHINE.to_string(), path.to_string()))
        } else {
            None
        }
    }

    pub(super) fn remote_offline(&self, key: SessionKey) -> bool {
        self.daemon_host_of_workspace(key.workspace_idx)
            .is_some_and(|host| self.remote.connected(host).is_none())
    }

    pub(crate) fn is_remote_key(&self, key: SessionKey) -> bool {
        self.is_remote_workspace(key.workspace_idx)
    }

    /// Connect to the hosts of the remote workspaces restored at start (and the local daemon).
    pub(crate) fn connect_remote_workspaces(&mut self) {
        let mut hosts: HashSet<String> = self
            .conv
            .workspaces
            .iter()
            .filter_map(|w| crate::remote::host_of(&w.root_path).map(str::to_string))
            .collect();
        if let Some(active_host) = self.conv.servers.active.host() {
            hosts.insert(active_host.to_string());
        }
        if let Some(hub_host) = self.conv.settings.assistant_hub_host() {
            hosts.insert(hub_host.to_string());
        }
        if self.uses_local_daemon() {
            hosts.insert(LOCAL_MACHINE.to_string());
        }
        for host in hosts {
            self.remote.client(&host);
        }
    }

    /// Ensure an SSH client exists for `host` (retrying if it previously failed).
    pub(crate) fn ensure_remote_connected(&mut self, host: &str) {
        let client = self.remote.client(host);
        if matches!(client.state(), ConnState::Failed(_)) {
            client.retry_now();
        }
    }

    /// Force an immediate reconnect attempt for `host`.
    pub(crate) fn retry_remote_host(&mut self, host: &str) {
        self.remote.client(host).retry_now();
    }

    /// Metadata returned by `server.info` during the SSH handshake for `host`.
    pub(crate) fn remote_server_info(&self, host: &str) -> Option<Value> {
        let client = self.remote.clients.get(host)?;
        let info = client.info();
        (!info.is_null()).then_some(info)
    }

    /// Request `settings.get` from `host` and cache the result for Server Settings and
    /// active remote workspaces.
    pub(crate) fn remote_fetch_settings(&mut self, host: &str) {
        let host_owned = host.to_string();
        self.ensure_remote_connected(&host_owned);
        let entry = self
            .remote
            .settings
            .entry(host_owned.clone())
            .or_insert_with(RemoteSettingsCache::loading);
        if entry.fetching {
            return;
        }
        // Keep Ready visible during background refreshes so Settings doesn't flash a spinner.
        if entry.status != RemoteSettingsStatus::Ready {
            entry.status = RemoteSettingsStatus::Loading;
        }
        entry.stale = false;
        let Some(client) = self.remote.connected(&host_owned) else {
            // Will auto-fetch once `on_remote_state` sees `ConnState::Connected`.
            if let Some(ConnState::Failed(err)) = self.remote.state(&host_owned)
                && let Some(cache) = self.remote.settings.get_mut(&host_owned)
                && cache.status != RemoteSettingsStatus::Ready
            {
                cache.status = RemoteSettingsStatus::Failed(err);
            }
            return;
        };
        let pending = client.request("settings.get", json!({}));
        if let Some(cache) = self.remote.settings.get_mut(&host_owned) {
            cache.fetching = true;
        }
        self.remote
            .asked
            .push((Asked::SettingsGet { host: host_owned }, pending));
    }

    /// Ask `host` to probe its installed coding-agent CLIs (`providers.cli_status`).
    pub(crate) fn remote_probe_cli_agents(&mut self, host: &str) {
        let host_owned = host.to_string();
        if self
            .remote
            .settings
            .get(&host_owned)
            .is_some_and(|e| e.cli_probing || e.cli_unsupported)
        {
            return;
        }
        let Some(client) = self.remote.connected(&host_owned) else {
            return;
        };
        let pending = client.request("providers.cli_status", json!({}));
        let entry = self
            .remote
            .settings
            .entry(host_owned.clone())
            .or_insert_with(RemoteSettingsCache::loading);
        entry.cli_probing = true;
        self.remote
            .asked
            .push((Asked::CliStatus { host: host_owned }, pending));
    }

    /// Fetch subscription/credit usage snapshots and cooldowns from `host`.
    /// Throttled to 30 s unless `force` is true (manual Refresh); the server itself throttles
    /// upstream probes unless `force` is true.
    pub(crate) fn remote_refresh_quota(&mut self, host: &str, force: bool) {
        const REMOTE_QUOTA_POLL: Duration = Duration::from_secs(30);
        let host_owned = host.to_string();
        let (already_refreshing, too_soon, list_unsupported) = self
            .remote
            .quotas
            .get(&host_owned)
            .map(|c| {
                (
                    c.refreshing,
                    !force
                        && c.last_requested
                            .is_some_and(|t| t.elapsed() < REMOTE_QUOTA_POLL),
                    c.list_unsupported,
                )
            })
            .unwrap_or((false, false, false));
        if already_refreshing || too_soon {
            return;
        }
        if list_unsupported {
            self.start_remote_quota_fallback(&host_owned, force);
            return;
        }
        let Some(client) = self.remote.connected(&host_owned) else {
            return;
        };
        let pending = client.request("quota.list", json!({ "force": force }));
        let entry = self.remote.quotas.entry(host_owned.clone()).or_default();
        entry.refreshing = true;
        entry.last_requested = Some(std::time::Instant::now());
        self.remote.asked.push((
            Asked::QuotaList {
                host: host_owned,
                force,
            },
            pending,
        ));
    }

    fn remote_quota_fallback_providers(&self, host: &str) -> Vec<crate::settings::LlmProviderKind> {
        use crate::settings::LlmProviderKind;
        let all = [
            LlmProviderKind::ClaudeCodeAcp,
            LlmProviderKind::CodexAcp,
            LlmProviderKind::GptCodex,
            LlmProviderKind::AntigravityAcp,
            LlmProviderKind::OpenRouter,
        ];
        let Some(cache) = self
            .remote
            .settings
            .get(host)
            .filter(|c| c.status == RemoteSettingsStatus::Ready)
        else {
            return vec![
                LlmProviderKind::ClaudeCodeAcp,
                LlmProviderKind::CodexAcp,
                LlmProviderKind::GptCodex,
                LlmProviderKind::AntigravityAcp,
            ];
        };
        let Some(arr) = cache.meta["providers"].as_array() else {
            return all.to_vec();
        };
        let router = &cache.current.router;
        all.into_iter()
            .filter(|&kind| {
                if !cache.current.is_provider_enabled(kind) {
                    return false;
                }
                let usage_on = match kind {
                    LlmProviderKind::ClaudeCodeAcp => router.read_claude_code_usage,
                    LlmProviderKind::CodexAcp => router.read_codex_cli_usage,
                    LlmProviderKind::AntigravityAcp => router.read_antigravity_usage,
                    LlmProviderKind::GptCodex | LlmProviderKind::OpenRouter => true,
                    _ => false,
                };
                if !usage_on {
                    return false;
                }
                arr.iter().any(|item| {
                    item["id"].as_str() == Some(kind.slug())
                        && item["configured"].as_bool() == Some(true)
                })
            })
            .collect()
    }

    fn start_remote_quota_fallback(&mut self, host: &str, force: bool) {
        if self.remote.connected(host).is_none() {
            if let Some(entry) = self.remote.quotas.get_mut(host) {
                entry.refreshing = false;
                entry.pending_fallback.clear();
            }
            return;
        }
        let mut queue = self.remote_quota_fallback_providers(host);
        // Reverse so `pop()` visits providers in display order; the first call triggers
        // `quota::refresh` on the server and populates the board for all subsequent calls.
        queue.reverse();
        let entry = self.remote.quotas.entry(host.to_string()).or_default();
        entry.last_requested = Some(std::time::Instant::now());
        if queue.is_empty() {
            entry.refreshing = false;
            entry.pending_fallback.clear();
            return;
        }
        entry.pending_fallback = queue;
        entry.fallback_force = force;
        entry.refreshing = true;
        self.advance_remote_quota_fallback(host);
    }

    fn advance_remote_quota_fallback(&mut self, host: &str) {
        let next = self
            .remote
            .quotas
            .get_mut(host)
            .and_then(|c| c.pending_fallback.pop().map(|k| (k, c.fallback_force)));
        let Some((kind, force)) = next else {
            if let Some(entry) = self.remote.quotas.get_mut(host) {
                entry.refreshing = false;
            }
            return;
        };
        let Some(client) = self.remote.connected(host) else {
            if let Some(entry) = self.remote.quotas.get_mut(host) {
                entry.refreshing = false;
                entry.pending_fallback.clear();
            }
            return;
        };
        let pending = client.request(
            "quota.get",
            json!({ "provider": kind.slug(), "force": force }),
        );
        self.remote.asked.push((
            Asked::QuotaGet {
                host: host.to_string(),
            },
            pending,
        ));
    }

    fn apply_remote_quota_item(&mut self, host: &str, item: &Value) {
        let Some(parsed) = crate::headless::quota_from_json(item) else {
            return;
        };
        let entry = self.remote.quotas.entry(host.to_string()).or_default();
        match parsed.snapshot {
            Some(snap) => {
                entry.snapshots.insert(parsed.kind, snap);
            }
            None => {
                entry.snapshots.remove(&parsed.kind);
            }
        }
        if parsed.cooldowns.is_empty() {
            entry.cooldowns.remove(&parsed.kind);
        } else {
            entry.cooldowns.insert(parsed.kind, parsed.cooldowns);
        }
    }

    /// Clear a provider's rate-limit/quota cooldown on `host`.
    pub(crate) fn remote_clear_quota_cooldown(
        &mut self,
        host: &str,
        kind: crate::settings::LlmProviderKind,
    ) {
        if let Some(entry) = self.remote.quotas.get_mut(host) {
            entry.cooldowns.remove(&kind);
        }
        if let Some(client) = self.remote.connected(host) {
            let pending =
                client.request("quota.clear_cooldown", json!({ "provider": kind.slug() }));
            self.remote.asked.push((
                Asked::QuotaClearCooldown {
                    host: host.to_string(),
                },
                pending,
            ));
        }
    }

    /// Import workspaces saved in local `oxi` on `host` into this desktop's workspace list
    /// (prefixed with `ssh://<host>/...`) so connecting to a server immediately shows its
    /// projects, pins, and chats without adding every folder by hand.
    pub(crate) fn sync_remote_server_workspaces(&mut self, host: &str) {
        self.sync_remote_server_workspaces_inner(host, true);
    }

    #[cfg(test)]
    pub(crate) fn sync_remote_server_workspaces_in_memory(&mut self, host: &str) {
        self.sync_remote_server_workspaces_inner(host, false);
    }

    fn sync_remote_server_workspaces_inner(&mut self, host: &str, persist: bool) {
        let Some(cache) = self.remote.settings.get(host) else {
            return;
        };
        if cache.status != RemoteSettingsStatus::Ready {
            return;
        }
        let remote_workspaces = cache.current.workspaces.clone();
        let remote_pinned: HashSet<String> = cache
            .current
            .pinned_projects
            .iter()
            .filter(|p| !p.contains("://"))
            .map(|p| crate::remote::location(host, &crate::session_store::normalize_root(p)))
            .collect();
        let remote_last_active = cache
            .current
            .last_active_workspace_root_path
            .as_deref()
            .filter(|p| !p.contains("://"))
            .map(|p| crate::remote::location(host, &crate::session_store::normalize_root(p)));

        let mut added_indices = Vec::new();
        for entry in remote_workspaces {
            let trimmed = entry.root_path.trim();
            if trimmed.is_empty() || trimmed.contains("://") {
                continue;
            }
            let normalized = crate::session_store::normalize_root(trimmed);
            let root = crate::remote::location(host, &normalized);
            if self.remote.dismissed_roots.contains(&root)
                || self.conv.workspaces.iter().any(|w| w.root_path == root)
            {
                continue;
            }
            let pinned: Vec<String> = entry
                .pinned
                .iter()
                .map(|f| {
                    if crate::remote::is_remote(f) {
                        f.clone()
                    } else {
                        crate::remote::location(host, f)
                    }
                })
                .collect();
            let archived: Vec<String> = entry
                .archived
                .iter()
                .map(|f| {
                    if crate::remote::is_remote(f) {
                        f.clone()
                    } else {
                        crate::remote::location(host, f)
                    }
                })
                .collect();
            self.conv.workspaces.push(super::state::Workspace {
                root_path: root.clone(),
                sessions: placeholder_sessions(),
                active: 0,
                sidebar_folded: entry.folded,
                pinned,
                archived,
                folded_groups: entry.folded_groups,
                added_at: entry.added_at,
                worktree: None,
            });
            let wi = self.conv.workspaces.len() - 1;
            if remote_pinned.contains(&root) && !self.conv.settings.pinned_projects.contains(&root)
            {
                self.conv.settings.pinned_projects.push(root);
            }
            added_indices.push(wi);
        }

        if added_indices.is_empty() {
            return;
        }

        for wi in &added_indices {
            self.remote_list_chats(*wi);
        }

        // If the user is currently looking at this server and didn't have a workspace selected
        // on it yet, focus the server's last active project (or its first imported project).
        if self.conv.servers.active.host() == Some(host)
            && !self.workspace_on_active_server(self.conv.active_workspace)
        {
            let target_wi = remote_last_active
                .as_deref()
                .and_then(|root| {
                    self.conv
                        .workspaces
                        .iter()
                        .position(|w| w.root_path == root)
                })
                .or_else(|| added_indices.first().copied());
            if let Some(wi) = target_wi {
                if persist {
                    self.select_workspace(wi);
                } else {
                    let old_root = self.active_workspace().root_path.clone();
                    self.conv
                        .editor
                        .switch_worktree(&old_root, &self.conv.workspaces[wi].root_path);
                    self.conv.active_workspace = wi;
                }
            }
        }
        if persist {
            self.drop_scratch_workspace();
            self.sync_workspaces_to_settings();
        }
    }

    /// Send an RFC 7396 merge patch to `host` via `settings.set`. Returns false if offline.
    pub(crate) fn remote_save_settings_patch(
        &mut self,
        host: &str,
        patch: Value,
        before: crate::settings::AppSettings,
    ) -> bool {
        let Some(client) = self.remote.connected(host) else {
            return false;
        };
        let pending = client.request("settings.set", json!({"patch": patch}));
        if let Some(cache) = self.remote.settings.get_mut(host) {
            cache.saving = true;
        }
        self.remote.asked.push((
            Asked::SettingsSet {
                host: host.to_string(),
                before: Box::new(before),
            },
            pending,
        ));
        true
    }

    /// Send a secret update (`provider`/`key`, `github_token`, `image_gen_api_key`, or
    /// `mcp_server`) directly to `host`'s keychain.
    pub(crate) fn remote_set_secret(&mut self, host: &str, params: Value, label: &str) -> bool {
        let Some(client) = self.remote.connected(host) else {
            self.conv.settings_page.save_error = Some(format!(
                "Cannot save {label}: {} is offline.",
                self.conv.servers.display_name(host)
            ));
            return false;
        };
        let pending = client.request("settings.set_secret", params);
        self.remote.asked.push((
            Asked::SettingsSecret {
                host: host.to_string(),
                label: label.to_string(),
            },
            pending,
        ));
        true
    }

    /// The row of the chat whose session file is `file`.
    pub(super) fn key_for_file(&self, file: &str) -> Option<SessionKey> {
        self.conv.workspaces.iter().enumerate().find_map(|(wi, w)| {
            w.sessions
                .iter()
                .position(|s| s.session_file.as_deref() == Some(file))
                .map(|si| SessionKey {
                    workspace_idx: wi,
                    session_idx: si,
                })
        })
    }

    /// Workspaces showing folder `path` of `host`.
    fn workspaces_at(&self, host: &str, path: &str) -> Vec<usize> {
        let normalized = crate::session_store::normalize_root(path);
        (0..self.conv.workspaces.len())
            .filter(|&wi| {
                let root = &self.conv.workspaces[wi].root_path;
                if host == LOCAL_MACHINE {
                    !crate::remote::is_remote(root)
                        && crate::session_store::normalize_root(root) == normalized
                } else {
                    crate::remote::split(root).is_some_and(|(h, p)| h == host && p == path)
                }
            })
            .collect()
    }

    /// Handle what the connections delivered. Runs every frame, before the agent events.
    pub(crate) fn drain_remote(&mut self, ctx: &egui::Context) {
        self.drop_unused_remote_clients();
        let first_frame = {
            let mut slot = self.remote.ctx.lock().unwrap_or_else(|e| e.into_inner());
            let first = slot.is_none();
            if first {
                *slot = Some(ctx.clone());
            }
            first
        };
        // Check computer use at launch, not only when Settings opens: an update can leave oxi
        // without the Accessibility access the user gave an earlier version.
        if first_frame && self.conv.settings.computer_use {
            self.sync_computer_use(LOCAL_MACHINE, false);
        }
        while let Ok(note) = self.remote.notes_rx.try_recv() {
            match note {
                Note::State { host, state } => self.on_remote_state(&host, state),
                Note::Server {
                    host,
                    method,
                    params,
                } => self.on_remote_notification(&host, &method, &params),
                Note::Resync { host, chat, result } => {
                    let file = daemon_location(&host, &chat);
                    if let Some(key) = self.key_for_file(&file) {
                        self.apply_remote_snapshot(key, &result);
                        // An approval may have arrived or been resolved from another
                        // client while this one was offline.
                        let run = self.run_state_mut(key);
                        run.pending_approval = snapshot_approval(&result);
                        run.remote_steer_available =
                            result["steer_available"].as_bool().unwrap_or(false);
                        run.last_event_at = Some(std::time::Instant::now());
                        run.stream_retrying = None;
                    }
                }
            }
            ctx.request_repaint();
        }
        let asked = std::mem::take(&mut self.remote.asked);
        for (what, pending) in asked {
            match pending.try_recv() {
                Ok(result) => {
                    self.on_remote_answer(what, result);
                    ctx.request_repaint();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.remote.asked.push((what, pending))
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => match what {
                    Asked::QuotaList { host, .. } | Asked::QuotaGet { host } => {
                        if let Some(cache) = self.remote.quotas.get_mut(&host) {
                            cache.refreshing = false;
                            cache.pending_fallback.clear();
                        }
                    }
                    Asked::AssistantForm(id) => {
                        self.on_assistant_form_saved(id, Err("The connection was closed".into()));
                    }
                    _ => {}
                },
            }
        }
        self.tick_hub(ctx);
        self.drain_remote_admin(ctx);
    }

    fn on_remote_state(&mut self, host: &str, state: ConnState) {
        let is_local = host == LOCAL_MACHINE;
        if !is_local {
            if let Some(dialog) = self.remote.dialog.as_mut()
                && dialog.connected_host.as_deref() == Some(host)
            {
                match &state {
                    ConnState::Connected => {
                        if dialog.pending.is_none() {
                            let path = dialog.current_path();
                            self.remote_browse(&path);
                        }
                    }
                    ConnState::Failed(_) | ConnState::Connecting => {
                        dialog.pending = None;
                        dialog.error = None;
                    }
                }
            }
            self.on_remote_admin_state(host, &state);
            // When a remote server finishes connecting, always load its settings so both
            // Server Settings and remote chat/workspace views mirror the server's local oxi config.
            match &state {
                ConnState::Connected => {
                    if let Some(q) = self.remote.quotas.get_mut(host) {
                        q.list_unsupported = false;
                        q.refreshing = false;
                        q.pending_fallback.clear();
                        q.last_requested = None;
                    }
                    let is_dirty = self
                        .remote
                        .settings
                        .get(host)
                        .is_some_and(RemoteSettingsCache::is_dirty);
                    if !is_dirty {
                        self.remote_fetch_settings(host);
                    }
                }
                ConnState::Failed(err) => {
                    if let Some(q) = self.remote.quotas.get_mut(host) {
                        q.refreshing = false;
                        q.pending_fallback.clear();
                    }
                    if self.browser_tabs.remote.subscribed_host.as_deref() == Some(host) {
                        self.browser_tabs.remote.subscribed_host = None;
                    }
                    if let Some(cache) = self.remote.settings.get_mut(host) {
                        cache.fetching = false;
                        if cache.status != RemoteSettingsStatus::Ready {
                            cache.status = RemoteSettingsStatus::Failed(err.clone());
                        }
                    }
                }
                ConnState::Connecting => {}
            }
        }
        if state != ConnState::Connected {
            return;
        }
        self.remote.assistant_errors.remove(host);
        self.remote_fetch_assistant(host);
        self.remote.load_failed.retain(|f| {
            if is_local {
                crate::remote::is_remote(f)
            } else {
                crate::remote::host_of(f) != Some(host)
            }
        });
        if !self.remote.was_connected.insert(host.to_string()) {
            // Back after a drop: what was read before may be out of date. Idle chats are read
            // again when shown (the open one right away); followed turns re-attach themselves.
            for wi in 0..self.conv.workspaces.len() {
                if self.daemon_host_of_workspace(wi) != Some(host) {
                    continue;
                }
                for si in 0..self.conv.workspaces[wi].sessions.len() {
                    let key = self.session_key(wi, si);
                    let session = self.session_by_key(key);
                    if session.session_file.is_some()
                        && session.messages_loaded
                        && !self.chat_is_busy(key)
                    {
                        self.session_mut_by_key(key).messages_loaded = false;
                    }
                }
            }
            self.ensure_active_session_loaded();
        }
        self.remote_fetch_delegations(host);
        for wi in 0..self.conv.workspaces.len() {
            if self.daemon_host_of_workspace(wi) == Some(host) {
                self.remote_list_chats(wi);
            }
        }
    }

    fn on_remote_notification(&mut self, host: &str, method: &str, params: &Value) {
        let chat = params["chat"].as_str().unwrap_or_default();
        let file = daemon_location(host, chat);
        if method == "settings_changed" {
            self.adopt_assistant_settings(host, params);
        }
        if self.on_assistant_notification(host, method, params) {
            self.remote.assistant_errors.remove(host);
            self.remote_fetch_assistant(host);
            if method == "assistant_context"
                && let Some(wi) = self.assistant_workspace_on(host)
            {
                self.remote_list_chats(wi);
            }
        }
        match method {
            "chats_changed" => {
                let root = str_of(params, "root");
                for wi in self.workspaces_at(host, &root) {
                    self.remote_list_chats(wi);
                }
            }
            "config" => {
                if let Some(key) = self.key_for_file(&file)
                    && let Ok(config) = serde_json::from_value(params["session_config"].clone())
                {
                    let session = self.session_mut_by_key(key);
                    session.config = Some(config);
                    session.wire_cache = None;
                    if key == self.active_session_key() {
                        self.restore_active_session_config();
                    }
                }
            }
            "agent_options" => self.show_remote_agent_options(&file, &params["options"]),
            "title" => {
                if let Some(key) = self.key_for_file(&file)
                    && let Some(title) = params["title"].as_str()
                {
                    self.session_mut_by_key(key).title = title.to_string();
                }
            }
            "chat_removed" => {
                if let Some(key) = self.key_for_file(&file)
                    && key.session_idx != self.conv.workspaces[key.workspace_idx].active
                    && !self.chat_is_busy(key)
                    && self.session_rows_can_shift(key.workspace_idx)
                {
                    self.remove_session_row(key.workspace_idx, key.session_idx);
                }
            }
            // Another client changed or runs the chat: read it again, following its turn.
            "chat_reloaded" | "turn" | "agent_event" => {
                if method == "turn"
                    && host != LOCAL_MACHINE
                    && params["running"].as_bool() == Some(false)
                    && let Some(q) = self.remote.quotas.get_mut(host)
                {
                    q.last_requested = None;
                }
                let running = method != "chat_reloaded"
                    && (method == "agent_event" || params["running"].as_bool() == Some(true));
                if let Some(key) = self.key_for_file(&file)
                    && self.session_by_key(key).messages_loaded
                    && !self.chat_is_busy(key)
                    && (running || method == "chat_reloaded")
                    && !self.remote.loading.contains(&file)
                {
                    let follows = self
                        .remote
                        .clients
                        .get(host)
                        .is_some_and(|c| c.follows(chat));
                    if !follows {
                        self.remote_load_session(key);
                    }
                }
            }
            "delegations" => {
                let parent = str_of(params, "parent");
                if !parent.is_empty() {
                    self.remote
                        .delegations
                        .retain(|d| !(d.host == host && d.parent == parent));
                    if let Some(tasks) = params["tasks"].as_array() {
                        for item in tasks {
                            if let Some(row) = DaemonDelegationRow::from_wire(host, item) {
                                self.remote.delegations.push(row);
                            }
                        }
                    }
                }
            }
            "worktree_added" => {
                let path = str_of(params, "path");
                if !path.is_empty() {
                    let loc = daemon_location(host, &path);
                    if !self.conv.workspaces.iter().any(|w| w.root_path == loc) {
                        if host == LOCAL_MACHINE {
                            self.add_background_worktree(std::path::Path::new(&path));
                        } else {
                            self.conv.workspaces.push(super::state::Workspace {
                                root_path: loc,
                                sessions: placeholder_sessions(),
                                active: 0,
                                sidebar_folded: false,
                                pinned: Vec::new(),
                                archived: Vec::new(),
                                folded_groups: Vec::new(),
                                added_at: Some(crate::settings::unix_now()),
                                worktree: None,
                            });
                            let wi = self.conv.workspaces.len() - 1;
                            self.remote_list_chats(wi);
                        }
                    }
                }
            }
            "worktree_removed" => {
                let path = str_of(params, "path");
                if !path.is_empty() {
                    let loc = daemon_location(host, &path);
                    if let Some(wi) = self.conv.workspaces.iter().position(|w| w.root_path == loc) {
                        self.delete_workspace_removed_elsewhere(wi);
                    }
                    // Not removed while a chat in it still runs: look again next frame, which
                    // hides it until it can go.
                    self.conv.sidebar.vanished_check = None;
                    self.request(crate::git::GitOp::Refresh);
                    self.conv.explorer.cache.invalidate();
                }
            }
            // The assistant or a phone removed a project on that server.
            "workspace_removed" => {
                let path = str_of(params, "path");
                if !path.is_empty() {
                    let loc = daemon_location(host, &path);
                    self.on_workspace_removed(&loc, host == LOCAL_MACHINE);
                }
            }
            // The assistant registered a project here (`create_project`).
            "workspace_added" if host == LOCAL_MACHINE => {
                let path = str_of(params, "path");
                if !path.is_empty() {
                    self.on_workspace_added(&path);
                }
            }
            "delegation_notice" => {
                if let Some(text) = params["text"].as_str()
                    && !text.is_empty()
                {
                    self.notify_composer(text);
                }
            }
            "browser_activity" => {
                if let Some(label) = params["label"].as_str()
                    && !label.is_empty()
                {
                    let entry = self.remote.browser.entry(host.to_string()).or_default();
                    entry.state.agent_activity = Some(label.to_string());
                    entry.activity_at = Some(std::time::Instant::now());
                    self.reveal_remote_browser_for_activity(host);
                }
            }
            "browser_state" => {
                if let Ok(state) = serde_json::from_value(params["state"].clone()) {
                    let entry = self.remote.browser.entry(host.to_string()).or_default();
                    entry.unsupported = false;
                    entry.apply_state(state);
                }
            }
            "browser_frame" => {
                if let Some(b64) = params["jpeg_b64"].as_str() {
                    let seq = params["seq"].as_u64().unwrap_or(0);
                    self.queue_remote_browser_frame_decode(host, seq, b64);
                }
            }
            "settings_changed" if host != LOCAL_MACHINE => {
                let (saving, dirty) = self
                    .remote
                    .settings
                    .get(host)
                    .map(|c| (c.saving, c.is_dirty()))
                    .unwrap_or((false, false));
                if saving {
                    // Our own save triggered this broadcast; the reply updates the cache.
                } else if dirty {
                    if let Some(cache) = self.remote.settings.get_mut(host) {
                        cache.stale = true;
                    }
                } else {
                    self.remote_fetch_settings(host);
                }
            }
            _ => {}
        }
    }

    fn on_remote_answer(&mut self, asked: Asked, result: Result<Value, String>) {
        match asked {
            Asked::Assistant { host } => self.on_assistant_answer(host, result),
            Asked::ComputerUse { host } => {
                self.remote
                    .computer_use
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(host, result);
            }
            Asked::SettingsGet { host } => {
                let mut ok = false;
                let mut should_probe_cli = false;
                {
                    let entry = self
                        .remote
                        .settings
                        .entry(host.clone())
                        .or_insert_with(RemoteSettingsCache::loading);
                    entry.fetching = false;
                    match result {
                        Ok(snapshot) => {
                            if let Err(e) = entry.apply_snapshot(&snapshot) {
                                entry.status = RemoteSettingsStatus::Failed(e);
                            } else {
                                ok = true;
                                should_probe_cli = self.conv.settings_page.open
                                    && self.conv.settings_page.scope.remote_host()
                                        == Some(host.as_str())
                                    && !entry.cli_probing
                                    && entry.cli_checked_at.is_none()
                                    && !entry.cli_unsupported;
                            }
                        }
                        Err(e) => {
                            if entry.status != RemoteSettingsStatus::Ready {
                                entry.status = RemoteSettingsStatus::Failed(e);
                            }
                        }
                    }
                }
                if ok {
                    self.sync_remote_server_workspaces(&host);
                    // If the active chat is a fresh unsaved chat on this host, adopt the
                    // server's default provider/model now that its settings have arrived.
                    let key = self.active_session_key();
                    if crate::remote::host_of(&self.conv.workspaces[key.workspace_idx].root_path)
                        == Some(host.as_str())
                        && self.session_by_key(key).session_file.is_none()
                        && self.session_by_key(key).messages.is_empty()
                    {
                        self.session_mut_by_key(key).config = None;
                        self.restore_active_session_config();
                    }
                    if self.active_remote_host() == Some(host.as_str()) {
                        self.remote_refresh_quota(&host, false);
                    }
                }
                if should_probe_cli {
                    self.remote_probe_cli_agents(&host);
                }
            }
            Asked::CliStatus { host } => {
                if let Some(cache) = self.remote.settings.get_mut(&host) {
                    cache.cli_probing = false;
                    cache.cli_checked_at = Some(std::time::Instant::now());
                    match result {
                        Ok(val) => {
                            cache.cli_unsupported = false;
                            if let Some(arr) = val["probes"].as_array() {
                                cache.cli_probes.clear();
                                for item in arr {
                                    if let Some(probe) =
                                        crate::headless::settings_api::cli_probe_from_json(item)
                                    {
                                        cache.cli_probes.insert(probe.kind, probe);
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            if e.contains("unknown method") {
                                cache.cli_unsupported = true;
                            }
                        }
                    }
                }
            }
            Asked::SettingsSet { host, before } => {
                if let Some(cache) = self.remote.settings.get_mut(&host) {
                    cache.saving = false;
                    match result {
                        Ok(snapshot) => {
                            cache.update_meta_from_snapshot(&snapshot);
                            if let Some(q) = self.remote.quotas.get_mut(&host) {
                                q.last_requested = None;
                            }
                            if self.conv.settings_page.scope.remote_host() == Some(host.as_str()) {
                                self.conv.settings_page.save_error = None;
                            }
                        }
                        Err(e) => {
                            // Roll back original so the tab shows dirty again and autosave/retry works.
                            cache.original = *before;
                            if self.conv.settings_page.scope.remote_host() == Some(host.as_str()) {
                                self.conv.settings_page.save_error = Some(format!(
                                    "Couldn't save to {}: {e}",
                                    self.conv.servers.display_name(&host)
                                ));
                                self.conv.settings_page.save_failed_at =
                                    self.conv.settings_page.last_input_at;
                            }
                        }
                    }
                }
            }
            Asked::SettingsSecret { host, label } => match result {
                Ok(snapshot) => {
                    if let Some(cache) = self.remote.settings.get_mut(&host) {
                        cache.update_meta_from_snapshot(&snapshot);
                    }
                    if let Some(q) = self.remote.quotas.get_mut(&host) {
                        q.last_requested = None;
                    }
                    if self.conv.settings_page.scope.remote_host() == Some(host.as_str()) {
                        self.conv.settings_page.save_error = None;
                    }
                    if let Some(ctx) = self
                        .remote
                        .ctx
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                    {
                        crate::ui::chrome::show_toast(
                            ctx,
                            format!("Saved {label} on {}", self.conv.servers.display_name(&host)),
                        );
                    }
                }
                Err(e) => {
                    if self.conv.settings_page.scope.remote_host() == Some(host.as_str()) {
                        self.conv.settings_page.save_error = Some(format!(
                            "Couldn't save {label} on {}: {}",
                            self.conv.servers.display_name(&host),
                            super::remote_admin::secret_error_text(&e.to_string())
                        ));
                    }
                }
            },
            Asked::QuotaList { host, force } => match result {
                Ok(val) => {
                    if let Some(cache) = self.remote.quotas.get_mut(&host) {
                        cache.refreshing = false;
                        cache.list_unsupported = false;
                    }
                    if let Some(arr) = val["quotas"].as_array() {
                        for item in arr {
                            self.apply_remote_quota_item(&host, item);
                        }
                    }
                }
                Err(e) if e.contains("unknown method") => {
                    self.remote
                        .quotas
                        .entry(host.clone())
                        .or_default()
                        .list_unsupported = true;
                    self.start_remote_quota_fallback(&host, force);
                }
                Err(_) => {
                    if let Some(cache) = self.remote.quotas.get_mut(&host) {
                        cache.refreshing = false;
                    }
                }
            },
            Asked::QuotaGet { host } => {
                if let Ok(val) = result {
                    self.apply_remote_quota_item(&host, &val);
                }
                self.advance_remote_quota_fallback(&host);
            }
            Asked::QuotaClearCooldown { .. } => {}
            Asked::List { root } => {
                self.remote.listing.remove(&root);
                match result {
                    Ok(chats) => self.apply_remote_list(&root, &chats),
                    Err(e) => log::warn!("remote: listing chats of {root}: {e}"),
                }
                if self.remote.relist.remove(&root)
                    && let Some(wi) = self
                        .conv
                        .workspaces
                        .iter()
                        .position(|w| w.root_path == root)
                {
                    self.remote_list_chats(wi);
                }
            }
            Asked::Load { file, rx } => {
                self.remote.loading.remove(&file);
                let Some(key) = self.key_for_file(&file) else {
                    return;
                };
                match result {
                    Ok(snapshot) => {
                        // A prompt sent meanwhile owns the chat now.
                        if self.run_state(key).is_some_and(|r| r.agent_rx.is_some()) {
                            return;
                        }
                        self.apply_remote_snapshot(key, &snapshot);
                        if snapshot["running"].as_bool() == Some(true) {
                            self.follow_remote_turn(key, &snapshot, rx);
                        }
                        if key == self.active_session_key()
                            && self.is_assistant_workspace(key.workspace_idx)
                        {
                            self.maybe_preload_previous_chapter();
                        }
                    }
                    Err(e) => {
                        self.remote.load_failed.insert(file);
                        self.run_state_mut(key).stream_error =
                            Some(format!("Could not open the chat: {e}"));
                    }
                }
            }
            Asked::Turn {
                cancel,
                host,
                key,
                text,
            } => {
                let value = match result {
                    Ok(value) => value,
                    Err(e) => {
                        // The run got a failed `Finished` from the client already. The server
                        // never took the prompt: put it back so nothing typed is lost (a resend
                        // reuses the request id, so it cannot run twice).
                        self.restore_unsent_prompt(key, &text, &e);
                        return;
                    }
                };
                let Some(key) = self.flow.sessions.iter().find_map(|(key, run)| {
                    run.cancel_agent
                        .as_ref()
                        .is_some_and(|c| Arc::ptr_eq(c, &cancel))
                        .then_some(*key)
                }) else {
                    return;
                };
                let file = daemon_location(&host, &str_of(&value, "chat"));
                let new_chat = self.session_by_key(key).session_file.is_none();
                let previous_acp_key = new_chat.then(|| self.acp_session_key(key));
                {
                    let session = self.session_mut_by_key(key);
                    session.session_file = Some(file);
                    if let Some(title) = value["title"].as_str().filter(|t| !t.is_empty()) {
                        session.title = title.to_string();
                    }
                    // The prompt as the server stored it (its @mentions expanded).
                    if let Some(index) = value["user_index"].as_u64().map(|i| i as usize)
                        && let Some(stored) = protocol::messages_from_json(&value["user"]).pop()
                        && session
                            .messages
                            .get(index)
                            .is_some_and(|m| m.role == MsgRole::User)
                    {
                        session.messages[index] = stored;
                    }
                }
                if let Some(old_key) = previous_acp_key {
                    let new_key = self.acp_session_key(key);
                    if old_key != new_key {
                        crate::agent::acp::config_options::transfer(&old_key, &new_key);
                    }
                }
                if new_chat && key == self.active_session_key() {
                    self.persist_active_session_selection();
                }
            }
            Asked::Reconcile { file, from } => {
                let (Some(key), Ok(value)) = (self.key_for_file(&file), result) else {
                    return;
                };
                if self.chat_is_busy(key) {
                    return;
                }
                let count = value["count"].as_u64().unwrap_or(0) as usize;
                let session = self.session_mut_by_key(key);
                session.delegated =
                    serde_json::from_value(value["delegated"].clone()).unwrap_or_default();
                if let Some(title) = value["title"].as_str().filter(|t| !t.is_empty()) {
                    session.title = title.to_string();
                }
                if count == session.messages.len() && from <= count {
                    let tail = protocol::messages_from_json(&value["messages"]);
                    if from + tail.len() == count {
                        session.messages.truncate(from);
                        session.messages.extend(tail);
                    }
                } else {
                    // Something else happened to the chat too; read all of it again.
                    self.remote_load_session(key);
                }
            }
            Asked::DelegationsList { host } => {
                if let Ok(value) = result {
                    self.remote.delegations.retain(|d| d.host != host);
                    if let Some(tasks) = value["tasks"].as_array() {
                        for item in tasks {
                            if let Some(row) = DaemonDelegationRow::from_wire(&host, item) {
                                self.remote.delegations.push(row);
                            }
                        }
                    }
                }
            }
            Asked::Unsteer { file, index } => {
                if let Ok(value) = result
                    && value["removed"].as_bool() == Some(true)
                    && let Some(key) = self.key_for_file(&file)
                {
                    let run = self.run_state_mut(key);
                    if index < run.steer_pending.len() {
                        let text = run.steer_pending.remove(index);
                        run.queued.push_front(super::compaction::QueuedSend {
                            text,
                            images: Vec::new(),
                            texts: Vec::new(),
                        });
                    }
                }
            }
            Asked::ArchivedChapter {
                active_file,
                link,
                host,
            } => {
                // The chat may have moved behind another tab, or closed, since it asked.
                let Some(history) = self
                    .conv
                    .transcripts
                    .iter_mut()
                    .map(|transcript| &mut transcript.chapter_history)
                    .find(|history| history.active_file.as_deref() == Some(active_file.as_str()))
                else {
                    return;
                };
                if history.loading_prev.as_deref() == Some(link.id.as_str()) {
                    history.loading_prev = None;
                }
                match result {
                    Ok(snapshot) => {
                        let previous_chapter =
                            parse_chapter_link(&snapshot["previous_chapter"], &host);
                        let messages = protocol::messages_from_json(&snapshot["messages"]);
                        history.prepend(super::state::ArchivedChapter {
                            id: link.id,
                            rotated_at: link.rotated_at,
                            messages,
                            previous_chapter,
                        });
                    }
                    Err(e) => {
                        log::warn!(
                            "assistant: could not load archived chapter {}: {e}",
                            link.id
                        );
                        history.failed.insert(link.id);
                    }
                }
            }
            Asked::BrowserState { host } => match result {
                Ok(val) => {
                    let entry = self.remote.browser.entry(host.clone()).or_default();
                    entry.unsupported = false;
                    if let Ok(state) = serde_json::from_value(val["state"].clone()) {
                        entry.apply_state(state);
                    }
                    if let Some(b64) = val["jpeg_b64"].as_str() {
                        let seq = val["frame_seq"].as_u64().unwrap_or(entry.state.frame_seq);
                        self.queue_remote_browser_frame_decode(&host, seq, b64);
                    }
                    if let Some(msg) = val["message"].as_str()
                        && !msg.is_empty()
                    {
                        self.browser_tabs.remote.notify(msg.to_string());
                    }
                }
                Err(e) => {
                    let entry = self.remote.browser.entry(host).or_default();
                    if e.contains("unknown method") {
                        entry.unsupported = true;
                    } else {
                        entry.state.last_error = Some(e);
                    }
                }
            },
            Asked::RemoveProject { root, agreed } => match result {
                Ok(_) => self.on_project_trashed(&root, agreed),
                Err(e) => self.conv.sidebar.notice = Some(format!("Could not remove project: {e}")),
            },
            Asked::AssistantForm(id) => self.on_assistant_form_saved(id, result),
            Asked::Action(what) => {
                if let Err(e) = result {
                    self.conv.sidebar.notice = Some(format!("{what}: {e}"));
                }
            }
        }
    }

    /// Whether `host`'s `server.info` advertises `remote-browser-1` (`None` while connecting).
    pub(crate) fn remote_browser_supported(&self, host: &str) -> Option<bool> {
        if self.remote.browser.get(host).is_some_and(|c| c.unsupported) {
            return Some(false);
        }
        let info = self.remote_server_info(host)?;
        Some(super::remote_admin::has_feature(
            &info,
            protocol::REMOTE_BROWSER_FEATURE,
        ))
    }

    pub(crate) fn remote_browser_subscribe(&mut self, host: &str, width: u32, height: u32) {
        let Some(client) = self.remote.connected(host) else {
            return;
        };
        let pending = client.request(
            "browser.subscribe",
            json!({ "width": width, "height": height }),
        );
        self.remote.asked.push((
            Asked::BrowserState {
                host: host.to_string(),
            },
            pending,
        ));
    }

    pub(crate) fn remote_browser_unsubscribe(&mut self, host: &str) {
        if let Some(client) = self.remote.connected(host) {
            client.notify("browser.unsubscribe", json!({}));
        }
    }

    pub(crate) fn remote_browser_action(&mut self, host: &str, params: Value) {
        let Some(client) = self.remote.connected(host) else {
            self.remote
                .browser
                .entry(host.to_string())
                .or_default()
                .state
                .last_error = Some(format!("Not connected to {host}"));
            return;
        };
        let pending = client.request("browser.action", params);
        self.remote.asked.push((
            Asked::BrowserState {
                host: host.to_string(),
            },
            pending,
        ));
    }

    fn queue_remote_browser_frame_decode(&mut self, host: &str, seq: u64, jpeg_b64: &str) {
        let entry = self.remote.browser.entry(host.to_string()).or_default();
        if seq > 0 && seq <= entry.decoded_seq {
            return;
        }
        let slot = Arc::clone(&entry.frame_slot);
        let ctx_slot = Arc::clone(&self.remote.ctx);
        let b64 = jpeg_b64.to_string();
        if let Ok(rt) = crate::runtime::runtime() {
            rt.spawn(async move {
                let decoded = tokio::task::spawn_blocking(move || {
                    use base64::Engine as _;
                    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
                    crate::browser::decode_frame(&bytes)
                })
                .await
                .ok()
                .flatten();
                if let Some(frame) = decoded {
                    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
                    let replace = guard.as_ref().is_none_or(|(prev, _)| seq >= *prev);
                    if replace {
                        *guard = Some((seq, Arc::new(frame)));
                    }
                    drop(guard);
                    if let Some(ctx) = ctx_slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                        ctx.request_repaint();
                    }
                }
            });
        }
    }

    /// Hang up on hosts that have no active lease (workspace, active server, open settings,
    /// connect dialog, or pending settings RPC).
    fn drop_unused_remote_clients(&mut self) {
        if self.remote.clients.is_empty() {
            return;
        }
        let mut in_use: HashSet<&str> = self
            .conv
            .workspaces
            .iter()
            .filter_map(|w| crate::remote::host_of(&w.root_path))
            .chain(
                self.remote
                    .dialog
                    .as_ref()
                    .and_then(|d| d.connected_host.as_deref()),
            )
            .collect();
        if let Some(host) = self.conv.servers.active.host() {
            in_use.insert(host);
        }
        if let Some(hub_host) = self.conv.settings.assistant_hub_host() {
            in_use.insert(hub_host);
        }
        if self.conv.settings_page.open
            && let Some(host) = self.conv.settings_page.scope.remote_host()
        {
            in_use.insert(host);
        }
        if self.uses_local_daemon() {
            in_use.insert(LOCAL_MACHINE);
        }
        in_use.extend(
            self.remote
                .hub
                .task_target
                .as_deref()
                .map(|h| if h == "local" { LOCAL_MACHINE } else { h }),
        );
        in_use.extend(
            self.conv
                .settings
                .assistant_hosts
                .iter()
                .map(|h| h.as_str()),
        );
        in_use.extend(self.conv.settings.assistant_cron_retiring.as_deref());
        in_use.extend(self.remote.admin.hosts_in_use());
        for (asked, _) in &self.remote.asked {
            match asked {
                Asked::SettingsGet { host }
                | Asked::SettingsSet { host, .. }
                | Asked::SettingsSecret { host, .. }
                | Asked::CliStatus { host }
                | Asked::QuotaList { host, .. }
                | Asked::QuotaGet { host }
                | Asked::QuotaClearCooldown { host }
                | Asked::ComputerUse { host }
                | Asked::DelegationsList { host }
                | Asked::Assistant { host }
                | Asked::ArchivedChapter { host, .. }
                | Asked::BrowserState { host }
                | Asked::Turn { host, .. } => {
                    in_use.insert(host.as_str());
                }
                _ => {}
            }
        }
        if self
            .remote
            .clients
            .keys()
            .all(|h| in_use.contains(h.as_str()))
        {
            return;
        }
        let unused: Vec<String> = self
            .remote
            .clients
            .keys()
            .filter(|h| !in_use.contains(h.as_str()))
            .cloned()
            .collect();
        for host in unused {
            self.remote.clients.remove(&host);
        }
    }

    /// Ask for workspace `wi`'s chats (once at a time; asked again after if more changed).
    pub(crate) fn remote_list_chats(&mut self, wi: usize) {
        let root = self.conv.workspaces[wi].root_path.clone();
        let Some((host, path)) = self.daemon_split_path(&root) else {
            return;
        };
        if self.remote.listing.contains(&root) {
            self.remote.relist.insert(root);
            return;
        }
        let Some(client) = self.remote.connected(&host) else {
            return;
        };
        let pending = client.request("chats.list", json!({"root": path}));
        self.remote.listing.insert(root.clone());
        self.remote.asked.push((Asked::List { root }, pending));
    }

    /// Bring workspace `root`'s rows in line with the server's chat list.
    fn apply_remote_list(&mut self, root: &str, chats: &Value) {
        self.merge_remote_list(root, chats);
        self.open_awaited_chat();
    }

    fn merge_remote_list(&mut self, root: &str, chats: &Value) {
        let Some(wi) = self
            .conv
            .workspaces
            .iter()
            .position(|w| w.root_path == root)
        else {
            return;
        };
        let Some(host) = self.daemon_host_of_workspace(wi).map(str::to_string) else {
            return;
        };
        let mut listed: Vec<(String, Value)> = chats
            .as_array()
            .map(|chats| {
                chats
                    .iter()
                    .map(|c| (daemon_location(&host, &str_of(c, "id")), c.clone()))
                    // Of a removed work tree whose workspace stays for its unsaved work.
                    .filter(|(file, _)| {
                        self.key_for_file(file)
                            .is_none_or(|key| key.workspace_idx == wi)
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (file, chat) in &listed {
            if chat["removed_worktree"].is_string() {
                let agreed = self.conv.removed_worktree_chats.entry(file.clone());
                *agreed.or_default() |= chat["continued"].as_bool().unwrap_or(false);
            }
        }
        listed.sort_by_key(|(_, c)| std::cmp::Reverse(c["modified"].as_u64().unwrap_or(0)));
        let session_from = |file: &str, chat: &Value| {
            let mut session = Self::blank_session(str_of(chat, "title"));
            session.session_file = Some(file.to_string());
            session.messages_loaded = false;
            session.modified = modified_from(chat);
            session
        };

        // First answer: the workspace shows only the placeholder chat it was opened with. With a
        // draft it is a new chat like any other, and stays.
        let first_answer = !self.layouts.is_loaded(&self.layout_root(wi));
        let only_placeholder = {
            let sessions = &self.conv.workspaces[wi].sessions;
            sessions
                .iter()
                .all(|s| s.session_file.is_none() && s.messages.is_empty())
                && sessions.len() <= 1
                && self.new_chats_with_draft(wi).is_empty()
        };
        if only_placeholder {
            if listed.is_empty() {
                self.layout_chats_changed(wi);
                return;
            }
            if !self.session_rows_can_shift(wi) {
                self.remote.relist.insert(root.to_string());
                return;
            }
            let sessions: Vec<Session> = listed
                .iter()
                .map(|(file, chat)| session_from(file, chat))
                .collect();
            let remembered = self.conv.settings.last_active_session_file.clone();
            let workspace = &mut self.conv.workspaces[wi];
            workspace.sessions = sessions;
            workspace.active = remembered
                .and_then(|f| {
                    workspace
                        .sessions
                        .iter()
                        .position(|s| s.session_file.as_deref() == Some(f.as_str()))
                })
                .unwrap_or(0);
            self.shift_session_rows(wi, |_| None);
            // The first list: the worktree's saved tabs are reconciled, or it is migrated.
            self.layout_chats_changed(wi);
            if wi == self.conv.active_workspace {
                self.ensure_active_session_loaded();
                self.restore_active_session_config();
            }
            self.follow_listed_turns(&listed);
            return;
        }

        let on_server: HashSet<&str> = listed.iter().map(|(f, _)| f.as_str()).collect();
        let active = self.conv.workspaces[wi].active;
        let removed: Vec<usize> = self.conv.workspaces[wi]
            .sessions
            .iter()
            .enumerate()
            .filter(|(si, s)| {
                *si != active
                    && s.session_file
                        .as_deref()
                        .is_some_and(|f| !on_server.contains(f))
            })
            .map(|(si, _)| si)
            .filter(|&si| !self.chat_is_busy(self.session_key(wi, si)))
            .collect();
        let known: HashSet<String> = self.conv.workspaces[wi]
            .sessions
            .iter()
            .filter_map(|s| s.session_file.clone())
            .collect();
        let added: Vec<&(String, Value)> = listed
            .iter()
            .rev()
            .filter(|(f, _)| !known.contains(f))
            .collect();
        if (!removed.is_empty() || !added.is_empty()) && !self.session_rows_can_shift(wi) {
            self.remote.relist.insert(root.to_string());
            return;
        }
        for &si in removed.iter().rev() {
            self.remove_session_row(wi, si);
        }
        for (file, chat) in added {
            self.insert_session_row(wi, session_from(file, chat));
        }
        self.layout_chats_changed(wi);
        if first_answer {
            // The saved tabs that just loaded can't include them.
            for si in self.new_chats_with_draft(wi) {
                self.open_chat_tab(wi, si, Place::Active);
            }
        }
        // Titles, ages, and background-tool status of the chats both sides know.
        for (file, chat) in &listed {
            if let Some(key) = self.key_for_file(file) {
                let renaming = self.conv.sidebar.renaming_session
                    == Some((key.workspace_idx, key.session_idx));
                let busy = self.chat_is_busy(key);
                let session = self.session_mut_by_key(key);
                if !renaming && !busy {
                    session.title = str_of(chat, "title");
                }
                session.modified = modified_from(chat);
                let bg = chat["background_tools"].as_bool().unwrap_or(false);
                if bg || self.flow.sessions.contains_key(&key) {
                    self.run_state_mut(key).remote_background_tools = bg;
                }
            }
        }
        self.follow_listed_turns(&listed);
        if self.is_assistant_workspace(wi) {
            self.try_switch_assistant_chapter(&host);
        }
    }

    /// The rows of workspace `wi`'s unsent chats that hold a draft, the active one last.
    fn new_chats_with_draft(&self, wi: usize) -> Vec<usize> {
        let ws = &self.conv.workspaces[wi];
        let new = (0..ws.sessions.len()).filter(|&si| ws.sessions[si].session_file.is_none());
        let mut drafts: Vec<usize> = new
            .filter(|&si| self.chat_has_draft(self.session_key(wi, si)))
            .collect();
        drafts.sort_by_key(|&si| si == ws.active);
        drafts
    }

    // After relaunch the selected chat may be idle while another needs approval.
    // Attach only to running chats, keeping the rest lazy.
    fn follow_listed_turns(&mut self, listed: &[(String, Value)]) {
        for (file, chat) in listed {
            if chat["running"] == true
                && let Some(key) = self.key_for_file(file)
                && !self.chat_is_busy(key)
            {
                self.remote_load_session(key);
            }
        }
    }

    /// Ask for a daemon-backed chat's transcript (and follow its turn if one runs).
    pub(crate) fn remote_load_session(&mut self, key: SessionKey) {
        let Some(file) = self.session_by_key(key).session_file.clone() else {
            return;
        };
        let Some((host, chat)) = self.daemon_split_path(&file) else {
            return;
        };
        if self.remote.loading.contains(&file) || self.remote.load_failed.contains(&file) {
            return;
        }
        let root = self.conv.workspaces[key.workspace_idx].root_path.clone();
        let root_path = crate::remote::path_of(&root).to_string();
        let Some(client) = self.remote.connected(&host) else {
            return;
        };
        let (pending, rx) = client.attach(&root_path, &chat);
        self.remote.loading.insert(file.clone());
        self.remote.asked.push((Asked::Load { file, rx }, pending));
    }

    /// Replace `key`'s copy with the server's snapshot (`chat.get` from message 0).
    fn apply_remote_snapshot(&mut self, key: SessionKey, snapshot: &Value) {
        let mut messages = protocol::messages_from_json(&snapshot["messages"]);
        let streaming = snapshot["streaming"].as_bool() == Some(true);
        if streaming && let Some(last) = messages.last_mut() {
            if last.role == MsgRole::Assistant {
                last.streaming = true;
                last.started_at = Some(std::time::Instant::now());
                last.worked_duration = None;
            } else {
                messages.push(crate::model::ChatMessage::streaming_assistant(None));
            }
        } else if streaming {
            messages.push(crate::model::ChatMessage::streaming_assistant(None));
        }
        let config: Option<crate::model::SessionConfig> =
            serde_json::from_value(snapshot["config"].clone()).ok();
        let context = snapshot["context"].as_object().map(|c| {
            (
                c["used"].as_u64().unwrap_or(0),
                c["size"].as_u64().unwrap_or(0),
            )
        });
        let (wi, si) = (key.workspace_idx, key.session_idx);
        let session_host = self
            .session_by_key(key)
            .session_file
            .as_deref()
            .and_then(|file| self.daemon_split_path(file).map(|(host, _)| host));
        let session = self.session_mut_by_key(key);
        session.delegated =
            serde_json::from_value(snapshot["delegated"].clone()).unwrap_or_default();
        session.messages = messages;
        session.messages_loaded = true;
        session.previous_chapter = session_host
            .as_deref()
            .and_then(|host| parse_chapter_link(&snapshot["previous_chapter"], host));
        if let Some(title) = snapshot["title"].as_str().filter(|t| !t.is_empty()) {
            session.title = title.to_string();
        }
        if snapshot.get("modified").is_some() {
            session.modified = modified_from(snapshot);
        }
        session.agent_context = match (&config, context) {
            (Some(config), Some((used, size))) => Some((config.provider, used, size)),
            _ => None,
        };
        if config.is_some() {
            session.config = config;
        }
        session.wire_cache = None;
        // The options are keyed by the chat's provider, which the snapshot just restored.
        if let Some(file) = session.session_file.clone() {
            self.show_remote_agent_options(&file, &snapshot["agent_options"]);
        }
        self.transcript_mut(key)
            .heights
            .retain(|&(w, s, _), _| (w, s) != (wi, si));
        self.conv.history.search_cache.remove(&(wi, si));
        if key == self.active_session_key() {
            self.restore_active_session_config();
        }
        let bg = snapshot["background_tools"].as_bool().unwrap_or(false);
        if bg || self.flow.sessions.contains_key(&key) {
            self.run_state_mut(key).remote_background_tools = bg;
        }
    }

    /// Show a turn the server runs for `key` (started elsewhere) as if it ran here.
    fn follow_remote_turn(&mut self, key: SessionKey, snapshot: &Value, rx: Receiver<AgentEvent>) {
        let run = self.run_state_mut(key);
        run.begin_waiting_response();
        run.stream_error = None;
        run.agent_rx = Some(rx);
        run.approval_tx = None;
        run.cancel_agent = Some(Arc::new(AtomicBool::new(false)));
        run.pending_approval = snapshot_approval(snapshot);
        run.remote_steer_available = snapshot["steer_available"].as_bool().unwrap_or(false);
        run.plan_mode = snapshot["plan"].as_bool().unwrap_or(run.plan_mode);
        run.evidence_mode
            .set(snapshot["evidence"].as_bool().unwrap_or(false));
    }

    /// `send_prompt_payload` for a daemon-backed chat (local daemon or SSH server). The chat ends
    /// with the prompt and the empty reply the events stream into.
    pub(crate) fn start_remote_turn(&mut self, key: SessionKey) -> Result<(), String> {
        let root = self.conv.workspaces[key.workspace_idx].root_path.clone();
        let (host, root_path) = self
            .daemon_split_path(&root)
            .ok_or("internal: not a daemon-backed workspace")?;
        if self.remote.connected(&host).is_none() {
            self.remote.client(&host).retry_now();
            return Err(format!(
                "Not connected to {}. Reconnecting; try again in a moment.",
                daemon_host_label(&host)
            ));
        }
        let config = self.ensure_session_config(key);
        let agent_options = self.remote_option_picks(key);
        let (plan, evidence) = self
            .run_state(key)
            .map(|r| (r.plan_mode, r.evidence_mode.enabled()))
            .unwrap_or_default();
        let session = self.session_by_key(key);
        let n = session.messages.len();
        if n < 2 || session.messages[n - 2].role != MsgRole::User {
            return Err("internal: expected user and assistant messages".into());
        }
        let user = &session.messages[n - 2];
        let history = &session.messages[..n - 2];
        let chat = session
            .session_file
            .as_deref()
            .map(|f| crate::remote::path_of(f).to_string());
        let history_json = protocol::messages_to_json(history);
        let request = match self.run_state(key).and_then(|r| r.remote_request.clone()) {
            Some((text, id)) if text == user.text => id,
            _ => format!("{:016x}", rand::random::<u64>()),
        };
        let user_text = user.text.clone();
        let user_text_for_composer = user_text.clone();
        let mut params = json!({
            "requestId": request,
            "root": root_path,
            "chat": chat,
            "text": user.text,
            "attachments": user.attachments.iter().map(attachment_json).collect::<Vec<_>>(),
            "plan": plan,
            "evidence": evidence,
            "config": config,
            "title": session.title,
            "history_hash": protocol::messages_hash(history),
            "agent_options": agent_options,
        });
        if let Some(file) = &session.session_file
            && self.conv.removed_worktree_chats.get(file) == Some(&true)
        {
            params["continue_in"] = json!(root_path);
        }
        if chat.is_none() {
            params.as_object_mut().expect("object").remove("chat");
            // A new chat may start from a transcript (a fork); the server has none to compare.
            if !history.is_empty() {
                params["history"] = history_json.clone();
            }
        }
        let steer_immediately = !config.provider.is_acp()
            && config.provider != crate::settings::LlmProviderKind::Router
            && config.provider != crate::settings::LlmProviderKind::Orchestrator;
        let client = self.remote.client(&host);
        let (pending, rx) = client.start_turn(params, history_json);
        let cancel = Arc::new(AtomicBool::new(false));
        let run = self.run_state_mut(key);
        run.remote_request = Some((user_text, request));
        run.agent_rx = Some(rx);
        run.approval_tx = None;
        run.pending_approval = None;
        run.remote_steer_available = steer_immediately;
        run.cancel_agent = Some(Arc::clone(&cancel));
        run.undo_journal = None;
        self.remote.asked.push((
            Asked::Turn {
                cancel,
                host,
                key,
                text: user_text_for_composer,
            },
            pending,
        ));
        Ok(())
    }

    /// The chat's daemon host, daemon-side chat id, and daemon-side root path, when it is a
    /// saved daemon-backed chat.
    fn remote_chat(&self, key: SessionKey) -> Option<(String, String, String)> {
        let file = self.session_by_key(key).session_file.as_deref()?;
        let (host, chat) = self.daemon_split_path(file)?;
        let root = crate::remote::path_of(&self.conv.workspaces[key.workspace_idx].root_path);
        Some((host, chat, root.to_string()))
    }

    /// Hand a mid-turn follow-up message to the daemon running `key`'s turn.
    pub(crate) fn remote_steer_prompt(&mut self, key: SessionKey, text: &str) -> bool {
        let Some((host, chat, _)) = self.remote_chat(key) else {
            return false;
        };
        let Some(client) = self.remote.connected(&host) else {
            return false;
        };
        let pending = client.request("prompt.steer", json!({"chat": chat, "text": text}));
        self.remote.asked.push((
            Asked::Action("Could not send the follow-up message"),
            pending,
        ));
        true
    }

    /// Ask the daemon to remove a pending steered message before the agent reads it.
    pub(crate) fn remote_unsteer_prompt(&mut self, key: SessionKey, index: usize) {
        let Some((host, chat, _)) = self.remote_chat(key) else {
            return;
        };
        let Some(file) = self.session_by_key(key).session_file.clone() else {
            return;
        };
        let Some(client) = self.remote.connected(&host) else {
            return;
        };
        let pending = client.request("prompt.unsteer", json!({"chat": chat, "index": index}));
        self.remote
            .asked
            .push((Asked::Unsteer { file, index }, pending));
    }

    /// Fetch the current delegated tasks & Orchestrator workers tracked by `host`.
    pub(crate) fn remote_fetch_delegations(&mut self, host: &str) {
        let Some(client) = self.remote.connected(host) else {
            return;
        };
        let pending = client.request("delegations.list", json!({}));
        self.remote.asked.push((
            Asked::DelegationsList {
                host: host.to_string(),
            },
            pending,
        ));
    }

    /// Read how `host`'s assistant stands.
    pub(super) fn remote_fetch_assistant(&mut self, host: &str) {
        if let Some(client) = self.remote.connected(host) {
            let pending = client.request("assistant.get", json!({}));
            self.remote
                .asked
                .push((Asked::Assistant { host: host.into() }, pending));
        }
    }

    /// Ask `host` for something whose answer only matters when it fails (`failed` says what).
    pub(super) fn remote_action(
        &mut self,
        host: &str,
        method: &str,
        params: Value,
        failed: &'static str,
    ) {
        match self.remote.connected(host) {
            Some(client) => {
                let pending = client.request(method, params);
                self.remote.asked.push((Asked::Action(failed), pending));
            }
            None => self.conv.sidebar.notice = Some(format!("{failed}: not connected")),
        }
    }

    /// Save `id` of a form in the assistant's tabs, which gets the answer. False when `host` is
    /// not connected.
    pub(super) fn remote_save_assistant_form(
        &mut self,
        host: &str,
        method: &str,
        params: Value,
        id: u64,
    ) -> bool {
        let Some(client) = self.remote.connected(host) else {
            return false;
        };
        let pending = client.request(method, params);
        self.remote.asked.push((Asked::AssistantForm(id), pending));
        true
    }

    pub(crate) fn remote_cancel_delegation(&mut self, host: &str, parent: &str, task: &str) {
        if let Some(client) = self.remote.connected(host) {
            let pending =
                client.request("delegation.cancel", json!({"parent": parent, "task": task}));
            self.remote
                .asked
                .push((Asked::Action("Could not stop the task"), pending));
        }
    }

    pub(crate) fn remote_merge_delegation(&mut self, host: &str, parent: &str, task: &str) {
        if let Some(client) = self.remote.connected(host) {
            let pending =
                client.request("delegation.merge", json!({"parent": parent, "task": task}));
            self.remote
                .asked
                .push((Asked::Action("Could not merge the worker"), pending));
        }
    }

    pub(crate) fn remote_discard_delegation(&mut self, host: &str, parent: &str, task: &str) {
        if let Some(client) = self.remote.connected(host) {
            let pending = client.request(
                "delegation.discard",
                json!({"parent": parent, "task": task}),
            );
            self.remote
                .asked
                .push((Asked::Action("Could not discard the worker"), pending));
        }
    }

    pub(crate) fn remote_dismiss_delegation(&mut self, host: &str, parent: &str, task: &str) {
        if let Some(client) = self.remote.connected(host) {
            let pending = client.request(
                "delegation.dismiss",
                json!({"parent": parent, "task": task}),
            );
            self.remote
                .asked
                .push((Asked::Action("Could not dismiss the task"), pending));
        }
    }

    pub(crate) fn remote_resume_delegation(&mut self, host: &str, parent: &str, task: &str) {
        if let Some(client) = self.remote.connected(host) {
            let pending =
                client.request("delegation.resume", json!({"parent": parent, "task": task}));
            self.remote
                .asked
                .push((Asked::Action("Could not resume the task"), pending));
        }
    }

    /// Show chat `file`, which runs in `root`. When the sidebar does not have it yet, its project
    /// is opened and the chat shown as soon as the server lists it.
    pub(crate) fn open_chat_in(&mut self, file: &str, root: Option<&str>) {
        if let Some(key) = self.chat_by_file(file) {
            self.select_session_in_workspace(key.workspace_idx, key.session_idx);
            self.reveal_chat_view();
            return;
        }
        let gone =
            |root: &str| !crate::remote::is_remote(root) && !std::path::Path::new(root).is_dir();
        // Its work tree was merged or removed: it is its project's chat now.
        let project = || {
            let project = crate::session_store::removed_worktree_of(file)?.project;
            Some(project.to_string_lossy().into_owned())
        };
        let root = root
            .filter(|root| !gone(root))
            .map(str::to_string)
            .or_else(project)
            .filter(|root| !gone(root));
        let Some(root) = root else {
            self.notify_composer(
                "The folder that chat worked in is gone, and so is its project's, or oxi can't \
                 tell which project it was.",
            );
            return;
        };
        self.open_workspace_path(root);
        self.remote.awaited_chat = Some((file.to_string(), std::time::Instant::now()));
        self.open_awaited_chat();
        let wi = self.conv.active_workspace;
        if self.remote.awaited_chat.is_some() && self.is_daemon_workspace(wi) {
            // The project was open already, but its list is older than the chat.
            self.remote_list_chats(wi);
        } else if self.remote.awaited_chat.is_some()
            && let Some(session) = crate::session_store::load_session_summary(file)
        {
            self.insert_session_row(wi, session);
            self.layout_chats_changed(wi);
            self.open_awaited_chat();
        }
    }

    /// See [`Self::open_chat_in`].
    fn open_awaited_chat(&mut self) {
        const WAIT: std::time::Duration = std::time::Duration::from_secs(20);
        let Some((file, asked)) = &self.remote.awaited_chat else {
            return;
        };
        let key = self.chat_by_file(file);
        if key.is_some() || asked.elapsed() > WAIT {
            self.remote.awaited_chat = None;
        }
        if let Some(key) = key {
            self.select_session_in_workspace(key.workspace_idx, key.session_idx);
            self.reveal_chat_view();
        }
    }

    pub(super) fn remote_stop_subagent(
        &mut self,
        key: SessionKey,
        root: String,
        child: String,
        task: bool,
    ) {
        let Some((host, chat, path)) = self.remote_chat(key) else {
            return;
        };
        if let Some(client) = self.remote.connected(&host) {
            let pending = client.request(
                "subagent.cancel",
                json!({"root":path,"chat":chat,"sessionId":root,"child":child,"task":task}),
            );
            self.remote
                .asked
                .push((Asked::Action("Could not stop the subagent"), pending));
        }
    }

    /// The command `key`'s agent options are kept under here. Only a label on this side: the
    /// agent itself runs what the server has configured.
    fn agent_options_command(&mut self, key: Option<SessionKey>) -> Option<String> {
        let key = key.unwrap_or_else(|| self.active_session_key());
        let provider = self.ensure_session_config(key).provider;
        let config = self.conv.settings.provider(provider);
        config.is_acp().then(|| config.effective_acp_command())
    }

    /// Show the options a server's agent offers now in the composer of the chat in `file`.
    fn show_remote_agent_options(&mut self, file: &str, options: &Value) {
        let Ok(options) = serde_json::from_value(options.clone()) else {
            return;
        };
        // A chat's first agent can report before the client knows the chat: that one is active.
        let key = self.key_for_file(file);
        if let Some(command_line) = self.agent_options_command(key) {
            crate::agent::acp::config_options::show(file, &command_line, options);
        }
    }

    /// What was picked for `key`'s agent that its server has not been told yet: a new chat has
    /// no id to send them under, and a chat may hold picks from before the server took them.
    fn remote_option_picks(&mut self, key: SessionKey) -> Vec<Value> {
        let session_key = self.acp_session_key(key);
        let Some(command_line) = self.agent_options_command(Some(key)) else {
            return Vec::new();
        };
        let unsaved = self.session_by_key(key).session_file.is_none();
        let options = if unsaved
            || crate::agent::acp::config_options::options(&session_key, &command_line).is_none()
        {
            crate::agent::acp::config_options::options_for_launch(&session_key, &command_line)
        } else {
            crate::agent::acp::config_options::picked_before_launch(&session_key, &command_line)
        };
        options
            .iter()
            .filter(|o| !o.is_model() && !o.is_thought_level())
            .filter_map(|o| {
                let value = match &o.kind {
                    AcpConfigKind::Select { current, .. }
                        if !current.is_empty() && current != "plan" =>
                    {
                        json!(current)
                    }
                    AcpConfigKind::Select { .. } => return None,
                    AcpConfigKind::Boolean(on) => json!(on),
                };
                Some(json!({"id": o.id, "value": value}))
            })
            .collect()
    }

    /// Set one of the agent's options on the server running it. A chat the server doesn't know
    /// yet keeps the pick for its first prompt.
    pub(crate) fn remote_set_agent_option(
        &mut self,
        key: SessionKey,
        config_id: &str,
        value: &Value,
    ) {
        let Some((host, chat, root)) = self.remote_chat(key) else {
            return;
        };
        let Some(client) = self.remote.connected(&host) else {
            return;
        };
        let pending = client.request(
            "chat.set_option",
            json!({"root": root, "chat": chat, "configId": config_id, "value": value}),
        );
        self.remote.asked.push((
            Asked::Action("Could not change the agent's option"),
            pending,
        ));
    }

    /// Bring computer use on `host` in line with the switch and get its state; `guide` opens the
    /// Accessibility grant on that machine's desktop.
    pub(crate) fn sync_computer_use(&mut self, host: &str, guide: bool) {
        let enabled = self.conv.settings.computer_use;
        let state = self.remote.computer_use.clone();
        let mark_checking = |host: &str| {
            state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(host.to_string(), Ok(json!({"checking": true})));
        };
        if host == LOCAL_MACHINE {
            mark_checking(host);
            let ctx = self.remote.ctx.clone();
            std::thread::spawn(move || {
                let result = crate::computer_use::refresh(enabled, guide);
                state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(LOCAL_MACHINE.to_string(), result);
                if let Some(ctx) = ctx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    ctx.request_repaint();
                }
            });
        } else if let Some(client) = self.remote.connected(host) {
            let pending = client.request(
                "computer_use.sync",
                json!({"enabled": enabled, "guide": guide}),
            );
            mark_checking(host);
            let asked = Asked::ComputerUse {
                host: host.to_string(),
            };
            self.remote.asked.push((asked, pending));
        }
    }

    /// Pass an approval decision for a remote chat's tool call to its server.
    pub(crate) fn remote_respond_to_approval(
        &mut self,
        key: SessionKey,
        decision: &crate::agent::ApprovalDecision,
    ) -> bool {
        let Some((host, chat, _)) = self.remote_chat(key) else {
            return false;
        };
        if let Some(client) = self.remote.connected(&host) {
            let mut params = protocol::decision_to_json(decision);
            params["chat"] = json!(chat);
            let pending = client.request("approval.respond", params);
            self.remote
                .asked
                .push((Asked::Action("Could not answer the approval"), pending));
            true
        } else {
            self.retry_remote_host(&host);
            self.notify_chat(
                key,
                "Reconnecting. Answer the approval once the server is back online.",
            );
            false
        }
    }

    /// Ask the server to stop `key`'s turn. False when that isn't possible (no connection, a
    /// prompt whose chat isn't known yet): the caller stops the run here instead.
    pub(crate) fn remote_cancel(&mut self, key: SessionKey) -> bool {
        let Some((host, chat, _)) = self.remote_chat(key) else {
            return false;
        };
        let Some(client) = self.remote.connected(&host) else {
            return false;
        };
        if !client.follows(&chat) {
            return false;
        }
        client.notify("cancel", json!({"chat": chat}));
        self.run_state_mut(key).stream_retrying = Some("Stopping…".into());
        true
    }

    /// After a remote turn ended here, take the server's version of its reply.
    pub(crate) fn remote_reconcile(&mut self, key: SessionKey) {
        let Some((host, chat, root)) = self.remote_chat(key) else {
            return;
        };
        let Some(from) = self
            .session_by_key(key)
            .messages
            .iter()
            .rposition(|m| m.role == MsgRole::Assistant)
        else {
            return;
        };
        let Some(client) = self.remote.connected(&host) else {
            return;
        };
        let file = self
            .session_by_key(key)
            .session_file
            .clone()
            .unwrap_or_default();
        let pending = client.request(
            "chat.get",
            json!({"root": root, "chat": chat, "from": from}),
        );
        self.remote
            .asked
            .push((Asked::Reconcile { file, from }, pending));
    }

    /// Send the app's copy of an idle remote chat (after a rename, rewind, compaction, model
    /// change) to its server. Chats not saved there yet go along with their first prompt.
    pub(crate) fn remote_save_session(&mut self, key: SessionKey) {
        let Some((host, chat, root)) = self.remote_chat(key) else {
            return;
        };
        if self.chat_is_busy(key) {
            return;
        }
        let session = self.session_by_key(key);
        let params = json!({
            "root": root,
            "chat": chat,
            "messages": protocol::messages_to_json(&session.messages),
            "title": session.title,
            "config": session.config,
        });
        if let Some(client) = self.remote.connected(&host) {
            let pending = client.request("chat.save", params);
            self.remote.asked.push((
                Asked::Action("Could not save the chat on the server"),
                pending,
            ));
        }
    }

    /// Rename a remote chat on its server, which holds the history this side may not have
    /// loaded; the server's `title` event then reaches every client showing it.
    pub(crate) fn remote_rename_chat(&mut self, key: SessionKey, title: String) {
        let Some((host, chat, root)) = self.remote_chat(key) else {
            return;
        };
        if let Some(client) = self.remote.connected(&host) {
            let pending = client.request(
                "chat.rename",
                json!({"root": root, "chat": chat, "title": &title}),
            );
            self.session_mut_by_key(key).title = title;
            self.remote
                .asked
                .push((Asked::Action("Could not rename the chat"), pending));
        } else {
            self.conv.sidebar.notice = Some(format!(
                "Not connected to {}; the chat keeps its name there.",
                daemon_host_label(&host)
            ));
        }
    }

    pub(crate) fn remote_delete_chat(&mut self, root: &str, file: &str) {
        let Some((host, chat)) = self.daemon_split_path(file) else {
            return;
        };
        if let Some(client) = self.remote.connected(&host) {
            let pending = client.request(
                "chat.delete",
                json!({"root": crate::remote::path_of(root), "chat": chat}),
            );
            self.remote
                .asked
                .push((Asked::Action("Could not delete the chat"), pending));
        } else {
            self.conv.sidebar.notice = Some(format!(
                "Not connected to {}; the chat stays there.",
                daemon_host_label(&host)
            ));
        }
    }

    /// Connection status of a remote workspace, for its sidebar header: `None` when connected.
    pub(crate) fn remote_status(&self, wi: usize) -> Option<String> {
        let host = crate::remote::host_of(&self.conv.workspaces[wi].root_path)?;
        match self.remote.state(host) {
            Some(ConnState::Connected) => None,
            Some(ConnState::Connecting) | None => Some(format!("Connecting to {host}…")),
            Some(ConnState::Failed(e)) => Some(format!("{host}: {e}")),
        }
    }

    pub(crate) fn retry_remote(&mut self, wi: usize) {
        if let Some(host) = self.daemon_host_of_workspace(wi).map(str::to_string) {
            self.remote.client(&host).retry_now();
        }
    }
}

/// Sessions a remote workspace starts with until its chat list arrives.
pub(crate) fn placeholder_sessions() -> Vec<Session> {
    vec![OxiApp::blank_session("New chat")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::add_to_chat::{ChatContent, ChatTarget, ChatText};
    use crate::app::chat_tabs::tests::tab_titles;

    #[test]
    fn snapshot_registers_options_under_the_restored_provider() {
        use crate::agent::acp::config_options;
        use crate::model::SessionConfig;
        use crate::settings::LlmProviderKind::{ClaudeCodeAcp, CodexAcp};

        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let file = "ssh://example/restored-agent";
        app.active_workspace_mut().root_path = "ssh://example/repo".into();
        app.active_session_mut().session_file = Some(file.into());
        let claude = SessionConfig::from_provider(app.conv.settings.provider(ClaudeCodeAcp));
        let codex = SessionConfig::from_provider(app.conv.settings.provider(CodexAcp));
        app.active_session_mut().config = Some(codex);
        let options = config_options::parse(&json!([{
            "id": "model", "name": "Model", "type": "select", "currentValue": "opus",
            "options": [{"value": "opus", "name": "Opus"}]
        }]));
        app.apply_remote_snapshot(
            app.active_session_key(),
            &json!({
                "config": claude, "messages": [], "agent_options": options
            }),
        );
        let registered = |kind| {
            config_options::options(
                file,
                &app.conv.settings.provider(kind).effective_acp_command(),
            )
        };
        assert_eq!(registered(ClaudeCodeAcp).as_deref(), Some(&options));
        assert!(registered(CodexAcp).is_none());
    }

    #[test]
    fn offline_remote_keeps_the_draft_and_restores_approvals_on_resync() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.active_workspace_mut().root_path = "ssh://example/repo".into();
        app.active_session_mut().session_file = Some("ssh://example/chat".into());
        app.current_composer_mut().input = "keep this draft".into();
        app.send_message();
        assert_eq!(app.current_composer().input, "keep this draft");
        let key = app.active_session_key();
        app.run_state_mut(key).begin_waiting_response();
        app.send_abort();
        assert!(app.active_waiting_response());
        let ctx = egui::Context::default();
        app.remote.ctx.lock().unwrap().replace(ctx.clone());
        for approval in [
            json!({"tool":"write","summary":"Update README"}),
            Value::Null,
        ] {
            app.remote
                .notes_tx
                .send(Note::Resync {
                    host: "example".into(),
                    chat: "/chat".into(),
                    result: json!({"running":true,"messages":[], "approval": approval}),
                })
                .unwrap();
            app.drain_remote(&ctx);
            assert_eq!(
                app.active_pending_approval().map(|a| a.name),
                approval["tool"].as_str().map(str::to_owned)
            );
        }
    }

    const PROJECT: &str = "ssh://devbox/home/me/proj";

    /// A worktree on a server, whose chats haven't been listed yet, behind a local one.
    fn app_with_unlisted_worktree() -> OxiApp {
        use crate::app::chat_tabs::tests::{app, workspace};
        let mut app = app();
        app.restore_layouts();
        let project = workspace(PROJECT, placeholder_sessions());
        app.conv.workspaces.push(project);
        app
    }

    /// The server answers with chats A and B, B the last one used here, and frames pass.
    fn chats_are_listed(app: &mut OxiApp) {
        app.conv.settings.last_active_session_file = Some("ssh://devbox/chats/b.jsonl".into());
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let now = now.unwrap().as_secs();
        let listed = json!([
            {"id": "/chats/a.jsonl", "title": "A", "modified": now - 60},
            {"id": "/chats/b.jsonl", "title": "B", "modified": now - 120},
        ]);
        app.apply_remote_list(PROJECT, &listed);
        app.follow_layout();
        app.follow_layout();
    }

    /// Triggers an Add to Chat and picks `target` in its picker.
    fn add_to_chat(app: &mut OxiApp, target: impl Fn(&OxiApp) -> ChatTarget) {
        let ctx = egui::Context::default();
        let output = ChatText::fenced("terminal: build".into(), "", "it failed");
        app.add_to_chat(&ctx, output.map(ChatContent::Text));
        let target = target(app);
        app.finish_adding_to_chat(&ctx, Some(target));
    }

    /// The chat in front, by title, and what is in the composer.
    fn in_front(app: &OxiApp) -> (&str, &str, Vec<&str>) {
        let key = app.current_chat_key().expect("a chat is in front");
        assert_eq!(key, app.active_session_key());
        let session = app.session_by_key(key);
        let attached = crate::app::add_to_chat::tests::attached(app);
        (&session.title, &app.current_composer().input, attached)
    }

    #[test]
    fn a_draft_from_before_the_chat_list_stays_with_its_own_chat() {
        let mut app = app_with_unlisted_worktree();
        app.select_workspace(2);
        app.current_composer_mut().input = "Why?".into();
        add_to_chat(&mut app, |app| {
            let choices = app.chat_choices("");
            assert_eq!(choices[0].title, "New chat", "the current one");
            choices[0].target.clone()
        });
        chats_are_listed(&mut app);

        assert_eq!(
            in_front(&app),
            ("New chat", "Why?", vec!["terminal: build"])
        );
        assert_eq!(tab_titles(&app, 2), ["A", "B", "New chat"]);
        let a = app.conv.workspaces[2]
            .sessions
            .iter()
            .position(|chat| chat.title == "A");
        app.select_session_in_workspace(2, a.unwrap());
        assert_eq!(in_front(&app), ("A", "", vec![]));
    }

    #[test]
    fn a_new_chat_made_before_the_chat_list_keeps_what_was_added() {
        let mut app = app_with_unlisted_worktree();
        app.select_workspace(2);
        app.current_composer_mut().input = "for the first".into();
        add_to_chat(&mut app, |_| ChatTarget::New);
        app.active_session_mut().title = "Second".into();
        chats_are_listed(&mut app);

        assert_eq!(in_front(&app), ("Second", "", vec!["terminal: build"]));
        assert_eq!(tab_titles(&app, 2), ["A", "B", "New chat", "Second"]);
        let first = app.chat_tabs(2).unwrap()[2].si;
        app.select_session_in_workspace(2, first);
        assert_eq!(in_front(&app), ("New chat", "for the first", vec![]));
    }

    #[test]
    fn a_draft_waits_in_a_worktree_that_is_not_in_front() {
        let mut app = app_with_unlisted_worktree();
        app.select_workspace(2);
        app.current_composer_mut().input = "Why?".into();
        app.select_workspace(0);
        app.current_composer_mut().input = "elsewhere".into();
        chats_are_listed(&mut app);

        assert_eq!(app.conv.active_workspace, 0);
        assert_eq!(app.current_composer().input, "elsewhere");
        app.select_workspace(2);
        app.follow_layout();
        assert_eq!(in_front(&app), ("New chat", "Why?", vec![]));
    }

    #[test]
    fn a_draft_stays_in_view_when_the_server_has_no_chats() {
        let mut app = app_with_unlisted_worktree();
        app.select_workspace(2);
        app.current_composer_mut().input = "Why?".into();
        app.apply_remote_list(PROJECT, &json!([]));
        app.follow_layout();

        assert_eq!(in_front(&app), ("New chat", "Why?", vec![]));
    }

    #[test]
    fn a_placeholder_without_a_draft_makes_way_for_the_listed_chats() {
        let mut app = app_with_unlisted_worktree();
        app.select_workspace(2);
        chats_are_listed(&mut app);

        assert_eq!(in_front(&app), ("B", "", vec![]));
        assert_eq!(app.conv.workspaces[2].sessions.len(), 2);
    }

    #[test]
    fn local_daemon_routing_and_delegation_notifications_work_without_ssh() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conn.local_daemon = true;
        app.conn.no_session = false;
        app.active_workspace_mut().root_path = "/tmp/local-project".into();
        let key = app.active_session_key();
        assert!(!app.is_remote_key(key));
        assert!(app.is_daemon_key(key));
        assert_eq!(
            app.daemon_host_of_workspace(key.workspace_idx),
            Some(LOCAL_MACHINE)
        );
        assert_eq!(
            daemon_location(LOCAL_MACHINE, "/tmp/chat.jsonl"),
            "/tmp/chat.jsonl"
        );
        assert_eq!(
            daemon_location("mini", "/tmp/chat.jsonl"),
            "ssh://mini/tmp/chat.jsonl"
        );

        let ctx = egui::Context::default();
        app.remote.ctx.lock().unwrap().replace(ctx.clone());
        app.remote
            .notes_tx
            .send(Note::Server {
                host: LOCAL_MACHINE.into(),
                method: "delegations".into(),
                params: json!({
                    "parent": "/tmp/lead.jsonl#lead",
                    "parent_chat": "/tmp/lead.jsonl",
                    "tasks": [{
                        "parent": "/tmp/lead.jsonl#lead",
                        "status": {
                            "task": "w1",
                            "state": "running",
                            "provider": "codexacp",
                            "model": "gpt-5",
                            "title": "Fix bug",
                            "chat": "/tmp/wt/worker.jsonl",
                            "worktree": "/tmp/wt",
                            "worker": {
                                "batch": "b1",
                                "access": "edit",
                                "root": "/tmp/local-project",
                                "cwd": "/tmp/wt",
                                "turns": 1
                            }
                        },
                        "delivered": false,
                        "discardable": false,
                        "in_use": true,
                        "preparing": false,
                        "cleaning_up": false
                    }]
                }),
            })
            .unwrap();
        app.drain_remote(&ctx);
        assert_eq!(app.remote.delegations.len(), 1);
        assert!(app.hidden_worker_chat(Some("/tmp/wt/worker.jsonl")));
        assert!(app.hidden_worker_workspace("/tmp/wt"));
    }
}
