//! Two groups, driven through the app the way the UI drives it: splitting, focusing, routing
//! links, narrow windows and Send to both. The tab rules themselves are covered in
//! `layout/tests.rs`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::*;
use crate::app::layout::persist::LayoutFile;
use crate::app::layout::{DiffSource, LayoutStore, Place};
use crate::app::state::Workspace;

/// A worktree folder on disk with `a.rs` and `b.rs`, its path canonical as documents keep it.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "oxi-groups-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        for file in ["a.rs", "b.rs"] {
            std::fs::write(root.join(file), format!("{file} on disk")).unwrap();
        }
        Self(root)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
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
    session.modified = SystemTime::now();
    session
}

fn workspace(root: &Path, chats: &[&str]) -> Workspace {
    Workspace {
        root_path: root.to_string_lossy().into_owned(),
        sessions: chats.iter().map(|title| chat(root, title)).collect(),
        active: 0,
        sidebar_folded: false,
        pinned: Vec::new(),
        archived: Vec::new(),
        folded_groups: Vec::new(),
        added_at: None,
        worktree: None,
    }
}

/// The folder as a worktree with chats "Left" and "Right" as tabs, Left current, and a second
/// worktree with chat "Elsewhere". Not split yet.
fn app(folder: &Folder) -> OxiApp {
    crate::secrets::use_mock_store();
    let mut app = OxiApp::new();
    let other = folder.join("elsewhere");
    app.conv.workspaces = vec![
        workspace(&folder.0, &["Left", "Right"]),
        workspace(&other, &["Elsewhere"]),
    ];
    app.conv.active_workspace = 0;
    app.conv.no_workspace = false;
    app.conv.settings.last_active_session_file = None;
    app.flow.sessions.clear();
    for wi in 0..2 {
        app.layout_chats_changed(wi);
    }
    app.select_session_in_workspace(0, 0);
    frame(&mut app);
    app
}

fn frame(app: &mut OxiApp) {
    app.follow_layout();
    app.follow_file_tabs(true);
}

fn key(app: &OxiApp, title: &str) -> SessionKey {
    let wi = (0..app.conv.workspaces.len())
        .find(|wi| {
            app.conv.workspaces[*wi]
                .sessions
                .iter()
                .any(|s| s.title == title)
        })
        .unwrap_or_else(|| panic!("no chat {title}"));
    let si = app.conv.workspaces[wi]
        .sessions
        .iter()
        .position(|s| s.title == title)
        .unwrap();
    app.session_key(wi, si)
}

/// What each group of the active worktree holds, left to right: chat titles and file names.
fn groups(app: &OxiApp) -> Vec<Vec<String>> {
    let layout = app.active_layout().expect("loaded");
    let wi = app.conv.active_workspace;
    layout
        .groups()
        .into_iter()
        .map(|group| {
            layout
                .group(group)
                .unwrap()
                .tabs()
                .iter()
                .map(|tab| match layout.tab(*tab).unwrap().key() {
                    TabKey::Chat(chat) => {
                        let si = app.session_of_chat(wi, chat).unwrap();
                        app.conv.workspaces[wi].sessions[si].title.clone()
                    }
                    TabKey::File(path) => path.file_name().unwrap().to_string_lossy().into(),
                    TabKey::Diff { path, .. } => {
                        format!("{} (diff)", path.file_name().unwrap().to_string_lossy())
                    }
                    other => format!("{other:?}"),
                })
                .collect()
        })
        .collect()
}

fn current_title(app: &OxiApp) -> Option<String> {
    let key = app.current_chat_key()?;
    Some(app.session_by_key(key).title.clone())
}

/// Left and Right side by side, Left current.
fn split_chats(folder: &Folder) -> OxiApp {
    let mut app = app(folder);
    app.open_chat_beside(key(&app, "Right"));
    frame(&mut app);
    app
}

#[test]
fn even_split_by_default_and_both_groups_keep_their_minimum_width() {
    let total = 1000.0;
    let left = split_left_width(total, DEFAULT_RATIO);
    assert!((left - (total - GAP) * 0.5).abs() < 0.01);
    for ratio in [0.0, 0.05, 0.2, 0.8, 0.95, 1.0, -3.0, 7.0, f32::NAN] {
        let left = split_left_width(total, ratio);
        let right = total - GAP - left;
        assert!(left >= PANE_MIN_W - 0.01, "left {left} for {ratio}");
        assert!(right >= PANE_MIN_W - 0.01, "right {right} for {ratio}");
    }
    // At the narrowest split both groups get their minimum, whatever was stored.
    assert!(
        (effective_split_ratio(SPLIT_MIN_W, 0.7) - 0.5).abs() < 0.035,
        "drawn near even"
    );
    assert!((effective_split_ratio(2000.0, 0.7) - 0.7).abs() < 1e-6);
}

#[test]
fn open_in_split_view_puts_the_chat_in_the_other_group_and_keeps_the_current_one() {
    let folder = Folder::new();
    let app = split_chats(&folder);

    assert_eq!(groups(&app), [vec!["Left"], vec!["Right"]]);
    assert_eq!(current_title(&app).as_deref(), Some("Left"));
    assert_eq!(app.shown_chats(), [key(&app, "Left"), key(&app, "Right")]);
}

#[test]
fn open_in_split_view_never_splits_in_another_worktrees_chat() {
    let folder = Folder::new();
    let mut app = app(&folder);

    app.open_chat_beside(key(&app, "Elsewhere"));

    assert_eq!(groups(&app), [vec!["Left", "Right"]]);
    assert_eq!(app.conv.active_workspace, 0);
}

#[test]
fn new_chat_side_by_side_opens_the_second_group_with_the_new_chat_current() {
    let folder = Folder::new();
    let mut app = app(&folder);

    app.new_chat_beside();
    app.active_session_mut().title = "Fresh".into();
    frame(&mut app);

    assert_eq!(groups(&app), [vec!["Left", "Right"], vec!["Fresh"]]);
    assert_eq!(current_title(&app).as_deref(), Some("Fresh"));
}

#[test]
fn focusing_the_other_group_makes_its_chat_current_and_keeps_both_on_screen() {
    let folder = Folder::new();
    let mut app = split_chats(&folder);

    app.focus_other_group();
    frame(&mut app);
    assert_eq!(current_title(&app).as_deref(), Some("Right"));
    assert_eq!(groups(&app), [vec!["Left"], vec!["Right"]]);

    app.focus_other_group();
    frame(&mut app);
    assert_eq!(current_title(&app).as_deref(), Some("Left"));
}

#[test]
fn narrow_shows_only_the_focused_group_and_focusing_the_other_swaps_it() {
    let folder = Folder::new();
    let mut app = split_chats(&folder);
    app.layouts.groups.narrow = true;

    assert_eq!(app.shown_chats(), [key(&app, "Left")], "Right is hidden");
    app.focus_other_group();
    frame(&mut app);
    assert_eq!(app.shown_chats(), [key(&app, "Right")]);
    assert_eq!(
        groups(&app),
        [vec!["Left"], vec!["Right"]],
        "hidden, not removed"
    );
}

#[test]
fn closing_or_moving_a_groups_last_tab_collapses_the_split_and_merge_joins_them() {
    let folder = Folder::new();
    let mut app = split_chats(&folder);
    app.open_editor_file(folder.join("a.rs"));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "a.rs"], vec!["Right"]]);

    app.merge_groups();
    assert_eq!(groups(&app), [vec!["Left", "a.rs", "Right"]]);

    app.open_chat_beside(key(&app, "Right"));
    let right = app.chat_tab_of(0, key(&app, "Right").session_idx).unwrap();
    app.request_close_tab(right);
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "a.rs"]]);
}

#[test]
fn the_editor_shows_the_file_beside_a_focused_chat_without_taking_its_keys() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.open_editor_file(folder.join("a.rs"));
    let a = app.front_tab().unwrap().0;
    app.apply_layout(0, Command::Split(a));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "Right"], vec!["a.rs"]]);
    assert!(app.editor_in_front(), "the file's group is focused");

    // A click on Left's tab in the left group.
    app.show_tab(app.chat_tab_of(0, key(&app, "Left").session_idx).unwrap());
    frame(&mut app);

    assert_eq!(current_title(&app).as_deref(), Some("Left"));
    assert!(!app.editor_in_front(), "the chat has focus");
    let shown = app.conv.editor.active_document().map(|d| d.path.clone());
    assert_eq!(shown, Some(folder.join("a.rs")), "the file stays on screen");
    assert_eq!(app.shown_chats(), [key(&app, "Left")]);
}

#[test]
fn a_link_from_the_chat_opens_beside_it_while_split_and_moves_there_if_open_beside_it() {
    let folder = Folder::new();
    let mut app = split_chats(&folder);

    app.routed_from_chat(|app| app.open_editor_file(folder.join("a.rs")));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left"], vec!["Right", "a.rs"]]);
    assert_eq!(
        current_title(&app).as_deref(),
        Some("Left"),
        "the chat stays"
    );

    // b.rs opened next to the chat, then linked from it: it moves over.
    app.focus_group(app.active_layout().unwrap().groups()[0]);
    app.open_editor_file(folder.join("b.rs"));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "b.rs"], vec!["Right", "a.rs"]]);
    app.focus_chat(key(&app, "Left"));
    app.routed_from_chat(|app| app.open_editor_file(folder.join("b.rs")));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left"], vec!["Right", "a.rs", "b.rs"]]);
}

#[test]
fn a_link_from_the_chat_opens_in_its_group_when_not_split_and_plain_opens_stay_in_the_focused_group()
 {
    let folder = Folder::new();
    let mut app = app(&folder);

    app.routed_from_chat(|app| app.open_editor_file(folder.join("a.rs")));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "Right", "a.rs"]]);

    // Go to Definition, Find References and ⌘P open where the user is reading.
    app.open_chat_beside(key(&app, "Right"));
    app.focus_chat(key(&app, "Right"));
    app.open_editor_file(folder.join("b.rs"));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "a.rs"], vec!["Right", "b.rs"]]);
}

/// Whether the active worktree's tab showing a file named `name` is a preview.
fn is_preview(app: &OxiApp, name: &str) -> bool {
    let layout = app.active_layout().expect("loaded");
    let tab = layout
        .groups()
        .into_iter()
        .flat_map(|group| layout.group(group).unwrap().tabs().to_vec())
        .find(|tab| match layout.tab(*tab).unwrap().key() {
            TabKey::File(path) | TabKey::Diff { path, .. } => path.ends_with(name),
            _ => false,
        })
        .unwrap_or_else(|| panic!("no tab for {name}"));
    layout.tab(tab).unwrap().preview()
}

#[test]
fn option_click_in_explorer_previews_the_file_in_the_other_group_splitting_the_view() {
    let folder = Folder::new();
    let mut app = app(&folder);

    app.preview_editor_file_beside(folder.join("a.rs"));
    frame(&mut app);

    assert_eq!(groups(&app), [vec!["Left", "Right"], vec!["a.rs"]]);
    assert!(is_preview(&app, "a.rs"));
    assert!(app.editor_in_front(), "the new group has focus");
    let shown = app.conv.editor.active_document().map(|d| d.path.clone());
    assert_eq!(shown, Some(folder.join("a.rs")));

    // From the chat's group again: the next ⌥-click replaces that preview.
    app.focus_group(app.active_layout().unwrap().groups()[0]);
    app.preview_editor_file_beside(folder.join("b.rs"));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "Right"], vec!["b.rs"]]);
    assert!(is_preview(&app, "b.rs"));
}

#[test]
fn option_click_in_explorer_moves_the_files_preview_beside() {
    let folder = Folder::new();
    let mut app = app(&folder);
    app.preview_editor_file(folder.join("a.rs"));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "Right", "a.rs"]]);

    app.preview_editor_file_beside(folder.join("a.rs"));
    frame(&mut app);

    assert_eq!(groups(&app), [vec!["Left", "Right"], vec!["a.rs"]]);
    assert!(is_preview(&app, "a.rs"));
}

/// Seam 3: the ⌥ of a click on Explorer's row reaches the open.
#[test]
fn option_clicking_a_file_row_in_explorer_opens_it_beside() {
    use egui_kittest::kittest::Queryable as _;

    let folder = Folder::new();
    let mut app = app(&folder);
    // No git worker for the tree's decorations.
    app.conv.git_ui.rx = Some(std::sync::mpsc::channel().1);
    let mut theme_ready = false;
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(300.0, 400.0))
        .build_ui_state(
            |ui, app| {
                if !theme_ready {
                    crate::theme::apply_theme(ui.ctx(), "dark");
                    theme_ready = true;
                    return;
                }
                app.render_file_explorer(ui);
            },
            app,
        );
    harness.run_steps(3);

    harness
        .get_by_label("a.rs")
        .click_modifiers(egui::Modifiers::ALT);
    harness.run_steps(2);
    frame(harness.state_mut());

    assert_eq!(
        groups(harness.state()),
        [vec!["Left", "Right"], vec!["a.rs"]]
    );
    assert!(is_preview(harness.state(), "a.rs"));
}

#[test]
fn option_click_on_a_change_in_source_control_previews_its_diff_in_the_other_group() {
    let folder = Folder::new();
    let mut app = app(&folder);

    app.preview_diff_beside("a.rs", DiffSource::WorkTree);
    frame(&mut app);

    assert_eq!(groups(&app), [vec!["Left", "Right"], vec!["a.rs (diff)"]]);
    assert!(is_preview(&app, "a.rs"));
    assert!(app.editor_in_front(), "the new group has focus");

    // A plain click there previews in the focused group, in place of that preview.
    app.open_diff_tab("b.rs", DiffSource::Staged, None, true);
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "Right"], vec!["b.rs (diff)"]]);

    // Its diff previewed next to the chat, then ⌥-clicked: it moves beside, still a preview.
    app.focus_group(app.active_layout().unwrap().groups()[0]);
    app.open_diff_tab("a.rs", DiffSource::Staged, None, true);
    frame(&mut app);
    assert_eq!(
        groups(&app),
        [vec!["Left", "Right", "a.rs (diff)"], vec!["b.rs (diff)"]]
    );
    app.preview_diff_beside("a.rs", DiffSource::Staged);
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Left", "Right"], vec!["a.rs (diff)"]]);
    assert!(is_preview(&app, "a.rs"));
}

#[test]
fn send_to_both_is_offered_only_while_both_groups_show_chats_you_can_send_to() {
    let folder = Folder::new();
    let mut app = app(&folder);
    assert!(!app.send_to_both_offered(), "one group");

    app.open_chat_beside(key(&app, "Right"));
    frame(&mut app);
    assert!(app.send_to_both_offered());
    app.toggle_send_to_both();
    app.conv.composer.input = "both of you".into();
    assert!(app.mirror_payload().is_some());
    app.conv.composer.input = "/compact".into();
    assert!(
        app.mirror_payload().is_none(),
        "slash commands act on one chat"
    );

    // A file in front of one group: no more Send to both.
    app.open_editor_file(folder.join("a.rs"));
    frame(&mut app);
    assert!(!app.send_to_both_offered());
}

#[test]
fn send_to_both_skips_a_view_only_owned_chat() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let lead = app.conv.workspaces[0].sessions[0].session_file.clone();
    let mut worker = chat(&folder.0, "Worker");
    worker.config = Some(crate::model::SessionConfig {
        lead,
        ..crate::model::SessionConfig::from_provider(app.conv.settings.active_config())
    });
    app.conv.workspaces[0].sessions.push(worker);

    app.open_chat_beside(key(&app, "Worker"));
    frame(&mut app);

    assert_eq!(groups(&app), [vec!["Left", "Right"], vec!["Worker"]]);
    assert!(!app.send_to_both_offered());
}

#[test]
fn the_sidebar_order_lists_the_left_groups_chats_first() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let left = app.chat_tab_of(0, key(&app, "Left").session_idx).unwrap();
    app.new_chat_at(Place::Active);
    app.active_session_mut().title = "Fresh".into();
    app.apply_layout(0, Command::Split(left));
    frame(&mut app);
    assert_eq!(groups(&app), [vec!["Right", "Fresh"], vec!["Left"]]);

    let titles: Vec<String> = app
        .chat_tabs(0)
        .unwrap()
        .iter()
        .map(|tab| app.conv.workspaces[0].sessions[tab.si].title.clone())
        .collect();
    assert_eq!(titles, ["Right", "Fresh", "Left"]);
}

#[test]
fn groups_and_the_split_ratio_are_saved_per_worktree() {
    let folder = Folder::new();
    let mut app = split_chats(&folder);

    let split = app.active_layout().unwrap().tree().split_id().unwrap();
    app.apply_layout(0, Command::Resize { split, ratio: 0.7 });

    let file: LayoutFile = app.layouts.snapshot_for_test();
    let restored = LayoutStore::from_file(&file);
    let layout = restored.layout(&folder.0).expect("saved");
    assert_eq!(layout.groups().len(), 2);
    assert_eq!(layout.split_ratio(), Some(0.7));
    let other = restored.layout(&folder.join("elsewhere")).expect("saved");
    assert_eq!(other.groups().len(), 1, "the other worktree keeps its own");
}
