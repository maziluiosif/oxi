# 02: The editor's find and replace

**What to build:** the editor uses the shared bar, with the replace row.

**Blocked by:** 01

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "The bar", "Keys", "Matches are never hidden by the bar". Decisions Q2, Q3.

## Acceptance

- [ ] The bar floats at the top right of the editor, also in diff mode, and opening it doesn't move the text.
- [ ] The chevron and the replace shortcut show the replace row. Replace and replace all are icon buttons with tooltips, disabled without matches.
- [ ] Enter in the Replace field replaces one, ⌥⌘Enter (Ctrl+Alt+Enter) replaces all, and Tab moves between the two fields.
- [ ] The current match is never under the bar, including on the first lines of a file and with the replace row open.
- [ ] The count and errors read as in the spec. "No results" and "12 found" are gone.
- [ ] The bar stays clear of the minimap, scroll bar and change marks.
- [ ] Incremental search from the caret, `$1` replacements, scratchpad autosave, and one search per group work as before.
- [ ] `render_find_replace`'s old drawing and `find_panel_height` are gone.

## Notes

- `toggle_button`, `ToggleLabel` and `query_field` are shared with Find in Files; they move beside the bar.
- `demo_recording.rs` sets the editor's find fields directly.
