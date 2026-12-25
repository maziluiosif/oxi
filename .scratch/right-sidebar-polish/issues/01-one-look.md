# 01: One look for the right sidebar's tabs

**What to build:** the whole spec.

**Blocked by:** none

**Status:** resolved

**Spec:** `../spec.md`, all of it.

## Acceptance

- [x] Explorer has no "Reveal active file" and no filter. Its four buttons are on the root's row, at the right end, and work.
- [x] A long root name is cut before the buttons at 240 px.
- [x] Search shows no text under its fields before a search.
- [x] All four tabs start at the same height under the tab bar.
- [x] Icon buttons, gaps, counts and "nothing found" texts follow the spec's table, from shared constants.
- [x] "Collapse all" and "Expand all" have double chevrons that render in the bundled icon font.
- [x] The search-tab spec and the tab-layout code map describe the result.

## Comments

- The shared values are the constants after `PADDING` in `src/app/right_sidebar.rs`.
- Explorer's buttons and root row have accessible names now ("New file" was announced as a glyph, "New folder" as "Add workspace").
- Source Control's Refresh is 2 px wider, so the tab's title has 2 px less. At 240 px with git busy it is down to "…"; its icon still names it on hover.
- `sidebar_text_field` is `CONTROL_HEIGHT` high (the spec's Q10). Settings' connector search uses it too, so that field is lower as well.
- Not changed: inline notices keep their 20 px "×", which the whole app shares.
