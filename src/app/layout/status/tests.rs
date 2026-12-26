//! Seam 1 for chat status: the status a chat's signals give, and the outcome its tab keeps.

use std::path::{Path, PathBuf};

use super::super::{
    ChatFacts, ChatRef, Command, DocRef, Facts, Layout, LayoutStore, Place, TabId, TabKey,
};
use super::*;

fn signals() -> ChatSignals {
    ChatSignals::default()
}

#[test]
fn the_first_matching_signal_wins() {
    let everything = ChatSignals {
        needs_you: true,
        working: true,
        monitoring: true,
        last_outcome: Some(Outcome::Failed),
    };
    assert_eq!(everything.status(), ChatStatus::NeedsYou);
    let working = ChatSignals {
        needs_you: false,
        ..everything
    };
    assert_eq!(working.status(), ChatStatus::Working);
    let monitoring = ChatSignals {
        working: false,
        ..working
    };
    assert_eq!(monitoring.status(), ChatStatus::Monitoring);
    let failed = ChatSignals {
        monitoring: false,
        ..monitoring
    };
    assert_eq!(failed.status(), ChatStatus::Failed);
}

#[test]
fn an_idle_chat_shows_its_last_outcome() {
    let with = |outcome| ChatSignals {
        last_outcome: outcome,
        ..signals()
    };
    assert_eq!(with(Some(Outcome::Failed)).status(), ChatStatus::Failed);
    assert_eq!(with(Some(Outcome::Stopped)).status(), ChatStatus::Stopped);
    assert_eq!(with(Some(Outcome::Done)).status(), ChatStatus::Done);
    assert_eq!(with(None).status(), ChatStatus::Idle);
}

#[test]
fn a_running_turn_hides_the_last_outcome_until_it_ends() {
    for outcome in [Outcome::Done, Outcome::Failed, Outcome::Stopped] {
        let working = ChatSignals {
            working: true,
            last_outcome: Some(outcome),
            ..signals()
        };
        assert_eq!(working.status(), ChatStatus::Working, "{outcome:?}");
        let blocked = ChatSignals {
            needs_you: true,
            last_outcome: Some(outcome),
            ..signals()
        };
        assert_eq!(blocked.status(), ChatStatus::NeedsYou, "{outcome:?}");
    }
}

// The outcome a chat tab keeps.

const ROOT: &str = "/w/proj";

/// Every chat idle, every document saved.
struct Idle;

impl Facts for Idle {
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

fn store() -> LayoutStore {
    let mut store = LayoutStore::default();
    store.insert(PathBuf::from(ROOT), Layout::new());
    store
}

fn open(store: &mut LayoutStore, key: TabKey) -> TabId {
    let root = Path::new(ROOT);
    store.apply(
        root,
        Command::Open {
            key: key.clone(),
            place: Place::Active,
        },
        &Idle,
    );
    store.layout(root).unwrap().find(&key).unwrap()
}

fn outcome_of(store: &LayoutStore, tab: TabId) -> Option<Outcome> {
    store.layout(Path::new(ROOT))?.tab(tab)?.last_outcome()
}

fn chat_file(n: u32) -> TabKey {
    TabKey::Chat(ChatRef::SessionFile(PathBuf::from(format!(
        "/sessions/s{n}.jsonl"
    ))))
}

#[test]
fn a_chat_tab_keeps_the_outcome_of_its_last_turn() {
    let mut store = store();
    let tab = open(&mut store, chat_file(1));
    assert_eq!(outcome_of(&store, tab), None, "a new tab has no outcome");

    assert!(store.record_outcome(Path::new(ROOT), tab, Outcome::Failed));
    assert_eq!(outcome_of(&store, tab), Some(Outcome::Failed));
    assert!(
        !store.record_outcome(Path::new(ROOT), tab, Outcome::Failed),
        "the same outcome again changes nothing"
    );
    assert!(store.record_outcome(Path::new(ROOT), tab, Outcome::Done));
    assert_eq!(
        outcome_of(&store, tab),
        Some(Outcome::Done),
        "the next turn's wins"
    );
}

#[test]
fn only_chat_tabs_keep_an_outcome() {
    let mut store = store();
    let file = open(&mut store, TabKey::File(PathBuf::from("/w/proj/a.rs")));
    assert!(!store.record_outcome(Path::new(ROOT), file, Outcome::Done));
    assert_eq!(outcome_of(&store, file), None);
    assert!(
        !store.record_outcome(Path::new("/w/other"), file, Outcome::Done),
        "a worktree without a layout keeps nothing"
    );
}

#[test]
fn a_new_chat_keeps_its_outcome_when_it_gets_its_session_file() {
    let mut store = store();
    let tab = open(&mut store, TabKey::Chat(ChatRef::InMemory(7)));
    store.record_outcome(Path::new(ROOT), tab, Outcome::Stopped);

    store.upgrade_chat(7, PathBuf::from("/sessions/s1.jsonl"));

    let layout = store.layout(Path::new(ROOT)).unwrap();
    let upgraded = layout.find(&chat_file(1)).unwrap();
    assert_eq!(outcome_of(&store, upgraded), Some(Outcome::Stopped));
}

// Unseen: a chat that ended or needs you while nobody looked.

const LOOKING: bool = true;
const AWAY: bool = false;

fn unseen(store: &LayoutStore, tab: TabId) -> bool {
    store
        .layout(Path::new(ROOT))
        .and_then(|l| l.tab(tab))
        .is_some_and(|t| t.unseen())
}

/// Watches chat `tab` go through `statuses` while the user looks at it or not.
fn watch(store: &mut LayoutStore, tab: TabId, statuses: &[ChatStatus], looking: bool) {
    for &status in statuses {
        store.watch_chat(Path::new(ROOT), tab, status, looking);
    }
}

#[test]
fn a_chat_that_finishes_fails_or_needs_you_while_nobody_looks_becomes_unseen() {
    for ended in [ChatStatus::Done, ChatStatus::Failed, ChatStatus::NeedsYou] {
        let mut store = store();
        let tab = open(&mut store, chat_file(1));
        watch(&mut store, tab, &[ChatStatus::Working], AWAY);
        assert!(!unseen(&store, tab), "{ended:?}: still working");

        assert!(store.watch_chat(Path::new(ROOT), tab, ended, AWAY));

        assert!(unseen(&store, tab), "{ended:?}");
    }
}

#[test]
fn looking_at_a_chat_clears_it_also_when_the_window_regains_focus() {
    let mut store = store();
    let tab = open(&mut store, chat_file(1));
    // It finished in front of the user, but in a window that was not focused.
    watch(
        &mut store,
        tab,
        &[ChatStatus::Working, ChatStatus::Done],
        AWAY,
    );
    assert!(unseen(&store, tab));
    watch(&mut store, tab, &[ChatStatus::Done], AWAY);
    assert!(unseen(&store, tab), "not looked at yet");

    // The window is focused again: no dwell time.
    assert!(store.watch_chat(Path::new(ROOT), tab, ChatStatus::Done, LOOKING));

    assert!(!unseen(&store, tab));
    watch(&mut store, tab, &[ChatStatus::Done], AWAY);
    assert!(
        !unseen(&store, tab),
        "staying Done does not make it unseen again"
    );
}

#[test]
fn a_chat_that_ends_while_you_look_at_it_stays_seen() {
    let mut store = store();
    let tab = open(&mut store, chat_file(1));
    watch(&mut store, tab, &[ChatStatus::Working], LOOKING);
    watch(
        &mut store,
        tab,
        &[ChatStatus::NeedsYou, ChatStatus::Working],
        LOOKING,
    );
    watch(&mut store, tab, &[ChatStatus::Failed], LOOKING);

    assert!(!unseen(&store, tab));
}

/// Every chat is owned by a lead: its tab is view-only.
struct Owned;

impl Facts for Owned {
    fn chat(&self, _: &ChatRef) -> ChatFacts {
        ChatFacts {
            owner: Some(ChatRef::SessionFile(PathBuf::from("/sessions/lead.jsonl"))),
            ..ChatFacts::default()
        }
    }

    fn unsaved(&self, _: &DocRef) -> bool {
        false
    }

    fn terminal_busy(&self, _: TabId) -> bool {
        false
    }
}

#[test]
fn stopped_and_owned_chats_never_become_unseen() {
    let mut store = store();
    let stopped = open(&mut store, chat_file(1));
    watch(
        &mut store,
        stopped,
        &[ChatStatus::Working, ChatStatus::Stopped],
        AWAY,
    );
    assert!(!unseen(&store, stopped), "the user stopped it");

    let worker = chat_file(2);
    store.apply(
        Path::new(ROOT),
        Command::Open {
            key: worker.clone(),
            place: Place::Active,
        },
        &Owned,
    );
    let worker = store
        .layout(Path::new(ROOT))
        .unwrap()
        .find(&worker)
        .unwrap();
    for ended in [ChatStatus::Done, ChatStatus::Failed, ChatStatus::NeedsYou] {
        watch(&mut store, worker, &[ChatStatus::Working, ended], AWAY);
        assert!(!unseen(&store, worker), "{ended:?}: its lead shows it");
    }
    assert!(
        !store.set_unseen(Path::new(ROOT), worker, true),
        "nor by hand"
    );
}

#[test]
fn what_a_chat_shows_when_first_watched_is_not_news() {
    // At start, a chat restored as Done or Failed has not just finished.
    let mut store = store();
    let tab = open(&mut store, chat_file(1));
    watch(
        &mut store,
        tab,
        &[ChatStatus::Failed, ChatStatus::Failed],
        AWAY,
    );

    assert!(!unseen(&store, tab));
}

#[test]
fn mark_read_and_unread_set_it_by_hand_and_unread_holds_until_the_next_look() {
    let mut store = store();
    let root = Path::new(ROOT);
    let tab = open(&mut store, chat_file(1));
    watch(
        &mut store,
        tab,
        &[ChatStatus::Working, ChatStatus::Done],
        AWAY,
    );
    assert!(store.set_unseen(root, tab, false), "Mark Read");
    assert!(!unseen(&store, tab));
    assert!(!store.set_unseen(root, tab, false), "already read");

    // Mark Unread on the chat in front: it stays unseen while the user keeps looking.
    watch(&mut store, tab, &[ChatStatus::Done], LOOKING);
    assert!(store.set_unseen(root, tab, true));
    watch(
        &mut store,
        tab,
        &[ChatStatus::Done, ChatStatus::Done],
        LOOKING,
    );
    assert!(unseen(&store, tab));
    watch(&mut store, tab, &[ChatStatus::Done], AWAY);
    watch(&mut store, tab, &[ChatStatus::Done], LOOKING);
    assert!(!unseen(&store, tab), "looked at again");

    let file = open(&mut store, TabKey::File(PathBuf::from("/w/proj/a.rs")));
    assert!(!store.set_unseen(root, file, true), "only chats");
}

#[test]
fn a_new_chat_stays_unseen_when_it_gets_its_session_file() {
    let mut store = store();
    let tab = open(&mut store, TabKey::Chat(ChatRef::InMemory(7)));
    watch(
        &mut store,
        tab,
        &[ChatStatus::Working, ChatStatus::Done],
        AWAY,
    );

    store.upgrade_chat(7, PathBuf::from("/sessions/s1.jsonl"));
    watch(&mut store, tab, &[ChatStatus::Done], AWAY);

    let layout = store.layout(Path::new(ROOT)).unwrap();
    assert_eq!(layout.find(&chat_file(1)), Some(tab));
    assert!(unseen(&store, tab));
}

// Roll-ups: what a worktree row or a collapsed project row shows of its chats.

const SEEN: bool = false;
const UNSEEN: bool = true;

#[test]
fn a_roll_up_shows_its_most_urgent_chat() {
    // Each row of the roll-up priority, most urgent first, with what the row shows for it.
    let ladder = [
        ((ChatStatus::NeedsYou, SEEN), ChatStatus::NeedsYou),
        ((ChatStatus::Failed, UNSEEN), ChatStatus::Failed),
        ((ChatStatus::Working, SEEN), ChatStatus::Working),
        ((ChatStatus::Monitoring, SEEN), ChatStatus::Monitoring),
        ((ChatStatus::Done, UNSEEN), ChatStatus::Done),
        ((ChatStatus::Stopped, SEEN), ChatStatus::Stopped),
        ((ChatStatus::Idle, SEEN), ChatStatus::Idle),
    ];
    for (i, &(chat, shown)) in ladder.iter().enumerate() {
        let below = ladder[i..].iter().map(|&(chat, _)| chat);
        assert_eq!(roll_up(below.rev()).status, shown, "{chat:?} tops the rest");
    }
}

#[test]
fn a_failure_already_looked_at_ranks_with_stopped_and_a_seen_done_with_idle() {
    let seen_failure = roll_up([(ChatStatus::Idle, SEEN), (ChatStatus::Failed, SEEN)]);
    assert_eq!(seen_failure.status, ChatStatus::Stopped, "no longer red");
    let both = roll_up([(ChatStatus::Failed, SEEN), (ChatStatus::Done, UNSEEN)]);
    assert_eq!(both.status, ChatStatus::Done, "the unseen Done is news");
    let seen_done = roll_up([(ChatStatus::Done, SEEN)]);
    assert_eq!(seen_done.status, ChatStatus::Idle);
    assert_eq!(
        roll_up([]),
        RollUp {
            status: ChatStatus::Idle,
            unseen: false
        },
        "no chats"
    );
}

#[test]
fn a_roll_up_is_bold_if_any_chat_is_unseen() {
    let working = roll_up([(ChatStatus::Working, UNSEEN), (ChatStatus::Done, SEEN)]);
    assert_eq!(
        working,
        RollUp {
            status: ChatStatus::Working,
            unseen: true
        },
        "a chat that finished unseen and runs again still counts"
    );
    assert!(!roll_up([(ChatStatus::NeedsYou, SEEN), (ChatStatus::Failed, SEEN)]).unseen);
}

// Smart sort.

#[test]
fn smart_sort_raises_what_needs_attention_then_the_most_recently_active() {
    // (name, its chats, last activity in Unix seconds)
    let rows = [
        ("quiet and newest", vec![(ChatStatus::Done, SEEN)], 900),
        ("failed, looked at", vec![(ChatStatus::Failed, SEEN)], 800),
        ("stopped", vec![(ChatStatus::Stopped, SEEN)], 700),
        ("done unseen", vec![(ChatStatus::Done, UNSEEN)], 600),
        ("monitoring", vec![(ChatStatus::Monitoring, SEEN)], 500),
        ("working", vec![(ChatStatus::Working, SEEN)], 400),
        (
            "failed unseen",
            vec![(ChatStatus::Idle, SEEN), (ChatStatus::Failed, UNSEEN)],
            300,
        ),
        (
            "needs you",
            vec![(ChatStatus::Working, SEEN), (ChatStatus::NeedsYou, SEEN)],
            100,
        ),
    ];
    let mut sorted: Vec<_> = rows
        .iter()
        .map(|(name, chats, activity)| (roll_up(chats.iter().copied()).smart_key(*activity), *name))
        .collect();
    sorted.sort_by_key(|&(key, _)| std::cmp::Reverse(key));

    let names: Vec<&str> = sorted.into_iter().map(|(_, name)| name).collect();
    assert_eq!(
        names,
        [
            "needs you",
            "failed unseen",
            // Working and monitoring rank together, by activity.
            "monitoring",
            "working",
            "done unseen",
            // A seen failure ranks with the rest, by activity.
            "quiet and newest",
            "failed, looked at",
            "stopped",
        ]
    );
}
