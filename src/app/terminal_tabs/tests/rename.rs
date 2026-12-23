//! Renaming a terminal tab in the strip, driven through the window.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use super::*;
use crate::app::add_to_chat::tests as chat;

/// A window with a terminal tab whose shell has not started, behind chat One.
fn window_on_unstarted(folder: &chat::Folder) -> (Harness<'static, OxiApp>, TabId) {
    let mut app = chat::app(folder);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    app.select_session_in_workspace(0, 0);
    (chat::window(app), tab)
}

fn center(window: &Harness<'_, OxiApp>, label: &str) -> egui::Pos2 {
    window.get_by_label(label).rect().center()
}

/// Replaces what the focused field holds with `name` and presses Enter.
fn enter_name(window: &mut Harness<'_, OxiApp>, name: &str) {
    window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    window.key_press(egui::Key::Backspace);
    window.run_steps(1);
    window.event(egui::Event::Text(name.to_owned()));
    window.key_press(egui::Key::Enter);
    window.run_steps(3);
}

/// Renames the tab called `from` from its menu.
fn rename(window: &mut Harness<'_, OxiApp>, from: &str, to: &str) {
    let tab = center(window, from);
    chat::pick_from_menu(window, tab, "Rename…");
    enter_name(window, to);
}

#[test]
fn rename_in_the_tabs_menu_names_it_in_the_strip_and_in_all_tabs() {
    let folder = chat::Folder::new();
    let (mut window, _) = window_on_unstarted(&folder);

    rename(&mut window, "Shell 1", "api server");

    assert!(window.query_by_label("Shell 1").is_none());
    assert_eq!(window.query_all_by_label("api server").count(), 1);

    window.get_by_label("All tabs").click();
    window.run_steps(3);
    assert_eq!(
        window.query_all_by_label("api server").count(),
        2,
        "in the strip and in the list"
    );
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

/// A window with a terminal tab in front that a program titled "make".
#[cfg(unix)]
fn window_on_shell(folder: &chat::Folder) -> (Harness<'static, OxiApp>, TabId) {
    let mut app = chat::app(folder);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    titled_shell(&mut app, tab, "make");
    (chat::window(app), tab)
}

#[cfg(unix)]
fn double_click(window: &mut Harness<'_, OxiApp>, at: egui::Pos2) {
    // Each event gets a frame, and the test's frames are a quarter of a second apart.
    window.ctx.options_mut(|options| {
        options.input_options.max_double_click_delay = 60.0;
    });
    for _ in 0..2 {
        chat::click_at(window, at, egui::PointerButton::Primary);
    }
}

#[cfg(unix)]
#[test]
fn a_double_click_edits_the_name_and_enter_gives_the_keys_back_to_the_shell() {
    let folder = chat::Folder::new();
    let (mut window, tab) = window_on_shell(&folder);
    assert!(window.state().terminal_tab_focused(&window.ctx));

    let at = center(&window, "make");
    double_click(&mut window, at);
    assert!(!window.state().terminal_tab_focused(&window.ctx));
    enter_name(&mut window, "api");

    assert!(window.query_by_label("api").is_some());
    assert!(window.query_by_label("make").is_none());
    assert!(window.state().terminal_tab_focused(&window.ctx));
    let shown = window.state().terminal_tab_text(0, tab).unwrap();
    assert_eq!(shown, "ready", "the name did not go to the shell");
}

#[cfg(unix)]
#[test]
fn escape_leaves_the_name_as_it_was() {
    let folder = chat::Folder::new();
    let (mut window, tab) = window_on_shell(&folder);

    let at = center(&window, "make");
    double_click(&mut window, at);
    window.event(egui::Event::Text("not this".to_owned()));
    window.run_steps(1);
    window.key_press(egui::Key::Escape);
    window.run_steps(3);

    assert!(window.query_by_label("make").is_some());
    assert!(window.state().terminal_tab_focused(&window.ctx));
    let shown = window.state().terminal_tab_text(0, tab).unwrap();
    assert_eq!(shown, "ready");
}

#[cfg(unix)]
#[test]
fn a_tab_whose_shell_exited_is_renamed_without_the_note_that_it_did() {
    let folder = chat::Folder::new();
    let mut app = chat::app(&folder);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    let program = run_sleep(&mut app, 0, tab);
    program.kill().unwrap();
    assert!(ended(&program));
    let mut window = chat::window(app);

    let at = center(&window, "Agent 1 (exited)");
    chat::pick_from_menu(&mut window, at, "Rename…");
    window.event(egui::Event::Text(" old".to_owned()));
    window.key_press(egui::Key::Enter);
    window.run_steps(3);

    assert!(window.query_by_label("Agent 1 old (exited)").is_some());
}

#[cfg(unix)]
#[test]
fn a_program_cannot_change_the_name_and_an_empty_one_brings_its_title_back() {
    let folder = chat::Folder::new();
    let (mut window, tab) = window_on_shell(&folder);
    rename(&mut window, "make", "api");

    titled_shell(window.state_mut(), tab, "deploy");
    window.run_steps(2);
    assert!(window.query_by_label("api").is_some());
    assert!(window.query_by_label("deploy").is_none());

    rename(&mut window, "api", "");
    assert!(window.query_by_label("deploy").is_some());
    assert!(window.query_by_label("api").is_none());
}

#[cfg(unix)]
#[test]
fn what_a_renamed_tab_adds_to_a_chat_is_called_by_its_name() {
    let folder = chat::Folder::new();
    let (mut window, _) = window_on_shell(&folder);
    rename(&mut window, "make", "api");

    let tab = center(&window, "api");
    chat::pick_from_menu(&mut window, tab, "Add to Chat");
    chat::confirm_chat(&mut window);

    assert_eq!(chat::attached(window.state()), ["terminal: api"]);
}

#[cfg(unix)]
#[test]
fn the_name_comes_back_after_a_restart_and_clearing_it_then_shows_the_last_title() {
    let (dir, root) = scratch("rename-restart");
    let mut first = launch(&dir, &root);
    first.open_terminal_tab();
    let tab = first.terminal_tab_in_front().unwrap();
    titled_shell(&mut first, tab, "make");
    let mut window = chat::window(first);
    rename(&mut window, "make", "api");
    let mut first = window.into_state();
    // What quitting does.
    first.save_terminal_titles();
    first.flush_layout_json();
    drop(first);

    let mut second = launch(&dir, &root);
    // Another tab is in front, so the shell does not start.
    second.select_session_in_workspace(0, 0);
    let mut window = chat::window(second);

    assert!(window.query_by_label("api").is_some());
    rename(&mut window, "api", "");
    assert!(window.query_by_label("make").is_some());
    assert!(!window.state().terminal_tab_running(0, tab));
    let _ = std::fs::remove_dir_all(&dir);
}
