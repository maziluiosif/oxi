# 22: Unseen, roll-ups and Smart sort

**What to build:** A chat that finishes, fails or starts needing you while you aren't looking turns bold until you look at it, and that survives restarts. Worktree rows and collapsed project rows show the most urgent status among their chats. A new Smart sort raises whatever needs attention.

**Blocked by:** 21 (Chat status and outcome)

**Status:** resolved

**Spec:** `../spec.md`. User stories 18, 45 (bold), 58 (Mark Read/Unread), 106, 107, 108, 109, 110. Decisions Q31/Q42, Q50, Q58.

**Code map:** `../code-map.md`, sections: Notifications; State being replaced (completion_unseen).

- [x] Unseen is set on entering Done, Failed or NeedsYou while the tab isn't visible in a focused window (active tab of a shown group, in the active worktree, not under Settings); never for Stopped or owned chats.
- [x] Unseen clears whenever the tab is visible and the window focused, including when the window regains focus (Q58); Mark Read/Unread toggles it.
- [x] Unseen is persisted in `layout.json` and restored; the old in-memory unseen flag is removed or becomes a view of it.
- [x] Roll-ups: NeedsYou > Failed+unseen > Working > Monitoring > Done+unseen > Stopped / Failed seen > Idle / Done seen; rows are bold if any chat is unseen (Q50).
- [x] Smart sort ranks needs-you, then unseen failures, then working/monitoring, then done-unseen, then last activity.
- [x] Unit tests cover set/clear rules, roll-ups and the Smart sort key.

## Comments

- **Landed.** `Tab.unseen` is saved as the chat kind's `unseen` in `layout.json`. The rules live in `layout/status.rs`. `LayoutStore::watch_chat(root, tab, status, looking)` runs every frame for every chat tab, through `OxiApp::watch_unseen` in `logic`. Entering Done, Failed or NeedsYou while nobody looks sets the flag, never for Stopped or view-only (owned) tabs. The status a tab shows the first time it is watched (at start, or when its tab opens) does not count as entering it. `set_unseen` is Mark Read/Unread, in the tab's menu as "Mark as Read" / "Mark as Unread". Roll-ups are `roll_up` → `RollUp { status, unseen }`, and Smart's key is `RollUp::smart_key(last_activity)`. `SidebarSort::Smart` sorts projects and work trees. `completion_unseen` is removed, and every reader goes through `chat_unseen(wi, si)`.
- **Deviation (Q58 vs Mark Unread):** unseen clears when a look *starts*: the tab becomes visible, or the window regains focus. It does not clear on every frame the user keeps looking. With a per-frame clear, Mark Unread on the tab in front would undo itself on the next frame. Nothing else can set the flag while the user is looking (the watcher never sets it during a look), so the observable behaviour matches Q58.
- **Choice:** a crash journal found at start (`mark_crashed_turns_failed`) also marks the chat unseen, because it failed while nobody looked. The open chat clears on the first focused frame.
- **Choice:** worktree and folded project rows draw the roll-up glyph at their right edge. It replaces the folded summary's needs-you dot and running spinner with its count. The tooltip keeps the "N need you · M running" counts. A row goes bold while a chat under it is unseen: a worktree's branch switches from monospace to the semibold face, and a project title brightens because it is already semibold.
- **Choice:** a chat without a tab (archived, or in a worktree whose chat list hasn't loaded) is never unseen. Sidebar tests that marked such chats now give the worktree its tabs first. The test of the pre-load "Show N more" listing uses an approval instead, and so does the ignored worktree-sidebar demo. The project-sidebar demo loads the blog's tabs before marking its chat unseen. Both demos need re-rendering.

- Resolved: merged into `andreeib/tab-layout` in `46ffca5`; code review fixes in `3487445`.
