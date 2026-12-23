# 02: Choose the chat

**What to build:** every Add to Chat opens a palette-style picker of the worktree's chats, with a "New Chat" row, and adds to the one chosen.

**Blocked by:** 01

**Status:** resolved

**Spec:** `../spec.md`. Sections "Choosing the chat", "Capture". Decisions Q3, Q8, Q9, Q10.

## Acceptance

- [x] The picker lists the current chat (preselected), "New Chat", then the worktree's other open chats, most recent first.
- [x] Typing filters by title and brings in archived chats, marked as archived. "New Chat" stays available.
- [x] Chats of other worktrees, worker chats and view-only chats are never listed.
- [x] The current chat is listed even when it is new and empty.
- [x] Enter or a click adds to that chat and brings it forward. An archived chat's tab reopens.
- [x] Esc or a click outside adds nothing, drops the content, and returns focus to where it was: editor, terminal tab or terminal panel.
- [x] With no chat open there is no picker.
- [x] The content is what it was when the action was triggered. Test: change the selection or the buffer while the picker is open.
- [x] A chat that goes away while the picker is open can't receive the content, and no other chat gets it by mistake.
- [x] `#` (⌘⇧O) behaves as before. Backspace on an empty query does not turn this picker into the file picker.
- [x] Unit tests for the order and the filter.

## Notes

- `src/app/file_explorer/file_picker.rs`: `PickerSubmode`, `PickerTarget`, `chat_entries`, `rank_chats`, `cancel_file_picker`, `file_picker_return_focus`.
- `show_file_picker` starts a walk of the worktree's files, which this picker doesn't need.
- `PickerTarget::Chat` holds row indices, which shift; see the spec's implementation notes.

## Comments

### What landed

- `add_to_chat(ctx, content)` keeps its signature. It now opens the picker, or creates a new chat when none is open. The surfaces' calls didn't change.
- `src/app/add_to_chat.rs` owns the request (`AddingToChat`), the list and its order (`rank_choices`), and what happens after a choice (`finish_adding_to_chat`). The picker (`file_picker.rs`) only draws the rows, as a sub-picker of its own. It walks no files.
- The content, the worktree and the list are held as they were when the action was triggered. Each row names its chat by `ChatRef`, so rows that shift don't matter. If another worktree comes forward meanwhile, the content still goes to the chat picked, in its own worktree.
- Picker rows now tell screen readers (and tests) their name, mark and whether they are selected. This applies to every mode of the picker.

### For later tickets

- **Tests:** `crate::app::add_to_chat::tests` has helpers for a `Harness<'_, OxiApp>`:
  - `confirm_chat(&mut window)`: Enter on the preselected chat. It fails if no picker is open.
  - `choose_chat(&mut window, "Two")`: a click on a row, by its `picker_rows` label.
  - `search_chats(&mut window, "old")`, `picker_rows(&window)`, `selected_row(&window)`. A row's label includes its mark: `"One, Current"`, `"Old, Archived"`.
  - `Folder`, `app`, `close_chats`, `window`, `attached`, `composer_focused`: a worktree on disk with chats One (current) and Two, and its window.
  - A harness of your own has to call `app.render_file_picker(ui.ctx())` after the views. The ones in `browser_tabs/tests.rs` and `terminal_tabs/tests.rs` don't yet.
- **03, 04, 06, 07:** nothing to do for focus when the user cancels. It goes back to the widget that had it, else to the view in front. Only the terminal panel is special, as it is never the view in front: it calls `add_to_chat_from` with `FocusBack::TerminalPanel`.
- **05, 08:** if a picker is already open when `add_to_chat` is called, the chat picker replaces it and returns focus to what had it before the first one.
- **06, 07:** the picker shows in the next frame that is drawn. Request a repaint if the content comes from a background task.

### Surprises

- egui takes focus away when the button goes up, not when it goes down, while the picker closes on the press. Focus is therefore given back once the button is up (`focus_after_press`).
- Any click over the empty part below a short file moves the editor's caret to the end of the file, even a click on a menu item or a picker row above it (`clicked_blank_tail` in `editor_body.rs`). So cancelling after the editor's menu returns the focus but can lose the selection. This was there before and is not fixed here. With the shortcut the selection stays.

### Not covered

- Another blank "New chat" that is open in a tab is listed like any open chat, next to the "New Chat" row.

### Fixed after review

- In a remote worktree whose chat list was still loading, the list's arrival put the saved chat in front, and what was just added to the new chat with it. A new chat with a draft now stays in front, in a tab of its own (`apply_remote_list` in `src/app/remote.rs`). This holds for typed text too.
- If the picker is open when that list arrives, and the blank new chat it offers as "Current" goes, choosing it says that the chat is gone. Nothing is added.
