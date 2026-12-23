//! Keyboard focus in a page: oxi keeps its tab shortcuts and Add to Chat, and the page gets every
//! other key.

use eframe::egui::{self, Event, Key, Modifiers};

use super::super::OxiApp;
use super::super::tab_strip::{bracket_step, tab_digit};
use super::super::terminal_tabs::{KeyFocus, tab_command_key};
use super::TabAt;
use crate::browser::{KeyStroke, PageId, UserInput};

/// The page of browser tab `at` as a widget. Where keyboard focus is stays one question with one
/// answer, egui's: a page has it like a text field does, and loses it the same ways.
pub(super) fn page_widget(at: &TabAt) -> egui::Id {
    egui::Id::new(("browser_page", at))
}

/// Keeps Tab, the arrows and Escape with a focused page. They would move the focus otherwise.
pub(super) fn hold_focus(ui: &egui::Ui, page: egui::Id) {
    let all = egui::EventFilter {
        tab: true,
        horizontal_arrows: true,
        vertical_arrows: true,
        escape: true,
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(page, all));
}

impl OxiApp {
    /// The page keyboard focus is in, unless something covers it: a menu or a dialog has the keys
    /// while it is open.
    pub(super) fn page_with_keys(&self, ctx: &egui::Context) -> Option<PageId> {
        let focused = ctx.memory(|memory| memory.focused())?;
        let tabs = &self.browser_tabs.tabs;
        let (_, tab) = tabs.iter().find(|(at, _)| page_widget(at) == focused)?;
        let page = tab.link.page()?;
        let uncovered = self.uncovered_pages(ctx);
        uncovered
            .iter()
            .any(|(shown, _)| shown == page)
            .then(|| page.clone())
    }

    /// Gives a focused Chromium page its keys, before any of oxi's own handlers see them. A native
    /// page has already had them from the OS, and what is left is oxi's.
    pub(crate) fn send_keys_to_page(&mut self, ctx: &egui::Context) {
        if self.browser_tabs.engine.use_native_webview() {
            return;
        }
        let Some(page) = self.page_with_keys(ctx) else {
            return;
        };
        let keys =
            ctx.input_mut(|input| take_page_keys(&mut input.events, cfg!(target_os = "macos")));
        for key in keys {
            // It fails only for a page that has just closed.
            let _ = self.browser_tabs.engine.user_input(&page, key);
        }
    }
}

/// Takes the page's share out of a frame's `events`, in order.
fn take_page_keys(events: &mut Vec<Event>, mac: bool) -> Vec<UserInput> {
    let cmd = if mac {
        Modifiers::MAC_CMD | Modifiers::COMMAND
    } else {
        Modifiers::CTRL | Modifiers::COMMAND
    };
    // egui reports these three as what they do.
    let clipboard = |key| KeyStroke {
        key,
        physical_key: None,
        modifiers: cmd,
        pressed: true,
        repeat: false,
        text: None,
    };
    let mut page = Vec::new();
    let mut rest = Vec::new();
    let mut all = std::mem::take(events).into_iter().peekable();
    while let Some(event) = all.next() {
        match event {
            Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                modifiers,
            } => {
                // What a press types comes right after it.
                let text = all
                    .next_if(|next| pressed && matches!(next, Event::Text(_)))
                    .and_then(|next| match next {
                        Event::Text(text) => Some(text),
                        _ => None,
                    });
                if oxi_keeps(modifiers, key, physical_key, mac) {
                    rest.push(event);
                } else {
                    page.push(UserInput::Key(KeyStroke {
                        key,
                        physical_key,
                        modifiers,
                        pressed,
                        repeat,
                        text,
                    }));
                }
            }
            Event::Text(text) | Event::Ime(egui::ImeEvent::Commit(text)) => {
                page.push(UserInput::Text(text));
            }
            Event::Copy => page.push(UserInput::Copy(clipboard(Key::C))),
            Event::Cut => page.push(UserInput::Copy(clipboard(Key::X))),
            Event::Paste(text) => page.push(UserInput::Paste(clipboard(Key::V), text)),
            other => rest.push(other),
        }
    }
    *events = rest;
    page
}

/// Whether oxi keeps this key press while a page has keyboard focus: the shortcuts that open,
/// close, reopen, step through and select tabs, the ones that go to the other group and to the
/// terminal, and Add to Chat. Every other key is the page's. The same on both backends.
pub(crate) fn oxi_keeps(
    modifiers: Modifiers,
    key: Key,
    physical_key: Option<Key>,
    mac: bool,
) -> bool {
    let press = Event::Key {
        key,
        physical_key,
        pressed: true,
        repeat: false,
        modifiers,
    };
    // Chat, terminal, file and close, as anywhere outside a shell or the editor.
    if tab_command_key(modifiers, key, mac, KeyFocus::Other).is_some()
        || tab_digit(&press, mac).is_some()
        || (mac && bracket_step(&press).is_some())
    {
        return true;
    }
    if key == Key::Tab {
        return modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd;
    }
    let cmd = if mac {
        modifiers.mac_cmd && !modifiers.ctrl
    } else {
        modifiers.ctrl && !modifiers.mac_cmd
    };
    cmd && matches!(
        (key, modifiers.alt, modifiers.shift),
        (Key::N | Key::Backslash, false, false)
            | (Key::T, false, true)
            | (Key::B, true, true)
            | (Key::L, true, false)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: Modifiers = Modifiers {
        alt: false,
        ctrl: false,
        shift: false,
        mac_cmd: true,
        command: true,
    };
    const CTRL: Modifiers = Modifiers {
        alt: false,
        ctrl: true,
        shift: false,
        mac_cmd: false,
        command: true,
    };
    /// The Control key of a Mac, which isn't its command key.
    const MAC_CTRL: Modifiers = Modifiers::CTRL;

    fn kept(mac: bool, keys: &[(Modifiers, Key)]) -> Vec<bool> {
        keys.iter()
            .map(|(modifiers, key)| oxi_keeps(*modifiers, *key, Some(*key), mac))
            .collect()
    }

    #[test]
    fn tab_shortcuts_and_add_to_chat_stay_with_oxi_on_a_mac() {
        let (shift, alt) = (Modifiers::SHIFT, Modifiers::ALT);
        let keys = [
            (MAC, Key::N),
            (MAC, Key::T),
            (MAC | alt | shift, Key::B),
            (MAC | alt, Key::L),
            (MAC | alt, Key::N),
            (MAC, Key::W),
            (MAC | shift, Key::T),
            (MAC_CTRL, Key::Tab),
            (MAC_CTRL | shift, Key::Tab),
            (MAC | shift, Key::CloseBracket),
            (MAC | shift, Key::OpenBracket),
            (MAC, Key::Num1),
            (MAC, Key::Num9),
            (MAC, Key::Backslash),
            (MAC_CTRL, Key::Backtick),
        ];
        assert_eq!(kept(true, &keys), [true; 15]);
        // Shift+] arrives as `}`: the physical key says which it is.
        let brace = Key::CloseCurlyBracket;
        assert!(oxi_keeps(MAC | shift, brace, Some(Key::CloseBracket), true));
    }

    #[test]
    fn tab_shortcuts_and_add_to_chat_stay_with_oxi_off_a_mac() {
        let (shift, alt) = (Modifiers::SHIFT, Modifiers::ALT);
        let keys = [
            (CTRL, Key::N),
            (CTRL, Key::T),
            (CTRL | alt | shift, Key::B),
            (CTRL | alt, Key::L),
            (CTRL, Key::W),
            (CTRL | shift, Key::T),
            (CTRL, Key::Tab),
            (CTRL | shift, Key::Tab),
            (alt, Key::Num1),
            (alt, Key::Num9),
            (CTRL, Key::Backslash),
            (CTRL, Key::Backtick),
        ];
        assert_eq!(kept(false, &keys), [true; 12]);
    }

    #[test]
    fn every_other_key_is_the_pages() {
        let (none, shift, alt) = (Modifiers::NONE, Modifiers::SHIFT, Modifiers::ALT);
        for (mac, cmd) in [(true, MAC), (false, CTRL)] {
            let keys = [
                (cmd, Key::C),
                (cmd, Key::X),
                (cmd, Key::V),
                (cmd, Key::Z),
                (cmd | shift, Key::Z),
                (cmd, Key::A),
                (cmd, Key::F),
                (cmd, Key::R),
                (cmd, Key::S),
                (cmd, Key::B),
                (cmd, Key::L),
                (cmd | shift, Key::L),
                (cmd | shift, Key::B),
                (cmd | shift, Key::P),
                (cmd | shift, Key::N),
                (cmd, Key::Comma),
                (cmd, Key::Enter),
                (cmd, Key::ArrowLeft),
                (none, Key::Escape),
                (none, Key::Tab),
                (shift, Key::Tab),
                (none, Key::T),
                (none, Key::F3),
                (alt, Key::ArrowLeft),
                (alt, Key::T),
            ];
            assert_eq!(kept(mac, &keys), [false; 25], "mac: {mac}");
        }
        // Each platform's tab keys mean nothing special on the other.
        let mac_only = [
            (alt, Key::Num1),
            (MAC_CTRL, Key::T),
            (MAC_CTRL, Key::W),
            (MAC_CTRL, Key::Num1),
            (MAC_CTRL | alt, Key::L),
        ];
        assert_eq!(kept(true, &mac_only), [false; 5]);
        let elsewhere = [
            (CTRL, Key::Num1),
            (CTRL | alt, Key::N),
            (CTRL | shift, Key::CloseBracket),
            // Closes a focused terminal only.
            (CTRL | shift, Key::W),
        ];
        assert_eq!(kept(false, &elsewhere), [false; 4]);
    }
}
