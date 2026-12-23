# 01: Nested splits in the layout

**What to build:** the layout can hold any tree of side-by-side and top/bottom splits, change it through commands, and save and load it. Nothing in the UI offers it yet.

**Blocked by:** None

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "The layout", "The other group", "Resizing" and the merge rules. Decisions Q5, Q7–Q9, Q13, Q14.

## Acceptance

- [ ] A command splits a given group on a given side with a tab, from the same group or another. The new group gets half, and no other ratio changes.
- [ ] A group's only tab can't split its own group. Splitting another group with it removes the old group.
- [ ] An emptied group is removed at any depth and its sibling takes the space. If it had the focus, the most recently focused remaining group gets it.
- [ ] "The other group" is the most recently focused group other than the source; groups not focused since the start come last, in reading order. Routing, `Place::Other`, `Place::Beside` and Move to Other Group use it.
- [ ] Routing a chat link to a tab open in a third group shows it there; one open in the chat's own group moves.
- [ ] Commands exist to focus the next group, merge a group into the other, and merge all groups. The front tab, pinned tabs and previews follow the spec.
- [ ] Any split's ratio can be set by itself, and a row or column can be evened out, six panes included.
- [ ] Nested layouts survive a restart unchanged. Today's `layout.json` loads as before.
- [ ] A damaged tree (missing or repeated groups, bad ratios, an unknown direction) loads as a valid layout without losing tabs.
- [ ] The random-command test covers the new commands and nested trees.

## Notes

- `SplitNode`, `add_group`, `set_ratio`, `other_group`, `remove_group` in `src/app/layout/model.rs`; `slot`, `route`, `split_target` and `Command::Merge` in `ops.rs`; `NodeDto` in `persist.rs`; `fold_extra_groups` in `reconcile.rs`.
- The UI draws at most two groups until ticket 02. A hand-edited `layout.json` with more must not break it in the meantime.
