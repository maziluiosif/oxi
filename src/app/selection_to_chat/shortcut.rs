//! ⌥⌘L / Ctrl+Alt+L: Add to Chat on the surface in use. The menu's item and the palette's
//! command replay the keys, so they come through here too.

use eframe::egui::{self, Event, Key, Modifiers};

use super::super::OxiApp;
use super::super::layout::{TabId, TabKey};
use super::super::terminal_tabs::KeyFocus;

/// What the shortcut acts on.
enum Surface {
    Editor,
    Terminal(TabId),
    /// The focused pane of the terminal panel.
    TerminalPanel,
    /// A browser tab's page.
    Page(TabId),
}

impl OxiApp {
    /// Carries out the shortcut. It takes the key out of the input whether or not it does
    /// anything, and before the views are drawn, so no shell gets it. A page gets its keys before
    /// this, but not this one (`oxi_keeps`).
    pub(crate) fn handle_add_to_chat_key(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(take_key)
            && !self.any_modal_open(ctx)
            && !self.conv.settings_page.open
            && !self.conv.editor.file_picker_open
        {
            self.add_surface_in_use_to_chat(ctx);
        }
    }

    /// Each surface adds what its own menu or button does.
    fn add_surface_in_use_to_chat(&mut self, ctx: &egui::Context) {
        match self.surface_in_use(ctx) {
            Some(Surface::Editor) => self.add_editor_to_chat(ctx),
            Some(Surface::Terminal(tab)) => self.add_terminal_tab_to_chat(ctx, tab),
            Some(Surface::TerminalPanel) => {
                self.add_terminal_to_chat(ctx, self.focused_terminal_index());
            }
            Some(Surface::Page(tab)) => self.add_page_to_chat(ctx, tab),
            None => self.add_to_chat(ctx, Err("There is nothing here to add to a chat.".into())),
        }
    }

    /// The surface with keyboard focus; else what the focused group's front tab shows, or the
    /// other group's when that is a chat and both are on screen.
    fn surface_in_use(&self, ctx: &egui::Context) -> Option<Surface> {
        match self.key_focus(ctx) {
            KeyFocus::Editor => return Some(Surface::Editor),
            KeyFocus::TerminalPanel => return Some(Surface::TerminalPanel),
            // A terminal tab only has it in front. So does a page, or its address bar.
            KeyFocus::TerminalTab | KeyFocus::Other => {}
        }
        let focused = self.active_layout()?.active_group();
        let mut groups = self.shown_groups();
        groups.sort_by_key(|group| *group != focused);
        let shown = |group| match self.group_front(group)? {
            (tab, TabKey::Terminal) => Some(Surface::Terminal(tab)),
            (tab, TabKey::Browser) => Some(Surface::Page(tab)),
            (_, key) => key.in_editor().then_some(Surface::Editor),
        };
        groups.into_iter().find_map(shown)
    }
}

/// Takes every ⌥⌘L / Ctrl+Alt+L out of the input. Whether it was pressed, rather than held down.
fn take_key(input: &mut egui::InputState) -> bool {
    let mut newly_pressed = false;
    input.events.retain(|event| match event {
        Event::Key {
            key: Key::L,
            pressed,
            repeat,
            modifiers,
            ..
        } if modifiers.matches_exact(Modifiers::COMMAND | Modifiers::ALT) => {
            newly_pressed |= *pressed && !repeat;
            false
        }
        _ => true,
    });
    newly_pressed
}
