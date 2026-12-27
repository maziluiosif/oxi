//! A file, diff or commit in each group, driven through the window: both are drawn, each side
//! keeps its own place, find and undo, and the keys act on the focused one.

use eframe::egui::{self, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use crate::app::OxiApp;
use crate::app::add_to_chat::tests::shortcut::whole_window;
use crate::app::add_to_chat::tests::{Folder, app, click_at, confirm_chat};
use crate::app::layout::{Command, DiffSource, GroupId, Place, Side, TabId, TabKey};
use crate::app::tab_strip::StripTab;
use crate::git::{GitOp, GitSender};

type Window = Harness<'static, OxiApp>;

/// ⌘ on macOS, Ctrl elsewhere.
pub(super) const CMD: Modifiers = if cfg!(target_os = "macos") {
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

fn write_image(folder: &Folder, name: &str) {
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
    image.save(folder.0.join(name)).unwrap();
}

fn text_of(window: &Window, name: &str) -> String {
    let documents = &window.state().conv.editor.documents;
    let document = documents.iter().find(|d| d.path.ends_with(name));
    document.expect("the file is open").content.clone()
}

/// Where those texts are.
fn text_rects(window: &Window) -> Vec<egui::Rect> {
    let mut rects: Vec<_> = window
        .query_all_by_role(egui::accesskit::Role::MultilineTextInput)
        .map(|node| node.rect())
        .collect();
    rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
    rects
}

/// A click on character `at` of the text on side `side` (0 is the left one).
fn click_text(window: &mut Window, side: usize, at: usize) {
    let rects = text_rects(window);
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

/// What the open find bars search for and the match each is on, left to right.
fn finds(window: &Window) -> Vec<(String, usize)> {
    let app = window.state();
    let panes = app.editor_panes();
    let groups = panes.iter().map(|pane| app.conv.editor.group_editor(pane));
    groups
        .filter(|group| group.find.is_open())
        .map(|group| (group.find.bar.query.clone(), group.find.current))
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
    app.apply_layout(0, Command::MoveToOther(b));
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
    let left = text_rects(&window)[0];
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

/// `a.rs` in the left group and its unsaved changes in the right one, which is focused.
fn file_beside_its_diff(folder: &Folder) -> Window {
    let mut app = app(folder);
    app.open_editor_file(folder.0.join("a.rs"));
    app.preview_diff_beside("a.rs", DiffSource::Unsaved);
    let window = whole_window(app);
    assert_eq!(window.state().conv.editor.documents.len(), 1);
    assert_eq!(texts(&window), [A, A]);
    window
}

#[test]
fn a_file_beside_its_diff_is_edited_in_either() {
    let folder = folder();
    let mut window = file_beside_its_diff(&folder);

    click_text(&mut window, 1, 3);
    type_text(&mut window, "x");
    let typed = A.replacen("fn a", "fn xa", 1);
    assert_eq!(texts(&window), [typed.as_str(), &typed]);

    // The file's side shows the edit, undoes it as its own, and keeps its own caret.
    click_text(&mut window, 0, 0);
    type_text(&mut window, "y");
    let both = format!("y{typed}");
    assert_eq!(texts(&window), [both.as_str(), &both]);
    press(&mut window, CMD, Key::S);
    assert_eq!(on_disk(&folder, "a.rs"), both);
    for _ in 0..4 {
        press(&mut window, CMD, Key::Z);
    }
    assert_eq!(text_of(&window, "a.rs"), A);

    // The diff's caret was after the x: it stays there as the text before it changes.
    press(&mut window, CMD, Key::Backslash);
    type_text(&mut window, "z");
    assert_eq!(text_of(&window, "a.rs"), A.replacen("fn a", "fn za", 1));
}

#[test]
fn the_status_bar_and_go_to_line_follow_the_focused_side() {
    let folder = folder();
    let mut window = side_by_side(&folder);
    // Showing it saves that it is open.
    crate::app_dirs::isolate_config_dir("editor-groups");
    window.state_mut().show_explorer();
    window.run_steps(6);
    let selected = |window: &Window| {
        let role = egui::accesskit::Role::MultilineTextInput;
        let texts = window.query_all_by_role(role).map(|node| node.rect());
        let centre = texts.map(|rect| rect.right()).fold(0.0, f32::max);
        let rows = window.query_all_by_role(egui::accesskit::Role::Button);
        rows.filter(|row| row.rect().left() > centre)
            .map(|row| row.accesskit_node())
            .filter(|row| row.toggled() == Some(egui::accesskit::Toggled::True))
            .filter_map(|row| row.label())
            .filter(|label| label.ends_with(".rs"))
            .collect::<Vec<_>>()
    };
    let caret = |window: &Window| {
        let label = window.get_by_label_contains(", Column ");
        let node = label.accesskit_node();
        node.label().or(node.value()).unwrap()
    };

    click_text(&mut window, 1, 4);
    assert_eq!(caret(&window), "Line 1, Column 5");
    assert_eq!(selected(&window), ["b.rs"]);
    click_text(&mut window, 0, 2);
    assert_eq!(caret(&window), "Line 1, Column 3");
    assert_eq!(selected(&window), ["a.rs"]);

    // Go to Line, on the left: the right side stays where it was.
    if cfg!(target_os = "macos") {
        press(&mut window, Modifiers::CTRL, Key::G);
    } else {
        // Ctrl+G is Find Next there.
        let status = window.get_by_label_contains(", Column ").rect().center();
        click_at(&mut window, status, egui::PointerButton::Primary);
    }
    type_text(&mut window, "2");
    press(&mut window, Modifiers::NONE, Key::Enter);
    assert_eq!(caret(&window), "Line 2, Column 1");
    press(&mut window, CMD, Key::Backslash);
    assert_eq!(caret(&window), "Line 1, Column 5");
}

#[test]
fn a_side_without_a_text_takes_the_keys_from_the_other() {
    let folder = folder();
    write_image(&folder, "pic.png");
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    app.preview_editor_file_beside(folder.0.join("pic.png"));
    let mut window = whole_window(app);
    click_text(&mut window, 0, 0);
    type_text(&mut window, "x");
    assert_eq!(text_of(&window, "a.rs"), format!("x{A}"));

    press(&mut window, CMD, Key::Backslash);
    assert_eq!(focused_file(&window).as_deref(), Some("pic.png"));
    type_text(&mut window, "y");
    press(&mut window, Modifiers::NONE, Key::Backspace);
    press(&mut window, CMD, Key::W);
    assert_eq!(text_of(&window, "a.rs"), format!("x{A}"));
    assert_eq!(texts(&window), [format!("x{A}")], "the image closed");
}

#[test]
fn a_markdown_preview_an_image_a_diff_and_a_commit_show_beside_each_other() {
    let folder = folder();
    write_image(&folder, "pic.png");
    std::fs::write(folder.0.join("notes.md"), "# The title\n").unwrap();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("notes.md"));
    app.preview_editor_file_beside(folder.0.join("pic.png"));
    let mut window = whole_window(app);

    let markdown_shown = |window: &Window| window.query_by_label("The title").is_some();
    assert_eq!(texts(&window), ["# The title\n"]);
    assert!(!markdown_shown(&window));
    let left = window.state().shown_groups()[0];
    window.state_mut().focus_group(left);
    window.get_by_label("Preview").click();
    window.run_steps(3);
    assert!(markdown_shown(&window));
    assert!(window.query_by_label("Fit").is_some(), "the image's zoom");

    // The image gives way to a diff, then to a commit; the preview stays.
    window
        .state_mut()
        .preview_diff_beside("a.rs", DiffSource::Unsaved);
    window.run_steps(3);
    assert!(markdown_shown(&window));
    assert_eq!(texts(&window), [A]);
    window.state_mut().open_commit_tab("a1b2c3d4", true);
    window.run_steps(1);
    let patch = "commit a1b2c3d4\n\n    The message\n".to_owned();
    window.state_mut().conv.git.diff = Some(("Commit a1b2c3d4".into(), patch.clone()));
    window.run_steps(3);
    assert!(markdown_shown(&window));
    assert_eq!(window.state().shown_patch(), Some(patch.as_str()));
}

#[test]
fn two_patches_on_screen_each_keep_their_own_and_git_is_not_asked_forever() {
    let folder = folder();
    let mut app = app(&folder);
    let (sender, asked) = GitSender::for_test();
    app.conv.git_ui.tx = Some(sender);
    app.open_commit_tab("aaaaaaaa", false);
    app.open_commit_tab("bbbbbbbb", false);
    let (b, _) = app.front_tab().unwrap();
    app.apply_layout(0, Command::MoveToOther(b));
    app.refollow_file_tabs();

    // Git answers the newest request only.
    let mut answered = 0;
    for _ in 0..20 {
        let newest = asked.try_iter().filter_map(|(op, generation)| match op {
            GitOp::ShowCommit(hash) => Some((hash, generation)),
            _ => None,
        });
        if let Some((hash, generation)) = newest.last() {
            answered += 1;
            app.conv.git.view_generation = generation;
            app.conv.git.diff = Some((format!("Commit {hash}"), format!("patch {hash}")));
        }
        app.follow_file_tabs(true);
    }
    assert_eq!(app.shown_patch(), Some("patch bbbbbbbb"));
    assert!(answered <= 3, "asked {answered} times");
    let shown = app.conv.git.diff.as_ref().unwrap();
    assert_eq!(shown.0, "Commit bbbbbbbb", "Git keeps the focused one");
    app.focus_next_group();
    assert_eq!(app.shown_patch(), Some("patch aaaaaaaa"));
}

/// `text` staged as `name` and gone from the disk, so its diff is Git's patch.
fn stage_deleted(folder: &Folder, name: &str, text: &str) {
    let repo = git2::Repository::init(&folder.0).unwrap();
    std::fs::write(folder.0.join(name), text).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new(name)).unwrap();
    index.write().unwrap();
    std::fs::remove_file(folder.0.join(name)).unwrap();
}

#[test]
fn a_patch_without_the_focus_follows_git_too_and_leaves_gits_view_to_the_focused_one() {
    let folder = folder();
    stage_deleted(&folder, "gone.rs", "before\n");
    stage_deleted(&folder, "here.rs", "here\n");
    let mut app = app(&folder);
    let (sender, asked) = GitSender::for_test();
    app.conv.git_ui.tx = Some(sender);
    app.open_diff_tab("gone.rs", DiffSource::WorkTree, None, false);
    let (_, gone) = app.front_tab().unwrap();
    let gone = gone.clone();
    app.follow_file_tabs(true);
    app.conv.git.diff = Some(("gone.rs".into(), "-before".into()));
    app.follow_file_tabs(true);
    app.open_diff_tab("here.rs", DiffSource::WorkTree, None, false);
    let (here, _) = app.front_tab().unwrap();
    app.apply_layout(0, Command::MoveToOther(here));
    app.follow_file_tabs(true);
    app.conv.git.diff = Some(("here.rs".into(), "-here".into()));
    app.follow_file_tabs(true);
    assert_eq!(app.patch_of_tab(&gone), Some("-before"));
    asked.try_iter().count();

    // The change is noticed by the refresh that keeps the focused patch current.
    stage_deleted(&folder, "gone.rs", "after\n");
    app.conv.git_ui.epoch += 1;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.patch_of_tab(&gone) == Some("-before") && std::time::Instant::now() < until {
        app.follow_file_tabs(true);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let patch = app.patch_of_tab(&gone).unwrap();
    assert!(patch.contains("-after"), "{patch}");
    assert_eq!(app.shown_patch(), Some("-here"));
    assert_eq!(asked.try_iter().count(), 0, "Git's view stays as it is");
}

#[test]
fn an_edit_makes_the_preview_on_its_side_permanent() {
    let folder = folder();
    let mut app = app(&folder);
    app.preview_editor_file(folder.0.join("a.rs"));
    app.preview_editor_file_beside(folder.0.join("b.rs"));
    let mut window = whole_window(app);
    let previews = |window: &Window| {
        let tabs = ["a.rs", "b.rs"].map(|name| tab_of(window, name));
        let layout = window.state().active_layout().unwrap();
        tabs.map(|tab| layout.tab(tab).unwrap().preview())
    };
    assert_eq!(previews(&window), [true, true]);

    click_text(&mut window, 0, 0);
    type_text(&mut window, "x");
    assert_eq!(previews(&window), [false, true]);
    click_text(&mut window, 1, 0);
    type_text(&mut window, "x");
    assert_eq!(previews(&window), [false, false]);
}

/// Draws the editors of all of the layout's groups in columns, however many.
fn columns(app: OxiApp) -> Window {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1500.0, 600.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    app.follow_file_tabs(true);
                    let groups = app.active_layout().unwrap().groups();
                    ui.columns(groups.len(), |columns| {
                        for (ui, group) in columns.iter_mut().zip(groups) {
                            app.render_text_editor(ui, group);
                        }
                    });
                }
            },
            app,
        );
    harness.run_steps(6);
    harness
}

/// A group on the right for each of `keys`, the last one focused, after the first group.
fn one_group_each(app: &mut OxiApp, keys: Vec<TabKey>) -> Vec<GroupId> {
    for key in keys {
        let group = app.active_layout().unwrap().active_group();
        let place = Place::Active;
        app.apply_layout(0, Command::Open { key, place });
        app.refollow_file_tabs();
        let (tab, _) = app.front_tab().unwrap();
        let side = Side::Right;
        app.apply_layout(0, Command::SplitGroup { tab, group, side });
        app.refollow_file_tabs();
    }
    app.active_layout().unwrap().groups()
}

#[test]
fn any_number_of_groups_can_each_have_an_editor() {
    let folder = folder();
    std::fs::write(folder.0.join("c.rs"), "c").unwrap();
    let mut app = app(&folder);
    let files = ["a.rs", "b.rs", "c.rs"].map(|name| TabKey::File(folder.0.join(name)));
    let groups = one_group_each(&mut app, files.to_vec());
    assert_eq!(groups.len(), 4, "the chats' and one for each file");
    let mut window = columns(app);
    assert_eq!(texts(&window), [A, B, "c"]);

    let typed = ["x", "y", "z"];
    for (group, text) in groups[1..].iter().zip(typed) {
        window.state_mut().focus_group(*group);
        window.run_steps(3);
        type_text(&mut window, text);
    }
    assert_eq!(
        texts(&window),
        [format!("{A}x"), format!("{B}y"), "cz".to_owned()]
    );
}

#[test]
fn a_file_and_two_of_its_diffs_are_one_text() {
    let folder = folder();
    let mut app = app(&folder);
    let path = folder.0.join("a.rs");
    let diff = |source| TabKey::Diff {
        path: folder.0.join("a.rs"),
        source,
    };
    let keys = vec![
        TabKey::File(path),
        diff(DiffSource::Unsaved),
        diff(DiffSource::WorkTree),
    ];
    let groups = one_group_each(&mut app, keys);
    let mut window = columns(app);
    for (group, text) in groups[1..].iter().zip(["x", "y"]) {
        window.state_mut().focus_group(*group);
        window.run_steps(3);
        type_text(&mut window, text);
    }
    let typed = format!("y{A}x");
    // The third diff has no repository to compare with, so it shows no text.
    assert_eq!(texts(&window), [typed.as_str(), &typed]);
    assert_eq!(window.state().conv.editor.documents.len(), 1);
    // Each kept its own caret: the file's is still after its x.
    window.state_mut().focus_group(groups[1]);
    window.run_steps(3);
    type_text(&mut window, "z");
    assert_eq!(text_of(&window, "a.rs"), format!("y{A}xz"));
}

#[test]
fn after_a_close_the_keys_go_to_what_the_group_shows_then() {
    let folder = folder();
    for unsaved in [false, true] {
        let mut window = side_by_side(&folder);
        click_text(&mut window, 0, 0);
        if unsaved {
            type_text(&mut window, "x");
        }
        press(&mut window, CMD, Key::W);
        if unsaved {
            button(&mut window, "Don't save");
        }
        type_text(&mut window, "hello");
        assert_eq!(window.state().current_composer().input, "hello");
        assert_eq!(text_of(&window, "b.rs"), B);
    }
}

#[test]
fn closing_all_files_saves_the_edits_of_both_sides() {
    let folder = folder();
    let mut window = both_edited(&folder);
    window.state_mut().request_close_all_editor_tabs();
    window.run_steps(2);
    button(&mut window, "Save all & close");
    assert_eq!(on_disk(&folder, "a.rs"), format!("x{A}"));
    assert_eq!(on_disk(&folder, "b.rs"), format!("x{B}"));
    assert!(window.state().conv.editor.documents.is_empty());
}

#[test]
fn the_menu_of_a_side_acts_on_that_side() {
    let folder = folder();
    let mut window = side_by_side(&folder);
    let left = text_rects(&window)[0];
    let at = left.left_top() + egui::vec2(20.0, 8.0);
    click_at(&mut window, at, egui::PointerButton::Secondary);
    assert_eq!(focused_file(&window).as_deref(), Some("a.rs"));
    window.get_by_label_contains("Add to Chat").click();
    window.run_steps(4);
    confirm_chat(&mut window);
    assert_eq!(window.state().current_composer().input, "@a.rs ");
}

/// `lines` numbered lines.
fn long_text(lines: usize) -> String {
    (1..=lines).map(|line| format!("line {line}\n")).collect()
}

#[test]
fn each_side_scrolls_on_its_own_and_a_tab_comes_back_where_it_was() {
    let folder = folder();
    for name in ["a.rs", "b.rs"] {
        std::fs::write(folder.0.join(name), long_text(300)).unwrap();
    }
    let mut window = side_by_side(&folder);
    // How far each text is scrolled: its top is above its group's by that much.
    let scrolled = |window: &Window| {
        let documents = &window.state().conv.editor.documents;
        let top = |name: &str| {
            let document = documents.iter().find(|d| d.path.ends_with(name));
            document.unwrap().tab.galley_pos.y
        };
        [top("a.rs"), top("b.rs")]
    };
    let start = scrolled(&window);
    let wheel = |window: &mut Window, side: usize, lines: f32| {
        let over = text_rects(window)[side].left_top() + egui::vec2(60.0, 200.0);
        window.event(egui::Event::PointerMoved(egui::pos2(over.x, 300.0)));
        window.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -lines),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        window.run_steps(30);
    };
    wheel(&mut window, 0, 10.0);
    let left = scrolled(&window);
    assert!(left[0] < start[0] - 50.0, "{start:?} {left:?}");
    assert_eq!(left[1], start[1], "the right side stays");
    wheel(&mut window, 1, 20.0);
    let both = scrolled(&window);
    assert_eq!(both[0], left[0]);
    assert!(both[1] < left[0], "{both:?}");

    // Another file takes the right side's place for a while.
    let c = folder.0.join("c.rs");
    std::fs::write(&c, long_text(300)).unwrap();
    window.state_mut().open_editor_file(c);
    window.run_steps(3);
    let b = tab_of(&window, "b.rs");
    window.state_mut().show_tab(b);
    window.run_steps(5);
    assert_eq!(scrolled(&window), both);
}

#[test]
fn a_closed_file_leaves_no_undo_history_behind() {
    let folder = folder();
    let mut window = both_edited(&folder);
    let documents = &window.state().conv.editor.documents;
    let closed = documents.iter().find(|d| d.path.ends_with("a.rs"));
    let closed = closed.unwrap().tab.text_edit.unwrap();
    assert!(egui::TextEdit::load_state(&window.ctx, closed).is_some());

    click_text(&mut window, 0, 0);
    press(&mut window, CMD, Key::W);
    button(&mut window, "Don't save");
    assert_eq!(texts(&window)[1], format!("x{B}"));
    assert!(egui::TextEdit::load_state(&window.ctx, closed).is_none());
}

#[test]
fn a_file_that_does_not_open_says_so_on_its_own_side() {
    let folder = folder();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    let key = TabKey::File(folder.0.join("gone.rs"));
    let place = Place::Other;
    app.apply_layout(0, Command::Open { key, place });
    app.focus_next_group();
    let window = whole_window(app);
    assert_eq!(focused_file(&window).as_deref(), Some("a.rs"));
    assert!(
        window
            .query_by_label_contains("gone.rs is no longer on disk")
            .is_some()
    );
    let error = &window.state().conv.editor.error;
    assert_eq!(*error, None, "nothing is wrong with a.rs");
}

#[test]
fn a_selection_waits_on_its_side() {
    let folder = folder();
    let mut window = side_by_side(&folder);
    click_text(&mut window, 0, 3);
    for _ in 0..3 {
        press(&mut window, Modifiers::SHIFT, Key::ArrowRight);
    }
    press(&mut window, CMD, Key::Backslash);
    press(&mut window, Modifiers::NONE, Key::ArrowLeft);
    press(&mut window, CMD, Key::Backslash);
    type_text(&mut window, "x");
    assert_eq!(text_of(&window, "a.rs"), A.replacen("a()", "x", 1));
    assert_eq!(text_of(&window, "b.rs"), B);
}
