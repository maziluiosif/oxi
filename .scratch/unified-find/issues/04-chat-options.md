# 04: Regex, case and whole word in the chat

**What to build:** the chat's find gets the options the editor and terminal have.

**Blocked by:** 01, 03 (which moves the matching engine)

**Status:** resolved

**Spec:** `../spec.md`. Sections "Chat", "Options". Decisions Q4, Q6, Q11.

## Acceptance

- [x] The three options work on the Markdown source, one text block at a time, together with the tool outputs toggle.
- [x] Spaces at either end of the query count.
- [x] An invalid regex shows the error and matches nothing.
- [x] Opening a chat from a History result turns the options off.
- [x] A match is still a whole message, tinted as before. Reasoning stays out of the search.
- [x] The pattern is compiled once per search, not once per block.

## Notes

- `matching_units` and `unit_matches` in `src/app/conversation/find.rs`. The match cache must also depend on the options.
- Only whether a block matches is needed, so stop at its first match.

## Comments

The chat's search is still `src/app/conversation/find.rs`. `Search` holds the query, the options, the compiled pattern and what matched. The pattern is compiled again only when the query or an option changes, not when a reply streams in.

Choices:

- The transcript already marks the matched words in the text it draws, in every message in view. The spec doesn't know about that: it lists it as out of scope. The marks had a case-insensitive search of their own, so they would have shown words that the options leave out. They use the search's pattern now, and nothing more was added (`set_text_highlight` in `src/theme/format.rs`).
- History passes the text as typed, without the spaces around it, instead of in lowercase. The engine doesn't find "İ" by its lowercase, and with "Case sensitive" switched on later the lowercase would find nothing.
- An invalid pattern is reported in a chat without messages too.
- In a chat narrower than about 385 px the options are now in the menu, since there are four of them. Escape closes the menu first.

Speed, for 10 MB of text without a match (release build): "needle" took 7.1 ms and takes 1.0 ms, "testing" 7.5 and 5.4 ms. A regular expression like `[a-z]+\s+\d{9}` takes about 15 ms. As before, a chat is searched again whenever its last message grows.

Gaps:

- The marks are found in the drawn text, the matches in the Markdown source. So `\*\*bold` matches a message and marks nothing in it, and `^word` can mark text that starts a line only as drawn. A plain query across bold text had the same gap before.
- "i" no longer finds "İ", as in the editor and the terminal.

Changed by the review: ⌥⌘C switches "Case sensitive" on macOS. The window reports it as Copy, without the key, so it copied the selected query instead. This goes for all three bars.
