# 14: Two-group split

**What to build:** The centre can show two groups side by side, each with its own tab strip, within one worktree. This replaces today's Chat|Editor and Chat|Chat splits. Links clicked in a chat open beside it. Send to both and ⌘\ keep working.

**Blocked by:** 08 (Per-chat transcript: contract); 13 (Diff and commit tabs with preview)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 5, 15 (Open in split view), 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 88, 91. Decisions Q5, Q17, Q23, Q24/Q45, Q39, Q51, Q65.

**Code map:** `../code-map.md`, sections: Framework and layout (split_view); State being replaced (split fields, SplitView, pending split); Existing tests and demos to update.

- [ ] Split Right, Move to Other Group, dragging a tab to the right quarter, and "New chat side by side" create the second group; dragging moves and reorders tabs between strips.
- [ ] Closing or moving a group's last tab collapses the split; Merge groups moves the second group's tabs to the end of the first.
- [ ] A link in a chat (file reference, turn-change card, agent "open file") opens in the other group when split, moving the tab if it is open in the chat's group; Go to Definition, Find References and ⌘P open in the current group.
- [ ] Send to both appears only when both active tabs are chats you can send to (Q65); ⌘\ moves focus between groups.
- [ ] Below 640 px of centre width the second group is hidden but kept, ⌘\ toggles which group shows, and routing into it reveals it.
- [ ] "Open in split view" is offered only for chats in the current worktree; "New work tree chat side by side" becomes "New work tree chat" (Q39).
- [ ] The sidebar lists group A's chat tabs before group B's.
- [ ] Groups and the split ratio are saved per worktree and restored; the old Chat|Editor and Chat|Chat split code is removed.
- [ ] Split view tests and the demos are updated.
