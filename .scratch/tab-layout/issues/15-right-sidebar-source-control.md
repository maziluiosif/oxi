# 15: Right sidebar with Source Control

**What to build:** A tabbed right sidebar replaces the right git panel. Source Control (Changes, Branches, Git History, Compare) is its first tab. Its open state, width and selected tab are global and remembered, the window's corners toggle both sidebars, and focus mode hides both.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 23, 24, 25, 26, 31, 32, 39, 129, 130 (⌘B, ⌥⌘B, ⌘⇧B). Decisions Q10, Q35.

**Code map:** `../code-map.md`, sections: Framework and layout (git panel, window chrome, focus mode); Persistence (settings.json); State being replaced (git_ui.open).

- [ ] The right sidebar has a tab bar; Source Control holds Changes, Branches, Git History (renamed from History) and Compare, and is disabled with a notice for non-git roots.
- [ ] Its content follows the active worktree.
- [ ] New settings keys hold its open state, width and selected tab; the git panel's open state and width migrate into them once, behind their own flag in settings.json; the first launch after the upgrade opens it.
- [ ] ⌘B / ⌥⌘B (Ctrl+B / Ctrl+Alt+B) toggle the left and right sidebars; ⌘⇧B focuses Source Control; the top-left and top-right corners toggle the sidebars; focus mode hides both.
- [ ] Settings migration tests cover the carried-over values.
