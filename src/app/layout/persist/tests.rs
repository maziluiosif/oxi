//! Seam 2 for `layout.json`: save and load through a temporary directory, the debounce with
//! an injected clock, and the side-folder naming.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use super::super::tests::split_ids;
use super::super::{
    ChatFacts, ChatList, ChatRef, Command, DocRef, Facts, Place, Presence, Reveal, Side, TabId,
    TabKey,
};
use super::*;

const ROOT: &str = "/w/proj";

/// A folder of its own for each test, removed afterwards.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = crate::fsutil::unique_temp_path(
            &std::env::temp_dir(),
            &format!("oxi-layout-{name}"),
            "d",
        );
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn json(&self) -> PathBuf {
        self.0.join(FILE_NAME)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Chats are idle and not owned unless listed in `owned`.
#[derive(Default)]
struct World {
    owned: Vec<ChatRef>,
}

impl Facts for World {
    fn chat(&self, chat: &ChatRef) -> ChatFacts {
        ChatFacts {
            owner: self.owned.contains(chat).then(|| session(99)),
            ..ChatFacts::default()
        }
    }

    fn unsaved(&self, _doc: &DocRef) -> bool {
        false
    }

    fn terminal_busy(&self, _tab: TabId) -> bool {
        false
    }
}

fn root() -> PathBuf {
    PathBuf::from(ROOT)
}

fn session(n: u32) -> ChatRef {
    ChatRef::SessionFile(PathBuf::from(format!("/sessions/s{n}.jsonl")))
}

fn file(name: &str) -> TabKey {
    TabKey::File(Path::new(ROOT).join(name))
}

/// A store with one active worktree, an empty layout, and `world`'s answers.
struct Fixture {
    store: LayoutStore,
    world: World,
}

impl Fixture {
    fn new() -> Self {
        let mut store = LayoutStore::default();
        store.insert(root(), Layout::new());
        store.set_active_worktree(root());
        Self {
            store,
            world: World::default(),
        }
    }

    fn apply(&mut self, command: Command) {
        self.store.apply(&root(), command, &self.world);
    }

    fn open(&mut self, key: TabKey) -> TabId {
        self.apply(Command::Open {
            key: key.clone(),
            place: Place::Active,
        });
        self.find(&key)
    }

    fn preview(&mut self, key: TabKey) -> TabId {
        self.apply(Command::Preview {
            key: key.clone(),
            place: Place::Active,
        });
        self.find(&key)
    }

    fn find(&self, key: &TabKey) -> TabId {
        self.layout().find(key).expect("open")
    }

    fn layout(&self) -> &Layout {
        self.store
            .layout(&root())
            .expect("the worktree has a layout")
    }

    fn file(&self) -> LayoutFile {
        let mut file = LayoutFile::default();
        self.store.save_into(&mut file);
        file
    }
}

/// Writes `file` at `path` the way quitting does.
fn save(path: &Path, file: &LayoutFile) {
    let (mut json, _) = LayoutJson::load(path.to_path_buf(), SystemTime::now());
    json.changed(Instant::now());
    assert!(json.flush(file).unwrap(), "a change is written");
}

fn load(path: &Path) -> Loaded {
    LayoutJson::load(path.to_path_buf(), SystemTime::now()).1
}

#[test]
fn layouts_and_global_state_survive_a_save_and_load() {
    let dir = TempDir::new("round-trip");
    let mut fx = Fixture::new();
    let pinned_chat = fx.open(TabKey::Chat(session(1)));
    fx.apply(Command::Pin(pinned_chat));
    fx.store
        .record_outcome(&root(), pinned_chat, Outcome::Failed);
    for (n, outcome) in [(2, Outcome::Stopped), (3, Outcome::Done)] {
        let chat = fx.open(TabKey::Chat(session(n)));
        fx.store.record_outcome(&root(), chat, outcome);
    }
    let unseen = fx.find(&TabKey::Chat(session(3)));
    assert!(fx.store.set_unseen(&root(), unseen, true));
    fx.open(TabKey::Chat(session(4)));
    fx.open(file("a.rs"));
    fx.open(TabKey::Untitled(1));
    fx.open(TabKey::Terminal);
    fx.open(TabKey::Scratchpad);
    let moved = fx.open(file("b.rs"));
    fx.apply(Command::MoveToOther(moved));
    fx.preview(file("c.rs"));
    let mut file = fx.file();
    file.migrated_v1 = true;
    file.last_visited.insert(root(), 1_765_700_000);
    file.archived_at
        .insert(PathBuf::from("/sessions/s9.jsonl"), 1_765_695_000);

    save(&dir.json(), &file);
    let loaded = load(&dir.json());

    assert!(!loaded.rebuild);
    assert_eq!(loaded.file, file);
    let store = LayoutStore::from_file(&loaded.file);
    assert_eq!(store.layout(&root()), Some(fx.layout()));
    assert!(store.layout(&root()).unwrap().tab(unseen).unwrap().unseen());
    assert_eq!(store.active_worktree(), Some(root().as_path()));
}

#[test]
fn a_dragged_split_ratio_survives_a_restart_unchanged() {
    for drag in [0.05, 0.15, 0.2, 0.35, 0.8, 0.85, 0.95] {
        let dir = TempDir::new("split-ratio");
        let mut fx = Fixture::new();
        fx.open(file("a.rs"));
        let moved = fx.open(file("b.rs"));
        fx.apply(Command::MoveToOther(moved));
        let split = fx.layout().tree().split_id().unwrap();
        fx.apply(Command::Resize { split, ratio: drag });
        let dragged = fx.layout().split_ratio();

        save(&dir.json(), &fx.file());
        let mut store = LayoutStore::from_file(&load(&dir.json()).file);
        let chats = ChatList {
            sessions: &[],
            last_active: None,
            now: 0,
        };
        store.chats_loaded(&root(), &chats, &HashMap::<PathBuf, Presence>::new());

        assert_eq!(
            store.layout(&root()).unwrap().split_ratio(),
            dragged,
            "dragged to {drag}"
        );
    }
}

/// Saves `fx`'s layouts, then starts from the file as oxi does: loaded and reconciled.
fn restart(fx: &Fixture) -> LayoutStore {
    let dir = TempDir::new("restart");
    save(&dir.json(), &fx.file());
    start(&dir.json())
}

/// The layouts of the file at `path`, loaded and reconciled.
fn start(path: &Path) -> LayoutStore {
    let loaded = load(path);
    assert!(!loaded.rebuild, "the file is readable");
    let mut store = LayoutStore::from_file(&loaded.file);
    let chats = ChatList {
        sessions: &[],
        last_active: None,
        now: 0,
    };
    store.chats_loaded(&root(), &chats, &HashMap::<PathBuf, Presence>::new());
    store
}

/// Opens file `name` beside file `beside`, splitting that one's group on `side`.
fn split_beside(fx: &mut Fixture, beside: &str, side: Side, name: &str) {
    let group = fx.layout().group_of(fx.find(&file(beside))).expect("open");
    let tab = fx.open(file(name));
    fx.apply(Command::SplitGroup { tab, group, side });
}

/// `a | ((b / c) / (d | e))`, each group with one file, the splits at 0.3, 0.6, 0.45 and 1/6.
fn nested_fixture() -> Fixture {
    let mut fx = Fixture::new();
    fx.open(file("a"));
    split_beside(&mut fx, "a", Side::Right, "b");
    split_beside(&mut fx, "b", Side::Bottom, "d");
    split_beside(&mut fx, "b", Side::Bottom, "c");
    split_beside(&mut fx, "d", Side::Right, "e");
    let mut names = Vec::new();
    split_ids(fx.layout().tree(), &mut names);
    assert_eq!(names.len(), 4);
    for (split, ratio) in names.into_iter().zip([0.3, 0.6, 0.45, 1.0 / 6.0]) {
        fx.apply(Command::Resize { split, ratio });
    }
    fx
}

#[test]
fn nested_splits_survive_a_restart_unchanged() {
    let fx = nested_fixture();

    let store = restart(&fx);

    assert_eq!(store.layout(&root()), Some(fx.layout()));
}

#[test]
fn a_split_is_saved_with_its_direction() {
    let mut fx = Fixture::new();
    fx.open(file("a"));
    split_beside(&mut fx, "a", Side::Right, "b");
    split_beside(&mut fx, "b", Side::Top, "c");
    let groups = fx.layout().groups();
    let [a, c, b] = groups[..] else {
        panic!("three groups")
    };
    let leaf = |group: GroupId| serde_json::json!({ "leaf": format!("g{}", group.0) });

    let written = serde_json::to_value(encode_layout(fx.layout())).unwrap();

    assert_eq!(
        written["root"],
        serde_json::json!({ "split": {
            "dir": "h", "ratio": 0.5,
            "a": leaf(a),
            "b": { "split": { "dir": "v", "ratio": 0.5, "a": leaf(c), "b": leaf(b) } },
        } })
    );
}

#[test]
fn after_a_restart_groups_without_the_focus_yet_come_last_in_reading_order() {
    // Focused last before the restart: `e`, then `c`.
    let mut fx = nested_fixture();
    for name in ["c", "e", "b"] {
        fx.apply(Command::Focus(fx.find(&file(name))));
    }

    let mut store = restart(&fx);

    let order = |store: &LayoutStore| -> Vec<TabKey> {
        let layout = store.layout(&root()).unwrap();
        let groups = layout.groups_by_recency().into_iter();
        groups
            .map(|g| {
                let tab = layout.group(g).unwrap().active().unwrap();
                layout.tab(tab).unwrap().key().clone()
            })
            .collect()
    };
    assert_eq!(order(&store), ["b", "a", "c", "d", "e"].map(file));

    let d = fx.find(&file("d"));
    store.apply(&root(), Command::Focus(d), &World::default());
    assert_eq!(order(&store), ["d", "b", "a", "c", "e"].map(file));
}

#[test]
fn a_nested_group_with_nothing_to_save_is_left_out_and_the_group_focused_before_is_active() {
    let mut fx = nested_fixture();
    fx.apply(Command::Focus(fx.find(&file("c"))));
    let commit = fx.open(TabKey::Commit("abc123".into()));
    let group = fx.layout().group_of(fx.find(&file("e"))).unwrap();
    fx.apply(Command::SplitGroup {
        tab: commit,
        group,
        side: Side::Bottom,
    });
    assert_eq!(fx.layout().groups().len(), 6);

    let store = restart(&fx);

    let layout = store.layout(&root()).unwrap();
    assert_eq!(layout.tree(), nested_fixture().layout().tree());
    assert_eq!(active_key(layout), Some(file("c")));
}

/// A worktree with files `a` to `d` in groups g1 to g4, and `tree` as its split tree.
fn with_tree(tree: &str) -> LayoutStore {
    let dir = TempDir::new("damaged-tree");
    let json = format!(
        r#"{{
            "version": 1,
            "worktrees": {{ "/w/proj": {{
                {tree}
                "active_group": "g2",
                "groups": {{
                    "g1": {{ "tabs": ["t1"], "active": "t1" }},
                    "g2": {{ "tabs": ["t2"], "active": "t2" }},
                    "g3": {{ "tabs": ["t3"], "active": "t3" }},
                    "g4": {{ "tabs": ["t4"], "active": "t4" }}
                }},
                "tabs": {{
                    "t1": {{ "kind": "file", "path": "/w/proj/a" }},
                    "t2": {{ "kind": "file", "path": "/w/proj/b" }},
                    "t3": {{ "kind": "file", "path": "/w/proj/c" }},
                    "t4": {{ "kind": "file", "path": "/w/proj/d" }}
                }}
            }} }}
        }}"#
    );
    fs::write(dir.json(), json).unwrap();
    start(&dir.json())
}

#[test]
fn a_damaged_split_loads_with_every_tab() {
    // What the inner split says of itself, and the direction and ratio it gets.
    for (inner, dir, ratio) in [
        (r#""dir": "v", "ratio": 0.3,"#, SplitDir::TopBottom, 0.3),
        (r#""dir": "v", "ratio": 7,"#, SplitDir::TopBottom, 0.95),
        (r#""dir": "v", "ratio": 1e300,"#, SplitDir::TopBottom, 0.95),
        (r#""dir": "v", "ratio": null,"#, SplitDir::TopBottom, 0.5),
        (r#""dir": "v", "ratio": "half","#, SplitDir::TopBottom, 0.5),
        (r#""dir": "v","#, SplitDir::TopBottom, 0.5),
        (r#""dir": "z", "ratio": 0.3,"#, SplitDir::SideBySide, 0.3),
        (r#""dir": 4, "ratio": 0.3,"#, SplitDir::SideBySide, 0.3),
        (r#""ratio": 0.3,"#, SplitDir::SideBySide, 0.3),
    ] {
        let store = with_tree(&format!(
            r#""root": {{ "split": {{ "dir": "v", "ratio": 0.4,
                "a": {{ "split": {{ {inner} "a": {{ "leaf": "g1" }}, "b": {{ "leaf": "g2" }} }} }},
                "b": {{ "split": {{ "dir": "h", "ratio": 0.6,
                    "a": {{ "leaf": "g3" }}, "b": {{ "leaf": "g4" }} }} }} }} }},"#
        ));

        let layout = store.layout(&root()).unwrap();
        assert_eq!(
            keys(layout),
            ["a", "b", "c", "d"].map(|name| vec![file(name)]),
            "{inner}"
        );
        assert_eq!(active_key(layout), Some(file("b")));
        let SplitNode::Split { a, .. } = layout.tree() else {
            panic!("a split")
        };
        let SplitNode::Split {
            dir: loaded,
            ratio: share,
            ..
        } = **a
        else {
            panic!("a nested split")
        };
        assert_eq!((loaded, share), (dir, ratio), "{inner}");
    }
}

#[test]
fn a_split_tree_that_cannot_be_read_loads_with_every_group() {
    for tree in [
        "",
        r#""root": null,"#,
        r#""root": { "grid": [] },"#,
        r#""root": { "leaf": "g2" },"#,
        r#""root": { "leaf": "nine" },"#,
        r#""root": { "split": { "dir": "h", "ratio": 0.5, "a": { "leaf": "g1" } } },"#,
        r#""root": { "split": { "dir": "h", "ratio": 0.5,
            "a": { "leaf": "g1" }, "b": { "leaf": "g1" } } },"#,
    ] {
        let store = with_tree(tree);

        let layout = store.layout(&root()).unwrap();
        let mut found = keys(layout).concat();
        found.sort_by_key(|key| format!("{key:?}"));
        assert_eq!(found, ["a", "b", "c", "d"].map(file), "{tree}");
        assert_eq!(layout.groups().len(), 4, "{tree}");
        assert_eq!(active_key(layout), Some(file("b")), "{tree}");
    }
}

#[test]
fn terminal_tabs_keep_their_directory_and_title_across_a_save_and_load() {
    let dir = TempDir::new("terminal-cwd");
    let mut fx = Fixture::new();
    let cwd = root().join("server");
    fx.apply(Command::OpenTerminal {
        cwd: cwd.clone(),
        place: Place::Active,
    });
    let tab = fx.layout().active_tab().unwrap();
    assert!(fx.store.set_terminal_title(&root(), tab, "zsh".into()));
    assert!(
        !fx.store.set_terminal_title(&root(), tab, "zsh".into()),
        "the same title is no change"
    );

    save(&dir.json(), &fx.file());

    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.json()).unwrap()).unwrap();
    assert_eq!(
        written["worktrees"][ROOT]["tabs"]["t1"],
        serde_json::json!({ "kind": "terminal", "cwd": cwd, "title": "zsh" })
    );
    let loaded = load(&dir.json()).file;
    let layout = &loaded.worktrees[&root()];
    assert_eq!(layout.tab(tab).unwrap().cwd(), Some(cwd.as_path()));
    assert_eq!(layout.tab(tab).unwrap().title(), Some("zsh"));
}

#[test]
fn a_terminal_tabs_name_is_saved_apart_from_its_title() {
    let dir = TempDir::new("terminal-name");
    let mut fx = Fixture::new();
    fx.apply(Command::OpenTerminal {
        cwd: root(),
        place: Place::Active,
    });
    let tab = fx.layout().active_tab().unwrap();
    fx.store.set_terminal_title(&root(), tab, "zsh".into());
    let mut name = |name: &str| fx.store.set_terminal_name(&root(), tab, name);
    assert!(name(" api server "));
    assert!(!name("api server"), "the same name is no change");

    save(&dir.json(), &fx.file());

    let loaded = load(&dir.json()).file;
    let loaded = loaded.worktrees[&root()].tab(tab).unwrap();
    assert_eq!(loaded.name(), Some("api server"));
    assert_eq!(loaded.title(), Some("zsh"));

    assert!(fx.store.set_terminal_name(&root(), tab, " "));
    assert_eq!(fx.layout().tab(tab).unwrap().name(), None);
}

#[test]
fn an_agents_terminal_is_not_saved_and_its_group_shows_the_tab_before_it() {
    let dir = TempDir::new("agents-terminal");
    let mut fx = Fixture::new();
    let kept = fx.open(file("a.rs"));
    fx.apply(Command::OpenAgentTerminal {
        place: Place::Active,
    });
    let tabs = fx
        .layout()
        .group(fx.layout().active_group())
        .unwrap()
        .tabs();
    let [_, agents] = tabs[..] else {
        panic!("two tabs")
    };
    fx.apply(Command::Focus(agents));
    fx.store.set_terminal_name(&root(), agents, "server");

    save(&dir.json(), &fx.file());

    let loaded = load(&dir.json()).file;
    let layout = &loaded.worktrees[&root()];
    assert_eq!(layout.group(layout.active_group()).unwrap().tabs(), [kept]);
    assert_eq!(layout.active_tab(), Some(kept));
}

#[test]
fn browser_tabs_keep_their_url_and_title_across_a_save_and_load() {
    let dir = TempDir::new("browser");
    let mut fx = Fixture::new();
    let url = "http://localhost:3000/?q=a%20b#top";
    for url in [Some(url.to_string()), None] {
        fx.apply(Command::OpenBrowser {
            url,
            place: Place::Active,
            reveal: Reveal::Focus,
        });
    }
    let tabs = fx.layout().group(fx.layout().active_group()).unwrap();
    let [page, blank] = tabs.tabs()[..] else {
        panic!("two tabs")
    };
    fx.store
        .set_browser_page(&root(), page, Some(url.into()), Some("My app".into()));
    fx.apply(Command::Pin(page));

    save(&dir.json(), &fx.file());

    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.json()).unwrap()).unwrap();
    assert_eq!(
        written["worktrees"][ROOT]["tabs"],
        serde_json::json!({
            "t1": { "kind": "browser", "url": url, "title": "My app", "pinned": true },
            "t2": { "kind": "browser" },
        })
    );
    // Loaded as the app loads it: read, then reconciled.
    let mut store = LayoutStore::from_file(&load(&dir.json()).file);
    let chats = ChatList {
        sessions: &[],
        last_active: None,
        now: 0,
    };
    store.chats_loaded(&root(), &chats, &HashMap::<PathBuf, Presence>::new());
    let layout = store.layout(&root()).unwrap();
    assert_eq!(layout, fx.layout());
    assert_eq!(layout.tab(page).unwrap().url(), Some(url));
    assert_eq!(layout.tab(page).unwrap().title(), Some("My app"));
    assert_eq!(layout.tab(blank).unwrap().url(), None);
}

#[test]
fn an_unsaved_buffers_draft_and_its_files_disk_stamp_survive_a_save_and_load() {
    let dir = TempDir::new("drafts");
    let mut fx = Fixture::new();
    let edited = fx.open(file("a.rs"));
    let untitled = fx.open(TabKey::Untitled(1));
    let clean = fx.open(file("b.rs"));
    let stamp = DiskStamp {
        mtime: 1_765_690_000,
        len: 2048,
    };
    assert!(
        fx.store
            .set_draft(&root(), edited, Some(Draft { disk: Some(stamp) }))
    );
    assert!(
        fx.store
            .set_draft(&root(), untitled, Some(Draft { disk: None }))
    );
    assert!(!fx.store.set_draft(&root(), clean, None), "nothing changed");

    save(&dir.json(), &fx.file());

    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.json()).unwrap()).unwrap();
    let tabs = &written["worktrees"][ROOT]["tabs"];
    assert_eq!(
        tabs["t1"],
        serde_json::json!({ "kind": "file", "path": root().join("a.rs"),
                            "draft": { "disk_mtime": 1765690000, "disk_len": 2048 } })
    );
    assert_eq!(
        tabs["t2"],
        serde_json::json!({ "kind": "untitled", "n": 1, "draft": {} })
    );
    assert_eq!(
        tabs["t3"],
        serde_json::json!({ "kind": "file", "path": root().join("b.rs") })
    );
    let loaded = load(&dir.json()).file;
    let layout = &loaded.worktrees[&root()];
    assert_eq!(layout, fx.layout());
    assert_eq!(
        layout.tab(edited).unwrap().draft(),
        Some(Draft { disk: Some(stamp) })
    );
    assert_eq!(
        layout.tab(untitled).unwrap().draft(),
        Some(Draft { disk: None })
    );
    assert_eq!(layout.tab(clean).unwrap().draft(), None);
}

/// How a file is on disk now, as a draft records it; `None` when it is not there.
fn stamp_of(path: &Path) -> Option<DiskStamp> {
    let metadata = fs::metadata(path).ok()?;
    Some(DiskStamp::new(metadata.modified().unwrap(), metadata.len()))
}

fn set_mtime(path: &Path, time: SystemTime) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

#[test]
fn a_draft_notices_when_its_file_changed_on_disk_while_oxi_was_closed() {
    let dir = TempDir::new("disk-stamp");
    let path = dir.0.join("a.rs");
    fs::write(&path, "fn main() {}").unwrap();
    let taken = SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_690_000);
    set_mtime(&path, taken);
    let draft = Draft {
        disk: stamp_of(&path),
    };
    assert!(!draft.changed_on_disk(stamp_of(&path)), "untouched");

    set_mtime(&path, taken + Duration::from_secs(60));
    assert!(draft.changed_on_disk(stamp_of(&path)), "touched later");

    fs::write(&path, "fn main() { other() }").unwrap();
    set_mtime(&path, taken);
    assert!(
        draft.changed_on_disk(stamp_of(&path)),
        "rewritten, its time kept"
    );

    fs::remove_file(&path).unwrap();
    assert!(
        !draft.changed_on_disk(stamp_of(&path)),
        "a file that is gone is no change: the buffer stays, with a missing file"
    );

    let unsaved_while_gone = Draft { disk: None };
    assert!(!unsaved_while_gone.changed_on_disk(stamp_of(&path)));
    fs::write(&path, "made by someone else").unwrap();
    assert!(
        unsaved_while_gone.changed_on_disk(stamp_of(&path)),
        "a file made while oxi was closed"
    );
}

#[test]
fn the_file_has_the_spec_schema() {
    let dir = TempDir::new("schema");
    let mut fx = Fixture::new();
    let chat = fx.open(TabKey::Chat(session(1)));
    fx.apply(Command::Pin(chat));
    fx.store.record_outcome(&root(), chat, Outcome::Stopped);
    fx.store.set_unseen(&root(), chat, true);
    let moved = fx.open(file("a.rs"));
    fx.open(TabKey::Untitled(1));
    let terminal = fx.open(TabKey::Terminal);
    fx.open(TabKey::Scratchpad);
    fx.apply(Command::MoveToOther(moved));
    fx.apply(Command::Focus(terminal));
    fx.apply(Command::Focus(moved));
    let mut file = fx.file();
    file.migrated_v1 = true;
    file.last_visited.insert(root(), 1_765_700_000);
    file.archived_at
        .insert(PathBuf::from("/sessions/s9.jsonl"), 1_765_695_000);

    save(&dir.json(), &file);

    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.json()).unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!({
            "version": 1,
            "migrated_v1": true,
            "active_worktree": "/w/proj",
            "last_visited": { "/w/proj": 1765700000 },
            "archived_at": { "/sessions/s9.jsonl": 1765695000 },
            "worktrees": {
                "/w/proj": {
                    "root": { "split": {
                        "dir": "h", "ratio": 0.5,
                        "a": { "leaf": "g0" }, "b": { "leaf": "g6" },
                    } },
                    "active_group": "g6",
                    "groups": {
                        "g0": { "tabs": ["t1", "t3", "t4", "t5"], "active": "t4" },
                        "g6": { "tabs": ["t2"], "active": "t2" },
                    },
                    "tabs": {
                        "t1": { "kind": "chat", "session_file": "/sessions/s1.jsonl",
                                "last_outcome": "stopped", "unseen": true, "pinned": true },
                        "t2": { "kind": "file", "path": root().join("a.rs") },
                        "t3": { "kind": "untitled", "n": 1 },
                        "t4": { "kind": "terminal" },
                        "t5": { "kind": "scratchpad" },
                    },
                },
            },
        })
    );
}

/// The spec's example, with fields later tickets add and fields no version has.
const SPEC_EXAMPLE: &str = r#"{
    "version": 1,
    "migrated_v1": true,
    "active_worktree": "/Users/x/proj",
    "last_visited": { "/Users/x/proj": 1765700000 },
    "archived_at": { "/s/session-99.jsonl": 1765695000 },
    "from_the_future": [1, 2, 3],
    "worktrees": {
        "/Users/x/proj": {
            "root": { "split": { "dir": "h", "ratio": 0.55, "a": { "leaf": "g1" },
                                 "b": { "leaf": "g7" }, "unknown": 1 } },
            "active_group": "g1",
            "groups": {
                "g1": { "tabs": ["t2", "t3", "t4", "t5"], "active": "t2", "unknown": 1 },
                "g7": { "tabs": ["t6"], "active": "t6" }
            },
            "tabs": {
                "t2": { "kind": "file", "path": "/Users/x/proj/src/a.rs", "preview": false,
                        "pinned": true,
                        "draft": { "disk_mtime": 1765690000, "disk_len": 2048 } },
                "t3": { "kind": "terminal", "cwd": "/Users/x/proj", "title": "zsh",
                        "scrollback": true },
                "t4": { "kind": "untitled", "n": 1, "draft": {} },
                "t5": { "kind": "scratchpad" },
                "t6": { "kind": "chat", "session_file": "/s/session-123.jsonl",
                        "pinned": false, "unseen": false, "last_outcome": "done" }
            },
            "unknown": { "nested": true }
        }
    }
}"#;

#[test]
fn the_spec_example_loads_and_unknown_fields_are_ignored() {
    let dir = TempDir::new("spec-example");
    fs::write(dir.json(), SPEC_EXAMPLE).unwrap();

    let loaded = load(&dir.json());

    assert!(!loaded.rebuild);
    let file = &loaded.file;
    assert!(file.migrated_v1);
    assert_eq!(file.active_worktree, Some(PathBuf::from("/Users/x/proj")));
    assert_eq!(
        file.last_visited,
        BTreeMap::from([(PathBuf::from("/Users/x/proj"), 1_765_700_000)])
    );
    assert_eq!(
        file.archived_at,
        BTreeMap::from([(PathBuf::from("/s/session-99.jsonl"), 1_765_695_000)])
    );
    let layout = &file.worktrees[Path::new("/Users/x/proj")];
    assert_eq!(layout.split_ratio(), Some(0.55));
    let groups = layout.groups();
    assert_eq!(groups.len(), 2);
    assert_eq!(layout.active_group(), groups[0]);
    let left = layout.group(groups[0]).unwrap();
    let right = layout.group(groups[1]).unwrap();
    let keys = |ids: &[TabId]| -> Vec<TabKey> {
        ids.iter()
            .map(|id| layout.tab(*id).unwrap().key().clone())
            .collect()
    };
    assert_eq!(
        keys(left.tabs()),
        vec![
            TabKey::File(PathBuf::from("/Users/x/proj/src/a.rs")),
            TabKey::Terminal,
            TabKey::Untitled(1),
            TabKey::Scratchpad,
        ]
    );
    assert_eq!(left.active(), Some(left.tabs()[0]));
    assert_eq!(layout.tab(left.tabs()[1]).unwrap().title(), Some("zsh"));
    assert_eq!(layout.tab(left.tabs()[1]).unwrap().name(), None);
    assert!(layout.tab(left.tabs()[0]).unwrap().pinned());
    assert_eq!(
        layout.tab(left.tabs()[0]).unwrap().draft(),
        Some(Draft {
            disk: Some(DiskStamp {
                mtime: 1_765_690_000,
                len: 2048
            })
        })
    );
    assert_eq!(
        layout.tab(left.tabs()[2]).unwrap().draft(),
        Some(Draft { disk: None })
    );
    assert_eq!(
        keys(right.tabs()),
        vec![TabKey::Chat(ChatRef::SessionFile(PathBuf::from(
            "/s/session-123.jsonl"
        )))]
    );
    let chat = layout.tab(right.tabs()[0]).unwrap();
    assert_eq!(chat.last_outcome(), Some(Outcome::Done));
}

#[test]
fn an_outcome_this_oxi_does_not_know_is_dropped_and_its_chat_kept() {
    let dir = TempDir::new("unknown-outcome");
    let json = r#"{
        "version": 1,
        "worktrees": { "/w/proj": {
            "root": { "leaf": "g0" },
            "active_group": "g0",
            "groups": { "g0": { "tabs": ["t1", "t2"], "active": "t1" } },
            "tabs": {
                "t1": { "kind": "chat", "session_file": "/sessions/s1.jsonl",
                        "last_outcome": "exploded" },
                "t2": { "kind": "chat", "session_file": "/sessions/s2.jsonl",
                        "last_outcome": "failed" }
            }
        } }
    }"#;
    fs::write(dir.json(), json).unwrap();

    let loaded = load(&dir.json());

    assert!(!loaded.rebuild, "the file is not damaged");
    let layout = &loaded.file.worktrees[&root()];
    let outcome = |n| {
        let tab = layout.find(&TabKey::Chat(session(n))).expect("kept");
        layout.tab(tab).unwrap().last_outcome()
    };
    assert_eq!(outcome(1), None);
    assert_eq!(outcome(2), Some(Outcome::Failed));
}

#[test]
fn a_tab_kind_this_oxi_does_not_know_is_skipped() {
    let dir = TempDir::new("unknown-kind");
    let json = r#"{
        "version": 1,
        "worktrees": { "/w/proj": {
            "root": { "leaf": "g0" },
            "active_group": "g0",
            "groups": { "g0": { "tabs": ["t1", "t2"], "active": "t1" } },
            "tabs": {
                "t1": { "kind": "hologram", "url": "https://example.com" },
                "t2": { "kind": "file", "path": "/w/proj/a.rs" }
            }
        } }
    }"#;
    fs::write(dir.json(), json).unwrap();

    let loaded = load(&dir.json());

    assert!(!loaded.rebuild);
    let layout = &loaded.file.worktrees[&root()];
    assert_eq!(
        layout.find(&file("a.rs")).map(|t| layout.tab(t).is_some()),
        Some(true)
    );
    let group = layout.group(layout.active_group()).unwrap();
    let known: Vec<_> = group.tabs().iter().filter_map(|t| layout.tab(*t)).collect();
    assert_eq!(known.len(), 1, "only the file tab is read");
}

fn diff(name: &str) -> TabKey {
    TabKey::Diff {
        path: Path::new(ROOT).join(name),
        source: super::super::DiffSource::WorkTree,
    }
}

/// Saves `fx`'s layouts and reads them back.
fn reload(fx: &Fixture) -> Layout {
    let dir = TempDir::new("reload");
    save(&dir.json(), &fx.file());
    let mut loaded = load(&dir.json());
    loaded.file.worktrees.remove(&root()).expect("saved")
}

fn keys(layout: &Layout) -> Vec<Vec<TabKey>> {
    layout
        .groups()
        .iter()
        .map(|g| {
            let group = layout.group(*g).unwrap();
            group
                .tabs()
                .iter()
                .map(|t| layout.tab(*t).unwrap().key().clone())
                .collect()
        })
        .collect()
}

fn active_key(layout: &Layout) -> Option<TabKey> {
    Some(layout.tab(layout.active_tab()?)?.key().clone())
}

#[test]
fn diffs_commits_owned_chats_and_never_sent_chats_are_not_saved() {
    let mut fx = Fixture::new();
    fx.world.owned.push(session(5));
    fx.open(file("a.rs"));
    fx.open(diff("a.rs"));
    fx.open(TabKey::Commit("abc123".into()));
    fx.open(TabKey::Chat(session(1)));
    fx.open(TabKey::Chat(session(5)));
    fx.open(TabKey::Chat(ChatRef::InMemory(7)));

    let layout = reload(&fx);

    assert_eq!(
        keys(&layout),
        vec![vec![file("a.rs"), TabKey::Chat(session(1))]]
    );
}

#[test]
fn a_group_whose_active_tab_is_not_saved_shows_its_nearest_saved_neighbour() {
    let mut fx = Fixture::new();
    fx.open(file("a.rs"));
    let shown = fx.open(diff("a.rs"));
    fx.open(TabKey::Commit("abc123".into()));
    fx.open(file("b.rs"));
    fx.apply(Command::Focus(shown));

    assert_eq!(active_key(&reload(&fx)), Some(file("a.rs")));

    // Equally near on both sides: the right one, as when the tab is closed.
    let mut fx = Fixture::new();
    fx.open(file("a.rs"));
    let shown = fx.open(diff("a.rs"));
    fx.open(file("b.rs"));
    fx.apply(Command::Focus(shown));

    assert_eq!(active_key(&reload(&fx)), Some(file("b.rs")));
}

#[test]
fn a_group_left_with_no_saved_tabs_collapses_the_split() {
    let mut fx = Fixture::new();
    fx.open(file("a.rs"));
    let commit = fx.open(TabKey::Commit("abc123".into()));
    fx.apply(Command::MoveToOther(commit));
    let diff = fx.open(diff("a.rs"));
    assert!(fx.layout().is_split());
    assert_eq!(fx.layout().group_of(diff), fx.layout().group_of(commit));

    let layout = reload(&fx);

    assert!(!layout.is_split());
    assert_eq!(keys(&layout), vec![vec![file("a.rs")]]);
    assert_eq!(active_key(&layout), Some(file("a.rs")));
}

#[test]
fn a_layout_with_no_saved_tabs_keeps_one_empty_group() {
    let mut fx = Fixture::new();
    fx.open(TabKey::Commit("abc123".into()));

    let layout = reload(&fx);

    assert_eq!(keys(&layout), vec![Vec::<TabKey>::new()]);
    assert_eq!(layout.active_tab(), None);
}

/// 2025-12-14 08:13:20 UTC.
fn wall_clock() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_700_000)
}

fn one_layout() -> LayoutFile {
    let mut fx = Fixture::new();
    fx.open(file("a.rs"));
    fx.file()
}

#[test]
fn a_missing_file_is_a_first_launch() {
    let dir = TempDir::new("missing");

    let loaded = load(&dir.json());

    assert!(!loaded.rebuild);
    assert_eq!(loaded.file, LayoutFile::default());
}

#[test]
fn an_unparseable_file_is_kept_aside_and_rebuilt_without_migrating() {
    for (name, damaged) in [
        ("not-json", &b"{ \"version\": 1, \"worktr"[..]),
        (
            "wrong-shape",
            &br#"{ "version": 1, "worktrees": [1, 2] }"#[..],
        ),
        ("no-version", &br#"{ "worktrees": {} }"#[..]),
    ] {
        let dir = TempDir::new(name);
        fs::write(dir.json(), damaged).unwrap();
        let kept = dir.0.join("layout.json.bad-20251214-081320");

        let (mut json, loaded) = LayoutJson::load(dir.json(), wall_clock());

        assert!(loaded.rebuild, "{name}");
        assert!(
            loaded.file.migrated_v1,
            "{name}: the upgrade happened before"
        );
        assert!(loaded.file.worktrees.is_empty(), "{name}");
        // Until something is written, the damaged file stays where it is: a crash now
        // rebuilds again rather than migrating.
        assert!(!kept.exists(), "{name}");
        assert!(
            LayoutJson::load(dir.json(), wall_clock()).1.rebuild,
            "{name}"
        );

        json.changed(Instant::now());
        json.flush(&one_layout()).unwrap();

        assert_eq!(fs::read(&kept).unwrap(), damaged, "{name}");
        let again = load(&dir.json());
        assert!(!again.rebuild, "{name}");
        assert_eq!(again.file, one_layout(), "{name}");
    }
}

#[test]
fn a_file_from_a_newer_oxi_is_read_and_backed_up_before_it_is_replaced() {
    let dir = TempDir::new("newer");
    let newer = br#"{
        "version": 2,
        "migrated_v1": true,
        "active_worktree": "/w/proj",
        "worktrees": { "/w/proj": {
            "root": { "leaf": "g0" },
            "active_group": "g0",
            "groups": { "g0": { "tabs": ["t1"], "active": "t1" } },
            "tabs": { "t1": { "kind": "file", "path": "/w/proj/a.rs", "colour": "red" } }
        } }
    }"#;
    fs::write(dir.json(), newer).unwrap();
    let backup = dir.0.join("layout.json.v2.bak");

    let (mut json, loaded) = LayoutJson::load(dir.json(), wall_clock());

    assert!(!loaded.rebuild);
    assert_eq!(loaded.file, one_layout_file_with_migrated());
    assert!(
        !backup.exists(),
        "nothing is copied until the file is replaced"
    );

    json.changed(Instant::now());
    json.flush(&loaded.file).unwrap();

    assert_eq!(fs::read(&backup).unwrap(), newer);
    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.json()).unwrap()).unwrap();
    assert_eq!(written["version"], 1);
}

fn one_layout_file_with_migrated() -> LayoutFile {
    LayoutFile {
        migrated_v1: true,
        ..one_layout()
    }
}

#[test]
fn a_newer_file_this_oxi_cannot_read_is_backed_up_and_rebuilt() {
    let dir = TempDir::new("newer-unreadable");
    let newer = br#"{ "version": 3, "worktrees": "elsewhere" }"#;
    fs::write(dir.json(), newer).unwrap();

    let (mut json, loaded) = LayoutJson::load(dir.json(), wall_clock());
    assert!(loaded.rebuild);
    json.changed(Instant::now());
    json.flush(&one_layout()).unwrap();

    assert_eq!(fs::read(dir.0.join("layout.json.v3.bak")).unwrap(), newer);
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn a_change_is_written_one_second_after_it() {
    let dir = TempDir::new("debounce");
    let (mut json, _) = LayoutJson::load(dir.json(), wall_clock());
    let t0 = Instant::now();
    assert_eq!(json.due_at(), None);

    json.changed(t0);

    assert_eq!(json.due_at(), Some(t0 + ms(1000)));
    assert!(!json.poll(t0 + ms(999), one_layout).unwrap());
    assert!(!dir.json().exists());
    assert!(json.poll(t0 + ms(1000), one_layout).unwrap());
    assert_eq!(load(&dir.json()).file, one_layout());
    assert_eq!(json.due_at(), None);
    assert!(
        !json.poll(t0 + ms(5000), one_layout).unwrap(),
        "nothing new"
    );
}

#[test]
fn steady_changes_are_written_after_at_most_five_seconds() {
    let dir = TempDir::new("max-wait");
    let (mut json, _) = LayoutJson::load(dir.json(), wall_clock());
    let t0 = Instant::now();

    for step in 0..10 {
        let now = t0 + ms(500 * step);
        json.changed(now);
        assert!(!json.poll(now, one_layout).unwrap(), "{step}");
    }

    assert_eq!(json.due_at(), Some(t0 + ms(5000)));
    assert!(!json.poll(t0 + ms(4999), one_layout).unwrap());
    assert!(json.poll(t0 + ms(5000), one_layout).unwrap());
    assert!(dir.json().exists());
}

#[test]
fn quitting_writes_a_pending_change_at_once_and_nothing_otherwise() {
    let dir = TempDir::new("flush");
    let (mut json, _) = LayoutJson::load(dir.json(), wall_clock());

    assert!(!json.flush(&one_layout()).unwrap());
    assert!(!dir.json().exists(), "no change, no write");

    json.changed(Instant::now());
    assert!(json.flush(&one_layout()).unwrap());
    assert_eq!(load(&dir.json()).file, one_layout());
    assert_eq!(json.due_at(), None);
}

#[test]
fn a_failed_write_is_tried_again_a_second_later() {
    let dir = TempDir::new("retry");
    // A folder where the file should be: every write fails.
    fs::create_dir_all(dir.json().join("in-the-way")).unwrap();
    let (mut json, _) = LayoutJson::load(dir.json(), wall_clock());
    let t0 = Instant::now();
    json.changed(t0);

    assert!(json.poll(t0 + ms(1000), one_layout).is_err());

    assert_eq!(json.due_at(), Some(t0 + ms(2000)));
}

#[cfg(unix)]
#[test]
fn the_file_is_readable_by_its_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("private");

    save(&dir.json(), &one_layout());

    let mode = fs::metadata(dir.json()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn tabs_and_groups_made_after_loading_get_ids_past_every_saved_id() {
    // Side files are named after tab ids, so a new tab must never take a saved one's id.
    let dir = TempDir::new("next-id");
    let json = r#"{
        "version": 1,
        "worktrees": {
            "/w/groups": {
                "root": { "leaf": "g45" },
                "active_group": "g45",
                "groups": { "g45": { "tabs": ["t1"], "active": "t1" } },
                "tabs": { "t1": { "kind": "terminal" } }
            },
            "/w/tabs": {
                "root": { "leaf": "g0" },
                "active_group": "g0",
                "groups": { "g0": { "tabs": ["t40"], "active": "t40" } },
                "tabs": { "t40": { "kind": "terminal" } }
            }
        }
    }"#;
    fs::write(dir.json(), json).unwrap();
    let mut store = LayoutStore::from_file(&load(&dir.json()).file);
    let world = World::default();

    for root in ["/w/groups", "/w/tabs"] {
        let root = Path::new(root);
        let saved_group = store.layout(root).unwrap().active_group();
        let saved_tab = store.layout(root).unwrap().active_tab().unwrap();
        let open = Command::Open {
            key: TabKey::Scratchpad,
            place: Place::Active,
        };
        store.apply(root, open, &world);
        let new_tab = store
            .layout(root)
            .unwrap()
            .find(&TabKey::Scratchpad)
            .unwrap();
        store.apply(root, Command::MoveToOther(new_tab), &world);
        let layout = store.layout(root).unwrap();
        let new_group = layout.group_of(new_tab).unwrap();

        assert!(new_tab > saved_tab, "{}", root.display());
        assert!(new_group > saved_group, "{}", root.display());
        assert_eq!(layout.group(saved_group).unwrap().tabs(), [saved_tab]);
    }
}

#[test]
fn a_worktrees_state_folder_is_named_like_its_session_directory() {
    let data = Path::new("/home/me/.local/share/oxi");
    let agent = Path::new("/home/me/.config/oxi");
    for root in [
        "/Users/x/proj",
        "/Users/x/my app.",
        r"C:\Users\Manu\Project<Name>|bad?*",
        "/",
    ] {
        let root = Path::new(root);
        let state = workspace_state_dir(data, root);
        let sessions = crate::session_store::default_session_dir(root, agent);

        assert_eq!(state.parent(), Some(data.join("workspace-state").as_path()));
        assert_eq!(
            state.file_name(),
            sessions.file_name(),
            "{}",
            root.display()
        );
    }
}

#[test]
fn a_terminal_tabs_scrollback_is_kept_in_its_worktrees_state_folder_by_tab_id() {
    let data = Path::new("/home/me/.local/share/oxi");
    let root = Path::new("/Users/x/proj");

    let file = scrollback_file(data, root, TabId(7));

    assert_eq!(
        file,
        workspace_state_dir(data, root).join("terminals/t7.bin")
    );
}

#[test]
fn clearing_workspace_state_keeps_only_the_unsaved_buffers_of_worktrees_still_in_oxi() {
    let dir = TempDir::new("clear-state");
    let data = dir.0.as_path();
    let (kept, removed) = (Path::new("/Users/x/kept"), Path::new("/Users/x/removed"));
    for file in [
        draft_file(data, kept, TabId(1)),
        scrollback_file(data, kept, TabId(2)),
        draft_file(data, removed, TabId(3)),
        scrollback_file(data, removed, TabId(4)),
    ] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "kept across restarts").unwrap();
    }

    let mut clearable = clearable_workspace_state(data, &[kept.to_path_buf()]);
    clearable.sort();

    assert_eq!(
        clearable,
        [
            workspace_state_dir(data, kept).join("terminals"),
            workspace_state_dir(data, removed),
        ]
    );
}

#[test]
fn with_no_workspace_state_nothing_is_clearable() {
    let dir = TempDir::new("clear-nothing");

    assert!(clearable_workspace_state(&dir.0, &[PathBuf::from(ROOT)]).is_empty());
}

#[test]
fn an_unsaved_buffer_is_kept_in_its_worktrees_state_folder_by_tab_id() {
    let data = Path::new("/home/me/.local/share/oxi");
    let root = Path::new("/Users/x/proj");

    let file = draft_file(data, root, TabId(7));

    assert_eq!(file, workspace_state_dir(data, root).join("drafts/t7"));
}

#[test]
fn a_long_worktree_root_gets_a_state_folder_short_enough_for_windows() {
    let data = Path::new(r"C:\Users\runneradmin\AppData\Roaming\oxi\data");
    let root = Path::new(
        r"C:\Users\runneradmin\AppData\Roaming\oxi\data\worktrees\oxi-orch-app-12345-0123456789abcdef.d-20261218-151133",
    );

    let state = workspace_state_dir(data, root);

    assert!(state.as_os_str().len() <= crate::fsutil::MAX_WORKSPACE_DIR_LEN);
    assert!(state.starts_with(data.join("workspace-state")));
}

#[cfg(unix)]
#[test]
fn a_path_that_is_not_text_leaves_out_its_tab_instead_of_failing_the_save() {
    use std::os::unix::ffi::OsStrExt;
    let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/w/proj/\xff.rs"));
    let mut fx = Fixture::new();
    fx.open(file("a.rs"));
    fx.open(TabKey::File(odd.clone()));
    let mut saved = fx.file();
    saved.archived_at.insert(odd.clone(), 1);
    saved.last_visited.insert(odd, 1);

    let dir = TempDir::new("not-text");
    save(&dir.json(), &saved);
    let loaded = load(&dir.json()).file;

    assert_eq!(keys(&loaded.worktrees[&root()]), vec![vec![file("a.rs")]]);
    assert!(loaded.archived_at.is_empty());
    assert!(loaded.last_visited.is_empty());
}

#[test]
fn with_two_oxi_processes_the_last_writer_wins() {
    let dir = TempDir::new("two-writers");
    let (mut first, _) = LayoutJson::load(dir.json(), wall_clock());
    let (mut second, _) = LayoutJson::load(dir.json(), wall_clock());
    let older = one_layout();
    let newer = LayoutFile {
        migrated_v1: true,
        ..LayoutFile::default()
    };

    first.changed(Instant::now());
    second.changed(Instant::now());
    first.flush(&older).unwrap();
    second.flush(&newer).unwrap();

    assert_eq!(load(&dir.json()).file, newer);
}
