# 14: Two-group split

**What to build:** The centre can show two groups side by side, each with its own tab strip, within one worktree. This replaces today's Chat|Editor and Chat|Chat splits. Links clicked in a chat open beside it. Send to both and ⌘\ keep working.

**Blocked by:** 08 (Per-chat transcript: contract); 13 (Diff and commit tabs with preview)

**Status:** resolved

**Spec:** `../spec.md`. User stories 5, 15 (Open in split view), 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 88, 91. Decisions Q5, Q17, Q23, Q24/Q45, Q39, Q51, Q65.

**Code map:** `../code-map.md`, sections: Framework and layout (split_view); State being replaced (split fields, SplitView, pending split); Existing tests and demos to update.

- [x] Split Right, Move to Other Group, dragging a tab to the right quarter, and "New chat side by side" create the second group; dragging moves and reorders tabs between strips.
- [x] Closing or moving a group's last tab collapses the split; Merge groups moves the second group's tabs to the end of the first.
- [x] A link in a chat (file reference, turn-change card, agent "open file") opens in the other group when split, moving the tab if it is open in the chat's group; Go to Definition, Find References and ⌘P open in the current group.
- [x] Send to both appears only when both active tabs are chats you can send to (Q65); ⌘\ moves focus between groups.
- [x] Below 640 px of centre width the second group is hidden but kept, ⌘\ toggles which group shows, and routing into it reveals it.
- [x] "Open in split view" is offered only for chats in the current worktree; "New work tree chat side by side" becomes "New work tree chat" (Q39).
- [x] The sidebar lists group A's chat tabs before group B's.
- [x] Groups and the split ratio are saved per worktree and restored; the old Chat|Editor and Chat|Chat split code is removed.
- [x] Split view tests and the demos are updated.

## Comments

- Landed: `src/app/groups.rs` replaces `split_view.rs`. The centre draws the layout's groups (`render_groups`), each with its own strip and its active tab; the current chat (Q62) shows with the composer in whichever group it is, another chat as a transcript that a click focuses. Layout gained `Command::Resize(ratio)` (the divider, kept in 0.1–0.9) and `Command::FocusOtherGroup`. Split Right / Move to Other Group and Merge Groups are in every tab's menu; a tab dropped on the other strip moves there (`Command::Move`), on the centre's right quarter splits (`Command::Split`). The chat header offers "New chat side by side" (or "Merge groups" while split) and the Send to both toggle (Q65). Chat links (Markdown file links, the tool-output link, the turn-change card) go through `routed_from_chat` → `Command::Route`; every other open stays `Place::Active`, the focused group. Below 640 px only the focused group shows; ⌘\ swaps it, and routing focuses (so reveals) its target. Unseen "looking" is each shown group's active chat; `SplitView.partner_drawn` is gone. `SplitView`, `pending_split`, the editor's `split_*` fields, the Chat|Editor toggle and `focus_target` are removed.
- Deviation: when both groups show a file, diff or commit, only the one the editor follows (`editor_tab()`: the focused group's, else the other's) is a live editor; the other shows its name and "Click to show it here". The editor still draws one document at a time (`editor.active`, and 13's diff swap). A live second editor is follow-up work. (Done in ticket 27: every group has a live editor.)
- Deviation: the non-current chat beside keeps 08's click catcher (a preview until focused; right-click menus and approval keys still reach it). Only the current chat's transcript takes clicks, so 08's per-frame egui data (`open_subagent`, `subagent_links`, Fork/Rewind takes) needs no per-chat keying yet.
- "Agent open file": no separate path exists today; chat links, the tool-output link and the turn-change card are routed.

- Review fix (S1): the divider now keeps the ratio in 0.2–0.8, the same bounds reconcile step 10 applies on load (`layout::MIN_SPLIT_RATIO`, `clamp_split_ratio` in `model.rs`; `split_ratio_bounds` in `groups.rs` respects it too), so a dragged ratio survives a restart unchanged (`a_dragged_split_ratio_survives_a_restart_unchanged`).

- Resolved: merged into `andreeib/tab-layout` in `94bfcd1`; code review fixes in `3487445`.
