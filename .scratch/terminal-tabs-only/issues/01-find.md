# 01: Find in a terminal tab

**What to build:** ⌘F / Ctrl+F searches a terminal tab's output with the panel's find bar.

**Blocked by:** none

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Find". Decision Q3.

## Acceptance

- [ ] ⌘F / Ctrl+F in a focused terminal tab opens the find bar inside that tab. The chat and editor find stay closed.
- [ ] Enter, Shift+Enter, ⌘G / ⌘⇧G (Ctrl+G / Ctrl+Shift+G), Esc, the match count and the highlights work as in the panel. Esc returns focus to the terminal.
- [ ] Each tab keeps its own search across tab and worktree switches.
- [ ] The right-click menu has "Find in Terminal", unless the program in the terminal handles the mouse.
- [ ] Output that arrives during a search keeps the current match, and rescans stay limited to one every 250 ms.
- [ ] The panel and the tabs share one find implementation, and the panel still works as before.

## Notes

- `TerminalFindState`, `refresh_terminal_find_matches`, `render_terminal_find_bar` and `handle_terminal_find_shortcut` in `src/app/terminal_panel.rs`; `render_terminal_tab` in `src/app/terminal_tabs.rs`.
- `src/app/eframe_app.rs` skips the chat find while a terminal tab is in front.
- `key_focus` must keep reporting the terminal tab while its find field has focus, so ⌘W and Escape do not act on something else.

## Comments
