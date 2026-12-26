//! Pages across closing and reopening a tab, a restart, and the engine stopping under them.

use super::*;
use crate::app::layouts::Layouts;

const REFUSED: &str = "http://localhost:3000/refused";

/// A folder for one test's `layout.json` and session files.
fn scratch(name: &str) -> PathBuf {
    let dir = crate::app_dirs::test_root().join(format!("browser-restore-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// oxi started with the `layout.json` in `dir`.
fn launch(dir: &Path) -> (OxiApp, FakeChromium) {
    let (mut app, fake) = app();
    for (wi, workspace) in app.conv.workspaces.iter_mut().enumerate() {
        for (i, session) in workspace.sessions.iter_mut().enumerate() {
            // Restoring drops the tabs of chats whose file is gone.
            let file = dir.join(format!("{wi}-{i}.jsonl"));
            std::fs::write(&file, "").unwrap();
            session.session_file = Some(file.to_string_lossy().into_owned());
        }
    }
    app.layouts = Layouts::load_from(dir.join("layout.json"));
    app.restore_layouts();
    (app, fake)
}

/// oxi restarted with one browser tab at `url`, called "My app", behind the chats.
fn restarted_with(name: &str, url: &str) -> (OxiApp, FakeChromium, TabId) {
    let dir = scratch(name);
    let (mut app, _fake) = launch(&dir);
    let chat = app.active_layout().unwrap().groups()[0];
    let chat = app.active_layout().unwrap().group(chat).unwrap().tabs()[0];
    app.open_browser_url(url);
    let tab = app.browser_tab_in_front().unwrap();
    let root = app.layout_root(0);
    app.layouts
        .store
        .set_browser_page(&root, tab, Some(url.to_owned()), Some("My app".to_owned()));
    app.show_tab(chat);
    app.layouts.changed();
    app.flush_layout_json();
    drop(app);
    let (app, fake) = launch(&dir);
    (app, fake, tab)
}

fn show(harness: &mut Harness<'_, OxiApp>, tab: TabId) {
    harness.state_mut().show_tab(tab);
    harness.run_steps(2);
}

fn first_chat(app: &OxiApp) -> TabId {
    app.strip_tabs(0).unwrap()[0].tab()
}

fn error_of(app: &OxiApp, tab: TabId) -> Option<String> {
    let entry = app.browser_tabs.tab(&app.layout_root(0), tab)?;
    let page = entry.link.page();
    let loading = page.and_then(|page| app.browser_tabs.engine.page_snapshot(page)?.last_error);
    loading.or(entry.error.clone())
}

/// Opens Settings, runs `change` there, and leaves Settings again.
fn in_settings(harness: &mut Harness<'_, OxiApp>, change: impl FnOnce(&mut OxiApp)) {
    harness.state_mut().conv.settings_page.open = true;
    harness.run_steps(2);
    change(harness.state_mut());
    harness.run_steps(3);
}

#[test]
fn a_pages_address_and_title_are_saved_as_they_change() {
    let dir = scratch("saved");
    let (mut app, _fake) = launch(&dir);
    let tab = open(&mut app, PAGE);
    let title = |app: &OxiApp| app.browser_tab_title(0, tab);
    wait(&mut app, "the title", |app| {
        title(app) == format!("Title of {PAGE}")
    });
    app.flush_layout_json();

    let root = app.layout_root(0);
    app.load_in_tab(&root, tab, OTHER);
    wait(&mut app, "the new title", |app| {
        title(app) == format!("Title of {OTHER}")
    });
    // The usual debounce writes it: nothing here asks for a save.
    let path = dir.join("layout.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&path).unwrap().contains(OTHER) {
        assert!(Instant::now() < deadline, "never saved");
        app.poll_layout_json(&egui::Context::default());
        std::thread::sleep(Duration::from_millis(20));
    }
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains(&format!("Title of {OTHER}")), "{saved}");
}

#[test]
fn a_restored_page_starts_when_its_tab_is_first_shown() {
    let (app, fake, tab) = restarted_with("shown", PAGE);
    let mut harness = render(app);
    harness.run_steps(5);
    harness.get_by_label("Close My app");
    assert_eq!(fake.launches(), 0, "nothing starts for a tab nobody sees");

    show(&mut harness, tab);
    // It keeps its title until the page has one, which may be there already.
    step_until(&mut harness, "the page's title", |app| {
        let title = app.browser_tab_title(0, tab);
        let loaded = title == format!("Title of {PAGE}");
        assert!(loaded || title == "My app", "{title}");
        loaded
    });
    assert_eq!(fake.launches(), 1);

    // Showing it again is not a new page.
    let page = page_of(harness.state(), tab);
    let chat = first_chat(harness.state());
    show(&mut harness, chat);
    show(&mut harness, tab);
    assert_eq!(page_of(harness.state(), tab), page);
    assert_eq!(fake.target_ids().len(), 1);
}

#[test]
fn a_restored_page_can_start_without_being_shown() {
    let (mut app, fake, tab) = restarted_with("woken", PAGE);
    let root = app.layout_root(0);
    app.wake_page(&root, tab);
    app.wake_page(&root, tab);
    wait(&mut app, "the page", |app| page_of(app, tab).is_some());
    app.wake_page(&root, tab);
    wait(&mut app, "its title", |app| {
        app.browser_tab_title(0, tab) == format!("Title of {PAGE}")
    });
    assert_eq!(fake.target_ids().len(), 1, "one page, however often asked");
    assert_eq!(app.browser_tab_in_front(), None);

    app.new_browser_tab();
    let empty = app.browser_tab_in_front().unwrap();
    app.wake_page(&root, empty);
    app.sync_browser_tabs(&egui::Context::default());
    assert!(app.browser_tabs.tab(&root, empty).unwrap().link.is_none());
}

#[test]
fn a_restored_page_that_cannot_load_says_why_and_reload_tries_again() {
    let (app, fake, tab) = restarted_with("refused", REFUSED);
    let mut harness = render(app);
    show(&mut harness, tab);
    let refused = |app: &OxiApp| {
        error_of(app, tab).is_some_and(|error| error.contains("ERR_CONNECTION_REFUSED"))
    };
    step_until(&mut harness, "the error", refused);
    harness.get_by_label_contains("ERR_CONNECTION_REFUSED");
    // Not the title of the browser's error page.
    harness.get_by_label("Close My app");

    let navigations = |fake: &FakeChromium| fake.navigations(&fake.showing(REFUSED));
    let before = navigations(&fake);
    harness.get_by_label("Reload").click();
    harness.run_steps(2);
    step_until(&mut harness, "the second try", |app| {
        navigations(&fake) > before && refused(app)
    });
    harness.get_by_label("Close My app");

    fake.accept_refused();
    harness.get_by_label("Reload").click();
    harness.run_steps(2);
    step_until(&mut harness, "the page", |app| {
        error_of(app, tab).is_none()
            && app.browser_tab_title(0, tab) == format!("Title of {REFUSED}")
    });
}

#[test]
fn reopening_a_closed_page_loads_its_last_address_where_it_was() {
    let (mut app, fake) = app();
    let tab = open(&mut app, PAGE);
    let last = open(&mut app, "http://localhost:3000/last");
    let root = app.layout_root(0);
    app.load_in_tab(&root, tab, OTHER);
    wait(&mut app, "the other address", |app| {
        app.browser_tab_title(0, tab) == format!("Title of {OTHER}")
    });
    let closed = page_of(&app, tab);
    app.request_close_tab(tab);
    wait(&mut app, "the page's end", |_| fake.target_ids().len() == 1);

    app.reopen_closed_tab();
    let back = app.browser_tab_in_front().expect("in front");
    wait(&mut app, "the new page", |app| page_of(app, back).is_some());
    let order: Vec<TabId> = app.strip_tabs(0).unwrap().iter().map(|t| t.tab()).collect();
    assert_eq!(order[2..], [back, last]);
    assert_ne!(page_of(&app, back), closed);
    wait(&mut app, "its address", |app| {
        app.browser_tab_title(0, back) == format!("Title of {OTHER}")
    });
    fake.showing(OTHER);
}

#[test]
fn removing_a_worktree_ends_its_pages_without_asking() {
    let (mut app, fake) = app();
    open(&mut app, PAGE);
    app.select_workspace(1);
    let kept = open(&mut app, OTHER);
    assert!(
        app.removal_stops(0, None).is_empty(),
        "nothing to ask about"
    );

    app.remove_workspace(0);
    wait(&mut app, "the page's end", |_| fake.target_ids().len() == 1);
    fake.showing(OTHER);
    assert!(page_of(&app, kept).is_some());
}

#[test]
fn resetting_the_profile_keeps_the_tabs_and_loads_each_when_next_shown() {
    let (mut app, fake) = app();
    let hidden = open(&mut app, OTHER);
    let shown = open(&mut app, PAGE);
    app.pin_tab(0, hidden, true);
    let mut harness = render(app);

    in_settings(&mut harness, |app| {
        app.browser_tabs.engine().reset_profile().unwrap();
    });
    assert!(harness.state().browser_tabs.engine().pages().is_empty());
    assert!(fake.has_quit());
    assert_eq!(groups(harness.state(), 0)[0].len(), 4);
    assert_eq!(fake.launches(), 1, "nothing loads behind Settings");

    harness.state_mut().conv.settings_page.open = false;
    step_until(&mut harness, "the shown page", |app| {
        page_of(app, shown).is_some()
    });
    assert_eq!(error_of(harness.state(), shown), None);
    assert_eq!(page_of(harness.state(), hidden), None);
    show(&mut harness, hidden);
    step_until(&mut harness, "the hidden page", |app| {
        page_of(app, hidden).is_some()
    });
}

#[test]
fn a_crash_keeps_the_tabs_and_never_starts_the_browser_again_by_itself() {
    let (mut app, fake) = app();
    let hidden = open(&mut app, OTHER);
    let shown = open(&mut app, PAGE);
    let mut harness = render(app);

    fake.crash();
    step_until(&mut harness, "the news", |app| {
        page_of(app, shown).is_none() && page_of(app, hidden).is_none()
    });
    harness.run_steps(20);
    assert_eq!(
        fake.launches(),
        1,
        "a page that crashes it would do so again"
    );
    harness.get_by_label_contains("The browser stopped");
    assert_eq!(groups(harness.state(), 0)[0].len(), 4);

    show(&mut harness, hidden);
    step_until(&mut harness, "the hidden page", |app| {
        page_of(app, hidden).is_some()
    });
    assert_eq!(page_of(harness.state(), shown), None);
    show(&mut harness, shown);
    step_until(&mut harness, "the page that was shown", |app| {
        page_of(app, shown).is_some()
    });
    assert_eq!(error_of(harness.state(), shown), None);

    fake.crash();
    step_until(&mut harness, "the news", |app| {
        page_of(app, shown).is_none()
    });
    harness.get_by_label("Reload").click();
    harness.run_steps(2);
    step_until(&mut harness, "the reloaded page", |app| {
        page_of(app, shown).is_some()
    });
}

/// Switches to `tab` as chat `me`, by the name `browser_tabs` lists it under, and checks that
/// its page loads behind `front` and is the one the chat's next calls act on.
#[track_caller]
fn agent_switches(app: &mut OxiApp, me: &ChatIdentity, tab: TabId, front: TabId) {
    let name = format!("tab-{}", tab.number());
    let listed = call(app, Some(me), tools::TABS, json!({})).unwrap();
    assert!(listed.contains(&name), "{listed}");
    let error = call(app, Some(me), tools::SNAPSHOT, json!({})).unwrap_err();
    assert!(error.contains("no current page"), "{error}");
    assert_eq!(page_of(app, tab), None, "listing it doesn't load it");

    let switch = json!({"action": "switch", "tab_id": name});
    let snap = call(app, Some(me), tools::TABS, switch).unwrap();
    assert!(snap.contains(PAGE), "{snap}");
    let page = page_of(app, tab).expect("its page");
    let snap = call(app, Some(me), tools::SNAPSHOT, json!({})).unwrap();
    assert!(snap.contains(PAGE), "{snap}");
    navigate(app, me, OTHER);
    assert_eq!(page_of(app, tab), Some(page), "the same page");
    let root = app.layout_root(0);
    assert_eq!(app.browser_tab_url(&root, tab).as_deref(), Some(OTHER));
    assert_eq!(app.front_tab().map(|(tab, _)| tab), Some(front));
}

#[test]
fn after_a_restart_an_agent_switches_to_a_restored_tab_and_works_in_it() {
    let (mut app, fake, tab) = restarted_with("agent", PAGE);
    let (me, front) = (chat(&app, 0, 0), first_chat(&app));
    assert_eq!(app.front_tab().map(|(tab, _)| tab), Some(front));
    agent_switches(&mut app, &me, tab, front);
    assert_eq!(fake.target_ids().len(), 1);
}

#[test]
fn after_a_crash_an_agent_has_no_page_until_it_switches_to_the_tab() {
    let (mut app, fake) = app();
    let front = first_chat(&app);
    app.show_tab(front);
    let me = chat(&app, 0, 0);
    navigate(&mut app, &me, PAGE);
    let tab = app.strip_tabs(0).unwrap()[2].tab();
    fake.crash();
    wait(&mut app, "the news", |app| page_of(app, tab).is_none());
    assert!(error_of(&app, tab).is_some());

    agent_switches(&mut app, &me, tab, front);
    assert_eq!(fake.launches(), 2);
    assert_eq!(error_of(&app, tab), None);
}

#[test]
fn after_a_profile_reset_a_chats_navigation_opens_a_page_it_owns() {
    let (mut app, fake) = app();
    let me = chat(&app, 0, 0);
    navigate(&mut app, &me, PAGE);
    app.browser_tabs.engine().reset_profile().unwrap();

    // Even before the app has drawn a frame, its page is not the one that ended.
    navigate(&mut app, &me, OTHER);
    assert_eq!(groups(&app, 0)[0].len(), 4, "the old tab stays");
    assert_eq!(fake.target_ids().len(), 1);
    call(&mut app, Some(&me), tools::TABS, json!({"action": "close"})).unwrap();
    wait(&mut app, "the tab's end", |app| {
        groups(app, 0)[0].len() == 3
    });
}

#[test]
fn an_agent_hears_why_a_restored_page_cannot_start() {
    let (mut app, _fake, tab) = restarted_with("agent-fails", PAGE);
    let me = chat(&app, 0, 0);
    app.browser_tabs.engine().quit();
    let switch = json!({"action": "switch", "tab_id": format!("tab-{}", tab.number())});
    let error = call(&mut app, Some(&me), tools::TABS, switch).unwrap_err();
    assert!(error.contains("oxi is quitting"), "{error}");
}

fn typing_in_page(harness: &Harness<'_, OxiApp>, tab: TabId) -> bool {
    let at = (harness.state().layout_root(0), tab);
    harness.ctx.memory(|m| m.focused()) == Some(crate::app::browser_tabs::keys::page_widget(&at))
}

#[test]
fn a_tab_keeps_the_keyboard_while_its_page_opens_and_after_the_engine_stops() {
    let (app, fake, tab) = restarted_with("keyboard", PAGE);
    let mut harness = render(app);
    let show_focused = |harness: &mut Harness<'_, OxiApp>| {
        harness.state_mut().show_browser_tab(tab);
        assert!(harness.state_mut().focus_browser_tab_in_front());
        harness.run_steps(1);
    };
    show_focused(&mut harness);
    assert_eq!(page_of(harness.state(), tab), None, "still opening");
    assert!(typing_in_page(&harness, tab));
    step_until(&mut harness, "the page", |app| page_of(app, tab).is_some());
    assert!(typing_in_page(&harness, tab));

    fake.crash();
    step_until(&mut harness, "the news", |app| page_of(app, tab).is_none());
    harness.run_steps(3);
    assert!(typing_in_page(&harness, tab));
    harness.event(egui::Event::Text("lost".into()));
    harness.run_steps(1);
    assert_eq!(harness.state().current_composer().input, "");

    // As when an agent switches to it. (A click on Reload takes the keyboard, on any page.)
    let root = harness.state().layout_root(0);
    harness.state_mut().wake_page(&root, tab);
    step_until(&mut harness, "the page again", |app| {
        page_of(app, tab).is_some()
    });
    harness.event(egui::Event::Text("typed".into()));
    step_until(&mut harness, "the text", |_| {
        fake.typed(&fake.showing(PAGE)) == "typed"
    });
}
