//! The assistant's place in the app (see [`crate::assistant`]): a fixed row above the projects
//! that opens its chat on the active server, and the tabs that chat adds to the right sidebar:
//! Home ([`home`]), Memory ([`memory`]) and Scheduled ([`schedules`]).
//!
//! The chat itself is an ordinary one in a workspace of its own, which the project list leaves
//! out. The server knows the rest (`assistant.get`).

use eframe::egui::{self, Align, CornerRadius, FontId, Layout, RichText, Sense, Ui};
use serde_json::{Value, json};

use super::layout::{Command, Place};
use super::remote::{LOCAL_MACHINE, daemon_location};
use super::{OxiApp, SessionKey};
use crate::model::SessionConfig;
use crate::remote::client::ConnState;
use crate::theme::*;
use crate::ui::chrome;
use memory::{MemoryRow, memory_from_wire};
use schedules::{ScheduleRow, schedules_from_wire};
use widgets::SaveState;

mod home;
mod hub;
mod memory;
mod schedules;
mod widgets;
pub(super) use hub::HubState;

/// What the assistant's tabs of the right sidebar keep between frames, for each server: an entry
/// being edited is one of its own, and another server can have a different one by the same id.
#[derive(Default)]
pub(crate) struct AssistantPanels {
    by_host: std::collections::HashMap<String, AssistantPanel>,
    /// Counts the forms' saves, to know which one an answer is for.
    saves: u64,
}

#[derive(Default)]
struct AssistantPanel {
    memory: memory::MemoryTab,
    schedules: schedules::SchedulesTab,
}

/// Status of the configured primary assistant host (hub).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AssistantHubStatus {
    /// Default mode: follow the local machine (or active server's own assistant).
    Local,
    /// Remote hub is connected and answered `assistant.get`.
    Ready,
    /// Remote hub is currently establishing its SSH connection.
    Connecting,
    /// Remote hub is connected and waiting for the initial `assistant.get` response.
    Loading,
    /// Remote hub runs an older oxi build without `assistant.*` RPCs (`unknown method`).
    Unsupported(String),
    /// Remote hub is offline, failed to connect, or returned an error.
    Offline(String),
}

/// True when an RPC error indicates the server is an older build lacking `assistant.*`.
pub(crate) fn is_unknown_assistant_method(err: &str) -> bool {
    err.contains("unknown method")
}

/// What a server said about its assistant.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AssistantInfo {
    /// Its workspace, as the app names it (`ssh://…` on another machine).
    pub root: String,
    /// The conversation to go on with, as the app names it.
    chat: Option<String>,
    running: bool,
    schedules: Vec<ScheduleRow>,
    memory: Vec<MemoryRow>,
    context: Option<AssistantContextInfo>,
    /// It answered something on its own and the conversation was not looked at since.
    unseen: bool,
    /// A newly rotated chapter waiting to be shown once `chats.list` includes it.
    pending_chapter: Option<String>,
    /// The chapter `pending_chapter` follows: only a view of that chat moves on to the new one.
    pending_chapter_from: Option<String>,
    /// The server said so. An older one doesn't, and `pending_chapter_from` is then a guess: the
    /// last chat it named.
    pending_chapter_known: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct AssistantContextInfo {
    estimated_tokens: usize,
    turns: usize,
    compact_at_turns: usize,
    compactions: u32,
    chapters_rotated: u32,
    compacting: bool,
}

impl AssistantContextInfo {
    fn from_wire(v: &Value) -> Option<Self> {
        v.as_object()?;
        Some(Self {
            estimated_tokens: v["estimated_tokens"].as_u64().unwrap_or(0) as usize,
            turns: v["turns"].as_u64().unwrap_or(0) as usize,
            compact_at_turns: v["compact_at_turns"].as_u64().unwrap_or(0) as usize,
            compactions: v["compactions"].as_u64().unwrap_or(0) as u32,
            chapters_rotated: v["chapters_rotated"].as_u64().unwrap_or(0) as u32,
            compacting: v["compacting"].as_bool().unwrap_or(false),
        })
    }
}

impl AssistantInfo {
    pub(crate) fn from_wire(host: &str, v: &Value) -> Option<Self> {
        Some(Self {
            root: daemon_location(host, v["root"].as_str()?),
            chat: v["chat"].as_str().map(|c| daemon_location(host, c)),
            running: v["running"].as_bool().unwrap_or(false),
            schedules: schedules_from_wire(&v["schedules"]),
            memory: memory_from_wire(&v["memory"]),
            context: AssistantContextInfo::from_wire(&v["context"]),
            unseen: false,
            pending_chapter: None,
            pending_chapter_from: None,
            pending_chapter_known: false,
        })
    }
}

/// Pure status resolver for the primary assistant hub.
fn hub_status_for(
    hub: Option<&str>,
    conn: Option<ConnState>,
    has_info: bool,
    error: Option<&str>,
) -> AssistantHubStatus {
    if hub.is_none() {
        return AssistantHubStatus::Local;
    }
    match conn {
        Some(ConnState::Connected) => {
            if has_info {
                AssistantHubStatus::Ready
            } else if let Some(err) = error {
                if is_unknown_assistant_method(err) {
                    AssistantHubStatus::Unsupported(err.to_string())
                } else {
                    AssistantHubStatus::Offline(err.to_string())
                }
            } else {
                AssistantHubStatus::Loading
            }
        }
        Some(ConnState::Connecting) => AssistantHubStatus::Connecting,
        Some(ConnState::Failed(err)) => AssistantHubStatus::Offline(err),
        None => AssistantHubStatus::Offline("Not connected".to_string()),
    }
}

/// What the row shows about the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowState {
    Idle,
    Running,
    NeedsYou,
    Unread,
}

impl OxiApp {
    fn active_daemon_host(&self) -> &str {
        self.conv.servers.active.host().unwrap_or(LOCAL_MACHINE)
    }

    /// The daemon host that owns the assistant: the pinned primary assistant hub when set,
    /// otherwise the currently active server (preserving default per-server behavior).
    pub(crate) fn assistant_daemon_host(&self) -> &str {
        self.remote
            .hub
            .fallback
            .as_deref()
            .or_else(|| {
                self.conv
                    .settings
                    .assistant_hosts
                    .first()
                    .map(String::as_str)
            })
            .map(hub::transport)
            .or_else(|| self.conv.settings.assistant_hub_host())
            .unwrap_or_else(|| self.active_daemon_host())
    }

    /// Live status of the configured primary assistant hub.
    pub(crate) fn assistant_hub_status(&self) -> AssistantHubStatus {
        if self.remote.hub.fallback.is_some() {
            return if self
                .remote
                .connected(self.assistant_daemon_host())
                .is_some()
            {
                AssistantHubStatus::Ready
            } else {
                AssistantHubStatus::Offline("Fallback disconnected".into())
            };
        }
        let hub = self.conv.settings.assistant_hub_host();
        let conn = hub.and_then(|h| self.remote.state(h));
        let has_info = hub.is_some_and(|h| self.remote.assistants.contains_key(h));
        let error = hub.and_then(|h| self.remote.assistant_errors.get(h).map(String::as_str));
        hub_status_for(hub, conn, has_info, error)
    }

    fn assistant_hub_display_name(&self) -> Option<String> {
        if let Some(host) = &self.remote.hub.fallback {
            return Some(host.clone());
        }
        self.conv
            .settings
            .assistant_hub_host()
            .map(|h| self.conv.servers.display_name(h))
    }

    fn assistant_hub_unavailable_message(&self) -> Option<String> {
        if self.remote.hub.fallback.is_some() {
            return self
                .remote
                .connected(self.assistant_daemon_host())
                .is_none()
                .then(|| "Fallback disconnected. Waiting to reconnect.".into());
        }
        let hub = self.conv.settings.assistant_hub_host()?;
        let name = self.conv.servers.display_name(hub);
        match self.assistant_hub_status() {
            AssistantHubStatus::Local | AssistantHubStatus::Ready => None,
            AssistantHubStatus::Connecting | AssistantHubStatus::Loading => Some(format!(
                "Connecting to primary assistant hub \u{201c}{name}\u{201d}\u{2026}"
            )),
            AssistantHubStatus::Unsupported(_) => Some(format!(
                "Primary assistant hub \u{201c}{name}\u{201d} runs an older oxi build without \
                 assistant.* support. Update oxi on {name} to use it as the hub."
            )),
            AssistantHubStatus::Offline(err) => Some(format!(
                "Primary assistant hub \u{201c}{name}\u{201d} is offline ({err}). No local \
                 assistant chat or schedule was created."
            )),
        }
    }

    /// Why nothing can be asked of the assistant's server now: its hub is unavailable, or the
    /// server it follows without one is not connected.
    fn assistant_unavailable_message(&self) -> Option<String> {
        self.assistant_hub_unavailable_message().or_else(|| {
            let host = self.assistant_daemon_host();
            if self.remote.connected(host).is_some() {
                None
            } else if host != LOCAL_MACHINE {
                let name = self.conv.servers.display_name(host);
                Some(format!("Not connected to {name}"))
            } else {
                self.uses_local_daemon()
                    .then(|| "The oxi server in the background is not connected".into())
            }
        })
    }

    /// What its tabs keep for the server it is on.
    fn assistant_panel(&mut self) -> &mut AssistantPanel {
        let host = self.assistant_daemon_host().to_string();
        self.conv.assistant_panels.by_host.entry(host).or_default()
    }

    /// Work the assistant handed to project chats that is still going, or was interrupted and
    /// waits for the user: what Home lists, and the sidebar row counts from anywhere in the app.
    fn assistant_tasks(&self) -> Vec<&super::remote::DaemonDelegationRow> {
        let host = self.assistant_daemon_host();
        self.remote
            .delegations
            .iter()
            .filter(|t| {
                t.host == host
                    && !t.is_worker()
                    && (!t.status.state.ended()
                        || t.status.state == crate::delegation::TaskState::Interrupted)
                    && crate::assistant::is_assistant_workspace(&daemon_location(
                        &t.host,
                        &t.parent_root,
                    ))
            })
            .collect()
    }

    fn assistant_info(&self) -> Option<&AssistantInfo> {
        self.remote.assistants.get(self.assistant_daemon_host())
    }

    /// Whether the assistant row should be shown. Always true when a remote hub is pinned
    /// (so its offline / update-required state stays visible) or when local; for an unpinned
    /// remote server, only once it answered `assistant.get`.
    fn assistant_available(&self) -> bool {
        !self.conv.settings.assistant_hosts.is_empty()
            || self.conv.settings.assistant_hub_host().is_some()
            || self.conv.servers.active.host().is_none()
            || self.assistant_info().is_some()
    }

    /// Workspace `wi` belongs to an assistant, here or on a server.
    pub(crate) fn is_assistant_workspace(&self, wi: usize) -> bool {
        self.conv
            .workspaces
            .get(wi)
            .is_some_and(|w| crate::assistant::is_assistant_workspace(&w.root_path))
    }

    /// The primary/active assistant workspace, when it is open in the app.
    pub(crate) fn assistant_workspace(&self) -> Option<usize> {
        self.assistant_workspace_on(self.assistant_daemon_host())
    }

    /// The assistant workspace belonging to daemon `host`, when open in the app.
    pub(super) fn assistant_workspace_on(&self, host: &str) -> Option<usize> {
        (0..self.conv.workspaces.len()).find(|&wi| {
            self.is_assistant_workspace(wi)
                && if host == LOCAL_MACHINE {
                    !crate::remote::is_remote(&self.conv.workspaces[wi].root_path)
                } else {
                    crate::remote::host_of(&self.conv.workspaces[wi].root_path) == Some(host)
                }
        })
    }

    /// Switch the open assistant view to a newly rotated chapter once its session is listed,
    /// unless the user is busy on the old turn or actively typing a draft.
    pub(super) fn try_switch_assistant_chapter(&mut self, host: &str) {
        let Some(target) = self
            .remote
            .assistants
            .get(host)
            .and_then(|info| info.pending_chapter.clone())
        else {
            return;
        };
        let Some(wi) = self.assistant_workspace_on(host) else {
            return;
        };
        let Some(si) = self.conv.workspaces[wi]
            .sessions
            .iter()
            .position(|s| s.session_file.as_deref() == Some(target.as_str()))
        else {
            return;
        };
        let mut outgoing = None;
        let mut known = false;
        if let Some(info) = self.remote.assistants.get_mut(host) {
            info.pending_chapter = None;
            known = std::mem::take(&mut info.pending_chapter_known);
            outgoing = info.pending_chapter_from.take();
        }
        let active_si = self.conv.workspaces[wi].active;
        let active_key = self.session_key(wi, active_si);
        // Not another chat of the assistant's, opened from History.
        let shows_outgoing = outgoing.is_some()
            && self.conv.workspaces[wi].sessions[active_si].session_file == outgoing;
        if self.conv.active_workspace == wi
            && self.assistant_daemon_host() == host
            && active_si != si
            && shows_outgoing
            && !self.chat_is_busy(active_key)
            && !self.chat_has_draft(active_key)
        {
            self.snapshot_outgoing_chapter(wi, active_si, si, &target);
            // The new chapter shows the old one above it: its own tab would only pile up. It
            // stays in History. Not when that is a guess, nor while something it started still
            // runs, which closing would ask to stop.
            let close = known && self.chat_stops(wi, active_si).is_empty();
            self.show_chapter_in_place(wi, active_si, si, close);
        }
    }

    /// Show chat `new` of workspace `wi` where the tab of chat `old` is, closing that one with
    /// `close`. A file, terminal or page in front of the old chat, or in the focused group,
    /// stays in front.
    fn show_chapter_in_place(&mut self, wi: usize, old: usize, new: usize, close: bool) {
        let old_tab = self.chat_tab_of(wi, old);
        let mut keep_in_front = Vec::new();
        if let (Some(old_tab), Some(layout)) = (old_tab, self.active_layout())
            && let Some(group) = layout.group_of(old_tab)
        {
            let tabs = layout.group(group);
            let index = tabs
                .and_then(|g| g.tabs().iter().position(|tab| *tab == old_tab))
                .map_or(usize::MAX, |at| at + 1);
            keep_in_front.extend(tabs.and_then(|g| g.active()));
            keep_in_front.extend(layout.active_tab());
            keep_in_front.retain(|tab| *tab != old_tab);
            match self.chat_tab_of(wi, new) {
                Some(tab) => {
                    self.apply_layout(wi, Command::Move { tab, group, index });
                }
                None => self.open_chat_tab(wi, new, Place::After(old_tab)),
            }
        }
        self.select_session_in_workspace(wi, new);
        if close {
            self.close_chat_row(wi, old);
        }
        if !keep_in_front.is_empty() {
            for tab in keep_in_front {
                self.apply_layout(wi, Command::Focus(tab));
            }
            self.follow_layout();
            self.focus_active_view_next_frame();
        }
    }

    /// Hand the outgoing chapter's transcript to the incoming one as an archived chapter before
    /// switching to it, so the transcript stays continuous with zero flash. Every chat keeps its
    /// own `chapter_history`: the chain moves along to the new chapter.
    fn snapshot_outgoing_chapter(
        &mut self,
        wi: usize,
        outgoing_si: usize,
        incoming_si: usize,
        incoming_file: &str,
    ) {
        let outgoing = &self.conv.workspaces[wi].sessions[outgoing_si];
        let Some(outgoing_id) = outgoing.session_file.clone() else {
            return;
        };
        if !outgoing.messages_loaded || outgoing.messages.is_empty() {
            return;
        }
        let rotated_at = self.conv.workspaces[wi].sessions[incoming_si]
            .previous_chapter
            .as_ref()
            .map(|l| l.rotated_at)
            .filter(|&t| t > 0)
            .unwrap_or_else(|| chrono::Local::now().timestamp());
        let archived = super::state::ArchivedChapter {
            id: outgoing_id.clone(),
            rotated_at,
            messages: outgoing.messages.clone(),
            previous_chapter: outgoing.previous_chapter.clone(),
        };
        let outgoing_key = self.session_key(wi, outgoing_si);
        let incoming_key = self.session_key(wi, incoming_si);
        let mut history = std::mem::take(&mut self.transcript_mut(outgoing_key).chapter_history);
        if history.active_file.as_deref() != Some(outgoing_id.as_str()) {
            history.reset(Some(incoming_file.to_string()));
        } else {
            history.active_file = Some(incoming_file.to_string());
            history.loading_prev = None;
            history.failed.clear();
            history.awaiting_prepend_delta = false;
        }
        if !history.chapters.iter().any(|c| c.id == archived.id) {
            history.chapters.push(archived);
        }
        self.transcript_mut(incoming_key).chapter_history = history;
    }

    /// Ensure the `chapter_history` of the assistant chat at `key` targets its session file.
    pub(super) fn sync_chapter_history(&mut self, key: SessionKey) {
        if !self.is_assistant_workspace(key.workspace_idx) {
            return;
        }
        let active_file = self.session_by_key(key).session_file.clone();
        let history = &mut self.transcript_mut(key).chapter_history;
        if history.active_file != active_file {
            history.reset(active_file);
        }
    }

    /// Auto-preload only the immediately preceding chapter (`N-1`) when opening an assistant
    /// chapter that has no archived chapters loaded yet.
    pub(super) fn maybe_preload_previous_chapter(&mut self) {
        let key = self.active_session_key();
        self.sync_chapter_history(key);
        let history = &self.transcript_mut(key).chapter_history;
        if !history.chapters.is_empty() || history.loading_prev.is_some() {
            return;
        }
        self.load_previous_chapter(key);
    }

    /// Fetch the next older chapter in the chain of the assistant chat at `key` into its
    /// `chapter_history` without attaching or adding it as a live session.
    pub(super) fn load_previous_chapter(&mut self, key: SessionKey) {
        if !self.is_assistant_workspace(key.workspace_idx) {
            return;
        }
        let Some(active_file) = self.session_by_key(key).session_file.clone() else {
            return;
        };
        self.sync_chapter_history(key);
        let newest_link = self.session_by_key(key).previous_chapter.clone();
        let history = &self.transcript_mut(key).chapter_history;
        if history.loading_prev.is_some() {
            return;
        }
        let next_link = match history.chapters.first() {
            Some(chapter) => chapter.previous_chapter.clone(),
            None => newest_link,
        };
        let Some(link) = next_link else {
            return;
        };
        if history.chapters.iter().any(|c| c.id == link.id) || history.failed.contains(&link.id) {
            return;
        }
        if let Some((host, raw_chat)) = self.daemon_split_path(&link.id)
            && (self.is_remote_key(key)
                || (self.is_daemon_key(key) && self.local_daemon_connected()))
        {
            let root = self.conv.workspaces[key.workspace_idx].root_path.clone();
            let root_path = crate::remote::path_of(&root).to_string();
            let Some(client) = self.remote.connected(&host) else {
                return;
            };
            let pending = client.request(
                "chat.get",
                json!({ "root": root_path, "chat": raw_chat, "from": 0 }),
            );
            self.transcript_mut(key).chapter_history.loading_prev = Some(link.id.clone());
            self.remote.asked.push((
                super::remote::Asked::ArchivedChapter {
                    active_file,
                    link,
                    host,
                },
                pending,
            ));
            return;
        }
        let loaded = crate::session_store::load_session_messages_with_wire(&link.id);
        let history = &mut self.transcript_mut(key).chapter_history;
        match loaded {
            Some((loaded, _)) => {
                history.prepend(super::state::ArchivedChapter {
                    id: link.id,
                    rotated_at: link.rotated_at,
                    messages: loaded.messages,
                    previous_chapter: loaded.previous_chapter,
                });
            }
            None => {
                history.failed.insert(link.id);
            }
        }
    }

    /// Go to the assistant's conversation: its most recent chat, or a new one.
    pub(crate) fn open_assistant(&mut self) {
        if let Some(hub) = self.conv.settings.assistant_hub_host().map(str::to_string) {
            self.ensure_remote_connected(&hub);
            if let Some(message) = self.assistant_hub_unavailable_message() {
                self.conv.sidebar.notice = Some(message.clone());
                self.notify_composer(message);
                return;
            }
        }
        if self.assistant_workspace().is_none() {
            let target_host = self.assistant_daemon_host();
            let root = if target_host != LOCAL_MACHINE {
                self.assistant_info().map(|info| info.root.clone())
            } else {
                let dir = crate::assistant::chats_dir();
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    self.notify_composer(format!("Could not create {}: {e}", dir.display()));
                    return;
                }
                Some(dir.to_string_lossy().to_string())
            };
            let Some(root) = root else {
                let msg = "Update oxi on this server to use its assistant.";
                self.conv.sidebar.notice = Some(msg.into());
                self.notify_composer(msg);
                return;
            };
            self.open_workspace_path(root);
        }
        // Opening may have been blocked, e.g. by an unsaved file.
        let Some(wi) = self.assistant_workspace() else {
            return;
        };
        let workspace = &self.conv.workspaces[wi];
        let blank = |si: usize| {
            let s = &workspace.sessions[si];
            s.session_file.is_none() && s.messages.is_empty()
        };
        // "Start fresh" and a look elsewhere: still a new conversation.
        let authoritative = self
            .assistant_info()
            .and_then(|i| i.chat.as_ref())
            .and_then(|id| {
                workspace
                    .sessions
                    .iter()
                    .position(|s| s.session_file.as_ref() == Some(id))
            });
        let si = if !self.conv.settings.assistant_hosts.is_empty()
            && let Some(si) = authoritative
        {
            si
        } else if workspace.sessions.len() > 1 && blank(workspace.active) {
            workspace.active
        } else {
            (0..workspace.sessions.len())
                .filter(|&si| !blank(si))
                .max_by_key(|&si| workspace.sessions[si].modified)
                .unwrap_or(workspace.active)
        };
        self.select_session_in_workspace(wi, si);
        self.reveal_chat_view();
        self.conv.composers.focus_next_frame = true;
        // It runs on after an update until its chats are done; an older one answers this chat
        // like any other.
        if self.local_daemon_connected()
            && self.conv.servers.active.host().is_none()
            && self.assistant_info().is_none()
        {
            self.notify_composer(
                "The oxi server in the background is an older version, without the assistant's \
                 tools. Restart it in Settings > Server.",
            );
        }
    }

    /// A new conversation with the assistant; the old one stays in History.
    pub(crate) fn start_fresh_assistant(&mut self) {
        self.open_assistant();
        if self.assistant_workspace() != Some(self.conv.active_workspace) {
            return;
        }
        let session = self.active_session();
        if session.session_file.is_some() || !session.messages.is_empty() {
            self.new_chat();
        }
    }

    /// What a new conversation in `root` talks to when that is the assistant's folder: the agent
    /// picked there before, else the Router. `None` leaves it to the usual defaults.
    pub(super) fn assistant_default_config(&self, root: &str) -> Option<SessionConfig> {
        if !crate::assistant::is_assistant_workspace(root) {
            return None;
        }
        let (settings, path) = match crate::remote::split(root) {
            Some((host, path)) => {
                let cache = self.remote.settings.get(host)?;
                if cache.status != super::remote::RemoteSettingsStatus::Ready {
                    return None;
                }
                (&cache.current, path)
            }
            None => (&self.conv.settings, root.into()),
        };
        settings
            .acp_workspace_preferences
            .get(path.as_ref())
            .filter(|preference| preference.config.provider.is_acp())
            .map(|preference| preference.config.clone())
            .or_else(|| crate::assistant::default_config(settings))
    }

    /// The chat about to be shown is in workspace `next`. The assistant's model (the Router,
    /// unless changed there) is its own: what new project chats use must not follow it.
    pub(super) fn keep_project_config(&mut self, next: usize) {
        let from = self.is_assistant_workspace(self.conv.active_workspace);
        self.keep_project_config_from(from, next);
    }

    /// The same when the shown workspace is gone already; `from` is whether it was the
    /// assistant's.
    pub(super) fn keep_project_config_from(&mut self, from: bool, next: usize) {
        let to = self.is_assistant_workspace(next);
        if !from && to {
            self.conv.project_config = Some(SessionConfig::from_provider(
                self.conv.settings.active_config(),
            ));
        } else if from
            && !to
            && let Some(config) = self.conv.project_config.take()
        {
            config.apply_to_settings(&mut self.conv.settings);
        }
    }

    // ---- what the server says ----------------------------------------------------------------

    pub(super) fn on_assistant_answer(&mut self, host: String, result: Result<Value, String>) {
        match result {
            Ok(value) => {
                self.remote.assistant_errors.remove(&host);
                if let Some(mut info) = AssistantInfo::from_wire(&host, &value) {
                    if let Some(prev) = self.remote.assistants.get(&host) {
                        info.unseen = prev.unseen;
                        info.pending_chapter = prev.pending_chapter.clone();
                        info.pending_chapter_from = prev.pending_chapter_from.clone();
                        info.pending_chapter_known = prev.pending_chapter_known;
                    }
                    self.remote.assistants.insert(host, info);
                }
            }
            // An older server (`unknown method: assistant.get`) or a temporary error.
            Err(e) => {
                log::info!("assistant.get on `{host}`: {e}");
                self.remote.assistant_errors.insert(host, e);
            }
        }
    }

    /// Returns whether the state should be read again.
    pub(super) fn on_assistant_notification(
        &mut self,
        host: &str,
        method: &str,
        params: &Value,
    ) -> bool {
        match method {
            "schedules" => {
                if let Some(info) = self.remote.assistants.get_mut(host) {
                    info.schedules = schedules_from_wire(&params["schedules"]);
                }
                false
            }
            "assistant_memory" => {
                if let Some(info) = self.remote.assistants.get_mut(host) {
                    info.memory = memory_from_wire(&params["memory"]);
                }
                false
            }
            "assistant_context" => {
                let mut reload_chat = false;
                if let Some(info) = self.remote.assistants.get_mut(host) {
                    if let Some(ctx) = AssistantContextInfo::from_wire(&params["context"]) {
                        info.context = Some(ctx);
                    }
                    if let Some(chat) = params["chat"].as_str() {
                        let full = daemon_location(host, chat);
                        let previous = info.chat.replace(full.clone());
                        reload_chat = previous.as_deref() != Some(full.as_str());
                        // `null` when the chat was only compacted; missing from an older server.
                        let (from, known) = match params.get("rotated_from") {
                            Some(from) => {
                                (from.as_str().map(|from| daemon_location(host, from)), true)
                            }
                            None => (previous.filter(|_| reload_chat), false),
                        };
                        if let Some(from) = from {
                            reload_chat = true;
                            // A chapter that was never shown is skipped: the view is still on
                            // the one before it.
                            if info.pending_chapter.as_deref() != Some(from.as_str()) {
                                info.pending_chapter_from = Some(from);
                                info.pending_chapter_known = known;
                            }
                            info.pending_chapter = Some(full);
                        }
                    }
                }
                if reload_chat {
                    self.try_switch_assistant_chapter(host);
                }
                reload_chat
            }
            "turn" => {
                let chat = daemon_location(host, params["chat"].as_str().unwrap_or_default());
                if let Some(info) = self.remote.assistants.get_mut(host)
                    && info.chat.as_deref() == Some(chat.as_str())
                {
                    info.running = params["running"].as_bool().unwrap_or(false);
                }
                false
            }
            "assistant_delivery" => {
                let shown = self.assistant_shown();
                if let Some(info) = self.remote.assistants.get_mut(host) {
                    info.unseen = !shown;
                }
                self.notify_assistant_delivery(host, params);
                true
            }
            "chats_changed" => {
                let root = daemon_location(host, params["root"].as_str().unwrap_or_default());
                self.remote
                    .assistants
                    .get(host)
                    .is_some_and(|info| info.root == root)
            }
            _ => false,
        }
    }

    fn route_assistant_action(&mut self, method: &str, params: Value, failed: &'static str) {
        if let Some(message) = self.assistant_hub_unavailable_message() {
            self.conv.sidebar.notice = Some(message);
            return;
        }
        let host = self.assistant_daemon_host().to_string();
        self.remote_action(&host, method, params, failed);
    }

    /// Send what a form holds to the assistant's server. The form keeps the result: the save that
    /// is on its way, or why it could not be sent.
    fn send_assistant_form(&mut self, method: &str, params: Value) -> SaveState {
        let failed = |error: String| SaveState {
            asked: None,
            error: Some(error),
        };
        if let Some(message) = self.assistant_hub_unavailable_message() {
            return failed(message);
        }
        let host = self.assistant_daemon_host().to_string();
        self.conv.assistant_panels.saves += 1;
        let id = self.conv.assistant_panels.saves;
        if !self.remote_save_assistant_form(&host, method, params, id) {
            return failed("Not connected to the assistant's server".into());
        }
        SaveState {
            asked: Some(id),
            error: None,
        }
    }

    /// The server answered save `id`: its form closes, or shows what is wrong. The form may be
    /// gone by then.
    pub(super) fn on_assistant_form_saved(&mut self, id: u64, result: Result<Value, String>) {
        let mut panels = self.conv.assistant_panels.by_host.values_mut();
        let taken = panels
            .any(|panel| panel.memory.settle(id, &result) || panel.schedules.settle(id, &result));
        if let (false, Err(error)) = (taken, result) {
            self.conv.sidebar.notice = Some(format!("Could not save: {error}"));
        }
    }

    // ---- sidebar -----------------------------------------------------------------------------

    /// Its conversation is what the user looks at.
    pub(super) fn assistant_shown(&self) -> bool {
        self.assistant_workspace() == Some(self.conv.active_workspace)
    }

    /// Work it handed to a project waits for the user.
    pub(super) fn assistant_needs_answer(&self) -> bool {
        self.assistant_tasks().iter().any(|t| t.needs_approval)
    }

    /// Show `tab`, one of its own, from anywhere: its chat comes with it.
    pub(super) fn show_assistant_tab(&mut self, tab: crate::settings::RightSidebarTab) {
        if !self.assistant_shown() {
            self.open_assistant();
        }
        self.show_right_sidebar_tab(tab);
    }

    fn assistant_row_state(&self) -> RowState {
        if self.assistant_needs_answer() {
            return RowState::NeedsYou;
        }
        let Some(wi) = self.assistant_workspace() else {
            return match self.assistant_info() {
                Some(info) if info.running => RowState::Running,
                Some(info) if info.unseen => RowState::Unread,
                _ => RowState::Idle,
            };
        };
        let mut state = RowState::Idle;
        for si in 0..self.conv.workspaces[wi].sessions.len() {
            let key: SessionKey = self.session_key(wi, si);
            let run = self.run_state(key);
            if run.is_some_and(|run| run.pending_approval.is_some()) {
                return RowState::NeedsYou;
            }
            if self.session_row_is_running(wi, si) {
                state = RowState::Running;
            } else if state == RowState::Idle && self.chat_unseen(wi, si) {
                state = RowState::Unread;
            }
        }
        match self.assistant_info() {
            Some(info) if state == RowState::Idle && info.running => RowState::Running,
            Some(info) if state == RowState::Idle && info.unseen => RowState::Unread,
            _ => state,
        }
    }

    /// The fixed row above the projects.
    pub(super) fn render_assistant_row(&mut self, ui: &mut Ui) {
        if !self.assistant_available() {
            return;
        }
        self.hub_banner(ui, false);
        let active = self.assistant_shown();
        if active {
            let host = self.assistant_daemon_host().to_string();
            if let Some(info) = self.remote.assistants.get_mut(&host) {
                info.unseen = false;
            }
        }
        let state = self.assistant_row_state();
        let hub_status = self.assistant_hub_status();
        let hub_name = self.assistant_hub_display_name();
        let working = self
            .assistant_tasks()
            .iter()
            .filter(|t| !t.status.state.ended())
            .count();
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), CONTROL_HEIGHT),
            Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                ui.is_enabled(),
                active,
                "Assistant",
            )
        });
        let radius = CornerRadius::same(RADIUS_ROW);
        if active {
            ui.painter().rect_filled(rect, radius, c_row_active());
        } else if ui.rect_contains_pointer(rect) || response.has_focus() {
            ui.painter().rect_filled(rect, radius, c_row_hover());
        }
        chrome::keyboard_focus_ring(ui, &response, radius);
        let glyph = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 15.0, rect.center().y),
            egui::Vec2::splat(12.0),
        );
        if state == RowState::Running {
            paint_spinner(ui, glyph, c_accent());
        } else {
            ui.painter().text(
                glyph.center(),
                egui::Align2::CENTER_CENTER,
                ICON_MAGIC,
                FontId::new(FS_SMALL, icon_font()),
                c_accent(),
            );
        }
        let title = ui.painter().text(
            egui::pos2(rect.left() + 28.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            "Assistant",
            FontId::new(FS_SMALL, strong_font()),
            c_text_strong(),
        );
        let status = match state {
            RowState::NeedsYou => Some(("needs you".to_string(), c_accent())),
            RowState::Unread => Some(("new answer".to_string(), c_accent())),
            RowState::Idle | RowState::Running => match (&hub_status, &hub_name) {
                (AssistantHubStatus::Unsupported(_), _) => {
                    Some(("update".to_string(), c_warning_fg()))
                }
                (AssistantHubStatus::Offline(_), _) => {
                    Some(("offline".to_string(), c_warning_fg()))
                }
                (AssistantHubStatus::Connecting | AssistantHubStatus::Loading, _) => {
                    Some(("connecting".to_string(), c_text_faint()))
                }
                // What it has going on in projects, so it is clear it did not forget.
                _ if working > 0 => Some((
                    if working == 1 {
                        "1 task running".to_string()
                    } else {
                        format!("{working} tasks running")
                    },
                    c_accent(),
                )),
                (AssistantHubStatus::Ready, Some(name)) => Some((name.clone(), c_text_faint())),
                _ => None,
            },
        };
        if let Some((text, color)) = status {
            let right = rect.right() - 8.0;
            let galley = ui
                .painter()
                .layout_no_wrap(text, FontId::proportional(FS_TINY), color);
            if right - galley.size().x > title.right() + 6.0 {
                let pos = egui::pos2(
                    right - galley.size().x,
                    rect.center().y - galley.size().y * 0.5,
                );
                ui.painter().galley(pos, galley, color);
            }
        }
        let hover = match (&hub_status, &hub_name) {
            (AssistantHubStatus::Ready, Some(name)) => format!(
                "Primary assistant hub on {name} · Connected\nSame chat, memory, and schedules across your devices"
            ),
            (AssistantHubStatus::Connecting | AssistantHubStatus::Loading, Some(name)) => {
                format!("Primary assistant hub on {name} · Connecting\u{2026}")
            }
            (AssistantHubStatus::Unsupported(_), Some(name)) => format!(
                "Primary assistant hub on {name} runs an older oxi build without assistant.* support. Update oxi on {name}."
            ),
            (AssistantHubStatus::Offline(err), Some(name)) => format!(
                "Primary assistant hub on {name} · Offline ({err})\nNo local schedules are created while a remote hub is set."
            ),
            _ => "One chat that knows all your projects, starts work in them and does things on a schedule".to_string(),
        };
        let response = response.on_hover_text(hover);
        // Its chat cannot open without the hub: the click offers what gets it back instead.
        if self.assistant_hub_unavailable_message().is_some() {
            let toggle = response.clicked() || response.secondary_clicked();
            chrome::button_menu(&response)
                .open_memory(toggle.then_some(egui::SetOpenCommand::Toggle))
                .show(|ui| self.render_assistant_menu(ui));
            return;
        }
        chrome::context_menu(&response, |ui| self.render_assistant_menu(ui));
        if response.clicked() {
            self.close_subagent(ui.ctx(), self.active_session_key());
            self.open_assistant();
        }
    }

    fn render_assistant_menu(&mut self, ui: &mut Ui) {
        ui.set_width(240.0);
        let unavailable = self.assistant_hub_unavailable_message();
        if let Some(message) = &unavailable {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    let text = RichText::new(message).size(FS_TINY).color(c_warning_fg());
                    ui.add(egui::Label::new(text).wrap());
                });
            if chrome::menu_item_row(ui, Some(ICON_REFRESH), "Reconnect", None, false, false)
                .clicked()
            {
                self.reconnect_assistant_hub();
                ui.close();
            }
            for host in self.remote.hub.fallback_choices() {
                let label = format!("Use {host} now");
                if chrome::menu_item_row(ui, Some(ICON_SERVER), &label, None, false, false)
                    .clicked()
                {
                    self.remote.hub.use_fallback(host);
                    ui.close();
                }
            }
            ui.separator();
        }
        ui.add_enabled_ui(unavailable.is_none(), |ui| {
            if chrome::menu_item_row(ui, Some(ICON_MAGIC), "Open", None, false, false).clicked() {
                self.open_assistant();
                ui.close();
            }
            let fresh =
                chrome::menu_item_row(ui, Some(ICON_PLUS), "Start fresh", None, false, false);
            if fresh.on_hover_text(home::START_FRESH_HINT).clicked() {
                self.start_fresh_assistant();
                ui.close();
            }
        });
    }

    /// Try the server the assistant is on again, and its primary when that is another.
    fn reconnect_assistant_hub(&mut self) {
        let settings = &self.conv.settings;
        let primary = settings.assistant_hosts.first().map(String::as_str);
        let primary = primary
            .map(hub::transport)
            .or(settings.assistant_hub_host());
        let mut hosts = vec![self.assistant_daemon_host().to_string()];
        hosts.extend(primary.map(str::to_string));
        hosts.dedup();
        for host in hosts {
            if host == LOCAL_MACHINE && !self.uses_local_daemon() {
                continue;
            }
            self.retry_remote_host(&host);
            self.remote_fetch_assistant(&host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{LlmProviderKind, RightSidebarTab};
    use egui::accesskit::Role;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    fn app_with(roots: &[&str]) -> OxiApp {
        crate::secrets::use_mock_store();
        crate::app_dirs::isolate_config_dir("assistant");
        let mut app = OxiApp::new();
        app.conv.no_workspace = false;
        app.active_workspace_mut().root_path = roots[0].into();
        // The tests may themselves run in a work tree.
        app.active_workspace_mut().worktree = None;
        for root in &roots[1..] {
            app.conv.workspaces.push(crate::app::state::Workspace {
                root_path: (*root).into(),
                sessions: vec![OxiApp::blank_session("New chat")],
                active: 0,
                sidebar_folded: false,
                pinned: Vec::new(),
                archived: Vec::new(),
                folded_groups: Vec::new(),
                worktree: None,
                added_at: None,
            });
        }
        app
    }

    fn assistant_root() -> String {
        crate::assistant::chats_dir().to_string_lossy().to_string()
    }

    #[test]
    fn reads_what_the_server_says() {
        let info = AssistantInfo::from_wire(
            "box",
            &json!({
                "root": "/home/me/oxi-assistant", "chat": "/c/s.jsonl", "running": true,
                "schedules": [
                    {"id": "a", "title": "Report", "when": "Every day at 08:00",
                     "cron": "0 8 * * *", "enabled": false, "next_run": null, "last_run": 5},
                    {"id": "b", "title": "Once", "when": "Once", "cron": null,
                     "enabled": false, "next_run": null, "last_run": 5},
                ],
            }),
        )
        .unwrap();
        assert_eq!(info.root, "ssh://box/home/me/oxi-assistant");
        assert!(crate::assistant::is_assistant_workspace(&info.root));
        assert_eq!(info.schedules[0].state(None), "Every day at 08:00 · paused");
        assert_eq!(info.schedules[1].state(Some("box")), "Once · done");
    }

    #[test]
    fn a_task_that_waits_for_the_user_shows_on_the_assistant_s_row() {
        let mut app = app_with(&["/tmp/project", &assistant_root()]);
        let task = |state: &str, waits: bool| {
            let row = json!({
                "parent": "/c/a.jsonl", "parent_root": assistant_root(),
                "work_root": "/tmp/project", "needs_approval": waits, "started_at": 5,
                "status": {"task": "t1", "state": state, "provider": "codexacp", "model": "m",
                           "title": "Fix", "chat": "/c/t.jsonl"},
            });
            crate::app::remote::DaemonDelegationRow::from_wire(LOCAL_MACHINE, &row).unwrap()
        };
        app.remote.delegations = vec![task("running", false)];
        assert_eq!(app.assistant_tasks().len(), 1);
        assert!(app.assistant_row_state() == RowState::Idle);
        app.remote.delegations = vec![task("running", true)];
        assert!(app.assistant_row_state() == RowState::NeedsYou);
        let row = &app.remote.delegations[0];
        assert_eq!(row.chat_root().as_deref(), Some("/tmp/project"));
        assert!(row.running_for().is_some());
        app.remote.delegations = vec![task("completed", false)];
        assert!(app.assistant_tasks().is_empty());
    }

    /// "Open" on work in a project the sidebar does not have brings the project in and shows the
    /// chat once it is listed.
    #[test]
    fn a_task_s_chat_opens_from_a_project_that_is_not_in_the_sidebar() {
        let mut app = app_with(&[&assistant_root()]);
        app.open_chat_in("/c/t.jsonl", Some("/nowhere/at/all"));
        assert_eq!(app.conv.workspaces.len(), 1, "its folder is gone");
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "open", "d");
        std::fs::create_dir_all(&dir).unwrap();
        let root = crate::session_store::normalize_root(&dir.to_string_lossy());
        let mut session = OxiApp::blank_session("Fix");
        session.messages = vec![crate::model::ChatMessage::user("Fix it", &[])];
        crate::session_store::save_session_messages(&root, &mut session).unwrap();
        let file = session.session_file.clone().unwrap();
        app.open_chat_in(&file, Some(&root));
        assert_eq!(app.active_workspace().root_path, root);
        assert_eq!(app.active_session().session_file, Some(file));
    }

    #[test]
    fn the_project_list_leaves_the_assistant_out() {
        let app = app_with(&["/tmp/project", &assistant_root()]);
        assert_eq!(app.sidebar_projects(), [0]);
        assert_eq!(app.assistant_workspace(), Some(1));
        assert_eq!(app.assistant_row_state(), RowState::Idle);
    }

    #[test]
    fn its_model_does_not_follow_the_user_back_to_a_project() {
        let mut app = app_with(&["/tmp/project", &assistant_root()]);
        app.conv.settings.active_provider = LlmProviderKind::ClaudeCodeAcp;
        app.keep_project_config(1);
        app.conv.active_workspace = 1;
        app.conv.settings.active_provider = LlmProviderKind::Router;
        app.keep_project_config(0);
        assert_eq!(
            app.conv.settings.active_provider,
            LlmProviderKind::ClaudeCodeAcp
        );
        assert!(app.conv.project_config.is_none());
    }

    #[test]
    fn a_delivery_marks_the_row_until_it_is_looked_at() {
        let mut app = app_with(&["/tmp/project"]);
        let info = AssistantInfo::from_wire(LOCAL_MACHINE, &json!({"root": assistant_root()}));
        app.remote
            .assistants
            .insert(LOCAL_MACHINE.into(), info.unwrap());
        assert_eq!(app.assistant_row_state(), RowState::Idle);
        let again = app.on_assistant_notification(
            LOCAL_MACHINE,
            "assistant_delivery",
            &json!({"seq": 1, "title": "Report", "text": "All good", "chat": "/c/s.jsonl"}),
        );
        assert!(again, "read the state again");
        assert_eq!(app.assistant_row_state(), RowState::Unread);
        // Reading the state again keeps the mark.
        app.on_assistant_answer(
            LOCAL_MACHINE.into(),
            Ok(json!({"root": assistant_root(), "running": false})),
        );
        assert_eq!(app.assistant_row_state(), RowState::Unread);
    }

    #[test]
    fn parses_memory_and_context_and_handles_notifications() {
        let mut app = app_with(&["/tmp/project"]);
        let info = AssistantInfo::from_wire(
            LOCAL_MACHINE,
            &json!({
                "root": assistant_root(),
                "memory": [
                    {"id": "m1", "section": "profile", "key": "Language", "content": "Romanian", "source": "user"}
                ],
                "context": {
                    "estimated_tokens": 4200,
                    "turns": 12,
                    "compact_at_turns": 24,
                    "compactions": 1,
                    "chapters_rotated": 2,
                    "compacting": false
                }
            }),
        )
        .unwrap();
        assert_eq!(info.memory.len(), 1);
        assert_eq!(info.memory[0].section_label(), "Profile");
        app.remote.assistants.insert(LOCAL_MACHINE.into(), info);

        let reload = app.on_assistant_notification(
            LOCAL_MACHINE,
            "assistant_memory",
            &json!({"memory": [
                {"id": "m1", "section": "open_loop", "key": "Deploy", "content": "Mac mini", "source": "assistant"}
            ]}),
        );
        assert!(!reload);
        assert_eq!(
            app.remote.assistants[LOCAL_MACHINE].memory[0].section_label(),
            "Open loop"
        );

        let reload = app.on_assistant_notification(
            LOCAL_MACHINE,
            "assistant_context",
            &json!({
                "chat": "/c/new-chapter.jsonl",
                "context": {"estimated_tokens": 500, "turns": 1, "compacting": false}
            }),
        );
        assert!(reload, "switching to a rotated chapter reloads chats");
        assert_eq!(
            app.remote.assistants[LOCAL_MACHINE].chat.as_deref(),
            Some("/c/new-chapter.jsonl")
        );
    }

    #[test]
    fn chapter_rotation_switches_active_assistant_session_when_idle() {
        let mut app = app_with(&["/tmp/project", &assistant_root()]);
        app.conv.active_workspace = 1;
        let mut old_session = OxiApp::blank_session("Old chapter");
        old_session.session_file = Some("/c/old-chapter.jsonl".into());
        old_session
            .messages
            .push(crate::model::ChatMessage::user("Earlier question", &[]));
        app.conv.workspaces[1].sessions = vec![old_session];
        app.conv.workspaces[1].active = 0;

        let info = AssistantInfo::from_wire(
            LOCAL_MACHINE,
            &json!({
                "root": assistant_root(),
                "chat": "/c/old-chapter.jsonl",
            }),
        )
        .unwrap();
        app.remote.assistants.insert(LOCAL_MACHINE.into(), info);

        // Notification arrives before `chats.list` includes the new chapter -> pending until listed.
        let reload = app.on_assistant_notification(
            LOCAL_MACHINE,
            "assistant_context",
            &json!({
                "chat": "/c/new-chapter.jsonl",
                "rotated_from": "/c/old-chapter.jsonl",
                "context": {"estimated_tokens": 300, "turns": 1, "compacting": false}
            }),
        );
        assert!(reload);
        assert_eq!(
            app.remote.assistants[LOCAL_MACHINE]
                .pending_chapter
                .as_deref(),
            Some("/c/new-chapter.jsonl")
        );
        assert_eq!(app.conv.workspaces[1].active, 0);

        // Once the new chapter is inserted at index 0 (shifting active to 1), switch cleanly to it.
        let mut new_session = OxiApp::blank_session("Assistant · 2026-12-21");
        new_session.session_file = Some("/c/new-chapter.jsonl".into());
        app.insert_session_row(1, new_session);
        assert_eq!(app.conv.workspaces[1].active, 1);
        app.try_switch_assistant_chapter(LOCAL_MACHINE);
        assert_eq!(app.conv.workspaces[1].active, 0);
        assert!(
            app.remote.assistants[LOCAL_MACHINE]
                .pending_chapter
                .is_none()
        );
        let key = app.active_session_key();
        let history = &app.transcript(key).unwrap().chapter_history;
        assert_eq!(history.active_file.as_deref(), Some("/c/new-chapter.jsonl"));
        assert_eq!(history.chapters.len(), 1);
        assert_eq!(history.chapters[0].id, "/c/old-chapter.jsonl");
        assert_eq!(history.chapters[0].messages.len(), 1);
        assert_eq!(history.chapters[0].messages[0].text, "Earlier question");

        // If the user has an unsent draft, do not yank them off their current session.
        let mut third_session = OxiApp::blank_session("Assistant · 2026-12-22");
        third_session.session_file = Some("/c/third-chapter.jsonl".into());
        app.insert_session_row(1, third_session);
        app.current_composer_mut().input = "Work in progress".into();
        app.on_assistant_notification(
            LOCAL_MACHINE,
            "assistant_context",
            &json!({
                "chat": "/c/third-chapter.jsonl",
                "rotated_from": "/c/new-chapter.jsonl",
                "context": {"estimated_tokens": 200, "turns": 1, "compacting": false}
            }),
        );
        assert_eq!(app.conv.workspaces[1].active, 1);
        assert!(
            app.remote.assistants[LOCAL_MACHINE]
                .pending_chapter
                .is_none()
        );
    }

    #[test]
    fn chapter_rotation_leaves_an_older_chat_opened_from_history_alone() {
        let mut app = app_with(&["/tmp/project", &assistant_root()]);
        app.conv.active_workspace = 1;
        let chat = |name: &str| {
            let mut session = OxiApp::blank_session(name);
            session.session_file = Some(format!("/c/{name}.jsonl"));
            session
                .messages
                .push(crate::model::ChatMessage::user(name, &[]));
            session
        };
        app.conv.workspaces[1].sessions = vec![chat("current"), chat("ancient"), chat("next")];
        app.conv.workspaces[1].active = 1;
        let info = AssistantInfo::from_wire(
            LOCAL_MACHINE,
            &json!({"root": assistant_root(), "chat": "/c/current.jsonl"}),
        )
        .unwrap();
        app.remote.assistants.insert(LOCAL_MACHINE.into(), info);

        app.on_assistant_notification(
            LOCAL_MACHINE,
            "assistant_context",
            &json!({
                "chat": "/c/next.jsonl",
                "rotated_from": "/c/current.jsonl",
                "context": {"estimated_tokens": 300, "turns": 1, "compacting": false}
            }),
        );

        let shown = app.active_session().session_file.as_deref();
        assert_eq!(shown, Some("/c/ancient.jsonl"), "the chat being read stays");
        assert!(app.conv.workspaces[1].archived.is_empty());
    }

    /// The assistant with chats `names` in tabs, the first one shown.
    fn app_with_assistant_chats(names: &[&str]) -> OxiApp {
        let mut app = app_with(&["/tmp/project", &assistant_root()]);
        app.conv.active_workspace = 1;
        app.conv.workspaces[1].sessions = names
            .iter()
            .map(|name| {
                let mut session = OxiApp::blank_session(*name);
                session.session_file = Some(format!("/c/{name}.jsonl"));
                session.messages_loaded = true;
                session
                    .messages
                    .push(crate::model::ChatMessage::user(name, &[]));
                session
            })
            .collect();
        app.conv.workspaces[1].active = 0;
        app.layout_chats_loaded(1);
        app.select_session_in_workspace(1, 0);
        let info = AssistantInfo::from_wire(
            LOCAL_MACHINE,
            &json!({"root": assistant_root(), "chat": format!("/c/{}.jsonl", names[0])}),
        )
        .unwrap();
        app.remote.assistants.insert(LOCAL_MACHINE.into(), info);
        app
    }

    fn context_says(app: &mut OxiApp, chat: &str, rotated_from: Option<&str>) {
        app.on_assistant_notification(
            LOCAL_MACHINE,
            "assistant_context",
            &json!({
                "chat": format!("/c/{chat}.jsonl"),
                "rotated_from": rotated_from.map(|from| format!("/c/{from}.jsonl")),
                "context": {"estimated_tokens": 300, "turns": 1, "compacting": false}
            }),
        );
    }

    #[test]
    fn compacting_another_assistant_chat_leaves_the_shown_one() {
        let mut app = app_with_assistant_chats(&["fresh", "compacted"]);
        context_says(&mut app, "compacted", None);
        let shown = app.active_session().session_file.as_deref();
        assert_eq!(shown, Some("/c/fresh.jsonl"));
        assert!(app.conv.workspaces[1].archived.is_empty());
        let key = app.session_key(1, 1);
        assert!(
            app.transcript(key)
                .is_none_or(|t| t.chapter_history.chapters.is_empty())
        );
    }

    #[test]
    fn a_new_chapter_takes_the_old_ones_place_and_leaves_the_terminal_in_front() {
        let mut app = app_with_assistant_chats(&["old", "new"]);
        // The old chapter alone on the right, a terminal in focus on the left with the new
        // chapter's tab, which a refresh put there.
        let old = app.chat_tab_of(1, 0).unwrap();
        app.apply_layout(1, Command::MoveToOther(old));
        let right = app.active_layout().unwrap().group_of(old).unwrap();
        let left = app.active_layout().unwrap().other_group(right).unwrap();
        app.apply_layout(
            1,
            Command::OpenTerminal {
                cwd: "/tmp".into(),
                place: Place::In(left),
            },
        );
        let terminal = app.active_layout().unwrap().active_tab().unwrap();

        context_says(&mut app, "new", Some("old"));

        let new = app.chat_tab_of(1, 1).unwrap();
        let layout = app.active_layout().unwrap();
        assert_eq!(layout.group_of(new), Some(right));
        assert_eq!(layout.group(right).unwrap().active(), Some(new));
        assert_eq!(layout.active_tab(), Some(terminal), "keeps the focus");
        assert!(app.chat_tab_of(1, 0).is_none(), "the old chapter's tab");
        assert!(app.conv.confirm_prompt.is_none());
        let shown = app.active_session().session_file.as_deref();
        assert_eq!(shown, Some("/c/new.jsonl"));
    }

    #[test]
    fn hub_status_distinguishes_local_ready_loading_unsupported_and_offline() {
        assert_eq!(
            hub_status_for(None, None, false, None),
            AssistantHubStatus::Local
        );
        assert_eq!(
            hub_status_for(
                Some("manus-mac-mini"),
                Some(ConnState::Connected),
                true,
                None
            ),
            AssistantHubStatus::Ready
        );
        assert_eq!(
            hub_status_for(
                Some("manus-mac-mini"),
                Some(ConnState::Connecting),
                false,
                None
            ),
            AssistantHubStatus::Connecting
        );
        assert_eq!(
            hub_status_for(
                Some("manus-mac-mini"),
                Some(ConnState::Connected),
                false,
                None
            ),
            AssistantHubStatus::Loading
        );
        assert_eq!(
            hub_status_for(
                Some("manus-mac-mini"),
                Some(ConnState::Connected),
                false,
                Some("unknown method: assistant.get")
            ),
            AssistantHubStatus::Unsupported("unknown method: assistant.get".into())
        );
        assert_eq!(
            hub_status_for(
                Some("manus-mac-mini"),
                Some(ConnState::Failed("ssh timeout".into())),
                false,
                None
            ),
            AssistantHubStatus::Offline("ssh timeout".into())
        );
        assert_eq!(
            hub_status_for(Some("manus-mac-mini"), None, false, None),
            AssistantHubStatus::Offline("Not connected".into())
        );
    }

    #[test]
    fn primary_hub_routes_assistant_and_blocks_offline_fallback() {
        let mut app = app_with(&["/tmp/project"]);
        assert_eq!(app.assistant_daemon_host(), LOCAL_MACHINE);
        assert!(app.assistant_available());

        app.conv
            .servers
            .servers
            .push(crate::app::servers::SavedServer {
                host: "manus-mac-mini".into(),
                label: Some("mac-mini".into()),
                color: None,
            });
        app.conv
            .settings
            .set_primary_assistant_host(Some("manus-mac-mini".into()));

        // Routing pins to the hub even while viewing Local projects.
        assert_eq!(
            app.conv.servers.active,
            crate::app::servers::ServerScope::Local
        );
        assert_eq!(app.assistant_daemon_host(), "manus-mac-mini");
        assert!(
            app.assistant_available(),
            "row stays visible with offline/update status"
        );

        // No fallback to local workspace or local schedule creation when hub is unavailable.
        app.on_assistant_answer(
            "manus-mac-mini".into(),
            Err("unknown method: assistant.get".into()),
        );
        assert_eq!(
            app.remote
                .assistant_errors
                .get("manus-mac-mini")
                .map(String::as_str),
            Some("unknown method: assistant.get")
        );
        app.route_assistant_action("schedule.run", json!({"id": "a"}), "Could not run it");
        let notice = app.conv.sidebar.notice.as_deref().unwrap_or_default();
        assert!(
            notice.contains("mac-mini"),
            "notice should name hub: {notice}"
        );
        assert!(app.assistant_workspace().is_none());
    }

    #[test]
    fn aligning_server_keeps_project_scope_when_opening_hub_assistant() {
        let mut app = app_with(&[
            "/Users/manu/Projects/oxi",
            "ssh://manus-mac-mini/Users/manu/oxi-assistant",
            "ssh://manus-mac-mini/Users/manu/Projects/oxi",
        ]);
        app.conv
            .servers
            .servers
            .push(crate::app::servers::SavedServer {
                host: "manus-mac-mini".into(),
                label: Some("mac-mini".into()),
                color: None,
            });
        app.conv
            .settings
            .set_primary_assistant_host(Some("manus-mac-mini".into()));
        app.conv.servers.active = crate::app::servers::ServerScope::Local;

        // Remote project labels use the friendly server display name.
        assert_eq!(app.sidebar_project_label(0), "oxi");
        assert_eq!(app.sidebar_project_label(2), "oxi · mac-mini");

        // Opening the pinned hub assistant keeps the active project scope on Local.
        app.align_server_to_workspace(1);
        assert_eq!(
            app.conv.servers.active,
            crate::app::servers::ServerScope::Local
        );

        // Opening a regular remote project still switches server scope as usual.
        app.align_server_to_workspace(2);
        assert_eq!(
            app.conv.servers.active,
            crate::app::servers::ServerScope::remote("manus-mac-mini")
        );
    }

    /// The right sidebar alone in a window, on `tab` of the assistant's chat, with what its
    /// server said.
    pub(super) fn tab_harness(tab: RightSidebarTab, wire: Value) -> Tab {
        let mut app = app_with(&["/tmp/project", &assistant_root()]);
        app.conv.active_workspace = 1;
        app.conv.git_ui.rx = Some(std::sync::mpsc::channel().1);
        app.show_right_sidebar_tab(tab);
        let mut info = json!({"root": assistant_root()});
        let given = wire.as_object().unwrap().clone();
        info.as_object_mut().unwrap().extend(given);
        let info = AssistantInfo::from_wire(LOCAL_MACHINE, &info).unwrap();
        app.remote.assistants.insert(LOCAL_MACHINE.into(), info);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(300.0, 900.0))
            .build_ui_state(
                |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                    0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                    1 | 2 => {}
                    _ => app.render_right_sidebar(ui),
                },
                app,
            );
        harness.run_steps(6);
        harness
    }

    pub(super) type Tab = egui_kittest::Harness<'static, OxiApp>;

    pub(super) fn click(tab: &mut Tab, label: &str) {
        tab.get_by_role_and_label(Role::Button, label).click();
        tab.run_steps(3);
    }

    /// Types `text` in the field that shows `hint` or holds `hint`.
    pub(super) fn fill(tab: &mut Tab, hint: &str, text: &str) {
        let node = tab
            .query_all_by(|node| {
                let holds = node.value().is_some_and(|value| value == hint);
                holds || node.placeholder().is_some_and(|text| text == hint)
            })
            .next();
        node.unwrap_or_else(|| panic!("no field {hint:?}")).focus();
        tab.run_steps(2);
        tab.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        tab.run_steps(1);
        tab.event(egui::Event::Text(text.into()));
        tab.run_steps(3);
    }

    #[test]
    fn home_shows_the_work_the_conversation_and_what_waits() {
        let context = json!({"estimated_tokens": 90_400, "turns": 9, "compactions": 1,
                             "chapters_rotated": 1});
        let mut tab = tab_harness(RightSidebarTab::Home, json!({"context": context}));
        for text in ["Turns", "9", "Tokens", "90.4k", "Times compacted"] {
            tab.get_by_label(text);
        }
        for action in ["Start fresh", "New chapter", "Compact now"] {
            let button = tab.get_by_role_and_label(Role::Button, action);
            assert!(!button.accesskit_node().is_disabled(), "{action}");
        }
        assert!(tab.query_by_label("Working for you").is_none());
        assert!(tab.query_by_label("Hub").is_none());

        let row = json!({
            "parent": "/c/a.jsonl", "parent_root": assistant_root(),
            "work_root": "/tmp/project", "needs_approval": true,
            "status": {"task": "t1", "state": "running", "provider": "codexacp", "model": "m",
                       "title": "Fix the login", "chat": "/c/t.jsonl"},
        });
        let row = crate::app::remote::DaemonDelegationRow::from_wire(LOCAL_MACHINE, &row);
        tab.state_mut().remote.delegations = vec![row.unwrap()];
        tab.run_steps(3);
        tab.get_by_label("Fix the login");
        tab.get_by_role_and_label(Role::Button, "Answer");
        assert!(tab.state().assistant_needs_answer());
    }

    /// The row above the projects, in a window of its own.
    fn row_harness(app: OxiApp) -> Tab {
        let mut row = egui_kittest::Harness::builder()
            .with_size(egui::vec2(300.0, 400.0))
            .build_ui_state(
                |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                    0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                    1 | 2 => {}
                    _ => app.render_assistant_row(ui),
                },
                app,
            );
        row.run_steps(6);
        row
    }

    #[test]
    fn the_rows_click_opens_the_chat_and_its_menu_is_on_the_right_button() {
        let mut row = row_harness(app_with(&["/tmp/project", &assistant_root()]));
        row.get_by_label("Assistant").click_secondary();
        row.run_steps(3);
        row.get_by_label("Open");
        row.get_by_label("Start fresh");
        assert!(row.query_by_label("Reconnect").is_none());
        row.key_press(egui::Key::Escape);
        row.run_steps(3);
        assert!(!row.state().assistant_shown());
        row.get_by_label("Assistant").click();
        row.run_steps(3);
        assert!(row.state().assistant_shown());
    }

    #[test]
    fn without_its_hub_the_rows_click_offers_to_get_it_back() {
        let mut app = app_with(&["/tmp/project"]);
        app.conv
            .settings
            .set_primary_assistant_host(Some("mini".into()));
        let mut row = row_harness(app);
        row.get_by_label("Assistant").click();
        row.run_steps(3);
        row.get_by_role_and_label(Role::Button, "Reconnect");
        let open = row.get_by_role_and_label(Role::Button, "Open");
        assert!(open.accesskit_node().is_disabled());
    }

    #[test]
    fn its_tabs_open_with_its_chat_from_a_project() {
        let mut app = app_with(&["/tmp/project", &assistant_root()]);
        app.conv.right_sidebar.open = false;
        app.show_assistant_tab(RightSidebarTab::Scheduled);
        assert!(app.assistant_shown());
        assert!(app.right_sidebar_shows(RightSidebarTab::Scheduled));
    }

    /// Two servers can have different entries by the same id.
    #[test]
    fn a_draft_stays_with_the_server_it_was_written_for() {
        let mut tab = tab_harness(RightSidebarTab::Memory, json!({}));
        click(&mut tab, "Add a memory entry");
        tab.get_by_label("New entry");
        let app = tab.state_mut();
        let pinned = |app: &mut OxiApp, host: Option<&str>| {
            let settings = &mut app.conv.settings;
            settings.set_primary_assistant_host(host.map(str::to_string));
        };
        let root = "ssh://mini/home/me/oxi-assistant";
        app.conv.workspaces[0].root_path = root.into();
        app.conv.active_workspace = 0;
        pinned(app, Some("mini"));
        tab.run_steps(3);
        assert!(tab.query_by_label("New entry").is_none());
        let add = tab.get_by_role_and_label(Role::Button, "Add a memory entry");
        assert!(add.accesskit_node().is_disabled(), "mini is not connected");

        let app = tab.state_mut();
        app.conv.active_workspace = 1;
        pinned(app, None);
        tab.run_steps(3);
        tab.get_by_label("New entry");
    }
}
