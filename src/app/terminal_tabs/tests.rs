//! Terminal tabs, driven through the app the way the UI drives them: ⌘T, worktree switches,
//! closing, restarts. The tab rules themselves are covered in `layout/tests.rs`.

use std::path::{Path, PathBuf};

use eframe::egui;

use super::*;
use crate::app::SessionKey;
use crate::app::layout::{Place, TabKey};
use crate::app::state::Workspace;

#[cfg(unix)]
mod from_chat;
mod go_to;
mod rename;
#[cfg(unix)]
mod restart;
mod running_dot;

/// Workspace `wi`, with saved chats titled `titles`. Their session files are in a folder no
/// test can write.
fn workspace(wi: usize, titles: &[&str]) -> Workspace {
    Workspace {
        root_path: root(wi),
        sessions: titles
            .iter()
            .enumerate()
            .map(|(i, title)| {
                let mut session = OxiApp::blank_session(*title);
                session.session_file = Some(format!("/oxi-term-chats/{wi}-{i}.jsonl"));
                session.messages_loaded = false;
                session
            })
            .collect(),
        active: 0,
        sidebar_folded: false,
        pinned: Vec::new(),
        archived: Vec::new(),
        folded_groups: Vec::new(),
        added_at: None,
        worktree: None,
    }
}

/// Worktrees `/tmp/oxi-term-0`, `/tmp/oxi-term-1`… with two chats each, their layouts not
/// loaded yet.
fn unloaded_app(worktrees: usize) -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = (0..worktrees)
        .map(|wi| workspace(wi, &["One", "Two"]))
        .collect();
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.conv.settings.pinned_projects.clear();
    app.flow.sessions.clear();
    app
}

/// [`unloaded_app`], its layouts loaded.
fn app(worktrees: usize) -> OxiApp {
    let mut app = unloaded_app(worktrees);
    app.restore_layouts();
    app
}

fn root(wi: usize) -> String {
    format!("/tmp/oxi-term-{wi}")
}

/// The key of each tab of worktree `wi`'s active group, in strip order.
fn strip(app: &OxiApp, wi: usize) -> Vec<TabKey> {
    let layout = app.layouts.store.layout(Path::new(&root(wi))).unwrap();
    let group = layout.group(layout.active_group()).unwrap();
    group
        .tabs()
        .iter()
        .map(|t| layout.tab(*t).unwrap().key().clone())
        .collect()
}

/// Opens a terminal tab in front, its shell to start in `cwd`.
fn open_in(cwd: &Path) -> Command {
    Command::OpenTerminal {
        cwd: cwd.to_path_buf(),
        place: Place::Active,
    }
}

fn chat_key(app: &OxiApp, wi: usize, si: usize) -> TabKey {
    TabKey::Chat(app.tab_chat_ref(wi, si))
}

#[test]
fn new_terminal_opens_a_tab_in_front_with_a_shell_in_the_worktree_root() {
    let mut app = app(2);
    let chats_before = app.chat_tabs(0).unwrap();

    app.open_terminal_tab();

    assert_eq!(
        strip(&app, 0),
        [chat_key(&app, 0, 0), chat_key(&app, 0, 1), TabKey::Terminal]
    );
    let tab = app
        .terminal_tab_in_front()
        .expect("the terminal is in front");
    assert_eq!(app.terminal_tab_cwd(0, tab), PathBuf::from(root(0)));
    // The composer's chat stays the current chat, and the sidebar lists chats only.
    assert_eq!(
        app.active_session_key(),
        SessionKey {
            workspace_idx: 0,
            session_idx: 0
        }
    );
    assert_eq!(app.chat_tabs(0).unwrap(), chats_before);
}

#[test]
fn terminal_tabs_keep_running_across_tab_and_worktree_switches_however_many_there_are() {
    let worktrees = 8;
    let mut app = app(worktrees);
    let ctx = egui::Context::default();
    let mut tabs = Vec::new();
    for wi in 0..worktrees {
        app.select_session_in_workspace(wi, 0);
        app.open_terminal_tab();
        let tab = app.terminal_tab_in_front().unwrap();
        app.start_terminal_tab_shell(&ctx, wi, tab, (24, 80));
        tabs.push((wi, tab));
        // Another tab comes to the front.
        app.select_session_in_workspace(wi, 1);
        assert_eq!(app.terminal_tab_in_front(), None);
    }
    app.select_session_in_workspace(0, 0);

    for (wi, tab) in tabs {
        assert!(
            app.terminal_tab_running(wi, tab),
            "worktree {wi}'s shell runs"
        );
    }
}

/// Gives terminal tab `tab` of workspace `wi` a shell busy running `sleep`. Returns the program,
/// to see it end.
#[cfg(unix)]
fn run_sleep(app: &mut OxiApp, wi: usize, tab: TabId) -> crate::terminal::TerminalProcess {
    let mut sleep = portable_pty::CommandBuilder::new("sleep");
    sleep.arg("30");
    let (session, process) =
        crate::terminal::TerminalSession::spawn_command(&egui::Context::default(), sleep, 1024)
            .expect("sleep starts");
    app.terminal_tabs
        .insert_for_test(&app.layout_root(wi), tab, session);
    process
}

#[cfg(unix)]
fn ended(process: &crate::terminal::TerminalProcess) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if process.exit_status().is_some() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

#[cfg(unix)]
#[test]
fn closing_a_terminal_tab_running_a_program_asks_first_and_then_kills_it() {
    use crate::app::layout::ConfirmItem;
    use crate::app::state::ConfirmAction;

    let mut app = app(1);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    let program = run_sleep(&mut app, 0, tab);

    app.close_tabs(0, Command::close(tab));

    assert!(
        strip(&app, 0).contains(&TabKey::Terminal),
        "nothing closes yet"
    );
    assert!(app.terminal_tab_running(0, tab));
    let Some(ConfirmAction::CloseTabs { wi, confirm }) = app.conv.confirm_prompt.take() else {
        panic!("the user is asked first");
    };
    assert_eq!(confirm.items, [ConfirmItem::RunningTerminal(tab)]);

    // OK.
    app.close_tabs(wi, confirm.then);

    assert!(app.conv.confirm_prompt.is_none(), "asked once");
    assert!(!strip(&app, 0).contains(&TabKey::Terminal));
    assert!(!app.terminal_tab_running(0, tab));
    assert!(ended(&program), "the program was killed");
}

#[test]
fn closing_an_idle_terminal_tab_does_not_ask() {
    let mut app = app(1);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();

    app.close_tabs(0, Command::close(tab));

    assert!(app.conv.confirm_prompt.is_none());
    assert!(!strip(&app, 0).contains(&TabKey::Terminal));
}

#[test]
fn terminal_tabs_come_back_after_a_restart_with_a_fresh_shell_in_their_directory() {
    let dir = crate::app_dirs::test_root().join(format!(
        "terminal-tabs-restart-{:?}",
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("layout.json");
    let server = dir.join("server");
    std::fs::create_dir_all(&server).unwrap();
    // Reconcile drops tabs whose session file is gone, so these exist.
    let launch = || {
        let mut app = unloaded_app(1);
        for (i, session) in app.conv.workspaces[0].sessions.iter_mut().enumerate() {
            let file = dir.join(format!("{i}.jsonl"));
            std::fs::write(&file, "").unwrap();
            session.session_file = Some(file.to_string_lossy().into_owned());
        }
        app.layouts = crate::app::layouts::Layouts::load_from(path.clone());
        app.restore_layouts();
        app
    };

    let mut first = launch();
    first.apply_layout(0, open_in(&server));
    let tab = first.terminal_tab_in_front().unwrap();
    first.start_terminal_tab_shell(&egui::Context::default(), 0, tab, (24, 80));
    first.flush_layout_json();
    drop(first);

    let second = launch();

    assert_eq!(second.terminal_tab_in_front(), Some(tab));
    assert_eq!(second.terminal_tab_cwd(0, tab), server);
    assert!(
        !second.terminal_tab_running(0, tab),
        "its shell starts when it shows"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn off_mac_ctrl_t_and_ctrl_w_go_to_a_focused_shell_and_ctrl_shift_w_closes_its_tab() {
    use egui::{Key, Modifiers};
    let ctrl = Modifiers::CTRL.plus(Modifiers::COMMAND);
    let key = |modifiers, key, focus| tab_command_key(modifiers, key, false, focus);

    assert_eq!(
        key(ctrl, Key::T, KeyFocus::Other),
        Some(TabCommandKey::NewTerminal)
    );
    assert_eq!(
        key(ctrl, Key::T, KeyFocus::TerminalTab),
        None,
        "to the shell"
    );
    assert_eq!(key(ctrl, Key::T, KeyFocus::Editor), None, "Transpose");
    assert_eq!(
        key(ctrl, Key::W, KeyFocus::Other),
        Some(TabCommandKey::Close)
    );
    assert_eq!(
        key(ctrl, Key::W, KeyFocus::Editor),
        Some(TabCommandKey::Close)
    );
    assert_eq!(
        key(ctrl, Key::W, KeyFocus::TerminalTab),
        None,
        "to the shell"
    );
    let ctrl_shift = ctrl.plus(Modifiers::SHIFT);
    assert_eq!(
        key(ctrl_shift, Key::W, KeyFocus::TerminalTab),
        Some(TabCommandKey::CloseTerminal)
    );
    assert_eq!(key(ctrl_shift, Key::W, KeyFocus::Other), None);
    assert_eq!(key(ctrl_shift, Key::T, KeyFocus::Other), None, "Reopen");
}

#[test]
fn on_mac_cmd_t_and_cmd_w_work_wherever_focus_is() {
    use egui::{Key, Modifiers};
    let cmd = Modifiers::MAC_CMD.plus(Modifiers::COMMAND);
    let key = |modifiers, key, focus| tab_command_key(modifiers, key, true, focus);

    for focus in [KeyFocus::Other, KeyFocus::Editor, KeyFocus::TerminalTab] {
        assert_eq!(key(cmd, Key::T, focus), Some(TabCommandKey::NewTerminal));
    }
    assert_eq!(
        key(cmd, Key::W, KeyFocus::Other),
        Some(TabCommandKey::Close)
    );
    assert_eq!(
        key(cmd, Key::W, KeyFocus::TerminalTab),
        Some(TabCommandKey::CloseTerminal)
    );
    assert_eq!(
        key(Modifiers::CTRL, Key::T, KeyFocus::Editor),
        None,
        "⌃T is Transpose"
    );
    assert_eq!(key(Modifiers::CTRL, Key::W, KeyFocus::TerminalTab), None);
}

#[test]
fn ctrl_backtick_goes_to_the_terminal_wherever_focus_is() {
    use egui::{Key, Modifiers};
    let ctrl = Modifiers::CTRL.plus(Modifiers::COMMAND);
    let focuses = [KeyFocus::Other, KeyFocus::Editor, KeyFocus::TerminalTab];
    for (mac, modifiers) in [(true, Modifiers::CTRL), (false, ctrl)] {
        for focus in focuses {
            let key = tab_command_key(modifiers, Key::Backtick, mac, focus);
            assert_eq!(key, Some(TabCommandKey::GoToTerminal));
        }
        let shift = modifiers.plus(Modifiers::SHIFT);
        let key = tab_command_key(shift, Key::Backtick, mac, KeyFocus::Other);
        assert_eq!(key, None);
    }
}

#[test]
fn new_file_is_option_cmd_n_on_mac_and_has_no_keys_elsewhere() {
    use egui::{Key, Modifiers};
    let cmd = Modifiers::MAC_CMD.plus(Modifiers::COMMAND);
    let option_cmd = cmd.plus(Modifiers::ALT);
    let mac = |modifiers, key, focus| tab_command_key(modifiers, key, true, focus);

    for focus in [KeyFocus::Other, KeyFocus::Editor, KeyFocus::TerminalTab] {
        assert_eq!(mac(option_cmd, Key::N, focus), Some(TabCommandKey::NewFile));
    }
    assert_eq!(mac(cmd, Key::N, KeyFocus::Other), None, "⌘N is New Chat");
    assert_eq!(
        mac(option_cmd.plus(Modifiers::SHIFT), Key::N, KeyFocus::Other),
        None
    );
    assert_eq!(mac(option_cmd, Key::T, KeyFocus::Other), None);

    let ctrl_alt = Modifiers::CTRL
        .plus(Modifiers::COMMAND)
        .plus(Modifiers::ALT);
    assert_eq!(
        tab_command_key(ctrl_alt, Key::N, false, KeyFocus::Other),
        None,
        "AltGr+N types a character on some layouts"
    );
}

/// Seam 3: the strip shows terminal tabs after the chats, and "+" opens a chat or a terminal.
#[test]
fn the_strip_shows_terminal_tabs_and_plus_opens_one() {
    use egui_kittest::kittest::Queryable as _;
    let mut app = app(1);
    app.open_terminal_tab();
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(700.0, 200.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_focused_tab_strip(ui),
            },
            app,
        );
    harness.run_steps(3);
    assert!(
        harness.get_by_label("Two").rect().left() < harness.get_by_label("Shell 1").rect().left()
    );

    harness.get_by_label("One").click();
    harness.run_steps(2);
    assert_eq!(harness.state().terminal_tab_in_front(), None);
    harness.get_by_label("Shell 1").click();
    harness.run_steps(2);
    assert!(harness.state().terminal_tab_in_front().is_some());

    harness.get_by_label("New tab").click();
    harness.run_steps(2);
    harness.get_by_label_contains("Terminal").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("Shell 2").is_some());
    let terminals = strip(harness.state(), 0)
        .into_iter()
        .filter(|key| *key == TabKey::Terminal)
        .count();
    assert_eq!(terminals, 2);
}

/// Seam 3: the centre draws the terminal tab in front, which takes focus; bringing a chat to
/// the front leaves the shell running and no longer focused.
#[test]
fn the_centre_draws_the_terminal_in_front_and_its_shell_outlives_a_tab_switch() {
    use egui_kittest::kittest::Queryable as _;
    let mut app = app(1);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                _ => app.render_main_area(ui),
            },
            app,
        );
    harness.run_steps(4);
    assert!(
        harness.state().terminal_tab_running(0, tab),
        "started when shown"
    );
    assert!(harness.state().terminal_tab_focused(&harness.ctx));

    // The sidebar lists "One" too; the strip's tab comes last.
    harness.query_all_by_label("One").last().unwrap().click();
    harness.run_steps(3);

    assert_eq!(harness.state().terminal_tab_in_front(), None);
    assert!(harness.state().terminal_tab_running(0, tab));
    assert!(!harness.state().terminal_tab_focused(&harness.ctx));
}

#[cfg(unix)]
#[test]
fn a_terminal_tabs_title_comes_back_after_a_restart_until_its_shell_starts() {
    let (dir, worktree) = scratch("title");
    let mut first = launch(&dir, &worktree);
    first.open_terminal_tab();
    let tab = first.terminal_tab_in_front().unwrap();
    titled_shell(&mut first, tab, "build server");
    assert_eq!(first.terminal_tab_title(0, tab, 0), "build server");
    // What quitting does.
    first.save_terminal_titles();
    first.flush_layout_json();
    drop(first);

    let second = launch(&dir, &worktree);

    assert!(!second.terminal_tab_running(0, tab));
    assert_eq!(
        second.terminal_tab_title(0, tab, 0),
        "build server",
        "its last title until its shell starts"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn a_restarted_terminal_uses_the_shell_chosen_in_settings_by_now() {
    use crate::settings::WindowsTerminal;
    let (dir, root) = scratch("restart-shell");
    let mut app = launch(&dir, &root);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    let ctx = egui::Context::default();
    let shows = |app: &OxiApp, prompt: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            let shown = app.terminal_tab_text(0, tab).unwrap_or_default();
            if shown.lines().any(|line| line.starts_with(prompt)) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    };
    app.conv.settings.windows_terminal = WindowsTerminal::Cmd;
    app.start_terminal_tab_shell(&ctx, 0, tab, (24, 200));
    let folder = root.to_string_lossy().into_owned();
    assert!(shows(&app, &folder), "cmd's prompt");

    app.conv.settings.windows_terminal = WindowsTerminal::PowerShell;
    assert!(app.terminal_tab_running(0, tab), "choosing stops nothing");
    app.restart_terminal_tab(&ctx, 0, tab);

    assert!(shows(&app, "PS "), "PowerShell's prompt");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A fresh folder for test `name`, and a worktree folder in it.
fn scratch(name: &str) -> (PathBuf, PathBuf) {
    let dir = crate::app_dirs::test_root().join(format!("terminal-tabs-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    let worktree = dir.join("worktree");
    std::fs::create_dir_all(&worktree).unwrap();
    (dir, worktree)
}

/// A launch of the app on one worktree at `root`, its layouts kept in `dir`. Its chats' session
/// files exist, so reconcile keeps their tabs.
fn launch(dir: &Path, root: &Path) -> OxiApp {
    let mut app = unloaded_app(1);
    app.conv.workspaces[0].root_path = root.to_string_lossy().into_owned();
    for (i, session) in app.conv.workspaces[0].sessions.iter_mut().enumerate() {
        let file = dir.join(format!("{i}.jsonl"));
        std::fs::write(&file, "").unwrap();
        session.session_file = Some(file.to_string_lossy().into_owned());
    }
    app.layouts = crate::app::layouts::Layouts::load_from(dir.join("layout.json"));
    app.restore_layouts();
    app
}

/// Where terminal tab `tab` of workspace `wi` keeps its scrollback between launches.
#[cfg(unix)]
fn saved_scrollback(app: &OxiApp, wi: usize, tab: TabId) -> PathBuf {
    crate::app::layout::persist::scrollback_file(
        &crate::app_dirs::data_dir(),
        &app.layout_root(wi),
        tab,
    )
}

/// Gives terminal tab `tab` of workspace `wi` a program that prints `text` (a `printf` format)
/// and then keeps running, and waits for the text to show.
#[cfg(unix)]
fn printed(app: &mut OxiApp, wi: usize, tab: TabId, text: &str) {
    // A program that ends at once can take its last output with it.
    let mut program = portable_pty::CommandBuilder::new("sh");
    for arg in ["-c", "printf \"$1\"; exec sleep 60", "sh", text] {
        program.arg(arg);
    }
    let (session, _) =
        crate::terminal::TerminalSession::spawn_command(&egui::Context::default(), program, 1024)
            .expect("sh starts");
    app.terminal_tabs
        .insert_for_test(&app.layout_root(wi), tab, session);
    let last_line = text
        .split("\\n")
        .filter(|line| !line.is_empty())
        .last()
        .unwrap();
    wait_for_text(app, wi, tab, last_line);
}

/// Gives terminal tab `tab` of workspace 0 a shell whose program titled it `title`. It shows
/// "ready", and what is typed into it.
#[cfg(unix)]
fn titled_shell(app: &mut OxiApp, tab: TabId, title: &str) {
    let text = format!("\\033]0;{title}\\007\\nready");
    printed(app, 0, tab, &text);
    // An agent's terminal ignores what programs call it.
    let shell = app.terminal_tabs.entry(&app.layout_root(0), tab);
    shell.session.as_mut().unwrap().process = None;
}

/// Waits until terminal tab `tab` of workspace `wi` shows `text`.
#[cfg(unix)]
fn wait_for_text(app: &OxiApp, wi: usize, tab: TabId, text: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if app
            .terminal_tab_text(wi, tab)
            .is_some_and(|shown| shown.contains(text))
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("{text:?} never showed");
}

/// Draws `window` until nothing asks for another frame. What a terminal prints asks for one only a
/// moment after it shows.
#[cfg(unix)]
#[track_caller]
fn settle(window: &mut egui_kittest::Harness<'_, OxiApp>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        window.run_steps(5);
        std::thread::sleep(std::time::Duration::from_millis(50));
        if !window.ctx.has_requested_repaint() {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "it never settles");
    }
}

#[cfg(unix)]
#[test]
fn quitting_keeps_a_terminal_tabs_output_and_the_next_launch_shows_it_above_a_fresh_shell() {
    let (dir, root) = scratch("scrollback-restart");
    let mut first = launch(&dir, &root);
    first.apply_layout(0, open_in(&root));
    let tab = first.terminal_tab_in_front().unwrap();
    printed(&mut first, 0, tab, "cargo build\\nFinished in 3.2s\\n");

    first.save_terminal_scrollback();
    first.flush_layout_json();
    assert!(saved_scrollback(&first, 0, tab).is_file());
    drop(first);
    let mut second = launch(&dir, &root);
    second.start_terminal_tab_shell(&egui::Context::default(), 0, tab, (24, 80));

    assert!(second.terminal_tab_running(0, tab), "a fresh shell");
    let text = second.terminal_tab_text(0, tab).unwrap();
    assert!(
        text.starts_with("cargo build\nFinished in 3.2s\n— restored —"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_terminal_tab_not_shown_since_launch_keeps_its_saved_scrollback_through_the_next_quit() {
    let (dir, root) = scratch("scrollback-unshown");
    let mut first = launch(&dir, &root);
    first.apply_layout(0, open_in(&root));
    let tab = first.terminal_tab_in_front().unwrap();
    printed(&mut first, 0, tab, "kept\\n");
    first.save_terminal_scrollback();
    first.flush_layout_json();
    let file = saved_scrollback(&first, 0, tab);
    let saved = std::fs::read(&file).unwrap();
    drop(first);

    let mut second = launch(&dir, &root);
    second.save_terminal_scrollback();
    second.flush_layout_json();

    assert_eq!(std::fs::read(&file).unwrap(), saved);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn closing_a_terminal_tab_deletes_its_saved_scrollback() {
    let (dir, root) = scratch("scrollback-close");
    let mut app = launch(&dir, &root);
    app.apply_layout(0, open_in(&root));
    let tab = app.terminal_tab_in_front().unwrap();
    printed(&mut app, 0, tab, "soon gone\\n");
    app.save_terminal_scrollback();
    let file = saved_scrollback(&app, 0, tab);
    assert!(file.is_file());

    app.close_tabs(0, Command::close(tab));
    // OK to stopping what runs in it.
    let Some(crate::app::state::ConfirmAction::CloseTabs { wi, confirm }) =
        app.conv.confirm_prompt.take()
    else {
        panic!("the user is asked first");
    };
    assert!(file.is_file(), "nothing closed yet");
    app.close_tabs(wi, confirm.then);

    assert_eq!(app.terminal_tab_in_front(), None, "closed");
    assert!(!file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_terminal_tab_whose_directory_is_gone_starts_its_shell_in_the_worktree_root() {
    let (dir, root) = scratch("gone-cwd");
    let mut app = launch(&dir, &root);
    app.apply_layout(0, open_in(&root.join("deleted")));
    let tab = app.terminal_tab_in_front().unwrap();

    assert_eq!(app.terminal_tab_cwd(0, tab), root);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Add to Chat on a terminal tab.
#[cfg(unix)]
mod add_to_chat {
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    use super::*;
    use crate::app::add_to_chat::tests as chat;

    /// A window with terminal tab "build" in front, which has printed `text` (a `printf` format),
    /// beside chats One (current) and Two.
    fn window_on_terminal(folder: &chat::Folder, text: &str) -> Harness<'static, OxiApp> {
        let mut app = chat::app(folder);
        app.open_terminal_tab();
        let tab = app.terminal_tab_in_front().unwrap();
        printed(&mut app, 0, tab, text);
        name_build(&mut app, tab);
        chat::window(app)
    }

    fn name_build(app: &mut OxiApp, tab: TabId) {
        let root = app.layout_root(0);
        app.layouts.store.set_terminal_name(&root, tab, "build");
    }

    /// Where the focused terminal is drawn.
    fn terminal_rect(window: &Harness<'_, OxiApp>) -> egui::Rect {
        let terminal = window.ctx.memory(|memory| memory.focused());
        let terminal = terminal.expect("the terminal has focus");
        window.ctx.read_response(terminal).unwrap().rect
    }

    #[test]
    fn a_terminal_tabs_menu_adds_its_last_40_lines_to_the_chosen_chat() {
        let folder = chat::Folder::new();
        let lines = |from: usize, to: usize| -> Vec<String> {
            (from..=to).map(|n| format!("line {n}")).collect()
        };
        let text = format!("{}\\n\\n\\n", lines(1, 50).join("\\n"));
        let mut window = window_on_terminal(&folder, &text);

        let at = terminal_rect(&window).center();
        chat::pick_from_menu(&mut window, at, "Add to Chat");
        assert_eq!(chat::picker_rows(&window)[0], "One, Current");
        chat::choose_chat(&mut window, "Two");

        let app = window.state();
        assert_eq!(app.current_chat_key(), Some(app.session_key(0, 1)));
        let last_40 = lines(11, 50).join("\n");
        assert_eq!(chat::texts(&window), [chat::output(&last_40)]);
        assert!(chat::composer_focused(&window));
    }

    /// Drags over the whole first line of the focused terminal.
    fn select_first_line(window: &mut Harness<'_, OxiApp>) {
        let terminal = terminal_rect(window);
        let y = terminal.top() + 8.0;
        let (from, to) = (terminal.left() + 2.0, terminal.right() - 20.0);
        window.hover_at(egui::pos2(from, y));
        window.run_steps(1);
        window.drag_at(egui::pos2(from, y));
        window.run_steps(1);
        window.hover_at(egui::pos2(to, y));
        window.run_steps(1);
        window.drop_at(egui::pos2(to, y));
        window.run_steps(2);
    }

    #[test]
    fn a_terminal_tabs_menu_adds_the_selection_when_there_is_one() {
        let folder = chat::Folder::new();
        let mut window = window_on_terminal(&folder, "first line\\nsecond line\\n");
        select_first_line(&mut window);

        let at = terminal_rect(&window).center();
        chat::click_at(&mut window, at, egui::PointerButton::Secondary);
        assert!(window.query_by_label("Copy").is_some());
        assert!(window.query_by_label("Add to Chat").is_none());
        window.get_by_label("Add Selection to Chat").click();
        window.run_steps(4);
        chat::confirm_chat(&mut window);

        assert_eq!(chat::texts(&window), [chat::output("first line")]);
        assert!(chat::composer_focused(&window));
    }

    #[test]
    fn an_empty_terminal_tab_has_nothing_to_add_and_no_picker_opens() {
        let folder = chat::Folder::new();
        let mut app = chat::app(&folder);
        app.open_terminal_tab();
        let tab = app.terminal_tab_in_front().unwrap();
        run_sleep(&mut app, 0, tab);
        let mut window = chat::window(app);

        let at = terminal_rect(&window).center();
        chat::pick_from_menu(&mut window, at, "Add to Chat");

        let notice = "The terminal has no output to add.";
        assert!(window.query_by_label_contains(notice).is_some());
        assert!(chat::picker_rows(&window).is_empty());
        assert!(chat::texts(&window).is_empty());
    }

    /// A window with a terminal tab in front whose program handles the mouse and shows the
    /// reports it gets: "^[[<2;10;5M" is the right button going down.
    fn window_on_mouse_program(folder: &chat::Folder) -> (Harness<'static, OxiApp>, TabId) {
        let mut app = chat::app(folder);
        app.open_terminal_tab();
        let tab = app.terminal_tab_in_front().unwrap();
        let mut program = portable_pty::CommandBuilder::new("sh");
        let run = "stty raw -echo; printf '\\033[?1000h\\033[?1006hready'; exec cat -uv";
        program.args(["-c", run]);
        let ctx = egui::Context::default();
        let (session, _) = crate::terminal::TerminalSession::spawn_command(&ctx, program, 1024)
            .expect("sh starts");
        app.terminal_tabs
            .insert_for_test(&app.layout_root(0), tab, session);
        name_build(&mut app, tab);
        wait_for_text(&app, 0, tab, "ready");
        (chat::window(app), tab)
    }

    #[test]
    fn the_right_click_goes_to_a_program_that_handles_the_mouse() {
        let folder = chat::Folder::new();
        let (mut window, tab) = window_on_mouse_program(&folder);

        let at = terminal_rect(&window).center();
        chat::click_at(&mut window, at, egui::PointerButton::Secondary);

        wait_for_text(window.state(), 0, tab, "^[[<2;");
        assert!(window.query_by_label("Copy").is_none());
        assert!(window.query_by_label("Add to Chat").is_none());
    }

    #[test]
    fn the_strips_menu_over_a_program_that_handles_the_mouse_does_not_click_in_it() {
        let folder = chat::Folder::new();
        let (mut window, tab) = window_on_mouse_program(&folder);

        let in_strip = window
            .get_by_label("build, program running")
            .rect()
            .center();
        chat::pick_from_menu(&mut window, in_strip, "Add to Chat");
        assert_eq!(chat::picker_rows(&window)[0], "One, Current");
        window.key_press(egui::Key::Escape);
        window.run_steps(3);

        // The program shows clicks in order, so one on the menu would show before this one.
        let at = terminal_rect(&window).center();
        chat::click_at(&mut window, at, egui::PointerButton::Secondary);
        wait_for_text(window.state(), 0, tab, "^[[<2;");
        let shown = window.state().terminal_tab_text(0, tab).unwrap();
        assert!(!shown.contains("^[[<0;"), "{shown}");
    }

    #[test]
    fn the_strips_menu_adds_a_terminal_tab_that_is_not_in_front() {
        let folder = chat::Folder::new();
        let mut window = window_on_terminal(&folder, "first line\\nsecond line\\n");
        window.state_mut().select_session_in_workspace(0, 0);
        window.run_steps(2);
        assert_eq!(window.state().terminal_tab_in_front(), None);

        let tab = window
            .get_by_label("build, program running")
            .rect()
            .center();
        chat::pick_from_menu(&mut window, tab, "Add to Chat");
        chat::confirm_chat(&mut window);

        let output = chat::output("first line\nsecond line");
        assert_eq!(chat::texts(&window), [output]);
        assert!(chat::composer_focused(&window));
    }

    #[test]
    fn a_terminal_tab_whose_shell_has_not_started_cannot_be_added_from_the_strip() {
        let folder = chat::Folder::new();
        let mut app = chat::app(&folder);
        app.open_terminal_tab();
        app.select_session_in_workspace(0, 0);
        let mut window = chat::window(app);

        let tab = window.get_by_label("Shell 1").rect().center();
        chat::click_at(&mut window, tab, egui::PointerButton::Secondary);
        let add = window.get_by_label("Add to Chat");
        assert!(add.accesskit_node().is_disabled());
        let add = add.rect().center();
        chat::click_at(&mut window, add, egui::PointerButton::Primary);

        assert!(chat::picker_rows(&window).is_empty());
        assert!(chat::texts(&window).is_empty());
    }
}

#[cfg(unix)]
#[test]
fn a_terminals_scroll_bar_goes_through_its_scrollback() {
    use egui_kittest::kittest::Queryable as _;
    let bar = |harness: &egui_kittest::Harness<'_, OxiApp>| {
        // Its sidebar's list may have one too.
        harness
            .query_all_by_role(egui::accesskit::Role::ScrollBar)
            .map(|node| node.rect())
            .find(|rect| rect.right() > 1000.0)
    };
    let window = |text: &str| {
        let mut app = app(1);
        // Other tests save it open in the settings this app loads.
        app.conv.right_sidebar.open = false;
        app.open_terminal_tab();
        let tab = app.terminal_tab_in_front().unwrap();
        printed(&mut app, 0, tab, text);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1100.0, 700.0))
            .build_ui_state(
                |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                    0 => crate::theme::setup_style(ui.ctx()),
                    _ => app.render_main_area(ui),
                },
                app,
            );
        harness.run_steps(4);
        (harness, tab)
    };
    let up = |harness: &mut egui_kittest::Harness<'_, OxiApp>, tab| {
        let root = harness.state().layout_root(0);
        let shell = harness.state_mut().terminal_tabs.entry(&root, tab);
        shell.session.as_ref().unwrap().rows_scrolled_up()
    };

    let (short, _) = window("one line\\n");
    assert_eq!(bar(&short), None, "nothing to scroll");
    // What a full-screen program shows has no scrollback, whatever was printed before.
    let lines: String = (1..=300).map(|n| format!("line {n}\\n")).collect();
    let (full_screen, _) = window(&format!("{lines}\\033[?1049h\\nfull screen"));
    assert_eq!(bar(&full_screen), None);

    let (mut long, tab) = window(&lines);
    let lane = bar(&long).expect("there is scrollback");
    assert_eq!(lane.width(), crate::ui::scrollbar::LANE);
    assert_eq!(up(&mut long, tab), 0);
    for pressed in [true, false] {
        let pos = lane.center_top() + egui::vec2(0.0, 2.0);
        long.event(egui::Event::PointerMoved(pos));
        long.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        long.run_steps(2);
    }
    assert!(up(&mut long, tab) > 200, "{}", up(&mut long, tab));
}
