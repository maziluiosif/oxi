# 03: Every chat pane shows its composer

**What to build:** Every chat on screen shows its full composer and a live transcript. One press anywhere in a pane focuses it and does what was pressed. The header, the "Click to reply" footer and the click layer over the transcript are gone.

**Blocked by:** 02

**Status:** resolved

**Spec:** `../spec.md`: Implementation Decisions, "Drawing", "Focus" and "Shared items". User stories 1–26, 30, 31. Decisions Q1–Q4, Q6, Q10.

- [x] There is one way to draw a chat pane, for the current chat and the others.
- [x] One click in another chat's field puts the caret there; one click on its Send, Stop or model button acts on that chat only.
- [x] One click on a link in another chat's transcript opens it, and one drag selects text there.
- [x] A press on a button that was disabled when pressed only focuses the pane, also when review comments are waiting.
- [x] Scrolling and hovering don't focus.
- [x] Moving the focus moves neither transcript nor composer when no shared item is shown.
- [x] Only the current chat's composer has the caret and the focus border; none has while a file, terminal or web page has the focus.
- [x] Stashed drafts and review comments show only in the current chat's composer. The connection notice and worktree setup show in every composer of the worktree.
- [x] The room at the transcript's end and the find bar's place use that chat's composer.
- [x] In panes under the minimum size nothing panics or is drawn outside its pane.
- [x] Tests that expect the header, the footer or a hidden model are replaced. The tab-layout code map describes the new pane.

## Comments

- `render_chat(ui, key)` draws every chat pane. The separate way for other chats, with its header, footer and click layer, is gone. Links remember the chat that opened them, so they open beside that chat.
- **The round button does what it was when pressed.** Making a chat current can turn its button from disabled to Send (review comments then wait to be sent), or from Stop to Queue. A press on a disabled button only focuses, and a press on Stop stops.
- **Tab into another chat's field** makes that chat the current one.
- **Small panes.** A composer that doesn't fit is cut off at the pane's edge, but a click where the hidden part would be, on the tab strip or in the pane below, used to give it the keyboard. Only its visible part counts now.
- With stashed drafts or review comments, the composer of the chat that becomes current grows by those rows (Q10). Its buttons stay where they are.
- Checked with the harness only. The app itself was not run.
