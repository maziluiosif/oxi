//! Chat tabs: each worktree's open chats, kept by the layout module ([`super::layout`]).
//!
//! The layout says which chats are open as tabs, in what order, and which one is in front.
//! `conv.active_workspace` and each `Workspace.active` stay as a cache of the current chat
//! ([`OxiApp::current_chat_key`]) for the code that works on "the current chat" (composer,
//! drafts, remote, headless, find). The chat switches (`select_session_in_workspace`,
//! `new_chat`) open or focus the chat's tab as they switch, and [`OxiApp::follow_layout`]
//! brings the cache in line with the layout every frame.
//!
//! A worktree gets its layout once its chat list has loaded: the saved one is reconciled,
//! or a first one is migrated. Until then it has none, and the sidebar lists its chats as it
//! always did.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;

use super::OxiApp;
use super::layout::persist::{LayoutFile, LayoutJson};
use super::layout::{
    Busy, ChatFacts, ChatList, ChatRef, ChatStatus, Command, DocRef, Effect, Facts, Layout,
    LayoutStore, Place, Presence, SessionInfo, TabId, TabKey, paths_to_probe,
};
use crate::model::ChatId;

/// The app's side of the layouts: the store, `layout.json` and what the file keeps beside them.
#[derive(Default)]
pub(crate) struct Layouts {
    pub(crate) store: LayoutStore,
    /// `layout.json`. Tests run without one, so they never read or write the file.
    json: Option<LayoutJson>,
    /// The file's other fields: the notice flag, archive times and visit times.
    pub(super) meta: LayoutFile,
    /// Worktrees whose chat list has loaded, and whose layout was reconciled or migrated since.
    loaded: HashSet<PathBuf>,
    /// `layout.json` could not be read: every worktree is rebuilt from its chats, not migrated.
    rebuild: bool,
    /// The chat tab being renamed in the strip, and its draft title.
    pub(crate) renaming: Option<(ChatId, String)>,
    /// The tab each group's strip last scrolled into view, and its worktree.
    pub(crate) strip_shown: HashMap<super::layout::GroupId, (PathBuf, TabId)>,
    /// The groups' state beside the layout (`groups.rs`).
    pub(crate) groups: super::groups::GroupsView,
    /// Closed chats waiting for their archive time (`chat_close.rs`).
    pub(crate) closing: super::chat_close::Closing,
    /// Restored layouts whose paths are being probed off the UI thread.
    probes: Vec<LayoutProbe>,
}

/// Whether the paths a worktree's restored layout names exist, being answered on a thread of
/// its own.
struct LayoutProbe {
    root: PathBuf,
    rx: Receiver<HashMap<PathBuf, Presence>>,
}

impl Layouts {
    /// Reads `layout.json` from the config directory.
    pub(crate) fn load() -> Self {
        Self::load_from(crate::app_dirs::config_dir().join(super::layout::persist::FILE_NAME))
    }

    /// Reads the layouts kept at `path`.
    pub(crate) fn load_from(path: PathBuf) -> Self {
        let (json, loaded) = LayoutJson::load(path, SystemTime::now());
        let store = LayoutStore::from_file(&loaded.file);
        let mut meta = loaded.file;
        meta.worktrees.clear();
        Self {
            store,
            json: Some(json),
            meta,
            rebuild: loaded.rebuild,
            ..Self::default()
        }
    }

    /// Notes a change to save.
    pub(crate) fn changed(&mut self) {
        if let Some(json) = &mut self.json {
            json.changed(Instant::now());
        }
    }

    /// What `layout.json` would hold now.
    #[cfg(test)]
    pub(crate) fn snapshot_for_test(&self) -> LayoutFile {
        snapshot(&self.store, &self.meta)
    }

    /// Whether worktree `root`'s chat list has loaded, so its layout is the one to show.
    pub(crate) fn is_loaded(&self, root: &Path) -> bool {
        self.loaded.contains(root)
    }
}

/// What the file holds now.
fn snapshot(store: &LayoutStore, meta: &LayoutFile) -> LayoutFile {
    let mut file = meta.clone();
    store.save_into(&mut file);
    file
}

/// A chat tab of a worktree, with the row of the chat it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ChatTab {
    pub(crate) tab: TabId,
    /// The chat's index in its workspace's `sessions`.
    pub(crate) si: usize,
    /// An owned chat shown from its lead: never listed in the sidebar.
    pub(crate) view_only: bool,
}

/// Unix seconds.
pub(super) fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What the layout commands ask the app about worktree `wi`.
struct AppFacts<'a> {
    app: &'a OxiApp,
    wi: usize,
}

impl Facts for AppFacts<'_> {
    fn chat(&self, chat: &ChatRef) -> ChatFacts {
        let app = self.app;
        let Some(si) = app.session_of_chat(self.wi, chat) else {
            return ChatFacts {
                deleted: true,
                ..ChatFacts::default()
            };
        };
        let ws = &app.conv.workspaces[self.wi];
        let session = &ws.sessions[si];
        let key = app.session_key(self.wi, si);
        // What the tab's status glyph shows decides whether closing asks, so the prompt
        // matches what the user sees.
        let busy = match app.chat_status(self.wi, si) {
            ChatStatus::NeedsYou => Some(Busy::NeedsYou),
            ChatStatus::Working => Some(Busy::Working),
            ChatStatus::Monitoring => Some(Busy::Monitoring),
            ChatStatus::Failed | ChatStatus::Stopped | ChatStatus::Done | ChatStatus::Idle => None,
        };
        let composer = if key == app.active_session_key() {
            &app.conv.composer.input
        } else {
            &session.input_text
        };
        ChatFacts {
            busy,
            archived: session
                .session_file
                .as_ref()
                .is_some_and(|file| ws.archived.contains(file)),
            deleted: false,
            owner: app.chat_owner(self.wi, si),
            running_owned: app
                .running_owned_chats(key)
                .into_iter()
                .map(|file| ChatRef::SessionFile(PathBuf::from(file)))
                .collect(),
            composer_text: !composer.trim().is_empty(),
        }
    }

    /// An open file or untitled buffer of the worktree with unsaved changes. The scratchpad
    /// saves itself.
    fn unsaved(&self, doc: &DocRef) -> bool {
        let documents = self.app.documents_of(self.wi);
        match doc {
            DocRef::Path(path) => documents.iter().any(|d| {
                !d.is_scratchpad && d.untitled.is_none() && d.path == *path && d.is_dirty()
            }),
            DocRef::Untitled(n) => documents
                .iter()
                .any(|d| d.untitled == Some(*n) && d.is_dirty()),
        }
    }

    fn terminal_busy(&self, tab: TabId) -> bool {
        let root = self.app.layout_root(self.wi);
        self.app.terminal_tabs.busy(&root, tab)
    }
}

impl OxiApp {
    /// The root a workspace's layout is kept under.
    pub(crate) fn layout_root(&self, wi: usize) -> PathBuf {
        PathBuf::from(&self.conv.workspaces[wi].root_path)
    }

    /// How a tab names chat `si` of workspace `wi`: its session file, or its in-memory id while
    /// it has none.
    pub(crate) fn tab_chat_ref(&self, wi: usize, si: usize) -> ChatRef {
        let session = &self.conv.workspaces[wi].sessions[si];
        match &session.session_file {
            Some(file) => ChatRef::SessionFile(PathBuf::from(file)),
            None => ChatRef::InMemory(session.chat_id.raw()),
        }
    }

    /// The row of workspace `wi` that shows `chat`.
    pub(crate) fn session_of_chat(&self, wi: usize, chat: &ChatRef) -> Option<usize> {
        let sessions = &self.conv.workspaces[wi].sessions;
        match chat {
            // Session files are kept as strings: compare them as such (this runs every frame).
            ChatRef::SessionFile(file) => {
                let file = file.to_str()?;
                sessions
                    .iter()
                    .position(|s| s.session_file.as_deref() == Some(file))
            }
            ChatRef::InMemory(id) => sessions.iter().position(|s| s.chat_id.raw() == *id),
        }
    }

    /// The lead of an owned chat (an orchestrator worker): the chat's tab is view-only.
    pub(crate) fn chat_owner(&self, wi: usize, si: usize) -> Option<ChatRef> {
        let session = &self.conv.workspaces[wi].sessions[si];
        let lead = session
            .config
            .as_ref()
            .and_then(|config| config.lead.clone())
            .or_else(|| self.worker_lead(session.session_file.as_deref()?))?;
        // That is the lead's agent session key: an orchestrator lead's carries its role.
        let file = lead.strip_suffix("#lead").unwrap_or(&lead);
        Some(ChatRef::SessionFile(PathBuf::from(file)))
    }

    /// Worktree `wi`'s chat tabs, left group first, each group in strip order. `None` until its
    /// chat list has loaded. A tab whose chat is not listed (yet) is left out.
    pub(crate) fn chat_tabs(&self, wi: usize) -> Option<Vec<ChatTab>> {
        let tabs = self.strip_tabs(wi)?;
        Some(
            tabs.into_iter()
                .filter_map(|tab| match tab {
                    super::file_explorer::StripTab::Chat(chat) => Some(chat),
                    _ => None,
                })
                .collect(),
        )
    }

    /// Applies `command` to worktree `wi`'s layout, saves it, and carries out the archive
    /// effects. The other effects are returned for the caller.
    pub(crate) fn apply_layout(&mut self, wi: usize, command: Command) -> Vec<Effect> {
        // These open a preview, which can take the place of the group's preview tab.
        let replaces = matches!(
            command,
            Command::Preview { .. } | Command::Back | Command::Forward
        );
        let open_before = if replaces {
            self.document_tab_keys(wi)
        } else {
            Vec::new()
        };
        let root = self.layout_root(wi);
        let mut store = std::mem::take(&mut self.layouts.store);
        let before = (
            store.layout(&root).cloned(),
            store.active_worktree().map(Path::to_owned),
        );
        let effects = store.apply(&root, command, &AppFacts { app: self, wi });
        let after = (store.layout(&root), store.active_worktree());
        if after.0 != before.0.as_ref() || after.1 != before.1.as_deref() {
            self.layouts.changed();
        }
        self.layouts.store = store;
        self.carry_out_layout_effects(wi, &effects);
        if replaces {
            self.forget_closed_tabs(wi, &open_before);
        }
        effects
    }

    /// Runs a close command on worktree `wi` (Close, Close Others, Close to the Right, or what
    /// the user agreed to), asking first when it would lose something it hasn't asked about.
    /// The current chat follows what is left (possibly none: the landing view), and
    /// what shows afterwards takes focus. Every way of closing tabs ends here, so chats, files
    /// and terminals share one path: a lone unsaved file asks Save / Don't Save / Cancel, the
    /// rest the generic prompt, whose OK comes back here with the command it carries.
    pub(crate) fn close_tabs(&mut self, wi: usize, command: Command) {
        if wi >= self.conv.workspaces.len() {
            return;
        }
        let open_before = self.document_tab_keys(wi);
        let mut asked = false;
        for effect in self.apply_layout(wi, command) {
            if let Effect::Confirm(confirm) = effect {
                if !self.ask_to_close_unsaved_file(wi, &confirm) {
                    self.request_confirm(super::state::ConfirmAction::CloseTabs { wi, confirm });
                }
                asked = true;
            }
        }
        self.follow_layout();
        if !asked {
            self.after_tabs_closed(wi, &open_before);
            self.focus_active_view_next_frame();
        }
    }

    /// Opens chat `si` of workspace `wi` as a tab at `place`, or focuses its tab. An archived
    /// chat is unarchived; an owned one gets a view-only tab. Nothing happens before the
    /// worktree's chat list has loaded.
    pub(crate) fn open_chat_tab(&mut self, wi: usize, si: usize, place: Place) {
        if !self.layouts.is_loaded(&self.layout_root(wi)) {
            return;
        }
        let key = TabKey::Chat(self.tab_chat_ref(wi, si));
        self.apply_layout(wi, Command::Open { key, place });
    }

    /// The tab showing chat `si` of workspace `wi`.
    pub(crate) fn chat_tab_of(&self, wi: usize, si: usize) -> Option<TabId> {
        let root = self.layout_root(wi);
        let key = TabKey::Chat(self.tab_chat_ref(wi, si));
        self.layouts.store.layout(&root)?.find(&key)
    }

    /// Forgets a deleted chat's tab (and its ⌘⇧T entries). Call before its row goes.
    pub(crate) fn forget_chat_tab(&mut self, wi: usize, chat: ChatRef) {
        if self.layouts.store.layout(&self.layout_root(wi)).is_some() {
            self.apply_layout(wi, Command::DeleteChat(chat));
        }
    }

    /// Carries out what a layout command or migration says to, in order: archives and
    /// unarchives here, the rest (stopping chats, stashing drafts, asking) in `chat_close.rs`.
    fn carry_out_layout_effects(&mut self, wi: usize, effects: &[Effect]) {
        let mut archive_changed = false;
        for effect in effects {
            match effect {
                Effect::ArchiveChat(ChatRef::SessionFile(file)) => {
                    let file_str = file.to_string_lossy().into_owned();
                    let ws = &mut self.conv.workspaces[wi];
                    if !ws.archived.contains(&file_str) {
                        ws.archived.push(file_str);
                    }
                    self.chat_archived(file.clone());
                    archive_changed = true;
                }
                Effect::KillTerminal(tab) => self.terminal_tabs.kill(&self.layout_root(wi), *tab),
                Effect::DeleteScrollback(tab) => self.delete_terminal_scrollback(wi, *tab),
                Effect::DeleteDraft(tab) => self.delete_file_draft(wi, *tab),
                Effect::UnarchiveChat(ChatRef::SessionFile(file)) => {
                    let file_str = file.to_string_lossy();
                    self.conv.workspaces[wi]
                        .archived
                        .retain(|f| f.as_str() != file_str);
                    self.layouts.meta.archived_at.remove(file);
                    self.chat_unarchived(file);
                    archive_changed = true;
                }
                effect => self.carry_out_chat_effect(wi, effect),
            }
        }
        // Saved before the next session-list refresh, so reconcile can't put a closed tab back.
        if archive_changed {
            self.settle_archive_times();
            self.layouts.changed();
            if !self.conv.no_workspace {
                self.sync_workspaces_to_settings();
            }
        }
    }

    /// What reconcile and migration know about worktree `wi`'s chats: headers and file
    /// metadata only.
    fn session_infos(&self, wi: usize) -> Vec<SessionInfo> {
        let ws = &self.conv.workspaces[wi];
        let remote = crate::remote::is_remote(&ws.root_path);
        ws.sessions
            .iter()
            .enumerate()
            .filter_map(|(si, session)| {
                let file = session.session_file.as_ref()?;
                let path = PathBuf::from(file);
                Some(SessionInfo {
                    modified: unix_secs(session.modified),
                    archived: ws.archived.contains(file),
                    archived_at: self.layouts.meta.archived_at.get(&path).copied(),
                    last_user_message: self.layouts.closing.user_message_at(&path),
                    owned: self.chat_owner(wi, si).is_some(),
                    pinned: ws.pinned.contains(file),
                    crash_journal: !remote
                        && crate::session_store::run_journal::path_for(file).exists(),
                    file: path,
                })
            })
            .collect()
    }

    /// Asks, off the UI thread, whether the paths `root`'s layout names exist; the answer is
    /// applied when it arrives (`apply_layout_probes`). A remote worktree's paths stay unknown,
    /// so its tabs stay until it can answer.
    fn start_layout_probe(&mut self, root: &Path) {
        if crate::remote::is_remote(&root.to_string_lossy()) {
            return;
        }
        let Some(layout) = self.layouts.store.layout(root) else {
            return;
        };
        let paths = paths_to_probe(layout, root);
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.conv.git_ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("oxi-layout-probe".into())
            .spawn(move || {
                let answers: HashMap<PathBuf, Presence> = paths
                    .into_iter()
                    .map(|path| {
                        let presence = match path.try_exists() {
                            Ok(true) => Presence::Present,
                            Ok(false) => Presence::Missing,
                            Err(_) => Presence::Unknown,
                        };
                        (path, presence)
                    })
                    .collect();
                let _ = tx.send(answers);
                ctx.request_repaint();
            });
        if spawned.is_ok() {
            self.layouts.probes.push(LayoutProbe {
                root: root.to_path_buf(),
                rx,
            });
        }
    }

    /// Every frame: applies the probe answers that arrived, and asks for another frame while
    /// one is still out.
    pub(crate) fn apply_layout_probes(&mut self, ctx: &egui::Context) {
        if self.layouts.probes.is_empty() {
            return;
        }
        let mut answered = Vec::new();
        self.layouts
            .probes
            .retain(|probe| match probe.rx.try_recv() {
                Ok(answers) => {
                    answered.push((probe.root.clone(), answers));
                    false
                }
                Err(TryRecvError::Empty) => true,
                Err(TryRecvError::Disconnected) => false,
            });
        for (root, answers) in answered {
            self.apply_layout_probe(&root, &answers);
        }
        if !self.layouts.probes.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    /// Waits for every probe still out and applies its answer.
    #[cfg(test)]
    pub(crate) fn wait_for_layout_probes(&mut self) {
        for probe in std::mem::take(&mut self.layouts.probes) {
            if let Ok(answers) = probe.rx.recv_timeout(Duration::from_secs(10)) {
                self.apply_layout_probe(&probe.root, &answers);
            }
        }
    }

    /// Reconciles `root`'s layout again with the probe's answers: tabs whose chat, file or
    /// directory turned out missing go. A worktree removed meanwhile is skipped.
    fn apply_layout_probe(&mut self, root: &Path, answers: &HashMap<PathBuf, Presence>) {
        if !self.layouts.is_loaded(root) {
            return;
        }
        let Some(wi) = (0..self.conv.workspaces.len()).find(|&wi| self.layout_root(wi) == root)
        else {
            return;
        };
        let sessions = self.session_infos(wi);
        let before = self.layouts.store.layout(root).cloned();
        let effects = self.layouts.store.probe_answered(root, &sessions, answers);
        if self.layouts.store.layout(root) != before.as_ref() {
            self.layouts.changed();
        }
        self.carry_out_layout_effects(wi, &effects);
    }

    /// Once worktree `wi`'s chat list has loaded: reconciles its saved layout, or migrates it
    /// if it has none. Returns how many chats migration archived. The saved layout's
    /// paths are probed off the UI thread meanwhile: until the answer arrives, every path is
    /// unknown, so its tabs stay.
    pub(crate) fn layout_chats_loaded(&mut self, wi: usize) -> Option<usize> {
        let root = self.layout_root(wi);
        let sessions = self.session_infos(wi);
        let saved = self.layouts.store.layout(&root).is_some();
        let probe = HashMap::<PathBuf, Presence>::new();
        let last_active = self
            .conv
            .settings
            .last_active_session_file
            .as_deref()
            .map(PathBuf::from);
        let list = ChatList {
            sessions: &sessions,
            last_active: last_active.as_deref(),
            now: unix_secs(SystemTime::now()),
        };
        let loaded = self.layouts.store.chats_loaded(&root, &list, &probe);
        if saved {
            self.start_layout_probe(&root);
        }
        self.layouts.loaded.insert(root);
        self.layouts.changed();
        self.carry_out_layout_effects(wi, &loaded.effects);
        self.restore_file_drafts(wi);
        loaded.migrated
    }

    /// Worktree `wi`'s chat list changed: a chat was added or removed by another client, or
    /// archived or unarchived here. Drops archived chats' tabs and adds tabs for new chats; a
    /// worktree whose list had not loaded yet is reconciled or migrated now.
    pub(crate) fn layout_chats_changed(&mut self, wi: usize) {
        let root = self.layout_root(wi);
        if !self.layouts.is_loaded(&root) {
            self.layout_chats_loaded(wi);
            return;
        }
        self.date_user_messages(wi);
        let sessions = self.session_infos(wi);
        let effects = self.layouts.store.chats_refreshed(&root, &sessions);
        self.layouts.changed();
        self.carry_out_layout_effects(wi, &effects);
    }

    /// A worktree oxi just created gets its layout at once, with its one chat as a tab,
    /// so it is never migrated.
    pub(crate) fn new_worktree_layout(&mut self, wi: usize) {
        let root = self.layout_root(wi);
        self.layouts.store.insert(root.clone(), Layout::new());
        self.layouts.loaded.insert(root);
        let si = self.conv.workspaces[wi].active;
        self.open_chat_tab(wi, si, Place::Active);
    }

    /// Drops the layouts of workspaces that were removed.
    pub(crate) fn forget_removed_layouts(&mut self) {
        let roots: Vec<PathBuf> = (0..self.conv.workspaces.len())
            .map(|wi| self.layout_root(wi))
            .collect();
        self.layouts.store.retain_workspaces(&roots);
        self.layouts.loaded.retain(|root| roots.contains(root));
        self.terminal_tabs.retain_roots(&roots);
        self.layouts.changed();
    }

    /// At start: drops the layouts of roots that are no longer workspaces, then reconciles or
    /// migrates every local worktree (remote ones follow once their server lists their chats).
    /// On the first launch with tabs, says how many older chats moved to History.
    pub(crate) fn restore_layouts(&mut self) {
        let skip = usize::from(self.conv.no_workspace);
        let roots: Vec<PathBuf> = (skip..self.conv.workspaces.len())
            .map(|wi| self.layout_root(wi))
            .collect();
        self.layouts.store.retain_workspaces(&roots);
        if std::mem::take(&mut self.layouts.rebuild) {
            for root in &roots {
                if self.layouts.store.layout(root).is_none() {
                    self.layouts.store.insert(root.clone(), Layout::new());
                }
            }
        }
        let mut moved = 0;
        for wi in skip..self.conv.workspaces.len() {
            if !crate::remote::is_remote(&self.conv.workspaces[wi].root_path) {
                moved += self.layout_chats_loaded(wi).unwrap_or(0);
            }
        }
        if !self.layouts.meta.migrated_v1 {
            if moved > 0 {
                let notice = moved_to_history_notice(moved);
                self.conv.sidebar.notice_action = Some(super::state::NoticeAction {
                    for_text: notice.clone(),
                    label: "Open History",
                    does: super::state::NoticeDoes::ShowHistory,
                });
                self.conv.sidebar.notice = Some(notice);
            }
            self.layouts.meta.migrated_v1 = true;
            self.layouts.changed();
        }
        self.follow_layout();
    }

    /// Every frame: keeps the tabs and the current-chat cache in step.
    /// - A new chat's tab takes its session file once it has one; a tab whose new chat is gone
    ///   goes.
    /// - Each worktree's current chat is the one its row cache points at; the active
    ///   worktree switches chats the usual way when its tab changed. A worktree with no chat tab
    ///   has no current chat (`current_chat_key`): its row cache stays where it was.
    /// - Closed chats get their archive time once their stop has finished.
    pub(crate) fn follow_layout(&mut self) {
        self.settle_archive_times();
        for wi in 0..self.conv.workspaces.len() {
            let root = self.layout_root(wi);
            if !self.layouts.is_loaded(&root) {
                continue;
            }
            self.tidy_chat_tabs(wi, &root);
            let current = self.layouts.store.current_chat(&root).cloned();
            let Some(si) = current.and_then(|chat| self.session_of_chat(wi, &chat)) else {
                continue;
            };
            if si == self.conv.workspaces[wi].active {
                continue;
            }
            if wi == self.conv.active_workspace {
                self.select_session_in_workspace(wi, si);
            } else {
                self.conv.workspaces[wi].active = si;
            }
        }
        let active = self.conv.active_workspace;
        let root = self.layout_root(active);
        if self.layouts.is_loaded(&root) && self.layouts.store.active_worktree() != Some(&root) {
            self.layouts.store.set_active_worktree(root.clone());
            self.layouts
                .meta
                .last_visited
                .insert(root, unix_secs(SystemTime::now()));
            self.layouts.changed();
        }
    }

    /// Upgrades new chats' tabs whose session file now exists, and drops the tabs of new chats
    /// that are gone (discarded, or replaced by a remote worktree's list).
    fn tidy_chat_tabs(&mut self, wi: usize, root: &Path) {
        let Some(layout) = self.layouts.store.layout(root) else {
            return;
        };
        let in_memory: Vec<u64> = layout
            .groups()
            .into_iter()
            .filter_map(|g| layout.group(g))
            .flat_map(|g| g.tabs().iter().copied())
            .filter_map(|tab| match layout.tab(tab)?.key().chat()? {
                ChatRef::InMemory(id) => Some(*id),
                ChatRef::SessionFile(_) => None,
            })
            .collect();
        for id in in_memory {
            let chat = ChatRef::InMemory(id);
            match self.session_of_chat(wi, &chat) {
                Some(si) => {
                    if let Some(file) = self.conv.workspaces[wi].sessions[si].session_file.clone() {
                        self.layouts.store.upgrade_chat(id, PathBuf::from(file));
                        self.layouts.changed();
                    }
                }
                None => {
                    self.apply_layout(wi, Command::DeleteChat(chat));
                }
            }
        }
    }

    /// Writes `layout.json` when a write is due, and asks for a frame when the next one is.
    pub(crate) fn poll_layout_json(&mut self, ctx: &egui::Context) {
        // Unsaved buffers ride the layout's debounce (hot exit): an edit is a change to save,
        // and their drafts are written just before the layout that records them.
        self.watch_file_drafts();
        let now = Instant::now();
        let due = self.layouts.json.as_ref().and_then(LayoutJson::due_at);
        if due.is_some_and(|due| due <= now) {
            self.write_file_drafts();
        }
        let Layouts {
            store, json, meta, ..
        } = &mut self.layouts;
        let Some(json) = json.as_mut() else {
            return;
        };
        if let Err(e) = json.poll(now, || snapshot(store, meta)) {
            log::warn!("Could not save the tab layout: {e}");
        }
        if let Some(due) = json.due_at() {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
    }

    /// At quit: writes `layout.json` now if anything changed.
    pub(crate) fn flush_layout_json(&mut self) {
        let file = snapshot(&self.layouts.store, &self.layouts.meta);
        if let Some(json) = &mut self.layouts.json
            && let Err(e) = json.flush(&file)
        {
            log::warn!("Could not save the tab layout: {e}");
        }
    }
}

/// The workspace to open at start: `layout.json`'s active worktree, which supersedes the
/// settings' last-active workspace, when oxi still has it; else that setting's; else the folder
/// oxi was launched in; else the first.
pub(crate) fn startup_workspace(
    workspaces: &[super::state::Workspace],
    layout_active: Option<&Path>,
    settings_active: Option<&str>,
    launched_in: &str,
) -> usize {
    let position = |root: &str| workspaces.iter().position(|w| w.root_path == root);
    layout_active
        .and_then(|root| {
            workspaces
                .iter()
                .position(|w| Path::new(&w.root_path) == root)
        })
        .or_else(|| settings_active.and_then(position))
        .or_else(|| position(launched_in))
        .unwrap_or(0)
}

/// The one-time notice after the first launch with tabs.
pub(crate) fn moved_to_history_notice(moved: usize) -> String {
    let plural = if moved == 1 { "" } else { "s" };
    format!("{moved} older chat{plural} moved to History")
}

#[cfg(test)]
mod tests;
