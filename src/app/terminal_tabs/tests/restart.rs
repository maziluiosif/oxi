//! Restarting a terminal tab's shell, driven through the window.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use super::*;
use crate::app::add_to_chat::tests as chat;
use crate::terminal::TerminalSession;

/// Gives terminal tab `tab` a shell that prints "error 7" and runs `then`. Returns its pid.
fn put_shell(app: &mut OxiApp, tab: TabId, then: &str) -> i32 {
    let mut sh = portable_pty::CommandBuilder::new("/bin/sh");
    // `-i`: programs run in the foreground of the terminal, as at a prompt.
    sh.args(["-i", "-c", &format!("echo $$; echo error 7; {then}")]);
    sh.env_remove("ENV");
    put_running(app, tab, &sh, "error 7")
}

/// Gives terminal tab `tab` the shell `sh` and waits until it shows `text`. Returns the pid it
/// printed first.
fn put_running(app: &mut OxiApp, tab: TabId, sh: &portable_pty::CommandBuilder, text: &str) -> i32 {
    // macOS now and then refuses a pty while other tests open theirs ("openpty: … code: -6").
    let mut attempts = (0..20).map(|_| {
        let spawned = TerminalSession::spawn_shell_for_test(&egui::Context::default(), sh.clone());
        if spawned.is_err() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        spawned
    });
    let session = attempts.find_map(Result::ok).expect("sh starts");
    app.terminal_tabs
        .insert_for_test(&app.layout_root(0), tab, session);
    wait_for_text(app, 0, tab, text);
    let shown = app.terminal_tab_text(0, tab).unwrap();
    shown.lines().next().unwrap().parse().unwrap()
}

/// Waits until process `pid` has ended.
fn gone(pid: i32) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // SAFETY: signal 0 only asks whether the process exists.
    while unsafe { libc::kill(pid, 0) } == 0 {
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    true
}

fn wait_until_exited(app: &OxiApp, tab: TabId) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.terminal_tab_running(0, tab) {
        assert!(std::time::Instant::now() < deadline, "it never exited");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The folder's app with a terminal tab in front, in the folder's `server` directory.
fn app_in_server(folder: &chat::Folder) -> (OxiApp, TabId) {
    let cwd = folder.0.join("server");
    std::fs::create_dir_all(&cwd).unwrap();
    let mut app = chat::app(folder);
    app.apply_layout(0, open_in(&cwd));
    app.focus_active_view_next_frame();
    let tab = app.terminal_tab_in_front().unwrap();
    (app, tab)
}

/// Picks "Restart Shell" in the menu of the tab called `name`.
fn restart(window: &mut Harness<'_, OxiApp>, name: &str) {
    let at = window.get_by_label(name).rect().center();
    chat::pick_from_menu(window, at, "Restart Shell");
    window.run_steps(3);
}

/// Restarts terminal tab `tab` again while macOS refuses the new shell's pty, as in [`put_shell`].
fn retry_refused(window: &mut Harness<'_, OxiApp>, tab: TabId) {
    for _ in 0..20 {
        let root = window.state().layout_root(0);
        let error = &window.state().terminal_tabs.get(&root, tab).unwrap().error;
        if !error.as_ref().is_some_and(|e| e.starts_with("openpty")) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        let ctx = window.ctx.clone();
        window.state_mut().restart_terminal_tab(&ctx, 0, tab);
        window.run_steps(3);
    }
}

/// The active group's tabs, in strip order.
fn tabs(app: &OxiApp) -> Vec<TabId> {
    let layout = app.layouts.store.layout(&app.layout_root(0)).unwrap();
    layout.group(layout.active_group()).unwrap().tabs().to_vec()
}

/// What terminal tab `tab` shows, without the pid in the first line.
fn text(app: &OxiApp, tab: TabId) -> String {
    let shown = app.terminal_tab_text(0, tab).unwrap_or_default();
    shown
        .split_once('\n')
        .map_or("", |(_, rest)| rest)
        .to_owned()
}

#[test]
fn restart_shell_starts_a_fresh_one_in_the_tabs_directory_below_the_earlier_output() {
    let folder = chat::Folder::new();
    let (mut app, tab) = app_in_server(&folder);
    let old = put_shell(&mut app, tab, "exec sleep 60");
    let root = app.layout_root(0);
    app.layouts.store.set_terminal_name(&root, tab, "api");
    app.pin_tab(0, tab, true);
    let before = tabs(&app);
    let mut window = chat::window(app);

    restart(&mut window, "api");
    retry_refused(&mut window, tab);

    assert!(gone(old), "the old shell ended");
    let app = window.state();
    assert!(app.terminal_tab_running(0, tab));
    assert!(app.conv.confirm_prompt.is_none(), "no program ran in it");
    assert_eq!(tabs(app), before);
    assert_eq!(app.terminal_tab_in_front(), Some(tab));
    assert!(app.tab_pinned(0, tab));
    let shown = text(app, tab);
    assert!(shown.starts_with("error 7\n— restarted —"), "{shown}");
    assert!(app.terminal_tab_focused(&window.ctx));

    let shell = window.state_mut().terminal_tabs.session_mut(&root, tab);
    shell.unwrap().type_text("pwd\n");
    wait_for_text(window.state(), 0, tab, "/server");
}

/// Presses `button` of the confirmation.
fn answer(window: &mut Harness<'_, OxiApp>, button: &str) {
    window.get_by_label(button).click();
    window.run_steps(4);
    assert!(window.query_by_label("Restart terminal?").is_none());
}

#[test]
fn restarting_a_tab_that_runs_a_program_asks_first_and_cancelling_leaves_it_running() {
    let folder = chat::Folder::new();
    let (mut app, tab) = app_in_server(&folder);
    let old = put_shell(&mut app, tab, "sleep 60; :");
    let root = app.layout_root(0);
    app.layouts.store.set_terminal_name(&root, tab, "api");
    let mut window = chat::window(app);
    let running = "api, program running";

    restart(&mut window, running);
    assert!(window.query_by_label("Restart terminal?").is_some());
    answer(&mut window, "Cancel");

    assert!(window.query_by_label(running).is_some());
    assert_eq!(text(window.state(), tab), "error 7");

    restart(&mut window, running);
    answer(&mut window, "Restart");
    retry_refused(&mut window, tab);

    assert!(gone(old), "the shell and its program ended");
    let shown = text(window.state(), tab);
    assert!(shown.starts_with("error 7\n— restarted —"), "{shown}");
    assert!(window.state().terminal_tab_running(0, tab));
    assert!(window.state().terminal_tab_focused(&window.ctx));
}

/// Presses the "Restart" button in the tab in front.
fn press_restart(window: &mut Harness<'_, OxiApp>) {
    let button = window.get_by_label("Restart").rect().center();
    chat::click_at(window, button, egui::PointerButton::Primary);
    window.run_steps(3);
}

#[test]
fn a_tab_whose_shell_exited_keeps_its_output_and_shows_a_button_that_restarts_it() {
    let folder = chat::Folder::new();
    let (mut app, tab) = app_in_server(&folder);
    let old = put_shell(&mut app, tab, "exec sleep 60");
    let mut window = chat::window(app);
    assert!(window.query_by_label("Restart").is_none(), "it runs");
    // SAFETY: `old` is the shell started above, which still runs.
    assert_eq!(unsafe { libc::kill(old, libc::SIGTERM) }, 0);
    assert!(gone(old));
    wait_until_exited(window.state(), tab);
    window.run_steps(2);

    assert_eq!(text(window.state(), tab), "error 7");
    press_restart(&mut window);
    retry_refused(&mut window, tab);

    let app = window.state();
    assert!(app.terminal_tab_running(0, tab));
    assert!(app.conv.confirm_prompt.is_none());
    let shown = text(app, tab);
    assert!(shown.starts_with("error 7\n— restarted —"), "{shown}");
    assert!(app.terminal_tab_focused(&window.ctx));
    assert!(window.query_by_label("Restart").is_none());
}

#[test]
fn a_shell_that_exited_can_be_restarted_or_closed_though_a_program_it_left_runs_on() {
    let folder = chat::Folder::new();
    let (mut app, tab) = app_in_server(&folder);
    let left = "echo $$; echo left; exec sleep 60";
    let shell = crate::terminal::test_support::shell_that_leaves(left, "exit");
    let left = put_running(&mut app, tab, &shell, "left");
    let mut window = chat::window(app);
    wait_until_exited(window.state(), tab);
    window.run_steps(2);

    assert!(window.query_by_label("Restart").is_some());
    window.state_mut().close_tabs(0, Command::close(tab));

    let app = window.state();
    assert!(app.conv.confirm_prompt.is_none(), "nothing to lose");
    assert!(!tabs(app).contains(&tab));
    // SAFETY: `left` is the program started above, which still runs.
    assert_eq!(unsafe { libc::kill(left, libc::SIGKILL) }, 0);
}

#[test]
fn a_tab_whose_shell_could_not_start_says_why_and_shows_a_button_that_tries_again() {
    let folder = chat::Folder::new();
    let (mut app, tab) = app_in_server(&folder);
    let root = app.layout_root(0);
    app.terminal_tabs.entry(&root, tab).error = Some("no more ptys".into());
    let mut window = chat::window(app);
    let why = "Failed to start terminal: no more ptys";
    assert!(window.query_by_label(why).is_some());
    assert!(!window.state().terminal_tab_running(0, tab));

    press_restart(&mut window);
    retry_refused(&mut window, tab);

    assert!(window.state().terminal_tab_running(0, tab));
    assert!(window.state().terminal_tab_focused(&window.ctx));
    assert!(window.query_by_label(why).is_none());
    assert!(window.query_by_label("Restart").is_none());
}

#[test]
fn a_restart_that_fails_says_why_and_keeps_what_the_tab_had() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    // No program takes an argument with a NUL in it, so `ssh` can't be started here.
    let cwd = PathBuf::from("ssh://nowhere/\0");
    app.apply_layout(0, open_in(&cwd));
    let tab = app.terminal_tab_in_front().unwrap();
    put_shell(&mut app, tab, "exec sleep 60");
    let root = app.layout_root(0);
    app.layouts.store.set_terminal_name(&root, tab, "api");
    let mut window = chat::window(app);

    restart(&mut window, "api");
    retry_refused(&mut window, tab);

    let failed = "Failed to start terminal";
    assert!(window.query_by_label_contains(failed).is_some());
    assert!(window.query_by_label("Restart").is_some());
    assert!(window.state().terminal_tab_running(0, tab));
    assert_eq!(text(window.state(), tab), "error 7");
}

#[test]
fn restarting_out_of_a_full_screen_program_keeps_the_output_from_before_it() {
    let folder = chat::Folder::new();
    let (mut app, tab) = app_in_server(&folder);
    let editor = "read go; printf '\\033[?1049h'; echo in the editor; exec sleep 60";
    put_shell(&mut app, tab, editor);
    let root = app.layout_root(0);
    app.layouts.store.set_terminal_name(&root, tab, "api");
    let shell = app.terminal_tabs.session_mut(&root, tab);
    shell.unwrap().type_text("\n");
    wait_for_text(&app, 0, tab, "in the editor");
    let mut window = chat::window(app);

    restart(&mut window, "api");
    retry_refused(&mut window, tab);

    let shown = text(window.state(), tab);
    assert!(shown.starts_with("error 7"), "{shown}");
    assert!(shown.contains("\n— restarted —"), "{shown}");
    assert!(!shown.contains("in the editor"), "{shown}");
}

#[test]
fn quitting_keeps_the_output_from_before_every_restart() {
    let (dir, root) = scratch("restart-quit");
    let mut first = launch(&dir, &root);
    first.open_terminal_tab();
    let tab = first.terminal_tab_in_front().unwrap();
    put_shell(&mut first, tab, "exec sleep 60");
    let key = first.layout_root(0);
    first.layouts.store.set_terminal_name(&key, tab, "api");
    let mut window = chat::window(first);
    restart(&mut window, "api");
    retry_refused(&mut window, tab);
    restart(&mut window, "api");
    retry_refused(&mut window, tab);
    let mut first = window.into_state();
    // What quitting does.
    first.save_terminal_scrollback();
    first.flush_layout_json();
    drop(first);

    let mut second = launch(&dir, &root);
    second.start_terminal_tab_shell(&egui::Context::default(), 0, tab, (24, 80));

    let shown = text(&second, tab);
    let lines = ["error 7", "— restarted —", "— restarted —", "— restored —"];
    let mut rest = shown.lines();
    for line in lines {
        assert!(
            rest.any(|shown| shown == line),
            "{line} in order in {shown}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_agents_terminal_cannot_be_restarted() {
    let folder = chat::Folder::new();
    let (mut app, tab) = app_in_server(&folder);
    let program = run_sleep(&mut app, 0, tab);
    let mut window = chat::window(app);

    let at = window.get_by_label("Agent 1, program running").rect();
    chat::click_at(&mut window, at.center(), egui::PointerButton::Secondary);
    assert!(window.query_by_label("Rename…").is_some());
    assert!(window.query_by_label("Restart Shell").is_none());

    program.kill().unwrap();
    wait_until_exited(window.state(), tab);
    window.run_steps(2);
    assert!(window.query_by_label("Agent 1 (exited)").is_some());
    assert!(window.query_by_label("Restart").is_none());
}

/// Which programs run on the host can't be told from here.
#[test]
fn a_shell_on_a_host_has_no_dot_but_restarting_or_closing_it_asks_as_long_as_its_ssh_runs() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    app.apply_layout(0, open_in(Path::new("ssh://devbox/srv")));
    let tab = app.terminal_tab_in_front().unwrap();
    let root = app.layout_root(0);
    app.layouts.store.set_terminal_name(&root, tab, "api");
    let mut window = chat::window(app);
    retry_refused(&mut window, tab);
    assert!(window.state().terminal_tab_running(0, tab));
    // Without ", program running".
    assert!(window.query_by_label("api").is_some());
    let ssh = window.state_mut().terminal_tabs.session_mut(&root, tab);
    ssh.unwrap().type_text("make\n");
    wait_for_text(window.state(), 0, tab, "make");

    restart(&mut window, "api");
    assert!(window.query_by_label("Restart terminal?").is_some());
    answer(&mut window, "Cancel");
    window.state_mut().close_tabs(0, Command::close(tab));
    window.run_steps(3);
    assert!(window.query_by_label("Close terminal?").is_some());
    window.get_by_label("Cancel").click();
    window.run_steps(4);
    assert!(window.state().terminal_tab_running(0, tab));
    assert_eq!(window.state().removal_stops(0, None).terminals, 1);
    assert!(window.query_by_label("api").is_some());

    // Ctrl+D ends it.
    let ssh = window.state_mut().terminal_tabs.session_mut(&root, tab);
    ssh.unwrap().type_text("\x04");
    wait_until_exited(window.state(), tab);
    window.run_steps(2);
    assert_eq!(window.state().removal_stops(0, None).terminals, 0);
    window.state_mut().close_tabs(0, Command::close(tab));
    let app = window.state();
    assert!(app.conv.confirm_prompt.is_none(), "nothing runs any more");
    assert!(!tabs(app).contains(&tab));
}

#[test]
fn a_shell_that_has_not_started_cannot_be_restarted() {
    use egui_kittest::kittest::NodeT as _;
    let folder = chat::Folder::new();
    let (mut app, tab) = app_in_server(&folder);
    app.select_session_in_workspace(0, 0);
    let mut window = chat::window(app);

    let at = window.get_by_label("Shell 1").rect().center();
    chat::click_at(&mut window, at, egui::PointerButton::Secondary);
    let item = window.get_by_label("Restart Shell");
    assert!(item.accesskit_node().is_disabled());
    assert!(!window.state().terminal_tab_running(0, tab));
}
