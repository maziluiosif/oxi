# 09: Chat tabs per worktree

**What to build:** The centre gets a tab strip, and each worktree has its own set of chat tabs. The left sidebar becomes a Project → Worktree → Chat navigator whose chat rows are exactly the worktree's chat tabs. Switching worktree restores its tabs and active tab. On first launch, migration keeps current chats as tabs and archives the rest with a one-time notice; chats from other clients appear as tabs through reconcile. The layout is saved and restored across restarts. Other centre content (files, diffs, splits) stays as today until later tickets.

**Blocked by:** 01 (Layout module core); 02 (Reconcile and migration functions); 03 (layout.json persistence)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 1–4, 6–11, 15 (except Open in split view), 16, 17, 19, 20, 21, 22, 40, 45 (icon and title), 46, 54, 58 (Close, Rename, Copy Path), 86, 88, 90, 115, 119, 120, 121, 122, 124–128, 131 (⌘N), 133, 134. Decisions Q2, Q3, Q8, Q15, Q19, Q26, Q28, Q41, Q43, Q49, Q60, Q62.

**Code map:** `../code-map.md`, sections: Framework and layout; Chats, worktrees and the sidebar; State being replaced; Key handling sites; Existing tests and demos to update.

- [ ] The left sidebar shows Project → Worktree → Chat, with the main checkout always a worktree row (branch plus a "main" badge, or the folder name for a non-git project); archived and owned chats are not listed; hidden worker worktrees stay hidden; Inbox, pinned projects, "Show N more…" and sort modes still work.
- [ ] Clicking a chat row switches worktree if needed and focuses its tab; clicking a worktree row restores its active tab.
- [ ] Chat tabs show the provider icon and title; renaming the tab renames the chat; the strip scrolls on overflow and has a ⌄ dropdown.
- [ ] The current chat (and today's chat index and session key, now a derived cache) follows the active tab as in Q62; code paths that need it handle None.
- [ ] ⌘N opens a new chat tab at the end of the active group; forking puts the fork after its source; creating a worktree switches to it with one chat tab; opening an owned chat from its lead gives a view-only tab that is not saved.
- [ ] Ctrl+Tab / Ctrl+⇧Tab (and ⌘⇧]/[ on Mac) and ⌘1–9 (Alt+1–9 off Mac) step and select tabs; ⌥⌘→/← (Ctrl+PageDown/PageUp) step sidebar rows and focus the matching tab; ⌘⇧O jumps to any non-archived chat in any worktree. Off-Mac Fold/Unfold, nth-project and server shortcuts are unchanged.
- [ ] On first launch migration runs per worktree as its chat list loads and the "N older chats moved to History" notice appears once; a worktree seen later is migrated without a notice; reconcile adds chats from other clients and keeps an unreachable remote's tabs.
- [ ] Tabs and active tabs are restored after restart from `layout.json`. Restored chat tabs start from the session header only; a chat's messages load the first time its tab is shown and stay loaded while it is open (Q60). Restoring never starts an agent.
- [ ] Sidebar stepping tests are updated; a UI smoke test shows the sidebar listing a worktree's chat tabs in strip order.
