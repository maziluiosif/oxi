# 33: Browser tabs replace the docked panel

**What to build:** web pages open as tabs in the strip, from "+" and every other entry point. The docked panel, its inner tab strip and the status bar globe are gone.

**Blocked by:** 31 (Pages by id), 32 (Browser tab kind)

**Status:** ready-for-human

**Spec:** `../spec.md`. User stories 55, 89, 136–141. "Browser pages", "Opening rules", "Keyboard shortcuts". Decisions Q12, Q68, Q69, Q70, Q77.

**Code map:** `../code-map.md`, sections: Browser, The tab strip, Two groups.

- [x] "+" lists Chat, Terminal, Browser and New File. Browser, ⌥⇧⌘B (Ctrl+Alt+Shift+B), the palette's "New Browser Tab", a bare `/browser` and the landing view's new row each open a new page at the end of the active group, with the address bar focused.
- [x] `/browser <url>` and PDF links open a new tab in the other group if split, else in the active one. Other web links still go to the system browser.
- [x] A popup or `target=_blank` opens a tab right after its source. It comes to the front if the source page was in front.
- [x] The strip and "⌄" show a globe and the page's title (its URL, or "New Tab", without one). The tab shows its error count, and an activity marker while an agent works in the page.
- [x] One toolbar row per page: back, forward, reload, address, console and errors, screenshot, open in system browser. The console drawer, address draft and toasts are per tab. The empty page keeps the localhost quick-open buttons and the "no browser found" help.
- [x] Pages keep running while another tab or worktree is in front. Closing the tab ends the page; a page that ends by itself closes its tab.
- [ ] A native page is hidden while its tab isn't in front, and under Settings, menus, dialogs, floating windows and a tab drag, so it never covers them.
- [x] Until ticket 35, all agent calls share one current page, in the worktree that was active when it opened. It gets a background tab and never takes focus.
- [x] Removed: the panel, its resize handle, `browser_panel_open` / `browser_panel_width`, the status bar globe, "Stop browser process" and the toggle actions. Text that says "Browser panel" (settings, slash menu, composer, tool descriptions, agent guidance, shortcuts sheet, README) says "browser tab".
- [x] UI tests: "+" › Browser opens a tab, the strip labels it, `/browser <url>` opens beside the chat while split.

**Left to ticket 34:** input to two pages side by side, and oxi's shortcuts while a page has focus.

## Comments

- **What landed.** `src/app/browser_tabs.rs` keeps the engine's pages by worktree root and tab id, and replaces `browser_panel.rs`. `src/browser/agent_pages.rs` replaces `selected.rs`. Browser and terminal tabs share `titled_tab` in `tab_strip.rs`. Tests: `browser_tabs/tests.rs`, over the fake Chromium, and `tools.rs`. An app made in a test gets an engine that cannot start a real browser.
- **Where the next tickets go.** 34: `browser_tabs/viewport.rs` (input) and `native.rs` (bounds, hiding, focus). 35: `browser/agent_pages.rs` (which page a call acts on) and `browser_tabs/placing.rs` (where its tab goes). 36: `browser_tabs/pages.rs` (start, follow, end). `view.rs` is the toolbar, console and empty page.
- **Open, needs a person:** the native-page box. The rule for when a page hides is tested, a real WKWebView or WebView2 is not. The checks, on macOS and Windows, are in [`browser-checks.md`](../browser-checks.md) (they include what ticket 31 left open).
- **Not compiled:** the Windows and Linux code was read, not built.
- **After the review:**
  - Hidden native pages keep their network speed on macOS (`with_background_throttling`), and their timers run once a second, as in any hidden browser tab. In a small program with two hidden WKWebViews, one with the setting and one without, over 13 minutes, a 10 ms timer ran 20–25 times in 20 s against 4–15, and a loop of requests 81–93 times against 16–32. WebKit's default policy allows suspending a page too, but that didn't happen in this time. WebView2 suspends a page only when the app calls `TrySuspend`, so Windows needs nothing.
  - `window.close()` in a native page closes its tab, by the browsers' own rule: a page another page opened, or one with no history behind it. Checked in WKWebView, and against real Chrome for the rule. A page oxi opens for a popup has no opener as far as the engine knows, so a script (`close_script` in `webview.rs`) decides.
  - Screenshots work on WebView2, through `CapturePreview`. Type-checked for the MSVC target, never run.
- **An empty tab has no page** *(chosen)*. The engine starts when the tab gets an address, so "+" › Browser never starts a browser by itself.
- **A restored tab** shows its address and the empty page until Reload or Enter. Loading it when first shown is ticket 36. Until then, changing the backend or resetting the session in Settings, or a browser crash, closes the browser tabs, because their pages end.
- **Agents never get a page the user opened** *(chosen)*, unless they switch to it with `browser_tabs`. With the panel, a call could navigate whatever page was selected. When the agents' page closes, the one before it is current again.
- **"In front" for a popup** means in front of its own group. Its tab takes focus only if its page had it.
- **`browser_auto_open` has no effect until ticket 35.** Agents' pages always get a background tab. Its text says that much.
- **A toast stays over a native page's area without hiding it,** so the page may cover part of a toast. (Since fixed on macOS: tooltips and toasts show through the page. Still so on Windows.)
- **Older chats** are still recognised by the start of the browser rule, which their first message has with the old wording.
- **README** had no text about the panel. The changelog's released entries keep theirs.
