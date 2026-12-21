# 06: Per-chat transcript: move the switch, send and card call sites

**What to build:** The call sites that reset or poke the transcript when you switch chat or workspace, send or stream (the "scroll to bottom once" flag), rewind, import, generate images, or update turn-change and evidence cards address the chat they belong to in the per-chat store, not the current chat's view. A turn streaming into a chat that isn't current scrolls that chat, not the one on screen.

**Blocked by:** 05 (Per-chat transcript state: expand)

**Status:** resolved

**Spec:** `../spec.md`. User stories: none directly (groundwork for 61). Decisions Q5.

**Code map:** `../code-map.md`, sections: Per-chat transcript (tickets 05–08), writers: send and stream, chat and workspace switch, cards.

- [x] Every call site in those writer groups takes an explicit chat and uses the per-chat store.
- [x] The resets on chat and workspace switch are no longer needed for correctness and are removed where the per-chat store makes them redundant.
- [x] A test streams into a chat that is not current and checks the current chat's scroll state is untouched.
- [x] The global transcript still exists; CI stays green.

## Comments

**What landed.**
- `OxiApp::transcript_mut(key)` (`src/app/transcripts.rs`) returns the transcript state of `key`'s chat, whether it is on screen or not. Every send/stream scroll request now goes to the chat it is for, with no `key == active` guard: `send_message_for`, `start_autonomous_turn`, `show_steered_message`, `/image` start and finish, import, rewind (moved from `put_message_in_composer` into `apply_rewind`, so a rewind in another chat scrolls that chat), and the split mirror send. The `/image` finish no longer clears the on-screen chat's pending jump when an image lands in another chat.
- The scroll resets on chat and workspace switch are gone: `select_workspace`, `select_session_in_workspace`, `new_chat`, `delete_session` (last chat replaced) and `delete_workspace` (shown project removed). A chat seen for the first time still opens at its newest message, because fresh state has `scroll_to_bottom_once` set. A chat you return to is where you left it. `focus_split_partner` no longer saves and restores the flag.
- The reload from disk (`chat_sync.rs`) and the remote snapshot (`remote.rs`) drop the heights of that chat's entry. A reload also asks that chat, shown or not, to scroll to its newest message.
- Cards: `render_chat_changes`, `revert_chat_changes`, `render_evidence` and `rerun_evidence_checks` take the `ChatId` being rendered. The two callers in `conversation.rs` pass the rendered session's id.
- Split open and close still put the focused chat at its newest message, because its column changes width. They now name the chat they write to.

**Deviation: the transcript's egui id no longer depends on the pane.** egui's `ScrollArea` id mixes in the parent `Ui` id. Before this change, a chat drawn in the single column, the focused split pane or the partner pane got three separate scroll states. The switch resets hid that. Without them, a chat whose last draw was in another pane would have opened at its top. `transcript_ui_id(chat)` (`transcripts.rs`) is now the explicit `UiBuilder::id` of the `Ui` that `render_conversation` draws into, in `render_chat_column` (`main_area.rs`) and in the partner pane's body (`split_view.rs`). Each chat therefore has a single scroll state, and the removed resets are not needed for correctness. A chat is drawn at most once per frame (the partner is never the active chat), so the ids don't clash. `conversation.rs` itself was not restructured.

**Tests.** `transcripts.rs`: a turn streaming into another chat scrolls that chat and leaves the current chat's flag alone (AC test, via `show_steered_message`), and switching back to a chat leaves it where it was. `image_gen_chat.rs`: an image landing in another chat leaves the on-screen chat's pending jump alone (it failed with the old line). `split_view.rs`: a focus swap leaves both chats where they were.

**Not done here.** Test-only reads of `conv.transcript.turn_changes` in `turn_changes.rs` tests and the `conversation.rs` reads are 07's. The ignored demo scenes that switch chats (`demo_recording.rs` ~4219, ~4366) may now show a kept scroll position instead of the newest message. They are 07's to check when the stills are re-rendered.

- Resolved: merged into `andreeib/tab-layout` in `852344e`; code review fixes in `3487445`.
