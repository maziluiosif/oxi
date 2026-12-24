//! Find in a terminal (Cmd/Ctrl+F): the search over its scrollback and screen, in the shared find
//! bar. Each terminal tab has a [`TerminalFindState`] of its own, which works on the tab's
//! [`TerminalSession`].

use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Rect};

use crate::terminal::TerminalSession;
use crate::terminal::find::{TerminalFindMatch, TerminalFindOverlay};
use crate::text_find::{FindOptions, FindPattern, InvalidPattern};
use crate::ui::find_bar::{FindBar, FindBarState, FindCount, FindOption};

/// Minimum interval between output-triggered terminal find rescans while streaming.
const FIND_RESCAN_INTERVAL: Duration = Duration::from_millis(250);
/// The longest selection, in characters, that opening the bar searches for.
const MAX_SELECTED_QUERY: usize = 1000;

/// A terminal's search, and the state of its find bar. Closing the bar keeps both.
#[derive(Default)]
pub(crate) struct TerminalFindState {
    pub(super) bar: FindBarState,
    options: FindOptions,
    search: Option<Search>,
    /// Of `search`, oldest first.
    matches: Vec<TerminalFindMatch>,
    current: usize,
    /// Whether the terminal was scrolled to the current match since the bar opened.
    seen: bool,
    /// `None` when the next scan doesn't have to wait.
    last_scan_at: Option<Instant>,
}

/// What a terminal was last searched for, and what it had then.
struct Search {
    query: String,
    options: FindOptions,
    pattern: Result<FindPattern, InvalidPattern>,
    generation: u64,
    rows: u16,
}

/// The find bar as drawn.
pub(super) struct ShownBar {
    /// The user closed it, which gives the keys back to the terminal.
    pub closed: bool,
    /// The terminal without the rows that the bar is at the top of.
    pub below: Rect,
}

impl TerminalFindState {
    pub(super) fn is_open(&self) -> bool {
        self.bar.is_open()
    }

    /// Whether the bar had the keys when it was last drawn.
    pub(super) fn has_focus(&self) -> bool {
        self.bar.has_focus()
    }

    /// Forgets the matches: the next scan starts over at the newest one. For when another
    /// terminal, or a fresh shell, takes the place of the one searched.
    pub(super) fn invalidate_cache(&mut self) {
        self.search = None;
        self.matches.clear();
        self.current = 0;
        self.seen = false;
        self.last_scan_at = None;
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

    /// Opens the bar with the keys in it, on the one-line selection in `session` if there is one,
    /// else on the last query.
    pub(super) fn open(&mut self, ctx: &egui::Context, session: &TerminalSession) {
        let selection = session.selected_line();
        let short = |text: &String| text.chars().count() <= MAX_SELECTED_QUERY;
        self.bar.open(ctx, selection.filter(short));
        self.seen = false;
        // Catches up at once with what was printed while it was closed.
        self.last_scan_at = None;
    }

    /// Escape: closes what the bar has open, else the bar. Whether it closed the bar.
    pub(super) fn escape(&mut self, ctx: &egui::Context) -> bool {
        let closes = !self.bar.close_menu(ctx);
        if closes {
            self.bar.close();
        }
        closes
    }

    /// Steps to the next or previous match, around the ends, and scrolls `session` to it. The first
    /// step after opening, which scrolls nothing, goes to the current match if that is out of view.
    pub(super) fn step(
        &mut self,
        ctx: &egui::Context,
        session: &mut TerminalSession,
        forward: bool,
    ) {
        self.refresh(ctx, session);
        let count = self.matches.len();
        if count == 0 || (!self.seen && self.reveal_current(ctx, session)) {
            return;
        }
        self.current = if forward {
            (self.current + 1) % count
        } else {
            (self.current + count - 1) % count
        };
        self.reveal_current(ctx, session);
    }

    /// Scrolls `session` to the current match, clear of the bar. Whether it had to.
    fn reveal_current(&mut self, ctx: &egui::Context, session: &mut TerminalSession) -> bool {
        self.seen = true;
        let covered = self.covered_rows(ctx);
        let current = self.matches.get(self.current);
        current.is_some_and(|current| session.scroll_to_match(current, covered))
    }

    /// How many rows the bar covers at the top of the terminal.
    fn covered_rows(&self, ctx: &egui::Context) -> u16 {
        crate::terminal::rows_covered(ctx, self.bar.clearance())
    }

    /// Searches `session`'s scrollback and screen again while the bar is open, if the query, the
    /// options, its size or its output changed. Another query, and a terminal not searched yet,
    /// start at the newest match; else the current match stays the same one. Only rescans for
    /// output are throttled, to at most one every [`FIND_RESCAN_INTERVAL`].
    pub(super) fn refresh(&mut self, ctx: &egui::Context, session: &mut TerminalSession) {
        if !self.bar.is_open() {
            return;
        }
        let generation = session.output_generation();
        let (rows, _) = session.size();
        let now = Instant::now();
        let may_rescan = self.should_rescan_output(now);
        let query = &self.bar.query;
        let mut resized = false;
        let search = match &mut self.search {
            Some(search) if search.query == *query && search.options == self.options => {
                resized = search.rows != rows;
                if !resized {
                    if search.generation == generation {
                        return;
                    }
                    if let Err(remaining) = may_rescan {
                        ctx.request_repaint_after(remaining);
                        return;
                    }
                }
                search.generation = generation;
                search.rows = rows;
                search
            }
            other => {
                self.matches.clear();
                other.insert(Search {
                    query: query.clone(),
                    options: self.options,
                    pattern: FindPattern::new(query, self.options),
                    generation,
                    rows,
                })
            }
        };
        let previous = self.matches.get(self.current).copied();
        self.matches = match &search.pattern {
            Ok(pattern) if !query.is_empty() => session.find_matches(pattern),
            _ => Vec::new(),
        };
        self.current = anchor_find_match_index(previous, &self.matches);
        // Opening the bar scrolls nothing.
        let just_opened = self.last_scan_at.replace(now).is_none();
        if resized && !just_opened {
            self.reveal_current(ctx, session);
        }
    }

    /// The highlights to draw over the terminal, while the bar is open.
    pub(super) fn overlay(&self) -> Option<TerminalFindOverlay<'_>> {
        self.is_open().then(|| TerminalFindOverlay {
            matches: &self.matches,
            active_match: (!self.matches.is_empty()).then_some(self.current),
        })
    }

    /// Draws the find bar called `id` over `session`, which was just drawn in `pane`, and does what
    /// the user did in it.
    pub(super) fn show_bar(
        &mut self,
        ctx: &egui::Context,
        id: egui::Id,
        pane: Rect,
        session: &mut TerminalSession,
    ) -> ShownBar {
        if !self.is_open() {
            return ShownBar {
                closed: false,
                below: pane,
            };
        }
        let covered = self.covered_rows(ctx);
        let current = self.matches.get(self.current);
        let at_bottom = current.is_some_and(|current| !session.can_clear(current, covered));
        let invalid = matches!(&self.search, Some(search) if search.pattern.is_err());
        let shown = FindBar {
            id,
            hint: "Find in terminal",
            pane,
            count: if invalid {
                FindCount::InvalidPattern
            } else {
                FindCount::Matches {
                    current: self.current,
                    total: self.matches.len(),
                }
            },
            options: &mut [
                FindOption::regex(&mut self.options.regex),
                FindOption::case_sensitive(&mut self.options.case_sensitive),
                FindOption::whole_word(&mut self.options.whole_word),
            ],
            replace: false,
            at_bottom,
        }
        .show(ctx, &mut self.bar);
        if shown.changed {
            self.refresh(ctx, session);
            self.reveal_current(ctx, session);
        }
        if let Some(forward) = shown.step {
            self.step(ctx, session, forward);
        }
        if shown.close {
            self.bar.close();
        }
        if shown.changed || shown.step.is_some() || shown.close {
            // The terminal is drawn already.
            ctx.request_repaint();
        }
        let below = match shown.rect {
            Some(bar) if !at_bottom => pane.with_min_y(bar.bottom()),
            _ => pane,
        };
        ShownBar {
            closed: shown.close,
            below,
        }
    }
}

/// Takes Cmd/Ctrl+F out of the input. Whether it was pressed.
pub(super) fn take_find_key(input: &mut egui::InputState) -> bool {
    input.modifiers.matches_exact(Modifiers::COMMAND)
        && input.consume_key(Modifiers::COMMAND, Key::F)
}

/// Takes Cmd/Ctrl+G or F3 out of the input, or either with Shift: whether to step to the next
/// match (`true`) or the previous one.
pub(super) fn take_step_key(input: &mut egui::InputState) -> Option<bool> {
    let keys = [
        (Modifiers::COMMAND, Key::G, true),
        (Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::G, false),
        (Modifiers::NONE, Key::F3, true),
        (Modifiers::SHIFT, Key::F3, false),
    ];
    keys.into_iter().find_map(|(modifiers, key, forward)| {
        let pressed = input.modifiers.matches_exact(modifiers) && input.consume_key(modifiers, key);
        pressed.then_some(forward)
    })
}

/// Takes Escape out of the input. Whether it was pressed.
pub(super) fn take_escape_key(input: &mut egui::InputState) -> bool {
    input.consume_key(Modifiers::NONE, Key::Escape)
}

/// Where the match that was current is in the new matches: its place, or the closest one to it by
/// row, then column, when it is gone. Without one it is the newest, closest to the prompt.
fn anchor_find_match_index(
    previous: Option<TerminalFindMatch>,
    new_matches: &[TerminalFindMatch],
) -> usize {
    let Some(anchor) = previous else {
        return new_matches.len().saturating_sub(1);
    };
    let distance = |index: usize| {
        let (row, col) = new_matches[index].start;
        (row.abs_diff(anchor.start.0), col.abs_diff(anchor.start.1))
    };
    let next = new_matches.partition_point(|found| found.start < anchor.start);
    let around = next.saturating_sub(1)..(next + 1).min(new_matches.len());
    around.min_by_key(|&index| distance(index)).unwrap_or(0)
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A match at column `col` of row `row`.
    fn fm(row: i64, col: u16) -> TerminalFindMatch {
        TerminalFindMatch {
            start: (row, col),
            end: (row, col + 5),
        }
    }

    #[test]
    fn the_current_match_keeps_its_place_among_new_ones() {
        let anchor = Some(fm(5, 6));
        let rescanned = [fm(0, 0), fm(3, 6), fm(5, 6), fm(5, 21), fm(8, 6)];
        assert_eq!(anchor_find_match_index(anchor, &rescanned), 2);
        assert_eq!(anchor_find_match_index(None, &rescanned), 4, "the newest");

        // Gone, so the closest one by row, then by column.
        let without = [fm(0, 0), fm(6, 2), fm(13, 0)];
        assert_eq!(anchor_find_match_index(anchor, &without), 1);
        let same_row = [fm(5, 0), fm(5, 8), fm(5, 20)];
        assert_eq!(anchor_find_match_index(anchor, &same_row), 1);
        assert_eq!(anchor_find_match_index(anchor, &[fm(9, 0)]), 0);
        assert_eq!(anchor_find_match_index(anchor, &[fm(1, 0)]), 0);

        assert_eq!(anchor_find_match_index(anchor, &[]), 0);
        assert_eq!(anchor_find_match_index(None, &[]), 0);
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
