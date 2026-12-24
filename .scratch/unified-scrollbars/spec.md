# Spec: Unified scroll bars

Status: ready-for-human

Every scroll bar in the egui app looks and behaves like the chat's, and has room of its own. Agreed with the maintainer on 2026-12-24.

## Behaviour

- A bar is hidden until the pointer is over what it scrolls. It is 3 px wide, 6 px under the pointer, and its handle is at least 24 px long.
- A grabbed handle stays under the pointer. A click beside it centres it there. There is no bar when nothing scrolls.
- What scrolls keeps an 8 px lane free for its bar, always, so nothing moves when a list starts to overflow. The lane has the background of the content.
- Padding that is already empty right of a list counts towards the lane.

| Surface | Bars |
|---|---|
| Lists, panels, popups, documents | egui's own bar, in the lane |
| Text editor | Text, minimap, lane |
| Diff editor and patches | Text, change marks (always visible, a click jumps there), lane |
| Editor and diffs without soft wrap | Also a lane under the text, one per pane that scrolls on its own |
| Diffs in the chat | A lane under the rows |
| Terminal | A lane beside the grid; no bar without scrollback or in a full-screen program |
| Chat transcript | As before: its column already leaves room |
| Tab strip, the model picker's icons | No bar and no lane |

The Tauri frontend is not included.

## Code

- `src/theme/style.rs` has the look, and reserves the lane through `content_margin`.
- `src/ui/scrollbar.rs` has `LANE`, `Bar` (the same bar where egui can't draw one), `show_in_padding` (the bar sits in padding beside the list) and `show_both_ways` (an area that scrolls both ways).
- `src/ui/diff_view/ruler.rs` has the change marks and bar that both diff views share.

## Decisions made while building

- The left sidebar's bar stays clear of the strip that resizes the sidebar, so its rows are 2.5 px narrower.
- Centred previews (Markdown, documents) centre beside the lane, 4 px left of before.
