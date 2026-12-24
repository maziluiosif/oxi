//! Escape and the find bars. Escape belongs to the focused group: it closes the bar that shows
//! over the chat or the file in front there, and never another group's. A terminal takes it for
//! its own bar ([`OxiApp::handle_terminal_tab_find_keys`]).
//!
//! An open bar doesn't always show: its pane can be too narrow for it, or its tab behind another.
//! Then it takes no key from what does show. Only the search in front whose bar has no room can
//! be closed with Escape too, last of all, or nothing would close it.

use eframe::egui::{self, Key};

use super::OxiApp;
use super::file_explorer::EditorPane;
use super::layout::TabId;
use super::state::SessionKey;

/// What is searched in the focused group.
enum Searched {
    Chat(SessionKey),
    File(EditorPane),
    Terminal(TabId),
}

impl OxiApp {
    /// The chat in front, with the composer.
    pub(super) fn chat_in_front(&self) -> Option<SessionKey> {
        let covered = self.editor_in_front()
            || self.terminal_tab_in_front().is_some()
            || self.browser_tab_in_front().is_some();
        if covered {
            return None;
        }
        self.current_chat_key()
    }

    /// The file in front, if it has a text to search.
    fn searchable_file_in_front(&self) -> Option<EditorPane> {
        let pane = self.editor_in_front().then(|| self.followed_pane())??;
        self.conv.editor.searchable(&pane).then_some(pane)
    }

    /// Whether the file in front shows its find bar.
    pub(super) fn file_in_front_shows_find(&self, ctx: &egui::Context) -> bool {
        self.searchable_file_in_front()
            .is_some_and(|pane| self.conv.editor.group_editor(&pane).find.bar.is_drawn(ctx))
    }

    /// Closes the find bar that shows over the chat or the file in front, but first what the bar
    /// has open. Whether there was one.
    pub(super) fn escape_find_in_front(&mut self, ctx: &egui::Context) -> bool {
        if self.conv.settings_page.open {
            return false;
        }
        if self.file_in_front_shows_find(ctx)
            && let Some(pane) = self.followed_pane()
        {
            self.escape_find(ctx, &pane);
            return true;
        }
        let Some(chat) = self.chat_in_front() else {
            return false;
        };
        let transcript = self.transcript(chat);
        let shows = transcript.is_some_and(|transcript| transcript.find.bar.is_drawn(ctx));
        if shows {
            self.escape_chat_find(ctx, chat);
        }
        shows
    }

    /// Escape was pressed and nothing in front has a use for it. Whether it is left for a search
    /// whose bar has no room to show: what is drawn this frame can still take it before
    /// [`Self::escape_find_without_room`], like an approval card or a field in a sidebar.
    pub(super) fn leave_escape_to_find(&mut self, ctx: &egui::Context) -> bool {
        let menu = |chat| {
            let transcript = self.transcript(chat);
            transcript.is_some_and(|transcript| transcript.message_menu.is_some())
        };
        // These close on Escape without taking it.
        let menu_open = egui::Popup::is_any_open(ctx) || self.shown_chats().into_iter().any(menu);
        let left = !menu_open && self.searched_without_room().is_some();
        self.layouts.groups.escape_left = left;
        left
    }

    /// Closes the search in front whose bar has no room to show, if Escape was left for it and
    /// nothing on screen took it. For after everything in the window's centre is drawn.
    pub(super) fn escape_find_without_room(&mut self, ctx: &egui::Context) {
        if !std::mem::take(&mut self.layouts.groups.escape_left) {
            return;
        }
        if ctx.input(|input| input.key_pressed(Key::Escape)) {
            match self.searched_without_room() {
                Some(Searched::Chat(chat)) => self.close_chat_find(chat),
                Some(Searched::File(pane)) => self.conv.editor.close_find(&pane),
                Some(Searched::Terminal(tab)) => self.close_terminal_find(tab),
                None => {}
            }
        } else {
            // As when no search waits for it.
            self.focus_active_view_next_frame();
        }
        ctx.request_repaint();
    }

    /// What is searched in the focused group, if the bar has no room there.
    fn searched_without_room(&self) -> Option<Searched> {
        let (searched, bar) = if let Some(pane) = self.searchable_file_in_front() {
            let bar = &self.conv.editor.group_editor(&pane).find.bar;
            (Searched::File(pane), bar)
        } else if let Some(tab) = self.terminal_tab_in_front() {
            (Searched::Terminal(tab), self.terminal_find_bar(tab)?)
        } else {
            let chat = self.chat_in_front()?;
            (Searched::Chat(chat), &self.transcript(chat)?.find.bar)
        };
        (bar.is_open() && !bar.has_room()).then_some(searched)
    }
}
