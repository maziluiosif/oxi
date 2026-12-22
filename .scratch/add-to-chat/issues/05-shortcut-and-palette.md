# 05: One shortcut and one palette command

**What to build:** ⌥⌘L / Ctrl+Alt+L and the palette's "Add to Chat" act on the editor or terminal in use. Web pages follow in 08.

**Blocked by:** 03, 04

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Keyboard and palette". Decision Q6.

## Acceptance

- [ ] The shortcut works in the editor, a terminal tab and either pane of the terminal panel, with and without a selection.
- [ ] The shell never receives the key.
- [ ] With no surface focused, it follows the spec's fallback: the focused group's front tab, else the other group's while split, else a notice.
- [ ] The palette command acts on the surface that had focus before the palette opened.
- [ ] The native menu, the palette and the shortcuts sheet show one "Add to Chat" entry, available whenever a project is open and not only in the editor. "Add Selection to Chat" is gone from them.
- [ ] It does nothing on Settings, or while a dialog or a picker is open.
- [ ] On macOS, the menu shortcut and the key handler don't both fire.

## Notes

- `src/app/eframe_app.rs` (`selection_to_chat`, now only when `editing`), `src/app/commands.rs` ("Add Selection to Chat"), `key_focus` (`src/app/terminal_tabs.rs`), which tells the tab, the panel and the editor apart.

## Comments
