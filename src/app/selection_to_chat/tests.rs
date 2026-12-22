//! Add to Chat, driven through the window the way the user drives it: the key, the menus and the
//! buttons, then the draft of the chat that got the content.

use std::path::{Path, PathBuf};

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use super::*;
use crate::app::layout::Command;
use crate::app::state::Workspace;

/// A worktree folder on disk with `a.rs`, its path canonical as documents keep it.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "oxi-add-to-chat-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        std::fs::write(root.join("a.rs"), "fn a() {}\nfn b() {}\n").unwrap();
        Self(root)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn chat(root: &Path, title: &str) -> crate::model::Session {
    let mut session = OxiApp::blank_session(title);
    session.session_file = Some(
        root.join(format!("{title}.jsonl"))
            .to_string_lossy()
            .into_owned(),
    );
    session.modified = std::time::SystemTime::now();
    session
}

/// The folder as the only worktree, with chats "One" and "Two" as tabs, One current.
fn app(folder: &Folder) -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    app.conv.workspaces = vec![Workspace {
        root_path: folder.0.to_string_lossy().into_owned(),
        sessions: vec![chat(&folder.0, "One"), chat(&folder.0, "Two")],
        active: 0,
        sidebar_folded: false,
        pinned: Vec::new(),
        archived: Vec::new(),
        folded_groups: Vec::new(),
        added_at: None,
        worktree: None,
    }];
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.conv.sidebar.open = false;
    app.conv.right_sidebar.open = false;
    app.conv.composer.input.clear();
    app.flow.sessions.clear();
    app.layout_chats_changed(0);
    app.select_session_in_workspace(0, 0);
    app
}

/// Closes every chat tab, as the ✕ on each does.
fn close_chats(app: &mut OxiApp) {
    while let Some(tab) = app.chat_tabs(0).unwrap().first().map(|chat| chat.tab) {
        app.close_tabs(0, Command::close(tab));
    }
    assert_eq!(app.current_chat_key(), None, "the landing view shows");
}

/// The window: global keys, the terminal panel, the centre and toasts.
fn window(app: OxiApp) -> Harness<'static, OxiApp> {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(
            |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => {
                    app.handle_global_shortcuts(ui.ctx());
                    app.follow_layout();
                    app.follow_file_tabs(true);
                    if app.conv.terminal_panel.open {
                        app.render_terminal_panel(ui);
                    }
                    app.render_main_area(ui);
                    crate::ui::chrome::render_toast(ui.ctx());
                }
            },
            app,
        );
    harness.run_steps(6);
    harness
}

fn click_at(harness: &mut Harness<'_, OxiApp>, pos: egui::Pos2, button: egui::PointerButton) {
    harness.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.run_steps(3);
}

/// Opens `a.rs`, selects all of it and presses the Add to Chat key.
fn add_editor_selection(harness: &mut Harness<'_, OxiApp>, folder: &Folder) {
    harness.state_mut().open_editor_file(folder.0.join("a.rs"));
    harness.run_steps(4);
    click_at(
        harness,
        egui::pos2(300.0, 200.0),
        egui::PointerButton::Primary,
    );
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.run_steps(2);
    harness.key_press_modifiers(
        egui::Modifiers::COMMAND.plus(egui::Modifiers::ALT),
        egui::Key::L,
    );
    harness.run_steps(4);
}

/// The names of the text attachments in the front chat's composer.
fn attached(app: &OxiApp) -> Vec<&str> {
    app.conv
        .composer
        .pending_texts
        .iter()
        .map(|attachment| match attachment {
            UserAttachment::Text { name, .. } => name.as_str(),
            UserAttachment::Image { .. } => panic!("images are kept apart"),
        })
        .collect()
}

fn composer_focused(harness: &Harness<'_, OxiApp>) -> bool {
    harness
        .ctx
        .memory(|memory| memory.has_focus(egui::Id::new("composer_input")))
}

#[test]
fn with_no_chat_open_an_editor_selection_goes_to_a_new_chat_in_front() {
    let folder = Folder::new();
    let mut app = app(&folder);
    close_chats(&mut app);
    let mut window = window(app);

    add_editor_selection(&mut window, &folder);

    assert_eq!(attached(window.state()), ["a.rs:1-2"]);
    let chat = window.state().current_chat_key().expect("a chat is open");
    let session = window.state().session_by_key(chat);
    assert_eq!(session.session_file, None, "a new chat");
    assert!(composer_focused(&window));
}

#[test]
fn the_current_chat_comes_forward_with_its_draft_and_the_content_after_it() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.conv.composer.input = "Look at this".to_owned();
    app.conv.composer.pending_texts.push(UserAttachment::Text {
        name: "notes".to_owned(),
        text: "earlier".to_owned(),
    });
    let mut window = window(app);

    add_editor_selection(&mut window, &folder);

    let app = window.state();
    assert!(!app.editor_in_front());
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 0)));
    assert_eq!(app.conv.composer.input, "Look at this");
    assert_eq!(attached(app), ["notes", "a.rs:1-2"]);
    assert!(composer_focused(&window));
}

#[test]
fn a_subagents_transcript_makes_way_for_the_composer() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let mut subagent = crate::model::delegated::DelegatedChat::default();
    subagent.root = "root".to_owned();
    subagent.id = "child".to_owned();
    app.conv.workspaces[0].sessions[0]
        .delegated
        .chats
        .push(subagent);
    let mut window = window(app);
    let chat = window.state().session_key(0, 0);
    let ctx = window.ctx.clone();
    window.state().select_subagent(&ctx, chat, "root", "child");
    window.run_steps(2);

    add_editor_selection(&mut window, &folder);

    assert_eq!(attached(window.state()), ["a.rs:1-2"]);
    assert!(composer_focused(&window));
}

#[cfg(unix)]
#[test]
fn with_nothing_to_add_a_notice_shows_and_no_chat_changes() {
    let folder = Folder::new();
    let mut app = app(&folder);
    close_chats(&mut app);
    show_terminal(&mut app, "exec sleep 60");
    let mut window = window(app);

    window.get_by_label("Add to Chat").click();
    window.run_steps(2);

    assert!(
        window
            .query_by_label_contains("The terminal has no output to add.")
            .is_some()
    );
    assert_eq!(window.state().current_chat_key(), None);
    assert!(window.state().conv.composer.pending_texts.is_empty());
}

#[test]
fn with_no_project_open_nothing_is_attached_out_of_sight() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.conv.no_workspace = true;
    let window = added(app, build_output());

    assert!(
        window
            .query_by_label_contains("Open a folder to chat about this.")
            .is_some()
    );
    assert!(window.state().conv.composer.pending_texts.is_empty());
}

#[test]
fn with_send_to_both_on_only_one_chat_gets_the_content() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_chat_beside(app.session_key(0, 1));
    app.toggle_send_to_both();
    assert!(app.sending_to_both());
    let window = added(app, build_output());

    let app = window.state();
    assert!(app.sending_to_both());
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 0)));
    assert_eq!(attached(app), ["terminal: build"]);
    let other = app.session_by_key(app.session_key(0, 1));
    assert!(other.pending_texts.is_empty());
    assert!(other.input_text.is_empty());
}

/// A screenshot of `side` × `side` pixels with the text that says what it shows.
fn screenshot(side: u32) -> ChatContent {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(side, side, image::Rgba([10, 20, 30, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    ChatContent::Image {
        name: "The screenshot".to_owned(),
        bytes: png.into_inner(),
        about: Some(ChatText {
            name: "Example page".to_owned(),
            text: "https://example.com".to_owned(),
        }),
    }
}

fn build_output() -> ChatContent {
    ChatContent::Text(ChatText::fenced("terminal: build".to_owned(), "", "text"))
}

/// Adds `content` to the current chat and returns the window after.
fn added(app: OxiApp, content: ChatContent) -> Harness<'static, OxiApp> {
    let mut window = window(app);
    let ctx = window.ctx.clone();
    window.state_mut().add_to_chat(&ctx, Ok(content));
    window.run_steps(2);
    window
}

#[test]
fn an_image_goes_with_the_text_that_describes_it() {
    let folder = Folder::new();
    let window = added(app(&folder), screenshot(4));

    let composer = &window.state().conv.composer;
    assert_eq!(composer.pending_images.len(), 1);
    assert_eq!(composer.pending_images[0].0, "image/png");
    assert_eq!(attached(window.state()), ["Example page"]);
    assert!(composer_focused(&window));
}

#[test]
fn a_refused_image_leaves_nothing_behind_and_the_chat_says_why() {
    let folder = Folder::new();
    let mut full = app(&folder);
    let ChatContent::Image { bytes, .. } = screenshot(4) else {
        unreachable!("a screenshot is an image");
    };
    full.conv.composer.pending_images = vec![("image/png".to_owned(), bytes); 8];
    let mut window = added(full, screenshot(4));

    assert_eq!(window.state().conv.composer.pending_images.len(), 8);
    assert!(attached(window.state()).is_empty());
    window.get_by_label("At most 8 images per message.");
    assert!(composer_focused(&window));

    // What can be attached after that takes the notice away.
    let ctx = window.ctx.clone();
    window.state_mut().add_to_chat(&ctx, Ok(build_output()));
    window.run_steps(2);
    assert_eq!(attached(window.state()), ["terminal: build"]);
    assert!(
        window
            .query_by_label("At most 8 images per message.")
            .is_none()
    );

    let mut large = screenshot(4);
    if let ChatContent::Image { bytes, .. } = &mut large {
        bytes.resize(6 * 1024 * 1024 + 1, 0);
    }
    let window = added(app(&folder), large);

    assert!(window.state().conv.composer.pending_images.is_empty());
    assert!(attached(window.state()).is_empty());
    window.get_by_label("The screenshot is too large (images up to 6 MB).");
}

#[test]
fn a_file_or_folder_is_mentioned_once_after_the_draft() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.conv.composer.input = "Look at".to_owned();

    let mut window = added(app, ChatContent::Path("src/app".to_owned()));
    assert_eq!(window.state().conv.composer.input, "Look at @src/app ");

    let ctx = window.ctx.clone();
    let again = ChatContent::Path("src/app".to_owned());
    window.state_mut().add_to_chat(&ctx, Ok(again));
    window.run_steps(2);
    assert_eq!(window.state().conv.composer.input, "Look at @src/app ");
    assert!(composer_focused(&window));
}

/// Shows the terminal panel with one terminal, "build", running the shell command `run`.
#[cfg(unix)]
fn show_terminal(app: &mut OxiApp, run: &str) {
    let mut program = portable_pty::CommandBuilder::new("sh");
    program.args(["-c", run]);
    let (mut terminal, _) =
        crate::terminal::TerminalSession::spawn_command(&egui::Context::default(), program, 1024)
            .expect("sh starts");
    terminal.custom_title = Some("build".to_owned());
    app.terminals.push(terminal);
    app.conv.terminal_panel.open = true;
}

/// [`show_terminal`], once it has printed "first line" and "second line".
#[cfg(unix)]
fn show_printed_terminal(app: &mut OxiApp) {
    // A program that ends at once can take its last output with it.
    show_terminal(app, "printf 'first line\\nsecond line\\n'; exec sleep 60");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.terminals[0]
        .recent_output_snippet(40)
        .is_none_or(|text| !text.contains("second"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the lines never showed"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Drags over the start of the panel's first line, which is right under `header_bottom`.
#[cfg(unix)]
fn select_first_line_part(harness: &mut Harness<'_, OxiApp>, header_bottom: f32) {
    let at = |x: f32| egui::pos2(x, header_bottom + 14.0);
    harness.hover_at(at(20.0));
    harness.run_steps(1);
    harness.drag_at(at(20.0));
    harness.run_steps(1);
    harness.hover_at(at(70.0));
    harness.run_steps(1);
    harness.drop_at(at(70.0));
    harness.run_steps(2);
}

/// A right click at `pos`, then a click on the menu's `label`.
#[cfg(unix)]
fn pick_from_menu(harness: &mut Harness<'_, OxiApp>, pos: egui::Pos2, label: &str) {
    click_at(harness, pos, egui::PointerButton::Secondary);
    // The header's button may be called the same; the menu is drawn over everything.
    let item = harness.query_all_by_label(label).last().expect(label);
    item.click();
    harness.run_steps(4);
}

#[cfg(unix)]
#[test]
fn the_panels_button_and_menus_add_its_output_or_selection_to_a_chat() {
    let folder = Folder::new();
    let mut app = app(&folder);
    close_chats(&mut app);
    show_printed_terminal(&mut app);
    let mut window = window(app);
    let texts = |window: &Harness<'_, OxiApp>| -> Vec<(String, String)> {
        let pending = &window.state().conv.composer.pending_texts;
        let text = |attachment: &UserAttachment| match attachment {
            UserAttachment::Text { name, text } => (name.clone(), text.clone()),
            UserAttachment::Image { .. } => panic!("no image was added"),
        };
        pending.iter().map(text).collect()
    };
    let output = (
        "terminal: build".to_owned(),
        "```\nfirst line\nsecond line\n```".to_owned(),
    );

    // The header's button, with no chat open.
    window.get_by_label("Add to Chat").click();
    window.run_steps(4);
    assert_eq!(texts(&window), std::slice::from_ref(&output));
    assert!(window.state().current_chat_key().is_some(), "a new chat");
    assert!(composer_focused(&window));

    // The tab's menu, then the pane's.
    let header = window.get_by_label("Add to Chat").rect();
    let tab = window.get_by_label("build").rect().center();
    pick_from_menu(&mut window, tab, "Add to Chat");
    assert_eq!(texts(&window).len(), 2);
    let pane = egui::pos2(200.0, header.bottom() + 60.0);
    pick_from_menu(&mut window, pane, "Add to Chat");
    assert_eq!(texts(&window), [output.clone(), output.clone(), output]);
    assert!(composer_focused(&window));

    // Part of the first line, selected.
    select_first_line_part(&mut window, header.bottom());
    window.get_by_label("Add Selection to Chat").click();
    window.run_steps(4);
    let (_, selected) = texts(&window).pop().unwrap();
    assert!(selected.contains("first"), "{selected}");
    assert!(!selected.contains("second"), "{selected}");
    pick_from_menu(&mut window, pane, "Add Selection to Chat");
    assert_eq!(texts(&window).len(), 5);
    assert_eq!(texts(&window)[4].1, selected);
}

#[test]
fn attachment_names_the_selected_lines() {
    let content = "fn a() {}\nfn b() {\n    1\n}\nfn c() {}\n";
    let start = content.find("fn b").unwrap();
    let end = content.find("fn c").unwrap();
    let ChatText { name, text } = selection_text(content, start, end, "src/x.rs");
    assert_eq!(name, "src/x.rs:2-4");
    assert_eq!(text, "```rs\nfn b() {\n    1\n}\n```");
}

#[test]
fn single_line_and_multibyte_selection() {
    let content = "ăâ\nîș ț\n";
    let start = content.chars().position(|c| c == 'î').unwrap();
    let ChatText { name, text } = selection_text(content, start, start + 2, "notes.md");
    assert_eq!(name, "notes.md:2");
    assert_eq!(text, "```md\nîș\n```");
}
