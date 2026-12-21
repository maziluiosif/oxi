//! One SSH connection per remote host: `ssh <host> oxi headless` with the headless protocol on
//! its stdio.
//!
//! Requests get their answer on a channel ([`Pending`]). Agent events of the chats the app
//! follows go straight onto the chat's event channel, the same kind a local turn feeds, so the
//! app handles a remote turn with its usual code. Everything else the server announces reaches
//! the app as a [`Note`]. The reader thread does the routing, in the order lines arrive, which
//! is what makes attaching to a running turn exact: events before the snapshot's answer are in
//! the snapshot, events after it are not.
//!
//! A dropped connection is retried with a growing pause while the app wants the host; turns
//! being followed are attached again once it is back (they kept running on the server).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::protocol;
use crate::agent::{AgentEvent, AgentOutcome};

/// Host key used for the local `oxi headless --daemon` client (never collides with SSH hosts).
pub const LOCAL_HOST: &str = "";

/// The answer to one request.
pub type Pending = Receiver<Result<Value, String>>;
pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    Connected,
    /// The last attempt failed; another follows after a pause.
    Failed(String),
}

/// What the server said that isn't an answer or a followed chat's event.
#[derive(Debug)]
pub enum Note {
    State {
        host: String,
        state: ConnState,
    },
    /// A server notification (`chats_changed`, `title`, `turn`, `agent_event` of a chat the app
    /// doesn't follow, …).
    Server {
        host: String,
        method: String,
        params: Value,
    },
    /// A followed turn's chat as the server has it after a reconnect; applied before the
    /// events that follow it.
    Resync {
        host: String,
        chat: String,
        result: Value,
    },
}

enum Route {
    Live(Sender<AgentEvent>),
    /// Waiting for the snapshot `chat.get` (request `id`) before passing events on.
    Snapshot {
        id: u64,
        tx: Sender<AgentEvent>,
    },
}

/// A newer attach or a newly started turn may already own the route.
/// Only the matching snapshot can resume or remove its event stream.
fn finish_snapshot(
    routes: &mut HashMap<String, Route>,
    chat: &str,
    id: u64,
    running: bool,
) -> Option<Sender<AgentEvent>> {
    let route = routes.get_mut(chat)?;
    let Route::Snapshot { id: current, tx } = route else {
        return None;
    };
    if *current != id {
        return None;
    }
    let sender = tx.clone();
    if running {
        *route = Route::Live(sender.clone());
    } else {
        routes.remove(chat);
    }
    Some(sender)
}

enum Waiting {
    Plain(Sender<Result<Value, String>>),
    /// `prompt.send`: on success the chat in the answer is followed with `tx`. On a history
    /// mismatch the request is sent again with `history`.
    Turn {
        reply: Sender<Result<Value, String>>,
        tx: Sender<AgentEvent>,
        params: Value,
        history: Option<Value>,
    },
    /// `chat.get` that a route is waiting on.
    Snapshot {
        reply: Option<Sender<Result<Value, String>>>,
        chat: String,
    },
}

enum Link {
    Ssh {
        stdin: ChildStdin,
        child: Child,
    },
    Local {
        stream: crate::headless::daemon::LocalStream,
    },
}

impl Link {
    fn write_line(&mut self, line: &str) -> bool {
        match self {
            Self::Ssh { stdin, .. } => {
                stdin.write_all(line.as_bytes()).is_ok()
                    && stdin.write_all(b"\n").is_ok()
                    && stdin.flush().is_ok()
            }
            Self::Local { stream } => {
                stream.write_all(line.as_bytes()).is_ok()
                    && stream.write_all(b"\n").is_ok()
                    && stream.flush().is_ok()
            }
        }
    }

    fn close(self, wait_child: bool) {
        match self {
            Self::Ssh { mut child, .. } => {
                let _ = child.kill();
                if wait_child {
                    let _ = child.wait();
                }
            }
            Self::Local { stream } => {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }
}

enum Transport {
    Ssh {
        command: String,
    },
    Local,
    #[cfg(test)]
    CustomLocal(
        Arc<dyn Fn() -> std::io::Result<crate::headless::daemon::LocalConnection> + Send + Sync>,
    ),
}

impl Transport {
    fn is_local(&self) -> bool {
        !matches!(self, Self::Ssh { .. })
    }
}

struct Shared {
    host: String,
    transport: Transport,
    notes: Sender<Note>,
    waker: Waker,
    next_id: AtomicU64,
    link: Mutex<Option<Link>>,
    waiting: Mutex<HashMap<u64, Waiting>>,
    routes: Mutex<HashMap<String, Route>>,
    /// Workspace of each followed chat, for asking for it again after a reconnect.
    roots: Mutex<HashMap<String, String>>,
    state: Mutex<ConnState>,
    /// Set once the app dropped the client; the connection thread stops.
    closed: AtomicBool,
    /// Ask the connection thread to try again now instead of after its pause.
    retry_now: AtomicBool,
    info: Mutex<Value>,
}

impl Shared {
    fn host_label(&self) -> &str {
        if self.host.is_empty() {
            "the local oxi daemon"
        } else {
            &self.host
        }
    }
}

pub struct Client {
    shared: Arc<Shared>,
}

/// Every connected client by host, for code without the app at hand (see [`call`]).
static REGISTRY: Mutex<Option<HashMap<String, std::sync::Weak<Shared>>>> = Mutex::new(None);

/// Send a request to `host`'s server and wait for the answer, at most `timeout`. For the file
/// calls of [`crate::vfs`]; the app's own requests use [`Client::request`].
pub fn call(host: &str, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    let shared = REGISTRY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|clients| clients.get(host))
        .and_then(std::sync::Weak::upgrade)
        .ok_or_else(|| format!("Not connected to {host}"))?;
    Rpc(shared).call(method, params, timeout)
}

/// A background request handle, including the local transport. Dropping
/// the owning Client still ends the connection.
pub(crate) struct Rpc(Arc<Shared>);
impl Client {
    pub(crate) fn rpc(&self) -> Rpc {
        Rpc(self.shared.clone())
    }
}
impl Rpc {
    pub(crate) fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let shared = &self.0;
        let host = shared.host_label();
        if *shared.state.lock().unwrap_or_else(|e| e.into_inner()) != ConnState::Connected {
            return Err(format!("Not connected to {host}"));
        }
        let (tx, rx) = mpsc::channel();
        let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
        shared.send(id, method, &params, Waiting::Plain(tx));
        match rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(_) => {
                shared
                    .waiting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                Err(format!("{host} did not answer in time"))
            }
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        if let Some(link) = self
            .shared
            .link
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            link.close(false);
        }
    }
}

/// What runs on the host: `oxi-server` (see [`super::service`]) or else an installed oxi.
pub fn default_remote_command() -> String {
    let candidates = super::admin::REMOTE_OXI_CANDIDATES;
    format!(
        "sh -c 'for o in {}; do [ -x \"$o\" ] && exec \"$o\" headless; done; \
         command -v oxi >/dev/null && exec oxi headless; \
         echo \"oxi is not installed on this host\" >&2; exit 127'",
        candidates
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(" ")
    )
}

impl Client {
    /// Start connecting to `host` (an `ssh` destination: a `~/.ssh/config` alias, `user@host`).
    pub fn connect(host: &str, command: Option<&str>, notes: Sender<Note>, waker: Waker) -> Self {
        let command = command
            .filter(|c| !c.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(default_remote_command);
        Self::spawn(host, Transport::Ssh { command }, notes, waker)
    }

    /// Connect directly to the local `oxi headless --daemon` (Unix socket / loopback TCP),
    /// starting it if needed. Uses the exact same protocol as SSH connections.
    pub fn connect_local(notes: Sender<Note>, waker: Waker) -> Self {
        Self::spawn(LOCAL_HOST, Transport::Local, notes, waker)
    }

    #[cfg(test)]
    pub(crate) fn connect_local_with(
        connector: impl Fn() -> std::io::Result<crate::headless::daemon::LocalConnection>
        + Send
        + Sync
        + 'static,
        notes: Sender<Note>,
        waker: Waker,
    ) -> Self {
        Self::spawn(
            LOCAL_HOST,
            Transport::CustomLocal(Arc::new(connector)),
            notes,
            waker,
        )
    }

    fn spawn(host: &str, transport: Transport, notes: Sender<Note>, waker: Waker) -> Self {
        let is_local = transport.is_local();
        let shared = Arc::new(Shared {
            host: host.to_string(),
            transport,
            notes,
            waker,
            next_id: AtomicU64::new(1),
            link: Mutex::new(None),
            waiting: Mutex::new(HashMap::new()),
            routes: Mutex::new(HashMap::new()),
            roots: Mutex::new(HashMap::new()),
            state: Mutex::new(ConnState::Connecting),
            closed: AtomicBool::new(false),
            retry_now: AtomicBool::new(false),
            info: Mutex::new(Value::Null),
        });
        if !is_local {
            REGISTRY
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_with(HashMap::new)
                .insert(host.to_string(), Arc::downgrade(&shared));
        }
        let thread_shared = Arc::clone(&shared);
        let thread_name = if is_local {
            "oxi-local-daemon".to_string()
        } else {
            format!("oxi-remote-{host}")
        };
        let _ = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || connection_loop(&thread_shared));
        Self { shared }
    }

    pub fn state(&self) -> ConnState {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// `server.info` of the connected server (`Null` before the first connection).
    pub fn info(&self) -> Value {
        self.shared
            .info
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Skip the pause before the next connection attempt.
    pub fn retry_now(&self) {
        self.shared.retry_now.store(true, Ordering::SeqCst);
    }

    pub fn request(&self, method: &str, params: Value) -> Pending {
        let (tx, rx) = mpsc::channel();
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        self.shared.send(id, method, &params, Waiting::Plain(tx));
        rx
    }

    /// Send without wanting the answer.
    pub fn notify(&self, method: &str, params: Value) {
        drop(self.request(method, params));
    }

    /// Start a turn (`prompt.send`). The chat's events arrive on the returned channel, which
    /// closes after `Finished`. `history` goes along only if the server's transcript turns out
    /// to differ from the one `params["history_hash"]` describes.
    pub fn start_turn(&self, params: Value, history: Value) -> (Pending, Receiver<AgentEvent>) {
        let (reply, reply_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        self.shared.send(
            id,
            "prompt.send",
            &params,
            Waiting::Turn {
                reply,
                tx,
                params: params.clone(),
                history: Some(history),
            },
        );
        (reply_rx, rx)
    }

    /// Follow a chat whose turn runs on the server without the app having started it. The
    /// snapshot answer comes on the returned `Pending`; the events after it on the channel.
    pub fn attach(&self, root: &str, chat: &str) -> (Pending, Receiver<AgentEvent>) {
        let (reply, reply_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        self.shared.remember_root(chat, root);
        self.shared
            .routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(chat.to_string(), Route::Snapshot { id, tx });
        self.shared.send(
            id,
            "chat.get",
            &json!({"root": root, "chat": chat}),
            Waiting::Snapshot {
                reply: Some(reply),
                chat: chat.to_string(),
            },
        );
        (reply_rx, rx)
    }

    /// Whether the app follows this chat's events.
    pub fn follows(&self, chat: &str) -> bool {
        self.shared
            .routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(chat)
    }
}

impl Shared {
    fn remember_root(&self, chat: &str, root: &str) {
        self.roots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(chat.to_string(), root.to_string());
    }

    fn wake(&self) {
        (self.waker)();
    }

    fn note(&self, note: Note) {
        let _ = self.notes.send(note);
        self.wake();
    }

    fn set_state(&self, state: ConnState) {
        let changed = {
            let mut current = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let changed = *current != state;
            *current = state.clone();
            changed
        };
        if changed {
            self.note(Note::State {
                host: self.host.clone(),
                state,
            });
        }
    }

    /// Write a request, or fail it at once when there is no connection.
    fn send(&self, id: u64, method: &str, params: &Value, waiting: Waiting) {
        let line = json!({"id": id, "method": method, "params": params}).to_string();
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, waiting);
        let written = {
            let mut link = self.link.lock().unwrap_or_else(|e| e.into_inner());
            link.as_mut().is_some_and(|link| {
                // A link exists during negotiation too. Never submit work to a
                // temporary stdio fallback, even if a send races a reconnect.
                if method == "prompt.send"
                    && *self.state.lock().unwrap_or_else(|e| e.into_inner()) != ConnState::Connected
                {
                    return false;
                }
                link.write_line(&line)
            })
        };
        if !written {
            let waiting = self
                .waiting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            if let Some(waiting) = waiting {
                self.fail(
                    id,
                    waiting,
                    format!("Not connected to {}", self.host_label()),
                );
            }
        }
    }

    fn fail(&self, id: u64, waiting: Waiting, error: String) {
        match waiting {
            Waiting::Plain(reply) => {
                let _ = reply.send(Err(error));
            }
            Waiting::Turn { reply, tx, .. } => {
                let _ = tx.send(AgentEvent::Finished(AgentOutcome::Failed {
                    error: error.clone(),
                }));
                let _ = reply.send(Err(error));
            }
            Waiting::Snapshot { reply, chat } => {
                if let Some(reply) = reply {
                    // An initial attach failed: its receiver goes away with the
                    // failed load. Only established turns need to reattach.
                    let mut routes = self.routes.lock().unwrap_or_else(|e| e.into_inner());
                    finish_snapshot(&mut routes, &chat, id, false);
                    drop(routes);
                    let _ = reply.send(Err(error));
                }
            }
        }
        self.wake();
    }

    /// Route one line from the server.
    fn handle_line(&self, line: &str) {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            log::warn!("remote {}: unreadable line", self.host);
            return;
        };
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            let result = match message.get("error") {
                Some(error) if !error.is_null() => {
                    Err(error.as_str().unwrap_or("error").to_string())
                }
                _ => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            self.answer(id, result);
            return;
        }
        let method = message["method"].as_str().unwrap_or_default().to_string();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        if method == "agent_event" {
            let chat = params["chat"].as_str().unwrap_or_default();
            let mut routes = self.routes.lock().unwrap_or_else(|e| e.into_inner());
            match routes.get(chat) {
                Some(Route::Live(tx)) => {
                    if let Some(event) = protocol::event_from_json(&params["event"]) {
                        let finished = matches!(event, AgentEvent::Finished(_));
                        let gone = tx.send(event).is_err();
                        if finished || gone {
                            routes.remove(chat);
                        }
                        drop(routes);
                        self.wake();
                    }
                    return;
                }
                // Already in the snapshot being read.
                Some(Route::Snapshot { .. }) => return,
                None => {}
            }
        }
        self.note(Note::Server {
            host: self.host.clone(),
            method,
            params,
        });
    }

    fn answer(&self, id: u64, result: Result<Value, String>) {
        let Some(waiting) = self
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
        else {
            return;
        };
        match waiting {
            Waiting::Plain(reply) => {
                let _ = reply.send(result);
            }
            Waiting::Turn {
                reply,
                tx,
                mut params,
                history,
            } => match result {
                Ok(value) => {
                    // A retransmitted prompt the server had already run: nothing more comes
                    // for it, so end the turn here (the app then reads the chat's copy).
                    let finished_before = value["duplicate"] == true && value["running"] != true;
                    if let Some(chat) = value["chat"].as_str() {
                        if let Some(root) = params["root"].as_str() {
                            self.remember_root(chat, root);
                        }
                        if !finished_before {
                            self.routes
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(chat.to_string(), Route::Live(tx.clone()));
                        }
                    }
                    if finished_before {
                        let _ = tx.send(AgentEvent::Finished(AgentOutcome::Success {
                            wire_cache: None,
                        }));
                        self.wake();
                    }
                    let _ = reply.send(Ok(value));
                }
                Err(e) if e == crate::headless::HISTORY_MISMATCH && history.is_some() => {
                    params["history"] = history.unwrap_or(Value::Null);
                    let id = self.next_id.fetch_add(1, Ordering::Relaxed);
                    let resend = params.clone();
                    self.send(
                        id,
                        "prompt.send",
                        &resend,
                        Waiting::Turn {
                            reply,
                            tx,
                            params,
                            history: None,
                        },
                    );
                    return;
                }
                Err(e) => {
                    self.fail(
                        id,
                        Waiting::Turn {
                            reply,
                            tx,
                            params,
                            history,
                        },
                        e,
                    );
                    return;
                }
            },
            Waiting::Snapshot { reply, chat } => {
                let mut routes = self.routes.lock().unwrap_or_else(|e| e.into_inner());
                let running = result.as_ref().is_ok_and(|v| v["running"] == true);
                let tx = finish_snapshot(&mut routes, &chat, id, running);
                drop(routes);
                if let Some(reply) = reply {
                    let _ = reply.send(result);
                } else if let Some(tx) = tx {
                    match result {
                        Ok(value) => {
                            self.note(Note::Resync {
                                host: self.host.clone(),
                                chat,
                                result: value,
                            });
                            if !running {
                                let _ = tx.send(AgentEvent::Finished(AgentOutcome::Success {
                                    wire_cache: None,
                                }));
                            }
                        }
                        Err(error) => {
                            let _ = tx.send(AgentEvent::Finished(AgentOutcome::Failed {
                                error: format!("Could not reconnect to this chat: {error}"),
                            }));
                        }
                    }
                }
            }
        }
        self.wake();
    }

    /// The connection is gone: fail what waits, and mark followed turns for re-attaching.
    fn disconnected(&self, reason: &str) {
        let waiting: Vec<_> = self
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .collect();
        for (id, w) in waiting {
            self.fail(
                id,
                w,
                format!("Connection to {} lost: {reason}", self.host_label()),
            );
        }
        let mut routes = self.routes.lock().unwrap_or_else(|e| e.into_inner());
        for route in routes.values_mut() {
            let tx = match route {
                Route::Live(tx) | Route::Snapshot { tx, .. } => tx.clone(),
            };
            // SSH loss isn't a model retry. Preserve the partial response until
            // chat.get replaces it, and let the host state drive the offline UI.
            *route = Route::Snapshot { id: 0, tx };
        }
    }

    /// Back online: ask for every followed chat again.
    fn reattach(&self) {
        let chats: Vec<String> = self
            .routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        for chat in chats {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            if let Some(Route::Snapshot { id: route_id, .. }) = self
                .routes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&chat)
            {
                *route_id = id;
            }
            let root = self
                .roots
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&chat)
                .cloned()
                .unwrap_or_default();
            self.send(
                id,
                "chat.get",
                &json!({"root": root, "chat": chat, "from": 0}),
                Waiting::Snapshot { reply: None, chat },
            );
        }
    }
}

fn spawn_ssh(host: &str, ssh_command: &str) -> std::io::Result<Child> {
    let mut command = Command::new("ssh");
    command
        .args([
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=4",
            "--",
            host,
            ssh_command,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // ssh-agent and the user's PATH, as in their terminal.
    crate::shell_env::apply(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn()
}

/// Connect, serve until the connection drops, pause, repeat; until the client is dropped.
fn connection_loop(shared: &Arc<Shared>) {
    let ssh_pauses = [
        Duration::from_secs(1),
        Duration::from_secs(2),
        Duration::from_secs(5),
        Duration::from_secs(10),
        Duration::from_secs(20),
        Duration::from_secs(30),
    ];
    let local_pauses = [
        Duration::from_millis(200),
        Duration::from_millis(500),
        Duration::from_secs(1),
        Duration::from_secs(2),
        Duration::from_secs(5),
    ];
    let pauses = if shared.transport.is_local() {
        &local_pauses[..]
    } else {
        &ssh_pauses[..]
    };
    let mut failures = 0usize;
    while !shared.closed.load(Ordering::SeqCst) {
        shared.set_state(ConnState::Connecting);
        let started = Instant::now();
        let error = match serve_once(shared) {
            Ok(()) => "the server closed the connection".to_string(),
            Err(e) => e,
        };
        if shared.closed.load(Ordering::SeqCst) {
            return;
        }
        log::warn!("daemon {}: {error}", shared.host_label());
        shared.disconnected(&error);
        shared.set_state(ConnState::Failed(error));
        // A connection that lasted a while starts the pauses over.
        if started.elapsed() > Duration::from_secs(60) {
            failures = 0;
        }
        let pause = pauses[failures.min(pauses.len() - 1)];
        failures += 1;
        let until = Instant::now() + pause;
        while Instant::now() < until && !shared.closed.load(Ordering::SeqCst) {
            if shared.retry_now.swap(false, Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn serve_once(shared: &Arc<Shared>) -> Result<(), String> {
    match &shared.transport {
        Transport::Ssh { command } => serve_once_ssh(shared, command),
        Transport::Local => serve_once_local(shared, crate::headless::daemon::connect_local),
        #[cfg(test)]
        Transport::CustomLocal(connect) => serve_once_local(shared, || connect()),
    }
}

fn serve_once_local(
    shared: &Arc<Shared>,
    connect: impl FnOnce() -> std::io::Result<crate::headless::daemon::LocalConnection>,
) -> Result<(), String> {
    let conn = connect().map_err(|e| format!("could not connect to local oxi daemon: {e}"))?;
    if conn.hello["daemon"] != true {
        return Err("local oxi daemon handshake failed".into());
    }
    let write_stream = conn
        .stream
        .try_clone()
        .map_err(|e| format!("local daemon stream clone: {e}"))?;
    *shared.link.lock().unwrap_or_else(|e| e.into_inner()) = Some(Link::Local {
        stream: write_stream,
    });
    for line in conn.early {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            shared.handle_line(trimmed);
        }
    }

    let (hello_tx, hello_rx) = mpsc::channel();
    let hello_id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    shared.send(
        hello_id,
        "client.features",
        &json!({"events": true, "client": "oxi-app", "version": env!("CARGO_PKG_VERSION")}),
        Waiting::Plain(hello_tx),
    );
    let (info_tx, info_rx) = mpsc::channel();
    let info_id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    shared.send(info_id, "server.info", &json!({}), Waiting::Plain(info_tx));

    let mut reader = conn.reader;
    // Defensive: keep the long-lived daemon read loop blocking indefinitely on idle.
    let _ = reader.get_ref().set_read_timeout(None);
    let mut features_ok = false;
    let mut line = String::new();
    let result = loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break Err("the local daemon closed the connection".into()),
            Ok(_) => {}
            Err(e) => break Err(e.to_string()),
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        shared.handle_line(trimmed);
        if !features_ok && let Ok(features) = hello_rx.try_recv() {
            let ok = features.as_ref().is_ok_and(|f| {
                f["features"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|x| x == protocol::FEATURE))
            });
            if !ok {
                break Err("the running local oxi daemon is outdated".into());
            }
            features_ok = true;
        }
        if features_ok && let Ok(result) = info_rx.try_recv() {
            let info = match result {
                Ok(info) => info,
                Err(error) => break Err(error),
            };
            *shared.info.lock().unwrap_or_else(|e| e.into_inner()) = info;
            shared.reattach();
            shared.set_state(ConnState::Connected);
        }
    };
    if let Some(link) = shared.link.lock().unwrap_or_else(|e| e.into_inner()).take() {
        link.close(false);
    }
    result
}

fn serve_once_ssh(shared: &Arc<Shared>, command: &str) -> Result<(), String> {
    let mut child =
        spawn_ssh(&shared.host, command).map_err(|e| format!("could not run ssh: {e}"))?;
    let stdin = child.stdin.take().ok_or("ssh: no stdin")?;
    let stdout = child.stdout.take().ok_or("ssh: no stdout")?;
    let stderr = child.stderr.take();
    // The last lines ssh or the remote shell printed, for the error shown when it fails.
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    if let Some(stderr) = stderr {
        let errors = Arc::clone(&errors);
        let host = shared.host.clone();
        let _ = std::thread::Builder::new()
            .name("oxi-remote-stderr".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    log::info!("remote {host} stderr: {line}");
                    let mut errors = errors.lock().unwrap_or_else(|e| e.into_inner());
                    errors.push(line);
                    let excess = errors.len().saturating_sub(5);
                    errors.drain(..excess);
                }
            });
    }
    *shared.link.lock().unwrap_or_else(|e| e.into_inner()) = Some(Link::Ssh { stdin, child });

    let (hello_tx, hello_rx) = mpsc::channel();
    let hello_id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    shared.send(
        hello_id,
        "client.features",
        &json!({"events": true, "client": "oxi-app", "version": env!("CARGO_PKG_VERSION")}),
        Waiting::Plain(hello_tx),
    );
    // Existing hosts already expose this RPC. A successful feature handshake
    // alone does not distinguish an independent daemon from a stdio fallback.
    let (daemon_tx, daemon_rx) = mpsc::channel();
    shared.send(
        shared.next_id.fetch_add(1, Ordering::Relaxed),
        "daemon.hello",
        &json!({}),
        Waiting::Plain(daemon_tx),
    );
    let (info_tx, info_rx) = mpsc::channel();
    let info_id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    shared.send(info_id, "server.info", &json!({}), Waiting::Plain(info_tx));

    let mut reader = BufReader::new(stdout);
    let mut features_ok = false;
    let mut daemon_ok = false;
    let mut line = String::new();
    let result = loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break Err(ssh_error(&errors, "the connection closed")),
            Ok(_) => {}
            Err(e) => break Err(ssh_error(&errors, &e.to_string())),
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        shared.handle_line(trimmed);
        if !features_ok && let Ok(features) = hello_rx.try_recv() {
            let ok = features.as_ref().is_ok_and(|f| {
                f["features"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|x| x == protocol::FEATURE))
            });
            if !ok {
                break Err(
                    "the oxi on this host is too old for the app; update it and run `oxi server install` there"
                        .into(),
                );
            }
            features_ok = true;
        }
        if !daemon_ok && let Ok(hello) = daemon_rx.try_recv() {
            if let Err(error) = require_daemon(hello) {
                break Err(error);
            }
            daemon_ok = true;
        }
        if features_ok
            && daemon_ok
            && let Ok(result) = info_rx.try_recv()
        {
            let info = match result {
                Ok(info) => info,
                Err(error) => break Err(error),
            };
            *shared.info.lock().unwrap_or_else(|e| e.into_inner()) = info;
            // Register resync requests before the UI can start fresh attaches.
            shared.reattach();
            shared.set_state(ConnState::Connected);
        }
    };
    if let Some(link) = shared.link.lock().unwrap_or_else(|e| e.into_inner()).take() {
        link.close(true);
    }
    // Drain what the reader still holds so the pipe closes cleanly.
    let _ = reader.read_to_end(&mut Vec::new());
    result
}

fn require_daemon(hello: Result<Value, String>) -> Result<(), String> {
    if hello.is_ok_and(|info| info["daemon"] == true) {
        Ok(())
    } else {
        Err("Couldn’t reach the persistent oxi server. Run `oxi server install` on the host, then reconnect.".into())
    }
}

fn ssh_error(errors: &Mutex<Vec<String>>, fallback: &str) -> String {
    let errors = errors.lock().unwrap_or_else(|e| e.into_inner());
    describe_ssh_failure(&errors, fallback)
}

/// The message shown when the link fails, from the last lines ssh and the remote side printed.
///
/// The remote `oxi` logs to stderr too, so its `INFO` records ("oxi 1.34.0 starting…") land in
/// the same pipe; they are dropped, and a remote `WARN`/`ERROR` keeps only its message. Known
/// ssh failures become one plain sentence instead of ssh's own wording.
fn describe_ssh_failure(lines: &[String], fallback: &str) -> String {
    let kept: Vec<String> = lines
        .iter()
        .filter_map(|line| strip_log_record(line.trim()))
        .filter(|line| !line.is_empty())
        .collect();
    let text = kept.join(" ");
    let lower = text.to_ascii_lowercase();
    let has = |needle: &str| lower.contains(needle);
    let friendly = if has("could not resolve hostname") || has("name or service not known") {
        Some("unknown host name; check the host in ~/.ssh/config")
    } else if has("permission denied") {
        Some("the SSH key was rejected; check that `ssh -o BatchMode=yes <host> true` works")
    } else if has("host key verification failed") {
        Some("the host key isn't trusted yet; connect once with ssh in a terminal to accept it")
    } else if has("connection refused") {
        Some("SSH refused the connection; is Remote Login (sshd) on?")
    } else if has("can't assign requested address") || has("network is unreachable") {
        Some("no network route to the host; check your connection or VPN")
    } else if has("timed out") {
        // Before "broken pipe": ssh prints that too once a timed-out link is torn down.
        Some("the host didn't answer (timed out); is it awake and on the network?")
    } else if has("connection reset") || has("broken pipe") {
        Some("the connection was reset")
    } else {
        None
    };
    match friendly {
        Some(message) => message.to_string(),
        None if text.is_empty() => fallback.to_string(),
        None => text,
    }
}

/// `None` for an `oxi` log record below WARN, the bare message for a WARN/ERROR record, and the
/// line unchanged when it isn't a log record (ssh's own output).
fn strip_log_record(line: &str) -> Option<String> {
    // `2026-11-05 20:07:04.530 INFO  oxi::logging: message`
    let mut parts = line.splitn(4, ' ');
    let (Some(date), Some(time), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
        return Some(line.to_string());
    };
    let is_date = date.len() == 10 && date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-';
    let is_time = time.len() >= 8 && time.as_bytes()[2] == b':';
    if !(is_date && is_time) {
        return Some(line.to_string());
    }
    let level = rest.trim();
    let message = parts.next().unwrap_or("").trim_start();
    match level {
        "WARN" | "ERROR" => {
            let message = message
                .split_once(": ")
                .filter(|(target, _)| !target.contains(' '))
                .map_or(message, |(_, msg)| msg);
            Some(message.to_string())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_turns_require_an_independent_daemon() {
        assert!(require_daemon(Ok(json!({"daemon": true}))).is_ok());
        for response in [
            Ok(json!({"daemon": false})),
            Ok(json!({})),
            Err("unknown method".into()),
        ] {
            assert!(
                require_daemon(response)
                    .unwrap_err()
                    .contains("oxi server install")
            );
        }
    }

    #[test]
    fn stale_snapshot_cannot_displace_a_newer_subscription() {
        let (tx, rx) = mpsc::channel();
        let mut routes = HashMap::from([("chat".to_owned(), Route::Snapshot { id: 2, tx })]);
        assert!(finish_snapshot(&mut routes, "chat", 1, false).is_none());
        assert!(finish_snapshot(&mut routes, "chat", 2, true).is_some());
        assert!(finish_snapshot(&mut routes, "chat", 2, false).is_none());
        let Route::Live(tx) = &routes["chat"] else {
            panic!("live stream lost")
        };
        tx.send(AgentEvent::AgentStart).unwrap();
        assert!(matches!(rx.try_recv(), Ok(AgentEvent::AgentStart)));
    }

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn remote_info_records_never_reach_the_message() {
        let got = describe_ssh_failure(
            &lines(&[
                "2026-11-05 20:07:04.530 INFO  oxi::logging: oxi 1.34.0 starting on macos/aarch64",
                "Read from remote host manus-mac-mini: Operation timed out",
                "client_loop: send disconnect: Broken pipe",
            ]),
            "the connection closed",
        );
        assert!(!got.contains("INFO"), "{got}");
        assert!(!got.contains("1.34.0"), "{got}");
        assert!(got.contains("timed out"), "{got}");
    }

    #[test]
    fn only_log_noise_falls_back() {
        let got = describe_ssh_failure(
            &lines(&["2026-11-05 20:07:04.530 INFO  oxi::headless::daemon: headless up"]),
            "the connection closed",
        );
        assert_eq!(got, "the connection closed");
    }

    #[test]
    fn remote_errors_keep_their_message() {
        let got = describe_ssh_failure(
            &lines(&["2026-11-05 20:07:04.530 ERROR oxi::headless: cannot open the chat store"]),
            "x",
        );
        assert_eq!(got, "cannot open the chat store");
    }

    #[test]
    fn unknown_ssh_text_is_kept() {
        let got = describe_ssh_failure(&lines(&["kex_exchange_identification: banner"]), "x");
        assert_eq!(got, "kex_exchange_identification: banner");
    }
}
