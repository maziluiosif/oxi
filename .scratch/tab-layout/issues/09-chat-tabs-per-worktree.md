# 09: Chat tabs per worktree

**What to build:** The centre gets a tab strip, and each worktree has its own set of chat tabs. The left sidebar becomes a Project → Worktree → Chat navigator whose chat rows are exactly the worktree's chat tabs. Switching worktree restores its tabs and active tab. On first launch, migration keeps current chats as tabs and archives the rest with a one-time notice; chats from other clients appear as tabs through reconcile. The layout is saved and restored across restarts. Other centre content (files, diffs, splits) stays as today until later tickets.

**Blocked by:** 01 (Layout module core); 02 (Reconcile and migration functions); 03 (layout.json persistence)

**Status:** resolved

**Spec:** `../spec.md`. User stories 1–4, 6–11, 15 (except Open in split view), 16, 17, 19, 20, 21, 22, 40, 45 (icon and title), 46, 54, 58 (Close, Rename, Copy Path), 86, 88, 90, 115, 119, 120, 121, 122, 124–128, 131 (⌘N), 133, 134. Decisions Q2, Q3, Q8, Q15, Q19, Q26, Q28, Q41, Q43, Q49, Q60, Q62.

**Code map:** `../code-map.md`, sections: Framework and layout; Chats, worktrees and the sidebar; State being replaced; Key handling sites; Existing tests and demos to update.

- [x] The left sidebar shows Project → Worktree → Chat, with the main checkout always a worktree row (branch plus a "main" badge, or the folder name for a non-git project); archived and owned chats are not listed; hidden worker worktrees stay hidden; Inbox, pinned projects, "Show N more…" and sort modes still work.
- [x] Clicking a chat row switches worktree if needed and focuses its tab; clicking a worktree row restores its active tab.
- [x] Chat tabs show the provider icon and title; renaming the tab renames the chat; the strip scrolls on overflow and has a ⌄ dropdown.
- [x] The current chat (and today's chat index and session key, now a derived cache) follows the active tab as in Q62; code paths that need it handle None.
- [x] ⌘N opens a new chat tab at the end of the active group; forking puts the fork after its source; creating a worktree switches to it with one chat tab; opening an owned chat from its lead gives a view-only tab that is not saved.
- [x] Ctrl+Tab / Ctrl+⇧Tab (and ⌘⇧]/[ on Mac) and ⌘1–9 (Alt+1–9 off Mac) step and select tabs; ⌥⌘→/← (Ctrl+PageDown/PageUp) step sidebar rows and focus the matching tab; ⌘⇧O jumps to any non-archived chat in any worktree. Off-Mac Fold/Unfold, nth-project and server shortcuts are unchanged.
- [x] On first launch migration runs per worktree as its chat list loads and the "N older chats moved to History" notice appears once; a worktree seen later is migrated without a notice; reconcile adds chats from other clients and keeps an unreachable remote's tabs.
- [x] Tabs and active tabs are restored after restart from `layout.json`. Restored chat tabs start from the session header only; a chat's messages load the first time its tab is shown and stay loaded while it is open (Q60). Restoring never starts an agent.
- [x] Sidebar stepping tests are updated; a UI smoke test shows the sidebar listing a worktree's chat tabs in strip order.

## Comments

What landed (`src/app/chat_tabs.rs`, `src/app/tab_strip.rs`, tests in `src/app/chat_tabs/tests.rs`):
- `OxiApp.layouts` holds the `LayoutStore` and `layout.json`. Local worktrees are reconciled or migrated at start (`restore_layouts`), remote ones on their first chat list, folders added later when added. The notice "N older chats moved to History" is set once, on the launch that sets `migrated_v1`. Migration archives go to settings' `archived` and `layout.json`'s `archived_at`. Disk sync, remote lists, the sidebar's Archive/Unarchive and an unarchiving send run the live reconcile (`chats_refreshed`). The file is written with the debounce and flushed at quit. Tests never read or write the real file (`Layouts::json` is `None` under `cfg(test)`).
- `ChatRef::InMemory(u64)` holds `ChatId::raw()` (new in `model.rs`); the layout module stays free of `crate::`. A new chat's tab is upgraded to its session file by `follow_layout` once the file exists.
- The current chat: `select_session_in_workspace` opens or focuses the chat's tab, and `follow_layout` (every frame) points `Workspace.active` at each worktree's current chat (Q62). ⌘N opens at the end of the active group, a fork right after its source (`new_chat_at(Place::After(..))`), a created worktree gets its entry with one chat tab, an owned chat (`SessionConfig.lead`, or a local worker) gets a view-only tab that the sidebar leaves out.
- Sidebar: a loaded worktree's chat rows are its chat tabs in strip order. The main checkout is always a row (branch plus "main", or the folder name). A project row folds and unfolds.
- Strip: provider icon and title, highlighted active tab, sideways scrolling, ⌄ menu, and a tab menu with Rename… (inline, renames the chat) and Copy Path.
- Keys: Ctrl+Tab / ⇧Tab and ⇧⌘] / [ step chat tabs (editor tabs while a document shows), ⌘1–9 / Alt+1–9 pick one, ⌥⌘← / → and Ctrl+PgDn / PgUp always step sidebar rows (editor tabs lost them), ⌘⇧O leaves archived chats out. The palette says Next / Previous Tab; the shortcuts sheet lists the tab keys.

Deviations and what is left:
- AC4 is not ticked: the current chat follows the active tab, but code that reads it still gets `active_session_key()` with no `None`. While closing a tab doesn't exist, the active worktree gets a chat tab whenever it has none (`follow_layout`, unless its open chat is archived or owned), and when the layout has no current chat the row cache simply keeps the chat it had. Ticket 10, which adds closing and the landing view, must drop that rule and route the readers of the current chat through the layout.
- Before a worktree's chat list has loaded (a remote that hasn't answered, a worker's work tree added at run time), the sidebar lists its chats the old way. A loaded worktree lists all its chat tabs, so "Show N more…" now applies to work trees only.
- The probe for a local worktree's reconcile runs on the UI thread at start (a `stat` per tab path); remote worktrees are not probed (unknown keeps).
- The tab menu's Close is left to ticket 10 (close = archive). Clicking an archived chat in the left sidebar's History or search opens it as a tab and unarchives it.
- `mod layout` keeps `allow(dead_code)` outside tests: closing, pinning, splits and the other tab kinds use the rest of it.

**Ticket 10 note (AC4):** the stopgap that gave the active worktree a chat tab is gone. `current_chat_key()` (`chat_close.rs`) is the layout's current chat, `None` on the landing view; `Workspace.active` / `active_session_key()` stay the row cache. The readers that act on the chat in front (chat find, prompt stepping, the chat menu actions, `active_chat_is_visible`, the header, the sidebar's selected row, the main area) ask `current_chat_key` instead. See ticket 10's comments.
- Review fix (S3): probes now run off the UI thread, as the spec says. `layout_chats_loaded` reconciles a saved layout at once with every path unknown (so its tabs stay), then `start_layout_probe` checks `paths_to_probe` on a thread of its own (`try_exists`; an error is unknown). `apply_layout_probes`, at the top of `logic`, reconciles the worktree again with the answers when they arrive (`LayoutStore::probe_answered`), so tabs of missing chats, files and directories go then. A migrated worktree is not probed (its tabs come from the chat list). Tests use `wait_for_layout_probes`. The crash-journal check in `session_infos` (migration's input) still stats on the UI thread; it is metadata for migration, not a reconcile probe.

- Resolved: merged into `andreeib/tab-layout` in `7873d3a`; code review fixes in `3487445`.
