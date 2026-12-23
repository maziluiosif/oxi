//! The keyboard's ways from group to group, driven through the window: ⌘\ and the palette's
//! commands.

use eframe::egui::{Key, Modifiers};
use egui_kittest::Harness;

use crate::app::OxiApp;
use crate::app::add_to_chat::tests::shortcut::whole_window;
use crate::app::add_to_chat::tests::{Folder, app, composer_focused, picker_rows, search_chats};
use crate::app::layout::{Command, Side, TabId, TabKey};
use crate::app::terminal_tabs::KeyFocus;

use super::editor_tests::CMD;

type Window = Harness<'static, OxiApp>;

/// `One Two | (a.rs / b.rs)`, with `b.rs` focused before chat One, which has the focus.
fn chat_beside_two_files(folder: &Folder) -> OxiApp {
    std::fs::write(folder.0.join("b.rs"), "let b = 1;\n").unwrap();
    let mut app = app(folder);
    let one = app.chat_tab_of(0, 0).unwrap();
    app.open_editor_file(folder.0.join("a.rs"));
    let (a, _) = app.front_tab().unwrap();
    app.open_editor_file(folder.0.join("b.rs"));
    let (b, _) = app.front_tab().unwrap();
    split(&mut app, a, one, Side::Right);
    split(&mut app, b, a, Side::Bottom);
    app.show_tab(one);
    app
}

/// Gives `tab` a group of its own on `side` of `beside`'s.
fn split(app: &mut OxiApp, tab: TabId, beside: TabId, side: Side) {
    let group = app.active_layout().unwrap().group_of(beside).unwrap();
    app.apply_layout(0, Command::SplitGroup { tab, group, side });
    app.refollow_file_tabs();
}

/// The tab in front of the focused group.
fn front(window: &Window) -> String {
    let app = window.state();
    match app.front_tab().unwrap().1 {
        TabKey::Chat(chat) => {
            let si = app.session_of_chat(0, chat).unwrap();
            app.conv.workspaces[0].sessions[si].title.clone()
        }
        TabKey::File(path) => path.file_name().unwrap().to_string_lossy().into(),
        TabKey::Terminal => "terminal".into(),
        other => panic!("{other:?}"),
    }
}

/// Picks `command` in the palette. Returns what is in front then.
#[track_caller]
fn run(window: &mut Window, command: &str) -> String {
    let keys = Modifiers::COMMAND | Modifiers::SHIFT;
    window.key_press_modifiers(keys, Key::P);
    window.run_steps(3);
    search_chats(window, command);
    assert_eq!(picker_rows(window)[0], format!("Chat: {command}"));
    window.key_press(Key::Enter);
    window.run_steps(6);
    front(window)
}

fn press_next_group(window: &mut Window) -> String {
    window.key_press_modifiers(CMD, Key::Backslash);
    window.run_steps(3);
    front(window)
}

#[test]
fn the_palette_focuses_the_group_on_a_side_and_does_nothing_at_the_edge() {
    let folder = Folder::new();
    let mut window = whole_window(chat_beside_two_files(&folder));

    // Both files' groups touch the chat's: the one focused last gets it.
    assert_eq!(run(&mut window, "Focus Group Right"), "b.rs");
    assert_eq!(window.state().key_focus(&window.ctx), KeyFocus::Editor);
    assert_eq!(run(&mut window, "Focus Group Above"), "a.rs");
    assert_eq!(window.state().key_focus(&window.ctx), KeyFocus::Editor);
    assert_eq!(run(&mut window, "Focus Group Left"), "One");
    assert!(composer_focused(&window));
    assert_eq!(run(&mut window, "Focus Group Right"), "a.rs");
    assert_eq!(run(&mut window, "Focus Group Below"), "b.rs");

    assert_eq!(run(&mut window, "Focus Group Below"), "b.rs");
    assert_eq!(run(&mut window, "Focus Group Right"), "b.rs");
    assert_eq!(run(&mut window, "Focus Group Left"), "One");
    for command in ["Focus Group Left", "Focus Group Above", "Focus Group Below"] {
        assert_eq!(run(&mut window, command), "One", "{command}");
        assert!(composer_focused(&window), "{command}");
    }
}

#[test]
fn the_next_group_is_the_next_one_in_reading_order_whatever_was_focused_last() {
    let folder = Folder::new();
    let mut window = whole_window(chat_beside_two_files(&folder));

    let shown: Vec<String> = (0..4).map(|_| press_next_group(&mut window)).collect();
    assert_eq!(shown, ["a.rs", "b.rs", "One", "a.rs"]);
    assert_eq!(run(&mut window, "Focus Next Group"), "b.rs");
}

#[test]
fn focus_next_group_is_the_only_one_of_the_focus_commands_with_keys() {
    let menus = crate::app::commands::menus().iter();
    let commands = menus.flat_map(|menu| &menu.entries).filter_map(|entry| {
        let crate::app::commands::Entry::Command(command) = entry else {
            return None;
        };
        let keys = command.shortcut.is_some();
        command
            .label
            .starts_with("Focus")
            .then_some((command.label, keys))
    });
    assert_eq!(
        commands.collect::<Vec<_>>(),
        [
            ("Focus Next Group", true),
            ("Focus Group Left", false),
            ("Focus Group Right", false),
            ("Focus Group Above", false),
            ("Focus Group Below", false),
        ]
    );
}

#[test]
fn the_palette_lists_the_focus_commands_only_while_split() {
    let folder = Folder::new();
    let mut window = whole_window(chat_beside_two_files(&folder));
    let listed = |window: &mut Window| {
        window.state_mut().open_file_picker_with(">");
        window.run_steps(3);
        search_chats(window, "focus group");
        let mut rows = picker_rows(window);
        rows.retain(|row| row.starts_with("Chat: Focus"));
        rows.sort();
        window.key_press(Key::Escape);
        window.run_steps(3);
        rows
    };
    let all = ["Above", "Below", "Left", "Right"].map(|side| format!("Chat: Focus Group {side}"));
    let next = "Chat: Focus Next Group".to_owned();
    // At the edge too: what a side has goes by the dividers.
    assert_eq!(listed(&mut window), [&all[..], &[next]].concat());

    window.state_mut().merge_groups();
    window.run_steps(3);
    assert_eq!(listed(&mut window), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn on_a_mac_the_next_group_key_leaves_a_terminal_too() {
    use crate::app::add_to_chat::tests::open_terminal;
    use crate::terminal::test_support::echoing;

    let folder = Folder::new();
    let mut app = chat_beside_two_files(&folder);
    let terminal = open_terminal(&mut app, echoing("ready"));
    let one = app.chat_tab_of(0, 0).unwrap();
    split(&mut app, terminal, one, Side::Bottom);
    app.show_tab(one);
    let mut window = whole_window(app);

    assert_eq!(press_next_group(&mut window), "terminal");
    assert!(window.state().terminal_tab_focused(&window.ctx));
    // Elsewhere Ctrl+\ is the shell's: it quits the program that runs in it.
    let next = if cfg!(target_os = "macos") {
        "a.rs"
    } else {
        "terminal"
    };
    assert_eq!(press_next_group(&mut window), next);
}
