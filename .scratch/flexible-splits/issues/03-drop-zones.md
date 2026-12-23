# 03: Drop zones

**What to build:** dragging a tab over any pane shows where it will go, and dropping it splits that side or moves the tab in.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Dropping a tab". Decisions Q1–Q3, Q7, Q8.

## Acceptance

- [ ] Each pane has the five zones, and left and right win in the corners. The right-quarter zone is gone.
- [ ] The highlight shows half the pane for an edge and the whole content for the middle. The drop does what the highlight showed.
- [ ] An edge whose halves would be under 300 × 200 px acts as the middle.
- [ ] A pane's only tab can't split its own pane, but can split another. A drop that would change nothing isn't offered.
- [ ] The band under the strip of the tab's own pane doesn't split.
- [ ] Ordering tabs in a strip, dropping after its last tab and moving between strips work as before, in lower strips too.
- [ ] Esc, or a drop outside every zone, changes nothing.
- [ ] It works over web pages and terminals.
- [ ] After a drop the tab is in front and focused.

## Notes

- `drop_tab_on_a_group` in `src/app/groups.rs`. Put the zone choice in a pure function.
