//! Find in a terminal's output: what matches where, how far to scroll to a match, and its
//! highlight.

use std::ops::Range;

use eframe::egui::{self, Rect, Stroke};

use super::TerminalSession;
use crate::text_find::FindPattern;
use crate::theme;

/// One match, from its first cell to the one after its last, as (row, column). Rows count from the
/// first one the terminal had, so a match keeps its place as new output moves it up. A match in
/// wrapped rows ends below where it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalFindMatch {
    pub start: (i64, u16),
    pub end: (i64, u16),
}

/// The matches to highlight.
pub struct TerminalFindOverlay<'a> {
    /// In order.
    pub matches: &'a [TerminalFindMatch],
    pub active_match: Option<usize>,
}

impl TerminalFindOverlay<'_> {
    /// Paints the highlights on `screen`, drawn from `origin` on in cells of `cell`. Its rows start
    /// at `top`, wherever the view is.
    pub(super) fn paint(
        &self,
        painter: &egui::Painter,
        screen: &vt100::Screen,
        top: i64,
        origin: egui::Pos2,
        cell: egui::Vec2,
    ) {
        let subtle_fill = theme::c_accent().linear_multiply(0.22);
        let active_fill = theme::c_accent().linear_multiply(0.48);
        let active_stroke = Stroke::new(1.0, theme::c_accent());
        let (rows, cols) = screen.size();
        let bottom = top + i64::from(rows);
        let first = self.matches.partition_point(|found| found.end.0 < top);
        let on_screen = |found: &&TerminalFindMatch| found.start.0 < bottom;
        let shown = self.matches[first..].iter().take_while(on_screen);
        for (index, found) in shown.enumerate() {
            for row in found.start.0.max(top)..=found.end.0.min(bottom - 1) {
                let y = (row - top) as u16;
                let from = if row == found.start.0 {
                    found.start.1
                } else {
                    0
                };
                let to = if row == found.end.0 {
                    found.end.1.min(cols)
                } else {
                    // Up to the end of the row, which may be from when the terminal was narrower.
                    let cells = (0..cols).take_while(|&col| screen.cell(y, col).is_some());
                    cells.count() as u16
                };
                if from >= to {
                    continue;
                }
                let at =
                    |col: u16, y: u16| origin + egui::vec2(f32::from(col), f32::from(y)) * cell;
                let rect = Rect::from_min_max(at(from, y), at(to, y + 1));
                if self.active_match == Some(first + index) {
                    painter.rect_filled(rect, 2.0, active_fill);
                    painter.rect_stroke(rect, 2.0, active_stroke, egui::StrokeKind::Inside);
                } else {
                    painter.rect_filled(rect, 2.0, subtle_fill);
                }
            }
        }
    }
}

impl TerminalSession {
    /// Every match in the scrollback and on the screen, oldest first.
    pub(crate) fn find_matches(&self, pattern: &FindPattern) -> Vec<TerminalFindMatch> {
        let Ok(mut parser) = self.parser.lock() else {
            return Vec::new();
        };
        let top = parser.callbacks().scrolled_rows as i64;
        scan(parser.screen_mut(), top, pattern)
    }

    /// Scrolls to `found`, unless it shows already below the top `covered` rows. When it
    /// [can't](Self::can_clear) get there, they don't count. Whether the view moved.
    pub(crate) fn scroll_to_match(&mut self, found: &TerminalFindMatch, covered: u16) -> bool {
        let covered = if self.can_clear(found, covered) {
            covered
        } else {
            0
        };
        self.apply_view(true);
        let Ok(mut parser) = self.parser.lock() else {
            return false;
        };
        self.applied_at = parser.callbacks().scrolled_rows;
        let top = self.applied_at as i64;
        let screen = parser.screen_mut();
        let rows = (found.start.0 - top, found.end.0 - top);
        let history = history(screen);
        let (height, _) = screen.size();
        let view = self.scroll_offset;
        self.scroll_offset = offset_showing(rows, height, covered, history, view);
        screen.set_scrollback(self.scroll_offset);
        self.scroll_offset != view
    }

    /// Whether `found` can scroll clear of the top `covered` rows: a match in the first rows of
    /// all can't.
    pub(crate) fn can_clear(&self, found: &TerminalFindMatch, covered: u16) -> bool {
        let Ok(mut parser) = self.parser.lock() else {
            return true;
        };
        let top = parser.callbacks().scrolled_rows as i64;
        let oldest = top - history(parser.screen_mut()) as i64;
        found.start.0 - oldest >= i64::from(covered)
    }
}

/// How many rows are in the scrollback of `screen`.
fn history(screen: &mut vt100::Screen) -> usize {
    let view = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    let history = screen.scrollback();
    screen.set_scrollback(view);
    history
}

/// Every match in the scrollback and on the screen, oldest first. `top` is the screen's first row.
fn scan(screen: &mut vt100::Screen, top: i64, pattern: &FindPattern) -> Vec<TerminalFindMatch> {
    let view = screen.scrollback();
    let output = Output::read(screen);
    let oldest = top - output.history as i64;
    let (_, cols) = screen.size();
    let mut cells = Cells::default();
    let mut matches = Vec::new();
    for line in &output.lines {
        for found in pattern.matches(&output.text[line.clone()]) {
            let (row, first) = cells.at(screen, &output, line.start + found.start);
            let start = (oldest + row as i64, first.start);
            let (row, last) = cells.at(screen, &output, line.start + found.end - 1);
            let end = (oldest + row as i64, last.end);
            // Rows in the scrollback keep the width they had: this may be past the edge.
            if start.0 < end.0 || start.1 < cols {
                matches.push(TerminalFindMatch { start, end });
            }
        }
    }
    screen.set_scrollback(view);
    matches
}

/// The scrollback offset that shows the rows `first` to `last` below the top `covered` of the
/// `rows` on the screen, as far as the `history` in the scrollback goes. It is `view`, the current
/// one, if they show there already; else it centres them. The screen's first row is 0, unscrolled.
fn offset_showing(
    (first, last): (i64, i64),
    rows: u16,
    covered: u16,
    history: usize,
    view: usize,
) -> usize {
    let (rows, covered) = (i64::from(rows), i64::from(covered));
    let view = view.min(history);
    if first + view as i64 >= covered && last + (view as i64) < rows {
        return view;
    }
    // The row for `first`: all of the match shows if it fits, else its start.
    let height = last - first + 1;
    let row = (rows / 2).min(rows - height).max(covered);
    (row - first).clamp(0, history as i64) as usize
}

/// The text of a terminal's rows, oldest first.
struct Output {
    text: String,
    /// Where each line is in `text`. The rows that the terminal wrapped are one line.
    lines: Vec<Range<usize>>,
    /// Where each row starts in `text`, and where the last one ends.
    starts: Vec<usize>,
    /// How many of the rows are in the scrollback.
    history: usize,
}

impl Output {
    /// Leaves the view of `screen` somewhere else.
    fn read(screen: &mut vt100::Screen) -> Self {
        screen.set_scrollback(usize::MAX);
        let history = screen.scrollback();
        let mut output = Self {
            text: String::new(),
            lines: Vec::new(),
            starts: vec![0],
            history,
        };
        let all = history + usize::from(screen.size().0);
        while output.rows() < all {
            // A screenful at a time. The last one starts with rows that are read already.
            let first = output.rows().min(history);
            screen.set_scrollback(history - first);
            let unread = output.rows() - first;
            for (row, text) in screen.rows(0, u16::MAX).enumerate().skip(unread) {
                output.text.push_str(&text);
                output.starts.push(output.text.len());
                if !screen.row_wrapped(row as u16) {
                    output.end_line();
                }
            }
        }
        output.end_line();
        output
    }

    fn end_line(&mut self) {
        let start = self.lines.last().map_or(0, |line| line.end);
        self.lines.push(start..self.text.len());
    }

    /// The row that the byte at `at` is in.
    fn row_of(&self, at: usize) -> usize {
        self.starts.partition_point(|&start| start <= at) - 1
    }

    fn rows(&self) -> usize {
        self.starts.len() - 1
    }
}

/// The cells of the row looked at last. Matches come in order, so one row serves several.
#[derive(Default)]
struct Cells {
    row: Option<usize>,
    /// The columns that each byte of the row's text is in. Empty when each is in one of its own.
    columns: Vec<Range<u16>>,
}

impl Cells {
    /// The row that the byte at `at` of the text is in, and its columns.
    fn at(
        &mut self,
        screen: &mut vt100::Screen,
        output: &Output,
        at: usize,
    ) -> (usize, Range<u16>) {
        let row = output.row_of(at);
        let start = output.starts[row];
        if self.row != Some(row) {
            self.row = Some(row);
            self.columns.clear();
            if !output.text[start..output.starts[row + 1]].is_ascii() {
                self.read(screen, row, output.history);
            }
        }
        let at = at - start;
        let columns = self.columns.get(at).cloned();
        (row, columns.unwrap_or(at as u16..at as u16 + 1))
    }

    fn read(&mut self, screen: &mut vt100::Screen, row: usize, history: usize) {
        let first = row.min(history);
        screen.set_scrollback(history - first);
        let row = (row - first) as u16;
        let mut col = 0;
        while let Some(cell) = screen.cell(row, col) {
            let next = col + if cell.is_wide() { 2 } else { 1 };
            // An empty cell is a space in the text.
            let bytes = cell.contents().len().max(1);
            self.columns.extend(std::iter::repeat_n(col..next, bytes));
            col = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_find::FindOptions;

    const REGEX: FindOptions = FindOptions {
        regex: true,
        case_sensitive: false,
        whole_word: false,
    };
    const LITERAL: FindOptions = FindOptions {
        regex: false,
        ..REGEX
    };

    /// A terminal of `rows` by `cols` that has printed `text`, and the row its screen starts at.
    fn printed(rows: u16, cols: u16, text: &str) -> (vt100::Parser, i64) {
        let mut parser = vt100::Parser::new(rows, cols, 100);
        parser.process(text.as_bytes());
        parser.screen_mut().set_scrollback(usize::MAX);
        let top = parser.screen().scrollback() as i64;
        parser.screen_mut().set_scrollback(0);
        (parser, top)
    }

    /// Where `query` is in `text`, printed on 4 rows of `cols` columns: the first cell and the one
    /// after the last.
    fn found(cols: u16, text: &str, query: &str, options: FindOptions) -> Vec<[(i64, u16); 2]> {
        let (mut parser, top) = printed(4, cols, text);
        let pattern = FindPattern::new(query, options).unwrap();
        let matches = scan(parser.screen_mut(), top, &pattern);
        matches
            .iter()
            .map(|found| [found.start, found.end])
            .collect()
    }

    #[test]
    fn the_scrollback_and_the_screen_are_searched_and_the_view_stays() {
        let (mut parser, top) = printed(
            4,
            30,
            "line1 Error: boom\r\nline2 ok\r\nline3 ERROR here and error!\r\nline4 ok\r\nline5 ok\r\n\
             line6 error tail",
        );
        parser.screen_mut().set_scrollback(1);
        let pattern = FindPattern::new("ERROR", LITERAL).unwrap();
        let matches = scan(parser.screen_mut(), top, &pattern);
        assert_eq!(parser.screen().scrollback(), 1);
        let at = |row, from, to| TerminalFindMatch {
            start: (row, from),
            end: (row, to),
        };
        assert_eq!(
            matches,
            [at(0, 6, 11), at(2, 6, 11), at(2, 21, 26), at(5, 6, 11)]
        );
    }

    #[test]
    fn wrapped_rows_are_searched_as_one_line_and_no_match_crosses_a_line_break() {
        // "see /usr/l", "ocal/share", "/doc", "0123456789", "end", "last"
        let text = "see /usr/local/share/doc\r\n0123456789\r\nend\r\nlast";
        let found = |query, options| found(10, text, query, options);
        assert_eq!(found("usr/local/share/doc", LITERAL), [[(0, 5), (2, 4)]]);
        assert_eq!(found("local", LITERAL), [[(0, 9), (1, 4)]]);
        // Up to the edge, and from it.
        assert_eq!(found("/usr/l", LITERAL), [[(0, 4), (0, 10)]]);
        assert_eq!(found("ocal", LITERAL), [[(1, 0), (1, 4)]]);
        assert_eq!(found(r"^see .*doc$", REGEX), [[(0, 0), (2, 4)]]);
        let whole_word = FindOptions {
            whole_word: true,
            ..LITERAL
        };
        assert_eq!(found("local", whole_word), [[(0, 9), (1, 4)]]);
        assert!(found("ocal", whole_word).is_empty());

        // A line as wide as the terminal doesn't wrap.
        for crossing in [r"doc\s*0", r"789\s*end", "789[^x]", r"end\nlast"] {
            assert!(found(crossing, REGEX).is_empty(), "{crossing}");
        }
        assert!(found("789end", LITERAL).is_empty());
        assert_eq!(found("^end$", REGEX), [[(4, 0), (4, 3)]]);
    }

    #[test]
    fn a_line_longer_than_the_screen_is_still_one_line() {
        let text = format!("{}needle{}", "a".repeat(5 * 10 + 7), "b".repeat(9 * 10));
        let found = |query| found(10, &text, query, REGEX);
        assert_eq!(found("needle"), [[(5, 7), (6, 3)]]);
        assert_eq!(found("^a+needleb+$"), [[(0, 0), (15, 3)]]);
    }

    #[test]
    fn a_match_covers_the_cells_of_wide_combining_and_missing_characters() {
        let found = |cols, text, query| found(cols, text, query, LITERAL);
        // Two cells for each of these.
        assert_eq!(found(20, "a日本語 error", "本語"), [[(0, 3), (0, 7)]]);
        assert_eq!(found(20, "a日本語 error", "error"), [[(0, 8), (0, 13)]]);
        // "日本語日本", "語 ok"
        let wrapped = "日本語日本語 ok";
        assert_eq!(found(10, wrapped, "本語 ok"), [[(0, 8), (1, 5)]]);
        assert_eq!(found(10, wrapped, "ok"), [[(1, 3), (1, 5)]]);
        // An accent of its own is in the cell of its letter.
        assert_eq!(found(20, "cafe\u{301} noir", "noir"), [[(0, 5), (0, 9)]]);
        // Cells that nothing was printed in read as spaces.
        assert_eq!(found(20, "a\x1b[8Gbé c", "a      b"), [[(0, 0), (0, 8)]]);
        assert_eq!(found(20, "a\x1b[8Gbé c", "c"), [[(0, 10), (0, 11)]]);
    }

    #[test]
    fn what_a_narrower_terminal_cut_off_is_not_found_nor_joined_over() {
        let (mut parser, _) = printed(2, 10, "0123456789wrapped\r\nend\r\nlast\r\n");
        parser.screen_mut().set_size(2, 5);
        let found = |parser: &mut vt100::Parser, query| {
            let pattern = FindPattern::new(query, LITERAL).unwrap();
            let matches = scan(parser.screen_mut(), 3, &pattern);
            matches
                .iter()
                .map(|found| [found.start, found.end])
                .collect::<Vec<_>>()
        };
        assert_eq!(found(&mut parser, "234"), [[(0, 2), (0, 5)]]);
        assert!(found(&mut parser, "678").is_empty());
        assert!(found(&mut parser, "4wrap").is_empty());
        assert_eq!(found(&mut parser, "9wrap"), [[(0, 9), (1, 4)]]);
    }

    #[test]
    fn a_match_off_the_screen_or_covered_is_centred_and_another_stays() {
        // On a 24-row screen with 100 rows of scrollback.
        let offset =
            |first, last, covered, view| offset_showing((first, last), 24, covered, 100, view);
        assert_eq!(offset(5, 5, 0, 0), 0, "shows already");
        assert_eq!(offset(-50, -50, 0, 0), 62, "to row 12 of the screen");
        assert_eq!(offset(-45, -45, 0, 62), 62, "shows there");
        assert_eq!(offset(-100, -100, 0, 0), 100, "no further than the oldest");
        assert_eq!(offset(22, 22, 0, 80), 0, "nor than the newest");

        // The top four rows are covered.
        assert_eq!(offset(4, 4, 4, 0), 0);
        assert_eq!(offset(3, 3, 4, 0), 9);
        assert_eq!(offset(-58, -58, 4, 62), 62);
        assert_eq!(offset(-59, -59, 4, 62), 71);
        assert_eq!(offset(-97, -97, 4, 0), 100, "as far as it goes");

        // All of a match over several rows, if it fits, else its start.
        assert_eq!(offset(-50, -48, 4, 62), 62);
        assert_eq!(offset(-39, -38, 4, 62), 51);
        assert_eq!(offset(-50, -33, 4, 0), 56, "rows 6 to 23");
        assert_eq!(offset(-50, 10, 4, 0), 54);
    }
}
