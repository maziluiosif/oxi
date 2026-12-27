//! Which group an agent's page goes to with three of them.

use crate::app::layout::Side;

use super::*;

/// Chat One on the left, and on the right [`PAGE`] above chat Two. Two's group was focused last
/// before One's, which has the focus.
fn three_groups(app: &mut OxiApp) {
    split(app);
    let (one, two) = (
        app.chat_tab_of(0, 0).unwrap(),
        app.chat_tab_of(0, 1).unwrap(),
    );
    let page = open(app, PAGE);
    wait(app, "its title", |app| {
        app.browser_tab_title(0, page) == title(PAGE)
    });
    let group = app.active_layout().unwrap().group_of(two).unwrap();
    let (tab, side) = (page, Side::Top);
    app.apply_layout(0, Command::SplitGroup { tab, group, side });
    app.show_tab(two);
    app.show_tab(one);
    assert_eq!(fronts(app), ["One", &title(PAGE), "Two"]);
}

fn focused(app: &OxiApp) -> Option<TabId> {
    app.front_tab().map(|(tab, _)| tab)
}

#[test]
fn an_agents_page_comes_to_the_front_of_the_group_used_last_beside_its_chats() {
    let (mut app, _fake) = app();
    three_groups(&mut app);
    let one = chat(&app, 0, 0);

    navigate(&mut app, &one, OTHER);

    assert_eq!(fronts(&app), ["One", &title(PAGE), &title(OTHER)]);
    assert_eq!(focused(&app), app.chat_tab_of(0, 0));
}

#[test]
fn an_agents_page_never_covers_its_chat_while_another_group_has_the_focus() {
    let (mut app, _fake) = app();
    three_groups(&mut app);
    // Its group has the focus, but nobody types there.
    app.show_tab(app.chat_tab_of(0, 1).unwrap());
    let one = chat(&app, 0, 0);

    navigate(&mut app, &one, OTHER);

    assert_eq!(fronts(&app), ["One", &title(PAGE), &title(OTHER)]);
}

#[test]
fn while_the_user_works_in_the_other_group_an_agents_page_stays_behind_its_chat() {
    let (mut app, _fake) = app();
    three_groups(&mut app);
    app.show_tab(app.chat_tab_of(0, 1).unwrap());
    app.new_browser_tab();
    let mine = focused(&app);
    let one = chat(&app, 0, 0);

    navigate(&mut app, &one, OTHER);

    // Nor does it go to the third group.
    assert_eq!(fronts(&app), ["One", &title(PAGE), "New Tab"]);
    assert_eq!(groups(&app, 0)[0], ["One", &title(OTHER)]);
    assert_eq!(focused(&app), mine);
}
