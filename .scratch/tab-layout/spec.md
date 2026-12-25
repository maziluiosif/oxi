# Spec: Tabbed workspace layout (projects / worktrees / chats)

Status: ready-for-agent

This spec is the single source of truth for the design.
- The **Decision log** (under Implementation Decisions) records why each decision was made. An implementation must not reopen those decisions silently.
- Items marked *(default)* were filled in by the spec author and not discussed with the maintainer. They may change during implementation. Record any change here.
- `code-map.md` in this folder lists where each part touches the code today. The tickets in `issues/` point to its sections by heading instead of copying file paths. Refresh it when the code moves; delete it when the last ticket closes.
- The work is split into tickets under `issues/`. 01–25 are numbered in dependency order; 26–30 are follow-ups, of which 26 is still open. 31–36 (browser tabs) were added later.
- The bottom terminal panel, which this spec first kept, is gone: terminal tabs replace it. `../terminal-tabs-only/spec.md` replaces Q11, Q20 and user story 97.
- `../flexible-splits/spec.md` replaces the two-group limit: Q5, Q17, Q23, user stories 61, 62, 66, 69, 70 and 71, and the 640 px rule. It refines Q24/Q45, Q67 and Q73. Until its tickets close, the code still follows this spec there.
- `../search-tab/spec.md` made Search its own right sidebar tab: it replaced user story 27 and the Explorer part of Q10, which now say what the code does.

## Problem Statement

oxi users run several agents across several projects and git worktrees at once, and the current layout gets in the way.

- The left sidebar does too much. It switches between Chats, Explorer and Search modes, and chat History is another mode of the same project tree. Users can't see their chats and their files at the same time.
- The centre shows one chat at a time. Files open in a separate editor tab strip that starts with a "Chat" pill. Diffs are either a mode of the file tab or a single pseudo-tab that each new diff overwrites. A chat, a file and a diff can't be kept open side by side as equals.
- Switching worktree throws away every open editor tab, and the switch is refused while any file has unsaved changes. A user who moves between worktrees rebuilds their context each time.
- The sidebar lists every chat ever created, so the chats a user is actually working on get buried. There is no clear "I'm done with this" action short of deleting.
- Chat status lives in memory only. After a restart, users can't tell which chats failed, which finished, and which they haven't looked at yet. Status doesn't roll up, so users can't tell at a glance which worktree needs attention.
- Nothing survives a restart: not open files, not unsaved edits, not terminal output.

## Solution

oxi adopts a layout modelled on Orca:

- **The left sidebar is a navigator** and nothing else: Project → Worktree → Chat. Under each worktree it lists exactly that worktree's open chat tabs.
- **The right sidebar has four tabs:**
  - **Explorer**: the file tree
  - **Search**: Find in Files and Find References
  - **Source Control**: Changes, Branches, Git History, Compare
  - **History**: every chat, including archived ones
- **The centre is a tab area.** It mixes chats, files, diffs, commit diffs, terminals and the scratchpad, in up to two side-by-side groups.
- **Every worktree has its own tab set.** Switching worktree restores that worktree's tabs, groups and active tab. Switching is always allowed, and unsaved buffers stay with their worktree.
- **A chat tab is an active chat.** Closing it stops the agent and archives the chat. History or ⌘⇧T brings it back.
- **Chats get Orca's status vocabulary:** Working, NeedsYou, Monitoring, Failed, Stopped, Done, Idle. Status and an unseen flag persist across restarts and roll up to worktree and project rows.
- **Tabs, unsaved buffers and terminal scrollback survive restarts.**

## User Stories

### Navigating projects, worktrees and chats

1. As an oxi user, I want the left sidebar to show only projects, worktrees and chats, so that navigation is not mixed with file browsing or search.
2. As an oxi user, I want every project to show its main checkout as a worktree row, so that the tree is uniform and keyboard stepping is predictable.
3. As an oxi user, I want the main checkout row labelled with its branch and a "main" badge (or the folder name for a non-git project), so that I can tell it apart from linked worktrees.
4. As an oxi user, I want the chat rows under a worktree to be exactly that worktree's chat tabs, in tab order, so that the sidebar and the tab strip never disagree.
5. As an oxi user, I want group A's chat tabs listed before group B's when the view is split, so that the sidebar order is stable.
6. As an oxi user, I want archived chats never to appear in the left sidebar, so that it shows only what I'm working on.
7. As an oxi user, I want orchestrator workers and delegated tasks to stay out of the sidebar and keep appearing above the lead's composer, so that the lead chat owns their presentation.
8. As an oxi user, I want hidden worker worktrees to stay hidden, so that orchestration doesn't clutter my project list.
9. As an oxi user, I want clicking a chat row to switch to its worktree and focus its tab, so that one click takes me to the conversation.
10. As an oxi user, I want clicking a worktree row to switch to that worktree and restore its active tab, so that I return to where I left off.
11. As an oxi user, I want clicking a project row to fold or unfold it, so that I can hide projects I'm not using.
12. As an oxi user, I want the chat row's hover button to be ✕ (close, which archives), so that it matches the tab's close button and can be undone.
13. As an oxi user, I want a pinned chat's row to show a pin glyph instead of ✕, so that the sidebar is no back door around pinning.
14. As an oxi user, I want Delete only in the chat row's context menu, with a confirmation, so that permanent deletion is never one accidental click away.
15. As an oxi user, I want the chat row's context menu to keep Open in split view, Rename and Export as Markdown, so that I lose no existing actions.
16. As an oxi user, I want the Inbox to keep listing needs-you and working chats from worktrees other than the current one, so that I notice agents waiting elsewhere.
17. As an oxi user, I want pinned projects, "Show N more…" stepping and the sort modes kept, so that my sidebar habits still work.
18. As an oxi user, I want a new **Smart** sort that ranks projects and worktrees by needs-you, then unseen failures, then working or monitoring, then done-unseen, then last activity, so that whatever needs attention rises to the top.
19. As an oxi user, I want ⌥⌘→/← (Ctrl+PageDown/PageUp off Mac) to step through sidebar rows and focus the matching tab, switching worktree if needed, so that I can move between chats from the keyboard.
20. As an oxi user, I want ⌘⇧O to jump to any non-archived chat in any worktree, so that I can reach a chat by name.
21. As an oxi user, I want the general chat to be an ordinary project with just its main row, so that it behaves like everything else.
22. As an oxi user, I want remote (`ssh://`) roots to appear and behave like local ones, so that remote work isn't second-class.

### Right sidebar

23. As an oxi user, I want a right sidebar with Explorer, Search, Source Control and History tabs, so that files, git and chat history sit next to my work instead of replacing it.
24. As an oxi user, I want the right sidebar's open state, width and selected tab remembered globally, so that it stays the way I set it.
25. As an oxi user, I want the right sidebar to open on Explorer on my first launch after the upgrade, so that I discover where files and git moved.
26. As an oxi user, I want the right sidebar's content to follow the active worktree, so that Explorer and Source Control always show the worktree I'm in.
27. As an oxi user, I want Search as its own tab right after Explorer, with Find in Files and Find References results in it, so that I can see it exists and reach it in one click. *(Replaced the Files | Search toggle in Explorer: `../search-tab/`.)*
28. As an oxi user, I want a single click on a file in Explorer to open a preview tab, a double click a permanent tab, and an ⌥-click the file in the other group, so that browsing doesn't flood my tab strip.
29. As an oxi user, I want clicking a staged change to open a Staged diff and an unstaged or untracked change to open a Working Tree diff, so that I see the change I clicked.
30. As an oxi user, I want clicking a commit in Git History to open a whole-commit diff tab, so that I can review a commit without losing my other tabs.
31. As an oxi user, I want the git log sub-tab renamed "Git History", so that it isn't confused with chat History.
32. As an oxi user, I want Source Control disabled with a notice for non-git roots, so that I know why it is empty.
33. As an oxi user, I want History to list every chat, including archived ones marked as archived, with project and period filters and a search field, so that I can find any past conversation. It starts on the current project and follows it until I pick another project or all of them.
34. As an oxi user, I want clicking an archived chat in History to unarchive it, switch to its own worktree and open it as a tab, so that resuming old work takes one click.
35. As an oxi user, I want clicking an active chat in History to focus its tab, so that History is also a way to navigate.
36. As an oxi user, I want Open, Delete and Export as Markdown in History's context menu, so that I can manage old chats there.
37. As an oxi user, I want History to list chats only from projects and worktrees still in oxi, so that every entry opens somewhere.
38. As an oxi user, I want ⌘⇧E to open History with its search focused, and ⌘⇧H to open History, so that chat search has a direct shortcut.
39. As an oxi user, I want the window's top-left and top-right corners to toggle the left and right sidebars, and focus mode to hide both, so that I can give the centre the whole window.

### Centre tabs

40. As an oxi user, I want chats, files, diffs, commit diffs, terminals and the scratchpad as tabs in one strip, so that I can keep everything I'm working on side by side.
41. As an oxi user, I want opening something that is already open to focus its existing tab, so that I never get duplicates in a worktree.
42. As an oxi user, I want a preview tab, shown in italics, that the next single-click open replaces, so that browsing files and diffs doesn't leave a trail of tabs.
43. As an oxi user, I want a preview tab to become permanent when I double-click it, edit it, pin it or drag it, so that a file I start working on stays open.
44. As an oxi user, I want chats never to open as previews, so that a conversation is never replaced by accident.
45. As an oxi user, I want a chat tab to show the provider icon, the status glyph and the title, bold when unseen, so that I can read the state of every chat from the strip.
46. As an oxi user, I want renaming a chat tab to rename the chat, so that there is one name to manage.
47. As an oxi user, I want a file tab to show a dirty dot, and to be struck through if the file is deleted while open, so that I know when the disk changed under me.
48. As an oxi user, I want diff tabs labelled `x.rs (Working Tree)`, `x.rs (Staged)`, `x.rs (vs main)`, `x.rs (turn)` or `x.rs (unsaved vs disk)`, and commit tabs labelled `Commit a1b2c3d`, so that I know what each diff compares.
49. As an oxi user, I want the working-tree side of a diff to stay editable, and a file tab and a Working Tree diff of the same file to share one document, so that an edit in either place is the same edit.
50. As an oxi user, I want deleted and binary files to show as a text diff inside a normal diff tab, so that every change opens the same way.
51. As an oxi user, I want the Markdown preview to be a toggle in the file tab's header, so that it isn't a separate pseudo-tab.
52. As an oxi user, I want pinned tabs to sit first, show a pin glyph and have no close button, so that I can protect the tabs I rely on.
53. As an oxi user, I want tab pinning to replace sidebar chat pinning, with my existing pinned chats becoming pinned tabs, so that there is one way to pin.
54. As an oxi user, I want the strip to scroll sideways on overflow and a "⌄" dropdown listing every tab, so that I can reach any tab when there are many.
55. As an oxi user, I want a "+" button with Chat, Terminal, Browser and New File, so that I choose what kind of tab to create.
56. As an oxi user, I want New File to create an untitled buffer that becomes a file tab when I save it, merging into an existing tab if that path is already open, so that I can draft before choosing a path.
57. As an oxi user, I want middle-click to close a tab (except a pinned one), so that closing is quick.
58. As an oxi user, I want a tab context menu with Close, Close Others, Close to the Right, Pin/Unpin, Split Right / Move to Other Group, Rename, Copy Path, Reveal in Explorer and Mark Read/Unread, so that every tab action is in one place.
59. As an oxi user, I want back/forward buttons at the right of the left sidebar's header that cover every tab kind, with one history across every worktree, so that I can retrace my steps across chats, files, diffs and projects (ticket 28).
60. As an oxi user, I want the scratchpad to stay one shared document that can be a tab in any worktree, so that my notes are the same everywhere.

### Splits

61. As an oxi user, I want up to two groups side by side, so that I can keep a chat next to a file, terminal or another chat. *(Replaced by `../flexible-splits/`.)*
62. As an oxi user, I want to split by "Split Right" or "Move to Other Group" in a tab's menu, by dragging a tab onto the right quarter of the centre, by ⌥-click in Explorer or Source Control, or by "New chat side by side", so that splitting is available wherever I am. *(Replaced by `../flexible-splits/`.)*
63. As an oxi user, I want "Open in split view" on chat rows of the current worktree only, so that a split never mixes worktrees.
64. As an oxi user, I want to drag tabs to reorder them within a strip and to move them to the other strip, so that I can arrange my work.
65. As an oxi user, I want closing or moving the last tab of a group to collapse the split, so that empty groups don't linger.
66. As an oxi user, I want "Merge groups" to move the second group's tabs to the end of the first, so that I can undo a split without losing tabs. *(Replaced by `../flexible-splits/`.)*
67. As an oxi user, I want a link clicked in a chat (a file reference, a turn-change card, an agent's "open file") to open in the other group when the view is split, moving the tab there if it is already open beside the chat, so that the chat stays visible next to what it points to.
68. As an oxi user, I want Go to Definition, Find References results and ⌘P to open in the current group, so that code navigation stays where I'm reading.
69. As an oxi user, I want "Send to both" when both groups' active tabs are chats I can send to (not view-only owned chats), so that I can still send one prompt to two agents. *(Replaced by `../flexible-splits/`.)*
70. As an oxi user, I want ⌘\ to move focus between groups, so that I can work in a split from the keyboard. *(Replaced by `../flexible-splits/`.)*
71. As an oxi user, I want the second group hidden (not removed) when the centre is narrower than 640 px, with ⌘\ toggling which group is shown and routing into the hidden group revealing it *(default)*, so that splits degrade on small windows. *(Replaced by `../flexible-splits/`.)*
72. As an oxi user, I want the split ratio remembered per worktree, so that each worktree keeps its arrangement.

### Closing, archiving and reopening

73. As an oxi user, I want closing a chat tab to stop the agent and archive the chat, so that the tab set means "what I'm working on".
74. As an oxi user, I want to be asked first when I close a chat that is Working, Monitoring (its background tools would be killed) or NeedsYou, so that I don't cancel work by accident.
75. As an oxi user, I want Close Others and Close to the Right to archive the chats they cover, skip pinned tabs, and ask once when any covered chat is busy or any file is unsaved, so that bulk closing is safe and not noisy.
76. As an oxi user, I want to be asked again, only about the new items, if something else became busy or unsaved while a close confirmation was open, so that I never confirm a loss I didn't see.
77. As an oxi user, I want closing a lead chat to also stop its running workers and delegated tasks, counted in the confirmation, so that no orphaned agent keeps running.
78. As an oxi user, I want closing a chat to keep its unsent composer text for when I reopen it, and closing a never-sent new chat to move any typed text to the stash, so that closing never loses what I typed.
79. As an oxi user, I want ⌘⇧T to unarchive and reopen my last closed chat at its previous position, and to reopen closed files and diffs, so that a mistaken close is undone in one key.
80. As an oxi user, I want ⌘W on a pinned tab to do nothing, so that pinned tabs are really protected.
81. As an oxi user, I want closing a file with unsaved changes to ask Save / Don't Save / Cancel, unless another tab still shows the same document, so that I never lose edits silently.
82. As an oxi user, I want closing a terminal tab to kill its shell, asking first if a program other than the shell is running, so that I don't kill a build by accident.
83. As an oxi user, I want sending a message to an archived chat (from any path) to unarchive it and open its tab, so that archived chats come back when I use them.
84. As an oxi user, I want a chat I archived here to come back as a tab when I continue it from another client, so that a conversation I'm working on elsewhere doesn't stay hidden on the desktop.
85. As an oxi user, I want deleting a chat that is open as a tab to stop it, close its tab and drop it from ⌘⇧T, so that a deleted chat leaves nothing behind.
86. As an oxi user, I want forking a chat to open the fork directly after the source tab, so that related chats sit together.

### Worktrees and switching

87. As an oxi user, I want switching worktree to always be allowed, with unsaved buffers kept in memory with their worktree, so that I never have to save or discard to move on.
88. As an oxi user, I want each worktree to remember its tabs, groups, split ratio and active tab, so that switching back restores my context exactly.
89. As an oxi user, I want a worktree with no tabs to show a landing view with New Chat, New Terminal, New Browser Tab, Open File and its recently archived chats, so that an empty worktree is a starting point, not a blank screen.
90. As an oxi user, I want creating a worktree to switch to it and open one chat tab, so that a new worktree is ready to work in.
91. As an oxi user, I want "New work tree chat side by side" to become "New work tree chat", which creates the worktree and switches to it, so that splits stay within one worktree.
92. As an oxi user, I want removing a worktree or project to warn me about its unsaved buffers, confirm stopping its running chats and terminals, and then delete its saved layout and side files, so that removal is clean and deliberate.
93. As an oxi user, I want a worktree whose folder vanished outside oxi to keep its layout until I remove it in oxi, so that a temporarily unmounted folder doesn't lose my tabs.

### Terminals

94. As an oxi user, I want terminal tabs, each running its own shell, so that a terminal can sit next to a chat or a file.
95. As an oxi user, I want ⌘T to open a terminal tab, so that a shell is one key away.
96. As an oxi user, I want background terminal tabs to keep running when I switch tab or worktree, so that long commands don't stop.
97. *Replaced by `../terminal-tabs-only/spec.md`: the bottom terminal panel is gone, and terminals are only tabs.* It was: As an oxi user, I want the bottom terminal panel to stay exactly as it is, alongside terminal tabs, so that my current terminal workflow still works.
98. As an oxi user, I want terminal tabs kept out of the left sidebar, so that it stays a chat navigator.
99. As an oxi user, I want Ctrl+T and Ctrl+W to go to the shell off Mac while a terminal has focus, so that shell shortcuts keep working.
100. As a Windows or Linux user, I want Ctrl+Shift+W to close the tab while a terminal has focus, so that I can still close a terminal tab from the keyboard.

### Browser tabs

136. As an oxi user, I want each web page to be its own tab in the strip, so that pages can be pinned, moved, split and closed like everything else, with no tabs inside a tab.
137. As an oxi user, I want "+" › Browser, ⌥⇧⌘B, the palette, a bare `/browser` and the landing view to open a new page with the address bar focused, so that a page is as quick to open as a chat or a terminal.
138. As an oxi user, I want `/browser <url>` and PDF links to open beside my chat while split, and other web links to keep going to my system browser, so that links behave predictably.
139. As an oxi user, I want a popup to open as a tab right after the page that opened it, so that I can see where it came from.
140. As an oxi user, I want one toolbar row per page (back, forward, reload, address, console and errors, screenshot, open in system browser), with the console showing only that page's messages, so that I can tell which page an error belongs to.
141. As an oxi user, I want pages to keep running while I look at another tab or worktree, so that a dev server page or a long upload isn't interrupted.
142. As an oxi user, I want ⌘⇧T to reopen a closed page at its last URL, and restored pages to load only when first shown, so that closing is safe and startup stays fast.
143. As an oxi user, I want a page in each group to be live at once, so that I can compare two pages side by side.
144. As an oxi user, I want oxi's tab shortcuts and ⌘\ to work while a page has focus, and every other key but the system's own to reach the page, so that clicking into a page never traps me.
145. As an oxi user running several agents, I want each chat to act on its own page, so that agents never navigate each other's pages or mine.
146. As an oxi user, I want an agent to be able to switch to a page I have open, but never to close it, so that "look at the page I have open" works safely.
147. As an oxi user, I want pages opened by agents never to take focus or cover the chat, and to show that an agent is working in them, so that I can keep typing and still follow along.

### Status, unseen and notifications

101. As an oxi user, I want each chat to show one status (NeedsYou, Working, Monitoring, Failed, Stopped, Done or Idle), with the first matching one winning, so that I always know what an agent is doing.
102. As an oxi user, I want a stopped turn shown as Stopped (grey), not Failed, so that my own cancellations don't look like errors.
103. As an oxi user, I want a chat's last outcome (Done, Failed or Stopped) kept across restarts, so that I can still see which chats failed after relaunching oxi.
104. As an oxi user, I want a turn left unfinished by a crash to show as Failed after restart, so that interrupted work is visible.
105. As an oxi user, I want save, rename and title errors not to mark a chat as Failed, so that the Failed status means the agent's work failed.
106. As an oxi user, I want a chat to become unseen (bold title) when it finishes, fails or starts needing me while I'm not looking at it, so that I know what to check.
107. As an oxi user, I want a chat to stop being unseen whenever its tab is visible and the window is focused (including the moment the window regains focus), and to toggle it by hand with Mark Read/Unread, so that unseen tracks what I've actually looked at.
108. As an oxi user, I want unseen kept across restarts, so that quitting doesn't hide what I haven't read.
109. As an oxi user, I want stopped chats and owned chats never to become unseen, so that unseen only flags things worth my attention.
110. As an oxi user, I want worktree rows and collapsed project rows to show the most urgent status among their chats (NeedsYou > Failed+unseen > Working > Monitoring > Done+unseen > Stopped or Failed seen > Idle), and to be bold if any chat is unseen, so that I can see which worktree needs me without opening it and a failure I've already looked at doesn't keep it red.
111. As an oxi user, I want the same glyphs on tabs, chat rows and roll-ups (amber spinner, activity icon, orange "?", red dot, grey dot, emerald dot), so that status reads the same everywhere.
112. As an oxi user, I want background notifications for Finished, Failed and Approval to keep working, so that I'm told when an agent needs me.
113. As an oxi user, I want a Finished notification delayed by 1.5 s and dropped if the chat starts working again, so that I'm not pinged for a turn that immediately continues.
114. As an oxi user, I want no notifications for owned chats, so that orchestration doesn't spam me.

### Persistence and restore

115. As an oxi user, I want my tabs, groups, split ratios, pins, unseen flags and chat outcomes restored on restart, so that relaunching oxi picks up where I left off.
116. As an oxi user, I want unsaved file and untitled buffers restored on restart, marked unsaved, so that quitting never asks me about unsaved files.
117. As an oxi user, I want a banner with Compare, Keep mine and Reload from disk when a restored buffer's file changed on disk while oxi was closed, so that I never overwrite someone else's change blindly.
118. As an oxi user, I want terminal tabs restored with their scrollback, a dim "— restored —" separator and a fresh shell in the saved directory, so that I keep the output I was looking at.
119. As an oxi user, I want chats created by other clients (headless, Android, Tauri, remote) and imported sessions to appear as tabs, so that nothing goes missing from the navigator.
120. As an oxi user, I want a corrupt layout file set aside and rebuilt from my chats, never archiving anything, so that a bad file can't hide my work.
121. As an oxi user, I want restored chat tabs to load their messages only when first shown, and restoring never to start an agent, so that startup stays fast with many tabs.
122. As an oxi user, I want an unreachable remote worktree to keep its tabs until it can answer, so that a network blip doesn't close my remote chats.
123. As an oxi user, I want a "Workspace state" row in Settings › Storage, so that I can see and manage the space restore data uses.

### Migration

124. As an existing oxi user, I want my first launch of the new layout to keep tabs for chats that are pinned, changed in the last 24 hours, left unfinished by a crash, or last active, so that my current work is still open.
125. As an existing oxi user, I want every other chat archived rather than deleted, so that my history is intact and reachable from History.
126. As an existing oxi user, I want each worktree to keep at least its newest chat as a tab, so that no worktree looks empty after the upgrade.
127. As an oxi user, I want a worktree that oxi sees for the first time (a remote that was unreachable at upgrade, a project folder I add that already has chats, a worktree another client created) to get the same rules, so that it never opens with hundreds of tabs.
128. As an existing oxi user, I want a one-time notice saying "N older chats moved to History" that opens History when clicked, so that I understand where my chats went.
129. As an existing oxi user, I want my git panel's open state and width carried over to the right sidebar, so that the upgrade respects my setup.

### Keyboard

130. As an oxi user, I want ⌘B / ⌥⌘B to toggle the left / right sidebar, and ⌘E, ⌘⇧F, ⌘⇧B, ⌘⇧H to focus Explorer, Search, Source Control and History, so that every panel has a shortcut.
131. As an oxi user, I want ⌘N, ⌘T and ⌥⌘N to create chat, terminal and file tabs, so that each tab kind has a shortcut.
132. As an oxi user, I want ⌘W to close any tab kind and ⌘⇧T to reopen, so that closing works the same everywhere.
133. As an oxi user, I want Ctrl+Tab / Ctrl+⇧Tab (and ⌘⇧]/[ on Mac) to step tabs in strip order, and ⌘1–9 (Alt+1–9 off Mac) to select a tab, so that I can move through tabs from the keyboard.
134. As an oxi user, I want no header over the chat: the tab strip sits in the title bar, and "Send to both" beside send, so that the centre carries no row that repeats the tabs (ticket 29).
135. As an oxi user, I want to drag tabs in the title-bar strip without moving the window, to drop a tab after a strip's last tab or onto the other group's content, and to see the tab follow the pointer while I drag, so that arranging tabs works where the strip now sits (ticket 30).
134. As a Windows or Linux user, I want the new shortcuts not to break Fold/Unfold, sidebar stepping, nth-project or server shortcuts, so that existing bindings keep working.

## Implementation Decisions

### Decision log

Numbers match the design interview (Q1–Q38), the review round (Q39–Q47), Q48 from writing this spec, and the stress test (Q49–Q65). Missing numbers were merged into others or replaced.

| # | Decision | Rationale |
|---|---|---|
| Q1 | Replace the layout outright. No legacy mode. | Two layouts would double the UI surface and the tests. |
| Q2 | A strict tree Project → Worktree → Chat. The main checkout is always shown as a worktree row. | A uniform tree and stable keyboard stepping; matches Orca. |
| Q3 | **Closing a chat tab stops the chat and archives it.** | The tab set should mean "what I'm working on", with nothing hidden behind it. The maintainer chose this over a close that only hides the view. |
| Q4 | Preview tabs for files and diffs, never for chats. | Browsing the Explorer must not flood the strip. |
| Q5 | At most two groups side by side, modelled as a split tree. *(Replaced by `../flexible-splits/`.)* | Keeps today's Chat\|Editor and Chat\|Chat splits; the tree leaves room for more groups later. |
| Q7 | Closing a busy chat asks first (Q46). ⌘⇧T unarchives and reopens it. Pinned tabs have no close button. Tab pinning replaces sidebar chat pinning. | Closing is destructive but recoverable, and pinning protects against it. |
| Q8 | Under a worktree, the left sidebar lists exactly that worktree's chat tabs, in tab order. | One list, two views. |
| Q9 | Right-sidebar History is chat history, archived chats included. The git log stays a Source Control sub-tab. | Closing archives, so archived chats need a home. Matches Orca's agent history panel. |
| Q10 | The right sidebar tabs are Explorer (the file tree), Search (Find in Files and Find References), Source Control (Changes / Branches / Git History / Compare) and History. Their open state, width and selected tab are global. *(Search was a Files \| Search toggle in Explorer until `../search-tab/`.)* | Orca has per-worktree right-tab state but barely uses it. |
| Q11 | Terminal tabs are added. **Replaced by `../terminal-tabs-only/spec.md`:** the bottom terminal panel, which was to stay as it is, is gone. One shell per terminal tab. Closing the tab kills the shell. Background tabs keep running. Terminals are not listed in the left sidebar. | The maintainer first chose to keep the existing panel workflow, and later to have terminals in one place. |
| Q12 | The "+" menu offers Chat, Terminal, Browser (Q68) and New File. The scratchpad stays as today (⌘⇧N). | — |
| Q13 | Diffs and commit diffs are their own tab kinds. The working-tree side stays editable. Combined "all changes" diffs are out of scope. Diff tabs are not persisted. | Orca does the same; diffs are cheap to rebuild from git. |
| Q14 | Switching worktree is always allowed. Unsaved buffers stay with their worktree's tabs. | — |
| Q15 | The left sidebar keeps the Inbox, pinned projects, stepping and sort modes. History moves to the right sidebar. The general chat is an ordinary project. | — |
| Q17 | "Send to both" appears when both groups' active tabs are chats. ⌘\ moves focus between groups. *(Replaced by `../flexible-splits/`.)* | Keeps an existing feature. |
| Q18 | Not tabs: Settings (a full-window page) and the Activity window (floating). The Markdown preview becomes a toggle in the file tab. | A global page doesn't belong in per-worktree tabs. |
| Q19 | Egui app only. Other clients keep listing archived chats, and the chats they create show up here as tabs. | — |
| Q20 | **No longer applies:** the bottom panel is gone (`../terminal-tabs-only/spec.md`). It was: terminal tabs and the bottom panel are independent shells on the same backend, and moving a terminal between them is not in v1. | — |
| Q22/Q32 | Persistence copies Orca's model: one versioned `layout.json`, debounced writes, repaired on load. Large data goes in side files. JSON, not SQLite. | A proven model. SQLite would be a new dependency with no benefit at this size. |
| Q23 | Splits are side by side only. Closing a group's last tab collapses the split. Each tab exists at most once per worktree. *(The first sentence is replaced by `../flexible-splits/`.)* | — |
| Q24/Q45 | When the view is split, links in a chat open in the other group. A target already open in the chat's own group is moved there. | Keeps the chat visible next to what it points to. |
| Q26 | A worktree with no tabs shows a landing view. Creating a worktree opens one chat tab. | — |
| Q28 | Ctrl+Tab steps through tabs in strip order, not most-recently-used order. | Predictable, and matches today's behaviour. |
| Q31/Q42 | Status model, unseen tracking, roll-ups, visuals and notifications as in "Status model". A new `last_outcome` is persisted per chat tab. | Orca's vocabulary, computed from oxi's own signals. |
| Q33/Q34 | Terminal scrollback and unsaved buffers survive restarts. Side files are grouped per worktree under `workspace-state/--<root>--/`. | Follows oxi's per-workspace session directories, and cleanup is a single directory delete. |
| Q35 | The right sidebar opens on Explorer at the first launch after the upgrade, then remembers its state. The top corners toggle the sidebars. Focus mode hides both. | Otherwise users would not find Explorer and Source Control. |
| Q36 | ⌘⇧E opens History with its search focused. ⌘⇧O searches non-archived chats in every worktree. | — |
| Q37 | A pure layout module with no egui dependency, covered by unit tests. | The model has many rules and must be testable without a UI. |
| Q39 | **No cross-worktree splits.** "New work tree chat side by side" becomes "New work tree chat". "Open in split view" is offered only for chats in the current worktree. | A group showing another worktree's tab would break Q8, Q23 and reconcile. |
| Q40 | Phase 1 must not lose anything today's UI can do. Until hot exit lands, quitting and removing a worktree prompt about unsaved buffers in every worktree. | Each phase must ship on its own. |
| Q41 | Migration rules as in "Migration", replacing Q21/Q29/Q30. | The original rules (keep today's chats, chats needing a response and unviewed chats) needed per-worktree state that oxi does not persist. |
| Q43 | Owned chats stay out of the sidebar and are never added as tabs by reconcile. Opening one from the lead gives a view-only tab that is not persisted. Imported sessions do become tabs. | Matches today's presentation; the lead owns their lifecycle. |
| Q44 | The chat-row hover button becomes ✕ (close, which archives). Delete is in the context menu only. | Matches the tab's ✕, and archiving can be undone. |
| Q46 | Closing a Monitoring chat asks first and kills its background tools. | — |
| Q47 | Shortcut conflicts are resolved per platform, as in "Keyboard shortcuts". | — |
| Q48 | Layout commands return effects for the app to carry out. Tests use three seams: the layout module, persistence, and a few UI smoke tests. | Keeps every tab rule testable without a UI. Agreed while writing this spec. |
| Q49 | Migration runs for every worktree that has no layout entry yet. The entry is the per-worktree marker; the global flag only gates the one-time notice. | Otherwise a remote unreachable at upgrade, a newly added project with old chats, or a worktree made by another client would get a tab for every chat. |
| Q50 | Roll-ups and Smart sort count Failed only while unseen. A seen failure ranks with Stopped. The chat's own glyph stays red until its next turn. | A failure already looked at must not keep a worktree red and on top forever. |
| Q51 | Preview tabs and chat-link routing move into phase 1. | Phase 1 removes the single diff slot and the Chat\|Editor split; without them it would lose behaviour (Q40). |
| Q52 | A confirmed command carries what the user saw. The module re-checks and asks again only about new items. | The state can change while the dialog is open. |
| Q53 | Closing a lead also stops its running owned chats (counted as busy) and closes their view-only tabs. Unarchiving the lead brings them back. | Owned chats live and die with their lead (Q43). |
| Q54 | Off Mac, Ctrl+Shift+W closes the tab while a terminal has focus. | Ctrl+W goes to the shell there. |
| Q55 | `layout.json` records when each chat was archived. A chat continued from another client after that is unarchived and gets a tab. | Other clients don't know about archive. |
| Q56 | Closing keeps a chat's composer draft. A never-sent chat's typed text goes to the stash; an empty one is discarded and not put on the reopen stack. | Closing must never lose typed text. |
| Q57 | A pinned chat's sidebar row shows a pin glyph instead of ✕. | No back door around pinning. |
| Q58 | Unseen is cleared whenever the tab is visible and the window focused, including on regaining focus. No dwell time. | Covers a chat that finished while visible in an unfocused window. |
| Q59 | History lists chats only from worktrees still in oxi. Removing a worktree leaves its session files as today. | A History entry must open somewhere. |
| Q60 | A chat's messages load when a tab is first shown and stay while it is open (no eviction in v1). Restoring a tab never starts an agent. | Startup stays fast with many restored tabs. |
| Q61 | The archive time is recorded after the stop finishes, and pending title generation is cancelled. Only a new user message after that time unarchives. | Late writes from the stop or a title rewrite must not bring a closed chat back. |
| Q62 | The current chat is the focused group's active tab if it is a chat, else the worktree's most recently focused chat tab, else None. A file tab in front shows no composer. | Code that needs "the current chat" must handle worktrees with no chat in front. |
| Q63 | No lock on `layout.json`; the last writer wins, as with settings.json. | A known limitation, not worth solving in v1. |
| Q64 | Deleting a chat stops it, closes its tab without pushing it onto the reopen stack, removes it from that stack and deletes its draft. | Nothing should point at a deleted chat. |
| Q65 | "Send to both" needs two chats you can send to; view-only owned chats don't count. | — |
| Q66 | **No chat header.** The tab strip takes the title-bar band, clear of the window controls. The breadcrumb, project switcher, title and the "New chat side by side" / "Merge groups" button are dropped; Send to both moves (story 134). The palette and Find in chat have no button: theirs moved to the status bar and over the chat, then the maintainer removed them. | With tabs, the header only repeated the strip. |
| Q67 | **Tab drags in the title bar.** On macOS the root view refuses AppKit's title-bar window drag; oxi's own drag strip moves the window from empty band space only. A tab dropped after a strip's last tab, or onto the other group's content, goes last in its section there; over its own group's content nothing happens. A copy of the dragged tab follows the pointer (story 135). | With the strip in the title bar, AppKit moved the window before oxi saw the drag. |
| Q68 | **Each web page is its own tab, in a worktree.** The browser's inner tab strip goes. Extends Q12. | One Browser tab holding its own strip would put tabs inside a tab, and "+" already means "make a new one". |
| Q69 | **The docked browser panel is removed**, with its resize handle, its open and width settings, the status bar globe and "Stop browser process". The engine stops when its last page closes. | Follows Q1. A panel and tabs would be two places for the same page. Stopping the engine would kill every worktree's pages. |
| Q70 | Every entry point opens a new page; nothing toggles. Web links other than PDFs still go to the system browser. | Matches ⌘N and ⌘T. Sending all links to the built-in browser is a separate change. |
| Q71 | **Each chat has its own current page.** Navigating without one opens a new page. Any other tool without one fails, listing the worktree's pages and asking the agent to switch. A call that names no chat uses the active worktree. | One shared page lets agents navigate each other's pages. Falling back to the user's focused page was considered and rejected: it could navigate away from something the user is reading. |
| Q72 | An agent can list and switch to any page in its worktree, and then act on it, but can close only pages its own chat opened. | "Look at the page I have open" needs an explicit switch. Closing the user's page would lose their state. |
| Q73 | A page an agent opens never takes focus or covers the chat. While split it comes to the front of the group the chat isn't in; otherwise, or with auto-open off, it is a background tab. It also stays in the background if the user is typing in that other group or has a focused web page there *(added with ticket 35)*. oxi never splits by itself for it. | Keeps the chat visible (Q24/Q45). An automatic split would rearrange the user's layout. |
| Q74 | Closing a page never asks. ⌘⇧T reopens its last URL. A restart restores URL and title, and loads the page when first shown. The page's own back / forward history and form input are not kept. | Pages are cheap to reload. Loading every restored page would slow startup. |
| Q75 | A page in each group is live at once, on native WebView and on Chromium. | Half a split must not be blank or frozen, and per-chat pages (Q71) need several live pages anyway. |
| Q76 | oxi's tab shortcuts (new, close, reopen, step, select), ⌘\ (Ctrl+\) and Ctrl+` (Go to Terminal) win while a page has focus. macOS keeps ⌘Q, ⌘H, ⌘M, ⌘`, ⌃⌘F and ⌃⌘Space. Every other key goes to the page. | ⌘W and Ctrl+Tab must not stop working after a click into a page, and ⌘\ is the way out of one by keyboard. No browser gives its pages the system's keys. |
| Q77 | All pages share one profile (cookies and logins), as before. | Not part of this change; signing in once per worktree would be a nuisance. |

### Scope and rollout

- **Egui desktop app only.** The layout is replaced outright, with no legacy mode.
- Other clients (headless, remote, Android, Ink, Sublime, Tauri) are unaffected. They don't know about archive, so they keep listing chats the egui app archived. Chats they create appear here as tabs through reconcile.
- **The work ships in five phases.** Each phase stands alone, keeps the app usable and loses nothing today's UI can do.
  1. **Layout core and existing tab kinds**
     - the layout module, `layout.json`, reconcile and the chat migration
     - chat, file, diff and commit tabs; the two-group split with Send to both and ⌘\
     - preview tabs, and routing chat links to the other group (Q51)
     - close = archive, ⌘⇧T, pinning, a tab set per worktree
     - the sidebar lists chat tabs, and its hover button becomes ✕
     - quitting and removing a worktree prompt about unsaved buffers in every worktree
     - the landing view, because closing the last tab becomes possible in this phase
     - the right git panel and the bottom terminal panel stay as they are (the terminal panel was removed later, see `../terminal-tabs-only/spec.md`)
  2. **Sidebars**
     - the right sidebar with Explorer, Search, Source Control and History
     - the left sidebar loses its modes
     - window chrome toggles, the new settings keys and their migration
     - the sidebar shortcuts
  3. **New tab kinds**
     - terminal tabs, untitled buffers and the "+" menu
     - routing for ⌥-click
  4. **Status**
     - `last_outcome`, the status model, persisted unseen, roll-ups and Smart sort
     - glyphs, Mark Read/Unread and the notification rules
  5. **Restore across restarts**
     - hot exit with the changed-on-disk banner; the phase-1 quit prompt is removed
     - terminal scrollback
     - workspace-state folders, their cleanup and the Storage row
  6. **Browser tabs** (added after the first five; tickets 31–36)
     - the browser engine addresses each page on its own
     - browser tabs replace the docked panel
     - side-by-side pages, per-chat agent pages, reopen and restore

### The layout module (the main seam)

- **A new pure layout module with no egui dependency.** It holds the model, the operations, the status rules, reconcile, migration and persistence.
- **All UI code goes through it.** The centre area, a new tab strip, the left sidebar and the right sidebar read the layout and change it only through the module's commands.
- **Commands return effects.** Each UI action is a command on the layout store, such as open, close, close-others, close-to-right, preview, promote, pin, move, split, merge, reorder, reopen or route. A command changes the layout and returns a list of side effects for the app to carry out. Example effects:
  - archive or unarchive a chat
  - stop an agent, kill background tools, kill a terminal
  - ask for confirmation (busy chats, unsaved files, a foreground process)
  - delete a scrollback file or a draft
  - switch worktree

  The module never performs I/O or talks to agents itself. This keeps every tab rule testable without a UI.
- **Confirmations are two-step.** A command whose effects need confirmation returns a "confirm" effect listing what would be lost. The app asks once, then re-issues the command as confirmed. Bulk closes produce one combined prompt *(default)*.
- **A confirmed command carries the items the user saw** (Q52). The module checks again: items that now need confirmation and weren't shown produce a new confirm effect for just those; items that no longer need it go ahead.

### Model

- **A layout belongs to one worktree root path** (normalised the same way settings normalises roots). It has:
  - a split tree whose nodes are either a leaf naming a group or a horizontal split with a ratio and two children; at most two leaves in v1
  - the groups, each an ordered list of tab ids plus an optional active tab
  - the active group
  - the tabs, keyed by a tab id unique within the worktree
- **Invariants:**
  - A worktree always has at least one group, and the only group may be empty (the landing view).
  - Every tab belongs to the worktree of its layout. There are no cross-worktree splits.
  - Each tab key appears at most once per worktree, except terminals and browser pages.
  - Each group has at most one preview tab.
  - Pinned tabs sit first in their group.
  - Closing or moving the last tab of a non-only group removes that group and collapses the split.
- **Tab kinds and identity keys.** The new key type replaces the existing editor tab key type; it is not a second type with the same name.
  - **Chat:** a chat reference. It is an in-memory id until the chat's session file exists (a new chat has no file until its first message), then the session file path. The key is upgraded in place.
  - **File:** an absolute path, or an untitled number for New File buffers (numbered per worktree *(default)*).
  - **Diff:** an absolute path plus the existing diff source: Working Tree, Staged, Compare (merge base or turn snapshot, with an optional old path) or Unsaved (draft vs disk).
  - **Commit diff:** a commit id; the whole commit.
  - **Terminal:** its own tab id; never deduplicated.
  - **Browser:** its own tab id; never deduplicated, so two tabs can show the same URL. The tab keeps the page's last URL and title.
  - **Scratchpad:** a single global document. It can be a tab in several worktrees at once, sharing undo and cursor *(default)*.
- **Owned chats** (orchestrator workers, delegated tasks) open only as view-only tabs. Those tabs are never persisted, never added by reconcile, and closing them closes only the view.
- **Removed state:**
  - the Chat pill
  - the git-diff pseudo-tab, its single diff slot and its title parsing
  - the document diff mode
  - the Markdown preview pseudo-tab
  - the Chat|Editor split, the Chat|Chat split view and the pending split
  - the sidebar mode
  - the git panel's open flag (it becomes right-sidebar state)
  - the docked browser panel, its inner tab strip and the status bar globe (Q69)
  - the in-memory completion-unseen flag (it becomes a view of the persisted flag, or is removed)
- **Runtime state kept beside the layout** (not serialised):
  - keyed by worktree and tab id: diff view state, terminal handles, scroll positions, the reopen stack (in memory, 10 entries per worktree)
  - keyed by worktree and path: editor documents, shared by File and Working Tree Diff tabs
  - per chat: transcript and composer state, replacing the single transcript and the `with_partner_active` swap. Moving this into per-chat storage is preferred over generalising the swap. A chat's messages are loaded the first time its tab is shown and kept while the tab is open, with no eviction in v1 (Q60). Restored tabs start with only the session header (title, provider, status inputs). Restoring a tab never starts an agent.
- **The current-chat index and the per-chat session key stay for now.** They become a cache derived from the active chat tab, for code that needs "the current chat" (composer, drafts, remote, headless, find). New code asks the layout for its active chat.
  - The current chat (Q62) is the focused group's active tab if it is a chat, else the worktree's most recently focused chat tab, else None. Code that reads it must handle None. A file, diff or terminal tab in front shows no composer. Switching worktree keeps aligning the server and swapping composer input as today.

### Opening rules

| Trigger | Target group | Preview |
|---|---|---|
| Single click in Explorer or Source Control | active group, replacing its preview tab | yes |
| ⌥-click in Explorer or Source Control | other group, created if needed | yes |
| Link in a chat, turn-change card, agent "open file" | other group if split, else active; move the tab if it is open in the chat's group | no |
| Go to Definition, Find References result, ⌘P | current group | no |
| Commit in Git History | active group | yes |
| Chat row click | the tab's existing group, switching worktree if needed | — |
| Archived chat in History, or any send that unarchives | end of the active group of the chat's own worktree | — |
| `/browser <url>`, a PDF link | other group if split, else active; always a new tab | no |
| A popup or `target=_blank` in a page | directly after the page that opened it | no |
| Page opened by an agent | the group the chat isn't in, in front, if split, auto-open is on and the user isn't working there; else a background tab at the end of the chat's group, or of the active group if the chat has no tab. Never takes focus (Q73) | no |
| Fork chat | directly after the source tab | — |
| ⌘N, ⌘T, New Browser Tab, New File, open owned chat | end of the active group *(default)* | — |

Double-clicking, editing, pinning or dragging a preview tab makes it permanent.

- **Back/forward** covers every tab kind. There is one history across every worktree, local and remote; it moves between groups and switches worktree. A worktree with no tabs is not a stop, and tabs opened in a background worktree are not recorded (ticket 28).
- **The landing view** of an empty worktree offers New Chat (⌘N), New Terminal (⌘T), New Browser Tab (⌥⇧⌘B) and Open File (⌘P). It also lists the worktree's recently archived chats *(default)*.
- **When the centre is narrower than 640 px**, the second group is hidden but not removed. A hidden group does not count as visible for the unseen rule *(default)*. *(Replaced by `../flexible-splits/`.)*

### Closing

| Kind | Close does |
|---|---|
| Chat | Stop the agent if running, then archive. Ask first if Working, Monitoring (kills background tools) or NeedsYou. Push onto the reopen stack. The archive is saved before the next session-list refresh, so reconcile can't put the tab back. A lead also stops its running owned chats, which count as busy in the prompt, and closes their view-only tabs (Q53). |
| Chat with no session file yet | Move any composer text to the stash; discard an empty one. Not pushed onto the reopen stack (Q56). |
| Owned chat | Close the view only. |
| File, Working Tree diff | Save / Don't Save / Cancel if unsaved, unless another tab of the same document stays open. |
| Other diffs, commit diff | Close. |
| Terminal | Kill the shell, asking first if a foreground program other than the shell is running. Delete its scrollback file. |
| Browser | End the page, without asking. The engine stops with its last page. An agent whose page was closed gets a new one on its next navigation (Q71, Q74). |
| Scratchpad | Close the tab; content persists globally. |

- ⌘W on a pinned tab does nothing *(default)*. A pinned chat's sidebar row shows a pin glyph instead of ✕ (Q57).
- **The archive time** is recorded once the stop has finished, and any pending title generation for that chat is cancelled (Q61).
- **A closed chat keeps its composer draft**, which reappears when it is reopened (Q56).
- **Deleting a chat** (after its confirmation) stops it, closes its tab without pushing it onto the reopen stack, removes it from the reopen stack and deletes its draft (Q64).
- **"Send to both"** needs both groups' active tabs to be chats you can send to; view-only owned chats don't count (Q65).
- **⌘⇧T:**
  - unarchives a chat and reopens it at its previous index in its previous group (or the active group if that group is gone)
  - skips deleted chats
  - reopens files and diffs, but never terminals
  - reopens a browser page at its last URL, as a new page

### Browser pages

- **Pages and tabs.** Every engine page has exactly one browser tab, and the app keeps the link between the page and its worktree and tab id beside the layout, like terminal handles. A page that is opened by any route gets a tab; closing either one closes the other.
- **The engine addresses pages by id.** Navigation, input, evaluation, screenshots, console, viewport size and frames all name their page. There is no engine-wide active page. Both backends work this way: native WebView (macOS, Windows) and Chromium over CDP (Linux, headless, or by setting).
- **Drawing.** Each group whose active tab is a page draws it live. A page not in front is hidden, not stopped. Native pages sit above everything oxi draws, so they stay hidden while a menu, dialog, floating window or Settings is open, as today, and while a tab is being dragged *(default)*.
- **Agents.**
  - A browser call carries its chat's identity: directly for the built-in agent, and through the MCP environment and the localhost bridge for external agents. Older MCP processes and other callers send none, and use the active worktree's own current page *(default)*.
  - A chat's current page is the one it last opened or switched to. It is in memory only: after a restart a chat has no current page and owns none *(default)*.
  - A popup from a page a chat is driving becomes that chat's current page and belongs to it. It doesn't take focus *(default)*.
  - `browser_tabs` lists only the pages of the chat's worktree.
  - A tab shows an activity marker while an agent works in its page.
- **Restored pages** keep their URL and title until first shown, or until an agent switches to them. The URL is stored in `layout.json` in full *(default)*, which is a private file.
- **Changing the backend or resetting the profile** in Settings ends every page. Their tabs stay and load again when next shown *(default)*.
- **Remote worktrees:** pages load from this computer, so `localhost` means this computer, as before *(default)*.
- **Headless** has no tabs. Without a running app to forward to, it keeps its own Chromium, with one current page per chat identity.

### Status model

- **The status is computed from a plain signals struct** filled from run state. The first matching row wins:

  | Status | oxi signal | Orca equivalent |
  |---|---|---|
  | NeedsYou | a pending approval (elicitations included) | permission (blocked / waiting) |
  | Working | waiting for a response, streaming, compacting, or any owned chat still working (the same inputs as today's sidebar) | working |
  | Monitoring | turn finished, background tools still running | working + monitoring |
  | Failed | `last_outcome` = Failed | failed |
  | Stopped | `last_outcome` = Stopped | interrupted |
  | Done | `last_outcome` = Done | done |
  | Idle | no outcome recorded | idle |

- **New persisted field `last_outcome`: Done | Failed | Stopped.**
  - A finished turn's outcome sets it: Cancelled → Stopped, Failed → Failed, anything else → Done.
  - An agent disconnect sets Failed.
  - A local Stop sets Stopped. It must be written before the run entry is pruned.
  - A crash journal restored at startup sets Failed.
  - The stream-error field is **not** a status input, because it also covers save, rename and title errors.
  - The user-stopped state is named Stopped to avoid clashing with the existing crash-related "interrupted" field.
- **Unseen:**
  - **Set** on entering Done, Failed or NeedsYou while the tab is not visible in a focused window. "Visible" means the active tab of a shown group, in the active worktree, and not covered by Settings.
  - **Never set** for Stopped or owned chats.
  - **Cleared** whenever the tab is visible and the window is focused, including the moment the window regains focus, with no dwell time (Q58). Mark Read/Unread toggles it by hand.
  - Persisted.
- **Roll-up priority** for worktree rows and collapsed project rows: NeedsYou > Failed+unseen > Working > Monitoring > Done+unseen > Stopped / Failed seen > Idle / Done seen. The row is bold if any of its chats is unseen. Smart sort uses the same rule: a failure counts only while unseen (Q50). The chat's own tab and row keep the red glyph until its next turn.
- **Theme:** status colours come from theme tokens, adding agent working / question / failed / done tokens where missing.
- **Notifications** keep today's rules (only when unfocused and the background-notify setting is on, and none for cancelled turns). Two additions:
  - Finished notifications wait 1.5 s and are dropped if the chat resumes working.
  - Owned chats are never notified.

### Persistence

- **One versioned `layout.json` in the config directory** holds all layouts and the global layout metadata:
  - the migrated flag, which now only records that the one-time notice was handled (Q49)
  - the archive time of each chat archived by this app (Q55); the settings `archived` list stays as it is
  - the active worktree, which supersedes the global last-active workspace setting
  - per-worktree last-visited times
- **Large data goes in per-worktree side folders** under the data directory, at `workspace-state/--<sanitized root>--/`:
  - `terminals/<tab-id>.bin` holds scrollback
  - `drafts/<tab-id>` holds unsaved buffer content
  - The folder name uses the same sanitizer as the per-workspace session directories, moved into a shared helper.
- **Writes** are atomic and private, as for settings. A layout change marks the file dirty; it is written after a 1 s debounce with a 5 s maximum wait, and flushed synchronously on quit after scrollback and drafts are captured.
- **Schema:**

  ```jsonc
  {
    "version": 1,
    "migrated_v1": true,
    "active_worktree": "/Users/x/proj",
    "last_visited": { "/Users/x/proj": 1765700000 },
    "archived_at": { "/…/session-99.jsonl": 1765695000 },   // Q55, Q61
    "worktrees": {
      "/Users/x/proj": {
        "root": { "leaf": "g1" },   // or { "split": { "dir": "h", "ratio": 0.55, "a": …, "b": … } }
        "active_group": "g1",
        "groups": { "g1": { "tabs": ["t1", "t2", "t3"], "active": "t1" } },
        "tabs": {
          "t1": { "kind": "chat", "session_file": "/…/session-123.jsonl", "pinned": true,
                  "unseen": false, "last_outcome": "done" },
          "t2": { "kind": "file", "path": "/Users/x/proj/src/a.rs", "preview": false, "pinned": false,
                  "draft": { "disk_mtime": 1765690000, "disk_len": 2048 } },
          "t3": { "kind": "terminal", "cwd": "/Users/x/proj", "title": "zsh", "scrollback": true },
          "t4": { "kind": "untitled", "n": 1, "draft": {} },
          "t5": { "kind": "scratchpad" },
          "t6": { "kind": "browser", "url": "http://localhost:3000/", "title": "My app" }
        }
      }
    }
  }
  ```

- **Not written:** diff, commit and owned-chat tabs, and chat tabs that never got a message *(default)*. When they are left out, a group's active tab falls back to its nearest remaining neighbour.
- **Reading:** unknown fields are ignored. A file whose `version` is newer than the app knows is backed up as `layout.json.v<N>.bak` before being overwritten *(default)*.
- **A file that can't be parsed** is moved aside as `layout.json.bad-<ts>` and rebuilt by reconcile alone. A rebuild never archives.
- **Settings changes:**
  - New keys: `right_sidebar_open`, `right_sidebar_width`, `right_sidebar_tab`. The git panel's open state and width migrate into them.
  - The sidebar mode goes away.
  - `browser_panel_open` and `browser_panel_width` go away. An open panel is not migrated to a tab: its pages never survived a restart. `browser_auto_open` stays, with the meaning in Q73.
  - The per-workspace pinned-chat list becomes unused once it is migrated into tab pins.

### Reconcile (load-time repair)

- **A pure function**, run per worktree once that worktree's chat list has loaded. Remote lists arrive asynchronously.
- **Inputs:** the worktree's layout entry, its sessions with archived flags, and a filesystem probe that answers present / missing / unknown. Probes run off the UI thread. An unknown answer always means keep.
- **Steps, in order:**
  1. Drop entries for roots that are no longer workspaces. Keep roots whose folder is missing.
  2. Drop chat tabs whose session file is known to be missing or whose chat is archived.
  3. Drop file tabs whose file is known to be missing, unless they have a draft (then keep them as unsaved buffers with a missing file).
  4. Keep terminal tabs, resetting a missing cwd to the worktree root.
  5. Remove duplicate keys, keeping the first.
  6. Drop orphan tab ids and group entries that point to missing tabs.
  7. Remove empty groups, trim the split tree, and keep at least one group.
  8. Fix a missing group active tab (use the last tab) and a missing active group (use the first group).
  9. Add every non-archived, non-owned chat that has no tab to the end of the first group.
  10. Clamp the split ratio to [0.2, 0.8].
- **Live equivalents run when:**
  - the session list refreshes (steps 2 and 9)
  - a chat is unarchived by a send
  - a chat archived here gets a new user message from another client after its archive time (Q55, Q61). On a session-list refresh, the end of a session file is read only when its mtime changed. A rename, header rewrite or late turn record never unarchives. The chat gets a tab at the end of the active group.
  - an open file is deleted: the tab stays, struck through. Deletion is detected when the tab or the window gains focus, not by watching files *(default)*.

### Migration (first launch)

- **A pure function.** It runs for **every worktree that has no layout entry yet**, once that worktree's chat list has loaded (Q49). This covers the first launch, a remote that was unreachable at the upgrade, a project folder added later that already has chats, and a worktree created by another client. The layout entry is the per-worktree marker; reconcile step 9 only runs for worktrees that have one.
- A worktree oxi creates itself gets its entry at once, with one chat tab (Q26), so migration never runs for it.
- **It reads only session headers and file metadata**, never full transcripts.
- **A non-archived, non-owned chat keeps a tab if any of these holds:**
  - it is pinned in settings (it becomes a pinned tab)
  - its session file changed in the last 24 h
  - it has a crash journal
  - it is the global last-active chat
  - it is the worktree's newest chat and the worktree would otherwise have no tabs
- **Every other non-archived, non-owned chat is archived.**
- **Tab order:** one group, pinned chats first, then newest first. The active tab is the last-active chat, or else the newest.
- **A one-time dismissible notice** says "N older chats moved to History". It is shown only for the first launch after the upgrade, not for worktrees migrated later.
- **The global settings migration** (active worktree, right sidebar on Explorer, git panel state) has its own flag in settings.json, because it ships in phase 2 *(default)*.

### Terminal scrollback and hot exit

- **Capturing scrollback on quit:**
  - Walk the terminal emulator's scrollback buffer row by row, then add the visible screen. The emulator's "formatted contents" call returns only the visible screen.
  - Keep the newest rows up to 512 KB, cut only between whole rows, starting with an attribute reset.
- **Restoring:**
  - Feed the bytes to a new parser, print a dim separator, and start a fresh shell in the saved cwd.
  - Processes do not survive quitting.
  - Tracking the current directory with OSC 7 is optional.
- **Terminal focus** is tracked per terminal, not with one global flag.
- **The number of running terminals** is not limited. The bottom terminal panel, which parked the terminals of at most six workspaces, is gone (see `../terminal-tabs-only/spec.md`).
- **Drafts:**
  - A dirty buffer's content is written to its draft file with the layout debounce.
  - The tab records the file's on-disk mtime and length when the draft was taken.
  - Saving or discarding deletes the draft.
  - On restore, a mismatch with the recorded mtime or length shows the Compare / Keep mine / Reload from disk banner.
- **Agent writes to open files** must reach buffers in background worktrees. An agent sees only its own worktree's open buffers.

### Removing a worktree or project

1. Warn about unsaved buffers, listing them.
2. Confirm stopping running chats and terminal tabs, then stop them.
3. Delete the worktree's side folder and its layout entry.
4. If it was active, switch to the most recently visited remaining worktree.

Its session files are left as today. History lists chats only from worktrees still in oxi (Q59).

### Keyboard shortcuts

All key-handling sites are updated together: command definitions and the palette, global handling, editor tab keys, sidebar stepping, folding, editor commands and the shortcuts overlay.

| Action | macOS | Off Mac | Was |
|---|---|---|---|
| Toggle left sidebar | ⌘B | Ctrl+B | Sidebar "Chats" mode |
| Toggle right sidebar | ⌥⌘B | Ctrl+Alt+B | New (Ctrl+Alt+L sets the AltGr precedent) |
| New browser tab | ⌥⇧⌘B | Ctrl+Alt+Shift+B | Toggle browser panel |
| Explorer | ⌘E | Ctrl+E | Left sidebar Explorer mode |
| Find in Files | ⌘⇧F | Ctrl+Shift+F | Left sidebar Search mode |
| Source Control | ⌘⇧B | Ctrl+Shift+B | The git panel |
| History (chats) | ⌘⇧H | Ctrl+Shift+H | New |
| Search chats (History, search focused) | ⌘⇧E | Ctrl+Shift+E | Sidebar chat search |
| Go to chat (all worktrees) | ⌘⇧O | Ctrl+Shift+O | Now covers non-archived chats in every worktree and switches worktree |
| New chat tab | ⌘N | Ctrl+N | New chat, not as a tab |
| New terminal tab | ⌘T | Ctrl+T (Transpose while the editor has focus) | New |
| New file | ⌥⌘N | none (palette and "+" menu; Ctrl+Alt+N is AltGr+N on some layouts) | New |
| New scratchpad | ⌘⇧N | Ctrl+Shift+N | Unchanged |
| Close tab | ⌘W | Ctrl+W | Now every tab kind; archives chats |
| Reopen closed tab | ⌘⇧T | Ctrl+Shift+T | New |
| Next / previous tab | Ctrl+Tab / Ctrl+⇧Tab, ⌘⇧] / ⌘⇧[ | Ctrl+Tab / Ctrl+Shift+Tab only | Next/previous chat, and on Mac also editor tabs |
| Select tab 1–9 | ⌘1–9 | Alt+1–9 | Mac: editor tabs only |
| Focus other group | ⌘\ | Ctrl+\ | The split view only |
| Step sidebar rows | ⌥⌘→ / ⌥⌘← | Ctrl+PageDown / Ctrl+PageUp | Same keys; on Mac they no longer step editor tabs |
| Go to Terminal (the last-used terminal tab, and back) | Ctrl+` | Ctrl+` | Toggle bottom terminal panel (see `../terminal-tabs-only/spec.md`) |

Off Mac, Ctrl+Shift+[ / ] stay Fold/Unfold, Ctrl+1–9 stay nth project and Ctrl+Shift+1–9 stay server shortcuts. While a terminal has focus, Ctrl+T and Ctrl+W go to the shell, and Ctrl+Shift+W closes the tab (Q54). While a page has focus, the tab shortcuts, ⌘\ (Ctrl+\, the way out of the page) and Ctrl+` still go to oxi. On macOS the system keeps ⌘Q, ⌘H, ⌘M, ⌘` (next window), ⌃⌘F (full screen) and ⌃⌘Space (emoji picker). Every other key goes to the page (Q76).

## Testing Decisions

- **What makes a good test here:**
  - It drives the layout through its public commands and pure functions and asserts on observable results: the layout afterwards, the effects returned, the computed status, the file written.
  - It doesn't reach into private fields or check how an operation is carried out.
  - Each test is named after the rule it protects, such as "closing the last tab of a group collapses the split".
- **Seam 1, the layout module (primary).** Unit tests build a layout, run commands, and assert on the resulting layout and effects. Minimum coverage:
  - opening the same key twice focuses the existing tab
  - preview replacement, and promotion on edit, double-click, pin and drag
  - closing the last tab of a group collapses the split; the only group may be empty
  - close-others and close-to-right skip pinned tabs, report which chats will be archived, and ask for confirmation once
  - ⌘W on a pinned tab produces no change and no effects
  - routing to the other group, including moving a tab that is already open
  - the chat key upgrades in place when the session file appears
  - reopen restores a chat's position, falls back to the active group, and skips deleted chats
  - every reconcile step, including "unknown → keep" and owned-chat exclusion
  - every migration rule, including the 24 h boundary, pinned chats, crash journals, the last-active chat and the never-empty rule
  - status priority, the `last_outcome` mapping, the unseen set and clear rules (including on regaining focus), roll-up priority with seen and unseen failures, and the Smart sort key
  - a confirmed command re-asks only about items that became busy or unsaved after the prompt
  - closing a lead stops its owned chats and closes their view-only tabs; closing a never-sent chat stashes its text and skips the reopen stack
  - deleting a chat removes its tab and its reopen-stack entries
  - migration runs for a worktree without a layout entry, and never for one that has an entry
  - a chat archived here is unarchived by a new user message after its archive time, but not by a rename or a late turn record
  - the current chat falls back to the most recently focused chat tab, and is None with no chat tabs
  - browser tabs: never deduplicated, closed without asking, reopened at their last URL, opened after their source or in the background without changing the active tab
  - which page a chat's call acts on: its own, none (navigate opens one, other tools list the pages), after a switch, and after the page was closed; a chat can't close a page it didn't open
- **Seam 2, persistence (thin).** Tests against a temporary directory with an injected clock:
  - a serde round-trip
  - diff, commit, owned and file-less chat tabs are left out when writing, and active tabs fall back to a neighbour
  - an unparseable file is moved aside and rebuilt without archiving
  - a newer version is backed up
  - the debounce and maximum-wait timing
  - the side-folder naming matches the session directory sanitizer
- **Seam 3, UI smoke tests (few).** `egui_kittest` harness tests for:
  - the tab strip rendering each tab kind with its label and glyph
  - the left sidebar listing a worktree's chat tabs in strip order

  Behaviour belongs in seam 1, not here.
- **Prior art:**
  - the sidebar stepping tests (build state, assert on it) for seam 1
  - the composer's `egui_kittest` harness tests for seam 3
  - the existing settings migration tests for seam 2's file handling
- **Existing tests and demos to update:**
  - sidebar stepping (24 tests)
  - file explorer tests (29)
  - split view tests
  - delegation tests
  - the demo recording and workflow review demos

## Out of Scope

- The Tauri frontend: adopting per-worktree tabs, close = archive, the status model and the layout file semantics. Its current global tab list stays as it is.
- Archive in other clients (headless, remote, Android, Ink, Sublime), and sharing archive state through the headless protocol.
- Cross-worktree splits. More than two groups and vertical splits were out of scope here; see `../flexible-splits/spec.md`.
- Sending ordinary web links to the built-in browser, separate cookies per worktree or chat, bookmarks, downloads and browsing history (Q70, Q77).
- Forwarding a remote worktree's `localhost` to the built-in browser.
- Combined "all changes" diff tabs, a git graph tab and a PR tab.
- Terminal processes that survive quitting (this would need a background process, as Orca has).
- A dock or taskbar unread-count badge.
- Moving a chat to another worktree.
- Per-worktree right-sidebar tab memory.
- Locking `layout.json` against a second oxi process: the last writer wins, as with settings.json (Q63).
- Evicting loaded chat messages from memory (Q60).
- Settings as a tab (it stays a full-window page) and the Activity window as a tab (it stays floating).

## Further Notes

- **Q-numbers** refer to the Decision log.
- **Phase 1 is the riskiest.** It replaces the editor's tab and split fields, which have about 340 references across 33 files (most of them reach the documents, which stay as a per-worktree store keyed by path). Two other changes cut through rendering:
  - per-chat transcript and composer state, needed to render two chats at once
  - the current-chat index becoming a cache derived from the layout

  The tickets put the pure layout module and its tests first, keep open files per worktree as a prefactor, run the per-chat transcript change as expand–contract (tickets 05–08), and wire the UI after that.
- The Orca source used as reference was read only, never run. Orca's behaviour was adapted, not copied: oxi uses JSON rather than SQLite, has no background process to keep terminals alive, and has no cross-worktree splits.
