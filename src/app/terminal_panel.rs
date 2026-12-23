//! Bottom terminal panel: a resizable, hideable frame hosting live PTY shells with smart tab
//! titles, inline rename, workspace LRU parking, find-in-terminal, Add to Chat, and side-by-side
//! split panes.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Key, Layout, Modifiers, Rect,
    RichText, Sense, Stroke,
};

use crate::settings::{TERMINAL_H_MAX, TERMINAL_H_MIN};
use crate::terminal::{TerminalFindMatch, TerminalFindOverlay, TerminalSession};
use crate::theme::*;
use crate::ui::chrome::InlineRenameOutcome;

use super::OxiApp;
use super::selection_to_chat::{ChatContent, ChatText};

/// Height of the panel header row (title + tabs + action buttons).
const HEADER_H: f32 = 32.0;
/// Height of the compact inline Find-in-terminal strip.
const FIND_BAR_H: f32 = 30.0;
/// Thickness of the draggable top edge.
const RESIZE_H: f32 = 6.0;
/// Width of the draggable vertical splitter between split terminal panes.
const SPLIT_SEP_W: f32 = 8.0;
/// Number of recent output lines Add to Chat takes from a terminal without a selection.
const RECENT_OUTPUT_LINES: usize = 40;
/// Minimum interval between output-triggered terminal find rescans while streaming.
const FIND_RESCAN_INTERVAL: Duration = Duration::from_millis(250);
/// Maximum number of inactive workspaces whose idle terminals are kept parked.
pub(crate) const MAX_PARKED_WORKSPACES: usize = 6;
const TERMINAL_FIND_FIELD_ID: &str = "terminal_find_input";

/// State for the inline Find-in-terminal bar.
#[derive(Default)]
pub(crate) struct TerminalFindState {
    pub(crate) open: bool,
    pub(crate) query: String,
    pub(crate) focus_next_frame: bool,
    pub(crate) select_all_next_frame: bool,
    pub(crate) current: usize,
    pub(crate) matches: Vec<TerminalFindMatch>,
    cached_query: String,
    cached_tab: Option<usize>,
    cached_generation: u64,
    cached_scrollback_len: usize,
    cached_rows: u16,
    last_scan_at: Option<Instant>,
    pending_scroll: bool,
}

impl TerminalFindState {
    fn invalidate_cache(&mut self) {
        self.cached_tab = None;
        self.cached_generation = 0;
        self.cached_scrollback_len = 0;
        self.cached_rows = 0;
        self.last_scan_at = None;
        self.cached_query.clear();
        self.matches.clear();
        self.current = 0;
    }

    /// Check whether an output-triggered rescan may run at `now`; returns the remaining throttle
    /// delay if another rescan happened too recently.
    fn should_rescan_output(&self, now: Instant) -> Result<(), Duration> {
        match self.last_scan_at {
            Some(last) => {
                let elapsed = now.saturating_duration_since(last);
                if elapsed >= FIND_RESCAN_INTERVAL {
                    Ok(())
                } else {
                    Err(FIND_RESCAN_INTERVAL.saturating_sub(elapsed))
                }
            }
            None => Ok(()),
        }
    }
}

/// Transient UI state for the bottom terminal panel (split panes, inline rename, find bar).
pub(crate) struct TerminalUiState {
    /// Index into `OxiApp::terminals` rendered in the right pane when split.
    pub(crate) secondary_terminal: Option<usize>,
    /// Left/right split proportion (`0.2..=0.8`), default `0.5`.
    pub(crate) split_ratio: f32,
    /// Focused pane: `0` = left (`active_terminal`), `1` = right (`secondary_terminal`).
    pub(crate) focused_pane: u8,
    /// Request focus on pane `0` or `1` on the next frame.
    pub(crate) focus_pane_next_frame: Option<u8>,
    /// Tab currently showing an inline rename text field.
    pub(crate) renaming_tab: Option<usize>,
    pub(crate) rename_draft: String,
    pub(crate) rename_focus_next_frame: bool,
    /// Inline find bar state.
    pub(crate) find: TerminalFindState,
    /// Whether any terminal pane or the terminal find field held focus at the end of the previous
    /// frame, used to intercept `Cmd/Ctrl+F` before chat/editor find takes over.
    pub(crate) had_focus_last_frame: bool,
    pub(crate) chat_find_was_open: bool,
    pub(crate) editor_find_was_open: bool,
}

impl Default for TerminalUiState {
    fn default() -> Self {
        Self {
            secondary_terminal: None,
            split_ratio: 0.5,
            focused_pane: 0,
            focus_pane_next_frame: None,
            renaming_tab: None,
            rename_draft: String::new(),
            rename_focus_next_frame: false,
            find: TerminalFindState::default(),
            had_focus_last_frame: false,
            chat_find_was_open: false,
            editor_find_was_open: false,
        }
    }
}

impl TerminalUiState {
    fn reset_for_workspace_switch(&mut self) {
        self.secondary_terminal = None;
        self.focused_pane = 0;
        self.focus_pane_next_frame = None;
        self.renaming_tab = None;
        self.rename_draft.clear();
        self.rename_focus_next_frame = false;
        self.find.invalidate_cache();
    }
}

/// Actions triggered by a tab's click, double-click, close button, or right-click context menu.
#[derive(Default)]
struct TabAction {
    select: Option<usize>,
    close: Option<usize>,
    start_rename: Option<usize>,
    reset_title: Option<usize>,
    add_to_chat: Option<usize>,
    restart: Option<usize>,
    open_in_split: Option<usize>,
    unsplit: bool,
}

impl OxiApp {
    /// Show or hide the terminal panel, persisting the choice.
    pub(crate) fn toggle_terminal(&mut self) {
        self.conv.terminal_panel.open = !self.conv.terminal_panel.open;
        self.conv.settings.terminal_open = self.conv.terminal_panel.open;
        if self.conv.terminal_panel.open {
            self.conv.composer.focus_next_frame = false;
            self.conv.editor.focus_editor_next_frame = false;
            self.conv.editor.focus_find_next_frame = false;
            self.conv.editor.find_focus_editor_pending = false;
            self.conv.terminal_panel.focus_next_frame = true;
        } else {
            self.conv.terminal_panel.focus_next_frame = false;
            self.terminal_ui.focus_pane_next_frame = None;
            self.terminal_ui.renaming_tab = None;
            self.terminal_ui.had_focus_last_frame = false;
            self.focus_active_view_next_frame();
        }
        self.save_settings_quietly();
    }

    /// Preserve all alive terminals (both busy and idle) across a workspace switch under an LRU
    /// cap (`MAX_PARKED_WORKSPACES`). When the cap is exceeded, evict the oldest parked workspace
    /// that has no running foreground jobs — never kill a workspace with an active foreground job.
    pub(crate) fn swap_workspace_terminal(&mut self, old_root: &str) {
        let new_root = self.active_workspace().root_path.clone();
        if old_root == new_root {
            return;
        }
        let previous = std::mem::take(&mut self.terminals);
        park_workspace_terminals(
            &mut self.parked_terminals,
            &mut self.parked_terminal_lru,
            old_root,
            previous,
            MAX_PARKED_WORKSPACES,
            TerminalSession::is_alive,
            TerminalSession::has_foreground_job,
        );
        self.terminals = restore_workspace_terminals(
            &mut self.parked_terminals,
            &mut self.parked_terminal_lru,
            &new_root,
            TerminalSession::is_alive,
        );
        self.active_terminal = 0;
        self.terminal_ui.reset_for_workspace_switch();
    }

    fn spawn_terminal(&mut self, ctx: &egui::Context) -> Result<usize, String> {
        let cwd = self.active_workspace().root_path.clone();
        let term = TerminalSession::spawn(ctx, &cwd, 24, 80, self.conv.settings.windows_terminal)?;
        self.terminals.push(term);
        let index = self.terminals.len() - 1;
        self.active_terminal = index;
        self.terminal_ui.focused_pane = 0;
        self.terminal_ui.focus_pane_next_frame = Some(0);
        Ok(index)
    }

    /// Spawn a new shell without disturbing `active_terminal` (used when splitting from a single tab).
    fn spawn_secondary_terminal(&mut self, ctx: &egui::Context) -> Result<usize, String> {
        let cwd = self.active_workspace().root_path.clone();
        let term = TerminalSession::spawn(ctx, &cwd, 24, 80, self.conv.settings.windows_terminal)?;
        self.terminals.push(term);
        Ok(self.terminals.len() - 1)
    }

    /// Open a new terminal tab in the workspace and type `command` at its prompt (not run).
    pub(crate) fn open_command_in_terminal(&mut self, ctx: &egui::Context, command: &str) {
        if !self.conv.terminal_panel.open {
            self.toggle_terminal();
        }
        match self.spawn_terminal(ctx) {
            Ok(idx) => {
                if let Some(term) = self.terminals.get_mut(idx) {
                    term.type_text(&single_line_command(command));
                }
                self.conv.terminal_panel.focus_next_frame = true;
            }
            Err(e) => self.notify_composer(format!("Could not open a terminal: {e}")),
        }
    }

    /// Index of the terminal tab belonging to the currently focused pane.
    pub(super) fn focused_terminal_index(&self) -> usize {
        if self.terminals.is_empty() {
            return 0;
        }
        if self.terminal_ui.focused_pane == 1
            && let Some(sec) = self.terminal_ui.secondary_terminal
            && sec < self.terminals.len()
        {
            return sec;
        }
        self.active_terminal.min(self.terminals.len() - 1)
    }

    /// Validate split indices against `self.terminals.len()`, keeping left and right distinct.
    fn sanitize_terminal_indices(&mut self) {
        if self.terminals.is_empty() {
            self.active_terminal = 0;
            self.terminal_ui.secondary_terminal = None;
            self.terminal_ui.focused_pane = 0;
            self.terminal_ui.renaming_tab = None;
            return;
        }
        self.active_terminal = self.active_terminal.min(self.terminals.len() - 1);
        if let Some(sec) = self.terminal_ui.secondary_terminal
            && (sec >= self.terminals.len() || sec == self.active_terminal)
        {
            self.terminal_ui.secondary_terminal = None;
            self.terminal_ui.focused_pane = 0;
        }
        if self.terminal_ui.secondary_terminal.is_none() {
            self.terminal_ui.focused_pane = 0;
        }
        if self
            .terminal_ui
            .renaming_tab
            .is_some_and(|idx| idx >= self.terminals.len())
        {
            self.terminal_ui.renaming_tab = None;
        }
    }

    /// Close one tab. The panel stays open; the body respawns a shell if it was the last one.
    fn close_terminal(&mut self, index: usize) {
        if index >= self.terminals.len() {
            return;
        }
        self.terminals.remove(index);
        let (active, secondary, focused) = adjust_indices_after_close(
            index,
            self.terminals.len(),
            self.active_terminal,
            self.terminal_ui.secondary_terminal,
            self.terminal_ui.focused_pane,
        );
        self.active_terminal = active;
        self.terminal_ui.secondary_terminal = secondary;
        self.terminal_ui.focused_pane = focused;
        self.terminal_ui.focus_pane_next_frame = Some(focused);
        if let Some(renaming) = self.terminal_ui.renaming_tab {
            if renaming == index {
                self.terminal_ui.renaming_tab = None;
            } else if renaming > index {
                self.terminal_ui.renaming_tab = Some(renaming - 1);
            }
        }
        self.terminal_ui.find.invalidate_cache();
        self.conv.terminal_panel.focus_next_frame = true;
    }

    /// Restart the terminal at `index` in-place while preserving its custom title.
    fn restart_terminal(&mut self, ctx: &egui::Context, index: usize) {
        if index >= self.terminals.len() {
            return;
        }
        let custom_title = self.terminals[index].custom_title.clone();
        let cwd = self.active_workspace().root_path.clone();
        match TerminalSession::spawn(ctx, &cwd, 24, 80, self.conv.settings.windows_terminal) {
            Ok(mut term) => {
                term.custom_title = custom_title;
                self.terminals[index] = term;
                self.terminal_ui.find.invalidate_cache();
            }
            Err(e) => {
                self.run_state_mut(self.active_session_key()).stream_error =
                    Some(format!("Failed to start terminal: {e}"));
            }
        }
        let pane = if self.terminal_ui.secondary_terminal == Some(index) {
            1
        } else {
            0
        };
        self.terminal_ui.focused_pane = pane;
        self.terminal_ui.focus_pane_next_frame = Some(pane);
    }

    /// Toggle side-by-side split view in the bottom terminal panel.
    fn toggle_split_terminal(&mut self, ctx: &egui::Context) {
        if self.terminal_ui.secondary_terminal.is_some() {
            self.terminal_ui.secondary_terminal = None;
            self.terminal_ui.focused_pane = 0;
            self.terminal_ui.focus_pane_next_frame = Some(0);
            return;
        }
        if self.terminals.is_empty()
            && let Err(e) = self.spawn_terminal(ctx)
        {
            self.run_state_mut(self.active_session_key()).stream_error =
                Some(format!("Failed to start terminal: {e}"));
            return;
        }
        self.active_terminal = self.active_terminal.min(self.terminals.len() - 1);
        let secondary = if self.terminals.len() >= 2 {
            (self.active_terminal + 1) % self.terminals.len()
        } else {
            match self.spawn_secondary_terminal(ctx) {
                Ok(idx) => idx,
                Err(e) => {
                    self.run_state_mut(self.active_session_key()).stream_error =
                        Some(format!("Failed to start terminal: {e}"));
                    return;
                }
            }
        };
        self.terminal_ui.secondary_terminal = Some(secondary);
        self.terminal_ui.focused_pane = 1;
        self.terminal_ui.focus_pane_next_frame = Some(1);
    }

    /// Start inline renaming for tab `index`.
    fn start_rename_tab(&mut self, index: usize) {
        let Some(term) = self.terminals.get(index) else {
            return;
        };
        let initial = term
            .custom_title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| term.display_title(index));
        self.terminal_ui.renaming_tab = Some(index);
        self.terminal_ui.rename_draft = initial;
        self.terminal_ui.rename_focus_next_frame = true;
    }

    /// Adds terminal `tab_index`'s selection, or its recent output, to a chat.
    pub(super) fn add_terminal_to_chat(&mut self, ctx: &egui::Context, tab_index: usize) {
        self.add_to_chat(
            ctx,
            terminal_content(self.terminals.get(tab_index), tab_index),
        );
        if let Some(adding) = &mut self.adding_to_chat {
            adding.from_terminal_panel = true;
        }
    }

    /// Open the inline Find-in-terminal bar and focus its query input.
    fn open_terminal_find(&mut self) {
        let target = self.focused_terminal_index();
        if let Some(term) = self.terminals.get(target)
            && let Some(sel) = term.selected_text()
            && !sel.contains('\n')
            && sel.chars().count() <= 120
        {
            self.terminal_ui.find.query = sel;
            self.terminal_ui.find.invalidate_cache();
            self.terminal_ui.find.pending_scroll = true;
        } else {
            // Opening Find should immediately catch up with any output produced while closed.
            self.terminal_ui.find.last_scan_at = None;
        }
        self.terminal_ui.find.open = true;
        self.terminal_ui.find.focus_next_frame = true;
        self.terminal_ui.find.select_all_next_frame = true;
    }

    /// Close the inline Find-in-terminal bar and return focus to the active terminal pane.
    fn close_terminal_find(&mut self) {
        self.terminal_ui.find.open = false;
        self.terminal_ui.find.focus_next_frame = false;
        self.terminal_ui.find.select_all_next_frame = false;
        let pane = self.terminal_ui.focused_pane;
        self.terminal_ui.focus_pane_next_frame = Some(pane);
    }

    /// Step to the next or previous match and scroll the focused terminal to it.
    fn step_terminal_find(&mut self, ctx: &egui::Context, forward: bool) {
        self.refresh_terminal_find_matches(ctx, false);
        let count = self.terminal_ui.find.matches.len();
        if count == 0 {
            return;
        }
        let current = self.terminal_ui.find.current.min(count - 1);
        self.terminal_ui.find.current = if forward {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        self.terminal_ui.find.pending_scroll = true;
    }

    /// Re-scan the focused terminal's scrollback + live grid when query, tab, or PTY output changes.
    /// Query edits and pane/tab switches rescan immediately; output-triggered rescans are throttled
    /// to at most once every [`FIND_RESCAN_INTERVAL`] (250ms) and keep the active match anchored.
    fn refresh_terminal_find_matches(&mut self, ctx: &egui::Context, reset_to_latest: bool) {
        if !self.terminal_ui.find.open {
            return;
        }
        let target = self.focused_terminal_index();
        let Some(term) = self.terminals.get(target) else {
            self.terminal_ui.find.matches.clear();
            self.terminal_ui.find.current = 0;
            return;
        };
        let generation = term.output_generation();
        let query_changed = self.terminal_ui.find.cached_query != self.terminal_ui.find.query;
        let tab_changed = self.terminal_ui.find.cached_tab != Some(target);
        let gen_changed = self.terminal_ui.find.cached_generation != generation;
        let immediate = query_changed || tab_changed || reset_to_latest;

        if immediate || gen_changed {
            let now = Instant::now();
            let allow_scan = if immediate {
                true
            } else {
                match self.terminal_ui.find.should_rescan_output(now) {
                    Ok(()) => true,
                    Err(remaining) => {
                        ctx.request_repaint_after(remaining);
                        false
                    }
                }
            };

            if allow_scan {
                let previous_active = (!immediate)
                    .then(|| {
                        self.terminal_ui
                            .find
                            .matches
                            .get(self.terminal_ui.find.current)
                            .copied()
                    })
                    .flatten();
                let prev_scrollback = self.terminal_ui.find.cached_scrollback_len;
                let prev_rows = self.terminal_ui.find.cached_rows;

                let (matches, scrollback_len, rows) = if self.terminal_ui.find.query.is_empty() {
                    (Vec::new(), 0, 0)
                } else {
                    term.find_matches_with_scrollback(&self.terminal_ui.find.query)
                };
                self.terminal_ui.find.cached_query = self.terminal_ui.find.query.clone();
                self.terminal_ui.find.cached_tab = Some(target);
                self.terminal_ui.find.cached_generation = generation;
                self.terminal_ui.find.cached_scrollback_len = scrollback_len;
                self.terminal_ui.find.cached_rows = rows;
                self.terminal_ui.find.last_scan_at = Some(now);
                self.terminal_ui.find.matches = matches;

                let count = self.terminal_ui.find.matches.len();
                if count == 0 {
                    self.terminal_ui.find.current = 0;
                } else if immediate {
                    // Start at the newest match (closest to the live prompt at the bottom).
                    self.terminal_ui.find.current = count - 1;
                    self.terminal_ui.find.pending_scroll = true;
                } else {
                    let row_shift = if rows == prev_rows && scrollback_len >= prev_scrollback {
                        -((scrollback_len - prev_scrollback) as i64)
                    } else {
                        0
                    };
                    self.terminal_ui.find.current = anchor_find_match_index(
                        previous_active,
                        row_shift,
                        &self.terminal_ui.find.matches,
                    );
                }
            }
        }

        if self.terminal_ui.find.pending_scroll {
            self.terminal_ui.find.pending_scroll = false;
            if let Some(m) = self
                .terminal_ui
                .find
                .matches
                .get(self.terminal_ui.find.current)
                .copied()
                && let Some(term) = self.terminals.get_mut(target)
            {
                term.scroll_to_logical_row(m.logical_row);
            }
        }
    }

    /// Intercept `Cmd/Ctrl+F` (and `Cmd/Ctrl+G` while Find is open) when a terminal surface or the
    /// terminal find bar held focus on the previous frame.
    fn handle_terminal_find_shortcut(&mut self, ui: &mut egui::Ui) {
        if !self.terminal_ui.had_focus_last_frame {
            return;
        }
        let cmd = Modifiers::COMMAND;
        let cmd_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let find_pressed = ui.input(|i| i.modifiers.matches_exact(cmd) && i.key_pressed(Key::F));
        if find_pressed {
            ui.input_mut(|i| {
                i.consume_key(cmd, Key::F);
                i.events.retain(|ev| {
                    !matches!(
                        ev,
                        egui::Event::Key {
                            key: Key::F,
                            modifiers,
                            ..
                        } if modifiers.command
                    )
                });
            });
            // Undo any chat/editor find side effects triggered by `handle_global_shortcuts` in
            // `logic()` earlier this frame so terminal find owns `Cmd/Ctrl+F` cleanly.
            let was_open = self.terminal_ui.chat_find_was_open;
            let chat_find = &mut self.transcript_mut(self.active_session_key()).find;
            if !was_open {
                *chat_find = None;
            } else if let Some(find) = chat_find.as_mut() {
                find.focus_field = false;
            }
            if !self.terminal_ui.editor_find_was_open {
                self.conv.editor.find_open = false;
            }
            self.conv.editor.focus_find_next_frame = false;
            self.open_terminal_find();
            return;
        }

        if self.terminal_ui.find.open {
            let (next, prev) = ui.input(|i| {
                (
                    i.modifiers.matches_exact(cmd) && i.key_pressed(Key::G),
                    i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::G),
                )
            });
            if next || prev {
                ui.input_mut(|i| {
                    if next {
                        i.consume_key(cmd, Key::G);
                    } else {
                        i.consume_key(cmd_shift, Key::G);
                    }
                });
                self.step_terminal_find(ui.ctx(), next);
            }
        }
    }

    /// Render the bottom terminal panel (call before the `CentralPanel`).
    pub(crate) fn render_terminal_panel(&mut self, ui: &mut egui::Ui) {
        self.sanitize_terminal_indices();
        self.handle_terminal_find_shortcut(ui);

        let height = self
            .conv
            .terminal_panel
            .height
            .clamp(TERMINAL_H_MIN, TERMINAL_H_MAX);

        let mut any_terminal_focused = false;
        egui::Panel::bottom("terminal_panel")
            .resizable(false)
            .exact_size(height)
            .frame(
                Frame::new()
                    .fill(c_bg_elevated())
                    .stroke(Stroke::new(1.0, c_border_subtle())),
            )
            .show(ui, |ui| {
                self.render_terminal_resize_handle(ui);
                self.render_terminal_header(ui);
                if self.conv.terminal_panel.open {
                    if self.terminal_ui.find.open {
                        any_terminal_focused |= self.render_terminal_find_bar(ui);
                    }
                    any_terminal_focused |= self.render_terminal_body(ui);
                }
            });

        self.terminal_ui.had_focus_last_frame = any_terminal_focused;
        self.terminal_ui.chat_find_was_open = self.chat_find_open();
        self.terminal_ui.editor_find_was_open = self.conv.editor.find_open;
    }

    fn render_terminal_resize_handle(&mut self, ui: &mut egui::Ui) {
        let full_w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(full_w, RESIZE_H), Sense::drag());
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        if resp.dragged()
            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        {
            // Position-based like the sidebar sep (see there for why deltas jitter).
            // The panel's bottom edge is pinned, so height = bottom - pointer.
            self.conv.terminal_panel.height =
                (ui.max_rect().bottom() - pos.y).clamp(TERMINAL_H_MIN, TERMINAL_H_MAX);
            self.conv.settings.terminal_height = self.conv.terminal_panel.height;
        }
        if resp.drag_stopped() {
            self.save_settings_quietly();
        }
        let col = if resp.hovered() || resp.dragged() {
            c_accent()
        } else {
            c_border_subtle()
        };
        ui.painter()
            .hline(rect.x_range(), rect.center().y, Stroke::new(1.0, col));
    }

    fn render_terminal_header(&mut self, ui: &mut egui::Ui) {
        let mut action = TabAction::default();
        let mut spawn_new = false;
        let mut toggle_find = false;
        let mut toggle_split = false;
        let mut add_focused_to_chat = false;
        let mut restart_focused = false;
        let mut hide_panel = false;

        let is_split = self.terminal_ui.secondary_terminal.is_some();
        let focused_tab = self.focused_terminal_index();
        let find_open = self.terminal_ui.find.open;
        let has_selection = self
            .terminals
            .get(focused_tab)
            .and_then(TerminalSession::selected_text)
            .is_some();

        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), HEADER_H),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(ICON_TERMINAL)
                        .font(FontId::new(FS_TINY, icon_font()))
                        .color(c_sidebar_section()),
                );
                ui.add_space(4.0);
                let tabs = self.terminals.len().max(1);
                for index in 0..tabs {
                    if self.terminal_ui.renaming_tab == Some(index) && index < self.terminals.len()
                    {
                        let outcome = crate::ui::chrome::inline_rename_field(
                            ui,
                            ui.id().with(("terminal_tab_rename", index)),
                            &mut self.terminal_ui.rename_draft,
                            &mut self.terminal_ui.rename_focus_next_frame,
                            112.0,
                            true,
                        );
                        match outcome {
                            InlineRenameOutcome::Editing => {}
                            InlineRenameOutcome::Commit => {
                                let trimmed = self.terminal_ui.rename_draft.trim();
                                self.terminals[index].custom_title = if trimmed.is_empty() {
                                    None
                                } else {
                                    Some(trimmed.to_string())
                                };
                                self.terminal_ui.renaming_tab = None;
                                let pane = self.terminal_ui.focused_pane;
                                self.terminal_ui.focus_pane_next_frame = Some(pane);
                            }
                            InlineRenameOutcome::Cancel => {
                                self.terminal_ui.renaming_tab = None;
                                let pane = self.terminal_ui.focused_pane;
                                self.terminal_ui.focus_pane_next_frame = Some(pane);
                            }
                        }
                        continue;
                    }

                    let term = self.terminals.get(index);
                    let label = match term {
                        Some(t) => {
                            let base = t.display_title(index);
                            if t.is_alive() {
                                base
                            } else {
                                format!("{base} (exited)")
                            }
                        }
                        None => format!("Shell {}", index + 1),
                    };
                    // Windows has no foreground process group, so every live shell would
                    // read as busy there; only show the dot where it means something.
                    let busy = term.is_some_and(|t| {
                        (cfg!(unix) || t.process.is_some()) && t.has_foreground_job()
                    });
                    let has_custom_title = term.is_some_and(|t| t.custom_title.is_some());
                    let primary_active = index == focused_tab;
                    let secondary_visible = is_split
                        && !primary_active
                        && (index == self.active_terminal
                            || self.terminal_ui.secondary_terminal == Some(index));

                    let (resp, clicked, double_clicked, closed) = terminal_tab(
                        ui,
                        index,
                        &label,
                        primary_active,
                        secondary_visible,
                        busy,
                        tabs > 1,
                    );
                    if double_clicked && index < self.terminals.len() {
                        action.start_rename = Some(index);
                    } else if clicked {
                        action.select = Some(index);
                    }
                    if closed {
                        action.close = Some(index);
                    }
                    if index < self.terminals.len() {
                        resp.context_menu(|ui| {
                            if ui.button("Rename").clicked() {
                                action.start_rename = Some(index);
                                ui.close();
                            }
                            if has_custom_title && ui.button("Reset title").clicked() {
                                action.reset_title = Some(index);
                                ui.close();
                            }
                            ui.separator();
                            let selected = self.terminals[index].selected_text().is_some();
                            if ui.button(add_to_chat_label(selected)).clicked() {
                                action.add_to_chat = Some(index);
                                ui.close();
                            }
                            if self.terminal_ui.secondary_terminal == Some(index) {
                                if ui.button("Unsplit").clicked() {
                                    action.unsplit = true;
                                    ui.close();
                                }
                            } else if tabs > 1
                                && index != self.active_terminal
                                && ui.button("Open in right pane").clicked()
                            {
                                action.open_in_split = Some(index);
                                ui.close();
                            }
                            if ui.button("Restart shell").clicked() {
                                action.restart = Some(index);
                                ui.close();
                            }
                            if tabs > 1 && ui.button("Close").clicked() {
                                action.close = Some(index);
                                ui.close();
                            }
                        });
                    }
                }
                if crate::ui::chrome::icon_button_plain(ui, ICON_PLUS, CONTROL_HEIGHT, false)
                    .on_hover_text("New shell")
                    .clicked()
                {
                    spawn_new = true;
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(6.0);
                    if crate::ui::chrome::icon_button_plain(
                        ui,
                        ICON_ANGLE_DOWN,
                        CONTROL_HEIGHT,
                        false,
                    )
                    .on_hover_text("Hide terminal (Cmd/Ctrl+`)")
                    .clicked()
                    {
                        hide_panel = true;
                    }
                    if crate::ui::chrome::icon_button_plain(ui, ICON_REFRESH, CONTROL_HEIGHT, false)
                        .on_hover_text("Restart focused shell")
                        .clicked()
                    {
                        restart_focused = true;
                    }
                    if split_terminal_button(ui, is_split)
                        .on_hover_text(if is_split {
                            "Unsplit terminal"
                        } else {
                            "Split terminal side-by-side"
                        })
                        .clicked()
                    {
                        toggle_split = true;
                    }
                    if crate::ui::chrome::icon_button_plain(
                        ui,
                        ICON_SEARCH,
                        CONTROL_HEIGHT,
                        find_open,
                    )
                    .on_hover_text("Find in terminal (Cmd/Ctrl+F)")
                    .clicked()
                    {
                        toggle_find = true;
                    }
                    if add_to_chat_button(ui, add_to_chat_label(has_selection))
                        .on_hover_text(if has_selection {
                            "Add Selection to Chat"
                        } else {
                            "Add to Chat (recent output)"
                        })
                        .clicked()
                    {
                        add_focused_to_chat = true;
                    }
                });
            },
        );

        // Apply deferred actions cleanly after header layout finishes.
        if spawn_new && let Err(e) = self.spawn_terminal(ui.ctx()) {
            self.run_state_mut(self.active_session_key()).stream_error =
                Some(format!("Failed to start terminal: {e}"));
        }
        if let Some(index) = action.select {
            if let Some(sec) = self.terminal_ui.secondary_terminal {
                if self.terminal_ui.focused_pane == 1 {
                    if index == self.active_terminal {
                        self.terminal_ui.focused_pane = 0;
                        self.terminal_ui.focus_pane_next_frame = Some(0);
                    } else {
                        self.terminal_ui.secondary_terminal = Some(index);
                        self.terminal_ui.focus_pane_next_frame = Some(1);
                    }
                } else if index == sec {
                    self.terminal_ui.focused_pane = 1;
                    self.terminal_ui.focus_pane_next_frame = Some(1);
                } else {
                    self.active_terminal = index;
                    self.terminal_ui.focus_pane_next_frame = Some(0);
                }
            } else {
                self.active_terminal = index;
                self.terminal_ui.focused_pane = 0;
                self.terminal_ui.focus_pane_next_frame = Some(0);
            }
            self.terminal_ui.find.invalidate_cache();
        }
        if let Some(index) = action.start_rename {
            self.start_rename_tab(index);
        }
        if let Some(index) = action.reset_title
            && let Some(term) = self.terminals.get_mut(index)
        {
            term.custom_title = None;
        }
        if let Some(index) = action.open_in_split
            && index < self.terminals.len()
            && index != self.active_terminal
        {
            self.terminal_ui.secondary_terminal = Some(index);
            self.terminal_ui.focused_pane = 1;
            self.terminal_ui.focus_pane_next_frame = Some(1);
        }
        if action.unsplit {
            self.terminal_ui.secondary_terminal = None;
            self.terminal_ui.focused_pane = 0;
            self.terminal_ui.focus_pane_next_frame = Some(0);
        }
        if let Some(index) = action.add_to_chat {
            self.add_terminal_to_chat(ui.ctx(), index);
        }
        if let Some(index) = action.restart {
            self.restart_terminal(ui.ctx(), index);
        }
        if let Some(index) = action.close {
            self.close_terminal(index);
        }
        if toggle_split {
            self.toggle_split_terminal(ui.ctx());
        }
        if toggle_find {
            if self.terminal_ui.find.open {
                self.close_terminal_find();
            } else {
                self.open_terminal_find();
            }
        }
        if add_focused_to_chat {
            self.add_terminal_to_chat(ui.ctx(), self.focused_terminal_index());
        }
        if restart_focused {
            let idx = self.focused_terminal_index();
            self.restart_terminal(ui.ctx(), idx);
        }
        if hide_panel {
            self.toggle_terminal();
        }
    }

    /// Render the inline Find-in-terminal strip. Returns `true` if the find input holds focus.
    fn render_terminal_find_bar(&mut self, ui: &mut egui::Ui) -> bool {
        let previous_query = self.terminal_ui.find.query.clone();
        self.refresh_terminal_find_matches(ui.ctx(), false);

        let total = self.terminal_ui.find.matches.len();
        let current = self.terminal_ui.find.current;
        let mut step: Option<bool> = None;
        let mut close = false;
        let mut input_focused = false;

        ui.painter().hline(
            ui.max_rect().x_range(),
            ui.cursor().min.y,
            Stroke::new(1.0, c_border_subtle()),
        );

        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), FIND_BAR_H),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = SPACE_XS;

                let status = if self.terminal_ui.find.query.is_empty() {
                    String::new()
                } else if total == 0 {
                    "0 matches".to_string()
                } else {
                    format!("{}/{}", current + 1, total)
                };

                let field_w = (ui.available_width() - 120.0).clamp(140.0, 280.0);
                let field_id = egui::Id::new(TERMINAL_FIND_FIELD_ID);
                let (field_rect, field) = crate::ui::chrome::framed_singleline_input(
                    ui,
                    field_id,
                    &mut self.terminal_ui.find.query,
                    "Find in terminal",
                    field_w,
                    70,
                );
                if !status.is_empty() {
                    ui.painter().text(
                        egui::pos2(field_rect.right() - 8.0, field_rect.center().y),
                        Align2::RIGHT_CENTER,
                        status,
                        FontId::proportional(FS_TINY),
                        if total == 0 {
                            c_error_fg()
                        } else {
                            c_text_faint()
                        },
                    );
                }

                let requested_focus = std::mem::take(&mut self.terminal_ui.find.focus_next_frame);
                if requested_focus {
                    field.request_focus();
                }
                if std::mem::take(&mut self.terminal_ui.find.select_all_next_frame)
                    && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field_id)
                {
                    let end = self.terminal_ui.find.query.chars().count();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(end),
                        )));
                    state.store(ui.ctx(), field_id);
                }

                let (enter, shift, escape) = ui.input(|i| {
                    (
                        i.key_pressed(Key::Enter),
                        i.modifiers.shift,
                        i.key_pressed(Key::Escape),
                    )
                });
                if (field.has_focus() || field.lost_focus()) && enter {
                    step = Some(!shift);
                    self.terminal_ui.find.focus_next_frame = true;
                }
                if (field.has_focus() || field.lost_focus()) && escape {
                    ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                    close = true;
                }
                input_focused =
                    field.has_focus() || requested_focus || self.terminal_ui.find.focus_next_frame;

                if crate::ui::chrome::icon_button_plain_enabled(
                    ui,
                    ICON_ARROW_UP,
                    CONTROL_HEIGHT,
                    false,
                    total > 0,
                )
                .on_hover_text("Previous match (Shift+Enter)")
                .clicked()
                {
                    step = Some(false);
                }
                if crate::ui::chrome::icon_button_plain_enabled(
                    ui,
                    ICON_ARROW_DOWN,
                    CONTROL_HEIGHT,
                    false,
                    total > 0,
                )
                .on_hover_text("Next match (Enter)")
                .clicked()
                {
                    step = Some(true);
                }
                if crate::ui::chrome::icon_button_plain(ui, ICON_CLOSE, CONTROL_HEIGHT, false)
                    .on_hover_text("Close (Esc)")
                    .clicked()
                {
                    close = true;
                }
            },
        );

        if close {
            self.close_terminal_find();
            return false;
        }
        if self.terminal_ui.find.query != previous_query {
            self.refresh_terminal_find_matches(ui.ctx(), true);
        }
        if let Some(forward) = step {
            self.step_terminal_find(ui.ctx(), forward);
        }
        input_focused
    }

    /// Render the terminal body (single or side-by-side split panes). Returns `true` if any
    /// terminal surface currently holds keyboard focus.
    fn render_terminal_body(&mut self, ui: &mut egui::Ui) -> bool {
        let avail = ui.available_size();
        if avail.y < 8.0 {
            return false;
        }
        // `TerminalSession::ui` owns interaction/focus for this rectangle. Only reserve layout
        // space here; a second overlapping widget can win the hit-test and leave the PTY unfocused.
        let (_, rect) = ui.allocate_space(avail);
        let inner = rect.shrink2(egui::vec2(6.0, 2.0));

        // Lazily spawn the first shell, rooted at the active workspace.
        if self.terminals.is_empty()
            && let Err(e) = self.spawn_terminal(ui.ctx())
        {
            ui.painter().text(
                inner.left_top() + egui::vec2(2.0, 2.0),
                Align2::LEFT_TOP,
                format!("Failed to start terminal: {e}"),
                FontId::monospace(FS_TINY),
                c_danger(),
            );
            return false;
        }

        self.sanitize_terminal_indices();
        self.refresh_terminal_find_matches(ui.ctx(), false);

        // Route global `conv.terminal_panel.focus_next_frame` to the active pane.
        if std::mem::take(&mut self.conv.terminal_panel.focus_next_frame) {
            self.terminal_ui.focus_pane_next_frame = Some(self.terminal_ui.focused_pane);
        }

        let Some(right_idx) = self.terminal_ui.secondary_terminal else {
            let left_idx = self.active_terminal;
            return self.render_terminal_pane(ui, 0, left_idx, inner, false);
        };

        // Guard against extremely narrow windows by showing just the focused pane cleanly.
        if inner.width() < 260.0 {
            let pane = self.terminal_ui.focused_pane;
            let idx = if pane == 1 {
                right_idx
            } else {
                self.active_terminal
            };
            return self.render_terminal_pane(ui, pane, idx, inner, false);
        }

        let left_idx = self.active_terminal;
        let usable_w = (inner.width() - SPLIT_SEP_W).max(1.0);
        let left_w = (usable_w * self.terminal_ui.split_ratio.clamp(0.2, 0.8)).round();
        let right_w = (usable_w - left_w).max(1.0);

        let mut left_rect = Rect::NOTHING;
        let mut right_rect = Rect::NOTHING;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::left_to_right(Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (_, lr) = ui.allocate_space(egui::vec2(left_w, inner.height()));
                left_rect = lr;
                crate::ui::chrome::vertical_splitter(
                    ui,
                    ui.id().with("terminal_split_splitter"),
                    inner.left(),
                    inner.width(),
                    inner.top(),
                    inner.height(),
                    SPLIT_SEP_W,
                    (0.0, 0.0),
                    120.0,
                    120.0,
                    0.2,
                    0.8,
                    0.5,
                    &mut self.terminal_ui.split_ratio,
                );
                let (_, rr) = ui.allocate_space(egui::vec2(right_w, inner.height()));
                right_rect = rr;
            },
        );

        let left_focused = self.render_terminal_pane(ui, 0, left_idx, left_rect, true);
        let right_focused = self.render_terminal_pane(ui, 1, right_idx, right_rect, true);
        left_focused || right_focused
    }

    fn render_terminal_pane(
        &mut self,
        ui: &mut egui::Ui,
        pane_id: u8,
        tab_index: usize,
        pane_rect: Rect,
        is_split: bool,
    ) -> bool {
        if tab_index >= self.terminals.len() {
            return false;
        }
        let is_focused_pane = self.terminal_ui.focused_pane == pane_id;
        let content_rect = if is_split {
            pane_rect.shrink2(egui::vec2(4.0, 3.0))
        } else {
            pane_rect
        };

        let requested_focus = self.terminal_ui.focus_pane_next_frame == Some(pane_id);
        let mut focus_this = requested_focus;
        if focus_this {
            self.terminal_ui.focus_pane_next_frame = None;
        }

        let show_find = self.terminal_ui.find.open && is_focused_pane;
        let active_find_match = if show_find && !self.terminal_ui.find.matches.is_empty() {
            Some(
                self.terminal_ui
                    .find
                    .current
                    .min(self.terminal_ui.find.matches.len() - 1),
            )
        } else {
            None
        };

        let mut context_copy = false;
        let mut context_add_to_chat = false;
        let mut context_find = false;
        let mut context_toggle_split = false;

        let ui_resp = ui
            .push_id(("terminal_pane", pane_id), |ui| {
                let term = &mut self.terminals[tab_index];
                let overlay = show_find.then_some(TerminalFindOverlay {
                    matches: self.terminal_ui.find.matches.as_slice(),
                    active_match: active_find_match,
                });
                let result = term.ui_with_find(ui, content_rect, &mut focus_this, overlay);
                if !term.mouse_reporting_active() {
                    let has_sel = term.selected_text().is_some();
                    result.response.context_menu(|ui| {
                        if has_sel && ui.button("Copy selection").clicked() {
                            context_copy = true;
                            ui.close();
                        }
                        if ui.button(add_to_chat_label(has_sel)).clicked() {
                            context_add_to_chat = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Find in terminal").clicked() {
                            context_find = true;
                            ui.close();
                        }
                        if ui
                            .button(if is_split {
                                "Unsplit terminal"
                            } else {
                                "Split terminal"
                            })
                            .clicked()
                        {
                            context_toggle_split = true;
                            ui.close();
                        }
                    });
                }
                result
            })
            .inner;

        if (ui_resp.interacted || ui_resp.focused) && self.terminal_ui.focused_pane != pane_id {
            self.terminal_ui.focused_pane = pane_id;
            self.terminal_ui.find.invalidate_cache();
        }

        if is_split {
            let active_now = self.terminal_ui.focused_pane == pane_id;
            let border_color = if active_now {
                c_accent().linear_multiply(0.45)
            } else {
                c_border_subtle()
            };
            ui.painter().rect_stroke(
                pane_rect,
                CornerRadius::same(4),
                Stroke::new(1.0, border_color),
                egui::StrokeKind::Inside,
            );
            if active_now {
                ui.painter().hline(
                    (pane_rect.left() + 3.0)..=(pane_rect.right() - 3.0),
                    pane_rect.top() + 1.0,
                    Stroke::new(2.0, c_accent()),
                );
            }
        }

        if context_copy && let Some(text) = self.terminals[tab_index].selected_text() {
            ui.ctx().copy_text(text);
        }
        if context_add_to_chat {
            self.add_terminal_to_chat(ui.ctx(), tab_index);
            return false;
        }
        if context_find {
            self.terminal_ui.focused_pane = pane_id;
            self.open_terminal_find();
        }
        if context_toggle_split {
            self.toggle_split_terminal(ui.ctx());
        }

        ui_resp.focused
            || requested_focus
            || ui_resp.response.clicked()
            || ui_resp.response.drag_started()
    }

    /// Persist settings, surfacing any error on the active session.
    pub(crate) fn save_settings_quietly(&mut self) {
        self.remember_acp_workspace_preferences();
        if let Err(e) = self.conv.settings.save() {
            self.run_state_mut(self.active_session_key()).stream_error =
                Some(format!("Save settings: {e}"));
        }
    }
}

/// Park all alive terminals for `root` under an LRU cap. When parking exceeds `max_parked`,
/// evict the oldest parked workspace whose terminals have NO running foreground jobs — never
/// killing a workspace with an active foreground job.
fn park_workspace_terminals<T>(
    parked: &mut HashMap<String, Vec<T>>,
    lru: &mut Vec<String>,
    root: &str,
    terms: Vec<T>,
    max_parked: usize,
    is_alive: impl Fn(&T) -> bool,
    has_fg_job: impl Fn(&T) -> bool,
) {
    let alive: Vec<T> = terms.into_iter().filter(&is_alive).collect();
    lru.retain(|k| k != root && parked.contains_key(k));
    if alive.is_empty() {
        parked.remove(root);
        return;
    }
    parked.insert(root.to_string(), alive);
    lru.push(root.to_string());

    // Include any externally parked entries (e.g. from ACP background terminals) in the LRU order.
    let untracked: Vec<String> = parked
        .keys()
        .filter(|key| !lru.iter().any(|existing| existing == *key))
        .cloned()
        .collect();
    for key in untracked {
        lru.insert(0, key);
    }

    while parked.len() > max_parked {
        let candidate_pos = lru.iter().position(|key| {
            parked
                .get(key)
                .is_none_or(|list| !list.iter().any(&has_fg_job))
        });
        let Some(pos) = candidate_pos else {
            // Every parked workspace currently has a running foreground job; preserve all of them.
            break;
        };
        let evicted = lru.remove(pos);
        parked.remove(&evicted);
    }
}

/// Restore all alive parked terminals for `root` and remove `root` from the LRU list.
fn restore_workspace_terminals<T>(
    parked: &mut HashMap<String, Vec<T>>,
    lru: &mut Vec<String>,
    root: &str,
    is_alive: impl Fn(&T) -> bool,
) -> Vec<T> {
    lru.retain(|k| k != root);
    parked
        .remove(root)
        .unwrap_or_default()
        .into_iter()
        .filter(is_alive)
        .collect()
}

/// Recompute `(active_terminal, secondary_terminal, focused_pane)` after removing tab `closed`
/// leaving `new_len` tabs. Closing the secondary pane's terminal always returns to single-pane mode.
fn adjust_indices_after_close(
    closed: usize,
    new_len: usize,
    active: usize,
    secondary: Option<usize>,
    focused_pane: u8,
) -> (usize, Option<usize>, u8) {
    let mut new_active = active;
    if new_active > closed || new_active >= new_len {
        new_active = new_active.saturating_sub(1);
    }
    let mut new_secondary = match secondary {
        Some(sec) if sec == closed => None,
        Some(sec) if sec > closed => Some(sec - 1),
        other => other,
    };
    if new_len < 2 || new_secondary == Some(new_active) {
        new_secondary = None;
    }
    let new_focused = if new_secondary.is_some() {
        focused_pane
    } else {
        0
    };
    (new_active, new_secondary, new_focused)
}

/// What Add to Chat takes from a terminal, in the panel or in a tab: the selected text, else its
/// last lines, as an attachment named after its title. `n` is its place among the others, for
/// "Shell n". `None` is a terminal that hasn't started.
pub(super) fn terminal_content(
    term: Option<&TerminalSession>,
    n: usize,
) -> Result<ChatContent, String> {
    let text = term.and_then(|term| {
        term.selected_text()
            .or_else(|| term.recent_output_snippet(RECENT_OUTPUT_LINES))
    });
    let (Some(term), Some(text)) = (term, text) else {
        return Err("The terminal has no output to add.".to_owned());
    };
    let name = format!("terminal: {}", term.display_title(n));
    ChatText::fenced(name, "", &text).map(ChatContent::Text)
}

/// What the action is called on a terminal with (`selected`) or without a selection.
pub(super) fn add_to_chat_label(selected: bool) -> &'static str {
    if selected {
        "Add Selection to Chat"
    } else {
        "Add to Chat"
    }
}

/// Compact header action button that adds the selection or recent output to a chat.
fn add_to_chat_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    const H: f32 = CONTROL_HEIGHT;
    let font = FontId::proportional(FS_SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, Color32::PLACEHOLDER);
    let icon_w = 15.0;
    let width = galley.size().x + icon_w + 14.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, H), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let hovered = resp.hovered() || resp.has_focus();
    let radius = CornerRadius::same(RADIUS_ROW);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, radius, c_row_hover());
    }
    let color = if hovered { c_accent() } else { c_text_muted() };
    crate::ui::chrome::paint_icon_glyph(
        ui.painter(),
        egui::pos2(rect.left() + 6.0 + icon_w * 0.5, rect.center().y),
        ICON_ATTACH,
        FS_SMALL,
        color,
    );
    ui.painter().galley(
        egui::pos2(
            rect.left() + 8.0 + icon_w,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
    crate::ui::chrome::keyboard_focus_ring(ui, &resp, radius);
    resp
}

/// Crisp vector split-columns icon button matching Oxi's panel chrome toggles.
fn split_terminal_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
    const SIZE: f32 = 22.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(SIZE, SIZE), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            active,
            "Split terminal",
        )
    });
    let hovered = resp.hovered() || resp.has_focus();
    let radius = CornerRadius::same(RADIUS_CHIP);
    if active {
        ui.painter().rect_filled(rect, radius, c_row_active());
    } else if hovered {
        ui.painter().rect_filled(rect, radius, c_row_hover());
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let color = if active || hovered {
        c_accent()
    } else {
        c_sidebar_section()
    };
    let box_rect = Rect::from_center_size(rect.center(), egui::vec2(13.0, 10.0));
    if active {
        let right_half = Rect::from_min_max(
            egui::pos2(box_rect.center().x, box_rect.top()),
            box_rect.right_bottom(),
        );
        ui.painter().rect_filled(
            right_half,
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: 2,
                se: 2,
            },
            color.linear_multiply(0.32),
        );
    }
    ui.painter().rect_stroke(
        box_rect,
        CornerRadius::same(2),
        Stroke::new(1.2, color),
        egui::StrokeKind::Inside,
    );
    ui.painter().vline(
        box_rect.center().x,
        (box_rect.top() + 1.0)..=(box_rect.bottom() - 1.0),
        Stroke::new(1.1, color),
    );
    crate::ui::chrome::keyboard_focus_ring(ui, &resp, radius);
    resp
}

/// One header tab: label, a dot while a command runs, and a close "×" on hover (only when
/// there is more than one tab). Returns `(response, clicked, double_clicked, close_clicked)`.
#[allow(clippy::too_many_arguments)]
fn terminal_tab(
    ui: &mut egui::Ui,
    index: usize,
    label: &str,
    active: bool,
    secondary_visible: bool,
    busy: bool,
    closable: bool,
) -> (egui::Response, bool, bool, bool) {
    // The same text size and height as the editor's tabs and the panel's buttons.
    const H: f32 = CONTROL_HEIGHT;
    const CLOSE_W: f32 = 16.0;
    let font = FontId::proportional(FS_SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, Color32::PLACEHOLDER);
    let dot_w = if busy { 10.0 } else { 0.0 };
    let close_w = if closable { CLOSE_W } else { 0.0 };
    let width = galley.size().x + 16.0 + dot_w + close_w;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, H), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            label,
        )
    });
    let hovered = ui.rect_contains_pointer(rect) || response.has_focus();
    let fill = if active {
        c_row_active()
    } else if hovered {
        c_row_hover()
    } else {
        Color32::TRANSPARENT
    };
    let radius = CornerRadius::same(RADIUS_CHIP);
    ui.painter().rect_filled(rect, radius, fill);
    if secondary_visible && !active {
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, c_border()),
            egui::StrokeKind::Inside,
        );
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);
    let mut x = rect.left() + 8.0;
    if busy {
        ui.painter()
            .circle_filled(egui::pos2(x + 3.0, rect.center().y), 3.0, c_accent());
        x += dot_w;
    }
    let text_color = if active || secondary_visible {
        c_text()
    } else {
        c_text_muted()
    };
    ui.painter().galley(
        egui::pos2(x, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    let mut closed = false;
    if closable && (hovered || active) {
        let close_rect = Rect::from_center_size(
            egui::pos2(rect.right() - 4.0 - CLOSE_W * 0.5, rect.center().y),
            egui::vec2(CLOSE_W, CLOSE_W),
        );
        let close = ui
            .interact(
                close_rect,
                ui.id().with(("terminal_tab_close", index)),
                Sense::click(),
            )
            .on_hover_text(if busy {
                "Close shell (stops the running command)"
            } else {
                "Close shell"
            });
        crate::ui::chrome::paint_close_mark(
            ui.painter(),
            close_rect.center(),
            2.75,
            if close.hovered() {
                c_accent()
            } else {
                c_text_faint()
            },
        );
        closed = close.clicked();
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let double_clicked = response.double_clicked() && !closed;
    let clicked = response.clicked() && !closed && !double_clicked;
    (response, clicked, double_clicked, closed)
}

/// Keep the active find match anchored after an output-triggered rescan.
///
/// Prefers an exact match at `(previous.logical_row + row_shift, previous.col_start)` (tracking
/// lines pushed into scrollback as new output streams), falling back to the closest match by
/// `(row_distance, col_distance)` if that exact match disappeared.
fn anchor_find_match_index(
    previous: Option<TerminalFindMatch>,
    row_shift: i64,
    new_matches: &[TerminalFindMatch],
) -> usize {
    if new_matches.is_empty() {
        return 0;
    }
    let Some(anchor) = previous else {
        return new_matches.len() - 1;
    };
    let target_row = anchor.logical_row.saturating_add(row_shift);
    let target_col = anchor.col_start;
    match new_matches
        .binary_search_by_key(&(target_row, target_col), |m| (m.logical_row, m.col_start))
    {
        Ok(idx) => idx,
        Err(0) => 0,
        Err(idx) if idx >= new_matches.len() => new_matches.len() - 1,
        Err(idx) => {
            let distance = |m: &TerminalFindMatch| -> (u64, u16) {
                (
                    m.logical_row.abs_diff(target_row),
                    m.col_start.abs_diff(target_col),
                )
            };
            if distance(&new_matches[idx - 1]) <= distance(&new_matches[idx]) {
                idx - 1
            } else {
                idx
            }
        }
    }
}

/// A newline at the prompt would run the command, so a multi-line one becomes one editable line:
/// `\`-continued lines are joined, separate lines become `;`-separated commands.
fn single_line_command(command: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct MockTerm {
        id: &'static str,
        alive: bool,
        busy: bool,
    }

    fn idle(id: &'static str) -> MockTerm {
        MockTerm {
            id,
            alive: true,
            busy: false,
        }
    }

    fn busy(id: &'static str) -> MockTerm {
        MockTerm {
            id,
            alive: true,
            busy: true,
        }
    }

    fn dead(id: &'static str) -> MockTerm {
        MockTerm {
            id,
            alive: false,
            busy: false,
        }
    }

    #[test]
    fn multi_line_commands_become_one_line() {
        assert_eq!(single_line_command("cargo test"), "cargo test");
        assert_eq!(single_line_command("cd src\nls -la\n"), "cd src; ls -la");
        assert_eq!(
            single_line_command("cargo build \\\n  --release\nls"),
            "cargo build --release; ls"
        );
    }

    #[test]
    fn parked_lru_evicts_oldest_idle_and_preserves_busy_jobs() {
        let mut parked: HashMap<String, Vec<MockTerm>> = HashMap::new();
        let mut lru: Vec<String> = Vec::new();
        let park = |p: &mut HashMap<String, Vec<MockTerm>>,
                    l: &mut Vec<String>,
                    root: &str,
                    terms: Vec<MockTerm>| {
            park_workspace_terminals(p, l, root, terms, 3, |t| t.alive, |t| t.alive && t.busy);
        };

        // Park 3 workspaces: ws1 (busy), ws2 (idle), ws3 (idle).
        park(&mut parked, &mut lru, "ws1", vec![busy("b1")]);
        park(&mut parked, &mut lru, "ws2", vec![idle("i2"), dead("d2")]);
        park(&mut parked, &mut lru, "ws3", vec![idle("i3")]);
        assert_eq!(parked.len(), 3);
        assert_eq!(parked["ws2"], vec![idle("i2")]);

        // Refresh ws2 by restoring and re-parking it -> order is now [ws1(busy), ws3(idle), ws2(idle)].
        let restored = restore_workspace_terminals(&mut parked, &mut lru, "ws2", |t| t.alive);
        assert_eq!(restored, vec![idle("i2")]);
        park(&mut parked, &mut lru, "ws2", restored);
        assert_eq!(lru, vec!["ws1", "ws3", "ws2"]);

        // Parking ws4 exceeds cap (3): ws1 is oldest but BUSY, so ws3 (oldest idle) must be evicted!
        park(&mut parked, &mut lru, "ws4", vec![idle("i4")]);
        assert_eq!(parked.len(), 3);
        assert!(parked.contains_key("ws1"), "busy workspace must survive");
        assert!(!parked.contains_key("ws3"), "oldest idle must be evicted");
        assert!(parked.contains_key("ws2"));
        assert!(parked.contains_key("ws4"));

        // If every parked workspace has a foreground job, cap may be exceeded rather than killing any.
        let mut busy_parked: HashMap<String, Vec<MockTerm>> = HashMap::new();
        let mut busy_lru: Vec<String> = Vec::new();
        for name in ["b1", "b2", "b3", "b4"] {
            park(&mut busy_parked, &mut busy_lru, name, vec![busy("job")]);
        }
        assert_eq!(busy_parked.len(), 4);
    }

    #[test]
    fn split_indices_adjust_cleanly_on_close() {
        // Closing secondary pane returns to single-pane mode.
        assert_eq!(
            adjust_indices_after_close(1, 2, 0, Some(1), 1),
            (0, None, 0)
        );
        // Closing a tab before secondary decrements secondary index and preserves split.
        assert_eq!(
            adjust_indices_after_close(0, 2, 1, Some(2), 1),
            (0, Some(1), 1)
        );
        // Closing primary when only 2 tabs exist leaves 1 tab -> unsplit.
        assert_eq!(
            adjust_indices_after_close(0, 1, 0, Some(1), 0),
            (0, None, 0)
        );
    }

    fn fm(logical_row: i64, col_start: u16) -> TerminalFindMatch {
        TerminalFindMatch {
            logical_row,
            col_start,
            col_end: col_start + 5,
        }
    }

    #[test]
    fn find_match_anchor_stays_stable_on_rescan() {
        // 1. Exact (logical_row, col_start) survives new matches inserted before and after it.
        let anchor = fm(0, 6);
        let rescanned = vec![fm(-5, 0), fm(-2, 6), fm(0, 6), fm(0, 21), fm(3, 6)];
        assert_eq!(anchor_find_match_index(Some(anchor), 0, &rescanned), 2);

        // 2. Streaming lines into scrollback shifts rows by -delta; anchor follows the same line.
        let mut parser = vt100::Parser::new(4, 30, 100);
        parser.process(
            b"line1 Error: a\r\nline2 ok\r\nline3 Error: b\r\nline4 ok\r\nline5 ok\r\nline6 Error: c",
        );
        let (before, scroll_before, rows_before) =
            crate::terminal::scan_screen_matches_with_scrollback(parser.screen_mut(), "error");
        // Pick the middle match (`line3 Error: b` at logical_row 0, col 6).
        let active_before = before[1];
        assert_eq!(active_before.logical_row, 0);
        assert_eq!(active_before.col_start, 6);

        // Stream 2 more lines containing another match so `line3` scrolls up by 2 rows.
        parser.process(b"\r\nline7 ok\r\nline8 Error: d");
        let (after, scroll_after, rows_after) =
            crate::terminal::scan_screen_matches_with_scrollback(parser.screen_mut(), "error");
        assert_eq!(rows_before, rows_after);
        assert_eq!(scroll_after, scroll_before + 2);
        let row_shift = -((scroll_after - scroll_before) as i64);
        let new_idx = anchor_find_match_index(Some(active_before), row_shift, &after);
        assert_eq!(new_idx, 1);
        assert_eq!(after[new_idx].logical_row, -2);
        assert_eq!(after[new_idx].col_start, 6);

        // 3. When the anchored match disappears, pick the closest match by row then column.
        let after_evict = vec![fm(-10, 0), fm(-4, 2), fm(3, 0)];
        assert_eq!(
            anchor_find_match_index(Some(fm(-5, 10)), 0, &after_evict),
            1
        );
        let same_row = vec![fm(2, 4), fm(2, 12), fm(2, 20)];
        assert_eq!(anchor_find_match_index(Some(fm(2, 10)), 0, &same_row), 1);

        // 4. Empty matches returns 0; no previous anchor picks newest match.
        assert_eq!(anchor_find_match_index(Some(anchor), 0, &[]), 0);
        assert_eq!(anchor_find_match_index(None, 0, &rescanned), 4);
    }

    #[test]
    fn output_rescan_throttle_enforces_250ms_interval() {
        let mut state = TerminalFindState::default();
        let t0 = Instant::now();
        assert_eq!(state.should_rescan_output(t0), Ok(()));

        state.last_scan_at = Some(t0);
        let err = state
            .should_rescan_output(t0 + Duration::from_millis(100))
            .expect_err("rescan within 250ms should be throttled");
        assert_eq!(err, Duration::from_millis(150));

        assert_eq!(
            state.should_rescan_output(t0 + FIND_RESCAN_INTERVAL),
            Ok(())
        );

        state.invalidate_cache();
        assert_eq!(
            state.should_rescan_output(t0 + Duration::from_millis(10)),
            Ok(())
        );
    }
}
