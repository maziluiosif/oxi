//! Running a remote oxi server from the app: its version and update, restarting it, its login
//! service, and signing its coding agents in.
//!
//! A server new enough to say so in `server.info` (`protocol::ADMIN_FEATURE`) updates and
//! restarts itself over the connection (`server.update`, `server.restart`). An older one, or one
//! too old to connect at all, gets the same jobs over plain SSH (`oxi update`, then
//! `oxi server restart`), as does installing or removing the login service, which replaces the
//! daemon the connection talks to. Either way the connection drops and comes back on the new
//! build; settings, status and the agents' sign-in are read again then.
//!
//! Signing a coding agent in on the server (or installing it) runs its CLI in an `ssh -t`
//! terminal inside the app, with the sign-in links it prints shown as links here.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use serde_json::{Value, json};

use super::OxiApp;
use crate::remote::admin::{self, RemoteOs, ServerJob};
use crate::remote::client::{ConnState, Pending};
use crate::remote::protocol;
use crate::settings::LlmProviderKind;
use crate::terminal::{TerminalProcess, TerminalSession};

/// After asking for a restart, how long a connection that never dropped counts as the restart
/// having happened without a reconnect (a server that ignored it).
const RESTART_GRACE: Duration = Duration::from_secs(20);

/// What the app knows and does about one server's oxi.
#[derive(Default)]
pub(crate) struct HostAdmin {
    /// `server.service_status`.
    pub status: Option<Value>,
    /// `server.check_update`, or why it failed.
    pub latest: Option<Result<Value, String>>,
    pub checking: bool,
    /// Status and update check were asked for on this connection.
    asked_on_connect: bool,
    /// What runs now ("Updating…").
    pub busy: Option<String>,
    pub message: Option<Result<String, String>>,
    /// Waiting for the server to come back after a restart (since when).
    restarting: Option<Instant>,
    /// The version an update installed, to tell the user once the server is back on it.
    expected_version: Option<String>,
    /// The connection came back; handled in the next drain (it has the context for a toast).
    reconnected: bool,
    /// A restart or update the server refused while chats run; offered again with force.
    pub needs_force: Option<AdminAction>,
    /// Outcome of the last coding-agent sign-in or install on this server.
    pub cli_message: Option<Result<String, String>>,
}

impl HostAdmin {
    pub(crate) fn restarting(&self) -> bool {
        self.restarting.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdminAction {
    Update,
    Restart,
}

enum AdminAsk {
    Status,
    CheckUpdate,
    Update,
    Restart,
}

struct JobDone {
    host: String,
    job: ServerJob,
    result: Result<String, String>,
}

/// An interactive job on a server (a coding agent's sign-in or install), in a terminal.
pub(crate) struct RemoteTerminalJob {
    pub host: String,
    /// The agent signed in or installed; its CLI status is read again when the job ends.
    pub kind: Option<LlmProviderKind>,
    pub title: String,
    pub hint: String,
    terminal: TerminalSession,
    process: TerminalProcess,
    focus: bool,
    links: Vec<String>,
    seen_generation: u64,
    pub code: String,
    reprobed: bool,
}

pub(crate) struct RemoteAdminState {
    pub hosts: HashMap<String, HostAdmin>,
    asked: Vec<(String, AdminAsk, Pending)>,
    jobs_tx: Sender<JobDone>,
    jobs_rx: Receiver<JobDone>,
    pub terminal_job: Option<RemoteTerminalJob>,
}

impl Default for RemoteAdminState {
    fn default() -> Self {
        let (jobs_tx, jobs_rx) = std::sync::mpsc::channel();
        Self {
            hosts: HashMap::new(),
            asked: Vec::new(),
            jobs_tx,
            jobs_rx,
            terminal_job: None,
        }
    }
}

impl RemoteAdminState {
    /// Hosts whose connection must stay open: something was asked of them or they restart.
    pub(crate) fn hosts_in_use(&self) -> impl Iterator<Item = &str> {
        self.asked
            .iter()
            .map(|(host, _, _)| host.as_str())
            .chain(
                self.hosts
                    .iter()
                    .filter(|(_, a)| a.restarting.is_some() || a.busy.is_some())
                    .map(|(h, _)| h.as_str()),
            )
            .chain(self.terminal_job.as_ref().map(|j| j.host.as_str()))
    }
}

/// Whether the oxi behind `info` (`server.info`) updates and restarts over the connection.
pub(crate) fn admin_supported(info: &Value) -> bool {
    has_feature(info, protocol::ADMIN_FEATURE)
}

pub(crate) fn has_feature(info: &Value, feature: &str) -> bool {
    info["features"]
        .as_array()
        .is_some_and(|list| list.iter().any(|f| f == feature))
}

/// A `settings.set_secret` error in words the user can act on. A server older than
/// [`protocol::OAUTH_SECRETS_FEATURE`] reads a sign-in as a provider key without a provider.
pub(crate) fn secret_error_text(error: &str) -> String {
    if error.contains("missing parameter: provider") {
        protocol::OAUTH_SECRETS_OUTDATED.to_string()
    } else {
        error.to_string()
    }
}

/// Whether a request failed because the server went away: what a restart looks like from here.
fn is_connection_drop(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains(" lost")
        || lower.contains("closed the connection")
        || lower.contains("not connected")
}

/// Whether a connection failure means the server's oxi predates the app's protocol.
pub(crate) fn is_too_old(error: &str) -> bool {
    error.contains("too old for the app")
}

/// What an answer to `server.update` / `server.restart` means for the UI.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// The server exits now and comes back; `Some(version)` after an update.
    Restarting(Option<String>),
    /// Nothing to install.
    Done(String),
    /// Chats run there: asked again only with `force`.
    Refused(String),
    Failed(String),
}

fn outcome(action: AdminAction, result: Result<Value, String>) -> Outcome {
    match result {
        Ok(v) => match action {
            AdminAction::Restart => Outcome::Restarting(None),
            AdminAction::Update if v["updated"].as_bool() == Some(true) => {
                Outcome::Restarting(v["to"].as_str().map(str::to_string))
            }
            AdminAction::Update => Outcome::Done(
                v["message"]
                    .as_str()
                    .unwrap_or("Already on the latest release")
                    .to_string(),
            ),
        },
        Err(e) if is_connection_drop(&e) => Outcome::Restarting(None),
        Err(e) if e.contains("running here") => Outcome::Refused(e),
        Err(e) => Outcome::Failed(e),
    }
}

/// The newest release as the server reported it, else as this app's own update check found it.
fn latest_version(admin: Option<&HostAdmin>, local: Option<&str>) -> Option<String> {
    admin
        .and_then(|a| a.latest.as_ref())
        .and_then(|r| r.as_ref().ok())
        .and_then(|v| v["latest"].as_str())
        .or(local)
        .map(str::to_string)
}

impl OxiApp {
    fn admin_entry(&mut self, host: &str) -> &mut HostAdmin {
        self.remote.admin.hosts.entry(host.to_string()).or_default()
    }

    /// The server's platform, from its `server.info` (Linux when it never said: a POSIX shell
    /// is the best guess for SSH).
    pub(crate) fn remote_os(&self, host: &str) -> RemoteOs {
        let info = self.remote_server_info(host);
        let status_os = self
            .remote
            .admin
            .hosts
            .get(host)
            .and_then(|a| a.status.as_ref())
            .and_then(|s| s["os"].as_str().map(str::to_string));
        RemoteOs::from_info(
            info.as_ref()
                .and_then(|i| i["os"].as_str())
                .or(status_os.as_deref()),
        )
    }

    /// Whether `host` keeps sign-ins made in this app's browser (`settings.set_secret` with
    /// `codex_oauth` / `mcp_oauth`). Unknown (not connected yet) counts as no.
    pub(crate) fn remote_takes_sign_ins(&self, host: &str) -> bool {
        self.remote_server_info(host)
            .is_some_and(|info| has_feature(&info, protocol::OAUTH_SECRETS_FEATURE))
    }

    pub(crate) fn remote_admin_supported(&self, host: &str) -> bool {
        self.remote_server_info(host)
            .is_some_and(|info| admin_supported(&info))
    }

    /// The newest oxi release, for comparing a server's version against.
    pub(crate) fn remote_latest_version(&self, host: &str) -> Option<String> {
        let local = self
            .conv
            .update
            .result
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(|r| r.version.as_str());
        latest_version(self.remote.admin.hosts.get(host), local)
    }

    fn admin_request(&mut self, host: &str, ask: AdminAsk, method: &str, params: Value) -> bool {
        let Some(client) = self.remote.connected(host) else {
            return false;
        };
        let pending = client.request(method, params);
        self.remote
            .admin
            .asked
            .push((host.to_string(), ask, pending));
        true
    }

    /// Read the server's status and look for a newer release (once per connection unless
    /// `force`).
    pub(crate) fn remote_admin_refresh(&mut self, host: &str, force: bool) {
        if !self.remote_admin_supported(host) || self.remote.connected(host).is_none() {
            return;
        }
        let entry = self.admin_entry(host);
        if entry.asked_on_connect && !force {
            return;
        }
        entry.asked_on_connect = true;
        let checking = entry.checking;
        self.admin_request(host, AdminAsk::Status, "server.service_status", json!({}));
        if !checking
            && self.admin_request(
                host,
                AdminAsk::CheckUpdate,
                "server.check_update",
                json!({}),
            )
        {
            self.admin_entry(host).checking = true;
        }
    }

    /// Install the newest oxi release on `host` and restart its server onto it.
    pub(crate) fn remote_update_server(&mut self, host: &str, force: bool) {
        if self.remote_admin_supported(host) && self.remote.connected(host).is_some() {
            self.admin_request(
                host,
                AdminAsk::Update,
                "server.update",
                json!({"restart": true, "force": force}),
            );
            let entry = self.admin_entry(host);
            entry.busy = Some("Installing the latest oxi\u{2026}".into());
            entry.message = None;
            entry.needs_force = None;
        } else {
            self.remote_server_job(host, ServerJob::UpdateAndRestart);
        }
    }

    /// Restart the oxi server on `host` (on the same build).
    pub(crate) fn remote_restart_server(&mut self, host: &str, force: bool) {
        if self.remote_admin_supported(host) && self.remote.connected(host).is_some() {
            self.admin_request(
                host,
                AdminAsk::Restart,
                "server.restart",
                json!({"force": force}),
            );
            let entry = self.admin_entry(host);
            entry.busy = Some("Restarting\u{2026}".into());
            entry.message = None;
            entry.needs_force = None;
        } else {
            self.remote_server_job(host, ServerJob::Restart);
        }
    }

    /// Run `job` on `host` over plain SSH (no oxi protocol needed), on a worker thread.
    pub(crate) fn remote_server_job(&mut self, host: &str, job: ServerJob) {
        if self
            .remote
            .admin
            .hosts
            .get(host)
            .is_some_and(|a| a.busy.is_some())
        {
            return;
        }
        let script = admin::server_job_script(job, self.remote_os(host));
        let tx = self.remote.admin.jobs_tx.clone();
        let host_owned = host.to_string();
        let spawned = std::thread::Builder::new()
            .name("oxi-remote-admin".into())
            .spawn(move || {
                let result = admin::run_ssh_job(&host_owned, &script);
                let _ = tx.send(JobDone {
                    host: host_owned,
                    job,
                    result,
                });
            });
        let entry = self.admin_entry(host);
        entry.message = None;
        entry.needs_force = None;
        match spawned {
            Ok(_) => entry.busy = Some(format!("{}\u{2026}", job.label())),
            Err(e) => entry.message = Some(Err(format!("Could not start ssh: {e}"))),
        }
    }

    /// Connection changes for the admin state (called from `on_remote_state`).
    pub(super) fn on_remote_admin_state(&mut self, host: &str, state: &ConnState) {
        let Some(entry) = self.remote.admin.hosts.get_mut(host) else {
            return;
        };
        match state {
            ConnState::Connected => {
                entry.asked_on_connect = false;
                entry.status = None;
                if entry.restarting.is_some() {
                    entry.reconnected = true;
                }
            }
            ConnState::Failed(_) if entry.restarting.is_some() => {
                // The old server is gone; connect to the new one right away.
                self.retry_remote_host(host);
            }
            _ => {}
        }
    }

    fn begin_restart(&mut self, host: &str, expected_version: Option<String>) {
        let name = self.conv.servers.display_name(host);
        let entry = self.admin_entry(host);
        entry.busy = Some(format!("Waiting for {name} to come back\u{2026}"));
        entry.restarting = Some(Instant::now());
        entry.expected_version = expected_version;
    }

    /// The server is back after a restart: read everything again and say what runs now.
    fn finish_restart(&mut self, ctx: &egui::Context, host: &str) {
        let version = self
            .remote_server_info(host)
            .and_then(|i| i["version"].as_str().map(str::to_string));
        let name = self.conv.servers.display_name(host);
        let entry = self.admin_entry(host);
        let expected = entry.expected_version.take();
        entry.restarting = None;
        entry.reconnected = false;
        entry.busy = None;
        entry.latest = None;
        let text = match (&version, &expected) {
            (Some(v), Some(want)) if v != want => Err(format!(
                "{name} restarted but still runs oxi {v}, not {want}. Its service may start \
                 another copy of oxi; run `oxi server install` there."
            )),
            (Some(v), _) => Ok(format!("{name} is back on oxi {v}.")),
            (None, _) => Ok(format!("{name} is back.")),
        };
        crate::ui::chrome::show_toast(
            ctx,
            match &text {
                Ok(t) | Err(t) => t.clone(),
            },
        );
        entry.message = Some(text);
        self.remote_fetch_settings(host);
        self.remote_admin_refresh(host, true);
        if let Some(cache) = self.remote.settings.get_mut(host) {
            cache.cli_checked_at = None;
            cache.cli_unsupported = false;
        }
        self.remote_probe_cli_agents(host);
    }

    /// Handle admin answers, SSH jobs and the terminal job. Runs every frame from
    /// `drain_remote`.
    pub(super) fn drain_remote_admin(&mut self, ctx: &egui::Context) {
        let asked = std::mem::take(&mut self.remote.admin.asked);
        for (host, ask, pending) in asked {
            match pending.try_recv() {
                Ok(result) => {
                    self.on_admin_answer(&host, ask, result);
                    ctx.request_repaint();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.remote.admin.asked.push((host, ask, pending));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // The connection went away without answering: a restart under way.
                    self.on_admin_answer(&host, ask, Err("connection lost".into()));
                }
            }
        }
        while let Ok(done) = self.remote.admin.jobs_rx.try_recv() {
            self.on_job_done(done);
            ctx.request_repaint();
        }
        let hosts: Vec<String> = self.remote.admin.hosts.keys().cloned().collect();
        for host in hosts {
            let (reconnected, stuck) = {
                let entry = &self.remote.admin.hosts[&host];
                let connected = self.remote.connected(&host).is_some();
                (
                    entry.reconnected,
                    // Asked to restart, but the connection never dropped.
                    connected
                        && entry
                            .restarting
                            .is_some_and(|since| since.elapsed() > RESTART_GRACE),
                )
            };
            if reconnected || stuck {
                self.finish_restart(ctx, &host);
            } else if self.remote.admin.hosts[&host].restarting.is_some() {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        self.poll_terminal_job(ctx);
    }

    fn on_admin_answer(&mut self, host: &str, ask: AdminAsk, result: Result<Value, String>) {
        match ask {
            AdminAsk::Status => {
                if let Ok(status) = result {
                    self.admin_entry(host).status = Some(status);
                }
            }
            AdminAsk::CheckUpdate => {
                let entry = self.admin_entry(host);
                entry.checking = false;
                if !result.as_ref().is_err_and(|e| is_connection_drop(e)) {
                    entry.latest = Some(result);
                }
            }
            AdminAsk::Update | AdminAsk::Restart => {
                let action = if matches!(ask, AdminAsk::Update) {
                    AdminAction::Update
                } else {
                    AdminAction::Restart
                };
                match outcome(action, result) {
                    Outcome::Restarting(version) => self.begin_restart(host, version),
                    Outcome::Done(text) => {
                        let entry = self.admin_entry(host);
                        entry.busy = None;
                        entry.message = Some(Ok(text));
                    }
                    Outcome::Refused(text) => {
                        let entry = self.admin_entry(host);
                        entry.busy = None;
                        entry.needs_force = Some(action);
                        entry.message = Some(Err(text));
                    }
                    Outcome::Failed(text) => {
                        let entry = self.admin_entry(host);
                        entry.busy = None;
                        entry.message = Some(Err(text));
                    }
                }
            }
        }
    }

    fn on_job_done(&mut self, done: JobDone) {
        let JobDone { host, job, result } = done;
        match result {
            Ok(output) => {
                // Every job here replaces or restarts the daemon: the connection comes back.
                self.begin_restart(&host, None);
                let entry = self.admin_entry(&host);
                let last = output.lines().rev().find(|l| !l.trim().is_empty());
                entry.message = last.map(|l| Ok(l.trim().to_string()));
                self.retry_remote_host(&host);
            }
            Err(e) => {
                let entry = self.admin_entry(&host);
                entry.busy = None;
                entry.message = Some(Err(format!("{} failed: {e}", job.label())));
            }
        }
    }

    // ── Interactive jobs: coding-agent sign-in and install ───────────────────────────────

    /// Sign coding agent `kind` in on `host` in a terminal here.
    pub(crate) fn remote_cli_sign_in(
        &mut self,
        ctx: &egui::Context,
        host: &str,
        kind: LlmProviderKind,
    ) {
        let os = self.remote_os(host);
        let binary = self
            .remote
            .settings
            .get(host)
            .and_then(|c| c.cli_probes.get(&kind))
            .and_then(|p| p.binary_path.as_ref())
            .map(|p| p.to_string_lossy().to_string());
        let Some(command) = admin::cli_login_command(kind, binary.as_deref(), os) else {
            return;
        };
        let name = super::settings_ui::provider_cli::provider_display_name(kind);
        let title = format!(
            "Sign in to {name} on {}",
            self.conv.servers.display_name(host)
        );
        self.open_remote_terminal_job(
            ctx,
            host,
            Some(kind),
            title,
            admin::cli_login_hint(kind).to_string(),
            &command,
        );
    }

    /// Install coding agent `kind`'s CLI on `host` in a terminal here.
    pub(crate) fn remote_cli_install(
        &mut self,
        ctx: &egui::Context,
        host: &str,
        kind: LlmProviderKind,
    ) {
        let os = self.remote_os(host);
        let name = super::settings_ui::provider_cli::provider_display_name(kind);
        let Some(command) = admin::cli_install_command(kind, os) else {
            self.admin_entry(host).cli_message = Some(Err(format!(
                "oxi doesn't know how to install {name} on {}; install it there by hand.",
                os.label()
            )));
            return;
        };
        let title = format!("Install {name} on {}", self.conv.servers.display_name(host));
        self.open_remote_terminal_job(
            ctx,
            host,
            Some(kind),
            title,
            format!("Runs `{command}` on the server."),
            &command,
        );
    }

    fn open_remote_terminal_job(
        &mut self,
        ctx: &egui::Context,
        host: &str,
        kind: Option<LlmProviderKind>,
        title: String,
        hint: String,
        command: &str,
    ) {
        if let Some(job) = self.remote.admin.terminal_job.take() {
            let _ = job.process.kill();
        }
        let args = admin::interactive_ssh_args(host, command, self.remote_os(host));
        match TerminalSession::spawn_ssh(ctx, &args) {
            Ok((terminal, process)) => {
                self.admin_entry(host).cli_message = None;
                self.remote.admin.terminal_job = Some(RemoteTerminalJob {
                    host: host.to_string(),
                    kind,
                    title,
                    hint,
                    terminal,
                    process,
                    focus: true,
                    links: Vec::new(),
                    seen_generation: u64::MAX,
                    code: String::new(),
                    reprobed: false,
                });
            }
            Err(e) => {
                self.admin_entry(host).cli_message = Some(Err(format!("Could not start ssh: {e}")));
            }
        }
    }

    fn poll_terminal_job(&mut self, ctx: &egui::Context) {
        let Some(job) = self.remote.admin.terminal_job.as_mut() else {
            return;
        };
        let generation = job.terminal.output_generation();
        if generation != job.seen_generation {
            job.seen_generation = generation;
            let output = job.process.output();
            job.links = admin::extract_links(output["output"].as_str().unwrap_or_default());
        }
        if job.process.exit_status().is_some() && !job.reprobed {
            job.reprobed = true;
            let host = job.host.clone();
            if job.kind.is_some() {
                if let Some(cache) = self.remote.settings.get_mut(&host) {
                    cache.cli_checked_at = None;
                }
                self.remote_probe_cli_agents(&host);
            }
            ctx.request_repaint();
        }
    }

    /// The terminal job's window, drawn over everything while it is open.
    pub(crate) fn render_remote_terminal_job(&mut self, ctx: &egui::Context) {
        use crate::theme::*;
        use crate::ui::chrome::{ghost_button, mini_button, modal_backdrop, primary_button};
        if self.remote.admin.terminal_job.is_none() {
            return;
        }
        // Clicking beside the window must not end a sign-in halfway.
        let _ = modal_backdrop(ctx, "remote_terminal_job_backdrop");
        let mut close = false;
        let mut cancel = false;
        let mut open_link: Option<String> = None;
        let job = self
            .remote
            .admin
            .terminal_job
            .as_mut()
            .expect("checked above");
        let finished = job.process.exit_status();
        egui::Area::new(egui::Id::new("remote_terminal_job"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_frame(ui).show(ui, |ui| {
                    let width = (ctx.content_rect().width() - 80.0).clamp(420.0, 760.0);
                    ui.set_width(width);
                    crate::ui::chrome::modal_title(ui, &job.title);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(&job.hint)
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                    );
                    if !job.links.is_empty() {
                        ui.add_space(6.0);
                        for link in &job.links {
                            ui.horizontal(|ui| {
                                if mini_button(ui, "Copy").clicked() {
                                    ui.ctx().copy_text(link.clone());
                                    crate::ui::chrome::show_toast(ui.ctx(), "Link copied");
                                }
                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(link)
                                                .size(FS_SMALL)
                                                .color(c_accent())
                                                .underline(),
                                        )
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text("Open in your browser")
                                    .clicked()
                                {
                                    open_link = Some(link.clone());
                                }
                            });
                        }
                    }
                    ui.add_space(8.0);
                    let height = (ctx.content_rect().height() - 300.0).clamp(160.0, 340.0);
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), height),
                        egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(rect, RADIUS_CARD, c_bg_main());
                    let inner = rect.shrink(6.0);
                    let mut focus = std::mem::take(&mut job.focus);
                    job.terminal.ui_with_find(ui, inner, &mut focus, None);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let field = crate::ui::chrome::settings_text_field_width(
                            ui,
                            &mut job.code,
                            "Paste a code here, or into the terminal",
                            260.0,
                        );
                        let enter =
                            field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (enter || ghost_button(ui, "Send code", false).clicked())
                            && !job.code.trim().is_empty()
                            && finished.is_none()
                        {
                            let code = std::mem::take(&mut job.code);
                            job.terminal.type_text(code.trim());
                            job.terminal.type_text("\r");
                            job.focus = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if finished.is_some() {
                                if primary_button(ui, "Done").on_hover_text("Esc").clicked() {
                                    close = true;
                                }
                                ui.label(
                                    RichText::new("Finished")
                                        .size(FS_SMALL)
                                        .color(c_text_muted()),
                                );
                            } else {
                                if ghost_button(ui, "Cancel", false).clicked() {
                                    cancel = true;
                                }
                                crate::theme::spinner(ui, 13.0, c_text_muted());
                            }
                        });
                    });
                });
            });
        if finished.is_some()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            close = true;
        }
        if let Some(url) = open_link {
            let _ = webbrowser::open(&url);
        }
        if (cancel || close)
            && let Some(job) = self.remote.admin.terminal_job.take()
        {
            let _ = job.process.kill();
            if let Some(kind) = job.kind {
                if let Some(cache) = self.remote.settings.get_mut(&job.host) {
                    cache.cli_checked_at = None;
                }
                self.remote_probe_cli_agents(&job.host);
                let name = super::settings_ui::provider_cli::provider_display_name(kind);
                if cancel {
                    self.admin_entry(&job.host).cli_message =
                        Some(Err(format!("{name}: cancelled.")));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_rpcs_need_the_feature_in_server_info() {
        assert!(admin_supported(
            &json!({"features": [protocol::FEATURE, protocol::ADMIN_FEATURE]})
        ));
        assert!(!admin_supported(&json!({"features": [protocol::FEATURE]})));
        assert!(!admin_supported(&Value::Null));
    }

    #[test]
    fn old_servers_get_an_update_hint_for_sign_ins() {
        assert!(has_feature(
            &json!({"features": [protocol::FEATURE, protocol::OAUTH_SECRETS_FEATURE]}),
            protocol::OAUTH_SECRETS_FEATURE
        ));
        assert!(!has_feature(
            &json!({"features": [protocol::FEATURE]}),
            protocol::OAUTH_SECRETS_FEATURE
        ));
        assert_eq!(
            secret_error_text("missing parameter: provider"),
            protocol::OAUTH_SECRETS_OUTDATED
        );
        assert_eq!(
            secret_error_text("unknown MCP server: x"),
            "unknown MCP server: x"
        );
    }

    #[test]
    fn update_and_restart_answers_become_ui_outcomes() {
        assert_eq!(
            outcome(
                AdminAction::Update,
                Ok(json!({"updated": true, "from": "1.54.0", "to": "1.55.0"}))
            ),
            Outcome::Restarting(Some("1.55.0".into()))
        );
        assert_eq!(
            outcome(
                AdminAction::Update,
                Ok(json!({"updated": false, "message": "oxi 1.55.0 is the latest release"}))
            ),
            Outcome::Done("oxi 1.55.0 is the latest release".into())
        );
        assert_eq!(
            outcome(AdminAction::Restart, Ok(json!({"restarting": true}))),
            Outcome::Restarting(None)
        );
        // The server exited before its answer got here.
        assert_eq!(
            outcome(
                AdminAction::Restart,
                Err("Connection to mini lost: the server closed the connection".into())
            ),
            Outcome::Restarting(None)
        );
        assert!(matches!(
            outcome(
                AdminAction::Update,
                Err("a chat is running here; wait for it to finish or restart anyway".into())
            ),
            Outcome::Refused(_)
        ));
        assert!(matches!(
            outcome(AdminAction::Update, Err("checksum mismatch".into())),
            Outcome::Failed(_)
        ));
    }

    #[test]
    fn latest_version_prefers_the_servers_own_check() {
        let mut admin = HostAdmin {
            latest: Some(Ok(json!({"latest": "1.55.0"}))),
            ..HostAdmin::default()
        };
        assert_eq!(
            latest_version(Some(&admin), Some("1.54.0")).as_deref(),
            Some("1.55.0")
        );
        admin.latest = Some(Err("offline".into()));
        assert_eq!(
            latest_version(Some(&admin), Some("1.54.0")).as_deref(),
            Some("1.54.0")
        );
        assert_eq!(latest_version(None, None), None);
    }

    #[test]
    fn too_old_servers_are_recognised() {
        assert!(is_too_old(
            "the oxi on this host is too old for the app; update it and run `oxi server install` there"
        ));
        assert!(!is_too_old("Permission denied (publickey)"));
    }
}
