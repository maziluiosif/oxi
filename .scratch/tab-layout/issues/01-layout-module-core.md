# 01: Layout module core

**What to build:** The pure layout model and its commands exist and are fully unit-tested, with nothing in the UI using them yet. A worktree's layout is a split tree of at most two groups. Each group is an ordered list of tabs keyed by kind (chat, file, untitled, diff, commit, terminal, scratchpad). Every UI action is a command that changes the layout and returns the side effects the app must carry out. A command that would lose something returns a "confirm" effect, and the confirmed re-issue re-checks before acting.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 41, 42, 43, 44, 52, 61, 64, 65, 66, 79, 80. Decisions Q5, Q7, Q23, Q37, Q39, Q48, Q52.

**Code map:** `../code-map.md`, sections: Proposed module layout.

- [ ] The module has no egui dependency and performs no I/O.
- [ ] Commands: open, focus, close, close-others, close-to-right, preview, promote, pin, unpin, move, split, merge, reorder, reopen and route. Each returns the new layout plus a list of effects (archive/unarchive chat, stop agent, kill background tools, kill terminal, confirm, delete scrollback or draft, switch worktree).
- [ ] Invariants hold after every command: at least one group (the only one may be empty); each key at most once per worktree except terminals; at most one preview per group; pinned tabs first; closing or moving the last tab of a non-only group collapses the split.
- [ ] The chat key is upgraded in place from an in-memory id to the session file once the file exists.
- [ ] Reopen: a stack of 10 per worktree in memory; a chat goes back to its previous index and group (or the active group if that group is gone); deleted chats are skipped; terminals are never reopened.
- [ ] Routing: a link from a chat opens in the other group when split, moving the tab there if it is open in the chat's group; ⌘N/⌘T/New File/owned chats go to the end of the active group; a fork goes right after its source.
- [ ] Confirmation is two-step: a confirmed command carries the items the user saw; items that newly need confirmation produce a new confirm effect for just those; items that no longer need it proceed (Q52).
- [ ] ⌘W on a pinned tab yields no change and no effects.
- [ ] Unit tests, named after the rule they protect, cover every bullet above (Testing Decisions, seam 1).
