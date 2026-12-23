//! Seam 1: build a layout through commands, then assert on the layout and the effects.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::*;

const ROOT: &str = "/w/proj";

/// What the app knows, set up per test.
#[derive(Default)]
struct World {
    chats: HashMap<ChatRef, ChatFacts>,
    unsaved: HashSet<DocRef>,
    busy_terminals: HashSet<TabId>,
}

impl Facts for World {
    fn chat(&self, chat: &ChatRef) -> ChatFacts {
        self.chats.get(chat).cloned().unwrap_or_default()
    }

    fn unsaved(&self, doc: &DocRef) -> bool {
        self.unsaved.contains(doc)
    }

    fn terminal_busy(&self, tab: TabId) -> bool {
        self.busy_terminals.contains(&tab)
    }
}

impl World {
    fn chat_mut(&mut self, chat: &ChatRef) -> &mut ChatFacts {
        self.chats.entry(chat.clone()).or_default()
    }
}

/// A store with one empty worktree layout, active, and an empty world.
struct Fixture {
    store: LayoutStore,
    world: World,
}

impl Fixture {
    fn new() -> Self {
        let mut store = LayoutStore::default();
        store.insert(root(), Layout::new());
        store.set_active_worktree(root());
        store.watch_front(Some(&root()));
        Self {
            store,
            world: World::default(),
        }
    }

    fn apply(&mut self, command: Command) -> Vec<Effect> {
        let effects = self.store.apply(&root(), command, &self.world);
        assert_invariants(self.layout());
        effects
    }

    /// Back (`true`) or forward, as the app does it: the worktree the history names comes to
    /// the front, then the tab. Returns that worktree, or None with nowhere to go.
    fn go(&mut self, back: bool) -> Option<PathBuf> {
        let can_go = self.store.can_go(back);
        let went = self.store.go(back);
        assert_eq!(went.is_some(), can_go, "can_go says whether go goes");
        let (root, command) = went?;
        self.store.set_active_worktree(root.clone());
        self.store.apply(&root, command, &self.world);
        self.store.watch_front(Some(&root));
        assert_invariants(self.store.layout(&root).expect("a worktree with a layout"));
        Some(root)
    }

    /// Adds another worktree, empty.
    fn add_worktree(&mut self, root: &Path) {
        self.store.insert(root.to_path_buf(), Layout::new());
    }

    /// Opens `key` in worktree `root`, whichever is in front.
    fn open_in(&mut self, root: &Path, key: TabKey) -> TabId {
        let place = Place::Active;
        let open = Command::Open {
            key: key.clone(),
            place,
        };
        self.store.apply(root, open, &self.world);
        self.store.layout(root).unwrap().find(&key).expect("opened")
    }

    /// The tab in front of `root`.
    fn front_of(&self, root: &Path) -> Option<TabKey> {
        let layout = self.store.layout(root)?;
        Some(layout.tab(layout.active_tab()?)?.key().clone())
    }

    fn layout(&self) -> &Layout {
        self.store
            .layout(&root())
            .expect("the worktree has a layout")
    }

    /// Opens `key` permanently at the end of the active group and returns its tab.
    fn open(&mut self, key: TabKey) -> TabId {
        self.apply(Command::Open {
            key: key.clone(),
            place: Place::Active,
        });
        self.layout().find(&key).expect("opened")
    }

    fn preview(&mut self, key: TabKey) -> TabId {
        self.apply(Command::Preview {
            key: key.clone(),
            place: Place::Active,
        });
        self.layout().find(&key).expect("opened")
    }

    /// The keys of each group's tabs, left to right.
    fn strips(&self) -> Vec<Vec<TabKey>> {
        let layout = self.layout();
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

    fn active_key(&self) -> Option<TabKey> {
        let layout = self.layout();
        Some(layout.tab(layout.active_tab()?)?.key().clone())
    }
}

fn root() -> PathBuf {
    PathBuf::from(ROOT)
}

fn file(name: &str) -> TabKey {
    TabKey::File(Path::new(ROOT).join(name))
}

fn chat(n: u32) -> ChatRef {
    ChatRef::SessionFile(PathBuf::from(format!("/sessions/s{n}.jsonl")))
}

fn chat_key(n: u32) -> TabKey {
    TabKey::Chat(chat(n))
}

/// Checks every layout invariant through the public accessors.
pub(super) fn assert_invariants(layout: &Layout) {
    let groups = layout.groups();
    assert!(!groups.is_empty(), "at least one group");
    assert!(groups.len() <= 2, "at most two groups in v1");
    assert!(
        groups.contains(&layout.active_group()),
        "the active group exists"
    );
    let mut seen_tabs = HashSet::new();
    let mut seen_keys = HashSet::new();
    for g in &groups {
        let group = layout.group(*g).expect("listed group exists");
        if groups.len() > 1 {
            assert!(!group.tabs().is_empty(), "only the only group may be empty");
        }
        match group.active() {
            Some(active) => assert!(group.tabs().contains(&active), "active tab is in its group"),
            None => assert!(
                group.tabs().is_empty(),
                "a group with tabs has an active tab"
            ),
        }
        let mut previews = 0;
        let mut unpinned_seen = false;
        for id in group.tabs() {
            assert!(seen_tabs.insert(*id), "a tab is in one group once");
            let tab = layout.tab(*id).expect("listed tab exists");
            if tab.key().is_unique() {
                assert!(
                    seen_keys.insert(tab.key().clone()),
                    "duplicate key {:?}",
                    tab.key()
                );
            }
            if tab.preview() {
                previews += 1;
                assert!(tab.key().chat().is_none(), "chats are never previews");
                assert_ne!(tab.key(), &TabKey::Browser, "pages are never previews");
            }
            if tab.pinned() {
                assert!(!unpinned_seen, "pinned tabs sit first");
            } else {
                unpinned_seen = true;
            }
        }
        assert!(previews <= 1, "at most one preview per group");
    }
}

// Opening

#[test]
fn opening_the_same_key_twice_focuses_the_existing_tab() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    f.open(file("b.rs"));

    let effects = f.apply(Command::Open {
        key: file("a.rs"),
        place: Place::Active,
    });

    assert_eq!(effects, vec![]);
    assert_eq!(f.strips(), vec![vec![file("a.rs"), file("b.rs")]]);
    assert_eq!(f.layout().active_tab(), Some(a));
}

// Preview tabs

#[test]
fn the_next_preview_replaces_the_preview_tab_in_place() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    let old = f.preview(file("b.rs"));
    f.open(file("c.rs"));

    f.apply(Command::Preview {
        key: file("d.rs"),
        place: Place::Active,
    });

    assert_eq!(
        f.strips(),
        vec![vec![file("a.rs"), file("d.rs"), file("c.rs")]]
    );
    assert_eq!(f.layout().tab(old), None);
    assert!(
        f.layout()
            .tab(f.layout().find(&file("d.rs")).unwrap())
            .unwrap()
            .preview()
    );
    assert_eq!(f.active_key(), Some(file("d.rs")));
}

#[test]
fn a_permanent_open_leaves_the_preview_tab_alone() {
    let mut f = Fixture::new();
    let preview = f.preview(file("a.rs"));

    f.open(file("b.rs"));

    assert_eq!(f.strips(), vec![vec![file("a.rs"), file("b.rs")]]);
    assert!(f.layout().tab(preview).unwrap().preview());
}

#[test]
fn chats_never_open_as_previews() {
    let mut f = Fixture::new();

    let tab = f.preview(chat_key(1));
    f.preview(file("a.rs"));

    assert!(!f.layout().tab(tab).unwrap().preview());
    assert_eq!(f.strips(), vec![vec![chat_key(1), file("a.rs")]]);
}

#[test]
fn opening_a_preview_permanently_promotes_it() {
    let mut f = Fixture::new();
    let tab = f.preview(file("a.rs"));

    f.open(file("a.rs"));

    assert!(!f.layout().tab(tab).unwrap().preview());
}

#[test]
fn previewing_an_open_tab_focuses_it_without_making_it_a_preview() {
    let mut f = Fixture::new();
    let tab = f.open(file("a.rs"));
    f.open(file("b.rs"));

    f.preview(file("a.rs"));

    assert!(!f.layout().tab(tab).unwrap().preview());
    assert_eq!(f.layout().active_tab(), Some(tab));
}

#[test]
fn a_preview_with_unsaved_edits_is_kept_rather_than_replaced() {
    let mut f = Fixture::new();
    let tab = f.preview(file("a.rs"));
    f.world.unsaved.insert(file("a.rs").document().unwrap());

    f.preview(file("b.rs"));

    assert!(!f.layout().tab(tab).unwrap().preview());
    assert_eq!(f.strips(), vec![vec![file("a.rs"), file("b.rs")]]);
    assert_eq!(f.active_key(), Some(file("b.rs")));
}

#[test]
fn double_clicking_or_editing_a_preview_promotes_it() {
    let mut f = Fixture::new();
    let tab = f.preview(file("a.rs"));

    let effects = f.apply(Command::Promote(tab));
    f.preview(file("b.rs"));

    assert_eq!(effects, vec![]);
    assert!(!f.layout().tab(tab).unwrap().preview());
    assert_eq!(f.strips(), vec![vec![file("a.rs"), file("b.rs")]]);
}

// Pinning

#[test]
fn pinning_moves_a_tab_to_the_end_of_the_pinned_tabs() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    f.open(file("b.rs"));
    let c = f.open(file("c.rs"));

    f.apply(Command::Pin(a));
    f.apply(Command::Pin(c));

    assert_eq!(
        f.strips(),
        vec![vec![file("a.rs"), file("c.rs"), file("b.rs")]]
    );
    assert!(f.layout().tab(c).unwrap().pinned());
}

#[test]
fn unpinning_moves_a_tab_just_after_the_pinned_tabs() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    let b = f.open(file("b.rs"));
    f.open(file("c.rs"));
    f.apply(Command::Pin(a));
    f.apply(Command::Pin(b));

    f.apply(Command::Unpin(a));

    assert_eq!(
        f.strips(),
        vec![vec![file("b.rs"), file("a.rs"), file("c.rs")]]
    );
    assert!(!f.layout().tab(a).unwrap().pinned());
}

#[test]
fn new_tabs_never_open_among_pinned_tabs() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    f.apply(Command::Pin(a));

    f.apply(Command::Open {
        key: chat_key(1),
        place: Place::After(a),
    });

    assert_eq!(f.strips(), vec![vec![file("a.rs"), chat_key(1)]]);
}

#[test]
fn pinning_a_preview_promotes_it() {
    let mut f = Fixture::new();
    let tab = f.preview(file("a.rs"));

    f.apply(Command::Pin(tab));

    let tab = f.layout().tab(tab).unwrap();
    assert!(tab.pinned());
    assert!(!tab.preview());
}

// Splits, moves and merges

/// Opens `a.rs`, `b.rs` and `c.rs`, then splits `c.rs` into a second group.
fn split_fixture() -> (Fixture, [TabId; 3]) {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    let b = f.open(file("b.rs"));
    let c = f.open(file("c.rs"));
    f.apply(Command::Split(c));
    (f, [a, b, c])
}

#[test]
fn split_right_moves_a_tab_into_a_new_group_on_the_right() {
    let (f, [_, b, c]) = split_fixture();

    assert_eq!(
        f.strips(),
        vec![vec![file("a.rs"), file("b.rs")], vec![file("c.rs")]]
    );
    let [left, right] = f.layout().groups()[..] else {
        panic!("two groups")
    };
    assert_eq!(f.layout().active_group(), right);
    assert_eq!(f.layout().active_tab(), Some(c));
    assert_eq!(f.layout().group(left).unwrap().active(), Some(b));
    assert_eq!(f.layout().split_ratio(), Some(0.5));
}

#[test]
fn splitting_the_only_tab_of_the_only_group_changes_nothing() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    let before = f.layout().clone();

    let effects = f.apply(Command::Split(a));

    assert_eq!(effects, vec![]);
    assert_eq!(f.layout(), &before);
}

#[test]
fn split_right_while_split_moves_the_tab_to_the_other_group() {
    let (mut f, [a, ..]) = split_fixture();

    f.apply(Command::Split(a));

    assert_eq!(
        f.strips(),
        vec![vec![file("b.rs")], vec![file("c.rs"), file("a.rs")]]
    );
}

#[test]
fn moving_the_last_tab_of_a_group_collapses_the_split() {
    let (mut f, [_, _, c]) = split_fixture();
    let left = f.layout().groups()[0];

    f.apply(Command::Move {
        tab: c,
        group: left,
        index: 0,
    });

    assert_eq!(
        f.strips(),
        vec![vec![file("c.rs"), file("a.rs"), file("b.rs")]]
    );
    assert!(!f.layout().is_split());
    assert_eq!(f.layout().split_ratio(), None);
    assert_eq!(f.layout().active_tab(), Some(c));
}

#[test]
fn moving_a_tab_to_the_other_group_puts_it_at_the_drop_index_and_focuses_it() {
    let (mut f, [a, ..]) = split_fixture();
    let right = f.layout().groups()[1];
    f.apply(Command::Focus(a));

    f.apply(Command::Move {
        tab: a,
        group: right,
        index: 0,
    });

    assert_eq!(
        f.strips(),
        vec![vec![file("b.rs")], vec![file("a.rs"), file("c.rs")]]
    );
    assert_eq!(f.layout().active_group(), right);
    assert_eq!(f.layout().active_tab(), Some(a));
}

#[test]
fn dragging_a_preview_promotes_it() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    let preview = f.preview(file("b.rs"));

    f.apply(Command::Reorder {
        tab: preview,
        index: 0,
    });

    assert_eq!(f.strips(), vec![vec![file("b.rs"), file("a.rs")]]);
    assert!(!f.layout().tab(preview).unwrap().preview());
}

#[test]
fn reordering_keeps_pinned_tabs_first() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    let b = f.open(file("b.rs"));
    f.apply(Command::Pin(a));

    f.apply(Command::Reorder { tab: b, index: 0 });
    f.apply(Command::Reorder { tab: a, index: 5 });

    assert_eq!(f.strips(), vec![vec![file("a.rs"), file("b.rs")]]);
}

#[test]
fn merge_moves_the_second_groups_tabs_to_the_end_of_the_first() {
    let (mut f, _) = split_fixture();
    let right = f.layout().groups()[1];
    let d = f.open(file("d.rs"));
    f.apply(Command::Pin(d));

    let effects = f.apply(Command::Merge);

    assert_eq!(effects, vec![]);
    assert_eq!(
        f.strips(),
        vec![vec![file("d.rs"), file("a.rs"), file("b.rs"), file("c.rs")]]
    );
    assert!(f.layout().group(right).is_none());
    assert_eq!(f.layout().active_tab(), Some(d));
}

#[test]
fn resizing_a_split_sets_the_left_groups_share_within_bounds() {
    let (mut f, _) = split_fixture();

    let effects = f.apply(Command::Resize(0.7));
    assert_eq!(effects, vec![]);
    assert_eq!(f.layout().split_ratio(), Some(0.7));

    f.apply(Command::Resize(1.5));
    assert_eq!(f.layout().split_ratio(), Some(0.8));
    f.apply(Command::Resize(0.05));
    assert_eq!(f.layout().split_ratio(), Some(0.2));
    f.apply(Command::Resize(f32::NAN));
    assert_eq!(
        f.layout().split_ratio(),
        Some(0.2),
        "an unusable ratio is ignored"
    );
}

#[test]
fn resizing_without_a_split_changes_nothing() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    let before = f.layout().clone();

    f.apply(Command::Resize(0.3));

    assert_eq!(f.layout(), &before);
}

#[test]
fn focusing_the_other_group_shows_its_active_tab() {
    let (mut f, [_, b, c]) = split_fixture();
    let [left, right] = f.layout().groups()[..] else {
        panic!("two groups")
    };

    f.apply(Command::FocusOtherGroup);
    assert_eq!(f.layout().active_group(), left);
    assert_eq!(f.layout().active_tab(), Some(b));

    f.apply(Command::FocusOtherGroup);
    assert_eq!(f.layout().active_group(), right);
    assert_eq!(f.layout().active_tab(), Some(c));
}

#[test]
fn focusing_the_other_group_without_a_split_changes_nothing() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    let before = f.layout().clone();

    let effects = f.apply(Command::FocusOtherGroup);

    assert_eq!(effects, vec![]);
    assert_eq!(f.layout(), &before);
}

#[test]
fn merging_keeps_one_preview() {
    let (mut f, _) = split_fixture();
    let right_preview = f.preview(file("r.rs"));
    let left = f.layout().groups()[0];
    f.apply(Command::Focus(f.layout().group(left).unwrap().tabs()[0]));
    let left_preview = f.preview(file("l.rs"));

    f.apply(Command::Merge);

    assert!(f.layout().tab(left_preview).unwrap().preview());
    assert!(!f.layout().tab(right_preview).unwrap().preview());
}

// Routing

#[test]
fn new_chats_terminals_and_files_go_to_the_end_of_the_active_group() {
    let (mut f, [a, ..]) = split_fixture();
    f.apply(Command::Focus(a));

    for key in [chat_key(1), TabKey::Terminal, TabKey::Untitled(1)] {
        f.apply(Command::Open {
            key,
            place: Place::Active,
        });
    }

    assert_eq!(
        f.strips(),
        vec![
            vec![
                file("a.rs"),
                file("b.rs"),
                chat_key(1),
                TabKey::Terminal,
                TabKey::Untitled(1)
            ],
            vec![file("c.rs")]
        ]
    );
    assert_eq!(f.active_key(), Some(TabKey::Untitled(1)));
}

#[test]
fn new_file_numbers_untitled_buffers_per_worktree_from_the_lowest_free_number() {
    let (mut f, [a, ..]) = split_fixture();
    f.apply(Command::Focus(a));

    f.apply(Command::NewUntitled);
    f.apply(Command::NewUntitled);
    assert_eq!(
        f.strips(),
        vec![
            vec![
                file("a.rs"),
                file("b.rs"),
                TabKey::Untitled(1),
                TabKey::Untitled(2)
            ],
            vec![file("c.rs")]
        ]
    );
    assert_eq!(f.active_key(), Some(TabKey::Untitled(2)));

    let first = f.layout().find(&TabKey::Untitled(1)).unwrap();
    f.apply(Command::close(first));
    f.apply(Command::NewUntitled);
    f.apply(Command::NewUntitled);
    assert_eq!(
        f.strips()[0][2..],
        [
            TabKey::Untitled(2),
            TabKey::Untitled(1),
            TabKey::Untitled(3)
        ]
    );

    let other = PathBuf::from("/w/other");
    f.store.insert(other.clone(), Layout::new());
    f.store.apply(&other, Command::NewUntitled, &f.world);
    let layout = f.store.layout(&other).unwrap();
    assert_eq!(
        layout.tab(layout.active_tab().unwrap()).unwrap().key(),
        &TabKey::Untitled(1),
        "each worktree counts its own"
    );
}

#[test]
fn every_terminal_gets_its_own_tab() {
    let mut f = Fixture::new();

    for _ in 0..2 {
        f.apply(Command::Open {
            key: TabKey::Terminal,
            place: Place::Active,
        });
    }

    assert_eq!(f.strips(), vec![vec![TabKey::Terminal, TabKey::Terminal]]);
}

#[test]
fn a_new_terminal_opens_in_front_at_the_end_of_the_active_group_in_its_directory() {
    let (mut f, [a, ..]) = split_fixture();
    f.apply(Command::Focus(a));
    let first = Path::new(ROOT).join("first");
    f.apply(Command::OpenTerminal {
        cwd: first.clone(),
        place: Place::Active,
    });
    let first_tab = f.layout().active_tab().unwrap();

    let effects = f.apply(Command::OpenTerminal {
        cwd: root(),
        place: Place::Active,
    });

    assert_eq!(effects, vec![]);
    assert_eq!(
        f.strips(),
        vec![
            vec![
                file("a.rs"),
                file("b.rs"),
                TabKey::Terminal,
                TabKey::Terminal
            ],
            vec![file("c.rs")]
        ]
    );
    let second_tab = f.layout().active_tab().unwrap();
    assert_ne!(second_tab, first_tab, "a terminal never reuses another");
    let cwd = |tab| f.layout().tab(tab).unwrap().cwd().map(Path::to_path_buf);
    assert_eq!(cwd(first_tab), Some(first));
    assert_eq!(cwd(second_tab), Some(root()));
}

#[test]
fn a_terminal_opened_in_the_other_group_comes_to_the_front_there() {
    let (mut f, [a, b, c]) = split_fixture();
    f.apply(Command::Focus(a));

    f.apply(Command::OpenTerminal {
        cwd: root(),
        place: Place::Beside,
    });

    let terminal = f.layout().active_tab().unwrap();
    assert_eq!(f.layout().tab(terminal).unwrap().cwd(), Some(&*root()));
    assert_eq!(tab_ids(&f), vec![vec![a, b], vec![c, terminal]]);
}

/// Opens an agent's terminal and returns its tab, as the app learns it.
fn agents_terminal(f: &mut Fixture, place: Place) -> TabId {
    let effects = f.apply(Command::OpenAgentTerminal { place });
    let [Effect::AgentTerminalOpened(tab)] = effects[..] else {
        panic!("expected the new tab, got {effects:?}")
    };
    tab
}

#[test]
fn an_agents_terminal_opens_behind_at_the_end_of_the_given_group() {
    let (mut f, [a, b, c]) = split_fixture();
    let [left, right] = f.layout().groups()[..] else {
        panic!("two groups")
    };

    let beside = agents_terminal(&mut f, Place::In(left));
    let here = agents_terminal(&mut f, Place::Active);

    assert_eq!(tab_ids(&f), vec![vec![a, b, beside], vec![c, here]]);
    assert_eq!(f.layout().active_group(), right);
    assert_eq!(f.layout().group(left).unwrap().active(), Some(b));
    assert_eq!(f.layout().group(right).unwrap().active(), Some(c));
    let agents = |tab| f.layout().tab(tab).unwrap().agents_terminal();
    assert!(agents(beside) && agents(here));
    assert!(!agents(c));
}

#[test]
fn an_agents_terminal_leaves_the_worktree_in_front_and_never_comes_back() {
    let mut f = Fixture::new();
    f.add_worktree(&other());
    let open = Command::OpenAgentTerminal {
        place: Place::Active,
    };
    f.store.apply(&other(), open, &f.world);
    assert_eq!(f.store.active_worktree(), Some(root().as_path()));

    let kept = f.open(file("a.rs"));
    let tab = agents_terminal(&mut f, Place::Active);
    f.world.busy_terminals.insert(tab);
    let effects = f.apply(Command::close(tab));
    assert_eq!(
        confirm_items(&effects),
        vec![ConfirmItem::RunningTerminal(tab)]
    );
    f.apply(agree(effects));

    assert_eq!(f.apply(Command::Reopen), vec![]);
    assert_eq!(tab_ids(&f), vec![vec![kept]]);
}

#[test]
fn an_owned_chat_opens_as_a_view_only_tab_at_the_end_of_the_active_group() {
    let mut f = Fixture::new();
    f.open(chat_key(1));
    f.open(file("a.rs"));
    f.world.chat_mut(&chat(2)).owner = Some(chat(1));

    let worker = f.open(chat_key(2));

    assert!(f.layout().tab(worker).unwrap().view_only());
    assert_eq!(
        f.strips(),
        vec![vec![chat_key(1), file("a.rs"), chat_key(2)]]
    );
}

#[test]
fn a_fork_opens_right_after_its_source() {
    let mut f = Fixture::new();
    let source = f.open(chat_key(1));
    f.open(file("a.rs"));

    f.apply(Command::Open {
        key: chat_key(2),
        place: Place::After(source),
    });

    assert_eq!(
        f.strips(),
        vec![vec![chat_key(1), chat_key(2), file("a.rs")]]
    );
    assert_eq!(f.active_key(), Some(chat_key(2)));
}

#[test]
fn opening_an_archived_chat_unarchives_it_at_the_end_of_the_active_group() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    f.world.chat_mut(&chat(1)).archived = true;

    let effects = f.apply(Command::Open {
        key: chat_key(1),
        place: Place::Active,
    });

    assert_eq!(effects, vec![Effect::UnarchiveChat(chat(1))]);
    assert_eq!(f.strips(), vec![vec![file("a.rs"), chat_key(1)]]);
}

#[test]
fn opening_in_the_other_group_splits_the_view() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));

    f.apply(Command::Preview {
        key: file("b.rs"),
        place: Place::Other,
    });

    assert_eq!(f.strips(), vec![vec![file("a.rs")], vec![file("b.rs")]]);
    assert_eq!(f.layout().active_group(), f.layout().groups()[1]);
}

#[test]
fn opening_in_the_other_group_of_an_empty_layout_uses_the_only_group() {
    let mut f = Fixture::new();

    f.apply(Command::Open {
        key: file("a.rs"),
        place: Place::Other,
    });

    assert_eq!(f.strips(), vec![vec![file("a.rs")]]);
}

#[test]
fn opening_in_the_other_group_moves_a_tab_open_in_the_focused_group_there() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    f.preview(file("b.rs"));

    // ⌥-click on the file the focused group previews: it goes beside, splitting the view.
    f.apply(Command::Preview {
        key: file("b.rs"),
        place: Place::Other,
    });

    assert_eq!(f.strips(), vec![vec![file("a.rs")], vec![file("b.rs")]]);
    assert_eq!(f.active_key(), Some(file("b.rs")));

    // From the left group again, it is in the other group already: it is only focused.
    let a = f.layout().find(&file("a.rs")).unwrap();
    f.apply(Command::Focus(a));
    f.apply(Command::Preview {
        key: file("b.rs"),
        place: Place::Other,
    });

    assert_eq!(f.strips(), vec![vec![file("a.rs")], vec![file("b.rs")]]);
    assert_eq!(f.active_key(), Some(file("b.rs")));
}

#[test]
fn a_preview_moved_to_the_other_group_stays_a_preview_in_place_of_that_groups_preview() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    f.apply(Command::Preview {
        key: file("c.rs"),
        place: Place::Other,
    });
    f.apply(Command::Focus(a));
    f.preview(file("b.rs"));
    assert_eq!(
        f.strips(),
        vec![vec![file("a.rs"), file("b.rs")], vec![file("c.rs")]]
    );

    f.apply(Command::Preview {
        key: file("b.rs"),
        place: Place::Other,
    });

    assert_eq!(f.strips(), vec![vec![file("a.rs")], vec![file("b.rs")]]);
    let b = f.layout().find(&file("b.rs")).unwrap();
    assert!(f.layout().tab(b).unwrap().preview(), "still a preview");
    assert_eq!(f.active_key(), Some(file("b.rs")));
}

#[test]
fn a_preview_moved_to_the_other_group_keeps_that_groups_preview_with_unsaved_edits() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    f.apply(Command::Preview {
        key: file("c.rs"),
        place: Place::Other,
    });
    f.world.unsaved.insert(file("c.rs").document().unwrap());
    f.apply(Command::Focus(a));
    f.preview(file("b.rs"));

    f.apply(Command::Preview {
        key: file("b.rs"),
        place: Place::Other,
    });

    assert_eq!(
        f.strips(),
        vec![vec![file("a.rs")], vec![file("c.rs"), file("b.rs")]]
    );
    let c = f.layout().find(&file("c.rs")).unwrap();
    assert!(
        !f.layout().tab(c).unwrap().preview(),
        "kept, made permanent"
    );
}

#[test]
fn opening_the_only_tab_in_the_other_group_leaves_it_in_place() {
    let mut f = Fixture::new();
    f.preview(file("a.rs"));

    f.apply(Command::Preview {
        key: file("a.rs"),
        place: Place::Other,
    });

    assert_eq!(f.strips(), vec![vec![file("a.rs")]]);
    assert_eq!(f.active_key(), Some(file("a.rs")));
}

#[test]
fn a_link_from_a_chat_opens_in_the_active_group_when_not_split() {
    let mut f = Fixture::new();
    let chat_tab = f.open(chat_key(1));

    let effects = f.apply(Command::Route {
        key: file("a.rs"),
        from: chat_tab,
    });

    assert_eq!(effects, vec![]);
    assert_eq!(f.strips(), vec![vec![chat_key(1), file("a.rs")]]);
    assert!(
        !f.layout()
            .tab(f.layout().find(&file("a.rs")).unwrap())
            .unwrap()
            .preview()
    );
}

/// A chat on the left with `a.rs` beside it, and `c.rs` alone on the right.
fn chat_split_fixture() -> (Fixture, TabId) {
    let mut f = Fixture::new();
    let chat_tab = f.open(chat_key(1));
    f.open(file("a.rs"));
    let c = f.open(file("c.rs"));
    f.apply(Command::Split(c));
    f.apply(Command::Focus(chat_tab));
    (f, chat_tab)
}

#[test]
fn a_link_from_a_chat_opens_in_the_other_group_when_split() {
    let (mut f, chat_tab) = chat_split_fixture();

    f.apply(Command::Route {
        key: file("new.rs"),
        from: chat_tab,
    });

    assert_eq!(
        f.strips(),
        vec![
            vec![chat_key(1), file("a.rs")],
            vec![file("c.rs"), file("new.rs")]
        ]
    );
    assert_eq!(f.active_key(), Some(file("new.rs")));
    let left = f.layout().groups()[0];
    assert_eq!(f.layout().group(left).unwrap().active(), Some(chat_tab));
}

#[test]
fn a_link_from_a_chat_moves_a_tab_open_beside_the_chat_to_the_other_group() {
    let (mut f, chat_tab) = chat_split_fixture();

    f.apply(Command::Route {
        key: file("a.rs"),
        from: chat_tab,
    });

    assert_eq!(
        f.strips(),
        vec![vec![chat_key(1)], vec![file("c.rs"), file("a.rs")]]
    );
    assert_eq!(f.active_key(), Some(file("a.rs")));
}

#[test]
fn a_link_from_a_chat_focuses_a_tab_already_in_the_other_group() {
    let (mut f, chat_tab) = chat_split_fixture();
    f.open(file("d.rs"));
    f.apply(Command::Focus(chat_tab));
    let right = f.layout().groups()[1];
    f.apply(Command::Move {
        tab: f.layout().find(&file("d.rs")).unwrap(),
        group: right,
        index: 0,
    });
    f.apply(Command::Focus(chat_tab));

    f.apply(Command::Route {
        key: file("c.rs"),
        from: chat_tab,
    });

    assert_eq!(
        f.strips(),
        vec![
            vec![chat_key(1), file("a.rs")],
            vec![file("d.rs"), file("c.rs")]
        ]
    );
    assert_eq!(f.active_key(), Some(file("c.rs")));
}

// Closing

/// Applies the command a confirm effect offers, as the app does when the user agrees.
fn agree(effects: Vec<Effect>) -> Command {
    match &effects[..] {
        [Effect::Confirm(confirm)] => confirm.then.clone(),
        other => panic!("expected one confirm, got {other:?}"),
    }
}

fn confirm_items(effects: &[Effect]) -> Vec<ConfirmItem> {
    match effects {
        [Effect::Confirm(confirm)] => confirm.items.clone(),
        other => panic!("expected one confirm, got {other:?}"),
    }
}

#[test]
fn closing_the_active_tab_shows_its_right_neighbour_or_else_its_left() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    let b = f.open(file("b.rs"));
    let c = f.open(file("c.rs"));

    f.apply(Command::Focus(b));
    f.apply(Command::close(b));
    assert_eq!(f.layout().active_tab(), Some(c));

    f.apply(Command::close(c));
    assert_eq!(f.layout().active_tab(), Some(a));
}

#[test]
fn closing_the_last_tab_of_a_group_collapses_the_split() {
    let (mut f, [_, _, c]) = split_fixture();

    let effects = f.apply(Command::close(c));

    assert_eq!(effects, vec![]);
    assert_eq!(f.strips(), vec![vec![file("a.rs"), file("b.rs")]]);
    assert!(!f.layout().is_split());
}

#[test]
fn closing_the_last_tab_of_the_only_group_leaves_it_empty() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));

    f.apply(Command::close(a));

    assert_eq!(f.strips(), vec![Vec::<TabKey>::new()]);
    assert_eq!(f.layout().active_tab(), None);
}

#[test]
fn cmd_w_on_a_pinned_tab_changes_nothing_and_has_no_effects() {
    let mut f = Fixture::new();
    let a = f.open(chat_key(1));
    f.apply(Command::Pin(a));
    let before = f.layout().clone();

    let effects = f.apply(Command::close(a));

    assert_eq!(effects, vec![]);
    assert_eq!(f.layout(), &before);
}

#[test]
fn closing_an_idle_chat_archives_it() {
    let mut f = Fixture::new();
    let tab = f.open(chat_key(1));

    let effects = f.apply(Command::close(tab));

    assert_eq!(effects, vec![Effect::ArchiveChat(chat(1))]);
    assert_eq!(f.strips(), vec![Vec::<TabKey>::new()]);
}

#[test]
fn closing_a_working_monitoring_or_needs_you_chat_asks_first() {
    for busy in [Busy::Working, Busy::Monitoring, Busy::NeedsYou] {
        let mut f = Fixture::new();
        let tab = f.open(chat_key(1));
        f.world.chat_mut(&chat(1)).busy = Some(busy);
        let before = f.layout().clone();

        let effects = f.apply(Command::close(tab));

        assert_eq!(
            effects,
            vec![Effect::Confirm(Confirm {
                items: vec![ConfirmItem::BusyChat {
                    chat: chat(1),
                    busy
                }],
                archives: vec![chat(1)],
                then: Command::Close {
                    tab,
                    confirmed: vec![ConfirmItem::BusyChat {
                        chat: chat(1),
                        busy
                    }],
                },
            })]
        );
        assert_eq!(f.layout(), &before);
    }
}

#[test]
fn a_confirmed_close_stops_a_working_chat_before_archiving_it() {
    let mut f = Fixture::new();
    let tab = f.open(chat_key(1));
    f.world.chat_mut(&chat(1)).busy = Some(Busy::Working);

    let effects = f.apply(Command::close(tab));
    let effects = f.apply(agree(effects));

    assert_eq!(
        effects,
        vec![Effect::StopAgent(chat(1)), Effect::ArchiveChat(chat(1))]
    );
    assert_eq!(f.layout().find(&chat_key(1)), None);
}

#[test]
fn a_confirmed_close_kills_a_monitoring_chats_background_tools() {
    let mut f = Fixture::new();
    let tab = f.open(chat_key(1));
    f.world.chat_mut(&chat(1)).busy = Some(Busy::Monitoring);

    let effects = f.apply(Command::close(tab));
    let effects = f.apply(agree(effects));

    assert_eq!(
        effects,
        vec![
            Effect::KillBackgroundTools(chat(1)),
            Effect::ArchiveChat(chat(1))
        ]
    );
}

#[test]
fn closing_a_lead_stops_its_running_owned_chats_and_closes_their_view_only_tabs() {
    let mut f = Fixture::new();
    let lead = f.open(chat_key(1));
    for worker in [2, 3] {
        f.world.chat_mut(&chat(worker)).owner = Some(chat(1));
        f.open(chat_key(worker));
    }
    f.open(file("a.rs"));
    f.world.chat_mut(&chat(1)).running_owned = vec![chat(2)];

    let effects = f.apply(Command::close(lead));
    assert_eq!(
        confirm_items(&effects),
        vec![ConfirmItem::OwnedChat {
            lead: chat(1),
            chat: chat(2)
        }]
    );
    let effects = f.apply(agree(effects));

    assert_eq!(
        effects,
        vec![Effect::StopAgent(chat(2)), Effect::ArchiveChat(chat(1))]
    );
    assert_eq!(f.strips(), vec![vec![file("a.rs")]]);
}

#[test]
fn closing_a_view_only_tab_closes_only_the_view() {
    let mut f = Fixture::new();
    f.world.chat_mut(&chat(2)).owner = Some(chat(1));
    f.world.chat_mut(&chat(2)).busy = Some(Busy::Working);
    let worker = f.open(chat_key(2));

    let effects = f.apply(Command::close(worker));

    assert_eq!(effects, vec![]);
    assert_eq!(f.layout().find(&chat_key(2)), None);
}

#[test]
fn closing_a_never_sent_chat_stashes_its_text_and_skips_the_reopen_stack() {
    let mut f = Fixture::new();
    let new_chat = ChatRef::InMemory(7);
    let tab = f.open(TabKey::Chat(new_chat.clone()));
    f.world.chat_mut(&new_chat).composer_text = true;

    let effects = f.apply(Command::close(tab));
    let reopened = f.apply(Command::Reopen);

    assert_eq!(
        effects,
        vec![
            Effect::StashComposer(new_chat.clone()),
            Effect::DropNewChat(new_chat)
        ]
    );
    assert_eq!(reopened, vec![]);
    assert_eq!(f.strips(), vec![Vec::<TabKey>::new()]);
}

#[test]
fn closing_an_empty_never_sent_chat_discards_it() {
    let mut f = Fixture::new();
    let new_chat = ChatRef::InMemory(7);
    let tab = f.open(TabKey::Chat(new_chat.clone()));

    let effects = f.apply(Command::close(tab));

    assert_eq!(effects, vec![Effect::DropNewChat(new_chat)]);
}

#[test]
fn closing_an_unsaved_file_asks_first() {
    let mut f = Fixture::new();
    let tab = f.open(file("a.rs"));
    let doc = DocRef::Path(Path::new(ROOT).join("a.rs"));
    f.world.unsaved.insert(doc.clone());

    let effects = f.apply(Command::close(tab));

    assert_eq!(
        confirm_items(&effects),
        vec![ConfirmItem::UnsavedDocument(doc)]
    );
    assert_eq!(f.strips(), vec![vec![file("a.rs")]]);
}

#[test]
fn dont_save_closes_the_file_and_deletes_its_draft() {
    let mut f = Fixture::new();
    let tab = f.open(file("a.rs"));
    f.world
        .unsaved
        .insert(DocRef::Path(Path::new(ROOT).join("a.rs")));

    let effects = f.apply(Command::close(tab));
    let effects = f.apply(agree(effects));

    assert_eq!(effects, vec![Effect::DeleteDraft(tab)]);
    assert_eq!(f.strips(), vec![Vec::<TabKey>::new()]);
}

#[test]
fn closing_an_unsaved_file_does_not_ask_while_its_working_tree_diff_stays_open() {
    let mut f = Fixture::new();
    let tab = f.open(file("a.rs"));
    f.open(TabKey::Diff {
        path: Path::new(ROOT).join("a.rs"),
        source: DiffSource::WorkTree,
    });
    f.world
        .unsaved
        .insert(DocRef::Path(Path::new(ROOT).join("a.rs")));

    let effects = f.apply(Command::close(tab));

    assert_eq!(effects, vec![]);
    assert_eq!(f.layout().find(&file("a.rs")), None);
}

#[test]
fn every_diff_that_edits_the_files_buffer_shares_its_document_and_a_staged_diff_does_not() {
    let path = Path::new(ROOT).join("a.rs");
    let doc = DocRef::Path(path.clone());
    let diff = |source| TabKey::Diff {
        path: path.clone(),
        source,
    };
    for source in [
        DiffSource::WorkTree,
        DiffSource::Compare {
            base: "main".into(),
            old_path: None,
        },
        DiffSource::Compare {
            base: "turn:abc".into(),
            old_path: None,
        },
        DiffSource::Unsaved,
    ] {
        let mut f = Fixture::new();
        f.world.unsaved.insert(doc.clone());
        let tab = f.open(diff(source.clone()));
        assert_eq!(
            confirm_items(&f.apply(Command::close(tab))),
            vec![ConfirmItem::UnsavedDocument(doc.clone())],
            "{source:?} alone shows the unsaved buffer"
        );

        let file = f.open(file("a.rs"));
        assert_eq!(
            f.apply(Command::close(file)),
            vec![],
            "{source:?} still shows it"
        );
    }

    let mut f = Fixture::new();
    f.world.unsaved.insert(doc.clone());
    let staged = f.open(diff(DiffSource::Staged));
    assert_eq!(f.apply(Command::close(staged)), vec![]);
}

#[test]
fn closing_a_terminal_kills_its_shell_and_deletes_its_scrollback() {
    let mut f = Fixture::new();
    f.apply(Command::Open {
        key: TabKey::Terminal,
        place: Place::Active,
    });
    let tab = f.layout().active_tab().unwrap();

    let effects = f.apply(Command::close(tab));

    assert_eq!(
        effects,
        vec![Effect::KillTerminal(tab), Effect::DeleteScrollback(tab)]
    );
}

#[test]
fn closing_a_terminal_running_a_program_asks_first() {
    let mut f = Fixture::new();
    f.apply(Command::Open {
        key: TabKey::Terminal,
        place: Place::Active,
    });
    let tab = f.layout().active_tab().unwrap();
    f.world.busy_terminals.insert(tab);

    let effects = f.apply(Command::close(tab));

    assert_eq!(
        confirm_items(&effects),
        vec![ConfirmItem::RunningTerminal(tab)]
    );
}

// Bulk closes

/// One group: pinned chat 1, busy chat 2, unsaved `a.rs`, chat 3 (the target), idle chat 4.
fn bulk_fixture() -> (Fixture, TabId) {
    let mut f = Fixture::new();
    let pinned = f.open(chat_key(1));
    f.apply(Command::Pin(pinned));
    f.open(chat_key(2));
    f.open(file("a.rs"));
    let target = f.open(chat_key(3));
    f.open(chat_key(4));
    f.world.chat_mut(&chat(2)).busy = Some(Busy::Working);
    f.world
        .unsaved
        .insert(DocRef::Path(Path::new(ROOT).join("a.rs")));
    (f, target)
}

#[test]
fn close_others_skips_pinned_tabs_reports_the_chats_it_archives_and_asks_once() {
    let (mut f, target) = bulk_fixture();
    let a = f.layout().find(&file("a.rs")).unwrap();

    let effects = f.apply(Command::close_others(target));
    let [Effect::Confirm(confirm)] = &effects[..] else {
        panic!("expected one confirm, got {effects:?}")
    };
    assert_eq!(
        confirm.items,
        vec![
            ConfirmItem::BusyChat {
                chat: chat(2),
                busy: Busy::Working
            },
            ConfirmItem::UnsavedDocument(DocRef::Path(Path::new(ROOT).join("a.rs"))),
        ]
    );
    assert_eq!(confirm.archives, vec![chat(2), chat(4)]);
    let effects = f.apply(agree(effects));

    assert_eq!(
        effects,
        vec![
            Effect::StopAgent(chat(2)),
            Effect::ArchiveChat(chat(2)),
            Effect::DeleteDraft(a),
            Effect::ArchiveChat(chat(4)),
        ]
    );
    assert_eq!(f.strips(), vec![vec![chat_key(1), chat_key(3)]]);
    assert_eq!(f.layout().active_tab(), Some(target));
}

#[test]
fn close_others_with_nothing_to_lose_archives_without_asking() {
    let mut f = Fixture::new();
    f.open(chat_key(1));
    let target = f.open(file("a.rs"));

    let effects = f.apply(Command::close_others(target));

    assert_eq!(effects, vec![Effect::ArchiveChat(chat(1))]);
    assert_eq!(f.strips(), vec![vec![file("a.rs")]]);
}

#[test]
fn close_to_the_right_closes_only_unpinned_tabs_right_of_the_target() {
    let (mut f, _) = bulk_fixture();
    let one = f.layout().find(&chat_key(1)).unwrap();
    let two = f.layout().find(&chat_key(2)).unwrap();
    let a = f.layout().find(&file("a.rs")).unwrap();
    f.apply(Command::Pin(two));

    let effects = f.apply(Command::close_to_right(one));
    assert_eq!(
        confirm_items(&effects),
        vec![ConfirmItem::UnsavedDocument(DocRef::Path(
            Path::new(ROOT).join("a.rs")
        ))]
    );
    let effects = f.apply(agree(effects));

    assert_eq!(
        effects,
        vec![
            Effect::DeleteDraft(a),
            Effect::ArchiveChat(chat(3)),
            Effect::ArchiveChat(chat(4)),
        ]
    );
    assert_eq!(f.strips(), vec![vec![chat_key(1), chat_key(2)]]);
}

#[test]
fn close_all_editor_tabs_leaves_pinned_tabs_chats_and_terminals_and_asks_once() {
    let mut f = Fixture::new();
    f.open(chat_key(1));
    let pinned = f.open(file("p.rs"));
    f.apply(Command::Pin(pinned));
    let a = f.open(file("a.rs"));
    f.open(file("b.rs"));
    f.apply(Command::OpenTerminal {
        cwd: root(),
        place: Place::Active,
    });
    f.open(TabKey::Scratchpad);
    for name in ["a.rs", "p.rs"] {
        f.world
            .unsaved
            .insert(DocRef::Path(Path::new(ROOT).join(name)));
    }

    let effects = f.apply(Command::close_editor_tabs());
    let [Effect::Confirm(confirm)] = &effects[..] else {
        panic!("expected one confirm, got {effects:?}")
    };
    assert_eq!(
        confirm.items,
        vec![ConfirmItem::UnsavedDocument(DocRef::Path(
            Path::new(ROOT).join("a.rs")
        ))]
    );
    assert_eq!(confirm.archives, vec![]);
    let effects = f.apply(agree(effects));

    assert_eq!(effects, vec![Effect::DeleteDraft(a)]);
    assert_eq!(
        f.strips(),
        vec![vec![file("p.rs"), chat_key(1), TabKey::Terminal]]
    );
}

// Two-step confirmation

#[test]
fn a_confirmed_close_asks_again_only_about_items_that_became_busy_or_unsaved() {
    let (mut f, target) = bulk_fixture();
    let a = f.layout().find(&file("a.rs")).unwrap();
    let first = f.apply(Command::close_others(target));

    // While the prompt is open, chat 4 starts needing you and chat 2 moves on to monitoring.
    f.world.chat_mut(&chat(4)).busy = Some(Busy::NeedsYou);
    f.world.chat_mut(&chat(2)).busy = Some(Busy::Monitoring);
    let second = f.apply(agree(first));

    assert_eq!(
        confirm_items(&second),
        vec![ConfirmItem::BusyChat {
            chat: chat(4),
            busy: Busy::NeedsYou
        }]
    );
    assert_eq!(
        f.strips()[0].len(),
        5,
        "nothing closes before the second answer"
    );
    let effects = f.apply(agree(second));
    assert_eq!(
        effects,
        vec![
            Effect::KillBackgroundTools(chat(2)),
            Effect::ArchiveChat(chat(2)),
            Effect::DeleteDraft(a),
            Effect::StopAgent(chat(4)),
            Effect::ArchiveChat(chat(4)),
        ]
    );
}

#[test]
fn a_confirmed_close_goes_ahead_for_items_that_no_longer_need_confirmation() {
    let (mut f, target) = bulk_fixture();
    let first = f.apply(Command::close_others(target));

    // While the prompt is open, chat 2 finishes and the user saves `a.rs` from the dialog.
    f.world.chat_mut(&chat(2)).busy = None;
    f.world.unsaved.clear();
    let effects = f.apply(agree(first));

    assert_eq!(
        effects,
        vec![Effect::ArchiveChat(chat(2)), Effect::ArchiveChat(chat(4))]
    );
    assert_eq!(f.strips(), vec![vec![chat_key(1), chat_key(3)]]);
}

// Reopen (⌘⇧T)

#[test]
fn reopen_unarchives_a_chat_at_its_previous_index_and_group() {
    let (mut f, [a, ..]) = split_fixture();
    f.apply(Command::Focus(a));
    f.apply(Command::Open {
        key: chat_key(1),
        place: Place::After(a),
    });
    let tab = f.layout().find(&chat_key(1)).unwrap();
    f.apply(Command::close(tab));
    let right_tab = f.layout().group(f.layout().groups()[1]).unwrap().tabs()[0];
    f.apply(Command::Focus(right_tab));

    let effects = f.apply(Command::Reopen);

    assert_eq!(effects, vec![Effect::UnarchiveChat(chat(1))]);
    assert_eq!(
        f.strips(),
        vec![
            vec![file("a.rs"), chat_key(1), file("b.rs")],
            vec![file("c.rs")]
        ]
    );
    assert_eq!(f.active_key(), Some(chat_key(1)));
}

#[test]
fn reopen_falls_back_to_the_end_of_the_active_group_when_the_group_is_gone() {
    let (mut f, [_, _, c]) = split_fixture();
    let chat_tab = f.open(chat_key(1));
    f.apply(Command::Reorder {
        tab: chat_tab,
        index: 0,
    });
    f.apply(Command::close(chat_tab));
    f.apply(Command::close(c));

    f.apply(Command::Reopen);
    f.apply(Command::Reopen);

    assert_eq!(
        f.strips(),
        vec![vec![file("a.rs"), file("b.rs"), file("c.rs"), chat_key(1)]]
    );
}

#[test]
fn reopen_skips_deleted_chats() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    let chat_tab = f.open(chat_key(1));
    f.apply(Command::close(a));
    f.apply(Command::close(chat_tab));
    f.world.chat_mut(&chat(1)).deleted = true;

    let effects = f.apply(Command::Reopen);

    assert_eq!(effects, vec![]);
    assert_eq!(f.strips(), vec![vec![file("a.rs")]]);
}

#[test]
fn reopen_never_brings_back_a_terminal() {
    let mut f = Fixture::new();
    let diff = TabKey::Diff {
        path: Path::new(ROOT).join("a.rs"),
        source: DiffSource::Staged,
    };
    let diff_tab = f.open(diff.clone());
    f.apply(Command::Open {
        key: TabKey::Terminal,
        place: Place::Active,
    });
    let terminal = f.layout().active_tab().unwrap();
    f.apply(Command::close(diff_tab));
    f.apply(Command::close(terminal));

    f.apply(Command::Reopen);
    let again = f.apply(Command::Reopen);

    assert_eq!(f.strips(), vec![vec![diff]]);
    assert_eq!(again, vec![]);
}

#[test]
fn reopen_remembers_the_last_ten_closed_tabs() {
    let mut f = Fixture::new();
    for n in 0..12 {
        let tab = f.open(file(&format!("{n}.rs")));
        f.apply(Command::close(tab));
    }

    for _ in 0..12 {
        f.apply(Command::Reopen);
    }

    let reopened: Vec<TabKey> = (2..12).rev().map(|n| file(&format!("{n}.rs"))).collect();
    assert_eq!(
        f.strips(),
        vec![reopened.into_iter().rev().collect::<Vec<_>>()]
    );
}

#[test]
fn reopening_a_tab_that_is_open_again_focuses_it() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    f.open(file("b.rs"));
    f.apply(Command::close(a));
    f.open(file("a.rs"));
    f.open(file("c.rs"));

    f.apply(Command::Reopen);

    assert_eq!(
        f.strips(),
        vec![vec![file("b.rs"), file("a.rs"), file("c.rs")]]
    );
    assert_eq!(f.active_key(), Some(file("a.rs")));
}

// Deleting a chat

#[test]
fn deleting_a_chat_stops_it_and_closes_its_tab_even_if_pinned_without_a_reopen_entry() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    let tab = f.open(chat_key(1));
    f.apply(Command::Pin(tab));
    f.apply(Command::close(a));
    f.world.chat_mut(&chat(1)).busy = Some(Busy::Working);

    let effects = f.apply(Command::DeleteChat(chat(1)));

    assert_eq!(
        effects,
        vec![Effect::StopAgent(chat(1)), Effect::DeleteChatDraft(chat(1))]
    );
    assert_eq!(f.strips(), vec![Vec::<TabKey>::new()]);
    f.apply(Command::Reopen);
    assert_eq!(f.apply(Command::Reopen), vec![]);
    assert_eq!(f.strips(), vec![vec![file("a.rs")]]);
}

#[test]
fn deleting_a_chat_without_a_tab_drops_it_from_the_reopen_stack() {
    let mut f = Fixture::new();
    let tab = f.open(chat_key(1));
    f.apply(Command::close(tab));

    let effects = f.apply(Command::DeleteChat(chat(1)));

    assert_eq!(effects, vec![Effect::DeleteChatDraft(chat(1))]);
    assert_eq!(f.apply(Command::Reopen), vec![]);
    assert_eq!(f.strips(), vec![Vec::<TabKey>::new()]);
}

// The chat key

#[test]
fn the_chat_key_upgrades_in_place_once_the_session_file_exists() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    let tab = f.open(TabKey::Chat(ChatRef::InMemory(7)));
    f.open(file("b.rs"));

    let upgraded = f.store.upgrade_chat(7, PathBuf::from("/sessions/s1.jsonl"));

    assert!(upgraded);
    assert_eq!(f.layout().find(&chat_key(1)), Some(tab));
    assert_eq!(
        f.strips(),
        vec![vec![file("a.rs"), chat_key(1), file("b.rs")]]
    );
    assert_eq!(
        f.apply(Command::close(tab)),
        vec![Effect::ArchiveChat(chat(1))]
    );
}

#[test]
fn renaming_a_file_or_folder_keeps_its_tabs_in_place() {
    let mut f = Fixture::new();
    let a = f.open(file("src/a.rs"));
    let chat_tab = f.open(chat_key(1));
    let b = f.open(file("src/b.rs"));
    let diff = f.open(TabKey::Diff {
        path: Path::new(ROOT).join("src/b.rs"),
        source: DiffSource::Staged,
    });
    let other = f.open(file("srcs/c.rs"));

    let renamed = f.store.rename_path(
        &root(),
        &Path::new(ROOT).join("src"),
        &Path::new(ROOT).join("lib"),
    );

    assert!(renamed);
    assert_invariants(f.layout());
    assert_eq!(f.layout().find(&file("lib/a.rs")), Some(a));
    assert_eq!(f.layout().find(&file("lib/b.rs")), Some(b));
    assert_eq!(
        f.layout().find(&TabKey::Diff {
            path: Path::new(ROOT).join("lib/b.rs"),
            source: DiffSource::Staged,
        }),
        Some(diff)
    );
    assert_eq!(
        f.layout().find(&file("srcs/c.rs")),
        Some(other),
        "not under src"
    );
    assert_eq!(f.layout().find(&chat_key(1)), Some(chat_tab));
    assert_eq!(f.layout().active_tab(), Some(other));
}

#[test]
fn renaming_onto_an_open_path_keeps_the_renamed_tab_only() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    f.open(file("b.rs"));

    f.store.rename_path(
        &root(),
        &Path::new(ROOT).join("a.rs"),
        &Path::new(ROOT).join("b.rs"),
    );

    assert_invariants(f.layout());
    assert_eq!(f.strips(), vec![vec![file("b.rs")]]);
    assert_eq!(f.layout().find(&file("b.rs")), Some(a));
}

#[test]
fn saving_an_untitled_buffer_turns_its_tab_into_a_file_tab_in_place() {
    let mut f = Fixture::new();
    f.open(chat_key(1));
    let untitled = f.open(TabKey::Untitled(1));
    let b = f.open(file("b.rs"));
    f.apply(Command::Focus(untitled));

    let effects = f.apply(Command::SaveUntitled {
        n: 1,
        path: Path::new(ROOT).join("a.rs"),
    });

    assert_eq!(effects, vec![]);
    assert_eq!(
        f.strips(),
        vec![vec![chat_key(1), file("a.rs"), file("b.rs")]]
    );
    assert_eq!(f.layout().find(&file("a.rs")), Some(untitled));
    assert_eq!(f.layout().active_tab(), Some(untitled));
    assert_eq!(f.layout().find(&file("b.rs")), Some(b));
}

#[test]
fn saving_an_untitled_buffer_as_an_open_file_merges_it_into_that_files_tab() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    f.open(chat_key(1));
    let untitled = f.open(TabKey::Untitled(1));
    f.apply(Command::Split(untitled));

    f.apply(Command::SaveUntitled {
        n: 1,
        path: Path::new(ROOT).join("a.rs"),
    });

    assert_eq!(f.strips(), vec![vec![file("a.rs"), chat_key(1)]]);
    assert_eq!(f.layout().active_tab(), Some(a));
    assert_eq!(f.apply(Command::Reopen), vec![], "nothing to reopen");
    assert_eq!(f.strips(), vec![vec![file("a.rs"), chat_key(1)]]);
}

#[test]
fn saving_an_untitled_buffer_deletes_its_draft_whether_it_stays_or_merges() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    let kept = f.open(TabKey::Untitled(1));
    let merged = f.open(TabKey::Untitled(2));
    for tab in [kept, merged] {
        f.store.set_draft(&root(), tab, Some(Draft::default()));
    }

    let stays = f.apply(Command::SaveUntitled {
        n: 1,
        path: Path::new(ROOT).join("b.rs"),
    });
    let merges = f.apply(Command::SaveUntitled {
        n: 2,
        path: Path::new(ROOT).join("a.rs"),
    });

    assert_eq!(stays, vec![Effect::DeleteDraft(kept)]);
    assert_eq!(f.layout().tab(kept).unwrap().draft(), None);
    assert_eq!(merges, vec![Effect::DeleteDraft(merged)]);
    assert_eq!(f.strips(), vec![vec![file("a.rs"), file("b.rs")]]);
}

#[test]
fn closing_a_tab_whose_buffer_is_kept_as_a_draft_deletes_the_draft() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    let untitled = f.open(TabKey::Untitled(1));
    let b = f.open(file("b.rs"));
    for tab in [a, untitled] {
        f.store.set_draft(&root(), tab, Some(Draft::default()));
    }

    // The app closes a document it already dropped (Don't Save, a deleted file) without asking.
    let closed = [a, untitled, b].map(|tab| f.apply(Command::close(tab)));

    assert_eq!(
        closed,
        [
            vec![Effect::DeleteDraft(a)],
            vec![Effect::DeleteDraft(untitled)],
            vec![],
        ]
    );
}

#[test]
fn upgrading_an_unknown_new_chat_changes_nothing() {
    let mut f = Fixture::new();
    f.open(chat_key(1));
    let before = f.layout().clone();

    assert!(!f.store.upgrade_chat(7, PathBuf::from("/sessions/s2.jsonl")));
    assert_eq!(f.layout(), &before);
}

// Worktrees

#[test]
fn showing_a_tab_of_another_worktree_switches_to_it() {
    let mut f = Fixture::new();
    let other = PathBuf::from("/w/other");
    f.store.insert(other.clone(), Layout::new());
    f.store.apply(
        &other,
        Command::Open {
            key: chat_key(9),
            place: Place::Active,
        },
        &f.world,
    );
    f.store.set_active_worktree(root());
    let tab = f.store.layout(&other).unwrap().find(&chat_key(9)).unwrap();

    let effects = f.store.apply(&other, Command::Focus(tab), &f.world);

    assert_eq!(effects, vec![Effect::SwitchWorktree(other.clone())]);
    assert_eq!(f.store.active_worktree(), Some(other.as_path()));
}

#[test]
fn closing_a_tab_of_another_worktree_does_not_switch_to_it() {
    let mut f = Fixture::new();
    let other = PathBuf::from("/w/other");
    f.store.insert(other.clone(), Layout::new());
    f.store.apply(
        &other,
        Command::Open {
            key: chat_key(9),
            place: Place::Active,
        },
        &f.world,
    );
    f.store.set_active_worktree(root());
    let tab = f.store.layout(&other).unwrap().find(&chat_key(9)).unwrap();

    let effects = f.store.apply(&other, Command::close(tab), &f.world);

    assert_eq!(effects, vec![Effect::ArchiveChat(chat(9))]);
    assert_eq!(f.store.active_worktree(), Some(root().as_path()));
}

#[test]
fn a_worktree_without_a_layout_is_left_alone() {
    let mut f = Fixture::new();
    let unknown = PathBuf::from("/w/unmigrated");

    let effects = f.store.apply(
        &unknown,
        Command::Open {
            key: chat_key(1),
            place: Place::Active,
        },
        &f.world,
    );

    assert_eq!(effects, vec![]);
    assert!(f.store.layout(&unknown).is_none());
}

// The current chat

#[test]
fn the_current_chat_is_the_focused_groups_active_chat() {
    let mut f = Fixture::new();
    f.open(chat_key(1));
    f.open(chat_key(2));

    assert_eq!(f.store.current_chat(&root()), Some(&chat(2)));
}

#[test]
fn the_current_chat_falls_back_to_the_most_recently_focused_chat_tab() {
    let mut f = Fixture::new();
    let one = f.open(chat_key(1));
    f.open(chat_key(2));
    f.apply(Command::Focus(one));
    f.open(file("a.rs"));
    assert_eq!(f.store.current_chat(&root()), Some(&chat(1)));

    f.apply(Command::close(one));
    f.apply(Command::Focus(f.layout().find(&file("a.rs")).unwrap()));
    assert_eq!(f.store.current_chat(&root()), Some(&chat(2)));
}

#[test]
fn there_is_no_current_chat_without_chat_tabs() {
    let mut f = Fixture::new();
    let tab = f.open(chat_key(1));
    f.open(file("a.rs"));
    f.apply(Command::close(tab));

    assert_eq!(f.store.current_chat(&root()), None);
}

// The latest tab

fn open_terminal() -> Command {
    Command::OpenTerminal {
        cwd: root(),
        place: Place::Active,
    }
}

/// The latest of all of the worktree's tabs but `not`.
fn latest_but(f: &Fixture, not: TabId) -> Option<TabId> {
    f.store.latest_tab(&root(), |tab, _| tab != not)
}

#[test]
fn the_latest_tab_is_the_one_in_front_and_then_the_one_that_was_before() {
    let mut f = Fixture::new();
    let [a, b, c] = ["a.rs", "b.rs", "c.rs"].map(|name| f.open(file(name)));
    f.apply(Command::Focus(a));

    assert_eq!(f.store.latest_tab(&root(), |_, _| true), Some(a));
    assert_eq!(latest_but(&f, a), Some(c));

    f.apply(Command::close(c));
    assert_eq!(latest_but(&f, a), Some(b), "the closed one is forgotten");
    f.apply(Command::close(b));
    assert_eq!(latest_but(&f, a), None);
}

#[test]
fn a_tab_opened_behind_is_not_a_later_one() {
    let mut f = Fixture::new();
    let [a, b] = ["a.rs", "b.rs"].map(|name| f.open(file(name)));
    let behind = agents_terminal(&mut f, Place::Active);

    assert_eq!(latest_but(&f, b), Some(a));
    let terminal = |_, tab: &Tab| tab.agents_terminal();
    assert_eq!(f.store.latest_tab(&root(), terminal), Some(behind));
}

#[test]
fn of_tabs_never_in_front_the_first_in_the_strip_is_the_latest() {
    let (mut f, [a, _, c]) = split_fixture();
    f.apply(Command::Focus(a));
    f.apply(open_terminal());
    f.apply(Command::Focus(c));
    f.apply(open_terminal());
    f.apply(Command::Focus(c));
    // What a restart keeps.
    let layout = f.layout().clone();
    let mut strips = tab_ids(&f).into_iter();
    let first = strips.next().unwrap()[2];
    let mut f = Fixture::new();
    f.store.insert(root(), layout);

    let terminal = |_, tab: &Tab| *tab.key() == TabKey::Terminal;
    assert_eq!(f.store.latest_tab(&root(), terminal), Some(first));
    f.apply(Command::Focus(first));
    assert_eq!(latest_but(&f, first), Some(c), "in front at the start");
}

// Other tab kinds

#[test]
fn closing_a_commit_diff_or_the_scratchpad_just_closes_it_and_reopen_brings_it_back() {
    let mut f = Fixture::new();
    let commit = f.open(TabKey::Commit("a1b2c3d".into()));
    let scratchpad = f.open(TabKey::Scratchpad);

    let effects = [
        f.apply(Command::close(commit)),
        f.apply(Command::close(scratchpad)),
    ];
    f.apply(Command::Reopen);
    f.apply(Command::Reopen);

    assert_eq!(effects, [vec![], vec![]]);
    assert_eq!(
        f.strips(),
        vec![vec![TabKey::Commit("a1b2c3d".into()), TabKey::Scratchpad]]
    );
}

// Back and forward

#[test]
fn back_and_forward_retrace_the_tabs_shown_across_kinds_and_groups() {
    let mut f = Fixture::new();
    let commit = TabKey::Commit("a1b2c3d".into());
    f.open(chat_key(1));
    f.open(file("b.rs"));
    let c = f.open(commit.clone());
    f.apply(Command::Split(c));
    f.apply(Command::Focus(f.layout().find(&chat_key(1)).unwrap()));
    assert!(!f.store.can_go(false));

    f.go(true);
    assert_eq!(f.active_key(), Some(commit.clone()));
    assert_eq!(f.layout().group_of(c), Some(f.layout().active_group()));
    f.go(true);
    assert_eq!(f.active_key(), Some(file("b.rs")));
    f.go(true);
    assert_eq!(f.active_key(), Some(chat_key(1)));
    assert!(!f.store.can_go(true));
    assert_eq!(f.go(true), None, "nothing further back");
    assert_eq!(f.active_key(), Some(chat_key(1)));

    f.go(false);
    f.go(false);
    assert_eq!(f.active_key(), Some(commit));
    f.go(false);
    assert_eq!(f.active_key(), Some(chat_key(1)));
    assert!(!f.store.can_go(false));
}

#[test]
fn showing_another_tab_after_going_back_drops_the_forward_history() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    f.open(file("b.rs"));
    f.go(true);
    assert!(f.store.can_go(false));

    f.open(file("c.rs"));

    assert!(!f.store.can_go(false));
    f.go(true);
    assert_eq!(f.active_key(), Some(file("a.rs")));
}

#[test]
fn back_reopens_a_closed_file_or_diff_as_a_preview_and_skips_closed_chats_and_terminals() {
    let mut f = Fixture::new();
    let diff = TabKey::Diff {
        path: Path::new(ROOT).join("a.rs"),
        source: DiffSource::Staged,
    };
    f.open(file("a.rs"));
    f.preview(diff.clone());
    // The next preview replaces the diff's tab.
    f.preview(file("b.rs"));
    let terminal = f.open(TabKey::Terminal);
    let chat = f.open(chat_key(1));
    f.apply(Command::close(chat));
    f.apply(Command::close(terminal));
    assert_eq!(f.active_key(), Some(file("b.rs")));

    f.go(true);

    assert_eq!(f.active_key(), Some(diff.clone()));
    let shown = f.layout().active_tab().unwrap();
    assert!(f.layout().tab(shown).unwrap().preview());
    assert_eq!(f.strips(), vec![vec![file("a.rs"), diff]]);
    f.go(true);
    assert_eq!(f.active_key(), Some(file("a.rs")));
}

/// Two worktrees besides the fixture's, for the shared history.
fn other() -> PathBuf {
    PathBuf::from("/w/other")
}

fn empty() -> PathBuf {
    PathBuf::from("/w/empty")
}

#[test]
fn back_and_forward_cross_worktrees_one_step_per_switch() {
    let mut f = Fixture::new();
    f.add_worktree(&other());
    f.open_in(&other(), chat_key(8));
    f.open(file("a.rs"));
    f.open(file("b.rs"));

    // A click on another worktree's chat: the chat's tab comes to the front there, then the
    // worktree does. What was in front there before was never seen.
    f.open_in(&other(), chat_key(9));
    f.store.watch_front(Some(&other()));

    assert_eq!(f.go(true), Some(root()));
    assert_eq!(f.active_key(), Some(file("b.rs")));
    assert_eq!(f.go(true), Some(root()));
    assert_eq!(f.active_key(), Some(file("a.rs")));
    assert_eq!(f.go(true), None);

    assert_eq!(f.go(false), Some(root()));
    assert_eq!(f.go(false), Some(other()));
    assert_eq!(f.front_of(&other()), Some(chat_key(9)));
    assert_eq!(f.go(false), None);
}

/// Tab ids count from 1 in every worktree, so the same id in two of them is two tabs.
#[test]
fn a_switch_between_tabs_with_the_same_id_is_a_step() {
    let mut f = Fixture::new();
    f.add_worktree(&other());
    let theirs = f.open_in(&other(), TabKey::Terminal);
    let ours = f.open(TabKey::Terminal);
    assert_eq!(ours, theirs);

    f.store.watch_front(Some(&other()));

    assert_eq!(f.go(true), Some(root()));
    assert_eq!(f.go(false), Some(other()));
}

#[test]
fn tabs_opened_in_a_background_worktree_are_no_steps() {
    let mut f = Fixture::new();
    f.add_worktree(&other());
    f.open(file("a.rs"));
    f.open(file("b.rs"));
    f.go(true);

    f.open_in(&other(), file("x.rs"));
    f.open_in(&other(), chat_key(9));
    f.store.watch_front(Some(&root()));

    assert!(!f.store.can_go(true));
    assert_eq!(f.go(false), Some(root()), "the way forward is still there");
    assert_eq!(f.active_key(), Some(file("b.rs")));
}

#[test]
fn an_empty_worktree_is_left_by_back_but_never_a_stop() {
    let mut f = Fixture::new();
    f.add_worktree(&other());
    f.add_worktree(&empty());
    f.open_in(&other(), chat_key(9));
    f.open(file("a.rs"));

    f.store.watch_front(Some(&empty()));
    assert_eq!(f.go(true), Some(root()));
    assert_eq!(f.active_key(), Some(file("a.rs")));
    assert!(!f.store.can_go(false), "nothing to come back to");

    f.store.watch_front(Some(&empty()));
    f.store.watch_front(Some(&other()));
    assert_eq!(f.go(true), Some(root()), "straight past the empty one");
}

/// A remote worktree shows no tabs until its server has listed its chats.
#[test]
fn back_from_a_worktree_whose_tabs_have_not_loaded_returns_to_the_tab_left() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    f.open(file("b.rs"));

    f.store.watch_front(None);

    assert_eq!(f.go(true), Some(root()));
    assert_eq!(f.active_key(), Some(file("b.rs")));
}

#[test]
fn a_closed_file_comes_back_in_its_own_worktree() {
    let mut f = Fixture::new();
    f.add_worktree(&other());
    let theirs = TabKey::File(other().join("x.rs"));
    let x = f.open_in(&other(), theirs.clone());
    f.open_in(&other(), chat_key(9));
    f.store.apply(&other(), Command::Focus(x), &f.world);
    f.store.watch_front(Some(&other()));
    f.open(file("a.rs"));
    f.store.watch_front(Some(&root()));
    f.store.apply(&other(), Command::close(x), &f.world);
    assert_eq!(f.front_of(&other()), Some(chat_key(9)));

    assert_eq!(f.go(true), Some(other()));

    assert_eq!(f.front_of(&other()), Some(theirs));
    assert_eq!(f.strips(), vec![vec![file("a.rs")]], "ours is as it was");
    assert_eq!(f.go(false), Some(root()));
    assert_eq!(f.go(true), Some(other()), "the preview is the same stop");
    assert!(!f.store.can_go(true));
}

#[test]
fn a_removed_worktree_is_no_longer_in_the_history() {
    let mut f = Fixture::new();
    f.add_worktree(&other());
    f.open(file("a.rs"));
    f.open_in(&other(), chat_key(9));
    f.store.watch_front(Some(&other()));

    f.store.retain_workspaces(&[root()]);
    f.store.watch_front(Some(&root()));
    assert!(!f.store.can_go(true));

    f.open(file("b.rs"));
    // Added again, its tabs are numbered from 1 like the old ones.
    f.add_worktree(&other());
    f.open_in(&other(), chat_key(7));
    assert_eq!(f.go(true), Some(root()));
    assert!(!f.store.can_go(true));
}

#[test]
fn the_history_forgets_the_oldest_steps_beyond_its_depth() {
    let mut f = Fixture::new();
    for n in 0..history::DEPTH + 5 {
        f.open(file(&format!("{n}.rs")));
    }

    let steps = std::iter::from_fn(|| f.go(true)).count();

    assert_eq!(steps, history::DEPTH);
    assert_eq!(f.active_key(), Some(file("4.rs")));
}

#[test]
fn an_unsaved_untitled_buffer_asks_first_and_does_not_come_back() {
    let mut f = Fixture::new();
    let tab = f.open(TabKey::Untitled(1));
    f.world.unsaved.insert(DocRef::Untitled(1));

    let effects = f.apply(Command::close(tab));
    assert_eq!(
        confirm_items(&effects),
        vec![ConfirmItem::UnsavedDocument(DocRef::Untitled(1))]
    );
    let effects = f.apply(agree(effects));

    assert_eq!(effects, vec![Effect::DeleteDraft(tab)]);
    assert_eq!(f.apply(Command::Reopen), vec![]);
    assert_eq!(f.strips(), vec![Vec::<TabKey>::new()]);
}

// Browser tabs

const APP: &str = "http://localhost:3000/";
const DOCS: &str = "https://docs.rs/";

/// Opens a page on `url` and returns its tab, as the app learns it.
fn browse(f: &mut Fixture, url: &str, place: Place, reveal: Reveal) -> TabId {
    let effects = f.apply(Command::OpenBrowser {
        url: Some(url.into()),
        place,
        reveal,
    });
    let [Effect::BrowserOpened(tab)] = effects[..] else {
        panic!("expected the new tab, got {effects:?}")
    };
    assert_eq!(url_of(f, tab), Some(url));
    tab
}

fn url_of(f: &Fixture, tab: TabId) -> Option<&str> {
    f.layout().tab(tab)?.url()
}

fn title_of(f: &Fixture, tab: TabId) -> Option<&str> {
    f.layout().tab(tab)?.title()
}

/// The tab ids of each group, left to right.
fn tab_ids(f: &Fixture) -> Vec<Vec<TabId>> {
    let layout = f.layout();
    let groups = layout.groups().into_iter();
    groups
        .map(|g| layout.group(g).unwrap().tabs().to_vec())
        .collect()
}

#[test]
fn a_new_browser_tab_opens_in_front_at_the_end_of_the_active_group() {
    let (mut f, [a, b, c]) = split_fixture();
    f.apply(Command::Focus(a));

    let effects = f.apply(Command::OpenBrowser {
        url: None,
        place: Place::Active,
        reveal: Reveal::Focus,
    });

    let tab = f.layout().active_tab().unwrap();
    assert_eq!(effects, vec![Effect::BrowserOpened(tab)]);
    assert_eq!(tab_ids(&f), vec![vec![a, b, tab], vec![c]]);
    assert_eq!(f.active_key(), Some(TabKey::Browser));
    assert_eq!((url_of(&f, tab), title_of(&f, tab)), (None, None));
}

#[test]
fn two_browser_tabs_can_show_the_same_url() {
    let mut f = Fixture::new();

    let first = browse(&mut f, APP, Place::Active, Reveal::Focus);
    let second = browse(&mut f, APP, Place::Active, Reveal::Focus);

    assert_ne!(first, second);
    assert_eq!(tab_ids(&f), vec![vec![first, second]]);
}

#[test]
fn a_popup_opens_right_after_the_page_that_opened_it() {
    let (mut f, [a, b, c]) = split_fixture();
    f.apply(Command::Focus(a));
    let source = browse(&mut f, APP, Place::After(a), Reveal::Focus);
    f.apply(Command::Focus(c));

    let popup = browse(&mut f, DOCS, Place::After(source), Reveal::Focus);

    assert_eq!(tab_ids(&f), vec![vec![a, source, popup, b], vec![c]]);
    assert_eq!(f.layout().active_tab(), Some(popup));
}

#[test]
fn a_browser_tab_never_lands_among_pinned_tabs() {
    let mut f = Fixture::new();
    let first = browse(&mut f, APP, Place::Active, Reveal::Focus);
    let second = browse(&mut f, APP, Place::Active, Reveal::Focus);
    let other = f.open(file("a.rs"));
    f.apply(Command::Pin(first));
    f.apply(Command::Pin(second));

    let popup = browse(&mut f, DOCS, Place::After(first), Reveal::Background);

    assert_eq!(tab_ids(&f), vec![vec![first, second, popup, other]]);
}

#[test]
fn a_page_opened_beside_goes_to_the_other_group_only_while_split() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));

    let alone = browse(&mut f, APP, Place::Beside, Reveal::Focus);
    assert_eq!(tab_ids(&f), vec![vec![a, alone]], "it splits nothing");

    f.apply(Command::Split(alone));
    f.apply(Command::Focus(a));
    let beside = browse(&mut f, APP, Place::Beside, Reveal::Focus);
    assert_eq!(tab_ids(&f), vec![vec![a], vec![alone, beside]]);
    assert_eq!(f.layout().active_tab(), Some(beside));
}

#[test]
fn a_background_page_changes_neither_groups_active_tab_nor_the_focused_group() {
    let (mut f, [a, b, c]) = split_fixture();
    let [left, right] = f.layout().groups()[..] else {
        panic!("two groups")
    };

    let in_left = browse(&mut f, APP, Place::In(left), Reveal::Background);
    let in_right = browse(&mut f, APP, Place::In(right), Reveal::Background);
    let popup = browse(&mut f, APP, Place::After(a), Reveal::Background);

    assert_eq!(
        tab_ids(&f),
        vec![vec![a, popup, b, in_left], vec![c, in_right]]
    );
    assert_eq!(f.layout().active_group(), right);
    assert_eq!(f.layout().group(left).unwrap().active(), Some(b));
    assert_eq!(f.layout().group(right).unwrap().active(), Some(c));
}

#[test]
fn a_page_shown_in_front_of_a_given_group_leaves_the_focused_group() {
    let (mut f, [a, b, c]) = split_fixture();
    let [left, right] = f.layout().groups()[..] else {
        panic!("two groups")
    };

    let page = browse(&mut f, APP, Place::In(left), Reveal::Front);

    assert_eq!(tab_ids(&f), vec![vec![a, b, page], vec![c]]);
    assert_eq!(f.layout().group(left).unwrap().active(), Some(page));
    assert_eq!(f.layout().active_group(), right);
    assert_eq!(f.layout().active_tab(), Some(c));
}

#[test]
fn a_page_for_a_group_that_is_gone_opens_in_the_active_group() {
    let (mut f, [a, b, c]) = split_fixture();
    let right = f.layout().active_group();
    f.apply(Command::close(c));

    let page = browse(&mut f, APP, Place::In(right), Reveal::Background);

    assert_eq!(tab_ids(&f), vec![vec![a, b, page]]);
}

#[test]
fn only_a_focused_page_brings_its_worktree_to_the_front() {
    let mut f = Fixture::new();
    f.add_worktree(&other());
    let open = |reveal| Command::OpenBrowser {
        url: Some(APP.into()),
        place: Place::Active,
        reveal,
    };

    for reveal in [Reveal::Background, Reveal::Front] {
        f.store.apply(&other(), open(reveal), &f.world);
        assert_eq!(f.store.active_worktree(), Some(root().as_path()));
    }

    let effects = f.store.apply(&other(), open(Reveal::Focus), &f.world);
    assert_eq!(effects[0], Effect::SwitchWorktree(other()));
    assert_eq!(f.store.active_worktree(), Some(other().as_path()));
}

#[test]
fn a_browser_tab_keeps_its_pages_last_url_and_title() {
    let mut f = Fixture::new();
    let page = browse(&mut f, APP, Place::Active, Reveal::Focus);
    let twin = browse(&mut f, APP, Place::Active, Reveal::Focus);
    let doc = f.open(file("a.rs"));
    let set = |f: &mut Fixture, tab, url: &str, title: &str| {
        f.store
            .set_browser_page(&root(), tab, Some(url.into()), Some(title.into()))
    };

    assert!(set(&mut f, page, DOCS, "Docs"));
    assert!(!set(&mut f, page, DOCS, "Docs"), "nothing new to save");
    assert!(!set(&mut f, doc, DOCS, "Docs"), "not a browser tab");

    assert_eq!(url_of(&f, page), Some(DOCS));
    assert_eq!(title_of(&f, page), Some("Docs"));
    assert_eq!((url_of(&f, twin), title_of(&f, twin)), (Some(APP), None));
    assert_eq!((url_of(&f, doc), title_of(&f, doc)), (None, None));

    // The next page has no title: the last one's goes.
    assert!(set(&mut f, page, APP, ""));
    assert_eq!((url_of(&f, page), title_of(&f, page)), (Some(APP), None));
}

#[test]
fn a_browser_tab_is_never_a_preview() {
    let mut f = Fixture::new();
    let preview = f.preview(file("a.rs"));

    let page = f.preview(TabKey::Browser);

    assert!(!f.layout().tab(page).unwrap().preview());
    assert_eq!(tab_ids(&f), vec![vec![preview, page]]);
}

#[test]
fn browser_tabs_pin_split_move_and_reorder_like_other_tabs() {
    let mut f = Fixture::new();
    let a = f.open(file("a.rs"));
    let one = browse(&mut f, APP, Place::Active, Reveal::Focus);
    let two = browse(&mut f, DOCS, Place::Active, Reveal::Focus);

    f.apply(Command::Reorder { tab: two, index: 0 });
    assert_eq!(tab_ids(&f), vec![vec![two, a, one]]);
    f.apply(Command::Pin(one));
    assert_eq!(tab_ids(&f), vec![vec![one, two, a]]);
    assert_eq!(f.apply(Command::close(one)), vec![], "a pinned page stays");
    f.apply(Command::Split(two));
    assert_eq!(tab_ids(&f), vec![vec![one, a], vec![two]]);
    let left = f.layout().groups()[0];
    f.apply(Command::Move {
        tab: two,
        group: left,
        index: 1,
    });
    assert_eq!(tab_ids(&f), vec![vec![one, two, a]]);
    assert_eq!(url_of(&f, two), Some(DOCS));
}

#[test]
fn closing_a_browser_tab_ends_its_page_without_asking() {
    let mut f = Fixture::new();
    let page = browse(&mut f, APP, Place::Active, Reveal::Focus);

    let effects = f.apply(Command::close(page));

    assert_eq!(effects, vec![Effect::EndPage(page)]);
    assert_eq!(f.strips(), vec![Vec::<TabKey>::new()]);
}

#[test]
fn bulk_closes_end_the_pages_they_cover_but_close_all_editor_tabs_leaves_them() {
    let mut f = Fixture::new();
    let pinned = browse(&mut f, APP, Place::Active, Reveal::Focus);
    f.apply(Command::Pin(pinned));
    let one = browse(&mut f, APP, Place::Active, Reveal::Focus);
    let a = f.open(file("a.rs"));
    let two = browse(&mut f, APP, Place::Active, Reveal::Focus);

    assert_eq!(
        f.apply(Command::close_to_right(a)),
        vec![Effect::EndPage(two)]
    );
    assert_eq!(
        f.apply(Command::close_others(a)),
        vec![Effect::EndPage(one)]
    );
    assert_eq!(f.apply(Command::close_editor_tabs()), vec![]);
    assert_eq!(tab_ids(&f), vec![vec![pinned]]);
}

#[test]
fn reopen_brings_a_page_back_at_its_place_with_its_last_url_and_title() {
    let (mut f, [a, b, c]) = split_fixture();
    let page = browse(&mut f, APP, Place::After(a), Reveal::Focus);
    f.store
        .set_browser_page(&root(), page, Some(DOCS.into()), Some("Docs".into()));
    f.apply(Command::close(page));
    f.apply(Command::Focus(c));

    let effects = f.apply(Command::Reopen);

    let again = f.layout().active_tab().unwrap();
    assert_ne!(again, page, "it is a new page");
    assert_eq!(effects, vec![Effect::BrowserOpened(again)]);
    assert_eq!(tab_ids(&f), vec![vec![a, again, b], vec![c]]);
    assert_eq!(f.active_key(), Some(TabKey::Browser));
    assert_eq!(url_of(&f, again), Some(DOCS));
    assert_eq!(title_of(&f, again), Some("Docs"));
}

#[test]
fn reopen_brings_back_each_of_two_pages_on_the_same_url() {
    let mut f = Fixture::new();
    for _ in 0..2 {
        browse(&mut f, APP, Place::Active, Reveal::Focus);
    }
    let first = tab_ids(&f)[0][0];
    f.apply(Command::close(first));

    f.apply(Command::Reopen);

    assert_eq!(f.strips(), vec![vec![TabKey::Browser, TabKey::Browser]]);
}

#[test]
fn back_and_forward_visit_open_pages_and_skip_closed_ones() {
    let mut f = Fixture::new();
    f.open(file("a.rs"));
    let kept = browse(&mut f, APP, Place::Active, Reveal::Focus);
    let closed = browse(&mut f, APP, Place::Active, Reveal::Focus);
    f.open(file("b.rs"));
    f.apply(Command::close(closed));

    f.go(true);
    assert_eq!(f.layout().active_tab(), Some(kept), "past the closed page");
    f.go(true);
    assert_eq!(f.active_key(), Some(file("a.rs")));
    f.go(false);
    assert_eq!(f.layout().active_tab(), Some(kept));
    f.go(false);
    assert_eq!(f.active_key(), Some(file("b.rs")));
}

// Invariants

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
}

#[test]
fn invariants_hold_after_any_sequence_of_commands() {
    let keys = [
        chat_key(1),
        chat_key(2),
        TabKey::Chat(ChatRef::InMemory(3)),
        file("a.rs"),
        file("b.rs"),
        TabKey::Diff {
            path: Path::new(ROOT).join("a.rs"),
            source: DiffSource::WorkTree,
        },
        TabKey::Commit("c0ffee".into()),
        TabKey::Untitled(1),
        TabKey::Terminal,
        TabKey::Browser,
        TabKey::Scratchpad,
    ];
    for seed in 0..200 {
        let mut rng = Lcg(seed);
        let mut f = Fixture::new();
        for _ in 0..60 {
            let layout = f.layout();
            let all: Vec<TabId> = layout
                .groups()
                .iter()
                .flat_map(|g| layout.group(*g).unwrap().tabs().to_vec())
                .collect();
            let tab = all.get(rng.below(all.len())).copied().unwrap_or(TabId(999));
            let groups = layout.groups();
            let group = groups[rng.below(groups.len())];
            let key = keys[rng.below(keys.len())].clone();
            let place = [
                Place::Active,
                Place::Other,
                Place::Beside,
                Place::After(tab),
                Place::In(group),
            ][rng.below(5)]
            .clone();
            let command = match rng.below(24) {
                n @ (19 | 20) => {
                    f.go(n == 19);
                    continue;
                }
                0 => Command::Open { key, place },
                1 => Command::Preview { key, place },
                2 => Command::Route { key, from: tab },
                3 => Command::Focus(tab),
                4 => Command::close(tab),
                5 => Command::close_others(tab),
                6 => Command::close_to_right(tab),
                7 => Command::Promote(tab),
                8 => Command::Pin(tab),
                9 => Command::Unpin(tab),
                10 => Command::Move {
                    tab,
                    group,
                    index: rng.below(6),
                },
                11 => Command::Split(tab),
                12 => Command::Merge,
                13 => Command::Reorder {
                    tab,
                    index: rng.below(6),
                },
                14 => Command::Reopen,
                15 => Command::DeleteChat(chat(1)),
                16 => Command::NewUntitled,
                17 => Command::SaveUntitled {
                    n: 1 + rng.below(2) as u32,
                    path: Path::new(ROOT).join(["a.rs", "b.rs", "c.rs"][rng.below(3)]),
                },
                18 => Command::close_editor_tabs(),
                21 => Command::OpenBrowser {
                    url: None,
                    place,
                    reveal: [Reveal::Focus, Reveal::Front, Reveal::Background][rng.below(3)],
                },
                22 => Command::OpenAgentTerminal { place },
                _ => Command::Open {
                    key,
                    place: Place::Active,
                },
            };
            // `Fixture::apply` checks the invariants after every command.
            let effects = f.apply(command);
            if let [Effect::Confirm(confirm)] = &effects[..] {
                f.apply(confirm.then.clone());
            }
        }
    }
}

// Purity

#[test]
fn the_layout_module_has_no_ui_dependency_and_does_no_io() {
    let sources = [
        ("mod.rs", include_str!("mod.rs")),
        ("model.rs", include_str!("model.rs")),
        ("ops.rs", include_str!("ops.rs")),
        ("history.rs", include_str!("history.rs")),
        ("reconcile.rs", include_str!("reconcile.rs")),
        ("migrate.rs", include_str!("migrate.rs")),
        ("status.rs", include_str!("status.rs")),
    ];
    for (name, source) in sources {
        for banned in [
            "egui",
            "eframe",
            "std::fs",
            "std::io",
            "std::net",
            "std::process",
            "std::thread",
            "SystemTime",
            "Instant",
            "crate::",
        ] {
            assert!(!source.contains(banned), "{name} mentions {banned}");
        }
    }
}
