# 08: The shortcut in web pages

**What to build:** with a web page in use, ⌥⌘L / Ctrl+Alt+L and the palette command add the page's selected text, or a screenshot if nothing is selected.

**Blocked by:** 05, 06

**Status:** resolved

**Spec:** `../spec.md`. Sections "Keyboard and palette", "Browser". Decisions Q6, Q11, Q14.

## Acceptance

- [x] In a focused Chromium page the shortcut is oxi's, and the page never receives it.
- [x] With text selected, in the page or in one of its text fields, the chat gets that text with the page's title and URL. The system clipboard is not touched.
- [x] A password field's text is never added.
- [x] With nothing selected it does what the camera button does.
- [x] The palette command works with a page in front, on both engines.
- [x] The page's own right-click menu is unchanged.
- [x] Record under Comments what the shortcut does inside a focused native WebView, on the platforms you could test.

## Notes

- `src/app/browser_tabs/keys.rs` (`take_page_keys` decides which keys oxi keeps).
- `WATCH_COPY` (`src/browser/user_input.rs`) already reads the selection in fields and shadow roots, and skips passwords, but during a copy.
- A selection inside an iframe can't be read from the top page. Falling back to a screenshot is fine.

## Comments

### What landed

- `BrowserManager::selection` (`src/browser/selection.rs`) asks a page what is selected in it: `None`, `Text` or `TooLong`. A Chromium page answers after the input it still has queued, so keys typed just before the shortcut count.
- `src/app/browser_tabs/capture.rs` was `screenshot.rs`. `add_page_to_chat` is for the shortcut and the palette: the selected text, else a screenshot. `add_page_screenshot_to_chat` is still the camera's.
- The attachment is named `selection: localhost:3000`, with `Title: …`, `URL: …`, an empty line and the text in a code fence.
- `oxi_keeps` keeps ⌥⌘L / Ctrl+Alt+L, for both engines.

### What the page can answer

- Only a string of at most 512 KB is taken. A longer one is refused with a notice, and no picker opens. Any other answer counts as nothing selected. A page that hangs is given up on after 3 seconds.
- A password field counts as nothing selected, so a screenshot is added. The page draws bullets there. For a blurred one the engines return bullets as the page's selection; text of only bullets is ignored too.
- With the keyboard in an iframe a screenshot is added, even if the page around it still has a selection.

### In a focused native WebView

- **macOS (`WKWebView`):** the shortcut works, and the page sees no key. A selection by mouse, in a text field, in editable text and in shadow roots is added. No selection, a password or an iframe gives a screenshot.
- **Windows (WebView2): not run.** The code that takes the key there only type-checks. AltGr+L types `ł` on a Polish keyboard and Windows reports it as Ctrl+Alt+L, so with the right Alt the key stays the page's.

### Surprises

- A `WKWebView` drops the selection of its text (not of its fields) once anything else has the keyboard, so the palette found nothing selected. Oxi now runs a small script in the page before it loses the keyboard, and another that selects the text again when it gets it back. The first also runs at each click while the page has the keyboard. It leaves `window.__oxiSelected` in the page until then.
- A selection inside a shadow root doesn't come back this way: after the picker closes it is gone. The shortcut in the page adds it, but the palette adds a screenshot.

### What was run for real

- **Chromium:** a real headless Chrome, for reading the selection only: `live_browser_end_to_end_smoke_test` now covers fields, shadow roots, passwords, an iframe, the size limit, a hanging page, and that no copy event or clipboard command happens.
- **Native WebView on macOS:** a real window with a `WKWebView`, through a throwaway probe with made-up clicks and keys: the shortcut, and the palette opened with its button in the status bar, up to the picker. A right click reaches the page and opens the usual menu, with nothing of oxi's in it. The system clipboard didn't change. The window never was the active one.
- **Only with the fake Chromium:** the way from the key or the palette to the draft, that the page doesn't get the key, and the notice for too much text.

### Not covered

- A right click in a Chromium page wasn't tried. Nothing in this change touches how it gets there.
- The palette with a real Chrome in front: its two halves ran, the palette with the fake and the reading with the real one.
- Remembering the selection in a `WKWebView` has no automated test: the fakes have no native page.
- In the probe, one selection made by mouse right after a script had put the focus in an iframe gave a screenshot. With a real click in the iframe first, the text was added.

### Fixed after review

- The shortcut's and the palette's captures follow the same new rules as the camera's: see 06.
