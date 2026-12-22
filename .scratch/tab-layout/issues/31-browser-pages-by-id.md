# 31: The browser engine addresses each page by id

**What to build:** a prefactor. Every engine operation names the page it acts on, and each page has its own state, so several pages can be live at once. The docked panel keeps working exactly as it does now, by passing the page its own strip has selected.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. "Browser pages". Decisions Q71, Q75.

**Code map:** `../code-map.md`, section: Browser.

- [x] Navigate, history, reload, snapshot, click, type, press, scroll, eval, screenshot, console, wait, resize and user input all take a page id. An unknown or closed page is an error, never another page.
- [x] Opening a page returns its id. Opening or closing one page never changes what another page shows or receives.
- [x] URL, title, back / forward availability, console messages, network errors, error count, viewport size, latest frame and agent activity are kept per page. Today they exist once, for the active page.
- [x] Waiting for a page to load watches that page only. Today the native backend has one load counter for all pages.
- [ ] Native WebView: each page has its own bounds and visibility, so two can show at once. A popup reports the page that opened it.
- [x] Chromium: one connection and frame stream per page that is shown or being driven, instead of one in total. A page that is neither streams no frames.
- [x] A slow call on one page doesn't hold up calls on another. Today one lock covers the whole Chromium engine.
- [x] The engine can start with no page, and stops when its last page closes. Closing the last page no longer opens a blank one.
- [ ] The panel, agent tools and `/browser` behave as before. "The selected page" now lives in the caller, not the engine.
- [x] Tests cover two pages with separate navigation, console and input. The existing live smoke test (`live_browser_end_to_end_smoke_test`) covers two pages on Chromium.

## Comments

- **What landed.** `BrowserManager` (`src/browser/mod.rs`) keeps a list of pages and every call takes a `PageId`. New files: `page.rs` (one page's state), `chromium.rs` (process, page connections, frame streams), `selected.rs` (the page the panel and the agent tools share, until 33 and 35), and `fake_chromium.rs` (a DevTools stand-in for tests). `webview.rs` keeps bounds, visibility, loads, console and scripts per page. Tests: `browser/mod.rs` (two pages apart in navigation, console, input and size; slow calls; streams; popups; closing; crash), `tools.rs`, `webview.rs`. The live smoke test drives two pages in real Chrome, both streaming.
- **Open, needs a person:** the native WebView box and the "as before" box. Tests cannot reach a real WKWebView or WebView2, so on macOS check in the app: opening, switching and closing panel tabs, a `target=_blank` link, the page hiding under menus and Settings, and `/browser`. Two native pages can't be seen side by side until 33 / 34. The Windows code was read, not compiled.
- **A page keeps its connection while hidden** *(chosen)*. Only its frames stop. Otherwise a background page would lose its network errors, and its tab could not count them.
- **Each Chromium page gets its own window,** and `--disable-backgrounding-occluded-windows` is on: Chromium renders only the front tab of a window, and on macOS only the top window. A popup still opens in its opener's window, so those two can't both stream. The one shown last is in front, and the other falls back to a picture every 750 ms. This matters to 34.
- **The browser is asked to quit** before it is killed. It now stops with its last page, and killing it could lose a login made just before.
- **Small changes in behaviour:** tab ids read `page-N` on both backends; `browser_tabs` with nothing open says "No open tabs." instead of starting a browser; closing the selected tab selects its neighbour on Chromium too; a page's error banner clears when it next loads.
