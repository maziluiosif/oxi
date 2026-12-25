# 04: Files dropped on a chat's pane go to that chat

**What to build:** Dragging a file over a chat's pane, on its composer or its transcript, lights up that chat's composer. Dropping it attaches the file to that chat and focuses it.

**Blocked by:** 03

**Status:** ready-for-agent

**Spec:** `../spec.md`: Implementation Decisions, "Files, Send to all, sizes". User stories 32–35. Decision Q11.

- [ ] A file dropped on another chat's composer, or on its transcript, is attached to that chat, which gets the focus. The other chats' drafts don't change.
- [ ] While dragging, only the composer that will take the file lights up.
- [ ] The limits on images and size are those of the chat that gets the file.
- [ ] A drop on an editor, or anywhere else, works as before.
