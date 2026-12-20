# 03: layout.json persistence

**What to build:** Layouts survive a restart as one versioned `layout.json`. Writes are debounced and atomic, a damaged or newer file never loses data, and the per-worktree side-folder naming exists for later tickets. Verified by tests against a temporary directory with a fake clock.

**Blocked by:** 01 (Layout module core)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 115, 120. Decisions Q22/Q32, Q33/Q34, Q55, Q63.

**Code map:** `../code-map.md`, sections: Persistence.

- [ ] The file matches the schema in the spec, including `archived_at` (Q55) and the per-worktree last-visited times; unknown fields are ignored.
- [ ] Diff, commit, owned-chat and never-sent chat tabs are not written, and a group's active tab falls back to its nearest remaining neighbour.
- [ ] A change marks the file dirty; it is written after a 1 s debounce with a 5 s maximum wait, atomically and privately, and flushed synchronously on quit.
- [ ] An unparseable file is moved aside as `layout.json.bad-<ts>`; a file with a newer `version` is backed up as `layout.json.v<N>.bak` before being overwritten.
- [ ] The workspace-state folder name for a root comes from the same sanitizer as the per-workspace session directories, moved into one shared helper, and a test pins them equal.
- [ ] No lock against a second process; the last writer wins (Q63).
