# 03: Restart a terminal tab

**What to build:** the user can restart a terminal tab's shell without losing the tab or its output.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Restart". Decisions Q5, Q14, Q15.

## Acceptance

- [x] "Restart Shell" in the tab's menu starts a fresh shell in the tab's directory. The place, pin and name stay.
- [x] With a program running it asks first, and cancelling leaves the program running.
- [x] Earlier output stays above a dim "— restarted —" line, and is saved at quit like the rest.
- [x] A tab whose shell has exited, or could not start, shows a "Restart" button.
- [ ] On Windows a restarted terminal uses the shell now chosen in Settings.

## Notes

- `start_terminal_tab_shell`, `TerminalSession::spawn_showing` and `capture_scrollback`; `restored` in `src/terminal/scrollback.rs` writes the "— restored —" line.
- Closing asks through `ConfirmAction::CloseTabs` in `src/app/confirm.rs`.

## Comments

- Fixed here, in its own commit: on Unix, dropping an ordinary terminal's session left its shell and program running, because the reader thread kept handles on the pty. Now the pty really closes and the system hangs up the shell and the foreground program, as when a terminal window closes. This goes for a restart, a closed tab and the panel. oxi signals no pid itself. A program that ignores the hangup survives, as it would there. Agents' commands are killed as before.
- On Windows the ConPTY is closed on a thread of its own, since that can wait for the program. Not run on Windows.
- The Windows box is open because nothing here ran on Windows. `a_restarted_terminal_uses_the_shell_chosen_in_settings_by_now` checks it in CI's `windows-check`. Choosing a shell still clears the panel's terminals (`src/app/settings_ui/terminal_panel.rs`); ticket 07 has that box.
- To check on Windows: whether the ConPTY's first output clears the lines above the separator. A tab restored after quitting would have the same problem.
- Out of a full-screen program, the output kept is what was there before it, not the program's screen. Quitting still saves the program's screen.
- The "Restart" button lies over the terminal's top right, so the output does not move when the shell exits.
- If no new shell can be started, the old one keeps running and the tab says why, with a "Restart" button.
- "Restart Shell" is disabled on a tab whose shell has not started, and absent on an agent's terminal, which has no "Restart" button either (ticket 05 needs this).
- An open search starts over at the newest match in the fresh shell.
