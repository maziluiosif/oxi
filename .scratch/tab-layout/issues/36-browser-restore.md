# 36: Browser tabs across closing and restarting

**What to build:** a closed page can be reopened, and pages come back after a restart without slowing it down.

**Blocked by:** 33 (Browser tabs replace the panel)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User story 142. "Browser pages", "Closing", "Removing a worktree or project". Decision Q74.

**Code map:** `../code-map.md`, sections: Browser, Persistence.

- [ ] A page's URL and title are saved as they change, through the usual `layout.json` debounce.
- [ ] After a restart, browser tabs return with their title. The page loads when the tab is first shown, or when an agent switches to it. Until then no engine starts for it.
- [ ] ⌘⇧T reopens a closed page at its last URL, in its previous place.
- [ ] A restored page that can't load (a dev server that isn't running) shows the engine's error, and Reload tries again.
- [ ] Removing a worktree or project ends its pages, without a prompt of their own.
- [ ] Changing the backend or resetting the profile in Settings ends every page and keeps the tabs. Each loads again when next shown.
- [ ] Quitting stops the engine cleanly, with no Chromium process left behind.
