# 28: One back / forward history for every worktree

**What to build:** Go Back and Go Forward retrace the tabs shown in any worktree, switching worktree (and server) when the step leads there. The buttons move from the tab strip to the right of the left sidebar's header, or beside its toggle while the sidebar is hidden. This replaces ticket 13's "one history per worktree".

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. User story 59; "Opening tabs", Back/forward.

**Code map:** `../code-map.md`, sections: Editor and diffs, The tab strip, Window chrome.

- [x] One history across local and remote worktrees, 100 steps each way, in memory only. No setting for the old behaviour.
- [x] Switching worktree is one step, from the tab in front in one to the tab in front in the other, whatever caused the switch. The worktree restored at startup is no step.
- [x] Tabs coming to the front of a background worktree are never recorded.
- [x] An empty worktree is not a stop: back leaves it, and neither way returns to it.
- [x] A closed file, diff, commit or the scratchpad comes back as a preview in its own worktree; closed chats, terminals and untitled buffers are skipped. A removed worktree's steps are dropped.
- [x] Going to a remote worktree whose connection failed still goes there, and retries the connection.
- [x] The buttons sit at the right of the left sidebar's header, and beside its toggle while the sidebar is hidden (or too narrow to keep them apart); they stay over the landing view; Settings hides them. The tab strip has none.
- [x] The left sidebar is never narrower than the controls over its header (166 px on macOS, 120 px elsewhere as before).

## Comments

- Decided with the user: replace rather than add a setting; no destination in the tooltips; no shortcut, menu entry or mouse side buttons in this ticket; ⌘⇧T stays per worktree.
- **What landed.** `src/app/layout/history.rs`: `History` on `LayoutStore`. The app says which worktree is in front every frame (`watch_front_tab` → `LayoutStore::watch_front`), and the store notes the tab in front after each command there. `LayoutStore::go(back)` takes the step and returns the worktree and an ordinary command (`Focus` or `Preview`) to show the tab, so `Command::Back` / `Forward` are gone. `go_through_tabs` (`tab_strip.rs`) switches worktree and applies it. Buttons: `window_chrome::history_buttons`, drawn by `render_history_buttons`.
- A worktree whose tabs have not loaded (a remote one before its server answers) counts like an empty one: back returns to the tab left.
