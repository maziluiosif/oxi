# 21: Chat status and outcome

**What to build:** Every chat shows one status from Orca's vocabulary on its tab and sidebar row: NeedsYou, Working, Monitoring, Failed, Stopped, Done or Idle. The last outcome survives restarts, so failed chats stay visible. Notifications follow the same rules as today, plus a short delay for Finished and none for owned chats.

**Blocked by:** 09 (Chat tabs per worktree)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 45 (status glyph), 101, 102, 103, 104, 105, 111, 112, 113, 114. Decisions Q31/Q42.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (run state, Working inputs); Notifications.

- [ ] A status is computed from a plain signals struct, first match wins, exactly as the spec's table.
- [ ] `last_outcome` is persisted per chat tab: Cancelled → Stopped, Failed → Failed, anything else → Done; an agent disconnect sets Failed; a local Stop sets Stopped before the run entry is pruned; a crash journal restored at startup sets Failed.
- [ ] Save, rename and title errors never make a chat Failed.
- [ ] Tabs and chat rows show the glyphs from theme tokens (amber spinner, activity icon, orange "?", red dot, grey dot, emerald dot), adding missing tokens.
- [ ] Finished notifications wait 1.5 s and are dropped if the chat resumes working; owned chats are never notified; other notification rules are unchanged.
- [ ] Unit tests cover status priority and the outcome mapping; the tab-strip smoke test shows each glyph.
