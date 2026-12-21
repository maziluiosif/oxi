# 21: Chat status and outcome

**What to build:** Every chat shows one status from Orca's vocabulary on its tab and sidebar row: NeedsYou, Working, Monitoring, Failed, Stopped, Done or Idle. The last outcome survives restarts, so failed chats stay visible. Notifications follow the same rules as today, plus a short delay for Finished and none for owned chats.

**Blocked by:** 09 (Chat tabs per worktree)

**Status:** resolved

**Spec:** `../spec.md`. User stories 45 (status glyph), 101, 102, 103, 104, 105, 111, 112, 113, 114. Decisions Q31/Q42.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (run state, Working inputs); Notifications.

- [x] A status is computed from a plain signals struct, first match wins, exactly as the spec's table.
- [x] `last_outcome` is persisted per chat tab: Cancelled → Stopped, Failed → Failed, anything else → Done; an agent disconnect sets Failed; a local Stop sets Stopped before the run entry is pruned; a crash journal restored at startup sets Failed.
- [x] Save, rename and title errors never make a chat Failed.
- [x] Tabs and chat rows show the glyphs from theme tokens (amber spinner, activity icon, orange "?", red dot, grey dot, emerald dot), adding missing tokens.
- [x] Finished notifications wait 1.5 s and are dropped if the chat resumes working; owned chats are never notified; other notification rules are unchanged.
- [x] Unit tests cover status priority and the outcome mapping; the tab-strip smoke test shows each glyph.

## Comments

- Landed: pure `layout/status.rs` (`Outcome`, `ChatSignals`, `ChatStatus`, `LayoutStore::record_outcome`); `Tab.last_outcome`, saved as `last_outcome` on chat tabs in `layout.json` (an unknown value is ignored, the tab kept). App side in `src/app/agent_status.rs`: `chat_signals`/`chat_status(wi, si)`, `record_outcome(key, ..)`, `turn_outcome`, `mark_crashed_turns_failed`, `paint_status_glyph`. Outcomes are recorded from `Finished`, the mid-turn disconnect, local Stop (before the prune) and crash recovery. Glyphs sit between the provider icon and the title on tabs and replace the sidebar row's bullets; tokens `c_agent_working/question/failed/stopped/done` are in `theme/palette.rs` (failed = danger, stopped = text_faint). Finished notifications wait in `OxiApp.finished_notices` (`notify::FINISHED_DELAY`) and are dropped if the chat is NeedsYou, Working or Monitoring by then; `notifies()` refuses owned chats for every kind.
- The outcome lives on the chat tab, as the spec's schema has it. A chat with no tab (worktree list not loaded, archived) keeps none and shows Idle until a turn ends on a tab.
- Crash journals: `recover_interrupted_run` sets Failed when it restores a journal, but chats are read lazily (and daemon chats are recovered by the daemon). So start-up also runs `mark_crashed_turns_failed`, which reads each local chat tab's journal with a new read-only `run_journal::left_unfinished` and leaves it for the chat to report when read.
- Stop records Stopped only if a turn was waiting; stopping an idle chat keeps its outcome. A daemon chat's Stop comes back as `Finished(Cancelled)`, so it is Stopped too.
- The stream-error bullet on sidebar rows is gone (stream_error is not a status input). The silent-agent warning dot still replaces the spinner. The Inbox, `session_row_has_error` in the sidebar listing, and the unseen row highlight are unchanged (ticket 22).
- Each glyph is an accessibility node labelled `Status: <name>` with a hover text; the smoke tests query those. Monitoring in the strip test uses a remote worktree, whose background tools are a run-state flag.
- `AppFacts.busy` (chat_tabs.rs) still reads run state its own way and never reports Monitoring; ticket 10 owns it and could use `chat_status`.

- Resolved: merged into `andreeib/tab-layout` in `0cd5e8d`; code review fixes in `3487445`.
