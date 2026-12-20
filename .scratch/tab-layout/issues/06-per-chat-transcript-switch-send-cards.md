# 06: Per-chat transcript: move the switch, send and card call sites

**What to build:** The call sites that reset or poke the transcript when you switch chat or workspace, send or stream (the "scroll to bottom once" flag), rewind, import, generate images, or update turn-change and evidence cards address the chat they belong to in the per-chat store, not the current chat's view. A turn streaming into a chat that isn't current scrolls that chat, not the one on screen.

**Blocked by:** 05 (Per-chat transcript state: expand)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories: none directly (groundwork for 61). Decisions Q5.

**Code map:** `../code-map.md`, sections: Per-chat transcript (tickets 05–08), writers: send and stream, chat and workspace switch, cards.

- [ ] Every call site in those writer groups takes an explicit chat and uses the per-chat store.
- [ ] The resets on chat and workspace switch are no longer needed for correctness and are removed where the per-chat store makes them redundant.
- [ ] A test streams into a chat that is not current and checks the current chat's scroll state is untouched.
- [ ] The global transcript still exists; CI stays green.
