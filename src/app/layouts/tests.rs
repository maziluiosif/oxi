//! The layouts across restarts, driven through the app: restoring them, probing the paths they
//! name and picking the worktree to open at start.

use super::super::chat_tabs::tests::{active_title, app, row, tab_titles, workspace};
use super::super::layout::{ChatFacts, ChatRef, Command, DocRef, Facts, TabKey};
use super::*;

#[test]
fn tabs_and_active_tabs_survive_a_restart_without_loading_messages() {
    let dir = crate::app_dirs::test_root().join(format!(
        "chat-tabs-restart-{:?}",
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("layout.json");

    // Reconcile drops tabs whose session file is gone, so these exist.
    let with_files = |mut app: OxiApp| {
        for session in &mut app.conv.workspaces[0].sessions {
            let name = Path::new(session.session_file.as_deref().unwrap())
                .file_name()
                .unwrap()
                .to_owned();
            let file = dir.join(name);
            std::fs::write(&file, "").unwrap();
            session.session_file = Some(file.to_string_lossy().into_owned());
        }
        app
    };
    let mut first = with_files(app());
    first.layouts = Layouts::load_from(path.clone());
    first.restore_layouts();
    let a2 = first.chat_tab_of(0, row(&first, 0, "A2")).unwrap();
    first.apply_layout(0, Command::Reorder { tab: a2, index: 0 });
    first.select_session_in_workspace(1, 0);
    first.select_session_in_workspace(0, row(&first, 0, "A1"));
    first.flush_layout_json();

    let mut second = with_files(app());
    // The archive from the first launch is in settings by now.
    second.conv.workspaces[0].archived = first.conv.workspaces[0].archived.clone();
    second.layouts = Layouts::load_from(path);
    second.restore_layouts();
    assert_eq!(tab_titles(&second, 0), ["A2", "A1"]);
    assert_eq!(active_title(&second), "A1");
    assert_eq!(second.conv.sidebar.notice, None, "the notice was handled");
    let loaded: Vec<bool> = second.conv.workspaces[0]
        .sessions
        .iter()
        .map(|s| s.messages_loaded)
        .collect();
    assert_eq!(loaded, [false, false, false], "messages load when shown");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unreachable_remote_keeps_its_saved_tabs() {
    let mut app = app();
    let root = "ssh://devbox/home/me/proj";
    app.conv.workspaces.push(workspace(root, Vec::new()));
    app.conv.workspaces[2]
        .sessions
        .push(OxiApp::blank_session("New chat"));
    let mut saved = Layout::new();
    let mut store = LayoutStore::default();
    store.insert(PathBuf::from(root), saved.clone());
    let remote_chat = TabKey::Chat(ChatRef::SessionFile(PathBuf::from(
        "ssh://devbox/chats/r1.jsonl",
    )));
    store.apply(
        Path::new(root),
        Command::Open {
            key: remote_chat.clone(),
            place: Place::Active,
        },
        &NoFacts,
    );
    saved = store.layout(Path::new(root)).unwrap().clone();
    app.layouts.store = store;

    app.restore_layouts();
    assert!(app.chat_tabs(2).is_none(), "not listed yet");
    let file = app.layouts.snapshot_for_test();
    assert_eq!(file.worktrees[Path::new(root)], saved, "kept as saved");
}

#[test]
fn startup_opens_layout_jsons_active_worktree_over_the_settings_last_active_one() {
    let workspaces = vec![
        workspace("/w/a", Vec::new()),
        workspace("/w/b", Vec::new()),
        workspace("/w/c", Vec::new()),
    ];
    let open = |layout: Option<&str>, settings: Option<&str>| {
        startup_workspace(&workspaces, layout.map(Path::new), settings, "/w/c")
    };
    assert_eq!(
        open(Some("/w/b"), Some("/w/a")),
        1,
        "layout.json supersedes"
    );
    assert_eq!(
        open(Some("/w/gone"), Some("/w/a")),
        0,
        "a worktree oxi no longer has: the setting"
    );
    assert_eq!(
        open(None, Some("/w/a")),
        0,
        "no active worktree: the setting"
    );
    assert_eq!(open(None, None), 2, "then the folder oxi was launched in");
    assert_eq!(open(None, Some("/w/gone")), 2);
    assert_eq!(
        startup_workspace(&workspaces, None, None, "/elsewhere"),
        0,
        "else the first"
    );
}

/// Idle chats, no unsaved files, no busy terminals: for building a saved layout.
struct NoFacts;

impl Facts for NoFacts {
    fn chat(&self, _: &ChatRef) -> ChatFacts {
        ChatFacts::default()
    }
    fn unsaved(&self, _: &DocRef) -> bool {
        false
    }
    fn terminal_busy(&self, _: TabId) -> bool {
        false
    }
}

#[test]
fn a_restored_layout_is_probed_off_the_ui_thread_and_a_missing_files_tab_goes_when_it_answers() {
    let dir = crate::app_dirs::test_root()
        .join(format!("chat-tabs-probe-{:?}", std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let kept = TabKey::File(dir.join("kept.rs"));
    let gone = TabKey::File(dir.join("gone.rs"));
    std::fs::write(dir.join("kept.rs"), "").unwrap();
    let mut app = app();
    app.conv.workspaces[0] = workspace(
        &dir.to_string_lossy(),
        vec![OxiApp::blank_session("New chat")],
    );
    let mut store = LayoutStore::default();
    store.insert(dir.clone(), Layout::new());
    for key in [&kept, &gone] {
        store.apply(
            &dir,
            Command::Open {
                key: key.clone(),
                place: Place::Active,
            },
            &NoFacts,
        );
    }
    app.layouts.store = store;
    let files = |app: &OxiApp| -> Vec<TabKey> {
        let layout = app.layouts.store.layout(&dir).unwrap();
        let group = layout.group(layout.active_group()).unwrap();
        group
            .tabs()
            .iter()
            .map(|tab| layout.tab(*tab).unwrap().key().clone())
            .collect()
    };

    app.restore_layouts();
    assert_eq!(
        files(&app),
        [kept.clone(), gone.clone()],
        "not probed yet: unknown keeps"
    );

    app.wait_for_layout_probes();
    assert_eq!(files(&app), [kept], "the missing file's tab goes");
    let _ = std::fs::remove_dir_all(&dir);
}
