# 16: Explorer in the right sidebar

**What to build:** The file explorer and search move from left-sidebar modes into the right sidebar's Explorer tab, with a Files | Search toggle. Find References results show under Search. The left sidebar loses its modes and is only the navigator.

**Blocked by:** 15 (Right sidebar with Source Control)

**Status:** resolved

**Spec:** `../spec.md`. User stories 1, 27, 130 (⌘E, ⌘⇧F). Decisions Q10, Q15.

**Code map:** `../code-map.md`, sections: Chats, worktrees and the sidebar (Explorer and Search); State being replaced (SidebarMode).

- [x] The Explorer tab shows Files and Search behind a toggle; Find in Files and Find References results appear under Search.
- [x] The sidebar mode is gone; the left sidebar shows only the navigator.
- [x] ⌘E (Ctrl+E) focuses Explorer Files; ⌘⇧F (Ctrl+Shift+F) focuses Search.
- [x] File-explorer tests are updated for the new location.

## Comments

**Landed (ticket 16):**
- `RightSidebarTab::Explorer` is the first tab and the default, and `FIRST_LAUNCH` is now `Explorer` (Q35). Explorer's Files | Search toggle is `ExplorerView` in `right_sidebar.rs`, held in `RightSidebarState.explorer`. It isn't saved: every launch starts on Files.
- The toggle starts each view's toolbar row, in place of the old "Explorer" / "Search" titles. The explorer's filter field now opens under that row, so the toggle stays visible while filtering.
- `SidebarMode` and `SidebarState.mode` are gone. The left sidebar always draws `render_sidebar`. ⌘B, the top-left corner and the status bar's Chats button all use one plain `SettingsExitAction::ToggleSidebar`, so `ToggleSidebarVisibility` is gone too.
- ⌘E shows Explorer › Files and ⌘⇧F shows Search with the query focused. Pressing either again keeps the view shown, like ⌘⇧B. Find References and "Find in Folder…" show Search too. The status bar's Files and Search buttons still toggle (`toggle_explorer`). In the View menu, "Chats" is now "Left Sidebar" and "View: Toggle Explorer" is now "View: Show Explorer".
- Tests: a kittest smoke test for the toggle, a test that opening a file leaves the right sidebar as it is, and a Find References test (`right_sidebar.rs`, `project_search.rs`). There are also key tests for ⌘E, ⌘⇧F and ⌘B (`eframe_app.rs`). The explorer's inline create/rename kittest now renders through `render_right_sidebar`, and the migration test expects Explorer.

**Deviations:**
- *Opening a file no longer opens the Explorer.* Go to Definition, back/forward, a drop and the Explorer's own click used to flip the left sidebar into Explorer mode. They now only reveal the file in the tree: the folders expand, and the tree scrolls to the file the next time Files shows. This way opening a file never switches the right sidebar away from Source Control or History, and never opens it. Explicit reveals still show Files: "Reveal in Explorer", the header switcher's reveal, and new file / new folder / rename.
- *⌘E no longer brings back a hidden editor tab.* The Explorer used to replace the chat list, so showing it also restored the editor. It now sits beside the work and leaves the centre alone.
- *Closing the last editor tab no longer switches the sidebar.* That switch to Chats existed only because of the modes.

- Resolved: merged into `andreeib/tab-layout` in `4039d4d`; code review fixes in `3487445`.
