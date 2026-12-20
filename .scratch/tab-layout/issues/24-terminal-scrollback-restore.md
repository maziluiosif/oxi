# 24: Terminal scrollback restore

**What to build:** Terminal tabs come back after a restart with the output you were looking at, followed by a dim "— restored —" separator and a fresh shell in the saved directory.

**Blocked by:** 03 (layout.json persistence); 18 (Terminal tabs and the "+" menu)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 118. Decisions Q22/Q32, Q33/Q34.

**Code map:** `../code-map.md`, sections: Terminal; Persistence (workspace-state).

- [ ] On quit, each terminal tab's scrollback is captured by walking the emulator's scrollback rows plus the visible screen, keeping the newest rows up to 512 KB, cut between whole rows and starting with an attribute reset.
- [ ] It is written to `workspace-state/--<root>--/terminals/<tab-id>.bin`; closing a terminal tab deletes its file.
- [ ] On restore the bytes are fed to a new parser, a dim separator is printed and a fresh shell starts in the saved cwd (the worktree root if that is missing).
- [ ] The bottom terminal panel gets no scrollback restore.
- [ ] A test covers the 512 KB cut on a whole-row boundary.
