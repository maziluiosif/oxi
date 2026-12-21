# 13: Diff and commit tabs with preview

**What to build:** Diffs and whole-commit diffs become their own tabs, labelled by what they compare. Single clicks open italic preview tabs that the next single click replaces, so browsing changes doesn't flood the strip. The diff pseudo-tab, its single diff slot and the Markdown preview pseudo-tab go away. Back/forward covers every tab kind.

**Blocked by:** 12 (File tabs in the unified strip)

**Status:** resolved

**Spec:** `../spec.md`. User stories 28 (single/double click), 29, 30, 42, 43, 44, 48, 49, 50, 51, 59, 79 (files and diffs). Decisions Q4, Q13, Q18, Q51.

**Code map:** `../code-map.md`, sections: Editor and diffs (DiffSource, git-diff pseudo-tab, title parsing, commit/turn/compare openers).

- [x] Clicking a change opens a Staged or Working Tree diff tab; Compare and turn diffs and "unsaved vs disk" open as diff tabs; a commit in the git log opens `Commit a1b2c3d`; labels follow the spec.
- [x] Deleted and binary files show as a text diff inside a normal diff tab.
- [x] A Working Tree diff's working side is editable and shares the document with that file's tab.
- [x] Single click opens a preview tab (italic) replacing the group's preview; double-click, editing, pinning or dragging makes it permanent; chats never open as previews.
- [x] The Markdown preview is a toggle in the file tab header.
- [x] Back/forward at the left of the strip covers every tab kind with one history per worktree.
- [x] ⌘⇧T also reopens closed files and diffs.
- [x] Diff and commit tabs are not saved; after restart their group's active tab falls back to a neighbour.

## Comments

**What landed.**

- Layout (seam 1): `Command::Back` / `Forward` with one history per worktree (`Worktree.back/forward`, 50 deep, recorded whenever the active tab changes, across groups); a closed file, diff or commit comes back as a preview, closed chats and terminals are skipped. A preview with unsaved edits is kept (made permanent) instead of replaced. `TabKey::document()` now gives every diff but Staged its file's document.
- App: `src/app/file_explorer/diff_tabs.rs` joins `TabKey::Diff` / `TabKey::Commit` to the editor. A diff of a text or image file shows its file's shared document in diff mode (the diff in front is `EditorDocument.diff`; the others are parked per `(root, key)`); a commit, deleted or binary file shows Git's patch, asked for when its tab comes to the front and kept per tab. Labels: `x.rs (Working Tree)`, `(Staged)`, `(vs main)`, `(turn)`, `(unsaved vs disk)`, `Commit a1b2c3d`.
- Openers: Source Control, Compare and Git History rows open previews (double click keeps); the turn-change card and the file tab menu (Show Git changes, Compare with saved) open permanent diff tabs; Explorer's single click previews, double click keeps. Editing a preview keeps it; the strip draws previews in italics (`, preview` in the accessible name) and a double click or "Keep Open" keeps one.
- Removed: the git-diff pseudo-tab (`conv.diff_view`, `editor.diff_tab_active`, `close_editor_git_diff`, title parsing in `navigation_diff.rs` / `editor_tabs.rs`) and the Markdown preview pseudo-tab (`editor.markdown_preview_active`); "Preview" in the header is a toggle of the document's `markdown_preview_open`.
- ⌘⇧T (`reopen_closed_tab`, ticket 10) brings closed files, diffs and commits back; they load when shown. Back / forward chevrons at the left of the strip (`go_through_tabs`). Tests: `layout/tests.rs` (history, document sharing, kept unsaved preview), `file_explorer/diff_tabs/tests.rs` (labels, shared document, patches, previews, strip back/forward and double click, ⌘⇧T reopen, restart), `file_tabs/tests.rs` (Markdown toggle).

**Deviations.**

- Compare, turn and unsaved-vs-disk diffs share the file's document too, not only Working Tree: their right side is the editable buffer, so closing the file tab must not drop edits they still show.
- "Document diff mode" survives as the renderer of a diff tab: `EditorDocument.diff` only ever holds the diff of the tab in front. Worktrees without a loaded layout (no strip) keep diff mode on the document and have no patch or commit tabs.
- Without a strip, the editor header keeps its Chat pill and back/forward through editor locations; with a strip, back/forward is the strip's (tabs) and Jump Back / Forward keys stay editor locations.
- The turn-change card opens its diff in the active group; routing it to the other group is ticket 20.

- Resolved: merged into `andreeib/tab-layout` in `6d4910d`; code review fixes in `3487445`.
