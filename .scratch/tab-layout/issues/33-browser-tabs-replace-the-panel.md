# 33: Browser tabs replace the docked panel

**What to build:** web pages open as tabs in the strip, from "+" and every other entry point. The docked panel, its inner tab strip and the status bar globe are gone.

**Blocked by:** 31 (Pages by id), 32 (Browser tab kind)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 55, 89, 136–141. "Browser pages", "Opening rules", "Keyboard shortcuts". Decisions Q12, Q68, Q69, Q70, Q77.

**Code map:** `../code-map.md`, sections: Browser, The tab strip, Two groups.

- [ ] "+" lists Chat, Terminal, Browser and New File. Browser, ⌥⇧⌘B (Ctrl+Alt+Shift+B), the palette's "New Browser Tab", a bare `/browser` and the landing view's new row each open a new page at the end of the active group, with the address bar focused.
- [ ] `/browser <url>` and PDF links open a new tab in the other group if split, else in the active one. Other web links still go to the system browser.
- [ ] A popup or `target=_blank` opens a tab right after its source. It comes to the front if the source page was in front.
- [ ] The strip and "⌄" show a globe and the page's title (its URL, or "New Tab", without one). The tab shows its error count, and an activity marker while an agent works in the page.
- [ ] One toolbar row per page: back, forward, reload, address, console and errors, screenshot, open in system browser. The console drawer, address draft and toasts are per tab. The empty page keeps the localhost quick-open buttons and the "no browser found" help.
- [ ] Pages keep running while another tab or worktree is in front. Closing the tab ends the page; a page that ends by itself closes its tab.
- [ ] A native page is hidden while its tab isn't in front, and under Settings, menus, dialogs, floating windows and a tab drag, so it never covers them.
- [ ] Until ticket 35, all agent calls share one current page, in the worktree that was active when it opened. It gets a background tab and never takes focus.
- [ ] Removed: the panel, its resize handle, `browser_panel_open` / `browser_panel_width`, the status bar globe, "Stop browser process" and the toggle actions. Text that says "Browser panel" (settings, slash menu, composer, tool descriptions, agent guidance, shortcuts sheet, README) says "browser tab".
- [ ] UI tests: "+" › Browser opens a tab, the strip labels it, `/browser <url>` opens beside the chat while split.

**Left to ticket 34:** input to two pages side by side, and oxi's shortcuts while a page has focus.
