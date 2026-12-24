# 01: The shared find bar, used by the chat

**What to build:** one find bar component, and the chat's find moved onto it.

**Blocked by:** none

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "The bar", "Count and errors", "Keys", "What is remembered". Decisions Q2, Q5, Q7, Q8, Q9.

## Acceptance

- [ ] The bar is in `src/ui/`, knows nothing about chats, files or terminals, and supports an optional replace row and a list of option toggles.
- [ ] The chat uses it with the tool outputs toggle inside the field. The other options come in 04.
- [ ] It shrinks in the spec's steps as the pane narrows, and never draws outside its pane.
- [ ] ⌘G / ⇧⌘G (Ctrl+G / Ctrl+Shift+G) step through the chat's matches while its bar is open.
- [ ] Closing and reopening brings back the chat's last query and option, with the query selected. Another chat has its own.
- [ ] Opening a chat from a History result still shows the match.
- [ ] Enter and Esc in the bar don't answer an approval card, also one in the group beside it.
- [ ] The chat's old bar code is gone.

## Notes

- `ChatFind` is dropped on close today (`close_chat_find` sets `find = None`), so "open" needs its own flag. `chat_find_open`, `prompt_clearance` and the Escape handling in `eframe_app.rs` read it.
- A closed bar must cost nothing per frame: no matching, no tint.
