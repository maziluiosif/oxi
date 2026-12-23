# 01: Find in a terminal tab

**What to build:** ⌘F / Ctrl+F searches a terminal tab's output with the panel's find bar.

**Blocked by:** none

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Find". Decision Q3.

## Acceptance

- [x] ⌘F / Ctrl+F in a focused terminal tab opens the find bar inside that tab. The chat and editor find stay closed.
- [x] Enter, Shift+Enter, ⌘G / ⌘⇧G (Ctrl+G / Ctrl+Shift+G), Esc, the match count and the highlights work as in the panel. Esc returns focus to the terminal.
- [x] Each tab keeps its own search across tab and worktree switches.
- [x] The right-click menu has "Find in Terminal", unless the program in the terminal handles the mouse.
- [x] Output that arrives during a search keeps the current match, and rescans stay limited to one every 250 ms.
- [x] The panel and the tabs share one find implementation, and the panel still works as before.

## Notes

- `TerminalFindState`, `refresh_terminal_find_matches`, `render_terminal_find_bar` and `handle_terminal_find_shortcut` in `src/app/terminal_panel.rs`; `render_terminal_tab` in `src/app/terminal_tabs.rs`.
- `src/app/eframe_app.rs` skips the chat find while a terminal tab is in front.
- `key_focus` must keep reporting the terminal tab while its find field has focus, so ⌘W and Escape do not act on something else.

## Comments

- The search and the bar are in `src/app/terminal_find.rs` (`TerminalFindState`). Each tab's `TabShell` has one, and the panel has one for its focused pane.
- Whatever puts a fresh shell in a tab (03) must call `invalidate_cache` on the tab's `find`, as the panel's restart does. Otherwise the search holds on to a match of the old shell.
- ⌘F works whenever a terminal tab is in front, not only when it has the keys, unless the panel has them. That is how "Find" in the Edit menu and the palette gets there.
- Escape in the bar is taken in `handle_terminal_tab_find_keys`, before anything is drawn: in a split, a chat drawn before the terminal would deny its approval with it.
- Opening the bar makes the terminal shorter, and vt100 then cut its last lines off. `TerminalSession` now moves its oldest rows into the scrollback instead, for any resize. A full-screen program's screen is still cut, and so is the shell's screen under it.
- With a full scrollback (5000 lines) the panel's current match jumped to another one as output arrived. `TerminalSession` now counts the rows that scroll off, so it stays.
- In the panel, too, the bar's arrows now leave the keys in its field.
- Left as it was: a terminal scrolled back moves along with new output, so with a lot of it the current match can leave the view. The match itself and the count stay. The panel does the same.
