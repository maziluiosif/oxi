//! Application state (`OxiApp`) and egui integration.

use std::path::PathBuf;

use eframe::egui;

use crate::model::{MsgRole, Session, SessionConfig};
use crate::session_store;
use crate::settings::AppSettings;

mod activity_window;
mod agent_handlers;
mod agent_status;
mod attachments;
pub(crate) mod browser_panel;
mod chat_close;
mod chat_history;
pub(crate) mod chat_search;
mod chat_status;
mod chat_sync;
mod chat_tabs;
mod chores;
mod commands;
mod compaction;
pub(crate) mod composer;
mod composer_helpers;
mod confirm;
mod connection;
mod conversation;
pub(crate) mod delegation;
#[cfg(test)]
mod demo_recording;
mod drafts;
mod eframe_app;
mod evidence_card;
mod file_explorer;
mod pull_requests;
mod stash;
pub(crate) use file_explorer::{hanging_paragraph, search_json, workspace_file_list};
mod focus_mode;
mod fork;
mod frame_stats;
mod git_panel;
mod image_gen_chat;
mod import_sessions;
mod input_history;
mod key_guard;
mod landing;
// The app uses the chat tab commands so far (ticket 09); closing, pinning, splits and the other
// tab kinds (tickets 10–19) use the rest.
#[cfg_attr(not(test), allow(dead_code))]
mod layout;
mod links;
#[cfg(target_os = "macos")]
pub(crate) mod macos_dnd;
mod main_area;
pub(crate) mod mentions;
#[cfg(target_os = "macos")]
mod menu_bar;
mod notify;
mod queue;
mod remote;
mod remote_admin;
mod review;
mod review_comments;
mod rewind;
mod right_sidebar;
mod selection_to_chat;
pub(crate) mod server_picker;
pub(crate) mod servers;
pub(crate) mod sessions;
mod settings_ui;
mod shortcuts_overlay;
mod sidebar;
mod split_view;
mod state;
mod status_bar;
mod streaming;
mod subagents;
mod subscription_status;
mod tab_pins;
mod tab_strip;
mod task_runner;
mod terminal_panel;
mod terminal_tabs;
pub(crate) mod title_gen;
mod transcripts;
mod turn_changes;
mod update_check;
pub(crate) mod worktree_setup;
mod worktrees;

pub use state::{
    ConnectionState, ConversationState, EditorDocument, LocalRuntimeState, ModelFetchMsg,
    PendingApproval, RunState, SessionKey, SessionRunState, SshTestMsg, Workspace,
};

pub struct OxiApp {
    pub conn: ConnectionState,
    pub flow: RunState,
    pub conv: ConversationState,
    /// Live PTY-backed shells for the bottom panel, one per tab; the first is created lazily
    /// on first open.
    pub terminals: Vec<crate::terminal::TerminalSession>,
    /// Index into `terminals` of the tab shown in the panel.
    pub active_terminal: usize,
    /// Shells preserved across workspace switches, keyed by workspace root; restored when that
    /// workspace becomes active again.
    pub parked_terminals: std::collections::HashMap<String, Vec<crate::terminal::TerminalSession>>,
    /// Recency order (oldest first, newest last) for `parked_terminals` LRU eviction.
    pub parked_terminal_lru: Vec<String>,
    /// Transient UI state for the bottom terminal panel (split pane, inline tab rename, find bar).
    pub(crate) terminal_ui: terminal_panel::TerminalUiState,
    /// The shells of the centre's terminal tabs, apart from the bottom panel's.
    pub(crate) terminal_tabs: terminal_tabs::TerminalTabs,
    /// Shared async executor for all agent runs.
    pub agent_executor: crate::agent::runner::AgentExecutor,
    /// SSH tunnels for `RemoteSsh` provider configs (e.g. Ollama/LM Studio on a LAN host).
    /// Cheap to clone; the actual tunnels live on a dedicated background thread/runtime
    /// started once here and kept alive for the life of the app.
    pub tunnels: crate::compute::TunnelManager,
    /// Persistent Claude Code (ACP) agent subprocesses, one per session. Cheap to clone; the
    /// subprocesses live on a dedicated background thread/runtime started once here.
    pub acp: crate::agent::acp::AcpManager,
    /// MCP server connections shared by every agent run (see [`crate::agent::mcp`]).
    pub mcp: crate::agent::mcp::McpManager,
    /// Local voice dictation engine (mic capture + lazy-loaded whisper model). Cheap to
    /// clone; lives on a dedicated background thread started once here. See
    /// [`crate::voice_engine`].
    pub voice: crate::voice_engine::VoiceManager,
    /// Windows bitmap-only clipboards do not generate egui paste events. This latches the
    /// physical Ctrl+V chord so one key press attaches at most one image.
    clipboard_image_paste_key_down: bool,
    /// Size of the fixed part of every request (system prompt + tool definitions), reused by the
    /// per-frame context meter. See [`OxiApp::estimated_session_context_chars`].
    context_overhead_cache: std::cell::RefCell<Option<composer::ContextOverhead>>,
    /// The native menu bar, installed once the window exists (see [`OxiApp::install_menu_bar`]).
    #[cfg(target_os = "macos")]
    menu_bar: Option<menu_bar::MenuBar>,
    /// Main-thread host for embedded native WebView tabs (`WKWebView` / `WebView2`), attached once
    /// the real GUI window exists (see [`OxiApp::attach_native_webview`]).
    pub(crate) native_webview: Option<crate::browser::webview::NativeWebViewHost>,
    /// Menu items and palette commands waiting to be replayed as input (see
    /// [`OxiApp::queue_action`]).
    queued_actions: Vec<commands::QueuedAction>,
    /// App actions due this frame, run from `logic`.
    pending_app_actions: Vec<commands::AppAction>,
    /// Notices chats another oxi process (the headless daemon) changed on disk.
    chat_watch: chat_sync::ChatDiskWatch,
    /// Holds off idle sleep while [`OxiApp::agent_is_working`].
    keep_awake: crate::keep_awake::KeepAwake,
    /// Unsent composer text, saved for the next start (see [`drafts`]).
    drafts: drafts::DraftStore,
    content_search: chat_search::ContentSearch,
    pull_requests: pull_requests::PullRequests,
    /// Set while Distraction Free mode hides the panels, with the ones it hid.
    distraction_free: Option<focus_mode::PanelsBefore>,
    /// Connections to the hosts of remote workspaces (see [`remote`]).
    pub(crate) remote: remote::RemoteState,
    /// Each worktree's tabs and `layout.json` (see [`chat_tabs`]).
    pub(crate) layouts: chat_tabs::Layouts,
    /// Finished notifications waiting to be sent (see [`notify`]).
    finished_notices: notify::FinishedNotices,
}

impl OxiApp {
    /// Install the native menu bar (macOS). Must run on the main thread once the event loop is
    /// up, i.e. from the eframe app creator.
    pub fn install_menu_bar(&mut self, _ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        {
            self.menu_bar = menu_bar::MenuBar::install(_ctx);
        }
    }

    /// Move keyboard focus to whatever view is actually showing: the editor when a
    /// document tab is active, the chat composer otherwise. Use this instead of setting
    /// `focus_chat_input_next_frame` directly so focus never lands on a hidden widget.
    pub(crate) fn focus_active_view_next_frame(&mut self) {
        self.conv.terminal_panel.focus_next_frame = false;
        self.conv.composer.focus_next_frame = false;
        self.conv.editor.focus_editor_next_frame = false;
        self.conv.editor.focus_find_next_frame = false;
        self.conv.editor.find_focus_editor_pending = false;
        match self.conv.editor.focus_target() {
            state::EditorFocusTarget::Editor => self.conv.editor.focus_editor_next_frame = true,
            // A terminal tab in front of the chat takes focus instead of the composer.
            state::EditorFocusTarget::ChatInput => {
                if !self.focus_terminal_tab_in_front() {
                    self.conv.composer.focus_next_frame = true;
                }
            }
        }
    }

    /// Bring the chat transcript to the front of the main content column, hiding whatever was
    /// covering it — an open editor tab or the history git-diff view. Selecting a session or
    /// starting a new chat should always surface that chat, no matter which view was showing.
    /// The editor tab is only stashed in `hidden_active` (never discarded), so its document and
    /// any unsaved edits stay recoverable when the editor is re-opened. The chat's tab comes to
    /// the front of the strip.
    pub(crate) fn reveal_chat_view(&mut self) {
        self.uncover_tab_view();
        self.focus_current_chat_tab();
    }

    /// Hides the editor and the history git-diff view so the tab in front shows (a terminal
    /// tab, say), without bringing the current chat's tab forward as
    /// [`OxiApp::reveal_chat_view`] does.
    pub(crate) fn uncover_tab_view(&mut self) {
        if self.conv.editor.active.is_some() {
            self.conv.editor.hidden_active = self.conv.editor.active.take();
        }
        self.conv.diff_view.open = false;
    }

    pub fn new() -> Self {
        crate::agent::tools::cleanup_stale_spill_files();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let cwd = std::fs::canonicalize(&cwd).unwrap_or(cwd);
        let root_path = cwd.to_string_lossy().to_string();
        let first_run = !AppSettings::config_path().exists();
        let settings = AppSettings::load();
        let startup_notice = startup_notice();
        crate::agent::activity_log::set_enabled(settings.activity_log_enabled);
        let right_sidebar = right_sidebar::RightSidebarState::from_settings(&settings);
        let browser_panel_open = settings.browser_panel_open;
        let browser_panel_width = settings.browser_panel_width;
        let browser_binary_path = settings.browser_binary_path.clone();
        let browser_mgr = crate::browser::BrowserManager::shared();
        browser_mgr.set_backend(settings.browser_backend);
        browser_mgr.set_custom_binary_path(&browser_binary_path);
        let _ = crate::browser::ipc::ensure_started();
        let last_active_workspace_root_path = settings.last_active_workspace_root_path.clone();
        let last_active_session_file = settings.last_active_session_file.clone();
        // Restore persisted workspaces. Launching from a project folder opens it too (first),
        // but a GUI launch (cwd `/` or home) adds nothing, so a removed workspace stays removed.
        let workspace_from_entry = |entry: &crate::settings::WorkspaceEntry| Workspace {
            root_path: entry.root_path.clone(),
            sessions: Self::initial_workspace_sessions(&entry.root_path, false),
            active: 0,
            sidebar_folded: entry.folded,
            pinned: entry.pinned.clone(),
            archived: entry.archived.clone(),
            folded_groups: entry.folded_groups.clone(),
            added_at: entry.added_at,
            worktree: (!crate::remote::is_remote(&entry.root_path))
                .then(|| crate::git::worktree::info(std::path::Path::new(&entry.root_path)))
                .flatten(),
        };
        let mut workspaces: Vec<Workspace> = settings
            .workspaces
            .iter()
            .map(workspace_from_entry)
            .collect();
        let launched_in_project =
            cwd.parent().is_some() && dirs::home_dir().is_none_or(|home| home != cwd);
        if launched_in_project && !workspaces.iter().any(|w| w.root_path == root_path) {
            workspaces.insert(
                0,
                workspace_from_entry(&crate::settings::WorkspaceEntry {
                    root_path: root_path.clone(),
                    folded: false,
                    pinned: Vec::new(),
                    archived: Vec::new(),
                    folded_groups: Vec::new(),
                    added_at: Some(crate::settings::unix_now()),
                }),
            );
        }
        let no_workspace = workspaces.is_empty();
        if no_workspace {
            workspaces.push(Self::scratch_workspace());
        }
        let active_workspace = last_active_workspace_root_path
            .as_deref()
            .and_then(|root| workspaces.iter().position(|w| w.root_path == root))
            .or_else(|| workspaces.iter().position(|w| w.root_path == root_path))
            .unwrap_or(0);
        if let Some(session_file) = last_active_session_file.as_deref()
            && let Some(active) = workspaces[active_workspace]
                .sessions
                .iter()
                .position(|s| s.session_file.as_deref() == Some(session_file))
        {
            workspaces[active_workspace].active = active;
        }
        let mut servers = servers::ServersStore::load();
        if servers.seed_from_roots(workspaces.iter().map(|w| w.root_path.as_str())) {
            servers.save();
        }
        // Keep the initial server scope aligned with the restored active workspace so the user
        // lands straight on the workspace they were using last time.
        if !no_workspace {
            let active_scope = crate::remote::host_of(&workspaces[active_workspace].root_path)
                .map(servers::ServerScope::remote)
                .unwrap_or(servers::ServerScope::Local);
            if servers.active != active_scope {
                servers.active = active_scope;
            }
        }
        let voice = crate::voice_engine::VoiceManager::spawn();
        let mut app = Self {
            conn: ConnectionState {
                connect_error: None,
                no_session: false,
                local_daemon: !cfg!(test),
                oauth_rx: None,
            },
            flow: RunState {
                sessions: std::collections::HashMap::new(),
                current_backend_session_file: None,
                pending_session_idx: None,
                pending_load_session_idx: None,
            },
            conv: ConversationState {
                workspaces,
                active_workspace,
                no_workspace,
                composer: state::ComposerState {
                    focus_next_frame: true,
                    stash: stash::load(),
                    ..Default::default()
                },
                sidebar: state::SidebarState {
                    open: true,
                    width: settings.sidebar_width,
                    // A settings file that could not be read, or a crash last time, is said up
                    // front, not just logged.
                    notice: startup_notice.as_ref().map(|(text, _)| text.clone()),
                    notice_action: startup_notice.and_then(|(_, action)| action),
                    ..Default::default()
                },
                explorer: state::ExplorerState::default(),
                history: Default::default(),
                project_search: Default::default(),
                editor: state::EditorState::default(),
                terminal_panel: state::TerminalPanelState {
                    open: settings.terminal_open,
                    height: settings.terminal_height,
                    focus_next_frame: false,
                },
                servers,
                settings: settings.clone(),
                settings_page: state::SettingsPageState {
                    provider_tab: settings.active_provider,
                    ..Default::default()
                },
                first_run_pick_pending: first_run,
                shortcuts_query: None,
                diff_view: state::DiffViewState::default(),
                transcripts: transcripts::ChatTranscripts::default(),
                worktree_ops: Vec::new(),
                worktree_setups: Vec::new(),
                review_comments: review_comments::load_comments(),
                delegations: Vec::new(),
                worker_owners: Default::default(),
                comment_draft: None,
                setup_script_editor: None,
                split: None,
                pending_split: None,
                chores: Vec::new(),
                right_sidebar,
                git_ui: state::GitUiState::default(),
                browser_ui: browser_panel::BrowserPanelState {
                    open: browser_panel_open,
                    width: browser_panel_width,
                    ..Default::default()
                },
                git: crate::git::GitState::default(),
                confirm_prompt: None,
                worktree_risk: None,
                rewind_check: None,
                rewind_jobs: Vec::new(),
                title_gen: Vec::new(),
                helper_titles: Default::default(),
                git_ctx: eframe::egui::Context::default(),
                fetched_models: std::collections::HashMap::new(),
                acp_prewarmed_at: std::collections::HashMap::new(),
                import_sessions: None,
                model_rxs: Vec::new(),
                local_models: crate::app::state::LocalModelsUiState {
                    downloaded: crate::local_models::load_manifest().models,
                    runtime_path: crate::local_models::installed_runtime_path()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default(),
                    runtime_port: settings.local_hf.runtime_port,
                    context_size: settings.local_hf.context_size,
                    gpu_layers: settings.local_hf.gpu_layers,
                    ..Default::default()
                },
                local_model_rxs: Vec::new(),
                local_runtime: None,
                image_gen: Default::default(),
                update: state::UpdateCheckState {
                    probation: crate::update::note_launch().inspect(|_| {
                        // Running this long proves the update: its backup can go.
                        let _ = std::thread::Builder::new()
                            .name("oxi-update-probation".into())
                            .spawn(|| {
                                std::thread::sleep(crate::update::HEALTHY_AFTER);
                                crate::update::confirm_healthy();
                            });
                    }),
                    ..Default::default()
                },
                compaction: None,
                voice_ui: crate::app::state::VoiceUiState {
                    downloaded: crate::voice_models::load_manifest().models,
                    ..Default::default()
                },
                voice_model_rx: None,
            },
            terminals: Vec::new(),
            active_terminal: 0,
            parked_terminals: Default::default(),
            parked_terminal_lru: Vec::new(),
            terminal_ui: Default::default(),
            terminal_tabs: Default::default(),
            agent_executor: crate::agent::runner::AgentExecutor::new()
                .expect("failed to initialize shared agent runtime"),
            tunnels: crate::compute::TunnelManager::spawn(),
            acp: crate::agent::acp::AcpManager::spawn(),
            mcp: crate::agent::mcp::McpManager::new(),
            voice,
            clipboard_image_paste_key_down: false,
            #[cfg(target_os = "macos")]
            menu_bar: None,
            native_webview: None,
            queued_actions: Vec::new(),
            pending_app_actions: Vec::new(),
            chat_watch: Default::default(),
            keep_awake: Default::default(),
            drafts: Default::default(),
            content_search: Default::default(),
            pull_requests: Default::default(),
            distraction_free: None,
            context_overhead_cache: Default::default(),
            remote: Default::default(),
            // Tests never read or write the real file; they set layouts up themselves.
            layouts: if cfg!(test) {
                Default::default()
            } else {
                chat_tabs::Layouts::load()
            },
            finished_notices: Default::default(),
        };
        app.connect_remote_workspaces();
        // The constructor doesn't have an egui::Context yet; it's bound on the first
        // `update()` via `eframe_app.rs` -> `bind_git_ctx`.
        if !app.uses_local_daemon() {
            app.restore_worker_records();
        }
        app.restore_drafts();
        if !cfg!(test) {
            app.restore_layouts();
            app.mark_crashed_turns_failed();
        }
        app.ensure_active_session_loaded();
        app.restore_active_session_config();
        // Chats read at start-up: what an earlier process left running (lazily loaded chats
        // are checked when they are read).
        for wi in 0..app.conv.workspaces.len() {
            for si in 0..app.conv.workspaces[wi].sessions.len() {
                if app.conv.workspaces[wi].sessions[si].messages_loaded {
                    let key = app.session_key(wi, si);
                    app.recover_interrupted_run(key);
                }
            }
        }
        app
    }

    pub(crate) fn active_session_key(&self) -> SessionKey {
        SessionKey {
            workspace_idx: self.conv.active_workspace,
            session_idx: self.active_workspace().active,
        }
    }

    pub(crate) fn session_key(&self, workspace_idx: usize, session_idx: usize) -> SessionKey {
        SessionKey {
            workspace_idx,
            session_idx,
        }
    }

    pub(crate) fn active_run_state(&self) -> Option<&SessionRunState> {
        self.flow.sessions.get(&self.active_session_key())
    }

    pub(crate) fn run_state(&self, key: SessionKey) -> Option<&SessionRunState> {
        self.flow.sessions.get(&key)
    }

    pub(crate) fn run_state_mut(&mut self, key: SessionKey) -> &mut SessionRunState {
        self.flow.sessions.entry(key).or_default()
    }

    pub(crate) fn any_waiting_response(&self) -> bool {
        self.flow
            .sessions
            .values()
            .any(|state| state.waiting_response)
    }

    pub(crate) fn active_pending_approval(&self) -> Option<PendingApproval> {
        self.active_run_state()
            .and_then(|state| state.pending_approval.clone())
    }

    /// Send an approval decision for the pending tool call of the chat at `key` and clear it.
    pub(crate) fn respond_to_approval(
        &mut self,
        key: SessionKey,
        decision: crate::agent::ApprovalDecision,
    ) {
        if self.is_daemon_key(key) && !self.remote_respond_to_approval(key, &decision) {
            return;
        }
        if let Some(run) = self.flow.sessions.get_mut(&key) {
            if let Some(tx) = &run.approval_tx {
                let _ = tx.send(decision);
            }
            run.pending_approval = None;
        }
    }

    pub(crate) fn active_waiting_response(&self) -> bool {
        self.waiting_response(self.active_session_key())
    }

    /// The chat at `key` is waiting for its agent's response.
    pub(crate) fn waiting_response(&self, key: SessionKey) -> bool {
        self.run_state(key)
            .is_some_and(|state| state.waiting_response)
    }

    pub(crate) fn stream_started_at_for(
        &self,
        workspace_idx: usize,
        session_idx: usize,
    ) -> Option<std::time::Instant> {
        self.run_state(self.session_key(workspace_idx, session_idx))
            .and_then(|state| state.stream_started_at)
    }

    pub(crate) fn active_workspace(&self) -> &Workspace {
        &self.conv.workspaces[self.conv.active_workspace]
    }

    pub(crate) fn active_workspace_mut(&mut self) -> &mut Workspace {
        &mut self.conv.workspaces[self.conv.active_workspace]
    }

    /// Finite background commands still running inside `key`'s live ACP subprocess (e.g. an
    /// Antigravity `run_command` that crossed `WaitMsBeforeAsync` and outlived `end_turn`).
    pub(crate) fn session_acp_background_tools(
        &self,
        key: SessionKey,
    ) -> Vec<crate::agent::acp::BackgroundTool> {
        if self.is_daemon_key(key) {
            return Vec::new();
        }
        crate::agent::acp::background_tools(&self.acp_session_key(key))
    }

    pub(crate) fn session_has_acp_background_tools(&self, key: SessionKey) -> bool {
        if self.is_daemon_key(key) {
            return self
                .run_state(key)
                .is_some_and(|r| r.remote_background_tools);
        }
        crate::agent::acp::has_background_tools(&self.acp_session_key(key))
    }

    /// Ground truth for "model still running" on a session row (`workspace_idx`, session index in that workspace):
    /// a streaming reply, subagents/workflows still working, or an ACP background command still running.
    pub(crate) fn session_row_is_running(&self, workspace_idx: usize, session_idx: usize) -> bool {
        let Some(session) = self
            .conv
            .workspaces
            .get(workspace_idx)
            .and_then(|w| w.sessions.get(session_idx))
        else {
            return false;
        };
        session.delegated.working()
            || session
                .messages
                .last()
                .is_some_and(|m| m.role == MsgRole::Assistant && m.streaming)
            || self.session_has_acp_background_tools(SessionKey {
                workspace_idx,
                session_idx,
            })
    }

    /// Some chat's agent is running a turn (or compacting it), waiting on a background command,
    /// or its subagents and workflows keep working after the turn ended. A chat stopped on an
    /// approval prompt does not count: it waits for the user, and sleeping does not lose anything.
    pub(crate) fn agent_is_working(&self) -> bool {
        self.conv.compaction.is_some()
            || crate::agent::acp::any_background_tools()
            || self.flow.sessions.values().any(|run| {
                (run.waiting_response || run.agent_rx.is_some()) && run.pending_approval.is_none()
            })
            || self.conv.workspaces.iter().enumerate().any(|(wi, w)| {
                w.sessions.iter().enumerate().any(|(si, s)| {
                    s.delegated.working()
                        && self
                            .run_state(self.session_key(wi, si))
                            .is_none_or(|run| run.pending_approval.is_none())
                })
            })
    }

    /// True when a non-active session has a stream error the user hasn't seen yet.
    pub(crate) fn session_row_has_error(&self, workspace_idx: usize, session_idx: usize) -> bool {
        let key = SessionKey {
            workspace_idx,
            session_idx,
        };
        self.run_state(key)
            .is_some_and(|s| s.stream_error.is_some())
    }

    /// Whether the active chat transcript is the content currently visible in the main column.
    /// A file editor, diff, Settings, the landing view or an unfocused app all count as the chat
    /// being out of focus.
    pub(crate) fn active_chat_is_visible(&self, ctx: &egui::Context) -> bool {
        let app_focused = ctx.input(|input| input.viewport().focused.unwrap_or(true));
        let editor_covering = !self.conv.editor.split_rendered
            && (self.conv.editor.active_document().is_some()
                || (self.conv.diff_view.open && self.conv.git.diff.is_some()));
        app_focused
            && !self.conv.settings_page.open
            && !editor_covering
            && self.terminal_tab_in_front().is_none()
            && self.current_chat_key().is_some()
    }

    pub(crate) fn active_session_mut(&mut self) -> &mut Session {
        let w = self.conv.active_workspace;
        let a = self.conv.workspaces[w].active;
        &mut self.conv.workspaces[w].sessions[a]
    }

    pub(crate) fn active_session(&self) -> &Session {
        let w = self.active_workspace();
        &w.sessions[w.active]
    }

    pub(crate) fn session_mut_by_key(&mut self, key: SessionKey) -> &mut Session {
        &mut self.conv.workspaces[key.workspace_idx].sessions[key.session_idx]
    }

    pub(crate) fn session_by_key(&self, key: SessionKey) -> &Session {
        &self.conv.workspaces[key.workspace_idx].sessions[key.session_idx]
    }

    /// Save the current composer input/images to the active session, load from the target.
    fn swap_session_input(&mut self, new_workspace: usize, new_session: usize) {
        self.cancel_dictation();
        // Edit & retry is intentionally scoped to the active transcript. Leaving it is equivalent
        // to Cancel, so the original per-session draft is not accidentally replaced.
        self.cancel_edit_last_prompt();
        let old_wi = self.conv.active_workspace;
        let old_si = self.conv.workspaces[old_wi].active;
        self.conv.workspaces[old_wi].sessions[old_si].input_text =
            std::mem::take(&mut self.conv.composer.input);
        self.conv.workspaces[old_wi].sessions[old_si].pending_images =
            std::mem::take(&mut self.conv.composer.pending_images);
        self.conv.workspaces[old_wi].sessions[old_si].pending_texts =
            std::mem::take(&mut self.conv.composer.pending_texts);
        self.conv.composer.pending_texts = std::mem::take(
            &mut self.conv.workspaces[new_workspace].sessions[new_session].pending_texts,
        );
        self.conv.composer.input = std::mem::take(
            &mut self.conv.workspaces[new_workspace].sessions[new_session].input_text,
        );
        self.conv.composer.pending_images = std::mem::take(
            &mut self.conv.workspaces[new_workspace].sessions[new_session].pending_images,
        );
        self.conv.composer.history_index = None;
        self.conv.composer.history_draft.clear();
    }

    pub(crate) fn select_workspace(&mut self, workspace_idx: usize) {
        if workspace_idx >= self.conv.workspaces.len() {
            return;
        }
        if workspace_idx == self.conv.active_workspace {
            self.align_server_to_workspace(workspace_idx);
            return;
        }
        self.capture_active_session_config();
        self.remember_project_checkout();
        self.conv.sidebar.notice = None;
        let old_root = self.active_workspace().root_path.clone();
        self.conv
            .editor
            .switch_worktree(&old_root, &self.conv.workspaces[workspace_idx].root_path);
        let target_si = self.conv.workspaces[workspace_idx].active;
        self.align_server_to_workspace(workspace_idx);
        self.swap_session_input(workspace_idx, target_si);
        self.conv.active_workspace = workspace_idx;
        self.focus_active_view_next_frame();
        self.ensure_active_session_loaded();
        self.restore_active_session_config();
        self.persist_active_session_selection();
        self.refresh_git_cwd();
        self.swap_workspace_terminal(&old_root);
    }

    pub(crate) fn select_session_in_workspace(&mut self, workspace_idx: usize, session_idx: usize) {
        if workspace_idx >= self.conv.workspaces.len() {
            return;
        }
        let n = self.conv.workspaces[workspace_idx].sessions.len();
        if session_idx >= n {
            return;
        }
        // The chat's tab comes to the front (opening one if it has none).
        self.open_chat_tab(workspace_idx, session_idx, layout::Place::Active);
        if workspace_idx == self.conv.active_workspace
            && session_idx == self.conv.workspaces[workspace_idx].active
        {
            self.align_server_to_workspace(workspace_idx);
            // Re-clicking the active chat while an editor or history diff covers it should still
            // bring the chat forward.
            self.reveal_chat_view();
            self.ensure_active_session_loaded();
            self.focus_active_view_next_frame();
            return;
        }
        let workspace_changed = workspace_idx != self.conv.active_workspace;
        self.capture_active_session_config();
        self.conv.sidebar.notice = None;
        let old_root = self.active_workspace().root_path.clone();
        if workspace_changed {
            self.remember_project_checkout();
            self.conv
                .editor
                .switch_worktree(&old_root, &self.conv.workspaces[workspace_idx].root_path);
        }
        self.align_server_to_workspace(workspace_idx);
        self.swap_session_input(workspace_idx, session_idx);
        self.conv.active_workspace = workspace_idx;
        self.conv.workspaces[workspace_idx].active = session_idx;
        self.reveal_chat_view();
        self.focus_active_view_next_frame();
        self.ensure_active_session_loaded();
        self.restore_active_session_config();
        self.persist_active_session_selection();
        if workspace_changed {
            self.refresh_git_cwd();
            self.swap_workspace_terminal(&old_root);
        }
    }

    /// Remote host currently targeted by the active UI context: the Settings page's remote
    /// server when Settings is open, otherwise the active workspace's / active server's host.
    pub(crate) fn active_remote_host(&self) -> Option<&str> {
        if self.conv.settings_page.open {
            return self.remote_settings_host();
        }
        if !self.conv.no_workspace
            && let Some(ws) = self.conv.workspaces.get(self.conv.active_workspace)
            && let Some(host) = crate::remote::host_of(&ws.root_path)
        {
            return Some(host);
        }
        self.conv.servers.active.host()
    }

    /// Cached remote settings for [`Self::active_remote_host`] once loaded.
    pub(crate) fn active_remote_settings_cache(&self) -> Option<&remote::RemoteSettingsCache> {
        let host = self.active_remote_host()?;
        self.remote
            .settings
            .get(host)
            .filter(|c| c.status == remote::RemoteSettingsStatus::Ready)
    }

    /// Provider/agent settings that govern the current view: the active remote server's
    /// settings when viewing or chatting on a connected remote host, otherwise local settings.
    pub(crate) fn effective_provider_settings(&self) -> &crate::settings::AppSettings {
        if self.conv.settings_page.swapped {
            return &self.conv.settings;
        }
        if let Some(cache) = self.active_remote_settings_cache() {
            return &cache.current;
        }
        &self.conv.settings
    }

    fn remote_provider_meta_flags(
        &self,
        kind: crate::settings::LlmProviderKind,
    ) -> Option<(bool, bool)> {
        let host = self.active_remote_host()?;
        let cache = self.remote.settings.get(host)?;
        if cache.status != remote::RemoteSettingsStatus::Ready {
            return None;
        }
        let slug = kind.slug();
        let entry = cache
            .meta
            .get("providers")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.iter().find(|p| p["id"].as_str() == Some(slug)))?;
        Some((
            entry["configured"].as_bool().unwrap_or(false),
            entry["has_key"].as_bool().unwrap_or(false),
        ))
    }

    /// Cheap check (safe per frame) for whether the active provider can plausibly send: false
    /// only for hosted APIs that certainly need a key and have none, in settings or the
    /// environment. Local servers, ACP agents and OAuth-backed providers are assumed ready;
    /// they report their own, more specific errors.
    pub(crate) fn active_provider_ready(&self) -> bool {
        let kind = if self.conv.settings_page.open && !self.conv.settings_page.swapped {
            self.effective_provider_settings().active_provider
        } else {
            self.conv.settings.active_provider
        };
        self.provider_ready(kind)
    }

    /// The provider the chat at `key` sends with. The active chat's is the live selection
    /// (its config is captured from it when the chat is left); any other chat's is its own.
    pub(crate) fn chat_provider(&mut self, key: SessionKey) -> crate::settings::LlmProviderKind {
        if key == self.active_session_key() {
            self.conv.settings.active_provider
        } else {
            self.ensure_session_config(key).provider
        }
    }

    /// [`Self::active_provider_ready`] for the chat at `key`, which need not be the active one.
    /// Another chat's provider is checked against the active chat's server.
    pub(crate) fn chat_provider_ready(&mut self, key: SessionKey) -> bool {
        if key == self.active_session_key() {
            return self.active_provider_ready();
        }
        let kind = self.chat_provider(key);
        self.provider_ready(kind)
    }

    /// Whether `kind` can plausibly send (see [`Self::active_provider_ready`]).
    fn provider_ready(&self, kind: crate::settings::LlmProviderKind) -> bool {
        if !self.provider_needs_key(kind) {
            return true;
        }
        if let Some((configured, has_key)) = self.remote_provider_meta_flags(kind) {
            return configured || has_key;
        }
        self.conv
            .settings
            .provider_is_configured(kind, &crate::oauth::OAuthStore::default())
    }

    /// Whether `kind` is a hosted API that certainly needs a key to send (a key may already
    /// be set; see [`Self::provider_key_missing`]).
    pub(crate) fn provider_needs_key(&self, kind: crate::settings::LlmProviderKind) -> bool {
        use crate::settings::LlmProviderKind::*;
        let base_url = self
            .effective_provider_settings()
            .provider(kind)
            .base_url
            .to_ascii_lowercase();
        match kind {
            OpenRouter | OpenCodeGo | MetaMuse => true,
            OpenAi => base_url.trim().is_empty() || base_url.contains("api.openai.com"),
            CustomAnthropic => base_url.trim().is_empty() || base_url.contains("anthropic.com"),
            _ => false,
        }
    }

    /// A hosted API that needs a key and has none, in settings or the environment.
    pub(crate) fn provider_key_missing(&self, kind: crate::settings::LlmProviderKind) -> bool {
        if !self.provider_needs_key(kind) {
            return false;
        }
        if let Some((configured, has_key)) = self.remote_provider_meta_flags(kind) {
            return !configured && !has_key;
        }
        !self
            .conv
            .settings
            .provider_is_available(kind, &crate::oauth::OAuthStore::default())
    }

    pub(crate) fn blank_session(title: impl Into<String>) -> Session {
        Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: title.into(),
            messages: vec![],
            config: None,
            session_file: None,
            messages_loaded: true,
            input_text: String::new(),
            pending_images: Vec::new(),
            pending_texts: Vec::new(),
            modified: std::time::SystemTime::now(),
            chars_per_token: None,
            agent_context: None,
            wire_cache: None,
            disk_mtime: None,
        }
    }

    /// Hidden stand-in used while the user has no workspaces (see `ConversationState::no_workspace`).
    pub(crate) fn scratch_workspace() -> Workspace {
        let root = dirs::home_dir()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let root_path = root.to_string_lossy().to_string();
        Workspace {
            sessions: Self::initial_workspace_sessions(&root_path, false),
            root_path,
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: None,
            worktree: None,
        }
    }

    pub(crate) fn initial_workspace_sessions(
        root_path: &str,
        skip_disk_sessions: bool,
    ) -> Vec<Session> {
        if skip_disk_sessions {
            return vec![Self::blank_session("New chat")];
        }
        if crate::remote::is_remote(root_path) {
            // The server lists them once connected.
            return remote::placeholder_sessions();
        }
        let sessions = session_store::load_workspace_sessions(root_path);
        if sessions.is_empty() {
            vec![Self::blank_session("New chat")]
        } else {
            sessions
        }
    }

    pub(crate) fn capture_active_session_config(&mut self) {
        self.remember_acp_workspace_preferences();
        let key = self.active_session_key();
        let mut config = SessionConfig::from_provider(self.conv.settings.active_config());
        config.keep_worker_role(self.session_by_key(key).config.as_ref());
        if self.session_by_key(key).config.as_ref() == Some(&config) {
            return;
        }
        self.session_mut_by_key(key).config = Some(config);

        // Existing chats must retain the selection across restarts, not just while this process
        // is alive. Brand-new empty chats remain in memory until their first message as before.
        if self.is_daemon_key(key) {
            self.remote_save_session(key);
        } else if self.session_by_key(key).session_file.is_some() {
            let root_path = self.conv.workspaces[key.workspace_idx].root_path.clone();
            if let Err(error) =
                session_store::save_session_messages(&root_path, self.session_mut_by_key(key))
            {
                self.run_state_mut(key).stream_error =
                    Some(format!("Save session config: {error}"));
            }
        }
    }

    pub(crate) fn ensure_session_config(&mut self, key: SessionKey) -> SessionConfig {
        if let Some(config) = self.session_by_key(key).config.clone() {
            return config;
        }
        let root_path = &self.conv.workspaces[key.workspace_idx].root_path;
        let config = if let Some((host, remote_path)) = crate::remote::split(root_path)
            && let Some(cache) = self.remote.settings.get(host)
            && cache.status == remote::RemoteSettingsStatus::Ready
        {
            cache
                .current
                .acp_workspace_preferences
                .get(remote_path.as_ref())
                .filter(|preference| preference.config.provider.is_acp())
                .map(|preference| preference.config.clone())
                .unwrap_or_else(|| SessionConfig::from_provider(cache.current.active_config()))
        } else {
            self.conv
                .settings
                .acp_workspace_preferences
                .get(root_path)
                .filter(|preference| preference.config.provider.is_acp())
                .map(|preference| preference.config.clone())
                .unwrap_or_else(|| SessionConfig::from_provider(self.conv.settings.active_config()))
        };
        self.session_mut_by_key(key).config = Some(config.clone());
        config
    }

    pub(crate) fn set_active_session_provider(
        &mut self,
        provider: crate::settings::LlmProviderKind,
    ) {
        let key = self.active_session_key();
        let root_path = self.active_workspace().root_path.clone();
        let mut config = if let Some((host, remote_path)) = crate::remote::split(&root_path)
            && let Some(cache) = self.remote.settings.get(host)
            && cache.status == remote::RemoteSettingsStatus::Ready
        {
            cache
                .current
                .acp_workspace_preferences
                .get(remote_path.as_ref())
                .filter(|preference| provider.is_acp() && preference.config.provider == provider)
                .map(|preference| preference.config.clone())
                .unwrap_or_else(|| SessionConfig::from_provider(cache.current.provider(provider)))
        } else {
            self.conv
                .settings
                .acp_workspace_preferences
                .get(&root_path)
                .filter(|preference| provider.is_acp() && preference.config.provider == provider)
                .map(|preference| preference.config.clone())
                .unwrap_or_else(|| {
                    SessionConfig::from_provider(self.conv.settings.provider(provider))
                })
        };
        config.keep_worker_role(self.session_by_key(key).config.as_ref());
        config.apply_to_settings(&mut self.conv.settings);
        let session = self.session_mut_by_key(key);
        session.config = Some(config);
        session.wire_cache = None;
    }

    pub(crate) fn set_active_session_model(&mut self, model_id: String) {
        let key = self.active_session_key();
        let config = self.ensure_session_config(key);
        self.conv.settings.provider_mut(config.provider).model_id = model_id.clone();
        let session = self.session_mut_by_key(key);
        let session_config = session.config.as_mut().expect("session config initialized");
        session_config.model_id = model_id;
        session.wire_cache = None;
    }

    pub(crate) fn set_active_session_effort(&mut self, effort: String) {
        let key = self.active_session_key();
        let config = self.ensure_session_config(key);
        self.conv.settings.provider_mut(config.provider).effort = effort.clone();
        let session = self.session_mut_by_key(key);
        let session_config = session.config.as_mut().expect("session config initialized");
        session_config.effort = effort;
        session.wire_cache = None;
    }

    pub(crate) fn restore_active_session_config(&mut self) {
        let config = self.ensure_session_config(self.active_session_key());
        config.apply_to_settings(&mut self.conv.settings);
        let key = self.active_session_key();
        if config.provider.is_acp() && self.run_state(key).is_none() {
            let plan_mode = self
                .conv
                .settings
                .acp_workspace_preferences
                .get(&self.active_workspace().root_path)
                .filter(|preference| preference.config.provider == config.provider)
                .is_some_and(|preference| preference.plan_mode);
            self.run_state_mut(key).plan_mode =
                plan_mode || config.worker_access == crate::orchestrator::Access::ReadOnly;
        }
    }

    pub(crate) fn remember_acp_workspace_preferences(&mut self) {
        let config = SessionConfig::from_provider(self.conv.settings.active_config());
        if !config.provider.is_acp() {
            return;
        }
        let preference = crate::settings::AcpWorkspacePreference {
            config,
            plan_mode: self
                .run_state(self.active_session_key())
                .is_some_and(|run| run.plan_mode),
        };
        self.conv
            .settings
            .acp_workspace_preferences
            .insert(self.active_workspace().root_path.clone(), preference);
    }

    pub(crate) fn sync_active_session_to_settings(&mut self) {
        let key = self.active_session_key();
        let Some(workspace) = self.conv.workspaces.get(key.workspace_idx) else {
            return;
        };
        self.conv.settings.last_active_workspace_root_path = Some(workspace.root_path.clone());
        self.conv.settings.last_active_session_file = workspace
            .sessions
            .get(key.session_idx)
            .and_then(|session| session.session_file.clone());
    }

    pub(crate) fn persist_active_session_selection(&mut self) {
        self.sync_active_session_to_settings();
        if let Err(e) = self.conv.settings.save() {
            self.run_state_mut(self.active_session_key()).stream_error =
                Some(format!("Save settings: {e}"));
        }
    }

    pub(crate) fn ensure_active_session_loaded(&mut self) {
        self.ensure_session_loaded(self.active_session_key());
    }

    pub(crate) fn ensure_session_loaded(&mut self, key: SessionKey) {
        if self.conn.no_session {
            return;
        }

        if self
            .run_state(key)
            .is_some_and(|state| state.waiting_response)
        {
            return;
        }

        let session_file = {
            let session = self.session_by_key(key);
            if session.session_file.is_none() || session.messages_loaded {
                return;
            }
            session.session_file.clone()
        };
        if self.is_remote_key(key) || (self.is_daemon_key(key) && self.local_daemon_connected()) {
            self.remote_load_session(key);
            return;
        }

        // Stat before reading, so a write racing the read is noticed on the next disk check.
        let disk_mtime = session_file
            .as_deref()
            .and_then(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
        if let Some(session_file) = session_file
            && let Some((messages, wire)) =
                session_store::load_session_messages_with_wire(&session_file)
        {
            let session = self.session_mut_by_key(key);
            session.disk_mtime = disk_mtime;
            session.delegated = messages.delegated;
            session.messages = messages.messages;
            session.config = messages.config;
            session.messages_loaded = true;
            if let Some(cache) = wire {
                session.wire_cache = Some(cache);
            }
            self.recover_interrupted_run(key);
        }
    }

    pub(crate) fn push_input_history(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.conv.composer.history.first().map(|s| s.as_str()) == Some(trimmed) {
            return;
        }
        self.conv.composer.history.insert(0, trimmed.to_string());
        if self.conv.composer.history.len() > 100 {
            self.conv.composer.history.pop();
        }
    }
}

/// The notice to show at startup, with the file it can open: a settings file that could not
/// be read (its kept copy), else a crash last time (the crash log).
fn startup_notice() -> Option<(String, Option<state::NoticeAction>)> {
    if let Some((text, kept_copy)) = AppSettings::take_load_problem() {
        let action = kept_copy.map(|path| state::NoticeAction {
            for_text: text.clone(),
            label: crate::os_open::reveal_label(),
            does: state::NoticeDoes::Reveal(path),
        });
        return Some((text, action));
    }
    let text = crate::logging::take_crash_notice()?;
    let action = state::NoticeAction {
        for_text: text.clone(),
        label: "Open crash log",
        does: state::NoticeDoes::Open(crate::logging::crash_log_path()),
    };
    Some((text, Some(action)))
}

#[cfg(test)]
mod keep_awake_tests {
    use super::OxiApp;
    use super::state::{PendingApproval, SessionKey};

    #[test]
    fn working_covers_running_turns_but_not_one_waiting_for_approval() {
        // Other tests' live ACP agents count as working through the shared registry.
        let _live = crate::agent::acp::LIVE_REGISTRY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.flow.sessions.clear();
        app.conv.compaction = None;
        assert!(!app.agent_is_working());

        let key = SessionKey {
            workspace_idx: 0,
            session_idx: 0,
        };
        app.run_state_mut(key).begin_waiting_response();
        assert!(app.agent_is_working());

        app.run_state_mut(key).pending_approval = Some(PendingApproval {
            name: "bash".into(),
            summary: "cargo test".into(),
            allow_prefix: None,
            elicitation: None,
        });
        assert!(
            !app.agent_is_working(),
            "a turn waiting on the user may sleep"
        );

        app.run_state_mut(key).pending_approval = None;
        app.run_state_mut(key).end_waiting_response();
        assert!(!app.agent_is_working());
    }

    #[test]
    fn background_subagents_count_until_they_stop_or_wait_for_approval() {
        // Other tests' live ACP agents count as working through the shared registry.
        let _live = crate::agent::acp::LIVE_REGISTRY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.flow.sessions.clear();
        app.conv.compaction = None;
        let key = SessionKey {
            workspace_idx: 0,
            session_idx: 0,
        };
        let announce = |state: &str| {
            serde_json::json!({"sessionId":"root","update":{"sessionUpdate":"subagent_update",
                "sessionId":"child","state":{"state":state}}})
        };
        let delegated = &mut app.session_mut_by_key(key).delegated;
        delegated.apply("root", &announce("running"));
        assert!(
            app.agent_is_working(),
            "the parent's turn ended; its subagent did not"
        );
        assert!(app.session_row_is_running(0, 0));

        app.run_state_mut(key).pending_approval = Some(PendingApproval {
            name: "bash".into(),
            summary: "cargo test".into(),
            allow_prefix: None,
            elicitation: None,
        });
        assert!(!app.agent_is_working(), "waiting on the user may sleep");
        app.run_state_mut(key).pending_approval = None;

        let delegated = &mut app.session_mut_by_key(key).delegated;
        delegated.apply(
            "root",
            &serde_json::json!({"update":{"sessionUpdate":"delegation_disconnected"}}),
        );
        assert!(!app.agent_is_working(), "a lost connection is not work");
        assert!(!app.session_row_is_running(0, 0));
    }
}
