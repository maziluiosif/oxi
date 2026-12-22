# 07: Console and network errors

**What to build:** an "Add to Chat" button in the header of the page's console adds everything listed.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "What each surface adds". Decision Q13.

## Acceptance

- [ ] The button sits beside "Clear" and is disabled while nothing is listed.
- [ ] It adds one text attachment with the page's URL, the console messages with their levels, and the network errors.
- [ ] It uses the same text format as the agents' console tool.
- [ ] Adding doesn't clear the console.
- [ ] Messages that arrive while the picker is open are not included.

## Notes

- `console` (`src/app/browser_tabs/view.rs`), `format_console_logs` (`src/browser/mod.rs`).
- Console text comes from the page. A line of backticks in it must not end the attachment's code fence early.

## Comments
