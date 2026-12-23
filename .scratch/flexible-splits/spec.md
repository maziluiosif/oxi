# Spec: Flexible splits

Status: ready-for-agent

This spec is the single source of truth for the design.
- The **Decision log** records what was agreed with the maintainer on 2026-12-23. An implementation must not reopen those decisions silently.
- Items marked *(default)* were filled in by the spec author. They may change during implementation; record any change here.
- The work is split into tickets under `issues/`, numbered in dependency order. Ticket 27 of `../tab-layout/` (a live editor in each group) is a prerequisite.
- It replaces parts of `../tab-layout/spec.md`; see the end of this file.

"Group" and "pane" mean the same thing here: a tab strip and the content of its active tab.

## Problem Statement

The centre shows at most two groups, side by side. Dragging a tab to the right quarter of the centre is the only drag that splits, and the new group always goes on the right.

- A terminal can't sit under a chat.
- A chat, a file and a terminal can't be seen together, nor can three agents.
- The user can't choose which side a tab goes to.

## Solution

Any pane can be split on any side, as often as there is room. Dragging a tab over a pane shows where it will go: an edge splits the pane, the middle moves the tab into it.

## Behaviour

### Dropping a tab

- A pane's content has five zones. The left, right, top and bottom 20% split the pane on that side; the rest is the middle. In the corners, left and right win.
- The middle of another pane moves the tab there, last in its section (pinned or not), as today. The middle of the tab's own pane does nothing.
- The tab strip is not part of the zones. Dropping there orders tabs, as today.
- While dragging, the area the tab will take is highlighted: half the pane for an edge, the whole content for the middle.
  - *(default)* The highlight is measured on the panes as drawn. If the drag empties the tab's old pane, that pane then goes away and its neighbours grow into the space.
- An edge is offered only if both halves would be at least 300 px wide and 200 px high, strip included. An edge that isn't offered acts as the middle *(default)*.
- A pane's only tab can't split its own pane. It can be dropped on another pane's edge, which rearranges the layout.
  - *(default)* An edge isn't offered when the drop would leave the layout as it is, such as a pane's only tab on the facing edge of the pane next to it.
- *(default)* The first 18 px below the strip of the tab's own pane don't split, so a clumsy click on a tab doesn't (as in Orca).
- *(default)* Esc, or a drop outside every zone, changes nothing.
- There are no zones along the outer edge of the whole centre.

### The layout

- Splits nest in any mix of side by side and top and bottom. The number of panes isn't limited.
- A new pane takes half of the pane it splits. No other pane changes size.
- A tab exists once per worktree. Splitting moves it and never duplicates it.
- A pane whose last tab closes or moves away is removed, and what it was split from takes its space. If it had the focus, the most recently focused remaining pane gets it.
- The layout is saved per worktree. Existing layouts load unchanged.
- *(default)* Reading order is the order of the split tree: left before right, top before bottom. The sidebar lists chat tabs in that order.

### Resizing

- A divider resizes the two sides it separates. Panes nested in a side keep their proportions.
- A drag stops when any pane would get smaller than 300 × 200 px.
- Double-clicking a divider makes every pane or nested split in that row or column equally large. With two panes, that is an even split, as today.
  - A row is the longest run of side-by-side splits directly inside each other; a column likewise.
- When the centre is too small for the minimums, all panes stay visible and shrink in proportion. Nothing is ever hidden. Then a drag can't make a pane that is under the minimum smaller, but can make it larger.
  - Shrinking stores nothing: the proportions come back with the space.
  - *(default, added by ticket 02)* Width and height are judged separately. While a direction has room for every minimum, no pane is drawn under it. When it hasn't, the panes shrink from the minimum by the same factor, not from their stored sizes. Otherwise a divider would jump as the window crosses the threshold: at a stored 70/30, from 300/300 px to 420/180 px.
    - So in a direction that is too small, every pane is under the minimum and its dividers don't move: making one pane larger would make another smaller. "Can make it larger" then only holds for the other direction, such as making a too-narrow pane taller.
  - How very small panes should behave is left open; see "Out of scope".

### Focus

- ⌘\ (Ctrl+\) goes to the next pane in reading order and wraps around. It is called "Focus Next Group".
  - *(default, added by ticket 04)* On macOS it also leaves a focused terminal. Elsewhere Ctrl+\ stays the shell's there, as before: it quits the running program, so the cycle ends in a terminal. The palette's command and Ctrl+` lead out of it.
- The palette also has "Focus Group Left", "Right", "Above" and "Below", without default keys. They go to the pane that touches the focused one on that side; if several do, to the most recently focused one *(default)*. At the edge they do nothing.
- A press anywhere in a pane focuses it, as today.

### The other group

Several actions open something in "the other group". With more than two panes, that is the most recently focused pane other than the source: the chat's pane for links and agents, the focused pane otherwise.

*(default)* The order isn't saved. After a restart, panes not focused yet come last, in reading order.

| Trigger | One pane | Two or more |
|---|---|---|
| Link in a chat, turn-change card, agent "open file" | active pane | other group. A target open in the chat's own pane moves there; one open in a third pane is shown where it is |
| "Open in terminal" on a chat's command | active pane | other group |
| `/browser <url>`, a PDF link | active pane | other group |
| Page opened by an agent | background tab | front of the other group, under the conditions of Q73 in `../tab-layout/spec.md` |
| ⌥-click in Explorer or Source Control | splits right | other group |
| "New Chat Side by Side", "Open in split view" | splits right | other group |
| "Move to Other Group" | not shown | other group |

- Only a drag, "Split Right" and "Split Down" add a pane beyond the second.
- *(default)* An action that splits right with one pane does so even if the centre is too narrow for the minimum, as today. The panes then shrink.
- *(default)* ⌥⌘L (add to chat), which looks beside a chat for something to add, looks through the other panes in the same order.

### Menus and palette

- A tab's menu has "Split Right" and "Split Down", which split its own pane, and "Move to Other Group" when there are two or more panes.
  - The splits are disabled, with a reason on hover, for a pane's only tab and when the halves would be too small.
- The palette has "Split Right" and "Split Down" for the active tab.
- Merging:
  - With two panes: "Merge Groups", as today. The second pane's tabs go to the end of the first.
  - With three or more: "Merge into Other Group" moves this pane's tabs to the end of the other group and removes the pane. "Merge All Groups" puts every tab into the first pane, in reading order.
  - The tab in front of the user stays in front, and pinned tabs stay first. If two previews meet, the incoming one becomes permanent, as today.
- There is no "Close Group": closing a chat tab archives the chat, so one click could archive several.

### Send to all

- "Send to both" is offered when the current chat and at least one other pane show a chat you can send to. Panes showing anything else don't matter. View-only owned chats don't count, as today.
- It reaches every such chat. It says "Send to both" for two and "Send to all (3)" for three.
- *(default)* The toggle stays on as panes come and go, and applies whenever it is offered.
  - *(default, added by the review)* While it is on, the composer always shows it where a prompt goes to every chat. Where there is no room for "Send to all (3)" it says "✓ all (3)", then "✓ 3", and before that goes too, the microphone and the model selector do. In a pane under about 145 px wide nothing fits, and the prompt goes to the current chat only. While it is off, a narrow composer leaves it out, as before.
- Each chat uses its own agent and model, and slash commands go to the current chat only, as today.
- *(default, added by ticket 06)* A prompt the current chat can't take now, for example while it compacts, stays in the composer and reaches no chat. Otherwise the others would get it twice when it is sent again.

## Implementation notes

- **Model.** `SplitNode` (`src/app/layout/model.rs`) is already a tree, but without a direction, and `add_group` always wraps the root. `set_ratio`, `split_ratio` and `other_group` know only the root split or two groups. Dividers need a stable way to name a split.
- **Ratios.** `MIN_SPLIT_RATIO` keeps every stored ratio within 0.2–0.8. Six equal panes in a row need a ratio of 1/6, so the stored bounds must be wider *(default: 0.05–0.95)*. The pixel minimum is what limits a drag.
- **Persistence.** `NodeDto::Split` in `persist.rs` already has `dir`, always `"h"`. Top and bottom is `"v"`.
- **Loading.** `fold_extra_groups` in `reconcile.rs` folds every group after the second into the second. It must go. The clamp in reconcile step 10 must cover nested splits.
- **Drawing.** `render_groups` in `src/app/groups.rs` matches on one or two groups. `narrow` and `SPLIT_MIN_W` go; `shown_groups` becomes every group.
- **Title bar.** The strip is drawn in the title-bar band, and `title_band` in `tab_strip.rs` keeps clear of the window controls. Only panes at the top of the centre are in that band. Strips lower down need no such room and must not drag the window.
- **Dividers.** `vertical_splitter` is in `src/ui/chrome/primitives.rs`. There is no horizontal one yet.
- **Recency.** `latest_tab` in `layout/ops.rs` tracks tabs. Check whether pane recency can follow from it before adding a second record.
- **Finding the other group.** Besides the layout commands, `browser_tabs/placing.rs`, `terminal_tabs/from_chat.rs` and `groups.rs` each look for "the group that isn't this one". They should all ask the layout.
- **Web pages.** Native pages sit above everything oxi draws and are hidden during a tab drag. The zones rely on that.
- Never build or start a program, example or probe that runs the oxi app, and don't run `#[ignore]`d tests: oxi relaunches its own executable. Use the `egui_kittest` harness and fakes.

## Delivery

No version offers a third pane or a top/bottom split before live editors (tab-layout ticket 27), the model (01) and the drawing (02) are in. Until then the new commands are reachable from tests only, so each ticket can ship by itself.

## Testing

- Splitting, merging, focus order, "the other group" and ratios are pure layout logic: test them in `src/app/layout/tests.rs`. The random-command test there should cover the new commands and check the invariants on nested trees.
- Test the zones as a pure function of the pane, the pointer and the tab's source.
- Test drags, dividers and drawing through the harness, as in `src/app/groups/pane_tests.rs`.
- Test loading in `persist/tests.rs` and `reconcile/tests.rs`: today's files, nested trees and damaged ones.
- With two panes side by side, everything not named in this spec behaves as before. Existing tests change only where a decision here replaces theirs (the 640 px rule, the ratio bounds, folding extra groups).

## Out of scope

- How panes below the minimum size should adapt. They must not panic, overlap or lose their dividers; the maintainer will decide the rest after using it.
- Zones along the outer edge of the centre.
- Temporarily maximising a pane.
- The same file in two panes.
- Dragging a whole pane, or the point where dividers meet.
- Splits across worktrees or windows.
- The headless, Android, Tauri, Ink and Sublime clients.

## Decision log

| # | Decision | Why |
|---|---|---|
| Q1 | Five zones per pane: 20% edges split, the middle moves | Orca, Zed and VS Code share the basic model |
| Q2 | No zones along the outer edge of the centre | The same layouts can be built pane by pane, and a second set of edges makes drops harder to predict |
| Q3 | No limit on panes; a split needs 300 × 200 px for each half | The limit follows the screen |
| Q4 | Live editors in every pane first | Three files would otherwise show one editor and two placeholders |
| Q5 | "The other group" is the most recently focused other pane | Same as today with two, and needs no setup |
| Q6 | "Send to both" becomes "Send to all" | Panes showing files or terminals shouldn't prevent it |
| Q7 | A split moves the tab | Two views of one file are a separate feature |
| Q8 | A new pane takes half of the pane it splits | It matches the preview, and nothing else moves |
| Q9 | Double-clicking a divider evens out its row or column | Repeated halving gives 50/25/25 |
| Q10 | **Panes are never hidden; they shrink below the minimum** | The maintainer's choice, over hiding the pane used least recently. To be revisited after use |
| Q11 | ⌘\ cycles; focus by direction is in the palette, without keys | ⌥⌘-arrows are taken, and ⌘K sequences only work in the editor |
| Q12 | The menu has Split Right, Split Down and Move to Other Group | Left and up by dragging only keeps it short |
| Q13 | Merge into Other Group and Merge All Groups; no Close Group | Closing a chat archives it |
| Q14 | Focus goes to the most recently focused remaining pane | The first pane may be across the screen |
| Q15 | "Beside" actions reuse the other group once split | The layout never grows by surprise |
| Q16 | No maximise yet | It is independent of the rest |

This replaces, in `../tab-layout/spec.md`, Q5, Q17 and Q23 (except that a tab exists once per worktree and an emptied group collapses), user stories 61, 62, 66, 69, 70 and 71, and the 640 px rule. It refines Q24/Q45, Q67 and Q73 for more than two groups.
