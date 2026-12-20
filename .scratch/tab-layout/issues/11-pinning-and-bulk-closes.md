# 11: Pinning and bulk closes

**What to build:** Pinning a tab protects it: pinned tabs sit first, have no close button and survive bulk closes. Tab pinning replaces sidebar chat pinning, and existing pinned chats become pinned tabs. Close Others and Close to the Right archive what they cover, asking once.

**Blocked by:** 10 (Close archives, reopen, landing view)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 13, 52, 53, 57, 58 (Close Others, Close to the Right, Pin/Unpin), 75, 76, 80. Decisions Q7, Q52, Q57.

**Code map:** `../code-map.md`, sections: Editor and diffs (EditorDocument.pinned); Persistence (per-workspace pinned list).

- [ ] Pinned tabs sit first, show a pin glyph and have no close button; middle-click and ⌘W do nothing on them.
- [ ] A pinned chat's sidebar row shows a pin glyph instead of ✕ (Q57).
- [ ] Existing sidebar chat pins become pinned tabs once; the per-workspace pinned-chat list is no longer used afterwards.
- [ ] Close Others and Close to the Right skip pinned tabs, archive the chats they cover and ask once when any covered chat is busy or any file is unsaved; if more items become busy or unsaved while the prompt is open, it asks again about just those (Q52).
- [ ] Pins are restored after restart.
