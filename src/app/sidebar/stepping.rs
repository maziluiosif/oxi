//! Tab-style switching, from anywhere in the app: ⌥⌘→ / ⌥⌘← (Ctrl+PgDn / PgUp elsewhere) open
//! the next or previous row the sidebar shows, top to bottom across projects: each chat, and a
//! project, checkout or work tree row that lists none (folded, or only older chats) as one
//! stop. It wraps around, as browser and editor tabs do. While a
//! document shows in the editor, the keys switch editor tabs instead (`handle_editor_tab_keys`
//! takes them first).
//!
//! ⌥⌘↓ / ⌥⌘↑ (Ctrl+Shift+PgDn / PgUp elsewhere) show more or less of the open chat's row, one
//! level a press: ↓ unfolds the project, then its checkout, then lists ten more older chats in
//! place; ↑ undoes that in reverse, ending with the project folded.

use super::*;
use crate::app::state::SessionKey;

/// How many more older chats one press of ⌥⌘↓ (or a click on the link) lists.
pub(super) const OLDER_PAGE: usize = 10;

/// What one row lists under it.
pub(super) struct RowChats {
    /// The chats it lists, top to bottom.
    pub listed: Vec<usize>,
    /// Older chats listed in place, after ⌥⌘↓ or the link asked for them.
    pub older_shown: usize,
    /// Older chats still behind the "Show older" link.
    pub older_left: usize,
}

/// Whether a chat gets a row in its list, given the list's fold state and the search.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Listing {
    Listed,
    /// Older than today in an unfolded list: counted in its "Show N older chats" link.
    Older,
    Hidden,
}

impl OxiApp {
    /// Whether the chat list of row `wi` is folded by the row itself: the project or work
    /// tree's own fold, or for the main checkout beside work trees, its "checkout" group.
    pub(super) fn sidebar_row_own_folded(&self, wi: usize, checkout_row: bool) -> bool {
        let workspace = &self.conv.workspaces[wi];
        if checkout_row {
            workspace.folded_groups.iter().any(|key| key == "checkout")
        } else {
            workspace.sidebar_folded
        }
    }

    /// Whether project `parent`'s fold hides the work trees under it. Search and History
    /// unfold everything.
    pub(super) fn sidebar_worktree_parent_folded(&self, parent: usize, q: &str) -> bool {
        self.conv.workspaces[parent].sidebar_folded && q.is_empty() && !self.conv.sidebar.history
    }

    /// Whether chat `si` of workspace `wi` gets a row: `folded` is its list's fold, `q` the
    /// lowercased search.
    pub(super) fn sidebar_session_listing(
        &mut self,
        wi: usize,
        si: usize,
        group: SidebarGroup,
        folded: bool,
        q: &str,
        ctx: &egui::Context,
    ) -> Listing {
        if self.sidebar_hides_placeholder(wi, si) {
            return Listing::Hidden;
        }
        // An orchestrator worker's chat shows above its lead's composer instead.
        let open_here = wi == self.conv.active_workspace && si == self.conv.workspaces[wi].active;
        if !open_here
            && self.hidden_worker_chat(
                self.conv.workspaces[wi].sessions[si]
                    .session_file
                    .as_deref(),
            )
        {
            return Listing::Hidden;
        }
        let searching = !q.is_empty();
        let history = self.conv.sidebar.history;
        // Folded: only the open chat stays; its running and waiting neighbours are listed
        // under "Needs you" / "Running" at the top instead. Unfolded, in-progress chats and
        // chats that need attention stay visible.
        let exceptional = if folded {
            self.sidebar_session_kept_when_folded(wi, si)
        } else {
            self.sidebar_session_needs_visibility(wi, si, ctx)
        };
        if !searching
            && !history
            && (!matches!(group, SidebarGroup::Pinned | SidebarGroup::Today) || folded)
            && !exceptional
        {
            return if !folded && group == SidebarGroup::Older {
                Listing::Older
            } else {
                Listing::Hidden
            };
        }
        if history && !self.sidebar_session_in_history_period(wi, si) {
            return Listing::Hidden;
        }
        if searching && !self.session_matches_search(wi, si, q) {
            return Listing::Hidden;
        }
        Listing::Listed
    }

    /// How many older chats row `wi` has been asked to list in place.
    pub(super) fn sidebar_older_requested(&self, wi: usize) -> usize {
        let root = &self.conv.workspaces[wi].root_path;
        self.conv
            .sidebar
            .older_shown
            .get(root)
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn set_sidebar_older_requested(&mut self, wi: usize, count: usize) {
        let root = self.conv.workspaces[wi].root_path.clone();
        if count == 0 {
            self.conv.sidebar.older_shown.remove(&root);
        } else {
            self.conv.sidebar.older_shown.insert(root, count);
        }
    }

    /// The chats row `wi` lists, in order: its pinned and today's chats, the ones kept in view
    /// (open, running, waiting), and as many older chats as it was asked to show.
    pub(super) fn sidebar_row_chats(
        &mut self,
        wi: usize,
        folded: bool,
        q: &str,
        ctx: &egui::Context,
    ) -> RowChats {
        let requested = self.sidebar_older_requested(wi);
        let mut row = RowChats {
            listed: Vec::new(),
            older_shown: 0,
            older_left: 0,
        };
        for (si, group) in sidebar_session_order(&self.conv.workspaces[wi]) {
            match self.sidebar_session_listing(wi, si, group, folded, q, ctx) {
                Listing::Listed => row.listed.push(si),
                Listing::Older if row.older_shown < requested => {
                    row.older_shown += 1;
                    row.listed.push(si);
                }
                Listing::Older => row.older_left += 1,
                Listing::Hidden => {}
            }
        }
        row
    }

    /// The stops ⌥⌘← / → walk, top to bottom: the "Needs you" and "Running" chats, then each
    /// project's chats, and a project, checkout or work tree row that shows no chats (folded,
    /// or only older ones) as one stop.
    /// Search and History walk only the chats they list. Walks the rows the way
    /// `render_sidebar_session_list` and `render_sidebar_workspace` draw them, so it answers
    /// the same with the sidebar hidden; `stepping_walks_the_rows_the_sidebar_draws` keeps the
    /// two in step.
    pub(crate) fn sidebar_stops(&mut self, ctx: &egui::Context) -> Vec<SidebarStop> {
        let mut stops = Vec::new();
        if self.conv.no_workspace && self.conv.workspaces.len() == 1 {
            return stops;
        }
        let q = self.conv.sidebar.search.trim().to_lowercase();
        let history = self.conv.sidebar.history;
        let daily = q.is_empty() && !history;
        if daily {
            stops.extend(
                self.sidebar_offscreen_activity()
                    .into_iter()
                    .map(|item| SidebarStop::Chat(self.session_key(item.wi, item.si))),
            );
        }
        let order = self.sidebar_order();
        for wi in self.sidebar_projects() {
            if history
                && self
                    .conv
                    .sidebar
                    .history_project
                    .as_ref()
                    .is_some_and(|root| root != &self.conv.workspaces[wi].root_path)
            {
                continue;
            }
            let worktrees = self.sidebar_worktrees(&order, wi);
            let before = stops.len();
            self.list_row_chats(ctx, wi, None, false, &q, &worktrees, &mut stops);
            if daily && stops.len() == before {
                stops.push(SidebarStop::Project(wi));
            }
        }
        let mut seen = std::collections::HashSet::new();
        stops.retain(|stop| seen.insert(*stop));
        stops
    }

    /// The chats under row `wi`, as `render_sidebar_workspace` lists them.
    #[allow(clippy::too_many_arguments)]
    fn list_row_chats(
        &mut self,
        ctx: &egui::Context,
        wi: usize,
        parent: Option<usize>,
        parent_folded: bool,
        q: &str,
        worktrees: &[usize],
        out: &mut Vec<SidebarStop>,
    ) {
        let checkout_row = parent == Some(wi);
        let searching_all = !q.is_empty() || self.conv.sidebar.history;
        let folded =
            !searching_all && (self.sidebar_row_own_folded(wi, checkout_row) || parent_folded);
        let is_main = self.conv.workspaces[wi].worktree.is_none();
        if parent.is_none() && is_main && !worktrees.is_empty() {
            if !folded || self.sidebar_workspace_has_kept_chats(wi) {
                self.list_row_chats(ctx, wi, Some(wi), folded, q, &[], out);
            }
            let (visible, other): (Vec<_>, Vec<_>) =
                worktrees.iter().copied().partition(|&child| {
                    searching_all || self.sidebar_workspace_has_recent_chats(child, ctx)
                });
            let other_open = !other.is_empty()
                && !folded
                && ctx.data_mut(|d| d.get_persisted::<bool>(other_worktrees_id(wi))) == Some(true);
            for child in visible
                .into_iter()
                .chain(other.into_iter().filter(|_| other_open))
            {
                let parent_folded = self.sidebar_worktree_parent_folded(wi, q);
                if parent_folded && !self.sidebar_workspace_has_kept_chats(child) {
                    continue;
                }
                self.list_row_chats(ctx, child, Some(wi), parent_folded, q, &[], out);
            }
            return;
        }
        let listed = self.sidebar_row_chats(wi, folded, q, ctx).listed;
        // A checkout or work tree row listing nothing is a stop of its own, like a project.
        if listed.is_empty() && parent.is_some() && !searching_all {
            out.push(SidebarStop::Row(wi));
        }
        for si in listed {
            out.push(SidebarStop::Chat(self.session_key(wi, si)));
        }
    }

    /// The row the open chat is listed under: (its workspace, whether it is a main checkout
    /// beside work trees, the project row above it).
    fn sidebar_open_row(&self) -> (usize, bool, usize) {
        let wi = self.conv.active_workspace;
        let top = self.sidebar_top_project(wi);
        let checkout_row = wi == top
            && self.conv.workspaces[wi].worktree.is_none()
            && !self.sidebar_worktrees(&self.sidebar_order(), wi).is_empty();
        (wi, checkout_row, top)
    }

    /// ⌥⌘↓: show more of the open chat's row, one level a press. A folded project unfolds,
    /// then a folded checkout or work tree under it, then ten more older chats list in place.
    pub(crate) fn sidebar_show_more(&mut self, ctx: &egui::Context) {
        if !self.conv.sidebar.search.trim().is_empty() || self.conv.sidebar.history {
            return;
        }
        let Some(_) = self.conv.workspaces.get(self.conv.active_workspace) else {
            return;
        };
        let (wi, checkout_row, top) = self.sidebar_open_row();
        let nested = checkout_row || wi != top;
        if self.conv.workspaces[top].sidebar_folded {
            self.conv.workspaces[top].sidebar_folded = false;
            self.sync_workspaces_to_settings();
        } else if nested && self.sidebar_row_own_folded(wi, checkout_row) {
            self.set_sidebar_row_folded(wi, checkout_row, false);
        } else {
            let row = self.sidebar_row_chats(wi, false, "", ctx);
            if row.older_left == 0 {
                return;
            }
            self.set_sidebar_older_requested(wi, row.older_shown + OLDER_PAGE);
        }
        self.conv.sidebar.reveal_active = true;
    }

    /// ⌥⌘↑: show less of the open chat's row, undoing ⌥⌘↓ a level a press: ten fewer older
    /// chats, then the checkout or work tree folds, then the project.
    pub(crate) fn sidebar_show_less(&mut self, ctx: &egui::Context) {
        if !self.conv.sidebar.search.trim().is_empty() || self.conv.sidebar.history {
            return;
        }
        let Some(_) = self.conv.workspaces.get(self.conv.active_workspace) else {
            return;
        };
        let (wi, checkout_row, top) = self.sidebar_open_row();
        let nested = checkout_row || wi != top;
        let project_folded = self.conv.workspaces[top].sidebar_folded;
        let own_folded = self.sidebar_row_own_folded(wi, checkout_row);
        let folded = project_folded || own_folded;
        let shown = if folded {
            0
        } else {
            self.sidebar_row_chats(wi, false, "", ctx).older_shown
        };
        if shown > 0 {
            self.set_sidebar_older_requested(wi, less_older(shown));
        } else if nested && !folded {
            self.set_sidebar_row_folded(wi, checkout_row, true);
        } else if !project_folded {
            self.conv.workspaces[top].sidebar_folded = true;
            self.sync_workspaces_to_settings();
        } else {
            return;
        }
        self.conv.sidebar.reveal_active = true;
    }

    /// Fold or unfold row `wi` itself, as its chevron does.
    fn set_sidebar_row_folded(&mut self, wi: usize, checkout_row: bool, fold: bool) {
        if checkout_row {
            let folds = &mut self.conv.workspaces[wi].folded_groups;
            folds.retain(|key| key != "checkout");
            if fold {
                folds.push("checkout".into());
            }
        } else {
            self.conv.workspaces[wi].sidebar_folded = fold;
        }
        self.sync_workspaces_to_settings();
    }

    /// Open the stop after (or before) the open chat, wrapping: the next chat, or the next
    /// row that shows none, at the chat last used there (as clicking the row does). The
    /// chat beside the open one in split view is skipped: opening it would close the split.
    pub(crate) fn step_sidebar(&mut self, ctx: &egui::Context, back: bool) {
        let partner = self.split_partner_peek().map(SidebarStop::Chat);
        let stops: Vec<SidebarStop> = self
            .sidebar_stops(ctx)
            .into_iter()
            .filter(|&stop| Some(stop) != partner)
            .collect();
        let wi = self.conv.active_workspace;
        let current = [
            SidebarStop::Chat(self.active_session_key()),
            SidebarStop::Row(wi),
        ]
        .into_iter()
        .find(|stop| stops.contains(stop))
        .unwrap_or(SidebarStop::Project(self.sidebar_top_project(wi)));
        let Some(next) = stepped(&stops, current, back) else {
            return;
        };
        self.close_subagent(ctx);
        match next {
            SidebarStop::Chat(key) => {
                self.select_session_in_workspace(key.workspace_idx, key.session_idx)
            }
            SidebarStop::Project(wi) => self.switch_to_project(wi),
            SidebarStop::Row(wi) => {
                self.select_workspace(wi);
                if self.conv.active_workspace == wi {
                    self.reveal_chat_view();
                    self.focus_active_view_next_frame();
                }
            }
        }
        self.conv.sidebar.reveal_active = true;
    }
}

/// Where ⌥⌘← / → can land.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum SidebarStop {
    Chat(SessionKey),
    /// A project row with no chat rows under it: folded, or nothing from today. Opens the
    /// project's last checkout, as clicking the row does.
    Project(usize),
    /// A checkout or work tree row under a project with no chat rows under it: folded, or
    /// only older chats. Opens that checkout's last chat, as clicking the row does.
    Row(usize),
}

/// A tab-style step through the sidebar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SidebarStep {
    Next,
    Previous,
    /// Show more of the open chat's row (⌥⌘↓).
    More,
    /// Show less of it (⌥⌘↑).
    Less,
}

/// The "Show older" link under a row listing `shown` older chats with `left` more behind it.
pub(super) fn older_link_label(shown: usize, left: usize) -> String {
    let chats = |n: usize| if n == 1 { "chat" } else { "chats" };
    let more = if shown > 0 { " more" } else { "" };
    if left == 0 {
        format!("All {shown} older {} shown", chats(shown))
    } else if left <= OLDER_PAGE {
        format!("Show {left}{more} older {}…", chats(left))
    } else {
        format!("Show {OLDER_PAGE}{more} of {left} older chats…")
    }
}

/// The older chats a row lists after one ⌥⌘↑ from `shown`: back to the page below.
fn less_older(shown: usize) -> usize {
    shown.saturating_sub(1) / OLDER_PAGE * OLDER_PAGE
}

/// Takes the first tab-style step key out of this frame's input, so a focused composer,
/// editor or terminal never sees it.
pub(crate) fn take_sidebar_step(input: &mut egui::InputState) -> Option<SidebarStep> {
    let mac = cfg!(target_os = "macos");
    let step = |event: &egui::Event| match event {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } => step_key(*key, *physical_key, *modifiers, mac),
        _ => None,
    };
    let position = input
        .events
        .iter()
        .position(|event| step(event).is_some())?;
    step(&input.events.remove(position))
}

/// The step `key` with `modifiers` stands for: VS Code's and the browsers' tab keys (⌥⌘→ / ⌥⌘←
/// and ⇧⌘] / ⇧⌘[ on macOS, Ctrl+PgDn / PgUp elsewhere), and the same keys down and up for
/// more and less (⌥⌘↓ / ⌥⌘↑, Ctrl+Shift+PgDn / PgUp).
fn step_key(
    key: egui::Key,
    physical_key: Option<egui::Key>,
    modifiers: egui::Modifiers,
    mac: bool,
) -> Option<SidebarStep> {
    use SidebarStep::{Less, More, Next, Previous};
    use egui::Key;
    if mac {
        let cmd = modifiers.mac_cmd && !modifiers.ctrl;
        if cmd && modifiers.alt && !modifiers.shift {
            return match key {
                Key::ArrowRight => Some(Next),
                Key::ArrowLeft => Some(Previous),
                Key::ArrowDown => Some(More),
                Key::ArrowUp => Some(Less),
                _ => None,
            };
        }
        if cmd && modifiers.shift && !modifiers.alt {
            // Shift+] arrives as `}` on a US layout; the physical key is still `]`.
            return match physical_key.unwrap_or(key) {
                Key::CloseBracket => Some(Next),
                Key::OpenBracket => Some(Previous),
                _ => None,
            };
        }
        return None;
    }
    if !modifiers.ctrl || modifiers.alt {
        return None;
    }
    match (key, modifiers.shift) {
        (Key::PageDown, false) => Some(Next),
        (Key::PageUp, false) => Some(Previous),
        (Key::PageDown, true) => Some(More),
        (Key::PageUp, true) => Some(Less),
        _ => None,
    }
}

/// Where the "Other worktrees" link under project `wi` keeps whether it is open.
pub(super) fn other_worktrees_id(wi: usize) -> egui::Id {
    egui::Id::new(("sidebar_other_worktrees", wi))
}

/// The entry after (or before) `current` in `order`, wrapping. From outside the list (the
/// open chat is filtered out by the search, say) forward starts at the top, back at the
/// bottom. `None` when there is nothing else to go to.
fn stepped<T: Copy + PartialEq>(order: &[T], current: T, back: bool) -> Option<T> {
    let n = order.len();
    let next = match order.iter().position(|&item| item == current) {
        Some(_) if n < 2 => return None,
        Some(at) if back => (at + n - 1) % n,
        Some(at) => (at + 1) % n,
        None if n == 0 => return None,
        None if back => n - 1,
        None => 0,
    };
    Some(order[next])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::Workspace;

    #[test]
    fn browser_tab_keys_step_through_the_sidebar() {
        use SidebarStep::{Less, More, Next, Previous};
        use egui::{Key, Modifiers};
        let cmd_alt = Modifiers::MAC_CMD
            .plus(Modifiers::COMMAND)
            .plus(Modifiers::ALT);
        let mac = |key, modifiers| step_key(key, None, modifiers, true);
        assert_eq!(mac(Key::ArrowRight, cmd_alt), Some(Next));
        assert_eq!(mac(Key::ArrowLeft, cmd_alt), Some(Previous));
        assert_eq!(mac(Key::ArrowDown, cmd_alt), Some(More));
        assert_eq!(mac(Key::ArrowUp, cmd_alt), Some(Less));
        let cmd_shift = Modifiers::MAC_CMD
            .plus(Modifiers::COMMAND)
            .plus(Modifiers::SHIFT);
        assert_eq!(
            step_key(
                Key::CloseCurlyBracket,
                Some(Key::CloseBracket),
                cmd_shift,
                true
            ),
            Some(Next)
        );
        assert_eq!(
            mac(Key::ArrowRight, Modifiers::MAC_CMD.plus(Modifiers::COMMAND)),
            None,
            "⌘→ is end of line"
        );
        assert_eq!(
            mac(Key::ArrowRight, Modifiers::ALT),
            None,
            "⌥→ is next word"
        );

        let other = |key, modifiers| step_key(key, None, modifiers, false);
        let ctrl = Modifiers::CTRL.plus(Modifiers::COMMAND);
        assert_eq!(other(Key::PageDown, ctrl), Some(Next));
        assert_eq!(other(Key::PageUp, ctrl), Some(Previous));
        assert_eq!(
            other(Key::PageDown, ctrl.plus(Modifiers::SHIFT)),
            Some(More)
        );
        assert_eq!(other(Key::PageUp, ctrl.plus(Modifiers::SHIFT)), Some(Less));
        assert_eq!(other(Key::PageDown, Modifiers::NONE), None);
    }

    #[test]
    fn steps_wrap_and_enter_from_outside_the_list() {
        let order = [4, 7, 2];
        assert_eq!(stepped(&order, 7, false), Some(2));
        assert_eq!(stepped(&order, 2, false), Some(4), "wraps to the top");
        assert_eq!(stepped(&order, 4, true), Some(2), "wraps to the bottom");
        assert_eq!(stepped(&order, 9, false), Some(4), "from outside: the top");
        assert_eq!(
            stepped(&order, 9, true),
            Some(2),
            "from outside: the bottom"
        );
        assert_eq!(stepped(&[4], 4, false), None, "nothing else to open");
        assert_eq!(stepped(&[4], 9, false), Some(4));
        assert_eq!(stepped::<usize>(&[], 9, false), None);
    }

    fn chat(title: &str, file: &str, age_secs: u64) -> crate::model::Session {
        let mut session = OxiApp::blank_session(title);
        session.session_file = Some(format!("/chats/{file}.jsonl"));
        session.modified = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
        session
    }

    fn workspace(root: &str, sessions: Vec<crate::model::Session>) -> Workspace {
        Workspace {
            root_path: root.into(),
            sessions,
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            worktree: None,
        }
    }

    fn key(workspace_idx: usize, session_idx: usize) -> SessionKey {
        SessionKey {
            workspace_idx,
            session_idx,
        }
    }

    fn chat_stop(workspace_idx: usize, session_idx: usize) -> SidebarStop {
        SidebarStop::Chat(key(workspace_idx, session_idx))
    }

    /// Three projects: `/a` (two chats from today, one from last week), `/b` folded with a
    /// reply nobody has seen yet, and `/c` with one chat.
    fn app() -> OxiApp {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        const WEEK: u64 = 7 * 24 * 3600;
        app.conv.workspaces = vec![
            workspace(
                "/tmp/oxi-step-a",
                vec![
                    chat("A1", "a1", 10),
                    chat("A2", "a2", 20),
                    chat("Old", "a3", WEEK),
                ],
            ),
            workspace(
                "/tmp/oxi-step-b",
                vec![chat("B1", "b1", 10), chat("B2", "b2", 20)],
            ),
            workspace("/tmp/oxi-step-c", vec![chat("C1", "c1", 10)]),
        ];
        app.conv.workspaces[1].sidebar_folded = true;
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        app.conv.settings.pinned_projects.clear();
        app.conv.settings.project_order = vec![
            "/tmp/oxi-step-a".into(),
            "/tmp/oxi-step-b".into(),
            "/tmp/oxi-step-c".into(),
        ];
        app.conv.settings.sidebar_focus_active_project = false;
        app.flow.sessions.clear();
        app.run_state_mut(key(1, 1)).completion_unseen = true;
        app
    }

    #[test]
    fn walks_needs_you_then_each_projects_chats_with_folded_projects_as_one_stop() {
        let mut app = app();
        let ctx = egui::Context::default();
        assert_eq!(
            app.sidebar_stops(&ctx),
            [
                chat_stop(1, 1),
                chat_stop(0, 0),
                chat_stop(0, 1),
                SidebarStop::Project(1),
                chat_stop(2, 0),
            ],
            "B2 finished unseen in folded B; last week's chat is not shown, B is one stop"
        );

        app.step_sidebar(&ctx, false);
        assert_eq!(app.active_session_key(), key(0, 1));
        app.step_sidebar(&ctx, false);
        assert_eq!(
            app.active_session_key(),
            key(1, 0),
            "folded B opens at its last chat"
        );
        assert!(app.conv.workspaces[1].sidebar_folded, "and stays folded");
        assert!(
            app.sidebar_stops(&ctx).contains(&chat_stop(1, 0)),
            "the open chat shows under the folded row"
        );
        app.step_sidebar(&ctx, false);
        assert_eq!(
            app.active_session_key(),
            key(2, 0),
            "on to the next project"
        );

        app.step_sidebar(&ctx, true);
        assert_eq!(app.active_session_key(), key(1, 0), "back into folded B");
        app.step_sidebar(&ctx, true);
        assert_eq!(app.active_session_key(), key(0, 1), "and out of it");
        app.step_sidebar(&ctx, true);
        app.step_sidebar(&ctx, true);
        assert_eq!(app.active_session_key(), key(1, 1), "Needs you comes first");
    }

    #[test]
    fn search_walks_only_the_matching_chats() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.conv.sidebar.search = "2".into();
        assert_eq!(
            app.sidebar_stops(&ctx),
            [chat_stop(0, 1), chat_stop(1, 1)],
            "A2 and B2 match; no project stops while searching"
        );
    }

    /// Draw the sidebar and check that ⌥⌘← / → walks exactly the rows it drew.
    fn assert_walk_matches_drawing(app: &mut OxiApp, ctx: &egui::Context, case: &str) {
        for _ in 0..2 {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 2000.0),
                    )),
                    ..Default::default()
                },
                |ui| app.render_sidebar(ui),
            );
        }
        let drawn = app.conv.sidebar.drawn_stops.clone();
        assert!(!drawn.is_empty(), "{case}: rows were drawn");
        assert_eq!(app.sidebar_stops(ctx), drawn, "{case}");
    }

    fn worktree_of(root: &str, main_root: &str, sessions: Vec<crate::model::Session>) -> Workspace {
        let mut tree = workspace(root, sessions);
        tree.worktree = Some(crate::git::worktree::WorktreeInfo {
            branch: "oxi/task".into(),
            main_root: main_root.into(),
            main_branch: "dev".into(),
        });
        tree
    }

    #[test]
    fn a_checkout_with_only_older_chats_is_one_stop() {
        let mut app = app();
        let ctx = egui::Context::default();
        const WEEK: u64 = 7 * 24 * 3600;
        // `/a`'s main checkout has only last week's chats; its work tree has one from today.
        app.conv.workspaces[0].sessions = vec![
            chat("Old 1", "a-old-1", WEEK),
            chat("Old 2", "a-old-2", WEEK + 1),
        ];
        app.conv.workspaces[0].active = 1;
        app.conv.workspaces.push(worktree_of(
            "/tmp/oxi-step-a-tree",
            "/tmp/oxi-step-a",
            vec![chat("T1", "t1", 10)],
        ));
        // Opened directly: leaving a chat through `select_session_in_workspace` saves it, which
        // would make it today's.
        app.conv.active_workspace = 3;
        assert_eq!(
            app.sidebar_stops(&ctx),
            [
                chat_stop(1, 1),
                SidebarStop::Row(0),
                chat_stop(3, 0),
                SidebarStop::Project(1),
                chat_stop(2, 0),
            ],
            "the checkout lists no chats, so its row is a stop"
        );

        app.step_sidebar(&ctx, true);
        assert_eq!(
            app.active_session_key(),
            key(0, 1),
            "the checkout opens at its last chat"
        );
        assert!(
            app.sidebar_stops(&ctx).contains(&chat_stop(0, 1)),
            "which shows under the row while it is open"
        );
        app.step_sidebar(&ctx, false);
        assert_eq!(app.active_session_key(), key(3, 0), "on to the work tree");
        app.step_sidebar(&ctx, true);
        assert_eq!(
            app.active_session_key(),
            key(0, 1),
            "and back into the checkout"
        );

        // A folded work tree row is a stop too, unless it holds the open chat.
        app.conv.workspaces[3].sidebar_folded = true;
        app.select_session_in_workspace(2, 0);
        assert!(app.sidebar_stops(&ctx).contains(&SidebarStop::Row(3)));
        crate::theme::apply_theme(&ctx, "dark");
        assert_walk_matches_drawing(&mut app, &ctx, "chatless checkout and work tree rows");
        app.conv.sidebar.search = "old".into();
        assert!(
            !app.sidebar_stops(&ctx)
                .iter()
                .any(|stop| matches!(stop, SidebarStop::Row(_))),
            "no row stops while searching"
        );
    }

    #[test]
    fn stepping_walks_the_rows_the_sidebar_draws() {
        let mut app = app();
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx, "dark");
        let check = |app: &mut OxiApp, case: &str| assert_walk_matches_drawing(app, &ctx, case);
        // A work tree of `/a`, so `/a` lists its main checkout and the work tree as rows.
        app.conv.workspaces.push(worktree_of(
            "/tmp/oxi-step-a-tree",
            "/tmp/oxi-step-a",
            vec![chat("T1", "t1", 10)],
        ));
        check(&mut app, "daily list");
        assert!(
            app.conv.sidebar.drawn_stops.contains(&chat_stop(3, 0)),
            "the work tree's chat is listed"
        );
        assert!(
            app.conv
                .sidebar
                .drawn_stops
                .contains(&SidebarStop::Project(1)),
            "folded B is a stop"
        );
        app.conv.workspaces[0].folded_groups.push("checkout".into());
        check(&mut app, "the main checkout folded");
        app.conv.workspaces[0].sidebar_folded = true;
        check(&mut app, "the open project folded");
        app.conv.sidebar.search = "1".into();
        check(&mut app, "searching");
        app.conv.sidebar.search.clear();
        app.conv.sidebar.history = true;
        check(&mut app, "history");
    }

    #[test]
    fn show_more_unfolds_then_pages_older_chats_and_show_less_undoes_it() {
        let mut app = app();
        let ctx = egui::Context::default();
        const DAY: u64 = 24 * 3600;
        // `/c`: one chat from today and 25 older ones.
        let mut sessions = vec![chat("C1", "c1", 10)];
        sessions.extend((0..25).map(|n| chat("Older", &format!("c-old-{n}"), 2 * DAY + n)));
        app.conv.workspaces[2] = workspace("/tmp/oxi-step-c", sessions);
        app.conv.workspaces[2].sidebar_folded = true;
        app.select_session_in_workspace(2, 0);
        let listed = |app: &mut OxiApp| {
            let row = app.sidebar_row_chats(2, app.conv.workspaces[2].sidebar_folded, "", &ctx);
            (row.older_shown, row.older_left)
        };

        app.sidebar_show_more(&ctx);
        assert!(!app.conv.workspaces[2].sidebar_folded, "first it unfolds");
        assert_eq!(listed(&mut app), (0, 25));
        app.sidebar_show_more(&ctx);
        assert_eq!(listed(&mut app), (10, 15), "then ten older chats");
        assert!(
            app.sidebar_stops(&ctx).contains(&chat_stop(2, 10)),
            "which ⌥⌘← / → walk"
        );
        app.sidebar_show_more(&ctx);
        app.sidebar_show_more(&ctx);
        assert_eq!(listed(&mut app), (25, 0), "the last page is short");
        app.sidebar_show_more(&ctx);
        assert_eq!(listed(&mut app), (25, 0), "nothing more to show");

        app.sidebar_show_less(&ctx);
        assert_eq!(listed(&mut app), (20, 5), "back a page");
        app.sidebar_show_less(&ctx);
        app.sidebar_show_less(&ctx);
        assert_eq!(listed(&mut app), (0, 25));
        assert!(!app.conv.workspaces[2].sidebar_folded);
        app.sidebar_show_less(&ctx);
        assert!(app.conv.workspaces[2].sidebar_folded, "and last it folds");
        app.sidebar_show_less(&ctx);
        assert!(
            app.conv.workspaces[2].sidebar_folded,
            "nothing less to show"
        );

        // The ten older chats stay listed when another project opens.
        app.sidebar_show_more(&ctx);
        app.sidebar_show_more(&ctx);
        app.select_session_in_workspace(0, 0);
        assert_eq!(listed(&mut app), (10, 15));
        crate::theme::apply_theme(&ctx, "dark");
        assert_walk_matches_drawing(&mut app, &ctx, "older chats listed in place");
    }

    #[test]
    fn show_more_and_less_go_through_a_work_tree_row() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.conv.workspaces.push(worktree_of(
            "/tmp/oxi-step-a-tree",
            "/tmp/oxi-step-a",
            vec![chat("T1", "t1", 10)],
        ));
        app.select_session_in_workspace(3, 0);
        app.sidebar_show_less(&ctx);
        assert!(app.conv.workspaces[3].sidebar_folded, "the work tree folds");
        assert!(!app.conv.workspaces[0].sidebar_folded);
        app.sidebar_show_less(&ctx);
        assert!(app.conv.workspaces[0].sidebar_folded, "then its project");
        app.sidebar_show_more(&ctx);
        assert!(
            !app.conv.workspaces[0].sidebar_folded,
            "the project unfolds"
        );
        assert!(app.conv.workspaces[3].sidebar_folded);
        app.sidebar_show_more(&ctx);
        assert!(!app.conv.workspaces[3].sidebar_folded, "then the work tree");

        // The main checkout beside it folds as its own row.
        app.select_session_in_workspace(0, 0);
        app.sidebar_show_less(&ctx);
        assert!(
            app.conv.workspaces[0]
                .folded_groups
                .contains(&"checkout".to_owned())
        );
        app.sidebar_show_more(&ctx);
        assert!(app.conv.workspaces[0].folded_groups.is_empty());
    }

    #[test]
    fn older_link_counts_what_is_left() {
        assert_eq!(older_link_label(0, 1), "Show 1 older chat…");
        assert_eq!(older_link_label(0, 25), "Show 10 of 25 older chats…");
        assert_eq!(older_link_label(10, 15), "Show 10 more of 15 older chats…");
        assert_eq!(older_link_label(20, 5), "Show 5 more older chats…");
        assert_eq!(older_link_label(25, 0), "All 25 older chats shown");
        assert_eq!(less_older(25), 20);
        assert_eq!(less_older(10), 0);
    }

    /// `/c`'s only work tree belongs to an Orchestrator worker, whose chat shows with its lead.
    fn app_with_a_hidden_worker() -> OxiApp {
        let mut app = app();
        const WORKER: &str = "/tmp/oxi-step-c-worker";
        app.conv.workspaces.push(worktree_of(
            WORKER,
            "/tmp/oxi-step-c",
            // The worker's own chat, and one it doesn't own (opened there by hand, say).
            vec![chat("W1", "w1", 1), chat("Other", "w2", 1)],
        ));
        app.push_demo_worker(
            key(2, 0),
            crate::delegation::Status {
                task: "w1".into(),
                state: crate::delegation::TaskState::Running,
                provider: "codex".into(),
                model: String::new(),
                title: "Worker".into(),
                chat: Some("/chats/w1.jsonl".into()),
                worktree: Some(WORKER.into()),
                result: None,
                error: None,
                worker: Some(crate::orchestrator::WorkerInfo {
                    root: "/tmp/oxi-step-c".into(),
                    cwd: WORKER.into(),
                    ..Default::default()
                }),
            },
        );
        assert!(app.hidden_worker_workspace(WORKER));
        app
    }

    #[test]
    fn a_hidden_workers_work_tree_is_neither_walked_nor_drawn() {
        let mut app = app_with_a_hidden_worker();
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx, "dark");
        assert_walk_matches_drawing(&mut app, &ctx, "a project whose only work tree is hidden");
        for si in 0..2 {
            assert!(
                !app.conv.sidebar.drawn_stops.contains(&chat_stop(3, si)),
                "the hidden work tree lists none of its chats"
            );
        }
        assert!(
            app.conv.sidebar.drawn_stops.contains(&chat_stop(2, 0)),
            "the project's own chat still is"
        );
        app.conv.workspaces[2].folded_groups.push("checkout".into());
        assert_walk_matches_drawing(&mut app, &ctx, "and its main checkout folded");
    }

    #[test]
    fn opening_a_project_skips_a_hidden_workers_work_tree() {
        let mut app = app_with_a_hidden_worker();
        // The worker's chat is the project's newest, which would otherwise pick its work tree.
        app.switch_to_project(2);
        assert_eq!(
            app.conv.active_workspace, 2,
            "the project itself, not the worker's tree"
        );
    }

    #[test]
    fn a_refused_project_switch_leaves_the_open_file_showing() {
        let mut app = app();
        let dir = std::env::temp_dir().join(format!("oxi-step-dirty-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file.rs");
        std::fs::write(&file, "original").unwrap();
        // The editor opens files of the open project only.
        app.conv.workspaces[0].root_path = dir.to_string_lossy().into_owned();
        app.open_editor_file(file);
        let document = &mut app.conv.editor.documents[0];
        document.content = "unsaved changes".into();
        document.dirty = true;
        let open = app.conv.editor.active;
        assert!(open.is_some());

        app.switch_to_project(2);

        assert_eq!(
            app.conv.active_workspace, 0,
            "unsaved changes keep the project"
        );
        assert_eq!(app.conv.editor.active, open, "and the file stays in view");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
