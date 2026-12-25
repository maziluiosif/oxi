# 01: Each chat owns its composer state

**What to build:** Groundwork; nothing visible changes. Every chat keeps its own composer state: the draft and its attachments, the notice, the secret-key warning, a prompt edit, the position in the prompt history, and the measured sizes and position on screen. Making a chat current no longer moves a draft in and out of one composer. A draft has one home, which sending, queueing, saving, the sidebar's draft marks and closing a chat all read. Prompt history, stashed drafts and dictation stay shared.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`: Implementation Decisions, "State". User stories 26–29. Decisions Q7–Q9.

- [x] Composer state is keyed by the chat's identity, and stays with its chat when rows move, are added or are deleted.
- [x] No code moves drafts between a chat and a single composer when the current chat changes.
- [x] Draft saving and restoring, the sidebar's draft marks and closing a chat have no special case for the current chat. The saved format is unchanged.
- [x] The state of chats that are gone is dropped.
- [x] A prompt edit survives another chat becoming current.
- [x] Focusing another chat stops dictation and keeps the text in the chat it was spoken into.
- [x] Prompt history and stashed drafts are the same in every chat.
- [x] Existing tests pass, changed only where they reach the single composer's state. New tests cover two chats' drafts staying apart through switches and row moves.

## Comments

**What landed.**
- `ChatComposers` (`src/app/composers.rs`) holds one `ComposerState` per `ChatId`, next to `ChatTranscripts`. `conv.composers` replaces `conv.composer`; the draft fields on `Session` are gone.
- `composer(key)` / `composer_mut(key)` reach any chat's composer, `current_composer()` / `current_composer_mut()` the current chat's. A chat without state reads as a blank composer.
- `swap_session_input` is gone. `make_chat_current` only stops dictation.
- `send_message_for(key)` sends what `key`'s own composer holds. Queued messages go through that chat's composer too, held by `ChatId` because `/new` moves the rows.
- `forget_gone_chats` (was `forget_gone_chat_transcripts`) drops the composers of chats that are gone.

**Shared, beyond the spec's list.** `focus_next_frame` and `alternate_send` stay single values: both are about the keyboard, which only the current chat's composer has.

**Small differences.**
- A notice stays with the chat it was raised in. Before, it stayed on screen for its few seconds when the user switched chats.
- A chat keeps its place in the prompt history while others are current. A prompt sent elsewhere shifts that place, so it still points at the same prompt.

**Left for 02.** The drawing code still asks for the current chat's composer, and `notify_composer` always notifies the current chat, also about a message sent for another one.

**Tests.** `src/app/composers.rs`: drafts across switches, row moves and deletion, a prompt edit, a queued `/new`, the shared history. `sending_to_an_archived_chat_brings_it_back_as_a_tab` now writes in the chat it sends to.
