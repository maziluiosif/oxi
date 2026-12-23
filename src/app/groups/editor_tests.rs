//! A file, diff or commit in each group, driven through the window: both are drawn, each side
//! keeps its own place, find and undo, and the keys act on the focused one.

use eframe::egui::{self, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use crate::app::OxiApp;
use crate::app::add_to_chat::tests::shortcut::whole_window;
use crate::app::add_to_chat::tests::{Folder, app, click_at};
use crate::app::layout::{Command, TabId, TabKey};
use crate::app::tab_strip::StripTab;

type Window = Harness<'static, OxiApp>;

/// ⌘ on macOS, Ctrl elsewhere.
const CMD: Modifiers = if cfg!(target_os = "macos") {
    Modifiers {
        mac_cmd: true,
        command: true,
        ..Modifiers::NONE
    }
} else {
    Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    }
};

const A: &str = "fn a() {}\nfn b() {}\n";
const B: &str = "let one = 1;\nlet two = 2;\nlet one = 3;\n";

/// The folder with `a.rs` holding [`A`] and `b.rs` holding [`B`].
fn folder() -> Folder {
    let folder = Folder::new();
    assert_eq!(std::fs::read_to_string(folder.0.join("a.rs")).unwrap(), A);
    std::fs::write(folder.0.join("b.rs"), B).unwrap();
    folder
}

/// `a.rs` in the left group and `b.rs` in the right one, which is focused.
fn side_by_side(folder: &Folder) -> Window {
    let mut app = app(folder);
    app.open_editor_file(folder.0.join("a.rs"));
    app.preview_editor_file_beside(folder.0.join("b.rs"));
    let window = whole_window(app);
    assert_eq!(window.state().shown_groups().len(), 2);
    window
}

/// The texts on screen that can be edited, left to right.
fn texts(window: &Window) -> Vec<String> {
    let mut texts: Vec<_> = window
        .query_all_by_role(egui::accesskit::Role::MultilineTextInput)
        .map(|node| {
            let text = node.accesskit_node().value().unwrap_or_default();
            (node.rect().left(), text)
        })
        .collect();
    texts.sort_by(|a, b| a.0.total_cmp(&b.0));
    texts.into_iter().map(|(_, text)| text).collect()
}

fn text_of(window: &Window, name: &str) -> String {
    let documents = &window.state().conv.editor.documents;
    let document = documents.iter().find(|d| d.path.ends_with(name));
    document.expect("the file is open").content.clone()
}

/// A click on character `at` of the text on side `side` (0 is the left one).
fn click_text(window: &mut Window, side: usize, at: usize) {
    let mut rects: Vec<_> = window
        .query_all_by_role(egui::accesskit::Role::MultilineTextInput)
        .map(|node| node.rect())
        .collect();
    rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
    let glyph = window
        .ctx
        .fonts_mut(|fonts| fonts.glyph_width(&crate::theme::editor_font(), 'n'));
    let first = rects[side].left_top() + egui::vec2(1.0, 8.0);
    click_at(
        window,
        first + egui::vec2(glyph * at as f32, 0.0),
        egui::PointerButton::Primary,
    );
}

fn type_text(window: &mut Window, text: &str) {
    window.event(egui::Event::Text(text.to_owned()));
    window.run_steps(3);
}

fn press(window: &mut Window, modifiers: Modifiers, key: Key) {
    window.key_press_modifiers(modifiers, key);
    window.run_steps(3);
}

fn button(window: &mut Window, label: &str) {
    window.get_by_label(label).click();
    window.run_steps(4);
}

fn on_disk(folder: &Folder, name: &str) -> String {
    std::fs::read_to_string(folder.0.join(name)).unwrap()
}

/// `x` typed at the start of both files, `b.rs` on the right focused.
fn both_edited(folder: &Folder) -> Window {
    let mut window = side_by_side(folder);
    for side in [0, 1] {
        click_text(&mut window, side, 0);
        type_text(&mut window, "x");
    }
    assert_eq!(texts(&window), [format!("x{A}"), format!("x{B}")]);
    window
}

fn tab_of(window: &Window, name: &str) -> TabId {
    let tabs = window.state().strip_tabs(0).unwrap();
    let tab = tabs.into_iter().find(|tab| match tab {
        StripTab::File { path, .. } => path.ends_with(name),
        _ => false,
    });
    tab.expect("the file has a tab").tab()
}

/// What the open Find panels search for and the match each is on, left to right.
fn finds(window: &Window) -> Vec<(String, usize)> {
    let app = window.state();
    let sides = app.editor_panes();
    let sides = sides.iter().map(|pane| app.conv.editor.side_of(pane));
    sides
        .filter(|side| side.find_open)
        .map(|side| (side.find_query.clone(), side.find_active_match))
        .collect()
}

/// The file name the focused group shows.
fn focused_file(window: &Window) -> Option<String> {
    match window.state().front_tab()?.1 {
        TabKey::File(path) => Some(path.file_name()?.to_string_lossy().into_owned()),
        _ => None,
    }
}

#[test]
fn a_file_in_each_group_shows_both_and_a_click_types_into_that_one() {
    let folder = folder();
    let mut window = side_by_side(&folder);
    assert_eq!(texts(&window), [A, B]);
    assert!(
        window
            .query_by_label_contains("Click to show it here")
            .is_none()
    );

    click_text(&mut window, 0, 0);
    assert_eq!(focused_file(&window).as_deref(), Some("a.rs"));
    type_text(&mut window, "x");
    assert_eq!(text_of(&window, "a.rs"), format!("x{A}"));
    assert_eq!(text_of(&window, "b.rs"), B, "the other side is left alone");

    click_text(&mut window, 1, 4);
    assert_eq!(focused_file(&window).as_deref(), Some("b.rs"));
    type_text(&mut window, "y");
    assert_eq!(text_of(&window, "a.rs"), format!("x{A}"));
    assert_eq!(
        text_of(&window, "b.rs"),
        B.replacen("let one", "let yone", 1)
    );
    assert_eq!(
        texts(&window),
        [text_of(&window, "a.rs"), text_of(&window, "b.rs")]
    );
}

#[test]
fn closing_an_unsaved_file_asks_about_the_focused_side_and_leaves_the_other_alone() {
    let folder = folder();
    let mut window = both_edited(&folder);

    // The left one: Cancel keeps both, Save & close writes only it.
    click_text(&mut window, 0, 0);
    press(&mut window, CMD, Key::W);
    assert!(window.query_by_label_contains("a.rs has unsaved").is_some());
    button(&mut window, "Cancel");
    assert_eq!(texts(&window), [format!("x{A}"), format!("x{B}")]);
    press(&mut window, CMD, Key::W);
    button(&mut window, "Save & close");
    assert_eq!(on_disk(&folder, "a.rs"), format!("x{A}"));
    assert_eq!(on_disk(&folder, "b.rs"), B, "only the closed file is saved");
    // Its group shows the chat's empty prompt now; the other keeps its edits.
    assert_eq!(texts(&window), [String::new(), format!("x{B}")]);
}

#[test]
fn not_saving_one_side_drops_only_its_edits() {
    let folder = folder();
    let mut window = both_edited(&folder);

    press(&mut window, CMD, Key::W);
    assert!(window.query_by_label_contains("b.rs has unsaved").is_some());
    button(&mut window, "Don't save");
    assert_eq!(on_disk(&folder, "b.rs"), B);
    assert_eq!(texts(&window), [format!("x{A}")]);
    assert_eq!(text_of(&window, "a.rs"), format!("x{A}"));

    press(&mut window, CMD, Key::S);
    assert_eq!(on_disk(&folder, "a.rs"), format!("x{A}"));
}

#[test]
fn saving_writes_the_focused_side_only() {
    let folder = folder();
    let mut window = both_edited(&folder);

    click_text(&mut window, 0, 0);
    press(&mut window, CMD, Key::S);
    assert_eq!(on_disk(&folder, "a.rs"), format!("x{A}"));
    assert_eq!(on_disk(&folder, "b.rs"), B);

    click_text(&mut window, 1, 0);
    press(&mut window, CMD, Key::S);
    assert_eq!(on_disk(&folder, "b.rs"), format!("x{B}"));
}

#[test]
fn each_side_undoes_its_own_edits() {
    let folder = folder();
    let mut window = both_edited(&folder);

    // The first undo takes back the click, the second the typing; there is no third.
    click_text(&mut window, 0, 0);
    for _ in 0..3 {
        press(&mut window, CMD, Key::Z);
    }
    assert_eq!(texts(&window), [A.to_owned(), format!("x{B}")]);
    click_text(&mut window, 1, 0);
    for _ in 0..3 {
        press(&mut window, CMD, Key::Z);
    }
    assert_eq!(texts(&window), [A, B]);
    press(&mut window, CMD.plus(Modifiers::SHIFT), Key::Z);
    assert_eq!(texts(&window), [A.to_owned(), format!("x{B}")]);
}

#[test]
fn a_side_keeps_its_caret_and_undo_while_another_file_closes_and_when_it_moves() {
    let folder = folder();
    std::fs::write(folder.0.join("c.rs"), "c").unwrap();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("c.rs"));
    app.open_editor_file(folder.0.join("a.rs"));
    app.open_editor_file(folder.0.join("b.rs"));
    let (b, _) = app.front_tab().unwrap();
    app.apply_layout(0, Command::Split(b));
    let mut window = whole_window(app);
    assert_eq!(texts(&window), [A, B]);
    click_text(&mut window, 1, 4);
    type_text(&mut window, "x");
    click_text(&mut window, 0, 3);
    type_text(&mut window, "y");

    // `c.rs`, opened before both, closes: nothing shifts.
    let c = tab_of(&window, "c.rs");
    window.state_mut().request_close_tab(c);
    window.run_steps(3);
    press(&mut window, CMD, Key::Backslash);
    type_text(&mut window, "z");
    assert_eq!(
        text_of(&window, "b.rs"),
        B.replacen("let one", "let xzone", 1),
        "the caret stayed after the x"
    );

    // Moved to the other group, it keeps both.
    window.state_mut().merge_groups();
    window.state_mut().show_tab(b);
    window.run_steps(3);
    assert_eq!(texts(&window).len(), 1);
    press(&mut window, CMD, Key::Z);
    press(&mut window, CMD, Key::Z);
    assert_eq!(text_of(&window, "b.rs"), B);
    assert_eq!(text_of(&window, "a.rs"), A.replacen("fn a", "fn ya", 1));
}

#[test]
fn each_side_finds_in_its_own_file() {
    let folder = folder();
    let mut window = side_by_side(&folder);

    press(&mut window, CMD, Key::F);
    type_text(&mut window, "one");
    press(&mut window, Modifiers::NONE, Key::F3);
    assert_eq!(finds(&window), [("one".into(), 1)]);
    click_text(&mut window, 0, 0);
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "fn");
    assert_eq!(finds(&window), [("fn".into(), 0), ("one".into(), 1)]);
    press(&mut window, Modifiers::NONE, Key::Escape);
    let left = [("one".to_owned(), 1)];
    assert_eq!(finds(&window), left, "Escape closes the focused side's");
    assert_eq!(text_of(&window, "a.rs"), A);
    assert_eq!(text_of(&window, "b.rs"), B);
}

#[test]
fn a_file_dropped_on_a_side_opens_there() {
    let folder = folder();
    std::fs::write(folder.0.join("c.rs"), "c").unwrap();
    let mut window = side_by_side(&folder);
    let left = window
        .get_all_by_role(egui::accesskit::Role::MultilineTextInput)
        .map(|node| node.rect())
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .unwrap();
    window.event(egui::Event::PointerMoved(left.center()));
    window.run_steps(2);
    window.input_mut().dropped_files = vec![egui::DroppedFile {
        path: Some(folder.0.join("c.rs")),
        ..Default::default()
    }];
    window.run_steps(1);
    window.input_mut().dropped_files.clear();
    window.run_steps(3);
    assert_eq!(texts(&window), ["c", B]);
}
