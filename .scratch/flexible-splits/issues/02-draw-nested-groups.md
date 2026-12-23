# 02: Draw nested groups

**What to build:** the centre draws any split tree, with a divider for each split, and never hides a group.

**Blocked by:** 01, and ticket 27 of `../../tab-layout/issues/`

**Status:** resolved

**Spec:** `../spec.md`. Section "Resizing". Decisions Q9, Q10.

## Acceptance

- [x] Every group of a nested layout is drawn with its strip, content and focus line. Dividers and panes meet exactly, on whole points.
- [x] Dragging a divider resizes its two sides; nested panes keep their proportions. The drag stops when any pane would get below 300 × 200 px.
- [x] Double-clicking a divider evens out its row or column.
- [x] When the centre is too small, all groups stay visible and shrink in proportion. The 640 px rule, `narrow` and `SPLIT_MIN_W` are gone. The stored ratios are unchanged and come back with the space.
- [x] Below the minimum, a drag can't make a too-small pane smaller. Nothing panics or overlaps, down to a centre of 200 × 200 px with four panes.
- [x] Every group counts as visible for the unseen rule.
- [x] Only strips at the top of the centre keep clear of the window controls and drag the window. A strip lower down uses its full width.
- [x] Chats, terminals, editors, diffs and web pages work in any pane, and two of each kind at once.
- [x] Pressing a divider doesn't focus a pane.

## Notes

- `render_groups`, `render_divider`, `render_group` in `src/app/groups.rs`; `vertical_splitter` in `src/ui/chrome/primitives.rs`; `title_band` in `src/app/tab_strip.rs`.
- Record in Comments what looks bad below the minimum, such as the composer, the strip and the other chat's header and footer. The maintainer will decide what to do about it.

## Comments

What the next tickets build on, in `src/app/groups/arrangement.rs` unless said otherwise:

- **Where groups are (03, 04).** `OxiApp::arrangement()` (`groups.rs`) returns an `Arrangement`: `groups`, each `(GroupId, Rect)` in reading order with the strip included, and `dividers`. It places the current layout in the centre as last drawn, so it also works outside a frame, for a key or a palette command. It is empty before the first frame. A group's content is its rect without the top `TITLEBAR_H`.
- **The minimum (03, 05).** `PANE_MIN` is 300 × 200 px. `halves_fit(group_rect, side)` says whether both groups would have it if the group were split on that side; `half(group_rect, side)` is what the new group gets, for the highlight. `Layout::can_split` has the rules that don't depend on size. Today's drop on the right quarter uses all three, so it no longer splits a centre under 601 px wide.
- **Every group is shown.** `shown_groups()` is `Layout::groups()`. Nothing needs to ask whether a group is on screen.
- **Dividers.** `Divider::grab()` is where one can be grabbed: 2 px over the group before it and 6 px over the one after. `chrome::splitter` replaces `vertical_splitter` and draws both directions.
- **Strips.** `render_tab_strip(ui, group, at_top)`; `at_top` keeps clear of the window controls and drags the window.
- **Content is clipped below its strip.** Anything in an `egui::Area` isn't, so it has to stay in its group by itself. The transcript's jump button, "Approval needed", turn rail and image ✕ are left out where they don't fit. The chat's find bar gets narrower, down to about 200 px, and is then left out; ⌘F seems to do nothing there.

Choices:

- **How groups shrink.** See the *(default)* under "Resizing" in the spec. **For the maintainer to confirm:** in a direction too small for the minimums, the dividers don't move at all, so the spec's "but can make it larger" has no case there.
- A divider stops where any group on the side it shrinks would get below the minimum with the groups in that side keeping their proportions. With a small group nested in a side, that can be before the side itself is at its minimum.
- A press focuses its group before any group is drawn, not while that group is drawn. Otherwise a group drawn earlier would still show the old focus for a frame.
- A web page with no room under its toolbar isn't shown. A native page would otherwise cover the group beside it.

What looks bad below the minimum, seen in pictures from the test harness at 200 to 500 px:

- **Composer.** In a group 150 px high it covers most of the chat; at 100 px all of it, with its own top cut off. At 250 px wide its placeholder and model name are shortened; at 100 px only the send button is left.
- **Other chat.** At 150 px high the header and footer leave one line of transcript, at 100 px none. "Click to reply in this chat" isn't shortened: at 160 px wide it runs past its card and is cut at the group's edge.
- **Strip.** At 160 px wide the tab's name is cut; at 100 px "⌄" is pushed out, and under about 90 px no tab is visible. The top left group is worst when the sidebar is hidden: the window controls take most of its strip.
- **Web page.** Under about 200 px wide the toolbar's buttons and address overlap each other.
- A group under 38 px high is only a strip.

Tests:

- `groups/arrangement/tests.rs` covers where things go, without UI. `groups/content_tests.rs` draws every kind of tab at any size; its two size tests take about 8 s, so they moved others in time and exposed a race: `headless/tests.rs` ran turns while another test had Claude on a process-wide cooldown, and failed over to the next provider. Those five tests now hold `quota::TEST_LOCK`, as the others that use the quota board do.

Gaps:

- Seen only through the test harness, not in the running app. Native web pages aren't tested; the tests use a fake Chromium.
- Left to 04 to 06: `focus_other_group` still has its old name, "Send to both" and `placing.rs`, `from_chat.rs` and `shortcut.rs` still look for "the group that isn't this one", and the setting about pages an agent opens still says "With two groups side by side".
