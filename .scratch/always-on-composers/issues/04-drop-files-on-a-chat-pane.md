# 04: Files dropped on a chat's pane go to that chat

**What to build:** Dragging a file over a chat's pane, on its composer or its transcript, lights up that chat's composer. Dropping it attaches the file to that chat and focuses it.

**Blocked by:** 03

**Status:** resolved

**Spec:** `../spec.md`: Implementation Decisions, "Files, Send to all, sizes". User stories 32–35. Decision Q11.

- [x] A file dropped on another chat's composer, or on its transcript, is attached to that chat, which gets the focus. The other chats' drafts don't change.
- [x] While dragging, only the composer that will take the file lights up.
- [x] The limits on images and size are those of the chat that gets the file.
- [x] A drop on an editor, or anywhere else, works as before.

## Comments

- The whole pane takes the drop, its tab strip included. The chat becomes the current one first, so the limits and the notice about a refused file are its own.
- An image dropped without a file (from a browser, say) follows the same rule.
- In a pane too small for its composer, only the visible part lights up.
- Without a pointer position (some Windows and Linux drags) the current chat takes the files, as before.
