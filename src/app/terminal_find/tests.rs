//! Find in a terminal, driven through the window: the keys, the bar and the menu, then what the
//! bar and the terminal show.

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use crate::agent::ApprovalDecision;
use crate::app::OxiApp;
use crate::app::add_to_chat::tests as chat;
use crate::app::conversation::find_tests::type_and_enter;
use crate::app::layout::{Command, TabId};
use crate::app::terminal_tabs::KeyFocus;
use crate::terminal::TerminalSession;
use crate::terminal::test_support::{echoing, running, shown, start, wait_for};

const CMD: egui::Modifiers = egui::Modifiers::COMMAND;
const CMD_SHIFT: egui::Modifiers = CMD.plus(egui::Modifiers::SHIFT);
const NONE: egui::Modifiers = egui::Modifiers::NONE;

/// The window without its status bar, which asks for the subscriptions' usage with the logins of
/// whoever runs the tests.
fn window_of(app: OxiApp) -> Harness<'static, OxiApp> {
    window_sized(app, egui::vec2(1100.0, 700.0))
}

fn window_sized(app: OxiApp, size: egui::Vec2) -> Harness<'static, OxiApp> {
    let mut window = Harness::builder().with_size(size).build_ui_state(
        |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
            0 => crate::theme::apply_theme(ui.ctx(), "dark"),
            1 | 2 => {}
            _ => {
                app.follow_layout();
                app.follow_file_tabs(true);
                chat::shortcut::replay(app, ui.ctx());
                app.handle_app_keys(ui.ctx());
                app.sync_terminal_tabs(ui.ctx());
                app.render_main_area(ui);
                app.render_file_picker(ui.ctx());
                app.render_confirm_prompt(ui.ctx());
            }
        },
        app,
    );
    window.run_steps(6);
    window
}

/// A terminal that has printed `text` (a `printf` format) and "<ready>", and then shows every byte
/// it gets: Ctrl+G as `^G`.
fn ready_after(text: &str) -> TerminalSession {
    echoing(&format!("{text}\\r\\n<ready>"))
}

/// Opens a terminal tab in front that has printed `text`.
fn open_terminal_tab(app: &mut OxiApp, text: &str) -> TabId {
    chat::open_terminal(app, ready_after(text))
}

/// Opens a terminal tab in front that prints what [`print`] gives it, once `run` has printed
/// "<ready>".
fn open_printing_tab(app: &mut OxiApp, run: &str) -> TabId {
    let terminal = running(&format!("stty -echo; {run}; exec cat"));
    wait_for(&terminal, "<ready>");
    chat::open_terminal(app, terminal)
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

/// The bar's count: "2 of 3", "No matches" or "Invalid pattern". `None` when it shows none.
fn count(window: &Harness<'_, OxiApp>) -> Option<String> {
    painted(window).into_iter().find_map(|(_, text)| {
        let of =
            |(n, total): (&str, &str)| n.parse::<u32>().is_ok() && total.parse::<u32>().is_ok();
        let says = ["No matches", "Invalid pattern"].contains(&text.as_str());
        (says || text.split_once(" of ").is_some_and(of)).then_some(text)
    })
}

/// Where the button called `name` of the only bar is. A notice in the window can have a "Close"
/// button too.
fn bar_button(window: &Harness<'_, OxiApp>, name: &str) -> egui::Rect {
    let field = window.get_by_role(egui::accesskit::Role::TextInput).rect();
    let buttons = window.query_all_by_label(name).map(|button| button.rect());
    let mut in_row = buttons.filter(|button| {
        button.left() > field.left() && (button.center().y - field.center().y).abs() < 1.0
    });
    in_row.next().expect("the bar has the button")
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
    let mut window = window_of(app);
    assert_eq!(query(&window), None);

    press(&mut window, CMD, egui::Key::F);

    assert_eq!(query(&window).as_deref(), Some(""));
    assert!(field_focused(&window));
    assert!(!window.state().chat_find_open());
    assert!(!window.state().conv.editor.followed.find.is_open());

    type_text(&mut window, "ERROR");

    assert_eq!(query(&window).as_deref(), Some("ERROR"));
    assert_eq!(count(&window).as_deref(), Some("3 of 3"), "from the newest");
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
    let mut terminal = ready_after("error one\\r\\nerror two\\r\\nerror three");
    // Not an agent's command, which would make restarting ask first.
    terminal.process = None;
    let tab = chat::open_terminal(&mut app, terminal);
    let root = app.layout_root(0);
    app.layouts.store.set_terminal_name(&root, tab, "api");
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    press(&mut window, NONE, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("1 of 3"));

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
    assert_eq!(count(&window).as_deref(), Some("3 of 3"), "from the newest");
    let (lines, current) = highlighted(&window);
    assert_eq!(lines, ["error one", "error two", "error three"]);
    assert_eq!(current.as_deref(), Some("error three"));
}

#[test]
fn enter_and_cmd_g_step_through_the_matches_and_escape_goes_back_to_the_terminal() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(&mut app, "error one\\r\\nerror two\\r\\nerror three");
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");

    let steps = [
        (NONE, egui::Key::Enter, "1 of 3", "error one"),
        (NONE, egui::Key::Enter, "2 of 3", "error two"),
        (
            egui::Modifiers::SHIFT,
            egui::Key::Enter,
            "1 of 3",
            "error one",
        ),
        (CMD_SHIFT, egui::Key::G, "3 of 3", "error three"),
        (CMD, egui::Key::G, "1 of 3", "error one"),
    ];
    for (modifiers, key, at, line) in steps {
        press(&mut window, modifiers, key);
        assert_eq!(count(&window).as_deref(), Some(at), "{modifiers:?} {key:?}");
        assert_eq!(highlighted(&window).1.as_deref(), Some(line));
        assert!(field_focused(&window), "{modifiers:?} {key:?}");
    }

    // Also with the keys in the terminal.
    let terminal = terminal_centre(&window);
    chat::click_at(&mut window, terminal, egui::PointerButton::Primary);
    assert!(!field_focused(&window));
    press(&mut window, CMD, egui::Key::G);
    assert_eq!(count(&window).as_deref(), Some("2 of 3"));
    press(&mut window, CMD_SHIFT, egui::Key::G);
    assert_eq!(count(&window).as_deref(), Some("1 of 3"));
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
        app.apply_layout(0, Command::MoveToOther(on_the_right));
        app.select_session_in_workspace(0, 0);
        app.show_terminal_tab(tab);
        let answers = ask_approval(&mut app, chat);
        let mut window = window_of(app);
        let card = window.get_by_label("Allow once").rect().center().x;
        assert_eq!(card < 550.0, chat_on_the_left);

        press(&mut window, CMD, egui::Key::F);
        type_text(&mut window, "error");
        press(&mut window, NONE, egui::Key::Enter);
        assert_eq!(count(&window).as_deref(), Some("1 of 2"));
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
    let mut window = window_of(app);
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
    assert_eq!(count(&window).as_deref(), Some("2 of 3"));

    show(&mut window, second);
    assert_eq!(query(&window).as_deref(), Some("warning"));
    assert_eq!(count(&window).as_deref(), Some("1 of 2"));

    window.state_mut().select_session_in_workspace(1, 0);
    window.run_steps(3);
    assert_eq!(query(&window), None);
    window.state_mut().select_session_in_workspace(0, 0);
    window.run_steps(3);
    assert_eq!(query(&window), None);
    show(&mut window, first);
    assert_eq!(query(&window).as_deref(), Some("error"));
    assert_eq!(count(&window).as_deref(), Some("2 of 3"));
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

/// Drags the pointer over the terminal's text.
fn select(window: &mut Harness<'_, OxiApp>, from: egui::Pos2, to: egui::Pos2) {
    window.hover_at(from);
    window.run_steps(1);
    window.drag_at(from);
    window.run_steps(1);
    window.hover_at(to);
    window.run_steps(1);
    window.drop_at(to);
    window.run_steps(2);
}

#[test]
fn a_selection_with_a_tab_in_it_is_found() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    open_terminal_tab(&mut app, "src\\ttests");
    let mut window = window_of(app);
    let line = painted(&window)
        .into_iter()
        .find(|(_, text)| text.starts_with("src "));
    let (line, _) = line.expect("the line shows");

    let (from, to) = (egui::vec2(2.0, 8.0), egui::vec2(200.0, 8.0));
    select(&mut window, line + from, line + to);
    press(&mut window, CMD, egui::Key::F);

    assert_eq!(query(&window).as_deref(), Some("src     tests"));
    assert_eq!(count(&window).as_deref(), Some("1 of 1"));
}

#[test]
fn the_terminals_menu_opens_find_on_the_selection() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    open_terminal_tab(&mut app, "error\\r\\nerror two");
    let mut window = window_of(app);
    let first_line = painted(&window)
        .into_iter()
        .find(|(_, text)| text.trim_end() == "error");
    let (line, _) = first_line.expect("the first line shows");
    let (from, to) = (egui::vec2(2.0, 8.0), egui::vec2(200.0, 8.0));
    select(&mut window, line + from, line + to);

    let at = terminal_centre(&window);
    chat::pick_from_menu(&mut window, at, "Find in Terminal");

    assert_eq!(query(&window).as_deref(), Some("error"));
    assert_eq!(count(&window).as_deref(), Some("2 of 2"));
    assert!(field_focused(&window));
    // The query is selected, so typing replaces it.
    type_text(&mut window, "two");
    assert_eq!(query(&window).as_deref(), Some("two"));
    assert_eq!(count(&window).as_deref(), Some("1 of 1"));
}

#[test]
fn a_program_that_handles_the_mouse_gets_the_right_click_instead_of_the_menu() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(&mut app, "\\033[?1000h\\033[?1006h");
    let mut window = window_of(app);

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
    let tab = open_printing_tab(&mut app, "echo '<ready>'");
    let mut window = window_of(app);
    print(&mut window, tab, &lines(1, 100, &[99, 100]));
    window.run_steps(1);
    let before = shown(session(&window, tab));

    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");

    assert_eq!(shown(session(&window, tab)), before);
    assert_eq!(count(&window).as_deref(), Some("2 of 2"));
    let (lines, current) = highlighted(&window);
    assert_eq!(lines, ["error 99", "error 100"]);
    assert_eq!(current.as_deref(), Some("error 100"));
}

#[test]
fn output_that_arrives_keeps_the_current_match_and_is_searched_at_most_every_250_ms() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_printing_tab(&mut app, "echo '<ready>'");
    let mut window = window_of(app);
    print(&mut window, tab, &lines(1, 100, &[20, 50, 80]));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("2 of 3"));
    assert_eq!(highlighted(&window).1.as_deref(), Some("error 50"));

    let rescan_due = std::time::Duration::from_millis(260);
    std::thread::sleep(rescan_due);
    let before = std::time::Instant::now();
    print(&mut window, tab, &lines(101, 101, &[101]));
    window.run_steps(2);
    assert_eq!(count(&window).as_deref(), Some("2 of 4"));
    print(&mut window, tab, &lines(102, 104, &[104]));
    window.run_steps(1);
    let at = count(&window);
    if before.elapsed() < std::time::Duration::from_millis(250) {
        assert_eq!(at.as_deref(), Some("2 of 4"), "not searched again yet");
    }
    std::thread::sleep(rescan_due);
    window.run_steps(2);

    assert_eq!(count(&window).as_deref(), Some("2 of 5"));
    let current = highlighted(&window).1;
    assert_eq!(current.as_deref(), Some("error 50"));
}

#[test]
fn the_find_field_counts_as_the_terminal_so_the_close_key_closes_its_tab() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(&mut app, "error one");
    let mut window = window_of(app);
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
    let mut window = window_of(app);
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
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");

    let previous = bar_button(&window, "Previous match").center();
    chat::click_at(&mut window, previous, egui::PointerButton::Primary);
    assert_eq!(count(&window).as_deref(), Some("2 of 3"));
    assert!(field_focused(&window));
    press(&mut window, NONE, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("3 of 3"));

    let close = bar_button(&window, "Close").center();
    chat::click_at(&mut window, close, egui::PointerButton::Primary);
    assert_eq!(query(&window), None);
    let focus = window.state().key_focus(&window.ctx);
    assert_eq!(focus, KeyFocus::TerminalTab);
}

#[test]
fn of_two_terminals_side_by_side_find_works_in_the_one_with_the_keys() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let left = open_terminal_tab(&mut app, "error one\\r\\nerror two");
    let right = open_terminal_tab(&mut app, "error on the right");
    app.apply_layout(0, Command::MoveToOther(right));
    let mut window = window_of(app);

    let both = [
        (left, "2 of 2", &["error one", "error two"][..]),
        (right, "1 of 1", &["error on the right"][..]),
    ];
    for (tab, at, lines) in both {
        window.state_mut().show_terminal_tab(tab);
        window.run_steps(3);
        press(&mut window, CMD, egui::Key::F);
        type_text(&mut window, "error");
        assert_eq!(count(&window).as_deref(), Some(at));
        assert_eq!(highlighted(&window).0, lines, "in this one only");

        press(&mut window, NONE, egui::Key::Escape);
        assert_eq!(query(&window), None);
        type_text(&mut window, "typed");
        wait_for(session(&window, tab), "<ready>typed");
    }
}

#[test]
fn the_palettes_find_opens_the_bar_of_the_terminal_tab_in_front() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    open_terminal_tab(&mut app, "error one");
    let mut window = window_of(app);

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
    let run = "seq 1 5200; printf 'error one\\nerror two\\nerror three\\n<ready>\\n'";
    let tab = open_printing_tab(&mut app, run);
    let mut window = window_of(app);
    // Down to the bottom of the window.
    print(&mut window, tab, &lines(1, 18, &[]));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
    assert_eq!(count(&window).as_deref(), Some("2 of 3"));

    print(&mut window, tab, &lines(19, 23, &[23]));
    std::thread::sleep(std::time::Duration::from_millis(260));
    window.run_steps(2);

    assert_eq!(count(&window).as_deref(), Some("2 of 4"));
    let current = highlighted(&window).1;
    assert_eq!(current.as_deref(), Some("error two"));
}

/// The query field of the only bar.
fn field(window: &Harness<'_, OxiApp>) -> egui::Rect {
    window.get_by_role(egui::accesskit::Role::TextInput).rect()
}

/// Whether the bar is in the upper half of the window.
fn bar_at_top(window: &Harness<'_, OxiApp>) -> bool {
    field(window).center().y < 350.0
}

/// Where the current match is highlighted, a rectangle for each row.
fn current_match(window: &Harness<'_, OxiApp>) -> Vec<egui::Rect> {
    let fill = crate::theme::c_accent().linear_multiply(0.48);
    let shapes = window.output().shapes.iter();
    let rects = shapes.filter_map(|clipped| match &clipped.shape {
        egui::Shape::Rect(shape) if shape.fill == fill => Some(shape.rect),
        _ => None,
    });
    rects.collect()
}

fn option_on(window: &Harness<'_, OxiApp>, name: &str) -> bool {
    use egui_kittest::kittest::NodeT as _;
    let toggle = window.get_by_label(name);
    toggle.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
}

/// Presses ⌥⌘ and `key`, Alt elsewhere.
fn press_option(window: &mut Harness<'_, OxiApp>, key: egui::Key) {
    let option = if cfg!(target_os = "macos") {
        CMD.plus(egui::Modifiers::MAC_CMD)
            .plus(egui::Modifiers::ALT)
    } else {
        egui::Modifiers::ALT
    };
    press(window, option, key);
}

fn scroll_up(window: &mut Harness<'_, OxiApp>, at: egui::Pos2) {
    window.hover_at(at);
    window.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 100.0),
        phase: egui::TouchPhase::Move,
        modifiers: NONE,
    });
    window.run_steps(20);
}

#[test]
fn the_bar_floats_so_opening_and_closing_it_neither_resizes_nor_scrolls_the_terminal() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_printing_tab(&mut app, "echo '<ready>'");
    let mut window = window_of(app);
    print(&mut window, tab, &lines(1, 100, &[3, 99]));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    press(&mut window, NONE, egui::Key::Escape);
    let at = window.ctx.content_rect().center();
    scroll_up(&mut window, at);
    let view = |window: &Harness<'_, OxiApp>| {
        let session = session(window, tab);
        (session.size(), session.rows_scrolled_up())
    };
    let before = view(&window);
    assert!(before.1 > 0);

    press(&mut window, CMD, egui::Key::F);
    assert_eq!(count(&window).as_deref(), Some("2 of 2"));
    assert_eq!(view(&window), before);
    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(view(&window), before);
}

#[test]
fn the_first_step_after_opening_goes_to_the_current_match_unless_that_shows() {
    let steps = [
        (NONE, egui::Key::Enter, "1 of 3", "2 of 3"),
        (egui::Modifiers::SHIFT, egui::Key::Enter, "2 of 3", "1 of 3"),
        (CMD, egui::Key::G, "1 of 3", "2 of 3"),
    ];
    for (modifiers, key, next, after) in steps {
        let folder = chat::Folder::new();
        let mut app = chat::app(&folder);
        let tab = open_printing_tab(&mut app, "echo '<ready>'");
        let mut window = window_of(app);
        print(&mut window, tab, &lines(1, 100, &[50, 60, 100]));
        window.run_steps(1);
        let at = window.ctx.content_rect().center();
        let line = loop {
            let mut lines = painted(&window).into_iter();
            if let Some((line, _)) = lines.find(|(_, text)| text.trim_end() == "error 60") {
                break line;
            }
            scroll_up(&mut window, at);
        };
        select(
            &mut window,
            line + egui::vec2(2.0, 8.0),
            line + egui::vec2(38.0, 8.0),
        );
        let view = session(&window, tab).rows_scrolled_up();

        // Opening starts at the newest match and scrolls nothing.
        press(&mut window, CMD, egui::Key::F);
        assert_eq!(query(&window).as_deref(), Some("error"));
        assert_eq!(count(&window).as_deref(), Some("3 of 3"));
        assert_eq!(session(&window, tab).rows_scrolled_up(), view);
        assert_eq!(highlighted(&window).1, None, "out of view");

        press(&mut window, modifiers, key);
        assert_eq!(count(&window).as_deref(), Some("3 of 3"), "{key:?}");
        assert_eq!(highlighted(&window).1.as_deref(), Some("error 100"));
        press(&mut window, modifiers, key);
        assert_eq!(count(&window).as_deref(), Some(next), "{key:?}");

        // It still shows when the bar opens again, so the step goes on from it.
        press(&mut window, NONE, egui::Key::Escape);
        press(&mut window, CMD, egui::Key::F);
        assert_eq!(count(&window).as_deref(), Some(next));
        press(&mut window, modifiers, key);
        assert_eq!(count(&window).as_deref(), Some(after), "{key:?}");
    }
}

#[test]
fn a_scrolled_back_view_stays_on_its_rows_while_output_streams_and_the_bar_is_open() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_printing_tab(&mut app, "echo '<ready>'");
    let mut window = window_of(app);
    print(&mut window, tab, &lines(1, 100, &[40, 50, 100]));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
    let current = |window: &Harness<'_, OxiApp>| (highlighted(window).1, current_match(window));
    let found = current(&window);
    assert_eq!(found.0.as_deref(), Some("error 50"));
    // The word selected with the mouse moves along with its line.
    let (from, to) = (found.1[0].left_center(), found.1[0].right_center());
    let inside = egui::vec2(2.0, 0.0);
    select(&mut window, from + inside, to - inside);
    let selected = |window: &Harness<'_, OxiApp>| session(window, tab).selected_line();
    assert_eq!(selected(&window).as_deref(), Some("error"));

    // More than a screenful.
    print(&mut window, tab, &lines(101, 160, &[]));
    window.run_steps(2);
    assert_eq!(current(&window), found);
    assert_eq!(selected(&window).as_deref(), Some("error"));

    // A step before the new output is drawn.
    print(&mut window, tab, &lines(161, 175, &[]));
    press(&mut window, CMD_SHIFT, egui::Key::G);
    let found = current(&window);
    assert_eq!(found.0.as_deref(), Some("error 40"));
    assert!(found.1[0].top() > field(&window).bottom());
    print(&mut window, tab, &lines(176, 200, &[]));
    window.run_steps(2);
    assert_eq!(current(&window), found);

    // At the bottom it follows the output.
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "line 200");
    assert_eq!(session(&window, tab).rows_scrolled_up(), 0);
    print(&mut window, tab, &lines(201, 210, &[]));
    window.run_steps(2);
    assert_eq!(session(&window, tab).rows_scrolled_up(), 0);
}

#[test]
fn enter_in_the_frame_that_changes_the_query_steps_in_the_new_matches() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    open_terminal_tab(&mut app, "error one\\r\\nerror two\\r\\nerror three");
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_and_enter(&mut window, "error");
    assert_eq!(
        count(&window).as_deref(),
        Some("1 of 3"),
        "after the newest"
    );
}

#[test]
fn a_step_shows_the_match_below_the_bar_or_the_bar_goes_to_the_bottom() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_printing_tab(&mut app, "echo '<ready>'");
    let mut window = window_of(app);
    let (rows, _) = session(&window, tab).size();
    // The cursor is below line 100, so this is the second line on the screen. The oldest line
    // is "<ready>".
    let under_the_bar = 103 - usize::from(rows);
    let errors = [1, under_the_bar, 100];
    print(&mut window, tab, &lines(1, 100, &errors));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    assert_eq!(count(&window).as_deref(), Some("3 of 3"));
    let bar = field(&window).expand(8.0);
    assert!(bar_at_top(&window));

    press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
    let (line, matched) = (highlighted(&window).1, current_match(&window)[0]);
    assert_eq!(line, Some(format!("error {under_the_bar}")));
    assert!(matched.top() > bar.bottom(), "{matched:?} under {bar:?}");
    assert_eq!(field(&window).expand(8.0), bar);

    // Nothing is above it to scroll to.
    press(&mut window, egui::Modifiers::SHIFT, egui::Key::Enter);
    let (line, matched) = (highlighted(&window).1, current_match(&window)[0]);
    assert_eq!(line.as_deref(), Some("error 1"));
    assert!(matched.top() < bar.bottom());
    assert!(!bar_at_top(&window));
    assert!(field_focused(&window), "it is the same field");
    assert_eq!(query(&window).as_deref(), Some("error"));

    press(&mut window, NONE, egui::Key::Enter);
    assert_eq!(field(&window).expand(8.0), bar, "back at the top");
}

#[test]
fn text_that_wraps_is_found_once_and_highlighted_on_each_row() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_printing_tab(&mut app, "echo '<ready>'");
    let mut window = window_of(app);
    let (_, cols) = session(&window, tab).size();
    // Two cells for each of 日本, which end the row.
    let wrapping = format!("{} /日本/path-1", "x".repeat(usize::from(cols) - 6));
    let breaking = format!("{}/日本", "y".repeat(usize::from(cols) - 5));
    let printed = [wrapping, breaking, "/path-1".into(), "done".into()];
    print(&mut window, tab, &printed);
    window.run_steps(1);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "/日本/path");

    assert_eq!(count(&window).as_deref(), Some("1 of 1"));
    let rects = current_match(&window);
    let [end, start] = rects[..] else {
        panic!("not on two rows: {rects:?}");
    };
    let cell = start.width() / 5.0;
    let near = |a: f32, b: f32| (a - b).abs() < 0.1;
    assert!(near(end.width(), 5.0 * cell), "{end:?}, {start:?}");
    assert!(near(end.right(), start.left() + f32::from(cols) * cell));
    assert!(near(end.bottom(), start.top()));

    // Selected, it is one line too.
    press(&mut window, NONE, egui::Key::Escape);
    let inside = egui::vec2(2.0, 0.0);
    select(
        &mut window,
        end.left_center() + inside,
        start.right_center() - inside,
    );
    let selected = session(&window, tab).selected_text();
    assert_eq!(selected.as_deref(), Some("/日本\n/path"), "to copy");
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "x");
    press(&mut window, CMD, egui::Key::F);
    assert_eq!(query(&window).as_deref(), Some("/日本/path"));
}

#[test]
fn the_options_work_and_are_kept_for_each_terminal() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let other = open_terminal_tab(&mut app, "Error");
    let tab = open_terminal_tab(&mut app, "Error one\\r\\nerrors two\\r\\nan error (x)");
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    assert_eq!(count(&window).as_deref(), Some("3 of 3"));

    window.get_by_label("Case sensitive").click();
    window.run_steps(3);
    assert_eq!(count(&window).as_deref(), Some("2 of 2"), "at the newest");
    press_option(&mut window, egui::Key::W);
    assert_eq!(count(&window).as_deref(), Some("1 of 1"));
    assert_eq!(highlighted(&window).0, ["an error (x)"]);

    press_option(&mut window, egui::Key::R);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "(");
    assert_eq!(count(&window).as_deref(), Some("Invalid pattern"));
    assert_eq!(highlighted(&window), (Vec::new(), None));
    type_text(&mut window, "one|err.*x\\)$)");
    press_option(&mut window, egui::Key::W);
    assert_eq!(count(&window).as_deref(), Some("2 of 2"));
    assert_eq!(highlighted(&window).0, ["Error one", "an error (x)"]);

    // The shortcuts are the shell's while it has the keys.
    let terminal = terminal_centre(&window);
    chat::click_at(&mut window, terminal, egui::PointerButton::Primary);
    press_option(&mut window, egui::Key::W);
    assert!(!option_on(&window, "Whole word"));

    window.state_mut().show_terminal_tab(other);
    window.run_steps(3);
    press(&mut window, CMD, egui::Key::F);
    assert_eq!(query(&window).as_deref(), Some(""));
    assert!(!option_on(&window, "Regular expression"));
    window.state_mut().show_terminal_tab(tab);
    window.run_steps(3);
    press(&mut window, CMD, egui::Key::F);
    press(&mut window, NONE, egui::Key::Escape);
    press(&mut window, CMD, egui::Key::F);
    assert!(option_on(&window, "Regular expression"));
    assert!(option_on(&window, "Case sensitive"));
    assert_eq!(query(&window).as_deref(), Some("(one|err.*x\\)$)"));
}

#[test]
fn the_mouse_on_the_bar_does_not_reach_a_program_that_handles_it() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    // Every move of the pointer too.
    let tab = open_terminal_tab(&mut app, "error\\033[?1003h\\033[?1006h");
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");

    let field = field(&window).center();
    let next = bar_button(&window, "Next match").center();
    let terminal = terminal_centre(&window);
    window.hover_at(next);
    window.run_steps(1);
    chat::click_at(&mut window, next, egui::PointerButton::Primary);
    chat::click_at(&mut window, next, egui::PointerButton::Secondary);
    scroll_up(&mut window, field);
    // Selecting in the field, out over the terminal and back.
    window.hover_at(field);
    window.run_steps(1);
    window.drag_at(field);
    window.run_steps(1);
    for at in [terminal, terminal + egui::vec2(40.0, 40.0)] {
        window.hover_at(at);
        window.run_steps(1);
    }
    window.drop_at(terminal + egui::vec2(40.0, 40.0));
    window.run_steps(1);
    window.hover_at(field);
    window.run_steps(2);

    // Printed after anything the program got before.
    chat::click_at(&mut window, terminal, egui::PointerButton::Primary);
    type_text(&mut window, "typed");
    wait_for(session(&window, tab), "typed");
    let shell = shown(session(&window, tab));
    let got = shell.split("<ready>").nth(1).unwrap().replace('\n', "");
    // The pointer comes back to the terminal, and clicks.
    let reports: Vec<_> = got.split("^[[<").skip(1).collect();
    let kinds: Vec<_> = reports
        .iter()
        .map(|r| r.split(';').next().unwrap())
        .collect();
    assert_eq!(kinds, ["35", "0", "0"], "{got}");
}

#[test]
fn the_restart_note_is_below_the_bar_while_that_is_at_the_top() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    let mut sh = portable_pty::CommandBuilder::new("/bin/sh");
    sh.args(["-c", "echo error 1; seq 1 100; echo error 2"]);
    let ctx = egui::Context::default();
    let shell = start(|| TerminalSession::spawn_shell_for_test(&ctx, sh.clone()));
    wait_for(&shell, "error 2");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !shell.has_ended() {
        assert!(std::time::Instant::now() < deadline, "it never exited");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let root = app.layout_root(0);
    app.terminal_tabs.insert_for_test(&root, tab, shell);
    let mut window = window_of(app);
    let note = |window: &Harness<'_, OxiApp>| window.get_by_label("Shell exited").rect();
    let alone = note(&window);

    press(&mut window, CMD, egui::Key::F);
    let bar = field(&window).expand(8.0);
    let below = note(&window);
    assert!(below.top() > bar.bottom() && below.top() < bar.bottom() + 30.0);
    assert_eq!(below.left(), alone.left());

    type_text(&mut window, "error");
    press(&mut window, NONE, egui::Key::Enter);
    assert!(!bar_at_top(&window));
    assert_eq!(note(&window), alone);

    press(&mut window, NONE, egui::Key::Enter);
    assert_eq!(note(&window), below);
    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(note(&window), alone);
}

#[test]
fn escape_closes_the_options_menu_of_a_narrow_bar_before_the_bar() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(&mut app, "error one");
    let mut window = window_sized(app, egui::vec2(300.0, 500.0));
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "err.r");
    let menu = window.get_by_label("Search options").rect().center();
    chat::click_at(&mut window, menu, egui::PointerButton::Primary);
    window.get_by_label_contains("Regular expression").click();
    window.run_steps(3);
    assert_eq!(highlighted(&window).0, ["error one"]);

    press(&mut window, NONE, egui::Key::Escape);
    assert!(
        window
            .query_by_label_contains("Regular expression")
            .is_none()
    );
    assert_eq!(query(&window).as_deref(), Some("err.r"));
    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(query(&window), None);
    type_text(&mut window, "typed");
    wait_for(session(&window, tab), "<ready>typed");
}

#[test]
fn escape_closes_a_search_whose_bar_has_no_room_and_the_next_one_is_the_shells() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let tab = open_terminal_tab(&mut app, "error one\\r\\nerror two");
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    let resize = |window: &mut Harness<'_, OxiApp>, width: f32| {
        window.set_size(egui::vec2(width, 700.0));
        window.run_steps(4);
    };
    let search_open = |window: &Harness<'_, OxiApp>| {
        let app = window.state();
        app.terminal_find_bar(tab).unwrap().is_open()
    };

    // With the keys in the terminal, and with the keys nowhere.
    for in_terminal in [true, false] {
        resize(&mut window, 170.0);
        assert_eq!(query(&window), None, "no room for it");
        press(&mut window, CMD, egui::Key::G);
        if in_terminal {
            window.state_mut().focus_active_view_next_frame();
        } else {
            window.ctx.memory_mut(|memory| memory.stop_text_input());
        }
        window.run_steps(2);
        press(&mut window, NONE, egui::Key::Escape);
        assert!(!search_open(&window), "in the terminal: {in_terminal}");
        assert_eq!(highlighted(&window), (Vec::new(), None));

        resize(&mut window, 1100.0);
        press(&mut window, CMD, egui::Key::F);
        assert_eq!(query(&window).as_deref(), Some("error"));
    }
    press(&mut window, NONE, egui::Key::Escape);
    press(&mut window, NONE, egui::Key::Escape);
    type_text(&mut window, "typed");
    wait_for(session(&window, tab), "typed");
    let shell = shown(session(&window, tab));
    assert!(shell.ends_with("<ready>^[typed"), "only the last: {shell}");
}

#[test]
fn the_palettes_find_next_and_f3_step_through_the_matches() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    open_terminal_tab(&mut app, "error one\\r\\nerror two\\r\\nerror three");
    let mut window = window_of(app);
    press(&mut window, CMD, egui::Key::F);
    type_text(&mut window, "error");
    for (command, expected) in [("Find Next", "1 of 3"), ("Find Previous", "3 of 3")] {
        press(&mut window, CMD_SHIFT, egui::Key::P);
        type_text(&mut window, command);
        press(&mut window, NONE, egui::Key::Enter);
        window.run_steps(3);
        assert_eq!(count(&window).as_deref(), Some(expected), "{command}");
    }

    press(&mut window, CMD, egui::Key::F);
    press(&mut window, NONE, egui::Key::F3);
    assert_eq!(count(&window).as_deref(), Some("1 of 3"));
    press(&mut window, egui::Modifiers::SHIFT, egui::Key::F3);
    assert_eq!(count(&window).as_deref(), Some("3 of 3"));
}

#[test]
fn two_terminals_side_by_side_each_show_a_bar_and_the_keys_go_to_the_one_in_focus() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    let left = open_terminal_tab(&mut app, "error one\\r\\nerror two");
    let right = open_terminal_tab(&mut app, "warn one\\r\\nwarn two\\r\\nwarn three");
    app.apply_layout(0, Command::MoveToOther(right));
    let mut window = window_of(app);
    for (tab, query) in [(left, "error"), (right, "warn")] {
        window.state_mut().show_terminal_tab(tab);
        window.run_steps(3);
        press(&mut window, CMD, egui::Key::F);
        type_text(&mut window, query);
    }
    let counts = |window: &Harness<'_, OxiApp>| {
        let mut found: Vec<_> = painted(window)
            .into_iter()
            .filter(|(_, text)| text.contains(" of "))
            .collect();
        found.sort_by(|(a, _), (b, _)| a.x.total_cmp(&b.x));
        found.into_iter().map(|(_, text)| text).collect::<Vec<_>>()
    };
    assert_eq!(counts(&window), ["2 of 2", "3 of 3"]);

    press(&mut window, CMD, egui::Key::G);
    assert_eq!(counts(&window), ["2 of 2", "1 of 3"]);
    let fields = window.query_all_by_role(egui::accesskit::Role::TextInput);
    let left_field = fields
        .map(|field| field.rect())
        .min_by(|a, b| a.left().total_cmp(&b.left()));
    let left_field = left_field.unwrap().center();
    chat::click_at(&mut window, left_field, egui::PointerButton::Primary);
    press(&mut window, NONE, egui::Key::Enter);
    assert_eq!(counts(&window), ["1 of 2", "1 of 3"]);
    press(&mut window, NONE, egui::Key::Escape);
    assert_eq!(counts(&window), ["1 of 3"]);
}
