# 23: Hot exit

**What to build:** Quitting never asks about unsaved files: dirty file and untitled buffers are saved as drafts in the worktree's workspace-state folder and come back marked unsaved. If a file changed on disk while oxi was closed, a banner offers Compare, Keep mine or Reload from disk. The phase-1 quit prompt goes away.

**Blocked by:** 03 (layout.json persistence); 12 (File tabs in the unified strip); 19 (Untitled buffers)

**Status:** resolved

**Spec:** `../spec.md`. User stories 116, 117. Decisions Q22/Q32, Q33/Q34.

**Code map:** `../code-map.md`, sections: Persistence (workspace-state, drafts, atomic writes).

- [x] A dirty buffer's content is written to `workspace-state/--<root>--/drafts/<tab-id>` on the layout debounce, with the file's on-disk mtime and length recorded in the tab.
- [x] Saving or discarding deletes the draft.
- [x] On restart, file and untitled tabs with drafts are restored as unsaved; a mismatch with the recorded mtime or length shows the Compare / Keep mine / Reload from disk banner.
- [x] A file tab whose file is gone but that has a draft is kept as an unsaved buffer with a missing file.
- [x] Quitting no longer prompts about unsaved buffers; it flushes drafts and then `layout.json` synchronously.
- [x] Persistence tests cover the draft round-trip and the mismatch detection.

## Comments

- Landed: `Tab.draft: Option<Draft>` (`Draft { disk: Option<DiskStamp { mtime, len }> }`, Unix seconds) in `layout/model.rs`, saved as the file/untitled kind's `draft` (`{ "disk_mtime", "disk_len" }`, `{}` for untitled), `LayoutStore::set_draft`, `Draft::changed_on_disk(now)` (gone = no change; made-while-closed = change), `persist::draft_file` (`drafts/t<N>`). Closing a tab that has a draft emits `Effect::DeleteDraft`; `SaveUntitled` clears the draft and emits it too.
- App side is `src/app/file_explorer/hot_exit.rs`: `write_file_drafts` runs just before a due `layout.json` write (`poll_layout_json`), `save_file_drafts` in `on_exit` before scrollback and the flush; `watch_file_drafts` (every frame) turns an edit into a layout change and deletes a draft as soon as its buffer is clean (saved, reloaded, undone) — that plus `DeleteDraft` (Don't Save, delete) is "saving or discarding deletes the draft". The stamp is the document's own base (`disk_modified`, `saved_content.len()`), i.e. the file its unsaved changes are against.
- Restore is eager, not lazy in `load_tab_document` as 19's note suggested: `restore_file_drafts(wi)` runs at the end of `layout_chats_loaded` and puts each kept buffer in its worktree's documents (shown or parked), dirty, so the strip's dirty dot, close prompts and the removal warning all see it without special cases. A mismatch puts the path in `FileDrafts.changed_on_disk`; `render_changed_on_disk` (above the editor) offers Compare (`DiffSource::Unsaved`: disk vs buffer), Keep mine, Reload from disk (no second prompt: the banner is the question). Until the user picks, the draft keeps its old stamp, so the banner survives another restart. A draft equal to the file comes back clean and is dropped.
- Deviation: quitting still asks about unsaved documents no draft can keep — those of a worktree whose tabs never loaded (a remote before its chat list, the no-workspace stand-in), ones only a diff tab shows, and a scratchpad whose autosave failed — and about settings that failed to save. The phase-1 prompt is otherwise gone (`lost_on_quit`, `save_documents_lost_on_quit`; `save_parked_documents` removed).
- Limitation: restoring a drafted file of a remote worktree reads it on the UI thread (`load_document` over vfs) once, when that worktree's chat list arrives.

- Resolved: merged into `andreeib/tab-layout` in `b91bfc6`; code review fixes in `3487445`.
