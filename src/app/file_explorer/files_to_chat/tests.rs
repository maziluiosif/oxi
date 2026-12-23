//! Add to Chat on files, driven through the window the way the user drives it: Explorer's, a file
//! tab's and the editor's menu, then the picker, then the draft of the chat.

use std::path::Path;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use crate::app::OxiApp;
use crate::app::layout::DiffSource;
use crate::app::right_sidebar::ExplorerView;
use crate::app::selection_to_chat::ChatContent;
use crate::app::selection_to_chat::tests::{
    Folder, add_editor_selection, app, attached, click_at, composer_focused, confirm_chat,
    pick_from_menu, picker_rows, window,
};
use crate::model::UserAttachment;

/// The window with Explorer's files shown.
fn explorer(mut app: OxiApp) -> Harness<'static, OxiApp> {
    app.show_explorer(ExplorerView::Files);
    let mut window = window(app);
    // The folder's listing comes from a worker.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while window.query_by_label("a.rs").is_none() {
        assert!(std::time::Instant::now() < deadline, "no files listed");
        std::thread::sleep(std::time::Duration::from_millis(5));
        window.run_steps(1);
    }
    window
}

/// A right click on what is called `label`, then a click on its menu's "Add to Chat".
fn add_from_menu(window: &mut Harness<'_, OxiApp>, label: &str) {
    let at = row(window, label);
    pick_from_menu(window, at, "Add to Chat");
}

/// The text attachments of the chat in front, by name.
fn texts(window: &Harness<'_, OxiApp>) -> Vec<(String, String)> {
    let texts = window.state().conv.composer.pending_texts.iter();
    let texts = texts.map(|attachment| match attachment {
        UserAttachment::Text { name, text } => (name.clone(), text.clone()),
        UserAttachment::Image { .. } => panic!("images are kept apart"),
    });
    texts.collect()
}

/// Types `text` over the shown document's.
fn write(app: &mut OxiApp, text: &str) {
    let document = app.conv.editor.active_document_mut().unwrap();
    document.replace_content(text.to_owned());
    document.dirty = !document.is_scratchpad;
}

fn row(window: &Harness<'_, OxiApp>, name: &str) -> egui::Pos2 {
    window.get_by_label(name).rect().center()
}

#[test]
fn explorers_files_and_folders_are_mentioned_once() {
    let folder = Folder::new();
    std::fs::create_dir(folder.0.join("src")).unwrap();
    std::fs::write(folder.0.join("src/b.rs"), "fn b() {}\n").unwrap();
    let mut window = explorer(app(&folder));
    // Folders come first; theirs is the row above.
    let height = window.get_by_label("a.rs").rect().height();
    let file = row(&window, "a.rs");
    let directory = file - egui::vec2(0.0, height);

    for _ in 0..2 {
        pick_from_menu(&mut window, file, "Add to Chat");
        confirm_chat(&mut window);
        assert_eq!(window.state().conv.composer.input, "@a.rs ");
    }
    assert!(composer_focused(&window));
    pick_from_menu(&mut window, directory, "Add to Chat");
    confirm_chat(&mut window);

    assert_eq!(window.state().conv.composer.input, "@a.rs @src ");
    assert!(attached(window.state()).is_empty());
}

#[test]
fn a_file_tab_is_mentioned_and_added_as_text_while_unsaved() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    let mut window = window(app);
    add_from_menu(&mut window, "a.rs");
    confirm_chat(&mut window);
    assert_eq!(window.state().conv.composer.input, "@a.rs ");
    assert!(attached(window.state()).is_empty());

    let app = window.state_mut();
    app.open_editor_file(folder.0.join("a.rs"));
    write(app, "fn edited() {}\n");
    window.run_steps(2);
    add_from_menu(&mut window, "a.rs, unsaved");
    write(window.state_mut(), "later");
    confirm_chat(&mut window);

    let edited = ("a.rs".to_owned(), "```rs\nfn edited() {}\n```".to_owned());
    assert_eq!(texts(&window), [edited]);
    assert_eq!(window.state().conv.composer.input, "@a.rs ");
}

#[test]
fn explorer_adds_a_file_with_unsaved_changes_as_text() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    write(&mut app, "fn edited() {}\n");
    let mut window = explorer(app);

    add_from_menu(&mut window, "a.rs");
    confirm_chat(&mut window);

    let edited = ("a.rs".to_owned(), "```rs\nfn edited() {}\n```".to_owned());
    assert_eq!(texts(&window), [edited]);
    assert_eq!(window.state().conv.composer.input, "");
}

#[test]
fn an_untitled_buffer_and_the_scratchpad_are_added_as_text() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.new_untitled_file();
    let mut window = window(app);
    add_from_menu(&mut window, "Untitled-1");
    let nothing = "Untitled-1 is empty, so there is nothing to add.";
    assert!(window.query_by_label_contains(nothing).is_some());
    assert!(picker_rows(&window).is_empty());

    write(window.state_mut(), "a plan");
    window.run_steps(2);
    add_from_menu(&mut window, "Untitled-1, unsaved");
    confirm_chat(&mut window);
    window.state_mut().open_scratchpad();
    write(window.state_mut(), "a note");
    window.run_steps(2);
    add_from_menu(&mut window, "Scratchpad");
    confirm_chat(&mut window);

    let text = |name: &str, text: &str| (name.to_owned(), text.to_owned());
    assert_eq!(
        texts(&window),
        [
            text("Untitled-1", "```\na plan\n```"),
            text("Scratchpad", "```md\na note\n```"),
        ]
    );
}

#[test]
fn diff_and_commit_tabs_cannot_be_added() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_diff_tab("a.rs", DiffSource::WorkTree, None, false);
    app.open_commit_tab("a1b2c3d4e5f60718", false);
    let mut window = window(app);
    for (tab, item) in [
        ("a.rs (Working Tree)", "Copy Path"),
        ("Commit a1b2c3d", "Copy Commit Hash"),
    ] {
        window.get_by_label(tab).click_secondary();
        window.run_steps(3);
        assert!(window.query_by_label(item).is_some(), "{tab}'s menu");
        assert!(window.query_by_label("Add to Chat").is_none(), "{tab}");
        window.key_press(egui::Key::Escape);
        window.run_steps(3);
    }
}

/// Explorer's "Add to Chat" on the worktree's file `name`, holding `bytes`.
fn add_file(folder: &Folder, name: &str, bytes: &[u8]) -> Harness<'static, OxiApp> {
    std::fs::write(folder.0.join(name), bytes).unwrap();
    let mut window = explorer(app(folder));
    add_from_menu(&mut window, name);
    window
}

#[track_caller]
fn assert_refused(window: &Harness<'_, OxiApp>, why: &str) {
    assert!(picker_rows(window).is_empty(), "{why}");
    assert!(window.query_by_label_contains(why).is_some(), "{why}");
}

#[test]
fn a_file_a_mention_cannot_give_follows_the_rules_for_dropped_files() {
    let folder = Folder::new();
    let mut window = add_file(&folder, "my notes.md", b"# Plan\n");
    confirm_chat(&mut window);
    let text = |name: &str, text: &str| (name.to_owned(), text.to_owned());
    assert_eq!(texts(&window), [text("my notes.md", "```md\n# Plan\n```")]);
    assert_eq!(window.state().conv.composer.input, "");

    let mut window = add_file(&folder, "report.rtf", br"{\rtf1\ansi Quarterly numbers}");
    confirm_chat(&mut window);
    assert_eq!(texts(&window), [text("report.rtf", "Quarterly numbers")]);

    let mut png = std::io::Cursor::new(Vec::new());
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let mut window = add_file(&folder, "shot.png", png.get_ref());
    confirm_chat(&mut window);
    let composer = &window.state().conv.composer;
    let image = ("image/png".to_owned(), png.into_inner());
    assert_eq!(composer.pending_images, [image]);
    assert_eq!(composer.input, "");
}

#[test]
fn a_file_or_folder_that_cannot_be_added_says_why() {
    let folder = Folder::new();
    let window = add_file(&folder, "data.bin", &[0, 1, 2, 3, 255]);
    assert_refused(
        &window,
        "data.bin isn't text, an image or a document, so it can't be attached.",
    );
    let window = add_file(&folder, "all logs.txt", &vec![b'a'; 512 * 1024 + 1]);
    assert_refused(
        &window,
        "all logs.txt is too large to attach as text (up to 512 KB).",
    );
    let window = add_file(&folder, "huge.png", &vec![0; 6 * 1024 * 1024 + 1]);
    assert_refused(&window, "huge.png is too large (images up to 6 MB).");

    std::fs::create_dir(folder.0.join("my docs")).unwrap();
    let mut window = explorer(app(&folder));
    let first = window.get_by_label("a.rs").rect();
    let directory = first.center() - egui::vec2(0.0, first.height());
    pick_from_menu(&mut window, directory, "Add to Chat");
    assert_refused(
        &window,
        "my docs has a space in its path, so it can't be mentioned; attach its files instead.",
    );
}

#[test]
fn a_file_outside_the_worktree_is_added_as_text() {
    let folder = Folder::new();
    let elsewhere = Folder::new();
    let mut app = app(&folder);
    app.open_external_preview_file(elsewhere.0.join("a.rs"), None);
    let mut window = window(app);

    add_from_menu(&mut window, "a.rs");
    confirm_chat(&mut window);

    let outside = "```rs\nfn a() {}\nfn b() {}\n```";
    assert_eq!(texts(&window), [("a.rs".to_owned(), outside.to_owned())]);
    assert_eq!(window.state().conv.composer.input, "");
}

#[test]
fn an_open_file_gone_from_disk_is_added_as_the_editor_has_it() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    let mut window = window(app);
    std::fs::remove_file(folder.0.join("a.rs")).unwrap();

    add_from_menu(&mut window, "a.rs");
    confirm_chat(&mut window);

    assert_eq!(attached(window.state()), ["a.rs"]);
}

#[test]
fn an_ssh_worktrees_files_are_mentioned_without_looking_at_this_disk() {
    // The same path exists here, with something else in it.
    let folder = Folder::new();
    std::fs::create_dir(folder.0.join("src")).unwrap();
    std::fs::write(folder.0.join("data.bin"), [0, 1, 2, 3]).unwrap();
    let mut app = app(&folder);
    let root = format!("ssh://devbox{}", folder.0.display());
    app.conv.workspaces[0].root_path = root.clone();
    let content = |app: &OxiApp, path: &str| app.file_content(&Path::new(&root).join(path));

    for path in ["data.bin", "src", "src/not-here.png", "a.rs"] {
        let Ok(ChatContent::Path(mentioned)) = content(&app, path) else {
            panic!("{path} is not mentioned");
        };
        assert_eq!(mentioned, path);
    }
    // A mention would end at the space.
    let notes = "my notes.md";
    let Err(why) = content(&app, notes) else {
        panic!("{notes} is neither mentioned nor read");
    };
    assert!(why.starts_with("my notes.md has a space in its path"));
    let open = ("# Plan".to_owned(), None, None);
    app.insert_loaded_document(Path::new(&root).join(notes), open);
    let Ok(ChatContent::Text(open)) = content(&app, notes) else {
        panic!("the editor has its text");
    };
    assert_eq!(open.name, notes);
    assert_eq!(open.text, "```md\n# Plan\n```");

    // A file of this machine means nothing to the server.
    let Ok(ChatContent::Text(local)) = app.file_content(&folder.0.join("a.rs")) else {
        panic!("its text is added");
    };
    assert_eq!(local.name, "a.rs");
}

/// A right click on the shown document's first line.
fn open_editor_menu(window: &mut Harness<'_, OxiApp>) {
    let editor = &window.state().conv.editor;
    let text = editor.text_edit_ids[&editor.active_document().unwrap().path];
    let text = window.ctx.read_response(text).unwrap().rect;
    let at = text.left_top() + egui::vec2(20.0, 10.0);
    click_at(window, at, egui::PointerButton::Secondary);
}

/// The editor's menu item for Add to Chat, whichever it is called.
fn editor_menu_item(window: &Harness<'_, OxiApp>) -> Option<String> {
    ["Add Selection to Chat", "Add to Chat"]
        .into_iter()
        .find(|label| window.query_by_label_contains(label).is_some())
        .map(str::to_owned)
}

fn press_add_to_chat(window: &mut Harness<'_, OxiApp>) {
    let keys = egui::Modifiers::COMMAND.plus(egui::Modifiers::ALT);
    window.key_press_modifiers(keys, egui::Key::L);
    window.run_steps(4);
}

#[test]
fn the_editor_adds_its_file_when_nothing_is_selected() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    let mut window = window(app);

    open_editor_menu(&mut window);
    assert_eq!(editor_menu_item(&window).as_deref(), Some("Add to Chat"));
    window.get_by_label_contains("Add to Chat").click();
    window.run_steps(4);
    confirm_chat(&mut window);
    assert_eq!(window.state().conv.composer.input, "@a.rs ");
    assert!(attached(window.state()).is_empty());

    window.state_mut().new_untitled_file();
    write(window.state_mut(), "a plan");
    window.run_steps(4);
    press_add_to_chat(&mut window);
    confirm_chat(&mut window);
    assert_eq!(attached(window.state()), ["Untitled-1"]);
}

#[test]
fn a_selection_made_in_another_document_is_not_added() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("notes.md"), "# A long enough heading\n").unwrap();
    let mut window = window(app(&folder));
    add_editor_selection(&mut window, &folder);
    window.key_press(egui::Key::Escape);
    window.run_steps(3);

    // Its preview shows instead of the editor, so it has no selection.
    let app = window.state_mut();
    app.open_editor_file(folder.0.join("notes.md"));
    let document = app.conv.editor.active_document_mut().unwrap();
    document.markdown_preview_open = true;
    window.run_steps(2);
    press_add_to_chat(&mut window);
    confirm_chat(&mut window);

    assert_eq!(window.state().conv.composer.input, "@notes.md ");
    assert!(attached(window.state()).is_empty());
}

#[test]
fn a_diff_adds_a_selection_only() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("notes.txt"), "a note\n").unwrap();
    let mut app = app(&folder);
    app.open_diff_tab("notes.txt", DiffSource::Unsaved, None, false);
    let mut window = window(app);
    open_editor_menu(&mut window);
    assert!(!egui::Popup::is_any_open(&window.ctx), "no empty menu");

    let app = window.state_mut();
    app.open_diff_tab("a.rs", DiffSource::Unsaved, None, false);
    window.run_steps(3);
    open_editor_menu(&mut window);
    assert!(window.query_by_label_contains("Go to Definition").is_some());
    assert_eq!(editor_menu_item(&window), None);
    window.key_press(egui::Key::Escape);
    window.run_steps(3);
    press_add_to_chat(&mut window);
    assert_refused(&window, "Select the lines of the diff to add first.");

    window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    window.run_steps(2);
    press_add_to_chat(&mut window);
    confirm_chat(&mut window);
    assert_eq!(attached(window.state()), ["a.rs:1-2"]);

    // Git's own text: nothing in it can be selected for a chat.
    let app = window.state_mut();
    app.open_diff_tab("a.rs", DiffSource::Staged, None, false);
    window.run_steps(3);
    press_add_to_chat(&mut window);
    assert_refused(
        &window,
        "Staged changes and commits can't be added to a chat.",
    );
}

#[test]
fn a_buffer_has_the_size_limit_of_a_dropped_text_file() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.new_untitled_file();
    write(&mut app, &"a".repeat(512 * 1024 + 1));

    let Err(why) = app.editor_content() else {
        panic!("it is too large");
    };

    assert_eq!(
        why,
        "Untitled-1 is too large to attach as text (up to 512 KB)."
    );
}

#[test]
fn a_selection_has_the_size_limit_too() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    write(&mut app, &"a".repeat(512 * 1024 + 1));
    let mut content = |end| {
        app.conv.editor.editor_selection_chars = Some((0, end));
        app.editor_content()
    };

    assert!(content(512 * 1024).is_ok());
    let Err(why) = content(512 * 1024 + 1) else {
        panic!("it is too large");
    };
    assert_eq!(why, "a.rs:1 is too large to attach as text (up to 512 KB).");
}
