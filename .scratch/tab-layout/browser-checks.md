# Browser checks for a person

What tests can't reach in tickets 31 and 33–36, and in the fixes after their review. Use a debug or release build of oxi with a project open. Tick a box when the result is as described; put what you saw instead on the ticket named at the end of the line.

The backend is **Settings › Built-in browser**. "Native" is WKWebView on macOS and WebView2 on Windows.

## macOS, native backend

### Tabs and pages

- [ ] **M1.** Open pages with "+" › Browser, `/browser` and `/browser <url>`, in two worktrees. Switch between them, then close them. → Each tab shows its own page. A closed tab's page is gone, and the others stay. (31, 33)
- [ ] **M2.** Open a new browser tab and type; then click in the page and type. → The first text goes to the address bar, the second to the page. (33)
- [ ] **M3.** With a page in front, open in turn: Settings, a dialog, the shortcuts sheet, the activity log window. Then drag a tab. → The page hides under each, and comes back after it. (31, 33)
- [ ] **M3b.** With a page in front, open "+", "⌄", a tab's context menu, a menu with a submenu, and the sidebar's sort menu. Pick an item over the page; open one again and click the page beside it. → The page stays, with the menu whole over it. The item works, the click beside it only closes the menu, and the cursor doesn't follow the page's links meanwhile. (33)
- [ ] **M3a.** With a page in front, rest the pointer on the page's toolbar buttons, on a tab, and on things beside and below the page; then save a screenshot or copy something for a toast. → Tooltips and toasts show whole over the page, which stays and doesn't flicker. (33)
- [ ] **M4.** Click a `target=_blank` link. → The new page's tab opens right after the first one, in front. (31, 33)
- [ ] **M5.** Use reload, screenshot and DevTools, and drop a file on a page that takes files. → Each works, and the saved screenshot shows the page. (33)

### Pages that close themselves

Use the page's console (DevTools) for `window.close()`.

- [ ] **M6.** Run it in a page opened by a link or by `window.open`, also after following a link there. → The tab closes. (review)
- [ ] **M7.** The same with that tab pinned. → It closes too. (review)
- [ ] **M8.** Run it in a page you opened yourself and then followed a link in. → Nothing closes. (review)

### Hidden pages

- [ ] **M9.** Start an upload of more than 10 minutes, and look at a chat or another worktree meanwhile. → It goes on at its usual speed, and is done when you come back. (review)

### Two pages side by side

- [ ] **M10.** Put a page in each group, both with a video or an animation. Drag the divider. → Both play, each inside its own group, and both follow the divider. (31, 33, 34)
- [ ] **M11.** Click, scroll and type in each. → It goes to the page under the pointer, and typing to the one clicked last. (34)
- [ ] **M12.** With the caret in the composer, click into the page of the other group. → The accent line moves to that group. (34)
- [ ] **M13.** Press ⌘\ repeatedly, with a page in one group and a page, then a chat, in the other. Then select a page's tab in the strip. → What comes to the front takes typing at once: the page, or the chat's composer. (34)

### Keys in a page

- [ ] **M14.** Press ⌘N, ⌘T, ⌥⇧⌘B, ⌥⌘N, ⌘W, ⌘⇧T, Ctrl+Tab, ⌘⇧], ⌘⇧[ and ⌘1–9. → They act on oxi's tabs, and the page sees none. (34)
- [ ] **M15.** In a text field: copy, cut, paste, undo, redo, select all, Esc, Tab and the arrows. → They work as in a browser. (34)
- [ ] **M16.** Press ⌘F and ⌘K on a site that uses them. → The site gets them, and oxi doesn't react. (34)
- [ ] **M17.** Type an accent with a dead key, and text with an input method. → Both compose in the page. (34)
- [ ] **M18.** Open DevTools in a page and type in its console, with a page in each group too. Drag the divider, switch tabs and come back. → DevTools stays inside its own tab, hides with it, and keeps the text. (34)

### After a restart

- [ ] **M19.** Quit with pages open and start again. → The tabs are back with their titles. Each page loads when its tab is first shown. (36)
- [ ] **M20.** Open an address whose server isn't running, also as a restored tab. Start the server and press Reload. → An error first, then the page. (36)
- [ ] **M21.** Settings › Reset session with pages open. → The tabs stay, and each loads again when shown, signed out. (36)

### Agents

- [ ] **M22.** Ask a Claude chat and a Codex chat, in the same worktree, to each open a different page and work in it. → Each works in its own page, in a tab that doesn't take the focus. (35)

## Windows, native backend

Nothing of the Windows code has been run, only type-checked.

- [ ] **W1.** Do M1–M13 and M15–M22, with Ctrl for ⌘. → The same results. Look at the screenshot in M5 especially: they are new here. (31, 33–36, review)
- [ ] **W2.** In a page, press Ctrl+N, Ctrl+T, Ctrl+Alt+Shift+B, Ctrl+W, Ctrl+Shift+T, Ctrl+Tab and Alt+1–9. → They act on oxi's tabs, and the page sees none. (34)
- [ ] **W3.** With the caret in a page, switch to another app and back, and type. → The text goes to the page. (34)
- [ ] **W4.** Ask an agent for a screenshot of its page while its tab is in the background. → A picture of the page, or an error within 15 s. Note which: WebView2 may not draw a hidden page. (review)

## Chromium backend

Do these on macOS or Windows with the backend set to Chromium, and on Linux, which has no other. Tests cover the rest against real Chrome.

- [ ] **C1.** Do M14, or W2 off macOS. → The same results. (34)
- [ ] **C2.** Do M15 and M16. → The same results. (34)
