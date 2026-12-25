# 03: Every chat pane shows its composer

**What to build:** Every chat on screen shows its full composer and a live transcript. One press anywhere in a pane focuses it and does what was pressed. The header, the "Click to reply" footer and the click layer over the transcript are gone.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `../spec.md`: Implementation Decisions, "Drawing", "Focus" and "Shared items". User stories 1–26, 30, 31. Decisions Q1–Q4, Q6, Q10.

- [ ] There is one way to draw a chat pane, for the current chat and the others.
- [ ] One click in another chat's field puts the caret there; one click on its Send, Stop or model button acts on that chat only.
- [ ] One click on a link in another chat's transcript opens it, and one drag selects text there.
- [ ] A press on a button that was disabled when pressed only focuses the pane, also when review comments are waiting.
- [ ] Scrolling and hovering don't focus.
- [ ] Moving the focus moves neither transcript nor composer when no shared item is shown.
- [ ] Only the current chat's composer has the caret and the focus border; none has while a file, terminal or web page has the focus.
- [ ] Stashed drafts and review comments show only in the current chat's composer. The connection notice and worktree setup show in every composer of the worktree.
- [ ] The room at the transcript's end and the find bar's place use that chat's composer.
- [ ] In panes under the minimum size nothing panics or is drawn outside its pane.
- [ ] Tests that expect the header, the footer or a hidden model are replaced. The tab-layout code map describes the new pane.
