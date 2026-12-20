# 20: ⌥-click routing

**What to build:** ⌥-click on a file in Explorer or a change in Source Control opens it in the other group, creating the split if needed.

**Blocked by:** 14 (Two-group split); 16 (Explorer in the right sidebar)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 28 (⌥-click), 62 (⌥-click). Decisions Q24/Q45.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (Explorer and Search).

- [ ] ⌥-click in Explorer opens a preview of the file in the other group, splitting if there is only one group.
- [ ] ⌥-click on a change in Source Control does the same for its diff.
