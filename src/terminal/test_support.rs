//! Terminals for the tests of what shows them.

use portable_pty::CommandBuilder;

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
