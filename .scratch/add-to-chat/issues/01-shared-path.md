# 01: One path from content to a chat

**What to build:** the editor and the terminal panel add content through one shared module, to the current chat for now. With no chat open, a new one is created.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "Naming", "After choosing", "Limits". Decisions Q2, Q4, Q5.

## Acceptance

- [ ] First, a test for the suspected loss: with no chat tab in the worktree, add an editor selection. Record under Comments whether the attachment ends up out of sight.
- [ ] One module takes captured content (text attachments, an image with its describing text, or a file or folder) and adds it to a chat's draft. The editor and the terminal panel no longer touch `pending_texts` for this themselves.
- [ ] With no chat open, a new chat is created and gets the content.
- [ ] The chat comes forward with its composer focused, and its existing draft and attachments stay.
- [ ] Image count and size are checked. A refused image leaves nothing behind and shows a notice.
- [ ] Every "Send … to chat" label in the terminal panel (header button, hovers, tab menu, pane menu) says "Add to Chat" or "Add Selection to Chat".
- [ ] Adding while "Send to both" is on reaches one chat only.

## Notes

- Today's code: `add_editor_selection_to_chat` (`src/app/selection_to_chat.rs`), `send_terminal_to_chat` and `send_to_chat_button` (`src/app/terminal_panel.rs`), `reveal_chat_view` (`src/app/mod.rs`).
- `attach_image_bytes` and `insert_mention` (`src/app/attachments.rs`) already hold the image checks and the mention format.
- `new_chat` reuses the landing view's blank chat; `current_chat_key()` is `None` when no chat is open.

## Comments
