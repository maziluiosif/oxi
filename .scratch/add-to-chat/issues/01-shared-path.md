# 01: One path from content to a chat

**What to build:** the editor and the terminal panel add content through one shared module, to the current chat for now. With no chat open, a new one is created.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. Sections "Naming", "After choosing", "Limits". Decisions Q2, Q4, Q5.

## Acceptance

- [x] First, a test for the suspected loss: with no chat tab in the worktree, add an editor selection. Record under Comments whether the attachment ends up out of sight.
- [x] One module takes captured content (text attachments, an image with its describing text, or a file or folder) and adds it to a chat's draft. The editor and the terminal panel no longer touch `pending_texts` for this themselves.
- [x] With no chat open, a new chat is created and gets the content.
- [x] The chat comes forward with its composer focused, and its existing draft and attachments stay.
- [x] Image count and size are checked. A refused image leaves nothing behind and shows a notice.
- [x] Every "Send … to chat" label in the terminal panel (header button, hovers, tab menu, pane menu) says "Add to Chat" or "Add Selection to Chat".
- [x] Adding while "Send to both" is on reaches one chat only.

## Notes

- Today's code: `add_editor_selection_to_chat` (`src/app/selection_to_chat.rs`), `send_terminal_to_chat` and `send_to_chat_button` (`src/app/terminal_panel.rs`), `reveal_chat_view` (`src/app/mod.rs`).
- `attach_image_bytes` and `insert_mention` (`src/app/attachments.rs`) already hold the image checks and the mention format.
- `new_chat` reuses the landing view's blank chat; `current_chat_key()` is `None` when no chat is open.

## Comments

### The suspected loss: confirmed

With every chat tab closed and a file in front, "Add Selection to Chat" put the attachment in the composer, which was not drawn: nothing seemed to happen. The composer then belonged to the last closed chat, so opening a new chat moved the attachment into that archived chat's draft, and the new chat got nothing. `with_no_chat_open_an_editor_selection_goes_to_a_new_chat_in_front` failed on this and passes now.

### The interface (`src/app/add_to_chat.rs`)

A surface captures its content when the action is triggered, then makes one call:

```rust
app.add_to_chat(ctx, content); // content: Result<ChatContent, String>
```

- `ChatContent::Text(ChatText { name, text })`: a text attachment. `ChatText::fenced(name, lang, text)` puts the text in a code fence.
- `ChatContent::Image { name, bytes, about }`: an image and, optionally, the `ChatText` that describes it. `name` is what a refusal calls the image ("The screenshot is too large …"). A refused image drops `about` too.
- `ChatContent::Path(path)`: a file or folder, added as `@path`. The path is relative to the worktree's root, with `/` separators and no spaces. Adding it again changes nothing.
- `Err(why)`: there is nothing to add, or it can't be captured. `why` is shown as an error toast and no chat changes. It is not a composer notice, because the surface often covers the composer.

The caller doesn't attach, reveal, focus or check limits. A refusal by the chosen chat (8 images, 6 MB) is a notice in that chat's composer.

### For later tickets

- **02:** the picker goes between the two halves. `add_to_chat` rejects `Err` and "no project open", then picks a `ChatTarget`: `Open(ChatRef)` for the current chat, else `New`. `add_to_chosen_chat(ctx, target, content)` does the rest. Open the picker where the target is picked, and hold the `ChatContent` until then. A `ChatRef` that no longer resolves adds nothing and shows a toast; nothing can trigger that yet, so it is not tested.
- **02:** if the current chat is a view-only worker chat, it still gets the content, as before. The spec never lists those.
- **03, 06:** `Path` and `Image` have no caller outside tests yet, so each carries an `expect(dead_code)`. The build asks for its removal once something constructs the variant. For 03, `attach_path` still attaches directly; it needs splitting into a capture step.
- **04:** `terminal_content(term, title)` and `add_to_chat_label(selected)` in `terminal_panel.rs` are ready to share; they are private for now.
- **07:** `ChatText::fenced` always uses three backticks, as the editor and the panel did. Making the fence longer than any run of backticks in the text belongs there, and fixes every surface at once.

### Surprises

- Pressing an item in a terminal's context menu cleared the terminal's selection first, so the panel's "Send selection to chat" didn't add the selection. Fixed in `TerminalSession::handle_mouse` (`src/terminal.rs`): a press on something over the terminal no longer touches the selection. "Copy selection" there and "Copy" in terminal tabs go through the same code.
- A subagent's transcript covers its chat's composer. Adding to that chat now closes the transcript.
- With "Send to both" on, only one chat's draft gets the content. Sending that draft still sends it to both chats, attachments included.
- With no project open, a toast says to open a folder.

### Not covered

- The header button keeps its paper-plane icon, which still suggests sending. Only the labels were in this ticket.
- The terminal tests run on Unix only. The hover texts have no test.

### Fixed after review

- The module is `src/app/add_to_chat.rs`; it was `selection_to_chat.rs`. `add_to_chat_label`, the action's two names, is there too.
- `ChatText::fenced` returns a `Result`: it refuses more than 512 KB, so no surface can leave the limit out (see 07).
- `texts`, `output` and `press_shortcut` in `add_to_chat::tests` replace the copies the surfaces' tests had.
