# 29: No chat header: the tab strip takes the title bar

**What to build:** remove the chat header over the centre. With tabs, its breadcrumb, title and quick actions only repeated the tab strip. The tab strip moves up into the window's title-bar band. The command palette moves to the status bar, "Find in chat" becomes a floating button over the chat, and "Send to both" moves into the composer beside send.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. User stories 61, 62, 69, 134. Decisions Q17, Q35, Q66.

**Code map:** `../code-map.md`, sections: The tab strip, Two groups, Window chrome.

- [x] No chat header. Removed with it: the project breadcrumb (dot, name, branch tag) and its quick-switcher with "Reveal in Explorer"; the chat or file title and its double-click rename; the "New chat side by side" / "Merge groups" button; the "Return to open editor tabs" fallback. The sidebar lists projects, the status bar shows the branch, and the tab renames the chat.
- [x] The palette's "New Chat Side by Side" and "Merge Groups" stay, and so do the sidebar's "New chat side by side" and every tab's Split Right / Merge Groups.
- [x] Each group's tab strip fills the 38 px title-bar band. It stays clear of the window controls when they sit over it: the traffic lights, sidebar toggle and back / forward while the left sidebar is hidden; the right sidebar's toggle while the right sidebar is closed. In a split, each group gets the room on its own side. Tabs stay 26 px, centred in the band. Empty band space still drags the window on macOS.
- [x] Before a worktree's tabs load, an empty band of the same height stands in for the strip, so the chat or editor never slides under the window controls.
- [x] The browser panel's header stays 38 px, in line with the strip.
- [x] The command palette button sits right after the settings gear in the status bar (⌘ glyph on macOS, a prompt elsewhere; "Command palette (⌘⇧P)"). It shows on Settings too, and a click there leaves Settings (saving like the other status-bar buttons) and opens the palette.
- [x] "Find in chat" is a round floating button in the same style as "Jump to latest" (`floating_round_button`: 32 px, border, opaque backdrop, soft shadow). It sits at the top of the chat's right gutter, in line with "Jump to latest" below it, or in the column's top-right corner when there is no gutter. It shows on the current chat only, which is the focused group's in a split, and only once the chat has messages. The open bar covers it, and Esc brings it back. ⌘F is unchanged.
- [x] "Send to both" sits in the composer's controls row, just left of send / stop, with the header's look ("Send to both", "✓ Send to both" accented while on). It shows only while two chats you can send to sit side by side, and it is the first control to go when the row is too narrow, after mic. The palette's "Send to Both Chats" stays.

## Comments

- The status bar's command palette button was built, then removed at the maintainer's request (Q66 in the spec). The key and the View menu item stay.
- The floating "Find in chat" button was built, then removed at the maintainer's request (Q66 in the spec). ⌘F stays.
- Decided with the user. Drop the breadcrumb, switcher and title rather than move them. Remove the side-by-side control in both of its states. Put "Send to both" beside send rather than in the tab strip or over the chat. Show the find button all the time rather than on hover.
- **What landed.** `render_chat_header`, the switcher (`SwitcherRow`, `show_workspace_switcher`, `switch_from_header`, `workspace_branch_tag`, `branch_tag`) and `header_palette_button` are gone from `main_area.rs`. Also gone: `editor_title` (`file_tabs.rs`), `split_pane_button` (`ui/chrome/buttons.rs`) and `window_chrome::CHAT_HEADER_H`; `TITLEBAR_H` replaces it. `tab_strip::title_band` allocates the band, draws its line and returns the part clear of the controls; `render_tab_strip` always calls it, and `render_main_area` calls it when `render_groups` draws nothing. Palette: `status_bar::palette_button`, `SettingsExitAction::CommandPalette`. Find: `render_chat_find_button` (`conversation/find.rs`), an `egui::Area` in `Order::Middle` placed by `render_conversation`, drawn with `floating_round_button` (`conversation.rs`), which "Jump to latest" now shares. Send to both: `send_to_both_toggle` in `composer.rs`.
- The `OXI_SPLIT_REVIEW` gallery review was already broken before this ticket: `setup` never calls `restore_layouts`, so it never splits. It was patched locally to take the screenshots, then the patch was reverted.
