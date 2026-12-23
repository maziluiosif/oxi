# 01: Nested splits in the layout

**What to build:** the layout can hold any tree of side-by-side and top/bottom splits, change it through commands, and save and load it. Nothing in the UI offers it yet.

**Blocked by:** None

**Status:** resolved

**Spec:** `../spec.md`. Sections "The layout", "The other group", "Resizing" and the merge rules. Decisions Q5, Q7–Q9, Q13, Q14.

## Acceptance

- [x] A command splits a given group on a given side with a tab, from the same group or another. The new group gets half, and no other ratio changes.
- [x] A group's only tab can't split its own group. Splitting another group with it removes the old group.
- [x] An emptied group is removed at any depth and its sibling takes the space. If it had the focus, the most recently focused remaining group gets it.
- [x] "The other group" is the most recently focused group other than the source; groups not focused since the start come last, in reading order. Routing, `Place::Other`, `Place::Beside` and Move to Other Group use it.
- [x] Routing a chat link to a tab open in a third group shows it there; one open in the chat's own group moves.
- [x] Commands exist to focus the next group, merge a group into the other, and merge all groups. The front tab, pinned tabs and previews follow the spec.
- [x] Any split's ratio can be set by itself, and a row or column can be evened out, six panes included.
- [x] Nested layouts survive a restart unchanged. Today's `layout.json` loads as before.
- [x] A damaged tree (missing or repeated groups, bad ratios, an unknown direction) loads as a valid layout without losing tabs.
- [x] The random-command test covers the new commands and nested trees.

## Notes

- `SplitNode`, `add_group`, `set_ratio`, `other_group`, `remove_group` in `src/app/layout/model.rs`; `slot`, `route`, `split_target` and `Command::Merge` in `ops.rs`; `NodeDto` in `persist.rs`; `fold_extra_groups` in `reconcile.rs`.
- The UI draws at most two groups until ticket 02. A hand-edited `layout.json` with more must not break it in the meantime.

## Comments

The API, all in `src/app/layout/`:

- **Reading the tree (02).** `Layout::tree()` returns a `&SplitNode`: `Leaf(group)` or `Split { dir, ratio, a, b }`, where `dir` is `SplitDir::SideBySide` or `TopBottom` and `ratio` is `a`'s share. Add `SplitDir` and `SplitNode` to the `pub(crate) use model::…` list in `mod.rs` when the UI needs them; Clippy rejects the re-export while only tests use it. `Layout::groups()` is the reading order.
- **Dividers (02).** `SplitNode::split_id()` names a split by the last group before the divider and the first one after it. The name holds while both groups exist, whatever is split or closed around them. `Command::Resize { split, ratio }` replaces `Resize(f32)`; `Command::EvenOut(split)` is the double-click. `Layout::split_ratio()` is still the outermost split's ratio, for today's drawing.
- **Splitting (03, 05).** `Command::SplitGroup { tab, group, side }`, with `Side::{Left, Right, Top, Bottom}`. `Layout::can_split(tab, group, side)` says whether it would do anything. It says no for a group's only tab on its own group, and on the facing edge of the group it shares a split with. It knows nothing of pixels.
  - "Facing edge" covers only two groups that share a split. In `a | (b | c)`, dropping `a`'s only tab on the left edge of `b` is allowed: the order stays, but the sizes change.
- **The other group (04).** `Layout::other_group(source)`, and `Layout::groups_by_recency()` for ⌥⌘L and for ties in focus by direction. `Place::Other`, `Place::Beside`, `Command::Route` and `Command::Split` (Move to Other Group, which splits right with one group) use it. `placing.rs`, `from_chat.rs` and `shortcut.rs` still look for "the first group that isn't this one"; that is ticket 04.
- **Focus (04).** `Layout::next_group(group)` and `Command::FocusNextGroup`, which replaces `FocusOtherGroup`. ⌘\ already uses `next_group`.
- **Merging (05).** `Command::MergeIntoOther(group)` and `Command::MergeAll`. `MergeAll` replaces `Merge` and does the same with two groups, so "Merge Groups" sends it.

Choices:

- The focus order of groups is a record of its own (`Layout::focused_before`). It can't follow from the tabs' order: a group whose recent tab was dragged away or closed would look as if it never had the focus. It isn't saved, and two layouts that differ only in it are equal.
- A group that `layout.json` lists but its split tree doesn't show now comes back on the right. Before, it was dropped with its tabs, and a group shown twice lost its tabs too. A split's unreadable ratio or direction becomes an even or side-by-side split, and an unreadable tree shows every group. None of these makes the whole file count as damaged any more.
- With the wider ratio bounds, the divider between two groups can now go down to 300 px on a centre wider than 1500 px. It used to stop at a fifth.

Until ticket 02, a layout with more than two groups shows only the focused one, as a narrow window does, and ⌘\ goes through them all. Two groups above each other are drawn side by side.

Changed by the review: `Command::Split` is `Command::MoveToOther`, `Side::in_order` orders the two halves of a split, and `Layout::split_ratio()` is for tests only.
