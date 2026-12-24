//! Embedded interactive terminal: a real PTY-backed shell rendered into egui.
//!
//! A background thread pumps the PTY's output into a [`vt100::Parser`], which maintains the
//! screen grid (text + colors + cursor). The UI thread renders that grid each frame as
//! monospace text and forwards keyboard input back to the PTY.

use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::sync::OnceLock;
#[cfg(unix)]
use std::sync::Weak;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, Event, EventFilter, FontId, Key, PointerButton, Pos2, Rect, Sense, Stroke,
    TextFormat, Ui,
};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use vt100::MouseProtocolMode as MMode;

#[path = "terminal/encoding.rs"]
mod encoding;
pub(crate) mod scrollback;
use encoding::{button_base, ctrl_byte, encode_mouse, key_sequence, ordered_selection, vt_color};

/// One text match inside a terminal's scrollback + live grid.
/// `logical_row` matches [`TerminalSelection`]: `0..rows` are live viewport rows and negative
/// values (`-max_offset..-1`) are scrollback rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalFindMatch {
    pub logical_row: i64,
    pub col_start: u16,
    /// Exclusive ending column in terminal grid cells.
    pub col_end: u16,
}

/// Optional match highlights passed into [`TerminalSession::ui_with_find`].
pub struct TerminalFindOverlay<'a> {
    pub matches: &'a [TerminalFindMatch],
    pub active_match: Option<usize>,
}

/// Interaction outcome from rendering a terminal surface for one frame.
pub struct TerminalUiResponse {
    pub response: egui::Response,
    pub focused: bool,
}

/// Minimum interval before re-querying the same foreground process group leader.
#[cfg(unix)]
const FG_PROC_REFRESH_INTERVAL: Duration = Duration::from_millis(1500);
/// Minimum interval before re-querying after a process group leader change.
#[cfg(unix)]
const FG_PROC_MIN_INTERVAL: Duration = Duration::from_millis(250);

/// How often a shell is checked for a program that started or ended without printing anything.
#[cfg(unix)]
const JOB_CHECK_INTERVAL: Duration = Duration::from_millis(500);

/// The app's end of a terminal's pty. `None` once the terminal has hung up.
type PtyMaster = Option<Box<dyn MasterPty + Send>>;

#[cfg(unix)]
#[derive(Default)]
struct ForegroundProcCache {
    last_checked: Option<Instant>,
    last_pgid: Option<i32>,
    cached_name: Option<String>,
}

/// Captures OSC 0 / OSC 2 window titles reported by the shell or running program.
#[derive(Default)]
struct TerminalCallbacks {
    window_title: Option<String>,
    /// How many rows have scrolled off the top of the screen ([`process_output`]).
    scrolled_rows: u64,
}

impl vt100::Callbacks for TerminalCallbacks {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        let text = String::from_utf8_lossy(title).into_owned();
        self.window_title = if text.trim().is_empty() {
            None
        } else {
            Some(text)
        };
    }
}

/// Mouse tracking carried between frames so we can report drags / motion.
#[derive(Default)]
struct MouseState {
    /// Base button code (0/1/2) currently held, if any.
    held: Option<u8>,
    /// Last reported cell (col, row), 0-based, to detect motion across cells.
    last_cell: Option<(u16, u16)>,
    /// The button that is down began to drag a tab, so what it does isn't the program's.
    drags_tab: bool,
}

#[derive(Clone, Copy, Debug)]
struct TerminalSelection {
    /// Endpoints use rows relative to the live viewport (`visible row - scrollback offset`) so
    /// they stay attached to the selected output while the viewport scrolls.
    anchor: (i64, u16), // (logical row, col)
    focus: (i64, u16),
    dragging: bool,
    drag_origin: Pos2,
    pointer: Pos2,
}

fn shell_cwd(cwd: &str) -> String {
    #[cfg(windows)]
    {
        // `std::fs::canonicalize` returns verbatim paths on Windows. CreateProcess accepts them,
        // but cmd.exe can ignore a `\\?\C:\...` current directory and fall back to System32.
        if let Some(unc) = cwd
            .strip_prefix(r"\\?\UNC\")
            .or_else(|| cwd.strip_prefix("//?/UNC/"))
        {
            return format!(r"\\{unc}").replace('/', r"\");
        }
        if let Some(drive_path) = cwd
            .strip_prefix(r"\\?\")
            .or_else(|| cwd.strip_prefix("//?/"))
        {
            return drive_path.replace('/', r"\");
        }
    }
    cwd.to_string()
}

use crate::settings::WindowsTerminal;
use crate::theme;
use crate::ui::scrollbar::{Axis, Bar, LANE};

/// Whether WSL can be launched on this Windows installation.
#[cfg(windows)]
pub fn wsl_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        std::process::Command::new("wsl.exe")
            .arg("--status")
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// Monospace font size for the terminal grid.
const TERM_FONT_SIZE: f32 = crate::theme::FS_CODE;

/// The width and height of one cell of the terminal grid.
fn cell_size(ui: &Ui) -> (f32, f32) {
    let font = FontId::monospace(TERM_FONT_SIZE);
    ui.fonts_mut(|f| {
        (
            f.glyph_width(&font, 'M').max(1.0),
            f.row_height(&font).max(1.0),
        )
    })
}

/// The rows and columns of a terminal drawn in an area of `size`, beside its scroll bar's lane.
pub fn grid_size(ui: &Ui, size: egui::Vec2) -> (u16, u16) {
    let size = size - egui::vec2(LANE, 0.0);
    let (cell_w, cell_h) = cell_size(ui);
    let cols = ((size.x / cell_w).floor() as i32).clamp(1, 1000) as u16;
    let rows = ((size.y / cell_h).floor() as i32).clamp(1, 1000) as u16;
    (rows, cols)
}

/// Lines of scrollback kept by the parser.
const SCROLLBACK: usize = 5000;

/// What a terminal runs.
enum Runs {
    /// An agent's command.
    Command(TerminalProcess),
    /// A shell on this machine, and its name.
    Shell(Option<String>),
    /// A shell on a host, through `ssh`.
    RemoteShell,
}

/// A live PTY session plus its parsed screen state.
pub struct TerminalSession {
    pub(crate) process: Option<TerminalProcess>,
    /// Short name of the spawned shell/program (e.g. `zsh`, `bash`, `ssh`, `pwsh`) used as a
    /// smart fallback when no OSC title or foreground command is active.
    shell_name: Option<String>,
    /// The shell is on a host: only its `ssh` runs on this machine.
    remote: bool,
    parser: Arc<Mutex<vt100::Parser<TerminalCallbacks>>>,
    /// Monotonic counter bumped on every PTY output chunk or resize so find caches know when to
    /// re-scan.
    output_generation: Arc<AtomicU64>,
    /// Writes here are forwarded to the shell's stdin. Shared with the reader thread so it can
    /// answer terminal status queries emitted by Windows ConPTY.
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    /// Kept so we can resize the kernel pty window when the terminal's size changes. Only the session
    /// owns it: [`watch_jobs`] looks at it through a weak reference.
    master: Arc<Mutex<PtyMaster>>,
    /// Held for as long as the reader thread should read an ordinary terminal's pty: dropping it
    /// stops the thread, which lets go of the pty. An agent's command is read to its end.
    #[cfg(unix)]
    _reading: Option<UnixStream>,
    /// Flipped to `false` by the reader thread when the output ends (EOF).
    alive: Arc<AtomicBool>,
    /// Set once the shell has exited, or its output has ended. The output can go on long after the
    /// exit: a program the shell left behind keeps the pty open, and Windows always does.
    exited: Arc<AtomicBool>,
    /// The window to repaint when the terminal changes.
    repaint: Arc<Mutex<egui::Context>>,
    /// The shell's pid, compared against the pty's foreground process group to tell an idle
    /// prompt from a running command.
    #[cfg(unix)]
    shell_pid: Option<u32>,
    /// Whether a program ran when that was last shown or checked ([`watch_jobs`]).
    #[cfg(unix)]
    job_seen: Arc<AtomicBool>,
    /// Throttled cache for the foreground process name on Linux (`/proc/<pgid>/comm`) and macOS
    /// (`libc::proc_name`), avoiding repeated syscalls on every frame.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fg_proc_cache: Mutex<ForegroundProcCache>,
    /// Non-blocking async cache for other Unix platforms where reading a process name spawns `ps`.
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    fg_proc_cache: Arc<Mutex<ForegroundProcCache>>,
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    fg_proc_in_flight: Arc<AtomicBool>,
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    repaint_ctx: egui::Context,
    rows: u16,
    cols: u16,
    mouse: MouseState,
    selection: Option<TerminalSelection>,
    /// Scrollback view offset (rows up from the bottom) used when no app grabs the mouse.
    scroll_offset: usize,
    /// Fractional lines accumulated by selection edge auto-scroll between frames.
    selection_scroll_remainder: f32,
}

impl TerminalSession {
    /// Spawn the user's default shell in `cwd`, wired to a fresh PTY, with `earlier` output on
    /// screen before the shell writes anything: a restored terminal's scrollback, or what a
    /// restarted one showed.
    pub(crate) fn spawn(
        ctx: &egui::Context,
        cwd: &str,
        rows: u16,
        cols: u16,
        windows_terminal: WindowsTerminal,
        earlier: &[u8],
    ) -> Result<Self, String> {
        #[cfg(not(windows))]
        let _ = windows_terminal;
        // A remote workspace's terminal is a login shell on its host, in its folder.
        if let Some((host, path)) = crate::remote::split(cwd) {
            let quoted = format!("'{}'", path.replace('\'', "'\\''"));
            let mut cmd = remote_shell();
            for arg in ["-t", "-o", "ServerAliveInterval=15", "--", host] {
                cmd.arg(arg);
            }
            cmd.arg(format!(
                "cd {quoted} 2>/dev/null; exec \"${{SHELL:-/bin/sh}}\" -l"
            ));
            if let Some(home) = crate::app_dirs::home_dir() {
                cmd.cwd(home);
            }
            for (key, value) in crate::shell_env::vars() {
                if key == "PATH" || key == "SSH_AUTH_SOCK" {
                    cmd.env(key, value);
                }
            }
            cmd.env("TERM", "xterm-256color");
            return Self::spawn_builder(ctx, cmd, (rows, cols), Runs::RemoteShell, earlier);
        }
        let cwd = shell_cwd(cwd);
        #[cfg(windows)]
        let (mut cmd, shell_name) = match windows_terminal {
            WindowsTerminal::Cmd => {
                // Use the actual Windows command processor and bypass cmd AutoRun entries.
                let shell = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
                let mut cmd = CommandBuilder::new(shell);
                cmd.arg("/D");
                (cmd, Some("cmd".to_string()))
            }
            WindowsTerminal::PowerShell => {
                let mut cmd = CommandBuilder::new("powershell.exe");
                cmd.arg("-NoLogo");
                cmd.arg("-NoExit");
                if cfg!(test) {
                    // Not the user's startup files, as in `local_shell` elsewhere.
                    cmd.arg("-NoProfile");
                }
                (cmd, Some("powershell".to_string()))
            }
            WindowsTerminal::Wsl => {
                if !wsl_available() {
                    return Err("WSL is not installed or is unavailable".to_string());
                }
                let mut cmd = CommandBuilder::new("wsl.exe");
                // Let WSL translate the Windows workspace path and enter it before
                // starting the shell.
                if !cwd.trim().is_empty() {
                    cmd.arg("--cd");
                    cmd.arg(&cwd);
                }
                if cfg!(test) {
                    cmd.arg("--exec");
                    cmd.arg("/bin/sh");
                }
                (cmd, Some("wsl".to_string()))
            }
        };
        #[cfg(not(windows))]
        let (mut cmd, shell_name) = local_shell();
        if !cwd.trim().is_empty() {
            #[cfg(windows)]
            if windows_terminal != WindowsTerminal::Wsl {
                cmd.cwd(&cwd);
            }
            #[cfg(not(windows))]
            cmd.cwd(&cwd);
        }
        cmd.env("TERM", "xterm-256color");
        #[cfg(windows)]
        cmd.env("PROMPT", "$P$G ");
        for key in crate::child_env::added_by_oxi() {
            cmd.env_remove(key);
        }

        Self::spawn_builder(ctx, cmd, (rows, cols), Runs::Shell(shell_name), earlier)
    }

    pub(crate) fn spawn_command(
        ctx: &egui::Context,
        cmd: CommandBuilder,
        limit: usize,
    ) -> Result<(Self, TerminalProcess), String> {
        let process = TerminalProcess::new(limit);
        let runs = Runs::Command(process.clone());
        let terminal = Self::spawn_builder(ctx, cmd, (24, 100), runs, &[])?;
        Ok((terminal, process))
    }

    /// An ordinary terminal whose shell is `shell`, for tests that decide what it runs.
    #[cfg(all(test, unix))]
    pub(crate) fn spawn_shell_for_test(
        ctx: &egui::Context,
        shell: CommandBuilder,
    ) -> Result<Self, String> {
        Self::spawn_builder(ctx, shell, (24, 80), Runs::Shell(Some("sh".into())), &[])
    }

    /// `ssh <args>` in a terminal, for an interactive job on a remote server (a coding agent's
    /// sign-in): with the user's `PATH` and ssh-agent, from the home folder.
    pub(crate) fn spawn_ssh(
        ctx: &egui::Context,
        args: &[String],
    ) -> Result<(Self, TerminalProcess), String> {
        let mut cmd = CommandBuilder::new("ssh");
        for arg in args {
            cmd.arg(arg);
        }
        if let Some(home) = crate::app_dirs::home_dir() {
            cmd.cwd(home);
        }
        for (key, value) in crate::shell_env::vars() {
            if key == "PATH" || key == "SSH_AUTH_SOCK" {
                cmd.env(key, value);
            }
        }
        cmd.env("TERM", "xterm-256color");
        Self::spawn_command(ctx, cmd, 256 * 1024)
    }

    /// Starts `cmd` in a PTY of `(rows, cols)`. `earlier` is fed to the parser first.
    fn spawn_builder(
        ctx: &egui::Context,
        cmd: CommandBuilder,
        (rows, cols): (u16, u16),
        runs: Runs,
        earlier: &[u8],
    ) -> Result<Self, String> {
        let remote = matches!(runs, Runs::RemoteShell);
        let (process, shell_name) = match runs {
            Runs::Command(process) => (Some(process), None),
            Runs::Shell(name) => (None, name),
            Runs::RemoteShell => (None, Some("ssh".to_string())),
        };
        let rows = rows.max(1);
        let cols = cols.max(1);
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("openpty: {e}"))?;
        let _child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("spawn shell: {e}"))?;
        // The slave handle is no longer needed once the child owns it; dropping it lets the
        // pty report EOF cleanly when the shell exits.
        drop(pair.slave);

        #[cfg(unix)]
        let (reading, mut reader, writer) = {
            let (reading, stopped) = if process.is_none() {
                let (ours, readers) = UnixStream::pair().map_err(|e| format!("pty: {e}"))?;
                (Some(ours), Some(readers))
            } else {
                (None, None)
            };
            let pty = pty_file(pair.master.as_ref()).map_err(|e| format!("pty reader: {e}"))?;
            let writer = pty_file(pair.master.as_ref()).map_err(|e| format!("pty writer: {e}"))?;
            let writer: Box<dyn Write + Send> = Box::new(writer);
            (reading, PtyReader { pty, stopped }, writer)
        };
        #[cfg(not(unix))]
        let (mut reader, writer) = (
            pair.master
                .try_clone_reader()
                .map_err(|e| format!("pty reader: {e}"))?,
            pair.master
                .take_writer()
                .map_err(|e| format!("pty writer: {e}"))?,
        );
        let writer = Arc::new(Mutex::new(writer));

        let mut parser =
            vt100::Parser::new_with_callbacks(rows, cols, SCROLLBACK, TerminalCallbacks::default());
        parser.process(earlier);
        let parser = Arc::new(Mutex::new(parser));
        let output_generation = Arc::new(AtomicU64::new(0));
        let alive = Arc::new(AtomicBool::new(true));
        let exited = Arc::new(AtomicBool::new(false));

        let parser_rd = parser.clone();
        let output_gen_rd = output_generation.clone();
        let writer_rd = writer.clone();
        let alive_rd = alive.clone();
        let exited_rd = exited.clone();
        #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
        let repaint_ctx = ctx.clone();
        let repaint = Arc::new(Mutex::new(ctx.clone()));
        let reader_repaint = repaint.clone();
        let capture = process.clone();
        std::thread::Builder::new()
            .name("oxi-pty-reader".to_string())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                let mut query_tail = Vec::new();
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Some(capture) = &capture {
                                capture.append(&buf[..n]);
                            }
                            let cursor = if let Ok(mut p) = parser_rd.lock() {
                                process_output(&mut p, &buf[..n]);
                                Some(p.screen().cursor_position())
                            } else {
                                None
                            };
                            output_gen_rd.fetch_add(1, Ordering::Relaxed);

                            // portable-pty 0.9 enables ConPTY's Win32 input mode. ConPTY emits
                            // DSR requests during startup and waits for a reply; vt100 parses the
                            // requests but does not answer them, leaving cmd at a blank cursor.
                            query_tail.extend_from_slice(&buf[..n]);
                            let status_query = query_tail.windows(4).any(|w| w == b"\x1b[5n");
                            let cursor_query = query_tail.windows(4).any(|w| w == b"\x1b[6n");
                            if status_query && let Ok(mut writer) = writer_rd.lock() {
                                let _ = writer.write_all(b"\x1b[0n");
                                let _ = writer.flush();
                            }
                            if cursor_query
                                && let Some((row, col)) = cursor
                                && let Ok(mut writer) = writer_rd.lock()
                            {
                                let reply = format!("\x1b[{};{}R", row + 1, col + 1);
                                let _ = writer.write_all(reply.as_bytes());
                                let _ = writer.flush();
                            }
                            if status_query || cursor_query {
                                query_tail.clear();
                            } else if query_tail.len() > 3 {
                                // A DSR request is four bytes; retain only a possible prefix split
                                // across two pipe reads so old output cannot trigger repeat replies.
                                query_tail.drain(..query_tail.len() - 3);
                            }
                            request_repaint(&reader_repaint);
                        }
                    }
                }
                alive_rd.store(false, Ordering::SeqCst);
                exited_rd.store(true, Ordering::SeqCst);
                request_repaint(&reader_repaint);
            })
            .map_err(|e| format!("spawn reader thread: {e}"))?;

        // Keep the child alive without a join handle: dropping `_child` here would not kill it
        // (the pty owns it), and we want it reaped by the OS when the session is dropped. Detach
        // it onto a waiter thread so it doesn't become a zombie.
        let mut child = _child;
        #[cfg(unix)]
        let shell_pid = child.process_id();
        if let Some(process) = &process {
            *process.killer.lock().unwrap_or_else(|e| e.into_inner()) = Some(child.clone_killer());
        }
        let exit = process.clone();
        let exited_wait = exited.clone();
        let waiter_repaint = repaint.clone();
        std::thread::Builder::new()
            .name("oxi-pty-waiter".to_string())
            .spawn(move || {
                let result = child.wait();
                if let Some(exit) = exit {
                    *exit.exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(match result {
                        Ok(status) => serde_json::json!({"exitCode": status.exit_code(), "signal": status.signal()}),
                        Err(_) => serde_json::json!({"exitCode": null, "signal": null}),
                    });
                }
                // The reader goes on: the last output may not have been read yet.
                exited_wait.store(true, Ordering::SeqCst);
                request_repaint(&waiter_repaint);
            })
            .ok();

        let master = Arc::new(Mutex::new(Some(pair.master)));
        #[cfg(unix)]
        let job_seen = Arc::new(AtomicBool::new(false));
        // A command terminal is busy until its output ends, which repaints by itself.
        #[cfg(unix)]
        if process.is_none() && !remote {
            let shell = (Arc::downgrade(&master), shell_pid);
            watch_jobs(ctx.clone(), shell, exited.clone(), job_seen.clone());
        }

        Ok(Self {
            process,
            shell_name,
            remote,
            parser,
            output_generation,
            writer,
            master,
            #[cfg(unix)]
            _reading: reading,
            alive,
            exited,
            repaint,
            #[cfg(unix)]
            shell_pid,
            #[cfg(unix)]
            job_seen,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            fg_proc_cache: Mutex::new(ForegroundProcCache::default()),
            #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
            fg_proc_cache: Arc::new(Mutex::new(ForegroundProcCache::default())),
            #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
            fg_proc_in_flight: Arc::new(AtomicBool::new(false)),
            #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
            repaint_ctx,
            rows,
            cols,
            mouse: MouseState::default(),
            selection: None,
            scroll_offset: 0,
            selection_scroll_remainder: 0.0,
        })
    }

    /// Whether output is still read.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Whether the shell has exited, or an agent's command has. Output can still come: from a
    /// program it left behind, and on Windows. An agent's command can close its end before it exits,
    /// so it goes by the exit status, which the agent reads too.
    pub(crate) fn has_ended(&self) -> bool {
        match &self.process {
            Some(process) => process.exit_status().is_some(),
            None => self.exited.load(Ordering::SeqCst),
        }
    }

    /// Repaints `ctx`'s window from now on when the terminal changes.
    pub(crate) fn repaint_with(&self, ctx: &egui::Context) {
        *self.repaint.lock().unwrap_or_else(|e| e.into_inner()) = ctx.clone();
    }

    /// The rows and columns of the grid.
    pub(crate) fn size(&self) -> (u16, u16) {
        (self.rows, self.cols)
    }

    /// Monotonic counter incremented whenever PTY output is processed or the grid resizes.
    pub fn output_generation(&self) -> u64 {
        self.output_generation.load(Ordering::Relaxed)
    }

    /// Whether a terminal app currently owns mouse reporting (e.g. vim, tmux, htop).
    pub fn mouse_reporting_active(&self) -> bool {
        self.parser
            .lock()
            .map(|p| p.screen().mouse_protocol_mode() != MMode::None)
            .unwrap_or(false)
    }

    /// Smart tab display title for this terminal:
    /// 1. ACP agent label (`Agent {n}`) for managed agent command terminals,
    /// 2. Concise vt100 OSC title (`parser.screen().title()`),
    /// 3. On Unix, throttled foreground process name when a job is running,
    /// 4. Spawned shell basename (`zsh`, `bash`, `ssh`, …),
    /// 5. Fallback `Shell {fallback_index + 1}`.
    pub fn display_title(&self, fallback_index: usize) -> String {
        let (osc_title, fg_process) = self.title_sources();
        format_display_title(
            osc_title.as_deref(),
            fg_process.as_deref(),
            self.shell_name.as_deref(),
            self.process.is_some(),
            fallback_index,
        )
    }

    /// [`Self::display_title`] when something names the terminal; `None` where it falls back
    /// to a number (`Agent n`, `Shell n`). A terminal tab keeps it across a restart.
    pub fn known_title(&self) -> Option<String> {
        let (osc_title, fg_process) = self.title_sources();
        known_display_title(
            osc_title.as_deref(),
            fg_process.as_deref(),
            self.shell_name.as_deref(),
            self.process.is_some(),
        )
    }

    /// The OSC window title, and the foreground process name when the title would use it.
    fn title_sources(&self) -> (Option<String>, Option<String>) {
        let osc_title = self
            .parser
            .lock()
            .ok()
            .and_then(|p| p.callbacks().window_title.clone());
        let fg_process = if self.process.is_some()
            || !self.sees_programs()
            || osc_title.as_deref().and_then(concise_osc_title).is_some()
        {
            None
        } else {
            self.foreground_process_name()
        };
        (osc_title, fg_process)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn foreground_process_name(&self) -> Option<String> {
        if !self.has_foreground_job() {
            if let Ok(mut cache) = self.fg_proc_cache.lock() {
                cache.last_pgid = None;
                cache.cached_name = None;
            }
            return None;
        }
        let pgid = foreground_group(&self.master)?;
        if let Ok(mut cache) = self.fg_proc_cache.lock() {
            let now = Instant::now();
            if let Some(last) = cache.last_checked {
                let elapsed = now.saturating_duration_since(last);
                if (cache.last_pgid == Some(pgid) && elapsed < FG_PROC_REFRESH_INTERVAL)
                    || elapsed < FG_PROC_MIN_INTERVAL
                {
                    return cache.cached_name.clone();
                }
            }
            let queried = query_unix_process_name_fast(pgid);
            cache.last_checked = Some(now);
            cache.last_pgid = Some(pgid);
            cache.cached_name = queried.clone();
            return queried;
        }
        None
    }

    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    fn foreground_process_name(&self) -> Option<String> {
        if !self.has_foreground_job() {
            if let Ok(mut cache) = self.fg_proc_cache.lock() {
                cache.last_pgid = None;
                cache.cached_name = None;
            }
            return None;
        }
        let pgid = foreground_group(&self.master)?;
        let (cached, needs_refresh) = {
            let Ok(mut cache) = self.fg_proc_cache.lock() else {
                return None;
            };
            let now = Instant::now();
            let cached = if cache.last_pgid == Some(pgid) {
                cache.cached_name.clone()
            } else {
                None
            };
            let needs_refresh = match cache.last_checked {
                Some(last) => {
                    let elapsed = now.saturating_duration_since(last);
                    if cache.last_pgid == Some(pgid) {
                        elapsed >= FG_PROC_REFRESH_INTERVAL
                    } else {
                        elapsed >= FG_PROC_MIN_INTERVAL
                    }
                }
                None => true,
            };
            if needs_refresh
                && self
                    .fg_proc_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                cache.last_checked = Some(now);
                (cached, true)
            } else {
                (cached, false)
            }
        };

        if needs_refresh {
            let cache_bg = self.fg_proc_cache.clone();
            let in_flight_bg = self.fg_proc_in_flight.clone();
            let ctx_bg = self.repaint_ctx.clone();
            if std::thread::Builder::new()
                .name("oxi-pty-proc".to_string())
                .spawn(move || {
                    let queried = query_unix_process_name_ps(pgid);
                    let changed = if let Ok(mut cache) = cache_bg.lock() {
                        let prev = cache.cached_name.clone();
                        cache.last_checked = Some(Instant::now());
                        cache.last_pgid = Some(pgid);
                        cache.cached_name = queried;
                        cache.cached_name != prev
                    } else {
                        false
                    };
                    in_flight_bg.store(false, Ordering::Release);
                    if changed {
                        ctx_bg.request_repaint();
                    }
                })
                .is_err()
            {
                self.fg_proc_in_flight.store(false, Ordering::Release);
            }
        }

        cached
    }

    #[cfg(not(unix))]
    fn foreground_process_name(&self) -> Option<String> {
        None
    }

    /// Whether a program can be told from the shell at its prompt. Windows has no foreground
    /// process group to inspect. The one of a shell on a host isn't on this machine.
    fn sees_programs(&self) -> bool {
        cfg!(unix) && !self.remote
    }

    /// Whether a command is running in the foreground rather than the shell sitting at its
    /// prompt. Where that can't be told ([`Self::sees_programs`]), a live shell always counts as
    /// busy: callers use this to decide what is safe to kill.
    pub fn has_foreground_job(&self) -> bool {
        if self.has_ended() {
            return false;
        }
        if self.process.is_some() || !self.sees_programs() {
            return true;
        }
        #[cfg(unix)]
        {
            runs_job(&self.master, self.shell_pid)
        }
        #[cfg(not(unix))]
        {
            true
        }
    }

    /// Whether to show the terminal as running a program. Unlike [`Self::has_foreground_job`], an
    /// ordinary terminal never does where a program can't be told from an idle shell: on Windows,
    /// and in an SSH worktree. An agent's terminal runs its command everywhere.
    pub fn shows_running(&self) -> bool {
        let sees = self.process.is_some() || self.sees_programs();
        let running = sees && self.has_foreground_job();
        #[cfg(unix)]
        self.job_seen.store(running, Ordering::SeqCst);
        running
    }

    /// Type `text` at the shell prompt without running it.
    pub fn type_text(&mut self, text: &str) {
        self.send(text.as_bytes());
    }

    /// Extract the last non-empty visible/scrollback lines up to `max_lines`, trimmed cleanly.
    pub fn recent_output_snippet(&self, max_lines: usize) -> Option<String> {
        let mut parser = self.parser.lock().ok()?;
        extract_recent_output(parser.screen_mut(), max_lines)
    }

    /// The scrollback and visible screen to restore after a restart, as bytes for a new
    /// parser: the newest rows that fit in [`scrollback::MAX_BYTES`].
    pub(crate) fn capture_scrollback(&self) -> Vec<u8> {
        let Ok(mut parser) = self.parser.lock() else {
            return Vec::new();
        };
        scrollback::capture(parser.screen_mut(), scrollback::MAX_BYTES)
    }

    /// [`Self::capture_scrollback`] to show above a restarted shell: under a full-screen
    /// program, the output from before it instead of the program's screen.
    pub(crate) fn capture_for_restart(&self) -> Vec<u8> {
        let Ok(mut parser) = self.parser.lock() else {
            return Vec::new();
        };
        let full_screen = parser.screen().alternate_screen();
        if full_screen {
            parser.process(b"\x1b[?47l");
        }
        let output = scrollback::capture(parser.screen_mut(), scrollback::MAX_BYTES);
        if full_screen {
            // Back to the program, which keeps running if no new shell can be started.
            parser.process(b"\x1b[?47h");
        }
        output
    }

    /// Case-insensitively scan all scrollback + live rows for `query`, returning the matches and
    /// how many rows have scrolled off the screen so far, so callers can keep an active match
    /// anchored as new lines scroll into scrollback.
    pub(crate) fn find_matches(&self, query: &str) -> (Vec<TerminalFindMatch>, u64) {
        let Ok(mut parser) = self.parser.lock() else {
            return (Vec::new(), 0);
        };
        let matches = scan_screen_matches(parser.screen_mut(), query);
        (matches, parser.callbacks().scrolled_rows)
    }

    /// Scroll the terminal viewport so `logical_row` is visible (centering it when off-screen).
    pub fn scroll_to_logical_row(&mut self, logical_row: i64) {
        let Ok(mut parser) = self.parser.lock() else {
            return;
        };
        let screen = parser.screen_mut();
        let (rows, _) = screen.size();
        let saved = screen.scrollback();
        screen.set_scrollback(usize::MAX);
        let max_scrollback = screen.scrollback();
        let target =
            scroll_offset_for_logical_row(logical_row, rows, max_scrollback, self.scroll_offset);
        screen.set_scrollback(target);
        self.scroll_offset = screen.scrollback();
        // If `set_scrollback` didn't clamp to `target`, `self.scroll_offset` still reflects the
        // effective offset; `saved` is superseded intentionally.
        let _ = saved;
    }

    /// Send raw bytes to the shell.
    fn send(&mut self, bytes: &[u8]) {
        if let Ok(mut writer) = self.writer.lock() {
            let _ = writer.write_all(bytes);
            let _ = writer.flush();
        }
    }

    /// Resize the pty and parser if the grid dimensions changed.
    fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        if let Ok(master) = self.master.lock()
            && let Some(master) = master.as_ref()
        {
            let _ = master.resize(size);
        }
        if let Ok(mut p) = self.parser.lock() {
            let scrolled = set_screen_size(p.screen_mut(), rows, cols);
            p.callbacks_mut().scrolled_rows += u64::from(scrolled);
            let scrolled = i64::from(scrolled);
            if let Some(selection) = self.selection.as_mut() {
                selection.anchor.0 -= scrolled;
                selection.focus.0 -= scrolled;
            }
        }
        self.output_generation.fetch_add(1, Ordering::Relaxed);
    }

    /// Render the terminal into `rect` with optional find-match highlights, returning the
    /// interaction response and focus state.
    pub fn ui_with_find(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        focus_next_frame: &mut bool,
        find: Option<TerminalFindOverlay<'_>>,
    ) -> TerminalUiResponse {
        let font = FontId::monospace(TERM_FONT_SIZE);
        let (cell_w, cell_h) = cell_size(ui);
        let (rows, cols) = grid_size(ui, rect.size());
        self.resize(rows, cols);
        let lane = rect.with_min_x(rect.right() - LANE);
        let rect = rect.with_max_x(lane.left());

        let id = ui.id().with("terminal_surface");
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        if *focus_next_frame {
            resp.request_focus();
            *focus_next_frame = false;
        }
        if resp.clicked() || resp.drag_started() {
            resp.request_focus();
        }

        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        self.handle_mouse(ui, rect, lane, cell_w, cell_h, &resp);
        // Apply scrollback view (no-op when an app has grabbed the mouse / offset is 0).
        // `set_scrollback` clamps to the buffer length; read the offset back so further
        // wheel deltas accumulate from the effective position.
        if let Ok(mut p) = self.parser.lock() {
            p.screen_mut().set_scrollback(self.scroll_offset);
            self.scroll_offset = p.screen().scrollback();
        }

        let focused = resp.has_focus();
        if focused {
            // Keep tab / arrows / escape flowing into the shell instead of moving egui focus.
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
            self.handle_input(ui);
        }

        self.paint_grid(ui, rect, &font, cell_w, cell_h, focused, find);
        self.scroll_bar(ui, rect, lane, cell_h);
        TerminalUiResponse {
            response: resp,
            focused,
        }
    }

    /// How far up the scrollback the view is.
    #[cfg(test)]
    pub(crate) fn rows_scrolled_up(&self) -> usize {
        self.scroll_offset
    }

    /// The bar for the scrollback. A full-screen program's screen has none, so no bar either.
    fn scroll_bar(&mut self, ui: &mut Ui, rect: Rect, lane: Rect, row_h: f32) {
        let Ok(history) = self.parser.lock().map(|mut parser| {
            let screen = parser.screen_mut();
            screen.set_scrollback(usize::MAX);
            let history = screen.scrollback();
            screen.set_scrollback(self.scroll_offset);
            history
        }) else {
            return;
        };
        let bar = Bar {
            axis: Axis::Y,
            lane,
            area: rect.union(lane),
            content: (history + usize::from(self.rows)) as f32 * row_h,
            viewport: f32::from(self.rows) * row_h,
            offset: history.saturating_sub(self.scroll_offset) as f32 * row_h,
        };
        if let Some(offset) = bar.show(ui, ui.id().with("terminal_bar")) {
            // From the bottom, in whole rows.
            self.scroll_offset = history.saturating_sub((offset / row_h).round() as usize);
            ui.ctx().request_repaint();
        }
    }

    fn handle_input(&mut self, ui: &mut Ui) {
        let app_cursor = self
            .parser
            .lock()
            .map(|p| p.screen().application_cursor())
            .unwrap_or(false);
        let events = ui.input(|i| i.events.clone());
        let mut out: Vec<u8> = Vec::new();
        for ev in events {
            match ev {
                Event::Copy => {
                    if let Some(text) = self.selected_text() {
                        ui.ctx().copy_text(text);
                        self.selection = None;
                    } else {
                        // egui-winit translates Ctrl+C into `Event::Copy`; without a selection it
                        // must retain terminal semantics and send SIGINT/ETX to the shell.
                        out.push(3);
                    }
                }
                Event::Text(t) => out.extend_from_slice(t.as_bytes()),
                Event::Paste(t) => out.extend_from_slice(t.as_bytes()),
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if modifiers.command && key == Key::F && !modifiers.shift && !modifiers.alt {
                        // Reserved for Find in Terminal; never forward Ctrl+F to the shell.
                        continue;
                    }
                    if modifiers.command && key == Key::C && self.selection.is_some() {
                        if let Some(text) = self.selected_text() {
                            ui.ctx().copy_text(text);
                        }
                        self.selection = None;
                        continue;
                    }
                    if modifiers.ctrl {
                        // Ctrl+A..Z -> control bytes 0x01..0x1A; a few common extras.
                        if let Some(b) = ctrl_byte(key) {
                            out.push(b);
                            continue;
                        }
                    }
                    if let Some(seq) = key_sequence(key, app_cursor) {
                        out.extend_from_slice(seq);
                    }
                }
                _ => {}
            }
        }
        if !out.is_empty() {
            // Typing jumps back to the live bottom and dismisses any stale selection.
            self.scroll_offset = 0;
            self.selection = None;
            self.send(&out);
        }
    }

    /// Move the local scrollback viewport by a signed line count and clamp it to the available
    /// history. Positive values reveal older output.
    fn scroll_scrollback(&mut self, lines: i64) -> bool {
        if lines == 0 {
            return false;
        }
        let previous = self.scroll_offset;
        let requested = if lines > 0 {
            previous.saturating_add(lines as usize)
        } else {
            previous.saturating_sub(lines.unsigned_abs() as usize)
        };
        if let Ok(mut parser) = self.parser.lock() {
            parser.screen_mut().set_scrollback(requested);
            self.scroll_offset = parser.screen().scrollback();
        }
        self.scroll_offset != previous
    }

    /// Forward mouse interactions: wheel + (when an app enables mouse mode) press/release/motion.
    /// When no app has grabbed the mouse, the wheel scrolls the local scrollback buffer.
    fn handle_mouse(
        &mut self,
        ui: &Ui,
        rect: Rect,
        lane: Rect,
        cell_w: f32,
        cell_h: f32,
        resp: &egui::Response,
    ) {
        let hovered = resp.hovered();
        // A press on something over the terminal, like a menu, is not the terminal's: it leaves
        // the selection alone, which the menu's items act on, and doesn't reach the program.
        let uncovered = resp.contains_pointer();
        let (mode, encoding) = {
            match self.parser.lock() {
                Ok(p) => (
                    p.screen().mouse_protocol_mode(),
                    p.screen().mouse_protocol_encoding(),
                ),
                Err(_) => return,
            }
        };

        let cols = self.cols;
        let rows = self.rows;
        let cell_at = |pos: Pos2| -> (u16, u16) {
            let col =
                (((pos.x - rect.left()) / cell_w).floor() as i32).clamp(0, cols as i32 - 1) as u16;
            let row =
                (((pos.y - rect.top()) / cell_h).floor() as i32).clamp(0, rows as i32 - 1) as u16;
            (col, row)
        };

        if mode == MMode::None {
            self.mouse.held = None;
            self.mouse.last_cell = None;

            // Update the drag first. Wheel input can arrive while `Response::hovered()` is false
            // because egui gives the active drag exclusive pointer ownership.
            let events = ui.input(|i| i.events.clone());
            for event in events {
                match event {
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        ..
                    } if (rect.contains(pos) && uncovered)
                        || self.selection.is_some_and(|s| s.dragging) =>
                    {
                        let (col, row) = cell_at(pos);
                        let point = (i64::from(row) - self.scroll_offset as i64, col);
                        if pressed {
                            self.selection = Some(TerminalSelection {
                                anchor: point,
                                focus: point,
                                dragging: true,
                                drag_origin: pos,
                                pointer: pos,
                            });
                        } else if let Some(selection) = self.selection.as_mut()
                            && selection.dragging
                        {
                            selection.focus = point;
                            selection.dragging = false;
                            selection.pointer = pos;
                        }
                    }
                    Event::PointerMoved(pos) => {
                        if let Some(selection) = self.selection.as_mut()
                            && selection.dragging
                        {
                            let (col, row) = cell_at(pos);
                            selection.focus = (i64::from(row) - self.scroll_offset as i64, col);
                            selection.pointer = pos;
                        }
                    }
                    _ => {}
                }
            }

            let dragging = self.selection.is_some_and(|selection| selection.dragging);
            if dragging
                && let Some(pos) = ui.input(|input| input.pointer.interact_pos())
                && let Some(selection) = self.selection.as_mut()
            {
                selection.pointer = pos;
            }

            let scroll_y = if hovered || dragging || ui.rect_contains_pointer(lane) {
                ui.input(|input| input.smooth_scroll_delta.y)
            } else {
                0.0
            };
            let mut lines = if scroll_y.abs() > 0.5 {
                let magnitude = ((scroll_y.abs() / cell_h).ceil() as i64).clamp(1, 6);
                if scroll_y > 0.0 {
                    magnitude
                } else {
                    -magnitude
                }
            } else {
                0
            };

            if let Some(selection) = self.selection.filter(|selection| {
                selection.dragging && selection.pointer.distance(selection.drag_origin) > 6.0
            }) {
                // Keep scrolling while the pointer is held near or beyond an edge, including when
                // it has left the window and pointer-move events become sparse.
                ui.ctx().request_repaint();
                const EDGE_ZONE: f32 = 28.0;
                const MAX_SPEED: f32 = 36.0; // lines per second at one edge-zone of depth
                let velocity = if selection.pointer.y < rect.top() + EDGE_ZONE {
                    ((rect.top() + EDGE_ZONE - selection.pointer.y) / EDGE_ZONE).clamp(0.0, 3.0)
                        * MAX_SPEED
                } else if selection.pointer.y > rect.bottom() - EDGE_ZONE {
                    -((selection.pointer.y - (rect.bottom() - EDGE_ZONE)) / EDGE_ZONE)
                        .clamp(0.0, 3.0)
                        * MAX_SPEED
                } else {
                    0.0
                };
                let dt = ui
                    .input(|input| input.stable_dt)
                    .clamp(1.0 / 240.0, 1.0 / 30.0);
                self.selection_scroll_remainder += velocity * dt;
                let edge_lines = self.selection_scroll_remainder.trunc() as i64;
                self.selection_scroll_remainder -= edge_lines as f32;
                lines += edge_lines;
            } else {
                self.selection_scroll_remainder = 0.0;
            }

            if self.scroll_scrollback(lines) {
                // Keep the moving endpoint under the pointer after the viewport changes. The
                // anchor remains tied to its original logical row, allowing selections larger than
                // the visible terminal.
                if let Some(selection) = self.selection.as_mut()
                    && selection.dragging
                {
                    let (col, row) = cell_at(selection.pointer);
                    selection.focus = (i64::from(row) - self.scroll_offset as i64, col);
                }
                ui.ctx().request_repaint();
            }
            return;
        }

        // An application has enabled terminal mouse reporting, so wheel events belong to it.
        if hovered {
            let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll_y.abs() > 0.5
                && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
            {
                let (col, row) = cell_at(pos);
                let base = if scroll_y > 0.0 { 64 } else { 65 };
                let notches = ((scroll_y.abs() / 40.0).round() as usize).clamp(1, 5);
                let mut out = Vec::new();
                for _ in 0..notches {
                    out.extend_from_slice(&encode_mouse(
                        encoding,
                        base,
                        col,
                        row,
                        true,
                        false,
                        egui::Modifiers::default(),
                    ));
                }
                self.send(&out);
            }
        }

        // A tab dragged over the terminal, and its drop there, aren't the program's either. Nor is
        // what the button does after Esc called the drag off, until it is up.
        self.mouse.drags_tab |= egui::DragAndDrop::has_any_payload(ui.ctx());
        if self.mouse.drags_tab {
            self.mouse.drags_tab = ui.input(|i| i.pointer.any_down());
            return;
        }

        // Buttons + motion.
        let events = ui.input(|i| i.events.clone());
        let mut out: Vec<u8> = Vec::new();
        for ev in events {
            match ev {
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => {
                    if !(rect.contains(pos) && uncovered) && self.mouse.held.is_none() {
                        continue;
                    }
                    let Some(base) = button_base(button) else {
                        continue;
                    };
                    let (col, row) = cell_at(pos);
                    if pressed {
                        out.extend_from_slice(&encode_mouse(
                            encoding, base, col, row, true, false, modifiers,
                        ));
                        self.mouse.held = Some(base);
                        self.mouse.last_cell = Some((col, row));
                    } else {
                        if matches!(
                            mode,
                            MMode::PressRelease | MMode::ButtonMotion | MMode::AnyMotion
                        ) {
                            out.extend_from_slice(&encode_mouse(
                                encoding, base, col, row, false, false, modifiers,
                            ));
                        }
                        self.mouse.held = None;
                    }
                }
                Event::PointerMoved(pos) => {
                    let report = match mode {
                        MMode::ButtonMotion => self.mouse.held.is_some(),
                        MMode::AnyMotion => true,
                        _ => false,
                    };
                    if !report || !rect.contains(pos) {
                        continue;
                    }
                    let cell = cell_at(pos);
                    if self.mouse.last_cell == Some(cell) {
                        continue;
                    }
                    self.mouse.last_cell = Some(cell);
                    let base = self.mouse.held.unwrap_or(3);
                    out.extend_from_slice(&encode_mouse(
                        encoding,
                        base,
                        cell.0,
                        cell.1,
                        true,
                        true,
                        egui::Modifiers::default(),
                    ));
                }
                _ => {}
            }
        }
        if !out.is_empty() {
            self.send(&out);
        }
    }

    /// Return the currently selected terminal text, if any non-whitespace characters are selected.
    pub fn selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        if selection.anchor == selection.focus {
            return None;
        }
        let (start, end) = ordered_selection(selection);
        let mut parser = self.parser.lock().ok()?;
        let screen = parser.screen_mut();
        let (rows, cols) = screen.size();
        let saved_offset = screen.scrollback();

        // Discover the oldest available logical row. vt100 exposes a clamping setter rather than
        // the scrollback length directly; restore the user's viewport before returning.
        screen.set_scrollback(usize::MAX);
        let max_offset = screen.scrollback();
        screen.set_scrollback(saved_offset);
        let first_available_row = -(max_offset as i64);
        let last_available_row = i64::from(rows.saturating_sub(1));
        let start_row = start.0.max(first_available_row);
        let end_row = end.0.min(last_available_row);
        if start_row > end_row {
            return None;
        }

        let mut output = String::new();
        for logical_row in start_row..=end_row {
            let requested_offset = logical_row.unsigned_abs() as usize;
            screen.set_scrollback(if logical_row < 0 { requested_offset } else { 0 });
            let visible_row = logical_row + screen.scrollback() as i64;
            let Ok(visible_row) = u16::try_from(visible_row) else {
                continue;
            };
            if visible_row >= rows {
                continue;
            }

            let first_col = if logical_row == start.0 { start.1 } else { 0 };
            let last_col = if logical_row == end.0 {
                end.1
            } else {
                cols.saturating_sub(1)
            };
            let mut line = String::new();
            for col in first_col..=last_col {
                let Some(cell) = screen.cell(visible_row, col) else {
                    continue;
                };
                if !cell.is_wide_continuation() {
                    line.push_str(cell.contents());
                }
            }
            output.push_str(line.trim_end());
            if logical_row != end_row {
                output.push('\n');
            }
        }
        screen.set_scrollback(saved_offset);
        (!output.trim().is_empty()).then_some(output)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_grid(
        &self,
        ui: &Ui,
        rect: Rect,
        font: &FontId,
        cell_w: f32,
        cell_h: f32,
        focused: bool,
        find: Option<TerminalFindOverlay<'_>>,
    ) {
        let painter = ui.painter_at(rect);
        let Ok(parser) = self.parser.lock() else {
            return;
        };
        let screen = parser.screen();
        let (rows, cols) = screen.size();

        let selection_rects = self
            .selection
            .filter(|s| s.anchor != s.focus)
            .map(|s| {
                let (start, end) = ordered_selection(s);
                (0..rows)
                    .filter_map(|row| {
                        let logical = i64::from(row) - self.scroll_offset as i64;
                        if logical < start.0 || logical > end.0 {
                            return None;
                        }
                        let left = if logical == start.0 { start.1 } else { 0 };
                        let right = if logical == end.0 {
                            end.1.saturating_add(1).min(cols)
                        } else {
                            cols
                        };
                        (right > left).then(|| {
                            Rect::from_min_max(
                                rect.left_top()
                                    + egui::vec2(left as f32 * cell_w, row as f32 * cell_h),
                                rect.left_top()
                                    + egui::vec2(right as f32 * cell_w, (row + 1) as f32 * cell_h),
                            )
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // Draw after ANSI backgrounds but before text, at exact terminal cell heights.
        let backgrounds_slot = painter.add(egui::Shape::Noop);
        let mut backgrounds = Vec::new();
        if let Some(overlay) = find {
            let subtle_fill = theme::c_accent().linear_multiply(0.22);
            let active_fill = theme::c_accent().linear_multiply(0.48);
            let active_stroke = Stroke::new(1.0, theme::c_accent());
            for (idx, m) in overlay.matches.iter().enumerate() {
                let visible_row = m.logical_row + self.scroll_offset as i64;
                if visible_row < 0 || visible_row >= i64::from(rows) {
                    continue;
                }
                let left = m.col_start.min(cols);
                let right = m.col_end.min(cols);
                if right <= left {
                    continue;
                }
                let match_rect = Rect::from_min_max(
                    rect.left_top() + egui::vec2(left as f32 * cell_w, visible_row as f32 * cell_h),
                    rect.left_top()
                        + egui::vec2(right as f32 * cell_w, (visible_row + 1) as f32 * cell_h),
                );
                if overlay.active_match == Some(idx) {
                    painter.rect_filled(match_rect, 2.0, active_fill);
                    painter.rect_stroke(match_rect, 2.0, active_stroke, egui::StrokeKind::Inside);
                } else {
                    painter.rect_filled(match_rect, 2.0, subtle_fill);
                }
            }
        }
        crate::ui::text_selection::paint_selection(
            &painter,
            &selection_rects,
            theme::editor_selection_fill(),
        );
        for row in 0..rows {
            let y = rect.top() + row as f32 * cell_h;
            // Build the row as runs of identical styling for fewer galleys.
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;
            let mut col = 0u16;
            while col < cols {
                let Some(cell) = screen.cell(row, col) else {
                    break;
                };
                if cell.is_wide_continuation() {
                    col += 1;
                    continue;
                }
                let s = cell.contents();
                let s = if s.is_empty() { " " } else { s };
                let mut fg = vt_color(cell.fgcolor(), true);
                let mut bg = vt_color(cell.bgcolor(), false);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if let Some(bg) = bg {
                    let width = if cell.is_wide() { 2.0 } else { 1.0 };
                    backgrounds.push(egui::Shape::rect_filled(
                        Rect::from_min_size(
                            egui::pos2(rect.left() + col as f32 * cell_w, y),
                            egui::vec2(cell_w * width, cell_h),
                        ),
                        0.0,
                        bg,
                    ));
                }
                let fmt = TextFormat {
                    font_id: font.clone(),
                    color: fg.unwrap_or_else(theme::c_text),
                    background: Color32::TRANSPARENT,
                    italics: cell.italic(),
                    underline: if cell.underline() {
                        Stroke::new(1.0, fg.unwrap_or_else(theme::c_text))
                    } else {
                        Stroke::NONE
                    },
                    ..Default::default()
                };
                job.append(s, 0.0, fmt);
                col += 1;
            }
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            painter.galley(egui::pos2(rect.left(), y), galley, theme::c_text());
        }

        painter.set(backgrounds_slot, egui::Shape::Vec(backgrounds));

        // Cursor block.
        if !screen.hide_cursor() {
            let (crow, ccol) = screen.cursor_position();
            let cx = rect.left() + ccol as f32 * cell_w;
            let cy = rect.top() + crow as f32 * cell_h;
            let cursor_rect = Rect::from_min_size(egui::pos2(cx, cy), egui::vec2(cell_w, cell_h));
            if focused {
                painter.rect_filled(cursor_rect, 0.0, theme::c_accent().linear_multiply(0.55));
            } else {
                painter.rect_stroke(
                    cursor_rect,
                    0.0,
                    Stroke::new(1.0, theme::c_accent()),
                    egui::StrokeKind::Middle,
                );
            }
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) mod test_support;
#[cfg(all(test, unix))]
mod tests;

/// An agent's end of its command's terminal: ACP owns the process lifecycle, and the output and
/// exit status outlive the [`TerminalSession`] that shows them.
#[derive(Clone)]
pub(crate) struct TerminalProcess {
    output: Arc<Mutex<Vec<u8>>>,
    truncated: Arc<AtomicBool>,
    limit: usize,
    exit: Arc<Mutex<Option<serde_json::Value>>>,
    killer: Arc<Mutex<Option<Box<dyn portable_pty::ChildKiller + Send + Sync>>>>,
}

impl std::fmt::Debug for TerminalProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalProcess").finish_non_exhaustive()
    }
}

impl TerminalProcess {
    fn new(limit: usize) -> Self {
        Self {
            output: Arc::default(),
            truncated: Arc::default(),
            limit,
            exit: Arc::default(),
            killer: Arc::default(),
        }
    }

    fn append(&self, bytes: &[u8]) {
        let mut output = self.output.lock().unwrap_or_else(|e| e.into_inner());
        output.extend_from_slice(bytes);
        if output.len() > self.limit {
            let mut remove = output.len() - self.limit;
            while remove < output.len() && output[remove] & 0xc0 == 0x80 {
                remove += 1;
            }
            output.drain(..remove);
            self.truncated.store(true, Ordering::SeqCst);
        }
    }

    pub(crate) fn output(&self) -> serde_json::Value {
        let bytes = self.output.lock().unwrap_or_else(|e| e.into_inner());
        let mut result = serde_json::json!({
            "output": String::from_utf8_lossy(&bytes),
            "truncated": self.truncated.load(Ordering::SeqCst),
        });
        if let Some(exit) = self.exit_status() {
            result["exitStatus"] = exit;
        }
        result
    }

    pub(crate) fn exit_status(&self) -> Option<serde_json::Value> {
        self.exit.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn kill(&self) -> Result<(), String> {
        if self.exit_status().is_some() {
            return Ok(());
        }
        if let Some(killer) = self
            .killer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            killer.kill().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct PendingTerminal(pub(crate) Arc<Mutex<Option<TerminalSession>>>);

impl std::fmt::Debug for PendingTerminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingTerminal").finish_non_exhaustive()
    }
}

/// Ends what runs in the terminal. An agent's command is killed, and its output still read to the
/// end. An ordinary terminal hangs up, as when a terminal window closes: its pty closes, and the
/// system hangs up the shell and the program in the foreground. So no pid is signalled, which
/// could be another process's by now.
impl Drop for TerminalSession {
    fn drop(&mut self) {
        if let Some(process) = &self.process {
            let _ = process.kill();
            return;
        }
        let mut master = self.master.lock().unwrap_or_else(|e| e.into_inner());
        let master = master.take();
        // Closing a ConPTY can wait for what runs in it, so not on the UI thread.
        #[cfg(windows)]
        let _ = std::thread::Builder::new()
            .name("oxi-pty-closer".to_string())
            .spawn(move || drop(master));
        // The reader thread lets go of the pty once `_reading` is dropped.
        #[cfg(not(windows))]
        drop(master);
    }
}

/// Another handle on a pty, to read or write it. `portable_pty`'s own writer types a newline
/// when dropped, which could run a command left at the prompt.
#[cfg(unix)]
fn pty_file(master: &(dyn MasterPty + Send)) -> std::io::Result<std::fs::File> {
    let fd = master.as_raw_fd().ok_or(std::io::ErrorKind::Unsupported)?;
    // SAFETY: `master` owns the descriptor and outlives this borrow of it.
    let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
    Ok(fd.try_clone_to_owned()?.into())
}

/// Reads a pty until its shell exits or the session is dropped.
#[cfg(unix)]
struct PtyReader {
    pty: std::fs::File,
    /// The other end of [`TerminalSession::_reading`], which nothing is written to: it is
    /// readable once that end is dropped. `None` reads until the shell exits.
    stopped: Option<UnixStream>,
}

#[cfg(unix)]
impl Read for PtyReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::os::fd::AsRawFd as _;
        if let Some(stopped) = &self.stopped {
            let wait_for = |fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let mut fds = [
                wait_for(self.pty.as_raw_fd()),
                wait_for(stopped.as_raw_fd()),
            ];
            // SAFETY: `fds` is an array of two that outlives the call, and both are open.
            while unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
            if fds[1].revents != 0 {
                return Ok(0);
            }
        }
        self.pty.read(buf)
    }
}

fn request_repaint(ctx: &Mutex<egui::Context>) {
    let ctx = ctx.lock().unwrap_or_else(|e| e.into_inner()).clone();
    ctx.request_repaint();
}

/// The pty's foreground process group.
#[cfg(unix)]
fn foreground_group(master: &Mutex<PtyMaster>) -> Option<i32> {
    let master = master.lock().unwrap_or_else(|e| e.into_inner());
    master.as_ref()?.process_group_leader()
}

/// Whether the pty's foreground is a program rather than the shell `shell_pid` at its prompt.
#[cfg(unix)]
fn runs_job(master: &Mutex<PtyMaster>, shell_pid: Option<u32>) -> bool {
    match (foreground_group(master), shell_pid) {
        (Some(group), Some(shell)) => group as u32 != shell,
        _ => true,
    }
}

/// Repaints when a program starts or ends in a shell (its pty and pid) without printing
/// anything, since only output repaints otherwise. It compares with `seen`, which
/// [`TerminalSession::shows_running`] updates too, so an unchanged terminal never repaints. Ends
/// with the shell or its session.
#[cfg(unix)]
fn watch_jobs(
    ctx: egui::Context,
    (master, shell_pid): (Weak<Mutex<PtyMaster>>, Option<u32>),
    exited: Arc<AtomicBool>,
    seen: Arc<AtomicBool>,
) {
    let Ok(runtime) = crate::runtime::runtime() else {
        return;
    };
    runtime.spawn(async move {
        while !exited.load(Ordering::SeqCst) {
            let Some(master) = master.upgrade() else {
                return;
            };
            let running = runs_job(&master, shell_pid);
            drop(master);
            if seen.swap(running, Ordering::SeqCst) != running {
                ctx.request_repaint();
            }
            tokio::time::sleep(JOB_CHECK_INTERVAL).await;
        }
    });
}

/// What an ordinary terminal runs, and its name: the user's login shell.
///
/// In test builds a plain `sh` that reads none of the user's startup files. Those can take minutes,
/// and a test that stops the shell while pyenv holds its lock leaves the lock behind, which then
/// holds up every shell the user opens.
#[cfg(not(windows))]
fn local_shell() -> (CommandBuilder, Option<String>) {
    if cfg!(test) {
        let mut sh = CommandBuilder::new("/bin/sh");
        sh.env_remove("ENV");
        // Nor does it write to the user's history.
        sh.env("HISTFILE", "");
        return (sh, Some("sh".to_string()));
    }
    (
        CommandBuilder::new_default_prog(),
        default_unix_shell_name(),
    )
}

/// What an ordinary terminal in an SSH worktree runs, still without its arguments: `ssh`.
///
/// In test builds something that connects nowhere and shows what is typed, until Ctrl+D.
fn remote_shell() -> CommandBuilder {
    if cfg!(all(test, unix)) {
        let mut cat = CommandBuilder::new("/bin/sh");
        cat.args(["-c", "exec cat", "ssh"]);
        return cat;
    }
    CommandBuilder::new("ssh")
}

/// Short basename of `$SHELL` on Unix (e.g. `/bin/zsh` -> `zsh`).
#[cfg(not(windows))]
fn default_unix_shell_name() -> Option<String> {
    let raw = std::env::var("SHELL").ok()?;
    normalize_process_name(&raw)
}

/// Query the short executable name for a foreground process group leader on Linux directly
/// via `/proc/{pgid}/comm` (microseconds, no fork/exec).
#[cfg(target_os = "linux")]
fn query_unix_process_name_fast(pgid: i32) -> Option<String> {
    if pgid <= 0 {
        return None;
    }
    let comm = std::fs::read_to_string(format!("/proc/{pgid}/comm")).ok()?;
    normalize_process_name(&comm)
}

/// Query the short executable name for a foreground process group leader on macOS via
/// `libc::proc_name` (single kernel syscall, no fork/exec).
#[cfg(target_os = "macos")]
fn query_unix_process_name_fast(pgid: i32) -> Option<String> {
    if pgid <= 0 {
        return None;
    }
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is valid for `buf.len()` writable bytes and `proc_name` writes at most
    // `buffersize` bytes, returning the number of bytes written (<= 0 on error).
    let len = unsafe {
        libc::proc_name(
            pgid as libc::c_int,
            buf.as_mut_ptr().cast::<libc::c_void>(),
            buf.len() as u32,
        )
    };
    if len <= 0 {
        return None;
    }
    let bytes = &buf[..(len as usize).min(buf.len())];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..end]);
    normalize_process_name(&text)
}

/// Fallback lookup for other Unix platforms (called strictly on a background thread, never on
/// the UI thread).
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn query_unix_process_name_ps(pgid: i32) -> Option<String> {
    if pgid <= 0 {
        return None;
    }
    let output = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pgid.to_string()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    normalize_process_name(&text)
}

fn normalize_process_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('-');
    if trimmed.is_empty() {
        return None;
    }
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).trim();
    if base.is_empty() {
        return None;
    }
    Some(truncate_title(base, 24))
}

/// Condense a vt100 OSC title into a concise tab label (<= 24 chars).
fn concise_osc_title(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip common `user@host: path` prefixes emitted by interactive shells.
    let without_host = if let Some((prefix, rest)) = trimmed.split_once(':') {
        if prefix.contains('@') && !prefix.contains(' ') && !rest.trim().is_empty() {
            rest.trim()
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    // Condense standalone paths to their tail segment, preserving `/` and `~`.
    let candidate = if !without_host.contains(' ')
        && (without_host.contains('/') || without_host.contains('\\'))
    {
        let cleaned = without_host.trim_end_matches(['/', '\\']);
        if cleaned.is_empty() {
            "/"
        } else {
            cleaned
                .rsplit(['/', '\\'])
                .next()
                .filter(|seg| !seg.is_empty())
                .unwrap_or(without_host)
        }
    } else {
        without_host
    };
    let candidate = candidate.trim();
    if candidate.is_empty() {
        return None;
    }
    Some(truncate_title(candidate, 24))
}

fn truncate_title(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        let mut out: String = taken.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    } else {
        taken
    }
}

/// Resolve the display title with priority:
/// agent label > concise OSC title > foreground process > shell name > `Shell {n}`.
pub(crate) fn format_display_title(
    osc_title: Option<&str>,
    fg_process: Option<&str>,
    shell_name: Option<&str>,
    is_agent: bool,
    fallback_index: usize,
) -> String {
    known_display_title(osc_title, fg_process, shell_name, is_agent).unwrap_or_else(|| {
        let kind = if is_agent { "Agent" } else { "Shell" };
        format!("{kind} {}", fallback_index + 1)
    })
}

/// [`format_display_title`] without its numbered fallback.
fn known_display_title(
    osc_title: Option<&str>,
    fg_process: Option<&str>,
    shell_name: Option<&str>,
    is_agent: bool,
) -> Option<String> {
    if is_agent {
        return None;
    }
    osc_title
        .and_then(concise_osc_title)
        .or_else(|| fg_process.and_then(normalize_process_name))
        .or_else(|| shell_name.and_then(normalize_process_name))
}

fn read_screen_row(screen: &vt100::Screen, visible_row: u16, cols: u16) -> String {
    let mut line = String::new();
    for col in 0..cols {
        let Some(cell) = screen.cell(visible_row, col) else {
            continue;
        };
        if !cell.is_wide_continuation() {
            let contents = cell.contents();
            line.push_str(if contents.is_empty() { " " } else { contents });
        }
    }
    line.trim_end().to_string()
}

/// Extract up to `max_lines` of the most recent output across scrollback + live rows,
/// skipping empty rows below the prompt and trimming leading/trailing blank lines.
pub(crate) fn extract_recent_output(
    screen: &mut vt100::Screen,
    max_lines: usize,
) -> Option<String> {
    if max_lines == 0 {
        return None;
    }
    let (rows, cols) = screen.size();
    if rows == 0 || cols == 0 {
        return None;
    }
    let saved_offset = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    let max_offset = screen.scrollback();

    let min_logical = -(max_offset as i64);
    let mut chunk_end_logical = i64::from(rows) - 1;
    let mut found_non_empty = false;
    let mut collected_rev: Vec<String> = Vec::new();

    while chunk_end_logical >= min_logical && collected_rev.len() < max_lines {
        let requested_offset = (i64::from(rows) - 1 - chunk_end_logical).max(0) as usize;
        screen.set_scrollback(requested_offset);
        let actual_offset = screen.scrollback() as i64;
        let mut lowest_processed: Option<i64> = None;

        for visible_row in (0..rows).rev() {
            let logical_row = i64::from(visible_row) - actual_offset;
            if logical_row > chunk_end_logical || logical_row < min_logical {
                continue;
            }
            lowest_processed = Some(logical_row);
            let line = read_screen_row(screen, visible_row, cols);
            if !found_non_empty {
                if line.trim().is_empty() {
                    continue;
                }
                found_non_empty = true;
            }
            collected_rev.push(line);
            if collected_rev.len() >= max_lines {
                break;
            }
        }
        match lowest_processed {
            Some(lowest) if lowest <= chunk_end_logical => {
                chunk_end_logical = lowest - 1;
            }
            _ => break,
        }
    }
    screen.set_scrollback(saved_offset);

    collected_rev.reverse();
    let mut slice = collected_rev.as_slice();
    while slice.first().is_some_and(|line| line.trim().is_empty()) {
        slice = &slice[1..];
    }
    while slice.last().is_some_and(|line| line.trim().is_empty()) {
        slice = &slice[..slice.len() - 1];
    }
    if slice.is_empty() {
        return None;
    }
    Some(slice.join("\n"))
}

/// Resizes `screen`. `Screen::set_size` alone cuts the rows that no longer fit off the bottom, where
/// the newest output and the prompt are, so first the rows above them move into the scrollback, as
/// far as the cursor needs. Returns how many did. The alternate screen has no scrollback, and its
/// program redraws it.
fn set_screen_size(screen: &mut vt100::Screen, rows: u16, cols: u16) -> u16 {
    let (cursor_row, _) = screen.cursor_position();
    let mut excess = (cursor_row + 1).saturating_sub(rows);
    if screen.alternate_screen() {
        excess = 0;
    }
    if excess > 0 {
        // Only a parser can scroll a screen. The terminal's own may be halfway through a sequence.
        let (old_rows, old_cols) = screen.size();
        let mut scroller = vt100::Parser::new(old_rows, old_cols, 0);
        std::mem::swap(scroller.screen_mut(), screen);
        // Scroll up, and the cursor with it.
        scroller.process(format!("\x1b[{excess}S\x1b[{excess}A").as_bytes());
        std::mem::swap(scroller.screen_mut(), screen);
    }
    screen.set_size(rows, cols);
    excess
}

/// Feeds a program's output to `parser`, and counts the rows that scroll off the screen. The
/// length of the scrollback doesn't tell: once it is full, it stays the same.
fn process_output(parser: &mut vt100::Parser<TerminalCallbacks>, output: &[u8]) {
    let screen = parser.screen_mut();
    let was_alternate = screen.alternate_screen();
    let view = screen.scrollback();
    // vt100 moves a view that is scrolled back along with its rows. One that is a row back shows
    // how many scrolled off, unless there was none to go back to.
    screen.set_scrollback(1);
    let from = screen.scrollback();
    parser.process(output);
    let screen = parser.screen_mut();
    if was_alternate || screen.alternate_screen() {
        // It has no scrollback, and each screen has a view of its own.
        return;
    }
    if from == 0 {
        screen.set_scrollback(usize::MAX);
    }
    let scrolled = screen.scrollback().saturating_sub(from);
    screen.set_scrollback(if view == 0 { 0 } else { view + scrolled });
    parser.callbacks_mut().scrolled_rows += scrolled as u64;
}

/// Case-insensitively scan all scrollback + live rows for `query`, ordered oldest to newest.
pub(crate) fn scan_screen_matches(
    screen: &mut vt100::Screen,
    query: &str,
) -> Vec<TerminalFindMatch> {
    let needle = query.to_lowercase();
    let (rows, cols) = screen.size();
    if needle.is_empty() || rows == 0 || cols == 0 {
        return Vec::new();
    }
    let saved_offset = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    let max_offset = screen.scrollback();

    let mut matches = Vec::new();
    let mut next_logical = -(max_offset as i64);
    let end_logical = i64::from(rows) - 1;
    let mut lower_line = String::new();
    let mut byte_spans: Vec<(u16, u16)> = Vec::new();

    while next_logical <= end_logical {
        let offset = if next_logical < 0 {
            (-next_logical) as usize
        } else {
            0
        };
        screen.set_scrollback(offset);
        let actual_offset = screen.scrollback() as i64;
        let prev_next = next_logical;

        for visible_row in 0..rows {
            let logical_row = i64::from(visible_row) - actual_offset;
            if logical_row < next_logical {
                continue;
            }
            next_logical = logical_row + 1;

            let Some(last_non_empty_col) = (0..cols).rev().find(|&col| {
                screen
                    .cell(visible_row, col)
                    .is_some_and(|c| !c.contents().is_empty())
            }) else {
                continue;
            };

            lower_line.clear();
            byte_spans.clear();
            for col in 0..=last_non_empty_col {
                let Some(cell) = screen.cell(visible_row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let width: u16 = if cell.is_wide() { 2 } else { 1 };
                let end_col = col.saturating_add(width);
                let contents = cell.contents();
                let s = if contents.is_empty() { " " } else { contents };
                for ch in s.chars() {
                    for lc in ch.to_lowercase() {
                        let before = lower_line.len();
                        lower_line.push(lc);
                        for _ in before..lower_line.len() {
                            byte_spans.push((col, end_col));
                        }
                    }
                }
            }

            let mut search_from = 0;
            while let Some(rel) = lower_line[search_from..].find(&needle) {
                let start = search_from + rel;
                let end = start + needle.len();
                if start < byte_spans.len() && end > start && end <= byte_spans.len() {
                    matches.push(TerminalFindMatch {
                        logical_row,
                        col_start: byte_spans[start].0,
                        col_end: byte_spans[end - 1].1,
                    });
                }
                search_from = end;
            }
        }
        if next_logical == prev_next {
            break;
        }
    }

    screen.set_scrollback(saved_offset);
    matches
}

/// Compute the target `scroll_offset` that keeps `logical_row` visible in a `rows`-tall viewport.
/// If already visible at `current_offset`, returns `current_offset`; otherwise centers the row.
pub(crate) fn scroll_offset_for_logical_row(
    logical_row: i64,
    rows: u16,
    max_scrollback: usize,
    current_offset: usize,
) -> usize {
    let clamped_current = current_offset.min(max_scrollback);
    let vis_top = -(clamped_current as i64);
    let vis_bot = i64::from(rows.saturating_sub(1)) - (clamped_current as i64);
    if logical_row >= vis_top && logical_row <= vis_bot {
        return clamped_current;
    }
    let desired = (i64::from(rows) / 2) - logical_row;
    desired.clamp(0, max_scrollback as i64) as usize
}

#[cfg(test)]
mod acp_process_tests;

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn find_scans_scrollback_and_visible_rows_case_insensitively() {
        let mut parser = vt100::Parser::new(4, 30, 100);
        // Push 6 lines into a 4-row screen so lines 1..=3 scroll into scrollback.
        parser.process(
            b"line1 Error: boom\r\nline2 ok\r\nline3 ERROR here and error!\r\nline4 ok\r\nline5 ok\r\nline6 error tail",
        );
        // Set a non-zero scrollback before scanning to verify it is preserved.
        parser.screen_mut().set_scrollback(1);
        let matches = scan_screen_matches(parser.screen_mut(), "ERROR");
        assert_eq!(parser.screen().scrollback(), 1);
        assert_eq!(
            matches,
            vec![
                TerminalFindMatch {
                    logical_row: -2,
                    col_start: 6,
                    col_end: 11,
                },
                TerminalFindMatch {
                    logical_row: 0,
                    col_start: 6,
                    col_end: 11,
                },
                TerminalFindMatch {
                    logical_row: 0,
                    col_start: 21,
                    col_end: 26,
                },
                TerminalFindMatch {
                    logical_row: 3,
                    col_start: 6,
                    col_end: 11,
                },
            ]
        );
        assert!(scan_screen_matches(parser.screen_mut(), "").is_empty());
    }

    #[test]
    fn a_shorter_screen_scrolls_its_newest_rows_up_instead_of_dropping_them() {
        let text = |screen: &mut vt100::Screen| extract_recent_output(screen, 10);
        let mut parser = vt100::Parser::new(5, 20, 100);
        parser.process(b"one\r\ntwo\r\nthree\r\nfour\r\n$ \x1b[3");

        assert_eq!(set_screen_size(parser.screen_mut(), 3, 20), 2);

        let all = Some("one\ntwo\nthree\nfour\n$");
        assert_eq!(text(parser.screen_mut()).as_deref(), all);
        assert_eq!(parser.screen().contents(), "three\nfour\n$ ");
        assert_eq!(parser.screen().cursor_position(), (2, 2));
        // The rest of a sequence that was cut in two.
        parser.process(b"1mred");
        assert_eq!(parser.screen().contents(), "three\nfour\n$ red");

        // Growing adds rows below, which shrinking again takes away.
        assert_eq!(set_screen_size(parser.screen_mut(), 5, 20), 0);
        assert_eq!(set_screen_size(parser.screen_mut(), 3, 20), 0);
        assert_eq!(parser.screen().contents(), "three\nfour\n$ red");

        // A full-screen program redraws itself.
        parser.process(b"\x1b[?1049h\x1b[1;1Htop\x1b[3;1Hstatus");
        assert_eq!(set_screen_size(parser.screen_mut(), 2, 20), 0);
        assert_eq!(parser.screen().contents(), "top");
    }

    #[test]
    fn rows_that_scroll_off_are_counted_before_and_after_the_scrollback_is_full() {
        let callbacks = TerminalCallbacks::default();
        let mut parser = vt100::Parser::new_with_callbacks(3, 20, 4, callbacks);
        let mut scrolled = |output: &[u8]| {
            let before = parser.callbacks().scrolled_rows;
            process_output(&mut parser, output);
            (
                parser.callbacks().scrolled_rows - before,
                parser.screen().scrollback(),
            )
        };

        assert_eq!(scrolled(b"1\r\n2\r\n3"), (0, 0));
        assert_eq!(scrolled(b"\r\n4\r\n5"), (2, 0));
        assert_eq!(scrolled(b"\r\n6\r\n7"), (2, 0), "now 4, full");
        assert_eq!(scrolled(b"\r\n8\r\n9\r\n10"), (3, 0));
        assert_eq!(scrolled(b"\x1b[?1049h\r\n\r\n\r\n\r\n"), (0, 0));
        assert_eq!(scrolled(b"\r\nstatus\x1b[?1049l"), (0, 0));
        assert_eq!(scrolled(b"\r\n11"), (1, 0));

        // A view that is scrolled back stays on its rows.
        parser.screen_mut().set_scrollback(2);
        process_output(&mut parser, b"\r\n12");
        assert_eq!(parser.screen().scrollback(), 3);
    }

    #[test]
    fn scroll_offset_centers_offscreen_matches_and_preserves_visible_ones() {
        // 24-row screen with 100 lines of scrollback.
        // Visible at offset 0: rows 0..=23.
        assert_eq!(scroll_offset_for_logical_row(5, 24, 100, 0), 0);
        // Match at logical_row -50 should center at visible row 12 => offset = 12 - (-50) = 62.
        assert_eq!(scroll_offset_for_logical_row(-50, 24, 100, 0), 62);
        // Already visible at offset 62 (covers -62..=-39).
        assert_eq!(scroll_offset_for_logical_row(-45, 24, 100, 62), 62);
        // Oldest scrollback line clamps to max_scrollback.
        assert_eq!(scroll_offset_for_logical_row(-100, 24, 100, 0), 100);
        // Live bottom row clamps to 0.
        assert_eq!(scroll_offset_for_logical_row(22, 24, 100, 80), 0);
    }

    #[test]
    fn recent_output_snippet_trims_and_respects_max_lines() {
        let mut parser = vt100::Parser::new(6, 40, 50);
        // Empty screen returns None.
        assert_eq!(extract_recent_output(parser.screen_mut(), 40), None);

        // Write lines with indentation and trailing spaces, leaving trailing empty rows below.
        parser.process(b"first line   \r\n  indented line  \r\n\r\nlast line   ");
        assert_eq!(
            extract_recent_output(parser.screen_mut(), 40).as_deref(),
            Some("first line\n  indented line\n\nlast line")
        );
        // Cap to last 2 lines (drops leading blank line from window too).
        assert_eq!(
            extract_recent_output(parser.screen_mut(), 2).as_deref(),
            Some("last line")
        );

        // Scroll past viewport and verify scrollback lines are included.
        let mut big = vt100::Parser::new(3, 30, 50);
        big.process(b"r1\r\nr2\r\nr3\r\nr4\r\nr5");
        big.screen_mut().set_scrollback(2);
        assert_eq!(
            extract_recent_output(big.screen_mut(), 4).as_deref(),
            Some("r2\nr3\nr4\nr5")
        );
        // Scrollback offset must be preserved.
        assert_eq!(big.screen().scrollback(), 2);
    }

    #[test]
    fn display_title_priority_and_osc_condensing() {
        // The OSC title wins over the foreground process.
        assert_eq!(
            format_display_title(
                Some("manu@macbook: /Users/manu/code/oxi"),
                Some("cargo"),
                Some("zsh"),
                false,
                0,
            ),
            "oxi"
        );
        // Long OSC title is capped cleanly at 24 chars with ellipsis.
        let long = format_display_title(
            Some("cargo test --workspace --all-targets --nocapture"),
            None,
            Some("zsh"),
            false,
            0,
        );
        assert_eq!(long.chars().count(), 24);
        assert!(long.ends_with('…'));

        // Without OSC title, foreground process wins over shell name.
        assert_eq!(
            format_display_title(Some(""), Some("/usr/bin/cargo"), Some("zsh"), false, 0),
            "cargo"
        );
        // Without fg process, shell name wins over generic fallback.
        assert_eq!(
            format_display_title(None, None, Some("/bin/zsh"), false, 0),
            "zsh"
        );
        // When nothing is known, fall back to `Shell {n}`.
        assert_eq!(format_display_title(None, None, None, false, 2), "Shell 3");
        // An agent's terminal is `Agent {n}`, whatever its title.
        assert_eq!(
            format_display_title(Some("ignored"), None, None, true, 1),
            "Agent 2"
        );
    }

    #[test]
    fn osc_callbacks_capture_window_title_sequences() {
        let mut parser = vt100::Parser::new_with_callbacks(4, 30, 10, TerminalCallbacks::default());
        assert_eq!(parser.callbacks().window_title, None);
        parser.process(b"\x1b]2;manu@host: ~/code/oxi\x07");
        assert_eq!(
            parser.callbacks().window_title.as_deref(),
            Some("manu@host: ~/code/oxi")
        );
        assert_eq!(
            format_display_title(
                parser.callbacks().window_title.as_deref(),
                None,
                Some("zsh"),
                false,
                0,
            ),
            "oxi"
        );
        parser.process(b"\x1b]0;cargo test\x07");
        assert_eq!(
            parser.callbacks().window_title.as_deref(),
            Some("cargo test")
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn fast_unix_process_name_reads_current_pid_without_spawning_ps() {
        let name = query_unix_process_name_fast(std::process::id() as i32);
        assert!(
            name.as_deref().is_some_and(|n| !n.is_empty()),
            "expected non-empty process name for current pid, got {name:?}"
        );
        assert_eq!(query_unix_process_name_fast(0), None);
        assert_eq!(query_unix_process_name_fast(-1), None);
    }
}
