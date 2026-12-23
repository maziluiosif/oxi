# 02: Rename a terminal tab

**What to build:** the user can give a terminal tab a name that stays.

**Blocked by:** none

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Rename". Decision Q4.

## Acceptance

- [ ] "Rename…" in the tab's menu and a double-click edit the name in place. Enter confirms and Esc cancels.
- [ ] An empty name brings back the automatic title.
- [ ] The name shows in the strip, the "All tabs" list and an Add to Chat attachment.
- [ ] The name survives a restart of oxi, also for a tab whose shell has not started. A program that sets the title does not change it.
- [ ] A `layout.json` without names still loads.

## Notes

- `custom_title` on `TerminalSession`, `terminal_tab_title`, `save_terminal_titles`; `KindDto::Terminal` in `src/app/layout/persist.rs`; chat renaming in `src/app/tab_strip.rs`.
- The saved `title` is the automatic one, used until the shell starts, so the name needs its own field.

## Comments
