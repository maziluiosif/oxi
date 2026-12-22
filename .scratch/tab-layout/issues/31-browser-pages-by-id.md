# 31: The browser engine addresses each page by id

**What to build:** a prefactor. Every engine operation names the page it acts on, and each page has its own state, so several pages can be live at once. The docked panel keeps working exactly as it does now, by passing the page its own strip has selected.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `../spec.md`. "Browser pages". Decisions Q71, Q75.

**Code map:** `../code-map.md`, section: Browser.

- [ ] Navigate, history, reload, snapshot, click, type, press, scroll, eval, screenshot, console, wait, resize and user input all take a page id. An unknown or closed page is an error, never another page.
- [ ] Opening a page returns its id. Opening or closing one page never changes what another page shows or receives.
- [ ] URL, title, back / forward availability, console messages, network errors, error count, viewport size, latest frame and agent activity are kept per page. Today they exist once, for the active page.
- [ ] Waiting for a page to load watches that page only. Today the native backend has one load counter for all pages.
- [ ] Native WebView: each page has its own bounds and visibility, so two can show at once. A popup reports the page that opened it.
- [ ] Chromium: one connection and frame stream per page that is shown or being driven, instead of one in total. A page that is neither streams no frames.
- [ ] A slow call on one page doesn't hold up calls on another. Today one lock covers the whole Chromium engine.
- [ ] The engine can start with no page, and stops when its last page closes. Closing the last page no longer opens a blank one.
- [ ] The panel, agent tools and `/browser` behave as before. "The selected page" now lives in the caller, not the engine.
- [ ] Tests cover two pages with separate navigation, console and input. The existing live smoke test (`live_browser_end_to_end_smoke_test`) covers two pages on Chromium.
