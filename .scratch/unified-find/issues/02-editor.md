# 02: The editor's find and replace

**What to build:** the editor uses the shared bar, with the replace row.

**Blocked by:** 01

**Status:** resolved

**Spec:** `../spec.md`. Sections "The bar", "Keys", "Matches are never hidden by the bar". Decisions Q2, Q3.

## Acceptance

- [x] The bar floats at the top right of the editor, also in diff mode, and opening it doesn't move the text.
- [x] The chevron and the replace shortcut show the replace row. Replace and replace all are icon buttons with tooltips, disabled without matches.
- [x] Enter in the Replace field replaces one, ⌥⌘Enter (Ctrl+Alt+Enter) replaces all, and Tab moves between the two fields.
- [x] The current match is never under the bar, including on the first lines of a file and with the replace row open.
- [x] The count and errors read as in the spec. "No results" and "12 found" are gone.
- [x] The bar stays clear of the minimap, scroll bar and change marks.
- [x] Incremental search from the caret, `$1` replacements, scratchpad autosave, and one search per group work as before.
- [x] `render_find_replace`'s old drawing and `find_panel_height` are gone.

## Notes

- `toggle_button`, `ToggleLabel` and `query_field` are shared with Find in Files; they move beside the bar.
- `demo_recording.rs` sets the editor's find fields directly.

## Comments

The editor's side is `src/app/file_explorer/find_replace.rs`: each group's search, and `render_find_bar` over the text that was just drawn. `editor_body.rs` tells it where the text and the current match are (`FindView`). The tests are in `find_tests.rs` beside it.

Choices:

- The bar's pane is the line numbers and the text, so in a narrow group it has more room. It stays off the minimap, the scroll bars and a diff's change marks.
- Opening the bar scrolls nothing, unlike before. The current match is the first one from the caret. If it isn't in view, the first step (or Replace) goes to it instead of past it.
- Escape selects the match the user typed or stepped to, as before. Opening and closing the bar alone leaves the caret where it was, and closing no longer scrolls a match that is in view.
- The bar goes to the bottom only where it would cover the match (see the spec). In a pane too low for either place, opening it scrolls the match clear.
- ⌘F keeps the Replace row as it was left. It used to close it. ⌘F in an open bar selects the query and stays at the current match.
- Following the spec's "not shared", a new group starts with an empty query and the options off. It used to copy those of the group beside it.
- Another tab in front of a group with an open bar is searched from its own caret, so Replace can't change a match there that was never shown.
- ⌘F does nothing over an image, a Markdown preview or a staged diff. Over a staged diff, Replace used to change the working file unseen.

Also fixed: typing or deleting text next to non-ASCII characters with Find open could panic (`paint_find_matches`).

Gap: after ⌘F in a pane with no room for the bar, nothing has the keys until Escape or a click, so that a query typed blind doesn't end up in the file.

Changed by the review:

- Escape belongs to the group in focus. In the composer it no longer closes the bar of a file beside it, nor moves the keys there. A bar that isn't drawn, as over an image or behind another tab, leaves Enter and Escape to what shows.
- Closing the bar selects the match only in the file that was searched, not in one that came to the front since.
- ⌘F takes a selection of up to 1000 characters, like the terminal. It was 200 bytes. This goes for ⌘⇧F too.
- The search is a struct now, `EditorFind` in `find_replace.rs`.
