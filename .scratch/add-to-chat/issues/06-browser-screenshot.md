# 06: Screenshots

**What to build:** the browser's camera button adds a screenshot of the page to a chat, and still saves it to disk.

**Blocked by:** 02

**Status:** resolved

**Spec:** `../spec.md`. Sections "Browser", "Capture", "Limits". Decisions Q7, Q12.

## Acceptance

- [x] The camera button is labelled "Add Screenshot to Chat". It captures the visible area, saves the PNG as today, then opens the picker.
- [x] The chosen chat gets the image and a text attachment with the page's title and URL.
- [x] Right-clicking the button offers "Save Screenshot", which only saves and says so, as today.
- [x] Esc in the picker adds nothing. The saved file stays.
- [x] The picker opens after the capture. The title and URL are from the moment of the click.
- [x] If the user leaves the worktree or closes the tab before the capture is done, no picker opens and nothing is attached.
- [x] A second click during a capture doesn't open two pickers.
- [x] A failed capture shows its error on the tab. A full or too large attachment shows a notice in the chosen chat.
- [x] Works on both engines (not run on Windows, see Comments). The output of the agents' `browser_screenshot` tool is unchanged.

## Notes

- `save_screenshot` and `toolbar` (`src/app/browser_tabs/view.rs`), `PageEvent` (`pages.rs`), `BrowserManager::screenshot` and `save_screenshot_png` (`src/browser/mod.rs`).
- A menu over a native WebView needs the page hidden while it is open; see `native.rs` for how covers are handled.

## Comments

### What landed

- The camera is "Add Screenshot to Chat", and a right-click on it offers "Save Screenshot". It keeps the camera icon.
- `src/app/browser_tabs/screenshot.rs` takes the picture for a chat. The title and address are noted at the click; the picker opens once the picture is there.
- The attachment is named after the page's host like the console's, `screenshot: localhost:3000`. Its text is `Title: …` and `URL: …` in a code fence. A page that couldn't be loaded gets no title, because the one oxi has is the page's before it.
- `BrowserManager::capture` returns the PNG after saving it. `screenshot`, which the agents' tool uses, puts the same sentence as before around it; a test pins that.

### For later tickets

- **08:** call `app.add_page_screenshot_to_chat(ctx, tab)` with a browser tab of the active worktree. It does everything the button does: it ignores a call while that tab is being captured, and says "This tab has no page yet." for an empty tab. The picker opens some frames later, so a test has to wait for it (`step_until` on `file_picker_open`).
- **08:** `page_text(what, url, text)` in `browser_tabs/view.rs` makes the fenced attachment named after the page's host. It suits a page's selected text too.
- **Tests:** `FakeChromium` now takes screenshots. `set_screenshots(Pending)` holds one back, `Empty` makes it fail, and `follow_link` has a page move on by itself. `render` in `browser_tabs/tests.rs` draws toasts too.

### Decided here

- Leaving the worktree gives the capture up even if the user is back before it is done. Opening Settings does too, since the picker would be over it. Another tab of the same worktree doesn't.
- One capture for a chat at a time: the camera of a second page takes over from the first. The first one's file is still saved, and a notice says that its page wasn't added.

### Surprises

- Screenshots were named by the millisecond, so two taken at once shared a file, and an agent could be told a path with another page's picture. In a test 12 at once made 6 files. Each has its own file now; the names look the same.

### What was run for real

- **Chromium:** a real headless Chrome, from the button to the draft, through a throwaway test. `live_browser_end_to_end_smoke_test` passes as well.
- **Native WebView on macOS:** a real window with a `WKWebView`, through a throwaway probe with made-up clicks: the camera, the picker, Enter, then the menu and "Save Screenshot". The page hides under the picker. The hole oxi cuts in it for the menu is not in the picture. Only the centre and the picker were drawn, not the whole app.
- **Only with the fake Chromium:** leaving, closing, the second click, failures, a full chat and the title at the click.

### Not covered

- **WebView2 on Windows was not run.** Its page is hidden while the menu is open, and may still be when "Save Screenshot" starts the capture. Whether WebView2 captures a hidden page is worth a try there.
- A native page's picture has the display's full resolution (2448×1454 for a tab half that size), so a large tab full of photos could pass the 6 MB limit. The chat says so then.
- As before, a failed capture's error stays on the tab until the page loads something, even if the next capture works.

### Fixed after review

- A capture that ends under a dialog or another picker is held, and its picker opens once that has closed. Leaving the worktree, closing the tab and opening Settings still give it up.
- The user's captures wait while oxi hides the page (`BrowserManager::capture_shown`), so "Save Screenshot" on Windows starts only once the menu is gone and the page is back. The agents' tool doesn't wait. Tested with the fake Chromium and pages placed as on Windows; **still not run on Windows**.
