# 07: Console and network errors

**What to build:** an "Add to Chat" button in the header of the page's console adds everything listed.

**Blocked by:** 02

**Status:** resolved

**Spec:** `../spec.md`. Section "What each surface adds". Decision Q13.

## Acceptance

- [x] The button sits beside "Clear" and is disabled while nothing is listed.
- [x] It adds one text attachment with the page's URL, the console messages with their levels, and the network errors.
- [x] It uses the same text format as the agents' console tool.
- [x] Adding doesn't clear the console.
- [x] Messages that arrive while the picker is open are not included.

## Notes

- `console` (`src/app/browser_tabs/view.rs`), `format_console_logs` (`src/browser/mod.rs`).
- Console text comes from the page. A line of backticks in it must not end the attachment's code fence early.

## Comments

### What landed

- "Add to Chat" in the console's header, left of "Clear" (`Page::console` in `src/app/browser_tabs/view.rs`). It takes what the console lists in the frame it is clicked in.
- The attachment is named after the page's host, `console: localhost:3000`, or just `console` for a page without one. Its text is `Page: <address>`, then the same text as the agents' console tool (`format_console_logs`), all in one code fence. So the page can't put anything outside the fence but its host.
- `ChatText::fenced` makes the fence longer than any run of backticks in the text, at least three. The editor and the terminal get this too.
- The console's title is now cut short when the buttons leave it too little room, as in a narrow group with "DevTools" shown.

### For later tickets

- **03:** `attach_path` (`src/app/attachments.rs`) still writes its own three-backtick fence for a dropped file. It could use `ChatText::fenced`.
- **06, 08:** `render` in `src/app/browser_tabs/tests.rs` now draws the picker, so the helpers in `add_to_chat::tests` work there. It doesn't draw toasts.

### Not covered

- The tests use the fake Chromium. The button over a native WebView, beside "DevTools", hasn't been tried.

### Fixed after review

- The console, and selections in the editor and in terminals, had no size limit. They now have the 512 KB of buffers and pages, with the same notice and no picker. The limit is `MAX_TEXT_ATTACHMENT_BYTES` in `src/theme.rs`. No test sends that much through a terminal.
