# 25: Removing a worktree, and the Storage row

**What to build:** Removing a worktree or project is clean and deliberate: oxi warns about unsaved buffers, confirms stopping running chats and terminals, then deletes the worktree's saved layout and side folder. Settings › Storage shows how much space workspace state uses.

**Blocked by:** 23 (Hot exit); 24 (Terminal scrollback restore)

**Status:** resolved

**Spec:** `../spec.md`. User stories 92, 123. Decisions Q33/Q34, Q59.

**Code map:** `../code-map.md`, sections: Persistence (Storage panel, workspace-state).

- [x] Removing a worktree or project: warn about unsaved buffers (listing them), confirm stopping its running chats and terminal tabs, stop them, delete its workspace-state folder and layout entry, and switch to the most recently visited remaining worktree if it was active.
- [x] Its session files are left as today, and History stops listing its chats (Q59).
- [x] A worktree whose folder vanished outside oxi keeps its layout until removed in oxi.
- [x] Settings › Storage has a "Workspace state" row showing its size, with a way to clear it.
- [x] Tests cover the cleanup effects.

## Comments

- Landed in `src/app/workspace_removal.rs` (tests in `workspace_removal/tests.rs`, plus two in `layout/persist.rs`). The removal prompt (Remove from sidebar, Remove work tree, Delete chat with "Also remove the work tree") still lists unsaved files and now adds "Removing it stops:" with the running chats (by title) and the terminal tabs running a program. The sidebar no longer greys out the two Remove items while a chat runs. OK stops those chats (and their running owned chats) and programs, then removes the workspace.
- Every removal path goes through `drop_workspace` (`sessions.rs`), so all of them delete the side folder, the layout entry, its `last_visited` and its chats' `archived_at`. That includes another client removing the worktree, removing a server, and a worker's worktree being cleaned up. `delete_workspace` keeps its old refusal while a chat runs, for the callers that aren't confirmed by the user.
- The shown worktree is replaced by the most recently visited remaining one on the server the sidebar shows (then any server, then the first workspace).
- Deviation (Storage): "Clear" on the "Workspace state" row deletes terminal scrollback and the side folders of worktrees no longer in oxi. It keeps the unsaved-buffer drafts of the projects and work trees in the sidebar. Those drafts are the user's unsaved work, and a running oxi believes they are already written. Saving or discarding a buffer deletes its draft.
- The vanished-folder rule already held (reconcile step 1 and `InRoot`); a test now covers it end to end, including removal afterwards.

- Resolved: merged into `andreeib/tab-layout` in `06e1a01`; code review fixes in `3487445`.
