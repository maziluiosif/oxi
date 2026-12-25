# 01: Search tab

**What to build:** the whole spec: Search is its own right sidebar tab after Explorer, and the `Files | Search` toggle is gone.

**Blocked by:** none

**Status:** ready-for-agent

**Spec:** `../spec.md`, all of it. It is one ticket because every step in between would leave a half-moved panel.

## Acceptance

- [x] The tab bar shows Explorer, Search, Source Control, History. The toggle and its view state are gone.
- [x] ⌘⇧F, ⇧F12 and "Find in Folder…" select Search. ⌘E, "Reveal in Explorer", new file, new folder and rename select Explorer. The menu's check marks follow.
- [x] A click on the Search tab focuses the query and keeps the query, filters and results. With references listed it focuses the results, and no focus request is left behind.
- [x] Search is remembered across launches. Restoring it doesn't take the focus.
- [x] A settings file with an unknown sidebar tab keeps its other settings (what an older oxi does with `search`).
- [x] "Filter files" has a funnel icon with an accessible name, and it renders in the bundled icon font.
- [x] Explorer's buttons are right-aligned in their row. Search has no toolbar row; its two buttons are on the summary line, only with results, for references too.
- [x] At 240 px, idle and with git busy, all icons and the refresh button are visible and nothing overlaps. The title is cut with "…".
- [x] Tests go through the whole window, as the spec's Testing Decisions say.
- [x] `../../tab-layout/spec.md` (story 27, Q10) and `../../tab-layout/code-map.md` describe the new tabs.

## Notes

- The tab bar and the toggle: `src/app/right_sidebar.rs` (`ExplorerView`, `RightSidebarState`, `show_explorer`, `explorer_shown`). The setting: `RightSidebarTab` in `src/settings/app_settings/types.rs`.
- The toolbars: `render_explorer_actions` in `src/app/file_explorer/explorer_tree.rs`; `render_project_search` in `src/app/file_explorer/project_search.rs`.
- `focus_query` is only taken by `render_search_fields`, which isn't drawn while references are listed.
- Callers to follow: `git grep -nE 'ExplorerView|show_explorer|explorer_shown'`.
- The whole-window tests to copy: `src/app/file_explorer/project_search_tests.rs`.

## Comments

**What landed.** `RightSidebarTab::Search` (saved as `search`) comes after Explorer. `ExplorerView` and its toggle are gone; the questions are now `explorer_shown` and `search_shown`. "Collapse all" and "Clear results" are drawn with the count (`render_results_line`), so both have accessible names now. The tab bar lays out its buttons first and gives the title what is left (`tab_title`). `ICON_FILTER` is the funnel.

**Measured** in the whole window with its top-right toggle, in points from the sidebar's left edge at 240 px, Source Control selected:

| | tabs | title | spinner | Refresh | window toggle |
|---|---|---|---|---|---|
| idle | 8 to 122 | 128 to 164, "Sou…" | none | 172 to 194 | 204 to 232 |
| git busy | 8 to 122 | 128 to 148, "S…" | 154 to 166 | 172 to 194 | 204 to 232 |

"Source Control" shows in full from about 297 px. At 360 px "refresh" fits beside it too.

**Deviations and additions**

- Search starts with the same 8 px gap under the tab bar as History. Without it the query field touches the selected tab and the window's toggle.
- The spinner has an accessible name, and its hover text says what git is doing, because the text beside it can be gone.
- `README.md` lists the four tabs.

**Not changed.** In Source Control at 240 px, "Review" and the discard-all button under the tab bar are cut at the window's edge. They were on the integration branch too.

**After the first review**

- ⌘⇧F goes back to the text search when references are listed (the spec's Q8). At first it gave the results the keys, like a click on the tab.
- Going back to a query whose results are still listed, with ⌘⇧F on a selection or by undoing an edit at once, left ↑, ↓, Enter and "Replace all" dead until the next edit. It was so before this ticket too. Fixed in `update_project_search`.
- Enter on the already selected Search tab only gives the references the keys. It also folded the selected file or opened the selected hit.
- The tests of this ticket and the ones it touched save the sidebar in settings of their own.
- "Filter files" is named by its button; the funnel's own name is "Filter".
