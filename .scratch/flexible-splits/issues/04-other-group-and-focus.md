# 04: The other group and focus

**What to build:** with three or more panes, everything that opens "beside" goes to the most recently used other pane, and the keyboard reaches every pane.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "The other group" and "Focus". Decisions Q5, Q11, Q15.

## Acceptance

- [ ] Every row of the table in "The other group" holds with one, two and three panes.
- [ ] None of these adds a pane beyond the second.
- [ ] The source is the chat's pane for links, "Open in terminal" and agents' pages, even if the focus is elsewhere.
- [ ] An agent's page stays in the background if the user is typing in the other group, as today.
- [ ] ⌘\ cycles in reading order, also from a focused web page, and is called "Focus Next Group" in the menu, palette and shortcuts overlay.
- [ ] The palette has Focus Group Left, Right, Above and Below. They follow what is on screen and do nothing at the edge.
- [ ] ⌥⌘L beside a chat looks through the other panes, most recently focused first.

## Notes

- `src/app/browser_tabs/placing.rs`, `src/app/terminal_tabs/from_chat.rs`, `src/app/add_to_chat/shortcut.rs`, `focus_other_group` and `open_chat_beside` in `src/app/groups.rs`, `src/app/browser_tabs/keys.rs`.
- `open_chat_beside` does nothing for a chat already open in another group. Keep that.
