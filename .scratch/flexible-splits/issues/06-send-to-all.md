# 06: Send to all

**What to build:** one prompt can go to every visible chat.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`. Section "Send to all". Decision Q6.

## Acceptance

- [ ] It is offered when the current chat and at least one other pane show a chat you can send to, whatever the remaining panes show.
- [ ] It reads "Send to both" for two chats and "Send to all (N)" for more. The menu and palette command match.
- [ ] A prompt with its images and attachments reaches every one of them once, each with its own agent and model.
- [ ] View-only owned chats are left out. Slash commands go to the current chat only.
- [ ] The current chat's draft is back in the composer after the send, as today.
- [ ] Add to chat still goes to one chat only.

## Notes

- `send_to_both_chats`, `other_chat`, `mirror_payload`, `send_to_other_chat` in `src/app/groups.rs`; the toggle in `src/app/composer.rs`; the send in `src/app/streaming.rs`.
- When the last ticket closes, update `../../tab-layout/code-map.md` and the "Accepted losses" of `../../terminal-tabs-only/spec.md`: a terminal can then sit under a chat.
