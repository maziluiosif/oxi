# 04: The other group and focus

**What to build:** with three or more panes, everything that opens "beside" goes to the most recently used other pane, and the keyboard reaches every pane.

**Blocked by:** 02

**Status:** resolved

**Spec:** `../spec.md`. Sections "The other group" and "Focus". Decisions Q5, Q11, Q15.

## Acceptance

- [x] Every row of the table in "The other group" holds with one, two and three panes.
- [x] None of these adds a pane beyond the second.
- [x] The source is the chat's pane for links, "Open in terminal" and agents' pages, even if the focus is elsewhere.
- [x] An agent's page stays in the background if the user is typing in the other group, as today.
- [x] ⌘\ cycles in reading order, also from a focused web page, and is called "Focus Next Group" in the menu, palette and shortcuts overlay.
- [x] The palette has Focus Group Left, Right, Above and Below. They follow what is on screen and do nothing at the edge.
- [x] ⌥⌘L beside a chat looks through the other panes, most recently focused first.

## Notes

- `src/app/browser_tabs/placing.rs`, `src/app/terminal_tabs/from_chat.rs`, `src/app/add_to_chat/shortcut.rs`, `focus_other_group` and `open_chat_beside` in `src/app/groups.rs`, `src/app/browser_tabs/keys.rs`.
- `open_chat_beside` does nothing for a chat already open in another group. Keep that.

## Comments

New and renamed:

- `OxiApp::focus_other_group` is now `focus_next_group`, in `src/app/groups/focus.rs`. `AppAction::FocusOtherGroup` is `FocusNextGroup`.
- `OxiApp::focus_group_on(side)` and `AppAction::FocusGroup(Side)` are focus by direction. They use `Arrangement::touching(group, side)`, the groups with only a divider in between, so what they reach depends on where the dividers are.
- `OxiApp::place_beside(source)` is the place beside a given group, whichever has the focus. "Open in terminal" uses it, and web pages through `page_place`. An agent's page asks `Layout::other_group` itself.

Choices:

- **Off macOS, ⌘\'s Ctrl+\ still belongs to a focused terminal** (it sends SIGQUIT), as before, so the cycle ends there. The palette's command and Ctrl+` lead out. Recorded as a default in the spec. **For the maintainer to confirm.** On macOS ⌘\ leaves a terminal: the menu bar takes the key first, and the key handler now does the same without it.
- The palette lists the focus commands only while split, and the macOS menu greys them out otherwise (`offers` in `groups/menu.rs`). At the edge they are listed and do nothing: what a side has goes by the dividers.
- The four direction commands are in the macOS Chat menu too: the palette is built from the menus, and every command is in both.
- A chat's links to PDFs on the web, and to files outside the worktree, now open beside the chat, like its other links. The first followed the focus, the second opened in the chat's own group, over the chat.
- A file on a remote host that a chat links to now opens beside the chat too. It arrives later and used to open in the focused group, over the chat. `RemoteIo` keeps the chat's tab (`route_source`) until then, and `routed_from` opens the file as that chat's link.
- The setting about agents' pages says "the group you used last, other than its chat's", and that typing there keeps the page in the background.

Gaps:

- The remote file is tested with a local file read the same way; no test has a remote host.
- Seen only through the test harness. ⌘\ from a native web page relies on `oxi_keeps`, which already lets oxi have the key; only the fake Chromium is tested.
- The turn-change card is tested from what its click runs, not by a click on the card.

Tests: `groups/other_group_tests.rs` is the spec's table with one, two and three groups; `browser_tabs/tests/placing.rs` has the row for agents' pages; `groups/focus_tests.rs` has the keys and the palette. Merged with 03, 05 and 06.

Added by the review:

- **A remote file that arrives after a switch of worktree** opens in the worktree it was asked in. Its chat's tab was looked up in the worktree shown by then, where the same id is another tab. `RemoteIo` keeps the worktree with each file (`Opening.worktree`). When another one shows, `open_out_of_sight` puts the tab in the first one's layout, and the file is read again when that worktree shows. Tested as above, without a remote host.
- **"New Chat Side by Side" works with no chat open.** The guard that stopped it had no reason in the spec or its tickets. With one group that shows a file it splits right, with more it uses the other group. On the landing view, where nothing is open, the new chat fills the centre.
