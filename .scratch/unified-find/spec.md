# Spec: One find bar

Status: ready-for-agent

Find looks and behaves the same in the chat, the text editor and the terminal: the chat's floating card, with replace in the editor. Find in Files takes the same styling.

- The **Decision log** records what was agreed with the maintainer on 2026-12-24. An implementation must not reopen those decisions silently.
- Items marked *(default)* were filled in by the spec author. They may change during implementation; record any change here.
- The work is split into tickets under `issues/`, numbered in dependency order.

## Behaviour

### The bar

- A card floats at the top right of the pane it searches. Opening it never resizes or scrolls what is under it.
- Its row is `[chevron] [ query … 3 of 12 | options ] ↑ ↓ ×`. The options are toggles inside the field's right edge.
- The chevron shows only where replace works. It opens a second row: a Replace field aligned under the query, and icon buttons for replace and replace all, each with a tooltip.
- The card is up to 420 px wide. In a narrower pane the field shrinks first, then the options collapse into one button with a menu, then the count goes. ↑, ↓ and × always stay. If they don't fit either, the bar is not drawn, and ⌘G still steps.
  - *(default)* The options button is tinted while any option is on.
- Two panes side by side can each show a bar.

### Options

| Surface | Regex `.*` | Case `Aa` | Whole word | Tool outputs | Replace |
|---|---|---|---|---|---|
| Chat | yes | yes | yes | yes | no |
| Editor, diff mode included | yes | yes | yes | no | yes |
| Terminal | yes | yes | yes | no | no |

- *(default)* The editor's option shortcuts (⌥⌘R / ⌥⌘C / ⌥⌘W, Alt elsewhere) work in all three, only while the bar has keyboard focus. The shell must still get them otherwise.

### Count and errors

- The count is `3 of 12`, or `No matches` in red. An empty query shows none.
- An invalid regex shows `Invalid pattern` in red and a red field border.

### Keys

- Enter and ⇧Enter step to the next and previous match, as do ⌘G and ⇧⌘G (Ctrl on Windows and Linux). Stepping wraps around.
  - *(default)* ⌘G and F3 step whichever searched surface is in front, wherever the keys are.
  - *(default)* The first step after opening goes to the current match if that isn't in view (tickets 02 and 03).
- Esc closes the bar and returns focus to what it searched. Enter and Esc never reach an approval card, in this pane or another.
  - *(default)* A bar that isn't drawn takes no keys. Where the pane in focus is too narrow for it, Esc closes the search once nothing that shows wants the key.
- ⌘F takes a one-line selection as the query. Otherwise it brings back the last query. Either way the query is selected.
  - *(default)* A selection of up to 1000 characters.
  - *(default)* ⌘F does nothing over images, previews and staged diffs.
  - *(default)* In the chat this covers selected transcript text only if the app can already read that selection; otherwise only the last query comes back. It can't: egui keeps the selected text to itself (ticket 01).
- ⌥⌘F (Ctrl+H as today elsewhere) opens the editor's bar with the replace row.
- A new query starts from the caret in the editor, at the newest match in the terminal, and at the first match in the chat.

### Matches are never hidden by the bar

- Stepping to a match scrolls it clear of the bar.
- A match at the top of the content can't scroll clear. In the terminal the bar moves to the bottom right while such a match is current.
  - *(default)* The editor does the same, but only where the bar would cover the match: for one beside it the bar stays at the top. The bar also goes to the bottom when it, or its Replace row, opens over the current match, since opening scrolls nothing (ticket 02).
  - *(default)* The chat does the same as the editor for a match too far up to scroll clear. Its bar is then above the composer.

### What is remembered

- The query and options are kept per chat, per terminal tab and per editor group until oxi quits. They are not shared or saved, and options start off.
- *(default)* Opening a chat from a History search result sets the query and turns the options off, so the match that was clicked is found.

### Chat

- A match is still a whole message, tinted as today.
- Options run on the message's Markdown source, one text block at a time. `^` and `$` match at line ends.
- Spaces at either end of the query count.
- *(default)* The words that the app already marks in the drawn text follow the options too (ticket 04).

### Terminal

- Rows that the terminal wrapped are searched as one line, and such a match is highlighted on every row it touches. A match never crosses a real line break.
- While output streams, the current match stays put and rescans stay limited to one every 250 ms.
  - *(default)* While the bar is open, a view that is scrolled back stays on its rows.
- *(default)* Text copied from the terminal has spaces where nothing was printed.
- The "Shell exited" / Restart note sits just below the bar while the bar is at the top.

### Find in Files

- It stays a form in the sidebar. Its fields and toggles use the bar's styling, and Replace all uses the bar's icon.
- Its confirmation, shortcuts, results and Find References don't change.

## Implementation notes

- The chat's bar is `render_chat_find_bar` in `src/app/conversation/find.rs`; the editor's is `src/app/file_explorer/find_replace.rs`, placed in `file_explorer/mod.rs`; the terminal's is `src/app/terminal_find.rs`, placed in `terminal_tabs.rs`.
- The shared bar belongs in `src/ui/`. It draws and reports what the user did (query changed, step, close, replace one, replace all). It doesn't know what it searches. Each surface keeps its own matches and stepping.
- `find_matches` and `FindOptions` in `file_explorer/support.rs` are the one matching engine. Move them out of the file explorer, since the chat and terminal will use them.
- `toggle_button`, `ToggleLabel` and `query_field` in `find_replace.rs` are also used by `project_search.rs`; move them with the bar.
- The chat's bar is an `egui::Area` in the foreground, so it must stay inside its pane's rect.
- `take_step_key` in `terminal_find.rs` handles ⌘G there; `commands.rs` limits Find Next / Previous to the editor today.
- Never build or start a program, example or probe that runs the oxi app, and don't run `#[ignore]`d tests: oxi relaunches its own executable. Use the `egui_kittest` harness and fakes.

## Testing

- Through the app in the harness: keys, focus after closing, narrow panes, two groups side by side, and an approval card beside an open bar.
- Matching (wrapped rows, wide characters, regex, whole word) as unit tests.
- Existing tests stay green. Those that pin the old look or placement change with it.

## Out of scope

Highlighting the matched words in the chat; find in browser pages, Markdown previews, PDFs and other read-only documents; list filters (History, Explorer, Settings, pickers, shortcuts, "Filter paragraphs…"); find in selection; search history; the Tauri, headless, Android, Ink and Sublime clients.

## Decision log

| # | Decision | Why |
|---|---|---|
| Q1 | One bar for chat, editor and terminal; Find in Files is only restyled; filters stay | Filters narrow a list instead of stepping through matches |
| Q2 | Top right of the pane, and matches are kept clear of it | The chat's place; the terminal no longer resizes |
| Q3 | A chevron opens the replace row, with icon buttons | Fits the card |
| Q4 | Regex, case and whole word everywhere | The same bar should offer the same options |
| Q5 | Same count, keys and reopening; starting points differ | Each start suits its content |
| Q6 | The chat keeps message-level matches | Word highlights need off-screen layout and Markdown mapping: a follow-up |
| Q7 | Options inside the field; 420 px | 340 px leaves about 80 px for the query |
| Q8 | The bar shrinks in steps | The chat's used to disappear |
| Q9 | Remembered per surface, for the session | — |
| Q10 | Wrapped terminal rows are searched as one line | Long paths and URLs were missed |
| Q11 | Chat options search the Markdown source, untrimmed | It is what is stored |
| Q12 | The terminal's restart note goes below the bar | Both sit at the top right |
| Q13 | Find in Files changes in styling and icon only | — |
| Q14 | Shared bar first, then one surface at a time; old bars are deleted as they are replaced | — |

This replaces the look and place of the find bar in `../terminal-tabs-only/spec.md` (section "Find", Q3).
