# Spec: Tabbed workspace layout (projects / worktrees / chats)

Status: agreed design, reviewed, not yet implemented. Scope: the egui desktop app only.

This spec changes how oxi lays out projects, worktrees and chats. The design follows
[Orca](https://github.com/stablyai/orca), adapted to oxi. It is written for whoever implements
it, human or agent.
- Every decision below was settled with the maintainer. The **Decisions** section records why
  each was made, so the implementation must not reopen them silently.
- Lines marked *default* were filled in by the spec author and not discussed. They can change
  if implementation shows a better choice; note the change here when that happens.

---

## 1. Summary

- The **left sidebar** is a navigator and nothing else: Project → Worktree → Chat.
- The **right sidebar** has three tabs: **Explorer** (Files / Search), **Source Control** and
  **History** (chat history).
- The **centre** is a tab area that mixes **chats, files, diffs, commit diffs, terminals** and
  the scratchpad, with up to **two side-by-side groups**.
- **Every worktree has its own tab set.** Switching worktrees restores that worktree's tabs,
  groups and active tab. Tabs survive restarts, including unsaved file content and terminal
  scrollback.
- **A chat tab is an active chat.** Closing it stops the chat and archives it, and History brings
  it back.
- **Chat statuses** (working / needs-you / failed / …) use Orca's vocabulary and visuals. They
  roll up to the worktree and project rows.

## 2. Glossary

| Term | Meaning |
|---|---|
| **Project** | A `Workspace` whose `worktree == None`, i.e. a main checkout root (`src/app/state.rs` `Workspace`). |
| **Worktree** | Either a project's main checkout or a linked git worktree (`Workspace.worktree = Some(WorktreeInfo)`). In the sidebar both appear as **worktree rows** under their project. The *layout scope* is always one worktree root path. |
| **Chat** | A `Session` (`src/model.rs`), saved as JSONL under `home_config_dir()/sessions/--<root>--/`. A chat belongs to exactly one worktree and never moves. |
| **Owned chat** | A chat owned by a lead chat: an orchestrator worker or a delegated task (`Session.delegated`). |
| **Active chat** | A chat that is not archived. **Active chat ⇔ the chat has a tab** in its worktree. Owned chats are the exception: they never count (Q43). |
| **Tab** | One item in the centre area: chat, file, diff, commit diff, terminal or scratchpad. |
| **Group** | A tab strip with an ordered list of tabs and one active tab. A worktree has 1 or 2 groups. |
| **Layout** | One worktree's groups, the split tree that arranges them and the active group. |
| **Preview tab** | A file or diff tab opened with a single click. It is shown in italics and replaced by the next preview open. |
| **Unseen** | A chat finished, failed or started needing you while its tab was not visible in a focused window. |

## 3. Current state (as of v1.57.1)

The migration and refactor work against these facts.

**Framework and layout**
- egui/eframe 0.35. Panels are hand-placed rects in `src/app/main_area.rs`:
  - left: a sidebar whose mode is `SidebarMode::{Chats, Explorer, Search}` (`state.rs:135`)
  - centre: chat, editor, Chat|Editor split or Chat|Chat split (`src/app/split_view.rs`)
  - right: the git panel (`git_panel.rs`, `GitTab::{Changes, Branches, History, Compare}`)
  - bottom: the terminal panel (`terminal_panel.rs`), parked per workspace (at most 6 parked,
    `terminal_panel.rs:34`)
  - bottom: the status bar

**Editor and diffs**
- **Editor tabs exist only for files** (`EditorState.documents`,
  `src/app/file_explorer/editor_tabs.rs`). The strip starts with a "Chat" pill.
  - `EditorDocument` already has `pinned`.
  - On macOS, ⌘1–9, ⌘⇧[/] and ⌥⌘←/→ already step editor tabs (`editor_tabs.rs:1037-1090`).
- **File diffs** put the *document itself* into diff mode (`EditorDocument.diff`). `DiffSource`
  already exists (`file_explorer/diff_editor.rs:45`): `WorkTree`, `Staged`,
  `Compare{base, old_path}` (a merge base or a turn snapshot `turn:<tree>`) and `Unsaved`.
- **One git-diff pseudo-tab** (`diff_view.open` + `editor.diff_tab_active`) shows the single
  slot `conv.git.diff: Option<(title, text)>` (`git.rs:101`). The kind is told apart by
  parsing the title (`navigation_diff.rs:65-73`). It is used for:
  - whole-commit diffs (`GitOp::ShowCommit`, `git_panel/refs.rs:355`)
  - deleted and binary files
  - compare fallbacks (`compare.rs:640`)
  - turn-change diffs opened from chat cards (`turn_changes.rs:526-542`)

**Chats, worktrees and the sidebar**
- **Editor tabs are thrown away on workspace switch.** The switch is refused while a file has
  unsaved changes (`mod.rs:619-638`). Switching also aligns the server and swaps composer input
  (`align_server_to_workspace`, `swap_session_input`).
- **Chat selection:**
  - `Workspace.active` is a `usize` index, read in about 37 places.
  - Per-chat state is keyed by `SessionKey{workspace_idx, session_idx}` and is re-keyed when rows
    shift (`chat_sync.rs:383-410`).
- **A new chat has no session file until its first message** (`split_view.rs:13-21`).
- **Two chats side by side** works by a temporary swap: `with_partner_active`
  (`split_view.rs:234-258`) swaps the active workspace, chat, `conv.transcript` and provider
  settings for one render. The split can span worktrees ("New work tree chat side by side").
- **Run state is in memory only** (`RunState.sessions`):
  - `completion_unseen` and `pending_approval` (an elicitation is `pending_approval` with
    `elicitation: Some(_)`).
  - `stream_error` is set for send, save, rename and title errors as well as stream failures.
  - **The outcome of a turn is not kept.** `AgentOutcome::{Cancelled, Failed}` exist only as
    events, and a local Stop prunes the run entry (`connection.rs:13-51`).
  - `SessionRunState.interrupted` is restored from `.jsonl.run` crash journals
    (`run_journal.rs`, `queue.rs:422`).
- **Sessions load unloaded**: no messages, and `Session.modified` = file mtime
  (`session_store.rs:180-196, 261`).
- **Sending a message to an archived chat unarchives it** (`streaming.rs:326-333`).
- **Orchestrator workers are not in the sidebar.** They are hidden and shown above the lead's
  composer (`inbox.rs:46`, `delegation.rs`).
- **The left sidebar** shows the Inbox (Needs you / Running), Pinned and Projects sections with
  stepping ("Show N more…"). History is a *mode* of the same project tree (filters in
  `navigation.rs:400-470`). The chat-row hover button is a **trash icon (Delete)**.
- **"History" means two things today:** the git log tab in the git panel, and the sidebar's chat
  History mode.

**Persistence and other clients**
- **`settings.json`** lives in `app_dirs::config_dir()`, which already ends in `/oxi`. It holds
  sidebar width, git open state and width, terminal height and `workspaces: Vec<WorkspaceEntry>`
  (`root_path`, pinned chats, archived chats, `folded_groups`, `added_at`). It also holds one
  **global** `last_active_workspace_root_path` and `last_active_session_file`; root paths are
  normalised (trailing slash) in `settings/migration.rs:371-387`.
- **Archive exists only in the egui app's settings.json.** Headless, remote, Android, Ink and
  Sublime have no archive concept.
- **The Tauri frontend** (`frontends/tauri`) already has a global `chat | file | diff` tab list
  in localStorage. It is out of scope here (see §15).

## 4. Decisions

Numbers match the design interview and the review round.

| # | Decision | Rationale |
|---|---|---|
| Q1 | Replace the layout outright. No legacy mode. | Two layouts would double the UI surface and the tests. |
| Q2 | Strict tree Project → Worktree → Chat. The main checkout is always shown as a worktree row. | A uniform tree, stable keyboard stepping; matches Orca. |
| Q3 | **Closing a chat tab stops the chat and archives it.** | The tab set should mean "what I'm working on", with nothing hidden behind it. |
| Q4 | Preview tabs for files and diffs, never for chats. | Browsing the Explorer must not flood the strip. |
| Q5 | At most two groups side by side, modelled as a split tree. | Keeps today's Chat\|Editor and Chat\|Chat splits. The tree leaves room for more groups later. |
| Q7 | Closing a running, monitoring or awaiting-approval chat asks first (Q46). ⌘⇧T unarchives and reopens. Pinned tabs have no close button. Tab pinning replaces sidebar chat pinning. | Closing is destructive in a way users can recover from; pinning protects against it. |
| Q8 | Under a worktree, the left sidebar lists exactly the chat tabs of that worktree, in tab order. | One list, two views. |
| Q9 | Right-sidebar **History = chat history**, including archived chats. The git log stays a Source Control sub-tab. | Closing archives, so archived chats need a home. Matches Orca's Agents history panel. |
| Q10 | Right sidebar tabs: Explorer (Files \| Search, which also shows Find References), Source Control (Changes / Branches / Git History / Compare), History. Open state, width and selected tab are **global**. | Orca has per-worktree right-tab state but barely uses it. |
| Q11 | Terminal **tabs** are added, and the **bottom terminal panel stays as is**. One shell per terminal tab. Closing a terminal tab kills its shell. Background terminal tabs keep running. Terminals are not listed in the left sidebar. | — |
| Q12 | "+" menu: **Chat**, **Terminal**, **New File** (untitled buffer). Scratchpad stays as it is today (⌘⇧N). | — |
| Q13 | Diffs and commit diffs are their own tab kinds (§6.1). The working-tree side stays editable. Combined "all changes" diffs are out of scope. Diff tabs are not persisted. | Orca does the same; diffs are cheap to rebuild from git. |
| Q14 | Switching worktree is always allowed. Unsaved buffers stay with their worktree's tabs. | — |
| Q15 | Left sidebar keeps the Inbox, pinned projects, stepping and sort modes. History moves to the right sidebar. General chat is an ordinary project. | — |
| Q17 | "Send to both" appears when both groups' active tabs are chats. ⌘\ moves focus between groups. | Keeps an existing feature. |
| Q18 | Not tabs: Settings (still a full-window page), the Activity window (still floating). Markdown preview becomes a toggle inside the file tab. | A global page doesn't belong in per-worktree tabs. |
| Q19 | Egui app only. Other clients don't know about archive: they keep listing chats the egui app archived, and chats they create show up here as tabs (§10.4). | — |
| Q20 | Terminal tabs and the bottom panel are independent shells on the same backend. Moving a terminal between them is not in v1. | — |
| Q22/Q32 | Persistence copies Orca's model: one versioned `layout.json`, debounced writes, repaired on load. Large data goes in side files. JSON, not SQLite. | Proven model; SQLite would be a new dependency with no benefit at this size. |
| Q23 | Split is side by side only. Closing a group's last tab collapses the split. **Each tab exists at most once per worktree.** | — |
| Q24/Q45 | When the view is split, links clicked in a chat open in the **other** group. If the target is already open in the chat's own group, the tab is **moved** there. | Keeps the chat visible next to what it points to. |
| Q26 | A worktree with no tabs shows a landing view. Creating a new worktree opens one chat tab. | — |
| Q28 | Ctrl+Tab steps through tabs in strip order, not MRU. | Predictable, and matches today's behaviour. |
| Q31/Q42 | Status model, unseen tracking, roll-ups, visuals and notifications: §9. A new `last_outcome` field is persisted per chat tab. | Same vocabulary as Orca, using oxi's own signals. |
| Q33/Q34 | Terminal scrollback and unsaved buffers survive restart. Side files are grouped per worktree under `workspace-state/--<root>--/`. | Follows oxi's existing per-workspace session dirs, and cleanup is a single directory delete. |
| Q35 | The right sidebar opens on Explorer on the first launch after the upgrade, then remembers its state. The top-corner toggles become left and right sidebar toggles. Focus mode hides both. | Explorer and Source Control would otherwise be invisible. |
| Q36 | ⌘⇧E opens History with its search focused. ⌘⇧O searches non-archived chats in all worktrees. | — |
| Q37 | A pure `src/app/layout/` module with no egui dependency, covered by unit tests. | The model has many rules; it must be testable without a UI. |
| Q39 | **Cross-worktree splits are dropped.** "New work tree chat side by side" becomes "New work tree chat", which creates the worktree and switches to it. "Open in split view" is offered only for chats in the current worktree. | A group showing another worktree's tab would break Q8, Q23 and reconcile. |
| Q40 | Phase 1 must not lose anything today's UI can do (§14). Until hot exit lands, quitting and removing a worktree prompt about unsaved buffers in all worktrees. | Each phase must ship on its own. |
| Q41 | Migration rules: §11 (revised from Q21/Q29/Q30, which could not be computed). | — |
| Q43 | Owned chats (workers, delegated tasks) stay out of the sidebar and are never added as tabs by reconcile. Opening one from the lead opens a view-only tab, not persisted. Imported sessions do become tabs. | Today's presentation; the lead owns their lifecycle. |
| Q44 | The chat-row hover button becomes ✕ (close = archive). Delete moves to the context menu only. | Matches the tab's ✕; archiving can be undone. |
| Q46 | Closing a Monitoring chat asks first and kills its background tools. | — |
| Q47 | Shortcut conflict resolutions: §12. | — |

## 5. Screen layout

```
┌──────────────┬─────────────────────────────────────────────┬────────────────┐
│ LEFT SIDEBAR │ CENTRE                                      │ RIGHT SIDEBAR  │
│              │ ┌ group A ───────────────┐┌ group B ───────┐│ [Explorer]     │
│ Inbox        │ │◀ ▶ chat│x.rs│term│  +  ││ diff│ +       ││ [Src Control]  │
│ Pinned       │ │                        ││                ││ [History]      │
│ Projects     │ │   active tab content   ││  active tab    ││                │
│  ▸ proj      │ │                        ││                ││  panel content │
│   ▸ main     │ └────────────────────────┘└────────────────┘│                │
│     chat ●   │ ┌ bottom terminal panel (unchanged) ───────┐│                │
│   ▸ wt-1     │ └──────────────────────────────────────────┘│                │
├──────────────┴─────────────────────────────────────────────┴────────────────┤
│ status bar (unchanged)                                                      │
└─────────────────────────────────────────────────────────────────────────────┘
```

- `main_area.rs` keeps hand-placing the columns: left sidebar, centre (the groups) and right
  sidebar. The terminal panel and status bar stay as `Panel::bottom`.
- **Widths:**
  - The left and right sidebar widths are kept in settings. The centre gets whatever is left.
  - The split ratio lives in the layout.
  - If the centre is narrower than 640 px (today's threshold), the second group is hidden
    without being removed, and ⌘\ toggles which group is shown.
  - *Default:* routing a tab into the hidden group reveals it, and a hidden group is not
    "visible" for the unseen rule.

## 6. Centre: tabs and groups

### 6.1 Tab kinds and identity

- Each tab has a stable `TabId`, unique within its worktree.
- Opening something that is already open focuses the existing tab (Q23), except for the routing
  rule in §6.3.
- Identity is checked by a tab key. It replaces the existing `TabKey` in `editor_tabs.rs:1027`,
  so reuse or rename that type to avoid two types with the same name.

| Kind | Key | Notes |
|---|---|---|
| Chat | `Chat(ChatRef)` | `ChatRef` is the session file path once it exists, or an in-memory id until the first message (§3). The key is upgraded in place when the file is created. *Default:* a chat tab that never got a message is not persisted. The tab label is the chat title; renaming the tab renames the chat. |
| File | `File(abs_path)` | `Untitled(n)` for New File buffers until saved. *Default:* `n` is per worktree. Saving to a path that is already open merges into the existing tab. |
| Diff | `Diff(abs_path, DiffSource)` | Reuse the existing `DiffSource`: `WorkTree`, `Staged`, `Compare{base, old_path}` (merge base or turn snapshot) and `Unsaved` (a draft compared against disk, used by §10.6). Deleted and binary files render as a text diff inside the same tab kind. |
| Commit diff | `Commit(oid)` | The whole commit (`GitOp::ShowCommit`), one tab per commit. |
| Terminal | `Terminal(TabId)` | Never deduplicated. |
| Scratchpad | `Scratchpad` | One shared document (`scratchpad.rs`), also shared with agent tools. *Default:* it can be a tab in several worktrees at once, with shared undo and cursor. |

**Labels:**
- `x.rs (Working Tree)`, `x.rs (Staged)`
- `x.rs (vs main)` for a merge-base compare, `x.rs (turn)` for a turn snapshot
- `x.rs (unsaved vs disk)`
- `Commit a1b2c3d`

**Removed:**
- the "Chat" pill
- `editor.diff_tab_active`, `diff_view.open` and the single `conv.git.diff` slot, together with
  title parsing (`navigation_diff.rs`)
- the Markdown preview pseudo-tab (`markdown_preview_active`), replaced by a toggle in the file
  tab's header
- `EditorDocument.diff` turning a file tab into a diff

**Shared documents:** a File tab and a WorkTree Diff tab of the same path edit **one shared
document** for that worktree. Edits, dirty state and saving are shared between them.

### 6.2 Groups and splits

- `Layout.root: SplitNode` is either `Leaf(GroupId)` or
  `Split { dir: Horizontal, ratio, a, b }`. In v1 it has at most two leaves and only
  horizontal splits.
- Each `Group` has `{ id, tabs: Vec<TabId>, active: Option<TabId> }`. `Layout.active_group`
  names the focused group.
- **A worktree always has at least one group.** The only group may be empty; that is how the
  landing view (§6.6) appears.
- **All tabs in a layout belong to that worktree.** There are no cross-worktree splits (Q39).
- **Creating a split:**
  - "Split Right" or "Move to Other Group" in the tab context menu
  - dragging a tab onto the right 25 % of the centre
  - "Open in split view" on a chat row of the current worktree
  - ⌥-click in Explorer or Source Control (opens in the other group, creating it if needed)
  - "New chat side by side" creates a chat in the other group
- **Dragging** a tab within a strip reorders it. Dragging it to the other strip moves it.
- **Closing or moving the last tab of a non-only group** removes the group and collapses the
  split.
- **"Merge groups"** moves the second group's tabs to the end of the first.
- **Rendering two chats at once** needs transcript and composer state for each chat, not the
  single `conv.transcript`. The implementer either generalises `with_partner_active` into a
  per-group render context, or moves transcript state into per-chat storage. The second is
  preferred.

### 6.3 Opening rules

| Trigger | Target group | Preview? |
|---|---|---|
| Single click: Explorer file, Source Control change | active group | yes; replaces the group's existing preview tab |
| Double click, first edit, pin, or drag of a preview tab | — | becomes permanent |
| ⌥-click: Explorer or Source Control | other group | yes |
| Link in a chat message, turn-change card, agent "open file" | other group if split, else active. If already open in the chat's group, **move** it (Q45) | no |
| Go to Definition, Find References result, ⌘P | current group | no |
| Commit in Git History | active group | yes |
| Sidebar chat row click | the tab's existing group (switches worktree if needed) | n/a |
| History item click (archived chat) | unarchive → new tab at the end of the active group of **its own** worktree, then switch to it | n/a |
| Sending to an archived chat (any path that unarchives) | open its tab at the end of the active group | n/a |
| Fork chat | new chat tab directly after the source tab | n/a |
| ⌘N, ⌘T, New File, Open owned chat | *default:* end of the active group | n/a |

Each group has at most one preview tab.

### 6.4 Tab strip

- **Left of the strip:** back/forward navigation, extending today's
  `navigation_back`/`navigation_forward` to every tab kind. *Default:* one history per worktree,
  and it can move between groups.
- **Tabs, in order:**
  - **Chat tab:** provider icon, status glyph (§9.4) and title. The title is bold when unseen.
  - **File tab:** name and a dirty dot. Italic while in preview. Struck through if the file was
    deleted while open. *Default:* detected when the tab gets focus or the window regains focus,
    not by watching files.
  - **Diff and commit tabs:** the labels in §6.1.
  - **Terminal tab:** the shell or process title.
  - **Scratchpad:** as today.
  - **Pinned tabs** sit first, show a pin glyph and have no close button.
- **On overflow:** the strip scrolls sideways, and a "⌄" dropdown at the end lists every tab.
- **"+"** after the last tab opens a menu with Chat, Terminal and New File.
- **Middle-click** closes a tab, except a pinned one.
- **Context menu:**
  - Close, Close Others, Close to the Right
  - Pin/Unpin
  - Split Right / Move to Other Group
  - Rename (chat), Copy Path (file/diff), Reveal in Explorer (file)
  - Mark Read/Unread (chat)
- **Closing several tabs at once** ("Close Others" and "Close to the Right"):
  - archives every chat it covers and skips pinned tabs
  - asks **once** first if any of the covered chats are running, monitoring or awaiting approval,
    or if any file is unsaved (*default:* one combined prompt)

### 6.5 Closing

| Kind | Close does |
|---|---|
| Chat | Stop the agent if it is running, then archive the chat (`WorkspaceEntry.archived`). Ask first if it is Working, Monitoring (kills background tools) or NeedsYou. Pushes onto the reopen stack. The archive is saved before the session list next refreshes, so reconcile can't put the tab back. |
| Owned chat (Q43) | Close the view only. |
| File | If it has unsaved changes (shared with a WorkTree diff tab), ask Save / Don't Save / Cancel, unless another tab of the same document is still open. |
| Diff / Commit | Close it. Same unsaved-changes rule as File for WorkTree diffs. |
| Terminal | Kill the shell. Ask first if a foreground process other than the shell is running. Delete its scrollback file. |
| Scratchpad | Close the tab (its content persists globally, as today). |

- **⌘W on a pinned tab does nothing.** Unpin it first. (*default*)
- **⌘⇧T reopens closed tabs.** The reopen stack is kept per worktree, in memory, with up to 10
  entries.
  - A chat is unarchived and reopened at its previous index in its previous group. If that group
    is gone it goes to the active group. Deleted chats are skipped.
  - Files and diffs are reopened.
  - Terminals are not reopened.

### 6.6 Empty states

- **A worktree with no tabs** (its only group is empty) shows a landing view with **New Chat**
  (⌘N), **New Terminal** (⌘T) and **Open File** (⌘P). *Default:* it also lists this worktree's
  recently archived chats.
- **Creating a worktree** ("New chat in a work tree", the new-worktree button, "New work tree
  chat") creates the worktree, switches to it and opens one chat tab in it.

### 6.7 Split-specific features carried over

- **"Send to both"** (`split_view.rs` mirror): shown in a chat's composer when both groups'
  active tabs are chats of the current worktree.
- **⌘\** moves focus between groups.
- Today's `SplitView` and `pending_split`, the Chat|Editor split (`editor.split_with_chat`,
  `split_ratio`, `split_rendered`, `split_fits`) and the worktree-spanning split are all
  replaced by the group model.

## 7. Left sidebar

**Contents**, from top to bottom:
- the toolbar (New chat, chevron menu, Add project), unchanged except for two items:
  - "Search chats" → ⌘⇧E opens History (Q36)
  - "New work tree chat side by side" → "New work tree chat" (Q39)
- the Inbox
- Pinned projects
- Projects

There is no History mode.

- **Hierarchy:** project row → worktree rows → chat rows.
  - The main checkout comes first, labelled with its branch and a "main" badge, or with its
    folder name for a non-git project.
  - **Chat rows under a worktree are exactly that worktree's chat tabs, in strip order.** In a
    split, group A's tabs come first, then group B's.
  - Archived chats never appear. Owned chats never appear; they stay above the lead's composer
    as today (Q43).
  - Hidden worker worktrees stay hidden (`sidebar_hides_worktree`).
- **Sorting:** `SidebarSort` gets a new **Smart** variant, next to Date created and Last
  activity. The default stays Last activity.
  - Smart ordering of projects and worktrees: any chat needs-you, then failed, then working or
    monitoring, then done-unseen, then by last activity.
  - Chat order inside a worktree is always tab order.
- **Stepping:** "Show N more…" (`sidebar/stepping.rs`) and ⌥⌘→/← row stepping are kept.
  Stepping onto a chat row switches worktree if needed and focuses that tab.
- **Clicking:**
  - a **chat row** switches to its worktree and focuses its tab
  - a **worktree row** switches to that worktree and restores its active tab
  - a **project row** folds or unfolds it
- **Chat-row actions:**
  - The **hover button is ✕**: close the tab, which archives (Q44). It replaces the trash icon.
  - The context menu keeps Open in split view, Rename, Export as Markdown and **Delete**
    (permanent, asks first).
  - The menu loses Pin/Unpin (replaced by tab pinning) and Archive (Close does that).
- **Status:** chat rows, worktree rows and collapsed project rows show the §9 glyphs and bold
  unseen titles.
- **The Inbox** lists needs-you and working chats from worktrees other than the current one.
  Clicking one switches to it.
- **General chat** (`~/oxi-general`) is an ordinary project with just its main row. Source
  Control and git badges are disabled when it is not a git repo.
- **Remote roots** (`ssh://…`) appear and behave the same, using the existing remote backends
  for files and terminals.

## 8. Right sidebar

- **Global chrome:** a tab bar at the top with Explorer, Source Control and History.
  - Its open state, width and selected tab are stored in settings (global, Q10).
  - On first launch after the upgrade it is open on Explorer (Q35).
  - Content always follows the active worktree.
- **Explorer:** a Files | Search toggle at the top.
  - **Files** is today's `render_file_explorer`. Single click opens a preview, double click a
    permanent tab, ⌥-click opens in the other group.
  - **Search** is today's `render_project_search`: Find in Files plus Find References results.
- **Source Control:** today's git panel (`git_panel.rs`), with sub-tabs **Changes / Branches /
  Git History / Compare**. The "History" sub-tab is renamed "Git History" to avoid confusion.
  - Clicking a change opens a preview Diff tab with the matching `DiffSource`: staged rows give
    Staged, unstaged and untracked rows give WorkTree.
  - Clicking a commit opens a Commit tab.
  - Compare rows open `Compare` diffs.
  - Disabled, with a notice, for non-git roots.
- **History (chats):** today's chat History mode, extracted from the sidebar's project tree into
  its own panel. It keeps the project and period filters from `navigation.rs` and adds a search
  field.
  - Shows every chat, including archived ones. Archived chats are marked.
  - Clicking an active chat focuses its tab.
  - Clicking an archived chat unarchives it and opens it as a tab in its own worktree, switching
    to that worktree.
  - Context menu: Open, Delete, Export as Markdown.
- **Window chrome** (`src/ui/window_chrome.rs`): the top-left corner toggles the left sidebar
  and the top-right corner toggles the right sidebar. Focus mode (`focus_mode.rs`) hides both.

## 9. Chat status model

### 9.1 States (per chat, first matching row wins)

| State | Source in oxi | Orca equivalent |
|---|---|---|
| `NeedsYou` | `pending_approval.is_some()` (covers elicitations too) | permission (blocked/waiting) |
| `Working` | `waiting_response` or a streaming last message, compaction, or any owned chat still working (the same inputs as today's sidebar, `mod.rs:507-542`) | working |
| `Monitoring` | turn finished but ACP background tools still running (`session_has_acp_background_tools`) | working + monitoring |
| `Failed` | `last_outcome == Failed` | failed |
| `Stopped` | `last_outcome == Stopped` | interrupted |
| `Done` | `last_outcome == Done` | done |
| `Idle` | no outcome recorded | idle |

**New field `last_outcome: Option<Outcome>` (`Done | Failed | Stopped`):**
- **Set from:**
  - `AgentOutcome` on Finished: `Cancelled` → `Stopped`, `Failed` → `Failed`, otherwise `Done`
  - the disconnect path (agent died) → `Failed`
  - a local Stop (`stop_agent_run`) → `Stopped`, which must be written before the run entry is
    pruned
  - a crash journal restored at startup (`SessionRunState.interrupted`) → `Failed`
- **`stream_error` is not a status input**, because it also covers save, rename and title errors.
- **Persisted** per chat tab in `layout.json`, so a status glyph survives a restart.
- The spec's user-stopped state is called **Stopped**, to avoid a clash with oxi's existing
  crash-related `interrupted` field.

Derive the status in the layout module as `fn chat_status(&ChatSignals) -> ChatStatus`, where
`ChatSignals` is a plain struct filled from run state, so it is testable.

### 9.2 Unseen

- **Set** `unseen = true` when a chat moves into `Done`, `Failed` or `NeedsYou` while its tab is
  not visible in a focused oxi window.
  - "Visible" means it is the active tab of a shown group, in the active worktree, and not
    covered by the Settings page.
- **Never set** for `Stopped`, or for owned chats.
- **Cleared** when the tab becomes visible in a focused window. "Mark Read/Unread" in the tab and
  chat-row menus toggles it by hand.
- **Persisted** per chat tab in `layout.json`, so it survives restarts.
- This replaces `RunState.completion_unseen` (33 references in 12 files) as the source of truth.
  Keep that field only as a view of the persisted flag, or remove it.

### 9.3 Roll-ups

- **Worktree row:** shows the highest-priority state among its chats:
  `NeedsYou > Failed > Working > Monitoring > Done+unseen > Stopped > Idle / Done seen`.
  - The row is bold if any of its chats is unseen.
- **Collapsed project row:** the same rule, applied over all of its worktrees.
- **Inbox:** follows §7.

### 9.4 Visuals (identical on the chat tab, chat row and roll-ups)

| State | Glyph |
|---|---|
| Working | amber spinner |
| Monitoring | activity icon |
| NeedsYou | orange "?" |
| Failed | red dot |
| Stopped | grey dot |
| Done + unseen | emerald dot |
| Done seen / Idle | none |

- Chat tabs always show the provider icon (`src/ui/provider_icon.rs`).
- Use theme tokens. Add `agent_working`, `agent_question`, `agent_failed` and `agent_done` to
  the theme if they are missing.

### 9.5 Notifications (`src/app/notify.rs`)

- **Keep** today's behaviour: Finished, Failed and Approval notifications, sent only when oxi is
  not focused and `notify_in_background` is on. Cancelled turns are already not notified
  (`agent_handlers.rs:461-466`).
- **Add:**
  - Wait **1.5 s** before a Finished notification, and drop it if the chat started working
    again in that time.
  - No notification for owned chats.
- A dock or taskbar **unread-count badge** is out of scope.

## 10. Persistence

### 10.1 Files

`app_dirs::config_dir()` and `app_dirs::data_dir()` already end in `/oxi`.

| Path | Content |
|---|---|
| `config_dir()/layout.json` | All layouts, plus global layout metadata. |
| `data_dir()/workspace-state/--<sanitized root>--/terminals/<tab-id>.bin` | Terminal tab scrollback (§10.5). |
| `data_dir()/workspace-state/--<sanitized root>--/drafts/<tab-id>` | Unsaved buffer content (§10.6). |

- **Folder names:**
  - `<sanitized root>` uses the same sanitizer as `session_store/paths.rs`
    (`default_session_dir`). Move it into a shared helper, for example
    `fsutil::workspace_dir_name(root)`, and use it from both places.
  - Normalise roots exactly as `settings/migration.rs:371-387` does, so a trailing slash can't
    produce a second entry.
- **Writes** use `fsutil::write_atomic_private`, as settings does.
- **Removing a worktree or project in oxi:**
  1. Warn if it has unsaved buffers, listing them, and confirm stopping its running chats and
     terminal tabs.
  2. Stop them.
  3. Delete its `workspace-state/--<root>--/` folder and its entry in `layout.json`.
  4. If it was the active worktree, switch to the most recently visited remaining one.
- **A worktree whose folder disappeared outside oxi** keeps its layout entry and side folder
  until it is removed in oxi.
- The Settings **Storage** panel (`settings_ui/storage_panel.rs`) gets a "Workspace state" row.
- **Settings changes:**
  - Add `right_sidebar_open`, `right_sidebar_width` and `right_sidebar_tab` to settings.json.
    `git_open` and `git_width` migrate into them.
  - `SidebarMode` goes away.
  - `pinned` on `WorkspaceEntry` becomes unused (it is migrated into tab pins, §11).

### 10.2 Schema (`layout.json`)

```jsonc
{
  "version": 1,
  "migrated_v1": true,                 // one-time chat migration done (§11)
  "active_worktree": "/Users/x/proj",  // supersedes last_active_workspace_root_path
  "last_visited": { "/Users/x/proj": 1765700000 },
  "worktrees": {
    "/Users/x/proj": {
      "root": { "leaf": "g1" },        // or { "split": { "dir": "h", "ratio": 0.55, "a": {...}, "b": {...} } }
      "active_group": "g1",
      "groups": {
        "g1": { "tabs": ["t1", "t2", "t3"], "active": "t1" }
      },
      "tabs": {
        "t1": { "kind": "chat", "session_file": "/…/session-123.jsonl", "pinned": true,
                "unseen": false, "last_outcome": "done" },
        "t2": { "kind": "file", "path": "/Users/x/proj/src/a.rs", "preview": false, "pinned": false,
                "draft": { "disk_mtime": 1765690000, "disk_len": 2048 } },   // only when a draft exists
        "t3": { "kind": "terminal", "cwd": "/Users/x/proj", "title": "zsh", "scrollback": true },
        "t4": { "kind": "untitled", "n": 1, "draft": {} },
        "t5": { "kind": "scratchpad" }
      }
    }
  }
}
```

- **Keys** are normalised worktree root paths, matching `WorkspaceEntry.root_path`. Remote
  `ssh://` roots work too.
- **Not written:**
  - Diff and commit tabs, owned-chat tabs, and chat tabs without a session file.
  - When those are left out, a group's active tab falls back to its nearest remaining neighbour.
- **Rust types** live in `src/app/layout/model.rs` and use `serde`. Unknown fields are ignored.
- *Default:* if `version` is newer than the app understands, copy the file to
  `layout.json.v<N>.bak` before overwriting it.

### 10.3 Writes

- Any layout mutation marks it dirty. Write after a **1 s** debounce with a **5 s** maximum wait.
- Flush synchronously on quit, after capturing terminal scrollback and drafts.
- **If `layout.json` can't be parsed:**
  - Move it aside as `layout.json.bad-<ts>`.
  - Rebuild by reconcile alone: every non-archived chat gets a tab, as in §10.4 step 9.
  - **Never archive** during a rebuild. The archiving migration (§11) runs only when `migrated_v1`
    is missing from a file that parsed successfully, or when there is no file at all.

### 10.4 Load-time repair (pure function, `layout::reconcile`)

Reconcile runs **per worktree, once that worktree's chat list has loaded**. Remote chat lists
arrive asynchronously after a placeholder (`remote.rs:1152-1186`). Any probe that cannot answer
(unreachable remote, timeout) means **unknown → keep**. Probes run off the UI thread.

Inputs: the worktree's layout entry, its sessions with their archived flags, and a filesystem
probe. Steps, in order:

1. Drop entries for roots that are no longer workspaces in settings. A root whose folder is
   missing is kept (§10.1).
2. Drop chat tabs whose session file is known to be missing, or whose chat is archived.
3. Drop file tabs whose file is known to be missing, **unless** they have a draft. In that case
   keep them as unsaved buffers whose file is missing.
4. Keep terminal tabs. If the saved `cwd` is known to be missing, reset it to the worktree root.
5. Remove duplicate keys, keeping the first.
6. Drop tab ids that are not listed in any group, and group entries that point to missing tabs.
7. Remove empty groups, trim the split tree to the remaining groups, and keep at least one group
   (possibly empty).
8. If a group's `active` is missing, fall back to its last tab. If `active_group` is missing,
   use the first group.
9. **Add any non-archived chat that has no tab** to the end of the first group. Owned chats are
   excluded. This covers chats created by headless, Android, Tauri and remote clients, and
   imported sessions.
10. Clamp the split ratio to [0.2, 0.8].

**Live equivalents run when:**
- the session list refreshes (steps 2 and 9)
- a chat is unarchived by sending to it (it gets a tab, §6.3)
- a file is deleted while open (the tab is kept and its label struck through)

### 10.5 Terminal scrollback (terminal tabs only)

- **Capture on quit**, for each terminal tab:
  - Walk the `vt100` scrollback (oxi keeps 5000 rows, `terminal.rs:144`) by moving
    `set_scrollback` and collecting `rows_formatted`, then add the visible screen.
    `contents_formatted()` alone returns only the visible screen.
  - Keep the newest rows up to **512 KB**, cutting only between whole rows and starting with an
    attribute reset.
  - Write the result to `terminals/<tab-id>.bin`.
- **On restore:**
  - Feed the bytes into the new parser and print a dim `— restored —` separator line.
  - Start a **fresh shell** in the saved `cwd`.
  - The `cwd` is where the shell was started. OSC 7 tracking of the current directory would need
    a new `vt100` `Callbacks::unhandled_osc` handler and is optional.
- **Processes do not survive quitting**, because oxi has no background process to keep them
  alive. A crash loses scrollback written since the last quit.
- **Closing the tab** deletes the file.
- **The bottom terminal panel is unchanged** and gets no scrollback restore. Its 6-workspace
  parking limit does not apply to terminal tabs.
- **Terminal focus** is tracked today by a single `terminal_ui.had_focus_last_frame`. Terminal
  tabs need focus tracking per terminal.

### 10.6 Unsaved buffers (hot exit)

- **Saving drafts:**
  - Whenever a file or untitled buffer is dirty, its content is written to `drafts/<tab-id>`,
    using the same debounce as §10.3.
  - The tab entry records `draft.disk_mtime` and `draft.disk_len`, the on-disk state when the
    draft was taken.
  - Saving the file, or discarding its changes, deletes the draft.
- **On restore:**
  - The buffer comes back marked unsaved.
  - If the on-disk mtime or length differs from what was recorded, show a banner in the tab:
    **Compare** (opens an `Unsaved` Diff tab of draft vs disk), **Keep mine**, **Reload from
    disk**.
- **Quitting never asks** about unsaved files once this phase ships. Until then, see Q40.
- **Agent buffers:**
  - Agent writes to open files go through the global path map in `open_buffers.rs`. They must
    reach buffers in background worktrees too, not just the active one.
  - Publishing to agents is scoped by worktree: an agent only sees its own worktree's open
    buffers.

## 11. Migration (first launch of the new layout)

Runs once, when there is no `layout.json`, or when a successfully parsed file lacks
`migrated_v1`. It runs per workspace in `settings.workspaces`, after that workspace's chat list
has loaded (remote ones included).

1. **Choose which chats keep a tab.** A non-archived, non-owned chat keeps one if **any** of
   these is true:
   - it is pinned in `WorkspaceEntry`, and becomes a pinned tab
   - its session file's mtime is within the **last 24 h** (mtime also moves on rename and title
     changes, which is acceptable)
   - it has a crash journal (`.jsonl.run`), meaning a turn was left unfinished
   - it is the global `last_active_session_file`
   - the worktree would otherwise have no tabs, and this is its most recently changed chat
2. **Archive every other non-archived, non-owned chat** by adding it to `WorkspaceEntry.archived`.
3. **Build one group** holding the kept chats: pinned first, then by mtime, newest first. Make
   the global last active chat the active tab, or else the newest chat.
4. **Global state** (*default:* guarded by its own flag, `migrated_settings_v1` in settings.json,
   because it belongs to phase 2):
   - `active_worktree` comes from `last_active_workspace_root_path`.
   - The right sidebar opens on Explorer.
   - `git_open` and `git_width` map to `right_sidebar_open` and `right_sidebar_width`.
5. **Notify the user once** with a dismissible notice: "N older chats moved to History". Clicking
   it opens History: the sidebar History mode in phase 1, the right sidebar from phase 2.
6. Set `migrated_v1: true` and write the file.

Migration only reads session headers and file metadata. It never reads full transcripts. It is a
pure function (`layout::migrate`) with unit tests.

## 12. Keyboard shortcuts

Key handling is spread across several files: `src/app/commands.rs` (definitions and palette),
`eframe_app.rs:341-781` (global handling), `editor_tabs.rs:1037-1090`, `sidebar/stepping.rs:420-450`,
`folding.rs`, `editor_commands.rs` and `shortcuts_overlay.rs`. All of them must be updated
together. Rows not listed here are unchanged. "Off Mac" means Windows and Linux.

| Action | macOS | Off Mac | Change |
|---|---|---|---|
| Toggle left sidebar | ⌘B | Ctrl+B | Was "Chats" mode |
| Toggle right sidebar | ⌥⌘B | Ctrl+Alt+B | New (Ctrl+Alt+L sets the AltGr precedent) |
| Explorer (Files) | ⌘E | Ctrl+E | Now focuses the right sidebar's Explorer |
| Find in Files | ⌘⇧F | Ctrl+Shift+F | Now focuses the right sidebar's Explorer › Search |
| Source Control | ⌘⇧B | Ctrl+Shift+B | Now focuses the right sidebar's Source Control |
| History (chats) | ⌘⇧H | Ctrl+Shift+H | New |
| Search chats | ⌘⇧E | Ctrl+Shift+E | Now opens History with search focused |
| Go to chat | ⌘⇧O | Ctrl+Shift+O | Non-archived chats in all worktrees; switches worktree |
| New chat tab | ⌘N | Ctrl+N | Opens as a tab |
| New terminal tab | ⌘T | Ctrl+T | New. Off Mac, Transpose stays Ctrl+T while the editor has focus |
| New file | ⌥⌘N | *(none; palette and "+" menu)* | New. Ctrl+Alt+N is AltGr+N on some layouts |
| New scratchpad | ⌘⇧N | Ctrl+Shift+N | Unchanged |
| Close tab | ⌘W | Ctrl+W | Every tab kind; archives chats (§6.5); does nothing on pinned tabs |
| Reopen closed tab | ⌘⇧T | Ctrl+Shift+T | New |
| Next / previous tab in active group | Ctrl+Tab / Ctrl+⇧Tab, ⌘⇧] / ⌘⇧[ | Ctrl+Tab / Ctrl+Shift+Tab only | Was next/previous chat (and, on Mac, editor tabs); now strip order. Off Mac there is no second binding: Ctrl+Shift+[ / ] stay Fold/Unfold, and Ctrl+PageDown/PageUp stay sidebar stepping |
| Select tab 1–9 in active group | ⌘1 … ⌘9 | Alt+1 … Alt+9 | Mac: extended from editor tabs to every tab. Off Mac, Ctrl+1–9 (nth project) and Ctrl+Shift+1–9 (server) are unchanged |
| Focus other group | ⌘\ | Ctrl+\ | Generalised from the split view |
| Step sidebar rows | ⌥⌘→ / ⌥⌘← | Ctrl+PageDown / Ctrl+PageUp | Unchanged keys. On Mac they no longer step editor tabs |
| Toggle bottom terminal panel | Ctrl+` | Ctrl+` | Unchanged |

**While a terminal (tab or panel) has focus**, Ctrl+T and Ctrl+W off Mac go to the shell, not to
oxi.

## 13. Module structure

```
src/app/layout/
  mod.rs          // pub API used by the UI: LayoutStore, commands
  model.rs        // Layout, Group, SplitNode, Tab, TabKind, tab key, ChatRef (serde)
  ops.rs          // open/close/preview/pin/move/split/merge/reorder/reopen/route; pure functions on Layout
  status.rs       // ChatSignals → ChatStatus, unseen rules, roll-ups, Smart sort key
  reconcile.rs    // §10.4
  migrate.rs      // §11
  persist.rs      // load/save layout.json, debounce scheduling, side-file paths
```

- `model`, `ops`, `status`, `reconcile` and `migrate` must not depend on egui. The UI code
  (`main_area.rs`, a new `tab_strip.rs`, the sidebar and right sidebar) reads the layout and
  calls `ops`.
- **Runtime state that is not serialised** sits beside the layout:
  - Keyed by `(worktree root, TabId)`: diff view state, terminal handles, scroll positions and
    the reopen stack.
  - Keyed by `(worktree root, path)`: editor documents, shared by File and WorkTree Diff tabs.
  - Scratchpad: one global document.
  - Per-chat transcript and composer state (§6.2).
- **State this replaces:**
  - `EditorState.documents` (162 references in 21 files), along with `active`, `hidden_active`,
    `split_with_chat`, `split_ratio`, `split_rendered`, `split_fits`, `markdown_preview_active`,
    `diff_tab_active` and `navigation_back`/`navigation_forward`
  - `conv.diff_view`, `conv.git.diff`, `pending_split` and `SplitView`
  - `SidebarMode` (15 files)
  - `git_ui.open` (14 files, including `pull_requests.rs`, `focus_mode.rs`, `commit_gen.rs`)
  - `completion_unseen` (12 files)
- **`Workspace.active`** (about 37 reads in 13 files) and `SessionKey` stay for now as a cache
  derived from the active chat tab, for code that needs "the current chat": composer, drafts,
  remote, headless, find. Prefer `layout.active_chat()` in new code. Workspace switching must
  keep calling `align_server_to_workspace` and `swap_session_input`.
- **Tests:**
  - New tests follow the style of `sidebar/stepping.rs`: build state and assert on it. Minimum
    coverage:
    - opening the same key twice focuses the existing tab
    - preview replacement, and promotion to permanent on edit, double-click and pin
    - closing the last tab of a group collapses the split; the only group may be empty
    - close-others skips pinned tabs and reports which chats will be archived
    - routing to the other group, including moving a tab that is already open (§6.3)
    - the chat key upgrades in place when the session file appears
    - every reconcile step in §10.4, including "unknown → keep" and owned-chat exclusion
    - every migration rule in §11, including the 24 h boundary, pinned chats, crash journals and
      the never-empty rule; rebuilding a corrupt file never archives
    - status priority, `last_outcome` mapping and the unseen set/clear rules (§9)
    - a serde round-trip; diff, commit, owned and file-less chat tabs are left out when writing
  - **Existing tests and demos to update:**
    - `sidebar/stepping.rs` (24 tests), `file_explorer/tests.rs` (29), `split_view.rs` tests and
      `delegation/tests.rs`
    - `demo_recording.rs` and `workflow_review.rs`

## 14. Implementation phases

Each phase ships on its own, leaves the app fully usable without losing anything today's UI can
do, and adds its own shortcuts.

1. **Layout core and the existing tab kinds.**
   - The `layout` module, `layout.json` persistence, reconcile and the chat migration (§11
     steps 1–3, 5–6).
   - The centre tab strip with chat, file, diff and commit tabs, replacing the Chat pill, the
     diff pseudo-tab and document diff mode. The Markdown preview becomes a toggle.
   - The two-group split, replacing the Chat|Editor and same-worktree Chat|Chat splits, with
     "Send to both" and ⌘\. Cross-worktree splits are removed (Q39).
   - Close = archive, ⌘⇧T, pinning, a tab set per worktree, and switching worktree with buffers
     kept in memory.
   - Quitting and removing a worktree prompt about unsaved buffers in all worktrees (Q40).
   - The left sidebar lists chat tabs, and the chat-row hover button becomes ✕.
   - The bottom terminal panel and the right git panel stay as they are.
2. **Sidebars.**
   - The right sidebar with Explorer (Files / Search), Source Control and History.
   - The left sidebar loses its modes and History.
   - Window chrome toggles, the new settings keys and their migration (§11 step 4).
   - The shortcuts ⌘B, ⌥⌘B, ⌘E, ⌘⇧F, ⌘⇧B, ⌘⇧H and ⌘⇧E.
3. **New tab kinds.**
   - Terminal tabs, New File / untitled buffers, the "+" menu and preview tabs.
   - The empty-state landing view.
   - Routing rules for ⌥-click and chat links (§6.3).
4. **Status.**
   - `last_outcome`, `ChatStatus`, persisted unseen, roll-ups and the Smart sort.
   - Glyphs on tabs and rows, Mark Read/Unread and the notification rules.
5. **Restore across restarts.**
   - Unsaved buffers (hot exit) with the changed-on-disk banner. The Q40 quit prompt is removed.
   - Terminal scrollback.
   - `workspace-state/` folders, their cleanup on removal and the Storage panel row.

## 15. Out of scope / follow-ups

- **Tauri frontend** (`frontends/tauri`): adopt per-worktree tabs, close = archive, the status
  model and `layout.json` semantics. Its current global `oxi.tabs` list stays as it is for now.
- **Archive for other clients:** headless, remote, Android, Ink and Sublime have no archive
  concept. Sharing archive state through the headless protocol is a follow-up.
- More than two groups, vertical splits, and cross-worktree splits.
- Combined "all changes" diff tabs, a git graph tab and a PR tab.
- Moving terminals between the bottom panel and tabs, and scrollback restore for the bottom panel.
- Terminal processes that survive quitting (this would need a background process, as Orca has).
- Dock or taskbar unread-count badge.
- Moving a chat to another worktree.
- Per-worktree right-sidebar tab memory.
