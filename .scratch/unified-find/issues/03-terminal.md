# 03: The terminal's find

**What to build:** the terminal uses the shared bar, with options, and finds text across wrapped rows.

**Blocked by:** 01

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "Terminal", "Options", "Matches are never hidden by the bar". Decisions Q2, Q4, Q10, Q12.

## Acceptance

- [ ] The bar floats over the grid. Opening and closing it doesn't resize the terminal.
- [ ] Regex, case and whole word work through the shared matching engine, which no longer lives in the file explorer.
- [ ] Text that wraps over two or more rows is found once and highlighted on each. A match never crosses a real line break. Wide characters highlight correctly.
- [ ] Stepping scrolls the match clear of the bar. For a match at the top of the scrollback that can't, the bar is at the bottom right while it is current.
- [ ] The restart note sits below the bar while the bar is at the top.
- [ ] A click or drag on the bar doesn't reach the terminal, also when a program handles the mouse.
- [ ] The current match stays put as output arrives, rescans stay at one every 250 ms, and Esc returns focus to the terminal.
- [ ] The old strip is gone.

## Notes

- `scan_screen_matches` in `src/terminal.rs` searches row by row, and `TerminalFindMatch` holds one row. `anchor_find_match_index` and the highlight drawing rely on that.
- vt100 knows which rows wrapped (`Screen::row_wrapped`). Check that it holds for scrollback rows too.
- Joined lines can be long: keep the scan of a full 5000-line scrollback about as fast as now.
