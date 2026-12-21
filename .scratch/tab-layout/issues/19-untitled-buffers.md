# 19: Untitled buffers

**What to build:** New File creates an untitled buffer as a tab, numbered per worktree. Saving it picks a path and turns it into a file tab, merging into the existing tab if that path is already open.

**Blocked by:** 12 (File tabs in the unified strip)

**Status:** resolved

**Spec:** `../spec.md`. User stories 55 (New File), 56, 131 (⌥⌘N). Decisions Q12.

**Code map:** `../code-map.md`, sections: Editor and diffs.

- [x] ⌥⌘N (palette and "+" menu off Mac) and "+" › New File open `Untitled-N`, numbered per worktree.
- [x] Saving asks for a path and turns the tab into a file tab; if that path is already open, the two merge into the existing tab.
- [x] Closing an unsaved untitled buffer asks Save / Don't Save / Cancel; until hot exit, quitting includes untitled buffers in the unsaved prompt.

## Comments

- Landed: layout commands `NewUntitled` (lowest free number per worktree, end of the active group) and `SaveUntitled { n, path }` (re-keys the tab in place, or merges into the file's open tab, no reopen entry). App side in `src/app/file_explorer/untitled.rs`: `EditorDocument.untitled: Option<u32>` (its `path` is just `Untitled-n`, relative, so it never matches a real file; disk reads/writes skip it). `StripTab::Untitled` draws like a file tab; its menu offers Save As… and hides Reveal / Copy Path / Git changes.
- New File: ⌥⌘N on macOS (`TabCommandKey::NewFile`, menu `keys`), palette `File: New File` everywhere (`AppAction::NewFile` off Mac, no keys there), "+" › New File.
- Save (⌘S, tab menu) asks for a path via the native dialog; the close prompt's Save & close writes the text there and closes the buffer (cancelling the dialog cancels the close); quit's Save all & quit asks per untitled buffer, in every worktree, and re-keys their tabs so they come back as files. Tests answer the dialog through `untitled::answer_save_dialog`.
- Deviation: until hot exit (23), `layout.json` still saves untitled tabs (as 03 wrote it), so a restored one comes back as an empty, clean buffer (`load_tab_document`); I left persistence alone rather than drop the tabs, since 23 fills them from drafts at that same seam.
- The editor header's own "New file" button (explorer inline create) is unchanged.
- After merging 10: ⌘W (`close_active_editor_tab`) sends an untitled tab in front through `request_close_tab` like files, and the generic close prompt (`close_confirm_texts`) names unsaved documents by file name / `Untitled-n` instead of their debug form.

- Resolved: merged into `andreeib/tab-layout` in `6c3b73a`; code review fixes in `3487445`.
