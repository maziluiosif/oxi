//! The dot on a terminal tab while a program runs in it.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use super::*;
use crate::terminal::{TerminalProcess, TerminalSession};

/// What the dot is called.
const DOT: &str = "Program running";

/// The strip of a worktree with a terminal tab behind a chat: the terminal itself isn't drawn.
fn window_with_background_terminal() -> (Harness<'static, OxiApp>, TabId) {
    let mut app = app(1);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    app.select_session_in_workspace(0, 0);
    let mut window = Harness::builder()
        .with_size(egui::vec2(700.0, 200.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_focused_tab_strip(ui),
            },
            app,
        );
    window.run_steps(3);
    assert_eq!(window.state().terminal_tab_in_front(), None);
    (window, tab)
}

/// Puts `session` in terminal tab `tab` and names the tab "build".
fn put(window: &mut Harness<'_, OxiApp>, tab: TabId, session: TerminalSession) {
    let app = window.state_mut();
    let root = app.layout_root(0);
    app.terminal_tabs.insert_for_test(&root, tab, session);
    app.layouts.store.set_terminal_name(&root, tab, "build");
}

/// A command an agent runs in a terminal, for 30 seconds.
fn agents_command(ctx: &egui::Context) -> (TerminalSession, TerminalProcess) {
    let args: &[&str] = if cfg!(windows) {
        &["ping", "-n", "30", "127.0.0.1"]
    } else {
        &["sleep", "30"]
    };
    let mut command = portable_pty::CommandBuilder::new(args[0]);
    command.args(&args[1..]);
    TerminalSession::spawn_command(ctx, command, 1024).expect("the command starts")
}

/// Waits until `window` is asked to draw again, without drawing it.
#[cfg(unix)]
fn asked_to_repaint(window: &Harness<'_, OxiApp>, within: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + within;
    while std::time::Instant::now() < deadline {
        if window.ctx.has_requested_repaint() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

const LONG: std::time::Duration = std::time::Duration::from_secs(10);

/// How often a silent terminal is looked at.
#[cfg(unix)]
const JOB_CHECK: std::time::Duration = std::time::Duration::from_millis(500);

#[test]
fn an_agents_terminal_shows_the_dot_until_its_command_ends_on_every_platform() {
    let (mut window, tab) = window_with_background_terminal();
    assert!(window.query_by_label(DOT).is_none(), "no shell yet");
    let (session, command) = agents_command(&window.ctx);
    put(&mut window, tab, session);
    window.run_steps(2);

    assert!(window.query_by_label(DOT).is_some());
    assert!(window.query_by_label("build, program running").is_some());

    command.kill().unwrap();
    let deadline = std::time::Instant::now() + LONG;
    while window.state().terminal_tab_running(0, tab) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    window.run_steps(2);
    assert!(window.query_by_label(DOT).is_none());
    assert!(window.query_by_label("build (exited)").is_some());
}

/// A shell that prints and reads nothing: at [`Self::go_on`] it starts a program, at the next
/// the program ends, and at the third the shell exits.
#[cfg(unix)]
struct SilentShell {
    /// What the shell and its program wait on.
    gate: std::fs::File,
    path: PathBuf,
}

#[cfg(unix)]
impl SilentShell {
    fn start(ctx: &egui::Context) -> (Self, TerminalSession) {
        use std::os::unix::ffi::OsStrExt as _;
        let path = std::env::temp_dir().join(format!("oxi-gate-{}", rand::random::<u64>()));
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `name` is a NUL-terminated string that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let gate = std::fs::File::options()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let mut shell = portable_pty::CommandBuilder::new("/bin/sh");
        // `-i`: programs run in the foreground of the terminal, as at a prompt.
        let run = "exec 3<\"$1\"; read go <&3; /bin/sh -c 'read go' <&3; read go <&3";
        shell.args(["-i", "-c", run, "sh"]);
        shell.arg(&path);
        shell.env_remove("ENV");
        let session = TerminalSession::spawn_shell_for_test(ctx, shell).expect("sh starts");
        (Self { gate, path }, session)
    }

    fn go_on(&self) {
        use std::io::Write as _;
        (&self.gate).write_all(b"\n").unwrap();
    }
}

#[cfg(unix)]
impl Drop for SilentShell {
    fn drop(&mut self) {
        // Whatever a failed test left waiting ends.
        for _ in 0..3 {
            self.go_on();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
#[test]
fn a_program_that_starts_and_ends_silently_updates_a_background_tab_without_constant_repaints() {
    let (mut window, tab) = window_with_background_terminal();
    let (shell, session) = SilentShell::start(&window.ctx);
    put(&mut window, tab, session);
    window.run_steps(5);
    assert!(window.query_by_label(DOT).is_none(), "the shell is idle");
    assert!(!asked_to_repaint(&window, 3 * JOB_CHECK), "nothing changed");

    shell.go_on();

    assert!(asked_to_repaint(&window, LONG), "the program started");
    window.run_steps(5);
    assert!(window.query_by_label("build, program running").is_some());
    assert!(!asked_to_repaint(&window, 3 * JOB_CHECK), "it still runs");

    shell.go_on();

    assert!(asked_to_repaint(&window, LONG), "the program ended");
    window.run_steps(5);
    assert!(window.query_by_label(DOT).is_none());
    assert!(window.query_by_label("build").is_some(), "the shell lives");
}

#[cfg(unix)]
#[test]
fn a_shell_that_exits_silently_updates_a_background_tab_though_a_program_it_left_runs_on() {
    use crate::terminal::test_support::{shell_that_leaves, start};
    let (mut window, tab) = window_with_background_terminal();
    let shell = shell_that_leaves("exec sleep 60", "echo $!; echo $$; read go");
    let session = start(|| TerminalSession::spawn_shell_for_test(&window.ctx, shell.clone()));
    put(&mut window, tab, session);
    let pids = || -> Vec<i32> {
        let shown = window.state().terminal_tab_text(0, tab).unwrap_or_default();
        shown.lines().filter_map(|pid| pid.parse().ok()).collect()
    };
    let deadline = std::time::Instant::now() + LONG;
    while pids().len() < 2 {
        assert!(std::time::Instant::now() < deadline, "never started");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let [left, shell] = pids()[..] else {
        panic!("{:?}", pids());
    };
    settle(&mut window);
    assert!(window.query_by_label("build (exited)").is_none());
    assert!(!asked_to_repaint(&window, 3 * JOB_CHECK), "nothing changed");

    // SAFETY: both are processes started above, which still run.
    assert_eq!(unsafe { libc::kill(shell, libc::SIGKILL) }, 0);

    assert!(asked_to_repaint(&window, LONG), "the shell exited");
    window.run_steps(5);
    assert!(window.query_by_label("build (exited)").is_some());
    assert!(window.query_by_label(DOT).is_none());
    assert!(!asked_to_repaint(&window, 3 * JOB_CHECK), "that is all");
    assert_eq!(unsafe { libc::kill(left, libc::SIGKILL) }, 0);
}

#[test]
fn the_dot_says_what_it_means_on_hover() {
    let (mut window, tab) = window_with_background_terminal();
    let (session, _) = agents_command(&window.ctx);
    put(&mut window, tab, session);
    window.run_steps(2);
    let hover = "A program is running in this terminal";
    assert!(window.query_by_label(hover).is_none());

    window.get_by_label(DOT).hover();
    window.run_steps(8);

    assert!(window.query_by_label(hover).is_some());
}

/// On Windows a live shell counts as busy, so this one would have a dot there.
#[test]
fn an_ordinary_terminal_at_its_prompt_has_no_dot_on_any_platform() {
    let (mut window, tab) = window_with_background_terminal();
    let shell = crate::settings::WindowsTerminal::default();
    let session = TerminalSession::spawn(&window.ctx, ".", 24, 80, shell, &[]).unwrap();
    put(&mut window, tab, session);
    window.run_steps(1);

    // Elsewhere a shell may run programs while it starts.
    let deadline = std::time::Instant::now() + LONG;
    while cfg!(unix) && window.query_by_label(DOT).is_some() && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
        window.run_steps(1);
    }

    assert!(window.state().terminal_tab_running(0, tab));
    assert!(window.query_by_label(DOT).is_none());
    assert!(window.query_by_label("build").is_some());
}
