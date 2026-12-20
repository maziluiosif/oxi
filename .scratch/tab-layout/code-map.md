# Code map: tabbed workspace layout

This file is a companion to `spec.md`. The spec says *what* to build. This file says *where* that touches the code today.

- The facts were re-verified at `dfee2f3`, so line numbers will drift.
- The tickets in `issues/` point to sections of this file by heading. Refresh it when the code moves, and delete it when the last ticket closes.

## Framework and layout

- **egui/eframe 0.35.** The panels are rects placed by hand in `src/app/main_area.rs`:
  - left: the sidebar, which is only the navigator (`render_sidebar`). Its Chats/Explorer/Search modes are gone (ticket 16); ⌘B is a plain toggle
  - centre: a chat, the editor, a Chat|Editor split or a Chat|Chat split (`src/app/split_view.rs`)
  - right: the right sidebar (`src/app/right_sidebar.rs`: `RightSidebarState` at `conv.right_sidebar`, the tab bar, `toggle_right_sidebar`, `show_right_sidebar_tab`, `source_control_shown`, and for Explorer `ExplorerView::{Files, Search}`, `explorer_shown`, `show_explorer`, `toggle_explorer`). Its tabs are `settings::RightSidebarTab` (`settings/app_settings/types.rs`): `Explorer` and `SourceControl` (History is ticket 17). Explorer's Files | Search toggle is `RightSidebarState.explorer`, not saved. Source Control is `git_panel.rs` (`render_source_control`, `GitTab::{Changes, Branches, History, Compare}`; History is labelled "Git History")
  - bottom: the terminal panel (`terminal_panel.rs`), parked per workspace (at most 6, `terminal_panel.rs:34`), and the status bar
- After the change, `main_area.rs` keeps placing the columns by hand: left sidebar, centre groups, right sidebar. The terminal panel and status bar stay as `Panel::bottom`.
- **Window chrome** is in `src/ui/window_chrome.rs` (`sidebar_toggle` top-left, `right_sidebar_toggle` top-right) and focus mode in `src/app/focus_mode.rs` (hides both sidebars and the terminal).

## Editor and diffs

- **Editor tabs exist only for files.** They are `EditorState.documents` (`src/app/state.rs:164`), drawn in `src/app/file_explorer/editor_tabs.rs`, and the strip starts with a "Chat" pill (`editor_tabs.rs:1113`).
  - Open files are kept per worktree (ticket 04): `documents` holds the shown worktree's, `EditorState.parked_documents` (a `BTreeMap` keyed by `root_path`) holds the others', and `EditorState::switch_worktree` swaps them (`src/app/file_explorer/worktree_files.rs`). `EditorState::all_documents` iterates every worktree's files.
  - `EditorDocument` (`state.rs:293`) already has `pinned`.
  - The tab identity key is `layout::TabKey` (`src/app/layout/model.rs`, ticket 01). The keyboard enum in `editor_tabs.rs` that was also called `TabKey` is now `TabShortcut`.
  - On macOS, ⌘1–9, ⌘⇧[/] and ⌥⌘←/→ step editor tabs (`tab_key`, `editor_tabs.rs:1040-1093`).
  - PDF/doc/sheet/slide previews are owned by the tab: `EditorDocument.preview: Option<Box<DocumentPreview>>` (`state.rs:325`, type at `file_explorer/document_view.rs:21`). Closing the tab drops parse results and cancels renders; a reload clears it (`media_view.rs:175`). A file tab carries its preview with it, so nothing global needs re-keying.
- **File diffs** switch the document itself into diff mode (`EditorDocument.diff`). `DiffSource` (variants `WorkTree`, `Staged`, `Compare{base, old_path}` and `Unsaved`) is defined in `src/app/layout/model.rs` as part of a diff tab's key; `file_explorer/diff_editor.rs` re-exports it and keeps its `impl DiffSource` (labels, git base, block actions).
- **The git-diff pseudo-tab** is `diff_view.open` together with `editor.diff_tab_active`.
  - It shows the single slot `conv.git.diff: Option<(title, text)>` (`git.rs:101`).
  - Its kind is worked out by parsing the title (`file_explorer/navigation_diff.rs:65-73`).
  - It is opened for:
    - whole-commit diffs (`GitOp::ShowCommit`, `git_panel/refs.rs:373`)
    - deleted and binary files
    - compare fallbacks (`git_panel/compare.rs:651`)
    - turn-change diffs (`turn_changes.rs:526-542`)
- The scratchpad is `src/scratchpad.rs`, and it is shared with agent tools (`src/agent/tools/scratchpad.rs`).
  - In the editor it is a document with `is_scratchpad`, opened by `open_scratchpad` and autosaved by `autosave_scratchpad` (`file_explorer/documents.rs:13, 64`).
- Agent writes to open files go through `BUFFERS` in `src/open_buffers.rs`, keyed by worktree root and then by path. ACP fs requests pass the agent's working directory (`client_fs.rs`), and the UI publishes every worktree's files each frame (`publish_open_buffers`, `apply_agent_writes` in `file_explorer/documents.rs`).

## Chats, worktrees and the sidebar

- **Workspace switch:**
  - It parks the editor tabs with their worktree and restores the target's (`select_workspace`, `src/app/mod.rs:638`, via `EditorState::switch_worktree`). It is never refused for unsaved files. `delete_workspace` drops a removed worktree's files.
  - It calls `align_server_to_workspace` and `swap_session_input`. Keep both calls.
- **Chat selection:**
  - `Workspace.active` (`state.rs:451`) is a `usize`, used in 45 places across 17 files.
  - Per-chat state is keyed by `SessionKey{workspace_idx, session_idx}` (`state.rs:466`) and is re-keyed when rows shift (`shift_session_rows`, `chat_sync.rs:396-436`; it also re-keys the dictation owner, drops the workspace's `heights` from every chat's transcript state and its `sidebar.search_cache`, and forgets transcript state of chats no longer listed). Transcript state itself is keyed by `ChatId` (`Session.chat_id`, `model.rs`), which never changes, so it needs no re-key.
- **A new chat has no session file until its first message** (`split_view.rs:13-21`).
- **Two chats side by side** works through `with_partner_active` (`split_view.rs:228-253`). It swaps the active workspace, the chat and the provider settings for one render, and points `conv.transcript` at the partner's entry in the per-chat store (ticket 05; the partner's private transcript copy is gone).
- **Run state** (`RunState.sessions` at `src/app/state.rs:594`, entries are `SessionRunState` at `state.rs:472`) lives in memory only:
  - It holds `completion_unseen` and `pending_approval`. An elicitation is a `pending_approval` with `elicitation: Some(_)`.
  - `stream_error` is also set for send, save, rename and title errors.
  - `AgentOutcome::{Cancelled, Failed}` exist only as events. A local Stop (`stop_agent_run`) prunes the run entry (`connection.rs:13-52`).
  - `SessionRunState.interrupted` is restored from `.jsonl.run` crash journals (`session_store/run_journal.rs`, `queue.rs:446`).
- **"Working" inputs** for the status model are the same ones today's sidebar uses (`session_row_is_running` and `agent_is_working`, `mod.rs:533-569`). Monitoring comes from `session_has_acp_background_tools` (`mod.rs:522`).
- **Sessions load without their messages.** `Session.modified` is the file mtime (`session_store.rs:187-204, 268`).
- **Sending to an archived chat unarchives it** (`streaming.rs:363-370`).
- **Chat archive** is `Workspace.archived: Vec<String>` (session files), synced to settings.json; remote workspaces map it to `ssh://` locations (`remote.rs:814-831`). It has no timestamps, so Q55's archive times go in `layout.json`.
- **Title generation** runs asynchronously after a turn (`title_gen.rs:20` `maybe_start_title_gen`, drained in `drain_title_gen`, `title_gen.rs:81`). Q61 cancels a pending one when its chat is closed.
- **The stash** (`stash.rs`) is where Q56 puts the text of a closed never-sent chat.
- **No single-instance lock** exists (Q63).
- **Owned chats** (`Session.delegated`, orchestrator workers) are kept out of the sidebar and shown above the lead's composer (`sidebar/inbox.rs:46`, `hidden_worker_chat` in `delegation.rs:174`). Hidden worker worktrees are filtered by `sidebar_hides_worktree` (`sidebar/projects.rs:269`).
- **Sidebar:**
  - The Inbox, Pinned and Projects sections, with "Show N more…" stepping, are in `sidebar/stepping.rs`. Sort order is `SidebarSort` (`settings/app_settings/types.rs:271`).
  - The History mode filters are in `sidebar/navigation.rs:419-505` (period check at 419, project and period pickers from 429).
  - Search now applies the History filters too and lists every match unfolded (`sidebar/stepping.rs:106-116`, `sidebar.rs:527`). Unloaded chats are searched on a background thread (`chat_search.rs`), with hits in `sidebar.search_cache` keyed by `(wi, si)` (`state.rs:825`).
  - The chat-row hover button is a trash icon (Delete, `sidebar/workspace_list.rs:914`).
- **Remote chat lists** arrive asynchronously after a placeholder (`remote.rs:1685-1720`).
- **Explorer and Search** are `render_file_explorer` (`file_explorer/explorer_tree.rs:446`) and `render_project_search` (`file_explorer/project_search.rs:856`), drawn as the right sidebar Explorer's Files and Search views. Each toolbar starts with the Files | Search toggle (`render_explorer_view_toggle`). Find in Files and Find References (`show_project_search`, `find_references_at_caret`) show Search; opening a file reveals it in the tree but leaves the right sidebar as it is.
- **Provider icons** are in `src/ui/provider_icon.rs`.

## Notifications

- `src/app/notify.rs` defines `Attention::{Finished, Failed, Approval}`.
- `notify_attention` checks `notify_in_background` and window focus.
- Cancelled turns are not notified (`agent_handlers.rs:475-480`).
- `completion_unseen` is set when a worker disconnects mid-turn (`agent_handlers.rs:91-95`) and on `Finished` together with `waiting_bg` (`agent_handlers.rs:481-505`).

## Persistence

- **Directories:** `app_dirs::config_dir()` and `app_dirs::data_dir()` already end in `/oxi`. Git worktrees are created under `data_dir()/worktrees` (`src/git/worktree.rs:15`).
- **Chats** are stored as JSONL under `home_config_dir()/sessions/--<sanitized root>--/`. `default_session_dir` in `src/session_store/paths.rs` builds the path with the shared helper `fsutil::workspace_dir(parent, root)`, which sanitizes the root and shortens it for Windows `MAX_PATH` (`fsutil::MAX_WORKSPACE_DIR_LEN`). `fsutil::workspace_dir_name(root)` gives the unshortened name.
- **layout.json** is handled by `src/app/layout/persist.rs`: `LayoutFile` (the file's content), `LayoutJson` (load, debounce, atomic write, keeping a damaged or newer file) and `LayoutStore::from_file` / `save_into`. Its path is `app_dirs::config_dir().join(persist::FILE_NAME)`. `persist::workspace_state_dir(data_dir, root)` names the per-worktree side folder.
- **settings.json** holds:
  - sidebar width and terminal height
  - `right_sidebar_open`, `right_sidebar_width`, `right_sidebar_tab` and the `layout_v1_migrated` flag. The flag gates the global settings migration (`migrate_to_tabbed_layout` in `settings/app_settings/migration.rs`); a file without it predates the layout (`from_current_value`), a fresh install starts migrated. The old `git_open`/`git_width` keys are read once and dropped
  - `workspaces: Vec<WorkspaceEntry>` (`settings/app_settings/types.rs:246`), each with `root_path`, `folded`, `pinned`, `archived`, `folded_groups` and `added_at`
  - the global `last_active_workspace_root_path` and `last_active_session_file`
- **Root normalisation** (trailing slash) is in `settings/app_settings/migration.rs:371-387`.
- **Atomic writes:** use `fsutil::write_atomic_private`. `write_atomic` is at `fsutil.rs:155`.
- **Existing per-feature JSON files** in `data_dir()` are `drafts.json` (`drafts.rs`) and `stashed_drafts.json` (`stash.rs`).
- **The Storage panel** is `settings_ui/storage_panel.rs`.
- **Archive** exists only in the egui app's settings.json.
- **The Tauri frontend** (`frontends/tauri`) keeps a global `chat | file | diff` tab list in localStorage (`oxi.tabs`, `frontends/tauri/src/lib/state.svelte.ts:15, 165`).

## Terminal

- The terminal is `portable-pty` 0.9 with `vt100` 0.16. Scrollback is 5000 rows (`terminal.rs:144`).
- `contents_formatted()` returns only the visible screen. To capture scrollback, walk it with `set_scrollback` and `rows_formatted`.
- OSC 7 tracking would need a `vt100` `Callbacks::unhandled_osc` handler on `TerminalCallbacks` (`terminal.rs:69-82`), which today only captures window titles.
- Focus is a single flag, `terminal_ui.had_focus_last_frame` (`terminal_panel.rs:102`).

## Per-chat transcript (tickets 05–08)

- `conv.transcript` is `ConversationState.transcript: ChatTranscripts` (`state.rs`, store in `src/app/transcripts.rs`, ticket 05). It holds one `TranscriptState` (type at `state.rs:961`) per chat, keyed by `ChatId` (`model.rs`, `Session.chat_id`), and dereferences to the current chat's. Per-chat state is view state, not messages: scroll flags and a per-chat scroll id, the unit height cache, the `rendered` set, the find bar, the message menu and held selection, and the turn-changes and evidence card caches. Messages stay in `Session.messages`.
- The current entry follows the active chat: `OxiApp::follow_active_chat` runs in the chat switches (`select_session_in_workspace`, `select_workspace`, `new_chat`, `delete_session`, `delete_workspace`, `shift_session_rows`, `remote.rs` non-persist pick), in `with_partner_active`, and at the top of `logic`. Other chats' entries are reached with `conv.transcript.chat_mut(chat_id)`, or by row with `OxiApp::transcript_mut(key)` (ticket 06) / `transcript(key)` (`transcripts.rs`, ticket 07).
- Switches don't reset scrolling (06). A fresh entry has `scroll_to_bottom_once` set, so a chat opens at its newest message the first time and where it was left after that. A transcript is drawn under `transcripts::transcript_ui_id(chat)` (explicit `UiBuilder::id` in `render_chat_column` and the split partner's body), so its egui scroll state is the same in every pane.
- Ticket 07: `render_conversation(ui, key, ..)` draws any chat by `SessionKey` from that chat's entry; the main column passes the active key, the split's partner pane its partner. Its find bar (`chat_find_matches(key, ..)`, `render_chat_find_bar(ctx, key, ..)`, `close_chat_find(key)`) and message menu (`detect_message_menu(.., key, ..)`, `hold_selection_for_message_menu(ctx, key)`, `render_message_menu(ctx, key)`, `fork_chat(key, ..)`) act on that chat. Commands for the focused chat (Cmd+F `open_chat_find`, `find_in_chat`, Escape, the header's find toggle, `chat_find_open()`, the right-click pre-pass, prompt stepping, `approval_keys_free`, `session_rows_can_shift`) name the active key. Still on the active chat inside the renderer, for 08: the approval card and its "Approval needed" pill, the status banner, the empty state, the subagent roster and sub-chat, the stall and background-wait notices' actions, the review follow-up. The cards take the rendered chat's `ChatId` (06).
- `SplitView.transcript` was removed in 05: the partner's state is its own store entry.
- `heights` and `rendered` are still keyed by `(workspace_idx, session_idx, unit)` inside each chat's entry. `shift_session_rows` drops the workspace's heights from every entry and forgets entries of chats no longer listed (`forget_gone_chat_transcripts`).
- `drain_turn_changes` drains every chat's card jobs, not just the current one's.
- Agent handlers, compaction and export never touch it. Streaming and the queue only set `scroll_to_bottom_once`; that flag accounts for 27 of the 67 writes.
- 102 uses in 19 files (chains split across lines included): 67 writes and 35 reads.

Writers (67 at 05; the send, switch and card groups were migrated in 06, rendering, menu, find and demos in 07):
- send and stream (06: all `transcript_mut(key)`, no active-chat guard): `streaming.rs` `send_message_for` and `start_autonomous_turn`, `queue.rs` `show_steered_message`, `image_gen_chat.rs` `start_image_command` and `finish_image_job`, `import_sessions.rs`, `rewind.rs` `apply_rewind`. All are scroll requests.
- chat and workspace switch (06): the resets in `mod.rs` `select_workspace`/`select_session_in_workspace`, `sessions.rs` `new_chat`/`delete_session`/`delete_workspace` and the focus-swap save/restore in `split_view.rs` were removed. Still writing, by chat: `chat_sync.rs` `reload_session_from_disk` (heights + scroll), `chat_sync.rs` `shift_session_rows` (every chat), `remote.rs` snapshot (heights), `split_view.rs` `open_split`, `close_split`, `send_to_split_partner`.
- rendering caches: `conversation.rs` (10; heights, rendered, viewport, scroll flags). Migrated in 07: `chat_mut(chat)` of the chat drawn.
- message menu and selection: `fork.rs` (8). Migrated in 07.
- find: `conversation/find.rs` (6), `terminal_panel.rs` (2). Migrated in 07.
- cards (06): `render_chat_changes`, `revert_chat_changes`, `render_evidence` and `rerun_evidence_checks` take the rendered `ChatId` and use `chat_mut`; the drain covers every chat
- demos: `demo_recording.rs` (7; all scroll). Migrated in 07 (`shown_transcript(app)`, the active chat's entry).

Readers (35):
- rendering: `conversation.rs` (17). Migrated in 07.
- message menu: `fork.rs` (3), `chat_sync.rs` `session_rows_can_shift` (1). Migrated in 07.
- find and Escape: `eframe_app.rs` (1), `main_area.rs` (1), `terminal_panel.rs` (1). Migrated in 07.
- split: none left (06 removed the focus swap's save and restore of the scroll flag)
- cards: migrated with their writers in 06; tests in `turn_changes.rs` still read the current chat (3)
- demos: `demo_recording.rs` (5; asserts). Migrated in 07.

## Proposed module layout

```
src/app/layout/
  mod.rs        // exists: LayoutStore, Command, Place, Effect, Confirm, ConfirmItem, Busy, ChatFacts, Facts
  model.rs      // exists: Layout, Group, SplitNode, Tab, TabKey, ChatRef, DocRef, DiffSource, TabId, GroupId
  ops.rs        // exists: Worktree (one layout + reopen stack + recent chats) and every command
  tests.rs      // exists: seam 1 tests, invariant fuzz, purity scan
  status.rs     // ChatSignals → ChatStatus, unseen rules, roll-ups, Smart sort key
  reconcile.rs  // exists: SessionInfo, Presence, Probe, paths_to_probe, reconcile (steps 2–10), refresh (live), LayoutStore::{retain_workspaces (step 1), chats_refreshed}; tests in reconcile/tests.rs
  migrate.rs    // exists: ChatList, Migration, ChatsLoaded, migrate, LayoutStore::chats_loaded (reconcile or migrate, Q49); tests in migrate/tests.rs
  persist.rs    // exists: LayoutFile, LayoutJson (load/debounce/write), workspace_state_dir, seam 2 tests
```

`Tab` carries `draft: bool` (an unsaved buffer kept in a side file) and `cwd: Option<PathBuf>` (a terminal's directory) for reconcile steps 3 and 4. `persist.rs` does not save them yet: `decode_tab` sets them to `false`/`None`. Terminal tabs (18) and hot exit (23) add them to `TabDto`.

`model`, `ops`, `status`, `reconcile` and `migrate` must not depend on egui. The UI side is `main_area.rs`, a new `tab_strip.rs`, the left sidebar and the right sidebar. `mod layout` in `src/app/mod.rs` allows dead code outside tests until the UI uses it (ticket 09).

## State being replaced (reference counts at `dfee2f3`)

| State | References |
|---|---|
| `EditorState.documents`, plus `active`, `hidden_active`, `split_with_chat`, `split_ratio`, `split_rendered`, `split_fits`, `markdown_preview_active`, `diff_tab_active`, `navigation_back`/`navigation_forward` | 340 in 33 files |
| `conv.diff_view` | 24 in 15 files |
| `conv.git.diff` | 14 in 11 files |
| `pending_split` | 6 in 4 files |
| `SplitView` and `conv.split` | 18 in 4 files |
| `SidebarMode` | removed (ticket 16): Explorer and Search are `RightSidebarState.explorer` |
| `git_ui.open` (including `pull_requests.rs`, `focus_mode.rs`, `commit_gen.rs`, `browser_panel.rs`) | replaced by `conv.right_sidebar.open` and `source_control_shown()` (ticket 15) |
| `completion_unseen` | 33 in 12 files |
| `Workspace.active` (kept as a derived cache) | 45 in 17 files |

## Key handling sites

Update these together:
- `src/app/commands.rs` (definitions and palette)
- `eframe_app.rs:381-848` (`handle_app_keys` orders sheet, font, editor-tab and global keys; `handle_global_shortcuts` from 410)
- `editor_tabs.rs:1040-1093`
- `sidebar/stepping.rs:384-446`
- `file_explorer/folding.rs`
- `file_explorer/editor_commands.rs`
- `shortcuts_overlay.rs`

## Existing tests and demos to update

- `sidebar/stepping.rs`: 28 tests
- `file_explorer/tests.rs`: 29 tests
- the `split_view.rs` tests (4)
- `delegation/tests.rs` (13)
- the demos `demo_recording.rs` and `workflow_review.rs`
- Prior art for UI smoke tests: the `egui_kittest` harness tests in `composer.rs` (also `sidebar/workspace_list.rs`, `turn_changes.rs`)
