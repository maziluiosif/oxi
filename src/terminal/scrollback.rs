//! A terminal's output kept across a restart (spec "Terminal scrollback and hot exit").
//!
//! At quit, [`capture`] turns the emulator's scrollback and visible screen into bytes a new
//! parser can replay. A restored terminal replays them, then [`restored`]'s dim separator, before
//! its fresh shell writes anything.

/// The most bytes kept for one terminal.
pub(crate) const MAX_BYTES: usize = 512 * 1024;

/// Turns every attribute off.
const RESET: &[u8] = b"\x1b[m";

/// Ends a row that doesn't wrap into the next.
const NEWLINE: &[u8] = b"\r\n";

/// The newest rows of `screen`, scrollback first and then the visible screen, that fit in
/// `max_bytes`, as bytes for a new parser. Only whole rows are kept, and each starts with an
/// attribute reset. Blank rows at the bottom of the screen are left out. The user's place in
/// the scrollback is kept.
///
/// The emulator's formatted contents cover the visible screen only, so this walks the
/// scrollback one screenful at a time.
pub(crate) fn capture(screen: &mut vt100::Screen, max_bytes: usize) -> Vec<u8> {
    let rows = rows_oldest_first(screen);
    let end = rows
        .iter()
        .rposition(|row| !row.bytes.is_empty())
        .map_or(0, |last| last + 1);
    // Walk back from the newest row while the next older one still fits.
    let mut start = end;
    let mut size = 0;
    while start > 0 {
        // The row, and what joins it to the newer row kept after it.
        let joint = rows[start..end]
            .first()
            .map_or(0, |next| next.joint().len());
        let grown = size + RESET.len() + rows[start - 1].bytes.len() + joint;
        if grown > max_bytes {
            break;
        }
        size = grown;
        start -= 1;
    }
    let mut out = Vec::with_capacity(size);
    for (i, row) in rows[start..end].iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(row.joint());
        }
        out.extend_from_slice(RESET);
        out.extend_from_slice(&row.bytes);
    }
    out
}

/// One row of the screen as the emulator formats it.
struct Row {
    /// Formatted from default attributes, with relative cursor moves only.
    bytes: Vec<u8>,
    /// It continues the row above, which wrapped into it: the cursor waits at the end of the
    /// row above to wrap, instead of a newline.
    continues: bool,
}

impl Row {
    /// What goes between the row above and this one.
    fn joint(&self) -> &'static [u8] {
        if self.continues { b"" } else { NEWLINE }
    }
}

/// Every row of `screen`, the oldest scrollback row first.
fn rows_oldest_first(screen: &mut vt100::Screen) -> Vec<Row> {
    let (height, width) = screen.size();
    let mut found = Vec::new();
    if height == 0 || width == 0 {
        return found;
    }
    let view = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    // Rows are numbered from the top of the visible screen: scrollback rows are negative.
    let mut next = -(screen.scrollback() as i64);
    while next < i64::from(height) {
        screen.set_scrollback(usize::try_from(-next).unwrap_or(0));
        let offset = screen.scrollback() as i64;
        let before = next;
        // A screenful formats each row knowing whether the row above it wrapped. The top row
        // of a screenful doesn't know, so it is never joined to the row above.
        for (row, bytes) in (0..height).zip(screen.rows_formatted(0, width)) {
            if i64::from(row) - offset < next {
                continue;
            }
            let continues = row > 0 && screen.row_wrapped(row - 1);
            found.push(Row { bytes, continues });
            next = i64::from(row) - offset + 1;
        }
        if next == before {
            break;
        }
    }
    screen.set_scrollback(view);
    found
}

/// What a restored terminal shows before its new shell starts: the `saved` output, then a dim
/// "— restored —" line. Nothing when nothing was saved.
pub(crate) fn restored(saved: &[u8]) -> Vec<u8> {
    above_new_shell(saved, "restored")
}

/// [`restored`] for a shell that is restarted below its `earlier` output: the line says
/// "— restarted —".
pub(crate) fn restarted(earlier: &[u8]) -> Vec<u8> {
    above_new_shell(earlier, "restarted")
}

/// `output`, then a dim line saying `what` happened to the terminal. Nothing without output.
fn above_new_shell(output: &[u8], what: &str) -> Vec<u8> {
    if output.is_empty() {
        return Vec::new();
    }
    let mut out = output.to_vec();
    out.extend_from_slice(NEWLINE);
    out.extend_from_slice(RESET);
    out.extend_from_slice(format!("\x1b[2m— {what} —").as_bytes());
    out.extend_from_slice(RESET);
    out.extend_from_slice(NEWLINE);
    out
}

#[cfg(test)]
mod tests;
