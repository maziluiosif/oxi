//! Grouped application state.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Child;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use eframe::egui;

use crate::agent::{AgentEvent, ApprovalDecision, TokenUsage};
use crate::model::Session;
use crate::settings::{AppSettings, LlmProviderKind};

/// A mutating tool call awaiting the user's approve/deny decision.
#[derive(Clone)]
pub struct PendingApproval {
    pub name: String,
    /// Human-readable summary of what the tool will do (e.g. the bash command or target path).
    pub summary: String,
    /// For a simple `bash` command, the prefix "Always allow" would add to the allowlist.
    pub allow_prefix: Option<String>,
    /// The agent asks something instead of wanting to run a tool; holds the answers so far.
    pub elicitation: Option<crate::agent::elicitation::Elicitation>,
}

impl PendingApproval {
    /// An `elicitation/create` request waits on the user exactly like an approval does.
    pub fn for_elicitation(params: &serde_json::Value) -> Self {
        let elicitation = crate::agent::elicitation::parse(params);
        Self {
            name: "question".to_string(),
            summary: elicitation.message.clone(),
            allow_prefix: None,
            elicitation: Some(elicitation),
        }
    }
}

/// Active section in the settings window (sidebar).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum SettingsTab {
    #[default]
    Providers,
    Agent,
    Permissions,
    GitHub,
    Prompts,
    Voice,
    Editor,
    Appearance,
    Server,
    Storage,
    About,
    ImageGen,
    Connectors,
}

/// Action to continue after the user resolves an unsaved-settings exit prompt.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsExitAction {
    BackToChat,
    NewChat,
    ToggleSidebar,
    /// Hide/show the current sidebar view without switching to Chats.
    ToggleSidebarVisibility,
    ToggleExplorer,
    /// Show the search sidebar (Cmd/Ctrl+Shift+F); `toggle` hides it when it is showing.
    ShowSearch {
        toggle: bool,
    },
    ToggleTerminal,
    ToggleGitPanel,
    ToggleGitBranches,
    ToggleBrowserPanel,
    ToggleRightSidebar,
}

/// A destructive action waiting on the shared confirmation modal (see `app::confirm`).
#[derive(Clone)]
pub enum ConfirmAction {
    DeleteSession {
        wi: usize,
        si: usize,
        /// In a work tree workspace: also remove the work tree (folder and branch). Toggled by
        /// a checkbox in the modal.
        remove_worktree: bool,
    },
    DeleteWorkspace {
        wi: usize,
        /// For a work tree workspace: also remove the work tree (folder and branch). For a
        /// project: also move its folder to the Trash.
        remove_folder: bool,
    },
    RemoveWorktree {
        wi: usize,
    },
    /// Go back to before user message `index` of a chat (see [`super::rewind`]).
    Rewind {
        wi: usize,
        si: usize,
        index: usize,
        /// Also put back the files the later turns changed.
        restore_files: bool,
    },
    GitDiscard {
        paths: Vec<String>,
    },
    /// Force-delete a local branch whose commits are not merged anywhere.
    GitForceDeleteBranch {
        name: String,
    },
    DeleteLocalModel {
        id: String,
    },
    DeleteRemoteModel {
        id: String,
        path: String,
    },
    DeleteVoiceModel {
        id: String,
    },
    /// Replace All in the search sidebar.
    ReplaceInFiles {
        matches: usize,
        files: usize,
    },
    /// Remove a saved SSH server and its sidebar folders (files on the host stay intact).
    RemoveServer {
        host: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarMode {
    #[default]
    Chats,
    Explorer,
    /// Find in Files and Find References results.
    Search,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RightSidebarMode {
    #[default]
    Git,
    Browser,
}

#[derive(Clone)]
pub enum EditorPrompt {
    Close(PathBuf),
    Reload(PathBuf),
    Overwrite {
        path: PathBuf,
        close_after: bool,
    },
    /// "Close All Tabs" with unsaved documents among them.
    CloseAll,
    Exit,
}

#[derive(Default)]
pub struct EditorState {
    pub prompt: Option<EditorPrompt>,
    pub allow_exit: bool,
    pub last_external_check: Option<Instant>,
    /// Remote workspace files being opened or saved off the UI thread.
    pub remote_io: super::file_explorer::RemoteIo,
    pub documents: Vec<EditorDocument>,
    pub active: Option<usize>,
    /// Active tab remembered while the chat/agent view is shown.
    pub hidden_active: Option<usize>,
    /// The git diff pseudo-tab is the selected editor tab. The diff itself lives in
    /// `git.diff`; this only tracks which tab the editor shows so files stay editable
    /// while a diff is open.
    pub diff_tab_active: bool,
    /// The preview tab for the active document is selected.
    pub markdown_preview_active: bool,
    /// Show the active chat side by side with the editor/diff pane.
    pub split_with_chat: bool,
    /// Fraction of the central column given to Chat in Chat+Editor split mode (`0.0` = default 0.46).
    pub split_ratio: f32,
    /// True during frames where Chat+Editor split actually fit on screen (chat is on the left,
    /// editor on the right).
    pub split_rendered: bool,
    /// The centre column is wide enough for Chat+Editor split this frame. Without room the
    /// split button is disabled and says why, instead of lighting up and showing nothing.
    pub split_fits: bool,
    pub error: Option<String>,
    pub find_open: bool,
    /// Whether the bottom search panel also shows replacement controls.
    pub find_replace_open: bool,
    pub find_query: String,
    /// Regex / case-sensitive / whole-word toggles.
    pub find_options: super::file_explorer::FindOptions,
    pub replace_query: String,
    /// Selected occurrence in the active document's current search results.
    pub find_active_match: usize,
    pub find_last_query: String,
    pub find_last_options: super::file_explorer::FindOptions,
    /// Byte offset the incremental search starts from: the editor selection when Find opened.
    pub find_origin_byte: usize,
    /// Matches for the active document, reused until its text, the query or the options change.
    pub find_cache: Option<super::file_explorer::FindCache>,
    /// Select the whole Find query on its next render, so typing replaces it.
    pub find_select_query_next_frame: bool,
    /// Primary editor selection (sorted char indices) as of the last editor frame.
    pub editor_selection_chars: Option<(usize, usize)>,
    /// Whether the current query has already navigated to its first match.
    pub find_has_navigated: bool,
    /// Move the editor caret to `find_active_match` on the next render.
    pub find_select_pending: bool,
    /// Reveal `find_active_match` without moving the editor caret or taking focus from Find.
    pub find_reveal_pending: bool,
    /// Return keyboard focus to the editor after Find is closed, preserving its current match.
    pub find_focus_editor_pending: bool,
    /// Move keyboard focus into the Find input on its next render.
    pub focus_find_next_frame: bool,
    /// Return keyboard focus to the editor on its next render (definition/history jumps).
    pub focus_editor_next_frame: bool,
    /// Document opened explicitly from GitPanel. Only this document receives full-row Git
    /// highlighting; normal editor/Explorer/file-picker opens retain gutter-only markers.
    pub git_full_highlight_path: Option<PathBuf>,
    /// The `TextEdit` id each open document was last drawn with, so edits made from outside
    /// the editor (diff block reverts) join its undo history.
    pub text_edit_ids: std::collections::HashMap<PathBuf, eframe::egui::Id>,
    /// Select and reveal this byte range after opening a definition target.
    pub navigation_target: Option<(PathBuf, std::ops::Range<usize>)>,
    /// Navigate from the editor caret on the next render (normally requested by F12).
    pub goto_definition_requested: bool,
    /// Definition-navigation history, independent from the order of open tabs.
    pub navigation_back: Vec<(PathBuf, std::ops::Range<usize>)>,
    pub navigation_forward: Vec<(PathBuf, std::ops::Range<usize>)>,
    /// Last caret char index observed in the active editor document, resolved to a byte offset
    /// only when a navigation jump records it (avoids a per-frame walk of the whole file).
    pub navigation_cursor_char: usize,
    /// Diff mode shows changes in one column instead of side by side.
    pub diff_inline: bool,
    pub file_operation: Option<FileOperation>,
    pub file_operation_name: String,
    /// Move keyboard focus into the inline file/folder name field on its next render.
    pub focus_file_operation_next_frame: bool,
    /// Cmd/Ctrl+P workspace file picker state.
    pub file_picker_open: bool,
    /// Editor column rect and the frame it was drawn in; the picker centers over it instead
    /// of over the whole window (where it spilled into the git panel).
    pub editor_area: Option<(u64, eframe::egui::Rect)>,
    pub file_picker_query: String,
    pub file_picker_last_query: String,
    pub file_picker_selected: usize,
    /// Workspace file list (walked on a worker) and the ranked rows of the current query.
    pub file_picker_cache: super::file_explorer::PickerCache,
    /// File currently shown as a temporary editor tab behind the picker.
    pub file_picker_preview: Option<PathBuf>,
    /// Editor tab that was active before the picker opened.
    pub file_picker_previous_active: Option<usize>,
    pub file_picker_previous_diff_active: bool,
    pub file_picker_previous_markdown_active: bool,
    /// Whether the preview tab was created by the picker and should be removed on cancel.
    pub file_picker_preview_created: bool,
    /// Goto Symbol in Project (Cmd/Ctrl+Shift+R) instead of files. In the file mode, `@` lists
    /// the current file's symbols and `:` goes to a line, like Sublime.
    pub file_picker_project_symbols: bool,
    /// Editor caret when the picker opened; restored when a symbol/line preview is cancelled.
    pub file_picker_origin: Option<(PathBuf, usize)>,
    /// Last location a symbol/line query previewed, so the editor only moves when it changes.
    pub file_picker_previewed: Option<(PathBuf, std::ops::Range<usize>)>,
    /// Keyboard focus when the picker opened (`None` until the picker captures it), given back
    /// after a palette command so its keys land where the user was.
    pub file_picker_return_focus: Option<Option<eframe::egui::Id>>,
    /// Put the query field's caret after its text on the next frame (set when the picker
    /// opens with a prefix such as `>`, which egui would otherwise leave the caret before).
    pub file_picker_caret_to_end: bool,
    /// Palette commands run most recently, newest first (indices into the palette's list).
    pub palette_recent: Vec<usize>,
    /// Goto Symbol outline of the picker's document, keyed by path and content revision.
    pub file_picker_outline: Option<(
        PathBuf,
        u64,
        std::sync::Arc<super::file_explorer::PickerOutline>,
    )>,
    /// Tree-sitter navigation: the workspace symbol index and lookups running on workers.
    pub code_nav: super::file_explorer::CodeNavState,
    /// File that the Explorer should expand to and scroll into view on its next render.
    /// Ctrl/Cmd+P previews deliberately never set this.
    pub explorer_reveal_pending: Option<PathBuf>,
}

#[derive(Clone)]
pub enum FileOperation {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
    DeleteFolder(PathBuf),
}

pub struct EditorDocument {
    pub pinned: bool,
    /// Keep a separate live Markdown preview tab open for this document.
    pub markdown_preview_open: bool,
    pub path: PathBuf,
    /// Global autosaved scratchpad documents are not constrained to the active workspace.
    pub is_scratchpad: bool,
    pub content: String,
    pub saved_content: String,
    pub disk_modified: Option<std::time::SystemTime>,
    pub externally_modified: bool,
    /// Incremental Tree-sitter parse and query-highlight state for this document.
    pub syntax_state: Option<crate::theme::EditorSyntaxState>,
    /// Monotonic content revision shared with TextEdit and document decoration caches.
    pub content_revision: u64,
    /// Cached dirty state, recomputed only after an edit/save/reload.
    pub dirty: bool,
    /// Cached full editor layouts. Selection-only frames reuse the existing galleys directly,
    /// bypassing LayoutJob construction and egui's whole-text cache hashing.
    pub layout_cache: super::file_explorer::EditorLayoutCache,
    /// Cached minimap silhouette, rebuilt only when the content or palette changes so
    /// idle and scrolling frames no longer rescan the whole file.
    pub minimap_cache: Option<super::file_explorer::MinimapGeometry>,
    /// Width the previous editor layout wrapped at (infinite unwrapped). A change, from a resize
    /// or from toggling wrap, re-anchors the scroll position to `viewport_anchor_line` so soft
    /// wrapping cannot move the document.
    pub viewport_width_bits: Option<u32>,
    /// First logical source line visible in the editor viewport on the previous frame.
    pub viewport_anchor_line: usize,
    /// Set for images, video, audio and binaries: the tab shows a preview instead of the editor.
    pub media: Option<super::file_explorer::MediaKind>,
    /// Tied to the tab, so closing it also drops parsed data and pending renders.
    pub(crate) preview: Option<Box<super::file_explorer::DocumentPreview>>,
    /// The tab shows the document's changes against a base (see `file_explorer::diff_editor`).
    pub diff: Option<super::file_explorer::DocumentDiff>,
    /// Extra selections, folds and bookmarks.
    pub view: super::file_explorer::DocumentView,
}

impl EditorDocument {
    pub(crate) fn supports_markdown_preview(&self) -> bool {
        self.media.is_none()
            && self
                .path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    ["md", "markdown", "mdown", "mkd", "mkdn"]
                        .iter()
                        .any(|candidate| extension.eq_ignore_ascii_case(candidate))
                })
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }
}

impl EditorState {
    /// Move a tab to its final index while keeping every selection on the same document.
    pub fn move_document(&mut self, from: usize, to: usize) {
        if from == to || from >= self.documents.len() || to >= self.documents.len() {
            return;
        }
        let document = self.documents.remove(from);
        self.documents.insert(to, document);
        let remap = |selected: Option<usize>| {
            selected.map(|index| {
                if index == from {
                    to
                } else if from < index && index <= to {
                    index - 1
                } else if to <= index && index < from {
                    index + 1
                } else {
                    index
                }
            })
        };
        self.active = remap(self.active);
        self.hidden_active = remap(self.hidden_active);
        self.file_picker_previous_active = remap(self.file_picker_previous_active);
    }

    pub fn toggle_document_pin(&mut self, index: usize) {
        let Some(document) = self.documents.get(index) else {
            return;
        };
        let pinned = !document.pinned;
        let prefix = self.documents.partition_point(|document| document.pinned);
        self.documents[index].pinned = pinned;
        self.move_document(index, if pinned { prefix } else { prefix - 1 });
    }

    /// Remove a tab without changing the visible document when another tab is closed.
    pub fn remove_document(&mut self, index: usize) {
        if index >= self.documents.len() {
            return;
        }
        if self.active == Some(index) {
            self.markdown_preview_active = false;
        }
        self.documents.remove(index);
        let remaining = self.documents.len();
        let remap = |selected: Option<usize>| {
            selected.and_then(|selected| {
                if selected == index {
                    (remaining > 0).then(|| index.min(remaining - 1))
                } else {
                    Some(if selected > index {
                        selected - 1
                    } else {
                        selected
                    })
                }
            })
        };
        self.active = remap(self.active);
        self.hidden_active = remap(self.hidden_active);
        self.file_picker_previous_active = remap(self.file_picker_previous_active);
    }

    pub fn active_document(&self) -> Option<&EditorDocument> {
        self.active.and_then(|index| self.documents.get(index))
    }

    pub fn active_document_mut(&mut self) -> Option<&mut EditorDocument> {
        self.active.and_then(|index| self.documents.get_mut(index))
    }

    pub fn any_dirty_workspace_file(&self) -> bool {
        self.documents
            .iter()
            .any(|document| !document.is_scratchpad && document.is_dirty())
    }

    /// Choose which widget should own keyboard focus given the current view: the editor
    /// when a document is showing, the chat composer otherwise. Callers then set the
    /// matching `focus_*_next_frame` flag instead of assuming the chat is visible.
    pub fn focus_target(&self) -> EditorFocusTarget {
        if self.active.is_some() {
            EditorFocusTarget::Editor
        } else {
            EditorFocusTarget::ChatInput
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditorFocusTarget {
    Editor,
    ChatInput,
}

/// One project root and its chat tabs.
pub struct Workspace {
    pub root_path: String,
    pub sessions: Vec<Session>,
    pub active: usize,
    pub sidebar_folded: bool,
    /// Session files pinned to the top of the sidebar list (persisted in settings).
    pub pinned: Vec<String>,
    /// Session files archived (see `WorkspaceEntry::archived`).
    pub archived: Vec<String>,
    /// Persisted sidebar folds (see `WorkspaceEntry::folded_groups`).
    pub folded_groups: Vec<String>,
    /// Set when the folder is a linked git work tree (see `worktrees.rs`).
    pub worktree: Option<crate::git::worktree::WorktreeInfo>,
    /// When it was added to oxi, in Unix seconds (see `WorkspaceEntry::added_at`).
    pub added_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub workspace_idx: usize,
    pub session_idx: usize,
}

#[derive(Default)]
pub struct SessionRunState {
    pub(super) handoff_inspector: Option<Box<super::chat_status::Inspector>>,
    pub agent_rx: Option<Receiver<AgentEvent>>,
    pub cancel_agent: Option<Arc<AtomicBool>>,
    /// Back-channel to approve/deny mutating tool calls for this run.
    pub approval_tx: Option<Sender<ApprovalDecision>>,
    /// A mutating tool call currently waiting on the user.
    pub pending_approval: Option<PendingApproval>,
    /// The last response finished while this chat was not the visible main conversation. Kept
    /// until the user returns to the chat so the sidebar can draw an attention indicator.
    pub completion_unseen: bool,
    pub waiting_response: bool,
    /// Hide routine server and checklist progress until the next turn in this chat.
    pub progress_hidden: bool,
    pub stream_started_at: Option<Instant>,
    /// When the running turn last produced any event; drives the "no updates" notice.
    pub last_event_at: Option<Instant>,
    pub stream_error: Option<String>,
    /// Set while the provider stream is being retried after a transient failure
    /// ("Reconnecting…" in the header chip); cleared on the next stream event.
    pub stream_retrying: Option<String>,
    pub turn_usage: TokenUsage,
    /// Usage from the most recently completed turn. Kept while idle and as a fallback while a
    /// new turn is running before the provider reports current-turn usage.
    pub last_turn_usage: TokenUsage,
    pub session_usage: TokenUsage,
    /// Path states captured by reversible built-in filesystem calls in the most recent turn.
    pub undo_journal: Option<Arc<Mutex<crate::agent::tools::TurnUndoJournal>>>,
    /// Unexpanded text entered by the user for the most recent turn (the transcript may contain
    /// expanded @mentions). Kept in memory alongside the undo journal for Edit & retry.
    pub last_user_prompt: Option<String>,
    /// Composer "Plan" toggle for this chat: the next turns only investigate and propose a plan.
    pub plan_mode: bool,
    /// The most recent turn ran in plan mode, so the chat can offer "Implement the plan".
    pub last_turn_planned: bool,
    /// Shared with the running turn: verify unproven changes at completion, reusing valid proof.
    pub evidence_mode: crate::evidence::Mode,
    /// Provider/model the running turn bills against (the routed one under the Router), for
    /// the usage ledger.
    pub usage_target: Option<(crate::settings::LlmProviderKind, String)>,
    /// Messages written while this chat was answering, sent one per finished response.
    pub queued: std::collections::VecDeque<super::compaction::QueuedSend>,
    /// Messages handed to the running turn, read at its next step (see
    /// [`crate::agent::steer`]). `None` when the turn can't take any (an ACP agent without
    /// `_session/steering`, a remote chat, no turn).
    pub steer: Option<crate::agent::steer::SteerInbox>,
    /// An ACP turn's inbox until its agent says it takes messages mid-turn
    /// ([`crate::agent::AgentEvent::SteerAvailable`]).
    pub steer_offered: Option<crate::agent::steer::SteerInbox>,
    /// What the user wrote for each message waiting in [`Self::steer`] (before @mentions were
    /// expanded), in the same order: shown above the composer, and queued again if the turn
    /// ends without reading them.
    pub steer_pending: Vec<String>,
    /// The running or last turn took messages sent into it: its undo journal spans more than
    /// its first prompt.
    pub steered: bool,
    /// What the running turn started, on disk (see [`crate::session_store::run_journal`]).
    pub journal: Option<crate::session_store::run_journal::TurnJournal>,
    /// A turn that an earlier oxi process left unfinished, shown until dismissed.
    pub interrupted: Option<crate::session_store::run_journal::Interrupted>,
    /// A remote chat's last prompt and the request id it went with: sending the same prompt
    /// again after the connection dropped reuses the id, so the server does not run it twice.
    pub remote_request: Option<(String, String)>,
    /// Daemon-backed turn accepts mid-turn steering (`prompt.steer` / `prompt.unsteer`).
    pub remote_steer_available: bool,
    /// Daemon-backed chat still has an active ACP background tool running after `end_turn`.
    pub remote_background_tools: bool,
}

impl SessionRunState {
    /// Per-chat composer modes that must survive idle-state pruning.
    pub fn keeps_chat_modes(&self) -> bool {
        self.plan_mode
            || self.evidence_mode.enabled()
            || self.progress_hidden
            || self.last_turn_planned
            || !self.queued.is_empty()
    }

    pub fn clear_agent(&mut self) {
        if let Some(c) = self.cancel_agent.take() {
            c.store(true, Ordering::SeqCst);
        }
        self.agent_rx = None;
        self.approval_tx = None;
        self.pending_approval = None;
    }

    pub fn reset_after_disconnect(&mut self) {
        self.end_waiting_response();
        self.stream_error = None;
    }

    pub fn begin_waiting_response(&mut self) {
        self.completion_unseen = false;
        self.waiting_response = true;
        self.progress_hidden = false;
        self.stream_started_at = Some(Instant::now());
        self.last_event_at = self.stream_started_at;
        self.turn_usage = TokenUsage::default();
    }

    pub fn end_waiting_response(&mut self) {
        self.waiting_response = false;
        self.stream_started_at = None;
        self.last_event_at = None;
        self.remote_steer_available = false;
    }
}

/// Local agent connection (no pi subprocess).
pub struct ConnectionState {
    pub connect_error: Option<String>,
    /// When true, skip loading session files from the old pi format (standalone uses in-memory chats).
    pub no_session: bool,
    /// Route local workspaces' chat execution through the local `oxi headless --daemon`.
    /// Enabled in the real app and disabled by default in unit tests unless opted in.
    pub local_daemon: bool,
    /// OAuth login progress (`OAuthUiMsg`) from background threads.
    pub oauth_rx: Option<std::sync::mpsc::Receiver<crate::oauth::OAuthUiMsg>>,
}

pub struct RunState {
    pub sessions: HashMap<SessionKey, SessionRunState>,
    pub current_backend_session_file: Option<String>,
    pub pending_session_idx: Option<usize>,
    pub pending_load_session_idx: Option<usize>,
}

/// Cached model list for one provider.
#[derive(Debug, Clone, Default)]
pub struct FetchedModels {
    /// Model ids returned by the provider's `/v1/models` endpoint.
    pub models: Vec<String>,
    /// True while a fetch is in flight for this provider.
    pub loading: bool,
    /// Last error message, if any.
    pub error: Option<String>,
    /// When the last fetch failed to reach the provider (network error), so the list is
    /// tried again a while later instead of staying empty until a manual refresh.
    pub unreachable_since: Option<std::time::Instant>,
}

/// Result message from a background model-list fetch.
#[derive(Debug)]
pub struct ModelFetchMsg {
    pub provider: LlmProviderKind,
    pub result: Result<Vec<String>, String>,
}

#[derive(Debug, Clone, Default)]
pub struct LocalModelsUiState {
    pub search_query: String,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub search_results: Vec<crate::local_models::HfModelHit>,
    pub selected_repo: String,
    pub files_loading: bool,
    pub files_error: Option<String>,
    pub gguf_files: Vec<String>,
    pub selected_file: String,
    pub downloading: bool,
    pub download_label: String,
    pub download_progress: Option<(u64, Option<u64>)>,
    pub downloaded: Vec<crate::local_models::DownloadedModel>,
    /// Models present on the Remote SSH host — kept separate from the local manifest so
    /// switching the Local HF compute location swaps the "Downloaded models" list.
    pub remote_downloaded: Vec<crate::local_models::DownloadedModel>,
    pub remote_list_loading: bool,
    /// SSH target ("user@host:port") `remote_downloaded` was fetched for; `None` = never
    /// fetched. A mismatch with the current SSH config triggers a refetch.
    pub remote_list_for: Option<String>,
    pub runtime_path: String,
    pub runtime_installing: bool,
    pub runtime_install_progress: Option<(u64, Option<u64>)>,
    pub runtime_port: u16,
    pub context_size: usize,
    pub gpu_layers: i32,
    /// Model running in the local managed llama-server process.
    pub running_model_id: Option<String>,
    /// Model running in the SSH-managed llama-server process. Kept separate so an SSH
    /// connection to this machine cannot make Local HF appear to run the remote model.
    pub remote_running_model_id: Option<String>,
    pub runtime_status: Option<String>,
    /// Runtime diagnostics produced by Remote HF operations only.
    pub remote_runtime_status: Option<String>,
}

pub struct LocalRuntimeState {
    pub child: Child,
    pub model_id: String,
    pub port: u16,
}

/// UI state for the Settings → Voice panel and the composer's mic button. The whisper model
/// itself lives in the background [`crate::voice_engine::VoiceManager`] thread, not here;
/// this only tracks what the UI shows.
#[derive(Debug, Default)]
pub struct VoiceUiState {
    pub downloaded: Vec<crate::voice_models::DownloadedVoiceModel>,
    /// Catalog id currently downloading, if any.
    pub downloading_id: Option<String>,
    pub download_progress: Option<(u64, Option<u64>)>,
    pub download_error: Option<String>,
    /// True from the moment the mic button starts a recording until it's stopped.
    pub recording: bool,
    /// True while waiting on [`crate::voice_engine::VoiceMsg::TranscriptionDone`] (covers
    /// lazy model load + inference).
    pub transcribing: bool,
    /// Physical Space press waiting to cross the push-to-dictate hold threshold.
    pub hold_space_pressed_at: Option<Instant>,
    /// Composer text captured before Space was pressed. Restored once the hold becomes dictation,
    /// so key-repeat spaces never modify an existing draft.
    pub hold_space_draft: Option<String>,
    /// The current Space hold has started the microphone and must stop it on release.
    pub hold_space_active: bool,
    /// Replaced for each recording or manual edit that starts a fresh segment.
    pub results: Option<Receiver<crate::voice_engine::VoiceMsg>>,
    pub owner: Option<SessionKey>,
    pub meter: Option<crate::voice_engine::InputMeter>,
    pub levels: [f32; 7],
    pub last_level_at: f64,
    /// Send was pressed while dictating: send once the final transcript lands.
    pub send_when_done: bool,
    /// Draft before the current segment and the last text we wrote to the editor.
    pub live_base: Option<String>,
    pub last_input: String,
    pub error: Option<String>,
}

/// Status of an in-flight or completed SSH tunnel "Test connection" check, keyed by
/// provider kind.
#[derive(Debug, Clone, Default)]
pub struct SshTestStatus {
    pub loading: bool,
    /// `Ok(local_port)` on success, `Err(_)` on failure (a `HostKeyMismatch` lets the panel
    /// offer to accept the new key). `None` before any test runs.
    pub result: Option<Result<u16, crate::compute::TunnelError>>,
}

/// Result message from a background SSH "Test connection" check.
#[derive(Debug)]
pub struct SshTestMsg {
    pub provider: LlmProviderKind,
    pub result: Result<u16, crate::compute::TunnelError>,
}

/// Result message from the background GitHub-release update check.
#[derive(Debug)]
pub struct UpdateMsg(pub Result<crate::update::ReleaseInfo, String>);

/// Result message from a background update install: the version and the replaced install path.
#[derive(Debug)]
pub struct UpdateInstallMsg(pub String, pub Result<std::path::PathBuf, String>);

/// Progress of installing a newer release over the running one.
#[derive(Debug, Default, Clone, PartialEq)]
pub enum UpdateInstall {
    #[default]
    Idle,
    Installing(String),
    /// Installed on disk; takes effect on the next launch.
    Ready {
        version: String,
        path: std::path::PathBuf,
    },
    Failed {
        version: String,
        error: String,
    },
}

pub struct PromptEditState {
    pub previous_input: String,
    pub previous_images: Vec<(String, Vec<u8>)>,
    pub previous_texts: Vec<crate::model::UserAttachment>,
}

/// Whether one chat matched the sidebar search, and what that answer was computed from.
pub struct SidebarSearchHit {
    pub query: String,
    pub title: String,
    /// Message count and the size of the last message: changes whenever the chat does.
    pub stamp: (usize, usize),
    pub hit: bool,
    pub preview: Option<String>,
}

/// Cached measured height of one transcript unit at a given column width and content state.
pub struct TranscriptUnitHeight {
    pub width_bits: u32,
    pub fingerprint: u64,
    pub height: f32,
}

/// Chat composer: the draft, its attachments, prompt history and layout measurements.
#[derive(Default)]
pub struct ComposerState {
    pub input: String,
    /// Drafts put aside with Cmd/Ctrl+Shift+S (see `app::stash`), oldest first.
    pub stash: Vec<super::compaction::QueuedSend>,
    /// The next send was made with Cmd/Ctrl+Enter: while the chat answers, it does the opposite
    /// of the "Send follow-ups into the running response" setting.
    pub alternate_send: bool,
    pub pending_images: Vec<(String, Vec<u8>)>,
    pub pending_texts: Vec<crate::model::UserAttachment>,
    pub history: Vec<String>,
    pub history_index: Option<usize>,
    pub history_draft: String,
    /// Short-lived inline notice under the composer (blocked send, rejected
    /// attachment, …) with the moment it was raised; expires after a few seconds.
    pub notice: Option<(String, Instant)>,
    /// Fingerprint of a draft held back because it holds an API key or token; sending the
    /// same draft again goes ahead (see `app::key_guard`).
    pub key_warned: Option<u64>,
    /// Present while the composer is replacing the last user prompt and its assistant response.
    pub editing_last_prompt: Option<PromptEditState>,
    /// Set when navigation should hand keyboard focus back to the chat composer.
    pub focus_next_frame: bool,
    /// Measured height of the composer TextEdit from the previous frame.
    pub measured_text_h: f32,
    /// Full height of the composer row (from the previous frame) for splitting transcript vs input.
    pub measured_full_h: f32,
    /// Last drawn bounding box of the composer card, used for drag-and-drop hit testing.
    pub last_card_rect: Option<eframe::egui::Rect>,
}

/// Left sidebar: visibility, width, mode, chat search and inline rename.
#[derive(Default)]
pub struct SidebarState {
    pub open: bool,
    pub width: f32,
    pub mode: SidebarMode,
    pub search: String,
    /// The search field stands in for the toolbar row (New chat, search, add project). It
    /// stays up while `search` holds a query.
    pub search_open: bool,
    /// Focus the search field on its next frame (its button or the Search Chats shortcut).
    pub focus_search: bool,
    pub history: bool,
    pub history_project: Option<String>,
    pub history_days: Option<i64>,
    pub branches: super::sidebar::navigation::BranchCache,
    /// Cross-view notice shown in the Chats sidebar (for example, a blocked workspace switch).
    pub notice: Option<String>,
    /// A file the sidebar notice can open, such as the crash log.
    pub notice_file: Option<NoticeFile>,
    /// When set, the sidebar shows an inline rename field for `(workspace_idx, session_idx)`.
    pub renaming_session: Option<(usize, usize)>,
    pub rename_draft: String,
    /// When set, a rename dialog is open for a saved SSH server `(host, draft_label)`.
    pub renaming_server: Option<(String, String)>,
    /// Sidebar search results per chat, keyed by `(workspace_idx, session_idx)`.
    pub search_cache: std::collections::HashMap<(usize, usize), SidebarSearchHit>,
    /// Root of the project the sidebar last saw active, to fold it when the user switches away
    /// (`AppSettings::sidebar_focus_active_project`).
    pub focused_project: Option<String>,
    /// Per project root, the checkout root (the project itself or one of its work trees) last
    /// open in it, so opening the project returns there. Noted on leaving; not saved.
    pub last_checkout: std::collections::HashMap<String, String>,
    /// Per workspace, chats its folded row hides this frame: (need you, running). Filled once
    /// per frame with the "Needs you" / "Running" lists, read by the folded rows' badges.
    pub hidden_activity: std::collections::HashMap<usize, (usize, usize)>,
    /// Scroll the open chat's row into view on the sidebar's next frame: set when a shortcut
    /// steps to another chat or project, so the sidebar follows.
    pub reveal_active: bool,
    /// The order of projects, work trees and chats held while the pointer is over the
    /// sidebar or a project is dragged, so rows don't move under the pointer. `None` follows
    /// the sort live.
    pub held_order: Option<HeldSidebarOrder>,
    /// When the sidebar last looked for work trees whose folder is gone
    /// (`OxiApp::prune_vanished_worktrees`); `None` checks on the next frame.
    pub vanished_check: Option<Instant>,
    /// Roots of work trees whose folder is gone but that couldn't be removed yet (a chat in
    /// them still runs). The sidebar doesn't list them.
    pub vanished_worktrees: HashSet<String>,
    /// Stops the last sidebar frame drew, top to bottom, so tests can check that
    /// `sidebar_stops` walks the same rows.
    #[cfg(test)]
    pub drawn_stops: Vec<super::sidebar::stepping::SidebarStop>,
}

/// The sidebar's order frozen while the pointer is over it (`SidebarState::held_order`).
/// Rows it has not seen (made while it holds) lead their list in their live order.
#[derive(Default, Debug)]
pub struct HeldSidebarOrder {
    /// Project roots, top to bottom.
    pub projects: Vec<String>,
    /// Per project root, its work tree roots, top to bottom.
    pub worktrees: std::collections::HashMap<String, Vec<String>>,
    /// Per checkout root, its saved chats' files, top to bottom.
    pub chats: std::collections::HashMap<String, Vec<String>>,
}

/// Workspace file explorer tree.
#[derive(Default)]
pub struct ExplorerState {
    pub filter: String,
    pub filter_open: bool,
    pub focus_filter: bool,
    /// Directories expanded in the workspace explorer. Children are read only when expanded.
    pub expanded: HashSet<PathBuf>,
    /// Workspace roots are open by default; this records roots explicitly folded by the user.
    pub collapsed_roots: HashSet<PathBuf>,
    /// Directory listings and `.gitignore` patterns behind the explorer tree, so the tree is
    /// not re-read from disk on every frame.
    pub cache: crate::app::file_explorer::ExplorerCache,
}

/// Bottom terminal panel layout (the shells themselves live on `OxiApp::terminals`).
#[derive(Default)]
pub struct TerminalPanelState {
    /// Bottom terminal panel visibility and height (persisted in settings).
    pub open: bool,
    pub height: f32,
    /// Set when opening the terminal from chrome so keyboard focus moves into the PTY.
    pub focus_next_frame: bool,
}

/// Settings page: navigation, the dirty-check snapshot and per-provider connection helpers.
#[derive(Default)]
pub struct SettingsPageState {
    /// Snapshot of the settings as last written. Changes that differ from it are saved
    /// automatically; Discard (after a failed save) restores it.
    pub original: Option<AppSettings>,
    /// Last failed settings save, shown inline on the Settings page (not in chat).
    pub save_error: Option<String>,
    /// When the user last typed or clicked on the page (egui time); autosave waits for a
    /// quiet spell after it.
    pub last_input_at: f64,
    /// `last_input_at` when the last save failed, so a failing save retries only after the
    /// user does something new.
    pub save_failed_at: f64,
    /// When an automatic save last went through (egui time), for the brief "Saved" chip.
    pub saved_at: Option<f64>,
    pub open: bool,
    pub tab: SettingsTab,
    /// Which machine's settings are being edited: desktop App settings, Local server, or a
    /// remote SSH host.
    pub scope: super::servers::SettingsScope,
    /// True only inside `with_settings_scope` while `conv.settings` holds a remote host's
    /// settings; guards against accidentally calling `AppSettings::save()` onto the local file.
    pub swapped: bool,
    /// In-memory drafts for secrets being typed into remote Server Settings (provider API keys,
    /// GitHub token, image generation key, MCP bearer tokens), keyed by `<host>:<target>`.
    pub remote_secret_drafts: std::collections::HashMap<String, String>,
    /// Settings search query (left nav); results replace the page list while non-empty.
    pub search: String,
    /// Focus the search field next frame (Cmd/Ctrl+F on the Settings page).
    pub focus_search: bool,
    pub provider_tab: LlmProviderKind,
    /// When true, Settings → Providers shows the detail page for `provider_tab` instead of the
    /// grouped Waku-style provider list.
    pub provider_detail_open: bool,
    pub oauth_busy: bool,
    pub oauth_last_message: Option<String>,
    /// Draft (in-memory only) SSH passwords for Remote SSH compute targets, keyed by
    /// provider kind. Loaded lazily from the credential store on first edit, written
    /// through on change; never stored in `settings.json`.
    pub ssh_password_drafts: std::collections::HashMap<LlmProviderKind, String>,
    /// Background "Test connection" results for Remote SSH compute targets, keyed by
    /// provider kind.
    pub ssh_test: std::collections::HashMap<LlmProviderKind, SshTestStatus>,
    /// Channel for SSH "Test connection" results (drained each frame).
    pub ssh_test_rx: Option<std::sync::mpsc::Receiver<SshTestMsg>>,
    /// Provider whose API key was just edited, and when (egui time). Once typing settles the
    /// model list is reloaded, which checks the new key without a separate button.
    pub key_edited: Option<(LlmProviderKind, f64)>,
    /// Provider page decided to show its API key first (a hosted API with no key yet), kept
    /// for that provider so the page doesn't jump once the first character is typed.
    pub key_first: Option<(LlmProviderKind, bool)>,
    /// Focus the provider page's API key field on its next draw (opened from "Add … key").
    pub focus_key: bool,
    /// Settings → Server & phone: the oxi server on this machine and phone pairing.
    pub server: super::settings_ui::server_panel::ServerPanel,
    /// Settings → Providers: background probe, update, and login state for coding-agent CLIs.
    pub cli_agents: super::settings_ui::provider_cli::CliAgentsState,
    /// Connection cards: server probes, host suggestions, address drafts.
    pub connection: super::settings_ui::connection_helpers::ConnectionUiState,
    /// Settings → Image generation: SSH password draft, tests.
    pub image_gen: super::settings_ui::image_gen_panel::ImageGenPanelState,
    pub connectors: super::settings_ui::connectors_panel::ConnectorsState,
}

/// The diff view that replaces the chat while a file/commit diff is open.
#[derive(Default)]
pub struct DiffViewState {
    /// Set while the diff view is shown in place of the chat.
    pub open: bool,
    /// Parsed git diff plus its view state (layout mode, folds, scroll), rebuilt only when
    /// the diff text changes.
    pub git: Option<crate::ui::diff_view::DiffView>,
}

/// Older Assistant chapter loaded purely for continuous UI display above the active chapter.
#[derive(Clone)]
pub struct ArchivedChapter {
    pub id: String,
    pub rotated_at: i64,
    pub messages: Vec<crate::model::ChatMessage>,
    pub previous_chapter: Option<crate::model::ChapterLink>,
}

/// UI-only chain of earlier Assistant chapters for one active chapter file.
#[derive(Default)]
pub struct ChapterHistory {
    /// Active assistant chapter file this chain belongs to.
    pub active_file: Option<String>,
    /// Oldest-first archived chapters immediately preceding the active chapter.
    pub chapters: Vec<ArchivedChapter>,
    /// Chapter id currently being fetched from a daemon (`chat.get`).
    pub loading_prev: Option<String>,
    /// Chapter ids that failed to load (avoid retrying endlessly).
    pub failed: std::collections::HashSet<String>,
    /// Measured heights for archived transcript units, keyed by `(chapter_id, unit_start)`.
    pub heights: std::collections::HashMap<(String, usize), TranscriptUnitHeight>,
    /// Total height of the archived section rendered last frame (to compute prepend delta).
    pub last_prefix_height: f32,
    /// Whether an older chapter was prepended and needs its scroll offset compensated next frame.
    pub awaiting_prepend_delta: bool,
}

impl ChapterHistory {
    pub fn reset(&mut self, active_file: Option<String>) {
        self.active_file = active_file;
        self.chapters.clear();
        self.loading_prev = None;
        self.failed.clear();
        self.heights.clear();
        self.last_prefix_height = 0.0;
        self.awaiting_prepend_delta = false;
    }

    pub fn prepend(&mut self, chapter: ArchivedChapter) -> bool {
        if self.chapters.iter().any(|c| c.id == chapter.id) {
            return false;
        }
        self.chapters.insert(0, chapter);
        self.awaiting_prepend_delta = true;
        true
    }
}

/// Chat transcript scrolling, virtualization caches and per-message UI.
pub struct TranscriptState {
    pub scroll_id: egui::Id,
    pub scroll_to_bottom_once: bool,
    /// Keep transcript `stick_to_bottom` for a few frames while a newly opened/session-loaded
    /// conversation settles its layout.
    pub stick_bottom_hold_frames: u8,
    /// Whether last frame's view was (nearly) at the end of the transcript.
    pub at_bottom: bool,
    /// The failure card at the end of the transcript last frame, to notice a new one.
    pub error_shown: Option<(SessionKey, String)>,
    /// Measured heights of transcript units (a user message or a contiguous assistant run),
    /// keyed by `(workspace_idx, session_idx, unit_start_message_idx)`. Units outside the
    /// scroll viewport advance the cursor by their cached height instead of being rendered,
    /// so a long conversation costs O(visible) per frame instead of O(history). Entries are
    /// revalidated against the column width and a cheap content fingerprint, and re-measured
    /// whenever the unit actually renders.
    pub heights: std::collections::HashMap<(usize, usize, usize), TranscriptUnitHeight>,
    /// Column width (`f32` bits) seen last frame, and the input time it last changed. While the
    /// window is being resized, off-screen units keep their heights from the old width instead
    /// of all being laid out again every frame.
    pub width_bits: u32,
    pub width_changed_at: f64,
    /// Tool-detail mode the cached heights were measured with; switching it re-measures them.
    pub tool_detail: crate::settings::ToolDetail,
    /// Transcript units laid out for real last frame. While the pointer rests over the
    /// transcript none of them is culled, so the widget under the cursor cannot flip between a
    /// real label and a placeholder right before a click. See `render_conversation`.
    pub rendered: std::collections::HashSet<(usize, usize, usize)>,
    /// File lists and view state of "N files changed" cards under agent turns.
    pub turn_changes: super::turn_changes::TurnChangesCache,
    pub evidence: super::evidence_card::EvidenceCardCache,
    /// Right-click menu of a transcript message (fork, copy).
    pub message_menu: Option<super::fork::MessageMenu>,
    /// The transcript's text selection as it was when a right-click began. egui collapses a
    /// label selection on any press, so it is put back while the message menu is open.
    pub held_selection: Option<egui::text_selection::LabelSelectionState>,
    /// "Copy selection" was chosen: copy the held selection on the next frame.
    pub copy_held_selection: bool,
    /// Where last frame's transcript was visible, for routing right-clicks in `raw_input_hook`.
    pub viewport: Option<(egui::LayerId, egui::Rect)>,
    /// A right-press over a selected transcript was kept from egui (its labels would start a
    /// new selection on it); the matching release is kept back too.
    pub swallowing_secondary: bool,
    /// The swallowed right-click's position, for this frame's `detect_message_menu`.
    pub secondary_click: Option<egui::Pos2>,
    /// The Cmd/Ctrl+F bar over the transcript, while open.
    pub find: Option<super::conversation::find::ChatFind>,
    /// UI-only archived Assistant chapters displayed above the active chapter.
    pub chapter_history: ChapterHistory,
}

impl Default for TranscriptState {
    fn default() -> Self {
        Self {
            scroll_id: egui::Id::new("main_chat_scroll"),
            // A freshly opened chat starts at its newest message.
            scroll_to_bottom_once: true,
            stick_bottom_hold_frames: 0,
            at_bottom: true,
            error_shown: None,
            heights: Default::default(),
            width_bits: 0,
            width_changed_at: f64::NEG_INFINITY,
            tool_detail: Default::default(),
            rendered: Default::default(),
            turn_changes: Default::default(),
            evidence: Default::default(),
            message_menu: None,
            held_selection: None,
            copy_held_selection: false,
            viewport: None,
            swallowing_secondary: false,
            secondary_click: None,
            find: None,
            chapter_history: ChapterHistory::default(),
        }
    }
}

/// Source-control panel and the git worker plumbing (the repository data is `git`).
#[derive(Default)]
pub struct GitUiState {
    /// Right sidebar visibility (shared by Git and Browser), active mode, and Git panel width
    /// (Browser keeps its own width in `browser_ui.width`).
    pub open: bool,
    pub mode: RightSidebarMode,
    pub width: f32,
    pub tab: crate::app::git_panel::GitTab,
    pub commit_message: String,
    pub new_branch: String,
    pub changes_tree_view: bool,
    /// Folder folds are independent in Staged and Changes.
    pub collapsed_change_dirs: std::collections::HashSet<String>,
    /// A safe branch delete in flight: if git refuses it as unmerged, the panel asks
    /// whether to force it.
    pub pending_branch_delete: Option<String>,
    /// Branch comparison shown by the Compare tab (see [`crate::git::compare`]).
    pub compare: crate::app::git_panel::CompareView,
    /// Set while a commit-message generation is in flight: we've asked the git worker for
    /// the diff and are waiting for it to come back so we can kick off the LLM completion.
    pub commit_gen_pending: bool,
    /// When true, once the generated commit message finishes, automatically stage (if needed)
    /// and commit with it.
    pub commit_after_gen: bool,
    /// Receiver for the in-flight commit-message completion (deltas + terminal Done).
    /// `Some` while generating; cleared when the run finishes.
    pub commit_gen_rx: Option<std::sync::mpsc::Receiver<crate::agent::CompleteEvent>>,
    /// Last commit-generation error, shown inline under the composer until the next run.
    pub commit_gen_error: Option<String>,
    /// Commit message stashed while a generation streams into the field; restored
    /// if the generation fails so the user's own text isn't lost.
    pub commit_gen_stash: Option<String>,
    /// Git worker request channel. Responses arrive on `rx`; drained each frame.
    pub tx: Option<crate::git::GitSender>,
    pub rx: Option<std::sync::mpsc::Receiver<crate::git::GitState>>,
    /// Time and scope (full snapshot or branch only) of the last automatic refresh.
    pub last_auto_refresh: Option<(Instant, bool)>,
    /// How long the last automatic full snapshot took, from request to answer.
    pub last_full_refresh_cost: std::time::Duration,
    pub auto_refresh_pending: bool,
    /// Counts finished Git snapshots: diff tabs re-read their base when it changes.
    pub epoch: u64,
}

/// Update check against GitHub releases.
#[derive(Default)]
pub struct UpdateCheckState {
    /// True once the on-startup update check has been kicked off (it runs once per
    /// app start; the About panel's button can force a re-run).
    pub started: bool,
    /// True while an update check is in flight.
    pub checking: bool,
    /// When the last check started; long-running windows check again every few hours.
    pub last_check: Option<std::time::Instant>,
    /// Installing the release the check found (automatically, or from About).
    pub install: UpdateInstall,
    /// Channel for the install result (drained each frame).
    pub install_rx: Option<std::sync::mpsc::Receiver<UpdateInstallMsg>>,
    /// Outcome of the last update check. Errors are only surfaced in the About panel.
    pub result: Option<Result<crate::update::ReleaseInfo, String>>,
    /// Channel for the update-check result (drained each frame).
    pub rx: Option<std::sync::mpsc::Receiver<UpdateMsg>>,
    /// The update this launch is on probation for (its backup is kept, see
    /// [`crate::update::note_launch`]).
    pub probation: Option<crate::update::Pending>,
    /// The "previous launches didn't last" banner was dismissed.
    pub probation_dismissed: bool,
}

pub struct ConversationState {
    /// Never empty: once the user removes every workspace, a hidden scratch workspace rooted at
    /// the home directory takes index 0 and `no_workspace` is set.
    pub workspaces: Vec<Workspace>,
    pub active_workspace: usize,
    /// The only entry in `workspaces` is the hidden scratch one: the sidebar shows an empty
    /// state and nothing is persisted until the user opens a folder.
    pub no_workspace: bool,
    /// What new project chats use, kept while the assistant's chat is open.
    pub project_config: Option<crate::model::SessionConfig>,
    pub composer: ComposerState,
    pub sidebar: SidebarState,
    pub explorer: ExplorerState,
    pub project_search: crate::app::file_explorer::ProjectSearchState,
    pub editor: EditorState,
    pub terminal_panel: TerminalPanelState,
    /// Saved remote SSH servers, the active server scope, and per-server last workspace.
    pub servers: super::servers::ServersStore,
    pub settings: AppSettings,
    pub settings_page: SettingsPageState,
    /// First launch (no settings.json yet): once provider discovery finishes, switch to a coding
    /// agent found on this computer instead of greeting the user with "needs an API key".
    pub first_run_pick_pending: bool,
    /// Search text while the keyboard shortcuts sheet is open.
    pub shortcuts_query: Option<String>,
    pub diff_view: DiffViewState,
    pub transcript: TranscriptState,
    /// Work tree create/merge operations running in the background.
    pub worktree_ops: Vec<std::sync::mpsc::Receiver<super::worktrees::WorktreeResult>>,
    /// Tasks chats' agents delegated to other agents (see [`super::delegation`]).
    pub delegations: Vec<super::delegation::DelegatedTask>,
    /// One app window at a time reconciles and changes a saved lead's worker records.
    pub worker_owners: HashMap<String, std::fs::File>,
    /// Comments on diff lines, sent with the next message of their workspace's chat.
    pub review_comments: Vec<super::review_comments::ReviewComment>,
    /// The diff comment being written.
    pub comment_draft: Option<super::review_comments::CommentDraft>,
    /// Setup scripts running (or just finished) in new work trees.
    pub worktree_setups: Vec<super::worktree_setup::WorktreeSetup>,
    /// The work tree setup script being edited: (main checkout root, draft).
    pub setup_script_editor: Option<(String, String)>,
    /// A second chat shown next to the active one (see [`super::split_view`]).
    pub split: Option<super::split_view::SplitView>,
    /// The chat to show next to the work tree chat being created.
    pub pending_split: Option<super::split_view::ChatRef>,
    /// Background filesystem chores (see [`super::chores`]).
    pub chores: Vec<super::chores::Chore>,
    pub git_ui: GitUiState,
    pub browser_ui: super::browser_panel::BrowserPanelState,
    pub git: crate::git::GitState,
    /// Destructive action awaiting confirmation in the shared modal (delete chat /
    /// workspace / model, git discard). At most one at a time, app-wide.
    pub confirm_prompt: Option<ConfirmAction>,
    /// What removing the work tree behind [`Self::confirm_prompt`] would lose, and the
    /// user's choices about it.
    pub worktree_risk: Option<super::worktrees::WorktreeRiskCheck>,
    /// What deleting the folder of the project behind [`Self::confirm_prompt`] would lose.
    pub project_removal: Option<super::project_removal::ProjectRemovalCheck>,
    /// What the rewind behind [`Self::confirm_prompt`] would restore, and its conflict check.
    pub rewind_check: Option<super::rewind::RewindCheck>,
    /// Rewinds waiting for their files to be restored.
    pub rewind_jobs: Vec<super::rewind::RewindJob>,
    /// In-flight chat-title completions: (workspace root, session file, auto title it replaces).
    pub title_gen: Vec<(
        String,
        String,
        String,
        std::sync::mpsc::Receiver<crate::agent::CompleteEvent>,
    )>,
    /// Titles the helper model gave chats, by session file: an agent's own title still replaces
    /// them, unlike a rename.
    pub helper_titles: std::collections::HashMap<String, String>,
    /// egui context used for the git worker so it can request repaints.
    pub git_ctx: eframe::egui::Context,
    /// Background model-list fetch results keyed by provider kind.
    pub fetched_models: std::collections::HashMap<LlmProviderKind, FetchedModels>,
    /// Channels for in-flight model-list fetch results (drained each frame).
    /// Multiple fetches can overlap when switching provider/settings tabs; keeping all
    /// receivers prevents an older provider from getting stuck in `loading` after its
    /// receiver is overwritten.
    pub model_rxs: Vec<std::sync::mpsc::Receiver<ModelFetchMsg>>,
    /// When each chat's ACP agent was last launched ahead of a message being typed, by ACP
    /// session key, so a failing launch is not retried every frame.
    pub acp_prewarmed_at: std::collections::HashMap<String, Instant>,
    /// The open "Import agent session" dialog.
    pub import_sessions: Option<super::import_sessions::ImportDialog>,
    pub local_models: LocalModelsUiState,
    /// Receivers for local/remote model operations. Several operations can overlap (for
    /// example, an automatic SSH listing and a HuggingFace search), so replacing a single
    /// receiver here would lose the older operation's result and leave its loading flag stuck.
    pub local_model_rxs: Vec<std::sync::mpsc::Receiver<crate::local_models::LocalModelMsg>>,
    pub local_runtime: Option<LocalRuntimeState>,
    /// `/image` generations in flight (see [`super::image_gen_chat`]).
    pub image_gen: super::image_gen_chat::ImageGenUiState,
    pub update: UpdateCheckState,
    /// In-flight context compaction (manual `/compact` or automatic pre-send), if any.
    /// At most one runs app-wide; drained each frame. See [`super::compaction`].
    pub compaction: Option<super::compaction::ActiveCompaction>,
    /// UI state for Settings → Voice + the composer mic button.
    pub voice_ui: VoiceUiState,
    /// Per-download-operation channel for the voice model catalog (drained each frame),
    /// using the same take/put-back pattern as the local-model receivers.
    pub voice_model_rx: Option<std::sync::mpsc::Receiver<crate::voice_models::VoiceModelMsg>>,
}

/// A button on the sidebar notice that opens a file. It belongs to one notice text, so a
/// different notice replacing it never shows a stale button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticeFile {
    pub for_text: String,
    pub label: &'static str,
    pub path: std::path::PathBuf,
    /// Show the file in the file manager instead of opening it.
    pub reveal: bool,
}

impl NoticeFile {
    /// The button for `notice`, if this file belongs to it.
    pub fn for_notice(file: Option<&Self>, notice: &str) -> Option<Self> {
        file.filter(|f| f.for_text == notice).cloned()
    }
}

#[cfg(test)]
mod notice_file_tests {
    use super::NoticeFile;

    #[test]
    fn a_notice_button_belongs_to_its_own_notice() {
        let file = NoticeFile {
            for_text: "oxi hit an internal error last time.".into(),
            label: "Open crash log",
            path: "crash.log".into(),
            reveal: false,
        };
        assert_eq!(
            NoticeFile::for_notice(Some(&file), "oxi hit an internal error last time."),
            Some(file.clone())
        );
        assert_eq!(
            NoticeFile::for_notice(Some(&file), "Could not switch project."),
            None
        );
        assert_eq!(NoticeFile::for_notice(None, "anything"), None);
    }
}
