# 03: Files, folders and the editor without a selection

**What to build:** "Add to Chat" on Explorer files and folders and on file tabs. In the editor it no longer needs a selection.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Files". Decisions Q11, Q15.

## Acceptance

- [ ] The Explorer's file and folder menus and a file tab's menu have "Add to Chat". Diff and commit tabs don't.
- [ ] A file or folder inside the worktree is added as `@path`, once even if added twice.
- [ ] A file with unsaved changes is added as text from its buffer. An untitled buffer and the scratchpad are too.
- [ ] A file outside the worktree is added as text.
- [ ] Paths with spaces, images, documents, binary files and oversized files follow the rules for dropped files. A refusal shows its reason.
- [ ] In an SSH worktree, Explorer files are mentioned, and nothing is read from the local disk.
- [ ] The editor's context menu always has the item: "Add Selection to Chat" with a selection, "Add to Chat" without. "Select some code in the editor first." is gone.
- [ ] A selection still becomes `path:start-end`, as the existing tests check.

## Notes

- `render_path_context_menu` (`src/app/file_explorer/explorer_tree.rs`), `file_tab_menu` (`src/app/tab_strip/file_tab.rs`), the editor menu (`src/app/file_explorer/editor_body.rs`).
- `attach_path` attaches to the composer straight away and reads the disk. The chat is chosen later here, so decide between mention and text when the action is triggered.

## Comments
