# 35: Each chat drives its own page

**What to build:** a chat's browser calls act on that chat's own page, in its own worktree. Agents stop navigating each other's pages, or yours.

**Blocked by:** 33 (Browser tabs replace the panel)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 145–147. "Browser pages" (Agents), "Opening rules". Decisions Q71, Q72, Q73.

**Code map:** `../code-map.md`, section: Browser.

- [ ] Every browser call carries its chat's identity: from the built-in agent, and from Claude, Codex and other ACP agents through the MCP environment and the localhost bridge. It still names the chat once a new chat gets its session file.
- [ ] A chat's current page is the one it last opened or switched to. Navigating without one opens a new page.
- [ ] Any other tool without a current page returns an error that lists the worktree's open pages and says to switch to one or navigate.
- [ ] `browser_tabs` lists only the chat's worktree, and can switch to any page there, including yours. Closing works only on pages the chat opened; otherwise the error says why.
- [ ] If you close a chat's page, its next navigation opens a new one. Other tools get the error above.
- [ ] A chat in a background worktree opens its page there, without switching worktree.
- [ ] A new agent page comes to the front of the group the chat isn't in, when split and auto-open is on. Otherwise it is a background tab. It never takes keyboard focus and never covers the chat.
- [ ] A popup from a page the chat is driving becomes the chat's current page and doesn't take focus.
- [ ] The activity marker shows only on the page being worked in.
- [ ] A call without a chat identity (an older MCP process) uses the active worktree's own current page. Headless without a running app keeps one page per chat identity in its own Chromium.
- [ ] Tool descriptions and agent guidance explain the current page, switching and the close rule. The auto-open setting's text matches its new meaning.
- [ ] Tests: two chats navigating at once stay apart; each no-page rule; the close rule; placement when split, not split and with auto-open off.
