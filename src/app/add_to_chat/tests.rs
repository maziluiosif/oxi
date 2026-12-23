//! Add to Chat, driven through the window the way the user drives it: the key, the menus and the
//! buttons, then the picker, then the draft of the chat that got the content.
//!
//! Other surfaces' tests use the `pub(crate)` helpers to answer the picker. Their window has to
//! draw it: `app.render_file_picker(ui.ctx())` after the views.

use std::path::{Path, PathBuf};

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::*;
use crate::app::layout::Command;
use crate::app::state::Workspace;
use crate::app::terminal_tabs::KeyFocus;
use crate::model::UserAttachment;

pub(crate) mod shortcut;

/// A worktree folder on disk with `a.rs`, its path canonical as documents keep it.
pub(crate) struct Folder(pub(crate) PathBuf);

impl Folder {
    pub(crate) fn new() -> Self {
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

fn worktree(folder: &Folder, chats: Vec<crate::model::Session>) -> Workspace {
    crate::app::chat_tabs::tests::workspace(&folder.0.to_string_lossy(), chats)
}

/// The folder as the only worktree, with chats "One" and "Two" as tabs, One current.
pub(crate) fn app(folder: &Folder) -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    let chats = vec![chat(&folder.0, "One"), chat(&folder.0, "Two")];
    app.conv.workspaces = vec![worktree(folder, chats)];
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
pub(crate) fn close_chats(app: &mut OxiApp) {
    while let Some(tab) = app.chat_tabs(0).unwrap().first().map(|chat| chat.tab) {
        app.close_tabs(0, Command::close(tab));
    }
    assert_eq!(app.current_chat_key(), None, "the landing view shows");
}

/// The window: global keys, the terminal panel, the centre, toasts and confirmations.
pub(crate) fn window(app: OxiApp) -> Harness<'static, OxiApp> {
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
                    app.render_file_picker(ui.ctx());
                    crate::ui::chrome::render_toast(ui.ctx());
                    app.render_confirm_prompt(ui.ctx());
                }
            },
            app,
        );
    harness.run_steps(6);
    harness
}

pub(crate) fn click_at(
    harness: &mut Harness<'_, OxiApp>,
    pos: egui::Pos2,
    button: egui::PointerButton,
) {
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
pub(crate) fn add_editor_selection(harness: &mut Harness<'_, OxiApp>, folder: &Folder) {
    harness.state_mut().open_editor_file(folder.0.join("a.rs"));
    harness.run_steps(4);
    click_at(
        harness,
        egui::pos2(300.0, 200.0),
        egui::PointerButton::Primary,
    );
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.run_steps(2);
    press_shortcut(harness, CMD_ALT);
}

pub(crate) const CMD_ALT: egui::Modifiers = egui::Modifiers::COMMAND.plus(egui::Modifiers::ALT);

/// Presses L with `modifiers`: the Add to Chat key as some platform reports it.
pub(crate) fn press_shortcut(harness: &mut Harness<'_, OxiApp>, modifiers: egui::Modifiers) {
    harness.key_press_modifiers(modifiers, egui::Key::L);
    harness.run_steps(4);
}

/// The front chat's text attachments, each its name and its text.
pub(crate) fn texts(harness: &Harness<'_, OxiApp>) -> Vec<(String, String)> {
    let pending = harness.state().conv.composer.pending_texts.iter();
    pending
        .map(|attachment| match attachment {
            UserAttachment::Text { name, text } => (name.clone(), text.clone()),
            UserAttachment::Image { .. } => panic!("images are kept apart"),
        })
        .collect()
}

/// The names of the text attachments in the front chat's composer.
pub(crate) fn attached(app: &OxiApp) -> Vec<&str> {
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

/// What the chat gets from a terminal called "build" that shows `text`.
#[cfg(unix)]
pub(crate) fn output(text: &str) -> (String, String) {
    ("terminal: build".to_owned(), format!("```\n{text}\n```"))
}

pub(crate) fn composer_focused(harness: &Harness<'_, OxiApp>) -> bool {
    harness
        .ctx
        .memory(|memory| memory.has_focus(egui::Id::new("composer_input")))
}

/// Enter in the picker: the chat it preselects gets the content.
pub(crate) fn confirm_chat(harness: &mut Harness<'_, OxiApp>) {
    assert!(selected_row(harness).is_some(), "the picker is open");
    harness.key_press(egui::Key::Enter);
    harness.run_steps(4);
    assert!(picker_rows(harness).is_empty(), "Enter closes the picker");
}

/// A click on the picker's row `label` (see [`picker_rows`]).
pub(crate) fn choose_chat(harness: &mut Harness<'_, OxiApp>, label: &str) {
    let row = rows(harness).into_iter().find(|row| row.label == label);
    let row = row.unwrap_or_else(|| panic!("{label} is not in {:?}", picker_rows(harness)));
    click_at(harness, row.at, egui::PointerButton::Primary);
    harness.run_steps(2);
}

/// Types `query` into the picker.
pub(crate) fn search_chats(harness: &mut Harness<'_, OxiApp>, query: &str) {
    harness.event(egui::Event::Text(query.to_owned()));
    harness.run_steps(3);
}

/// The picker's rows, top to bottom, each with its mark ("One, Current"). None while it is closed.
pub(crate) fn picker_rows(harness: &Harness<'_, OxiApp>) -> Vec<String> {
    rows(harness).into_iter().map(|row| row.label).collect()
}

/// The row Enter chooses.
pub(crate) fn selected_row(harness: &Harness<'_, OxiApp>) -> Option<String> {
    let mut rows = rows(harness).into_iter();
    rows.find_map(|row| row.selected.then_some(row.label))
}

struct Row {
    label: String,
    selected: bool,
    at: egui::Pos2,
}

fn rows(harness: &Harness<'_, OxiApp>) -> Vec<Row> {
    if !harness.state().conv.editor.file_picker_open {
        return Vec::new();
    }
    let picker = egui::Id::new("workspace_file_picker");
    let picker = harness.ctx.memory(|memory| memory.area_rect(picker));
    let picker = picker.expect("the picker is drawn");
    let mut rows: Vec<Row> = harness
        .query_all_by_role(egui::accesskit::Role::Button)
        .filter(|node| picker.contains(node.rect().center()))
        .filter_map(|node| {
            // Buttons under the picker are in the tree too; only its rows can be selected.
            let selected = node.accesskit_node().toggled()?;
            Some(Row {
                label: node.accesskit_node().label().unwrap_or_default(),
                selected: selected == egui::accesskit::Toggled::True,
                at: node.rect().center(),
            })
        })
        .collect();
    rows.sort_by(|a, b| a.at.y.total_cmp(&b.at.y));
    rows
}

#[test]
fn the_picker_opens_on_the_current_chat_and_enter_adds_to_it() {
    let folder = Folder::new();
    let mut window = window(app(&folder));

    add_editor_selection(&mut window, &folder);

    assert_eq!(picker_rows(&window), ["One, Current", "New Chat", "Two"]);
    assert_eq!(selected_row(&window).as_deref(), Some("One, Current"));
    assert!(attached(window.state()).is_empty(), "nothing is added yet");

    confirm_chat(&mut window);

    let app = window.state();
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 0)));
    assert_eq!(attached(app), ["a.rs:1-2"]);
    assert!(composer_focused(&window));
}

/// Adds a chat to the folder's worktree: open as a tab, or `archived`.
fn add_chat(app: &mut OxiApp, folder: &Folder, title: &str, archived: bool) -> usize {
    let session = chat(&folder.0, title);
    let workspace = &mut app.conv.workspaces[0];
    if archived {
        workspace.archived.extend(session.session_file.clone());
    }
    workspace.sessions.push(session);
    app.layout_chats_changed(0);
    app.conv.workspaces[0].sessions.len() - 1
}

/// Makes chat `si` the chat of a worker that chat 0 leads.
fn own(app: &mut OxiApp, si: usize) {
    let lead = app.conv.workspaces[0].sessions[0].session_file.clone();
    let config = crate::model::SessionConfig::from_provider(app.conv.settings.active_config());
    app.conv.workspaces[0].sessions[si].config =
        Some(crate::model::SessionConfig { lead, ..config });
}

#[test]
fn a_click_adds_to_that_chat_and_leaves_the_others_alone() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.conv.composer.input = "for One".to_owned();
    app.conv.workspaces[0].sessions[1].input_text = "for Two".to_owned();
    let mut window = window(app);
    add(&mut window, build_output());

    choose_chat(&mut window, "Two");

    let app = window.state();
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 1)));
    assert_eq!(app.conv.composer.input, "for Two");
    assert_eq!(attached(app), ["terminal: build"]);
    assert!(composer_focused(&window));
    let one = app.session_by_key(app.session_key(0, 0));
    assert_eq!(one.input_text, "for One");
    assert!(one.pending_texts.is_empty());
}

#[test]
fn new_chat_adds_to_a_chat_of_its_own() {
    let folder = Folder::new();
    let mut window = window(app(&folder));
    add(&mut window, build_output());

    choose_chat(&mut window, "New Chat");

    let app = window.state();
    let chat = app.current_chat_key().expect("a chat is open");
    assert_eq!(app.session_by_key(chat).session_file, None, "a new chat");
    assert_eq!(attached(app), ["terminal: build"]);
    assert!(composer_focused(&window));
    assert_eq!(app.chat_tabs(0).unwrap().len(), 3);
}

#[test]
fn searching_finds_archived_chats_and_choosing_one_reopens_its_tab() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let old = add_chat(&mut app, &folder, "Old", true);
    assert_eq!(app.chat_tab_of(0, old), None);
    let mut window = window(app);
    add(&mut window, build_output());
    assert_eq!(picker_rows(&window), ["One, Current", "New Chat", "Two"]);

    search_chats(&mut window, "old");
    assert_eq!(picker_rows(&window), ["Old, Archived", "New Chat"]);
    confirm_chat(&mut window);

    let app = window.state();
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, old)));
    assert!(app.chat_tab_of(0, old).is_some(), "its tab is back");
    assert!(app.conv.workspaces[0].archived.is_empty());
    assert_eq!(attached(app), ["terminal: build"]);
    assert!(composer_focused(&window));
}

#[test]
fn a_new_and_empty_current_chat_is_listed() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.new_chat();
    let mut window = window(app);
    add(&mut window, build_output());

    let rows = picker_rows(&window);
    assert_eq!(rows[..2], ["New chat, Current", "New Chat"]);
    confirm_chat(&mut window);
    let tabs = window.state().chat_tabs(0).unwrap();
    assert_eq!(tabs.len(), 3, "no other chat was made");
    assert_eq!(attached(window.state()), ["terminal: build"]);
}

#[test]
fn chats_of_workers_and_other_worktrees_are_never_listed() {
    let folder = Folder::new();
    let elsewhere = Folder::new();
    let mut app = app(&folder);
    let other = vec![chat(&elsewhere.0, "Elsewhere worker")];
    app.conv.workspaces.push(worktree(&elsewhere, other));
    app.layout_chats_changed(1);
    // One worker's chat shows as a view-only tab, one is archived.
    let viewed = add_chat(&mut app, &folder, "Viewed worker", true);
    own(&mut app, viewed);
    let archived = add_chat(&mut app, &folder, "Archived worker", true);
    own(&mut app, archived);
    app.select_session_in_workspace(0, viewed);
    app.select_session_in_workspace(0, 0);
    let tabs = app.chat_tabs(0).unwrap();
    assert!(tabs.iter().any(|tab| tab.si == viewed && tab.view_only));
    // A daemon's worker is known by its task only.
    let of_daemon = add_chat(&mut app, &folder, "Daemon worker", false);
    let file = app.conv.workspaces[0].sessions[of_daemon]
        .session_file
        .clone();
    let task = crate::app::remote::DaemonDelegationRow {
        host: crate::app::remote::LOCAL_MACHINE.to_owned(),
        parent: "lead".to_owned(),
        status: crate::delegation::Status {
            task: "t1".to_owned(),
            state: crate::delegation::TaskState::Running,
            provider: "codex".to_owned(),
            model: String::new(),
            title: "Daemon worker".to_owned(),
            chat: file,
            worktree: None,
            result: None,
            error: None,
            worker: Some(Default::default()),
        },
        delivered: false,
        discardable: false,
        in_use: true,
        preparing: false,
        cleaning_up: false,
    };
    app.remote.delegations.push(task);
    let mut window = window(app);
    add(&mut window, build_output());

    assert_eq!(picker_rows(&window), ["One, Current", "New Chat", "Two"]);
    search_chats(&mut window, "worker");
    assert_eq!(picker_rows(&window), ["New Chat"]);
}

#[test]
fn with_a_workers_chat_current_new_chat_is_preselected() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let worker = add_chat(&mut app, &folder, "Worker", true);
    own(&mut app, worker);
    app.select_session_in_workspace(0, worker);
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, worker)));
    let mut window = window(app);
    add(&mut window, build_output());

    let rows = picker_rows(&window);
    assert_eq!(rows[0], "New Chat");
    assert!(!rows.iter().any(|row| row.contains("Worker")), "{rows:?}");
    assert_eq!(selected_row(&window).as_deref(), Some("New Chat"));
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
    confirm_chat(&mut window);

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
    confirm_chat(&mut window);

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
    let mut window = window(app);
    add(&mut window, build_output());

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
    let output = ChatText::fenced("terminal: build".to_owned(), "", "text");
    ChatContent::Text(output.unwrap())
}

/// The window once `content` was added to the current chat.
fn added(app: OxiApp, content: ChatContent) -> Harness<'static, OxiApp> {
    let mut window = window(app);
    add(&mut window, content);
    confirm_chat(&mut window);
    window
}

/// Triggers an Add to Chat with `content`.
fn add(window: &mut Harness<'_, OxiApp>, content: ChatContent) {
    let ctx = window.ctx.clone();
    window.state_mut().add_to_chat(&ctx, Ok(content));
    window.run_steps(3);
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
    add(&mut window, build_output());
    confirm_chat(&mut window);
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

    add(&mut window, ChatContent::Path("src/app".to_owned()));
    confirm_chat(&mut window);
    assert_eq!(window.state().conv.composer.input, "Look at @src/app ");
    assert!(composer_focused(&window));
}

/// Shows the terminal panel with one terminal, "build", running the shell command `run`.
#[cfg(unix)]
fn show_terminal(app: &mut OxiApp, run: &str) {
    app.terminals.push(terminal(run));
    app.conv.terminal_panel.open = true;
}

/// A terminal, "build", running the shell command `run`.
#[cfg(unix)]
fn terminal(run: &str) -> crate::terminal::TerminalSession {
    let mut program = portable_pty::CommandBuilder::new("sh");
    program.args(["-c", run]);
    let (mut terminal, _) =
        crate::terminal::TerminalSession::spawn_command(&egui::Context::default(), program, 1024)
            .expect("sh starts");
    terminal.custom_title = Some("build".to_owned());
    terminal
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
pub(crate) fn pick_from_menu(harness: &mut Harness<'_, OxiApp>, pos: egui::Pos2, label: &str) {
    click_at(harness, pos, egui::PointerButton::Secondary);
    // The header's button may be called the same; the menu is drawn over everything. An item
    // can have its keys after its name.
    let item = harness.query_all_by_label_contains(label).last();
    let item = item.expect(label);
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
    confirm_chat(&mut window);
    assert_eq!(texts(&window).len(), 2);
    let pane = egui::pos2(200.0, header.bottom() + 60.0);
    pick_from_menu(&mut window, pane, "Add to Chat");
    confirm_chat(&mut window);
    assert_eq!(texts(&window), [output.clone(), output.clone(), output]);
    assert!(composer_focused(&window));

    // Part of the first line, selected.
    select_first_line_part(&mut window, header.bottom());
    window.get_by_label("Add Selection to Chat").click();
    window.run_steps(4);
    confirm_chat(&mut window);
    let (_, selected) = texts(&window).pop().unwrap();
    assert!(selected.contains("first"), "{selected}");
    assert!(!selected.contains("second"), "{selected}");
    pick_from_menu(&mut window, pane, "Add Selection to Chat");
    confirm_chat(&mut window);
    assert_eq!(texts(&window).len(), 5);
    assert_eq!(texts(&window)[4].1, selected);
}

#[test]
fn the_content_is_what_it_was_when_the_action_was_triggered() {
    let folder = Folder::new();
    let mut window = window(app(&folder));
    add_editor_selection(&mut window, &folder);

    let editor = &mut window.state_mut().conv.editor;
    editor.editor_selection_chars = Some((0, 2));
    let document = editor.active_document_mut().unwrap();
    document.content = "changed".to_owned();
    document.content_revision += 1;
    window.run_steps(2);
    confirm_chat(&mut window);

    let added = &window.state().conv.composer.pending_texts;
    let [UserAttachment::Text { name, text }] = &added[..] else {
        panic!("one text was added");
    };
    assert_eq!(name, "a.rs:1-2");
    assert_eq!(text, "```rs\nfn a() {}\nfn b() {}\n```");
}

#[test]
fn a_chat_that_goes_away_gets_nothing_and_neither_does_another() {
    let folder = Folder::new();
    let mut app = app(&folder);
    add_chat(&mut app, &folder, "Three", false);
    let mut window = window(app);
    add(&mut window, build_output());
    while selected_row(&window).as_deref() != Some("Two") {
        window.key_press(egui::Key::ArrowDown);
        window.run_steps(2);
    }

    // Deleted by another client: "Three" takes its row.
    let app = window.state_mut();
    app.forget_chat_tab(0, app.tab_chat_ref(0, 1));
    app.conv.workspaces[0].sessions.remove(1);
    window.run_steps(2);
    assert_eq!(selected_row(&window).as_deref(), Some("Two"));
    confirm_chat(&mut window);

    let toast = "That chat is gone, so nothing was added.";
    assert!(window.query_by_label_contains(toast).is_some());
    let app = window.state();
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 0)));
    assert!(attached(app).is_empty());
    let sessions = &app.conv.workspaces[0].sessions;
    assert_eq!(sessions.len(), 2);
    assert!(sessions.iter().all(|chat| chat.pending_texts.is_empty()));
}

#[test]
fn the_chosen_chat_gets_the_content_when_rows_shift_under_the_picker() {
    let folder = Folder::new();
    let mut window = window(app(&folder));
    add(&mut window, build_output());

    // Another client starts a chat.
    let app = window.state_mut();
    let started = chat(&folder.0, "Started elsewhere");
    app.conv.workspaces[0].sessions.insert(0, started);
    app.conv.workspaces[0].active = 1;
    app.layout_chats_changed(0);
    window.run_steps(2);
    confirm_chat(&mut window);

    let app = window.state();
    assert_eq!(app.active_session().title, "One");
    assert_eq!(attached(app), ["terminal: build"]);
}

#[test]
fn the_content_stays_in_its_worktree_when_another_comes_forward() {
    let folder = Folder::new();
    let elsewhere = Folder::new();
    let mut app = app(&folder);
    let chats = vec![chat(&elsewhere.0, "Elsewhere")];
    app.conv.workspaces.push(worktree(&elsewhere, chats));
    app.layout_chats_changed(1);
    let mut window = window(app);
    for (row, chats) in [("Two", 2), ("New Chat", 3)] {
        window.state_mut().select_session_in_workspace(0, 0);
        window.run_steps(2);
        add(&mut window, build_output());
        window.state_mut().select_session_in_workspace(1, 0);
        window.run_steps(2);
        choose_chat(&mut window, row);

        let app = window.state();
        assert_eq!(app.conv.active_workspace, 0, "{row}");
        assert_eq!(attached(app), ["terminal: build"], "{row}");
        assert_eq!(app.conv.workspaces[0].sessions.len(), chats);
        assert_eq!(app.conv.workspaces[1].sessions.len(), 1);
    }
}

#[test]
fn the_query_has_no_modes_and_backspace_stays_in_the_picker() {
    let folder = Folder::new();
    let mut window = window(app(&folder));
    add(&mut window, build_output());

    window.key_press(egui::Key::Backspace);
    window.run_steps(2);
    assert_eq!(picker_rows(&window), ["One, Current", "New Chat", "Two"]);

    // Elsewhere these list commands and every project's chats.
    for prefix in [">", "#"] {
        search_chats(&mut window, prefix);
        assert_eq!(picker_rows(&window), ["New Chat"], "{prefix}");
        window.key_press(egui::Key::Backspace);
        window.run_steps(2);
        assert_eq!(picker_rows(&window).len(), 3, "{prefix}");
    }
}

#[test]
fn an_add_to_chat_takes_the_place_of_an_open_picker() {
    let folder = Folder::new();
    let mut window = window(app(&folder));
    add_editor_selection(&mut window, &folder);
    cancel(&mut window, None, KeyFocus::Editor);
    window.state_mut().open_file_picker_with("#");
    window.run_steps(2);
    add(&mut window, build_output());
    cancel(&mut window, None, KeyFocus::Editor);

    window.state_mut().open_file_picker_with("#");
    window.run_steps(2);
    add(&mut window, screenshot(4));
    add(&mut window, build_output());
    confirm_chat(&mut window);
    assert_eq!(attached(window.state()), ["terminal: build"]);
    assert!(window.state().conv.composer.pending_images.is_empty());
}

#[test]
fn another_picker_does_not_get_what_was_to_be_added() {
    let folder = Folder::new();
    let mut window = window(app(&folder));
    add(&mut window, build_output());
    window.state_mut().open_file_picker_with("#");
    window.run_steps(2);

    assert_eq!(picker_rows(&window), ["Two"], "the chats to switch to");
    confirm_chat(&mut window);

    let app = window.state();
    assert_eq!(app.current_chat_key(), Some(app.session_key(0, 1)));
    assert!(attached(app).is_empty());
}

/// Closes the open picker with Esc, or with a click at `outside`: nothing is added, and `focus`
/// has the keys again.
#[track_caller]
fn cancel(harness: &mut Harness<'_, OxiApp>, outside: Option<egui::Pos2>, focus: KeyFocus) {
    assert!(selected_row(harness).is_some(), "the picker is open");
    assert_eq!(harness.state().key_focus(&harness.ctx), KeyFocus::Other);
    match outside {
        Some(pos) => {
            // The picker closes on the press; a user holds it for some frames.
            harness.hover_at(pos);
            harness.drag_at(pos);
            harness.run_steps(3);
            assert!(picker_rows(harness).is_empty(), "the press closes it");
            harness.drop_at(pos);
        }
        None => harness.key_press(egui::Key::Escape),
    }
    harness.run_steps(3);

    let app = harness.state();
    assert!(picker_rows(harness).is_empty(), "the picker is closed");
    assert!(app.adding_to_chat.is_none(), "the content is dropped");
    assert_eq!(app.key_focus(&harness.ctx), focus, "{outside:?}");
    assert!(app.conv.composer.pending_texts.is_empty());
    assert_eq!(app.chat_tabs(0).unwrap().len(), 2);
}

/// The tab strip's empty part: a click there does nothing.
const IN_THE_STRIP: egui::Pos2 = egui::pos2(700.0, 14.0);

#[test]
fn cancelling_goes_back_to_the_editor_and_its_selection() {
    let folder = Folder::new();
    let mut window = window(app(&folder));
    for outside in [None, Some(IN_THE_STRIP)] {
        add_editor_selection(&mut window, &folder);
        cancel(&mut window, outside, KeyFocus::Editor);

        let app = window.state();
        assert!(app.editor_in_front());
        assert_eq!(app.conv.editor.editor_selection_chars, Some((0, 20)));
    }

    // From its menu, which takes the focus from the editor first.
    let text = window.ctx.memory(|memory| memory.focused()).unwrap();
    let text = window.ctx.read_response(text).unwrap().rect;
    let on_selection = text.left_top() + egui::vec2(20.0, 10.0);
    pick_from_menu(&mut window, on_selection, "Add Selection to Chat");
    cancel(&mut window, None, KeyFocus::Editor);
}

#[test]
fn a_click_outside_on_something_that_takes_focus_keeps_it_there() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    app.open_chat_beside(app.session_key(0, 1));
    let mut window = window(app);
    add_editor_selection(&mut window, &folder);

    let composer = egui::Id::new("composer_input");
    let composer = window.ctx.read_response(composer).unwrap().rect.center();
    click_at(&mut window, composer, egui::PointerButton::Primary);
    window.run_steps(2);

    assert!(picker_rows(&window).is_empty());
    assert!(composer_focused(&window));
}

#[cfg(unix)]
#[test]
fn cancelling_goes_back_to_the_terminal_tab() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_terminal_tab();
    let tab = app.terminal_tab_in_front().unwrap();
    let root = app.layout_root(0);
    app.terminal_tabs
        .insert_for_test(&root, tab, terminal("exec sleep 60"));
    let mut window = window(app);
    for outside in [None, Some(IN_THE_STRIP)] {
        let focus = window.state().key_focus(&window.ctx);
        assert_eq!(focus, KeyFocus::TerminalTab);
        add(&mut window, build_output());
        cancel(&mut window, outside, KeyFocus::TerminalTab);
    }

    // A menu or a button takes the focus from the terminal before it triggers the action.
    window.ctx.memory_mut(|memory| {
        let terminal = memory.focused().unwrap();
        memory.surrender_focus(terminal);
    });
    add(&mut window, build_output());
    cancel(&mut window, None, KeyFocus::TerminalTab);
}

#[cfg(unix)]
#[test]
fn cancelling_goes_back_to_the_terminal_panel() {
    let folder = Folder::new();
    let mut app = app(&folder);
    show_printed_terminal(&mut app);
    let mut window = window(app);
    let header = window.get_by_label("Add to Chat").rect();
    let pane = egui::pos2(200.0, header.bottom() + 60.0);
    let in_header = egui::pos2(500.0, header.center().y);
    for outside in [None, Some(in_header)] {
        window.get_by_label("Add to Chat").click();
        window.run_steps(4);
        cancel(&mut window, outside, KeyFocus::TerminalPanel);

        pick_from_menu(&mut window, pane, "Add to Chat");
        cancel(&mut window, outside, KeyFocus::TerminalPanel);
    }
}

#[test]
fn attachment_names_the_selected_lines() {
    let content = "fn a() {}\nfn b() {\n    1\n}\nfn c() {}\n";
    let start = content.find("fn b").unwrap();
    let end = content.find("fn c").unwrap();
    let ChatText { name, text } = selection_text(content, start, end, "src/x.rs").unwrap();
    assert_eq!(name, "src/x.rs:2-4");
    assert_eq!(text, "```rs\nfn b() {\n    1\n}\n```");
}

#[test]
fn single_line_and_multibyte_selection() {
    let content = "ăâ\nîș ț\n";
    let start = content.chars().position(|c| c == 'î').unwrap();
    let ChatText { name, text } = selection_text(content, start, start + 2, "notes.md").unwrap();
    assert_eq!(name, "notes.md:2");
    assert_eq!(text, "```md\nîș\n```");
}

#[test]
fn backticks_in_the_text_do_not_end_its_fence() {
    let fenced = |text| ChatText::fenced(String::new(), "md", text).unwrap().text;
    assert_eq!(fenced("a ``b`` c"), "```md\na ``b`` c\n```");
    assert_eq!(fenced("a\n```\nb\n"), "````md\na\n```\nb\n````");
    assert_eq!(fenced("`````\n```"), "``````md\n`````\n```\n``````");
}

fn choice(title: &str, standing: Standing, age_secs: u64) -> ChatChoice {
    let at = std::time::Duration::from_secs(1_000_000 - age_secs);
    ChatChoice {
        target: ChatTarget::Existing(ChatRef::SessionFile(title.into())),
        title: title.to_owned(),
        standing,
        modified: Some(SystemTime::UNIX_EPOCH + at),
    }
}

fn new_chat_choice() -> ChatChoice {
    ChatChoice {
        target: ChatTarget::New,
        modified: None,
        ..choice("New Chat", Standing::New, 0)
    }
}

fn ranked<'a>(choices: &'a [ChatChoice], query: &str) -> Vec<&'a str> {
    let ranked = rank_choices(choices, query).into_iter();
    ranked.map(|choice| choice.title.as_str()).collect()
}

#[test]
fn without_a_query_the_current_chat_leads_then_new_chat_then_the_most_recent() {
    let choices = [
        choice("Older", Standing::Open, 50),
        choice("Archived", Standing::Archived, 1),
        choice("Newer", Standing::Open, 5),
        new_chat_choice(),
        choice("Current", Standing::Current, 90),
    ];
    assert_eq!(
        ranked(&choices, ""),
        ["Current", "New Chat", "Newer", "Older"]
    );
}

#[test]
fn a_query_filters_by_title_finds_archived_chats_and_keeps_new_chat() {
    let choices = [
        new_chat_choice(),
        choice("Fix the login page", Standing::Current, 90),
        choice("Write docs", Standing::Open, 5),
        choice("Login", Standing::Archived, 500),
        choice("Release", Standing::Archived, 600),
    ];
    // The better match leads, archived or not.
    assert_eq!(
        ranked(&choices, "login"),
        ["Login", "Fix the login page", "New Chat"]
    );
    assert_eq!(ranked(&choices, "docs"), ["Write docs", "New Chat"]);
    assert_eq!(ranked(&choices, "zzz"), ["New Chat"]);
    // Its own name finds it like any title.
    assert_eq!(ranked(&choices, "new"), ["New Chat"]);
}

#[test]
fn equal_matches_keep_the_order_they_have_without_a_query() {
    let choices = [
        choice("Tests", Standing::Archived, 1),
        choice("Tests", Standing::Open, 50),
        choice("Tests", Standing::Current, 90),
    ];
    let standings: Vec<_> = rank_choices(&choices, "tests")
        .into_iter()
        .map(|choice| choice.standing)
        .collect();
    assert_eq!(
        standings,
        [Standing::Current, Standing::Open, Standing::Archived]
    );
}

#[test]
fn new_chat_is_not_lost_behind_many_matches() {
    let mut choices = vec![new_chat_choice()];
    choices.extend((0..150).map(|i| choice(&format!("Tests {i}"), Standing::Archived, i)));
    let ranked = ranked(&choices, "tests");
    assert_eq!(ranked.len(), 101);
    assert_eq!(ranked.last(), Some(&"New Chat"));
}
