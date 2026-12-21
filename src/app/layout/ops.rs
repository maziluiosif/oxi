//! The commands, applied to one worktree's layout and the runtime state kept beside it.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use super::model::{ChatRef, DocRef, GroupId, Layout, Tab, TabId, TabKey};
use super::status::Watched;
use super::{Busy, ChatFacts, Command, Confirm, ConfirmItem, Effect, Facts, Place};

/// How many closed tabs ⌘⇧T can bring back, per worktree.
const REOPEN_DEPTH: usize = 10;

/// How many tabs back / forward remember, each way, per worktree.
const HISTORY_DEPTH: usize = 50;

/// One worktree's layout and its in-memory companions.
#[derive(Debug)]
pub(super) struct Worktree {
    pub(super) layout: Layout,
    /// Closed tabs, the most recent last.
    reopen: VecDeque<Closed>,
    /// Chat tabs in the order they were last the focused group's active tab, the most recent
    /// first. May list closed tabs.
    recent_chats: Vec<TabId>,
    /// The tabs shown before the current one, the most recent last, and those back went past.
    back: Vec<Visit>,
    forward: Vec<Visit>,
    /// What each chat tab showed when last watched, for its unseen flag.
    pub(super) watched: HashMap<TabId, Watched>,
}

/// A tab that was the focused group's active tab, for back / forward. Its key finds it again
/// after its id changed, or reopens it once closed.
#[derive(Clone, Debug)]
struct Visit {
    tab: TabId,
    key: TabKey,
}

/// A closed tab ⌘⇧T can bring back, and where it was.
#[derive(Debug)]
struct Closed {
    key: TabKey,
    group: GroupId,
    index: usize,
}

/// What a command did.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    pub(super) effects: Vec<Effect>,
    /// A tab was brought to the front, so the worktree should be the active one.
    pub(super) shown: bool,
}

impl Outcome {
    fn shown(effects: Vec<Effect>) -> Self {
        Self {
            effects,
            shown: true,
        }
    }
}

impl Worktree {
    pub(super) fn new(layout: Layout) -> Self {
        Self {
            layout,
            reopen: VecDeque::new(),
            recent_chats: Vec::new(),
            back: Vec::new(),
            forward: Vec::new(),
            watched: HashMap::new(),
        }
    }

    pub(super) fn apply(&mut self, command: Command, facts: &dyn Facts) -> Outcome {
        let navigating = matches!(command, Command::Back | Command::Forward);
        let before = self.visit();
        let outcome = self.run(command, facts);
        if !navigating
            && let Some(before) = before
            && self.layout.active_tab() != Some(before.tab)
        {
            push_visit(&mut self.back, before);
            self.forward.clear();
        }
        if let Some(tab) = self.layout.active_tab()
            && self.layout.tab(tab).is_some_and(|t| t.key.chat().is_some())
        {
            self.recent_chats.retain(|t| *t != tab);
            self.recent_chats.insert(0, tab);
        }
        self.recent_chats.retain(|t| self.layout.tab(*t).is_some());
        outcome
    }

    fn run(&mut self, command: Command, facts: &dyn Facts) -> Outcome {
        match command {
            Command::Open { key, place } => self.open(key, place, false, facts),
            Command::Preview { key, place } => self.open(key, place, true, facts),
            Command::OpenTerminal { cwd } => {
                let outcome = self.open(TabKey::Terminal, Place::Active, false, facts);
                // A terminal always opens a tab of its own, in front.
                if let Some(tab) = self
                    .layout
                    .active_tab()
                    .and_then(|t| self.layout.tab_mut(t))
                {
                    tab.cwd = Some(cwd);
                }
                outcome
            }
            Command::NewUntitled => {
                let n = (1..)
                    .find(|n| self.layout.find(&TabKey::Untitled(*n)).is_none())
                    .unwrap_or_default();
                self.open(TabKey::Untitled(n), Place::Active, false, facts)
            }
            Command::SaveUntitled { n, path } => self.save_untitled(n, path),
            Command::Route { key, from } => self.route(key, from, facts),
            Command::Promote(tab) => {
                self.promote(tab);
                Outcome::default()
            }
            Command::Pin(tab) => {
                self.set_pinned(tab, true);
                Outcome::default()
            }
            Command::Unpin(tab) => {
                self.set_pinned(tab, false);
                Outcome::default()
            }
            Command::Focus(tab) => Outcome {
                effects: Vec::new(),
                shown: self.layout.focus(tab),
            },
            Command::Move { tab, group, index } => {
                self.move_tab(tab, group, index);
                Outcome::default()
            }
            Command::Reorder { tab, index } => {
                if let Some(group) = self.layout.group_of(tab) {
                    self.promote(tab);
                    self.layout.relocate(tab, group, index);
                }
                Outcome::default()
            }
            Command::Split(tab) => {
                self.split(tab);
                Outcome::default()
            }
            Command::Close { tab, confirmed } => {
                let covered = self.unpinned(tab, |i, at| i == at);
                self.close(covered, confirmed, facts, |confirmed| Command::Close {
                    tab,
                    confirmed,
                })
            }
            Command::CloseOthers { tab, confirmed } => {
                let covered = self.unpinned(tab, |i, at| i != at);
                let outcome = self.close(covered, confirmed, facts, |confirmed| {
                    Command::CloseOthers { tab, confirmed }
                });
                if outcome
                    .effects
                    .iter()
                    .all(|e| !matches!(e, Effect::Confirm(_)))
                {
                    self.layout.focus(tab);
                }
                outcome
            }
            Command::CloseToRight { tab, confirmed } => {
                let covered = self.unpinned(tab, |i, at| i > at);
                self.close(covered, confirmed, facts, |confirmed| {
                    Command::CloseToRight { tab, confirmed }
                })
            }
            Command::CloseEditorTabs { confirmed } => {
                let covered: Vec<TabId> = self
                    .layout
                    .groups()
                    .into_iter()
                    .filter_map(|group| self.layout.group(group))
                    .flat_map(|group| group.tabs().iter().copied())
                    .filter(|id| {
                        self.layout.tab(*id).is_some_and(|t| {
                            !t.pinned && !matches!(t.key, TabKey::Chat(_) | TabKey::Terminal)
                        })
                    })
                    .collect();
                self.close(covered, confirmed, facts, |confirmed| {
                    Command::CloseEditorTabs { confirmed }
                })
            }
            Command::Reopen => self.reopen(facts),
            Command::Back => self.go(true, facts),
            Command::Forward => self.go(false, facts),
            Command::DeleteChat(chat) => self.delete_chat(chat, facts),
            Command::Merge => {
                if let [first, second] = self.layout.groups()[..] {
                    self.layout.merge_into(second, first);
                }
                Outcome::default()
            }
            Command::Resize(ratio) => {
                self.layout.set_ratio(ratio);
                Outcome::default()
            }
            Command::FocusOtherGroup => {
                let other = self.layout.other_group(self.layout.active_group());
                match other.and_then(|g| self.layout.group(g)?.active()) {
                    Some(tab) => Outcome {
                        effects: Vec::new(),
                        shown: self.layout.focus(tab),
                    },
                    None => Outcome::default(),
                }
            }
        }
    }

    /// Opens `key` at `place`, or focuses the tab that already shows it. Opened in the other
    /// group (⌥-click), a tab open in the active group moves there.
    fn open(&mut self, key: TabKey, place: Place, preview: bool, facts: &dyn Facts) -> Outcome {
        if let Some(existing) = self.existing(&key) {
            if matches!(place, Place::Other)
                && self.layout.group_of(existing) == Some(self.layout.active_group())
            {
                self.move_to_other_group(existing, preview, facts);
            }
            return self.show_existing(existing, preview);
        }
        let active = self.layout.active_group();
        let (group, index) = match place {
            Place::Active => (active, usize::MAX),
            Place::Other => match self.layout.other_group(active) {
                Some(other) => (other, usize::MAX),
                None if self
                    .layout
                    .group(active)
                    .is_some_and(|g| !g.tabs().is_empty()) =>
                {
                    (self.layout.add_group(), usize::MAX)
                }
                None => (active, usize::MAX),
            },
            Place::After(source) => match self.layout.group_of(source) {
                Some(group) => {
                    let tabs = self.layout.group(group).map_or(&[][..], |g| g.tabs());
                    let at = tabs.iter().position(|t| *t == source).unwrap_or(tabs.len());
                    (group, at + 1)
                }
                None => (active, usize::MAX),
            },
        };
        self.add(key, group, index, preview, facts)
    }

    /// Opens a link clicked in the chat tab `from`: while split, in the other group, moving the
    /// tab there if it is open beside the chat; otherwise like a plain open.
    fn route(&mut self, key: TabKey, from: TabId, facts: &dyn Facts) -> Outcome {
        let other = self
            .layout
            .group_of(from)
            .and_then(|group| self.layout.other_group(group).map(|other| (group, other)));
        let Some((chat_group, other)) = other else {
            return self.open(key, Place::Active, false, facts);
        };
        match self.existing(&key) {
            Some(existing) if self.layout.group_of(existing) == Some(chat_group) => {
                self.move_tab(existing, other, usize::MAX);
                Outcome::shown(Vec::new())
            }
            Some(existing) => self.show_existing(existing, false),
            None => self.add(key, other, usize::MAX, false, facts),
        }
    }

    /// Untitled buffer `n` became the file at `path`: its tab shows the file, keeping its id
    /// and place, unless a tab shows the file already. Then that tab takes over and the
    /// untitled one goes, without a reopen entry: its text is the file's now.
    fn save_untitled(&mut self, n: u32, path: PathBuf) -> Outcome {
        let Some(untitled) = self.layout.find(&TabKey::Untitled(n)) else {
            return Outcome::default();
        };
        // Its text is in the file now: a kept draft of it goes.
        let had_draft = self
            .layout
            .tab_mut(untitled)
            .is_some_and(|tab| tab.draft.take().is_some());
        let effects: Vec<Effect> = had_draft
            .then_some(Effect::DeleteDraft(untitled))
            .into_iter()
            .collect();
        let key = TabKey::File(path);
        if let Some(existing) = self.layout.find(&key) {
            self.layout.remove(untitled);
            let mut outcome = self.show_existing(existing, false);
            outcome.effects.extend(effects);
            return outcome;
        }
        if let Some(tab) = self.layout.tab_mut(untitled) {
            tab.key = key;
        }
        Outcome {
            effects,
            shown: false,
        }
    }

    /// The tab already showing `key`, unless every open makes a new tab for it.
    fn existing(&self, key: &TabKey) -> Option<TabId> {
        key.is_unique().then(|| self.layout.find(key)).flatten()
    }

    /// `group`'s preview tab, which a new preview there replaces. A preview with unsaved edits
    /// stays, made permanent, since replacing it would lose them: then None.
    fn preview_giving_way(&mut self, group: GroupId, facts: &dyn Facts) -> Option<TabId> {
        let old = self.layout.preview_in(group)?;
        if let Some(doc) = self.layout.tab(old).and_then(|t| t.key.document())
            && facts.unsaved(&doc)
        {
            self.promote(old);
            return None;
        }
        Some(old)
    }

    /// ⌥-click on tab `tab` of the active group: it moves to the end of the other group,
    /// splitting the view if need be. A preview opened as a preview stays one, in place of the
    /// other group's preview; otherwise it is made permanent, as Move to Other Group makes it.
    fn move_to_other_group(&mut self, tab: TabId, preview: bool, facts: &dyn Facts) {
        if !(preview && self.layout.tab(tab).is_some_and(|t| t.preview)) {
            self.split(tab);
            return;
        }
        let Some(target) = self.split_target(tab) else {
            return;
        };
        let replaced = self.preview_giving_way(target, facts);
        let index = replaced
            .and_then(|old| {
                let tabs = self.layout.group(target)?.tabs();
                tabs.iter().position(|t| *t == old)
            })
            .unwrap_or(usize::MAX);
        self.layout.relocate(tab, target, index);
        if let Some(old) = replaced {
            self.layout.remove(old);
        }
    }

    /// Focuses a tab that is already open; a permanent open makes it permanent.
    fn show_existing(&mut self, tab: TabId, preview: bool) -> Outcome {
        if !preview {
            self.promote(tab);
        }
        self.layout.focus(tab);
        Outcome::shown(Vec::new())
    }

    /// Adds a tab for `key` to `group` at `index`, or in place of the group's preview tab, and
    /// focuses it. Chats never open as previews; owned chats open view-only; archived chats are
    /// unarchived.
    fn add(
        &mut self,
        key: TabKey,
        group: GroupId,
        index: usize,
        preview: bool,
        facts: &dyn Facts,
    ) -> Outcome {
        let mut effects = Vec::new();
        let mut view_only = false;
        if let Some(chat) = key.chat() {
            let chat_facts = facts.chat(chat);
            view_only = chat_facts.owner.is_some();
            if chat_facts.archived {
                effects.push(Effect::UnarchiveChat(chat.clone()));
            }
        }
        let preview = preview && key.chat().is_none();
        let tab = Tab {
            key,
            pinned: false,
            preview,
            view_only,
            draft: None,
            cwd: None,
            title: None,
            last_outcome: None,
            unseen: false,
        };
        let replaced = if preview {
            self.preview_giving_way(group, facts)
        } else {
            None
        };
        let id = match replaced {
            Some(old) => self.layout.replace(old, tab),
            None => Some(self.layout.insert(group, index, tab)),
        };
        if let Some(id) = id {
            self.layout.focus(id);
        }
        Outcome::shown(effects)
    }

    /// Brings back the most recently closed tab that can come back: at its old index in its old
    /// group, or at the end of the active group if that group is gone. Deleted chats are
    /// skipped; a chat is unarchived.
    fn reopen(&mut self, facts: &dyn Facts) -> Outcome {
        while let Some(closed) = self.reopen.pop_back() {
            if let Some(chat) = closed.key.chat()
                && facts.chat(chat).deleted
            {
                continue;
            }
            if let Some(existing) = self.existing(&closed.key) {
                return self.show_existing(existing, false);
            }
            let (group, index) = if self.layout.group(closed.group).is_some() {
                (closed.group, closed.index)
            } else {
                (self.layout.active_group(), usize::MAX)
            };
            let mut effects = Vec::new();
            if let Some(chat) = closed.key.chat() {
                effects.push(Effect::UnarchiveChat(chat.clone()));
            }
            let id = self.layout.insert(
                group,
                index,
                Tab {
                    key: closed.key,
                    pinned: false,
                    preview: false,
                    view_only: false,
                    draft: None,
                    cwd: None,
                    title: None,
                    last_outcome: None,
                    unseen: false,
                },
            );
            self.layout.focus(id);
            return Outcome::shown(effects);
        }
        Outcome::default()
    }

    /// The unpinned tabs of `tab`'s group whose index `i` passes `covers(i, index of tab)`.
    fn unpinned(&self, tab: TabId, covers: impl Fn(usize, usize) -> bool) -> Vec<TabId> {
        let Some(group) = self.layout.group_of(tab).and_then(|g| self.layout.group(g)) else {
            return Vec::new();
        };
        let at = group.tabs().iter().position(|t| *t == tab).unwrap_or(0);
        group
            .tabs()
            .iter()
            .enumerate()
            .filter(|(i, id)| covers(*i, at) && self.layout.tab(**id).is_some_and(|t| !t.pinned))
            .map(|(_, id)| *id)
            .collect()
    }

    /// Closes the `covered` tabs, or, if that would lose something the user has not confirmed
    /// yet, changes nothing and asks about just those items. `reissue` rebuilds the command
    /// with the items confirmed so far.
    fn close(
        &mut self,
        covered: Vec<TabId>,
        confirmed: Vec<ConfirmItem>,
        facts: &dyn Facts,
        reissue: impl FnOnce(Vec<ConfirmItem>) -> Command,
    ) -> Outcome {
        let (losses, archives) = self.losses(&covered, facts);
        let unseen: Vec<ConfirmItem> = losses
            .iter()
            .filter(|item| !confirmed.iter().any(|seen| seen.covers(item)))
            .cloned()
            .collect();
        if !unseen.is_empty() {
            let mut seen = confirmed;
            seen.extend(unseen.iter().cloned());
            let confirm = Confirm {
                items: unseen,
                archives,
                then: reissue(seen),
            };
            return Outcome {
                effects: vec![Effect::Confirm(confirm)],
                shown: false,
            };
        }
        let discarded: Vec<DocRef> = losses
            .into_iter()
            .filter_map(|item| match item {
                ConfirmItem::UnsavedDocument(doc) => Some(doc),
                _ => None,
            })
            .collect();
        let mut effects = Vec::new();
        for tab in covered {
            self.close_one(tab, &discarded, facts, &mut effects);
        }
        Outcome {
            effects,
            shown: false,
        }
    }

    /// What closing the `covered` tabs would lose, and the chats it would archive.
    fn losses(&self, covered: &[TabId], facts: &dyn Facts) -> (Vec<ConfirmItem>, Vec<ChatRef>) {
        let mut items = Vec::new();
        let mut archives = Vec::new();
        for &id in covered {
            let Some(tab) = self.layout.tab(id) else {
                continue;
            };
            match &tab.key {
                TabKey::Chat(_) if tab.view_only => {}
                TabKey::Chat(chat) => {
                    let chat_facts = facts.chat(chat);
                    if let Some(busy) = chat_facts.busy {
                        items.push(ConfirmItem::BusyChat {
                            chat: chat.clone(),
                            busy,
                        });
                    }
                    items.extend(chat_facts.running_owned.into_iter().map(|owned| {
                        ConfirmItem::OwnedChat {
                            lead: chat.clone(),
                            chat: owned,
                        }
                    }));
                    if matches!(chat, ChatRef::SessionFile(_)) {
                        archives.push(chat.clone());
                    }
                }
                TabKey::Terminal => {
                    if facts.terminal_busy(id) {
                        items.push(ConfirmItem::RunningTerminal(id));
                    }
                }
                key => {
                    if let Some(doc) = key.document()
                        && facts.unsaved(&doc)
                        && !self.shown_elsewhere(&doc, covered)
                    {
                        let item = ConfirmItem::UnsavedDocument(doc);
                        if !items.contains(&item) {
                            items.push(item);
                        }
                    }
                }
            }
        }
        (items, archives)
    }

    /// Whether a tab other than the `covered` ones shows `doc`.
    fn shown_elsewhere(&self, doc: &DocRef, covered: &[TabId]) -> bool {
        self.layout
            .tabs
            .iter()
            .any(|(id, tab)| !covered.contains(id) && tab.key.document().as_ref() == Some(doc))
    }

    /// Closes one tab whose losses are confirmed. `discarded` are the documents whose unsaved
    /// changes go.
    fn close_one(
        &mut self,
        id: TabId,
        discarded: &[DocRef],
        facts: &dyn Facts,
        effects: &mut Vec<Effect>,
    ) {
        let Some((group, index, tab)) = self.layout.remove(id) else {
            return;
        };
        match &tab.key {
            TabKey::Chat(_) if tab.view_only => return,
            TabKey::Chat(chat) => {
                let chat_facts = facts.chat(chat);
                self.stop(chat, &chat_facts, facts, effects);
                if let ChatRef::InMemory(_) = chat {
                    if chat_facts.composer_text {
                        effects.push(Effect::StashComposer(chat.clone()));
                    }
                    effects.push(Effect::DropNewChat(chat.clone()));
                    return;
                }
                effects.push(Effect::ArchiveChat(chat.clone()));
            }
            TabKey::Terminal => {
                effects.push(Effect::KillTerminal(id));
                effects.push(Effect::DeleteScrollback(id));
                return;
            }
            key => {
                // Its kept buffer goes with it: the user discarded it, or it was saved.
                if tab.draft.is_some() || key.document().is_some_and(|doc| discarded.contains(&doc))
                {
                    effects.push(Effect::DeleteDraft(id));
                }
                // An untitled buffer's text is gone once it closes.
                if let TabKey::Untitled(_) = key {
                    return;
                }
            }
        }
        self.reopen.push_back(Closed {
            key: tab.key,
            group,
            index,
        });
        if self.reopen.len() > REOPEN_DEPTH {
            self.reopen.pop_front();
        }
    }

    /// Stops a chat that is closing or deleted, with its running owned chats, and closes the
    /// owned chats' view-only tabs.
    fn stop(
        &mut self,
        chat: &ChatRef,
        chat_facts: &ChatFacts,
        facts: &dyn Facts,
        effects: &mut Vec<Effect>,
    ) {
        match chat_facts.busy {
            Some(Busy::Working | Busy::NeedsYou) => effects.push(Effect::StopAgent(chat.clone())),
            Some(Busy::Monitoring) => effects.push(Effect::KillBackgroundTools(chat.clone())),
            None => {}
        }
        effects.extend(
            chat_facts
                .running_owned
                .iter()
                .map(|owned| Effect::StopAgent(owned.clone())),
        );
        let views: Vec<TabId> = self
            .layout
            .tabs
            .iter()
            .filter(|(_, tab)| {
                tab.view_only
                    && tab
                        .key
                        .chat()
                        .is_some_and(|c| facts.chat(c).owner.as_ref() == Some(chat))
            })
            .map(|(id, _)| *id)
            .collect();
        for view in views {
            self.layout.remove(view);
        }
    }

    /// The focused group's active tab, as back / forward remember it.
    fn visit(&self) -> Option<Visit> {
        let tab = self.layout.active_tab()?;
        Some(Visit {
            tab,
            key: self.layout.tab(tab)?.key.clone(),
        })
    }

    /// Whether back (or forward) would show something.
    pub(super) fn can_go(&self, back: bool) -> bool {
        let stack = if back { &self.back } else { &self.forward };
        let current = self.layout.active_tab();
        stack.iter().any(|visit| {
            self.revisit(visit)
                .is_some_and(|found| found.is_none() || found != current)
        })
    }

    /// Back (or forward): shows the most recent visit that can be shown, and remembers the
    /// current tab the other way.
    fn go(&mut self, back: bool, facts: &dyn Facts) -> Outcome {
        let current = self.visit();
        loop {
            let stack = if back {
                &mut self.back
            } else {
                &mut self.forward
            };
            let Some(visit) = stack.pop() else {
                return Outcome::default();
            };
            let Some(found) = self.revisit(&visit) else {
                continue;
            };
            if current.as_ref().is_some_and(|c| Some(c.tab) == found) {
                continue;
            }
            let outcome = match found {
                Some(tab) => Outcome {
                    effects: Vec::new(),
                    shown: self.layout.focus(tab),
                },
                None => self.open(visit.key, Place::Active, true, facts),
            };
            if let Some(current) = current {
                let other = if back {
                    &mut self.forward
                } else {
                    &mut self.back
                };
                push_visit(other, current);
            }
            return outcome;
        }
    }

    /// Where `visit` is now: `Some(Some(tab))` while its tab (or another with its key) is
    /// open, `Some(None)` for a closed file, diff or commit that a preview can bring back,
    /// `None` for a closed chat, terminal or untitled buffer.
    fn revisit(&self, visit: &Visit) -> Option<Option<TabId>> {
        if self.layout.tab(visit.tab).is_some() {
            return Some(Some(visit.tab));
        }
        if let Some(tab) = self.existing(&visit.key) {
            return Some(Some(tab));
        }
        matches!(
            visit.key,
            TabKey::File(_) | TabKey::Diff { .. } | TabKey::Commit(_) | TabKey::Scratchpad
        )
        .then_some(None)
    }

    fn promote(&mut self, tab: TabId) {
        if let Some(tab) = self.layout.tab_mut(tab) {
            tab.preview = false;
        }
    }

    /// Drags `tab` to `index` of `group` and focuses it there; dragging makes it permanent.
    fn move_tab(&mut self, tab: TabId, group: GroupId, index: usize) {
        if self.layout.group(group).is_none() || self.layout.tab(tab).is_none() {
            return;
        }
        self.promote(tab);
        self.layout.relocate(tab, group, index);
        self.layout.focus(tab);
    }

    /// Split Right / Move to Other Group. The only tab of the only group stays where it is: a
    /// split would leave an empty group behind, which collapses at once.
    fn split(&mut self, tab: TabId) {
        if let Some(target) = self.split_target(tab) {
            self.move_tab(tab, target, usize::MAX);
        }
    }

    /// The group `tab` moves to when it goes to the other group: that group, else a new one.
    /// None for the only tab of the only group.
    fn split_target(&mut self, tab: TabId) -> Option<GroupId> {
        let group = self.layout.group_of(tab)?;
        match self.layout.other_group(group) {
            Some(other) => Some(other),
            None if self.layout.group(group).is_some_and(|g| g.tabs().len() > 1) => {
                Some(self.layout.add_group())
            }
            None => None,
        }
    }

    /// Pinning makes a tab permanent and puts it last among the pinned tabs; unpinning puts it
    /// first among the others.
    fn set_pinned(&mut self, id: TabId, pinned: bool) {
        let Some(group) = self.layout.group_of(id) else {
            return;
        };
        let Some(tab) = self.layout.tab_mut(id) else {
            return;
        };
        if tab.pinned == pinned {
            return;
        }
        tab.pinned = pinned;
        tab.preview = false;
        let index = if pinned { usize::MAX } else { 0 };
        self.layout.relocate(id, group, index);
    }

    /// Forgets a deleted chat: stops it, closes its tab even if pinned, without a reopen entry,
    /// and drops its reopen entries.
    fn delete_chat(&mut self, chat: ChatRef, facts: &dyn Facts) -> Outcome {
        let key = TabKey::Chat(chat.clone());
        self.reopen.retain(|closed| closed.key != key);
        let mut effects = Vec::new();
        self.stop(&chat, &facts.chat(&chat), facts, &mut effects);
        if let Some(tab) = self.layout.find(&key) {
            self.layout.remove(tab);
        }
        effects.push(Effect::DeleteChatDraft(chat));
        Outcome {
            effects,
            shown: false,
        }
    }

    /// Gives the new chat `id` its session file, keeping its tab id and place.
    pub(super) fn upgrade_chat(&mut self, id: u64, session_file: &Path) -> bool {
        let old = TabKey::Chat(ChatRef::InMemory(id));
        let Some(tab) = self.layout.find(&old) else {
            return false;
        };
        let new = TabKey::Chat(ChatRef::SessionFile(session_file.to_path_buf()));
        // Another tab may have picked the chat up from the session list meanwhile.
        if let Some(duplicate) = self.layout.find(&new) {
            self.layout.remove(duplicate);
        }
        if let Some(tab) = self.layout.tab_mut(tab) {
            tab.key = new;
        }
        true
    }

    /// A file or folder at `from` was renamed to `to`: the tabs of files and diffs under it
    /// follow, keeping their ids and places. A tab already showing a new path gives way.
    pub(super) fn rename_path(&mut self, from: &Path, to: &Path) -> bool {
        let moved: Vec<(TabId, TabKey)> = self
            .layout
            .tabs
            .iter()
            .filter_map(|(id, tab)| Some((*id, renamed_key(&tab.key, from, to)?)))
            .collect();
        for (id, key) in &moved {
            if let Some(duplicate) = self.layout.find(key)
                && !moved.iter().any(|(m, _)| *m == duplicate)
            {
                self.layout.remove(duplicate);
            }
            if let Some(tab) = self.layout.tab_mut(*id) {
                tab.key = key.clone();
            }
        }
        !moved.is_empty()
    }

    /// Q62: the focused group's active tab if it is a chat, else the most recently focused
    /// chat tab, else none.
    pub(super) fn current_chat(&self) -> Option<&ChatRef> {
        let active = self.layout.active_tab().into_iter();
        active
            .chain(self.recent_chats.iter().copied())
            .find_map(|tab| self.layout.tab(tab)?.key.chat())
    }
}

/// Remembers `visit` on top of `stack`, once, forgetting the oldest beyond the depth.
fn push_visit(stack: &mut Vec<Visit>, visit: Visit) {
    if stack.last().is_some_and(|top| top.tab == visit.tab) {
        return;
    }
    stack.push(visit);
    if stack.len() > HISTORY_DEPTH {
        stack.remove(0);
    }
}

/// `key` with its path moved from under `from` to under `to`, if it names a path under `from`.
fn renamed_key(key: &TabKey, from: &Path, to: &Path) -> Option<TabKey> {
    let moved = |path: &Path| {
        let rest = path.strip_prefix(from).ok()?;
        // Joining an empty path would add a trailing separator.
        Some(if rest.as_os_str().is_empty() {
            to.to_path_buf()
        } else {
            to.join(rest)
        })
    };
    match key {
        TabKey::File(path) => Some(TabKey::File(moved(path)?)),
        TabKey::Diff { path, source } => Some(TabKey::Diff {
            path: moved(path)?,
            source: source.clone(),
        }),
        _ => None,
    }
}
