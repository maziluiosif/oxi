# 27: A live editor in each group

**What to build:** when both groups show a file, diff or commit, both are drawn and usable side by side. Today only one is a live editor; the other shows its name and "Click to show it here".

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. User stories 28, 61, 62. Decisions Q5, Q24/Q45.

**Code map:** `../code-map.md`

- [x] With a file, diff or commit in front in each group, both show their content. The "Click to show it here" placeholder is gone.
- [x] ⌥-click on a file or a change while a file is in front shows the two side by side.
- [x] Each side keeps its own cursor, selection, scroll position, undo history and find state. Typing in one never changes the other.
- [x] Clicking in a side focuses its group. Save, find, go to line, close and the other editor commands act on the focused group's document; the status bar and the Explorer's selection follow it.
- [x] Markdown preview, media files and diffs work on either side, including one of each at the same time.
- [x] Unsaved edits on both sides are covered: closing a tab asks about the right file, hot exit drafts both, and quit misses neither.
- [x] A document still has at most one tab per worktree, so opening it in the other group moves it there as today.
- [x] Nothing assumes two editors at most: `../../flexible-splits/spec.md` allows any number of groups, and this ticket is its prerequisite.

## Comments

- Follow-up from the code review of tickets 01–25. Ticket 14 recorded the gap: the editor draws one document at a time, and much of the editor code asks for "the active document". Passing the document (or its group) into that code first, with no change in behaviour, would make the rest of this ticket small.
- The unsaved-edits criterion matters most: hot exit and the unsaved-changes prompt were read through for the split case but not tested with a split open.
- The criterion about 640 px was dropped: `../../flexible-splits/spec.md` (Q10) ends that rule. Until its ticket 02 is in, the rule still applies.

### Built

The code is `src/app/file_explorer/editor_pane.rs`; "An editor in every group" in the code map explains it. The tests are `src/app/groups/editor_tests.rs`, plus the split cases in `hot_exit/tests.rs`.

For flexible-splits ticket 02:

- Nothing in the editor counts groups. It draws an editor for each group in `shown_groups()`. Until 02 that returns only the focused group when there are more than two, so the tests with three editors draw the groups themselves. They cover three files, and a file with two of its diffs.
- `render_text_editor(ui, group)` needs only a `ui` and the group. Ids don't depend on where a group is drawn.
- With a chat focused, commands act on the editor that had the focus last (`editor_tab()`, by `groups_by_recency()`).

Changes in behaviour beyond the criteria:

- A press on a prompt or menu no longer focuses the group underneath. Before, Cancel in the unsaved prompt could move the focus to the other file, and the next ⌘W then closed that one.
- A right press focuses its group too, as the editor's menu acts on the focused file.
- A file dropped on an editor opens in that editor's group. Before, it opened in the focused group.
- A restored scratchpad, untitled or remote tab loads without taking the focus.
- A tab keeps its own scroll position. Before, the files of a group shared one.

Choices:

- A file beside its own diff is one document with two views. Each has its own caret, scroll and undo history. An edit made in one side becomes a single undo step in the other, so undo in either side can take back both sides' edits. Folds and bookmarks are shared.
- A group whose editor shows for the first time starts with Find closed and the last query filled in.

Gaps:

- ~~Git keeps one patch current. With two commits, or diffs of files without text, on screen, the one that isn't focused keeps its last patch until it is focused.~~ Closed by the review of flexible-splits: Git still keeps one patch current, the focused one. The other diffs on screen read theirs again when Git refreshes (`Patch::read_beside`, `git::patch`), as an editor's diff reads its base. A commit's patch can't change, so it isn't read again.
- A selection is drawn only on the focused side, as egui does. It is kept, and shows again when the side gets the focus through ⌘\.
- Nobody has looked at this in the running app; it was tested through the harness only.
