# Code map: tabbed workspace layout

This file is a companion to `spec.md`. The spec says *what* to build. This file says *where* that touches the code today.

- The facts were re-verified at `dfee2f3`, so line numbers will drift.
- The tickets in `issues/` point to sections of this file by heading. Refresh it when the code moves, and delete it when the last ticket closes.

## Framework and layout

- **egui/eframe 0.35.** The panels are rects placed by hand in `src/app/main_area.rs`:
  - left: the sidebar, which is only the navigator (`render_sidebar`). Its Chats/Explorer/Search modes are gone (ticket 16); ⌘B is a plain toggle
  - centre: a chat, the editor, a Chat|Editor split or a Chat|Chat split (`src/app/split_view.rs`)
  - right: the right sidebar (`src/app/right_sidebar.rs`: `RightSidebarState` at `conv.right_sidebar`, the tab bar, `toggle_right_sidebar`, `show_right_sidebar_tab`, `source_control_shown`, and for Explorer `ExplorerView::{Files, Search}`, `explorer_shown`, `show_explorer`, `toggle_explorer`). Its tabs are `settings::RightSidebarTab` (`settings/app_settings/types.rs`): `Explorer`, `SourceControl` and `History` (ticket 17: `chat_history.rs`, state at `conv.history`, `history_shown`, `show_history`, `search_history`, `render_history`). Explorer's Files | Search toggle is `RightSidebarState.explorer`, not saved. Source Control is `git_panel.rs` (`render_source_control`, `GitTab::{Changes, Branches, History, Compare}`; History is labelled "Git History")
  - bottom: the terminal panel (`terminal_panel.rs`), parked per workspace (at most 6, `terminal_panel.rs:34`), and the status bar
- After the change, `main_area.rs` keeps placing the columns by hand: left sidebar, centre groups, right sidebar. The terminal panel and status bar stay as `Panel::bottom`.
- **Window chrome** is in `src/ui/window_chrome.rs` (`sidebar_toggle` top-left, `right_sidebar_toggle` top-right) and focus mode in `src/app/focus_mode.rs` (hides both sidebars and the terminal).

## Editor and diffs

- **File tabs (ticket 12)** are layout tabs (`TabKey::File`, `TabKey::Scratchpad`) in the unified strip; `src/app/file_explorer/file_tabs.rs` joins them to the documents. The layout decides which tab is in front; `EditorState.documents` is the shown worktree's document store (one per path) and `editor.active` a cache.
  - Every place that shows a document calls `show_document(index)` (opens or focuses its tab; a preview when `preview_editor_file` asked for one); `follow_file_tabs(window_focused)` (after `follow_layout` in `logic`) points `editor.active` at the file tab in front, loads its document lazily (`load_tab_document`, which does not re-open the tab), shows a diff or commit tab (`diff_tabs.rs`), or hides the editor when a chat is in front. It also makes an edited preview permanent (`promote_edited_preview`).
  - Preview tabs (ticket 13): Explorer's single click is `preview_editor_file` (`FileTabState.preview_path`, consumed by `show_document`), its double click `open_editor_file`; a permanent open of a previewed key promotes it (`Command::Open`). `apply_layout` forgets the documents of a preview that `Preview` / `Back` / `Forward` replaced (`forget_closed_tabs`).
  - Closing: `request_close_tab(tab)` (strip ✕, ⌘W via `close_active_editor_tab`) runs `Command::Close`; `AppFacts::unsaved` makes it ask (`EditorPrompt::Close`). `drop_document(index)` closes a document and its tabs (file and buffer-editing diffs) without asking (delete, Don't Save). `forget_closed_document` keeps a document another tab still shows (a diff tab shows its file's: `document_tab_keys` maps diffs to their file's key).
  - Deleted files: `FileTabState.missing`, checked on window focus gain and when a tab comes to the front (`look_for_file`); `failed` holds files that could not load.
  - Renames: `rename_file_tabs` → `LayoutStore::rename_path` (`layout/ops.rs`) from the explorer's rename.
  - Untitled buffers (ticket 19): `src/app/file_explorer/untitled.rs`. `new_untitled_file` runs `Command::NewUntitled` (lowest free number per worktree) and `push_untitled_document(n)`; `EditorDocument.untitled: Option<u32>`, whose `path` is only `Untitled-n` (relative: never a real file; `sync_from_disk`, `save_to_disk`, `reload_from_disk` skip or refuse it). `StripTab::Untitled(tab, n)`. Save goes through `save_untitled(wi, n)` (native dialog, `ask_where_to_save`) → `save_untitled_as(wi, n, path)` → `Command::SaveUntitled { n, path }` (re-key in place, or merge into the file's tab) and the document becomes the file's (or gives way to an open one). The close prompt's Save & close uses `write_untitled` then drops it; Close All saves untitled buffers first (`save_untitled_documents` in `safety.rs`).
  - `editor_in_front()` replaces `editor.active.is_some()` (and the old `diff_view.open` checks) as "the editor is showing"; it is true for file, untitled, scratchpad, diff and commit tabs. `editor_title()` names the file, diff (`x.rs (Staged)`) or commit in the header.
  - Worktrees without a loaded layout (the no-workspace stand-in, a remote before its list) keep the old model: `strip_tabs(wi)` is `None`, and the editor header shows a Chat pill and a ⌄ list of open files.
  - The editor's own header (`render_editor_tabs`, `editor_tabs.rs`) has the Markdown preview toggle (`EditorDocument.markdown_preview_open`, per document; hidden while a diff shows), the side-by-side chat button (ticket 14) and New File. Without a strip it also has the Chat pill, back/forward through editor locations and the ⌄ list. The pseudo-tabs are gone (ticket 13).
  - Open files are kept per worktree (ticket 04): `documents` holds the shown worktree's, `EditorState.parked_documents` (a `BTreeMap` keyed by `root_path`) holds the others', and `EditorState::switch_worktree` swaps them (`src/app/file_explorer/worktree_files.rs`). `EditorState::all_documents` iterates every worktree's files.
  - `EditorDocument` (`state.rs:293`) still has `pinned`, read only without a strip (the old model). With one, pins are the layout's (ticket 11): Close All Tabs (`request_close_all_editor_tabs`, `file_explorer/safety.rs`) asks Save all / Don't save / Cancel about the unpinned tabs' files and untitled buffers (`document_pinned`) and then runs `Command::CloseEditorTabs` (every unpinned file, untitled, diff, commit and scratchpad tab; chats and terminals stay). A document counts as pinned when any pinned tab shows it, its diff tabs included.
  - The tab identity key is `layout::TabKey` (`src/app/layout/model.rs`, ticket 01). The keyboard enum in `editor_tabs.rs` that was also called `TabKey` is now `TabShortcut`.
  - ⌘1–9 and ⇧⌘] / [ step and pick strip tabs, chats and files alike (`step_tab`, `select_tab` in `file_tabs.rs`). `handle_editor_tab_keys` only takes Jump Back / Forward (editor locations, `navigation_back/forward`) where there is a strip.
  - Back / forward through tabs (ticket 13): `Command::Back` / `Forward` (`layout/ops.rs`: `Worktree.back/forward`, `Visit`, `HISTORY_DEPTH` 50, recorded in `Worktree::apply` whenever the active tab changes); `LayoutStore::can_go_back/forward`; the strip's chevrons call `go_through_tabs` (`tab_strip.rs`).
  - PDF/doc/sheet/slide previews are owned by the tab: `EditorDocument.preview: Option<Box<DocumentPreview>>` (`state.rs:325`, type at `file_explorer/document_view.rs:21`). Closing the tab drops parse results and cancels renders; a reload clears it (`media_view.rs:175`). A file tab carries its preview with it, so nothing global needs re-keying.
- **Diff and commit tabs (ticket 13)** are `TabKey::Diff { path, source }` and `TabKey::Commit(hash)`, joined to the editor by `src/app/file_explorer/diff_tabs.rs` (`DiffTabState` at `FileTabState.diffs`, keyed by `(worktree root, TabKey)`). `DiffSource` (`WorkTree`, `Staged`, `Compare{base, old_path}`, `Unsaved`) is in `layout/model.rs`; `diff_editor.rs` re-exports it and keeps its `impl` (git base, block actions). Labels: `diff_tabs::source_label` / `commit_label`.
  - Openers: `open_diff_tab(relative, source, line, preview)`, `open_commit_tab(hash, preview)`; `open_document_diff(index, source, at)` (file tab menu, gutter markers); `close_document_diff` ("Close diff": the file's tab comes forward, the diff tab closes). Callers: Source Control rows (`changes.rs`, preview), Compare rows (`compare.rs`, preview), Git History rows (`refs.rs`, preview; double click keeps), the turn-change card (`turn_changes.rs`, permanent).
  - A diff of a text or image file shows its file's document in diff mode: `EditorDocument.diff` is the diff of the tab in front; the other diff tabs' `DocumentDiff`s are parked in `DiffTabState.parked` and swapped in by `show_diff_tab` (the file's own tab parks it again). Every diff but Staged shares the document (`TabKey::document()`), so it counts for unsaved-close checks. `load_diff_document` loads a diff's file without opening its file tab (`insert_loaded_document`).
  - A commit, and a diff of a file with no text (deleted, binary, remote not open yet), shows Git's patch (`show_patch_tab`, `render_patch_tab`): asked for when the tab comes to the front (`GitOp::ShowDiff` / `ShowCompareDiff` / `ShowCommit`), taken from `conv.git.diff` when its title is this tab's (`patch_title`), kept per tab in `DiffTabState.patches`. `conv.git.diff` is only the git worker's transport now; `ClearDiff` goes out when the last patch tab closes.
- The scratchpad is `src/scratchpad.rs`, and it is shared with agent tools (`src/agent/tools/scratchpad.rs`).
  - In the editor it is a document with `is_scratchpad`, opened by `open_scratchpad` and autosaved by `autosave_scratchpad` (`file_explorer/documents.rs:13, 64`).
- Agent writes to open files go through `BUFFERS` in `src/open_buffers.rs`, keyed by worktree root and then by path. ACP fs requests pass the agent's working directory (`client_fs.rs`), and the UI publishes every worktree's files each frame (`publish_open_buffers`, `apply_agent_writes` in `file_explorer/documents.rs`).

## Chats, worktrees and the sidebar

- **Chat tabs (ticket 09)** are `src/app/chat_tabs.rs`: `OxiApp.layouts: chat_tabs::Layouts` holds the `LayoutStore`, `layout.json` (`None` in tests) and the file's meta (`migrated_v1`, `archived_at`, `last_visited`).
  - A worktree's layout is shown once its chat list has loaded (`Layouts::is_loaded`): `restore_layouts` at start (local worktrees), `layout_chats_changed(wi)` on a remote's first list, a folder added later, a disk sync, a sidebar archive/unarchive and an unarchiving send. Before that, `chat_tabs(wi)` is `None` and the sidebar lists the worktree's chats as before.
  - `chat_tabs(wi)` lists `ChatTab { tab, si, view_only }` in strip order (left group first). `tab_chat_ref(wi, si)` / `session_of_chat(wi, &ChatRef)` map rows and refs; `ChatRef::InMemory` holds `ChatId::raw()`.
  - `apply_layout(wi, command)` runs a command with the app's `Facts` and carries out `ArchiveChat` / `UnarchiveChat` (settings `archived`; `UnarchiveChat` also drops `archived_at`) and `KillTerminal`; the chat effects go to `carry_out_chat_effect` (`chat_close.rs`). `AppFacts` busy is `chat_status` (ticket 21): NeedsYou, Working, Monitoring ask; `running_owned` is `running_owned_chats(lead)` (`delegation.rs`).
  - The row cache follows the layout: `select_session_in_workspace` opens or focuses the chat's tab first; `new_chat_at(place)` (⌘N: `Place::Active`, fork: `Place::After(source)`); `delete_session` applies `DeleteChat`; `new_worktree_layout` gives a created worktree its entry with one chat tab (Q26). `follow_layout` (top of `logic`) settles pending archive times, upgrades new chats' keys, drops tabs of new chats that are gone, and points `Workspace.active` at each worktree's current chat. A worktree with no chat tab keeps its row cache (ticket 10).
  - Saving: `poll_layout_json` each frame, `flush_layout_json` in `on_exit`.
- **The tab strip** is `src/app/tab_strip.rs` (`render_tab_strip`, drawn under `render_chat_header` in `main_area.rs` over a chat and over the editor): back / forward chevrons at its left (`nav_button`, `go_through_tabs`), then `strip_tabs(wi)` (`StripTab::{Chat, File, Scratchpad, Untitled, Diff, Commit, Terminal}`, `file_tabs.rs`) in layout order. Every tab's menu starts with `tab_menu` (Close, Close Others, Close to the Right, Pin / Unpin; ticket 11). Chat tabs have provider icon, title and ✕ (ticket 10: closing stops and archives), then Rename… (inline) and Copy Path; file, untitled, diff and commit tabs (`tab_strip/file_tab.rs`) have an icon, a dirty dot, strike-through when deleted, italics while a preview (double click: `FileTabAction::Promote`), then their own items (file: Save, Reveal, Show Git changes, Compare with saved, Copy Path; diff: Open File, Reveal, Copy Path; commit: Copy Commit Hash; Keep Open on a preview) handled by `file_tab_action`; terminal tabs (ticket 18) have a terminal glyph and ✕. A pinned tab has `pin_button` (unpins) in its ✕'s place and no middle-click close. Dragging a tab (`tab_drop`, `TabDrag` payload) runs `Command::Reorder` within its group and section (pinned or not); the strip scrolls near its ends meanwhile. Pinning or dragging a preview makes it permanent (`set_pinned`, `Reorder` in `layout/ops.rs`). "+" (`new_tab_menu`: Chat, Terminal) and a ⌄ menu of all tabs. The highlight follows the layout's active tab; `Layouts.strip_shown` is `(root, TabId)`. Every single-tab close (✕, middle click, menus, ⌘W, Ctrl+Shift+W) goes through `request_close_tab` → `close_tabs` (`chat_tabs.rs`); bulk closes (Close Others, Close to the Right, Close All Tabs) through `request_close_tabs(command)` (`file_tabs.rs`, saves the scratchpad first) → `close_tabs`, which asks the editor's one-file Save / Don't Save / Cancel only for a single `Close`. Pins: `tab_pinned(wi, tab)`, `pin_tab(wi, tab, pinned)`, `chat_pinned(wi, si)` (`src/app/tab_pins.rs`). Keys: `take_tab_bracket` (⇧⌘] / [), `take_tab_digit` (⌘1–9 / Alt+1–9) → `step_tab`, `select_tab`.
- **Workspace switch:**
  - It parks the editor tabs with their worktree and restores the target's (`select_workspace`, `src/app/mod.rs:638`, via `EditorState::switch_worktree`). It is never refused for unsaved files. `delete_workspace` drops a removed worktree's files.
  - It calls `align_server_to_workspace` and `swap_session_input`. Keep both calls.
- **Chat selection:**
  - `Workspace.active` (`state.rs:451`) is a `usize`, used in 45 places across 17 files.
  - Per-chat state is keyed by `SessionKey{workspace_idx, session_idx}` (`state.rs:466`) and is re-keyed when rows shift (`shift_session_rows`, `chat_sync.rs:396-436`; it also re-keys the dictation owner, drops the workspace's `heights` from every chat's transcript state and its `history.search_cache`, and forgets transcript state of chats no longer listed). Transcript state itself is keyed by `ChatId` (`Session.chat_id`, `model.rs`), which never changes, so it needs no re-key.
- **A new chat has no session file until its first message** (`split_view.rs:13-21`).
- **Two chats side by side** (`render_split_chat`, `split_view.rs:283`) draws the focused chat with `render_chat_column` and the other with `render_partner_pane` (`split_view.rs:404`), each by key from its own state; nothing is swapped (ticket 08). The other pane's header names its own agent and model (`pane_label`, from the chat's config, which `render_partner_pane` ensures). Its approval card, error, notices and cards act on that chat. Actions there that go through the composer (Retry, Continue, switch agent, compact, review, Apply fixes, the empty state's agent pick and suggestions) call `focus_chat(key)` first (`split_view.rs:189`), which swaps focus. "Send to both" is `send_to_split_partner` → `send_message_for(partner)`, the composer carrying the payload.
- **Run state** (`RunState.sessions` at `src/app/state.rs:594`, entries are `SessionRunState` at `state.rs:472`) lives in memory only:
  - It holds `pending_approval`. An elicitation is a `pending_approval` with `elicitation: Some(_)`. The old in-memory `completion_unseen` is gone (ticket 22): unseen is the chat tab's persisted flag.
  - `stream_error` is also set for send, save, rename and title errors.
  - `AgentOutcome::{Cancelled, Failed}` exist only as events. A local Stop (`stop_agent_run`) prunes the run entry (`connection.rs:13-52`).
  - `SessionRunState.interrupted` is restored from `.jsonl.run` crash journals (`session_store/run_journal.rs`, `queue.rs:446`).
- **"Working" inputs** for the status model are the same ones today's sidebar uses (`session_row_is_running` and `agent_is_working`, `mod.rs:533-569`). Monitoring comes from `session_has_acp_background_tools` (`mod.rs:522`).
- **Closing chats (ticket 10)** is `src/app/chat_close.rs` (tests `chat_close/tests.rs`):
  - `current_chat_key() -> Option<SessionKey>`: the layout's current chat (Q62); `None` = the landing view. `active_session_key()` stays the row cache (always a valid row); code acting on "the chat in front" asks `current_chat_key` (chat ⌘F `open_chat_find`, prompt stepping, the chat `AppAction`s in `commands.rs`, `active_chat_is_visible`, the header's find/split/title, the sidebar's selected row).
  - Close paths: tab ✕ / middle click / menu Close (`tab_strip.rs` › `request_close_tab`), ⌘W (`handle_tab_command_keys` › `close_current_chat_tab` › `request_close_tab`), the sidebar row's ✕ and "Archive chat" (`close_chat_row`: `request_close_tab` in the active worktree, `close_tabs` in another; a plain archive before tabs load). All end in `close_tabs` (`chat_tabs.rs`). ⌘⇧T is `reopen_closed_tab` (`handle_global_shortcuts`, `commands.rs` "Reopen Closed Tab").
  - `carry_out_chat_effect`: `StopAgent` (owned chats via `stop_owned_chat`, else `stop_agent_run`), `KillBackgroundTools` (`acp.stop`), `StashComposer` (`stash_draft`), `DropNewChat` (the only row stays as the landing's blank chat), `DeleteChatDraft`. The confirm texts are `close_confirm_texts` (chat items; `confirm.rs` keeps 18's terminal wording otherwise).
  - Archive time (Q61): `chat_archived` queues the file in `Layouts.closing`; `settle_archive_times` (each frame and after effects) writes `archived_at` once the chat no longer runs, and drops pending title generation at close.
  - Q55: `date_user_messages(wi)` (before reconcile in `layout_chats_changed`) keeps each archived local chat's mtime and last 512 bytes (`LastLook`); a later change whose added lines hold a user message (not a summary or report) sets `SessionInfo.last_user_message` to the file's mtime. `chat_sync.rs` now refreshes the layout when an archived chat's file changed.
  - `unarchive_chat(key)`: sending to an archived chat (`send_message_for`) and "Unarchive chat" open its tab (`Place::Active`).
  - `delete_session` (`sessions.rs`) deletes running chats too: `DeleteChat` first, then `stop_agent_run`, the composer moving to the chat in front.
- **The landing view** is `src/app/landing.rs` (`render_landing_view`, from the top of `render_chat_column` when `current_chat_key()` is `None` and no terminal tab is in front): New Chat (`new_chat`, which reuses the worktree's blank chat row), New Terminal (`open_terminal_tab`), Open File, and `recently_archived_chats(wi)` (last archived first, owned chats left out, 8).
- **Chat status (ticket 21)** is `src/app/agent_status.rs`: `chat_signals(wi, si)` → `layout::ChatSignals` (needs_you = pending approval; working = waiting_response, a streaming last message, compacting this chat or `delegated.working()`; monitoring = ACP background tools; plus the tab's `last_outcome`), `chat_status(wi, si)` → `ChatStatus`, `record_outcome(key, Outcome)` (finds the chat's tab by session file or in-memory id; no tab, nothing kept), `mark_crashed_turns_failed()` (start-up, via `run_journal::left_unfinished`), `paint_status_glyph(ui, response, status)` (an accessibility node `Status: <name>`). Outcomes are recorded in `agent_handlers.rs` (`Finished`, mid-turn disconnect), `stop_agent_run` (`connection.rs`, only while waiting) and `recover_interrupted_run` (`queue.rs`). The tab strip and the sidebar chat rows draw the glyph; `stream_error` is not an input.
- **Unseen, roll-ups, Smart sort (ticket 22)** are in `agent_status.rs` too: `watch_unseen(ctx)` (every frame in `logic`, after `drain_agent`: each loaded worktree's chat tabs with their status and whether the user looks at them, i.e. `current_chat_key()` while `active_chat_is_visible`, or the split partner drawn last frame via `SplitView.partner_drawn`), `chat_unseen(wi, si)` (the tab's flag; a chat without a tab is never unseen), `set_chat_unseen(key, bool)` (Mark Read/Unread, the tab menu), `roll_up_rows(rows)` (the chats a sidebar row lists: non-view-only chat tabs, or before load the non-archived, non-owned chats). Worktree rows and folded project rows draw the roll-up glyph at the right edge and go bold while a chat is unseen (`render_sidebar_workspace`); chat rows and tabs bold their title. `SidebarSort::Smart` sorts projects and worktrees by `RollUp::smart_key(last activity)` (`sidebar/projects.rs`); chats sort by last activity under it.
- **Sessions load without their messages.** `Session.modified` is the file mtime (`session_store.rs:187-204, 268`).
- **Sending to an archived chat unarchives it** and opens its tab (`unarchive_chat`, ticket 10).
- **Chat archive** is `Workspace.archived: Vec<String>` (session files), synced to settings.json; remote workspaces map it to `ssh://` locations (`remote.rs:814-831`). It has no timestamps, so Q55's archive times go in `layout.json`.
- **Title generation** runs asynchronously after a turn (`title_gen.rs:20` `maybe_start_title_gen`, drained in `drain_title_gen`, `title_gen.rs:81`). Q61 cancels a pending one when its chat is closed.
- **The stash** (`stash.rs`) is where Q56 puts the text of a closed never-sent chat.
- **No single-instance lock** exists (Q63).
- **Owned chats** (`Session.delegated`, orchestrator workers) are kept out of the sidebar and shown above the lead's composer (`sidebar/inbox.rs:46`, `hidden_worker_chat` in `delegation.rs:174`). Hidden worker worktrees are filtered by `sidebar_hides_worktree` (`sidebar/projects.rs:269`).
- **Sidebar:**
  - The Inbox, Pinned and Projects sections, with "Show N more…" stepping, are in `sidebar/stepping.rs`. Sort order is `SidebarSort` (`settings/app_settings/types.rs:271`): Date created, Last activity or Smart (ticket 22).
  - History (ticket 17) is the right sidebar's History tab, not a left-sidebar mode: `chat_history.rs` (`HistoryState` at `conv.history`: query, project and period filters, `search_cache` keyed by `(wi, si)`; `history_chats` lists every chat of the sidebar's projects and work trees, newest first, archived ones marked; `open_history_chat` unarchives then selects). The left sidebar has no search field any more: its search button and ⌘⇧E call `search_history`, "Show N more…" calls `show_project_history`. Unloaded chats are searched on a background thread (`chat_search.rs`). Deleting a chat of any worktree is `delete_chat(key)` (`sessions.rs`); Export as Markdown is `export_chat_markdown(key)`, which reads an unloaded local chat from its file without opening it.
  - The chat-row hover button is ✕ (close, ticket 10). A pinned chat shows its pin there instead (Q57, `sidebar_row_pin`: always while idle, in place of its age; a click unpins the tab). The row menu's Pin chat / Unpin chat pins the chat's tab; Archive chat is disabled while pinned. Rows sort pinned first by `chat_pinned` (the tab's pin, or the old `Workspace.pinned` list before the worktree has a layout). Delete chat… stays in the row's menu, enabled while running.
  - Daily list (ticket 09): a loaded worktree's chat rows are its non-view-only chat tabs in strip order (`sidebar_row_chats`), with no "Show N more…" for chats. A project's main checkout is always a row of its own (`sidebar_row_place`, `list_row_chats`, `render_sidebar_workspace`): its branch with a "main" badge, or the folder name when there is no branch. A project row click folds and unfolds it.
- **Remote chat lists** arrive asynchronously after a placeholder (`remote.rs:1685-1720`).
- **Explorer and Search** are `render_file_explorer` (`file_explorer/explorer_tree.rs:446`) and `render_project_search` (`file_explorer/project_search.rs:856`), drawn as the right sidebar Explorer's Files and Search views. Each toolbar starts with the Files | Search toggle (`render_explorer_view_toggle`). Find in Files and Find References (`show_project_search`, `find_references_at_caret`) show Search; opening a file reveals it in the tree but leaves the right sidebar as it is.
- **Provider icons** are in `src/ui/provider_icon.rs`.

## Notifications

- `src/app/notify.rs` defines `Attention::{Finished, Failed, Approval}`.
- `notify_attention` checks `notifies(key, focused)`: `notify_in_background`, window focus, and not an owned chat (ticket 21).
- Finished is delayed (ticket 21): `notify_finished_later` queues it in `OxiApp.finished_notices` (`FinishedNotices`, `FINISHED_DELAY` = 1.5 s); `send_due_notices` (in `logic`, after `drain_agent`) sends the due ones whose chat is not NeedsYou, Working or Monitoring (`due_finished_notices`).
- Cancelled turns are not notified (`agent_handlers.rs:475-480`).
- Unseen is no longer set by the agent handlers: `watch_unseen` sets it when a chat's status enters Done, Failed or NeedsYou while nobody looks (ticket 22).

## Persistence

- **Directories:** `app_dirs::config_dir()` and `app_dirs::data_dir()` already end in `/oxi`. Git worktrees are created under `data_dir()/worktrees` (`src/git/worktree.rs:15`).
- **Chats** are stored as JSONL under `home_config_dir()/sessions/--<sanitized root>--/`. `default_session_dir` in `src/session_store/paths.rs` builds the path with the shared helper `fsutil::workspace_dir(parent, root)`, which sanitizes the root and shortens it for Windows `MAX_PATH` (`fsutil::MAX_WORKSPACE_DIR_LEN`). `fsutil::workspace_dir_name(root)` gives the unshortened name.
- **Hot exit (ticket 23)** is `src/app/file_explorer/hot_exit.rs` (`FileDrafts` at `EditorState.file_drafts`). Unsaved file and untitled buffers that are tabs of a loaded layout are written to `persist::draft_file(data_dir, root, tab)` = `workspace-state/--<root>--/drafts/t<N>`: `write_file_drafts` just before a due `layout.json` write (`poll_layout_json`), `save_file_drafts` in `on_exit` before scrollback and `flush_layout_json`. `watch_file_drafts` (every frame, from `poll_layout_json`) makes an edit a layout change and deletes the draft of a buffer that is clean again; `Effect::DeleteDraft` → `delete_file_draft`. `Tab.draft: Option<Draft>` records the file's `DiskStamp` (mtime secs, length). `restore_file_drafts(wi)` (end of `layout_chats_loaded`) restores them eagerly as dirty documents; `Draft::changed_on_disk` decides the banner (`render_changed_on_disk`: Compare / Keep mine / Reload from disk). Quitting (`guard_editor_exit`) asks only about `lost_on_quit` documents (no loaded layout, no file tab, failed scratchpad autosave) and failed settings.
- **layout.json** is handled by `src/app/layout/persist.rs`: `LayoutFile` (the file's content), `LayoutJson` (load, debounce, atomic write, keeping a damaged or newer file) and `LayoutStore::from_file` / `save_into`. Its path is `app_dirs::config_dir().join(persist::FILE_NAME)`. `persist::workspace_state_dir(data_dir, root)` names the per-worktree side folder.
- **settings.json** holds:
  - sidebar width and terminal height
  - `right_sidebar_open`, `right_sidebar_width`, `right_sidebar_tab` and the `layout_v1_migrated` flag. The flag gates the global settings migration (`migrate_to_tabbed_layout` in `settings/app_settings/migration.rs`); a file without it predates the layout (`from_current_value`), a fresh install starts migrated. The old `git_open`/`git_width` keys are read once and dropped
  - `workspaces: Vec<WorkspaceEntry>` (`settings/app_settings/types.rs:246`), each with `root_path`, `folded`, `pinned`, `archived`, `folded_groups` and `added_at`. `pinned` (the old sidebar chat pins) is read only by migration, which makes them pinned tabs, and by `chat_pinned` until the worktree has a layout; nothing writes it any more except dropping an entry when a chat is archived before its worktree's tabs load
  - the global `last_active_workspace_root_path` and `last_active_session_file`
- **Root normalisation** (trailing slash) is in `settings/app_settings/migration.rs:371-387`.
- **Atomic writes:** use `fsutil::write_atomic_private`. `write_atomic` is at `fsutil.rs:155`.
- **Existing per-feature JSON files** in `data_dir()` are `drafts.json` (`drafts.rs`) and `stashed_drafts.json` (`stash.rs`).
- **The Storage panel** is `settings_ui/storage_panel.rs`.
- **Archive** exists only in the egui app's settings.json.
- **The Tauri frontend** (`frontends/tauri`) keeps a global `chat | file | diff` tab list in localStorage (`oxi.tabs`, `frontends/tauri/src/lib/state.svelte.ts:15, 165`).

## Terminal

- The terminal is `portable-pty` 0.9 with `vt100` 0.16. Scrollback is 5000 rows (`terminal.rs:144`).
- `contents_formatted()` returns only the visible screen. `src/terminal/scrollback.rs` (ticket 24) walks the scrollback with `set_scrollback` and `rows_formatted`: `capture(screen, MAX_BYTES)` returns the newest whole rows up to 512 KB, and `restored(saved)` appends the dim separator. `TerminalSession::capture_scrollback()` and `TerminalSession::spawn_showing(.., earlier)` use them. `terminal::grid_size(ui, size)` gives rows and columns for an area.
- OSC 7 tracking would need a `vt100` `Callbacks::unhandled_osc` handler on `TerminalCallbacks` (`terminal.rs:69-82`), which today only captures window titles.
- Focus: the bottom panel keeps a single flag, `terminal_ui.had_focus_last_frame` (`terminal_panel.rs:102`). Terminal tabs track focus per terminal (below).
- **Terminal tabs (ticket 18)** are `src/app/terminal_tabs.rs`: `OxiApp.terminal_tabs: TerminalTabs` maps `(worktree root, TabId)` to a `TabShell` (session, spawn error, `focus_next_frame`, `focused_in` frame). The layout holds the tab and `Tab.cwd`; `Command::OpenTerminal { cwd }` opens one.
  - `open_terminal_tab` (⌘T, "+" › Terminal, File › New Terminal; opens the bottom panel before the worktree's tabs load), `show_terminal_tab`, `terminal_tab_in_front`, `terminal_tab_title`, `start_terminal_tab_shell` (lazy: first draw), `render_terminal_tab_in_front` (in place of the chat column, both `main_area.rs` sites).
  - Closing: `close_tabs(wi, command)` (`chat_tabs.rs`) runs any close command (chats too, ticket 10), raises `ConfirmAction::CloseTabs { wi, confirm }` for `Effect::Confirm` and runs `follow_layout`; OK re-runs `confirm.then`. `AppFacts::terminal_busy` = `TerminalTabs::busy`; `Effect::KillTerminal` = `TerminalTabs::kill`. `forget_removed_layouts` drops removed worktrees' shells.
  - Keys: `tab_command_key` / `KeyFocus` / `TabCommandKey` and `handle_tab_command_keys` (called from `handle_global_shortcuts`; it removes the key event). `key_focus(ctx)` says whether a terminal tab, the panel or the editor has focus.
  - Scrollback (ticket 24): `persist::scrollback_file(data_dir, root, tab)` is `workspace-state/--<root>--/terminals/t<N>.bin`. `on_exit` calls `save_terminal_scrollback()` (`TerminalTabs::save_scrollback`, started shells only) before `flush_layout_json`. `start_terminal_tab_shell(ctx, wi, tab, (rows, cols))` replays the file under a "— restored —" line. `Effect::DeleteScrollback` calls `delete_terminal_scrollback`. The bottom panel saves nothing.
  - Tests: `src/app/terminal_tabs/tests.rs` (app-level, real shells, two kittest smoke tests) and `src/terminal/scrollback/tests.rs`.

## Per-chat transcript (tickets 05–08)

- `conv.transcripts` is `ConversationState.transcripts: ChatTranscripts` (`state.rs`, store in `src/app/transcripts.rs`). It holds one `TranscriptState` (type at `state.rs:958`) per chat, keyed by `ChatId` (`model.rs`, `Session.chat_id`). There is no current chat in it and no global transcript (ticket 08). Per-chat state is view state, not messages: scroll flags and a per-chat scroll id, the unit height cache, the `rendered` set, the find bar, the message menu and held selection, and the turn-changes and evidence card caches. Messages stay in `Session.messages`.
- Reach an entry by row with `OxiApp::transcript(key)` / `transcript_mut(key)`, or by chat with `conv.transcripts.chat_mut(chat_id)`. Code for the focused chat passes `self.active_session_key()`. A chat that was never drawn may have no entry yet (`transcript(key)` is `None`); it opens at its newest message.
- Switches don't reset scrolling (06). A fresh entry has `scroll_to_bottom_once` set, so a chat opens at its newest message the first time and where it was left after that. A transcript is drawn under `transcripts::transcript_ui_id(chat)` (explicit `UiBuilder::id` in `render_chat_column` and the split partner's body), so its egui scroll state is the same in every pane.
- `render_conversation(ui, key, ..)` draws any chat by `SessionKey` from that chat's entry and run state (07, 08): find bar, message menu, approval card and its pill (`respond_to_approval(key, ..)`, `approval_keys_free(ctx, key)`), status banner (`render_status_banner(ui, key)`), empty state (`render_empty_state(ui, key, ..)`, provider from `chat_provider(key)` / `chat_provider_ready(key)` in `mod.rs`), subagent roster and sub-chat (`render_subagent_roster(ui, key)`, `render_subagent_chat(ui, key, ..)`, `selected_subagent(ctx, key)`, `close_subagent(ctx, key)`), stall and background-wait notices, review follow-up and the turn-changes card (`render_chat_changes(ui, key, ..)`). Commands for the focused chat (Cmd+F, Escape, the right-click pre-pass, prompt stepping, `session_rows_can_shift`) name the active key.
- `heights` and `rendered` are still keyed by `(workspace_idx, session_idx, unit)` inside each chat's entry. `shift_session_rows` drops the workspace's heights from every entry and forgets entries of chats no longer listed (`forget_gone_chat_transcripts`).
- `drain_turn_changes` drains every chat's card jobs.
- Agent handlers, compaction and export never touch it. Streaming, the queue, image jobs, import and rewind only set the chat's own `scroll_to_bottom_once`.

## Proposed module layout

```
src/app/layout/
  mod.rs        // exists: LayoutStore, Command, Place, Effect, Confirm, ConfirmItem, Busy, ChatFacts, Facts
  model.rs      // exists: Layout, Group, SplitNode, Tab, TabKey, ChatRef, DocRef, DiffSource, TabId, GroupId
  ops.rs        // exists: Worktree (one layout + reopen stack + recent chats) and every command
  tests.rs      // exists: seam 1 tests, invariant fuzz, purity scan
  status.rs     // exists: Outcome, ChatSignals → ChatStatus, LayoutStore::{record_outcome, watch_chat, set_unseen} (unseen rules, 22), RollUp/roll_up (roll-ups), RollUp::smart_key → SmartKey; tests in status/tests.rs
  reconcile.rs  // exists: SessionInfo, Presence, Probe, paths_to_probe, reconcile (steps 2–10), refresh (live), LayoutStore::{retain_workspaces (step 1), chats_refreshed}; tests in reconcile/tests.rs
  migrate.rs    // exists: ChatList, Migration, ChatsLoaded, migrate, LayoutStore::chats_loaded (reconcile or migrate, Q49); tests in migrate/tests.rs
  persist.rs    // exists: LayoutFile, LayoutJson (load/debounce/write), workspace_state_dir, scrollback_file, draft_file, DiskStamp::new, seam 2 tests
```

`Tab` carries `draft: Option<Draft>` (an unsaved buffer kept in a side file, with its file's `DiskStamp`; `Tab::draft()`, `LayoutStore::set_draft`) and `cwd: Option<PathBuf>` (a terminal's directory, `Tab::cwd()`) for reconcile steps 3 and 4. `persist.rs` saves `cwd` in `KindDto::Terminal` (ticket 18) and `draft` in `KindDto::File` / `Untitled` (ticket 23). `Tab.last_outcome: Option<Outcome>` (21) and `Tab.unseen: bool` (22) are saved as the chat kind's `last_outcome` and `unseen` (`KindDto::Chat`).

`model`, `ops`, `status`, `reconcile` and `migrate` must not depend on egui. The UI side is `main_area.rs`, a new `tab_strip.rs`, the left sidebar and the right sidebar. `mod layout` in `src/app/mod.rs` still allows dead code outside tests: the app uses the chat-tab commands (ticket 09); closing, pinning, splits and the other tab kinds use the rest.

## State being replaced (reference counts at `dfee2f3`)

| State | References |
|---|---|
| `EditorState.documents`, plus `active`, `hidden_active`, `split_with_chat`, `split_ratio`, `split_rendered`, `split_fits`, `navigation_back`/`navigation_forward` | 340 in 33 files (`markdown_preview_active` and `diff_tab_active` removed, ticket 13) |
| `conv.diff_view` | removed (ticket 13): diff and commit tabs |
| `conv.git.diff` | the git worker's patch transport, read only by `diff_tabs.rs` (ticket 13) |
| `pending_split` | 6 in 4 files |
| `SplitView` and `conv.split` | 18 in 4 files |
| `SidebarMode` | removed (ticket 16): Explorer and Search are `RightSidebarState.explorer` |
| `git_ui.open` (including `pull_requests.rs`, `focus_mode.rs`, `commit_gen.rs`, `browser_panel.rs`) | replaced by `conv.right_sidebar.open` and `source_control_shown()` (ticket 15) |
| `completion_unseen` | removed (ticket 22): `Tab.unseen`, read through `chat_unseen(wi, si)` |
| `Workspace.active` (kept as a derived cache) | 45 in 17 files |

## Key handling sites

Update these together:
- `src/app/commands.rs` (definitions and palette; New Terminal is `keys(⌘T)` on Mac, `run(AppAction::NewTerminal)` elsewhere; New File likewise `keys(⌥⌘N)` / `run(AppAction::NewFile)`)
- `terminal_tabs.rs` (`tab_command_key`, `handle_tab_command_keys`: ⌘T, ⌘W, Ctrl+Shift+W by focus, and ⌥⌘N New File on macOS; replaces the old ⌘W `close_tab` flag; ⌘W closes the editor tab, else the terminal tab in front, else the chat in front)
- `eframe_app.rs` `handle_global_shortcuts`: ⌘⇧T `reopen_closed_tab` (ticket 10)
- `eframe_app.rs:381-848` (`handle_app_keys` orders sheet, font, editor-tab and global keys; `handle_global_shortcuts` from 410)
- `editor_tabs.rs` `handle_editor_tab_keys` (ticket 09: no longer takes ⌥⌘← / → or Ctrl+PgDn / PgUp; ticket 12: only Jump Back / Forward where there is a strip)
- `sidebar/stepping.rs:384-446` (ticket 09: ⌥⌘← / → and Ctrl+PgDn / PgUp only; ⇧⌘] / [ moved to the strip)
- `tab_strip.rs` (`take_tab_bracket`, `take_tab_digit`)
- `file_explorer/folding.rs`
- `file_explorer/editor_commands.rs`
- `shortcuts_overlay.rs`

## Existing tests and demos to update

- `sidebar/stepping.rs`: 28 tests
- `file_explorer/tests.rs`: 31 tests (ticket 12 added two that go through file tabs); file-tab tests are in `file_explorer/file_tabs/tests.rs`
- the `split_view.rs` tests (6), and the kittest pane tests in `split_view/pane_tests.rs` (5: each pane draws its own chat, approval and error; Enter answers the other pane's approval; agent and model per pane, also for a chat never opened; fork from the other pane's menu)
- `delegation/tests.rs` (13)
- the demos `demo_recording.rs` and `workflow_review.rs`
- Prior art for UI smoke tests: the `egui_kittest` harness tests in `composer.rs` (also `sidebar/workspace_list.rs`, `turn_changes.rs`)
