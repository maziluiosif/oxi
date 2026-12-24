# 05: Find in Files styling

**What to build:** Find in Files looks like the find bar.

**Blocked by:** 02

**Status:** resolved

**Spec:** `../spec.md`. Section "Find in Files". Decision Q13.

## Acceptance

- [x] The Search, Replace, include and exclude fields and the toggles use the bar's styling, including the red border for an invalid regex.
- [x] Replace all uses the bar's replace-all icon and is visibly disabled when it can't run.
- [x] The confirmation, shortcuts, results, keyboard navigation and Find References work as before.
- [x] No find styling is left that only one surface uses, unless it needs it.

## Notes

- `render_search_fields` in `src/app/file_explorer/project_search.rs`. Today a click on Replace all does nothing, without saying so, while a search is running or nothing was found.

## Comments

The form is `render_search_fields` in `src/app/file_explorer/project_search.rs`. Everything it draws comes from `src/ui/find_bar.rs`: `query_field`, `option_toggles`, `replace_chevron` and `icon_button`, which the bar itself uses too. The form's own field, toggle row and button are gone. The tests are in `project_search_tests.rs` beside it.

Choices:

- The options' shortcuts (⌥⌘R and so on) don't work in the form, as before, so its tooltips don't name them.
- Replace all is off while a search waits or runs, and when nothing was found.
- A disabled button was painted in almost the color of an enabled one. The bar's buttons are now dimmed when they are off, so this also changes ↑, ↓, replace and replace all in the bar.
- The chevron doesn't move the keys to the Replace field, as before. In the bar it does.

Also fixed in the shared parts:

- Tab stopped once more at each query field, on the frame behind the text. This also happened in a bar without the Replace row.
- Pressing the chevron from the keyboard lost the focus, because its id changed with its name.
