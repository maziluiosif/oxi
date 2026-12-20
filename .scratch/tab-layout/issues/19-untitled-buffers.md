# 19: Untitled buffers

**What to build:** New File creates an untitled buffer as a tab, numbered per worktree. Saving it picks a path and turns it into a file tab, merging into the existing tab if that path is already open.

**Blocked by:** 12 (File tabs in the unified strip)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 55 (New File), 56, 131 (⌥⌘N). Decisions Q12.

**Code map:** `../code-map.md`, sections: Editor and diffs.

- [ ] ⌥⌘N (palette and "+" menu off Mac) and "+" › New File open `Untitled-N`, numbered per worktree.
- [ ] Saving asks for a path and turns the tab into a file tab; if that path is already open, the two merge into the existing tab.
- [ ] Closing an unsaved untitled buffer asks Save / Don't Save / Cancel; until hot exit, quitting includes untitled buffers in the unsaved prompt.
