# 32: Browser tabs in the layout module

**What to build:** the layout module and `layout.json` learn about browser tabs. No UI yet.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. User stories 136, 139, 142. "Model", "Opening rules", "Closing", "Persistence". Decisions Q68, Q73, Q74.

**Code map:** `../code-map.md`, sections: Browser, Proposed module layout, Persistence.

- [x] A browser tab kind whose identity is its tab id, like a terminal. Two tabs can show the same URL. The tab keeps the page's last URL and title, which the app can update.
- [x] Opening can put the tab at the end of the active group, directly after a given tab, in the other group if split, or in a given group without changing the active tab or the focused group. A new tab never lands among pinned tabs.
- [x] Pin, move, split, reorder and the bulk closes work as for other kinds. A browser tab is never a preview.
- [x] Closing never asks, and returns an effect to end the page. ⌘⇧T brings the tab back at its previous place with its last URL and title.
- [x] Go Back / Go Forward skip a closed browser tab, as they do a closed terminal *(default)*.
- [x] Saved as `{ "kind": "browser", "url": …, "title": … }`, and kept by reconcile. An older oxi skips it, through the existing unknown-kind handling.
- [x] Unit tests at seam 1 for each rule above, and a round-trip at seam 2.

## Comments

- **What landed.** `TabKey::Browser` in `src/app/layout/model.rs`, with the page's last URL in `Tab.url` and its title in `Tab.title`; `LayoutStore::set_browser_page` updates both and says whether there is something to save. `Command::OpenBrowser { url, place, reveal }` opens a tab: `Place` gained `Beside` (the other group while split, else the active one; it never splits) and `In(group)`, and `Reveal` says how far the tab comes forward: `Focus`, `Front` (in front of its group, without moving focus or switching worktree) or `Background`. Tests: `layout/tests.rs` ("Browser tabs", and the command fuzz), `layout/reconcile/tests.rs`, `layout/persist/tests.rs`.
- **Effects:** `Effect::EndPage(tab)` on close. `Effect::BrowserOpened(tab)` on every new tab, ⌘⇧T included, since a background tab can't be found as the active one. The app carries out neither yet (ticket 33).
- **Chosen here:**
  - `Reveal::Front` is there for tickets 33 and 35: a popup or an agent's page can come to the front of its group without taking focus.
  - Close All (the editor's) leaves web pages open, as it does chats and terminals. Close Others and Close to the Right close them.
  - A page without a URL is saved as `{ "kind": "browser" }`, and an empty URL or title counts as none.
  - A pinned browser tab ignores `Command::Close` like any pinned tab, so a page that ends by itself needs `Unpin` first (ticket 33).
- **Outside the layout module:** the strip leaves browser tabs out and the group draws nothing for one, until ticket 33. ⌘W with a page in front closes the page; without that it would have archived the chat behind it. Test: `cmd_w_on_a_web_page_closes_it_and_not_the_chat_behind_it`.
