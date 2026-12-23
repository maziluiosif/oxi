# 03: Drop zones

**What to build:** dragging a tab over any pane shows where it will go, and dropping it splits that side or moves the tab in.

**Blocked by:** 02

**Status:** resolved

**Spec:** `../spec.md`. Section "Dropping a tab". Decisions Q1–Q3, Q7, Q8.

## Acceptance

- [x] Each pane has the five zones, and left and right win in the corners. The right-quarter zone is gone.
- [x] The highlight shows half the pane for an edge and the whole content for the middle. The drop does what the highlight showed.
- [x] An edge whose halves would be under 300 × 200 px acts as the middle.
- [x] A pane's only tab can't split its own pane, but can split another. A drop that would change nothing isn't offered.
- [x] The band under the strip of the tab's own pane doesn't split.
- [x] Ordering tabs in a strip, dropping after its last tab and moving between strips work as before, in lower strips too.
- [x] Esc, or a drop outside every zone, changes nothing.
- [x] It works over web pages and terminals.
- [x] After a drop the tab is in front and focused.

## Notes

- `drop_tab_on_a_group` in `src/app/groups.rs`. Put the zone choice in a pure function.

## Comments

`drop_tab_on_a_group` moved to `src/app/groups/drop_zones.rs`. The zone choice is `zone(group, pointer, own, can_split)` there, a pure function that returns `Zone::Edge(side)`, `Zone::Middle` or None. An edge sends `Command::SplitGroup`, the middle `Command::Move`.

Choices:

- A corner belongs to its left or right edge even when that edge isn't offered: it is then part of the middle, not of the top or bottom edge. So in a pane under 601 px wide, the top and bottom edges don't reach the corners. **For the maintainer to say** if they should.
- The highlight for an edge covers half the pane with its strip; the one for the middle leaves the strip out.
- `Layout::can_split` decides what changes nothing. In `a | (b | c)`, dropping `a`'s only tab on the left edge of `b` is offered: the order stays but the sizes change (see ticket 01).

Also fixed: a program in a terminal that asked for the mouse, such as vim or htop, got the moves of a tab dragged over it and the button's release when it was dropped there (`handle_mouse` in `src/terminal.rs`). After Esc, with the button still down, it still gets them.

For the code map: the entry on groups still describes the right quarter, and its test list names the drag tests that were in `pane_tests.rs`.

Tests:

- `groups/drop_zones/tests.rs` has the zones without UI. `groups/drop_tests.rs` drags tabs in the window: the highlight, each edge, the middle, only tabs, Esc and misses, and lower strips. `groups/content_tests.rs` drops a tab over each kind of content, and each kind of tab on an edge.
- The two tests of the right quarter are replaced. `insertion_line_x` in `pane_tests.rs` now lets go in the middle of the pane: it did so at its bottom, which splits it now.

Gaps:

- Seen only through the test harness, pictures included. Native web pages aren't tested under a drag there; that they hide during one is an older test in `browser_tabs/tests.rs`.
