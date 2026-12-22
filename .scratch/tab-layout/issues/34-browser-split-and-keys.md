# 34: Side-by-side pages and shortcuts inside a page

**What to build:** a page in each group is fully live and usable, and oxi's tab shortcuts work while a page has keyboard focus.

**Blocked by:** 33 (Browser tabs replace the panel)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 143, 144. "Browser pages", "Keyboard shortcuts". Decisions Q75, Q76.

**Code map:** `../code-map.md`, sections: Browser, Two groups, Key handling sites.

- [ ] With a page in each group, both update live and take clicks, scrolling and typing, on both backends. Resizing the split resizes both.
- [ ] Clicking into a page focuses its group. ⌘\ and selecting the tab give the page keyboard focus, and leaving it returns focus to oxi.
- [ ] While a page has focus, new tab (chat, terminal, browser, file), close, reopen, step and select-tab shortcuts go to oxi and not to the page, on macOS, Windows and Linux.
- [ ] Every other key goes to the page, including copy, paste, undo, select all, ⌘F and Esc.
- [ ] On Chromium, modified keys reach the page too. Today anything with ⌘ or Ctrl is dropped.
- [ ] Which keys oxi keeps is one pure function with tests. A person checks both backends in the real app, because tests cannot reach a native WebView's key handling.
