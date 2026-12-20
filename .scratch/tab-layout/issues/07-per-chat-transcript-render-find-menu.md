# 07: Per-chat transcript: move rendering, find and the message menu

**What to build:** The conversation renderer, find (including Escape handling), the message menu (fork, copy and similar) and the demos take the chat they should show and use that chat's entry in the per-chat store. Rendering a chat no longer requires it to be the current one.

**Blocked by:** 05 (Per-chat transcript state: expand)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories: none directly (groundwork for 61). Decisions Q5.

**Code map:** `../code-map.md`, sections: Per-chat transcript (tickets 05–08), readers and the rendering-cache, message-menu, find and demo writers.

- [ ] The transcript view can render any chat by key, not just the current one (test).
- [ ] Find and the message menu act on the chat they were opened in.
- [ ] The demos use the per-chat store.
- [ ] The global transcript still exists; CI stays green.
