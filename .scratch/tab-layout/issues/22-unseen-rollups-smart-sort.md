# 22: Unseen, roll-ups and Smart sort

**What to build:** A chat that finishes, fails or starts needing you while you aren't looking turns bold until you look at it, and that survives restarts. Worktree rows and collapsed project rows show the most urgent status among their chats. A new Smart sort raises whatever needs attention.

**Blocked by:** 21 (Chat status and outcome)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 18, 45 (bold), 58 (Mark Read/Unread), 106, 107, 108, 109, 110. Decisions Q31/Q42, Q50, Q58.

**Code map:** `../code-map.md`, sections: Notifications; State being replaced (completion_unseen).

- [ ] Unseen is set on entering Done, Failed or NeedsYou while the tab isn't visible in a focused window (active tab of a shown group, in the active worktree, not under Settings); never for Stopped or owned chats.
- [ ] Unseen clears whenever the tab is visible and the window focused, including when the window regains focus (Q58); Mark Read/Unread toggles it.
- [ ] Unseen is persisted in `layout.json` and restored; the old in-memory unseen flag is removed or becomes a view of it.
- [ ] Roll-ups: NeedsYou > Failed+unseen > Working > Monitoring > Done+unseen > Stopped / Failed seen > Idle / Done seen; rows are bold if any chat is unseen (Q50).
- [ ] Smart sort ranks needs-you, then unseen failures, then working/monitoring, then done-unseen, then last activity.
- [ ] Unit tests cover set/clear rules, roll-ups and the Smart sort key.
