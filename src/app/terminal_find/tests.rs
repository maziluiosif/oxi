//! Find in a terminal, driven through the window: the keys, the bar and the menu, then what the
//! bar and the terminal show.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use crate::agent::ApprovalDecision;
use crate::app::OxiApp;
use crate::app::add_to_chat::tests as chat;
use crate::app::layout::{Command, TabId};
use crate::app::terminal_tabs::KeyFocus;
use crate::terminal::TerminalSession;

const CMD: egui::Modifiers = egui::Modifiers::COMMAND;
const CMD_SHIFT: egui::Modifiers = CMD.plus(egui::Modifiers::SHIFT);
const NONE: egui::Modifiers = egui::Modifiers::NONE;

/// A terminal that has printed `text` (a `printf` format) and then shows every byte it gets:
/// Ctrl+G as `^G`.
fn echoing(text: &str) -> TerminalSession {
    running(&format!(
        "stty raw -echo; printf '{text}\\r\\n<ready>'; exec cat -uv"
    ))
}

/// A terminal running `run`, once it has printed "<ready>".
fn running(run: &str) -> TerminalSession {
    let mut program = portable_pty::CommandBuilder::new("sh");
    program.args(["-c", run]);
    let ctx = egui::Context::default();
    // macOS now and then refuses a pty while other tests open theirs ("openpty: … code: -6").
    let mut attempts = (0..20).map(|_| {
        let spawned = TerminalSession::spawn_command(&ctx, program.clone(), 1024);
        if spawned.is_err() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        spawned
    });
    let (terminal, _) = attempts.find_map(Result::ok).expect("sh starts");
    wait_for(&terminal, "<ready>");
    terminal
}

fn shown(terminal: &TerminalSession) -> String {
    terminal
        .recent_output_snippet(usize::MAX)
        .unwrap_or_default()
}

#[track_caller]
fn wait_for(terminal: &TerminalSession, text: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !shown(terminal).contains(text) {
        assert!(std::time::Instant::now() < deadline, "{text} never showed");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Opens a terminal tab in front that has printed `text`.
fn open_terminal_tab(app: &mut OxiApp, text: &str) -> TabId {
    open_tab_on(app, echoing(text))
}

fn open_tab_on(app: &mut OxiApp, terminal: TerminalSession) -> TabId {
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    let root = app.layout_root(0);
    app.terminal_tabs.insert_for_test(&root, tab, terminal);
    tab
}

/// Opens a terminal tab in front that prints what [`print`] gives it.
fn open_printing_tab(app: &mut OxiApp) -> TabId {
    open_tab_on(app, running("stty -echo; echo '<ready>'; exec cat"))
}

/// Prints `lines` in terminal tab `tab`, and waits for the last of them to show.
fn print(window: &mut Harness<'_, OxiApp>, tab: TabId, lines: &[String]) {
    let root = window.state().layout_root(0);
    let session = window.state_mut().terminal_tabs.session_mut(&root, tab);
    let session = session.expect("the shell runs");
    for line in lines {
        session.type_text(&format!("{line}\n"));
    }
    wait_for(session, lines.last().unwrap());
}

fn session<'a>(window: &'a Harness<'_, OxiApp>, tab: TabId) -> &'a TerminalSession {
    let app = window.state();
    let session = app.terminal_tabs.session(&app.layout_root(0), tab);
    session.expect("the shell runs")
}

fn press(window: &mut Harness<'_, OxiApp>, modifiers: egui::Modifiers, key: egui::Key) {
    window.key_press_modifiers(modifiers, key);
    window.run_steps(3);
}

fn type_text(window: &mut Harness<'_, OxiApp>, text: &str) {
    window.event(egui::Event::Text(text.to_owned()));
    window.run_steps(3);
}

/// What the find bar's field holds. `None` while no bar shows.
fn query(window: &Harness<'_, OxiApp>) -> Option<String> {
    let field = window.query_by_role(egui::accesskit::Role::TextInput)?;
    Some(field.value().unwrap_or_default())
}

fn field_focused(window: &Harness<'_, OxiApp>) -> bool {
    window
        .query_by_role(egui::accesskit::Role::TextInput)
        .is_some_and(|field| field.is_focused())
}

/// Every text painted in the last frame, with its position.
fn painted(window: &Harness<'_, OxiApp>) -> Vec<(egui::Pos2, String)> {
    fn collect(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, String)>) {
        match shape {
            egui::Shape::Text(text) => out.push((text.pos, text.galley.text().to_owned())),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &window.output().shapes {
        collect(&clipped.shape, &mut out);
    }
    out
}

/// The bar's count: "2/3", or "0 matches". `None` when it shows none.
fn count(window: &Harness<'_, OxiApp>) -> Option<String> {
    painted(window).into_iter().find_map(|(_, text)| {
        let of =
            |(n, total): (&str, &str)| n.parse::<u32>().is_ok() && total.parse::<u32>().is_ok();
        (text == "0 matches" || text.split_once('/').is_some_and(of)).then_some(text)
    })
}

/// The terminal lines with a highlighted match, and the one with the current match.
fn highlighted(window: &Harness<'_, OxiApp>) -> (Vec<String>, Option<String>) {
    let accent = crate::theme::c_accent();
    let (other, current) = (accent.linear_multiply(0.22), accent.linear_multiply(0.48));
    let painted = painted(window);
    let line_at = |rect: egui::Rect| {
        let line = painted
            .iter()
            .rfind(|(pos, _)| (pos.y - rect.top()).abs() < 0.5 && pos.x <= rect.left() + 0.5);
        let (_, text) = line.expect("text under the highlight");
        text.trim_end().to_owned()
    };
    let (mut lines, mut current_line) = (Vec::new(), None);
    for clipped in &window.output().shapes {
        if let egui::Shape::Rect(shape) = &clipped.shape {
            if shape.fill == current {
                current_line = Some(line_at(shape.rect));
            }
            if shape.fill == other || shape.fill == current {
                lines.push(line_at(shape.rect));
            }
        }
    }
    (lines, current_line)
}

#[test]
fn cmd_f_in_a_terminal_tab_opens_its_find_bar_and_no_other_find() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(
        &mut app,
        "error one\\r\\nfine\\r\\nerror two\\r\\nerror three",
    );
    let mut window = chat::shortcut::whole_window(app);
    assert_eq!(query(&window), None);

    press(&mut window, CMD, egui::Key::F);

    assert_eq!(query(&window).as_deref(), Some(""));
    assert!(field_focused(&window));
    assert!(!window.state().chat_find_open());
    assert!(!window.state().conv.editor.find_open);

    type_text(&mut window, "ERROR");

    assert_eq!(query(&window).as_deref(), Some("ERROR"));
    assert_eq!(count(&window).as_deref(), Some("3/3"), "from the newest");
    let (lines, current) = highlighted(&window);
    assert_eq!(lines, ["error one", "error two", "error three"]);
    assert_eq!(current.as_deref(), Some("error three"));
    let shell = shown(session(&window, tab));
    assert!(shell.ends_with("<ready>"), "the shell gets none: {shell}");
}

#[test]
fn an_open_search_starts_over_in_a_restarted_shell() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let mut terminal = echoing("error one\\r\\nerror two\\r\\nerror three");
    // Not an agent's, which can't be restarted.
    terminal.process = None;
    let tab = open_tab_on(&mut app, terminal);
    let root = app.layout_root(0);
    app.layouts.store.set_terminal_name(&root, tab, "api");
    let mut window = chat::shortcut::whole_window(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    press(&mut window, NONE, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("1/3"));

    // macOS may refuse the new shell's pty too.
    for _ in 0..20 {
        let at = window.get_by_label("api").rect().center();
        chat::pick_from_menu(&mut window, at, "Restart Shell");
        if window.query_by_label_contains("Failed to start").is_none() {
            break;
        }
    }
    window.run_steps(3);

    let shell = shown(session(&window, tab));
    assert!(shell.contains("— restarted —"), "{shell}");
    assert_eq!(query(&window).as_deref(), Some("error"));
    assert_eq!(count(&window).as_deref(), Some("3/3"), "from the newest");
    let (lines, current) = highlighted(&window);
    assert_eq!(lines, ["error one", "error two", "error three"]);
    assert_eq!(current.as_deref(), Some("error three"));
}

#[test]
fn enter_and_cmd_g_step_through_the_matches_and_escape_goes_back_to_the_terminal() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(&mut app, "error one\\r\\nerror two\\r\\nerror three");
    let mut window = chat::shortcut::whole_window(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");

    let steps = [
        (NONE, egui::Key::Enter, "1/3", "error one"),
        (NONE, egui::Key::Enter, "2/3", "error two"),
        (egui::Modifiers::SHIFT, egui::Key::Enter, "1/3", "error one"),
        (CMD_SHIFT, egui::Key::G, "3/3", "error three"),
        (CMD, egui::Key::G, "1/3", "error one"),
    ];
    for (modifiers, key, at, line) in steps {
        press(&mut window, modifiers, key);
        assert_eq!(count(&window).as_deref(), Some(at), "{modifiers:?} {key:?}");
        assert_eq!(highlighted(&window).1.as_deref(), Some(line));
        assert!(field_focused(&window), "{modifiers:?} {key:?}");
    }

    // Also with the keys in the terminal.
    let terminal = window.get_by_label("Close").rect().center() + egui::vec2(0.0, 200.0);
    chat::click_at(&mut window, terminal, egui::PointerButton::Primary);
    assert!(!field_focused(&window));
    press(&mut window, CMD, egui::Key::G);
    assert_eq!(count(&window).as_deref(), Some("2/3"));
    press(&mut window, CMD_SHIFT, egui::Key::G);
    assert_eq!(count(&window).as_deref(), Some("1/3"));
    press(&mut window, CMD, egui::Key::F);
    assert!(field_focused(&window));

    press(&mut window, NONE, egui::Key::Escape);

    assert_eq!(query(&window), None);
    assert_eq!(highlighted(&window), (Vec::new(), None));
    type_text(&mut window, "typed");
    wait_for(session(&window, tab), "typed");
    let shell = shown(session(&window, tab));
    assert!(shell.ends_with("<ready>typed"), "none of the keys: {shell}");
}

/// The chat at `key` asks to run a command. Its answer arrives on the returned channel.
fn ask_approval(
    app: &mut OxiApp,
    key: crate::app::SessionKey,
) -> std::sync::mpsc::Receiver<ApprovalDecision> {
    let (answer, answers) = std::sync::mpsc::channel();
    let run = app.run_state_mut(key);
    run.waiting_response = true;
    run.approval_tx = Some(answer);
    run.pending_approval = Some(crate::app::PendingApproval {
        name: "bash".into(),
        summary: "cargo test".into(),
        allow_prefix: None,
        elicitation: None,
    });
    answers
}

#[test]
fn enter_and_escape_in_the_find_bar_do_not_answer_the_approval_of_the_chat_beside_it() {
    for chat_on_the_left in [true, false] {
        let folder = chat::Folder::new();
        let mut app = chat::app(&folder);
        let chat = app.session_key(0, 0);
        let tab = open_terminal_tab(&mut app, "error one\\r\\nerror two");
        let on_the_right = if chat_on_the_left {
            tab
        } else {
            app.chat_tabs(0).unwrap()[0].tab
        };
        app.apply_layout(0, Command::Split(on_the_right));
        app.select_session_in_workspace(0, 0);
        app.show_terminal_tab(tab);
        let answers = ask_approval(&mut app, chat);
        let mut window = chat::shortcut::whole_window(app);
        let card = window.get_by_label("Allow once").rect().center().x;
        assert_eq!(card < 550.0, chat_on_the_left);

        press(&mut window, CMD, egui::Key::F);
        type_text(&mut window, "error");
        press(&mut window, NONE, egui::Key::Enter);
        assert_eq!(count(&window).as_deref(), Some("1/2"));
        assert!(answers.try_recv().is_err(), "left: {chat_on_the_left}");
        press(&mut window, NONE, egui::Key::Escape);
        assert_eq!(query(&window), None);
        assert!(answers.try_recv().is_err(), "left: {chat_on_the_left}");
    }
}

#[test]
fn each_terminal_tab_keeps_its_own_search_across_tab_and_worktree_switches() {
    let (folder, other_folder) = (chat::Folder::new(), chat::Folder::new());
    let mut app = chat::app(&folder);
    let other_worktree = chat::app(&other_folder).conv.workspaces.remove(0);
    app.conv.workspaces.push(other_worktree);
    app.layout_chats_changed(1);
    let first = open_terminal_tab(&mut app, "error one\\r\\nerror two\\r\\nerror three");
    let second = open_terminal_tab(&mut app, "warning one\\r\\nwarning two");
    let mut window = chat::shortcut::whole_window(app);
    let show = |window: &mut Harness<'_, OxiApp>, tab| {
        window.state_mut().show_terminal_tab(tab);
        window.run_steps(3);
    };

    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "warning");
    press(&mut window, NONE, egui::Key::Enter);
    show(&mut window, first);
    assert_eq!(query(&window), None, "only the other tab is searched");
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("2/3"));

    show(&mut window, second);
    assert_eq!(query(&window).as_deref(), Some("warning"));
    assert_eq!(count(&window).as_deref(), Some("1/2"));

    window.state_mut().select_session_in_workspace(1, 0);
    window.run_steps(3);
    assert_eq!(query(&window), None);
    window.state_mut().select_session_in_workspace(0, 0);
    window.run_steps(3);
    assert_eq!(query(&window), None);
    show(&mut window, first);
    assert_eq!(query(&window).as_deref(), Some("error"));
    assert_eq!(count(&window).as_deref(), Some("2/3"));
    let current = highlighted(&window).1;
    assert_eq!(current.as_deref(), Some("error two"));
}

/// The middle of the terminal in front, wherever the keys are.
fn terminal_centre(window: &Harness<'_, OxiApp>) -> egui::Pos2 {
    let ready = painted(window)
        .into_iter()
        .find(|(_, text)| text.contains("<ready>"));
    let (line, _) = ready.expect("the terminal shows");
    line + egui::vec2(300.0, 100.0)
}

#[test]
fn the_terminals_menu_opens_find_on_the_selection() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    open_terminal_tab(&mut app, "error\\r\\nerror two");
    let mut window = chat::shortcut::whole_window(app);
    let first_line = painted(&window)
        .into_iter()
        .find(|(_, text)| text.trim_end() == "error");
    let (line, _) = first_line.expect("the first line shows");
    let (from, to) = (line + egui::vec2(2.0, 8.0), line + egui::vec2(200.0, 8.0));
    window.hover_at(from);
    window.run_steps(1);
    window.drag_at(from);
    window.run_steps(1);
    window.hover_at(to);
    window.run_steps(1);
    window.drop_at(to);
    window.run_steps(2);

    let at = terminal_centre(&window);
    chat::pick_from_menu(&mut window, at, "Find in Terminal");

    assert_eq!(query(&window).as_deref(), Some("error"));
    assert_eq!(count(&window).as_deref(), Some("2/2"));
    assert!(field_focused(&window));
    // The query is selected, so typing replaces it.
    type_text(&mut window, "two");
    assert_eq!(query(&window).as_deref(), Some("two"));
    assert_eq!(count(&window).as_deref(), Some("1/1"));
}

#[test]
fn a_program_that_handles_the_mouse_gets_the_right_click_instead_of_the_menu() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(&mut app, "\\033[?1000h\\033[?1006h");
    let mut window = chat::shortcut::whole_window(app);

    let at = terminal_centre(&window);
    chat::click_at(&mut window, at, egui::PointerButton::Secondary);

    wait_for(session(&window, tab), "^[[<2;");
    assert!(window.query_by_label("Find in Terminal").is_none());
    // The key still works.
    press(&mut window, CMD, egui::Key::F);
    assert!(field_focused(&window));
}

/// Lines `from` to `to`, those in `errors` as "error n" and the others as "line n".
fn lines(from: usize, to: usize, errors: &[usize]) -> Vec<String> {
    let line = |n| match errors.contains(&n) {
        true => format!("error {n}"),
        false => format!("line {n}"),
    };
    (from..=to).map(line).collect()
}

#[test]
fn opening_the_bar_over_a_full_terminal_keeps_its_last_lines() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_printing_tab(&mut app);
    let mut window = chat::shortcut::whole_window(app);
    print(&mut window, tab, &lines(1, 100, &[99, 100]));
    window.run_steps(1);
    let before = shown(session(&window, tab));

    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");

    assert_eq!(shown(session(&window, tab)), before);
    assert_eq!(count(&window).as_deref(), Some("2/2"));
    let (lines, current) = highlighted(&window);
    assert_eq!(lines, ["error 99", "error 100"]);
    assert_eq!(current.as_deref(), Some("error 100"));
}

#[test]
fn output_that_arrives_keeps_the_current_match_and_is_searched_at_most_every_250_ms() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_printing_tab(&mut app);
    let mut window = chat::shortcut::whole_window(app);
    print(&mut window, tab, &lines(1, 100, &[20, 50, 80]));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("2/3"));
    assert_eq!(highlighted(&window).1.as_deref(), Some("error 50"));

    let rescan_due = std::time::Duration::from_millis(260);
    std::thread::sleep(rescan_due);
    let before = std::time::Instant::now();
    print(&mut window, tab, &lines(101, 101, &[101]));
    window.run_steps(2);
    assert_eq!(count(&window).as_deref(), Some("2/4"));
    print(&mut window, tab, &lines(102, 104, &[104]));
    window.run_steps(1);
    let at = count(&window);
    if before.elapsed() < std::time::Duration::from_millis(250) {
        assert_eq!(at.as_deref(), Some("2/4"), "not searched again yet");
    }
    std::thread::sleep(rescan_due);
    window.run_steps(2);

    assert_eq!(count(&window).as_deref(), Some("2/5"));
    let current = highlighted(&window).1;
    assert_eq!(current.as_deref(), Some("error 50"));
}

#[test]
fn the_find_field_counts_as_the_terminal_so_the_close_key_closes_its_tab() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(&mut app, "error one");
    let mut window = chat::shortcut::whole_window(app);
    press(&mut window, CMD, egui::Key::F);
    assert!(field_focused(&window));
    assert_eq!(window.state().key_focus(&window.ctx), KeyFocus::TerminalTab);

    // `cat` runs in it, so closing it asks first.
    let close = if cfg!(target_os = "macos") {
        CMD.plus(egui::Modifiers::MAC_CMD)
    } else {
        CMD_SHIFT.plus(egui::Modifiers::CTRL)
    };
    press(&mut window, close, egui::Key::W);

    let app = window.state();
    assert!(app.confirm_prompt_open());
    assert_eq!(app.terminal_tab_in_front(), Some(tab));
}

#[test]
fn ctrl_g_goes_to_the_shell_unless_the_bar_is_open() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(&mut app, "error one");
    let mut window = chat::shortcut::whole_window(app);
    let ctrl = CMD.plus(egui::Modifiers::CTRL);

    press(&mut window, ctrl, egui::Key::G);
    wait_for(session(&window, tab), "^G");

    press(&mut window, CMD, egui::Key::F);
    let terminal = terminal_centre(&window);
    chat::click_at(&mut window, terminal, egui::PointerButton::Primary);
    press(&mut window, CMD, egui::Key::G);
    type_text(&mut window, "typed");
    wait_for(session(&window, tab), "<ready>^Gtyped");
}

#[test]
fn stepping_with_the_bars_buttons_keeps_the_keys_in_its_field() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    open_terminal_tab(&mut app, "error one\\r\\nerror two\\r\\nerror three");
    let mut window = chat::shortcut::whole_window(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");

    // The buttons follow the field: previous, next, close.
    let field = window.get_by_role(egui::accesskit::Role::TextInput).rect();
    let close = window.query_all_by_label("Close").map(|close| close.rect());
    let close = close
        .filter(|close| close.left() > field.right() && close.center().y - field.center().y < 4.0)
        .min_by(|a, b| a.left().total_cmp(&b.left()));
    let close = close.expect("the bar has a close button").center();
    let previous = close
        - egui::vec2(
            2.0 * (crate::theme::CONTROL_HEIGHT + crate::theme::SPACE_XS),
            0.0,
        );
    chat::click_at(&mut window, previous, egui::PointerButton::Primary);
    assert_eq!(count(&window).as_deref(), Some("2/3"));
    assert!(field_focused(&window));
    press(&mut window, NONE, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("3/3"));

    chat::click_at(&mut window, close, egui::PointerButton::Primary);
    assert_eq!(query(&window), None);
    let focus = window.state().key_focus(&window.ctx);
    assert_eq!(focus, KeyFocus::TerminalTab);
}

#[test]
fn in_the_panel_find_works_on_the_focused_pane_and_leaves_the_tabs_alone() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    open_terminal_tab(&mut app, "error in the tab");
    app.terminals = vec![
        echoing("error one\\r\\nerror two\\r\\nerror three"),
        echoing("error on the right"),
    ];
    app.conv.terminal_panel.open = true;
    app.terminal_ui.secondary_terminal = Some(1);
    let mut window = chat::shortcut::whole_window(app);
    window.state_mut().conv.terminal_panel.focus_next_frame = true;
    window.run_steps(3);
    let focus = |window: &Harness<'_, OxiApp>| window.state().key_focus(&window.ctx);
    assert_eq!(focus(&window), KeyFocus::TerminalPanel);

    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    assert_eq!(query(&window).as_deref(), Some("error"), "one bar shows");
    assert_eq!(focus(&window), KeyFocus::TerminalPanel);
    assert!(!window.state().chat_find_open());
    assert_eq!(count(&window).as_deref(), Some("3/3"));
    press(&mut window, NONE, egui::Key::Enter);
    press(&mut window, CMD, egui::Key::G);
    assert_eq!(count(&window).as_deref(), Some("2/3"));
    let (lines, current) = highlighted(&window);
    assert_eq!(lines, ["error one", "error two", "error three"]);
    assert_eq!(current.as_deref(), Some("error two"));

    let right = painted(&window)
        .into_iter()
        .find(|(_, text)| text.contains("on the right"));
    let right = right.expect("the right pane shows").0 + egui::vec2(40.0, 60.0);
    chat::click_at(&mut window, right, egui::PointerButton::Primary);
    assert_eq!(count(&window).as_deref(), Some("1/1"));
    assert_eq!(highlighted(&window).0, ["error on the right"]);

    press(&mut window, CMD, egui::Key::F);
    assert!(field_focused(&window));
    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(query(&window), None);
    assert_eq!(focus(&window), KeyFocus::TerminalPanel);
    type_text(&mut window, "typed");
    wait_for(&window.state().terminals[1], "<ready>typed");
}

#[test]
fn the_palettes_find_opens_the_bar_of_the_terminal_tab_in_front() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    open_terminal_tab(&mut app, "error one");
    let mut window = chat::shortcut::whole_window(app);

    press(&mut window, CMD_SHIFT, egui::Key::P);
    chat::search_chats(&mut window, "find");
    chat::choose_chat(&mut window, "Edit: Find");
    window.run_steps(4);

    assert_eq!(query(&window).as_deref(), Some(""));
    assert!(field_focused(&window));
    assert!(!window.state().chat_find_open());
}

#[test]
fn the_current_match_stays_when_the_oldest_output_is_dropped_for_the_new() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    // More than the scrollback keeps.
    let run = "stty -echo; seq 1 5200; printf 'error one\\nerror two\\nerror three\\n<ready>\\n'";
    let tab = open_tab_on(&mut app, running(&format!("{run}; exec cat")));
    let mut window = chat::shortcut::whole_window(app);
    // Down to the bottom of the window.
    print(&mut window, tab, &lines(1, 18, &[]));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("2/3"));

    print(&mut window, tab, &lines(19, 23, &[23]));
    std::thread::sleep(std::time::Duration::from_millis(260));
    window.run_steps(2);

    assert_eq!(count(&window).as_deref(), Some("2/4"));
    let current = highlighted(&window).1;
    assert_eq!(current.as_deref(), Some("error two"));
}
