# 04: Running dot

**What to build:** a terminal tab shows when a program runs in it.

**Blocked by:** none

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Running dot". Decision Q6.

## Acceptance

- [x] The dot shows while a program runs, also in a background tab, and goes when the program ends.
- [x] It looks different from every chat status glyph, and its hover text says what it means.
- [ ] On Windows an ordinary terminal has no dot, while a terminal started by an agent has one.
- [x] The tab's accessible name says that a program is running.

## Notes

- `titled_tab` and `PageMarks` in `src/app/tab_strip.rs`; `has_foreground_job` in `src/terminal.rs`; the panel's rule is in `render_terminal_header`.
- A program that starts or ends silently must still update the dot of a tab that is not drawn, without repainting all the time.

## Comments

- The dot sits on the terminal icon's top right, smaller than a chat's glyph and in the accent colour. The tab keeps its width when a program starts or ends.
- A tab running a program is announced as "<title>, program running". Tests that look such a tab up by its exact title need the new name.
- Each ordinary shell is checked twice a second for a program that started or ended without printing (`watch_jobs` in `src/terminal.rs`). Only a change repaints. The panel's dot gains from it too.
- The Windows box is open because nothing here ran on Windows. The rule is the panel's, now `TerminalSession::shows_running`. `an_ordinary_terminal_at_its_prompt_has_no_dot_on_any_platform` and `an_agents_terminal_shows_the_dot_until_its_command_ends_on_every_platform` check it in CI's `windows-check`.
- In an SSH worktree the dot never shows for an ordinary terminal: only `ssh` runs on this machine. The panel had the same limit.
- Found, not changed: on macOS, dropping an ordinary terminal's session leaves its shell alive, also before this ticket. The reader thread keeps its own handles on the pty, so closing the tab doesn't hang up the shell. This matters to tickets 03 and 07.
