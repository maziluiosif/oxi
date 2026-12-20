# 12: File tabs in the unified strip

**What to build:** Open files become tabs in the same strip as chats, and the "Chat" pill disappears. Each file is one document per path in its worktree. The scratchpad can be opened as a tab in any worktree and stays one shared document.

**Blocked by:** 04 (Open files kept per worktree); 09 (Chat tabs per worktree)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 40, 41, 47, 49 (one document per path), 60, 81, 87, 88. Decisions Q13, Q14, Q18, Q40.

**Code map:** `../code-map.md`, sections: Editor and diffs; State being replaced (EditorState.documents); Key handling sites (editor tab keys).

- [ ] Opening a file from anywhere opens or focuses its file tab in the current worktree; the editor tab list and the "Chat" pill are gone.
- [ ] A file tab shows a dirty dot and is struck through when its file is deleted while open (detected when the tab or window gains focus).
- [ ] Closing an unsaved file asks Save / Don't Save / Cancel, unless another tab still shows the same document.
- [ ] The scratchpad opens as a tab (⌘⇧N unchanged) and shares one document across worktrees.
- [ ] File tabs are saved in `layout.json` and restored after restart (contents reload from disk; unsaved buffers still prompt on quit until hot exit).
- [ ] Per-tab document previews keep working inside file tabs.
- [ ] File-explorer tests are updated; the tab-strip smoke test covers a file tab.
