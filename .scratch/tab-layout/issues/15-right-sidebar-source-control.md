# 15: Right sidebar with Source Control

**What to build:** A tabbed right sidebar replaces the right git panel. Source Control (Changes, Branches, Git History, Compare) is its first tab. Its open state, width and selected tab are global and remembered, the window's corners toggle both sidebars, and focus mode hides both.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. User stories 23, 24, 25, 26, 31, 32, 39, 129, 130 (⌘B, ⌥⌘B, ⌘⇧B). Decisions Q10, Q35.

**Code map:** `../code-map.md`, sections: Framework and layout (git panel, window chrome, focus mode); Persistence (settings.json); State being replaced (git_ui.open).

- [x] The right sidebar has a tab bar; Source Control holds Changes, Branches, Git History (renamed from History) and Compare, and is disabled with a notice for non-git roots.
- [x] Its content follows the active worktree.
- [x] New settings keys hold its open state, width and selected tab; the git panel's open state and width migrate into them once, behind their own flag in settings.json; the first launch after the upgrade opens it.
- [x] ⌘B / ⌥⌘B (Ctrl+B / Ctrl+Alt+B) toggle the left and right sidebars; ⌘⇧B focuses Source Control; the top-left and top-right corners toggle the sidebars; focus mode hides both.
- [x] Settings migration tests cover the carried-over values.

## Comments

**Landed (ticket 15):**
- `src/app/right_sidebar.rs` holds the sidebar's on-screen state (`conv.right_sidebar`), its tab bar and its commands. It replaces `git_ui.open` / `git_ui.width`.
- Source Control is `render_source_control` in `git_panel.rs`. Its "History" sub-tab now reads "Git History". In a non-git root its tab is disabled and the body shows a "Not a git repository" notice.
- Content follows the active worktree through the existing `refresh_git_cwd` call on every worktree switch.
- New settings keys `right_sidebar_open`, `right_sidebar_width` and `right_sidebar_tab`, gated by the `layout_v1_migrated` flag. `load()` saves right after migrating so it runs once. Tests are in `settings/app_settings/tests.rs`; app-level and kittest smoke tests are in `right_sidebar.rs`.

**Deviations:**
- *The tab bar has one tab.* Explorer (16) and History (17) aren't built yet. For the same reason, the first launch opens on Source Control, not Explorer. Ticket 16 should change `RightSidebarTab::FIRST_LAUNCH` to `Explorer`. Phase 2 ships 15–17 together, so no user sees the interim state.
- *The open state isn't carried over as a value.* The first launch after the upgrade opens the sidebar whether `git_open` was true or false (Q35, story 25), so only the width is carried over. The old `git_open` / `git_width` keys are dropped on save.
- *A fresh install starts migrated with the sidebar closed,* as the git panel was. Only an existing `settings.json` without the flag (strict or lenient parse, profiles era, flat legacy) runs the migration.
- *⌥⌘B was the browser panel's shortcut.* The browser moved to ⌥⇧⌘B / Ctrl+Alt+Shift+B (recorded in the spec's keyboard table as a default).
- *⌘B keeps today's behaviour.* It toggles the left sidebar, switching it to Chats first if it was in Explorer or Search. Ticket 16 removes the modes, which leaves ⌘B as a plain toggle.
- *⌘⇧B shows Source Control and keeps it shown when pressed again.* The status bar's branch button still toggles Source Control on its Branches sub-tab.

- Resolved: merged into `andreeib/tab-layout` in `1f4564f`; code review fixes in `3487445`.
