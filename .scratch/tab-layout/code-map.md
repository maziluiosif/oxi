# Code map: tabbed workspace layout

This file is a companion to `spec.md`. The spec says *what* to build. This file says *where* that touches the code today.

- The facts were taken at v1.57.1 (commit `b3908a3`), so line numbers will drift.
- When the spec is split into issues, copy the relevant entries into each issue and delete them here. Once every entry has moved, delete this file.

## Framework and layout

- **egui/eframe 0.35.** The panels are rects placed by hand in `src/app/main_area.rs`:
  - left: the sidebar, whose mode is `SidebarMode::{Chats, Explorer, Search}` (`src/app/state.rs:135`)
  - centre: a chat, the editor, a Chat|Editor split or a Chat|Chat split (`src/app/split_view.rs`)
  - right: the git panel (`git_panel.rs`, `GitTab::{Changes, Branches, History, Compare}`)
  - bottom: the terminal panel (`terminal_panel.rs`), parked per workspace (at most 6, `terminal_panel.rs:34`), and the status bar
- After the change, `main_area.rs` keeps placing the columns by hand: left sidebar, centre groups, right sidebar. The terminal panel and status bar stay as `Panel::bottom`.
- **Window chrome** is in `src/ui/window_chrome.rs` and focus mode in `focus_mode.rs`.

## Editor and diffs

- **Editor tabs exist only for files.** They are `EditorState.documents` in `src/app/file_explorer/editor_tabs.rs`, and the strip starts with a "Chat" pill.
  - `EditorDocument` already has `pinned`.
  - The existing `TabKey` is at `editor_tabs.rs:1027`. The new tab key replaces it, either by reuse or by renaming.
  - On macOS, ⌘1–9, ⌘⇧[/] and ⌥⌘←/→ step editor tabs (`editor_tabs.rs:1037-1090`).
- **File diffs** switch the document itself into diff mode (`EditorDocument.diff`). `DiffSource` already exists (`file_explorer/diff_editor.rs:45`) with the variants `WorkTree`, `Staged`, `Compare{base, old_path}` and `Unsaved`.
- **The git-diff pseudo-tab** is `diff_view.open` together with `editor.diff_tab_active`.
  - It shows the single slot `conv.git.diff: Option<(title, text)>` (`git.rs:101`).
  - Its kind is worked out by parsing the title (`navigation_diff.rs:65-73`).
  - It is opened for:
    - whole-commit diffs (`GitOp::ShowCommit`, `git_panel/refs.rs:355`)
    - deleted and binary files
    - compare fallbacks (`compare.rs:640`)
    - turn-change diffs (`turn_changes.rs:526-542`)
- The scratchpad is `scratchpad.rs`, and it is shared with agent tools.
- Agent writes to open files go through the global path map in `open_buffers.rs`.

## Chats, worktrees and the sidebar

- **Workspace switch:**
  - It throws the editor tabs away, and it is refused while a file is unsaved (`src/app/mod.rs:619-638`).
  - It calls `align_server_to_workspace` and `swap_session_input`. Keep both calls.
- **Chat selection:**
  - `Workspace.active` is a `usize`, read in about 37 places across 13 files.
  - Per-chat state is keyed by `SessionKey{workspace_idx, session_idx}` and is re-keyed when rows shift (`chat_sync.rs:383-410`).
- **A new chat has no session file until its first message** (`split_view.rs:13-21`).
- **Two chats side by side** works through `with_partner_active` (`split_view.rs:234-258`). It swaps the active workspace, the chat, `conv.transcript` and the provider settings for one render.
- **Run state** (`RunState.sessions`, `src/app/state.rs` around 470-500) lives in memory only:
  - It holds `completion_unseen` and `pending_approval`. An elicitation is a `pending_approval` with `elicitation: Some(_)`.
  - `stream_error` is also set for send, save, rename and title errors.
  - `AgentOutcome::{Cancelled, Failed}` exist only as events. A local Stop (`stop_agent_run`) prunes the run entry (`connection.rs:13-51`).
  - `SessionRunState.interrupted` is restored from `.jsonl.run` crash journals (`run_journal.rs`, `queue.rs:422`).
- **"Working" inputs** for the status model are the same ones today's sidebar uses (`mod.rs:507-542`). Monitoring comes from `session_has_acp_background_tools`.
- **Sessions load without their messages.** `Session.modified` is the file mtime (`session_store.rs:180-196, 261`).
- **Sending to an archived chat unarchives it** (`streaming.rs:326-333`).
- **Chat archive** is `Workspace.archived: Vec<String>` (session files), synced to settings.json; remote workspaces map it to `ssh://` locations (`remote.rs:466-483`). It has no timestamps, so Q55's archive times go in `layout.json`.
- **Title generation** runs asynchronously after a turn (`title_gen.rs:20` `maybe_start_title_gen`, drained in `drain_title_gen`). Q61 cancels a pending one when its chat is closed.
- **The stash** (`stash.rs`) is where Q56 puts the text of a closed never-sent chat.
- **No single-instance lock** exists (Q63).
- **Owned chats** (`Session.delegated`, orchestrator workers) are kept out of the sidebar and shown above the lead's composer (`inbox.rs:46`, `delegation.rs`). Hidden worker worktrees are filtered by `sidebar_hides_worktree`.
- **Sidebar:**
  - The Inbox, Pinned and Projects sections, with "Show N more…" stepping, are in `sidebar/stepping.rs`. Sort order is `SidebarSort`.
  - The History mode filters are in `navigation.rs:400-470`.
  - The chat-row hover button is a trash icon (Delete).
- **Remote chat lists** arrive asynchronously after a placeholder (`remote.rs:1152-1186`).
- **Explorer and Search** are `render_file_explorer` and `render_project_search`.
- **Provider icons** are in `src/ui/provider_icon.rs`.

## Notifications

- `src/app/notify.rs` defines `Attention::{Finished, Failed, Approval}`.
- `notify_attention` checks `notify_in_background` and window focus.
- Cancelled turns are not notified (`agent_handlers.rs:461-466`).
- `completion_unseen` and `waiting_bg` are set in `agent_handlers.rs:80-110`.

## Persistence

- **Directories:** `app_dirs::config_dir()` and `app_dirs::data_dir()` already end in `/oxi`. Git worktrees are created under `data_dir()/worktrees` (`src/git/worktree.rs:15`).
- **Chats** are stored as JSONL under `home_config_dir()/sessions/--<sanitized root>--/`. The paths are built by `default_session_dir` and `sanitize_path_component` in `src/session_store/paths.rs`. Move the sanitizer into a shared helper, for example `fsutil::workspace_dir_name(root)`.
- **settings.json** holds:
  - sidebar width, `git_open`, `git_width` and terminal height
  - `workspaces: Vec<WorkspaceEntry>`, each with `root_path`, `pinned`, `archived`, `folded_groups` and `added_at`
  - the global `last_active_workspace_root_path` and `last_active_session_file`
- **Root normalisation** (trailing slash) is in `settings/migration.rs:371-387`.
- **Atomic writes:** use `fsutil::write_atomic_private`. `write_atomic` is at `fsutil.rs:155`.
- **Existing per-feature JSON files** in `data_dir()` are `drafts.rs` and `stash.rs`.
- **The Storage panel** is `settings_ui/storage_panel.rs`.
- **Archive** exists only in the egui app's settings.json.
- **The Tauri frontend** (`frontends/tauri`) keeps a global `chat | file | diff` tab list in localStorage (`oxi.tabs`).

## Terminal

- The terminal is `portable-pty` 0.9 with `vt100` 0.16. Scrollback is 5000 rows (`terminal.rs:144`).
- `contents_formatted()` returns only the visible screen. To capture scrollback, walk it with `set_scrollback` and `rows_formatted`.
- OSC 7 tracking would need a `vt100` `Callbacks::unhandled_osc` handler.
- Focus is a single flag, `terminal_ui.had_focus_last_frame`.

## Proposed module layout

```
src/app/layout/
  mod.rs        // public API for the UI: LayoutStore, commands, effects
  model.rs      // Layout, Group, SplitNode, Tab, TabKind, tab key, ChatRef (serde)
  ops.rs        // open/close/preview/pin/move/split/merge/reorder/reopen/route
  status.rs     // ChatSignals → ChatStatus, unseen rules, roll-ups, Smart sort key
  reconcile.rs
  migrate.rs
  persist.rs    // layout.json load/save, debounce, side-file paths
```

`model`, `ops`, `status`, `reconcile` and `migrate` must not depend on egui. The UI side is `main_area.rs`, a new `tab_strip.rs`, the left sidebar and the right sidebar.

## State being replaced (reference counts at v1.57.1)

| State | References |
|---|---|
| `EditorState.documents`, plus `active`, `hidden_active`, `split_with_chat`, `split_ratio`, `split_rendered`, `split_fits`, `markdown_preview_active`, `diff_tab_active`, `navigation_back`/`navigation_forward` | 162 in 21 files |
| `conv.diff_view`, `conv.git.diff`, `pending_split`, `SplitView` | — |
| `SidebarMode` | 15 files |
| `git_ui.open` (including `pull_requests.rs`, `focus_mode.rs`, `commit_gen.rs`) | 14 files |
| `completion_unseen` | 33 in 12 files |
| `Workspace.active` (kept as a derived cache) | about 37 in 13 files |

## Key handling sites

Update these together:
- `src/app/commands.rs` (definitions and palette)
- `eframe_app.rs:341-781` (global handling)
- `editor_tabs.rs:1037-1090`
- `sidebar/stepping.rs:420-450`
- `folding.rs`
- `editor_commands.rs`
- `shortcuts_overlay.rs`

## Existing tests and demos to update

- `sidebar/stepping.rs`: 24 tests
- `file_explorer/tests.rs`: 29 tests
- the `split_view.rs` tests
- `delegation/tests.rs`
- the demos `demo_recording.rs` and `workflow_review.rs`
- Prior art for UI smoke tests: the `egui_kittest` harness tests in `composer.rs`
