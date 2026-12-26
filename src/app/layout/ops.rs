//! The commands, applied to one worktree's layout and the runtime state kept beside it.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use super::model::{ChatRef, DocRef, GroupId, Layout, Side, Tab, TabId, TabKey};
use super::status::Watched;
use super::{Busy, ChatFacts, Command, Confirm, ConfirmItem, Effect, Facts, Place, Reveal};

/// How many closed tabs ⌘⇧T can bring back, per worktree.
const REOPEN_DEPTH: usize = 10;

/// One worktree's layout and its in-memory companions.
#[derive(Debug)]
pub(super) struct Worktree {
    pub(super) layout: Layout,
    /// Closed tabs, the most recent last.
    reopen: VecDeque<Closed>,
    /// Tabs in the order they were last the focused group's active tab, the most recent first.
    /// May list closed tabs.
    recent: Vec<TabId>,
    /// What each chat tab showed when last watched, for its unseen flag.
    pub(super) watched: HashMap<TabId, Watched>,
}

/// A closed tab ⌘⇧T can bring back, and where it was.
#[derive(Debug)]
struct Closed {
    key: TabKey,
    /// A browser tab's last URL and title.
    url: Option<String>,
    title: Option<String>,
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
            recent: Vec::new(),
            watched: HashMap::new(),
        }
    }

    pub(super) fn apply(&mut self, command: Command, facts: &dyn Facts) -> Outcome {
        // Also before the command: a restored layout has a tab in front that no command put there.
        self.note_front();
        let outcome = self.run(command, facts);
        self.note_front();
        self.recent.retain(|t| self.layout.tab(*t).is_some());
        outcome
    }

    /// The tab in front is the most recent one.
    fn note_front(&mut self) {
        if let Some(tab) = self.layout.active_tab() {
            self.recent.retain(|t| *t != tab);
            self.recent.insert(0, tab);
        }
    }

    fn run(&mut self, command: Command, facts: &dyn Facts) -> Outcome {
        match command {
            Command::Open { key, place } => self.open(key, place, false, facts),
            Command::Preview { key, place } => self.open(key, place, true, facts),
            Command::OpenTerminal { cwd, place } => {
                let outcome = self.open(TabKey::Terminal, place, false, facts);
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
            Command::OpenAgentTerminal { place } => {
                let (group, index) = self.slot(place);
                let tab = Tab {
                    agents_terminal: true,
                    ..Tab::new(TabKey::Terminal)
                };
                let id = self.layout.insert(group, index, tab);
                Outcome {
                    effects: vec![Effect::AgentTerminalOpened(id)],
                    shown: false,
                }
            }
            Command::OpenBrowser { url, place, reveal } => self.open_browser(url, place, reveal),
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
            Command::MoveToOther(tab) => {
                self.move_to_other(tab);
                Outcome::default()
            }
            Command::SplitGroup { tab, group, side } => {
                if self.layout.can_split(tab, group, side)
                    && let Some(new) = self.layout.split_group(group, side)
                {
                    self.move_tab(tab, new, usize::MAX);
                }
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
                        self.layout
                            .tab(*id)
                            .is_some_and(|t| !t.pinned && t.key.in_editor())
                    })
                    .collect();
                self.close(covered, confirmed, facts, |confirmed| {
                    Command::CloseEditorTabs { confirmed }
                })
            }
            Command::Reopen => self.reopen(facts),
            Command::DeleteChat(chat) => self.delete_chat(chat, facts),
            Command::MergeIntoOther(group) => {
                if self.layout.group(group).is_some()
                    && let Some(other) = self.layout.other_group(group)
                {
                    self.layout.merge_into(group, other);
                }
                Outcome::default()
            }
            Command::MergeAll => {
                if let [first, ref others @ ..] = self.layout.groups()[..] {
                    for group in others {
                        self.layout.merge_into(*group, first);
                    }
                }
                Outcome::default()
            }
            Command::Resize { split, ratio } => {
                self.layout.set_ratio(split, ratio);
                Outcome::default()
            }
            Command::EvenOut(split) => {
                self.layout.even_out(split);
                Outcome::default()
            }
            Command::FocusNextGroup => {
                let next = self.layout.next_group(self.layout.active_group());
                match next.and_then(|g| self.layout.group(g)?.active()) {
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
        let (group, index) = self.slot(place);
        self.add(key, group, index, preview, facts)
    }

    /// The group and index a new tab at `place` gets, splitting the view if `place` asks for it.
    fn slot(&mut self, place: Place) -> (GroupId, usize) {
        let active = self.layout.active_group();
        match place {
            Place::Active => (active, usize::MAX),
            Place::Other => match self.layout.other_group(active) {
                Some(other) => (other, usize::MAX),
                None if self
                    .layout
                    .group(active)
                    .is_some_and(|g| !g.tabs().is_empty()) =>
                {
                    let right = self.layout.split_group(active, Side::Right);
                    (right.unwrap_or(active), usize::MAX)
                }
                None => (active, usize::MAX),
            },
            Place::Beside => (
                self.layout.other_group(active).unwrap_or(active),
                usize::MAX,
            ),
            Place::In(group) if self.layout.group(group).is_some() => (group, usize::MAX),
            Place::In(_) => (active, usize::MAX),
            Place::After(source) => match self.layout.group_of(source) {
                Some(group) => {
                    let tabs = self.layout.group(group).map_or(&[][..], |g| g.tabs());
                    let at = tabs.iter().position(|t| *t == source).unwrap_or(tabs.len());
                    (group, at + 1)
                }
                None => (active, usize::MAX),
            },
        }
    }

    /// Opens a new browser tab on `url`.
    fn open_browser(&mut self, url: Option<String>, place: Place, reveal: Reveal) -> Outcome {
        let (group, index) = self.slot(place);
        let tab = Tab {
            url: url.filter(|url| !url.is_empty()),
            ..Tab::new(TabKey::Browser)
        };
        let id = self.layout.insert(group, index, tab);
        match reveal {
            Reveal::Focus => {
                self.layout.focus(id);
            }
            Reveal::Front => {
                self.layout.show_in_group(id);
            }
            Reveal::Background => {}
        }
        Outcome {
            effects: vec![Effect::BrowserOpened(id)],
            shown: reveal == Reveal::Focus,
        }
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
            self.move_to_other(tab);
            return;
        }
        let Some(target) = self.other_or_new_group(tab) else {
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
    /// focuses it. Chats and web pages never open as previews; owned chats open view-only;
    /// archived chats are unarchived.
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
        let preview = preview && key.can_preview();
        let browser = key == TabKey::Browser;
        let tab = Tab {
            preview,
            view_only,
            ..Tab::new(key)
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
            if browser {
                effects.push(Effect::BrowserOpened(id));
            }
        }
        Outcome::shown(effects)
    }

    /// Brings back the most recently closed tab that can come back: at its old index in its old
    /// group, or at the end of the active group if that group is gone. Deleted chats are
    /// skipped; a chat is unarchived; a web page comes back at its last URL, as a new page.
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
            let browser = closed.key == TabKey::Browser;
            let tab = Tab {
                url: closed.url,
                title: closed.title,
                ..Tab::new(closed.key)
            };
            let id = self.layout.insert(group, index, tab);
            self.layout.focus(id);
            if browser {
                effects.push(Effect::BrowserOpened(id));
            }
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
            TabKey::Browser => effects.push(Effect::EndPage(id)),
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
            url: tab.url,
            title: tab.title,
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

    /// Where back / forward find a tab they remember as `tab`, showing `key`: `Some(Some(tab))`
    /// while it (or another with its key) is open, `Some(None)` for a closed file, diff or
    /// commit that a preview can bring back, `None` for a closed chat, terminal, web page or
    /// untitled buffer.
    pub(super) fn revisit(&self, tab: TabId, key: &TabKey) -> Option<Option<TabId>> {
        if self.layout.tab(tab).is_some() {
            return Some(Some(tab));
        }
        if let Some(tab) = self.existing(key) {
            return Some(Some(tab));
        }
        matches!(
            key,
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

    /// Move to Other Group. The only tab of the only group stays where it is: a split would leave
    /// an empty group behind, which collapses at once.
    fn move_to_other(&mut self, tab: TabId) {
        if let Some(target) = self.other_or_new_group(tab) {
            self.move_tab(tab, target, usize::MAX);
        }
    }

    /// The group `tab` moves to when it goes to the other group: that group, else a new one.
    /// None for the only tab of the only group.
    fn other_or_new_group(&mut self, tab: TabId) -> Option<GroupId> {
        let group = self.layout.group_of(tab)?;
        match self.layout.other_group(group) {
            Some(other) => Some(other),
            None if self.layout.group(group).is_some_and(|g| g.tabs().len() > 1) => {
                self.layout.split_group(group, Side::Right)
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

    /// The focused group's active tab if it is a chat, else the most recently focused
    /// chat tab, else none.
    pub(super) fn current_chat(&self) -> Option<&ChatRef> {
        let active = self.layout.active_tab().into_iter();
        active
            .chain(self.recent.iter().copied())
            .find_map(|tab| self.layout.tab(tab)?.key.chat())
    }

    /// The tab `wanted` accepts that was in front last: the focused group's active tab, else the
    /// most recent one, else, of those that never were, the first in the strip.
    pub(super) fn latest_tab(&self, wanted: impl Fn(TabId, &Tab) -> bool) -> Option<TabId> {
        let groups = self.layout.groups().into_iter();
        let strip = groups.filter_map(|group| self.layout.group(group));
        let active = self.layout.active_tab().into_iter();
        active
            .chain(self.recent.iter().copied())
            .chain(strip.flat_map(|group| group.tabs().iter().copied()))
            .find(|tab| self.layout.tab(*tab).is_some_and(|t| wanted(*tab, t)))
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
