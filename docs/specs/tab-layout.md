# Spec: Tabbed workspace layout (projects / worktrees / chats)

Status: agreed design, not yet implemented. Scope: the egui desktop app only.

This spec changes how oxi lays out projects, worktrees and chats. The design follows
[Orca](https://github.com/stablyai/orca), adapted to oxi. It is written for whoever implements
it, human or agent. Every decision below was settled with the maintainer. The **Decisions**
section records why each was made, so the implementation must not reopen them silently.

---

## 1. Summary

- The **left sidebar** is a navigator and nothing else: Project → Worktree → Chat.
- The **right sidebar** has three tabs: **Explorer** (Files / Search), **Source Control** and
  **History** (chat history).
- The **centre** is a tab area that mixes **chats, files, diffs, terminals** and the
  scratchpad, with up to **two side-by-side groups**.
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
| **Chat** | A `Session` (`src/model.rs`), saved as JSONL under `sessions/--<root>--/`. A chat belongs to exactly one worktree and never moves. |
| **Active chat** | A chat that is not archived. **Active chat ⇔ the chat has a tab** in its worktree. |
| **Tab** | One item in the centre area: chat, file, diff, terminal or scratchpad. |
| **Group** | A tab strip with an ordered list of tabs and one active tab. A worktree has 1 or 2 groups. |
| **Layout** | One worktree's groups, the split tree that arranges them and the active group. |
| **Preview tab** | A file or diff tab opened with a single click. It is shown in italics and replaced by the next preview open. |
| **Unseen** | A chat finished, failed or started needing you while its tab was not visible in a focused window. |

## 3. Current state (as of v1.57.1)

These facts are what the migration and refactor work against:

- **Framework:** egui/eframe 0.35. Panels are hand-placed rects in `src/app/main_area.rs`:
  - left: a sidebar whose mode is `SidebarMode::{Chats, Explorer, Search}`
  - centre: chat, editor, Chat|Editor split or Chat|Chat split (`src/app/split_view.rs`)
  - right: the git panel (`src/app/git_panel.rs`, `GitTab::{Changes, Branches, History, Compare}`)
  - bottom: the terminal panel (`src/app/terminal_panel.rs`), parked per workspace
  - bottom: the status bar
- **Editor tabs exist only for files** (`EditorState.documents`,
  `src/app/file_explorer/editor_tabs.rs`). The strip starts with a "Chat" pill.
  - A file diff puts the *document itself* into diff mode (`EditorDocument.diff`, `diff_editor.rs`).
  - Commit, deleted and binary diffs share one pseudo-tab (`diff_view.open` + `editor.diff_tab_active`).
- **Editor tabs are thrown away on workspace switch.** The switch is refused while a file has
  unsaved changes (`src/app/mod.rs` `select_workspace`).
- **One current chat per workspace** (`Workspace.active`). Many chats can run at the same time
  (`RunState.sessions`). The attention states (`completion_unseen`, `pending_approval`,
  `stream_error`) are **in memory only**.
- **The left sidebar** shows the Inbox (Needs you / Running), Pinned and Projects sections with
  stepping ("Show N more…"), and a "History" footer listing all saved chats.
- **"History" means two things today:** the git log tab in the git panel, and the sidebar's list
  of saved chats.
- **Persisted UI state** lives in `settings.json`: sidebar width, git panel open state and
  width, terminal height, per-workspace pinned/archived/folded chats, and the last active
  workspace and chat. Composer drafts are in `drafts.json` and `stashed_drafts.json`.
- **The Tauri frontend** (`frontends/tauri`) already has a global `chat | file | diff` tab list in
  localStorage. It is out of scope here (see §15).

## 4. Decisions

Numbers match the design interview (Q1–Q38).

| # | Decision | Rationale |
|---|---|---|
| Q1 | Replace the layout outright. No legacy mode. | Two layouts would double the UI surface and the tests. |
| Q2 | Strict tree Project → Worktree → Chat. The main checkout is always shown as a worktree row. | A uniform tree, stable keyboard stepping; matches Orca. |
| Q3 | **Closing a chat tab stops the chat and archives it.** | The tab set should mean "what I'm working on", with nothing hidden behind it. |
| Q4 | Preview tabs for files and diffs, never for chats. | Browsing the Explorer must not flood the strip. |
| Q5 | At most two groups side by side, modelled as a split tree. | Keeps today's Chat\|Editor and Chat\|Chat splits. The tree leaves room for more groups later without migrating saved state. |
| Q6 | This spec lives at `docs/specs/tab-layout.md`. | — |
| Q7 | Closing a running chat, or one awaiting approval, asks first. ⌘⇧T unarchives and reopens. Pinned tabs have no close button. Tab pinning replaces sidebar chat pinning. | Closing is destructive in a way users can recover from; pinning protects against it. |
| Q8 | Under a worktree, the left sidebar lists exactly the chat tabs of that worktree, in tab order. Archived chats are not in the left sidebar. | One list, two views. |
| Q9 | Right-sidebar **History = chat history**, including archived chats. The git log stays a Source Control sub-tab. | Closing archives, so archived chats need a home. Matches Orca's Agents history panel. |
| Q10 | Right sidebar tabs: Explorer (Files \| Search, which also shows Find References), Source Control (Changes / Branches / Git History / Compare), History. Open state, width and selected tab are **global**. Content follows the active worktree. | Orca has per-worktree right-tab state but barely uses it. |
| Q11 | Terminal **tabs** are added, and the **bottom terminal panel stays as is**. One shell per terminal tab, with no internal pane splits. Closing a terminal tab kills its shell, asking first if a foreground process is running. Background worktrees keep their terminals running. Terminals are not listed in the left sidebar. | — |
| Q12 | "+" menu: **Chat**, **Terminal**, **New File** (untitled buffer). Scratchpad stays as it is today (⌘⇧N). | — |
| Q13 | A diff is its own tab kind, identified by (path, source), where source ∈ working tree / staged / commit / compare. The working-tree side stays editable. Each commit diff gets its own tab. Combined "all changes" diffs are out of scope. Diff tabs are not persisted. | Orca does the same; diffs are cheap to rebuild from git. |
| Q14 | Switching worktree is always allowed. Unsaved buffers stay with their worktree's tabs. `open_buffers` publishes only the agent's own worktree's buffers to that agent. | — |
| Q15 | Left sidebar keeps the Inbox, pinned projects, stepping and sort modes. The History footer moves to the right sidebar. General chat is an ordinary project; Source Control is disabled if it is not a git repo. | — |
| Q16 | Orchestrator worker chats are nested under their lead and never get tabs automatically. Clicking one opens a tab. **Closing a worker tab only closes the view.** This is the only exception to Q3. | The lead owns the worker's lifecycle. |
| Q17 | "Send to both" appears when both groups' active tabs are chats. ⌘\ moves focus between groups. | Keeps an existing feature. |
| Q18 | Not tabs: Settings (still a full-window page), the Activity window (still floating). Markdown preview becomes a toggle inside the file tab. | A global page doesn't belong in per-worktree tabs. |
| Q19 | Egui app only. Tauri gets a follow-up note. Android, Ink and Sublime are affected only in that they see chats archived. | — |
| Q20 | Terminal tabs and the bottom panel are independent shells on the same backend, and remote roots behave the same in both. Moving a terminal between panel and tab is not in v1. | — |
| Q21/Q29/Q30 | One-time migration: see §11. | Avoids opening dozens of old chats as tabs. |
| Q22/Q32 | Persistence copies Orca's model: one versioned `layout.json`, debounced writes, repaired on load. Large data goes in side files. JSON, not SQLite. | Proven model; SQLite would be a new dependency with no benefit at this size. |
| Q23 | Split is side by side only. Created by "Split Right", by dragging a tab to the right edge, or by the chat row's "Open in split view". ⌥-click in Explorer or Source Control opens in the other group. Closing a group's last tab collapses the split. **Each tab exists at most once per worktree.** | — |
| Q24 | When the view is split, links clicked in a chat and agent "open file" requests open in the **other** group. Otherwise they open in the active group. Go-to-definition and references stay in the current group. | Keeps the chat visible next to what it points to. |
| Q25 | Tab strip contents: §6.4. | — |
| Q26 | A worktree with no tabs shows a landing view. Creating a new worktree opens one chat tab. | — |
| Q27/Q28 | Shortcuts: §12. Ctrl+Tab steps through tabs in strip order, not MRU. | Predictable, and matches today's behaviour. |
| Q31a–e | Status model, unseen tracking, roll-ups, visuals and notifications: §9. | Same vocabulary as Orca, without its guesswork, because oxi knows its true agent state. |
| Q33/Q34 | Terminal scrollback and unsaved buffers survive restart. Side files are grouped per worktree under `workspace-state/--<root>--/`. | Follows oxi's existing per-workspace session dirs, and cleanup is a single directory delete. |
| Q35 | The right sidebar opens on Explorer on the first launch after the upgrade, then remembers its state. The top-corner toggles become left and right sidebar toggles. Focus mode hides both. | Explorer and Source Control would otherwise be invisible. |
| Q36 | ⌘⇧E opens History with its search focused (archived chats included). ⌘⇧O searches non-archived chats in all worktrees. | — |
| Q37 | A pure `src/app/layout/` module with no egui dependency, covered by unit tests. | The model has many rules; it must be testable without a UI. |
| Q38 | Five shippable phases: §14. | — |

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
- Width rules: the left and right sidebar widths are kept in settings. The centre gets
  whatever is left over. The split ratio lives in the layout. If the centre is narrower than
  640 px (today's threshold), the second group is hidden without being removed, and ⌘\ toggles
  which group is visible.

## 6. Centre: tabs and groups

### 6.1 Tab kinds and identity

Each tab has a stable `TabId` (a random `u64` or UUID), unique within its worktree. Opening
something that is already open focuses the existing tab (Q23). Identity is checked by
`TabKey`:

| Kind | `TabKey` | Notes |
|---|---|---|
| Chat | `Chat(session_file)` | The tab label is the chat title. Renaming the tab renames the chat. |
| File | `File(abs_path)` | `Untitled(n)` for New File buffers until they are saved. |
| Diff | `Diff(abs_path, DiffSource)` | `DiffSource::{WorkTree, Staged, Commit(oid), Compare{base, head}}`. Staged and unstaged diffs of the same file are separate tabs, and both are separate from the file tab. |
| Terminal | `Terminal(TabId)` | Never deduplicated. |
| Scratchpad | `Scratchpad` | Behaves as today (a single global document). Opening it adds a tab to the current worktree's layout. |

Removed pseudo-tabs:
- the "Chat" pill
- `editor.diff_tab_active` with its single `diff_view`; commit and binary diffs become Diff tabs
- the Markdown preview pseudo-tab, replaced by a toggle in the file tab's header
- `EditorDocument.diff` turning a file tab into a diff; a Diff tab owns its own view state

### 6.2 Groups and splits

- `Layout.root: SplitNode` is either `Leaf(GroupId)` or
  `Split { dir: Horizontal, ratio: f32, a, b }`. In v1 it has at most two leaves and only
  `Horizontal` splits.
- Each `Group` has `{ id, tabs: Vec<TabId>, active: Option<TabId> }`. `Layout.active_group`
  names the focused group.
- **Creating a split:**
  - "Split Right" or "Move to Other Group" in the tab context menu
  - dragging a tab onto the right 25 % of the centre
  - "Open in split view" on a chat row
  - ⌥-click in Explorer or Source Control (opens in the other group, creating it if needed)
  - The "New chat side by side" and "New work tree chat side by side" menu items create the
    chat in the other group.
- **Dragging** a tab within a strip reorders it. Dragging it to the other strip moves it.
- **Closing or moving the last tab of a group** removes the group and collapses the split.
- **Group B can be closed without closing its tabs:** a "Merge groups" action moves its tabs to
  the end of group A.

### 6.3 Opening rules

| Trigger | Target group | Preview? |
|---|---|---|
| Single click: Explorer file, Source Control change | active group | yes; replaces the group's existing preview tab |
| Double click, first edit, pin, or drag of a preview tab | — | becomes permanent |
| ⌥-click: Explorer or Source Control | other group | yes |
| Link in a chat message; agent "open file" | other group if split, else active | no |
| Go to Definition, Find References result, ⌘P | current group | no |
| Commit in Git History | active group | yes (commit diff) |
| Sidebar chat row click | the tab's existing group (switches worktree if needed) | n/a |
| History item click (archived chat) | unarchive → new tab at the end of the active group of **its own** worktree, then switch to it | n/a |
| Fork chat | new chat tab directly after the source tab | n/a |

Each group has at most one preview tab.

### 6.4 Tab strip

- **Left of the strip:** back/forward navigation (the existing editor nav history, extended to
  every tab kind).
- **Tabs, in order:**
  - **Chat tab:** provider icon, status glyph (§9.4) and title. The title is bold when unseen.
  - **File tab:** name and a dirty dot. Italic while in preview. Struck through if the file was
    deleted while open.
  - **Diff tab:** for example `x.rs (Working Tree)`, `x.rs (Staged)`, `x.rs @ a1b2c3d`,
    `x.rs (main…HEAD)`.
  - **Terminal tab:** the shell or process title.
  - **Scratchpad:** as today.
  - **Pinned tabs** sit first, show a pin glyph and have no close button.
- **On overflow:** the strip scrolls sideways, and a "⌄" dropdown at the end lists every tab.
- **"+"** after the last tab opens a menu with Chat, Terminal and New File.
- **Middle-click** closes a tab, as today.
- **Context menu:**
  - Close, Close Others, Close to the Right
  - Pin/Unpin
  - Split Right / Move to Other Group
  - Rename (chat), Copy Path (file/diff), Reveal in Explorer (file)
  - Mark Read/Unread (chat)
- **Closing several tabs at once** ("Close Others" and "Close to the Right") archives every chat
  it covers. It skips pinned tabs, and asks once first if any of the covered chats are running
  or awaiting approval.

### 6.5 Closing

| Kind | Close does |
|---|---|
| Chat | Stop the agent if it is running, then archive the chat (`WorkspaceEntry.archived`). Ask first if it is running or awaiting approval. Pushes onto the reopen stack. |
| Worker chat (Q16) | Close the view only. The chat stays under its lead in the sidebar. |
| File | If it has unsaved changes, ask Save / Don't Save / Cancel. |
| Diff | Close it. If the working-tree side has unsaved edits, treat it like a file. |
| Terminal | Kill the shell. Ask first if a foreground process other than the shell is running. Delete its scrollback file. |
| Scratchpad | Close the tab (its content persists globally, as today). |

- **⌘⇧T reopens closed tabs.** The reopen stack is kept per worktree, in memory, with up to 10
  entries.
  - A chat is unarchived and reopened at its previous index in its previous group.
  - Files and diffs are reopened.
  - Terminals are not reopened.

### 6.6 Empty states

- **A group with no tabs** cannot exist, because the group is removed.
- **A worktree with no tabs** shows a landing view with **New Chat** (⌘N), **New Terminal** (⌘T)
  and **Open File** (⌘P), plus a list of recent archived chats from this worktree (from
  History).
- **Creating a worktree** ("New chat in a work tree", the new-worktree button) creates the
  worktree and opens one chat tab in it.

### 6.7 Split-specific features carried over

- **"Send to both"** (`split_view.rs` mirror): shown in a chat's composer when both groups'
  active tabs are chats.
- **⌘\** moves focus between groups.
- Today's `SplitView` state, and the Chat|Editor split driven by `editor.split_with_chat`,
  are replaced by the group model.

## 7. Left sidebar

**Contents**, from top to bottom:
- the toolbar (New chat, chevron menu, Add project), unchanged except that "Search chats" is
  replaced by ⌘⇧E → History (Q36)
- the Inbox
- Pinned projects
- Projects

There is no footer.

- **Hierarchy:** project row → worktree rows (main checkout first, labelled with its branch and
  a "main" badge) → chat rows.
  - **Chat rows under a worktree are exactly that worktree's chat tabs, in strip order.** In a
    split, group A's tabs come first, then group B's.
  - Archived chats never appear.
  - Worker chats are nested under their lead chat row and do not count as tabs.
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
- **Removed from rows:**
  - the chat-row "Pin/Unpin" item, replaced by tab pinning
  - the Archive item, because Close Tab archives (the row's hover ✕ now means "close tab")
  - the History footer, which moves to the right sidebar
- **"Delete" stays** in the chat-row menu: it is permanent and asks first.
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
  - Clicking a commit opens a Commit diff.
  - Compare rows open Compare diffs.
  - Disabled, with a notice, for non-git roots.
- **History (chats):** today's sidebar History list (`navigation.rs`) with its project and
  period filters and a search field.
  - Shows every chat, including archived ones. Archived chats are marked.
  - Clicking an active chat focuses its tab.
  - Clicking an archived chat unarchives it and opens it as a tab in its own worktree, switching
    to that worktree.
  - Context menu: Open, Delete, Export as Markdown.
- **Window chrome** (`src/ui/window_chrome.rs`): the top-left corner toggles the left sidebar
  and the top-right corner toggles the right sidebar. Focus mode (`focus_mode.rs`) hides both.

## 9. Chat status model

### 9.1 States (per chat)

Exactly one state at a time, taken from oxi's in-process knowledge. There is no guessing from
hooks or terminal titles, so Orca's `unconfirmed`, `unverifiable` and 30-minute decay are not
needed.

| State | Source in oxi | Orca equivalent |
|---|---|---|
| `NeedsYou` | `pending_approval.is_some()`, or the agent asked the user a question (elicitation) | permission (blocked/waiting) |
| `Failed` | `stream_error.is_some()`, or the agent stopped unexpectedly (`agent_handlers.rs` disconnect path) | failed |
| `Working` | `waiting_response` (including `stream_retrying`) | working |
| `Monitoring` | turn finished but ACP background tools still running (`session_has_acp_background_tools`) | working + monitoring |
| `Interrupted` | last turn was cancelled by the user (Stop) | interrupted |
| `Done` | last turn finished normally | done |
| `Idle` | no turn yet in this process. After a restart every chat starts `Idle`, because run state is in memory only; persisted `unseen` still shows | idle |

Derive this in the layout module as `fn chat_status(&RunStateView) -> ChatStatus`, so it is
testable.

### 9.2 Unseen

- **Set** `unseen = true` when a chat moves into `Done`, `Failed` or `NeedsYou` while its tab is
  not visible in a focused oxi window. "Visible" means it is the active tab of a group shown on
  screen, in the active worktree.
- **Never set** for `Interrupted` (you stopped it yourself), or for worker chats whose results go
  to a lead.
- **Cleared** when the tab becomes visible in a focused window. "Mark Read/Unread" in the tab and
  chat-row menus toggles it by hand.
- **Persisted** per chat tab in `layout.json`, so it survives restarts.
- This replaces `RunState.completion_unseen` as the source of truth. Keep that field only as a
  view of the persisted flag, or remove it.

### 9.3 Roll-ups

- **Worktree row:** shows the highest-priority state among its chats:
  `NeedsYou > Failed > Working > Monitoring > Done+unseen > Interrupted > Idle`.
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
| Interrupted | grey dot |
| Done + unseen | emerald dot |
| Done seen / Idle | none |

- Chat tabs always show the provider icon (`src/ui/provider_icon.rs`).
- Use theme tokens. Add `agent_working`, `agent_question`, `agent_failed` and `agent_done` to
  the theme if they are missing.

### 9.5 Notifications (`src/app/notify.rs`)

- **Keep** today's behaviour: Finished, Failed and Approval notifications, sent only when oxi is
  not focused and `notify_in_background` is on.
- **Add:**
  - Wait **1.5 s** before a Finished notification, and drop it if the chat started working
    again in that time.
  - No notification for `Interrupted`.
  - No notification for worker chats that report to a lead.
- A dock or taskbar **unread-count badge** is out of scope.

## 10. Persistence

### 10.1 Files

| Path | Content |
|---|---|
| `<config_dir>/oxi/layout.json` | All layouts, plus global layout metadata. |
| `<data_dir>/oxi/workspace-state/--<sanitized root>--/terminals/<tab-id>.bin` | Terminal tab scrollback (§10.5). |
| `<data_dir>/oxi/workspace-state/--<sanitized root>--/drafts/<tab-id>` | Unsaved buffer content (§10.6). |

- `<sanitized root>` uses the same sanitizer as `session_store/paths.rs`
  (`default_session_dir`). Move it into a shared helper, for example
  `fsutil::workspace_dir_name(root)`, and use it from both places.
- **Removing a worktree or project:**
  1. Warn first if it has unsaved buffers, listing them.
  2. Then delete its `workspace-state/--<root>--/` folder.
  3. Then remove its entry from `layout.json`.
- The Settings **Storage** panel (`settings_ui/storage_panel.rs`) gets a "Workspace state" row
  for `workspace-state/`.
- **Settings:** add `right_sidebar_open`, `right_sidebar_width` and `right_sidebar_tab` to
  settings.json.
  - `git_open` and `git_width` migrate into them.
  - `SidebarMode` goes away.
  - `pinned` on `WorkspaceEntry` becomes unused (it is migrated into layout pins, §11).

### 10.2 Schema (`layout.json`)

```jsonc
{
  "version": 1,
  "migrated_v1": true,                 // one-time migration done (§11)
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
        "t1": { "kind": "chat", "session_file": "/…/session-123.jsonl", "pinned": true, "unseen": false },
        "t2": { "kind": "file", "path": "/Users/x/proj/src/a.rs", "preview": false, "pinned": false,
                "draft": { "disk_mtime": 1765690000, "disk_len": 2048 } },   // present only if there is an unsaved draft
        "t3": { "kind": "terminal", "cwd": "/Users/x/proj", "title": "zsh", "scrollback": true },
        "t4": { "kind": "untitled", "n": 1, "draft": {} },
        "t5": { "kind": "scratchpad" }
      }
    }
  }
}
```

- **Keys** are worktree root paths, exactly as stored in `WorkspaceEntry.root`, so remote
  `ssh://` roots work too.
- **Diff tabs are never written.** When serialising, they are left out of `groups[*].tabs`, and
  the group's active tab falls back to its nearest neighbour.
- **Rust types** live in `src/app/layout/model.rs` and use `serde`. Unknown fields are ignored,
  *Implementation default (not discussed):* if `version` is newer than the app understands,
  copy the file to `layout.json.v<N>.bak` before overwriting it, so going back to an older oxi
  version can't silently wipe newer data.

### 10.3 Writes

- Any layout mutation marks it dirty. Write after a **1 s** debounce with a **5 s** maximum wait,
  using `fsutil::write_atomic`.
- Flush synchronously on quit, after capturing terminal scrollback and drafts.
- Do not write if loading failed: keep the broken file as `layout.json.bad-<ts>`, and start
  from migration rules as if it were the first launch.

### 10.4 Load-time repair (pure function, `layout::reconcile`)

Inputs are the parsed `layout.json`, the list of workspaces and their sessions (archived flags
included) and a filesystem probe. Steps, in order:

1. Drop worktree entries whose root is no longer a known workspace.
2. Drop chat tabs whose session file is missing or archived. Drop worker-chat tabs whose lead
   is gone.
3. Drop file tabs whose file no longer exists, **unless** they have a draft. In that case keep
   them as unsaved buffers whose file is missing.
4. Drop terminal tabs whose `cwd` is gone. Their shell starts in the worktree root instead.
5. Remove duplicate `TabKey`s, keeping the first.
6. Drop tab ids that are not listed in any group, and group entries that point to missing tabs.
7. Remove empty groups. Trim the split tree to the groups that remain. If none remain, create
   one empty group.
8. If a group's `active` is missing, fall back to its last tab. If `active_group` is missing,
   use the first group.
9. **Add any non-archived chat that has no tab** at the end of the first group. This covers chats
   created by headless, Android or Tauri clients while the egui app was closed, and runs live
   whenever the session list refreshes.
10. Clamp the split ratio to [0.2, 0.8].

Live equivalents of steps 2 and 9 run whenever chats are archived or created by another client,
or a file is deleted while open (the tab is kept and its label struck through).

### 10.5 Terminal scrollback (terminal tabs only)

- **On quit**, for each terminal tab, serialise the `vt100` screen and scrollback with
  `Screen::contents_formatted()`, keep the last **512 KB**, and write the result to
  `terminals/<tab-id>.bin`.
- **On restore**, feed the bytes into the new parser, print a dim `— restored —` separator line,
  then start a **fresh shell** in the saved `cwd`. If the shell reports its directory with
  OSC 7, record that as `cwd` while the shell runs.
- **Processes do not survive quitting**, because oxi has no background process to keep them
  alive. A crash loses scrollback written since the last quit.
- **Closing the tab** deletes the file.
- **The bottom terminal panel is unchanged** and gets no scrollback restore.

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
    **Compare** (opens a Diff tab of draft vs disk), **Keep mine**, **Reload from disk**.
- **Quitting never asks** about unsaved files.
- **Worktree switching** never asks either: buffers stay with their worktree (Q14).
- **`open_buffers.rs`** keeps publishing unsaved content, but scoped by worktree: an agent only
  sees the open buffers of its own worktree.

## 11. Migration (first launch of the new layout)

Runs once (`layout.json` missing, or `migrated_v1` false), for each workspace in
`settings.workspaces`.

1. **Choose which chats keep a tab.** A non-archived chat stays open if **any** of these is
   true:
   - it is pinned in `WorkspaceEntry`, and becomes a pinned tab (Q30)
   - its last activity (`Session.modified` or the session file mtime) is within the **last
     24 h**
   - its last turn ended in an error or was interrupted, or its last message is from the user
     with no reply after it (an approximation of "needs a response")
   - it is the workspace's last active chat (`last_active_session_file` / `Workspace.active`)
2. **Archive every other non-archived chat** by adding it to `WorkspaceEntry.archived`.
3. **Build one group** holding the kept chats: pinned first, then by last activity, most
   recent first. Make the last active chat the group's active tab.
4. **Global state:**
   - `active_worktree` comes from `last_active_workspace_root_path`.
   - The right sidebar opens on Explorer.
   - `git_open` and `git_width` map to `right_sidebar_open` and `right_sidebar_width`.
5. **Notify the user once** with a dismissible notice: "N older chats moved to History". Clicking
   it opens History.
6. Set `migrated_v1: true` and write the file.

Orchestrator worker chats are skipped: they are never tabs (Q16). The migration is a pure
function (`layout::migrate`) with unit tests.

## 12. Keyboard shortcuts (`src/app/commands.rs`, `shortcuts_overlay.rs`)

Rows not listed here are unchanged. On macOS ⌘ is Cmd; elsewhere it is Ctrl, following existing
conventions.

| Action | Key | Change from today |
|---|---|---|
| Toggle left sidebar | ⌘B | Was "Chats" mode |
| Toggle right sidebar | ⌥⌘B | New |
| Explorer (Files) | ⌘E | Now focuses the right sidebar's Explorer |
| Find in Files | ⌘⇧F | Now focuses the right sidebar's Explorer › Search |
| Source Control | ⌘⇧B | Now focuses the right sidebar's Source Control |
| History (chats) | ⌘⇧H | New |
| Search chats | ⌘⇧E | Now opens History with search focused |
| Go to chat | ⌘⇧O | Non-archived chats in all worktrees; switches worktree |
| New chat tab | ⌘N | Opens as a tab |
| New terminal tab | ⌘T | New. On Windows and Linux, Transpose (currently Ctrl+T) becomes editor-focus-only |
| New file | ⌥⌘N | New |
| New scratchpad | ⌘⇧N | Unchanged |
| Close tab | ⌘W | Every tab kind; archives chats (with confirmation per §6.5) |
| Reopen closed tab | ⌘⇧T | New |
| Next / previous tab in active group | Ctrl+Tab / Ctrl+⇧Tab, ⌘⇧] / ⌘⇧[ | Was next/previous chat; now strip order (Q28) |
| Select tab 1–9 | ⌘1 … ⌘9 | New |
| Focus other group | ⌘\ | Generalised from the split view |
| Step sidebar rows | ⌥⌘→ / ⌥⌘← | Unchanged; switches worktree when needed |
| Toggle bottom terminal panel | Ctrl+` (mac) / ⌘` | Unchanged |

**Before adopting** ⌥⌘B, ⌘⇧H, ⌘1–9, ⌘⇧T and ⌘⇧[ / ⌘⇧], the implementer checks for conflicts
with editor bindings (`commands.rs` lines 200–600) and with the platform. If any conflicts,
pick the nearest free alternative and note it in this table.

## 13. Module structure

```
src/app/layout/
  mod.rs          // pub API used by the UI: LayoutStore, commands
  model.rs        // Layout, Group, SplitNode, Tab, TabKind, TabKey, DiffSource (serde)
  ops.rs          // open/close/preview/pin/move/split/merge/reorder/reopen; pure functions on Layout
  status.rs       // ChatStatus derivation, unseen rules, roll-ups, Smart sort key
  reconcile.rs    // §10.4
  migrate.rs      // §11
  persist.rs      // load/save layout.json, debounce scheduling, side-file paths
```

- `model`, `ops`, `status`, `reconcile` and `migrate` must not depend on egui. The UI code
  (`main_area.rs`, a new `tab_strip.rs`, the sidebar and right sidebar) reads the layout and
  calls `ops`.
- Per-worktree runtime state that is not serialised sits beside the layout, keyed by
  `(worktree root, TabId)`:
  - editor buffers
  - diff view state
  - terminal handles
  - scroll positions
  - the reopen stack
- This replaces `EditorState.documents`, `active`, `hidden_active`, `split_with_chat` and
  `diff_tab_active`, as well as `SplitView` and the per-workspace "active chat" index used for
  display.
- `Workspace.active` can stay as a cache derived from the active chat tab, for code that needs
  "the current chat" (composer, headless). Prefer `layout.active_chat()`.
- **Tests** follow the style of `sidebar/stepping.rs`: build state and assert on it. Minimum
  coverage:
  - opening the same `TabKey` twice focuses the existing tab
  - preview replacement, and promotion to permanent on edit, double-click and pin
  - closing the last tab of a group collapses the split
  - close-others skips pinned tabs and reports which chats will be archived
  - routing to the other group when split (§6.3)
  - every reconcile step in §10.4
  - every migration rule in §11, including the 24 h boundary and pinned chats
  - the status priority order and unseen set/clear rules (§9)
  - a serde round-trip; diff tabs are left out when writing

## 14. Implementation phases

Each phase ships on its own, leaves the app fully usable and adds its own shortcuts.

1. **Layout core + chat and file tabs.**
   - The `layout` module, `layout.json` persistence, reconcile and migration.
   - A centre tab strip with chat and file tabs, close = archive, ⌘⇧T, pinning and a tab set
     per worktree. Worktree switching keeps buffers in memory.
   - The left sidebar lists chat tabs.
   - The bottom terminal panel and the right git panel stay as they are.
   - The "Chat" pill and editor-only tab logic are removed.
2. **Sidebars.**
   - The right sidebar with Explorer (Files / Search), Source Control and History.
   - The left sidebar loses its modes and its History footer.
   - Window chrome toggles, the new settings keys, the ⌘B / ⌥⌘B / ⌘E / ⌘⇧F / ⌘⇧B / ⌘⇧H / ⌘⇧E
     shortcuts.
3. **More tab kinds and the split.**
   - Diff tabs, which replace document diff mode and the diff pseudo-tab.
   - Terminal tabs, New File / untitled buffers, the "+" menu and preview tabs.
   - The two-group split, which replaces the Chat|Editor and Chat|Chat splits.
   - "Send to both", ⌘\, the routing rules and the empty-state landing view.
4. **Status.**
   - `ChatStatus`, persisted unseen, roll-ups and the Smart sort.
   - Glyphs on tabs and rows, Mark Read/Unread and the notification rules.
5. **Restore across restarts.**
   - Unsaved buffers (hot exit) with the changed-on-disk banner.
   - Terminal scrollback.
   - `workspace-state/` folders, their cleanup on removal and the Storage panel row.

## 15. Out of scope / follow-ups

- **Tauri frontend** (`frontends/tauri`): adopt per-worktree tabs, close = archive, the status
  model and `layout.json` semantics. Its current global `oxi.tabs` list stays as it is for now.
- More than two groups, and vertical splits. The split tree already allows them.
- Combined "all changes" diff tabs, a git graph tab and a PR tab.
- Moving terminals between the bottom panel and tabs, and scrollback restore for the bottom panel.
- Terminal processes that survive quitting (this would need a background process, as Orca has).
- Dock or taskbar unread-count badge.
- Moving a chat to another worktree.
- Per-worktree right-sidebar tab memory.
