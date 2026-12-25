# Spec: A composer in every chat pane

Status: ready-for-agent

Every chat on screen shows its own composer, not only the current one.

- The **Decision log** records what was agreed with the maintainer on 2026-12-25. An implementation must not reopen those decisions silently.
- Items marked *(default)* were filled in by the spec author. They may change during implementation; record any change here.
- This replaces how `../tab-layout/spec.md` and `../flexible-splits/spec.md` show a chat that isn't the current one. It also finishes the per-chat composer state that tab-layout ticket 05 left open.

"Group" and "pane" mean the same thing here, as in the flexible splits spec. The **current chat** is the focused pane's chat or, when that pane shows something else, the chat focused last (tab-layout Q62). An **unfocused chat** is any other chat on screen.

## Problem Statement

With two chats side by side, only the current chat has a composer. The other shows a header with its agent and model, and a footer saying "Click to reply in this chat".

- The user can't see the other chat's draft, attachments, queue, tasks or model without going there.
- Going there changes the pane. The header disappears, the footer becomes a composer and the transcript moves.
- The first click in the other pane is used up by focusing it. To type, press Stop or follow a link, the user has to click again.
- With three or more chats on screen, most of them look inactive.

The cause is technical: oxi has one composer, with one draft and one selected agent and model. They are swapped when the current chat changes.

## Solution

Every chat pane looks and works the same. Each has its full composer with that chat's own draft, attachments, model, status and buttons. One press anywhere in a pane focuses it and does what was pressed. Only the caret, the focus border and a few shared items show which chat is current.

## User Stories

### Seeing every chat

1. As an oxi user, I want every chat on screen to show its composer, so that I can see that I can write in any of them.
2. As an oxi user, I want each composer to show its own chat's draft, so that I can see what I was writing in each.
3. As an oxi user, I want each composer to show its own attachments, so that I know what each message will carry.
4. As an oxi user, I want each composer to name its own chat's agent and model, so that I can compare agents without mixing them up.
5. As an oxi user, I want each composer to show its own plan and evidence modes, so that I know how each chat will act.
6. As an oxi user, I want each working chat to show its own progress and elapsed time, so that I can follow several agents at once.
7. As an oxi user, I want each composer to show its own queue, tasks, delegated work and notices, so that nothing waits for me out of sight.
8. As an oxi user, I want an unfocused chat's Send button to be Stop while its agent works, so that each pane tells the truth.
9. As an oxi user, I want a chat I haven't opened since launch to show the agent and model it will run with, so that its composer isn't blank.
10. As an oxi user, I want looking at a chat to start no agent and change no saved setting, so that showing more costs nothing.
11. As an oxi user, I want chats to keep their composers while a file, terminal or web page has the focus, so that the panes don't change as I move around.
12. As an oxi user with small panes, I want the composer there at any size, so that its presence never depends on a hidden rule.

### Focusing and acting

13. As an oxi user, I want one click in another chat's text field to put the caret where I clicked, so that I can type at once.
14. As an oxi user, I want one click on another chat's Send to send its draft, so that a prepared message needs no second click.
15. As an oxi user, I want one click on another chat's Stop to stop that chat and no other, so that I can react quickly.
16. As an oxi user, I want one click on another chat's model button to open its model picker, so that I change the right chat's model.
17. As an oxi user, I want one click on a link or button in another chat's transcript to work, so that reading there feels normal.
18. As an oxi user, I want to select text in another chat's transcript in one drag, so that I can copy from it directly.
19. As an oxi user, I want hover effects and tooltips in every pane, so that I can see what a click will do.
20. As an oxi user, I want to scroll any transcript or composer without focusing it, so that reading doesn't move my caret.
21. As an oxi user, I want only one composer to have the caret and the focus border, so that I know where typing goes.
22. As an oxi user, I want the panes to keep their layout when the focus moves, so that what I aim at doesn't jump.
23. As an oxi user, I want ⌘\ to move through the panes and put the caret in a chat's composer, so that I can work without the mouse.
24. As an oxi user, I want shortcuts to act on the current chat as today, so that my habits still work.
25. As a screen reader user, I want each composer's field and buttons announced once and in their own pane, so that I can tell them apart.

### Drafts and dictation

26. As an oxi user, I want my draft to stay visible and unchanged when I go to another chat, so that I can return to it.
27. As an oxi user, I want ↑ and ↓ to recall prompts from the same history in every chat, so that I can reuse a prompt anywhere.
28. As an oxi user, I want unsent drafts to survive a restart as today, so that I lose nothing.
29. As an oxi user, I want dictation to stop when I focus another chat and to keep the text so far, so that speech never lands in the wrong composer.
30. As an oxi user, I want stashed drafts listed only in the current chat's composer, so that the same list isn't repeated in every pane.
31. As an oxi user, I want my diff review comments shown and sent only with the current chat, so that it is clear which agent gets them.

### Files

32. As an oxi user, I want a file dropped on a chat's pane to be attached to that chat, so that I don't have to focus it first.
33. As an oxi user, I want the composer that will take the file to light up while I drag, so that I know where it goes.
34. As an oxi user, I want that chat focused after the drop, so that I can write about the file.
35. As an oxi user, I want a file dropped on an editor to open there as today, so that this doesn't change.

### Send to all

36. As an oxi user, I want the "Send to both / all" switch in every composer it reaches, so that I can use it from any chat.
37. As an oxi user, I want it to be one switch, so that turning it on in one pane shows it on in all of them.
38. As an oxi user, I want a prompt sent from any of those composers to reach every chat once, so that it doesn't matter where I write it.
39. As an oxi user, I want my drafts in the other chats left alone by that, so that I don't lose or send them by accident.

## Implementation Decisions

### State

- Each chat owns its composer state: the draft and its attachments, the notice, the secret-key warning, a prompt edit, the position in the prompt history, and the measured sizes and position on screen. It is keyed by the chat's identity, like its transcript state, so rows can move without re-keying it.
- Shared by all chats: the prompt history, the stashed drafts, dictation (there is one microphone) and the "Send to all" switch.
- Making a chat current no longer moves drafts in and out of one composer.
- There is one home for a draft. Saving drafts, restoring them, the sidebar's draft marks and closing a chat read it there, without a special case for the current chat. The format of the saved drafts doesn't change.
- A prompt edit belongs to its chat and isn't cancelled when another chat becomes current. See Further Notes: nothing in the app starts one today, and this work adds no way to.

### Drawing

- There is one way to draw a chat pane, for the current chat and the others. The composer's drawing code is told which chat to draw and reads everything from that chat.
- An unfocused chat's agent and model come from its own saved configuration, not from the selection in the settings. That selection still belongs to the current chat.
- No chat is made current temporarily in order to draw it. The code once worked that way and it was removed on purpose.
- Drawing an unfocused composer doesn't start an agent, save a setting or write a chat file.
- Each composer's text field and other widgets have ids of their own that depend on the chat, not on the focus. Code that asks "is the composer focused" asks about the current chat's.
- The header, the "Click to reply" footer and the click layer over the transcript are removed. What the footer said is shown by the composer's status, its Stop button and the approval card in the transcript.
- What the transcript leaves clear for the composer, such as the room at its end and the find bar's place, uses that chat's composer.

### Focus

- A press in a pane focuses it before anything in it reacts, as today. The same press then does what it was made on.
  - *(default)* A press on a button that was disabled when pressed only focuses the pane. Review comments can enable Send in the chat that becomes current, and that click must not send them.
- Scrolling and hovering don't focus.
- *(default)* While a file, terminal or web page has the focus, no composer has a focus border.

### Shared items

- Stashed drafts and review comments show only in the current chat's composer. Composer heights can therefore change with the focus while there are any. This is the only exception to "every composer shows everything".
  - *(default)* This rule was agreed for stashed drafts. Review comments get it too: they belong to the worktree and go out with the next message, so every composer would show them and offer to send them.
- *(default)* The connection notice and the worktree setup show in every composer of the worktree, because they hold back every chat in it.

### Files, Send to all, sizes

- A file dropped on a chat's pane, on its composer or its transcript, goes to that chat and focuses it. The limits on images and size are that chat's. A drop anywhere else works as today.
- The "Send to all" switch shows in every composer it reaches, with today's rules for a narrow composer applied to each. A prompt goes to all only if the composer it is sent from shows the switch.
- There is no minimum size for showing a composer. In a very short pane it can cover the transcript, as the current chat's does today.

### Order of work

One ticket each, in `issues/`:

1. Composer state moves to each chat. Nothing visible changes.
2. The composer can be drawn for any chat. Nothing visible changes.
3. Every chat pane draws its composer; the header, footer and click layer go. The code map of the tab-layout feature is updated where it describes the other chat's pane.
4. Files dropped on a chat's pane go to that chat.
5. The "Send to all" switch shows in every composer it reaches.

4 and 5 depend on 3 but not on each other.

## Testing Decisions

- A good test here does what a user does and checks what a user can see: click in a pane, type, press Send, then check what each pane shows and which chat got the message. It checks internal state only where the window can't show it, such as which chat a queued prompt belongs to.
- **One seam: the whole app window in the test harness**, with chats in several groups. The Send to all, focus and add-to-chat tests already work this way. Tests don't reach an agent: chats are already answering, so prompts wait in their queue, or they use an address where nothing listens.
- To cover there:
  - two and three chats each show their own draft, attachments, agent and model, status and Send or Stop
  - one click in another chat's field followed by typing changes that draft only
  - one click on another chat's Send, Stop and model button acts on that chat only
  - one click on a link in another chat's transcript opens it, and one drag selects text there
  - a click on a disabled Send only focuses, also with review comments waiting
  - moving the focus doesn't move the transcript or the composer when nothing shared is shown
  - with a file or terminal focused, every chat still shows its composer
  - stashed drafts and review comments appear once
  - a file dropped on another chat's composer and on its transcript is attached there and focuses it
  - the switch shows in each composer, is one switch, reaches each chat once and leaves the other drafts alone
  - focusing another chat stops dictation and keeps the text
  - in panes under the minimum size nothing panics or is drawn outside its pane
- Exceptions: saving and restoring drafts, and moving or deleting chat rows, keep their existing tests beside that code.
- Existing tests that set or read the single composer's state change with it. Tests that expect the header, the footer or a hidden model in the other pane are replaced, because this spec decides otherwise.
- Never build or start a program, example or probe that runs the oxi app, and don't run `#[ignore]`d tests: oxi relaunches its own executable.

## Out of Scope

- Acting on an unfocused chat without focusing it, such as stopping one while typing in another.
- A smaller composer for small or unfocused panes.
- Dictating into a chat that isn't current, or into several.
- New shortcuts, or changes to existing ones.
- Bringing back an "Edit & retry" action, or removing its unused code.
- Which chat is the current one, and how groups split, merge and resize.
- The headless, Android, Tauri, Ink and Sublime clients.

## Decision log

| # | Decision | Why |
|---|---|---|
| Q1 | A press focuses the pane and acts in one go; one composer has the keyboard | Keeps the rule that a press anywhere in a pane focuses it |
| Q2 | An unfocused composer shows everything | Nothing jumps when the focus moves |
| Q3 | The header with worktree, agent and model goes | The composer names the agent and model, and all panes share a worktree |
| Q4 | No size exception | A hidden rule would be harder to understand than a covered transcript |
| Q5 | "Send to all" is one switch, shown in every composer it reaches; other drafts stay | Any composer can be the one to send from |
| Q6 | Unfocused transcripts are fully live; the click layer goes | The first click was wasted on focusing |
| Q7 | Real per-chat state, and drawing is told which chat; no temporary swap | The swap was removed before and can leak one chat's model or draft into another |
| Q8 | A prompt edit survives a focus or tab change | Its text would vanish in plain sight |
| Q9 | Dictation stops when another chat is focused; the text stays | Speech must not land in a composer the user has left |
| Q10 | Stashed drafts show only in the current chat's composer | They are shared, so the list would repeat |
| Q11 | Files dropped on a chat's pane go to that chat and focus it | The user points at the chat they mean |
| Q12 | Own branch and spec; state first, drawing second. Five tickets, not the two first agreed | The first step can be checked by nothing changing. Measured, each of the two was too big for one session |

## Further Notes

- **Q8 rests on a wrong premise.** It was asked as if users could edit their last prompt in place. The code for that exists, but nothing in the app calls it; only the demo recording sets its state. Rewind does this job now: it puts the message in the composer as an ordinary draft, which already survives a focus change. The decision costs nothing extra because the state moves with the rest, but users will see no difference.
- Most of the work is in the first two steps. The code that sends, queues, attaches and measures reads the single composer in many places.
