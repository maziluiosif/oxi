# 05: Per-chat transcript state: expand

**What to build:** First step of an expand–contract refactor, so that two chats can render at once without swapping global state. Today the transcript's view state (scroll, height and virtualization caches, find, the message menu, the turn-change and evidence card caches) is one global value, and the split partner keeps a second copy that is swapped in for one render. This ticket gives every chat its own transcript view state in a per-chat store. The existing global value keeps working as a view of the current chat's entry, so no call site has to change yet. Messages already live on each session and are not part of this.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories: none directly (groundwork for 61). Decisions Q5, Q17 (model: per-chat transcript and composer state).

**Code map:** `../code-map.md`, sections: Per-chat transcript (tickets 05–08); Chats, worktrees and the sidebar (row re-keying, two chats side by side).

- [ ] A per-chat store holds transcript view state and composer state, keyed by chat rather than by row index.
- [ ] The existing global transcript reads and writes through to the current chat's entry; every existing call site compiles and behaves the same.
- [ ] Re-keying when session rows shift keeps each entry attached to the right chat, as the existing re-key does for its other per-chat state.
- [ ] Switching chats keeps each chat's scroll position and caches instead of resetting them.
- [ ] All existing tests pass; new tests cover re-keying and that two chats' view state doesn't leak into each other.
