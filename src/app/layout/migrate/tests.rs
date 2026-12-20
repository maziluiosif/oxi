//! Seam 1 for migration: build a worktree's chat list, migrate it, then assert on the first
//! layout and the chats it archives.

use std::collections::HashMap;
use std::path::PathBuf;

use super::super::reconcile::{Presence, SessionInfo};
use super::super::tests::assert_invariants;
use super::super::{ChatRef, Effect, Layout, LayoutStore, TabKey};
use super::*;

const NOW: u64 = 1_765_700_000;
const DAY: u64 = 24 * 60 * 60;

fn root() -> PathBuf {
    PathBuf::from("/w/proj")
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

/// Chat `n`, last changed `age` seconds ago.
fn changed(n: u32, age: u64) -> SessionInfo {
    SessionInfo {
        file: session_file(n),
        modified: NOW - age,
        ..SessionInfo::default()
    }
}

/// Chat `n`, last changed `n` days and an hour ago: too old to keep a tab for that.
fn old(n: u32) -> SessionInfo {
    changed(n, u64::from(n) * DAY + 3600)
}

fn list(sessions: &[SessionInfo]) -> ChatList<'_> {
    ChatList {
        sessions,
        last_active: None,
        now: NOW,
    }
}

/// Migrates and checks the invariants hold.
fn run(chats: &ChatList) -> Migration {
    let migration = migrate(chats);
    assert_invariants(&migration.layout);
    migration
}

/// The keys of the only group's tabs, in order.
fn strip(layout: &Layout) -> Vec<TabKey> {
    let groups = layout.groups();
    assert_eq!(groups.len(), 1, "migration makes one group");
    layout
        .group(groups[0])
        .expect("listed group")
        .tabs()
        .iter()
        .map(|t| layout.tab(*t).expect("listed tab").key().clone())
        .collect()
}

fn pinned_keys(layout: &Layout) -> Vec<TabKey> {
    let group = layout.group(layout.groups()[0]).expect("a group");
    group
        .tabs()
        .iter()
        .filter_map(|t| layout.tab(*t))
        .filter(|t| t.pinned())
        .map(|t| t.key().clone())
        .collect()
}

fn active_key(layout: &Layout) -> Option<TabKey> {
    Some(layout.tab(layout.active_tab()?)?.key().clone())
}

fn archives(chats: &[u32]) -> Vec<Effect> {
    chats
        .iter()
        .map(|n| Effect::ArchiveChat(chat(*n)))
        .collect()
}

// What keeps a tab

#[test]
fn chats_changed_in_the_last_24_hours_keep_tabs_and_every_other_chat_is_archived() {
    let sessions = [changed(1, 60), old(2), changed(3, 3600), old(4)];

    let migration = run(&list(&sessions));

    assert_eq!(strip(&migration.layout), vec![chat_key(1), chat_key(3)]);
    assert_eq!(migration.effects, archives(&[2, 4]));
    assert_eq!(migration.archived, 2);
}

#[test]
fn a_chat_changed_exactly_24_hours_ago_keeps_its_tab_and_one_a_second_older_is_archived() {
    let sessions = [changed(1, DAY), changed(2, DAY + 1)];

    let migration = run(&list(&sessions));

    assert_eq!(strip(&migration.layout), vec![chat_key(1)]);
    assert_eq!(migration.effects, archives(&[2]));
}

#[test]
fn a_chat_pinned_in_settings_keeps_a_pinned_tab() {
    let pinned = SessionInfo {
        pinned: true,
        ..old(5)
    };

    let migration = run(&list(&[pinned, changed(1, 60), old(2)]));

    assert_eq!(strip(&migration.layout), vec![chat_key(5), chat_key(1)]);
    assert_eq!(pinned_keys(&migration.layout), vec![chat_key(5)]);
    assert_eq!(migration.effects, archives(&[2]));
}

#[test]
fn a_chat_with_a_crash_journal_keeps_a_tab() {
    let crashed = SessionInfo {
        crash_journal: true,
        ..old(3)
    };

    let migration = run(&list(&[changed(1, 60), crashed, old(2)]));

    assert_eq!(strip(&migration.layout), vec![chat_key(1), chat_key(3)]);
    assert_eq!(migration.effects, archives(&[2]));
}

#[test]
fn the_global_last_active_chat_keeps_a_tab_and_is_the_active_tab() {
    let sessions = [changed(1, 60), old(2), old(3)];
    let last_active = session_file(3);

    let migration = run(&ChatList {
        last_active: Some(&last_active),
        ..list(&sessions)
    });

    assert_eq!(strip(&migration.layout), vec![chat_key(1), chat_key(3)]);
    assert_eq!(active_key(&migration.layout), Some(chat_key(3)));
    assert_eq!(migration.effects, archives(&[2]));
}

// Never empty

#[test]
fn the_newest_chat_keeps_a_tab_when_no_other_rule_keeps_one() {
    let sessions = [old(3), old(1), old(2)];

    let migration = run(&list(&sessions));

    assert_eq!(strip(&migration.layout), vec![chat_key(1)]);
    assert_eq!(active_key(&migration.layout), Some(chat_key(1)));
    assert_eq!(migration.effects, archives(&[3, 2]));
    assert_eq!(migration.archived, 2);
}

#[test]
fn the_newest_chat_is_archived_when_another_rule_keeps_a_tab() {
    let pinned = SessionInfo {
        pinned: true,
        ..old(3)
    };

    let migration = run(&list(&[pinned, old(1)]));

    assert_eq!(strip(&migration.layout), vec![chat_key(3)]);
    assert_eq!(migration.effects, archives(&[1]));
}

#[test]
fn archived_and_owned_chats_get_no_tab_and_are_not_archived_again() {
    let archived = SessionInfo {
        archived: true,
        ..changed(1, 60)
    };
    let owned = SessionInfo {
        owned: true,
        pinned: true,
        ..changed(2, 60)
    };
    let last_active = session_file(1);

    let migration = run(&ChatList {
        last_active: Some(&last_active),
        ..list(&[archived, owned])
    });

    assert_eq!(strip(&migration.layout), Vec::<TabKey>::new());
    assert_eq!(migration.effects, vec![]);
    assert_eq!(migration.archived, 0);
}

#[test]
fn a_worktree_with_no_chats_gets_an_empty_layout() {
    let migration = run(&list(&[]));

    assert_eq!(migration.layout, Layout::new());
    assert_eq!(migration.archived, 0);
}

// Tab order

#[test]
fn tabs_are_pinned_chats_first_then_newest_first_and_the_newest_is_active() {
    let pinned = |s: SessionInfo| SessionInfo { pinned: true, ..s };
    let sessions = [
        changed(1, 7200),
        pinned(old(2)),
        changed(3, 60),
        pinned(changed(4, 600)),
        changed(5, 3600),
    ];

    let migration = run(&list(&sessions));

    assert_eq!(
        strip(&migration.layout),
        vec![
            chat_key(4),
            chat_key(2),
            chat_key(3),
            chat_key(5),
            chat_key(1)
        ]
    );
    assert_eq!(active_key(&migration.layout), Some(chat_key(3)));
}

// Q49: which worktrees migrate

/// What the app passes once `root`'s chat list has loaded; nothing is probed.
fn load(store: &mut LayoutStore, sessions: &[SessionInfo]) -> ChatsLoaded {
    let probe: HashMap<PathBuf, Presence> = HashMap::new();
    let loaded = store.chats_loaded(&root(), &list(sessions), &probe);
    assert_invariants(
        store
            .layout(&root())
            .expect("the worktree has a layout now"),
    );
    loaded
}

fn store_strip(store: &LayoutStore) -> Vec<TabKey> {
    strip(store.layout(&root()).expect("a layout"))
}

#[test]
fn migration_runs_for_a_worktree_without_a_layout_entry_and_reports_what_it_archived() {
    let mut store = LayoutStore::default();

    let loaded = load(&mut store, &[changed(1, 60), old(2), old(3)]);

    assert_eq!(
        loaded,
        ChatsLoaded {
            effects: archives(&[2, 3]),
            migrated: Some(2),
        }
    );
    assert_eq!(store_strip(&store), vec![chat_key(1)]);
}

#[test]
fn migration_never_runs_for_a_worktree_that_has_a_layout_entry() {
    let mut store = LayoutStore::default();
    store.insert(root(), Layout::new());

    let loaded = load(&mut store, &[changed(1, 60), old(2)]);

    assert_eq!(
        loaded,
        ChatsLoaded {
            effects: vec![],
            migrated: None,
        }
    );
    assert_eq!(store_strip(&store), vec![chat_key(1), chat_key(2)]);
}

#[test]
fn a_migrated_worktree_is_reconciled_on_its_next_load() {
    let mut store = LayoutStore::default();
    load(&mut store, &[changed(1, 60), old(2)]);
    let archived_two = SessionInfo {
        archived: true,
        ..old(2)
    };

    let loaded = load(&mut store, &[changed(1, 60), archived_two, changed(3, 10)]);

    assert_eq!(loaded.migrated, None);
    assert_eq!(loaded.effects, vec![]);
    assert_eq!(store_strip(&store), vec![chat_key(1), chat_key(3)]);
}

#[test]
fn a_chat_listed_twice_gets_one_tab() {
    let migration = run(&list(&[changed(1, 60), changed(1, 60), old(2), old(2)]));

    assert_eq!(strip(&migration.layout), vec![chat_key(1)]);
    assert_eq!(migration.effects, archives(&[2]));
}
