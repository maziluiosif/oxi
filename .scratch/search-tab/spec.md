# Spec: Search tab in the right sidebar

Status: ready-for-agent

Search moves out of the right sidebar's Explorer tab into its own tab, right after Explorer.

- The **Decision log** records what was agreed with the maintainer on 2026-12-25. An implementation must not reopen those decisions silently.
- Items marked *(default)* were filled in by the spec author. They may change during implementation; record any change here.
- This replaces user story 27 and the Explorer part of Q10 in `../tab-layout/spec.md`.

## Problem Statement

Search is hidden inside Explorer. It sits behind a `Files | Search` toggle, so the tab bar doesn't show that it exists, and going from Source Control or History to Search with the mouse takes two clicks. The toggle also takes up the start of a toolbar row in both views. In Search, that row is otherwise empty until there are results.

The two views are remembered differently from the rest of the sidebar. The selected tab survives a restart, but the toggle doesn't, so someone who works in Search comes back to the file tree.

## Solution

The right sidebar has four tabs: Explorer, Search, Source Control, History. Explorer is only the file tree. Search holds Find in Files and Find References, and behaves like every other tab: one click opens it, and it is remembered. The shortcuts stay the same, except that ⌘⇧F now also leaves listed references (Q8), and so does searching itself.

## User Stories

### Finding and opening Search

1. As an oxi user, I want Search to have its own icon in the right sidebar's tab bar, so that I can see it exists without opening Explorer first.
2. As an oxi user, I want Search right after Explorer, so that the two ways of finding a file sit together.
3. As an oxi user, I want one click to take me from Source Control or History to Search, so that I don't go through Explorer.
4. As an oxi user, I want the tab bar to show Search as selected and titled while I search, so that I know where I am.
5. As an oxi user, I want to hover the Search icon and see its name and ⌘⇧F (Ctrl+Shift+F), so that I can learn the shortcut.
6. As an oxi user, I want Search available in a folder that isn't a git repository, so that it doesn't depend on Source Control's rules.
7. As a screen reader user, I want the Search tab announced by name with its selected state, so that I can use it like the other tabs.

### Keyboard and commands

8. As an oxi user, I want ⌘⇧F to open the Search tab with the query focused, also while references are listed, so that my habit still works.
9. As an oxi user, I want ⌘⇧F to use a short single-line editor selection as the query, so that I can search for what I selected.
10. As an oxi user, I want a second ⌘⇧F to keep Search open, so that pressing it twice never hides it.
11. As an oxi user, I want ⌘E to open Explorer's file tree, also from Search, so that I can switch between them with the keyboard.
12. As an oxi user, I want ⇧F12 to show references in the Search tab, so that all search results are in one place.
13. As an oxi user, I want "Find in Folder…" in the file tree to open the Search tab limited to that folder, so that I can search part of a project.
14. As a macOS user, I want the menu's check marks for Explorer and Search to follow the selected tab, so that the menu tells the truth.
15. As an oxi user, I want ⌘⇧F to open the Search tab from the settings page, as today, so that the shortcut works from everywhere.

### Coming back to a search

16. As an oxi user, I want a click on the Search tab to put the cursor in the query field, so that I can type at once.
17. As an oxi user, I want my query, filters and results still there when I return from another tab, so that I can check a file or a diff in the middle of a search.
18. As an oxi user, I want a click on the tab to leave my query alone even when text is selected in the editor, so that I don't lose a search by looking at it.
19. As an oxi user, I want oxi to open on Search if that was my last tab, so that the sidebar comes back as I left it.
20. As an oxi user, I want oxi to start with the keys where they go today even when Search is the remembered tab, so that I can type a message right away.
21. As an oxi user who used an earlier version, I want my saved tab, width and open state kept after the update, so that nothing moves unexpectedly.

### The Explorer tab

22. As an oxi user, I want Explorer to show only the file tree, so that there is no toggle to think about.
23. As an oxi user, I want Explorer's six buttons to stay in one row at the right, so that they are where I expect them. *(Replaced by `../right-sidebar-polish/spec.md`.)*
24. As an oxi user, I want "Filter files" to have a funnel icon, so that I don't confuse it with the Search tab's magnifier. *(Replaced by `../right-sidebar-polish/spec.md`.)*
25. As an oxi user, I want the filter field to open under the buttons as before, so that filtering still works the same way. *(Replaced by `../right-sidebar-polish/spec.md`.)*
26. As an oxi user, I want "Reveal in Explorer", new file, new folder and rename to open the file tree, also from Search, so that I see what they act on.

### The Search tab

27. As an oxi user, I want the query field right under the tab bar, so that no space is lost to an empty row.
28. As an oxi user, I want "Collapse all" and "Clear results" on the line that counts the results, so that they sit next to what they act on.
29. As an oxi user, I want those two buttons only when there are results, so that I never see buttons that do nothing.
30. As an oxi user, I want the same two buttons when references are listed, so that both kinds of results work alike.
31. As an oxi user, I want a long count line to wrap beside the buttons, so that neither covers the other.

### A narrow sidebar

32. As an oxi user with a narrow sidebar, I want all four icons and the refresh button to stay visible and clickable, so that I can reach every tab.
33. As an oxi user with a narrow sidebar, I want the tab's title to shorten with "…" when space runs out, so that it never runs under the buttons.
34. As an oxi user, I want the sidebar to go as narrow as it does today, so that the new tab doesn't cost me room for my work.

## Implementation Decisions

### Tabs and state

- The right sidebar's tab setting gains a fourth value, Search, saved as `search`. The order is Explorer, Search, Source Control, History. Explorer stays the default, and stays the tab of the first launch after the layout upgrade.
- The Files/Search view state inside Explorer is removed along with its toggle. Nothing replaces it: "is the file tree showing" and "is Search showing" become questions about the selected tab, as for Source Control and History.
- No migration is needed. Saved values keep their meaning.
  - *(default)* An older oxi that reads `search` should fall back to its default tab and keep the other settings, through the existing lenient settings load. Check this while implementing.
- Search is always enabled, like Explorer and History.
- What depends on the file tree showing today, such as the full git snapshot for its file colors, follows the Explorer tab and not Search.

### Opening Search

- Every way into Search selects the Search tab: ⌘⇧F, the "Find in Files" command, "Find in Folder…" and Find References. Every way into the file tree selects Explorer.
- A click on the Search tab, also while it is selected, focuses the query field. It doesn't change the query, the filters or the results.
  - *(default)* While references are listed there is no query field. The click then focuses the results list, so the arrow keys work, and leaves no focus request behind for later. This is for the click only: ⌘⇧F leaves the references (Q8).
- ⌘⇧F and the "Find in Files" command always go to the text search with the query focused. A short single-line editor selection becomes the query and is searched. Without one, the previous query stays, and if references were listed, its results come back as with "Text search".
- *(default)* Only an action of the user moves the focus. Restoring Search at launch doesn't.

### Tab bar

- Search uses the magnifier icon. "Filter files" uses a funnel, added to the theme's icons with an accessible name. *(The filter and its funnel are gone: `../right-sidebar-polish/spec.md`.)*
  - *(default)* The magnifier inside the filter field itself stays; other list filters have it too.
- The title takes the space left between the icons and what is at the end of the row, and is cut with "…" when it doesn't fit. The icons, Source Control's refresh button and the room for the window's top-right toggle are never cut or covered.
  - *(default)* While git is busy, its progress text gives way first, then the title. The spinner stays.
- The minimum sidebar width stays 240 px. By estimate, "Source Control" needs about 300 px to show in full.

### Panels

- Explorer keeps its row of six buttons, right-aligned. They don't move to the tab bar: by estimate they don't fit there even at the default 360 px. *(Replaced by `../right-sidebar-polish/spec.md`.)*
- Search loses its toolbar row. "Collapse all" / "Expand all" and "Clear results" move to the right end of the results summary line and show whenever there are results. What they do is unchanged.
- The line showing "References to …" and its "Text search" button stay as they are.

### Around it

- The demo recording code opens both views and follows the change.
- With the last ticket, the tab-layout code map is updated where it describes the toggle.

## Testing Decisions

- A good test here does what a user does and checks what a user can see: press keys or click in the window, then check which tab is selected, what the sidebar lists and where typing goes. It doesn't check internal fields where the window can show the same thing.
- **One seam: the whole app window in the test harness**, agreed with the maintainer. The Find in Files tests are the model: they open a window on a temporary folder, press keys, click by label and read the sidebar.
- To cover there:
  - the four tabs, their order, and that the toggle is gone
  - ⌘E, ⌘⇧F, ⇧F12 and "Find in Folder…" each select the right tab
  - a click on the Search tab puts typing in the query field, and keeps the query and the results
  - "Collapse all" and "Clear results" are on the summary line with results, for a text search and for references, and are absent without results
  - at 240 px with Source Control selected, all icons and the refresh button are inside the sidebar and nothing overlaps
- One exception: the remembered tab is a save-and-load test beside the existing right sidebar settings tests.
- The existing tests that select Search through the toggle, or check for it, change with it. The test of the toggle itself is replaced by the one for the four tabs.
- Tests must not leave the shared settings changed. The Find in Files tests avoid the call that saves the open sidebar for this reason.

## Out of Scope

- Changes to searching: matching, options, filters, replace, limits, speed, or the look of the form and results.
- Saving queries or results across launches, and search history.
- Searching chats, which stays in History.
- Reordering, hiding or customizing the sidebar's tabs.
- New shortcuts, or changes to existing ones, except Q8.
- The left sidebar, and the Tauri, headless, Android, Ink and Sublime clients.

## Decision log

| # | Decision | Why |
|---|---|---|
| Q1 | Search is a full tab after Explorer; the toggle goes; Find References goes with it; shortcuts and searching don't change, except ⌘⇧F over references (Q8) | Search was hidden one level down |
| Q2 | Magnifier for the tab, funnel for "Filter files" *(Explorer's part is replaced by `../right-sidebar-polish/spec.md`)* | One icon would mean two things a few pixels apart |
| Q3 | Search is remembered like any tab | The toggle was the only part that wasn't |
| Q4 | A click focuses the query, or the references while they are listed, and keeps query and results; only ⌘⇧F takes the editor selection | As the toggle did |
| Q5 | Explorer keeps its button row; Search's buttons move to the summary line *(Explorer's part is replaced by `../right-sidebar-polish/spec.md`)* | Explorer's don't fit the tab bar; Search's row would be empty |
| Q6 | The title is cut with "…"; the 240 px minimum stays | The icon's hover text has the full name |
| Q7 | The tab-layout spec is updated to match | It says the opposite |
| Q8 | ⌘⇧F always goes back to the text search with the query focused, also while references are listed. *(Added 2026-12-25, after the first review.)* | It showed the references without a query field, so there was nowhere to type |

## Further Notes

- The widths above were estimates from the icon and font sizes. Measured, "Source Control" needs about 297 px to show in full; the ticket has the 240 px layout.
- Q7 was agreed as a ticket under the tab-layout folder. The work got its own spec instead, as the find bar and flexible splits did, and the tab-layout spec points here.
