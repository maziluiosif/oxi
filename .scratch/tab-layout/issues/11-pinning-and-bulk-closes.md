# 11: Pinning and bulk closes

**What to build:** Pinning a tab protects it: pinned tabs sit first, have no close button and survive bulk closes. Tab pinning replaces sidebar chat pinning, and existing pinned chats become pinned tabs. Close Others and Close to the Right archive what they cover, asking once.

**Blocked by:** 10 (Close archives, reopen, landing view)

**Status:** resolved

**Spec:** `../spec.md`. User stories 13, 52, 53, 57, 58 (Close Others, Close to the Right, Pin/Unpin), 75, 76, 80. Decisions Q7, Q52, Q57.

**Code map:** `../code-map.md`, sections: Editor and diffs (EditorDocument.pinned); Persistence (per-workspace pinned list).

- [x] Pinned tabs sit first, show a pin glyph and have no close button; middle-click and ⌘W do nothing on them.
- [x] A pinned chat's sidebar row shows a pin glyph instead of ✕ (Q57).
- [x] Existing sidebar chat pins become pinned tabs once; the per-workspace pinned-chat list is no longer used afterwards.
- [x] Close Others and Close to the Right skip pinned tabs, archive the chats they cover and ask once when any covered chat is busy or any file is unsaved; if more items become busy or unsaved while the prompt is open, it asks again about just those (Q52).
- [x] Pins are restored after restart.

## Comments

What landed (`src/app/tab_pins.rs`, the strip in `src/app/tab_strip.rs` and `tab_strip/file_tab.rs`, the sidebar row in `sidebar/workspace_list.rs`; tests in `src/app/tab_pins/tests.rs` and `layout/tests.rs`):
- Every tab's menu (chat, file, scratchpad, terminal) starts with Close, Close Others, Close to the Right and Pin / Unpin. A pinned tab shows a pin where ✕ was; a click on it unpins (as in VS Code). Its Close is greyed out, and a middle click does nothing. ⌘W and every other single close go through `request_close_tab`, which the layout ignores for a pinned tab.
- The bulk closes go through `request_close_tabs` › `close_tabs` and ask one combined question: "Close N chats?" or "Close tabs?", with a bullet for each busy chat and unsaved file. OK re-runs the command with what was shown, so only new items are asked about again (Q52). A bulk close covering exactly one unsaved file used to show the editor's one-file Save / Don't Save prompt, whose answer would have closed only that file. That prompt is now kept for a single `Close`.
- Sidebar (Q57): a pinned chat's row shows the pin in the ✕ slot (and in place of its age while idle). A click on it unpins the tab. "Pin chat" / "Unpin chat" in the row menu pins the chat's tab, and "Archive chat" is disabled while the chat is pinned. The old left-slot pin glyph is gone.
- Migration (ticket 02) already turned settings pins into pinned tabs. `chat_pinned` reads the tab once the worktree has a layout, and the old `Workspace.pinned` list only before that. Nothing adds to that list any more.
- Pins are saved in `layout.json` (ticket 03). A restart test covers a pinned chat and a pinned file.

Beyond the boxes:
- Close All Tabs (palette, File menu) is pin-aware with a strip. It asks Save all / Don't save / Cancel about the unpinned tabs' files, then runs the new `Command::CloseEditorTabs`. That command closes every unpinned file, untitled, diff and scratchpad tab, including restored tabs whose file never loaded. Chats and terminals stay. Before this, Don't save could drop a pinned file's edits while its tab stayed open.
- Drag-reorder within a group is back (`tab_drop`, `Command::Reorder`). A tab moves only among the pinned tabs or among the others, and the strip scrolls near its ends while dragging. Dragging between groups is still ticket 14's.

Deviations: none from the boxes. `EditorDocument.pinned` stays for worktrees without a strip; nothing sets it in production.

- Resolved: merged into `andreeib/tab-layout` in `c7c546d`; code review fixes in `3487445`.
