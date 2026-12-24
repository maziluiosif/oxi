# 04: Regex, case and whole word in the chat

**What to build:** the chat's find gets the options the editor and terminal have.

**Blocked by:** 01, 03 (which moves the matching engine)

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "Chat", "Options". Decisions Q4, Q6, Q11.

## Acceptance

- [ ] The three options work on the Markdown source, one text block at a time, together with the tool outputs toggle.
- [ ] Spaces at either end of the query count.
- [ ] An invalid regex shows the error and matches nothing.
- [ ] Opening a chat from a History result turns the options off.
- [ ] A match is still a whole message, tinted as before. Reasoning stays out of the search.
- [ ] The pattern is compiled once per search, not once per block.

## Notes

- `matching_units` and `unit_matches` in `src/app/conversation/find.rs`. The match cache must also depend on the options.
- Only whether a block matches is needed, so stop at its first match.
