# 37: No editor without tabs

**What to build:** a file can only be open where it has a tab. With no workspace, or before a worktree's tabs have loaded, nothing opens in the editor, and the old editor that worked without tabs is deleted.

**Blocked by:** None

**Status:** resolved

**Code map:** `../code-map.md`, the notes on worktrees without a loaded layout.

**Decisions** (agreed with the user, 2026-12-22):

- No workspace open: no tab strip and no editor. The main area is a start screen, not a chat in the home folder.
- A worktree whose tabs have not loaded (a remote before its first chat list): opening is refused until they load. Its saved tabs are not shown early, because the first load also reconciles or migrates them.
- The old model without tabs goes completely, not only its header.

## Acceptance

- [x] First, a test for the suspected data loss: with no workspace, type in a New File buffer, then open a folder. By reading, `drop_scratch_workspace` › `delete_workspace(0)` drops the parked document without asking. Record under Comments whether it reproduces.
- [x] With no workspace, New File, the scratchpad, the file picker and every other way to open a file do nothing or are disabled, keys and palette included.
- [x] With no workspace, the main area shows a start screen with "Open folder…" and "Start a general chat", and no composer.
- [x] Removing the last project leads to the same start screen.
- [x] Before a worktree's tabs load, every way to open a file is refused with a short "Connecting to server…" message. Once they load, opening works without a restart.
- [x] No document can be left open without a tab when a worktree's tabs load.
- [x] A remote that disconnects after its tabs loaded keeps its tabs and open files, as now.
- [x] Deleted: in `render_editor_tabs`, the Chat pill, back / forward and the "⌄" list; the no-strip shortcuts in `handle_editor_tab_keys` and `cycle_editor_tab`; `EditorDocument.pinned`; diff mode on a document without a diff tab. The Markdown Preview toggle, the Jump Back / Forward keys and the diff renderer (`EditorDocument.diff`) that diff tabs use stay.
- [x] Tests that use an editor without a layout give their worktree one, and `open_files_menu_stays_compact_without_a_strip` goes.
- [x] `code-map.md` no longer describes the old model.

## Notes

- All opens don't share one entry point: see `open_editor_file_impl`, `open_scratchpad`, `new_untitled_file` and `show_document`.
- `Layouts::is_loaded` is the test for "tabs have loaded". It stays true after a disconnect.
- Worktrees added while oxi runs (`delegation/workers.rs`, `worktrees.rs`, `remote.rs`) can also be unloaded for a while. Check that a local one is never stuck behind a "Connecting to server…" message.
- Chats can still run in the hidden scratch workspace from before; `drop_scratch_workspace` keeps it while one does.

## Comments

**2026-12-22, the suspected data loss reproduced.** Before the change, a test that typed in a New File buffer with no workspace and then opened a folder found the text gone, with no prompt. New File can no longer open there, so there is nothing to lose; the test became `with_no_project_nothing_opens_a_file_until_a_folder_is_opened`.

**2026-12-22, landed.**

- One gate, `ensure_files_can_open()` in `file_tabs.rs`, in front of every opener. A local worktree that had not loaded loads there, so it never waits for a server.
- A remote file that arrives after the user went to a worktree without tabs is dropped, not opened without a tab.
- The `>` command palette still opens with no project (Open Folder, Settings), but lists no files.
- The home folder is the hidden scratch workspace's own folder. Opening it as a project used to do nothing, which the start screen would have made a dead end; it now becomes a project. Removing it last leaves no tabs behind the start screen.
- `uncover_tab_view` went too: it only did something without tabs.
- A remote that disconnects after loading is unchanged and has no new test: `is_loaded` does not look at the connection.
- Review found, and tests now cover: removing the home folder as the last project left its files open behind the start screen; Close All Tabs could close a connecting remote's saved tabs before they load; a file dropped on the start screen was attached to a composer nobody could see (it is refused with a notice).
- Unchanged: the scratchpad belongs to no worktree, so once open it stays in memory, hidden, in worktrees where it has no tab. It autosaves.
