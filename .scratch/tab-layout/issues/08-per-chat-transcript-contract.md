# 08: Per-chat transcript: contract

**What to build:** Removes the global transcript, the split partner's private copy and the swap that renders the partner chat. Today's Chat|Chat split draws both chats from their own state. The swap also exchanges the active workspace, chat and provider settings for one render; whatever the partner pane still needs from those is passed explicitly instead.

**Blocked by:** 06 (Per-chat transcript: move the switch, send and card call sites); 07 (Per-chat transcript: move rendering, find and the message menu)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 61 (two chats side by side). Decisions Q5, Q17.

**Code map:** `../code-map.md`, sections: Per-chat transcript (tickets 05–08); Chats, worktrees and the sidebar (two chats side by side).

- [ ] The global transcript and the split partner's copy are gone; nothing reads or writes them.
- [ ] The partner swap is gone; the existing Chat|Chat split renders both chats with the same visible behaviour, including composer, provider and model shown for each.
- [ ] Split view and delegation tests pass.
