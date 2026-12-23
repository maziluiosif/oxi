# 02: Draw nested groups

**What to build:** the centre draws any split tree, with a divider for each split, and never hides a group.

**Blocked by:** 01, and ticket 27 of `../../tab-layout/issues/`

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Resizing". Decisions Q9, Q10.

## Acceptance

- [ ] Every group of a nested layout is drawn with its strip, content and focus line. Dividers and panes meet exactly, on whole points.
- [ ] Dragging a divider resizes its two sides; nested panes keep their proportions. The drag stops when any pane would get below 300 × 200 px.
- [ ] Double-clicking a divider evens out its row or column.
- [ ] When the centre is too small, all groups stay visible and shrink in proportion. The 640 px rule, `narrow` and `SPLIT_MIN_W` are gone. The stored ratios are unchanged and come back with the space.
- [ ] Below the minimum, a drag can't make a too-small pane smaller. Nothing panics or overlaps, down to a centre of 200 × 200 px with four panes.
- [ ] Every group counts as visible for the unseen rule.
- [ ] Only strips at the top of the centre keep clear of the window controls and drag the window. A strip lower down uses its full width.
- [ ] Chats, terminals, editors, diffs and web pages work in any pane, and two of each kind at once.
- [ ] Pressing a divider doesn't focus a pane.

## Notes

- `render_groups`, `render_divider`, `render_group` in `src/app/groups.rs`; `vertical_splitter` in `src/ui/chrome/primitives.rs`; `title_band` in `src/app/tab_strip.rs`.
- Record in Comments what looks bad below the minimum, such as the composer, the strip and the other chat's header and footer. The maintainer will decide what to do about it.
