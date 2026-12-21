# 24: Terminal scrollback restore

**What to build:** Terminal tabs come back after a restart with the output you were looking at, followed by a dim "— restored —" separator and a fresh shell in the saved directory.

**Blocked by:** 03 (layout.json persistence); 18 (Terminal tabs and the "+" menu)

**Status:** resolved

**Spec:** `../spec.md`. User stories 118. Decisions Q22/Q32, Q33/Q34.

**Code map:** `../code-map.md`, sections: Terminal; Persistence (workspace-state).

- [x] On quit, each terminal tab's scrollback is captured by walking the emulator's scrollback rows plus the visible screen, keeping the newest rows up to 512 KB, cut between whole rows and starting with an attribute reset.
- [x] It is written to `workspace-state/--<root>--/terminals/<tab-id>.bin`; closing a terminal tab deletes its file.
- [x] On restore the bytes are fed to a new parser, a dim separator is printed and a fresh shell starts in the saved cwd (the worktree root if that is missing).
- [x] The bottom terminal panel gets no scrollback restore.
- [x] A test covers the 512 KB cut on a whole-row boundary.

## Comments

**What landed** (branch `impl/24-terminal-scrollback-restore`):
- `src/terminal/scrollback.rs`: `capture(screen, max_bytes)` walks the scrollback one screenful at a time with `set_scrollback` + `rows_formatted`, then the visible screen. Each row starts with an attribute reset; rows are joined by `\r\n`, except a row that continues a wrapped one. It keeps the newest whole rows that fit in `MAX_BYTES` (512 KB), drops blank rows below the last output, and puts the user's scroll position back. `restored(saved)` adds a dim "— restored —" line (nothing when nothing was saved).
- At quit, `on_exit` calls `save_terminal_scrollback()` before `flush_layout_json()`. It writes each started tab shell's capture to `persist::scrollback_file(data_dir, root, tab)` = `workspace-state/--<root>--/terminals/t<N>.bin`, using an atomic, private write. A tab whose shell never started this session keeps the file it has, so a tab that is restored but never shown survives a second restart.
- When a restored tab is first shown, `start_terminal_tab_shell` reads the file and passes `restored(..)` to `TerminalSession::spawn_showing`, which feeds it to the new parser before the reader thread starts. The shell is spawned at the size it will be drawn at (`terminal::grid_size`), so restored rows don't wrap at 80 columns. `terminal_tab_cwd` falls back to the worktree root when the saved directory is gone (remote paths are not checked).
- `Effect::DeleteScrollback` deletes the file (`carry_out_layout_effects`), so closing a tab deletes it, whether or not its shell started.
- The bottom panel's terminals are not in `TerminalTabs`, so they are neither saved nor restored.
- Tests: the 512 KB whole-row cut, round-tripping colours and wrapped rows, the separator, and app-level tests for save, restore, an unshown tab, close, the panel, and a missing cwd.

**Deviations / notes:**
- The spec's `"scrollback": true` field in `layout.json` is not written. Whether the side file exists is the only signal.
- If a full-screen program (vim, less) is on the alternate screen at quit, its screen is what gets saved, because the emulator exposes only the active grid.
- Windows is untested: ConPTY may repaint the visible screen when the new shell starts, which would overwrite the restored rows still on screen. Rows already in the scrollback are not affected.
- When the worktree is removed, its side folder is not cleaned up here. That is ticket 25.

**Merge note:** merged `andreeib/tab-layout` at `15b5762` (tickets 10 and 12) with no conflicts. Every close path, including ticket 10's `request_close_tab` and ⌘W on a chat, still reaches `carry_out_layout_effects`, so `DeleteScrollback` is handled.

- Resolved: merged into `andreeib/tab-layout` in `db3fd5f`; code review fixes in `3487445`.
