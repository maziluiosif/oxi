# 10: Close archives, reopen, landing view

**What to build:** Closing a chat tab means "I'm done with this": it stops the agent and archives the chat, asking first if the chat is busy. ⌘⇧T brings the last closed chat back where it was. A worktree with no tabs shows a landing view instead of a blank centre. Archived chats return when you send to them here or continue them from another client.

**Blocked by:** 09 (Chat tabs per worktree)

**Status:** resolved

**Spec:** `../spec.md`. User stories 12, 14, 73, 74, 77, 78, 79, 83, 84, 85, 89, 132. Decisions Q3, Q7, Q26, Q44, Q46, Q53, Q55, Q56, Q61, Q64; landing view moved here from phase 3.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (run state, archive, title generation, stash, owned chats).

- [x] ✕ on a tab or chat row, ⌘W and middle-click close a chat: stop if running, then archive; Working, Monitoring (background tools would be killed) and NeedsYou ask first.
- [x] Closing a lead also stops its running owned chats, counts them as busy in the prompt and closes their view-only tabs (Q53).
- [x] The archive time is recorded after the stop finishes and pending title generation is cancelled; reconcile never puts the closed tab back (Q61).
- [x] A closed chat keeps its composer draft; closing a never-sent chat moves any composer text to the stash and does not push it onto the reopen stack (Q56).
- [x] ⌘⇧T unarchives and reopens the last closed chat at its previous position.
- [x] Delete stays in the chat row's context menu with a confirmation; deleting a chat with a tab stops it, closes the tab, removes it from the reopen stack and deletes its draft (Q64).
- [x] Sending to an archived chat from any path unarchives it and opens its tab; a chat continued from another client after its archive time comes back on the next session-list refresh (Q55).
- [x] Closing a worktree's last tab shows the landing view: New Chat, New Terminal (disabled until terminal tabs land), Open File and the worktree's recently archived chats.
- [x] Unit tests already cover the rules (ticket 01/02); this ticket adds tests for the effect handling: archive persisted before the next refresh, stop-then-archive ordering.

## Comments

What landed (`src/app/chat_close.rs`, `src/app/landing.rs`, tests in `src/app/chat_close/tests.rs`):
- Closing: the tab's ✕, a middle click and the tab menu's Close, ⌘W (no document or terminal in front), and the sidebar row's ✕ and "Archive chat" (any worktree, while running too) all go through `request_close_tab` / `close_tabs`, shared with tickets 12 and 18. Busy facts come from ticket 21's `chat_status`, so Working, Monitoring and NeedsYou ask; a lead's running owned chats count too (`running_owned_chats`). The chat confirm names each chat and what it is doing, and says ⌘⇧T reopens.
- Effects: `StopAgent` (owned chats cancel their delegation), `KillBackgroundTools`, `StashComposer` (never-sent text → stash), `DropNewChat`, `DeleteChatDraft`. The archive is written to settings at once, so a refresh can't re-add the tab; its archive time waits until the chat no longer runs (`settle_archive_times`), and pending title generation is dropped at close.
- ⌘⇧T (`reopen_closed_tab`, also in the File menu and palette) unarchives the last closed chat at its old place. Sending to an archived chat from any path (`send_message_for` › `unarchive_chat`) and "Unarchive chat" open its tab.
- Q55: `date_user_messages` keeps, per archived local chat, its mtime and last 512 bytes. When the file changes, the lines added after those bytes are read; a user message (not a summary or a report to a lead) dates `last_user_message` with the mtime, and reconcile brings the chat back. A rename or a late reply doesn't. Disk sync now refreshes the layout when an archived chat's file changed.
- Delete: `delete_session` deletes a running chat too (stop first; `DeleteChat` closes the tab, drops it from the reopen stack and deletes the draft); "Delete chat…" stays in the row menu with its confirmation.
- Landing view: when `current_chat_key()` is `None` and no terminal tab is in front, the centre shows New Chat (reuses the worktree's blank chat row if it has one), New Terminal (`open_terminal_tab`), Open File and up to 8 recently archived chats; the header hides find, split and the title.

Deviations:
- `active_session_key()` still returns a row (the cache, `Workspace.active`), not an `Option`: it has ~200 callers. `current_chat_key()` is the `Option` (Q62), and the readers that act on the chat in front use it (see ticket 09's note). Closing a worktree's only chat (never sent) keeps its blank row as the landing's chat, not on the reopen stack.
- Q55 only sees what changed while oxi runs: a chat archived in an earlier run gets its first look at the first refresh, so a message another client added while oxi was closed is not noticed. Remote worktrees are not checked.
- The sidebar row's ✕ is hidden on pinned chats; the pin glyph itself (Q57) is ticket 11's.
- With the stopgap gone, a worktree whose only chat was never sent opens on the landing view. Ticket 12's file-tab tests relied on that chat having a tab; their helper now gives it a session file.

- Resolved: merged into `andreeib/tab-layout` in `15b5762`; code review fixes in `3487445`.
