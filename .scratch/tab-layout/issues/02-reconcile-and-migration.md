# 02: Reconcile and migration functions

**What to build:** The two pure functions that repair a loaded layout against reality and that build a first layout for a worktree that has none. Still no UI: unit tests show that a layout is kept in step with the chat list, that unreachable or missing things are kept rather than dropped, and that migration keeps current work as tabs and archives the rest.

**Blocked by:** 01 (Layout module core)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 93, 119, 120, 122, 124, 125, 126, 127, 84. Decisions Q41, Q43, Q49, Q55, Q61.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar; Persistence.

- [ ] Reconcile implements steps 1–10 in the spec's order, taking the layout entry, the worktree's sessions with archived flags and a probe answering present / missing / unknown. Unknown always means keep.
- [ ] Owned chats are never added. A rebuild from nothing never archives.
- [ ] A chat archived here comes back (unarchive effect plus a tab at the end of the active group) only when its session gained a new user message after its recorded archive time; a rename, header rewrite or late turn record does not count (Q55, Q61).
- [ ] Migration runs for any worktree with no layout entry (Q49) and never for one that has an entry. It keeps chats that are pinned, changed in the last 24 h, have a crash journal, or are the global last-active chat, plus the newest chat if the worktree would otherwise be empty; it archives every other non-archived, non-owned chat. Tab order: pinned first, then newest first.
- [ ] Migration reads only session headers and file metadata.
- [ ] It reports how many chats it archived, so the caller can show the one-time notice only on the first launch.
- [ ] Unit tests cover every reconcile step and every migration rule, including the 24 h boundary and the never-empty rule.
