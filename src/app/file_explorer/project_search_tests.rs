//! Find in Files, driven through the window: the keys and clicks, then what the form in the
//! sidebar, the results and the files show.

use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Rect};
use egui_kittest::Node;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use crate::app::add_to_chat::tests::{Folder, app, click_at, window};
use crate::app::conversation::find_tests::{Window, press, type_text};
use crate::app::right_sidebar::ExplorerView;
use crate::settings::RightSidebarTab;
use crate::theme::{ICON_REPLACE_ALL, c_error_stroke};

const NONE: Modifiers = Modifiers::NONE;

/// The window with Find in Files open on `folder` and the keys in its Search field.
fn searching(folder: &Folder) -> Window {
    let mut app = app(folder);
    // Not `show_project_search`: that saves the open sidebar in the settings all tests share.
    app.conv.right_sidebar.open = true;
    app.conv.right_sidebar.tab = RightSidebarTab::Explorer;
    app.conv.right_sidebar.explorer = ExplorerView::Search;
    app.conv.project_search.focus_query = true;
    window(app)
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
