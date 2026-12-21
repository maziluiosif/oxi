# 08: Per-chat transcript: contract

**What to build:** Removes the global transcript, the split partner's private copy and the swap that renders the partner chat. Today's Chat|Chat split draws both chats from their own state. The swap also exchanges the active workspace, chat and provider settings for one render; whatever the partner pane still needs from those is passed explicitly instead.

**Blocked by:** 06 (Per-chat transcript: move the switch, send and card call sites); 07 (Per-chat transcript: move rendering, find and the message menu)

**Status:** resolved

**Spec:** `../spec.md`. User stories 61 (two chats side by side). Decisions Q5, Q17.

**Code map:** `../code-map.md`, sections: Per-chat transcript (tickets 05–08); Chats, worktrees and the sidebar (two chats side by side).

- [x] The global transcript and the split partner's copy are gone; nothing reads or writes them.
- [x] The partner swap is gone; the existing Chat|Chat split renders both chats with the same visible behaviour, including composer, provider and model shown for each.
- [x] Split view and delegation tests pass.

## Comments

**What landed.**
- The store has no current chat and no `Deref` any more, and the field is now `conv.transcripts`. A chat's entry is reached by row (`transcript(key)`, `transcript_mut(key)`) or by chat (`chat_mut`). `follow_active_chat` and all its calls are gone. A chat that was never drawn may have no entry yet.
- `with_partner_active` is gone. `render_partner_pane` calls `render_conversation(.., partner, ..)` directly. `send_to_split_partner` calls `send_message_for(partner)`, with the composer carrying the payload. The composer and the provider settings stay the focused chat's throughout.
- What the renderer still took from the active chat now takes the drawn chat's key:
  - the approval and question cards (`respond_to_approval(key, ..)`, `approval_keys_free(ctx, key)`; "Always allow in this project" uses that chat's project) and the "Approval needed" pill
  - the error banner
  - the empty state: its project, and its provider via `chat_provider(key)` / `chat_provider_ready(key)`
  - the subagent roster and sub-chat
  - the stall and background-wait notices
  - the review follow-up
  - the turn-changes card (`render_chat_changes(ui, key, ..)`). It had only the `ChatId`, so its reviewers and busy state were the active chat's.
- Actions that work through the composer call `focus_chat(key)` first (`split_view.rs`). These are Retry, Continue, switch agent, Compact & retry, Review with…, Apply fixes, and the empty state's agent pick and suggestions. In the split, `focus_chat` swaps focus; elsewhere it selects the chat. With the swap, these actions ran on the partner without moving focus. In practice the partner pane's click catcher takes those clicks and focuses the chat, so nothing visible changes.
- The partner's header still names its agent and model for a chat never opened: `render_partner_pane` ensures the chat's config, as the swap did every frame.
- This fixes the bug 07 noted. Forking from the other pane's message menu ran `new_chat` inside the swap, which left the composer on the old chat's agent and model and moved the focused chat's draft onto the partner.

**Deviation.** For a chat that isn't focused, the empty state's "needs an API key" check (`chat_provider_ready`) uses that chat's provider but the focused chat's server. The swap made the partner's project the active one, so in a split between a local and a remote chat the result could differ. Only an empty chat on a hosted API with no key, in such a split, is affected.

**Tests.** `src/app/split_view/pane_tests.rs` is a kittest that draws `render_split_chat`. It checks that:
- each pane shows its own chat's messages, error and approval card
- Enter answers the approval shown in the other pane, for that chat
- the composer keeps the focused chat's model while the other pane names its own agent and model, also for a chat never opened
- forking from the other pane's message menu forks that chat and leaves the focused chat's draft and agent alone. This test failed before the change.

The split, transcript, chat-view and card tests now read chats by key. The full suite passes, the split view and delegation tests included.

- Resolved: merged into `andreeib/tab-layout` in `e060cc3`; code review fixes in `3487445`.
