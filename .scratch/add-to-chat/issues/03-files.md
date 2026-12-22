# 03: Files, folders and the editor without a selection

**What to build:** "Add to Chat" on Explorer files and folders and on file tabs. In the editor it no longer needs a selection.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Files". Decisions Q11, Q15.

## Acceptance

- [x] The Explorer's file and folder menus and a file tab's menu have "Add to Chat". Diff and commit tabs don't.
- [x] A file or folder inside the worktree is added as `@path`, once even if added twice.
- [x] A file with unsaved changes is added as text from its buffer. An untitled buffer and the scratchpad are too.
- [x] A file outside the worktree is added as text.
- [x] Paths with spaces, images, documents, binary files and oversized files follow the rules for dropped files. A refusal shows its reason.
- [x] In an SSH worktree, Explorer files are mentioned, and nothing is read from the local disk.
- [x] The editor's context menu always has the item: "Add Selection to Chat" with a selection, "Add to Chat" without. "Select some code in the editor first." is gone.
- [x] A selection still becomes `path:start-end`, as the existing tests check.

## Notes

- `render_path_context_menu` (`src/app/file_explorer/explorer_tree.rs`), `file_tab_menu` (`src/app/tab_strip/file_tab.rs`), the editor menu (`src/app/file_explorer/editor_body.rs`).
- `attach_path` attaches to the composer straight away and reads the disk. The chat is chosen later here, so decide between mention and text when the action is triggered.

## Comments

### What landed

- `src/app/file_explorer/files_to_chat.rs` decides what a file, a tab or the editor adds, when the action is triggered:
  - `file_content(path)`: Explorer's menus. An open file's buffer if it has unsaved changes, else what the rules for dropped files give. If those refuse and the file is open as text, its buffer.
  - `tab_content(key)`: a file tab's menu.
  - `editor_content()`: the editor.
- `attach_path` (`src/app/attachments.rs`) is split in two. `path_content(path)` reads the file and returns a `ChatContent` or the reason for a refusal; `attach_content(content)` puts a `ChatContent` in the composer and checks the chat's limits. Dropped files, the attach button and Add to Chat all go through both.
- A dropped file's text now uses `ChatText::fenced`, so a Markdown file with code blocks no longer ends its own fence.
- A folder of the worktree with a space in its path was refused as "outside this project". It now says that the space is the reason.
- In its own commit: a click on a menu item or a picker row over the empty area below a short file no longer moves the caret, so cancelling from the editor's menu keeps the selection.

### For ticket 05

- `app.editor_content() -> Result<ChatContent, String>` needs no menu, no `ui` and no focus. `app.add_editor_to_chat(ctx)` passes it on to `add_to_chat`, and is what the menu and today's shortcut call.
- It answers for the tab the editor shows (`editor_tab()`), also beside a focused chat, and for tabs without an editor: images, previews, files not loaded yet, staged diffs, commits. `Err` has the text of the notice.
- It takes the selection that was drawn last. egui gives a selection only while the editor has focus, so a palette command must give focus back and let a frame pass first, or the whole file is added instead. `queue_action` does that for `Scope::Editor` commands (`refocus_editor`); a command with another scope gets no such wait.
- The shortcut still has its old condition in `eframe_app.rs` (`editing`): it does nothing on an image tab, a commit, or a file that isn't loaded. The native menu and the palette still say "Add Selection to Chat".

### Surprises

- The editor kept the last selection when a Markdown preview, an image or a staged diff took its place. ⌥⌘L then added those characters of the wrong document. `editor_content` ignores such a selection.
- "The editor's context menu always has the item" has one exception, a diff without a selection, since the spec gives diffs no new item. See the *(default)* in the spec.

### Not covered

- The SSH rules are tested on `file_content` directly, not through Explorer, which would open a connection.
- A scratchpad tab that was restored but not shown yet is read from disk. That has no test, since the tests share one scratchpad file.
- Explorer's root row has its own menu and got no item.
- Large documents are read and converted on the UI thread, as dropped ones are.
