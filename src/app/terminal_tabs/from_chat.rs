//! Terminal tabs that open from a chat: "Open in terminal" on a command it shows, and the
//! terminals its agent starts.
//!
//! "Open in terminal" opens a terminal beside the chat with the command typed, not run. While
//! the worktree's tabs are loading, it waits for them.
//!
//! An agent's terminal gets a background tab at the end of its chat's group. The tab closes by
//! itself when the command ends, unless the user has looked at it. The agent has the command's
//! output and exit status from its own end ([`crate::terminal::TerminalProcess`]), with or
//! without a tab.
//!
//! Dropping the terminal would kill the command. So one that can't have a tab yet, because its
//! worktree's tabs haven't loaded or no folder is open, is kept until it can, until its command
//! ends, or until its workspace leaves oxi, which ends the command.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use super::super::OxiApp;
use super::super::layout::{Command, Effect, GroupId, Layout, Place, TabId};
use super::super::state::SessionKey;
use super::TerminalTabs;
use super::go_to::Wanted;
use crate::model::ChatId;
use crate::terminal::TerminalSession;

/// An agent's terminal that has no tab yet.
pub(super) struct WaitingTerminal {
    /// Its chat's worktree.
    root: PathBuf,
    chat: ChatId,
    session: TerminalSession,
}

/// A command to type at a new shell's prompt.
///
/// Typed before the prompt is there, it would show twice, and a long one would lose its end. No
/// shell says when it is ready. So the command waits until the shell has printed something and
/// then nothing for [`PROMPT_QUIET`], but no longer than [`PROMPT_LONGEST`].
pub(super) struct TypedCommand {
    command: String,
    /// `None` until the shell runs.
    seen: Option<SeenOutput>,
}

/// What a new shell has printed so far.
struct SeenOutput {
    /// When the shell was first seen running.
    started: Instant,
    /// The shell's output generation when it was last looked at.
    generation: u64,
    /// Since when that has been the same.
    quiet_since: Instant,
}

const PROMPT_QUIET: Duration = Duration::from_millis(150);
const PROMPT_LONGEST: Duration = Duration::from_secs(3);

impl TypedCommand {
    /// How long to wait before typing it into `session`.
    fn due_in(&mut self, session: &TerminalSession) -> Duration {
        let now = Instant::now();
        let generation = session.output_generation();
        let seen = self.seen.get_or_insert(SeenOutput {
            started: now,
            generation,
            quiet_since: now,
        });
        if seen.generation != generation {
            seen.generation = generation;
            seen.quiet_since = now;
        }
        let longest = PROMPT_LONGEST.saturating_sub(now - seen.started);
        match session.recent_output_snippet(1) {
            Some(_) => longest.min(PROMPT_QUIET.saturating_sub(now - seen.quiet_since)),
            None => longest,
        }
    }
}

impl TerminalTabs {
    /// Types each new terminal's command once its shell is ready.
    fn type_commands(&mut self, ctx: &egui::Context) {
        for shell in self.shells.values_mut() {
            let (Some(typed), Some(session)) = (&mut shell.typed, &mut shell.session) else {
                continue;
            };
            let due = typed.due_in(session);
            if due.is_zero() {
                session.type_text(&typed.command);
                shell.typed = None;
            } else {
                ctx.request_repaint_after(due);
            }
        }
    }
}

impl OxiApp {
    /// "Open in terminal" in the transcript of chat `key` of the active worktree, which was just
    /// drawn: the terminal opens in [`Self::sync_terminal_tabs`].
    pub(crate) fn take_terminal_command(&mut self, ctx: &egui::Context, key: SessionKey) {
        let Some(command) = crate::ui::messages::take_terminal_command(ctx) else {
            return;
        };
        self.want_terminal(Wanted::ForCommand {
            chat: self.session_by_key(key).chat_id,
            command: single_line_command(&command),
        });
        ctx.request_repaint();
    }

    /// The agent of chat `key` started `session`: it gets its tab in
    /// [`Self::sync_terminal_tabs`].
    pub(crate) fn agent_started_terminal(
        &mut self,
        ctx: &egui::Context,
        key: SessionKey,
        session: TerminalSession,
    ) {
        session.repaint_with(ctx);
        self.terminal_tabs.waiting.push(WaitingTerminal {
            root: self.layout_root(key.workspace_idx),
            chat: self.session_by_key(key).chat_id,
            session,
        });
    }

    /// Every frame, before anything is drawn: opens the terminals that were asked for, types their
    /// commands, and closes the tabs of agents' terminals that ended.
    pub(crate) fn sync_terminal_tabs(&mut self, ctx: &egui::Context) {
        self.place_agents_terminals();
        self.close_ended_agents_terminals();
        self.open_wanted_terminal();
        self.terminal_tabs.type_commands(ctx);
    }

    /// Opens a terminal with `command` typed for chat `chat` of the active worktree: while split
    /// in the group the chat isn't in, else in front.
    pub(super) fn open_terminal_for_command(&mut self, chat: ChatId, command: String) {
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        // Not `Place::Beside` while split: the click may have moved the focus off the chat.
        let chat_group = self.group_of_chat(wi, chat);
        let layout = self.layouts.store.layout(&root);
        let mut groups = layout.map(Layout::groups).unwrap_or_default().into_iter();
        let other = chat_group.and_then(|chat_group| groups.find(|group| *group != chat_group));
        self.new_terminal_tab(other.map_or(Place::Beside, Place::In));
        if let Some(tab) = self.terminal_tab_in_front() {
            self.terminal_tabs.entry(&root, tab).typed = Some(TypedCommand {
                command,
                seen: None,
            });
        }
    }

    fn place_agents_terminals(&mut self) {
        for waiting in std::mem::take(&mut self.terminal_tabs.waiting) {
            if waiting.session.has_ended() {
                continue;
            }
            let loaded = self.layouts.is_loaded(&waiting.root);
            let Some(wi) = self.workspace_at(&waiting.root).filter(|_| loaded) else {
                self.terminal_tabs.waiting.push(waiting);
                continue;
            };
            let chat_group = self.group_of_chat(wi, waiting.chat);
            let place = chat_group.map_or(Place::Active, Place::In);
            let effects = self.apply_layout(wi, Command::OpenAgentTerminal { place });
            match effects[..] {
                [Effect::AgentTerminalOpened(tab)] => {
                    self.terminal_tabs.entry(&waiting.root, tab).session = Some(waiting.session);
                }
                _ => self.terminal_tabs.waiting.push(waiting),
            }
        }
    }

    /// A workspace at `root` has left oxi: ends its agents' commands that have no tab, since nothing
    /// else could stop them. Another workspace can have the same root; its chats' commands go on.
    pub(crate) fn end_waiting_terminals(&mut self, root: &Path) {
        let workspaces = &self.conv.workspaces;
        let listed = |chat| {
            let mut sessions = workspaces.iter().flat_map(|w| &w.sessions);
            sessions.any(|session| session.chat_id == chat)
        };
        let waiting = &mut self.terminal_tabs.waiting;
        waiting.retain(|waiting| waiting.root != root || listed(waiting.chat));
    }

    /// The group that has the tab of chat `chat` of workspace `wi`.
    fn group_of_chat(&self, wi: usize, chat: ChatId) -> Option<GroupId> {
        let mut sessions = self.conv.workspaces[wi].sessions.iter();
        self.chat_group(wi, sessions.position(|session| session.chat_id == chat)?)
    }

    /// Closes the tabs of agents' terminals whose command has ended, except those the user looked
    /// at. A pinned one stays until it is unpinned.
    fn close_ended_agents_terminals(&mut self) {
        for (root, tab) in self.terminal_tabs.ended_unseen() {
            if self.is_agents_terminal(&root, tab)
                && let Some(wi) = self.workspace_at(&root)
                && !self.tab_pinned(wi, tab)
            {
                self.apply_layout(wi, Command::close(tab));
            }
        }
    }

    /// Whether an agent started the terminal of tab `tab` of worktree `root`.
    pub(in crate::app) fn is_agents_terminal(&self, root: &Path, tab: TabId) -> bool {
        let layout = self.layouts.store.layout(root);
        layout
            .and_then(|layout| layout.tab(tab))
            .is_some_and(|tab| tab.agents_terminal())
    }
}

/// A newline at the prompt would run the command, so a multi-line one becomes one editable line:
/// `\`-continued lines are joined, separate lines become `;`-separated commands.
pub(super) fn single_line_command(command: &str) -> String {
    let mut out = String::new();
    let mut continued = true;
    for line in command.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !out.is_empty() {
            out.push_str(if continued { " " } else { "; " });
        }
        match line.strip_suffix('\\') {
            Some(rest) => {
                out.push_str(rest.trim_end());
                continued = true;
            }
            None => {
                out.push_str(line);
                continued = false;
            }
        }
    }
    out
}
