# 27: A live editor in each group

**What to build:** when both groups show a file, diff or commit, both are drawn and usable side by side. Today only one is a live editor; the other shows its name and "Click to show it here".

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 28, 61, 62. Decisions Q5, Q24/Q45.

**Code map:** `../code-map.md`

- [ ] With a file, diff or commit in front in each group, both show their content. The "Click to show it here" placeholder is gone.
- [ ] ⌥-click on a file or a change while a file is in front shows the two side by side.
- [ ] Each side keeps its own cursor, selection, scroll position, undo history and find state. Typing in one never changes the other.
- [ ] Clicking in a side focuses its group. Save, find, go to line, close and the other editor commands act on the focused group's document; the status bar and the Explorer's selection follow it.
- [ ] Markdown preview, media files and diffs work on either side, including one of each at the same time.
- [ ] Unsaved edits on both sides are covered: closing a tab asks about the right file, hot exit drafts both, and quit misses neither.
- [ ] A document still has at most one tab per worktree, so opening it in the other group moves it there as today.
- [ ] Nothing assumes two editors at most: `../../flexible-splits/spec.md` allows any number of groups, and this ticket is its prerequisite.

## Comments

- Follow-up from the code review of tickets 01–25. Ticket 14 recorded the gap: the editor draws one document at a time, and much of the editor code asks for "the active document". Passing the document (or its group) into that code first, with no change in behaviour, would make the rest of this ticket small.
- The unsaved-edits criterion matters most: hot exit and the unsaved-changes prompt were read through for the split case but not tested with a split open.
- The criterion about 640 px was dropped: `../../flexible-splits/spec.md` (Q10) ends that rule. Until its ticket 02 is in, the rule still applies.
