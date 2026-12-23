# 06: Go to Terminal

**What to build:** Ctrl+` goes to the last-used terminal tab and back, and nothing opens the panel any more.

**Blocked by:** 01, 02, 03, 04, 05

**Status:** resolved

**Spec:** `../spec.md`. Sections "Ctrl+`" and "When there are no tabs yet". Decisions Q2, Q11, Q12, Q17.

## Acceptance

- [x] Ctrl+` goes to the last-used terminal tab, opens one if there are none, and goes back when pressed in a terminal tab.
- [x] It goes back to the most recent other tab when the one the user came from has closed, and does nothing when there is none.
- [x] While split, a last-used terminal showing in the other group only takes the focus.
- [x] After a restart it goes to the first terminal in the strip.
- [x] The status bar button, the View menu item and the palette command are "Go to Terminal" and do the same. The button is lit while a terminal tab has focus.
- [x] From Settings it leaves Settings first, asking about unsaved changes as today.
- [x] With no folder open, ⌘T and Ctrl+` show "Open a project first".
- [x] While tabs load, they show the notice and open one terminal once the tabs are there, unless the user has left the worktree.

## Notes

- `toggle_terminal`, `SettingsExitAction::ToggleTerminal`, `Panel::Terminal` in `src/app/commands.rs`, `src/app/status_bar.rs`, `open_terminal_tab`; the browser's notices are in `open_browser_tab` (`src/app/browser_tabs.rs`).
- `recent_chats` in `src/app/layout/ops.rs` tracks recency for chats only.
- Loading ends in `layout_chats_loaded` (`src/app/layouts.rs`).

## Comments

The status bar button was built, then removed at the maintainer's request (Q18 in the spec). The key, the View menu item and the palette command stay.

Both keys are in `src/app/terminal_tabs/go_to.rs`. How recently a tab was in front is in the layout (`LayoutStore::latest_tab`).

### Behaviour the spec doesn't spell out

- **The tab the user came from** can be of any kind, another terminal too. So after a click from one terminal to the next, Ctrl+` goes between those two.
- **It stays in the worktree.** After a switch of worktree, "back" is the last tab used there.
- **Tabs not used since oxi started** come last, in strip order. "Back" goes to the first of them when it has nothing better, and does nothing only when the terminal is the only tab.
- **A terminal tab in front without keyboard focus** (the user was in the sidebar, or in Settings) gets the focus. Only the next press goes back.
- **Ctrl+` while the tabs load** goes to a restored terminal if there is one, instead of opening another. After ⌘T or "Open in terminal" it doesn't change what opens.
- With the palette or another picker open, Ctrl+` does nothing, as ⌘T.
- It also works from a focused web page, which used to get the key. The change for Windows' native WebView (`src/browser/webview_keys.rs`) has never been compiled: there is no Windows target on this machine.
- Unsaved settings go through `request_settings_exit`, as before. There is no test of Ctrl+` with settings that can't be saved.
- The View menu's item has no check mark any more. In the palette it is "View: Go to Terminal".

### Found and fixed

- With a terminal, file or web page in front, closing the current chat's tab brought another chat to the front. Now the tab in front stays.
- A terminal that lost the front while split could take the keyboard focus back in the same frame.

### For ticket 07

- Nothing in the app opens the panel. It starts closed whatever `terminal_open` says, and `toggle_terminal` became `hide_terminal_panel`, which only the panel's own button calls. The two `#[ignore]`d recordings in `src/app/demo_recording.rs` still set `terminal_panel.open`, and so do the panel's tests.
- `.scratch/tab-layout/spec.md` also needs Ctrl+` in its key table and in Q76, the keys oxi keeps from a page. Its code map still says that ⌘T opens the panel before the tabs load.

### A test that fails now and then

`restart_shell_starts_a_fresh_one_in_the_tabs_directory_below_the_earlier_output` waits 10 seconds for the user's login shell. When that runs `pyenv init` and a test stops such a shell while it starts, pyenv's lock (`~/.pyenv/shims/.pyenv-shim`) stays behind. For the next two to three minutes every new login shell waits for it, in the user's own terminals too, and the test fails. It happened before this ticket as well. This ticket's tests use a stand-in program where they can; a few tests here and in earlier tickets still start the login shell. Tests that never start it would end this.
