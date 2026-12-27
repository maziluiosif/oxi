use super::*;
use std::time::{Duration, Instant};

fn wait_for(mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// `line` without the shell's prompt. What is typed before the shell reads it shows above the prompt,
/// and then its output shows right after it.
fn after_prompt(line: &str) -> &str {
    line.rsplit_once("$ ").map_or(line, |(_, output)| output)
}

/// The user's own can take minutes to start, or leave a lock behind when a test stops it halfway
/// (pyenv's), which then holds up every shell the user opens.
#[test]
fn a_terminal_in_a_test_runs_a_plain_shell_and_never_the_users() {
    let (chosen, _) = local_shell();
    // Before one starts.
    assert!(!chosen.is_default_prog(), "the user's login shell");

    let ctx = egui::Context::default();
    let mut term =
        TerminalSession::spawn(&ctx, ".", 24, 80, WindowsTerminal::default(), &[]).unwrap();
    // A login shell's name starts with a dash. `ENV` names a startup file.
    term.type_text("echo \"$0 ${ENV-without ENV}\"\n");
    let text = || term.recent_output_snippet(usize::MAX).unwrap_or_default();
    let plain = || {
        text()
            .lines()
            .any(|line| after_prompt(line) == "/bin/sh without ENV")
    };
    assert!(wait_for(plain), "{}", text());
}

#[test]
fn foreground_job_tracks_running_commands() {
    let ctx = egui::Context::default();
    let mut term =
        TerminalSession::spawn(&ctx, ".", 24, 80, WindowsTerminal::default(), &[]).unwrap();
    assert!(
        wait_for(|| !term.has_foreground_job()),
        "idle shell reads as busy"
    );
    term.send(b"sleep 30\n");
    assert!(wait_for(|| term.has_foreground_job()), "sleep not detected");
    // The foreground group switches to the job before its command execs, and an
    // interrupt landing in that window can be lost while the child still holds the
    // shell's signal setup. Keep pressing Ctrl+C like a user would until it lands.
    let mut last_interrupt: Option<Instant> = None;
    assert!(
        wait_for(|| {
            if !term.has_foreground_job() {
                return true;
            }
            if last_interrupt.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
                term.send(&[0x03]);
                last_interrupt = Some(Instant::now());
            }
            false
        }),
        "Ctrl+C left it busy"
    );
}

/// An ordinary terminal whose shell is `sh -i` with `args`. `-i`: programs run in the foreground
/// of the terminal, as at a prompt.
fn shell(args: &[&str]) -> TerminalSession {
    let mut sh = CommandBuilder::new("/bin/sh");
    sh.arg("-i");
    sh.args(args);
    sh.env_remove("ENV");
    // As the app sets it. Without one a long command scrolls sideways, out of view.
    sh.env("TERM", "xterm-256color");
    TerminalSession::spawn_shell_for_test(&egui::Context::default(), sh).unwrap()
}

/// The number after `label` in what `term` shows, once it does.
fn shown_number(term: &TerminalSession, label: &str) -> i32 {
    let mut number = None;
    let shown = wait_for(|| {
        let text = term.recent_output_snippet(usize::MAX).unwrap_or_default();
        let after = text
            .lines()
            .find_map(|line| after_prompt(line).strip_prefix(label));
        number = after.and_then(|n| n.trim().parse().ok());
        number.is_some()
    });
    assert!(shown, "{label:?} never showed");
    number.unwrap()
}

/// Whether `pid` still exists. One that ended does until its parent has waited for it.
fn exists(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn dropping_a_terminal_ends_its_shell_the_program_in_it_and_both_threads() {
    let script = "echo shell $$; /bin/sh -c 'echo program $$; exec sleep 60'; :";
    let term = shell(&["-c", script]);
    let sh = shown_number(&term, "shell ");
    let program = shown_number(&term, "program ");
    assert!(term.has_foreground_job());
    // The reader thread holds the screen.
    let screen = Arc::downgrade(&term.parser);

    drop(term);

    assert!(wait_for(|| !exists(program)), "the program was hung up");
    assert!(
        wait_for(|| !exists(sh)),
        "the shell ended and was waited for"
    );
    assert!(wait_for(|| screen.upgrade().is_none()), "the reader ended");
}

#[test]
fn a_command_left_at_the_prompt_does_not_run_when_its_terminal_is_dropped() {
    let made = std::env::temp_dir().join(format!("oxi-left-{}", rand::random::<u64>()));
    let mut term = shell(&[]);
    term.type_text("echo shell $$\n");
    let sh = shown_number(&term, "shell ");
    term.type_text(&format!(": left; : > '{}'", made.display()));
    let typed = || {
        let text = term.recent_output_snippet(usize::MAX).unwrap_or_default();
        text.contains(": left;")
    };
    assert!(wait_for(typed), "it is at the prompt");

    drop(term);

    assert!(wait_for(|| !exists(sh)), "the shell ended");
    assert!(!made.exists(), "the command did not run");
}

#[test]
fn a_program_that_ignores_the_hangup_holds_up_neither_the_drop_nor_the_reader() {
    let term = shell(&["-c", "trap '' HUP; echo shell $$; exec sleep 5"]);
    let sleep = shown_number(&term, "shell ");
    let screen = Arc::downgrade(&term.parser);

    drop(term);

    assert!(wait_for(|| screen.upgrade().is_none()), "the reader ended");
    assert!(exists(sleep), "as after closing a terminal window");
    assert!(wait_for(|| !exists(sleep)), "waited for when it ends");
}

#[test]
fn a_shell_that_exits_has_ended_though_a_program_it_left_still_prints() {
    let program = "echo program $$; sleep 1; echo late; exec sleep 60";
    let shell = test_support::shell_that_leaves(program, "exit");
    let term = TerminalSession::spawn_shell_for_test(&egui::Context::default(), shell).unwrap();
    let program = shown_number(&term, "program ");

    assert!(wait_for(|| term.has_ended()), "the shell exited");
    assert!(!term.has_foreground_job(), "nothing to ask about");

    let text = || term.recent_output_snippet(usize::MAX).unwrap_or_default();
    assert!(wait_for(|| text().contains("late")), "{}", text());
    assert!(term.has_ended());
    // SAFETY: `program` is the one started above, which still runs.
    assert_eq!(unsafe { libc::kill(program, libc::SIGKILL) }, 0);
}
