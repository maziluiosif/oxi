//! Find in Files, driven through the window: the keys and clicks, then what the form in the
//! sidebar, the results and the files show.

use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Rect};
use egui_kittest::Node;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use crate::app::add_to_chat::tests::{Folder, app, click_at, pick_from_menu, window};
use crate::app::commands::Panel;
use crate::app::conversation::find_tests::{
    CMD, CMD_SHIFT, Window, click_button, press, type_text,
};
use crate::settings::RightSidebarTab;
use crate::theme::{ICON_REPLACE_ALL, c_error_stroke};

const NONE: Modifiers = Modifiers::NONE;

/// The window with Find in Files open on `folder` and the keys in its Search field.
fn searching(folder: &Folder) -> Window {
    let mut app = app(folder);
    // Not `show_project_search`: that saves the open sidebar in the settings all tests share.
    app.conv.right_sidebar.open = true;
    app.conv.right_sidebar.tab = RightSidebarTab::Search;
    app.conv.project_search.focus_query = true;
    window(app)
}

/// The window on `folder` with the right sidebar closed. The settings that opening it saves are
/// this test's own.
fn closed(folder: &Folder) -> Window {
    crate::app_dirs::isolate_config_dir("project-search");
    window(app(folder))
}

/// The right sidebar's tab that shows, by the check marks of the menu's panels too.
fn shown_tab(window: &Window) -> Option<&'static str> {
    let is_selected = |tab: &str| {
        let button = window.query_by_role_and_label(egui::accesskit::Role::Button, tab);
        let toggled = button.and_then(|button| button.accesskit_node().toggled());
        toggled == Some(egui::accesskit::Toggled::True)
    };
    let shown = ["Explorer", "Search"].map(is_selected);
    let checked = [Panel::Explorer, Panel::Search]
        .map(|panel| window.state().panel_shown(&window.ctx, panel));
    assert_eq!(checked, shown, "the menu's check marks");
    match shown {
        [true, false] => Some("Explorer"),
        [false, true] => Some("Search"),
        _ => None,
    }
}

/// Whether the window has this very text.
fn shows(window: &Window, text: &str) -> bool {
    let texts = window.query_all_by_role(egui::accesskit::Role::Label);
    texts
        .filter_map(|shown| shown.value())
        .any(|shown| shown == text)
}

/// Steps the window until it is as told: the search runs beside it.
#[track_caller]
fn wait_until(window: &mut Window, is_so: impl Fn(&Window) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !is_so(window) {
        assert!(Instant::now() < deadline, "waited too long");
        std::thread::sleep(Duration::from_millis(10));
        window.step();
    }
}

#[track_caller]
fn wait_for(window: &mut Window, text: &str) {
    wait_until(window, |window| shows(window, text));
}

/// The form's fields, top to bottom: Search, Replace while it shows, then the files to include and
/// to exclude.
fn fields(window: &Window) -> Vec<Node<'_>> {
    let sidebar = window.state().conv.right_sidebar.clamped_width();
    let left = window.ctx.content_rect().right() - sidebar;
    let fields = window.query_all_by_role(egui::accesskit::Role::TextInput);
    let mut fields: Vec<_> = fields.filter(|field| field.rect().left() > left).collect();
    fields.sort_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
    fields
}

fn click(window: &mut Window, label: &str) {
    window.get_by_label(label).click();
    window.run_steps(3);
}

fn is_disabled(window: &Window, label: &str) -> bool {
    let node = window.get_by_label(label);
    node.accesskit_node().is_disabled()
}

/// How opaque and light the only `icon` in the window is painted.
fn ink(window: &Window, icon: &str) -> u32 {
    let mut shapes = window.output().shapes.iter();
    let color = shapes.find_map(|clipped| match &clipped.shape {
        egui::Shape::Text(shape) if shape.galley.text() == icon => Some(shape.fallback_color),
        _ => None,
    });
    let [r, g, b, a] = color.expect(icon).to_array();
    [r, g, b, a].into_iter().map(u32::from).sum()
}

#[test]
fn replace_all_is_off_until_a_search_found_something_and_asks_before_it_replaces() {
    let folder = Folder::new();
    let mut window = searching(&folder);
    click(&mut window, "Show Replace");
    assert!(is_disabled(&window, "Replace all"), "nothing was searched");

    fields(&window)[0].click();
    window.event(egui::Event::Text("nowhere".into()));
    window.run_steps(2);
    assert!(is_disabled(&window, "Replace all"), "the search runs");
    wait_for(&mut window, "No results.");
    assert!(is_disabled(&window, "Replace all"), "nothing was found");
    let off = ink(&window, ICON_REPLACE_ALL);
    click(&mut window, "Replace all");
    assert!(!shows(&window, "Replace in files?"));

    fields(&window)[0].click();
    press(&mut window, Modifiers::COMMAND, Key::A);
    type_text(&mut window, "fn");
    wait_for(&mut window, "2 results in 1 file");
    assert!(!is_disabled(&window, "Replace all"));
    let on = ink(&window, ICON_REPLACE_ALL);
    assert!(off * 3 < on * 2, "it looks off too: {off} and {on}");
    click(&mut window, "Replace all");
    assert!(shows(&window, "Replace in files?"));
    press(&mut window, NONE, Key::Escape);
    let text = || std::fs::read_to_string(folder.0.join("a.rs")).unwrap();
    assert_eq!(text(), "fn a() {}\nfn b() {}\n");

    fields(&window)[1].click();
    window.run_steps(2);
    type_text(&mut window, "pub fn");
    click(&mut window, "Replace all");
    click(&mut window, "Replace");
    assert_eq!(text(), "pub fn a() {}\npub fn b() {}\n");
}

/// Where a field with a red border is.
fn red_fields(window: &Window) -> Vec<Rect> {
    let shapes = window.output().shapes.iter();
    let red = shapes.filter_map(|clipped| match &clipped.shape {
        egui::Shape::Rect(shape) if shape.stroke.color == c_error_stroke() => Some(shape.rect),
        _ => None,
    });
    red.collect()
}

#[test]
fn the_options_are_in_the_search_field_which_turns_red_for_an_invalid_pattern() {
    let folder = Folder::new();
    let mut window = searching(&folder);
    type_text(&mut window, "FN (");
    wait_for(&mut window, "No results.");
    assert_eq!(red_fields(&window), []);

    let options = ["Regular expression", "Case sensitive", "Whole word"];
    let is_on = |window: &Window, name: &str| {
        let toggled = window.get_by_label(name).accesskit_node().toggled();
        toggled == Some(egui::accesskit::Toggled::True)
    };
    assert_eq!(options.map(|name| is_on(&window, name)), [false; 3]);
    let text = fields(&window)[0].rect();
    click(&mut window, "Regular expression");
    assert_eq!(
        options.map(|name| is_on(&window, name)),
        [true, false, false]
    );
    wait_until(&mut window, |window| !red_fields(window).is_empty());
    let red = red_fields(&window);
    assert_eq!(red.len(), 1);
    for name in options {
        let option = window.get_by_label(name).rect();
        assert!(red[0].contains_rect(option), "{name} is in the field");
        assert!(text.right() <= option.left(), "{name} is beside the text");
    }

    fields(&window)[0].click();
    press(&mut window, Modifiers::COMMAND, Key::A);
    type_text(&mut window, "F[N] ");
    wait_for(&mut window, "2 results in 1 file");
    assert_eq!(red_fields(&window), []);
    click(&mut window, "Case sensitive");
    wait_for(&mut window, "No results.");
}

/// What each of [`fields`] holds.
fn texts(window: &Window) -> Vec<String> {
    let fields = fields(window);
    let texts = fields.iter().map(|field| field.value().unwrap_or_default());
    texts.collect()
}

#[test]
fn tab_goes_through_the_form_without_extra_stops() {
    let folder = Folder::new();
    let mut window = searching(&folder);
    press(&mut window, Modifiers::SHIFT, Key::Tab);
    assert!(window.get_by_label("Show Replace").is_focused());
    press(&mut window, NONE, Key::Space);
    assert!(window.get_by_label("Hide Replace").is_focused());
    assert_eq!(texts(&window).len(), 4);
    press(&mut window, NONE, Key::Space);
    assert_eq!(texts(&window).len(), 3);
    press(&mut window, NONE, Key::Space);

    press(&mut window, NONE, Key::Tab);
    type_text(&mut window, "nowhere");
    for name in ["Regular expression", "Case sensitive", "Whole word"] {
        press(&mut window, NONE, Key::Tab);
        assert!(window.get_by_label(name).is_focused(), "{name}");
    }
    for text in ["new", "*.rs", "*.lock"] {
        press(&mut window, NONE, Key::Tab);
        type_text(&mut window, text);
    }
    assert_eq!(texts(&window), ["nowhere", "new", "*.rs", "*.lock"]);
}

/// Whether the results have a row that reads `text`. The rows are painted, not labels.
fn has_row(window: &Window, text: &str) -> bool {
    let mut shapes = window.output().shapes.iter();
    shapes.any(|clipped| match &clipped.shape {
        egui::Shape::Text(shape) => shape.galley.text() == text,
        _ => false,
    })
}

#[test]
fn a_click_beside_the_text_of_the_search_field_goes_back_to_it_from_the_results() {
    let folder = Folder::new();
    let mut window = searching(&folder);
    type_text(&mut window, "fn");
    wait_for(&mut window, "2 results in 1 file");
    let hit = "fn b() {}";
    assert!(has_row(&window, hit));
    press(&mut window, NONE, Key::ArrowDown);
    press(&mut window, NONE, Key::Enter);
    assert!(!has_row(&window, hit), "Enter folds the selected file");
    press(&mut window, NONE, Key::Enter);
    assert!(has_row(&window, hit));

    let text = fields(&window)[0].rect();
    let beside = text.left_center() - egui::vec2(4.0, 0.0);
    click_at(&mut window, beside, egui::PointerButton::Primary);
    press(&mut window, NONE, Key::Enter);
    wait_for(&mut window, "2 results in 1 file");
    assert!(has_row(&window, hit), "Enter searches again");
}

/// A click in the open `a.rs`, then the keys to the name of its first function.
fn caret_to_a(window: &mut Window) {
    click_at(
        window,
        egui::pos2(300.0, 200.0),
        egui::PointerButton::Primary,
    );
    for key in [
        Key::ArrowUp,
        Key::ArrowUp,
        Key::ArrowRight,
        Key::ArrowRight,
        Key::ArrowRight,
    ] {
        press(window, NONE, key);
    }
}

/// The window with the references to `a` of the open `a.rs` listed.
fn references(folder: &Folder) -> Window {
    let mut window = closed(folder);
    window.state_mut().open_editor_file(folder.0.join("a.rs"));
    window.run_steps(4);
    caret_to_a(&mut window);
    press(&mut window, Modifiers::SHIFT, Key::F12);
    assert!(shows(&window, "References to"));
    wait_for(&mut window, "1 result in 1 file");
    window
}

#[test]
fn the_keys_and_menus_of_explorer_and_search_show_their_tab() {
    let folder = Folder::new();
    std::fs::create_dir(folder.0.join("src")).unwrap();
    std::fs::write(folder.0.join("src/b.rs"), "fn c() {}\n").unwrap();
    let mut window = closed(&folder);
    assert_eq!(shown_tab(&window), None);
    press(&mut window, CMD_SHIFT, Key::F);
    assert_eq!(shown_tab(&window), Some("Search"));
    press(&mut window, CMD_SHIFT, Key::F);
    assert_eq!(shown_tab(&window), Some("Search"), "again keeps it");
    type_text(&mut window, "fn");
    wait_for(&mut window, "3 results in 2 files");

    press(&mut window, CMD, Key::E);
    assert_eq!(shown_tab(&window), Some("Explorer"));
    wait_until(&mut window, |window| {
        window.query_by_label("a.rs").is_some()
    });
    // Folders come first and have no name to find them by: the row above the file is src.
    let file = window.get_by_label("a.rs").rect();
    let src = file.center() - egui::vec2(0.0, file.height());
    pick_from_menu(&mut window, src, "Find in folder…");
    assert_eq!(shown_tab(&window), Some("Search"));
    assert_eq!(texts(&window), ["fn", "src/**", ""]);
    wait_for(&mut window, "1 result in 1 file");

    let file = folder.0.join("a.rs");
    window.state_mut().open_editor_file(file);
    window.run_steps(4);
    let tab = window.get_by_label("a.rs").rect().center();
    pick_from_menu(&mut window, tab, "Reveal in Explorer");
    assert_eq!(shown_tab(&window), Some("Explorer"));

    caret_to_a(&mut window);
    press(&mut window, Modifiers::SHIFT, Key::F12);
    assert_eq!(shown_tab(&window), Some("Search"));
    assert!(shows(&window, "References to"));
    wait_for(&mut window, "1 result in 1 file");
}

#[test]
fn a_click_on_the_search_tab_focuses_the_query_and_keeps_the_search() {
    let folder = Folder::new();
    let mut window = closed(&folder);
    window.state_mut().open_editor_file(folder.0.join("a.rs"));
    press(&mut window, CMD_SHIFT, Key::F);
    type_text(&mut window, "fn b");
    click(&mut window, "Case sensitive");
    fields(&window)[1].click();
    type_text(&mut window, "*.rs");
    wait_for(&mut window, "1 result in 1 file");
    let kept = ["fn b", "*.rs", ""];

    caret_to_a(&mut window);
    press(&mut window, Modifiers::SHIFT, Key::ArrowRight);
    click_button(&mut window, "Search");
    assert_eq!(texts(&window), kept, "not the editor's selection");
    assert!(fields(&window)[0].is_focused(), "while Search shows");

    click_button(&mut window, "History");
    click_button(&mut window, "Search");
    assert_eq!(texts(&window), kept);
    let case_sensitive = window.get_by_label("Case sensitive").accesskit_node();
    let on = Some(egui::accesskit::Toggled::True);
    assert_eq!(case_sensitive.toggled(), on);
    assert!(shows(&window, "1 result in 1 file"));
    assert!(has_row(&window, "fn b() {}"));
    type_text(&mut window, "nowhere");
    assert_eq!(texts(&window), ["nowhere", "*.rs", ""], "typed at once");
}

#[test]
fn a_click_on_the_search_tab_goes_to_the_listed_references() {
    let folder = Folder::new();
    let mut window = references(&folder);
    let reference = "fn a() {}";
    assert!(has_row(&window, reference));

    click_button(&mut window, "History");
    click_button(&mut window, "Search");
    assert!(shows(&window, "References to"), "they are kept");
    press(&mut window, NONE, Key::ArrowDown);
    press(&mut window, NONE, Key::Enter);
    assert!(!has_row(&window, reference), "Enter folds the first file");
    // Nothing would show it until a query field takes the keys from what has them by then.
    assert!(!window.state().conv.project_search.focus_query);
}

#[test]
fn cmd_shift_f_goes_back_from_references_to_the_last_text_search() {
    let folder = Folder::new();
    let mut window = references(&folder);
    click(&mut window, "Text search");
    type_text(&mut window, "fn b");
    wait_for(&mut window, "1 result in 1 file");
    caret_to_a(&mut window);
    press(&mut window, Modifiers::SHIFT, Key::F12);
    wait_for(&mut window, "1 result in 1 file");
    assert!(has_row(&window, "fn a() {}"));

    press(&mut window, CMD_SHIFT, Key::F);
    assert!(!shows(&window, "References to"));
    assert_eq!(texts(&window), ["fn b", "", ""]);
    assert!(fields(&window)[0].is_focused());
    wait_for(&mut window, "1 result in 1 file");
    assert!(has_row(&window, "fn b() {}"));
    assert!(!has_row(&window, "fn a() {}"));
}

#[test]
fn cmd_shift_f_searches_the_selection_also_from_references() {
    let folder = Folder::new();
    let mut window = references(&folder);
    for time in ["from references", "from the same search"] {
        // The editor forgets its selection when the keys leave it.
        caret_to_a(&mut window);
        press(&mut window, Modifiers::SHIFT, Key::ArrowRight);
        press(&mut window, CMD_SHIFT, Key::F);
        assert!(!shows(&window, "References to"));
        assert_eq!(texts(&window), ["a", "", ""], "{time}");
        assert!(fields(&window)[0].is_focused(), "{time}");
        wait_for(&mut window, "1 result in 1 file");
        assert!(has_row(&window, "fn a() {}"));

        press(&mut window, NONE, Key::ArrowDown);
        press(&mut window, NONE, Key::Enter);
        assert!(
            !has_row(&window, "fn a() {}"),
            "{time}: Enter folds the file"
        );
        press(&mut window, NONE, Key::Enter);
    }
}

#[test]
fn enter_on_the_search_tab_only_gives_the_keys_to_the_references() {
    let folder = Folder::new();
    let mut window = references(&folder);
    press(&mut window, NONE, Key::ArrowDown);
    let button = egui::accesskit::Role::Button;
    window.get_by_role_and_label(button, "Search").focus();
    window.run_steps(2);
    let tab = window.get_by_role_and_label(button, "Search");
    assert!(tab.is_focused());
    press(&mut window, NONE, Key::Enter);
    assert!(
        has_row(&window, "fn a() {}"),
        "the selected file is not folded"
    );
    press(&mut window, NONE, Key::Enter);
    assert!(!has_row(&window, "fn a() {}"), "the results have the keys");
}

/// Checks that the buttons are at the right end of the line that reads `count`, clear of it.
/// Returns how high the text is.
#[track_caller]
fn assert_buttons_beside(window: &Window, count: &str) -> f32 {
    let texts = window.query_all_by_role(egui::accesskit::Role::Label);
    let mut texts = texts.filter(|text| text.value().as_deref() == Some(count));
    let count = texts.next().expect(count).rect();
    let [collapse, clear] =
        ["Collapse all", "Clear results"].map(|name| window.get_by_label(name).rect());
    for button in [collapse, clear] {
        assert!(button.y_range().contains(count.center().y));
    }
    assert!(count.right() <= collapse.left() && collapse.right() <= clear.left());
    // The sidebar's padding, and the harness has a margin as wide.
    let beside = window.ctx.content_rect().right() - clear.right();
    assert_eq!(beside, 16.0, "at the end of the line");
    count.height()
}

fn has_result_buttons(window: &Window) -> bool {
    ["Collapse all", "Expand all", "Clear results"]
        .iter()
        .any(|name| window.query_by_label(name).is_some())
}

#[test]
fn the_results_are_folded_and_cleared_beside_their_count() {
    let folder = Folder::new();
    let mut window = searching(&folder);
    assert!(!has_result_buttons(&window), "nothing was searched");
    let labels = window.query_all_by_role(egui::accesskit::Role::Label);
    let below_fields = fields(&window)[2].rect().bottom();
    let sidebar = fields(&window)[2].rect().x_range();
    let labels = labels.filter(|label| {
        sidebar.contains(label.rect().center().x) && label.rect().top() > below_fields
    });
    assert_eq!(labels.count(), 0, "no text under the fields");
    let tab = window.get_by_role_and_label(egui::accesskit::Role::Button, "Search");
    let below = fields(&window)[0].rect().top() - tab.rect().bottom();
    assert!((0.0..16.0).contains(&below), "no row in between: {below}");
    type_text(&mut window, "nowhere");
    wait_for(&mut window, "No results.");
    assert!(!has_result_buttons(&window), "nothing was found");

    press(&mut window, CMD, Key::A);
    type_text(&mut window, "fn");
    wait_for(&mut window, "2 results in 1 file");
    assert_buttons_beside(&window, "2 results in 1 file");
    click(&mut window, "Collapse all");
    assert!(!has_row(&window, "fn b() {}"));
    click(&mut window, "Expand all");
    assert!(has_row(&window, "fn b() {}"));

    click(&mut window, "Clear results");
    assert!(!has_result_buttons(&window));
    assert!(!has_row(&window, "fn b() {}"));
    assert_eq!(texts(&window), ["", "", ""]);
    type_text(&mut window, "fn a");
    wait_for(&mut window, "1 result in 1 file");
}

#[test]
fn a_long_count_wraps_beside_the_buttons_of_a_narrow_sidebar() {
    let folder = Folder::new();
    let mut window = searching(&folder);
    window.state_mut().conv.right_sidebar.width = 240.0;
    type_text(&mut window, "fn");
    wait_for(&mut window, "2 results in 1 file");
    let one_line = assert_buttons_beside(&window, "2 results in 1 file");
    window.state_mut().conv.project_search.replacement = "pub fn".into();
    window.state_mut().replace_in_files();
    let count = "Replaced 2 matches in 1 file. 2 results in 1 file";
    wait_for(&mut window, count);
    let two_lines = assert_buttons_beside(&window, count);
    assert!(two_lines > 1.5 * one_line);
}

#[test]
fn references_are_folded_and_cleared_like_search_results() {
    let folder = Folder::new();
    let mut window = references(&folder);
    assert_buttons_beside(&window, "1 result in 1 file");
    click(&mut window, "Collapse all");
    assert!(!has_row(&window, "fn a() {}"));

    click(&mut window, "Clear results");
    assert!(!has_result_buttons(&window));
    assert!(!shows(&window, "References to"));
    type_text(&mut window, "fn");
    wait_for(&mut window, "2 results in 1 file");
}

#[test]
fn search_is_still_the_tab_after_a_restart_and_leaves_the_keys_where_they_are() {
    let folder = Folder::new();
    let mut before = closed(&folder);
    press(&mut before, CMD_SHIFT, Key::F);
    drop(before);

    let mut app = app(&folder);
    app.conv.right_sidebar.open = true;
    let mut window = window(app);
    assert_eq!(shown_tab(&window), Some("Search"));
    type_text(&mut window, "hello");
    assert_eq!(texts(&window), ["", "", ""]);
    assert_eq!(window.state().current_composer().input, "hello");
}
