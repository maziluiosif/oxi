# 02: Reconcile and migration functions

**What to build:** The two pure functions that repair a loaded layout against reality and that build a first layout for a worktree that has none. Still no UI: unit tests show that a layout is kept in step with the chat list, that unreachable or missing things are kept rather than dropped, and that migration keeps current work as tabs and archives the rest.

**Blocked by:** 01 (Layout module core)

**Status:** resolved

**Spec:** `../spec.md`. User stories 93, 119, 120, 122, 124, 125, 126, 127, 84. Decisions Q41, Q43, Q49, Q55, Q61.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar; Persistence.

- [x] Reconcile implements steps 1–10 in the spec's order, taking the layout entry, the worktree's sessions with archived flags and a probe answering present / missing / unknown. Unknown always means keep.
- [x] Owned chats are never added. A rebuild from nothing never archives.
- [x] A chat archived here comes back (unarchive effect plus a tab at the end of the active group) only when its session gained a new user message after its recorded archive time; a rename, header rewrite or late turn record does not count (Q55, Q61).
- [x] Migration runs for any worktree with no layout entry (Q49) and never for one that has an entry. It keeps chats that are pinned, changed in the last 24 h, have a crash journal, or are the global last-active chat, plus the newest chat if the worktree would otherwise be empty; it archives every other non-archived, non-owned chat. Tab order: pinned first, then newest first.
- [x] Migration reads only session headers and file metadata.
- [x] It reports how many chats it archived, so the caller can show the one-time notice only on the first launch.
- [x] Unit tests cover every reconcile step and every migration rule, including the 24 h boundary and the never-empty rule.

## Comments

**Landed (impl/02-reconcile-and-migration).** `src/app/layout/reconcile.rs` and `src/app/layout/migrate.rs`, pure like the rest of the module (both added to the purity scan), with seam-1 tests in `reconcile/tests.rs` (37, including a seeded fuzz that reconciles 500 random broken layouts and checks every invariant) and `migrate/tests.rs` (14).
- Reconcile: `reconcile(layout, root, sessions, probe) -> Vec<Effect>` runs steps 2–10 in order. Step 1 works across worktrees, so it is `LayoutStore::retain_workspaces(workspaces)`. Inputs are `SessionInfo` (session file, mtime, archived, `archived_at`, `last_user_message`, owned, pinned, crash journal: header and file metadata only) and a `Probe` answering `Presence::{Present, Missing, Unknown}`; a `HashMap<PathBuf, Presence>` is a probe, and a path it lacks is unknown. `paths_to_probe(layout, root)` lists what to probe off the UI thread.
- Live: `refresh(layout, sessions)` / `LayoutStore::chats_refreshed` run steps 2 and 9 and the Q55 check on a session-list refresh, without probing.
- Migration: `migrate(&ChatList { sessions, last_active, now }) -> Migration { layout, effects, archived }`. `LayoutStore::chats_loaded(root, &chats, probe) -> ChatsLoaded { effects, migrated }` reconciles a worktree that has an entry and migrates one that has none (Q49); `migrated: Some(n)` is the count for the one-time notice.

**Choices the spec left open.**
- *A missing root keeps its file tabs.* While the root itself is not known to be present, answers for paths under it count as unknown, so a vanished or unmounted worktree keeps its file tabs and terminal directories (US 93). Session files live outside the root and are still probed.
- *Q55 needs the app to date user messages.* Session files carry no per-message times, so `SessionInfo.last_user_message` is the time the app saw a new user message (the file's mtime when it read the tail). A chat comes back only if it has an `archived_at` (archived by this app) and that time is strictly later. A rename, header rewrite or late turn record leaves it unchanged.
- *Where tabs go.* Step 9 adds chats to the end of the first group, newest first. A continued chat goes to the end of the active group, at load and on refresh.
- *Hand-edited files.* Besides steps 5–8, reconcile also puts pinned tabs first, keeps one preview per group and no chat previews, folds groups beyond the second into the second (v1 has at most two), keeps the first of a group listed twice in the split tree, and moves `next_id` past every loaded id. A layout with no tabs keeps its group id.
- *Rebuild after a corrupt file.* The caller inserts `Layout::new()` for each workspace before their chat lists load, so `chats_loaded` reconciles instead of migrating and nothing is archived.
- *Migration details.* The 24 h rule is inclusive (changed exactly 24 h ago keeps a tab). Pinned chats are sorted newest first too. The shown tab is the last-active chat if it kept a tab here, else the newest kept chat. A chat listed twice is counted once.
- *Model.* `Tab` gained `draft: bool` and `cwd: Option<PathBuf>`, which steps 3 and 4 need. `persist.rs` (03) loads them as `false`/`None` for now; terminal tabs (18) and hot exit (23) should save them.
- The new types are not re-exported from `layout` yet: unused `pub(crate) use` lines warn outside tests. Ticket 09 adds them when it calls in.

- Resolved: merged into `andreeib/tab-layout` in `44c85a6`; code review fixes in `3487445`.
