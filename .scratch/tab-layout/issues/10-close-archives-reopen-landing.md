# 10: Close archives, reopen, landing view

**What to build:** Closing a chat tab means "I'm done with this": it stops the agent and archives the chat, asking first if the chat is busy. ⌘⇧T brings the last closed chat back where it was. A worktree with no tabs shows a landing view instead of a blank centre. Archived chats return when you send to them here or continue them from another client.

**Blocked by:** 09 (Chat tabs per worktree)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 12, 14, 73, 74, 77, 78, 79, 83, 84, 85, 89, 132. Decisions Q3, Q7, Q26, Q44, Q46, Q53, Q55, Q56, Q61, Q64; landing view moved here from phase 3.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (run state, archive, title generation, stash, owned chats).

- [ ] ✕ on a tab or chat row, ⌘W and middle-click close a chat: stop if running, then archive; Working, Monitoring (background tools would be killed) and NeedsYou ask first.
- [ ] Closing a lead also stops its running owned chats, counts them as busy in the prompt and closes their view-only tabs (Q53).
- [ ] The archive time is recorded after the stop finishes and pending title generation is cancelled; reconcile never puts the closed tab back (Q61).
- [ ] A closed chat keeps its composer draft; closing a never-sent chat moves any composer text to the stash and does not push it onto the reopen stack (Q56).
- [ ] ⌘⇧T unarchives and reopens the last closed chat at its previous position.
- [ ] Delete stays in the chat row's context menu with a confirmation; deleting a chat with a tab stops it, closes the tab, removes it from the reopen stack and deletes its draft (Q64).
- [ ] Sending to an archived chat from any path unarchives it and opens its tab; a chat continued from another client after its archive time comes back on the next session-list refresh (Q55).
- [ ] Closing a worktree's last tab shows the landing view: New Chat, New Terminal (disabled until terminal tabs land), Open File and the worktree's recently archived chats.
- [ ] Unit tests already cover the rules (ticket 01/02); this ticket adds tests for the effect handling: archive persisted before the next refresh, stop-then-archive ordering.
