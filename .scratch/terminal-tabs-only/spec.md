# Spec: Terminal tabs replace the terminal panel

Status: ready-for-agent

This spec is the single source of truth for the design.
- The **Decision log** records what was agreed with the maintainer on 2026-12-23. An implementation must not reopen those decisions silently.
- Items marked *(default)* were filled in by the spec author. They may change during implementation; record any change here.
- The work is split into tickets under `issues/`, numbered in dependency order.
- It builds on `andreeib/add-to-chat`.

## Problem Statement

oxi has two kinds of terminal: tabs in the centre's tab strip, and a panel at the bottom. They run separate shells and can do different things.

- The panel has find, rename, restart, a dot for a running program and Ctrl+`. Terminal tabs have none of these; ⌘F in a terminal tab does nothing.
- "Open in terminal" on a chat's command, and the terminals agents start, always use the panel.
- Terminal tabs keep their output across restarts, ask before a running program is killed, and can be pinned, dragged and split. The panel's terminals can't.

## Solution

Terminal tabs get what they lack, everything that opens in the panel opens as a tab instead, and then the panel is removed.

## Behaviour

### Find

- ⌘F / Ctrl+F in a focused terminal tab opens the panel's find bar inside the tab, with the same keys (Enter, Shift+Enter, ⌘G / ⌘⇧G or Ctrl+G / Ctrl+Shift+G, Esc), match count and highlights.
- Each terminal tab has its own search.
- The terminal's right-click menu has "Find in Terminal".
- *(default)* As in the panel, a one-line selection becomes the query, and a new search starts at the newest match.
- *(default)* A search isn't saved across restarts.
- *(default)* ⌘F / Ctrl+F works whenever a terminal tab is in front, also when the focus is elsewhere.

### Rename

- The tab's menu in the strip has "Rename…", and a double-click does the same. The name is edited in place, as a chat tab's is.
- An empty name brings back the automatic title.
- The name survives a restart of oxi. It is kept apart from the saved automatic title, so a program can't change it.

### Restart

- The tab's menu has "Restart Shell". It starts a fresh shell in the tab's directory and keeps the tab's place and name.
- It asks first if a program is running, as closing the tab does.
  - Where a program can't be told from an idle shell, both ask for as long as the shell runs. That is on Windows and in an SSH worktree, where only `ssh` runs on this machine.
- Earlier output stays, above a dim "— restarted —" line.
- When its shell has exited, the tab stays open and shows a "Restart" button.
  - *(default)* So does a tab whose shell couldn't start.
  - *(default)* The shell's own exit counts. A program it left in the background may go on printing, and closing the tab doesn't ask about that one.
- On Windows, the shell chosen in Settings applies to new and restarted terminals. Choosing one stops nothing.

### Running dot

- A terminal tab shows a small dot while a program runs in it. It doesn't look like a chat's status glyph.
- On Windows and in an SSH worktree an ordinary terminal shows none, since a program can't be told from an idle shell there. An agent's terminal shows it on every platform.

### "Open in terminal"

- It opens a new terminal tab in the worktree root with the command typed at its prompt, not run. Several lines become one, as today.
- While split, the tab opens in the group the chat isn't in; otherwise in front in the only group. It never creates a split.
- *(default)* The command is typed once the shell has printed something and then been quiet for 150 ms, or after 3 s, since no shell says when it is ready.
  - Known limit: a slow start-up file, or an SSH host that shows a banner before its prompt, can get the text early. It may then show twice or lose its end. It is never run.

### Agents' terminals

- A terminal that an agent starts opens as a background tab at the end of its chat's group, in the chat's worktree. It never takes focus or changes which tab is in front.
  - *(default)* If the chat has no tab, it opens at the end of the focused group.
- When its command ends, for whatever reason, the tab closes by itself unless the user has looked at it, which means it was in front of a shown group. Once looked at, it stays until the user closes it.
  - *(default)* A pinned tab stays. Once unpinned it follows the same rule: if its command has ended and the user hasn't looked at it, it closes then.
  - *(default)* While it has no tab, because no folder is open or the tabs are loading, its command ends with its workspace: when a folder is opened, or the worktree is removed.
- Closing it while the command runs asks first, since that stops the agent's command.
- It is not saved: it doesn't come back after a restart, nor through ⌘⇧T *(default)*.
- It has no "Restart Shell", because the agent owns the command. *(default)* It can be renamed, searched and added to a chat like any other.

### Ctrl+`

- It goes to the worktree's last-used terminal tab, or opens one if there are none.
- In a focused terminal tab, it goes back to the tab the user came from. If that has closed, to the most recent other tab; if there is none, it does nothing.
- While split, if the last-used terminal is already showing in the other group, only the focus moves.
- After a restart of oxi, it goes to the first terminal in the strip.
- *(default)* An agent's terminal counts only once the user has looked at it.
- It never closes or hides a terminal.
- The View menu item and the palette command do the same. They are called "Go to Terminal". The status bar has no button for it (Q18).

### When there are no tabs yet

- With no folder open, ⌘T and Ctrl+` show a notice, "Open a project first", as browser tabs do.
- While a project's tabs are loading, they show "This project's tabs are still loading" and open the terminal once the tabs are there. *(default)* Asking again meanwhile doesn't open a second one, and leaving the worktree gives it up.
- In an SSH worktree whose host never sends its chat list, no terminal opens. This is accepted.

### Removing the panel

- After the update oxi starts without the panel and opens nothing in its place. The saved `terminal_open` and `terminal_height` settings are ignored, and an existing settings file still loads.
- Distraction Free leaves terminal tabs alone.
- The number of terminals isn't limited. The panel's parking of idle terminals goes with it.

## Accepted losses

- A terminal can't stay visible across every tab.
- ~~A terminal can't sit under a chat. A chat and two terminals can't be seen together.~~ Both work since `../flexible-splits/`: a group can be split on any side, as often as there is room.
- There is no terminal with no folder open, nor in an SSH worktree whose tabs never load.

## Implementation notes

- The panel is `src/app/terminal_panel.rs`; the tabs are `src/app/terminal_tabs.rs`. `terminal_content` and `RECENT_OUTPUT_LINES` live in the panel's module but serve the tabs too, so they must move before it is deleted.
- The panel's find logic is tied to `OxiApp::terminals` indices. Make it work on one `TerminalSession` and one `TerminalFindState`, used by both until the panel goes. `TerminalSession::ui_with_find` already draws the highlights.
- Terminal tabs are layout tabs (`TabKey::Terminal`, `Command::OpenTerminal`). Opening beside or in the background can follow `Command::OpenBrowser`, which has `Place` and `Reveal`.
- `AgentEvent::AcpTerminal` hands over the session (`src/app/agent_handlers.rs`). `TerminalSession::process` is set only for an agent's terminal, and dropping such a session kills its command. The agent may still ask for the output after the tab closes; `TerminalProcess` holds that apart from the session, so this must keep working.
- `src/headless/` handles `AcpTerminal` itself and is not touched.
- Never build or start a program, example or probe that runs the oxi app, and don't run `#[ignore]`d tests: oxi relaunches its own executable. Use the `egui_kittest` harness and fakes.

## Testing

- Prefer tests through the app in the harness, as in `src/app/terminal_tabs/tests.rs` and `src/app/add_to_chat/tests.rs`.
- Where recency, placing or closing is pure layout logic, test it in `src/app/layout/tests.rs`.
- Every ticket keeps the existing tests green. Panel tests move to tabs where the behaviour survives, and are deleted only with the panel.

## Out of scope

Top/bottom splits; more than two groups; terminals in the left sidebar; a terminal with no folder open; following the shell's current directory; the headless, Android, Ink and Sublime clients.

## Decision log

| # | Decision | Why |
|---|---|---|
| Q1 | The bottom position goes; top/bottom splits are separate work | They would change the whole tab layout |
| Q2 | Ctrl+` goes to the last-used terminal and back, and never closes one | The key keeps its purpose |
| Q3 | The panel's find bar, inside each tab | — |
| Q4 | Rename from the menu or a double-click; kept across restarts | Same as chat tabs, and as the panel |
| Q5 | Restart asks if a program runs; an exited tab offers it | Closing a tab asks too |
| Q6 | A dot for a running program, unlike the chat glyphs | — |
| Q7 | "Open in terminal" opens beside the chat while split | The chat stays visible |
| Q8 | Agents' terminals are background tabs that aren't saved | A long command can be watched without taking over the view |
| Q9 | Replaced by Q11 | — |
| Q10 | One piece of work, panel removed last | No version is without both |
| Q11 | No folder open: a notice, no terminal | There is no tab strip in that state, and browser tabs do the same |
| Q12 | Tabs that never load: no terminal | It only happens while oxi on the host isn't answering |
| Q13 | An agent's tab closes when its command ends, even if it failed, unless looked at | Agents' commands fail routinely, so the tabs would pile up |
| Q14 | Restart keeps the earlier output | It says what went wrong |
| Q15 | Choosing a Windows shell stops nothing | A setting shouldn't kill programs |
| Q16 | Nothing opens in the panel's place after the update | The panel never kept its output |
| Q17 | "Go to Terminal" | Nothing is shown or hidden any more |
| Q18 | No "Go to Terminal" button in the status bar | The maintainer removed it after the first build |

This replaces Q11 and Q20 and user story 97 of `../tab-layout/spec.md`, which kept the panel. Ticket 07 updates that spec.
