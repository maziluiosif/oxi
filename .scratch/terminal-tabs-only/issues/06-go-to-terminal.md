# 06: Go to Terminal

**What to build:** Ctrl+` goes to the last-used terminal tab and back, and nothing opens the panel any more.

**Blocked by:** 01, 02, 03, 04, 05

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "Ctrl+`" and "When there are no tabs yet". Decisions Q2, Q11, Q12, Q17.

## Acceptance

- [ ] Ctrl+` goes to the last-used terminal tab, opens one if there are none, and goes back when pressed in a terminal tab.
- [ ] It goes back to the most recent other tab when the one the user came from has closed, and does nothing when there is none.
- [ ] While split, a last-used terminal showing in the other group only takes the focus.
- [ ] After a restart it goes to the first terminal in the strip.
- [ ] The status bar button, the View menu item and the palette command are "Go to Terminal" and do the same. The button is lit while a terminal tab has focus.
- [ ] From Settings it leaves Settings first, asking about unsaved changes as today.
- [ ] With no folder open, ⌘T and Ctrl+` show "Open a project first".
- [ ] While tabs load, they show the notice and open one terminal once the tabs are there, unless the user has left the worktree.

## Notes

- `toggle_terminal`, `SettingsExitAction::ToggleTerminal`, `Panel::Terminal` in `src/app/commands.rs`, `src/app/status_bar.rs`, `open_terminal_tab`; the browser's notices are in `open_browser_tab` (`src/app/browser_tabs.rs`).
- `recent_chats` in `src/app/layout/ops.rs` tracks recency for chats only.
- Loading ends in `layout_chats_loaded` (`src/app/layouts.rs`).

## Comments
