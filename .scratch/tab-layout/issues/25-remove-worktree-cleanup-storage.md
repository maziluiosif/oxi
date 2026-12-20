# 25: Removing a worktree, and the Storage row

**What to build:** Removing a worktree or project is clean and deliberate: oxi warns about unsaved buffers, confirms stopping running chats and terminals, then deletes the worktree's saved layout and side folder. Settings › Storage shows how much space workspace state uses.

**Blocked by:** 23 (Hot exit); 24 (Terminal scrollback restore)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 92, 123. Decisions Q33/Q34, Q59.

**Code map:** `../code-map.md`, sections: Persistence (Storage panel, workspace-state).

- [ ] Removing a worktree or project: warn about unsaved buffers (listing them), confirm stopping its running chats and terminal tabs, stop them, delete its workspace-state folder and layout entry, and switch to the most recently visited remaining worktree if it was active.
- [ ] Its session files are left as today, and History stops listing its chats (Q59).
- [ ] A worktree whose folder vanished outside oxi keeps its layout until removed in oxi.
- [ ] Settings › Storage has a "Workspace state" row showing its size, with a way to clear it.
- [ ] Tests cover the cleanup effects.
