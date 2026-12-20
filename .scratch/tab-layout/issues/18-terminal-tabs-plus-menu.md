# 18: Terminal tabs and the "+" menu

**What to build:** Terminals can be tabs beside chats and files, each running its own shell that keeps running in the background. A "+" button creates a Chat, Terminal or (once ticket 19 lands) New File. The bottom terminal panel is unchanged.

**Blocked by:** 09 (Chat tabs per worktree)

**Status:** ready-for-agent

**Spec:** `../spec.md`. User stories 55, 82, 94, 95, 96, 97, 98, 99, 100, 131 (⌘T). Decisions Q11, Q12, Q20, Q54.

**Code map:** `../code-map.md`, sections: Terminal; Framework and layout (terminal panel).

- [ ] ⌘T (Ctrl+T) and "+" › Terminal open a terminal tab with a fresh shell in the worktree root; background terminal tabs keep running across tab and worktree switches.
- [ ] Closing a terminal tab kills its shell, asking first if a foreground program other than the shell is running.
- [ ] Terminal focus is tracked per terminal; off Mac, Ctrl+T and Ctrl+W go to the shell while a terminal has focus, and Ctrl+Shift+W closes the tab (Q54).
- [ ] Terminal tabs are not listed in the left sidebar, and the bottom panel works exactly as before; its parking limit does not apply to tabs.
- [ ] Terminal tabs are saved and come back after restart with a fresh shell in their saved directory (scrollback comes in ticket 24).
- [ ] The landing view's New Terminal is enabled.
