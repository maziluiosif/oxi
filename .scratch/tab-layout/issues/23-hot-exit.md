# 23: Hot exit

**What to build:** Quitting never asks about unsaved files: dirty file and untitled buffers are saved as drafts in the worktree's workspace-state folder and come back marked unsaved. If a file changed on disk while oxi was closed, a banner offers Compare, Keep mine or Reload from disk. The phase-1 quit prompt goes away.

**Blocked by:** 03 (layout.json persistence); 12 (File tabs in the unified strip); 19 (Untitled buffers)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 116, 117. Decisions Q22/Q32, Q33/Q34.

**Code map:** `../code-map.md`, sections: Persistence (workspace-state, drafts, atomic writes).

- [ ] A dirty buffer's content is written to `workspace-state/--<root>--/drafts/<tab-id>` on the layout debounce, with the file's on-disk mtime and length recorded in the tab.
- [ ] Saving or discarding deletes the draft.
- [ ] On restart, file and untitled tabs with drafts are restored as unsaved; a mismatch with the recorded mtime or length shows the Compare / Keep mine / Reload from disk banner.
- [ ] A file tab whose file is gone but that has a draft is kept as an unsaved buffer with a missing file.
- [ ] Quitting no longer prompts about unsaved buffers; it flushes drafts and then `layout.json` synchronously.
- [ ] Persistence tests cover the draft round-trip and the mismatch detection.
