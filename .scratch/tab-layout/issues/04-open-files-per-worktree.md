# 04: Open files kept per worktree

**What to build:** Prefactor that ships on today's UI: switching worktree no longer throws away open files and is never refused for unsaved changes. Each worktree keeps its own open editor documents in memory and gets them back when you switch to it. Until hot exit lands, quitting and removing a worktree ask about unsaved buffers in every worktree.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 87, 92 (unsaved-buffer warning only). Decisions Q14, Q40.

**Code map:** `../code-map.md`, sections: Editor and diffs; Chats, worktrees and the sidebar (workspace switch).

- [ ] Switching worktree with unsaved files is allowed and keeps those buffers with their worktree; switching back restores that worktree's open files and active file.
- [ ] Agent writes to an open file reach its buffer even when its worktree is in the background; an agent sees only its own worktree's open buffers.
- [ ] Quitting lists unsaved buffers across all worktrees and asks once.
- [ ] Removing a worktree or project warns about its unsaved buffers, listing them.
- [ ] The server alignment and composer input swap on switch still happen as today.
- [ ] Existing file-explorer tests pass; new tests cover switch-and-return keeping a dirty buffer.
