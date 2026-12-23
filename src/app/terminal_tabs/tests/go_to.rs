//! ⌘T and Ctrl+`, driven through the whole window: which tab comes to the front and has the keys,
//! and what they do before there are tabs.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use super::*;
use crate::app::add_to_chat::tests as chat;
use crate::app::add_to_chat::tests::shortcut::whole_window;

/// ⌘T; Ctrl+T off macOS.
const NEW: (egui::Modifiers, egui::Key) = if cfg!(target_os = "macos") {
    let cmd = egui::Modifiers::MAC_CMD.plus(egui::Modifiers::COMMAND);
    (cmd, egui::Key::T)
} else {
    (CTRL, egui::Key::T)
};

/// Ctrl+` as each platform reports it.
const GO: (egui::Modifiers, egui::Key) = (CTRL, egui::Key::Backtick);

const CTRL: egui::Modifiers = if cfg!(target_os = "macos") {
    egui::Modifiers::CTRL
} else {
    egui::Modifiers::CTRL.plus(egui::Modifiers::COMMAND)
};

fn press(window: &mut Harness<'_, OxiApp>, (modifiers, key): (egui::Modifiers, egui::Key)) {
    window.key_press_modifiers(modifiers, key);
    window.run_steps(4);
}

/// The terminal tabs of worktree `wi`, in strip order.
fn terminals(app: &OxiApp, wi: usize) -> Vec<TabId> {
    let tabs = app.strip_tabs(wi).unwrap();
    let terminals = tabs.iter().filter_map(|tab| match tab {
        StripTab::Terminal(tab, _) => Some(*tab),
        _ => None,
    });
    terminals.collect()
}

#[test]
fn with_no_folder_open_the_keys_only_ask_for_one() {
    for keys in [NEW, GO] {
        let mut app = unloaded_app(1);
        app.conv.no_workspace = true;
        let mut window = whole_window(app);

        press(&mut window, keys);

        let notice = "Open a project first";
        assert!(window.query_by_label_contains(notice).is_some(), "{keys:?}");
        assert!(!window.state().conv.terminal_panel.open);
    }
}

/// Opens a terminal tab with a program already in it. The user's own shell would still be reading
/// its startup files when the test ends, and stopped there it can leave their locks behind.
fn open_running(app: &mut OxiApp) -> TabId {
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    #[cfg(unix)]
    app.terminal_tabs
        .insert_for_test(&app.layout_root(0), tab, chat::shortcut::echoing("ready"));
    tab
}

/// Chats One and Two of `folder` as tabs, One in front, in the whole window.
fn window_on_chat(folder: &chat::Folder, terminals: usize) -> Harness<'static, OxiApp> {
    let mut app = chat::app(folder);
    for _ in 0..terminals {
        open_running(&mut app);
    }
    app.select_session_in_workspace(0, 0);
    whole_window(app)
}

fn front(window: &Harness<'_, OxiApp>) -> Option<TabId> {
    window.state().front_tab().map(|(tab, _)| tab)
}

/// Whether terminal tab `tab` is in front and has the keys.
fn in_terminal(window: &Harness<'_, OxiApp>, tab: TabId) -> bool {
    front(window) == Some(tab) && window.state().terminal_tab_focused(&window.ctx)
}

/// Whether chat `si` is in front and its composer has the keys.
fn in_chat(window: &Harness<'_, OxiApp>, si: usize) -> bool {
    let app = window.state();
    front(window) == app.chat_tab_of(0, si)
        && app.current_chat_key() == Some(app.session_key(0, si))
        && chat::composer_focused(window)
}

#[test]
fn go_to_terminal_goes_to_the_last_used_one_and_back() {
    let folder = chat::Folder::new();
    let mut window = window_on_chat(&folder, 2);
    let [first, second] = terminals(window.state(), 0)[..] else {
        panic!("two terminals")
    };

    press(&mut window, GO);
    assert!(in_terminal(&window, second));
    press(&mut window, GO);
    assert!(in_chat(&window, 0));

    // A click on the other one, and on another chat.
    window.state_mut().show_tab(first);
    window.run_steps(3);
    let two = window.state().chat_tab_of(0, 1).unwrap();
    window.state_mut().show_tab(two);
    window.run_steps(3);
    press(&mut window, GO);
    assert!(in_terminal(&window, first));
    press(&mut window, GO);
    assert!(in_chat(&window, 1));

    assert_eq!(terminals(window.state(), 0), [first, second]);
}

#[test]
fn without_a_terminal_go_to_terminal_opens_one() {
    let folder = chat::Folder::new();
    let mut window = window_on_chat(&folder, 0);

    press(&mut window, GO);

    let [tab] = terminals(window.state(), 0)[..] else {
        panic!("one terminal")
    };
    assert!(in_terminal(&window, tab));
    let app = window.state();
    assert_eq!(app.terminal_tab_cwd(0, tab), app.layout_root(0));
    assert!(!app.conv.terminal_panel.open);
}

#[test]
fn back_goes_to_the_most_recent_other_tab_once_the_one_before_has_closed() {
    let folder = chat::Folder::new();
    let mut window = window_on_chat(&folder, 1);
    let terminal = terminals(window.state(), 0)[0];
    let two = window.state().chat_tab_of(0, 1).unwrap();
    window.state_mut().show_tab(two);
    window.run_steps(3);
    press(&mut window, GO);

    window.state_mut().close_tabs(0, Command::close(two));
    window.run_steps(3);
    press(&mut window, GO);
    assert!(in_chat(&window, 0));

    press(&mut window, GO);
    let one = window.state().chat_tab_of(0, 0).unwrap();
    window.state_mut().close_tabs(0, Command::close(one));
    window.run_steps(3);
    press(&mut window, GO);
    assert!(in_terminal(&window, terminal), "nowhere to go");
}

/// Chats One, in front, and Two in the left group, a terminal alone in the right one, which has
/// the focus.
fn split_window(folder: &chat::Folder) -> (Harness<'static, OxiApp>, TabId) {
    let mut app = chat::app(folder);
    let terminal = open_running(&mut app);
    app.apply_layout(0, Command::Split(terminal));
    app.select_session_in_workspace(0, 0);
    app.show_terminal_tab(terminal);
    let window = whole_window(app);
    assert_eq!(window.state().shown_groups().len(), 2);
    (window, terminal)
}

#[test]
fn while_split_a_terminal_showing_in_the_other_group_only_takes_the_focus() {
    let folder = chat::Folder::new();
    let (mut window, terminal) = split_window(&folder);
    let fronts = |window: &Harness<'_, OxiApp>| {
        let app = window.state();
        let groups = app.shown_groups().into_iter();
        let fronts = groups.map(|group| app.group_front(group).unwrap().0);
        fronts.collect::<Vec<_>>()
    };
    let shown = fronts(&window);
    assert!(in_terminal(&window, terminal));

    // The terminal is drawn after the chat, so it could take the focus back.
    press(&mut window, GO);
    assert!(in_chat(&window, 0));
    assert!(!window.state().terminal_tab_focused(&window.ctx));
    assert_eq!(fronts(&window), shown);

    press(&mut window, GO);
    assert!(in_terminal(&window, terminal));
    assert_eq!(fronts(&window), shown);
}

#[test]
fn back_goes_to_a_file_too() {
    let folder = chat::Folder::new();
    let mut window = window_on_chat(&folder, 1);
    window.state_mut().open_editor_file(folder.0.join("a.rs"));
    window.run_steps(4);
    let file = front(&window);

    press(&mut window, GO);
    assert!(window.state().terminal_tab_focused(&window.ctx));
    press(&mut window, GO);

    assert_eq!(front(&window), file);
    let focus = window.state().key_focus(&window.ctx);
    assert_eq!(focus, KeyFocus::Editor);
}

#[test]
fn the_keys_open_one_terminal_once_the_tabs_have_loaded() {
    for keys in [[NEW, NEW], [GO, GO], [NEW, GO], [GO, NEW]] {
        let mut window = whole_window(unloaded_app(1));

        for key in keys {
            press(&mut window, key);
            let notice = "This project's tabs are still loading";
            assert!(window.query_by_label_contains(notice).is_some());
            assert!(!window.state().conv.terminal_panel.open);
            window.state_mut().conv.composer.notice = None;
        }
        window.state_mut().restore_layouts();
        window.run_steps(4);

        let [tab] = terminals(window.state(), 0)[..] else {
            panic!("one terminal for {keys:?}")
        };
        assert!(in_terminal(&window, tab), "{keys:?}");
    }
}

#[test]
fn leaving_the_worktree_while_its_tabs_load_opens_no_terminal() {
    for keys in [NEW, GO] {
        let mut window = whole_window(unloaded_app(2));
        press(&mut window, keys);

        window.state_mut().select_session_in_workspace(1, 0);
        window.run_steps(2);
        window.state_mut().select_session_in_workspace(0, 0);
        window.state_mut().restore_layouts();
        window.run_steps(4);

        for wi in [0, 1] {
            assert_eq!(terminals(window.state(), wi), [], "{keys:?}");
        }
    }
}

#[test]
fn after_a_restart_go_to_terminal_goes_to_the_first_in_the_strip() {
    let (dir, root) = scratch("go-to-restart");
    let mut first = launch(&dir, &root);
    for _ in 0..3 {
        first.apply_layout(0, open_in(&root));
    }
    let restored = terminals(&first, 0);
    // Dragged to the end: no longer the first, though the oldest.
    let group = first.active_layout().unwrap().active_group();
    let (tab, index) = (restored[0], usize::MAX);
    first.apply_layout(0, Command::Move { tab, group, index });
    first.select_session_in_workspace(0, 0);
    first.flush_layout_json();
    drop(first);

    let mut second = launch(&dir, &root);
    second.go_to_terminal(false);

    assert_eq!(second.terminal_tab_in_front(), Some(restored[1]));
    assert_eq!(terminals(&second, 0).len(), 3, "none opened");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ctrl_backtick_while_the_tabs_load_goes_to_a_restored_terminal() {
    let (dir, root) = scratch("go-to-restored");
    let mut first = launch(&dir, &root);
    first.apply_layout(0, open_in(&root));
    let restored = first.terminal_tab_in_front();
    first.select_session_in_workspace(0, 0);
    first.flush_layout_json();
    drop(first);

    let mut second = unloaded_app(1);
    let restart = launch(&dir, &root);
    second.conv.workspaces = restart.conv.workspaces;
    second.layouts = crate::app::layouts::Layouts::load_from(dir.join("layout.json"));
    second.go_to_terminal(false);
    assert_eq!(second.terminal_tab_in_front(), None);
    second.restore_layouts();
    second.sync_terminal_tabs(&egui::Context::default());

    assert_eq!(second.terminal_tab_in_front(), restored);
    assert_eq!(terminals(&second, 0).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn from_settings_the_key_leaves_them_for_the_terminal_that_was_in_front() {
    let folder = chat::Folder::new();
    let mut window = window_on_chat(&folder, 1);
    let terminal = terminals(window.state(), 0)[0];
    press(&mut window, GO);
    window.state_mut().open_settings_page();
    window.run_steps(2);

    press(&mut window, GO);

    assert!(!window.state().conv.settings_page.open);
    assert!(in_terminal(&window, terminal), "not back to the chat");
}

/// Clicks the status bar's "Go to Terminal".
fn click_button(window: &mut Harness<'_, OxiApp>) {
    let button = window.get_by_label("Go to Terminal").rect().center();
    chat::click_at(window, button, egui::PointerButton::Primary);
    window.run_steps(2);
}

#[test]
fn the_status_bars_button_does_the_same_and_is_lit_in_a_terminal_tab() {
    use egui_kittest::kittest::NodeT as _;
    let lit = |window: &Harness<'_, OxiApp>| {
        let button = window.get_by_label("Go to Terminal");
        button.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
    };
    let folder = chat::Folder::new();
    let mut window = window_on_chat(&folder, 1);
    let terminal = terminals(window.state(), 0)[0];
    assert!(!lit(&window));

    click_button(&mut window);
    assert!(in_terminal(&window, terminal) && lit(&window));
    click_button(&mut window);
    assert!(in_chat(&window, 0) && !lit(&window));
}

#[test]
fn the_status_bars_button_with_nowhere_to_go_back_to_leaves_the_keys_in_the_terminal() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    chat::close_chats(&mut app);
    let terminal = open_running(&mut app);
    let mut window = whole_window(app);
    assert!(in_terminal(&window, terminal));

    click_button(&mut window);

    assert!(in_terminal(&window, terminal));
}

#[test]
fn the_palettes_command_does_the_same() {
    let folder = chat::Folder::new();
    let mut window = window_on_chat(&folder, 1);
    let terminal = terminals(window.state(), 0)[0];
    let run = |window: &mut Harness<'_, OxiApp>| {
        window.state_mut().open_file_picker_with(">");
        window.run_steps(3);
        chat::search_chats(window, "go to terminal");
        assert_eq!(chat::picker_rows(window)[0], "View: Go to Terminal");
        window.key_press(egui::Key::Enter);
        window.run_steps(6);
    };

    run(&mut window);
    assert!(in_terminal(&window, terminal));
    run(&mut window);
    assert!(in_chat(&window, 0));
}

/// The key goes to oxi alone, also while split, where the terminal is drawn in the frame it is
/// pressed in.
#[cfg(unix)]
#[test]
fn the_shell_never_gets_the_key() {
    let folder = chat::Folder::new();
    let (mut window, terminal) = split_window(&folder);

    for _ in 0..4 {
        press(&mut window, GO);
    }
    assert!(in_terminal(&window, terminal));
    window.event(egui::Event::Text("typed".to_owned()));
    window.run_steps(2);

    wait_for_text(window.state(), 0, terminal, "typed");
    let shown = window.state().terminal_tab_text(0, terminal);
    assert_eq!(shown.as_deref(), Some("ready\ntyped"));
}
