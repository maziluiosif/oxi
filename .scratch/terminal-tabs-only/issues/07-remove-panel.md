# 07: Remove the terminal panel

**What to build:** the panel, its settings and its code are gone.

**Blocked by:** 06

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "Removing the panel" and "Accepted losses". Decisions Q1, Q10, Q15, Q16.

## Acceptance

- [ ] The panel, its state, parked terminals, split and settings are deleted, with no unused code left.
- [ ] An existing settings file with `terminal_open` and `terminal_height` loads, and nothing opens in the panel's place.
- [ ] Add to Chat works from terminal tabs as before; its panel surface and focus handling are gone.
- [ ] On Windows, choosing a shell in Settings stops no terminal.
- [ ] Distraction Free leaves terminal tabs alone, and Escape works in the editor and chat as it did with the panel closed.
- [ ] Panel tests whose behaviour survives now test the tabs. The demo recordings use tabs and still compile.
- [ ] `.scratch/tab-layout/spec.md` (Q11, Q20, story 97, the key table, the terminal section) and its code map, and `.scratch/add-to-chat/spec.md`, say that the panel is gone and point here.

## Notes

- Move `terminal_content`, `RECENT_OUTPUT_LINES`, the find code and `save_settings_quietly` out of `src/app/terminal_panel.rs` first.
- Users: `src/app/{mod,state,eframe_app,focus_mode,status_bar,sessions,agent_handlers,demo_recording}.rs`, `src/app/settings_ui/terminal_panel.rs`, `src/settings/app_settings/`, `KeyFocus::TerminalPanel`, `FocusBack::TerminalPanel`, `Surface::TerminalPanel`.
- The demo recordings are `#[ignore]`d: update them, but do not run them.

## Comments
