# 02: Rename a terminal tab

**What to build:** the user can give a terminal tab a name that stays.

**Blocked by:** none

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Rename". Decision Q4.

## Acceptance

- [x] "Rename…" in the tab's menu and a double-click edit the name in place. Enter confirms and Esc cancels.
- [x] An empty name brings back the automatic title.
- [x] The name shows in the strip, the "All tabs" list and an Add to Chat attachment.
- [x] The name survives a restart of oxi, also for a tab whose shell has not started. A program that sets the title does not change it.
- [x] A `layout.json` without names still loads.

## Notes

- `custom_title` on `TerminalSession`, `terminal_tab_title`, `save_terminal_titles`; `KindDto::Terminal` in `src/app/layout/persist.rs`; chat renaming in `src/app/tab_strip.rs`.
- The saved `title` is the automatic one, used until the shell starts, so the name needs its own field.

## Comments

- The name is the layout tab's `name`, not the session's `custom_title`: it is there before the shell starts, a restarted shell keeps it, and it can't end up in the saved automatic `title`. `custom_title` is now used only by the panel (and by tests that need a titled session), so it can go with the panel.
- As with a chat tab, moving focus elsewhere cancels the rename. The panel confirms it.
- The field is at least 110 points wide, since a tab called "zsh" would leave almost no room to type.
- After Enter or Esc the keys go back to the view in front.
- `terminal_content` takes the terminal's title instead of its number.
