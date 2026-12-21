# 05: Per-chat transcript state: expand

**What to build:** First step of an expand–contract refactor, so that two chats can render at once without swapping global state. Today the transcript's view state (scroll, height and virtualization caches, find, the message menu, the turn-change and evidence card caches) is one global value, and the split partner keeps a second copy that is swapped in for one render. This ticket gives every chat its own transcript view state in a per-chat store. The existing global value keeps working as a view of the current chat's entry, so no call site has to change yet. Messages already live on each session and are not part of this.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. User stories: none directly (groundwork for 61). Decisions Q5, Q17 (model: per-chat transcript and composer state).

**Code map:** `../code-map.md`, sections: Per-chat transcript (tickets 05–08); Chats, worktrees and the sidebar (row re-keying, two chats side by side).

- [ ] A per-chat store holds transcript view state and composer state, keyed by chat rather than by row index.
- [x] The existing global transcript reads and writes through to the current chat's entry; every existing call site compiles and behaves the same.
- [x] Re-keying when session rows shift keeps each entry attached to the right chat, as the existing re-key does for its other per-chat state.
- [x] Switching chats keeps each chat's scroll position and caches instead of resetting them.
- [x] All existing tests pass; new tests cover re-keying and that two chats' view state doesn't leak into each other.

## Comments

**What landed.**
- `ChatId` (`src/model.rs`) is an in-memory id handed out once per `Session` (`Session.chat_id`). It never changes: not when rows move, not when the chat gets its session file.
- `ChatTranscripts` (`src/app/transcripts.rs`) is the per-chat store: one `TranscriptState` per `ChatId`, each with its own scroll id. `conv.transcript` is now this store and dereferences to the current chat's entry, so every existing `conv.transcript.x` call site compiles unchanged and works on the chat on screen.
- `OxiApp::follow_active_chat` points the store at the active chat. It runs in every chat switch, before the switch writes to the transcript, in `with_partner_active`, and once at the top of each frame to catch any switch that was missed.
- Re-keying: the entries need none because they are keyed by `ChatId`. `shift_session_rows` drops the workspace's row-keyed `heights` from every entry, as it did for the single transcript. It also forgets the entries of chats that are no longer listed. `delete_session` and `delete_workspace` forget them too. An entry whose card is still diffing or reverting is kept until that job finishes.

**Behaviour kept on purpose.** The switch sites still set `scroll_to_bottom_once` on the newly current chat, so a switch still lands on the newest message. Each chat now has its own scroll area and caches, which the store keeps across switches. 06 removes those resets, and then the kept scroll position shows.

**Deviations.**
- **Composer state (first box, left unticked).** The store holds transcript view state only. A chat's composer draft (text, images, attachments) already lives on its `Session` (`input_text`, `pending_images`, `pending_texts`). That is per chat and moves with the row, and the global composer already reads and writes through to it via `swap_session_input`. Moving the draft into the new store would rewrite draft persistence (`drafts.rs`), the draft handling in new chat, delete and rewind, and the sidebar's draft checks, none of which an expand step should touch. The rest of `ComposerState` (history, stash, measurements) belongs to the single composer. If 08 needs per-chat composer state beyond the draft, it can add a composer part next to the transcript in each entry.
- **`SplitView.transcript` is already gone (part of 08).** A private copy of the partner's state would be a second home for that chat's state next to the store. `with_partner_active` now points the store at the partner instead of swapping copies, `focus_split_partner` no longer swaps, and `open_split` asks the partner's own entry to scroll to its newest message. The swap of indices and provider settings is still there for 08 to remove.
- **`drain_turn_changes` now drains every chat's cards (a 06 call site).** Draining only the current chat would have stalled a diff or revert started in a chat you then switched away from. The single transcript never had that problem.

**Tests.** `src/app/transcripts.rs`: switching chats, switching projects, a new chat, rows moving around a chat, and chats going away. `split_view.rs`: each pane keeps its own chat's state through focus swaps. `turn_changes.rs`: a diff started in one chat finishes while another is open.

- Resolved: merged into `andreeib/tab-layout` in `38fd309`; code review fixes in `3487445`.
