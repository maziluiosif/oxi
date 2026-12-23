# 04: Terminal tabs

**What to build:** a terminal tab's right-click menu can add its selection or recent output to a chat, as the panel's does.

**Blocked by:** 02

**Status:** resolved

**Spec:** `../spec.md`. Section "What each surface adds". Decision Q11.

## Acceptance

- [x] The menu has "Add Selection to Chat" with a selection and "Add to Chat" without one, beside "Copy".
- [x] Without a selection it adds the last 40 non-empty lines.
- [x] A terminal tab's own menu in the tab strip has "Add to Chat" too *(default)*, as the panel's tabs do. It is disabled while the tab's shell hasn't started.
- [x] The attachment is named after the terminal's title, in the same form as the panel's.
- [x] The panel and the tabs share the code that captures the text.
- [x] While the terminal's program handles the mouse, the right click still goes to the program.
- [x] An empty terminal shows a notice and no picker.

## Notes

- `render_terminal_tab` (`src/app/terminal_tabs.rs`), `tab_menu` (`src/app/tab_strip.rs`), `recent_output_snippet` (`src/terminal.rs`), `RECENT_OUTPUT_LINES` (`src/app/terminal_panel.rs`).

## Comments

### What landed

- Right-clicking a terminal tab offers "Add to Chat", or "Add Selection to Chat" with a selection, under "Copy".
- A terminal tab's menu in the strip ends with the same item. It works for a tab that isn't in front. It is disabled, with a hover text, while the tab has no shell: not started yet, or it couldn't start.
- `terminal_content(term, n)` in `src/app/terminal_panel.rs` and `add_to_chat_label(selected)` in `src/app/add_to_chat.rs` serve the panel and the tabs. `n` is the terminal's place among the others, for "Shell n". The attachment is `terminal: <title>`, without the " (exited)" the strip adds.
- The panel's button has a paperclip, `ICON_ATTACH`: the content is attached to a draft. Tickets 06 and 07's buttons can use the same icon. The one it replaces was the composer's Send arrow, not a paper plane.

### For ticket 05

Both take the selection, else the recent output, and end in `add_to_chat`, so they open the picker, or show the notice when there is nothing to add. Neither needs a menu or a frame of its own.

- `app.add_terminal_tab_to_chat(ctx, tab)` (`src/app/terminal_tabs.rs`), for a tab of the active worktree. `terminal_tab_in_front()` gives the one in front. `key_focus(ctx)` is `KeyFocus::TerminalTab` when it has the keys.
- `app.add_terminal_to_chat(ctx, app.focused_terminal_index())` (`src/app/terminal_panel.rs`), for the panel, when `key_focus(ctx)` is `KeyFocus::TerminalPanel`. It also makes a cancel give focus back to the panel.

They work while the terminal's program handles the mouse. The shortcut has to take the key out of the input before the terminals are drawn, or the shell gets it too.

### Surprises

- A click on a menu lying over a terminal whose program handles the mouse also went to that program. Picking "Add to Chat" in the strip's menu clicked in vim or htop under it. Fixed in `TerminalSession::handle_mouse` (`src/terminal.rs`), for the panel too: a press on something over the terminal stays out of it. Mouse movement over a menu is still reported to programs that ask for all movement.
- "The last 40 non-empty lines" is what the panel did already, and that is not quite it: blank lines at the end are skipped, but blank ones in between count towards the 40. A test of `recent_output_snippet` holds it to that, so it is unchanged.

### Not covered

- The terminal tests run on Unix only. The icon and the hover text have no test; the menus and the icon were checked in a rendered window. That the item is disabled when the shell couldn't start is not tested, only when it hasn't started.
- A terminal whose program handles the mouse has no menu of its own, so there only the strip's menu, and later the shortcut, can add it.
