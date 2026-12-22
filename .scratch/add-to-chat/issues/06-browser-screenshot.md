# 06: Screenshots

**What to build:** the browser's camera button adds a screenshot of the page to a chat, and still saves it to disk.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "Browser", "Capture", "Limits". Decisions Q7, Q12.

## Acceptance

- [ ] The camera button is labelled "Add Screenshot to Chat". It captures the visible area, saves the PNG as today, then opens the picker.
- [ ] The chosen chat gets the image and a text attachment with the page's title and URL.
- [ ] Right-clicking the button offers "Save Screenshot", which only saves and says so, as today.
- [ ] Esc in the picker adds nothing. The saved file stays.
- [ ] The picker opens after the capture. The title and URL are from the moment of the click.
- [ ] If the user leaves the worktree or closes the tab before the capture is done, no picker opens and nothing is attached.
- [ ] A second click during a capture doesn't open two pickers.
- [ ] A failed capture shows its error on the tab. A full or too large attachment shows a notice in the chosen chat.
- [ ] Works on both engines. The output of the agents' `browser_screenshot` tool is unchanged.

## Notes

- `save_screenshot` and `toolbar` (`src/app/browser_tabs/view.rs`), `PageEvent` (`pages.rs`), `BrowserManager::screenshot` and `save_screenshot_png` (`src/browser/mod.rs`).
- A menu over a native WebView needs the page hidden while it is open; see `native.rs` for how covers are handled.

## Comments
