use super::*;

/// A parser of `rows` × `cols` with 5000 rows of scrollback, as terminals have, fed `output`.
fn terminal(rows: u16, cols: u16, output: &[u8]) -> vt100::Parser {
    let mut parser = vt100::Parser::new(rows, cols, 5000);
    parser.process(output);
    parser
}

/// What `f` reads from each row of `screen`, the oldest scrollback row first, down to the last
/// row with anything on it. Leaves the view at the bottom.
fn each_row<T>(screen: &mut vt100::Screen, f: impl Fn(&vt100::Screen, u16) -> T) -> Vec<T> {
    let (rows, _) = screen.size();
    screen.set_scrollback(usize::MAX);
    let mut next = -(screen.scrollback() as i64);
    let mut found = Vec::new();
    while next < i64::from(rows) {
        screen.set_scrollback(usize::try_from(-next).unwrap_or(0));
        let offset = screen.scrollback() as i64;
        for row in 0..rows {
            if i64::from(row) - offset >= next {
                let text = screen.rows(0, screen.size().1).nth(usize::from(row));
                found.push((text.unwrap_or_default(), f(screen, row)));
                next = i64::from(row) - offset + 1;
            }
        }
    }
    screen.set_scrollback(0);
    while found.last().is_some_and(|(text, _)| text.trim().is_empty()) {
        found.pop();
    }
    found.into_iter().map(|(_, value)| value).collect()
}

/// Each row's text, trailing blanks trimmed.
fn text(screen: &mut vt100::Screen) -> Vec<String> {
    each_row(screen, |screen, row| {
        let text = screen.rows(0, screen.size().1).nth(usize::from(row));
        text.unwrap_or_default().trim_end().to_owned()
    })
}

/// Each row's cells with their colours and attributes, and whether the row wraps.
#[allow(clippy::type_complexity)]
fn cells(
    screen: &mut vt100::Screen,
) -> Vec<(Vec<(String, vt100::Color, vt100::Color, bool, bool)>, bool)> {
    each_row(screen, |screen, row| {
        let cells = (0..screen.size().1)
            .filter_map(|col| screen.cell(row, col))
            .map(|c| {
                let contents = c.contents().to_owned();
                (contents, c.fgcolor(), c.bgcolor(), c.bold(), c.underline())
            })
            .collect();
        (cells, screen.row_wrapped(row))
    })
}

fn row(n: usize) -> String {
    format!("row {n:05} {}", "x".repeat(190))
}

#[test]
fn keeps_the_newest_rows_that_fit_in_512_kb_cut_between_whole_rows() {
    // 6000 bold red rows, each as wide as the terminal: more than its 5000 rows of scrollback,
    // and about twice 512 KB.
    let mut output = Vec::new();
    for n in 0..6000 {
        output.extend_from_slice(format!("\x1b[1;31m{}\r\n", row(n)).as_bytes());
    }
    let mut parser = terminal(24, 200, &output);

    let kept = capture(parser.screen_mut(), MAX_BYTES);
    let everything = capture(parser.screen_mut(), usize::MAX);

    assert!(kept.len() <= MAX_BYTES, "{} bytes", kept.len());
    assert!(kept.len() > MAX_BYTES - 1024, "{} bytes", kept.len());
    // The cut is a row boundary of the whole capture, and one more row would not fit.
    let cut = everything.len() - kept.len();
    assert!(everything.ends_with(&kept));
    assert_eq!(&everything[cut - 2..cut], b"\r\n", "cut between rows");
    let row_before = everything[..cut - 2]
        .windows(2)
        .rposition(|w| w == b"\r\n")
        .unwrap()
        + 2;
    assert!(everything.len() - row_before > MAX_BYTES);
    // It starts with an attribute reset: a parser left underlined shows the first row as it was.
    assert!(kept.starts_with(b"\x1b[m"));
    let mut copy = terminal(24, 200, b"\x1b[4m");
    copy.process(&kept);
    let rows = text(copy.screen_mut());
    let first: usize = rows[0][4..9].parse().unwrap();
    assert_eq!(rows[0], row(first), "a whole row");
    assert_eq!(rows.last().unwrap(), &row(5999), "the newest rows");
    let expected: Vec<String> = (first..6000).map(row).collect();
    assert_eq!(rows, expected);
    let (first_row, _) = &cells(copy.screen_mut())[0];
    assert_eq!(
        first_row[0],
        (
            "r".to_owned(),
            vt100::Color::Idx(1),
            vt100::Color::Default,
            true,
            false
        ),
        "bold red, not underlined"
    );
}

#[test]
fn replaying_the_capture_shows_the_same_rows_colours_and_wrapped_lines() {
    let mut original = terminal(
        5,
        20,
        b"plain\r\n\x1b[32mgreen\x1b[m and \x1b[1mbold\x1b[m\r\n      indented\r\n\
          a long line that wraps past twenty columns, twice\r\n\
          \x1b[44m  on blue \x1b[K\x1b[m\r\n$ ",
    );
    // The user had scrolled up.
    original.screen_mut().set_scrollback(2);

    let bytes = capture(original.screen_mut(), MAX_BYTES);

    assert_eq!(original.screen().scrollback(), 2, "the view stays put");
    let mut copy = terminal(5, 20, &bytes);
    assert_eq!(text(copy.screen_mut()), text(original.screen_mut()));
    assert_eq!(cells(copy.screen_mut()), cells(original.screen_mut()));
    assert_eq!(
        copy.screen().cursor_position(),
        original.screen().cursor_position()
    );
}

#[test]
fn a_restored_terminal_shows_its_output_then_a_dim_separator_then_the_new_shell() {
    // The rows below the prompt are blank, and left out.
    let mut before = terminal(24, 80, b"one\r\ntwo\r\n$ ");
    let saved = capture(before.screen_mut(), MAX_BYTES);

    let mut after = terminal(24, 80, &restored(&saved));
    after.process(b"new prompt");

    assert_eq!(
        text(after.screen_mut()),
        ["one", "two", "$", "— restored —", "new prompt"]
    );
    assert!(after.screen().cell(3, 0).unwrap().dim());
    assert!(!after.screen().cell(4, 0).unwrap().dim(), "the shell's own");
}

#[test]
fn a_terminal_with_nothing_saved_gets_no_separator() {
    let mut blank = terminal(24, 80, b"");

    let saved = capture(blank.screen_mut(), MAX_BYTES);

    assert!(saved.is_empty());
    assert!(restored(&saved).is_empty());
}

#[test]
fn a_restarted_terminal_shows_its_output_then_a_dim_separator_then_the_new_shell() {
    let mut before = terminal(24, 80, b"\x1b[31merror\r\n$ exit\r\n");
    let earlier = capture(before.screen_mut(), MAX_BYTES);

    let mut after = terminal(24, 80, &restarted(&earlier));
    after.process(b"new prompt");

    assert_eq!(
        text(after.screen_mut()),
        ["error", "$ exit", "— restarted —", "new prompt"]
    );
    let cell = |row| after.screen().cell(row, 0).unwrap();
    assert_eq!(cell(0).fgcolor(), vt100::Color::Idx(1));
    assert!(cell(2).dim());
    assert!(!cell(3).dim(), "the shell's own");
    assert!(restarted(b"").is_empty(), "nothing to set apart");
}
