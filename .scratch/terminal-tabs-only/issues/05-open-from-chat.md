# 05: Chat commands and agents' terminals open as tabs

**What to build:** "Open in terminal" and the terminals agents start use terminal tabs instead of the panel.

**Blocked by:** 03

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections “"Open in terminal"” and "Agents' terminals". Decisions Q7, Q8, Q13.

## Acceptance

- [ ] "Open in terminal" opens a terminal tab with the command typed and not run: in the other group while split, else in front.
- [ ] A terminal started by an agent opens as a background tab at the end of its chat's group, also in a worktree that is not the active one. Focus and the front tabs do not change.
- [ ] When its command ends, however it ends, the tab closes unless the user has looked at it. A tab the user looked at stays.
- [ ] Closing it by hand while the command runs asks first and then stops the command.
- [ ] The agent can still read the output and exit status after the tab has closed.
- [ ] It is left out of `layout.json`, the saved output and ⌘⇧T, and has no "Restart Shell".
- [ ] Neither route opens the panel any more.

## Notes

- `open_command_in_terminal`, `single_line_command`; `AgentEvent::AcpTerminal` in `src/app/agent_handlers.rs`; `src/agent/acp/terminals.rs`; `Place` and `Reveal` in `src/app/layout/mod.rs`.
- A new shell may not be ready when the command is typed; the panel types it straight after spawning.

## Comments
