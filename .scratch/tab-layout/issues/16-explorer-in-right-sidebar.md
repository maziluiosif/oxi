# 16: Explorer in the right sidebar

**What to build:** The file explorer and search move from left-sidebar modes into the right sidebar's Explorer tab, with a Files | Search toggle. Find References results show under Search. The left sidebar loses its modes and is only the navigator.

**Blocked by:** 15 (Right sidebar with Source Control)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 1, 27, 130 (⌘E, ⌘⇧F). Decisions Q10, Q15.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (Explorer and Search); State being replaced (SidebarMode).

- [ ] The Explorer tab shows Files and Search behind a toggle; Find in Files and Find References results appear under Search.
- [ ] The sidebar mode is gone; the left sidebar shows only the navigator.
- [ ] ⌘E (Ctrl+E) focuses Explorer Files; ⌘⇧F (Ctrl+Shift+F) focuses Search.
- [ ] File-explorer tests are updated for the new location.
