//! Every kind of tab in groups of any size, two of each at once: chats, terminals, files, diffs
//! and web pages.

use eframe::egui::{self, Key, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{By, Queryable as _};

use crate::app::add_to_chat::tests::shortcut::whole_window;
use crate::app::add_to_chat::tests::{Folder, app, click_at, open_terminal};
use crate::app::browser_tabs::BrowserTabs;
use crate::app::browser_tabs::tests::open as open_page;
use crate::app::layout::{Command, DiffSource, GroupId, Place, Side, TabId, TabKey};
use crate::app::{OxiApp, PendingApproval};
use crate::browser::fake_chromium::FakeChromium;
use crate::model::ChatMessage;
use crate::terminal::test_support::{echoing, shown, wait_for};

use super::drop_tests::{hold_from, let_go};
use super::editor_tests::CMD;

type Window = Harness<'static, OxiApp>;

const PAGES: [&str; 2] = ["http://localhost:3000/", "http://localhost:3000/other"];

/// Two tabs of each kind in one group, One in front.
struct Tabs {
    app: OxiApp,
    folder: Folder,
    pages: FakeChromium,
    chats: [TabId; 2],
    terminals: [TabId; 2],
    files: [TabId; 2],
    diffs: [TabId; 2],
    web: [TabId; 2],
}

fn tabs() -> Tabs {
    let folder = Folder::new();
    std::fs::write(folder.0.join("b.rs"), "let b = 1;\n").unwrap();
    let mut app = app(&folder);
    let (pages, engine) = crate::runtime::runtime()
        .unwrap()
        .block_on(FakeChromium::start());
    app.browser_tabs = BrowserTabs::new(engine);
    for (session, topic) in app.conv.workspaces[0]
        .sessions
        .iter_mut()
        .zip(["one", "two"])
    {
        // More than fits in a small group.
        for answer in ["first", "second", "third", "last"] {
            let question = format!("another question about {topic}");
            session.messages.push(ChatMessage::user(&question, &[]));
            let mut reply = ChatMessage::streaming_assistant(None);
            reply.append_answer(&format!("the {answer} answer about {topic}"));
            reply.finish_streaming();
            session.messages.push(reply);
        }
    }
    let chats = [0, 1].map(|si| app.chat_tab_of(0, si).unwrap());
    let terminals = ["first", "second"].map(|text| open_terminal(&mut app, echoing(text)));
    let mut file = |name: &str, source: Option<DiffSource>| {
        let path = folder.0.join(name);
        let key = match source {
            Some(source) => TabKey::Diff { path, source },
            None => TabKey::File(path),
        };
        let place = Place::Active;
        app.apply_layout(0, Command::Open { key, place });
        app.refollow_file_tabs();
        app.front_tab().unwrap().0
    };
    let files = ["a.rs", "b.rs"].map(|name| file(name, None));
    let diffs = ["a.rs", "b.rs"].map(|name| file(name, Some(DiffSource::Unsaved)));
    let web = PAGES.map(|url| open_page(&mut app, url));
    app.select_session_in_workspace(0, 0);
    Tabs {
        app,
        folder,
        pages,
        chats,
        terminals,
        files,
        diffs,
        web,
    }
}

/// Gives `tab` a group of its own on `side` of `beside`'s.
fn split(app: &mut OxiApp, tab: TabId, beside: TabId, side: Side) {
    let group = app.active_layout().unwrap().group_of(beside).unwrap();
    app.apply_layout(0, Command::SplitGroup { tab, group, side });
    app.refollow_file_tabs();
}

/// Brings `tab` to the front. Returns its group, which has the focus then.
fn focus(window: &mut Window, tab: TabId) -> GroupId {
    window.state_mut().show_tab(tab);
    window.run_steps(4);
    window.state().active_layout().unwrap().active_group()
}

#[test]
fn two_of_each_kind_are_drawn_and_take_the_keys_at_once() {
    let Tabs {
        mut app,
        folder: _folder,
        pages,
        chats,
        terminals,
        files,
        diffs,
        web,
    } = tabs();
    // Five columns, each with one kind above another.
    let columns = [
        (chats[0], terminals[0]),
        (files[0], chats[1]),
        (terminals[1], diffs[1]),
        (web[0], files[1]),
        (diffs[0], web[1]),
    ];
    for column in columns.windows(2) {
        split(&mut app, column[1].0, column[0].0, Side::Right);
    }
    for (above, below) in columns {
        split(&mut app, below, above, Side::Bottom);
    }
    assert_eq!(app.shown_groups().len(), 10);
    let row = app.active_layout().unwrap().tree().split_id().unwrap();
    app.apply_layout(0, Command::EvenOut(row));
    let mut window = whole_window(app);
    window.set_size(vec2(1600.0, 900.0));
    window.run_steps(6);

    // Each group shows its own.
    let in_group = |window: &Window, tab: TabId, shown: egui::Rect| {
        let layout = window.state().active_layout().unwrap();
        let group = layout.group_of(tab).unwrap();
        let groups = window.state().arrangement().groups;
        let (_, rect) = groups.iter().find(|(g, _)| *g == group).unwrap();
        rect.contains_rect(shown)
    };
    for (chat, topic) in chats.iter().zip(["one", "two"]) {
        let answer = format!("the last answer about {topic}");
        let shown = window.get_by_label(&answer).rect();
        assert!(in_group(&window, *chat, shown), "{topic}");
    }
    let texts = window.query_all_by_role(egui::accesskit::Role::MultilineTextInput);
    // Where each starts: a long line goes on past the group's edge.
    let start = |rect: egui::Rect| egui::Rect::from_min_size(rect.min, vec2(10.0, 10.0));
    let texts: Vec<egui::Rect> = texts.map(|node| start(node.rect())).collect();
    for tab in [files, diffs].concat() {
        let in_it = texts.iter().filter(|rect| in_group(&window, tab, **rect));
        assert_eq!(in_it.count(), 1, "{tab:?}");
    }
    let shown: Vec<egui::Rect> = window
        .query_all_by_label("Web page")
        .map(|n| n.rect())
        .collect();
    for tab in web {
        assert!(
            shown.iter().any(|rect| in_group(&window, tab, *rect)),
            "{tab:?}"
        );
    }

    // And takes what is typed while it has the focus.
    let tabs = [chats, terminals, files, diffs, web].concat();
    let keys = [
        Key::C,
        Key::D,
        Key::E,
        Key::F,
        Key::G,
        Key::H,
        Key::I,
        Key::J,
        Key::K,
        Key::L,
    ];
    for (tab, key) in tabs.iter().zip(keys) {
        focus(&mut window, *tab);
        window.key_down(key);
        window.event(egui::Event::Text(key.name().to_lowercase()));
        window.key_up(key);
        window.run_steps(3);
    }
    for (chat, draft) in chats.iter().zip(["c", "d"]) {
        focus(&mut window, *chat);
        assert_eq!(window.state().conv.composer.input, draft);
    }
    let app = window.state();
    let root = app.layout_root(0);
    for (terminal, text) in terminals.iter().zip(["firste", "secondf"]) {
        wait_for(app.terminal_tabs.session(&root, *terminal).unwrap(), text);
    }
    for (name, typed) in [("a.rs", ["g", "i"]), ("b.rs", ["h", "j"])] {
        let mut documents = app.conv.editor.documents.iter();
        let text = &documents.find(|d| d.path.ends_with(name)).unwrap().content;
        assert!(typed.iter().all(|letter| text.contains(letter)), "{text}");
    }
    let typed = PAGES.map(|url| pages.showing(url));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while typed.each_ref().map(|page| pages.typed(page)) != ["k", "l"] {
        assert!(std::time::Instant::now() < deadline, "the pages' letters");
        std::thread::sleep(std::time::Duration::from_millis(5));
        window.run_steps(1);
    }
}

#[test]
fn a_tab_can_be_dropped_over_every_kind_and_its_program_or_page_does_not_notice() {
    let Tabs {
        mut app,
        folder: _folder,
        pages,
        chats,
        files,
        diffs,
        web,
        ..
    } = tabs();
    // A program that wants to know of every move and click of the mouse.
    let mouse = echoing("\\033[?1003h\\033[?1006h\\nmouse");
    let mouse = open_terminal(&mut app, mouse);
    let mut window = whole_window(app);
    window.set_size(vec2(2000.0, 1100.0));
    for over in [mouse, web[0], files[0], diffs[0]] {
        split(window.state_mut(), over, chats[0], Side::Right);
        window.state_mut().show_tab(over);
        window.state_mut().show_tab(chats[0]);
        window.run_steps(6);
        let rect_of = |window: &Window, tab: TabId| {
            let group = window.state().active_layout().unwrap().group_of(tab);
            let groups = window.state().arrangement().groups.into_iter();
            let mut found = groups.filter(|(g, _)| Some(*g) == group);
            found.next().unwrap().1
        };
        let before = rect_of(&window, over);
        let onto = before.center_bottom() - vec2(0.0, 60.0);

        let from = window.get_by_label("Two").rect().center();
        hold_from(&mut window, from, onto);
        let_go(&mut window, onto);

        let half = before.with_min_y(rect_of(&window, chats[1]).top());
        assert_eq!(rect_of(&window, chats[1]), half, "over {over:?}");
        assert!(half.top() > before.center().y - 1.0, "over {over:?}");
        assert_eq!(rect_of(&window, over).left_top(), before.left_top());
        assert_eq!(window.state().front_tab().unwrap().0, chats[1]);
        // All in one group again, Two at the start of the strip.
        let app = window.state_mut();
        app.merge_groups();
        let (tab, index) = (chats[1], 0);
        app.apply_layout(0, Command::Reorder { tab, index });
    }
    let app = window.state();
    let mouse = app.terminal_tabs.session(&app.layout_root(0), mouse);
    // Time for what it would echo.
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(shown(mouse.unwrap()).trim(), "mouse");
    let sent = pages.input(&pages.showing(PAGES[0]));
    assert!(sent.is_empty(), "{sent:?}");
}

#[test]
fn a_program_does_not_notice_a_tab_drag_called_off_over_it_until_the_button_is_up() {
    let Tabs {
        mut app,
        folder: _folder,
        chats,
        ..
    } = tabs();
    let mouse = echoing("\\033[?1003h\\033[?1006h\\nmouse");
    let mouse = open_terminal(&mut app, mouse);
    split(&mut app, mouse, chats[0], Side::Right);
    app.show_tab(chats[0]);
    let mut window = whole_window(app);
    window.set_size(vec2(2000.0, 1100.0));
    window.run_steps(6);
    let said = |window: &Window| {
        // Time for what it would echo.
        std::thread::sleep(std::time::Duration::from_millis(200));
        let app = window.state();
        let session = app.terminal_tabs.session(&app.layout_root(0), mouse);
        shown(session.unwrap()).trim().to_owned()
    };
    let over = window.state().arrangement().groups[1].1.center();
    let from = window.get_by_label("Two").rect().center();
    hold_from(&mut window, from, over);

    window.key_press(Key::Escape);
    window.run_steps(1);
    window.hover_at(over + vec2(50.0, 50.0));
    window.run_steps(2);
    let_go(&mut window, over + vec2(50.0, 50.0));
    assert_eq!(said(&window), "mouse");

    // The next moves are its own.
    window.hover_at(over);
    window.run_steps(2);
    assert!(said(&window).contains("[<35;"), "{}", said(&window));
}

#[test]
fn a_tab_of_any_kind_dropped_on_an_edge_is_in_front_and_takes_the_keys() {
    let Tabs {
        app,
        folder: _folder,
        pages,
        chats,
        terminals,
        files,
        diffs,
        web,
    } = tabs();
    let mut window = whole_window(app);
    window.set_size(vec2(2000.0, 1100.0));
    window.run_steps(4);
    let dragged = [
        (chats[1], "Two", Key::C),
        (terminals[1], "build", Key::D),
        (files[1], "b.rs", Key::E),
        (diffs[0], "a.rs (unsaved vs disk)", Key::F),
        (web[1], PAGES[1], Key::G),
    ];
    for (tab, label, key) in dragged {
        // As the strip has it by now: a terminal's program and a page's title come in later.
        let labels = [
            label.to_owned(),
            format!("{label}, program running"),
            format!("Title of {label}"),
        ];
        let named = By::new().predicate(move |node| {
            let label = node.label();
            label.is_some_and(|label| labels.contains(&label))
        });
        // The first terminal is called the same.
        let from = window.query_all(named).last().unwrap().rect().center();
        let whole = window.state().arrangement().groups[0].1;
        let onto = whole.right_center() - vec2(60.0, 0.0);
        hold_from(&mut window, from, onto);
        let_go(&mut window, onto);

        let layout = window.state().active_layout().unwrap();
        assert_eq!(layout.groups().len(), 2, "{label}");
        let new = layout.groups()[1];
        assert_eq!(layout.group(new).unwrap().tabs(), [tab], "{label}");
        assert_eq!(layout.active_group(), new, "{label}");
        window.key_down(key);
        window.event(egui::Event::Text(key.name().to_lowercase()));
        window.key_up(key);
        window.run_steps(3);
        if tab == chats[1] {
            assert_eq!(window.state().conv.composer.input, "c");
        }
        window.state_mut().merge_groups();
        window.state_mut().show_tab(chats[0]);
        window.run_steps(4);
    }
    let app = window.state();
    let root = app.layout_root(0);
    wait_for(
        app.terminal_tabs.session(&root, terminals[1]).unwrap(),
        "secondd",
    );
    for (name, typed) in [("b.rs", "e"), ("a.rs", "f")] {
        let mut documents = app.conv.editor.documents.iter();
        let text = &documents.find(|d| d.path.ends_with(name)).unwrap().content;
        assert!(text.contains(typed), "{name}: {text}");
    }
    let typed = pages.showing(PAGES[1]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while pages.typed(&typed) != "g" {
        assert!(std::time::Instant::now() < deadline, "the page's letter");
        std::thread::sleep(std::time::Duration::from_millis(5));
        window.run_steps(1);
    }
}

/// `tabs` in a row, a column, a grid, and one beside three in a column.
fn shapes(app: &mut OxiApp, [a, b, c, d]: [TabId; 4], shape: usize) {
    let (right, bottom) = (Side::Right, Side::Bottom);
    let steps = match shape {
        0 => [(b, a, right), (c, b, right), (d, c, right)],
        1 => [(b, a, bottom), (c, b, bottom), (d, c, bottom)],
        // In reading order, as the others.
        2 => [(c, a, right), (b, a, bottom), (d, c, bottom)],
        _ => [(b, a, right), (c, b, bottom), (d, c, bottom)],
    };
    for (tab, beside, side) in steps {
        split(app, tab, beside, side);
    }
}

/// Resizes the window so that the centre is this large.
fn set_centre(window: &mut Window, size: egui::Vec2) {
    window.run_steps(1);
    let mut centre = egui::Rect::NOTHING;
    for (_, rect) in window.state().arrangement().groups {
        centre = centre.union(rect);
    }
    let around = window.ctx.content_rect().size() - centre.size();
    window.set_size(size + around);
    window.run_steps(4);
}

/// Web pages, and what floats over a chat, are in their groups, below the strip, and a group's
/// content leaves its strip alone: a press there focuses the group.
fn stay_in_their_groups(window: &mut Window, focused: GroupId) {
    let groups = window.state().arrangement().groups;
    let below_strip = |rect: egui::Rect| {
        let top = rect.top() + crate::ui::window_chrome::TITLEBAR_H;
        rect.with_min_y(top.min(rect.bottom()))
    };
    let pages = window
        .query_all_by_label("Web page")
        .map(|page| page.rect());
    // Without any room a page isn't shown.
    let mut inside: Vec<egui::Rect> = pages.filter(|page| page.is_positive()).collect();
    window.ctx.memory(|memory| {
        let layers = memory.areas().visible_layer_ids().into_iter();
        let floating = layers.filter(|layer| layer.order == egui::Order::Foreground);
        inside.extend(floating.filter_map(|layer| memory.area_rect(layer.id)));
    });
    for rect in inside {
        let mut bodies = groups.iter().map(|(_, group)| below_strip(*group));
        assert!(
            bodies.any(|body| body.contains_rect(rect)),
            "{rect:?} in {groups:?}"
        );
    }
    let top = groups[0].1.top();
    for (group, rect) in &groups {
        let tab = rect.left_top() + vec2(20.0, 19.0);
        // Where the window's buttons aren't, and there is room for a tab.
        if *group == focused || rect.top() == top || !rect.shrink(1.0).contains(tab) {
            continue;
        }
        click_at(window, tab, egui::PointerButton::Primary);
        let app = window.state_mut();
        let layout = app.active_layout().unwrap();
        assert_eq!(layout.active_group(), *group, "at {tab:?} in {rect:?}");
    }
}

#[test]
fn every_kind_survives_any_size_and_stays_in_its_group() {
    for shape in 0..4 {
        let Tabs {
            mut app,
            folder: _folder,
            pages: _pages,
            chats,
            terminals,
            files,
            diffs,
            web,
        } = tabs();
        let fours = [
            [chats[0], chats[1], terminals[0], files[0]],
            [web[0], diffs[1], chats[1], terminals[1]],
            [files[1], web[1], diffs[0], chats[0]],
        ];
        // The rest are behind the first of the four.
        shapes(&mut app, fours[0], shape);
        let mut window = whole_window(app);
        for four in fours {
            for (at, tab) in four.into_iter().enumerate() {
                let group = window.state().shown_groups()[at];
                let index = usize::MAX;
                let command = Command::Move { tab, group, index };
                window.state_mut().apply_layout(0, command);
                window.state_mut().show_tab(tab);
            }
            assert_eq!(window.state().shown_groups().len(), 4);
            for size in [
                (1100.0, 700.0),
                (500.0, 330.0),
                (200.0, 200.0),
                (640.0, 160.0),
            ] {
                set_centre(&mut window, size.into());
                for tab in four {
                    let focused = focus(&mut window, tab);
                    stay_in_their_groups(&mut window, focused);
                }
            }
            // Even here nothing panics.
            window.set_size(vec2(60.0, 60.0));
            for tab in four {
                focus(&mut window, tab);
            }
        }
    }
}

#[test]
fn previews_images_patches_and_open_bars_stay_in_their_group_at_any_size() {
    for shape in 0..4 {
        let Tabs {
            mut app,
            folder,
            pages: _pages,
            chats,
            terminals,
            files,
            web,
            ..
        } = tabs();
        std::fs::write(
            folder.0.join("notes.md"),
            "# Title\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
        )
        .unwrap();
        let image = image::RgbaImage::from_pixel(40, 40, image::Rgba([10, 20, 30, 255]));
        image.save(folder.0.join("pic.png")).unwrap();
        let [notes, picture] = ["notes.md", "pic.png"].map(|name| {
            app.open_editor_file(folder.0.join(name));
            app.front_tab().unwrap().0
        });
        app.open_commit_tab("a1b2c3d4", false);
        let commit = app.front_tab().unwrap().0;
        app.show_tab(chats[1]);
        app.run_state_mut(app.session_key(0, 1)).pending_approval = Some(PendingApproval {
            name: "bash".into(),
            summary: "cargo test --workspace".into(),
            allow_prefix: None,
            elicitation: None,
        });
        shapes(&mut app, [notes, picture, commit, web[0]], shape);
        let mut window = whole_window(app);
        window.set_size(vec2(2400.0, 1200.0));
        focus(&mut window, notes);
        window.get_by_label("Preview").click();
        window.run_steps(3);
        assert!(window.query_by_label("Title").is_some());
        window.get_by_label("Console and errors").click();
        let patch = "commit a1b2c3d4\n\n    The message\n".to_owned();
        window.state_mut().conv.git.diff = Some(("Commit a1b2c3d4".into(), patch));
        window.run_steps(3);
        for fours in [
            [notes, picture, commit, web[0]],
            [chats[1], files[0], terminals[0], chats[0]],
        ] {
            for (at, tab) in fours.into_iter().enumerate() {
                let group = window.state().shown_groups()[at];
                let index = usize::MAX;
                let command = Command::Move { tab, group, index };
                window.state_mut().apply_layout(0, command);
                window.state_mut().show_tab(tab);
                window.run_steps(2);
                // The find bar of those that have one.
                if ![notes, picture, commit].contains(&tab) {
                    window.key_press_modifiers(CMD, Key::F);
                    window.run_steps(2);
                }
            }
            assert_eq!(window.state().shown_groups().len(), 4);
            // An image waits in the composer, once a chat has it.
            let png = std::fs::read(folder.0.join("pic.png")).unwrap();
            let composer = &mut window.state_mut().conv.composer;
            composer.pending_images.push(("image/png".into(), png));
            for size in [
                (1100.0, 700.0),
                (620.0, 420.0),
                (400.0, 330.0),
                (200.0, 200.0),
                (60.0, 60.0),
            ] {
                window.set_size(size.into());
                for tab in fours {
                    let focused = focus(&mut window, tab);
                    stay_in_their_groups(&mut window, focused);
                }
            }
            window.set_size(vec2(1100.0, 700.0));
            window.run_steps(2);
        }
    }
}
