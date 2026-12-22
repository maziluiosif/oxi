# 34: Side-by-side pages and shortcuts inside a page

**What to build:** a page in each group is fully live and usable, and oxi's tab shortcuts work while a page has keyboard focus.

**Blocked by:** 33 (Browser tabs replace the panel)

**Status:** resolved

**Spec:** `../spec.md`. User stories 143, 144. "Browser pages", "Keyboard shortcuts". Decisions Q75, Q76.

**Code map:** `../code-map.md`, sections: Browser, Two groups, Key handling sites.

- [ ] With a page in each group, both update live and take clicks, scrolling and typing, on both backends. Resizing the split resizes both.
- [ ] Clicking into a page focuses its group. ⌘\ and selecting the tab give the page keyboard focus, and leaving it returns focus to oxi.
- [ ] While a page has focus, new tab (chat, terminal, browser, file), close, reopen, step and select-tab shortcuts go to oxi and not to the page, on macOS, Windows and Linux.
- [ ] Every other key goes to the page, including copy, paste, undo, select all, ⌘F and Esc.
- [x] On Chromium, modified keys reach the page too. Today anything with ⌘ or Ctrl is dropped.
- [ ] Which keys oxi keeps is one pure function with tests. A person checks both backends in the real app, because tests cannot reach a native WebView's key handling.

## Comments

- **What landed.** `browser_tabs/keys.rs`: `oxi_keeps`, the one rule for which keys oxi keeps, and the routing. `browser/user_input.rs`: a Chromium page's clicks, scrolls and keys, in order. `browser/webview_keys.rs` and `NativeWebViewHost::sync_focus`: the same for native WebViews. Tests: `browser_tabs/tests/side_by_side.rs` (a page in each group, over the fake Chromium), `keys.rs`, `user_input.rs`, and the live smoke test, which now clicks, types, copies, pastes and scrolls in two pages in real Chrome.
- **A popup and its opener are both live on Chromium.** They still share a window. Focus emulation (`Emulation.setFocusEmulationEnabled`) makes a covered page render as if it were in front. Measured in Chrome 159: without it the covered page streamed 0 pictures in 3 s and the other 60; with it, 61 and 59. It is on only while a page is shown or driven, so hidden pages still rest. The live test fails without it.
- **A page is an egui widget for keyboard focus,** on both backends. Anything that takes focus takes it from the page, and the OS's focus follows. Enter in the address bar now moves focus to the page.
- **Oxi keeps** new chat, terminal, browser tab and file, close, reopen, step, select-tab, and ⌘\ (Ctrl+\), which is the way out of a page by keyboard. Nothing else: ⌘⇧P, ⌘, and ⌘B go to the page.
- **macOS keeps** ⌘Q, ⌘H, ⌘M, ⌘`, ⌃⌘F and ⌃⌘Space *(chosen)*. No browser gives its pages these.
- **On macOS the menu bar is asked before the page,** so ⌘C, ⌘F and the rest never reached it on either backend. A key monitor now gives them to the page first. A native page that has no use for a key hands it back; oxi then does the editing it stands for (copy, cut, paste, undo, redo, select all) and drops anything else, so it never sets off oxi's menu.
- **Chromium's clipboard is its own when headless.** Text is carried across. Images are not, and neither is a copy made inside an iframe.
- **Not in a Chromium page:** hovering, dragging (so no selecting text with the mouse), and input methods. It was so before.
- **Open, needs a person:** the first four boxes and the last. Chromium's part is tested. For native pages, the real macOS code was run in a small off-screen program with two WKWebViews: kept keys, page keys, select all, undo, a move of focus into, between and out of pages, and hiding a focused page all worked there. Copy and paste were left out, to spare the clipboard. The Windows code was type-checked for the MSVC target with the rest of the engine stubbed, never run. On Linux nothing was compiled; it has no code of its own here. Check in the app, on macOS and Windows, with a native page in each group:
  - both play a video or an animation at once; clicks, scrolling and typing go to the page under them; dragging the divider resizes both
  - a click into the page of the group not in front moves the accent line there, also when the composer had the caret
  - ⌘\ goes from page to page, and from a page to a chat, whose composer then takes typing; selecting a page's tab lets you type in it at once
  - in a page: ⌘N, ⌘T, ⌥⇧⌘B, ⌥⌘N, ⌘W, ⌘⇧T, Ctrl+Tab, ⌘⇧] / [, ⌘1–9 (Windows: Ctrl+N, Ctrl+T, Ctrl+Alt+Shift+B, Ctrl+W, Ctrl+Shift+T, Ctrl+Tab, Alt+1–9) act on oxi's tabs, and the page sees none
  - in a text field of a page: copy, cut, paste, undo, redo, select all, ⌘F, Esc, Tab and the arrows; a site with its own ⌘K or ⌘F gets it; an accent or an input method still composes
  - with DevTools docked in the page, typing in its console stays there
  - on Windows, switch to another app and back: the page still has the keys
  - the same keys with the backend set to Chromium
