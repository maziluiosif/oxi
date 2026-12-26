//! ⌥⌘L / Ctrl+Alt+L and the palette's "Add to Chat": which surface they act on.

use super::*;
#[cfg(unix)]
use crate::app::layout::{Side, TabId};
#[cfg(unix)]
use crate::terminal::test_support::{echoing, shown, wait_for};

/// The keys as Windows and Linux report them. A Mac takes them too, and its shells would get
/// Ctrl+L from them, which ⌥⌘L never is.
const CTRL_ALT: egui::Modifiers = egui::Modifiers {
    alt: true,
    ctrl: true,
    shift: false,
    mac_cmd: false,
    command: true,
};

/// The whole window: every key handler, the status bar, the centre, the pickers and the dialogs.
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
                    app.consume_dropped_files(ui.ctx());
                    app.handle_app_keys(ui.ctx());
                    app.sync_terminal_tabs(ui.ctx());
                    app.browser_tabs.begin_frame();
                    if app.conv.settings_page.open {
                        return;
                    }
                    app.render_status_bar(ui);
                    app.render_main_area(ui);
                    app.render_file_picker(ui.ctx());
                    app.render_editor_prompt(ui.ctx());
                    app.render_confirm_prompt(ui.ctx());
                    app.render_shortcuts_sheet(ui.ctx());
                    app.render_drag_drop_overlay(ui.ctx());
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
pub(crate) fn replay(app: &mut OxiApp, ctx: &egui::Context) {
    let mut replayed = egui::RawInput::default();
    app.replay_queued_actions(ctx, &mut replayed);
    if !replayed.events.is_empty() {
        ctx.input_mut(|input| {
            input.modifiers = replayed.modifiers;
            input.events.append(&mut replayed.events);
        });
    }
}

/// Opens a terminal tab in front that has printed `line`.
#[cfg(unix)]
fn open_terminal_tab(app: &mut OxiApp, line: &str) -> TabId {
    open_terminal(app, echoing(&format!("{line}\\r\\n")))
}

/// Opens two terminal tabs side by side, which have printed "on the left" and "on the right".
#[cfg(unix)]
fn open_terminals_side_by_side(app: &mut OxiApp) -> [TabId; 2] {
    let left = open_terminal_tab(app, "on the left");
    let right = open_terminal_tab(app, "on the right");
    app.apply_layout(0, Command::MoveToOther(right));
    [left, right]
}

#[cfg(unix)]
#[test]
fn in_a_terminal_tab_the_shortcut_adds_its_output_and_the_shell_never_gets_the_key() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let tab = open_terminal_tab(&mut app, "from the tab");
    let mut window = whole_window(app);
    assert_eq!(window.state().key_focus(&window.ctx), KeyFocus::TerminalTab);

    press_shortcut(&mut window, CTRL_ALT);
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

#[cfg(unix)]
#[test]
fn of_two_terminals_side_by_side_the_shortcut_adds_the_one_with_the_keys() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let tabs = open_terminals_side_by_side(&mut app);
    let mut window = whole_window(app);

    for (tab, line) in tabs.into_iter().zip(["on the left", "on the right"]) {
        // The chat it was added to came to the front.
        for tab in tabs.into_iter().filter(|other| *other != tab).chain([tab]) {
            window.state_mut().show_terminal_tab(tab);
            window.run_steps(3);
        }
        assert_eq!(window.state().shown_groups().len(), 2);
        press_shortcut(&mut window, CTRL_ALT);
        confirm_chat(&mut window);
        assert_eq!(texts(&window).pop(), Some(output(line)));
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
    press_shortcut(&mut window, CTRL_ALT);
    confirm_chat(&mut window);

    assert_eq!(texts(&window), [output("selected")]);
}

/// How the palette's command is chosen. By keys, they open the palette too.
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
        By::Mouse => window.state_mut().open_file_picker_with(">"),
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
        assert_eq!(window.state().current_composer().input, "", "{by:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_palettes_command_acts_on_the_terminal_that_had_focus() {
    for by in [By::Keys, By::Mouse] {
        for (at, line) in ["on the left", "on the right"].into_iter().enumerate() {
            let folder = Folder::new();
            let mut app = app(&folder);
            let tabs = open_terminals_side_by_side(&mut app);
            app.show_terminal_tab(tabs[at]);
            let mut window = whole_window(app);
            let focus = window.state().key_focus(&window.ctx);
            assert_eq!(focus, KeyFocus::TerminalTab);

            run_from_palette(&mut window, by);
            confirm_chat(&mut window);

            assert_eq!(texts(&window), [output(line)], "{by:?}");
        }
    }
}

const NOTHING_HERE: &str = "There is nothing here to add to a chat.";

/// Nothing was added and no picker is open, and the user was told `why`.
#[track_caller]
fn assert_notice(window: &Harness<'_, OxiApp>, why: &str) {
    assert!(window.query_by_label_contains(why).is_some(), "{why}");
    assert!(picker_rows(window).is_empty());
    assert!(attached(window.state()).is_empty());
    assert_eq!(window.state().current_composer().input, "");
}

/// Puts the tab in front into a group of its own on the right, and chat One in front.
fn put_beside_chat(app: &mut OxiApp) {
    let (tab, _) = app.front_tab().unwrap();
    app.apply_layout(0, Command::MoveToOther(tab));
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

    press_shortcut(&mut window, CTRL_ALT);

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

    press_shortcut(&mut window, CTRL_ALT);
    confirm_chat(&mut window);
    assert_eq!(window.state().current_composer().input, "@a.rs ");

    // Both groups show in a small window too.
    window.state_mut().current_composer_mut().input.clear();
    window.set_size(egui::vec2(500.0, 700.0));
    window.run_steps(4);
    press_shortcut(&mut window, CTRL_ALT);
    confirm_chat(&mut window);
    assert_eq!(window.state().current_composer().input, "@a.rs ");
}

#[cfg(unix)]
#[test]
fn beside_a_chat_the_group_focused_last_is_added_and_groups_with_chats_are_passed_over() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let [one, two] = [0, 1].map(|si| app.chat_tab_of(0, si).unwrap());
    app.open_editor_file(folder.0.join("a.rs"));
    let (file, _) = app.front_tab().unwrap();
    let terminal = open_terminal_tab(&mut app, "from the tab");
    // `One | (a.rs / the terminal / Two)`.
    for (tab, beside, side) in [
        (file, one, Side::Right),
        (terminal, file, Side::Bottom),
        (two, terminal, Side::Bottom),
    ] {
        let group = app.active_layout().unwrap().group_of(beside).unwrap();
        app.apply_layout(0, Command::SplitGroup { tab, group, side });
    }
    let mut window = whole_window(app);
    let mut add_after = |focused: [TabId; 3]| {
        for tab in focused.into_iter().chain([one]) {
            window.state_mut().show_tab(tab);
            window.run_steps(3);
        }
        assert!(composer_focused(&window));
        press_shortcut(&mut window, CTRL_ALT);
        confirm_chat(&mut window);
        (
            texts(&window),
            window.state().current_composer().input.clone(),
        )
    };

    let from_terminal = vec![output("from the tab")];
    let added = add_after([file, terminal, two]);
    assert_eq!(added, (from_terminal.clone(), String::new()));
    let added = add_after([terminal, two, file]);
    assert_eq!(added, (from_terminal, "@a.rs ".into()));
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

    press_shortcut(&mut window, CTRL_ALT);
    confirm_chat(&mut window);

    assert_eq!(texts(&window), [output("from the tab")]);
    assert_eq!(window.state().current_composer().input, "");
}

#[cfg(unix)]
#[test]
fn on_settings_or_under_a_dialog_or_picker_the_shortcut_does_nothing() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let tab = open_terminal_tab(&mut app, "from the tab");
    let mut window = whole_window(app);
    let press = |window: &mut Harness<'_, OxiApp>| {
        press_shortcut(window, CTRL_ALT);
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
    assert_eq!(app.current_composer().input, "@a.rs ");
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

    press_shortcut(&mut window, CTRL_ALT);
    confirm_chat(&mut window);

    assert_eq!(window.state().current_composer().pending_images.len(), 1);
}
