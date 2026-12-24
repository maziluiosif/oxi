# 01: The shared find bar, used by the chat

**What to build:** one find bar component, and the chat's find moved onto it.

**Blocked by:** none

**Status:** resolved

**Spec:** `../spec.md`. Sections "The bar", "Count and errors", "Keys", "What is remembered". Decisions Q2, Q5, Q7, Q8, Q9.

## Acceptance

- [x] The bar is in `src/ui/`, knows nothing about chats, files or terminals, and supports an optional replace row and a list of option toggles.
- [x] The chat uses it with the tool outputs toggle inside the field. The other options come in 04.
- [x] It shrinks in the spec's steps as the pane narrows, and never draws outside its pane.
- [x] ⌘G / ⇧⌘G (Ctrl+G / Ctrl+Shift+G) step through the chat's matches while its bar is open.
- [x] Closing and reopening brings back the chat's last query and option, with the query selected. Another chat has its own.
- [x] Opening a chat from a History result still shows the match.
- [x] Enter and Esc in the bar don't answer an approval card, also one in the group beside it.
- [x] The chat's old bar code is gone.

## Notes

- `ChatFind` is dropped on close today (`close_chat_find` sets `find = None`), so "open" needs its own flag. `chat_find_open`, `prompt_clearance` and the Escape handling in `eframe_app.rs` read it.
- A closed bar must cost nothing per frame: no matching, no tint.

## Comments

The bar is `src/ui/find_bar.rs`: `FindBar` draws and reports what the user did, `FindBarState` holds what the surface keeps between frames. The chat's side is `src/app/conversation/find.rs`. The replace row, the shared options with their shortcuts, the folded options' menu, "Invalid pattern" and the bottom right place are built and tested on a stand-in surface. The chat uses none of them yet.

Choices:

- The bar is at the top right of the chat's pane, not of its text column.
- The bar needs 32 px of room for the text. The chat's pane must be about 190 px wide for that; in a narrower one the bar isn't drawn.
- A single option never folds: the menu's button would take the same room. So the chat's toggle stays in the field until 04 adds the others.
- Where the replace row doesn't fit the pane's height, the bar shows the first row only.
- Opening the bar scrolls nothing and stays at the last match. The first new query or step scrolls.
- F3 and Shift+F3 step too, as in the editor. "Find Next" and "Find Previous" in the command palette work for the chat.
- A click on a bar brings the focus to the group it is over.
- With the options' menu open, Escape closes the menu first. With a chat and a file beside it both searched, Escape closes the bar of the group in focus.

Gap: the app can't read the transcript's selection, so ⌘F in the chat always brings back the last query (the spec's default).

Tests: `a_terminals_scroll_bar_goes_through_its_scrollback` failed now and then, also before this ticket, because other tests save an open right sidebar in the settings it loads. It closes the sidebar now.

Changed by the review:

- A bar that isn't drawn takes no keys and doesn't stop the chat from following a reply (`src/app/find_escape.rs`). If the pane in focus is too narrow for its bar, Escape closes the search once nothing that shows wants the key.
- For a match too far up to scroll clear, the bar goes to the bottom right, above the composer. In a group without the composer it leaves the same room, so a click there doesn't move the bar.
- Enter in the frame that changes the query searches first, then steps.
