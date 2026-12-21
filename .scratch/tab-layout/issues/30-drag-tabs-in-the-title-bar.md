# 30: Drag tabs in the title bar

**What to build:** since the tab strip moved into the title bar (ticket 29), dragging a tab on macOS moves the window instead of the tab. Drags that start on a tab, or on any other widget in the title band, go to oxi again; only the band's empty space moves the window. A dragged tab can also be dropped after the last tab of either strip, or onto the other group's content. A copy of the tab follows the pointer while you drag.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. User stories 62, 64, 135. Decision Q67.

**Code map:** `../code-map.md`, sections: The tab strip, Two groups, Window chrome.

- [x] On macOS, a drag that starts on a tab, "+", "⌄" or any other widget in the title band never moves the window. AppKit stops moving the window from its title-bar area. oxi's own drag strip still moves it from empty band space, and a double-click there still zooms. Windows and Linux are unchanged.
- [x] Empty strip space between the last tab (or "+") and "⌄" moves and zooms the window like any other empty band space.
- [x] Dropping a tab on a strip's empty space after its last tab puts it last in that strip, among its own section (pinned or not). That is a reorder in its own strip, or a move into the other group's strip. While it would move the tab, the insertion line shows after the last tab.
- [x] In a split, dragging a tab over the other group's content highlights that content, and a drop there puts the tab last in that group, among its own section. Both directions work. Over its own group's content nothing lights up, and a drop there does nothing. With a single group, the right quarter still splits.
- [x] Moving the only tab of a group into the other group closes the split.
- [x] While a tab is dragged, a semi-transparent copy of it follows the pointer and the cursor is a grabbing hand. The insertion line stays.
- [x] Dropping anywhere else (the sidebars, the status bar, outside the window) leaves the tab where it was.

## Comments

- Decided with the user. Keep the strip in the title bar rather than move it back below. Empty strip space acts like the title bar (drag moves, double-click zooms) rather than opening a new tab. A tab's own group's content takes nothing.
- **What landed.** `src/app/macos_title_bar.rs` (`keep_title_bar_drags`, called once from `logic` beside `macos_dnd::install_for_frame`) adds `mouseDownCanMoveWindow` → NO to winit's view class. `drop_after_last_tab` and `paint_dragged_tab` are in `tab_strip.rs`; `drop_tab_on_a_group` replaces `drop_tab_on_the_right` in `groups.rs`. Tests: `groups/pane_tests.rs` (end of either strip, the other group's content, the dragged copy and grabbing hand, and on macOS that a tab never starts a window drag while empty band space does) and `tab_pins/tests.rs` (sections).
- **Checked by a person (2026-12-22):** in the real app on macOS, dragging a tab no longer moves the window, while dragging empty band space still moves it and a double-click there zooms. Tests cannot reach AppKit's title-bar drag.
- **Follow-up from manual testing:** the insertion line sat 1 px inside the hovered tab's edge, so it read as "left or right of this tab" rather than "between these two". It now sits in the middle of the gap the tab would land in, after the last tab too, and reaches into the strip's end gaps at the scrolled view's edges. Test: `the_insertion_line_sits_in_the_gap_between_tabs`.
- **Gaps take drops:** over the title band's window-drag strip (macOS), egui's hover left the 4 px gaps between tabs dead: no line, and a drop there did nothing. Each tab now takes drops over itself and half the gap on either side (half-open, so the midpoint belongs to one tab), within the strip's visible part; the after-last-tab zone starts half a gap past the last tab. The pane tests now draw the drag strip under the groups as the window does. Test: `the_gap_beside_a_tab_takes_a_drop_as_that_tab_would`.
- **Line before the first tab:** it was drawn but never shown: `Painter::with_clip_rect` intersects with the scrolled view's clip, so the line 2 px left of the view was clipped away. The painter's clip is now set, not narrowed, to the view widened by a gap. The line tests now count only lines inside their clip rect.
