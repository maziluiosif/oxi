//! ⌥⌘L / Ctrl+Alt+L and the palette's "Add to Chat": which surface they act on.

use super::*;
use crate::app::layout::TabId;

/// The keys as Windows and Linux report them. A Mac takes them too, and its shells would get
/// Ctrl+L from them, which ⌥⌘L never is.
const CTRL_ALT: egui::Modifiers = egui::Modifiers {
    alt: true,
    ctrl: true,
    shift: false,
    mac_cmd: false,
    command: true,
};

/// The whole window: every key handler, the status bar, the panel, the centre, the pickers and
/// the dialogs.
pub(crate) fn whole_window(app: OxiApp) -> Harness<'static, OxiApp> {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    app.follow_layout();
                    app.follow_file_tabs(true);
                    app.sync_browser_tabs(ui.ctx());
                    replay(app, ui.ctx());
                    app.handle_app_keys(ui.ctx());
                    app.browser_tabs.begin_frame();
                    if app.conv.settings_page.open {
                        return;
                    }
                    app.render_status_bar(ui);
                    if app.conv.terminal_panel.open {
                        app.render_terminal_panel(ui);
                    }
                    app.render_main_area(ui);
                    app.render_file_picker(ui.ctx());
                    app.render_confirm_prompt(ui.ctx());
                    app.render_shortcuts_sheet(ui.ctx());
                    crate::ui::chrome::render_toast(ui.ctx());
                }
            },
            app,
        );
    harness.run_steps(6);
    harness
}

/// What `raw_input_hook` does with commands from the menu and the palette. The harness has no
/// such hook.
fn replay(app: &mut OxiApp, ctx: &egui::Context) {
    let mut replayed = egui::RawInput::default();
    app.replay_queued_actions(ctx, &mut replayed);
    if !replayed.events.is_empty() {
        ctx.input_mut(|input| {
            input.modifiers = replayed.modifiers;
            input.events.append(&mut replayed.events);
        });
    }
}

fn press_shortcut(window: &mut Harness<'_, OxiApp>) {
    window.key_press_modifiers(CTRL_ALT, egui::Key::L);
    window.run_steps(4);
}

/// The front chat's text attachments, each its name and its text.
fn texts(window: &Harness<'_, OxiApp>) -> Vec<(String, String)> {
    let pending = window.state().conv.composer.pending_texts.iter();
    pending
        .map(|attachment| match attachment {
            UserAttachment::Text { name, text } => (name.clone(), text.clone()),
            UserAttachment::Image { .. } => panic!("no image was added"),
        })
        .collect()
}

/// A terminal that has printed `line` and then shows every byte it gets: Ctrl+L as `^L`.
#[cfg(unix)]
fn echoing(line: &str) -> crate::terminal::TerminalSession {
    let run = format!("stty raw -echo; printf '{line}\\r\\n'; exec cat -uv");
    let terminal = terminal(&run);
    wait_for(&terminal, line);
    terminal
}

#[cfg(unix)]
#[track_caller]
fn wait_for(terminal: &crate::terminal::TerminalSession, text: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !shown(terminal).contains(text) {
        assert!(std::time::Instant::now() < deadline, "{text} never showed");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[cfg(unix)]
fn shown(terminal: &crate::terminal::TerminalSession) -> String {
    terminal
        .recent_output_snippet(usize::MAX)
        .unwrap_or_default()
}

/// Opens a terminal tab in front that has printed `line`.
#[cfg(unix)]
fn open_terminal_tab(app: &mut OxiApp, line: &str) -> TabId {
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    let root = app.layout_root(0);
    app.terminal_tabs.insert_for_test(&root, tab, echoing(line));
    tab
}

#[cfg(unix)]
#[test]
fn in_a_terminal_tab_the_shortcut_adds_its_output_and_the_shell_never_gets_the_key() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let tab = open_terminal_tab(&mut app, "from the tab");
    let mut window = whole_window(app);
    assert_eq!(window.state().key_focus(&window.ctx), KeyFocus::TerminalTab);

    press_shortcut(&mut window);
    confirm_chat(&mut window);

    let output = "```\nfrom the tab\n```".to_owned();
    assert_eq!(texts(&window), [("terminal: build".to_owned(), output)]);
    assert!(composer_focused(&window));

    // The shell shows what it gets in order, so Ctrl+L would show before this.
    window.state_mut().show_terminal_tab(tab);
    window.run_steps(2);
    window.event(egui::Event::Text("typed".to_owned()));
    window.run_steps(2);
    let app = window.state();
    let shell = app.terminal_tabs.session(&app.layout_root(0), tab);
    let shell = shell.expect("the shell runs");
    wait_for(shell, "typed");
    assert!(!shown(shell).contains("^L"), "{}", shown(shell));
}

/// Drags over the first line of the terminal that has focus.
#[cfg(unix)]
fn select_first_line(window: &mut Harness<'_, OxiApp>) {
    let terminal = window.ctx.memory(|memory| memory.focused());
    let terminal = terminal.expect("a terminal has focus");
    let terminal = window.ctx.read_response(terminal).unwrap().rect;
    let at = |x: f32| egui::pos2(x, terminal.top() + 8.0);
    let (from, to) = (at(terminal.left() + 2.0), at(terminal.right() - 20.0));
    window.hover_at(from);
    window.run_steps(1);
    window.drag_at(from);
    window.run_steps(1);
    window.hover_at(to);
    window.run_steps(1);
    window.drop_at(to);
    window.run_steps(2);
}

/// What the chat gets from a terminal that shows `line`.
fn output(line: &str) -> (String, String) {
    ("terminal: build".to_owned(), format!("```\n{line}\n```"))
}

#[cfg(unix)]
#[test]
fn in_the_terminal_panel_the_shortcut_adds_the_pane_that_has_focus() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.terminals = vec![echoing("on the left"), echoing("on the right")];
    app.conv.terminal_panel.open = true;
    app.terminal_ui.secondary_terminal = Some(1);
    let mut window = whole_window(app);

    for (pane, line) in [(0, "on the left"), (1, "on the right")] {
        window.state_mut().terminal_ui.focus_pane_next_frame = Some(pane);
        window.run_steps(3);
        press_shortcut(&mut window);
        confirm_chat(&mut window);
        assert_eq!(texts(&window).pop(), Some(output(line)));
    }

    // With more than the selected line in it.
    let pane = &mut window.state_mut().terminals[1];
    pane.type_text("and more");
    wait_for(&window.state().terminals[1], "and more");
    window.state_mut().terminal_ui.focus_pane_next_frame = Some(1);
    window.run_steps(3);
    select_first_line(&mut window);
    press_shortcut(&mut window);
    confirm_chat(&mut window);
    assert_eq!(texts(&window).pop(), Some(output("on the right")));

    for terminal in &window.state().terminals {
        assert!(!shown(terminal).contains("^L"), "{}", shown(terminal));
    }
}

#[cfg(unix)]
#[test]
fn in_a_terminal_tab_the_shortcut_adds_the_selection() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let tab = open_terminal_tab(&mut app, "selected");
    let root = app.layout_root(0);
    let shell = app.terminal_tabs.session(&root, tab).unwrap();
    wait_for(shell, "selected");
    let mut window = whole_window(app);
    window.event(egui::Event::Text("not selected".to_owned()));
    window.run_steps(1);
    let app = window.state();
    let shell = app.terminal_tabs.session(&root, tab).unwrap();
    wait_for(shell, "not selected");
    window.run_steps(1);

    select_first_line(&mut window);
    press_shortcut(&mut window);
    confirm_chat(&mut window);

    assert_eq!(texts(&window), [output("selected")]);
}

/// How the palette is opened, and its command chosen.
#[derive(Clone, Copy, Debug)]
pub(crate) enum By {
    Keys,
    Mouse,
}

/// Runs the palette's "Add to Chat".
pub(crate) fn run_from_palette(window: &mut Harness<'_, OxiApp>, by: By) {
    match by {
        By::Keys => {
            let keys = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
            window.key_press_modifiers(keys, egui::Key::P);
        }
        By::Mouse => {
            let button = window.get_by_label("Command palette").rect().center();
            click_at(window, button, egui::PointerButton::Primary);
        }
    }
    window.run_steps(3);
    search_chats(window, "add to chat");
    assert_eq!(picker_rows(window)[0], "Add to Chat");
    match by {
        By::Keys => window.key_press(egui::Key::Enter),
        By::Mouse => choose_chat(window, "Add to Chat"),
    }
    window.run_steps(6);
}

#[test]
fn the_palettes_command_adds_the_selection_the_editor_had() {
    for by in [By::Keys, By::Mouse] {
        let folder = Folder::new();
        let mut window = whole_window(app(&folder));
        add_editor_selection(&mut window, &folder);
        window.key_press(egui::Key::Escape);
        window.run_steps(3);
        assert_eq!(window.state().key_focus(&window.ctx), KeyFocus::Editor);

        run_from_palette(&mut window, by);
        confirm_chat(&mut window);

        assert_eq!(attached(window.state()), ["a.rs:1-2"], "{by:?}");
        assert_eq!(window.state().conv.composer.input, "", "{by:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_palettes_command_acts_on_the_terminal_that_had_focus() {
    for by in [By::Keys, By::Mouse] {
        let folder = Folder::new();
        let mut app = app(&folder);
        // A tab in front, and the panel with the keys.
        let tab = open_terminal_tab(&mut app, "from the tab");
        app.terminals = vec![echoing("from the panel")];
        app.conv.terminal_panel.open = true;
        let mut window = whole_window(app);
        window.state_mut().conv.terminal_panel.focus_next_frame = true;
        window.run_steps(3);
        let focus = window.state().key_focus(&window.ctx);
        assert_eq!(focus, KeyFocus::TerminalPanel);

        run_from_palette(&mut window, by);
        confirm_chat(&mut window);
        assert_eq!(texts(&window), [output("from the panel")], "{by:?}");

        window.state_mut().show_terminal_tab(tab);
        window.run_steps(3);
        let focus = window.state().key_focus(&window.ctx);
        assert_eq!(focus, KeyFocus::TerminalTab);
        run_from_palette(&mut window, by);
        confirm_chat(&mut window);
        assert_eq!(texts(&window)[1..], [output("from the tab")], "{by:?}");
    }
}

const NOTHING_HERE: &str = "There is nothing here to add to a chat.";

/// Nothing was added and no picker is open, and the user was told `why`.
#[track_caller]
fn assert_notice(window: &Harness<'_, OxiApp>, why: &str) {
    assert!(window.query_by_label_contains(why).is_some(), "{why}");
    assert!(picker_rows(window).is_empty());
    assert!(attached(window.state()).is_empty());
    assert_eq!(window.state().conv.composer.input, "");
}

/// Puts the tab in front into a group of its own on the right, and chat One in front.
fn put_beside_chat(app: &mut OxiApp) {
    let (tab, _) = app.front_tab().unwrap();
    app.apply_layout(0, Command::Split(tab));
    app.select_session_in_workspace(0, 0);
    app.reveal_chat_view();
    app.focus_active_view_next_frame();
}

#[test]
fn with_only_chats_in_front_a_notice_says_there_is_nothing_to_add() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_chat_beside(app.session_key(0, 1));
    app.focus_active_view_next_frame();
    let mut window = whole_window(app);
    assert!(composer_focused(&window));

    press_shortcut(&mut window);

    assert_notice(&window, NOTHING_HERE);
}

#[test]
fn beside_a_chat_that_has_the_keys_the_other_group_is_added() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    put_beside_chat(&mut app);
    let mut window = whole_window(app);
    assert!(composer_focused(&window));
    assert!(!window.state().editor_in_front());

    press_shortcut(&mut window);
    confirm_chat(&mut window);
    assert_eq!(window.state().conv.composer.input, "@a.rs ");

    // Too narrow for both groups, only the chat shows.
    window.state_mut().conv.composer.input.clear();
    window.set_size(egui::vec2(500.0, 700.0));
    window.run_steps(4);
    press_shortcut(&mut window);
    assert_notice(&window, NOTHING_HERE);
}

#[cfg(unix)]
#[test]
fn with_no_surface_focused_the_front_tab_of_the_focused_group_comes_first() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    put_beside_chat(&mut app);
    // In front of the chat, on the left.
    open_terminal_tab(&mut app, "from the tab");
    let mut window = whole_window(app);
    window.ctx.memory_mut(|memory| {
        let terminal = memory.focused().expect("the terminal has focus");
        memory.surrender_focus(terminal);
    });
    window.run_steps(3);
    assert_eq!(window.state().key_focus(&window.ctx), KeyFocus::Other);

    press_shortcut(&mut window);
    confirm_chat(&mut window);

    assert_eq!(texts(&window), [output("from the tab")]);
    assert_eq!(window.state().conv.composer.input, "");
}

#[cfg(unix)]
#[test]
fn on_settings_or_under_a_dialog_or_picker_the_shortcut_does_nothing() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let tab = open_terminal_tab(&mut app, "from the tab");
    let mut window = whole_window(app);
    let press = |window: &mut Harness<'_, OxiApp>| {
        press_shortcut(window);
        assert!(window.state().adding_to_chat.is_none());
        assert!(texts(window).is_empty());
    };

    window.state_mut().conv.settings_page.open = true;
    window.run_steps(2);
    press(&mut window);
    window.state_mut().conv.settings_page.open = false;

    // "cat" runs in it, so closing it asks first.
    window.state_mut().close_tabs(0, Command::close(tab));
    window.run_steps(2);
    assert!(window.state().confirm_prompt_open());
    press(&mut window);
    assert!(window.state().confirm_prompt_open());
    window.state_mut().conv.confirm_prompt = None;
    window.run_steps(2);

    window.state_mut().toggle_shortcuts_sheet();
    window.run_steps(2);
    press(&mut window);
    window.state_mut().toggle_shortcuts_sheet();
    window.run_steps(2);

    window.state_mut().open_file_picker_with("#");
    window.run_steps(2);
    press(&mut window);
    assert_eq!(picker_rows(&window), ["Two"], "the chats to switch to");
    window.key_press(egui::Key::Escape);
    window.run_steps(3);

    window.state_mut().show_terminal_tab(tab);
    window.run_steps(3);
    window.event(egui::Event::Text("typed".to_owned()));
    window.run_steps(2);
    let app = window.state();
    let shell = app.terminal_tabs.session(&app.layout_root(0), tab).unwrap();
    wait_for(shell, "typed");
    assert!(!shown(shell).contains("^L"), "{}", shown(shell));
}

#[test]
fn the_menu_and_the_key_at_once_add_once() {
    use crate::app::commands::{Entry, menus};
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    close_chats(&mut app);
    let mut window = whole_window(app);
    let mut entries = menus().iter().flat_map(|menu| &menu.entries);
    let action = entries.find_map(|entry| match entry {
        Entry::Command(command) if command.label == "Add to Chat" => Some(command.action),
        _ => None,
    });

    let action = action.expect("the menu has it");
    window.state_mut().queue_action(action, false);
    // Unlike `key_press`, in the same frame and held down.
    let press = egui::Event::Key {
        key: egui::Key::L,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: CTRL_ALT,
    };
    window.input_mut().events.push(press.clone());
    window.run_steps(4);
    window.input_mut().events.push(press);
    window.run_steps(4);

    let app = window.state();
    assert_eq!(app.chat_tabs(0).unwrap().len(), 1, "one new chat");
    assert_eq!(app.conv.composer.input, "@a.rs ");
    assert!(composer_focused(&window));
    assert!(window.query_by_label_contains(NOTHING_HERE).is_none());
}

#[test]
fn an_image_in_front_is_added_too() {
    let folder = Folder::new();
    let ChatContent::Image { bytes, .. } = screenshot(4) else {
        unreachable!("a screenshot is an image");
    };
    std::fs::write(folder.0.join("a picture.png"), bytes).unwrap();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a picture.png"));
    let mut window = whole_window(app);

    press_shortcut(&mut window);
    confirm_chat(&mut window);

    assert_eq!(window.state().conv.composer.pending_images.len(), 1);
}
