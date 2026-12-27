//! Terminal tabs: shells in the centre's tab strip, beside chats and files.
//!
//! The layout keeps each terminal tab and the directory its shell starts in. The shells
//! themselves are kept here, by worktree root and tab id: a switch of tab or worktree never stops
//! one, however many there are. A tab's shell starts the first time the tab shows, so a tab
//! restored after a restart gets a fresh shell in its saved directory. Closing the tab kills its
//! shell. Restarting it starts a fresh one there, below the earlier output and a dim separator.
//!
//! Focus is tracked per terminal: each knows whether it held focus when it was last drawn.
//!
//! At quit each started shell's output is saved to its tab's scrollback file
//! ([`persist::scrollback_file`]). A restored tab shows it above a dim separator when its fresh
//! shell starts. Closing the tab deletes the file. The shell's title is kept in the tab too
//! (`layout.json`), and names it until its shell starts. A name the user gives the tab is kept
//! there as well, and goes before any title.
//!
//! An agent's terminal gets a tab too, which runs the agent's command and is never saved
//! ([`from_chat`]).
//!
//! ⌘T opens a terminal tab, and Ctrl+` goes to the last-used one and back ([`go_to`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, FontId, Ui};

use super::OxiApp;
use super::add_to_chat::{ChatContent, ChatText, add_to_chat_label};
use super::layout::persist;
use super::layout::{Command, TabId, TabKey};
use super::layouts::{Renaming, TabAt};
use super::sidebar::{RenameEdit, rename_field};
use super::tab_strip::StripTab;
use super::terminal_find::{TerminalFindState, take_find_key, take_step_key};
use crate::terminal::{TerminalSession, scrollback};
use crate::theme::*;
use crate::ui::find_bar::{FindBarState, take_escape};

mod from_chat;
mod go_to;

/// Number of recent output lines Add to Chat takes from a terminal without a selection.
const RECENT_OUTPUT_LINES: usize = 40;

/// Every terminal tab's shell, by worktree root and tab id.
#[derive(Default)]
pub(crate) struct TerminalTabs {
    shells: HashMap<TabAt, TabShell>,
    /// Agents' terminals that have no tab yet.
    waiting: Vec<from_chat::WaitingTerminal>,
    /// The terminal the user asked for, until it opens.
    wanted: Option<go_to::WantedTerminal>,
}

/// One terminal tab's shell, its focus and its search.
#[derive(Default)]
struct TabShell {
    /// `None` until the tab first shows.
    session: Option<TerminalSession>,
    /// Why the shell couldn't start or restart. It is not tried again until the user restarts it.
    error: Option<String>,
    /// Take keyboard focus when next drawn.
    focus_next_frame: bool,
    /// The frame it, or its find bar, last held keyboard focus in.
    focused_in: Option<u64>,
    /// The tab's own search. It stays as it is while other tabs show.
    find: TerminalFindState,
    /// The user has looked at it: it was in front of a shown group.
    looked_at: bool,
    /// What to type into the shell once it is ready.
    typed: Option<from_chat::TypedCommand>,
}

impl TerminalTabs {
    fn get(&self, root: &Path, tab: TabId) -> Option<&TabShell> {
        self.shells.get(&(root.to_path_buf(), tab))
    }

    /// The tab's shell, once it has started.
    pub(super) fn session(&self, root: &Path, tab: TabId) -> Option<&TerminalSession> {
        self.get(root, tab)?.session.as_ref()
    }

    /// Whether the tab's shell has been started, or couldn't be.
    pub(super) fn tried_to_start(&self, root: &Path, tab: TabId) -> bool {
        self.get(root, tab)
            .is_some_and(|shell| shell.session.is_some() || shell.error.is_some())
    }

    fn entry(&mut self, root: &Path, tab: TabId) -> &mut TabShell {
        self.shells.entry((root.to_path_buf(), tab)).or_default()
    }

    /// Whether the tab's shell runs a program. On Windows and in an SSH worktree a program can't be
    /// told from the shell at its prompt, so a live shell counts as busy there.
    pub(crate) fn busy(&self, root: &Path, tab: TabId) -> bool {
        self.session(root, tab)
            .is_some_and(TerminalSession::has_foreground_job)
    }

    /// Whether the tab shows the running dot ([`TerminalSession::shows_running`]).
    pub(super) fn shows_running(&self, root: &Path, tab: TabId) -> bool {
        self.session(root, tab)
            .is_some_and(TerminalSession::shows_running)
    }

    /// The tabs whose shell or command has ended and that the user hasn't looked at.
    fn ended_unseen(&self) -> Vec<TabAt> {
        let ended = |shell: &TabShell| {
            let session = shell.session.as_ref();
            !shell.looked_at && session.is_some_and(TerminalSession::has_ended)
        };
        let shells = self.shells.iter();
        shells
            .filter(|(_, shell)| ended(shell))
            .map(|(at, _)| at.clone())
            .collect()
    }

    /// Worktree `root`'s terminal tabs whose shell runs a program ([`Self::busy`]).
    pub(crate) fn busy_tabs(&self, root: &Path) -> Vec<TabId> {
        self.shells
            .keys()
            .filter(|(r, tab)| r == root && self.busy(root, *tab))
            .map(|(_, tab)| *tab)
            .collect()
    }

    /// Kills the tab's shell: dropping the session closes its pty.
    pub(crate) fn kill(&mut self, root: &Path, tab: TabId) {
        self.shells.remove(&(root.to_path_buf(), tab));
    }

    /// Saves each started shell's output, the newest 512 KB of it, to its tab's scrollback file
    /// under `data_dir`. A tab whose shell hasn't started keeps the file it has, and one that
    /// `comes_back` refuses gets none.
    fn save_scrollback(&self, data_dir: &Path, comes_back: impl Fn(&Path, TabId) -> bool) {
        for ((root, tab), shell) in &self.shells {
            let Some(session) = &shell.session else {
                continue;
            };
            if !comes_back(root, *tab) {
                continue;
            }
            let file = persist::scrollback_file(data_dir, root, *tab);
            let bytes = session.capture_scrollback();
            let saved = if bytes.is_empty() {
                remove_scrollback(&file)
            } else {
                crate::fsutil::write_atomic_private(&file, &bytes)
            };
            if let Err(e) = saved {
                log::warn!("Could not save a terminal's scrollback: {e}");
            }
        }
    }

    /// Each started shell's title, where something names it ([`TerminalSession::known_title`]).
    fn titles(&self) -> Vec<(PathBuf, TabId, String)> {
        self.shells
            .iter()
            .filter_map(|((root, tab), shell)| {
                let title = shell.session.as_ref()?.known_title()?;
                Some((root.clone(), *tab, title))
            })
            .collect()
    }

    /// Kills the shells of worktrees that were removed.
    pub(crate) fn retain_roots(&mut self, roots: &[PathBuf]) {
        self.shells.retain(|(root, _), _| roots.contains(root));
    }

    #[cfg(test)]
    pub(crate) fn insert_for_test(&mut self, root: &Path, tab: TabId, session: TerminalSession) {
        self.entry(root, tab).session = Some(session);
    }

    #[cfg(test)]
    pub(crate) fn session_mut(&mut self, root: &Path, tab: TabId) -> Option<&mut TerminalSession> {
        self.entry(root, tab).session.as_mut()
    }
}

impl OxiApp {
    /// Brings terminal tab `tab` of the active worktree to the front, its shell taking focus.
    pub(crate) fn show_terminal_tab(&mut self, tab: TabId) {
        self.apply_layout(self.conv.active_workspace, Command::Focus(tab));
        self.focus_active_view_next_frame();
    }

    /// The terminal tab in front of the active worktree: its focused group's active tab.
    pub(crate) fn terminal_tab_in_front(&self) -> Option<TabId> {
        let root = self.layout_root(self.conv.active_workspace);
        if !self.layouts.is_loaded(&root) {
            return None;
        }
        let layout = self.layouts.store.layout(&root)?;
        let tab = layout.active_tab()?;
        (layout.tab(tab)?.key() == &TabKey::Terminal).then_some(tab)
    }

    /// Where the shell of terminal tab `tab` of workspace `wi` starts: the tab's directory, or
    /// the worktree root when it has none or it is gone.
    pub(crate) fn terminal_tab_cwd(&self, wi: usize, tab: TabId) -> PathBuf {
        let root = self.layout_root(wi);
        self.layouts
            .store
            .layout(&root)
            .and_then(|layout| layout.tab(tab)?.cwd().map(PathBuf::from))
            .filter(|cwd| crate::remote::is_remote(&cwd.to_string_lossy()) || cwd.is_dir())
            .unwrap_or(root)
    }

    /// Starts the shell of terminal tab `tab` of workspace `wi` in the tab's directory, in a
    /// terminal of `(rows, cols)`, unless it has one already (or couldn't start one). A restored
    /// tab's saved scrollback shows first, at the width it is drawn at.
    pub(crate) fn start_terminal_tab_shell(
        &mut self,
        ctx: &egui::Context,
        wi: usize,
        tab: TabId,
        (rows, cols): (u16, u16),
    ) {
        let root = self.layout_root(wi);
        if self.terminal_tabs.tried_to_start(&root, tab) {
            return;
        }
        let saved = persist::scrollback_file(&crate::app_dirs::data_dir(), &root, tab);
        let earlier = std::fs::read(saved)
            .map(|saved| scrollback::restored(&saved))
            .unwrap_or_default();
        self.spawn_terminal_tab_shell(ctx, wi, tab, (rows, cols), &earlier);
    }

    /// Gives terminal tab `tab` of workspace `wi` a new shell in the tab's directory, with
    /// `earlier` output above it. The shell it had is hung up, or stays if none can be started.
    fn spawn_terminal_tab_shell(
        &mut self,
        ctx: &egui::Context,
        wi: usize,
        tab: TabId,
        (rows, cols): (u16, u16),
        earlier: &[u8],
    ) {
        let cwd = self.terminal_tab_cwd(wi, tab);
        let cwd = cwd.to_string_lossy();
        // On Windows, the shell chosen in Settings by now.
        let windows_terminal = self.conv.settings.windows_terminal;
        let started = TerminalSession::spawn(ctx, &cwd, rows, cols, windows_terminal, earlier);
        let shell = self.terminal_tabs.entry(&self.layout_root(wi), tab);
        match started {
            Ok(session) => {
                shell.session = Some(session);
                shell.error = None;
                shell.find.invalidate_cache();
            }
            Err(e) => shell.error = Some(e),
        }
    }

    /// Restart Shell in terminal tab `tab` of workspace `wi`: asks first when a program runs in it,
    /// as closing the tab does.
    pub(super) fn request_terminal_restart(&mut self, ctx: &egui::Context, wi: usize, tab: TabId) {
        if self.terminal_tabs.busy(&self.layout_root(wi), tab) {
            self.request_confirm(super::state::ConfirmAction::RestartTerminal { wi, tab });
        } else {
            self.restart_terminal_tab(ctx, wi, tab);
        }
    }

    /// Starts a fresh shell in terminal tab `tab` of workspace `wi`, below what the tab shows.
    /// Its place, pin and name are the layout's, so they stay.
    pub(super) fn restart_terminal_tab(&mut self, ctx: &egui::Context, wi: usize, tab: TabId) {
        if wi >= self.conv.workspaces.len() {
            return;
        }
        let root = self.layout_root(wi);
        if let Some(session) = self.terminal_tabs.session(&root, tab) {
            let size = session.size();
            let earlier = scrollback::restarted(&session.capture_for_restart());
            self.spawn_terminal_tab_shell(ctx, wi, tab, size, &earlier);
        } else {
            // It couldn't start. Drawing the tab tries again, at the tab's size.
            self.terminal_tabs.entry(&root, tab).error = None;
        }
        if wi == self.conv.active_workspace && self.terminal_tab_in_front() == Some(tab) {
            self.focus_active_view_next_frame();
        }
    }

    /// At quit: saves each terminal tab's output for the next launch. An agent's terminal doesn't
    /// come back then.
    pub(crate) fn save_terminal_scrollback(&self) {
        self.terminal_tabs
            .save_scrollback(&crate::app_dirs::data_dir(), |root, tab| {
                !self.is_agents_terminal(root, tab)
            });
    }

    /// At quit: keeps each started shell's title in its tab, so the tab is named the same after
    /// a restart until its shell starts again. A tab whose shell hasn't started keeps the title
    /// it has.
    pub(crate) fn save_terminal_titles(&mut self) {
        for (root, tab, title) in self.terminal_tabs.titles() {
            if self.layouts.store.set_terminal_title(&root, tab, title) {
                self.layouts.changed();
            }
        }
    }

    /// Deletes the saved scrollback of terminal tab `tab` of workspace `wi`, which closed.
    pub(crate) fn delete_terminal_scrollback(&self, wi: usize, tab: TabId) {
        let file =
            persist::scrollback_file(&crate::app_dirs::data_dir(), &self.layout_root(wi), tab);
        if let Err(e) = remove_scrollback(&file) {
            log::warn!("Could not delete a terminal's scrollback: {e}");
        }
    }

    /// Whether terminal tab `tab` of workspace `wi` has a live shell.
    #[cfg(test)]
    pub(crate) fn terminal_tab_running(&self, wi: usize, tab: TabId) -> bool {
        self.terminal_tabs
            .session(&self.layout_root(wi), tab)
            .is_some_and(|session| !session.has_ended())
    }

    /// The text terminal tab `tab` of workspace `wi` shows, scrollback included, blank lines
    /// around it trimmed. `None` before its shell starts.
    #[cfg(test)]
    pub(crate) fn terminal_tab_text(&self, wi: usize, tab: TabId) -> Option<String> {
        let session = self.terminal_tabs.session(&self.layout_root(wi), tab)?;
        session.recent_output_snippet(usize::MAX)
    }

    /// What terminal tab `tab` of workspace `wi` is called in the strip: its name
    /// ([`Self::terminal_tab_name`]), and whether its shell has exited.
    pub(crate) fn terminal_tab_title(&self, wi: usize, tab: TabId, n: usize) -> String {
        let name = self.terminal_tab_name(wi, tab, n);
        match self.terminal_tabs.session(&self.layout_root(wi), tab) {
            Some(session) if session.has_ended() => format!("{name} (exited)"),
            _ => name,
        }
    }

    /// Terminal tab `tab` of workspace `wi`'s name: the one the user gave it; else what runs in
    /// it; before its shell starts, its title from before a restart; else "Shell n" (`n` counting
    /// from 0 among the strip's terminals).
    fn terminal_tab_name(&self, wi: usize, tab: TabId, n: usize) -> String {
        let root = self.layout_root(wi);
        let layout = self.layouts.store.layout(&root);
        let saved = layout.and_then(|layout| layout.tab(tab));
        if let Some(name) = saved.and_then(|tab| tab.name()) {
            return name.to_owned();
        }
        match self.terminal_tabs.session(&root, tab) {
            Some(session) => session.display_title(n),
            None => saved
                .and_then(|tab| tab.title())
                .map_or_else(|| format!("Shell {}", n + 1), str::to_owned),
        }
    }

    /// Terminal tab `tab`'s place among the strip's terminals of workspace `wi`, for "Shell n".
    fn terminal_tab_place(&self, wi: usize, tab: TabId) -> usize {
        let tabs = self.strip_tabs(wi).unwrap_or_default();
        let place = tabs.iter().find_map(|t| match t {
            StripTab::Terminal(id, n) if *id == tab => Some(*n),
            _ => None,
        });
        place.unwrap_or_default()
    }

    /// Whether terminal tab `tab` of workspace `wi` is being renamed in the strip.
    pub(super) fn renaming_terminal(&self, wi: usize, tab: TabId) -> bool {
        matches!(
            &self.layouts.renaming,
            Some((Renaming::Terminal((root, renaming)), _))
                if *renaming == tab && *root == self.layout_root(wi)
        )
    }

    /// Rename… in terminal tab `tab`'s menu, or a double click on it, in the active worktree: its
    /// name is edited in place.
    pub(super) fn start_terminal_rename(&mut self, tab: TabId) {
        let wi = self.conv.active_workspace;
        let name = self.terminal_tab_name(wi, tab, self.terminal_tab_place(wi, tab));
        self.layouts.renaming = Some((Renaming::Terminal((self.layout_root(wi), tab)), name));
    }

    /// Draws the rename field of terminal tab `tab` of the active worktree at `rect`. Enter names
    /// the tab, or with nothing in the field gives it back its title; Esc, or focus moving
    /// elsewhere, changes nothing.
    pub(super) fn terminal_rename_field(&mut self, ui: &mut Ui, rect: egui::Rect, tab: TabId) {
        let Some((_, draft)) = &mut self.layouts.renaming else {
            return;
        };
        let edit = rename_field(ui, rect, draft);
        if edit == RenameEdit::Editing {
            return;
        }
        let name = std::mem::take(draft);
        self.layouts.renaming = None;
        let root = self.layout_root(self.conv.active_workspace);
        if edit == RenameEdit::Confirmed && self.layouts.store.set_terminal_name(&root, tab, &name)
        {
            self.layouts.changed();
        }
        // Back to the shell, unless a click already put the focus elsewhere.
        if edit != RenameEdit::Left {
            self.focus_active_view_next_frame();
        }
    }

    /// Adds the selection of terminal tab `tab` of the active worktree, or its recent output, to
    /// a chat.
    pub(super) fn add_terminal_tab_to_chat(&mut self, ctx: &egui::Context, tab: TabId) {
        let wi = self.conv.active_workspace;
        let name = self.terminal_tab_name(wi, tab, self.terminal_tab_place(wi, tab));
        let session = self.terminal_tabs.session(&self.layout_root(wi), tab);
        self.add_to_chat(ctx, terminal_content(session, &name));
    }

    /// Asks the terminal tab in front to take keyboard focus when next drawn. `false` when no
    /// terminal tab is in front.
    pub(crate) fn focus_terminal_tab_in_front(&mut self) -> bool {
        let Some(tab) = self.terminal_tab_in_front() else {
            return false;
        };
        let root = self.layout_root(self.conv.active_workspace);
        self.terminal_tabs.entry(&root, tab).focus_next_frame = true;
        true
    }

    /// Whether the terminal tab in front held keyboard focus when it was last drawn, in the
    /// previous frame.
    pub(crate) fn terminal_tab_focused(&self, ctx: &egui::Context) -> bool {
        let Some(tab) = self.terminal_tab_in_front() else {
            return false;
        };
        let frame = ctx.cumulative_frame_nr();
        self.terminal_tabs
            .get(&self.layout_root(self.conv.active_workspace), tab)
            .and_then(|shell| shell.focused_in)
            .is_some_and(|focused| focused + 1 >= frame)
    }

    /// Where keyboard focus is, for the tab keys.
    pub(crate) fn key_focus(&self, ctx: &egui::Context) -> KeyFocus {
        if self.conv.settings_page.open {
            // Settings covers the terminals; their focus flags are stale.
            return KeyFocus::Other;
        }
        if self.terminal_tab_focused(ctx) {
            return KeyFocus::TerminalTab;
        }
        let editor = self
            .conv
            .editor
            .active_document()
            .and_then(|document| document.tab.text_edit);
        if editor.is_some_and(|id| ctx.memory(|memory| memory.has_focus(id))) {
            return KeyFocus::Editor;
        }
        KeyFocus::Other
    }

    /// Draws terminal tab `tab` of the active worktree into the rest of `ui`, starting its
    /// shell the first time. Once the shell has exited, or if it couldn't start, a button
    /// restarts it.
    pub(crate) fn render_terminal_tab(&mut self, ui: &mut Ui, tab: TabId) {
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        let rect = ui.available_rect_before_wrap();
        let size = crate::terminal::grid_size(ui, rect.size());
        self.start_terminal_tab_shell(ui.ctx(), wi, tab, size);
        let frame = ui.ctx().cumulative_frame_nr();
        let in_front = self.terminal_tab_in_front() == Some(tab);
        // An agent owns its terminal's command.
        let can_restart = !self.is_agents_terminal(&root, tab);
        let shell = self.terminal_tabs.entry(&root, tab);
        shell.looked_at = true;
        if !in_front {
            // Asked for before another tab came to the front.
            shell.focus_next_frame = false;
        }
        let failed = shell.error.as_ref();
        let failed = failed.map(|error| format!("Failed to start terminal: {error}"));
        let Some(session) = shell.session.as_mut() else {
            if failed.is_some_and(|failed| failed_to_start(ui, rect, &failed)) {
                self.request_terminal_restart(ui.ctx(), wi, tab);
            }
            return;
        };
        let mut focus = shell.focus_next_frame;
        // Each terminal and its find bar have their own ids, so egui keeps focus per terminal.
        let (drawn, bar) = ui
            .push_id(("terminal_tab", &root, tab), |ui| {
                shell.find.refresh(ui.ctx(), session);
                let (_, rect) = ui.allocate_space(ui.available_size());
                let drawn = session.ui_with_find(ui, rect, &mut focus, shell.find.overlay());
                let (id, pane) = (ui.id().with("find"), drawn.response.rect);
                let bar = shell.find.show_bar(ui.ctx(), id, pane, session);
                (drawn, bar)
            })
            .inner;
        shell.focus_next_frame = focus || bar.closed;
        if drawn.focused || shell.find.has_focus() {
            shell.focused_in = Some(frame);
        }
        let mut add_to_chat = false;
        if !session.mouse_reporting_active() {
            crate::ui::chrome::context_menu(&drawn.response, |ui| {
                let selection = session.selected_text();
                let add = add_to_chat_label(selection.is_some());
                let copy = ui.add_enabled(selection.is_some(), egui::Button::new("Copy"));
                if copy.clicked()
                    && let Some(text) = selection
                {
                    ui.ctx().copy_text(text);
                    ui.close();
                }
                if ui.button(add).clicked() {
                    add_to_chat = true;
                    ui.close();
                }
                ui.separator();
                if ui.button("Find in Terminal").clicked() {
                    shell.find.open(ui.ctx(), session);
                    ui.close();
                }
            });
        }
        let exited = can_restart && session.has_ended();
        let restart = match failed {
            Some(failed) => restart_note(ui, bar.below, &failed, c_danger()),
            None => exited && restart_note(ui, bar.below, "Shell exited", c_text_muted()),
        };
        if add_to_chat {
            self.add_terminal_tab_to_chat(ui.ctx(), tab);
        }
        if restart {
            self.request_terminal_restart(ui.ctx(), wi, tab);
        }
    }

    /// The find bar of terminal tab `tab` of the active worktree.
    pub(super) fn terminal_find_bar(&self, tab: TabId) -> Option<&FindBarState> {
        let root = self.layout_root(self.conv.active_workspace);
        Some(&self.terminal_tabs.get(&root, tab)?.find.bar)
    }

    /// Closes the find bar of terminal tab `tab` of the active worktree, which gets the keys.
    pub(super) fn close_terminal_find(&mut self, tab: TabId) {
        let root = self.layout_root(self.conv.active_workspace);
        let shell = self.terminal_tabs.entry(&root, tab);
        shell.find.bar.close();
        shell.focus_next_frame = true;
    }

    /// Carries out ⌘F / Ctrl+F for the terminal tab in front, and while its find bar is open
    /// ⌘G / Ctrl+G and F3, with Shift too, and the bar's Escape. Takes the key out of the input so
    /// the shell never sees it.
    pub(crate) fn handle_terminal_tab_find_keys(&mut self, ctx: &egui::Context) {
        // Settings has a find of its own.
        if self.conv.settings_page.open || self.conv.editor.file_picker_open {
            return;
        }
        let Some(tab) = self.terminal_tab_in_front() else {
            return;
        };
        let has_keys = self.terminal_tab_focused(ctx);
        let root = self.layout_root(self.conv.active_workspace);
        let shell = self.terminal_tabs.entry(&root, tab);
        let Some(session) = shell.session.as_mut() else {
            return;
        };
        if ctx.input_mut(take_find_key) {
            shell.find.open(ctx, session);
            return;
        }
        if !shell.find.is_open() {
            return;
        }
        if let Some(forward) = ctx.input_mut(take_step_key) {
            shell.find.step(ctx, session, forward);
            return;
        }
        // A bar without room for it can't have the keys. The terminal has them then, and nothing
        // else would close the search.
        let without_room = has_keys && !shell.find.bar.has_room() && !egui::Popup::is_any_open(ctx);
        if (shell.find.has_focus() || without_room) && ctx.input_mut(take_escape) {
            // Here rather than in the bar: an approval drawn before it would be denied.
            shell.focus_next_frame |= shell.find.escape(ctx);
        }
    }

    /// Carries out ⌘T / Ctrl+T, Ctrl+`, ⌘W / Ctrl+W, Ctrl+Shift+W and ⌥⌘N, taking the key out of
    /// the input so the shell or the editor never sees it too.
    pub(crate) fn handle_tab_command_keys(&mut self, ctx: &egui::Context) {
        let focus = self.key_focus(ctx);
        let mac = cfg!(target_os = "macos");
        let picker = self.conv.editor.file_picker_open;
        // Settings has no tabs to close; ⌘T and Ctrl+` leave it, like ⌘N.
        let can_close = !picker && !self.conv.settings_page.open;
        let pressed = |event: &egui::Event| match event {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => tab_command_key(*modifiers, *key, mac, focus).filter(|command| match command {
                TabCommandKey::NewTerminal
                | TabCommandKey::GoToTerminal
                | TabCommandKey::NewFile => !picker,
                TabCommandKey::Close | TabCommandKey::CloseTerminal => can_close,
            }),
            _ => None,
        };
        let Some(command) = ctx.input_mut(|input| {
            let position = input.events.iter().position(|e| pressed(e).is_some())?;
            pressed(&input.events.remove(position))
        }) else {
            return;
        };
        match command {
            TabCommandKey::NewTerminal => {
                self.request_settings_exit(super::state::SettingsExitAction::NewTerminal)
            }
            TabCommandKey::GoToTerminal => {
                let back = focus == KeyFocus::TerminalTab;
                self.request_settings_exit(super::state::SettingsExitAction::GoToTerminal { back })
            }
            TabCommandKey::NewFile => {
                self.request_settings_exit(super::state::SettingsExitAction::NewFile)
            }
            TabCommandKey::Close if self.editor_in_front() => {
                if self.conv.editor.prompt.is_none() {
                    self.close_active_editor_tab();
                }
            }
            TabCommandKey::Close | TabCommandKey::CloseTerminal => {
                if let Some(tab) = self.terminal_tab_in_front() {
                    self.request_close_tab(tab);
                } else if command == TabCommandKey::Close
                    && let Some((tab, TabKey::Browser)) = self.front_tab()
                {
                    // Not the chat behind the page.
                    self.request_close_tab(tab);
                } else if command == TabCommandKey::Close {
                    // Else the chat in front.
                    self.close_current_chat_tab();
                }
            }
        }
    }
}

/// What Add to Chat takes from a terminal: the selected text, else its last lines, as an
/// attachment named after its `title`. `None` is a terminal that hasn't started.
fn terminal_content(term: Option<&TerminalSession>, title: &str) -> Result<ChatContent, String> {
    let text = term.and_then(|term| {
        term.selected_text()
            .or_else(|| term.recent_output_snippet(RECENT_OUTPUT_LINES))
    });
    let Some(text) = text else {
        return Err("The terminal has no output to add.".to_owned());
    };
    ChatText::fenced(format!("terminal: {title}"), "", &text).map(ChatContent::Text)
}

/// Says at `rect`, where a terminal would be, that it `failed` to start, above a "Restart"
/// button. Returns whether that was pressed.
fn failed_to_start(ui: &mut Ui, rect: egui::Rect, failed: &str) -> bool {
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(2.0)));
    let failed = egui::RichText::new(failed).font(FontId::monospace(FS_TINY));
    ui.label(failed.color(c_danger()));
    ui.add_space(SPACE_XS);
    crate::ui::chrome::mini_button_accent(&mut ui, "Restart").clicked()
}

/// Shows `note` and a "Restart" button at the top right of `rect`, in the terminal. Returns
/// whether the button was pressed. They lie over the terminal, so its lines stay where they are.
fn restart_note(ui: &mut Ui, rect: egui::Rect, note: &str, color: egui::Color32) -> bool {
    let mut row = rect.shrink(SPACE_XS);
    row.set_height(COMPACT_HEIGHT + 2.0 * SPACE_XS);
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("terminal_restart_note")
            .max_rect(row)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    crate::ui::chrome::popup_frame()
        .inner_margin(egui::Margin::symmetric(SPACE_SM as i8, SPACE_XS as i8))
        .show(&mut ui, |ui| {
            let restart = crate::ui::chrome::mini_button_accent(ui, "Restart").clicked();
            let note = egui::RichText::new(note).size(FS_TINY).color(color);
            ui.add(egui::Label::new(note).truncate());
            restart
        })
        .inner
}

/// Deletes a scrollback file. One that isn't there is already deleted.
fn remove_scrollback(file: &Path) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {e}", file.display()))
        }
        _ => Ok(()),
    }
}

/// Where keyboard focus was, for the keys whose meaning depends on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyFocus {
    TerminalTab,
    /// The text editor.
    Editor,
    Other,
}

/// A tab key: ⌘T / Ctrl+T, Ctrl+`, ⌘W / Ctrl+W, off macOS Ctrl+Shift+W, and on macOS ⌥⌘N.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabCommandKey {
    NewTerminal,
    /// The last-used terminal tab, or back from it.
    GoToTerminal,
    /// An untitled buffer (New File).
    NewFile,
    /// Closes what shows: the editor's tab, or the terminal, page or chat in front.
    Close,
    /// Closes the focused terminal tab.
    CloseTerminal,
}

/// What a key press does to the tabs, given where focus is.
/// Off macOS, Ctrl+T and Ctrl+W go to a focused shell, Ctrl+T is Transpose in the editor, and
/// Ctrl+Shift+W closes a focused terminal tab. On macOS ⌘ never reaches a shell. New File is
/// ⌥⌘N on macOS and has no keys elsewhere (Ctrl+Alt+N is AltGr+N on some layouts).
/// Ctrl+` is never the shell's: it is the way out of one, too. So is ⌘`, when macOS passes it on
/// instead of cycling windows.
pub(crate) fn tab_command_key(
    modifiers: egui::Modifiers,
    key: egui::Key,
    mac: bool,
    focus: KeyFocus,
) -> Option<TabCommandKey> {
    use egui::Key;
    let in_shell = focus == KeyFocus::TerminalTab;
    if mac {
        if key == Key::Backtick {
            let ctrl_or_cmd = modifiers.ctrl != modifiers.mac_cmd;
            return (ctrl_or_cmd && !modifiers.alt && !modifiers.shift)
                .then_some(TabCommandKey::GoToTerminal);
        }
        if modifiers.mac_cmd && modifiers.alt && !modifiers.ctrl && !modifiers.shift {
            return (key == Key::N).then_some(TabCommandKey::NewFile);
        }
        if !(modifiers.mac_cmd && !modifiers.ctrl && !modifiers.alt && !modifiers.shift) {
            return None;
        }
        return match key {
            Key::T => Some(TabCommandKey::NewTerminal),
            Key::W if focus == KeyFocus::TerminalTab => Some(TabCommandKey::CloseTerminal),
            Key::W => Some(TabCommandKey::Close),
            _ => None,
        };
    }
    if !modifiers.ctrl || modifiers.alt || modifiers.mac_cmd {
        return None;
    }
    match (key, modifiers.shift) {
        (Key::Backtick, false) => Some(TabCommandKey::GoToTerminal),
        (Key::T, false) if !in_shell && focus != KeyFocus::Editor => {
            Some(TabCommandKey::NewTerminal)
        }
        (Key::W, false) if !in_shell => Some(TabCommandKey::Close),
        (Key::W, true) if focus == KeyFocus::TerminalTab => Some(TabCommandKey::CloseTerminal),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
