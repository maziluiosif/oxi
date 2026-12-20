//! Terminal tabs, driven through the app the way the UI drives them: ⌘T, worktree switches,
//! closing, restarts. The tab rules themselves are covered in `layout/tests.rs`.

use std::path::{Path, PathBuf};

use eframe::egui;

use super::*;
use crate::app::SessionKey;
use crate::app::layout::TabKey;
use crate::app::state::Workspace;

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
fn terminal_tabs_keep_running_across_tab_and_worktree_switches_past_the_panels_limit() {
    let worktrees = crate::app::terminal_panel::MAX_PARKED_WORKSPACES + 2;
    let mut app = app(worktrees);
    let ctx = egui::Context::default();
    let mut tabs = Vec::new();
    for wi in 0..worktrees {
        app.select_session_in_workspace(wi, 0);
        app.open_terminal_tab();
        let tab = app.terminal_tab_in_front().unwrap();
        app.start_terminal_tab_shell(&ctx, wi, tab);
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
        app.layouts = crate::app::chat_tabs::Layouts::load_from(path.clone());
        app.restore_layouts();
        app
    };

    let mut first = launch();
    first.apply_layout(
        0,
        Command::OpenTerminal {
            cwd: server.clone(),
        },
    );
    let tab = first.terminal_tab_in_front().unwrap();
    first.start_terminal_tab_shell(&egui::Context::default(), 0, tab);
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
    assert_eq!(
        key(ctrl, Key::T, KeyFocus::TerminalPanel),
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
    assert_eq!(
        key(ctrl, Key::W, KeyFocus::TerminalPanel),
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

    for focus in [
        KeyFocus::Other,
        KeyFocus::Editor,
        KeyFocus::TerminalTab,
        KeyFocus::TerminalPanel,
    ] {
        assert_eq!(key(cmd, Key::T, focus), Some(TabCommandKey::NewTerminal));
    }
    assert_eq!(
        key(cmd, Key::W, KeyFocus::Other),
        Some(TabCommandKey::Close)
    );
    assert_eq!(
        key(cmd, Key::W, KeyFocus::TerminalPanel),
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
fn new_file_is_option_cmd_n_on_mac_and_has_no_keys_elsewhere() {
    use egui::{Key, Modifiers};
    let cmd = Modifiers::MAC_CMD.plus(Modifiers::COMMAND);
    let option_cmd = cmd.plus(Modifiers::ALT);
    let mac = |modifiers, key, focus| tab_command_key(modifiers, key, true, focus);

    for focus in [
        KeyFocus::Other,
        KeyFocus::Editor,
        KeyFocus::TerminalTab,
        KeyFocus::TerminalPanel,
    ] {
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
                _ => app.render_tab_strip(ui),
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

    harness.get_by_label("+").click();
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
