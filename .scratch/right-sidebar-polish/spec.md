# Spec: one look for the right sidebar's tabs

Status: ready-for-agent

The four tabs of the right sidebar get the same spacing, buttons and status texts. Explorer loses two buttons and its separate button row, and Search loses its introductory text.

- The **Decision log** records what was agreed with the maintainer on 2026-12-25. An implementation must not reopen those decisions silently.
- Items marked *(default)* were filled in by the spec author. They may change during implementation; record any change here.
- This replaces user stories 23 to 25, Q2's funnel and the Explorer part of Q5 in `../search-tab/spec.md`.

## Problem Statement

Each tab grew its own spacing and button sizes, so the content jumps when switching tabs and the same action looks different in two places. Explorer spends a whole row on buttons above a root row that is mostly empty. Two of those buttons repeat what is elsewhere: a tab's menu has "Reveal in Explorer", and ⌘P finds a file by name. Search explains itself in a text that its field placeholders already cover.

## Solution

### Explorer

- "Reveal active file" and "Filter files" are removed, with the filter field and its background scan. "Reveal in Explorer" in a tab's menu stays.
- New file, New folder, Collapse all and Refresh sit at the right end of the root folder's row and always show. The root's name is cut with "…" before them.
- *(default)* While the root is being renamed, the name field has the whole row and the buttons are hidden.
- *(default)* The root's highlight and click area end where the buttons start.

### Search

- "Type to search across files…" is removed. With no search there is nothing under the fields.

### All tabs

| | Value |
|---|---|
| Gap under the tab bar | 8 |
| Text fields | 26 px high |
| Icon buttons | 24 px |
| Gap between icon buttons | 2 |
| Gap between stacked fields | 4 |
| Gap above the list | 4 |
| "Collapse all" / "Expand all" | double chevron, up / down |
| Result count | 11.5 px, muted, flush left |
| "Nothing found" text | 13 px, muted |

The gaps are what a tab adds to egui's own item spacing. They are shared constants beside the sidebar's padding.

These keep their sizes, because they are other kinds of controls: Pull and Push, the small icons in Source Control's section headers and file rows, and the match toggles and "Replace all" in Search's fields.

## Testing Decisions

As in `../search-tab/spec.md`: through the whole window, checking what a user can see.

## Out of Scope

- Finding folders and gitignored files by name, which only the removed filter did.
- The left sidebar, and the other clients.

## Decision log

| # | Decision | Why |
|---|---|---|
| Q1 | Explorer's buttons always show, not only on hover | Easy to find, and nothing shifts under the mouse |
| Q2 | New file, New folder, Collapse all and Refresh stay | The name only gets tight near the minimum width, and its hover text has the full path |
| Q3 | *(Settled by Q6.)* Where the filter field opens | |
| Q4 | 8 under the tab bar in every tab, Source Control included | Otherwise the content jumps between tabs |
| Q5 | Explorer's button size, gap and double chevron are used everywhere | They match the tab bar's icons and the row height |
| Q6 | Explorer's filter is removed | ⌘P finds files, and matches fuzzily |
| Q7 | All tabs follow one table of values, kept as shared constants | So they don't drift apart again |
| Q8 | The exceptions listed above | 24 px icons would crowd headers and file rows |
| Q9 | One spec and one ticket | The size of the change |
| Q10 | The search fields of History and Branches are as high as Search's. *(Added 2026-12-25, after the first look at the result.)* | They were about 32 px against 26 |
