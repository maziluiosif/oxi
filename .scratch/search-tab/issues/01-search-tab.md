# 01: Search tab

**What to build:** the whole spec: Search is its own right sidebar tab after Explorer, and the `Files | Search` toggle is gone.

**Blocked by:** none

**Status:** ready-for-agent

**Spec:** `../spec.md`, all of it. It is one ticket because every step in between would leave a half-moved panel.

## Acceptance

- [ ] The tab bar shows Explorer, Search, Source Control, History. The toggle and its view state are gone.
- [ ] ⌘⇧F, ⇧F12 and "Find in Folder…" select Search. ⌘E, "Reveal in Explorer", new file, new folder and rename select Explorer. The menu's check marks follow.
- [ ] A click on the Search tab focuses the query and keeps the query, filters and results. With references listed it focuses the results, and no focus request is left behind.
- [ ] Search is remembered across launches. Restoring it doesn't take the focus.
- [ ] A settings file with an unknown sidebar tab keeps its other settings (what an older oxi does with `search`).
- [ ] "Filter files" has a funnel icon with an accessible name, and it renders in the bundled icon font.
- [ ] Explorer's buttons are right-aligned in their row. Search has no toolbar row; its two buttons are on the summary line, only with results, for references too.
- [ ] At 240 px, idle and with git busy, all icons and the refresh button are visible and nothing overlaps. The title is cut with "…".
- [ ] Tests go through the whole window, as the spec's Testing Decisions say.
- [ ] `../../tab-layout/spec.md` (story 27, Q10) and `../../tab-layout/code-map.md` describe the new tabs.

## Notes

- The tab bar and the toggle: `src/app/right_sidebar.rs` (`ExplorerView`, `RightSidebarState`, `show_explorer`, `explorer_shown`). The setting: `RightSidebarTab` in `src/settings/app_settings/types.rs`.
- The toolbars: `render_explorer_actions` in `src/app/file_explorer/explorer_tree.rs`; `render_project_search` in `src/app/file_explorer/project_search.rs`.
- `focus_query` is only taken by `render_search_fields`, which isn't drawn while references are listed.
- Callers to follow: `git grep -nE 'ExplorerView|show_explorer|explorer_shown'`.
- The whole-window tests to copy: `src/app/file_explorer/project_search_tests.rs`.
