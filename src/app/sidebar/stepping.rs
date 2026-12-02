//! Which rows the sidebar lists, and tab-style switching through them.
//!
//! The daily list shows every project, the first ten work trees of each and the first ten
//! chats of each checkout, in `settings.sidebar_sort` order. Rows that need you (pinned,
//! open, running, waiting) are listed past the ten, in their place; the rest wait behind a
//! "Show N more…" link that opens the project in History. Search and History list all.
//!
//! ⌥⌘→ / ⌥⌘← (Ctrl+PgDn / PgUp elsewhere) open the next or previous row the sidebar shows, top
//! to bottom across projects: each chat, and a project, checkout or work tree row that lists
//! none (folded, or no chats) as one stop. It wraps around, as browser and editor tabs do.
//! While a document shows in the editor, the keys switch editor tabs instead
//! (`handle_editor_tab_keys` takes them first).
//!
//! ⌥⌘↓ / ⌥⌘↑ (Ctrl+Shift+PgDn / PgUp elsewhere) unfold or fold the open chat's row, one level a
//! press: ↓ unfolds the project, then its checkout or work tree; ↑ folds them in reverse.

use super::*;
use crate::app::state::SessionKey;

/// How many chats a checkout, and how many work trees a project, list in the daily list
/// before a "Show N more…" link.
pub(super) const ROW_LIMIT: usize = 10;

/// What one row lists under it.
pub(super) struct RowChats {
    /// The chats it lists, top to bottom.
    pub listed: Vec<usize>,
    /// Chats past the limit, behind the "Show N more chats" link.
    pub more: usize,
}

/// The work trees a project lists under it.
pub(super) struct RowWorktrees {
    /// The work trees it lists, top to bottom.
    pub listed: Vec<usize>,
    /// Work trees past the limit, behind the "Show N more worktrees" link.
    pub more: usize,
}

/// Whether a chat gets a row in its list, given the list's fold state and the search.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Listing {
    /// Listed whatever the limit: pinned, open, running or needing you.
    Kept,
    /// Listed while the list is within its limit (always, in search and History).
    Listed,
    Hidden,
}

/// Rows `kept` (listed whatever the limit) and the rest, in order, listed while the total
/// stays within `limit`: the kept rows take their places first. Returns the listed rows and
/// how many are left over.
pub(super) fn within_limit<T>(rows: Vec<(T, bool)>, limit: usize) -> (Vec<T>, usize) {
    let kept = rows.iter().filter(|(_, kept)| *kept).count();
    let mut room = limit.saturating_sub(kept);
    let mut more = 0;
    let mut listed = Vec::with_capacity(rows.len().min(limit.max(kept)));
    for (row, kept) in rows {
        if kept {
            listed.push(row);
        } else if room > 0 {
            room -= 1;
            listed.push(row);
        } else {
            more += 1;
        }
    }
    (listed, more)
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
        if searching {
            return if self.session_matches_search(wi, si, q) {
                Listing::Listed
            } else {
                Listing::Hidden
            };
        }
        if history {
            return if self.sidebar_session_in_history_period(wi, si) {
                Listing::Listed
            } else {
                Listing::Hidden
            };
        }
        // Folded: only the open chat stays; its running and waiting neighbours are listed
        // under "Needs you" / "Running" at the top instead.
        if folded {
            return if self.sidebar_session_kept_when_folded(wi, si) {
                Listing::Kept
            } else {
                Listing::Hidden
            };
        }
        if group == SidebarGroup::Pinned || self.sidebar_session_needs_visibility(wi, si, ctx) {
            Listing::Kept
        } else if group == SidebarGroup::Archived {
            Listing::Hidden
        } else {
            Listing::Listed
        }
    }

    /// The chats row `wi` lists, in order: in the daily list the first ten, plus any past
    /// them that are pinned, open, running or need you; in search and History all that match.
    pub(super) fn sidebar_row_chats(
        &mut self,
        wi: usize,
        folded: bool,
        q: &str,
        ctx: &egui::Context,
    ) -> RowChats {
        let daily = q.is_empty() && !self.conv.sidebar.history;
        let rows: Vec<(usize, bool)> = self
            .sidebar_session_order(wi)
            .into_iter()
            .filter_map(|(si, group)| {
                match self.sidebar_session_listing(wi, si, group, folded, q, ctx) {
                    Listing::Kept => Some((si, true)),
                    Listing::Listed => Some((si, false)),
                    Listing::Hidden => None,
                }
            })
            .collect();
        let limit = if daily { ROW_LIMIT } else { usize::MAX };
        let (listed, more) = within_limit(rows, limit);
        RowChats { listed, more }
    }

    /// The work trees project `wi` lists of its `worktrees` (sorted): in the daily list the
    /// first ten, plus any past them that are open or hold a chat that runs or needs you.
    /// Folded, it hands them all on: each then shows only if it holds the open chat. Search
    /// and History list all.
    pub(super) fn sidebar_row_worktrees(
        &self,
        worktrees: &[usize],
        folded: bool,
        q: &str,
        ctx: &egui::Context,
    ) -> RowWorktrees {
        if folded || !q.is_empty() || self.conv.sidebar.history {
            return RowWorktrees {
                listed: worktrees.to_vec(),
                more: 0,
            };
        }
        let rows = worktrees
            .iter()
            .map(|&child| {
                let kept = child == self.conv.active_workspace
                    || (0..self.conv.workspaces[child].sessions.len())
                        .any(|si| self.sidebar_session_needs_visibility(child, si, ctx));
                (child, kept)
            })
            .collect();
        let (listed, more) = within_limit(rows, ROW_LIMIT);
        RowWorktrees { listed, more }
    }

    /// The stops ⌥⌘← / → walk, top to bottom: the "Needs you" and "Running" chats, then each
    /// project's chats, and a project, checkout or work tree row that shows no chats (folded,
    /// or none to show) as one stop.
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
            for child in self.sidebar_row_worktrees(worktrees, folded, q, ctx).listed {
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

    /// ⌥⌘↓: show more of the open chat's row, one level a press: a folded project unfolds,
    /// then a folded checkout or work tree under it.
    pub(crate) fn sidebar_show_more(&mut self) {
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
            return;
        }
        self.conv.sidebar.reveal_active = true;
    }

    /// ⌥⌘↑: show less of the open chat's row, undoing ⌥⌘↓ a level a press: the checkout or
    /// work tree folds, then the project.
    pub(crate) fn sidebar_show_less(&mut self) {
        if !self.conv.sidebar.search.trim().is_empty() || self.conv.sidebar.history {
            return;
        }
        let Some(_) = self.conv.workspaces.get(self.conv.active_workspace) else {
            return;
        };
        let (wi, checkout_row, top) = self.sidebar_open_row();
        let nested = checkout_row || wi != top;
        let project_folded = self.conv.workspaces[top].sidebar_folded;
        let folded = project_folded || self.sidebar_row_own_folded(wi, checkout_row);
        if nested && !folded {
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
    /// A project row with no chat rows under it: folded, or no chats. Opens the project's
    /// last checkout, as clicking the row does.
    Project(usize),
    /// A checkout or work tree row under a project with no chat rows under it: folded, or
    /// no chats. Opens that checkout's last chat, as clicking the row does.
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

/// The "Show N more…" link under a list with `more` `noun`s past its limit.
pub(super) fn more_link_label(more: usize, noun: &str) -> String {
    let plural = if more == 1 { "" } else { "s" };
    format!("Show {more} more {noun}{plural}…")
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

    /// A saved chat changed `age_secs` ago, its file named (as oxi names them) for when it
    /// was made: then too, so Date created and Last activity agree until it changes.
    fn chat(title: &str, file: &str, age_secs: u64) -> crate::model::Session {
        let mut session = OxiApp::blank_session(title);
        let made = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
        let nanos = made
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        session.session_file = Some(format!("/chats/{file}/session-{nanos}.jsonl"));
        session.modified = made;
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
            added_at: None,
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

    /// Three projects, in the order they were added (none has a date): `/a` (two chats from
    /// today, one from last week), `/b` folded with a reply nobody has seen yet, and `/c`
    /// with one chat. Sorted by date created, so leaving a chat (which saves it) moves nothing.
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
        app.conv.settings.sidebar_sort = crate::settings::SidebarSort::DateCreated;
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
                chat_stop(0, 2),
                SidebarStop::Project(1),
                chat_stop(2, 0),
            ],
            "B2 finished unseen in folded B; last week's chat is listed too, B is one stop"
        );

        app.step_sidebar(&ctx, false);
        assert_eq!(app.active_session_key(), key(0, 1));
        app.step_sidebar(&ctx, false);
        assert_eq!(app.active_session_key(), key(0, 2));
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
        assert_eq!(app.active_session_key(), key(0, 2), "and out of it");
        for _ in 0..3 {
            app.step_sidebar(&ctx, true);
        }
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
    fn a_list_takes_its_kept_rows_first_and_fills_the_rest_in_order() {
        let rows = |kept: &[usize]| -> Vec<(usize, bool)> {
            (0..14).map(|n| (n, kept.contains(&n))).collect()
        };
        assert_eq!(
            within_limit(rows(&[]), 10),
            ((0..10).collect::<Vec<_>>(), 4)
        );
        assert_eq!(
            within_limit(rows(&[12, 13]), 10),
            ((0..8).chain([12, 13]).collect::<Vec<_>>(), 4),
            "kept rows past the ten stay in their place and take two of its spots"
        );
        let all: Vec<usize> = (0..14).collect();
        assert_eq!(
            within_limit(rows(&all), 10),
            (all.clone(), 0),
            "more kept rows than the limit: all of them"
        );
        assert_eq!(within_limit(rows(&[]), usize::MAX), (all, 0));
    }

    #[test]
    fn a_checkout_lists_ten_chats_and_keeps_the_ones_that_need_you() {
        let mut app = app();
        let ctx = egui::Context::default();
        // `/c`: 25 chats, newest first by index; the oldest is pinned, one finished unseen.
        let sessions = (0..25u64)
            .map(|n| chat(&format!("Chat {n}"), &format!("c{n}"), 10 + n))
            .collect();
        app.conv.workspaces[2] = workspace("/tmp/oxi-step-c", sessions);
        let pinned = app.conv.workspaces[2].sessions[24].session_file.clone();
        app.conv.workspaces[2].pinned = pinned.into_iter().collect();
        app.run_state_mut(key(2, 20)).completion_unseen = true;
        let row = app.sidebar_row_chats(2, false, "", &ctx);
        assert_eq!(
            row.listed,
            std::iter::once(24)
                .chain(0..8)
                .chain([20])
                .collect::<Vec<_>>(),
            "the pinned chat leads; the unseen one keeps its place past the ten"
        );
        assert_eq!(row.more, 15);
        assert_eq!(more_link_label(row.more, "chat"), "Show 15 more chats…");
        crate::theme::apply_theme(&ctx, "dark");
        assert_walk_matches_drawing(&mut app, &ctx, "a checkout past its ten chats");

        app.conv.sidebar.search = "chat".into();
        let row = app.sidebar_row_chats(2, false, "chat", &ctx);
        assert_eq!((row.listed.len(), row.more), (25, 0), "search lists all");
        app.conv.sidebar.search.clear();
        app.conv.sidebar.history = true;
        let row = app.sidebar_row_chats(2, false, "", &ctx);
        assert_eq!((row.listed.len(), row.more), (25, 0), "so does History");
        app.conv.sidebar.history = false;

        // Archived chats show only in History and search.
        let archived = app.conv.workspaces[2].sessions[0].session_file.clone();
        app.conv.workspaces[2].archived = archived.into_iter().collect();
        assert!(
            !app.sidebar_row_chats(2, false, "", &ctx)
                .listed
                .contains(&0)
        );
    }

    #[test]
    fn a_project_lists_ten_work_trees_and_keeps_the_open_and_busy_ones() {
        let mut app = app();
        let ctx = egui::Context::default();
        // `/a` gets twelve work trees, each made after the one before.
        for n in 0..12 {
            let mut tree = worktree_of(
                &format!("/tmp/oxi-step-a-tree-{n}"),
                "/tmp/oxi-step-a",
                vec![chat("Tree chat", &format!("t{n}"), 100 + n)],
            );
            tree.added_at = Some(1000 + n as i64);
            app.conv.workspaces.push(tree);
        }
        let tree = |n: usize| 3 + n;
        // The oldest has a reply nobody has seen yet.
        app.run_state_mut(key(tree(0), 0)).completion_unseen = true;
        let order = app.sidebar_order();
        let worktrees = app.sidebar_worktrees(&order, 0);
        assert_eq!(
            worktrees,
            (0..12).rev().map(tree).collect::<Vec<_>>(),
            "newest made first"
        );
        let listed = app.sidebar_row_worktrees(&worktrees, false, "", &ctx);
        assert_eq!(
            listed.listed,
            (3..12).rev().chain([0]).map(tree).collect::<Vec<_>>(),
            "nine, then the busy one in its place"
        );
        assert_eq!(listed.more, 2);
        assert_eq!(more_link_label(1, "worktree"), "Show 1 more worktree…");
        crate::theme::apply_theme(&ctx, "dark");
        assert_walk_matches_drawing(&mut app, &ctx, "a project past its ten work trees");

        // The open checkout is listed too.
        app.select_session_in_workspace(tree(1), 0);
        let listed = app.sidebar_row_worktrees(&worktrees, false, "", &ctx);
        assert!(listed.listed.contains(&tree(1)));
        assert_eq!((listed.listed.len(), listed.more), (10, 2));
        // Search lists them all, as does a folded project (each then shows if it holds the
        // open chat).
        assert_eq!(
            app.sidebar_row_worktrees(&worktrees, false, "x", &ctx)
                .listed
                .len(),
            12
        );
        assert_eq!(
            app.sidebar_row_worktrees(&worktrees, true, "", &ctx).more,
            0
        );
    }

    #[test]
    fn projects_work_trees_and_chats_sort_and_hold_their_order_under_the_pointer() {
        use crate::settings::SidebarSort;
        let mut app = app();
        let tops = |app: &OxiApp| app.sidebar_projects();
        assert_eq!(tops(&app), [0, 1, 2], "undated: the order they were added");
        app.conv.workspaces[0].added_at = Some(300);
        app.conv.workspaces[2].added_at = Some(200);
        assert_eq!(tops(&app), [0, 2, 1], "newest made first, undated last");
        app.conv.settings.sidebar_sort = SidebarSort::LastActivity;
        let ago = |secs| std::time::SystemTime::now() - std::time::Duration::from_secs(secs);
        app.conv.workspaces[0].sessions[0].modified = ago(50);
        app.conv.workspaces[2].sessions[0].modified = ago(100);
        assert_eq!(
            tops(&app),
            [1, 0, 2],
            "B's unseen reply counts as now; then the newest chat"
        );
        app.conv.settings.pinned_projects = vec!["/tmp/oxi-step-c".into()];
        assert_eq!(tops(&app), [2, 1, 0], "pinned first, whatever the sort");
        app.conv.settings.pinned_projects.clear();

        // `/a`'s chats: A1 (changed 50s ago), A2 (20s ago), last week's.
        let chats = |app: &OxiApp| -> Vec<usize> {
            app.sidebar_session_order(0)
                .into_iter()
                .map(|(si, _)| si)
                .collect()
        };
        assert_eq!(chats(&app), [1, 0, 2]);
        // Two work trees of `/a`.
        for (n, age) in [(0, 30), (1, 40)] {
            app.conv.workspaces.push(worktree_of(
                &format!("/tmp/oxi-step-a-tree-{n}"),
                "/tmp/oxi-step-a",
                vec![chat("T", &format!("t{n}"), age)],
            ));
        }
        let trees = |app: &OxiApp| app.sidebar_worktrees(&app.sidebar_order(), 0);
        assert_eq!(trees(&app), [3, 4]);

        // Held while the pointer is over the sidebar; the sort catches up when it leaves.
        app.hold_sidebar_order(true);
        app.flow.sessions.clear();
        app.conv.workspaces[0].sessions[0].modified = ago(2);
        app.conv.workspaces[4].sessions[0].modified = ago(2);
        app.conv.workspaces[2].sessions[0].modified = ago(1);
        // A chat saved while held leads its list, though it is older.
        app.conv.workspaces[0]
            .sessions
            .push(chat("New", "a-new", 9000));
        assert_eq!(tops(&app), [1, 0, 2], "projects held");
        assert_eq!(chats(&app), [3, 1, 0, 2], "chats held, the new one first");
        assert_eq!(trees(&app), [3, 4], "work trees held");
        app.hold_sidebar_order(false);
        assert_eq!(tops(&app), [2, 0, 1], "C's chat is newest now, then A's");
        assert_eq!(chats(&app), [0, 1, 3, 2]);
        assert_eq!(trees(&app), [4, 3]);

        // Date created ignores later changes.
        app.conv.settings.sidebar_sort = SidebarSort::DateCreated;
        assert_eq!(chats(&app), [0, 1, 3, 2]);
        assert_eq!(
            trees(&app),
            [3, 4],
            "neither has a date: the order they were added"
        );
    }

    #[test]
    fn a_checkout_with_no_chats_to_list_is_one_stop() {
        let mut app = app();
        let ctx = egui::Context::default();
        // `/a`'s main checkout has only the blank chat every checkout opens with; its work
        // tree has one from today.
        app.conv.workspaces[0].sessions = vec![OxiApp::blank_session("New chat")];
        app.conv.workspaces[0].active = 0;
        app.conv.workspaces.push(worktree_of(
            "/tmp/oxi-step-a-tree",
            "/tmp/oxi-step-a",
            vec![chat("T1", "t1", 10)],
        ));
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
            key(0, 0),
            "the checkout opens at its last chat"
        );
        assert!(
            app.sidebar_stops(&ctx).contains(&chat_stop(0, 0)),
            "which shows under the row while it is open"
        );
        app.step_sidebar(&ctx, false);
        assert_eq!(app.active_session_key(), key(3, 0), "on to the work tree");
        app.step_sidebar(&ctx, true);
        assert_eq!(
            app.active_session_key(),
            key(0, 0),
            "and back into the checkout"
        );

        // A folded work tree row is a stop too, unless it holds the open chat.
        app.conv.workspaces[3].sidebar_folded = true;
        app.select_session_in_workspace(2, 0);
        assert!(app.sidebar_stops(&ctx).contains(&SidebarStop::Row(3)));
        crate::theme::apply_theme(&ctx, "dark");
        assert_walk_matches_drawing(&mut app, &ctx, "chatless checkout and work tree rows");
        app.conv.sidebar.search = "t1".into();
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
    fn show_more_unfolds_and_show_less_folds_a_project() {
        let mut app = app();
        app.conv.workspaces[2].sidebar_folded = true;
        app.select_session_in_workspace(2, 0);
        app.sidebar_show_more();
        assert!(!app.conv.workspaces[2].sidebar_folded, "it unfolds");
        app.sidebar_show_more();
        assert!(
            !app.conv.workspaces[2].sidebar_folded,
            "nothing more to show"
        );
        app.sidebar_show_less();
        assert!(app.conv.workspaces[2].sidebar_folded, "it folds");
        app.sidebar_show_less();
        assert!(
            app.conv.workspaces[2].sidebar_folded,
            "nothing less to show"
        );
    }

    #[test]
    fn show_more_and_less_go_through_a_work_tree_row() {
        let mut app = app();
        app.conv.workspaces.push(worktree_of(
            "/tmp/oxi-step-a-tree",
            "/tmp/oxi-step-a",
            vec![chat("T1", "t1", 10)],
        ));
        app.select_session_in_workspace(3, 0);
        app.sidebar_show_less();
        assert!(app.conv.workspaces[3].sidebar_folded, "the work tree folds");
        assert!(!app.conv.workspaces[0].sidebar_folded);
        app.sidebar_show_less();
        assert!(app.conv.workspaces[0].sidebar_folded, "then its project");
        app.sidebar_show_more();
        assert!(
            !app.conv.workspaces[0].sidebar_folded,
            "the project unfolds"
        );
        assert!(app.conv.workspaces[3].sidebar_folded);
        app.sidebar_show_more();
        assert!(!app.conv.workspaces[3].sidebar_folded, "then the work tree");

        // The main checkout beside it folds as its own row.
        app.select_session_in_workspace(0, 0);
        app.sidebar_show_less();
        assert!(
            app.conv.workspaces[0]
                .folded_groups
                .contains(&"checkout".to_owned())
        );
        app.sidebar_show_more();
        assert!(app.conv.workspaces[0].folded_groups.is_empty());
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
        let worker_chat = app.conv.workspaces[3].sessions[0].session_file.clone();
        app.push_demo_worker(
            key(2, 0),
            crate::delegation::Status {
                task: "w1".into(),
                state: crate::delegation::TaskState::Running,
                provider: "codex".into(),
                model: String::new(),
                title: "Worker".into(),
                chat: worker_chat,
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
