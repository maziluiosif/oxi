# 06: Send to all

**What to build:** one prompt can go to every visible chat.

**Blocked by:** 02

**Status:** resolved

**Spec:** `../spec.md`. Section "Send to all". Decision Q6.

## Acceptance

- [x] It is offered when the current chat and at least one other pane show a chat you can send to, whatever the remaining panes show.
- [x] It reads "Send to both" for two chats and "Send to all (N)" for more. The menu and palette command match.
- [x] A prompt with its images and attachments reaches every one of them once, each with its own agent and model.
- [x] View-only owned chats are left out. Slash commands go to the current chat only.
- [x] The current chat's draft is back in the composer after the send, as today.
- [x] Add to chat still goes to one chat only.

## Notes

- `send_to_both_chats`, `other_chat`, `mirror_payload`, `send_to_other_chat` in `src/app/groups.rs`; the toggle in `src/app/composer.rs`; the send in `src/app/streaming.rs`.
- When the last ticket closes, update `../../tab-layout/code-map.md` and the "Accepted losses" of `../../terminal-tabs-only/spec.md`: a terminal can then sit under a chat.

## Comments

In `src/app/groups/send_to_all.rs`, with its tests in `send_to_all/tests.rs`:

- `send_to_all_offered()` is the number of chats it reaches, the current one included, or `None`. `sending_to_all()`, `toggle_send_to_all()` and `AppAction::ToggleSendToAll` replace the `…_to_both` names. `mirror_payload()` notes the other chats with the prompt before the current chat's send, and `send_to_other_chats()` sends to them.
- `other_chat()` is gone; nothing else used it.
- **Commands whose name changes (05).** `OxiApp::current_label(command)` in `commands.rs` returns what a command is called now, if that isn't its label. The palette and the macOS menu both ask it.

Choices:

- The menu and palette say "Send to Both" and "Send to All (3)", no longer "Send to Both Chats", to match the toggle. While it isn't offered the command is still listed, as "Send to Both", and still switches the toggle, as before.
- It isn't offered while the current chat is behind another tab: there is no composer to send from then.
- **A prompt the current chat can't take goes to no other chat**, for example while it compacts. It stays in the composer. Before, the other chat got it at once, and again when it was sent a second time. Added to the spec as a *(default)*.
- A prompt another chat can't take waits in that chat's queue. Before, it was lost. It isn't sent by itself when the compaction ends: the queue's "Send" does that. The composer still shows "Context is being compacted — try again in a moment." then, which reads as if nothing was sent.

As before: ⌘Enter (steer or queue, whichever isn't the setting) only counts for the current chat, and the toggle is left out where the composer is too narrow for it.

Gaps:

- The name in the macOS menu bar isn't tested: tests have no menu bar. It comes from the same function as the palette's.
- No test sends to a running agent. They check what each chat was sent, the agent and model recorded for its reply, and its queue.
