# 02: Choose the chat

**What to build:** every Add to Chat opens a palette-style picker of the worktree's chats, with a "New Chat" row, and adds to the one chosen.

**Blocked by:** 01

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "Choosing the chat", "Capture". Decisions Q3, Q8, Q9, Q10.

## Acceptance

- [ ] The picker lists the current chat (preselected), "New Chat", then the worktree's other open chats, most recent first.
- [ ] Typing filters by title and brings in archived chats, marked as archived. "New Chat" stays available.
- [ ] Chats of other worktrees, worker chats and view-only chats are never listed.
- [ ] The current chat is listed even when it is new and empty.
- [ ] Enter or a click adds to that chat and brings it forward. An archived chat's tab reopens.
- [ ] Esc or a click outside adds nothing, drops the content, and returns focus to where it was: editor, terminal tab or terminal panel.
- [ ] With no chat open there is no picker.
- [ ] The content is what it was when the action was triggered. Test: change the selection or the buffer while the picker is open.
- [ ] A chat that goes away while the picker is open can't receive the content, and no other chat gets it by mistake.
- [ ] `#` (⌘⇧O) behaves as before. Backspace on an empty query does not turn this picker into the file picker.
- [ ] Unit tests for the order and the filter.

## Notes

- `src/app/file_explorer/file_picker.rs`: `PickerSubmode`, `PickerTarget`, `chat_entries`, `rank_chats`, `cancel_file_picker`, `file_picker_return_focus`.
- `show_file_picker` starts a walk of the worktree's files, which this picker doesn't need.
- `PickerTarget::Chat` holds row indices, which shift; see the spec's implementation notes.

## Comments
