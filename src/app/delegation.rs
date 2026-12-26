//! The app's side of delegation between agents (see [`crate::delegation`]): requests from a
//! chat's agent become chats of their own on the requested provider/model, in the parent's
//! workspace or a new work tree; their state is kept in the parent's mailbox, and their report
//! goes back to the parent chat when they end.
//!
//! Orchestrator workers (see [`crate::orchestrator`]) are delegated tasks too, started in
//! batches by a lead chat: oxi places them (workspace or own work tree), keeps them off the
//! sidebar while they belong to their lead, takes follow-ups to them and removes their work
//! trees once merged or dropped.

mod lifecycle;
pub(crate) mod team;
#[cfg(test)]
mod tests;
mod ui;
mod workers;

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui;

use super::{OxiApp, SessionKey};
use crate::delegation::Status;

pub(crate) use team::orchestrator_team;

/// A finished task's report goes to the parent this long after it ended, unless the parent's
/// agent read it with `task_status` meanwhile.
const DELIVERY_DELAY: Duration = Duration::from_secs(2);
/// How often the mailboxes are checked for requests while nothing else wakes the app.
const WATCH_EVERY: Duration = Duration::from_millis(300);

/// Set by the watcher when a mailbox has requests; the next frame reads them.
static REQUESTS_WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where a task runs, once worked out off the UI thread.
struct Prepared {
    worktree: Option<PathBuf>,
    /// Orchestrator workers: the snapshot their changes are counted from.
    base: Option<String>,
}

/// One delegated task.
pub(crate) struct DelegatedTask {
    /// The parent chat's mailbox.
    dir: PathBuf,
    /// The parent chat's agent session key (its file, or a `mem:` key before it has one).
    parent: String,
    pub status: Status,
    prompt: String,
    plan_mode: bool,
    /// Its work tree (and, for a worker, its starting snapshot) being made.
    prep_rx: Option<Receiver<Result<Prepared, String>>>,
    ended_at: Option<Instant>,
    delivered: bool,
    /// Remove its work tree once it stopped running.
    discard_pending: bool,
    /// A running handoff owns the worker until its filesystem result returns.
    cleanup: Option<Cleanup>,
    checkout_lease: Option<std::fs::File>,
    /// The lead chat was deleted: keep driving any in-flight worktree cleanup, then drop without
    /// rewriting persisted worker records.
    parent_deleted: bool,
}

struct Cleanup {
    rx: Receiver<Result<String, String>>,
    reply: Option<u64>,
}

impl DelegatedTask {
    fn save(&self) {
        crate::delegation::write_status(&self.dir, &self.status);
        if self.is_worker() && !self.parent.starts_with("mem:") && !self.parent_deleted {
            let path = crate::delegation::status_path(
                &crate::delegation::worker_records(&self.parent),
                &self.status.task,
            );
            if let Err(e) = crate::delegation::write_json(
                &path,
                &crate::delegation::WorkerRecord {
                    status: self.status.clone(),
                    delivered: self.delivered,
                },
            ) {
                log::warn!("saving worker {}: {e}", self.status.task);
            }
        }
    }

    fn is_worker(&self) -> bool {
        self.status.worker.is_some()
    }

    /// A worker still part of its lead's work: running, or its work tree not merged/removed.
    fn worker_in_use(&self) -> bool {
        self.status
            .worker
            .as_ref()
            .is_some_and(|w| !self.status.state.ended() || (!w.released && w.cwd != w.root))
    }

    /// Whether its row's Dismiss button does something: it ended, its report went out (or was
    /// not needed), and nothing of it is still owned by a running step.
    fn dismissable(&self) -> bool {
        self.status.state.ended()
            && self.delivered
            && !self.worker_in_use()
            && self.prep_rx.is_none()
            && self.cleanup.is_none()
            && !self.discard_pending
    }
}

/// Wake the UI when a mailbox of this process has a request, so a task starts while the app is
/// idle (the agent's tool waits a few seconds for it).
pub(crate) fn watch(ctx: &egui::Context) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| start_watching(ctx.clone()));
}

fn start_watching(ctx: egui::Context) {
    crate::delegation::set_available();
    crate::delegation::prune_stale();
    let own = format!("{}-", std::process::id());
    let _ = std::thread::Builder::new()
        .name("oxi-delegation".into())
        .spawn(move || {
            loop {
                std::thread::sleep(WATCH_EVERY);
                let waiting = std::fs::read_dir(crate::delegation::root())
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with(&own))
                    .any(|e| {
                        std::fs::read_dir(e.path().join("requests"))
                            .is_ok_and(|mut entries| entries.next().is_some())
                    });
                if waiting {
                    REQUESTS_WAITING.store(true, std::sync::atomic::Ordering::SeqCst);
                    ctx.request_repaint();
                }
            }
        });
}

impl OxiApp {
    /// The chat whose agent writes to mailbox `dir`.
    fn delegation_parent(&self, dir: &Path) -> Option<(SessionKey, String)> {
        self.conv.workspaces.iter().enumerate().find_map(|(wi, w)| {
            (0..w.sessions.len()).find_map(|si| {
                let key = self.session_key(wi, si);
                let acp_key = self.acp_session_key(key);
                (crate::delegation::dir_for(&acp_key) == dir).then_some((key, acp_key))
            })
        })
    }

    /// The chat with session file `file`.
    pub(in crate::app) fn chat_by_file(&self, file: &str) -> Option<SessionKey> {
        self.conv.workspaces.iter().enumerate().find_map(|(wi, w)| {
            w.sessions
                .iter()
                .position(|s| s.session_file.as_deref() == Some(file))
                .map(|si| self.session_key(wi, si))
        })
    }

    /// A worker's chat or work tree workspace, kept off the sidebar while it is listed above
    /// its lead's composer (until dismissed there, or the app restarts).
    pub(crate) fn hidden_worker_chat(&self, file: Option<&str>) -> bool {
        let Some(file) = file else {
            return false;
        };
        self.conv
            .delegations
            .iter()
            .any(|t| t.is_worker() && t.status.chat.as_deref() == Some(file))
            || self
                .remote
                .delegations
                .iter()
                .any(|t| t.is_worker() && t.chat_location().as_deref() == Some(file))
    }

    /// The lead chat (its agent session key) of the worker whose chat is `file`.
    pub(crate) fn worker_lead(&self, file: &str) -> Option<String> {
        self.conv
            .delegations
            .iter()
            .find(|t| t.is_worker() && t.status.chat.as_deref() == Some(file))
            .map(|t| t.parent.clone())
    }

    /// The chats of `lead`'s delegated tasks and workers that still run: closing the lead
    /// stops them, since they live and die with their lead.
    pub(crate) fn running_owned_chats(&self, lead: SessionKey) -> Vec<String> {
        let parent = self.acp_session_key(lead);
        self.conv
            .delegations
            .iter()
            .filter(|t| t.parent == parent)
            .filter_map(|t| {
                let chat = t.status.chat.as_deref()?;
                let running = !t.status.state.ended()
                    || self
                        .chat_by_file(chat)
                        .is_some_and(|k| self.chat_is_busy(k));
                running.then(|| chat.to_string())
            })
            .collect()
    }

    /// Stops the delegated task or worker whose chat is `file`, as closing its lead asks.
    /// `false` when no task has that chat.
    pub(crate) fn stop_owned_chat(&mut self, file: &str) -> bool {
        let Some(index) = self
            .conv
            .delegations
            .iter()
            .position(|t| t.status.chat.as_deref() == Some(file))
        else {
            return false;
        };
        self.cancel_delegation(index);
        // An ended task whose chat still answers (a follow-up) is stopped by hand.
        if let Some(key) = self.chat_by_file(file)
            && self.chat_is_busy(key)
        {
            self.stop_agent_run(key);
        }
        true
    }

    pub(crate) fn hidden_worker_workspace(&self, root: &str) -> bool {
        self.conv
            .delegations
            .iter()
            .any(|t| t.is_worker() && t.status.worktree.as_deref() == Some(root))
            || self
                .remote
                .delegations
                .iter()
                .any(|t| t.is_worker() && t.worktree_location().as_deref() == Some(root))
    }

    fn task_index(&self, dir: &Path, task: &str) -> Option<usize> {
        self.conv
            .delegations
            .iter()
            .position(|t| t.status.task == task && t.dir == dir)
    }

    /// Short name of the agent of chat `key`, for a delegated task's preamble.
    fn parent_label(&self, key: SessionKey) -> String {
        self.session_by_key(key)
            .config
            .as_ref()
            .map(|c| {
                if c.provider == crate::settings::LlmProviderKind::Orchestrator {
                    crate::app::composer::composer_provider_label(
                        self.conv.settings.orchestrator.lead_provider,
                    )
                } else {
                    crate::app::composer::composer_provider_label(c.provider)
                }
            })
            .unwrap_or("an agent")
            .to_string()
    }

    fn active_worker(&self, t: &DelegatedTask) -> bool {
        t.is_worker()
            && (!t.status.state.ended()
                || t.status
                    .chat
                    .as_deref()
                    .and_then(|f| self.chat_by_file(f))
                    .is_some_and(|k| self.chat_is_busy(k)))
    }

    fn running_workers(&self, dir: &Path, except: Option<usize>) -> usize {
        self.conv
            .delegations
            .iter()
            .enumerate()
            .filter(|(i, t)| Some(*i) != except && t.dir == dir && self.active_worker(t))
            .count()
    }
}

#[cfg(test)]
impl OxiApp {
    /// A worker listed under the chat `parent` (gallery stills), without running anything.
    pub(crate) fn push_demo_worker(&mut self, parent: SessionKey, status: Status) {
        let parent = self.acp_session_key(parent);
        let dir = crate::delegation::dir_for(&parent);
        self.conv.delegations.push(DelegatedTask {
            dir,
            parent,
            status,
            prompt: String::new(),
            plan_mode: false,
            prep_rx: None,
            ended_at: None,
            delivered: true,
            discard_pending: false,
            cleanup: None,
            checkout_lease: None,
            parent_deleted: false,
        });
    }
}
