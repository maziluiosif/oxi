# 17: Chat History in the right sidebar

**What to build:** Chat history moves from a left-sidebar mode into the right sidebar's History tab. It lists every chat of worktrees still in oxi, archived ones marked, with project and period filters and search. Clicking an archived chat brings it back as a tab in its own worktree.

**Blocked by:** 10 (Close archives, reopen, landing view); 15 (Right sidebar with Source Control)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 33, 34, 35, 36, 37, 38, 128 (notice opens History), 130 (⌘⇧H). Decisions Q9, Q36, Q59.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (History mode filters).

- [ ] History lists every chat of worktrees still in oxi, marks archived ones, and keeps the project and period filters and the search field.
- [ ] Clicking an archived chat unarchives it, switches to its worktree and opens it at the end of that worktree's active group; clicking an active chat focuses its tab.
- [ ] The context menu offers Open, Delete and Export as Markdown.
- [ ] ⌘⇧H opens History; ⌘⇧E opens it with search focused; the migration notice opens it.
- [ ] The left sidebar's History mode is removed.
