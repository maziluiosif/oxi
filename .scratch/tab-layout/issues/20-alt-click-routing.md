# 20: ⌥-click routing

**What to build:** ⌥-click on a file in Explorer or a change in Source Control opens it in the other group, creating the split if needed.

**Blocked by:** 14 (Two-group split); 16 (Explorer in the right sidebar)

**Status:** resolved

**Spec:** `../spec.md`. User stories 28 (⌥-click), 62 (⌥-click). Decisions Q24/Q45.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (Explorer and Search).

- [x] ⌥-click in Explorer opens a preview of the file in the other group, splitting if there is only one group.
- [x] ⌥-click on a change in Source Control does the same for its diff.

## Comments

- Landed: Explorer file rows (`preview_editor_file_beside`) and Source Control change rows, plus Compare rows (`preview_diff_beside`), send `Command::Preview { place: Place::Other }` on an ⌥-click (Alt-click off macOS). The place rides with the pending preview (`FileTabState.preview`), so a remote file that arrives later still opens beside. ⌥ then double-click keeps the tab, in the other group.
- Decided (the ticket was silent): if the file or diff is already open in the focused group, ⌥-click moves that tab to the other group, as chat links do (Q24/Q45). Without this, ⌥-clicking a file you just previewed would do nothing. A preview stays a preview and takes the place of the other group's preview, unless that one has unsaved edits, in which case it is kept and made permanent. A permanent tab moves like Move to Other Group. If the tab is the only one in the only group, it stays where it is. A tab already in the other group is just focused. Seam-1 tests are in `layout/tests.rs`, app tests in `groups/tests.rs`.
- Extra: each Explorer file row is now an accessibility node named after the file (`SelectableLabel`, with its selected state). The kittest needs this to ⌥-click a row. The Compare row's tooltip lists the ⌥-click.

- Resolved: merged into `andreeib/tab-layout` in `1e92361`; code review fixes in `3487445`.
