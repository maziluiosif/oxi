//! Find in a terminal (Cmd/Ctrl+F): the search over its scrollback and screen, and the bar that
//! drives it. Each terminal tab has a [`TerminalFindState`] of its own, and the bottom panel has
//! one for its focused pane; each works on one [`TerminalSession`] at a time.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, FontId, Key, Layout, Modifiers, Stroke};

use crate::terminal::{TerminalFindMatch, TerminalFindOverlay, TerminalSession};
use crate::theme::*;

/// Height of the compact inline Find-in-terminal strip.
const FIND_BAR_H: f32 = 30.0;
/// Minimum interval between output-triggered terminal find rescans while streaming.
const FIND_RESCAN_INTERVAL: Duration = Duration::from_millis(250);

/// A terminal's search, and the state of its find bar.
#[derive(Default)]
pub(crate) struct TerminalFindState {
    open: bool,
    query: String,
    focus_next_frame: bool,
    /// Whether the field held keyboard focus when it was last drawn.
    field_focused: bool,
    select_all_next_frame: bool,
    current: usize,
    matches: Vec<TerminalFindMatch>,
    /// Whether `matches` are from the terminal being searched. The other `cached_` fields say
    /// what they were found in.
    cached: bool,
    cached_query: String,
    cached_generation: u64,
    cached_scrolled_rows: u64,
    cached_rows: u16,
    last_scan_at: Option<Instant>,
}

impl TerminalFindState {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Whether the bar is open and its field held keyboard focus when it was last drawn.
    pub(super) fn field_focused(&self) -> bool {
        self.open && self.field_focused
    }

    /// Forgets the matches: the next scan starts over at the newest one. For when another
    /// terminal, or a fresh shell, takes the place of the one searched.
    pub(super) fn invalidate_cache(&mut self) {
        self.cached = false;
        self.cached_generation = 0;
        self.cached_scrolled_rows = 0;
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

    /// Opens the bar with its field focused. A one-line selection in `session` becomes the query.
    pub(super) fn open(&mut self, session: &TerminalSession) {
        if let Some(selection) = session.selected_text()
            && !selection.contains('\n')
            && selection.chars().count() <= 120
        {
            self.query = selection;
            self.invalidate_cache();
        } else {
            // Opening Find should immediately catch up with any output produced while closed.
            self.last_scan_at = None;
        }
        self.open = true;
        self.focus_next_frame = true;
        self.select_all_next_frame = true;
    }

    /// Closes the bar. The query stays for the next time it opens.
    pub(super) fn close(&mut self) {
        self.open = false;
        self.focus_next_frame = false;
        self.field_focused = false;
        self.select_all_next_frame = false;
    }

    /// Steps to the next or previous match and scrolls `session` to it.
    pub(super) fn step(
        &mut self,
        ctx: &egui::Context,
        session: &mut TerminalSession,
        forward: bool,
    ) {
        self.refresh(ctx, session, false);
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        let current = self.current.min(count - 1);
        self.current = if forward {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        self.reveal_current(session);
    }

    fn reveal_current(&self, session: &mut TerminalSession) {
        if let Some(current) = self.matches.get(self.current) {
            session.scroll_to_logical_row(current.logical_row);
        }
    }

    /// Re-scans `session`'s scrollback and live grid when the query, its size or its output
    /// changed. A new query, or a terminal not searched yet, starts at the newest match; else the
    /// current match stays the same one. Only output-triggered rescans are throttled, to at most
    /// once every [`FIND_RESCAN_INTERVAL`] (250ms).
    fn refresh(
        &mut self,
        ctx: &egui::Context,
        session: &mut TerminalSession,
        reset_to_latest: bool,
    ) {
        if !self.open {
            return;
        }
        let generation = session.output_generation();
        let rows = session.rows();
        let start_over = reset_to_latest || !self.cached || self.cached_query != self.query;
        let resized = self.cached_rows != rows;
        let now = Instant::now();
        if !start_over && !resized {
            if self.cached_generation == generation {
                return;
            }
            if let Err(remaining) = self.should_rescan_output(now) {
                ctx.request_repaint_after(remaining);
                return;
            }
        }

        let previous_active = self.matches.get(self.current).copied();
        let prev_scrolled_rows = self.cached_scrolled_rows;
        let (matches, scrolled_rows) = session.find_matches(&self.query);
        self.cached = true;
        self.cached_query = self.query.clone();
        self.cached_generation = generation;
        self.cached_scrolled_rows = scrolled_rows;
        self.cached_rows = rows;
        self.last_scan_at = Some(now);
        self.matches = matches;

        self.current = if start_over {
            // Start at the newest match (closest to the live prompt at the bottom).
            self.matches.len().saturating_sub(1)
        } else {
            let row_shift = -(scrolled_rows.saturating_sub(prev_scrolled_rows) as i64);
            anchor_find_match_index(previous_active, row_shift, &self.matches)
        };
        if start_over || resized {
            self.reveal_current(session);
        }
    }

    /// The highlights to draw over the terminal, while the bar is open.
    pub(super) fn overlay(&self) -> Option<TerminalFindOverlay<'_>> {
        self.open.then(|| TerminalFindOverlay {
            matches: &self.matches,
            active_match: (!self.matches.is_empty())
                .then(|| self.current.min(self.matches.len() - 1)),
        })
    }

    /// Draws the inline Find-in-terminal strip of `session`, its field under `field_id`. Whether
    /// the user closed it, which gives focus back to the terminal.
    pub(super) fn bar(
        &mut self,
        ui: &mut egui::Ui,
        field_id: egui::Id,
        session: &mut TerminalSession,
    ) -> bool {
        let previous_query = self.query.clone();
        self.refresh(ui.ctx(), session, false);

        let total = self.matches.len();
        let current = self.current;
        let mut step: Option<bool> = None;
        let mut close = false;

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

                let status = if self.query.is_empty() {
                    String::new()
                } else if total == 0 {
                    "0 matches".to_string()
                } else {
                    format!("{}/{}", current + 1, total)
                };

                let field_w = (ui.available_width() - 120.0).clamp(140.0, 280.0);
                let (field_rect, field) = crate::ui::chrome::framed_singleline_input(
                    ui,
                    field_id,
                    &mut self.query,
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

                if std::mem::take(&mut self.focus_next_frame) {
                    field.request_focus();
                }
                if std::mem::take(&mut self.select_all_next_frame)
                    && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field_id)
                {
                    let end = self.query.chars().count();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(end),
                        )));
                    state.store(ui.ctx(), field_id);
                }

                // The field drops focus on Enter and Escape. Both are taken out of the input, so
                // neither answers an approval drawn later this frame.
                if field.has_focus() || field.lost_focus() {
                    let shift = ui.input(|i| i.modifiers.shift);
                    let enter = |i: &mut egui::InputState| {
                        i.consume_key(Modifiers::SHIFT, Key::Enter)
                            || i.consume_key(Modifiers::NONE, Key::Enter)
                    };
                    if ui.input_mut(enter) {
                        step = Some(!shift);
                        field.request_focus();
                    }
                    close |= ui.input_mut(take_escape_key);
                }

                for (icon, forward, hint) in [
                    (ICON_ARROW_UP, false, "Previous match (Shift+Enter)"),
                    (ICON_ARROW_DOWN, true, "Next match (Enter)"),
                ] {
                    let button = crate::ui::chrome::icon_button_plain_enabled(
                        ui,
                        icon,
                        CONTROL_HEIGHT,
                        false,
                        total > 0,
                    );
                    if button.on_hover_text(hint).clicked() {
                        step = Some(forward);
                        field.request_focus();
                    }
                }
                self.field_focused = field.has_focus();
                if crate::ui::chrome::icon_button_plain(ui, ICON_CLOSE, CONTROL_HEIGHT, false)
                    .on_hover_text("Close (Esc)")
                    .clicked()
                {
                    close = true;
                }
            },
        );

        if close {
            self.close();
            return true;
        }
        if self.query != previous_query {
            self.refresh(ui.ctx(), session, true);
        }
        if let Some(forward) = step {
            self.step(ui.ctx(), session, forward);
        }
        false
    }
}

/// Takes Cmd/Ctrl+F out of the input. Whether it was pressed.
pub(super) fn take_find_key(input: &mut egui::InputState) -> bool {
    input.modifiers.matches_exact(Modifiers::COMMAND)
        && input.consume_key(Modifiers::COMMAND, Key::F)
}

/// Takes Cmd/Ctrl+G, or with Shift, out of the input: whether to step to the next match (`true`)
/// or the previous one.
pub(super) fn take_step_key(input: &mut egui::InputState) -> Option<bool> {
    let cmd_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    if input.modifiers.matches_exact(Modifiers::COMMAND) {
        return input
            .consume_key(Modifiers::COMMAND, Key::G)
            .then_some(true);
    }
    (input.modifiers.matches_exact(cmd_shift) && input.consume_key(cmd_shift, Key::G))
        .then_some(false)
}

/// Takes Escape out of the input. Whether it was pressed.
pub(super) fn take_escape_key(input: &mut egui::InputState) -> bool {
    input.consume_key(Modifiers::NONE, Key::Escape)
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

#[cfg(all(test, unix))]
mod tests;

#[cfg(test)]
mod unit_tests {
    use super::*;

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
        let before = crate::terminal::scan_screen_matches(parser.screen_mut(), "error");
        // Pick the middle match (`line3 Error: b` at logical_row 0, col 6).
        let active_before = before[1];
        assert_eq!(active_before.logical_row, 0);
        assert_eq!(active_before.col_start, 6);

        // Stream 2 more lines containing another match so `line3` scrolls up by 2 rows.
        parser.process(b"\r\nline7 ok\r\nline8 Error: d");
        let after = crate::terminal::scan_screen_matches(parser.screen_mut(), "error");
        let new_idx = anchor_find_match_index(Some(active_before), -2, &after);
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
