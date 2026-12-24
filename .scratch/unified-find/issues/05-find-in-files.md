# 05: Find in Files styling

**What to build:** Find in Files looks like the find bar.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Find in Files". Decision Q13.

## Acceptance

- [ ] The Search, Replace, include and exclude fields and the toggles use the bar's styling, including the red border for an invalid regex.
- [ ] Replace all uses the bar's replace-all icon and is visibly disabled when it can't run.
- [ ] The confirmation, shortcuts, results, keyboard navigation and Find References work as before.
- [ ] No find styling is left that only one surface uses, unless it needs it.

## Notes

- `render_search_fields` in `src/app/file_explorer/project_search.rs`. Today a click on Replace all does nothing, without saying so, while a search is running or nothing was found.
