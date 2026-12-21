# 26: Archived chats continued while oxi was closed or on a remote

**What to build:** a chat I archived here comes back as a tab when another client continued it, even if that happened while oxi was closed, or if the chat lives in a remote worktree. Today this only works for local chats, and only for messages added while oxi is running.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 84, 22. Decisions Q55, Q61.

**Code map:** `../code-map.md`

- [ ] A local chat archived here, then sent a new user message by another client while oxi is closed, has a tab again after oxi starts and its worktree's chat list loads. The tab is at the end of the active group.
- [ ] The same works for an archived chat in a remote worktree, both while oxi runs and across a restart.
- [ ] A rename, a header rewrite, a late reply or a late turn record never brings a chat back, including across a restart.
- [ ] A chat nobody continued stays archived across restarts.
- [ ] Chats archived before this change have no saved starting point. They stay archived at the first start and are tracked from then on.
- [ ] A session file's end is read only when its modification time changed. File and remote reads stay off the UI thread.
- [ ] An unreachable remote changes nothing: its chats stay archived and its tabs stay until it answers.

## Comments

- Follow-up from the code review of tickets 01–25. Ticket 10 recorded the gap: what the app last saw of an archived chat (its modification time and last bytes) is kept in memory only, so the first look after a start has nothing to compare with, and remote worktrees are not checked.
