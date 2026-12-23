# Spec: Add to Chat

Status: ready-for-agent

This spec is the single source of truth for the design.
- The **Decision log** records what was agreed with the maintainer on 2026-12-23. An implementation must not reopen those decisions silently.
- Items marked *(default)* were filled in by the spec author. The maintainer has not decided them one by one. They may change during implementation; record any change here.
- The work is split into tickets under `issues/`, numbered in dependency order.
- The terminal panel is gone since (`../terminal-tabs-only/spec.md`). What this spec says about terminals now holds for terminal tabs alone.

## Problem Statement

oxi can put some of what a user is looking at into a chat, but each surface does it its own way, and some can't do it at all.

- The editor has "Add Selection to Chat" (⌥⌘L / Ctrl+Alt+L). Without a selection it only shows a notice.
- The terminal panel has "Send to chat", "Send selection to chat" and "Send recent output to chat". "Send" suggests the message goes out, but the text is only attached to the draft.
- Terminal tabs have only "Copy" in their menu.
- The browser's camera button saves a PNG in oxi's data folder without saying where. Neither the screenshot nor the console can go to a chat.
- Files in the Explorer and in tabs have no such action.
- The user can't choose which chat gets the content. From the code, when the worktree has no chat tab the attachment goes to a composer nobody can see (`focus_current_chat_tab` does nothing then). This has not been reproduced yet.

## Solution

One action, **Add to Chat**, on every surface. It captures what the user is looking at, asks which chat should get it, attaches it to that chat's draft, and brings the chat forward ready for typing. It never sends a message.

## Behaviour

### Naming

- The action is "Add to Chat". Where something is selected it is "Add Selection to Chat".
- "Send to chat" and its variants go away.
- The native menu's entry and the palette command have one fixed label, "Add to Chat" *(default)*.

### What each surface adds

| Surface | With a selection | Without one |
|---|---|---|
| Editor | The snippet, named `path:start-end`, as today | The file (see "Files"); an untitled buffer's or the scratchpad's full text |
| Terminal tab | The selected text | The last 40 non-empty lines |
| Browser page | The selected text, with the page's title and URL (shortcut and palette only) | A screenshot of the visible area, with the page's title and URL |
| Browser camera button | A screenshot | A screenshot |
| Browser console button | n/a | All listed console messages and network errors, with the page's URL |
| Explorer file or folder, file tab | n/a | The file or folder (see "Files") |

### Files

- A file or folder inside the worktree becomes an `@path` mention in the draft.
- A file with unsaved changes is attached as text, from the buffer, since a mention would give the agent the version on disk.
- A file outside the worktree is attached as text, since a mention would not resolve.
- *(default)* Where a mention can't work, the rules the composer already has for dropped files apply (`attach_path` in `src/app/attachments.rs`): a path with a space is attached as text, images go as images, documents as their extracted text, and the existing size limits and refusals hold. In an SSH worktree, Explorer files are the server's, so they are mentioned and never read from the local disk.
  - *(default)* There, a path with a space is refused with the reason, unless the file is open: then its buffer's text is attached.
- *(default)* An open file that is gone from disk is attached as text, from the buffer.
- *(default)* In a diff that can be edited, only a selection can be added: without one, the editor's menu has no item and the shortcut asks for a selection. Staged changes and commits add nothing, and a notice says so.

### Choosing the chat

- Every Add to Chat opens a picker in the style of the command palette. It lists only chats of the active worktree, in this order:
  1. The current chat, preselected, so Enter confirms it
  2. "New Chat"
  3. The worktree's other open chats, most recent first
- Typing filters by title. Only then do archived chats appear, marked as archived. "New Chat" stays available while filtering *(default)*.
  - *(default)* The best match leads, archived or not. "New Chat" comes last, unless what is typed matches it too.
- Choosing an archived chat reopens its tab, which unarchives it.
- Orchestrator workers' chats and other view-only chats are never listed.
  - *(default)* If the current chat is one of them, "New Chat" leads and is preselected.
- With no chat open in the worktree, the picker is skipped and a new chat is created.
- Esc attaches nothing and returns focus to where it was.
  - *(default)* A click outside does the same, except that something it clicked keeps the focus it took.
- *(default)* The list doesn't change while the picker is open. If the chosen chat is gone by then, a notice says so and nothing is added.

### After choosing

- The chosen chat comes forward with its composer focused. Its existing draft and attachments stay; the new content is added after them.
- Only the chosen chat gets the content, even while "Send to both" is on *(default)*.

### Capture

- Content is captured when the action is triggered, not when a chat is chosen *(default)*. Later terminal output, edits or page changes don't alter it.
- A browser capture takes a moment, so the picker opens once it is done. Opening it earlier would also cover a native WebView, which oxi hides while something is over it.
  - *(default)* While a dialog or another picker is open, the finished capture waits for it to close. Leaving the worktree, closing the tab or opening Settings gives the capture up.
  - *(default)* One capture at a time: a second page's takes over from the first one's, and a notice says that the first page wasn't added.
- If a capture fails, the tab says so and no picker opens.
- If there is nothing to add (an empty terminal, an empty buffer), a notice says so and no picker opens.

### Limits

- The current limits stay: 8 images per message (`MAX_PENDING_IMAGES`) and 6 MB per image (`MAX_IMAGE_ATTACHMENT_BYTES`), checked against the chosen chat. When content can't be attached, a notice in that chat says why. Nothing is dropped silently.
- If a screenshot is refused, its title-and-URL text is not attached either *(default)*.
- *(default)* Text has one limit, 512 KB, whichever surface it comes from: a selection, a terminal's output, the console, a buffer or a page. More is refused when the action is triggered: a notice says so and no picker opens. A document's text keeps the limit dropped documents have, where the rest is cut.

### Browser

- The camera button's action becomes Add to Chat. It still saves the PNG to disk as today, including when the user then cancels the picker. Right-clicking it offers "Save Screenshot" only.
- Images have no name in the composer, so a short text attachment with the page's title and URL goes with each screenshot.
- The page's own right-click menu is left alone on both engines.

### Keyboard and palette

- ⌥⌘L / Ctrl+Alt+L works in the editor, terminals and web pages. The shell or a Chromium page no longer receives that key.
- In a native WebView the OS gives the page keys before oxi sees them, so the shortcut there is best effort. The toolbar button is the guaranteed route.
- The action applies to the surface with keyboard focus. *(default)* If none has it, it applies to the focused group's front tab; if that is a chat, to the other group's front tab while split. If that gives nothing to add, a notice says so.
  - *(default)* In a window too narrow for both groups, the hidden one doesn't count: the user can't see what would be added.
- *(default)* From the command palette, it applies to the surface that had focus before the palette opened.

## Implementation notes

- One module owns the path from captured content to a chat's draft; `src/app/add_to_chat.rs` is the natural place to grow it. A surface only builds the content and calls it. The module owns the picker request, the new chat, limits, notices and focus.
- Hold the captured content outside the composer while the picker is open. Chat rows shift, so name the target by `ChatRef` rather than by row index across frames.
- Drafts of chats not in front live on `Session` (`input_text`, `pending_images`, `pending_texts`); the front chat's live in `conv.composer`. Selecting a chat swaps them (`select_session_in_workspace`, `new_chat_at`), so select first, then attach to the composer.
- The picker is `src/app/file_explorer/file_picker.rs`. `chat_entries` and `rank_chats` serve `#` (⌘⇧O), which lists all projects and hides the current chat; that behaviour must not change.
- Browser work runs in the background and reports through `PageEvent` (`src/app/browser_tabs/pages.rs`). `BrowserManager::screenshot` returns a message for agents, not the image, so the app needs a way to get the bytes; the agents' tool output must stay the same.

## Testing

- Prefer tests through the app (the `egui_kittest` harness that the browser and tab tests use) that trigger the action and check the chosen chat's draft.
- Picker ordering and filtering are pure and get unit tests, like `rank_chats`.
- Every ticket keeps the existing tests green. Tests that look for the old labels are updated.

## Out of scope

Possible later: diffs, commits and search results; full-page screenshots; single console lines; chats in other projects; adding to several chats at once. The Sublime package and the Tauri frontend are not touched.

Diff tabs get no new menu item. Whatever ⌥⌘L does with a selection in a diff today must keep working.

## Decision log

| # | Decision | Why |
|---|---|---|
| Q1 | Cover terminal tabs, screenshots, the console, and Explorer and tab files; move the editor and the terminal panel (gone since) onto the shared path | Console errors are the most useful thing a browser tab can send, and mentions exist already |
| Q2 | "Add to Chat" / "Add Selection to Chat" everywhere | "Send" suggests the message goes out |
| Q3 | A chat picker with a "New Chat" option | The maintainer's choice, over always using the current chat |
| Q4 | No chat open: create one | Seeing an error and asking about it is a natural way to start a chat |
| Q5 | The chosen chat comes forward, composer focused | A question usually follows |
| Q6 | ⌥⌘L / Ctrl+Alt+L is global, with one palette command | One habit for every surface |
| Q7 | The camera adds to chat and still saves; save-only on right-click | "Screenshot saved" alone never said where |
| Q8 | The picker opens every time, current chat preselected | Shortcut then Enter is quick, and the target is always visible |
| Q9 | This worktree's chats only; archived ones only on search; no worker chats | Paths are relative to the worktree |
| Q10 | The palette-style picker | It works the same from a menu, a button or a key |
| Q11 | Without a selection, each surface adds its most useful content | The shortcut always does something |
| Q12 | Visible area only, with title and URL as text | The agent can't tell otherwise which page it sees |
| Q13 | One console button that adds everything listed | At most 200 messages and 100 network errors, and Clear trims first |
| Q14 | Best effort in native web pages; page menus left alone | The OS gives the page its keys first, and sites use their own menus |
| Q15 | Files and folders as `@path`; text if unsaved | Mentions are light, and the agent reads the current version |
