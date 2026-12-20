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
