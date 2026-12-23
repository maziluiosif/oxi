# 05: One shortcut and one palette command

**What to build:** ⌥⌘L / Ctrl+Alt+L and the palette's "Add to Chat" act on the editor or terminal in use. Web pages follow in 08.

**Blocked by:** 03, 04

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Keyboard and palette". Decision Q6.

## Acceptance

- [x] The shortcut works in the editor, a terminal tab and either pane of the terminal panel, with and without a selection.
- [x] The shell never receives the key.
- [x] With no surface focused, it follows the spec's fallback: the focused group's front tab, else the other group's while split, else a notice.
- [x] The palette command acts on the surface that had focus before the palette opened.
- [x] The native menu, the palette and the shortcuts sheet show one "Add to Chat" entry, available whenever a project is open and not only in the editor. "Add Selection to Chat" is gone from them.
- [x] It does nothing on Settings, or while a dialog or a picker is open.
- [x] On macOS, the menu shortcut and the key handler don't both fire.

## Notes

- `src/app/eframe_app.rs` (`selection_to_chat`, now only when `editing`), `src/app/commands.rs` ("Add Selection to Chat"), `key_focus` (`src/app/terminal_tabs.rs`), which tells the tab, the panel and the editor apart.

## Comments

### What landed

- `src/app/selection_to_chat/shortcut.rs` has the shortcut. `handle_add_to_chat_key` runs first in `handle_global_shortcuts`. It takes the key out of the input in every case, then does nothing on Settings, under a dialog or while a picker is open. Holding the key down counts once.
- `surface_in_use` picks the surface: the one with keyboard focus, else the front tab by the spec's fallback. `add_surface_in_use_to_chat` calls that surface's own action, the one its menu or button uses.
- "Add to Chat" is one command in the shared table, so the menu, the palette and the shortcuts sheet all show it. It moved from the Selection menu to the Chat menu, under "Attach Files…". The menu and the palette replay the keys, so everything goes through the one handler.
- The shortcut now also works on an image tab, and says why a commit or staged diff can't be added. It ignored those before.

### For ticket 08

- The browser's place is the `Surface::Page` arm in `add_surface_in_use_to_chat`. Today it shows "Use the page's camera button to add it to a chat." Give the variant the `TabId` that `surface_in_use` has at hand, and call `add_page_screenshot_to_chat(ctx, tab)` or add the selected text there.
- `surface_in_use` needs no case for a focused page. Its tab is the front one, so the fallback finds it, with the address bar focused too.
- A focused Chromium page still gets the key: `send_keys_to_page` runs before the shortcut's handler. That includes the keys the menu and the palette replay, so the palette command does nothing there yet. `oxi_keeps` in `browser_tabs/keys.rs` has to keep ⌥⌘L / Ctrl+Alt+L.
- `whole_window` in `selection_to_chat/tests/shortcut.rs` is a window that also replays menu and palette commands, which the other harnesses don't. `run_from_palette` there runs the command by keys or by mouse.

### Surprises

- Every palette command now waits two frames when focus was given back first. Only editor commands did. A terminal knows that it has the keys, and the editor its selection, only once drawn with focus.
- The palette button in the status bar takes focus with the click, so the palette forgot which view had it. It now notes the focus before that.

### Decided here

- In a window too narrow for both groups, the hidden group is not added. Recorded as a *(default)* in the spec.
- An open terminal panel without keyboard focus is not part of the fallback, as the spec says. With only a chat in front, the notice shows even if the panel is open.

### Not covered

- The real macOS menu was not run. A test sends the menu's action and the key in the same frame, and the content is added once. The item keeps the accelerator "Add Selection to Chat" had.
- The terminal tests run on Unix only.
- The interim notice for web pages was checked once with a throwaway test and has none now.
