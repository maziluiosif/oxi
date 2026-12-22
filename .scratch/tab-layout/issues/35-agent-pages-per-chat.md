# 35: Each chat drives its own page

**What to build:** a chat's browser calls act on that chat's own page, in its own worktree. Agents stop navigating each other's pages, or yours.

**Blocked by:** 33 (Browser tabs replace the panel)

**Status:** resolved

**Spec:** `../spec.md`. User stories 145–147. "Browser pages" (Agents), "Opening rules". Decisions Q71, Q72, Q73.

**Code map:** `../code-map.md`, section: Browser.

- [x] Every browser call carries its chat's identity: from the built-in agent, and from Claude, Codex and other ACP agents through the MCP environment and the localhost bridge. It still names the chat once a new chat gets its session file.
- [x] A chat's current page is the one it last opened or switched to. Navigating without one opens a new page.
- [x] Any other tool without a current page returns an error that lists the worktree's open pages and says to switch to one or navigate.
- [x] `browser_tabs` lists only the chat's worktree, and can switch to any page there, including yours. Closing works only on pages the chat opened; otherwise the error says why.
- [x] If you close a chat's page, its next navigation opens a new one. Other tools get the error above.
- [x] A chat in a background worktree opens its page there, without switching worktree.
- [x] A new agent page comes to the front of the group the chat isn't in, when split and auto-open is on. Otherwise it is a background tab. It never takes keyboard focus and never covers the chat.
- [x] A popup from a page the chat is driving becomes the chat's current page and doesn't take focus.
- [x] The activity marker shows only on the page being worked in.
- [x] A call without a chat identity (an older MCP process) uses the active worktree's own current page. Headless without a running app keeps one page per chat identity in its own Chromium.
- [x] Tool descriptions and agent guidance explain the current page, switching and the close rule. The auto-open setting's text matches its new meaning.
- [x] Tests: two chats navigating at once stay apart; each no-page rule; the close rule; placement when split, not split and with auto-open off.

## Comments

- **What landed.** `src/browser/chat_identity.rs`: what a call says about its chat. `src/browser/agent_pages.rs`: each chat's current page, who opened which page, popups, the errors without a page. `tools.rs` runs every call in a `Scope` from there. `browser_tabs/placing.rs`: where agents' tabs go, and what the app tells the agents' side each frame (`tell_agents`). Tests: `browser_tabs/tests.rs`, `tools.rs`, `ipc.rs`, `tests/browser_mcp.rs`.
- **Tabs without a page** (a restart, a crash, a changed backend, a profile reset): an agent that switches to one ends in ticket 36's `OxiApp::wake_page(root, tab)` in `browser_tabs/pages.rs`, which starts the page in place, without showing the tab. The agent waits up to 20 s for the tab's `PageLink::Open`, or for `BrowserTab::error`. Such tabs are listed as `tab-N`, "not loaded yet"; an empty tab isn't listed.
- **The identity is untrusted.** It is the chat's session file and its worktree, as JSON in `OXI_BROWSER_CHAT` and in the bridge's `chat`. The app must have that chat in that worktree, and looks again on every call. A wrong, stale or unreadable one is an error, never "no chat". What this can't stop: a program running as the user that reads the bridge token and forges both parts correctly.
- **An unsaved chat's agent key** is now `mem:<run>:<chat id>`, not its row numbers, which could name another chat after rows move or a restart.
- **A call waits for the app's next frame** (at most 1 s, then the last answer counts), and up to 3 s for a chat the app doesn't list yet, such as one the background server just started. A server chat whose project isn't open in the app gets an error; its page used to open in the active worktree.
- **After the review:** the activity marker used to go 8 s after a call began, even while it ran. It now stays until 8 s after the page's last call ended, as popups always counted.
- **Chosen here:**
  - Closing the current page leaves the chat without one, even if it has others open. Only a popup leads back to the page that opened it.
  - A popup counts as the chat's if the chat worked in the opener within the last 8 s, as long as the marker shows. A later one is the user's.
  - While split, an agent's page stays in the background if the user is typing in the other group or has a web page in front there. Coming to the front would take what they type in away.
  - A chat's popup stays behind the page that opened it if that is the focused tab.
  - `browser_navigate` with back, forward or reload needs a current page.
  - Headless, chats in one worktree see each other's pages in `browser_tabs`, as in the app.
- **Not checked in the real app:** native WebViews, and live Claude and Codex sessions. The checks are in [`browser-checks.md`](../browser-checks.md). The MCP process and the bridge are tested with a stand-in GUI.
