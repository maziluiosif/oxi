# 02: The composer can be drawn for any chat

**What to build:** Groundwork; nothing visible changes yet. The composer's drawing code is told which chat to draw and reads everything from that chat: text, attachments, tray, queue, tasks, status, modes, agent and model. An unfocused chat's agent and model come from its own saved configuration, not from the selection in the settings.

**Blocked by:** 01

**Status:** ready-for-agent

**Spec:** `../spec.md`: Implementation Decisions, "Drawing". User stories 2–10, 25. Decisions Q2, Q7.

- [ ] Drawing the composer of an unfocused chat shows that chat's draft, attachments, agent, model, modes, status, queue, tasks and notices.
- [ ] No chat is made current temporarily to draw it.
- [ ] A chat not opened since launch shows the agent and model it will run with.
- [ ] Drawing an unfocused chat's composer starts no agent, saves no setting and writes no chat file.
- [ ] Widget ids depend on the chat, not on the focus, and two composers in one window don't clash. "Is the composer focused" means the current chat's.
- [ ] Tests draw an unfocused chat's composer. The current chat's composer looks and works as before.
