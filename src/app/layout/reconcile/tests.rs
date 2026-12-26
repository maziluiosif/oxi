//! Seam 1 for reconcile: build a layout as it may come off disk, reconcile it against a chat
//! list and a probe, then assert on the layout and the effects.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::super::model::{Draft, Group, GroupId, SplitDir, SplitNode, Tab, TabId};
use super::super::tests::assert_invariants;
use super::super::{ChatRef, Effect, Layout, LayoutStore, TabKey};
use super::*;

const ROOT: &str = "/w/proj";

fn root() -> PathBuf {
    PathBuf::from(ROOT)
}

fn session_file(n: u32) -> PathBuf {
    PathBuf::from(format!("/sessions/s{n}.jsonl"))
}

fn chat(n: u32) -> ChatRef {
    ChatRef::SessionFile(session_file(n))
}

fn chat_key(n: u32) -> TabKey {
    TabKey::Chat(chat(n))
}

fn file_path(name: &str) -> PathBuf {
    Path::new(ROOT).join(name)
}

fn file(name: &str) -> TabKey {
    TabKey::File(file_path(name))
}

/// Chat `n`, last changed at `n * 10`, not archived.
fn session(n: u32) -> SessionInfo {
    SessionInfo {
        file: session_file(n),
        modified: u64::from(n) * 10,
        ..SessionInfo::default()
    }
}

fn archived(n: u32) -> SessionInfo {
    SessionInfo {
        archived: true,
        ..session(n)
    }
}

fn owned(n: u32) -> SessionInfo {
    SessionInfo {
        owned: true,
        ..session(n)
    }
}

fn tab(key: TabKey) -> Tab {
    Tab::new(key)
}

/// A browser tab, on the same URL as every other.
fn page() -> Tab {
    Tab {
        url: Some("http://localhost:3000/".into()),
        ..tab(TabKey::Browser)
    }
}

/// A layout as `layout.json` may hold it, built field by field so it can break the invariants:
/// groups left to right, each a list of `(tab id, tab)`. Each group shows its first tab; the
/// first group is active.
fn loaded(groups: Vec<Vec<(u32, Tab)>>) -> Layout {
    let mut layout = Layout {
        root: SplitNode::Leaf(GroupId(100)),
        groups: BTreeMap::new(),
        active_group: GroupId(100),
        focused_before: Vec::new(),
        tabs: BTreeMap::new(),
        next_id: 200,
    };
    let mut leaves = Vec::new();
    for (i, tabs) in groups.into_iter().enumerate() {
        let group = GroupId(100 + i as u32);
        let ids: Vec<TabId> = tabs.iter().map(|(id, _)| TabId(*id)).collect();
        for (id, tab) in tabs {
            layout.tabs.insert(TabId(id), tab);
        }
        layout.groups.insert(
            group,
            Group {
                active: ids.first().copied(),
                tabs: ids,
            },
        );
        leaves.push(group);
    }
    if let [a, b] = leaves[..] {
        layout.root = SplitNode::Split {
            dir: SplitDir::SideBySide,
            ratio: 0.5,
            a: Box::new(SplitNode::Leaf(a)),
            b: Box::new(SplitNode::Leaf(b)),
        };
    }
    layout
}

/// A probe that knows only these answers.
fn probe(answers: &[(PathBuf, Presence)]) -> HashMap<PathBuf, Presence> {
    answers.iter().cloned().collect()
}

/// Reconciles `layout` and checks the invariants hold afterwards.
fn run(layout: &mut Layout, sessions: &[SessionInfo], probe: &dyn Probe) -> Vec<Effect> {
    let effects = reconcile(layout, &root(), sessions, probe);
    assert_invariants(layout);
    effects
}

/// The keys of each group's tabs, left to right.
fn strips(layout: &Layout) -> Vec<Vec<TabKey>> {
    layout
        .groups()
        .into_iter()
        .map(|g| {
            layout
                .group(g)
                .expect("listed group")
                .tabs()
                .iter()
                .map(|t| layout.tab(*t).expect("listed tab").key().clone())
                .collect()
        })
        .collect()
}

fn active_key(layout: &Layout) -> Option<TabKey> {
    Some(layout.tab(layout.active_tab()?)?.key().clone())
}

// Step 9: chats without a tab

#[test]
fn every_non_archived_non_owned_chat_without_a_tab_is_added_to_the_end_of_the_first_group_newest_first()
 {
    let mut layout = loaded(vec![
        vec![(1, tab(chat_key(1))), (2, tab(file("a.rs")))],
        vec![(3, tab(file("b.rs")))],
    ]);
    let sessions = [session(1), session(2), session(3), archived(4), owned(5)];

    let effects = run(&mut layout, &sessions, &probe(&[]));

    assert_eq!(effects, vec![]);
    assert_eq!(
        strips(&layout),
        vec![
            vec![chat_key(1), file("a.rs"), chat_key(3), chat_key(2)],
            vec![file("b.rs")],
        ]
    );
}

#[test]
fn a_rebuild_from_nothing_gives_every_chat_a_tab_and_never_archives() {
    let mut layout = Layout::new();
    let sessions = [session(1), archived(2), session(3), owned(4)];

    let effects = run(&mut layout, &sessions, &probe(&[]));

    assert!(
        !effects.iter().any(|e| matches!(e, Effect::ArchiveChat(_))),
        "{effects:?}"
    );
    assert_eq!(strips(&layout), vec![vec![chat_key(3), chat_key(1)]]);
    assert_eq!(active_key(&layout), Some(chat_key(3)));
}

// Step 2: chat tabs

#[test]
fn a_chat_tab_whose_session_file_is_known_to_be_missing_is_dropped() {
    let mut layout = loaded(vec![vec![(1, tab(chat_key(1))), (2, tab(chat_key(2)))]]);

    run(
        &mut layout,
        &[session(2)],
        &probe(&[(session_file(1), Presence::Missing)]),
    );

    assert_eq!(strips(&layout), vec![vec![chat_key(2)]]);
}

#[test]
fn a_chat_tab_whose_session_file_is_unknown_is_kept_even_if_unlisted() {
    let mut layout = loaded(vec![vec![(1, tab(chat_key(1))), (2, tab(chat_key(2)))]]);

    run(
        &mut layout,
        &[],
        &probe(&[(session_file(2), Presence::Present)]),
    );

    assert_eq!(strips(&layout), vec![vec![chat_key(1), chat_key(2)]]);
}

#[test]
fn an_archived_chats_tab_is_dropped() {
    let mut layout = loaded(vec![vec![(1, tab(chat_key(1))), (2, tab(chat_key(2)))]]);

    let effects = run(&mut layout, &[archived(1), session(2)], &probe(&[]));

    assert_eq!(effects, vec![]);
    assert_eq!(strips(&layout), vec![vec![chat_key(2)]]);
}

// Step 3: file tabs

#[test]
fn a_file_tab_whose_file_is_known_to_be_missing_is_dropped() {
    let mut layout = loaded(vec![vec![(1, tab(file("a.rs"))), (2, tab(file("b.rs")))]]);

    run(
        &mut layout,
        &[],
        &probe(&[
            (root(), Presence::Present),
            (file_path("a.rs"), Presence::Missing),
        ]),
    );

    assert_eq!(strips(&layout), vec![vec![file("b.rs")]]);
}

#[test]
fn a_missing_file_with_a_draft_is_kept_as_an_unsaved_buffer() {
    let mut layout = loaded(vec![vec![(
        1,
        Tab {
            draft: Some(Draft::default()),
            ..tab(file("a.rs"))
        },
    )]]);

    run(
        &mut layout,
        &[],
        &probe(&[
            (root(), Presence::Present),
            (file_path("a.rs"), Presence::Missing),
        ]),
    );

    assert_eq!(strips(&layout), vec![vec![file("a.rs")]]);
    assert!(layout.tab(TabId(1)).is_some_and(|t| t.draft.is_some()));
}

#[test]
fn a_file_tab_whose_file_is_unknown_is_kept() {
    let mut layout = loaded(vec![vec![(1, tab(file("a.rs")))]]);

    run(&mut layout, &[], &probe(&[(root(), Presence::Present)]));

    assert_eq!(strips(&layout), vec![vec![file("a.rs")]]);
}

#[test]
fn a_worktree_whose_folder_vanished_keeps_its_file_tabs() {
    let mut layout = loaded(vec![vec![(1, tab(chat_key(1))), (2, tab(file("a.rs")))]]);

    run(
        &mut layout,
        &[session(1)],
        &probe(&[
            (root(), Presence::Missing),
            (file_path("a.rs"), Presence::Missing),
        ]),
    );

    assert_eq!(strips(&layout), vec![vec![chat_key(1), file("a.rs")]]);
}

// Step 4: terminals

fn terminal(cwd: &Path) -> Tab {
    Tab {
        cwd: Some(cwd.to_path_buf()),
        last_outcome: None,
        unseen: false,
        ..tab(TabKey::Terminal)
    }
}

#[test]
fn a_terminal_whose_cwd_is_missing_is_kept_and_starts_in_the_worktree_root() {
    let gone = Path::new(ROOT).join("gone");
    let mut layout = loaded(vec![vec![(1, terminal(&gone))]]);

    run(
        &mut layout,
        &[],
        &probe(&[(root(), Presence::Present), (gone, Presence::Missing)]),
    );

    assert_eq!(strips(&layout), vec![vec![TabKey::Terminal]]);
    assert_eq!(
        layout.tab(TabId(1)).and_then(|t| t.cwd.clone()),
        Some(root())
    );
}

#[test]
fn a_terminal_whose_cwd_is_present_or_unknown_keeps_it() {
    let here = Path::new(ROOT).join("src");
    let elsewhere = PathBuf::from("/mnt/elsewhere");
    let mut layout = loaded(vec![vec![(1, terminal(&here)), (2, terminal(&elsewhere))]]);

    run(
        &mut layout,
        &[],
        &probe(&[
            (root(), Presence::Present),
            (here.clone(), Presence::Present),
        ]),
    );

    assert_eq!(layout.tab(TabId(1)).and_then(|t| t.cwd.clone()), Some(here));
    assert_eq!(
        layout.tab(TabId(2)).and_then(|t| t.cwd.clone()),
        Some(elsewhere)
    );
}

// Step 5: duplicate keys

#[test]
fn a_key_on_several_tabs_keeps_only_its_first_tab_but_terminals_and_pages_are_never_duplicates() {
    let mut layout = loaded(vec![
        vec![
            (1, tab(file("a.rs"))),
            (2, tab(chat_key(1))),
            (3, tab(file("a.rs"))),
        ],
        vec![
            (4, tab(chat_key(1))),
            (5, tab(TabKey::Terminal)),
            (6, tab(TabKey::Terminal)),
            (7, page()),
            (8, page()),
        ],
    ]);

    run(&mut layout, &[session(1)], &probe(&[]));

    assert_eq!(
        strips(&layout),
        vec![
            vec![file("a.rs"), chat_key(1)],
            vec![
                TabKey::Terminal,
                TabKey::Terminal,
                TabKey::Browser,
                TabKey::Browser
            ],
        ]
    );
    assert_eq!(layout.find(&file("a.rs")), Some(TabId(1)));
}

// Step 6: dangling ids

#[test]
fn ids_pointing_to_no_tab_and_tabs_in_no_group_are_dropped() {
    let mut layout = loaded(vec![vec![(1, tab(file("a.rs"))), (2, tab(file("b.rs")))]]);
    layout.tabs.insert(TabId(9), tab(file("orphan.rs")));
    let group = layout.groups()[0];
    layout.groups.get_mut(&group).unwrap().tabs = vec![TabId(1), TabId(7), TabId(2), TabId(1)];

    run(&mut layout, &[], &probe(&[]));

    assert_eq!(strips(&layout), vec![vec![file("a.rs"), file("b.rs")]]);
    assert_eq!(layout.tab(TabId(9)), None);
    assert_eq!(layout.find(&file("orphan.rs")), None);
}

#[test]
fn tabs_added_later_never_reuse_a_loaded_id() {
    let mut layout = loaded(vec![vec![(1, tab(file("a.rs"))), (2, tab(file("b.rs")))]]);
    layout.next_id = 1;

    run(&mut layout, &[session(1)], &probe(&[]));

    assert_eq!(
        strips(&layout),
        vec![vec![file("a.rs"), file("b.rs"), chat_key(1)]]
    );
}

// Step 7: groups and the split tree

#[test]
fn a_group_left_empty_is_removed_and_the_split_collapses() {
    let mut layout = loaded(vec![
        vec![(1, tab(chat_key(1)))],
        vec![(2, tab(file("a.rs")))],
    ]);

    run(&mut layout, &[archived(1)], &probe(&[]));

    assert!(!layout.is_split());
    assert_eq!(strips(&layout), vec![vec![file("a.rs")]]);
}

#[test]
fn a_layout_left_with_no_tabs_keeps_one_empty_group() {
    let mut layout = loaded(vec![
        vec![(1, tab(chat_key(1)))],
        vec![(2, tab(chat_key(2)))],
    ]);

    run(&mut layout, &[archived(1), archived(2)], &probe(&[]));

    assert_eq!(strips(&layout), vec![Vec::<TabKey>::new()]);
    assert_eq!(layout.active_tab(), None);
}

/// The split tree in short: the groups by number, `|` between left and right, `/` between top
/// and bottom.
fn shape(node: &SplitNode) -> String {
    match node {
        SplitNode::Leaf(group) => group.0.to_string(),
        SplitNode::Split { dir, a, b, .. } => {
            let sign = match dir {
                SplitDir::SideBySide => "|",
                SplitDir::TopBottom => "/",
            };
            format!("({} {sign} {})", shape(a), shape(b))
        }
    }
}

fn leaf(group: u32) -> SplitNode {
    SplitNode::Leaf(GroupId(group))
}

fn split(dir: SplitDir, ratio: f32, a: SplitNode, b: SplitNode) -> SplitNode {
    SplitNode::Split {
        dir,
        ratio,
        a: Box::new(a),
        b: Box::new(b),
    }
}

/// Four groups, 100 to 103, with the files `a.rs` to `d.rs`: `100 | (101 / (102 | 103))`.
fn nested() -> Layout {
    let files = ["a.rs", "b.rs", "c.rs", "d.rs"].iter().enumerate();
    let mut layout = loaded(
        files
            .map(|(i, name)| vec![(1 + i as u32, tab(file(name)))])
            .collect(),
    );
    let right = split(SplitDir::SideBySide, 0.6, leaf(102), leaf(103));
    let right = split(SplitDir::TopBottom, 0.3, leaf(101), right);
    layout.root = split(SplitDir::SideBySide, 0.4, leaf(100), right);
    layout
}

#[test]
fn nested_groups_load_as_they_are() {
    let mut layout = nested();
    let before = layout.clone();

    run(&mut layout, &[], &probe(&[]));

    assert_eq!(layout, before);
}

#[test]
fn a_nested_group_left_empty_gives_its_space_to_what_it_was_split_from() {
    let mut layout = nested();
    layout.tabs.insert(TabId(2), tab(chat_key(1)));

    run(&mut layout, &[archived(1)], &probe(&[]));

    assert_eq!(shape(&layout.root), "(100 | (102 | 103))");
}

#[test]
fn a_group_the_split_tree_does_not_show_comes_back_on_the_right_with_its_tabs() {
    let mut layout = nested();
    layout.root = split(SplitDir::TopBottom, 0.3, leaf(103), leaf(101));

    run(&mut layout, &[], &probe(&[]));

    assert_eq!(shape(&layout.root), "(((103 / 101) | 100) | 102)");
    assert_eq!(
        strips(&layout),
        ["d.rs", "b.rs", "a.rs", "c.rs"].map(|name| vec![file(name)])
    );
}

#[test]
fn a_split_tree_that_names_no_group_there_is_shows_them_all() {
    let mut layout = nested();
    layout.root = split(SplitDir::SideBySide, 0.5, leaf(150), leaf(151));

    run(&mut layout, &[], &probe(&[]));

    assert_eq!(shape(&layout.root), "(((100 | 101) | 102) | 103)");
}

#[test]
fn a_group_the_split_tree_shows_twice_keeps_its_first_place_and_its_tabs() {
    let mut layout = nested();
    let twice = split(SplitDir::TopBottom, 0.5, leaf(101), leaf(100));
    layout.root = split(SplitDir::SideBySide, 0.5, layout.root, twice);

    run(&mut layout, &[], &probe(&[]));

    assert_eq!(shape(&layout.root), "(100 | (101 / (102 | 103)))");
    assert_eq!(
        strips(&layout),
        ["a.rs", "b.rs", "c.rs", "d.rs"].map(|name| vec![file(name)])
    );
}

#[test]
fn a_leaf_naming_no_group_is_trimmed_from_the_split_tree() {
    let mut layout = loaded(vec![vec![(1, tab(file("a.rs")))]]);
    let group = layout.groups()[0];
    layout.root = SplitNode::Split {
        dir: SplitDir::SideBySide,
        ratio: 0.3,
        a: Box::new(SplitNode::Leaf(GroupId(150))),
        b: Box::new(SplitNode::Leaf(group)),
    };

    run(&mut layout, &[], &probe(&[]));

    assert!(!layout.is_split());
    assert_eq!(strips(&layout), vec![vec![file("a.rs")]]);
}

// Step 8: active tabs and group

#[test]
fn a_group_whose_active_tab_is_gone_shows_its_last_tab() {
    let mut layout = loaded(vec![vec![
        (1, tab(chat_key(1))),
        (2, tab(file("a.rs"))),
        (3, tab(file("b.rs"))),
    ]]);

    run(&mut layout, &[archived(1)], &probe(&[]));

    assert_eq!(active_key(&layout), Some(file("b.rs")));
}

#[test]
fn a_missing_active_group_becomes_the_first_group() {
    let mut layout = loaded(vec![
        vec![(1, tab(file("a.rs")))],
        vec![(2, tab(chat_key(2)))],
    ]);
    layout.active_group = layout.groups()[1];

    run(&mut layout, &[archived(2)], &probe(&[]));

    assert_eq!(layout.active_group(), layout.groups()[0]);
    assert_eq!(active_key(&layout), Some(file("a.rs")));
}

#[test]
fn a_focused_group_that_empties_while_oxi_runs_leaves_the_focus_to_the_one_focused_before() {
    let mut layout = nested();
    layout.tabs.insert(TabId(4), tab(chat_key(4)));
    for focused in [3, 2, 4] {
        layout.focus(TabId(focused));
    }

    let gone = probe(&[(session_file(4), Presence::Missing)]);
    run(&mut layout, &[], &gone);

    assert_eq!(shape(&layout.root), "(100 | (101 / 102))");
    assert_eq!(active_key(&layout), Some(file("b.rs")));
    assert_eq!(
        layout.groups_by_recency(),
        [101, 102, 100].map(GroupId),
        "the rest keep their order"
    );
}

#[test]
fn a_hand_edited_group_gets_its_pinned_tabs_first_and_one_preview() {
    let preview = |key| Tab {
        preview: true,
        ..tab(key)
    };
    let mut layout = loaded(vec![vec![
        (1, preview(file("a.rs"))),
        (
            2,
            Tab {
                pinned: true,
                ..tab(chat_key(1))
            },
        ),
        (3, preview(file("b.rs"))),
        (4, preview(chat_key(2))),
        (5, preview(TabKey::Browser)),
    ]]);

    run(&mut layout, &[session(1), session(2)], &probe(&[]));

    assert_eq!(
        strips(&layout),
        vec![vec![
            chat_key(1),
            file("a.rs"),
            file("b.rs"),
            chat_key(2),
            TabKey::Browser
        ]]
    );
    let previews: Vec<TabId> = layout
        .tabs
        .iter()
        .filter(|(_, t)| t.preview)
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(previews, vec![TabId(1)]);
}

#[test]
fn a_hand_edited_browser_tab_is_no_preview() {
    let mut layout = loaded(vec![vec![(
        1,
        Tab {
            preview: true,
            ..page()
        },
    )]]);

    run(&mut layout, &[], &probe(&[]));

    let tab = layout.tab(TabId(1)).expect("kept");
    assert!(!tab.preview());
    assert_eq!(tab.url(), Some("http://localhost:3000/"));
}

// Step 10: the split ratios

#[test]
fn every_split_ratio_is_clamped_to_between_a_twentieth_and_nineteen_twentieths() {
    for (saved, kept) in [
        (0.01, 0.05),
        (0.99, 0.95),
        (-3.0, 0.05),
        (f32::INFINITY, 0.95),
        (0.1, 0.1),
        (0.6, 0.6),
        (f32::NAN, 0.5),
    ] {
        let mut layout = nested();
        let inner = split(SplitDir::SideBySide, saved, leaf(102), leaf(103));
        let right = split(SplitDir::TopBottom, 0.3, leaf(101), inner);
        layout.root = split(SplitDir::SideBySide, saved, leaf(100), right);

        run(&mut layout, &[], &probe(&[]));

        let inner = split(SplitDir::SideBySide, kept, leaf(102), leaf(103));
        let right = split(SplitDir::TopBottom, 0.3, leaf(101), inner);
        let expected = split(SplitDir::SideBySide, kept, leaf(100), right);
        assert_eq!(layout.root, expected, "saved {saved}");
    }
}

// A chat archived here and continued from another client

/// Chat `n`, archived here at 100, whose newest user message was written at `message`.
fn archived_here(n: u32, message: Option<u64>) -> SessionInfo {
    SessionInfo {
        archived_at: Some(100),
        last_user_message: message,
        modified: 200,
        ..archived(n)
    }
}

/// A split layout whose second group is active.
fn split_on_the_right() -> Layout {
    let mut layout = loaded(vec![
        vec![(1, tab(file("a.rs")))],
        vec![(2, tab(file("b.rs")))],
    ]);
    layout.active_group = layout.groups()[1];
    layout
}

#[test]
fn a_chat_archived_here_comes_back_at_the_end_of_the_active_group_after_a_new_user_message() {
    let mut layout = split_on_the_right();

    let effects = run(
        &mut layout,
        &[archived_here(3, Some(150)), session(4)],
        &probe(&[]),
    );

    assert_eq!(effects, vec![Effect::UnarchiveChat(chat(3))]);
    assert_eq!(
        strips(&layout),
        vec![
            vec![file("a.rs"), chat_key(4)],
            vec![file("b.rs"), chat_key(3)],
        ]
    );
}

#[test]
fn a_rename_header_rewrite_or_late_turn_record_does_not_bring_an_archived_chat_back() {
    // The file changed at 200, after the archive at 100, but its newest user message is older
    // than the archive, or as old as it.
    for message in [None, Some(90), Some(100)] {
        let mut layout = split_on_the_right();

        let effects = run(&mut layout, &[archived_here(3, message)], &probe(&[]));

        assert_eq!(effects, vec![], "user message at {message:?}");
        assert_eq!(layout.find(&chat_key(3)), None);
    }
}

#[test]
fn a_chat_archived_elsewhere_does_not_come_back_on_a_new_user_message() {
    let mut layout = split_on_the_right();
    let elsewhere = SessionInfo {
        archived_at: None,
        ..archived_here(3, Some(150))
    };

    let effects = run(&mut layout, &[elsewhere], &probe(&[]));

    assert_eq!(effects, vec![]);
    assert_eq!(layout.find(&chat_key(3)), None);
}

#[test]
fn a_continued_chat_that_still_has_its_tab_keeps_it_in_place() {
    let mut layout = loaded(vec![vec![(1, tab(chat_key(3))), (2, tab(file("a.rs")))]]);

    let effects = run(&mut layout, &[archived_here(3, Some(150))], &probe(&[]));

    assert_eq!(effects, vec![Effect::UnarchiveChat(chat(3))]);
    assert_eq!(strips(&layout), vec![vec![chat_key(3), file("a.rs")]]);
}

// Owned chats

#[test]
fn owned_chats_are_never_added_even_when_continued() {
    let mut layout = Layout::new();
    let continued_worker = SessionInfo {
        owned: true,
        ..archived_here(2, Some(150))
    };

    let effects = run(&mut layout, &[owned(1), continued_worker], &probe(&[]));

    assert_eq!(effects, vec![]);
    assert_eq!(strips(&layout), vec![Vec::<TabKey>::new()]);
}

// Live: a session-list refresh

/// Reconciles a session-list refresh and checks the invariants hold afterwards.
fn run_refresh(layout: &mut Layout, sessions: &[SessionInfo]) -> Vec<Effect> {
    let effects = refresh(layout, sessions);
    assert_invariants(layout);
    effects
}

#[test]
fn a_refresh_drops_archived_chats_tabs_and_adds_new_chats_to_the_end_of_the_first_group() {
    let mut layout = loaded(vec![
        vec![(1, tab(chat_key(1))), (2, tab(file("a.rs")))],
        vec![(3, tab(chat_key(2)))],
    ]);
    layout.active_group = layout.groups()[1];

    let effects = run_refresh(&mut layout, &[archived(1), session(2), session(3)]);

    assert_eq!(effects, vec![]);
    assert_eq!(
        strips(&layout),
        vec![vec![file("a.rs"), chat_key(3)], vec![chat_key(2)]]
    );
}

#[test]
fn a_refresh_brings_back_a_chat_continued_elsewhere_at_the_end_of_the_active_group() {
    let mut layout = split_on_the_right();

    let effects = run_refresh(&mut layout, &[archived_here(3, Some(150))]);

    assert_eq!(effects, vec![Effect::UnarchiveChat(chat(3))]);
    assert_eq!(
        strips(&layout),
        vec![vec![file("a.rs")], vec![file("b.rs"), chat_key(3)]]
    );
}

#[test]
fn a_refresh_ignores_a_rename_or_late_turn_record_of_an_archived_chat() {
    let mut layout = split_on_the_right();

    let effects = run_refresh(&mut layout, &[archived_here(3, Some(90))]);

    assert_eq!(effects, vec![]);
    assert_eq!(layout.find(&chat_key(3)), None);
}

#[test]
fn a_refresh_keeps_never_sent_chats_and_view_only_tabs_and_adds_no_owned_chat() {
    let new_chat = TabKey::Chat(ChatRef::InMemory(7));
    let mut layout = loaded(vec![vec![
        (1, tab(new_chat.clone())),
        (
            2,
            Tab {
                view_only: true,
                ..tab(chat_key(5))
            },
        ),
    ]]);

    run_refresh(&mut layout, &[owned(5), owned(6)]);

    assert_eq!(strips(&layout), vec![vec![new_chat, chat_key(5)]]);
}

// What to probe

#[test]
fn the_probe_is_asked_about_the_root_session_files_files_and_terminal_directories() {
    let src = Path::new(ROOT).join("src");
    let layout = loaded(vec![vec![
        (1, tab(chat_key(1))),
        (2, tab(TabKey::Chat(ChatRef::InMemory(7)))),
        (3, tab(file("a.rs"))),
        (4, terminal(&src)),
        (5, tab(TabKey::Untitled(1))),
        (6, tab(TabKey::Scratchpad)),
    ]]);

    let mut paths = paths_to_probe(&layout, &root());
    paths.sort();

    let mut expected = vec![root(), session_file(1), file_path("a.rs"), src];
    expected.sort();
    assert_eq!(paths, expected);
}

// Step 1: roots that are no longer workspaces

#[test]
fn layouts_of_roots_that_are_no_longer_workspaces_are_dropped_and_the_rest_kept() {
    let kept = root();
    let removed = PathBuf::from("/w/removed");
    let mut store = LayoutStore::default();
    store.insert(kept.clone(), loaded(vec![vec![(1, tab(file("a.rs")))]]));
    store.insert(removed.clone(), Layout::new());
    store.set_active_worktree(removed.clone());

    store.retain_workspaces(std::slice::from_ref(&kept));

    assert!(store.layout(&kept).is_some());
    assert!(store.layout(&removed).is_none());
    assert_eq!(store.active_worktree(), None);
}

#[test]
fn a_refresh_of_a_worktree_without_a_layout_leaves_it_to_migration() {
    let mut store = LayoutStore::default();

    let effects = store.chats_refreshed(&root(), &[session(1)]);

    assert_eq!(effects, vec![]);
    assert!(store.layout(&root()).is_none());

    store.insert(root(), Layout::new());
    store.chats_refreshed(&root(), &[session(1)]);

    let layout = store.layout(&root()).expect("inserted");
    assert_eq!(strips(layout), vec![vec![chat_key(1)]]);
}

#[test]
fn an_empty_layout_keeps_its_group() {
    let mut layout = Layout::new();
    let group = layout.groups()[0];

    run(&mut layout, &[], &probe(&[]));

    assert_eq!(layout.groups(), vec![group]);
}

// Any loaded layout

/// A small deterministic generator, so a failure replays.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }

    fn chance(&mut self) -> bool {
        self.below(2) == 0
    }
}

#[test]
fn the_invariants_hold_after_reconciling_any_loaded_layout() {
    let keys = [
        chat_key(1),
        chat_key(2),
        chat_key(3),
        chat_key(6),
        TabKey::Chat(ChatRef::InMemory(4)),
        file("a.rs"),
        file("b.rs"),
        TabKey::Untitled(1),
        TabKey::Terminal,
        TabKey::Browser,
        TabKey::Scratchpad,
    ];
    let sessions = [session(1), archived(2), owned(3), session(5)];
    let answers = probe(&[
        (root(), Presence::Present),
        (session_file(6), Presence::Missing),
        (file_path("a.rs"), Presence::Missing),
    ]);
    for seed in 0..1000 {
        let mut rng = Lcg(seed);
        let mut layout = Layout {
            root: SplitNode::Leaf(GroupId(rng.below(7) as u32)),
            groups: BTreeMap::new(),
            active_group: GroupId(rng.below(7) as u32),
            focused_before: Vec::new(),
            tabs: BTreeMap::new(),
            next_id: rng.below(12) as u32,
        };
        for id in 0..rng.below(10) {
            let key = keys[rng.below(keys.len())].clone();
            let pinned = rng.chance();
            let preview = rng.chance();
            layout.tabs.insert(
                TabId(id as u32),
                Tab {
                    pinned,
                    preview,
                    ..tab(key)
                },
            );
        }
        for group in 0..rng.below(7) {
            let tabs = (0..rng.below(6))
                .map(|_| TabId(rng.below(12) as u32))
                .collect();
            let active = Some(TabId(rng.below(12) as u32));
            layout
                .groups
                .insert(GroupId(group as u32), Group { tabs, active });
        }
        for _ in 0..rng.below(7) {
            let leaf = SplitNode::Leaf(GroupId(rng.below(7) as u32));
            let ratio = [0.0, 0.5, 1.5, f32::NAN][rng.below(4)];
            let dir = [SplitDir::SideBySide, SplitDir::TopBottom][rng.below(2)];
            let (a, b) = if rng.chance() {
                (layout.root.clone(), leaf)
            } else {
                (leaf, layout.root.clone())
            };
            layout.root = SplitNode::Split {
                dir,
                ratio,
                a: Box::new(a),
                b: Box::new(b),
            };
        }

        let listed: HashSet<TabId> = layout
            .groups
            .values()
            .flat_map(|g| g.tabs.iter().copied())
            .collect();
        let listed: Vec<TabKey> = layout
            .tabs
            .iter()
            .filter(|(id, _)| listed.contains(id))
            .map(|(_, tab)| tab.key.clone())
            .collect();

        // `run` checks the invariants.
        run(&mut layout, &sessions, &answers);

        let gone = [chat_key(2), chat_key(6), file("a.rs")];
        for key in listed.iter().filter(|key| !gone.contains(key)) {
            assert!(layout.find(key).is_some(), "seed {seed}: lost {key:?}");
        }

        assert!(layout.find(&chat_key(1)).is_some(), "seed {seed}");
        assert!(layout.find(&chat_key(2)).is_none(), "seed {seed}");
        assert!(layout.find(&chat_key(5)).is_some(), "seed {seed}");
        assert!(layout.find(&chat_key(6)).is_none(), "seed {seed}");
        let ids: Vec<u32> = layout.tabs.keys().map(|id| id.0).collect();
        assert!(ids.iter().all(|id| *id < layout.next_id), "seed {seed}");
    }
}
