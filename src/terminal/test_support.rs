//! Terminals for the tests of what shows them.

use std::time::{Duration, Instant};

use eframe::egui;
use portable_pty::CommandBuilder;

use super::TerminalSession;

/// What `spawn` starts. macOS now and then refuses a pty while other tests open theirs ("openpty: …
/// code: -6"), so it is tried again.
#[track_caller]
pub(crate) fn start<T>(mut spawn: impl FnMut() -> Result<T, String>) -> T {
    for _ in 0..20 {
        if let Ok(started) = spawn() {
            return started;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    spawn().expect("the terminal starts")
}

/// A terminal running the shell command `run`, as an agent's.
pub(crate) fn running(run: &str) -> TerminalSession {
    let mut program = CommandBuilder::new("sh");
    program.args(["-c", run]);
    let ctx = egui::Context::default();
    start(|| TerminalSession::spawn_command(&ctx, program.clone(), 1024)).0
}

/// A terminal that has printed `text` (a `printf` format) and then shows every byte it gets: Ctrl+L
/// as `^L`.
pub(crate) fn echoing(text: &str) -> TerminalSession {
    let terminal = running(&format!("stty raw -echo; printf '{text}'; exec cat -uv"));
    let mut lines = text.rsplit("\\n").map(|line| line.trim_end_matches("\\r"));
    let last = lines.find(|line| !line.is_empty()).unwrap();
    wait_for(&terminal, last);
    terminal
}

/// What `terminal` shows, scrollback included.
pub(crate) fn shown(terminal: &TerminalSession) -> String {
    terminal
        .recent_output_snippet(usize::MAX)
        .unwrap_or_default()
}

/// Waits until `terminal` shows `text`.
#[track_caller]
pub(crate) fn wait_for(terminal: &TerminalSession, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !shown(terminal).contains(text) {
        assert!(Instant::now() < deadline, "{text} never showed");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A shell that starts the shell command `program` in the background, runs `then` and exits. The
/// program outlives it and keeps the terminal open.
pub(crate) fn shell_that_leaves(program: &str, then: &str) -> CommandBuilder {
    // macOS takes a terminal from every program once the shell that controls it exits. Dash doesn't
    // make itself that shell, as bash does there.
    let dash = cfg!(target_os = "macos");
    let mut sh = CommandBuilder::new(if dash { "/bin/dash" } else { "/bin/sh" });
    sh.set_controlling_tty(!dash);
    // Elsewhere the program is only told to hang up.
    let run = format!("trap '' HUP; /bin/sh -c \"$0\" & {then}");
    sh.args(["-c", &run, program]);
    sh.env_remove("ENV");
    sh
}
