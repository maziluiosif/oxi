# 04: Running dot

**What to build:** a terminal tab shows when a program runs in it.

**Blocked by:** none

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Running dot". Decision Q6.

## Acceptance

- [ ] The dot shows while a program runs, also in a background tab, and goes when the program ends.
- [ ] It looks different from every chat status glyph, and its hover text says what it means.
- [ ] On Windows an ordinary terminal has no dot, while a terminal started by an agent has one.
- [ ] The tab's accessible name says that a program is running.

## Notes

- `titled_tab` and `PageMarks` in `src/app/tab_strip.rs`; `has_foreground_job` in `src/terminal.rs`; the panel's rule is in `render_terminal_header`.
- A program that starts or ends silently must still update the dot of a tab that is not drawn, without repainting all the time.

## Comments
