# 12: File tabs in the unified strip

**What to build:** Open files become tabs in the same strip as chats, and the "Chat" pill disappears. Each file is one document per path in its worktree. The scratchpad can be opened as a tab in any worktree and stays one shared document.

**Blocked by:** 04 (Open files kept per worktree); 09 (Chat tabs per worktree)

**Status:** resolved

**Spec:** `../spec.md`. User stories 40, 41, 47, 49 (one document per path), 60, 81, 87, 88. Decisions Q13, Q14, Q18, Q40.

**Code map:** `../code-map.md`, sections: Editor and diffs; State being replaced (EditorState.documents); Key handling sites (editor tab keys).

- [x] Opening a file from anywhere opens or focuses its file tab in the current worktree; the editor tab list and the "Chat" pill are gone.
- [x] A file tab shows a dirty dot and is struck through when its file is deleted while open (detected when the tab or window gains focus).
- [x] Closing an unsaved file asks Save / Don't Save / Cancel, unless another tab still shows the same document.
- [x] The scratchpad opens as a tab (⌘⇧N unchanged) and shares one document across worktrees.
- [x] File tabs are saved in `layout.json` and restored after restart (contents reload from disk; unsaved buffers still prompt on quit until hot exit).
- [x] Per-tab document previews keep working inside file tabs.
- [x] File-explorer tests are updated; the tab-strip smoke test covers a file tab.

## Comments

Landed: open files are `TabKey::File` / `TabKey::Scratchpad` tabs in the unified strip (`file_explorer/file_tabs.rs`, drawn by `tab_strip/file_tab.rs`). The layout decides what is in front; `EditorState.documents` stays the per-worktree document store (one per path) with `editor.active` as a cache. The editor's document tab list and the Chat pill are gone where a worktree has a strip. Unsaved close goes through `Command::Close` and `AppFacts::unsaved`. Deleted files are noticed on window focus gain and when their tab comes to the front. Renames in the explorer re-key tabs (`LayoutStore::rename_path`). File tabs persist in `layout.json` and load from disk when first shown.

Deviations:
- The git-diff and Markdown-preview pseudo-tabs stay in the editor's header row until ticket 13; the Chat|Editor split stays until ticket 14.
- Pinning and Close Others / Close to the Right for file tabs are left to ticket 11; the old editor-tab pin, drag-reorder and bulk-close code was removed. The palette's Close All Tabs still closes documents.
- Worktrees without a loaded layout (the no-workspace stand-in, a remote before its chat list loads) keep the old editor header, with a Chat pill and a ⌄ list of open files.
- Over a file, the chat header shows the file's path, not the chat title, and hides chat-only buttons.

- Resolved: merged into `andreeib/tab-layout` in `8e081e8`; code review fixes in `3487445`.
