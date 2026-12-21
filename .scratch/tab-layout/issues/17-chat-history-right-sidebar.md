# 17: Chat History in the right sidebar

**What to build:** Chat history moves from a left-sidebar mode into the right sidebar's History tab. It lists every chat of worktrees still in oxi, archived ones marked, with project and period filters and search. Clicking an archived chat brings it back as a tab in its own worktree.

**Blocked by:** 10 (Close archives, reopen, landing view); 15 (Right sidebar with Source Control)

**Status:** resolved

**Spec:** `../spec.md`. User stories 33, 34, 35, 36, 37, 38, 128 (notice opens History), 130 (⌘⇧H). Decisions Q9, Q36, Q59.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (History mode filters).

- [x] History lists every chat of worktrees still in oxi, marks archived ones, and keeps the project and period filters and the search field.
- [x] Clicking an archived chat unarchives it, switches to its worktree and opens it at the end of that worktree's active group; clicking an active chat focuses its tab.
- [x] The context menu offers Open, Delete and Export as Markdown.
- [x] ⌘⇧H opens History; ⌘⇧E opens it with search focused; the migration notice opens it.
- [x] The left sidebar's History mode is removed.

## Comments

**What landed.** History is the right sidebar's third tab (`RightSidebarTab::History`, `src/app/chat_history.rs`). It lists every chat of the projects and work trees on the sidebar, newest first, and marks the closed ones "Archived". The project picker, the All / Today / 7d / 30d period pills and the search field (titles, loaded messages, and chat files searched in the background) moved over from the left sidebar's History mode. A click, or Open in the context menu, unarchives the chat, switches to its worktree and opens it at the end of the active group; an active chat just gets focus. When the search matched inside the messages, the chat also opens its find bar on the query. The context menu offers Open, Export as Markdown… and Delete chat…. ⌘⇧H (View ▸ History, with a check mark) opens History, ⌘⇧E opens it with the search focused, and the "N older chats moved to History" notice now has an "Open History" button (`NoticeAction` / `NoticeDoes::ShowHistory` in `state.rs`, replacing `NoticeFile`).

**Deviations and additions.**
- The left sidebar's chat search is removed too, not only its History mode. Spec story 1, Q15 and the ⌘⇧E row ("Was: Sidebar chat search") move chat search into History. The left toolbar keeps its search button, which now opens History with the search focused. Project rows always fold and unfold, and "Show N more…" opens History on that project at any age.
- Delete works for a chat of any worktree, not only the active one: History lists them all. `delete_chat(key)` (`sessions.rs`) does what `delete_session` does without switching worktrees, and leaves a blank chat when it deletes a worktree's last one. The delete confirmation now calls it.
- Export as Markdown no longer opens the chat first. A chat that isn't loaded is read from its file and the chat stays archived. A remote chat that was never opened can't be read this way, so its Export item is disabled with a hint. The menu command and the left sidebar's row menu use the same `export_chat_markdown(key)`.
- History leaves out worker chats shown above their lead's composer and blank chats that were never sent, as the left sidebar does.
- Review fix (S2): "Show N more work trees…" under a project no longer opens History, which lists chats only, so a sixth work tree without chats was unreachable. It lists every work tree of the project in the left sidebar (`show_more_worktrees`; `SidebarState.expanded_worktrees`, not saved) until "Show fewer work trees"; ⌥⌘← / → step through them too. "Show N more chats…" under a checkout whose tabs have not loaded still opens History on the project.

- Resolved: merged into `andreeib/tab-layout` in `394bfc0`; code review fixes in `3487445`.
