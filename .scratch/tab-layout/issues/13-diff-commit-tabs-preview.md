# 13: Diff and commit tabs with preview

**What to build:** Diffs and whole-commit diffs become their own tabs, labelled by what they compare. Single clicks open italic preview tabs that the next single click replaces, so browsing changes doesn't flood the strip. The diff pseudo-tab, its single diff slot and the Markdown preview pseudo-tab go away. Back/forward covers every tab kind.

**Blocked by:** 12 (File tabs in the unified strip)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 28 (single/double click), 29, 30, 42, 43, 44, 48, 49, 50, 51, 59, 79 (files and diffs). Decisions Q4, Q13, Q18, Q51.

**Code map:** `../code-map.md`, sections: Editor and diffs (DiffSource, git-diff pseudo-tab, title parsing, commit/turn/compare openers).

- [ ] Clicking a change opens a Staged or Working Tree diff tab; Compare and turn diffs and "unsaved vs disk" open as diff tabs; a commit in the git log opens `Commit a1b2c3d`; labels follow the spec.
- [ ] Deleted and binary files show as a text diff inside a normal diff tab.
- [ ] A Working Tree diff's working side is editable and shares the document with that file's tab.
- [ ] Single click opens a preview tab (italic) replacing the group's preview; double-click, editing, pinning or dragging makes it permanent; chats never open as previews.
- [ ] The Markdown preview is a toggle in the file tab header.
- [ ] Back/forward at the left of the strip covers every tab kind with one history per worktree.
- [ ] ⌘⇧T also reopens closed files and diffs.
- [ ] Diff and commit tabs are not saved; after restart their group's active tab falls back to a neighbour.
