# 05: Split and merge from menus

**What to build:** a tab can be split right or down, moved and merged from its menu and the palette.

**Blocked by:** 02

**Status:** resolved

**Spec:** `../spec.md`. Section "Menus and palette". Decisions Q12, Q13.

## Acceptance

- [x] A tab's menu has Split Right and Split Down, with one pane or many. They split the tab's own pane.
- [x] They are disabled, with a reason, for a pane's only tab and when the halves would be under 300 × 200 px.
- [x] Move to Other Group shows with two or more panes.
- [x] Two panes: Merge Groups, as today. Three or more: Merge into Other Group and Merge All Groups instead.
- [x] Merging loses no tab, keeps the front tab in front and archives nothing.
- [x] The palette has Split Right, Split Down and the merge actions for the active tab and pane.

## Notes

- `tab_menu` in `src/app/tab_strip.rs`, `src/app/commands.rs`.

## Comments

In `src/app/groups/menu.rs`:

- `split_tab(tab, side)` splits the tab's own group. `split_refusal(tab, side)` is why it can't, or None: the group's only tab, or halves under the minimum. `split_front_tab(ctx, side)` is the palette's, for the tab in front; a refusal shows as a toast there.
- `merge_groups()` (moved from `groups.rs`; Merge Groups and Merge All Groups), `merge_into_other_group(group)`, and `merge_focused_group()` for the palette.
- `offers(Action)` says whether a command makes sense with the groups there are. A tab's menu and the palette leave out one that doesn't, and the macOS menu bar greys it out. Other group commands can join it.

`tab_menu` in `tab_strip.rs` is a method now and asks the layout itself, so `SplitState` is gone. `StripAction::SplitGroup(tab, side)` is Split Right / Split Down and `StripAction::MoveToOther(tab)` is Move to Other Group (`Command::MoveToOther`); both were named `Split` until the review.

Choices:

- The palette always lists Split Right and Split Down while a tab is open, and says why when they can't split. It lists a merge only with the number of groups it is for, so Merge Groups no longer shows with one group, where it did nothing.
- The macOS menu bar is built once from the command table, so its Chat menu has all three merges, and greys out those that don't apply.
- Split Right in a tab's menu used to work in a centre of any size. Now it needs 601 × 200 px, as the spec says. "New Chat Side by Side" and the others that split right with one group still don't.

Gaps:

- Seen only through the test harness. The greying in the macOS menu bar has no test: the menu is native.
- `lead_skips_exhausted_provider_without_launching_it` failed once in a full run here, and passed alone and in the next full run. It didn't fail in 8 partial runs on the integration branch. The likely cause is older: any test that draws the status bar starts a real usage check, which writes to the quota board without `quota::TEST_LOCK`, and this test puts an exhausted Codex on that board.

- Found by the review: `the_palette_splits_the_group_of_the_tab_in_front_or_says_why_not` failed now and then, because another test had saved the right sidebar open and the window had no room left to split. `one_group` in `pane_tests.rs` closes it now.
