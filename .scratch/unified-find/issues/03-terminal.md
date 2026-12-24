# 03: The terminal's find

**What to build:** the terminal uses the shared bar, with options, and finds text across wrapped rows.

**Blocked by:** 01

**Status:** resolved

**Spec:** `../spec.md`. Sections "Terminal", "Options", "Matches are never hidden by the bar". Decisions Q2, Q4, Q10, Q12.

## Acceptance

- [x] The bar floats over the grid. Opening and closing it doesn't resize the terminal.
- [x] Regex, case and whole word work through the shared matching engine, which no longer lives in the file explorer.
- [x] Text that wraps over two or more rows is found once and highlighted on each. A match never crosses a real line break. Wide characters highlight correctly.
- [x] Stepping scrolls the match clear of the bar. For a match at the top of the scrollback that can't, the bar is at the bottom right while it is current.
- [x] The restart note sits below the bar while the bar is at the top.
- [x] A click or drag on the bar doesn't reach the terminal, also when a program handles the mouse.
- [x] The current match stays put as output arrives, rescans stay at one every 250 ms, and Esc returns focus to the terminal.
- [x] The old strip is gone.

## Notes

- `scan_screen_matches` in `src/terminal.rs` searches row by row, and `TerminalFindMatch` holds one row. `anchor_find_match_index` and the highlight drawing rely on that.
- vt100 knows which rows wrapped (`Screen::row_wrapped`). Check that it holds for scrollback rows too.
- Joined lines can be long: keep the scan of a full 5000-line scrollback about as fast as now.

## Comments

The search is `src/terminal/find.rs` (what matches where, scrolling to a match, the highlights) and `src/app/terminal_find.rs` (the state and the shared bar). The matching engine is `src/text_find.rs`: `FindPattern` is a query compiled once for any number of texts, `find_matches` is as before for the editor and Find in Files.

`Screen::row_wrapped` holds for scrollback rows too, once the view is scrolled to them.

Scanning a full scrollback (5000 lines of about 100 characters, 50 × 200 cells, release build, median of 30): 8.2 ms before, 3.7 ms now. As one wrapped line: 11.2 ms before, 5.8 ms now. A one-letter query with 35,000 matches takes longer than before: 8.3 ms, now 10.8 ms.

Choices:

- A match's row counts from the first one the terminal had, so matches keep their place as output arrives. The highlights no longer drift between two scans.
- Opening the bar scrolls nothing, also when a selection becomes the query. A new query, a changed option and a step scroll.
- "The top" is by rows only: the bar goes to the bottom for a match in the first rows of all, also if the match is left of where the bar would be.
- ⌘F takes a selection that is one line over several rows, up to 1000 characters (it was 120). A cell nothing was printed in, as where a tab went over it, is now a space in the selection. That also changes Copy and Add to Chat, which left it out.
- ⌘G, ⇧⌘G and F3 step while the bar is open and the terminal is in front, wherever the keys are. A terminal never sent F3 to its program.
- A program that follows the mouse no longer sees the pointer over anything that covers the terminal, nor a drag that began outside it, like one on its scroll bar.
- The app tests of the terminal's find use a window without the status bar, which would ask for usage with real logins.

Gaps, all from vt100:

- It forgets which rows on the screen wrapped when the terminal's size changes. Text that wrapped before that is then found only within a row. Rows already in the scrollback keep it.
- It doesn't count a row as wrapped when a wide character didn't fit in its last column, so such a line is searched as two.

Changed by the review:

- While the bar is open, a terminal that is scrolled back stays on its rows as output arrives, with its selection. At the bottom it follows the output, and so it does with the bar closed, as before.
- After ⌘F on a selection, the first step goes to the current match if that isn't in view. It went past it.
- In a pane too narrow for the bar, Escape closes the search. The next one is the shell's.
- Enter in the frame that changes the query searches first, then steps.
