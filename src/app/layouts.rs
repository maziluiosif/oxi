//! The app's side of the layouts ([`super::layout`]), whatever their tabs show: the store and
//! `layout.json`, restoring each worktree's layout once its chat list has loaded, and probing
//! the paths a restored layout names.
//!
//! A worktree gets its layout once its chat list has loaded: the saved one is reconciled, or a
//! first one is migrated. Until then it has none, and the sidebar lists its chats as it always
//! did.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;

use super::OxiApp;
use super::layout::persist::{LayoutFile, LayoutJson};
use super::layout::{ChatList, Layout, LayoutStore, Place, Presence, TabId, paths_to_probe};
use crate::model::ChatId;

/// A tab: its worktree's root and its id there.
pub(crate) type TabAt = (PathBuf, TabId);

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
    /// The tab being renamed in the strip, and its draft title.
    pub(crate) renaming: Option<(Renaming, String)>,
    /// The tab each group's strip last scrolled into view, and its worktree.
    pub(crate) strip_shown: HashMap<super::layout::GroupId, TabAt>,
    /// The groups' state beside the layout (`groups.rs`).
    pub(crate) groups: super::groups::GroupsView,
    /// Closed chats waiting for their archive time (`chat_close.rs`).
    pub(crate) closing: super::chat_close::Closing,
    /// Restored layouts whose paths are being probed off the UI thread.
    probes: Vec<LayoutProbe>,
}

/// What a rename in the strip names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Renaming {
    /// A chat, by its tab.
    Chat(ChatId),
    /// A terminal tab.
    Terminal(TabAt),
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

/// Unix seconds.
pub(super) fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl OxiApp {
    /// The root a workspace's layout is kept under.
    pub(crate) fn layout_root(&self, wi: usize) -> PathBuf {
        PathBuf::from(&self.conv.workspaces[wi].root_path)
    }

    /// The workspace whose layout is kept under `root`.
    pub(crate) fn workspace_at(&self, root: &Path) -> Option<usize> {
        (0..self.conv.workspaces.len()).find(|&wi| self.layout_root(wi) == root)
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

    /// Once worktree `wi`'s chat list has loaded: reconciles its saved layout, or migrates it
    /// if it has none. Returns how many chats migration archived. The saved layout's
    /// paths are probed off the UI thread meanwhile: until the answer arrives, every path is
    /// unknown, so its tabs stay.
    pub(crate) fn layout_chats_loaded(&mut self, wi: usize) -> Option<usize> {
        let root = self.layout_root(wi);
        self.settle_removed_worktree_chats(wi);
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
        self.settle_removed_worktree_chats(wi);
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
        // The hidden scratch workspace has no layout, also when its folder was the project removed.
        let skip = usize::from(self.conv.no_workspace);
        let roots: Vec<PathBuf> = (skip..self.conv.workspaces.len())
            .map(|wi| self.layout_root(wi))
            .collect();
        self.layouts.store.retain_workspaces(&roots);
        self.layouts.loaded.retain(|root| roots.contains(root));
        self.terminal_tabs.retain_roots(&roots);
        self.browser_tabs.retain_roots(&roots);
        self.layouts.changed();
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
        let Some(wi) = self.workspace_at(root) else {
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
