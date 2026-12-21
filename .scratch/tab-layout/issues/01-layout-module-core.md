# 01: Layout module core

**What to build:** The pure layout model and its commands exist and are fully unit-tested, with nothing in the UI using them yet. A worktree's layout is a split tree of at most two groups. Each group is an ordered list of tabs keyed by kind (chat, file, untitled, diff, commit, terminal, scratchpad). Every UI action is a command that changes the layout and returns the side effects the app must carry out. A command that would lose something returns a "confirm" effect, and the confirmed re-issue re-checks before acting.

**Blocked by:** None (can start immediately)

**Status:** resolved

**Spec:** `../spec.md`. User stories 41, 42, 43, 44, 52, 61, 64, 65, 66, 79, 80. Decisions Q5, Q7, Q23, Q37, Q39, Q48, Q52.

**Code map:** `../code-map.md`, sections: Proposed module layout.

- [x] The module has no egui dependency and performs no I/O.
- [x] Commands: open, focus, close, close-others, close-to-right, preview, promote, pin, unpin, move, split, merge, reorder, reopen and route. Each returns the new layout plus a list of effects (archive/unarchive chat, stop agent, kill background tools, kill terminal, confirm, delete scrollback or draft, switch worktree).
- [x] Invariants hold after every command: at least one group (the only one may be empty); each key at most once per worktree except terminals; at most one preview per group; pinned tabs first; closing or moving the last tab of a non-only group collapses the split.
- [x] The chat key is upgraded in place from an in-memory id to the session file once the file exists.
- [x] Reopen: a stack of 10 per worktree in memory; a chat goes back to its previous index and group (or the active group if that group is gone); deleted chats are skipped; terminals are never reopened.
- [x] Routing: a link from a chat opens in the other group when split, moving the tab there if it is open in the chat's group; ⌘N/⌘T/New File/owned chats go to the end of the active group; a fork goes right after its source.
- [x] Confirmation is two-step: a confirmed command carries the items the user saw; items that newly need confirmation produce a new confirm effect for just those; items that no longer need it proceed (Q52).
- [x] ⌘W on a pinned tab yields no change and no effects.
- [x] Unit tests, named after the rule they protect, cover every bullet above (Testing Decisions, seam 1).

## Comments

**Landed (impl/01-layout-module-core).** `src/app/layout/`: `mod.rs` (`LayoutStore`, `Command`, `Place`, `Effect`, `Confirm`, `ConfirmItem`, `Busy`, `ChatFacts`, the `Facts` trait), `model.rs` (`Layout`, `Group`, `SplitNode`, `Tab`, `TabKey`, `ChatRef`, `DocRef`, `DiffSource`, `TabId`, `GroupId`), `ops.rs` (the commands, the reopen stack, recently focused chats) and `tests.rs` (73 seam-1 tests, including a seeded fuzz that checks every invariant after each of 12,000 random commands and a source scan that keeps the module free of egui and I/O). Nothing in the UI uses it yet; `mod layout` carries `#[cfg_attr(not(test), allow(dead_code))]` until ticket 09 wires it.

**How it reads against the bullets.**
- Commands mutate the store in place and return `Vec<Effect>`; the new layout is `store.layout(root)`. What the module needs to know (busy, archived, deleted, owner, running owned chats, composer text, unsaved documents, busy terminals) comes through `Facts`, which the app implements.
- "preview" is `Command::Preview`; "route" is `Command::Route` (a link from a chat tab). ⌘N/⌘T/New File/owned chats use `Open { place: Place::Active }`, a fork `Place::After(source)`, ⌥-click `Place::Other`.
- Effects: `ArchiveChat`, `UnarchiveChat`, `StopAgent`, `KillBackgroundTools`, `KillTerminal`, `Confirm`, `DeleteScrollback`, `DeleteDraft` (an unsaved buffer's side file), `DeleteChatDraft` (Q64), `SwitchWorktree`, plus `StashComposer` and `DropNewChat` for a never-sent chat (Q56).
- Also here because seam 1 lists their tests: `Command::DeleteChat` (Q64), `LayoutStore::current_chat` (Q62), lead/owned-chat closing (Q53).

**Defaults chosen (not settled by the spec).**
- Close on a pinned tab is a no-op from every path, not only ⌘W; `DeleteChat` closes it anyway.
- ⌘⇧T into a group that is gone reopens at the end of the active group. Untitled buffers and never-sent chats get no reopen entry; commit diffs and the scratchpad do.
- A new preview replaces the group's preview in place; with none it goes to the end of the group. Moving or reordering a tab makes it permanent (drag). Merging keeps the first group's preview and makes the second's permanent if both have one.
- Split Right on the only tab of the only group does nothing (the empty group would collapse at once).
- Confirm items match by subject (chat, document, terminal), not by state: a chat shown as Working that is now NeedsYou counts as seen.
- A worktree with no layout entry ignores commands, so the entry stays the migration marker (Q49).

**Related moves.** `DiffSource` now lives in `layout/model.rs` (re-exported from `diff_editor.rs`, whose `impl DiffSource` stays there), so the module does not reach into `file_explorer`. The keyboard enum in `editor_tabs.rs` that was also named `TabKey` is now `TabShortcut`, so there is one `TabKey`. No serde derives yet: ticket 03 owns the on-disk shape.

- Resolved: merged into `andreeib/tab-layout` in `88e1b75`; code review fixes in `3487445`.
