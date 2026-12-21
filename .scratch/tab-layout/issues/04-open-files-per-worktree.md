# 04: Open files kept per worktree

**What to build:** Prefactor that ships on today's UI: switching worktree no longer throws away open files and is never refused for unsaved changes. Each worktree keeps its own open editor documents in memory and gets them back when you switch to it. Until hot exit lands, quitting and removing a worktree ask about unsaved buffers in every worktree.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. User stories 87, 92 (unsaved-buffer warning only). Decisions Q14, Q40.

**Code map:** `../code-map.md`, sections: Editor and diffs; Chats, worktrees and the sidebar (workspace switch).

- [x] Switching worktree with unsaved files is allowed and keeps those buffers with their worktree; switching back restores that worktree's open files and active file.
- [x] Agent writes to an open file reach its buffer even when its worktree is in the background; an agent sees only its own worktree's open buffers.
- [x] Quitting lists unsaved buffers across all worktrees and asks once.
- [x] Removing a worktree or project warns about its unsaved buffers, listing them.
- [x] The server alignment and composer input swap on switch still happen as today.
- [x] Existing file-explorer tests pass; new tests cover switch-and-return keeping a dirty buffer.

## Comments

**Landed (impl/04-open-files-per-worktree).**

- The shown worktree's files stay in `EditorState.documents`; the others are parked in `EditorState.parked_documents: BTreeMap<root_path, ParkedDocuments>` with their active/hidden tab and Markdown preview flag (`src/app/file_explorer/worktree_files.rs`). `EditorState::switch_worktree(from, to)` parks and restores. The scratchpad belongs to no worktree and stays open everywhere.
- `select_workspace`, `select_session_in_workspace` and the server switch no longer refuse for unsaved files. The import dialog's "save first" `Ready` state is gone, because nothing can block the switch now. `align_server_to_workspace` and `swap_session_input` are still called as before.
- `open_buffers` is keyed by worktree root, then path. ACP fs requests pass the agent's working directory (the workspace root), so an agent reads and writes only its own worktree's buffers, whether that worktree is shown or not. Every worktree's files are published each frame, and agent writes land in parked buffers (with an undo step).
- Quit: the guard, the list and "Save all & quit" cover every worktree (`EditorState::all_documents`, `save_parked_documents`).
- Remove: the confirm modal for removing a project/work tree (also delete-chat-with-work-tree and remove-server) lists that workspace's unsaved files. `delete_workspace` drops its files, and when it was shown, it brings back the next workspace's files.
- Tests: `worktree_files.rs` (switch and return, chat-row switch, scratchpad, background agent write, quit, remove), `open_buffers.rs` (per-worktree scoping). The import and sidebar-stepping tests that asserted the old refusal now assert the new rule.
- Not covered: a remote (SSH) save that finishes after its worktree was parked doesn't update the parked tab. It self-heals on return via the external-change merge.

- Resolved: merged into `andreeib/tab-layout` in `995d968`; code review fixes in `3487445`.
