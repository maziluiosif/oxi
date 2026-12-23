# 05: Chat commands and agents' terminals open as tabs

**What to build:** "Open in terminal" and the terminals agents start use terminal tabs instead of the panel.

**Blocked by:** 03

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections “"Open in terminal"” and "Agents' terminals". Decisions Q7, Q8, Q13.

## Acceptance

- [x] "Open in terminal" opens a terminal tab with the command typed and not run: in the other group while split, else in front.
- [x] A terminal started by an agent opens as a background tab at the end of its chat's group, also in a worktree that is not the active one. Focus and the front tabs do not change.
- [x] When its command ends, however it ends, the tab closes unless the user has looked at it. A tab the user looked at stays.
- [x] Closing it by hand while the command runs asks first and then stops the command.
- [x] The agent can still read the output and exit status after the tab has closed.
- [x] It is left out of `layout.json`, the saved output and ⌘⇧T, and has no "Restart Shell".
- [x] Neither route opens the panel any more.

## Notes

- `open_command_in_terminal`, `single_line_command`; `AgentEvent::AcpTerminal` in `src/app/agent_handlers.rs`; `src/agent/acp/terminals.rs`; `Place` and `Reveal` in `src/app/layout/mod.rs`.
- A new shell may not be ready when the command is typed; the panel types it straight after spawning.

## Comments

Both routes are in `src/app/terminal_tabs/from_chat.rs`.

### Without loaded tabs, or with no folder open

- **An agent's terminal** waits without a tab. Its command keeps running, the agent reads its output and exit status as usual, and nothing opens. It gets its background tab once the worktree's tabs have loaded, unless its command has ended by then. With no folder open it never gets one, so the user can't see that terminal; the agent can still stop it. The panel showed it before. Its command ends when its workspace goes: when a folder is opened, or the worktree is removed.
- **"Open in terminal"** follows "When there are no tabs yet". With no folder open it only shows "Open a project first". While tabs load it shows "This project's tabs are still loading" and opens one terminal later, with the command asked for last. Leaving the worktree gives it up.

### Behaviour the spec doesn't spell out

- A command that has already ended when its terminal arrives opens no tab.
- "Its command ends" means its exit status is there. Its output can stop earlier, or go on when it leaves a program running.
- A pinned tab stays when its command ends, even if nobody looked at it: no automatic close reaches a pinned tab.
- The command of "Open in terminal" is typed once the shell has printed something and then been quiet for 150 ms, or after 3 s at most. Typed straight away, it showed twice, and macOS dropped the end of a long one.
- The terminal goes into the group the chat isn't in, wherever the focus is.

### Found and fixed

- Right-clicking a command in a finished message opened the message's menu ("Fork chat from here") over the command's own, so "Open in terminal" couldn't be clicked. Now only the command's menu opens there.
- Agents' terminals never repainted the window themselves. Now they do, so a tab closes when its command ends, also after the turn.

### For later tickets

- 06: `TabShell::looked_at` says whether the user has looked at a terminal, and `Tab::agents_terminal()` whether an agent started it. `Command::OpenTerminal` takes a `place`. `TerminalTabs::wanted` holds the terminal to open once tabs load. It belongs to a chat and has a command, so ⌘T and Ctrl+` need both to be optional there.
- 06, 07: ⌘T and Ctrl+` still open the panel. Neither route here does, and no agent's terminal gets into `terminals` or `parked_terminals` any more.
- Nothing here ran on Windows, and the tests that start commands are Unix only. The `#[ignore]`d ACP recording in `src/app/demo_recording.rs` was changed to show the tab, and only compiled.
