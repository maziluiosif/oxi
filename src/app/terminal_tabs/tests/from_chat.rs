//! Terminal tabs opened from a chat: its agent's terminals, driven by the agent's events, and
//! "Open in terminal", driven through the window.

use std::sync::{Arc, Mutex, mpsc};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use super::super::from_chat::single_line_command;
use super::*;
use crate::agent::AgentEvent;
use crate::app::add_to_chat::tests as chat;
use crate::model::{AssistantBlock, ChatMessage};
use crate::terminal::{PendingTerminal, TerminalProcess, TerminalSession};

/// One frame's worth of what opens and closes a chat's terminals.
fn frame(app: &mut OxiApp, ctx: &egui::Context) {
    app.follow_layout();
    app.drain_agent(ctx);
    app.sync_terminal_tabs(ctx);
}

/// The agent of chat `si` of worktree `wi` runs the shell script `script` in a terminal. Returns
/// the agent's end of it.
fn agent_runs(app: &mut OxiApp, (wi, si): (usize, usize), script: &str) -> TerminalProcess {
    let mut command = portable_pty::CommandBuilder::new("/bin/sh");
    command.args(["-c", script]);
    // As the agent starts it: it knows no window.
    let agents = egui::Context::default();
    // macOS now and then refuses a pty while other tests open theirs.
    let mut attempts = (0..20).map(|_| {
        let spawned = TerminalSession::spawn_command(&agents, command.clone(), 1024);
        if spawned.is_err() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        spawned
    });
    let (session, process) = attempts.find_map(Result::ok).expect("sh starts");
    let (tx, rx) = mpsc::channel();
    let terminal = PendingTerminal(Arc::new(Mutex::new(Some(session))));
    tx.send(AgentEvent::AcpTerminal(terminal)).unwrap();
    app.run_state_mut(app.session_key(wi, si)).agent_rx = Some(rx);
    process
}

/// Runs frames until `done`.
#[track_caller]
fn wait(app: &mut OxiApp, what: &str, done: impl Fn(&OxiApp) -> bool) {
    let ctx = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        frame(app, &ctx);
        if done(app) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "never came: {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Each group's tabs, left to right, by chat title; a terminal is "terminal".
fn groups(app: &OxiApp, wi: usize) -> Vec<Vec<String>> {
    let layout = app.layouts.store.layout(&app.layout_root(wi)).unwrap();
    let name = |tab: &TabId| match layout.tab(*tab).unwrap().key() {
        TabKey::Chat(chat) => {
            let si = app.session_of_chat(wi, chat).unwrap();
            app.conv.workspaces[wi].sessions[si].title.clone()
        }
        TabKey::Terminal => "terminal".to_owned(),
        other => panic!("{other:?}"),
    };
    let groups = layout.groups().into_iter();
    groups
        .map(|group| layout.group(group).unwrap().tabs().iter().map(name))
        .map(Iterator::collect)
        .collect()
}

/// The tab in front of each group, left to right, and the focused group's.
fn fronts(app: &OxiApp, wi: usize) -> (Vec<Option<TabId>>, Option<TabId>) {
    let layout = app.layouts.store.layout(&app.layout_root(wi)).unwrap();
    let groups = layout.groups().into_iter();
    let fronts = groups.map(|group| layout.group(group).unwrap().active());
    (fronts.collect(), layout.active_tab())
}

/// The only terminal tab of worktree `wi`.
fn terminal_of(app: &OxiApp, wi: usize) -> TabId {
    let layout = app.layouts.store.layout(&app.layout_root(wi)).unwrap();
    layout.find(&TabKey::Terminal).expect("a terminal tab")
}

/// Chat Two beside chat One, whose group has the focus.
fn split(app: &mut OxiApp) {
    app.open_chat_beside(app.session_key(0, 1));
    app.select_session_in_workspace(0, 0);
    assert_eq!(groups(app, 0), [["One"], ["Two"]]);
}

const RUNS: &str = "echo listening; exec sleep 60";

#[test]
fn an_agents_terminal_opens_behind_at_the_end_of_its_chats_group() {
    let mut app = app(1);
    split(&mut app);
    let before = fronts(&app, 0);
    let ctx = egui::Context::default();

    agent_runs(&mut app, (0, 1), RUNS);
    frame(&mut app, &ctx);
    agent_runs(&mut app, (0, 0), RUNS);
    frame(&mut app, &ctx);

    assert_eq!(groups(&app, 0), [["One", "terminal"], ["Two", "terminal"]]);
    assert_eq!(fronts(&app, 0), before);
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 0)));
}

#[test]
fn an_agents_terminal_opens_in_its_own_worktree_while_another_is_in_front() {
    let mut app = app(2);
    app.select_session_in_workspace(0, 0);
    let before = fronts(&app, 1);

    agent_runs(&mut app, (1, 0), RUNS);
    frame(&mut app, &egui::Context::default());

    assert_eq!(groups(&app, 1), [["One", "Two", "terminal"]]);
    assert_eq!(fronts(&app, 1), before);
    assert_eq!(app.conv.active_workspace, 0);
    assert_eq!(groups(&app, 0), [["One", "Two"]]);
    let tab = terminal_of(&app, 1);
    wait_for_text(&app, 1, tab, "listening");
}

#[test]
fn the_terminal_of_a_chat_without_a_tab_opens_behind_at_the_end_of_the_focused_group() {
    let mut app = app(1);
    let two = app.chat_tab_of(0, 1).unwrap();
    app.close_tabs(0, Command::close(two));
    app.open_terminal_tab();
    let shell = app.terminal_tab_in_front();
    assert!(shell.is_some());

    agent_runs(&mut app, (0, 1), RUNS);
    frame(&mut app, &egui::Context::default());

    assert_eq!(groups(&app, 0), [["One", "terminal", "terminal"]]);
    assert_eq!(app.terminal_tab_in_front(), shell);
}

/// The window, One in front, with what opens and closes a chat's terminals in every frame.
fn window(app: OxiApp) -> Harness<'static, OxiApp> {
    let mut window = Harness::builder()
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    frame(app, ui.ctx());
                    app.follow_file_tabs(true);
                    app.render_main_area(ui);
                    app.render_confirm_prompt(ui.ctx());
                }
            },
            app,
        );
    window.run_steps(6);
    window
}

/// What the agent reads of its command: the output, and the exit code once it ended.
fn read(command: &TerminalProcess) -> (String, Option<u64>) {
    let read = command.output();
    let output = read["output"].as_str().unwrap().trim().to_owned();
    (output, read["exitStatus"]["exitCode"].as_u64())
}

#[test]
fn an_agents_tab_nobody_looked_at_closes_however_its_command_ends_and_the_agent_reads_on() {
    let mut app = app(2);
    app.select_session_in_workspace(0, 0);
    let ends_at = |app: &mut OxiApp, wi: usize, how: &str, code: Option<u64>| {
        let command = agent_runs(app, (wi, 0), &format!("echo working; read go; {how}"));
        frame(app, &egui::Context::default());
        let tab = terminal_of(app, wi);
        wait_for_text(app, wi, tab, "working");
        let before = fronts(app, wi);
        if how == "killed" {
            command.kill().unwrap();
        } else {
            let root = app.layout_root(wi);
            let session = app.terminal_tabs.session_mut(&root, tab);
            session.unwrap().type_text("\n");
        }

        wait(app, how, |app| groups(app, wi) == [["One", "Two"]]);

        assert_eq!(fronts(app, wi), before);
        assert!(app.conv.confirm_prompt.is_none());
        let (output, exit) = read(&command);
        assert!(output.starts_with("working"), "{how}: {output}");
        match code {
            Some(_) => assert_eq!(exit, code, "{how}"),
            None => assert!(command.exit_status().is_some(), "{how}"),
        }
    };

    for wi in [0, 1] {
        ends_at(&mut app, wi, "exit 0", Some(0));
        ends_at(&mut app, wi, "exit 3", Some(3));
        // The program it leaves behind still has the terminal open.
        ends_at(&mut app, wi, "trap '' HUP; sleep 5 & exit 0", Some(0));
        ends_at(&mut app, wi, "killed", None);
    }
    assert_eq!(
        app.apply_layout(0, Command::Reopen),
        [],
        "nothing to reopen"
    );
}

#[test]
fn a_command_that_ended_before_it_got_a_tab_opens_none() {
    let mut app = app(1);
    let command = agent_runs(&mut app, (0, 0), "echo quick");
    assert!(ended(&command));

    frame(&mut app, &egui::Context::default());

    assert_eq!(groups(&app, 0), [["One", "Two"]]);
}

#[test]
fn an_agents_tab_the_user_looked_at_stays_when_its_command_ends() {
    let mut app = app(1);
    app.select_session_in_workspace(0, 0);
    let mut window = window(app);
    let command = agent_runs(
        window.state_mut(),
        (0, 0),
        "echo tests failed; exec sleep 60",
    );
    window.run_steps(3);
    window.get_by_label("Agent 1, program running").click();
    window.run_steps(3);
    // The sidebar lists "One" too; the strip's tab comes last.
    window.query_all_by_label("One").last().unwrap().click();
    window.run_steps(3);
    assert_eq!(window.state().terminal_tab_in_front(), None);
    let tab = terminal_of(window.state(), 0);
    wait_for_text(window.state(), 0, tab, "tests failed");

    command.kill().unwrap();
    assert!(ended(&command));
    window.run_steps(3);

    window.get_by_label("Agent 1 (exited)").click();
    window.run_steps(3);
    let app = window.state();
    assert_eq!(app.terminal_tab_in_front(), Some(tab));
    assert_eq!(
        app.terminal_tab_text(0, tab).as_deref(),
        Some("tests failed")
    );
    assert!(window.query_by_label("Restart").is_none());

    window.state_mut().close_tabs(0, Command::close(tab));
    let app = window.state();
    assert!(app.conv.confirm_prompt.is_none(), "nothing runs in it");
    assert_eq!(groups(app, 0), [["One", "Two"]]);
}

#[test]
fn a_pinned_agents_tab_stays_when_its_command_ends_and_follows_the_rule_once_unpinned() {
    let mut app = app(1);
    app.select_session_in_workspace(0, 0);
    let ctx = egui::Context::default();
    let command = agent_runs(&mut app, (0, 0), RUNS);
    frame(&mut app, &ctx);
    let unseen = terminal_of(&app, 0);
    app.pin_tab(0, unseen, true);

    command.kill().unwrap();
    assert!(ended(&command));
    frame(&mut app, &ctx);
    assert!(app.active_layout().unwrap().tab(unseen).is_some());

    app.pin_tab(0, unseen, false);
    frame(&mut app, &ctx);
    assert_eq!(groups(&app, 0), [["One", "Two"]], "nobody looked at it");

    let command = agent_runs(&mut app, (0, 0), RUNS);
    frame(&mut app, &ctx);
    let seen = terminal_of(&app, 0);
    app.pin_tab(0, seen, true);
    app.show_terminal_tab(seen);
    let mut window = window(app);
    command.kill().unwrap();
    assert!(ended(&command));
    window.run_steps(3);
    window.state_mut().pin_tab(0, seen, false);
    window.run_steps(3);
    assert_eq!(terminal_of(window.state(), 0), seen);
}

#[test]
fn go_to_terminal_passes_over_an_agents_terminal_until_the_user_has_looked_at_it() {
    let mut app = app(1);
    app.select_session_in_workspace(0, 0);
    let mut window = window(app);
    let _command = agent_runs(window.state_mut(), (0, 0), RUNS);
    window.run_steps(3);
    let agents = terminal_of(window.state(), 0);

    window.state_mut().go_to_terminal(false);
    let own = window.state().terminal_tab_in_front();
    assert_eq!(groups(window.state(), 0)[0].len(), 4, "a new one opens");
    assert_ne!(own, Some(agents));

    let chat = window.state().chat_tab_of(0, 0).unwrap();
    for tab in [agents, chat] {
        window.state_mut().show_tab(tab);
        window.run_steps(3);
    }
    window.state_mut().go_to_terminal(false);
    assert_eq!(window.state().terminal_tab_in_front(), Some(agents));
}

#[test]
fn closing_an_agents_tab_by_hand_asks_first_and_then_stops_its_command() {
    let mut app = app(1);
    app.select_session_in_workspace(0, 0);
    let mut window = window(app);
    let command = agent_runs(window.state_mut(), (0, 0), RUNS);
    window.run_steps(3);
    let tab = terminal_of(window.state(), 0);
    wait_for_text(window.state(), 0, tab, "listening");
    let close = |window: &mut Harness<'_, OxiApp>, answer: &str| {
        window.state_mut().close_tabs(0, Command::close(tab));
        window.run_steps(3);
        assert!(window.query_by_label("Close terminal?").is_some());
        // A banner in the chat may have a "Close" too. The prompt is drawn over everything.
        window.query_all_by_label(answer).last().unwrap().click();
        window.run_steps(4);
    };

    close(&mut window, "Cancel");
    assert!(window.query_by_label("Agent 1, program running").is_some());
    assert_eq!(command.exit_status(), None);

    close(&mut window, "Close");
    assert_eq!(groups(window.state(), 0), [["One", "Two"]]);
    assert!(ended(&command), "its command was stopped");
    assert_eq!(read(&command).0, "listening");
}

#[test]
fn the_window_repaints_when_an_agents_command_ends() {
    // The strip alone: the composer's cursor blinks.
    let mut window = Harness::builder().build_ui_state(
        |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
            0 => crate::theme::apply_theme(ui.ctx(), "dark"),
            _ => {
                frame(app, ui.ctx());
                app.render_focused_tab_strip(ui);
            }
        },
        app(1),
    );
    let command = agent_runs(window.state_mut(), (0, 0), RUNS);
    window.run_steps(3);
    let tab = terminal_of(window.state(), 0);
    wait_for_text(window.state(), 0, tab, "listening");
    settle(&mut window);

    command.kill().unwrap();
    assert!(ended(&command));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !window.ctx.has_requested_repaint() {
        assert!(std::time::Instant::now() < deadline, "never repainted");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    window.run_steps(1);
    assert_eq!(groups(window.state(), 0), [["One", "Two"]]);
}

#[test]
fn an_agents_terminal_does_not_come_back_after_a_restart_and_its_output_is_not_saved() {
    let (dir, root) = scratch("agents-restart");
    let mut first = launch(&dir, &root);
    let command = agent_runs(&mut first, (0, 0), RUNS);
    frame(&mut first, &egui::Context::default());
    let tab = terminal_of(&first, 0);
    first.show_terminal_tab(tab);
    wait_for_text(&first, 0, tab, "listening");

    // What quitting does.
    first.save_terminal_scrollback();
    first.save_terminal_titles();
    first.flush_layout_json();
    assert!(!saved_scrollback(&first, 0, tab).exists());
    drop(first);

    assert!(ended(&command), "it ends with oxi");
    let second = launch(&dir, &root);
    assert_eq!(groups(&second, 0), [["One", "Two"]]);
    assert_eq!(second.terminal_tab_in_front(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn until_the_tabs_have_loaded_an_agents_command_runs_without_a_tab() {
    let mut app = unloaded_app(1);
    let ctx = egui::Context::default();
    let command = agent_runs(&mut app, (0, 1), RUNS);
    let quick = "echo done; exit 4";
    frame(&mut app, &ctx);
    let ended_early = agent_runs(&mut app, (0, 0), quick);
    frame(&mut app, &ctx);
    assert!(ended(&ended_early));
    let printed = |command: &TerminalProcess| {
        let command = command.clone();
        move |_: &OxiApp| read(&command).0 == "listening"
    };
    wait(&mut app, "the output", printed(&command));
    assert_eq!(command.exit_status(), None);
    assert_eq!(read(&ended_early), ("done".to_owned(), Some(4)));

    app.restore_layouts();
    frame(&mut app, &ctx);

    assert_eq!(groups(&app, 0), [["One", "Two", "terminal"]]);
    let tab = terminal_of(&app, 0);
    assert_eq!(app.terminal_tab_text(0, tab).as_deref(), Some("listening"));
    assert_eq!(command.exit_status(), None);
}

#[test]
fn with_no_folder_open_an_agents_command_runs_without_a_tab_until_a_folder_is() {
    let mut app = unloaded_app(1);
    app.conv.no_workspace = true;
    let ctx = egui::Context::default();
    let command = agent_runs(&mut app, (0, 0), RUNS);
    let printed = command.clone();
    wait(&mut app, "the output", |_| read(&printed).0 == "listening");
    assert_eq!(app.active_layout(), None);
    assert_eq!(command.exit_status(), None);

    // Opening a folder drops the hidden workspace, and with it the chat.
    let (dir, folder) = scratch("agents-no-folder");
    app.open_workspace_path(folder.to_string_lossy().into_owned());
    assert!(!app.conv.no_workspace);
    frame(&mut app, &ctx);

    assert_eq!(app.active_layout().unwrap().find(&TabKey::Terminal), None);
    assert!(ended(&command), "nothing else could stop it");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_command_without_a_tab_ends_with_its_worktree_and_with_no_other() {
    let mut app = unloaded_app(3);
    // The hidden workspace of an app without a folder can share its root with a folder.
    app.conv.workspaces[2].root_path = root(1);
    let ctx = egui::Context::default();
    let first = agent_runs(&mut app, (1, 0), RUNS);
    frame(&mut app, &ctx);
    let second = agent_runs(&mut app, (2, 0), RUNS);
    frame(&mut app, &ctx);

    app.remove_workspace(0);
    frame(&mut app, &ctx);
    assert_eq!(first.exit_status(), None);

    app.remove_workspace(0);
    assert!(ended(&first));
    frame(&mut app, &ctx);
    assert_eq!(second.exit_status(), None);

    app.remove_workspace(0);
    assert!(ended(&second));
}

#[test]
fn multi_line_commands_become_one_line() {
    assert_eq!(single_line_command("cargo test"), "cargo test");
    assert_eq!(single_line_command("cd src\nls -la\n"), "cd src; ls -la");
    assert_eq!(
        single_line_command("cargo build \\\n  --release\nls"),
        "cargo build --release; ls"
    );
}

/// Chat One has run `command`, which its transcript shows.
fn ran(app: &mut OxiApp, command: &str) {
    let mut reply = ChatMessage::streaming_assistant(None);
    reply.blocks.push(AssistantBlock::Tool {
        tool_call_id: "ran".into(),
        name: "bash".into(),
        args_summary: Some(serde_json::json!({ "command": command }).to_string()),
        output: String::new(),
        diff: None,
        is_error: Some(false),
        full_output_path: None,
        output_truncated: false,
        metadata: None,
    });
    reply.blocks.push(AssistantBlock::Answer("Done.".into()));
    reply.finish_streaming();
    let one = &mut app.conv.workspaces[0].sessions[0];
    one.messages = vec![ChatMessage::user("run it", &[]), reply];
}

/// Where the window paints `text`.
#[track_caller]
fn at(window: &Harness<'_, OxiApp>, text: &str) -> egui::Pos2 {
    let mut shapes = window.output().shapes.iter();
    let painted = shapes.find_map(|clipped| match &clipped.shape {
        egui::Shape::Text(shape) if shape.galley.text().contains(text) => {
            Some(shape.visual_bounding_rect().center())
        }
        _ => None,
    });
    painted.expect(text)
}

/// Unfolds what the agent did in chat One, and picks "Open in terminal" in the menu of the
/// command it ran.
fn open_in_terminal(window: &mut Harness<'_, OxiApp>, command: &str) {
    let worked = at(window, "Worked");
    chat::click_at(window, worked, egui::PointerButton::Primary);
    window.run_steps(20);
    let ran = at(window, command);
    chat::pick_from_menu(window, ran, "Open in terminal");
}

#[test]
fn open_in_terminal_opens_a_focused_terminal_in_front_with_the_command_typed() {
    let mut app = app(1);
    app.select_session_in_workspace(0, 0);
    ran(&mut app, "echo from the chat");
    let mut window = window(app);

    open_in_terminal(&mut window, "echo from the chat");

    let app = window.state();
    assert_eq!(groups(app, 0), [["One", "Two", "terminal"]]);
    let tab = app.terminal_tab_in_front().expect("the terminal in front");
    assert!(app.terminal_tab_focused(&window.ctx));
    assert_eq!(app.terminal_tab_cwd(0, tab), app.layout_root(0));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        window.run_steps(1);
        let shown = window.state().terminal_tab_text(0, tab);
        if shown.is_some_and(|shown| shown.contains("echo from the chat")) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "never typed");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn while_split_open_in_terminal_opens_in_the_group_the_chat_is_not_in() {
    let mut app = app(1);
    split(&mut app);
    ran(&mut app, "echo from the chat");
    let one = app.chat_tab_of(0, 0);
    let mut window = window(app);

    open_in_terminal(&mut window, "echo from the chat");

    let app = window.state();
    assert_eq!(groups(app, 0), [vec!["One"], vec!["Two", "terminal"]]);
    let terminal = app.terminal_tab_in_front();
    assert!(terminal.is_some());
    assert_eq!(fronts(app, 0), (vec![one, terminal], terminal));
    assert!(app.terminal_tab_focused(&window.ctx));
}

/// Chat `si` of the active worktree asks to open `command` in a terminal.
fn ask(app: &mut OxiApp, ctx: &egui::Context, si: usize, command: &str) {
    crate::ui::messages::request_terminal_command(ctx, command);
    app.take_terminal_command(ctx, app.session_key(app.conv.active_workspace, si));
}

#[test]
fn a_chat_in_the_group_without_focus_keeps_its_place_in_front() {
    let mut app = app(1);
    split(&mut app);
    let two = app.chat_tab_of(0, 1);
    let ctx = egui::Context::default();

    ask(&mut app, &ctx, 1, "ls");
    frame(&mut app, &ctx);

    assert_eq!(groups(&app, 0), [vec!["One", "terminal"], vec!["Two"]]);
    let terminal = app.terminal_tab_in_front();
    assert_eq!(fronts(&app, 0), (vec![terminal, two], terminal));
}

#[test]
fn a_command_is_typed_once_at_the_prompt_and_not_run() {
    let (dir, _) = scratch("typed-command");
    let gate = dir.join("gate");
    let mut app = app(1);
    let ctx = egui::Context::default();
    ask(&mut app, &ctx, 0, "echo typed \\\n  once\n");
    frame(&mut app, &ctx);
    let tab = app.terminal_tab_in_front().unwrap();

    // A shell whose prompt takes a while to come.
    let mut sh = portable_pty::CommandBuilder::new("/bin/sh");
    let slow = format!(
        "until [ -e '{}' ]; do sleep 0.01; done; exec env PS1='ready> ' sh -i",
        gate.display()
    );
    sh.args(["-c", &slow]);
    sh.env_remove("ENV");
    let mut attempts = (0..20).map(|_| {
        let spawned = TerminalSession::spawn_shell_for_test(&ctx, sh.clone());
        if spawned.is_err() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        spawned
    });
    let session = attempts.find_map(Result::ok).expect("sh starts");
    app.terminal_tabs
        .insert_for_test(&app.layout_root(0), tab, session);
    for _ in 0..40 {
        frame(&mut app, &ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(app.terminal_tab_text(0, tab), None, "nothing typed yet");
    std::fs::write(&gate, "").unwrap();

    wait(&mut app, "the command", |app| {
        let shown = app.terminal_tab_text(0, tab);
        shown.is_some_and(|shown| shown.contains("once"))
    });

    // Long enough for a second one, or for its output.
    for _ in 0..30 {
        frame(&mut app, &ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let shown = app.terminal_tab_text(0, tab).unwrap();
    assert_eq!(shown, "ready> echo typed once");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_command_waits_for_a_shell_that_starts_on_the_second_try() {
    let mut app = app(1);
    let ctx = egui::Context::default();
    ask(&mut app, &ctx, 0, "echo in the end");
    frame(&mut app, &ctx);
    let tab = app.terminal_tab_in_front().unwrap();
    let root = app.layout_root(0);
    app.terminal_tabs.entry(&root, tab).error = Some("no more ptys".into());
    frame(&mut app, &ctx);

    app.restart_terminal_tab(&ctx, 0, tab);
    app.start_terminal_tab_shell(&ctx, 0, tab, (24, 80));

    wait(&mut app, "the command", |app| {
        let shown = app.terminal_tab_text(0, tab);
        shown.is_some_and(|shown| shown.contains("echo in the end"))
    });
}

#[test]
fn while_the_tabs_load_the_command_asked_for_last_waits_for_them() {
    let mut app = unloaded_app(1);
    let ctx = egui::Context::default();

    for command in ["echo first", "echo second"] {
        ask(&mut app, &ctx, 0, command);
        frame(&mut app, &ctx);
        let notice = app.current_composer_notice().unwrap();
        assert!(notice.starts_with("This project's tabs are still loading"));
    }
    // ⌘T and Ctrl+` ask for no other one.
    app.open_terminal_tab();
    app.go_to_terminal(false);
    app.restore_layouts();
    frame(&mut app, &ctx);
    frame(&mut app, &ctx);

    assert_eq!(groups(&app, 0), [["One", "Two", "terminal"]]);
    let tab = app.terminal_tab_in_front().expect("the terminal in front");
    app.start_terminal_tab_shell(&ctx, 0, tab, (24, 80));
    wait(&mut app, "the command", |app| {
        let shown = app.terminal_tab_text(0, tab);
        shown.is_some_and(|shown| shown.contains("echo second"))
    });
}

#[test]
fn leaving_the_worktree_while_its_tabs_load_gives_the_terminal_up() {
    let mut app = unloaded_app(2);
    let ctx = egui::Context::default();
    ask(&mut app, &ctx, 0, "ls");
    frame(&mut app, &ctx);

    app.conv.active_workspace = 1;
    frame(&mut app, &ctx);
    app.conv.active_workspace = 0;
    app.restore_layouts();
    frame(&mut app, &ctx);

    assert_eq!(groups(&app, 0), [["One", "Two"]]);
    assert_eq!(groups(&app, 1), [["One", "Two"]]);
}

#[test]
fn with_no_folder_open_open_in_terminal_only_says_so() {
    let mut app = unloaded_app(1);
    app.conv.no_workspace = true;
    let ctx = egui::Context::default();

    ask(&mut app, &ctx, 0, "ls");
    frame(&mut app, &ctx);

    let notice = app.current_composer_notice().unwrap();
    assert!(notice.starts_with("Open a project first"), "{notice}");
    assert!(app.terminal_tabs.wanted.is_none());
}
