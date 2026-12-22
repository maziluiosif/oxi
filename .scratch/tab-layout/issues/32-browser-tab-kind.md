# 32: Browser tabs in the layout module

**What to build:** the layout module and `layout.json` learn about browser tabs. No UI yet.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 136, 139, 142. "Model", "Opening rules", "Closing", "Persistence". Decisions Q68, Q73, Q74.

**Code map:** `../code-map.md`, sections: Browser, Proposed module layout, Persistence.

- [ ] A browser tab kind whose identity is its tab id, like a terminal. Two tabs can show the same URL. The tab keeps the page's last URL and title, which the app can update.
- [ ] Opening can put the tab at the end of the active group, directly after a given tab, in the other group if split, or in a given group without changing the active tab or the focused group. A new tab never lands among pinned tabs.
- [ ] Pin, move, split, reorder and the bulk closes work as for other kinds. A browser tab is never a preview.
- [ ] Closing never asks, and returns an effect to end the page. ⌘⇧T brings the tab back at its previous place with its last URL and title.
- [ ] Go Back / Go Forward skip a closed browser tab, as they do a closed terminal *(default)*.
- [ ] Saved as `{ "kind": "browser", "url": …, "title": … }`, and kept by reconcile. An older oxi skips it, through the existing unknown-kind handling.
- [ ] Unit tests at seam 1 for each rule above, and a round-trip at seam 2.
