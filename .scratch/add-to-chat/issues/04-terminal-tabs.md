# 04: Terminal tabs

**What to build:** a terminal tab's right-click menu can add its selection or recent output to a chat, as the panel's does.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "What each surface adds". Decision Q11.

## Acceptance

- [ ] The menu has "Add Selection to Chat" with a selection and "Add to Chat" without one, beside "Copy".
- [ ] Without a selection it adds the last 40 non-empty lines.
- [ ] A terminal tab's own menu in the tab strip has "Add to Chat" too *(default)*, as the panel's tabs do. It is disabled while the tab's shell hasn't started.
- [ ] The attachment is named after the terminal's title, in the same form as the panel's.
- [ ] The panel and the tabs share the code that captures the text.
- [ ] While the terminal's program handles the mouse, the right click still goes to the program.
- [ ] An empty terminal shows a notice and no picker.

## Notes

- `render_terminal_tab` (`src/app/terminal_tabs.rs`), `tab_menu` (`src/app/tab_strip.rs`), `recent_output_snippet` (`src/terminal.rs`), `RECENT_OUTPUT_LINES` (`src/app/terminal_panel.rs`).

## Comments
