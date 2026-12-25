# 02: The composer can be drawn for any chat

**What to build:** Groundwork; nothing visible changes yet. The composer's drawing code is told which chat to draw and reads everything from that chat: text, attachments, tray, queue, tasks, status, modes, agent and model. An unfocused chat's agent and model come from its own saved configuration, not from the selection in the settings.

**Blocked by:** 01

**Status:** resolved

**Spec:** `../spec.md`: Implementation Decisions, "Drawing". User stories 2–10, 25. Decisions Q2, Q7.

- [x] Drawing the composer of an unfocused chat shows that chat's draft, attachments, agent, model, modes, status, queue, tasks and notices.
- [x] No chat is made current temporarily to draw it.
- [x] A chat not opened since launch shows the agent and model it will run with.
- [x] Drawing an unfocused chat's composer starts no agent, saves no setting and writes no chat file.
- [x] Widget ids depend on the chat, not on the focus, and two composers in one window don't clash. "Is the composer focused" means the current chat's.
- [x] Tests draw an unfocused chat's composer. The current chat's composer looks and works as before.

## Comments

- The composer and everything in it take the chat's row. The agent, model and effort of a chat that isn't current come from its own configuration, worked out without saving it.
- A send can move rows (`/new`), so drawing looks the chat up again by its identity after anything that can send.
- Buttons in the composer of a chat that isn't current make it the current one first, then act. A press in its pane will already have done so (ticket 03); this covers screen readers, which press buttons without a pointer.
- The composer's own ids come from the chat. The keyboard used to stay in the composer across a chat switch because every chat's field had the same id. It now moves to the new current chat's field when the old one had it.
- Notices about a chat's own message go to that chat's composer, also when it isn't current. A background send no longer reports in whichever chat is current.
- A chat never opened since launch shows the plan mode it starts in. A prompt sent to it from elsewhere ("Send to both") now really uses that mode; before, it ignored it.
- `/image` sent for another chat cleared the current chat's draft; it now clears its own.
