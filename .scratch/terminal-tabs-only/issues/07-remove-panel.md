# 07: Remove the terminal panel

**What to build:** the panel, its settings and its code are gone.

**Blocked by:** 06

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "Removing the panel" and "Accepted losses". Decisions Q1, Q10, Q15, Q16.

## Acceptance

- [x] The panel, its state, parked terminals, split and settings are deleted, with no unused code left.
- [x] An existing settings file with `terminal_open` and `terminal_height` loads, and nothing opens in the panel's place.
- [x] Add to Chat works from terminal tabs as before; its panel surface and focus handling are gone.
- [ ] On Windows, choosing a shell in Settings stops no terminal.
- [x] Distraction Free leaves terminal tabs alone, and Escape works in the editor and chat as it did with the panel closed.
- [x] Panel tests whose behaviour survives now test the tabs. The demo recordings use tabs and still compile.
- [x] `.scratch/tab-layout/spec.md` (Q11, Q20, story 97, the key table, the terminal section) and its code map, and `.scratch/add-to-chat/spec.md`, say that the panel is gone and point here.

## Notes

- Move `terminal_content`, `RECENT_OUTPUT_LINES`, the find code and `save_settings_quietly` out of `src/app/terminal_panel.rs` first.
- Users: `src/app/{mod,state,eframe_app,focus_mode,status_bar,sessions,agent_handlers,demo_recording}.rs`, `src/app/settings_ui/terminal_panel.rs`, `src/settings/app_settings/`, `KeyFocus::TerminalPanel`, `FocusBack::TerminalPanel`, `Surface::TerminalPanel`.
- The demo recordings are `#[ignore]`d: update them, but do not run them.

## Comments

- The Windows box is open because nothing here ran on Windows, and there is no Windows target on this machine to compile for. Choosing a shell in Settings now only saves the choice, and the hint says "For new and restarted terminals. The open ones keep theirs."
- **Settings:** `terminal_open` and `terminal_height` are listed in `NOT_SAVED` (`src/settings/app_settings/persistence.rs`), so a file that has them loads, and they are dropped the next time it is saved. Otherwise oxi would keep them for good, as it does with settings it doesn't know.
- **Gone with the panel**, as only it used them: an ordinary terminal's own custom name (a tab's name is in the layout), `TerminalUiResponse::interacted`, and committing on blur in `inline_rename_field`.
- With the panel gone, Esc closing the chat picker gives the keys back to the widget that had them, else to the view in front. There is no special case for terminals any more.
- `src/app/settings_ui/terminal_panel.rs` stays. It is the terminal section of Settings, named like the files beside it.
- **The demo recordings** compile with tabs. They were not run.
- **The Tauri frontend** (`frontends/tauri`) has a terminal panel of its own, with "Toggle Terminal", ⌘J and Ctrl+`. It is a separate app and was left alone.

### Tests never start the user's login shell

- In test builds, `local_shell()` in `src/terminal.rs` starts `/bin/sh` without the user's startup files or history. Every ordinary terminal goes through it, so new tests get it by default. On Windows, PowerShell gets `-NoProfile` and WSL runs `/bin/sh`; that part has not been compiled here.
- So a test can't leave pyenv's lock behind any more, and `restart_shell_starts_a_fresh_one_in_the_tabs_directory_below_the_earlier_output` no longer waits for it.
