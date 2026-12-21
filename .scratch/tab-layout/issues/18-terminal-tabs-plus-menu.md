# 18: Terminal tabs and the "+" menu

**What to build:** Terminals can be tabs beside chats and files, each running its own shell that keeps running in the background. A "+" button creates a Chat, Terminal or (once ticket 19 lands) New File. The bottom terminal panel is unchanged.

**Blocked by:** 09 (Chat tabs per worktree)

**Status:** resolved

**Spec:** `../spec.md`. User stories 55, 82, 94, 95, 96, 97, 98, 99, 100, 131 (⌘T). Decisions Q11, Q12, Q20, Q54.

**Code map:** `../code-map.md`, sections: Terminal; Framework and layout (terminal panel).

- [x] ⌘T (Ctrl+T) and "+" › Terminal open a terminal tab with a fresh shell in the worktree root; background terminal tabs keep running across tab and worktree switches.
- [x] Closing a terminal tab kills its shell, asking first if a foreground program other than the shell is running.
- [x] Terminal focus is tracked per terminal; off Mac, Ctrl+T and Ctrl+W go to the shell while a terminal has focus, and Ctrl+Shift+W closes the tab (Q54).
- [x] Terminal tabs are not listed in the left sidebar, and the bottom panel works exactly as before; its parking limit does not apply to tabs.
- [x] Terminal tabs are saved and come back after restart with a fresh shell in their saved directory (scrollback comes in ticket 24).
- [x] The landing view's New Terminal is enabled.

## Comments

**What landed** (branch `impl/18-terminal-tabs-plus-menu`):
- `Command::OpenTerminal { cwd }` opens a terminal tab in front, at the end of the active group, and sets `Tab.cwd`. `persist.rs` now saves a terminal tab's `cwd` (`{"kind":"terminal","cwd":…}`, skipped when not UTF-8).
- `src/app/terminal_tabs.rs`: `TerminalTabs` holds every tab's shell by `(worktree root, TabId)`, apart from the bottom panel, so tab and worktree switches never stop one and the panel's six-worktree parking limit doesn't apply. Closing goes through `close_tabs(wi, Command::close(tab))`: `Facts::terminal_busy` is `has_foreground_job`, a busy shell asks first (`ConfirmAction::CloseTabs`, "Close terminal?"), and `Effect::KillTerminal` drops the session, which closes the pty. A removed worktree's shells are dropped with its layout.
- The centre draws the terminal tab in front instead of the chat (`render_terminal_tab_in_front`, both `main_area.rs` sites). The strip lists terminal tabs in layout order with a terminal glyph, the shell's title, ✕ / middle click / Close; "+" offers Chat (⌘N) and Terminal (⌘T); ⌄ lists them too. File › New Terminal is in the menu and palette.
- Keys: `tab_command_key(modifiers, key, mac, KeyFocus)` decides ⌘T / ⌘W / Ctrl+Shift+W, and `handle_tab_command_keys` takes the event out of the input before the shell or editor sees it. Focus is per terminal: each tab records the frame it last held focus (`terminal_tab_focused`). Off Mac, Ctrl+T and Ctrl+W go to a focused shell (the bottom panel's too), Ctrl+T stays Transpose in the editor, and Ctrl+Shift+W closes a focused terminal tab. The Mac menu shows ⌘T; off Mac, the menu runs the action without a shortcut (Ctrl+T means three things there) and the shortcuts sheet explains Ctrl+T and Ctrl+Shift+W.

**Deviations:**
- A tab's shell starts the first time the tab shows, not when the tab opens. ⌘T shows the tab, so it starts at once. A restored tab gets its fresh shell when it is first brought to the front.
- The saved directory is the one the shell started in. There is no OSC 7 or procfs tracking of `cd` yet (spec: optional).
- "The landing view's New Terminal is enabled": the landing view is ticket 10 and is not on this branch's base. See the merge note below.
- "+" has no New File yet (ticket 19). Terminal titles are not saved. `Effect::DeleteScrollback` is left to ticket 24.
- On Windows `has_foreground_job` is true for any live shell, so closing a terminal tab always asks there.
- ⌘1–9 and ⇧⌘] / [ still step chat tabs only (ticket 12 generalizes stepping).


**Merge note:** merged `andreeib/tab-layout` at `0cd5e8d` (ticket 21). Ticket 10 had not landed, so there is no landing view to enable yet. When it lands, its New Terminal should call `open_terminal_tab()`, and its close and confirm path should share `close_tabs` / `ConfirmAction::CloseTabs`. The last acceptance box stays open until then.

**Ticket 10 note:** the landing view (`landing.rs`) now has New Terminal enabled, calling `open_terminal_tab()`; chat closes share `close_tabs` / `ConfirmAction::CloseTabs`, and ⌘W (`handle_tab_command_keys`' `Close` arm) closes the chat in front when no editor or terminal tab is in front.
- Review fix (S5): the terminal's `title` is saved, as in the spec's schema. `Tab.title` (`Tab::title`, `LayoutStore::set_terminal_title`) is written as the terminal kind's `title`. At quit `save_terminal_titles` (in `on_exit`, before `flush_layout_json`) keeps each started shell's `TerminalSession::known_title()` (its display title without the numbered `Shell n` fallback); a tab whose shell never started keeps the title it had. After a restart `terminal_tab_title` shows the saved title until the tab's shell starts. The spec's `"scrollback": true` field is still not written: the scrollback file's presence says it.

- Resolved: merged into `andreeib/tab-layout` in `43682b0`; code review fixes in `3487445`.
