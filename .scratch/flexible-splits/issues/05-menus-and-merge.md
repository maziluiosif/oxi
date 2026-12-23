# 05: Split and merge from menus

**What to build:** a tab can be split right or down, moved and merged from its menu and the palette.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Menus and palette". Decisions Q12, Q13.

## Acceptance

- [ ] A tab's menu has Split Right and Split Down, with one pane or many. They split the tab's own pane.
- [ ] They are disabled, with a reason, for a pane's only tab and when the halves would be under 300 × 200 px.
- [ ] Move to Other Group shows with two or more panes.
- [ ] Two panes: Merge Groups, as today. Three or more: Merge into Other Group and Merge All Groups instead.
- [ ] Merging loses no tab, keeps the front tab in front and archives nothing.
- [ ] The palette has Split Right, Split Down and the merge actions for the active tab and pane.

## Notes

- `tab_menu` in `src/app/tab_strip.rs`, `src/app/commands.rs`.
