# 08: The shortcut in web pages

**What to build:** with a web page in use, ⌥⌘L / Ctrl+Alt+L and the palette command add the page's selected text, or a screenshot if nothing is selected.

**Blocked by:** 05, 06

**Status:** ready-for-agent

**Spec:** `../spec.md`. Sections "Keyboard and palette", "Browser". Decisions Q6, Q11, Q14.

## Acceptance

- [ ] In a focused Chromium page the shortcut is oxi's, and the page never receives it.
- [ ] With text selected, in the page or in one of its text fields, the chat gets that text with the page's title and URL. The system clipboard is not touched.
- [ ] A password field's text is never added.
- [ ] With nothing selected it does what the camera button does.
- [ ] The palette command works with a page in front, on both engines.
- [ ] The page's own right-click menu is unchanged.
- [ ] Record under Comments what the shortcut does inside a focused native WebView, on the platforms you could test.

## Notes

- `src/app/browser_tabs/keys.rs` (`take_page_keys` decides which keys oxi keeps).
- `WATCH_COPY` (`src/browser/user_input.rs`) already reads the selection in fields and shadow roots, and skips passwords, but during a copy.
- A selection inside an iframe can't be read from the top page. Falling back to a screenshot is fine.

## Comments
