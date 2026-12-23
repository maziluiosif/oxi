# 03: Restart a terminal tab

**What to build:** the user can restart a terminal tab's shell without losing the tab or its output.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Restart". Decisions Q5, Q14, Q15.

## Acceptance

- [ ] "Restart Shell" in the tab's menu starts a fresh shell in the tab's directory. The place, pin and name stay.
- [ ] With a program running it asks first, and cancelling leaves the program running.
- [ ] Earlier output stays above a dim "— restarted —" line, and is saved at quit like the rest.
- [ ] A tab whose shell has exited, or could not start, shows a "Restart" button.
- [ ] On Windows a restarted terminal uses the shell now chosen in Settings.

## Notes

- `start_terminal_tab_shell`, `TerminalSession::spawn_showing` and `capture_scrollback`; `restored` in `src/terminal/scrollback.rs` writes the "— restored —" line.
- Closing asks through `ConfirmAction::CloseTabs` in `src/app/confirm.rs`.

## Comments
