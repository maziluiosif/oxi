# 36: Browser tabs across closing and restarting

**What to build:** a closed page can be reopened, and pages come back after a restart without slowing it down.

**Blocked by:** 33 (Browser tabs replace the panel)

**Status:** resolved

**Spec:** `../spec.md`. User story 142. "Browser pages", "Closing", "Removing a worktree or project". Decision Q74.

**Code map:** `../code-map.md`, sections: Browser, Persistence.

- [x] A page's URL and title are saved as they change, through the usual `layout.json` debounce.
- [x] After a restart, browser tabs return with their title. The page loads when the tab is first shown, or when an agent switches to it. Until then no engine starts for it.
- [x] ⌘⇧T reopens a closed page at its last URL, in its previous place.
- [ ] A restored page that can't load (a dev server that isn't running) shows the engine's error, and Reload tries again.
- [x] Removing a worktree or project ends its pages, without a prompt of their own.
- [x] Changing the backend or resetting the profile in Settings ends every page and keeps the tabs. Each loads again when next shown.
- [x] Quitting stops the engine cleanly, with no Chromium process left behind.

## Comments

- **What landed.** `OxiApp::wake_page(root, tab)` in `browser_tabs/pages.rs` starts a tab's page at its saved address without showing it. A tab calls it when it comes into view, which is when it is drawn and wasn't in the frame before. `BrowserManager::stopped_with_engine` tells a page that ended with its engine from one that closed. `BrowserManager::quit` is what `on_exit` calls now. Tests: `browser_tabs/tests/restore.rs`, `browser/mod.rs`, and `live_browser_leaves_no_process_behind` (ignored), which runs real Chrome on a temporary profile.
- **Agents (ticket 35):** switching to a tab without a page calls `wake_page`, and the agent waits for the page or for the tab's error. An error from before the switch, such as a crash's, doesn't count.
- **When the engine stops, chats lose their current page and what they opened,** as after a restart. The next navigation opens a new page, in a new tab. The old tab stays, listed as `tab-N`, and the chat can switch to it but no longer close it.
- **A crash is treated like a backend change** *(chosen)*. The tabs stay. One on screen says "The browser stopped, and this page with it" and waits for Reload, or for being shown again. It never starts the browser again by itself, so a page that crashes it can't do so in a loop.
- **A page that couldn't open is tried again each time its tab comes into view,** Settings included, so a new browser path takes effect on the way back.
- **A restored tab keeps its saved title** until the page has loaded one of its own. The title of the browser's error page is never saved in its place.
- **Reload after a failed load** loads the address again on both backends. On Chromium a reload didn't report that it failed. On macOS WKWebView showed nothing, and its reload did nothing or went back to the page before. The failure is now noticed (`LoadWatch`) and shown.
- **The keyboard stays with the tab** (ticket 34) while its page opens, and after the engine stops, so typing never lands elsewhere and the page has it once it is back. A click on Reload takes it away, as on any page.
- **No Chromium left behind,** checked with real Chrome: quitting with pages open, with one still opening, and while the browser starts. Once oxi quits, no browser can start. If oxi itself is killed, its browser stays until the next launch stops it, as before.
- **Open, needs a person:** the box about a page that can't load is tested on Chromium, not on a real native page. Check with 33's list, the native backend in the app on macOS and Windows: a restored page loads when shown, a refused address shows the error, Reload after the server starts, and Reset session with pages open. WKWebView's behaviour was measured in a small separate program, not in oxi. The Windows and Linux code was read, not built.
