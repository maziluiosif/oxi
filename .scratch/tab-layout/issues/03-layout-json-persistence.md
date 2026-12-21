# 03: layout.json persistence

**What to build:** Layouts survive a restart as one versioned `layout.json`. Writes are debounced and atomic, a damaged or newer file never loses data, and the per-worktree side-folder naming exists for later tickets. Verified by tests against a temporary directory with a fake clock.

**Blocked by:** 01 (Layout module core)

**Status:** resolved

**Spec:** `../spec.md`. User stories 115, 120. Decisions Q22/Q32, Q33/Q34, Q55, Q63.

**Code map:** `../code-map.md`, sections: Persistence.

- [x] The file matches the schema in the spec, including `archived_at` (Q55) and the per-worktree last-visited times; unknown fields are ignored.
- [x] Diff, commit, owned-chat and never-sent chat tabs are not written, and a group's active tab falls back to its nearest remaining neighbour.
- [x] A change marks the file dirty; it is written after a 1 s debounce with a 5 s maximum wait, atomically and privately, and flushed synchronously on quit.
- [x] An unparseable file is moved aside as `layout.json.bad-<ts>`; a file with a newer `version` is backed up as `layout.json.v<N>.bak` before being overwritten.
- [x] The workspace-state folder name for a root comes from the same sanitizer as the per-workspace session directories, moved into one shared helper, and a test pins them equal.
- [x] No lock against a second process; the last writer wins (Q63).

## Comments

**Landed (impl/03-layout-json-persistence).** `src/app/layout/persist.rs`, with 22 seam-2 tests against temporary folders; time is passed in (`Instant` for the debounce, `SystemTime` for the damaged-file stamp), so the tests use a fake clock.
- `LayoutFile` is the file's content: `migrated_v1`, `active_worktree`, `last_visited` and `archived_at` (Unix seconds, keyed by root and session file), and `worktrees` (root → `Layout`). `LayoutStore::from_file` and `save_into` convert to and from the store.
- `LayoutJson::load(path, now)` returns the writer and a `Loaded { file, rebuild }`. `changed(now)` marks it dirty, `due_at()` says when to wake (1 s after the last change, at most 5 s after the first), `poll(now, || file)` writes when due, and `flush(&file)` writes at quit. Writes go through `fsutil::write_atomic_private`. A failed write is retried a second later.
- Not written: diff, commit, view-only (owned) chat tabs, `ChatRef::InMemory` chats, and paths that aren't valid Unicode (JSON can't hold them, and one of them must not block the whole save). A group showing one of these shows its nearest saved neighbour, preferring the right one on a tie, as closing a tab does. A group left empty collapses the split.
- Ids stay `t<n>` / `g<n>` across a restart, because side files are named after tab ids. `next_id` is set past every id in the file. Tab kinds this version doesn't know are skipped.
- `persist::workspace_state_dir(data_dir, root)` gives `<data>/workspace-state/--<root>--`. The sanitizer and the Windows `MAX_PATH` shortening moved from `session_store/paths.rs` to `fsutil::workspace_dir(parent, root)` / `workspace_dir_name(root)`, and session directories use them too. A test pins the two folder names equal.

**Deviations and choices.**
- *Kept aside before the first write, not at load.* A damaged file (`layout.json.bad-<UTC yyyymmdd-HHMMSS>`) or a newer one (`layout.json.v<N>.bak`) is copied aside just before the first write, which then replaces `layout.json` atomically. A rename at load would leave no file if oxi crashed before writing. The next launch would then treat it as a first launch and migrate, which archives chats. With the copy, it rebuilds again. If the copy fails, the write is refused, so the file is never overwritten before it is kept.
- A damaged file gives `rebuild: true` and `migrated_v1: true`: some oxi wrote it, so the upgrade already happened. The caller gives every worktree an empty layout and lets reconcile fill it, never migrating. A newer file that this oxi can still read loads as usual. One it can't read is backed up as `.v<N>.bak` and rebuilt.
- Per-tab fields that belong to later tickets are not written yet: `unseen`/`last_outcome` (21, 22), `draft` (23), and terminal `cwd`/`title`/`scrollback` (18, 24). The model doesn't hold them yet. A file that has them loads, and they are ignored. Each ticket adds its field to `TabDto` with `#[serde(default)]`.
- Layouts are decoded as written, including dangling ids. Structural repair is reconcile's job (02, steps 5–8 and 10), so run reconcile before showing a loaded layout.
- `pinned`/`preview` are written only when true. `active_worktree` is left out when none.

- Review fix (S4): `active_worktree` is now read. `OxiApp::new` loads `layout.json` before it picks the workspace to open, and `startup_workspace` prefers the file's `active_worktree` when oxi still has that worktree, then the settings' `last_active_workspace_root_path`, then the launch folder, then the first. The setting is still written, as a fallback and for older builds.

- Resolved: merged into `andreeib/tab-layout` in `3ef44d6`; code review fixes in `3487445`.
