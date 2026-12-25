# 05: "Send to all" shows in every composer it reaches

**What to build:** The "Send to both / all" switch shows in every composer it reaches and is one switch. A prompt sent from any of them goes to each chat once and leaves the other drafts alone. Until this lands, only the current chat's composer shows it, as before.

**Blocked by:** 03

**Status:** ready-for-agent

**Spec:** `../spec.md`: Implementation Decisions, "Files, Send to all, sizes". User stories 36–39. Decision Q5.

- [ ] The switch shows in every composer it reaches; turning it on in one shows it on in all.
- [ ] A prompt sent from any of those composers reaches every chat once. Drafts in the other chats stay as they were.
- [ ] The rules for a narrow composer apply to each composer separately, and a prompt goes to all only if the composer it is sent from shows the switch.
