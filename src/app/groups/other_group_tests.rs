//! Where everything that opens "beside" goes with one, two and three groups: the table in "The
//! other group" of the spec. What an agent's page does is in `browser_tabs/tests/placing.rs`.

use eframe::egui;

use super::pane_tests::split;
use crate::app::OxiApp;
use crate::app::add_to_chat::tests::{Folder, app, close_chats};
use crate::app::commands::AppAction;
use crate::app::layout::{Command, DiffSource, Layout, Side, SplitDir, SplitNode, TabId, TabKey};

/// This many groups, chat One's focused. `n.rs` is open in none of them.
/// 1. `One Two a.rs`
/// 2. `One Two a.rs | b.rs`
/// 3. `One Two a.rs | (c.rs / b.rs)`. `b.rs`'s was focused last before One's, so that is the other
///    group, though `c.rs`'s comes first in reading order.
fn with_groups(folder: &Folder, groups: usize) -> OxiApp {
    for name in ["b.rs", "c.rs", "n.rs"] {
        std::fs::write(folder.0.join(name), name).unwrap();
    }
    let mut app = app(folder);
    let one = app.chat_tab_of(0, 0).unwrap();
    open(&mut app, folder, "a.rs");
    if groups > 1 {
        let b = open(&mut app, folder, "b.rs");
        split(&mut app, b, one, Side::Right);
        if groups > 2 {
            let c = open(&mut app, folder, "c.rs");
            split(&mut app, c, b, Side::Top);
        }
        app.show_tab(b);
    }
    app.show_tab(one);
    app
}

fn open(app: &mut OxiApp, folder: &Folder, name: &str) -> TabId {
    app.open_editor_file(folder.0.join(name));
    app.front_tab().unwrap().0
}

/// What the tab shows, by name.
fn name(app: &OxiApp, key: &TabKey) -> String {
    let file = |path: &std::path::Path| path.file_name().unwrap().to_string_lossy().into_owned();
    match key {
        TabKey::Chat(chat) => {
            let si = app.session_of_chat(0, chat).unwrap();
            app.conv.workspaces[0].sessions[si].title.clone()
        }
        TabKey::File(path) => file(path),
        TabKey::Diff { path, .. } => format!("{}-diff", file(path)),
        TabKey::Terminal => "terminal".into(),
        TabKey::Browser => "page".into(),
        other => panic!("{other:?}"),
    }
}

/// The groups and their tabs: `|` is side by side, `/` is above each other.
fn shape(app: &OxiApp) -> String {
    fn show(app: &OxiApp, layout: &Layout, node: &SplitNode) -> String {
        let (sign, a, b) = match node {
            SplitNode::Leaf(group) => {
                let tabs = layout.group(*group).unwrap().tabs().iter();
                let names = tabs.map(|tab| name(app, layout.tab(*tab).unwrap().key()));
                return names.collect::<Vec<_>>().join(" ");
            }
            SplitNode::Split { dir, a, b, .. } => match dir {
                SplitDir::SideBySide => ("|", a, b),
                SplitDir::TopBottom => ("/", a, b),
            },
        };
        let [a, b] = [a, b].map(|side| match **side {
            SplitNode::Leaf(_) => show(app, layout, side),
            SplitNode::Split { .. } => format!("({})", show(app, layout, side)),
        });
        format!("{a} {sign} {b}")
    }
    let layout = app.active_layout().unwrap();
    show(app, layout, layout.tree())
}

/// What is in front of each group, in reading order, and what has the focus.
fn fronts(app: &OxiApp) -> (Vec<String>, String) {
    let shown = app.shown_groups().into_iter();
    let shown = shown.map(|group| name(app, app.group_front(group).unwrap().1));
    (shown.collect(), name(app, app.front_tab().unwrap().1))
}

/// A click on `url` in the current chat's transcript.
fn click_link(app: &mut OxiApp, url: &str) {
    let ctx = egui::Context::default();
    ctx.open_url(egui::OpenUrl::same_tab(url));
    let chat = app.current_chat_key().unwrap();
    let tab = app.chat_tab_of(chat.workspace_idx, chat.session_idx);
    app.layouts.groups.chat_links = vec![(url.to_owned(), tab)];
    app.route_opened_links(&ctx);
}

/// A click on `name` in the current chat's turn-change card.
fn click_changed_file(app: &mut OxiApp, name: &str) {
    app.routed_from_chat(|app| app.open_diff_tab(name, turn(), None, false));
}

fn turn() -> DiffSource {
    DiffSource::Compare {
        base: "turn:1234".into(),
        old_path: None,
    }
}

/// "Open in terminal" on a command of chat One.
fn open_in_terminal(app: &mut OxiApp) {
    let ctx = egui::Context::default();
    crate::ui::messages::request_terminal_command(&ctx, "ls");
    app.take_terminal_command(&ctx, app.session_key(0, 0));
    app.sync_terminal_tabs(&ctx);
}

const PDF: &str = "https://example.com/paper.pdf";

/// A readable file outside the worktree.
fn outside() -> (Folder, String) {
    let folder = Folder::new();
    let file = folder.0.join("notes.md");
    std::fs::write(&file, "notes").unwrap();
    let link = file.to_string_lossy();
    // Windows resolves paths to ones with a prefix that nobody writes in a link.
    let link = link.strip_prefix(r"\\?\").unwrap_or(&link).to_owned();
    (folder, link)
}

/// What each action makes of one, two and three groups.
#[track_caller]
fn check(action: &str, run: impl Fn(&mut OxiApp, &Folder), expected: [&str; 3]) {
    for (groups, expected) in (1..).zip(expected) {
        let folder = Folder::new();
        let mut app = with_groups(&folder, groups);
        run(&mut app, &folder);
        assert_eq!(shape(&app), expected, "{action} with {groups} groups");
    }
}

#[test]
fn what_a_chat_points_at_opens_in_the_other_group_or_with_one_group_in_that() {
    let opens = |what: &str| {
        [
            format!("One Two a.rs {what}"),
            format!("One Two a.rs | b.rs {what}"),
            format!("One Two a.rs | (c.rs / b.rs {what})"),
        ]
    };
    let check = |action, run: &dyn Fn(&mut OxiApp, &Folder), what| {
        let expected = opens(what);
        let run = |app: &mut OxiApp, folder: &Folder| {
            run(app, folder);
            assert_eq!(fronts(app).1, what, "{action} focuses what it opens");
        };
        check(action, run, expected.each_ref().map(String::as_str));
    };
    let (_outside, notes) = outside();
    check("a link", &|app, _| click_link(app, "n.rs"), "n.rs");
    check("a PDF link", &|app, _| click_link(app, PDF), "page");
    check(
        "a link out of the worktree",
        &|app, _| click_link(app, &notes),
        "notes.md",
    );
    check(
        "a turn-change card",
        &|app, _| click_changed_file(app, "n.rs"),
        "n.rs-diff",
    );
    check(
        "Open in terminal",
        &|app, _| open_in_terminal(app),
        "terminal",
    );
    check(
        "/browser",
        &|app, _| {
            app.current_composer_mut().input = "/browser localhost:3000".into();
            app.send_message();
        },
        "page",
    );
}

#[test]
fn a_link_moves_a_tab_open_in_the_chats_group_and_shows_one_in_a_third_where_it_is() {
    check(
        "a link to a.rs",
        |app, _| {
            click_link(app, "a.rs");
            assert_eq!(fronts(app).1, "a.rs");
        },
        [
            "One Two a.rs",
            "One Two | b.rs a.rs",
            "One Two | (c.rs / b.rs a.rs)",
        ],
    );

    let folder = Folder::new();
    let mut app = with_groups(&folder, 3);
    let before = shape(&app);
    let more = open(&mut app, &folder, "n.rs");
    let c = app
        .active_layout()
        .unwrap()
        .find(&TabKey::File(folder.0.join("c.rs")));
    let group = app.active_layout().unwrap().group_of(c.unwrap()).unwrap();
    app.apply_layout(
        0,
        Command::Move {
            tab: more,
            group,
            index: 0,
        },
    );
    let one = app.chat_tab_of(0, 0).unwrap();
    app.show_tab(one);
    assert_eq!(before, "One Two a.rs | (c.rs / b.rs)");
    let before = shape(&app);

    click_link(&mut app, "c.rs");

    assert_eq!(shape(&app), before);
    let shown = ["One", "c.rs", "b.rs"].map(String::from).to_vec();
    assert_eq!(fronts(&app), (shown, "c.rs".into()));
}

#[test]
fn an_option_click_and_the_split_view_actions_split_one_group_and_use_the_other_of_more() {
    check(
        "⌥-click in Explorer",
        |app, folder| app.preview_editor_file_beside(folder.0.join("n.rs")),
        [
            "One Two a.rs | n.rs",
            "One Two a.rs | b.rs n.rs",
            "One Two a.rs | (c.rs / b.rs n.rs)",
        ],
    );
    check(
        "⌥-click in Source Control",
        |app, _| app.preview_diff_beside("n.rs", DiffSource::WorkTree),
        [
            "One Two a.rs | n.rs-diff",
            "One Two a.rs | b.rs n.rs-diff",
            "One Two a.rs | (c.rs / b.rs n.rs-diff)",
        ],
    );
    check(
        "New Chat Side by Side",
        |app, _| app.new_chat_beside(),
        [
            "One Two a.rs | New chat",
            "One Two a.rs | b.rs New chat",
            "One Two a.rs | (c.rs / b.rs New chat)",
        ],
    );
    check(
        "Open in split view",
        |app, _| {
            app.open_chat_beside(app.session_key(0, 1));
            assert_eq!(fronts(app).1, "One", "the chat in front keeps the focus");
        },
        [
            "One a.rs | Two",
            "One a.rs | b.rs Two",
            "One a.rs | (c.rs / b.rs Two)",
        ],
    );
}

/// Runs "New Chat Side by Side" as the menu and the palette do.
fn pick_new_chat_beside(app: &mut OxiApp) {
    app.pending_app_actions.push(AppAction::ChatSplit);
    app.run_pending_app_actions(&egui::Context::default());
}

#[test]
fn a_new_chat_opens_side_by_side_with_no_chat_open() {
    for (groups, expected) in [
        (1, "a.rs | New chat"),
        (2, "a.rs | b.rs New chat"),
        (3, "a.rs | (c.rs / b.rs New chat)"),
    ] {
        let folder = Folder::new();
        let mut app = with_groups(&folder, groups);
        close_chats(&mut app);
        let file = |name| TabKey::File(folder.0.join(name));
        // The other group is the one that had the focus before.
        for name in ["c.rs", "b.rs", "a.rs"] {
            if let Some(tab) = app.active_layout().unwrap().find(&file(name)) {
                app.show_tab(tab);
            }
        }

        pick_new_chat_beside(&mut app);
        assert_eq!(shape(&app), expected);
        assert_eq!(fronts(&app).1, "New chat");
    }
}

#[test]
fn the_blank_chat_a_worktree_keeps_opens_side_by_side_too() {
    let folder = Folder::new();
    let mut app = app(&folder);
    close_chats(&mut app);
    app.conv.workspaces[0].sessions = vec![OxiApp::blank_session("New chat")];
    app.conv.workspaces[0].active = 0;
    app.layout_chats_changed(0);
    open(&mut app, &folder, "a.rs");

    pick_new_chat_beside(&mut app);

    assert_eq!(shape(&app), "a.rs | New chat");
    assert_eq!(app.conv.workspaces[0].sessions.len(), 1);
}

#[test]
fn a_new_chat_side_by_side_fills_the_landing_view() {
    let folder = Folder::new();
    let mut app = app(&folder);
    close_chats(&mut app);

    pick_new_chat_beside(&mut app);

    assert_eq!(shape(&app), "New chat");
}

#[test]
fn move_to_other_group_goes_to_the_other_group() {
    for (groups, expected) in [
        (2, "One Two | b.rs a.rs"),
        (3, "One Two | (c.rs / b.rs a.rs)"),
    ] {
        let folder = Folder::new();
        let mut app = with_groups(&folder, groups);
        let a = TabKey::File(folder.0.join("a.rs"));
        let a = app.active_layout().unwrap().find(&a).unwrap();
        app.apply_layout(0, Command::MoveToOther(a));
        assert_eq!(shape(&app), expected);
    }
}

#[test]
fn a_chat_open_in_another_group_is_not_opened_in_split_view() {
    let folder = Folder::new();
    let mut app = with_groups(&folder, 3);
    app.open_chat_beside(app.session_key(0, 1));
    let before = (shape(&app), fronts(&app));

    app.open_chat_beside(app.session_key(0, 1));

    assert_eq!((shape(&app), fronts(&app)), before);
}

#[test]
fn what_a_chat_points_at_stays_out_of_its_group_while_another_has_the_focus() {
    let (_outside, notes) = outside();
    type Action<'a> = &'a dyn Fn(&mut OxiApp);
    let actions: [(&str, Action); 5] = [
        ("n.rs", &|app| click_link(app, "n.rs")),
        ("page", &|app| click_link(app, PDF)),
        ("notes.md", &|app| click_link(app, &notes)),
        ("n.rs-diff", &|app| click_changed_file(app, "n.rs")),
        ("terminal", &open_in_terminal),
    ];
    for (what, run) in actions {
        let folder = Folder::new();
        let mut app = with_groups(&folder, 3);
        let c = TabKey::File(folder.0.join("c.rs"));
        let c = app.active_layout().unwrap().find(&c).unwrap();
        app.show_tab(c);
        assert_eq!(app.current_chat_key(), Some(app.session_key(0, 0)));

        run(&mut app);

        assert_eq!(
            shape(&app),
            format!("One Two a.rs | (c.rs {what} / b.rs)"),
            "{what}"
        );
    }
}
