//! Send to all: while two or more groups show chats you can send to, a toggle in the composer of
//! each sends every prompt to all of them, each with its own agent and model. It is one toggle.
//! What the other groups show doesn't matter. The toggle stays as it is while groups come and go.
//! While it is on a composer shows it, or a prompt sent from there goes to its own chat only.

use crate::app::OxiApp;
use crate::app::compaction::QueuedSend;
use crate::app::layout::GroupId;
use crate::app::state::SessionKey;

/// A prompt for the other chats, taken before the current chat's send empties the composer.
pub(crate) struct MirrorPayload {
    chats: Vec<SessionKey>,
    prompt: QueuedSend,
}

/// `both` for two chats, `all` with their number in place of `#` for more.
fn wording(chats: usize, both: &str, all: &str) -> String {
    match chats {
        ..=2 => both.to_owned(),
        _ => all.replace('#', &chats.to_string()),
    }
}

/// What sending each prompt to `chats` chats is called, on the composer's toggle.
pub(crate) fn toggle_label(chats: usize) -> String {
    wording(chats, "Send to both", "Send to all (#)")
}

/// The same from long to short, for a composer with less room.
pub(crate) fn toggle_labels(chats: usize) -> [String; 3] {
    let short = wording(chats, "both", "all (#)");
    [toggle_label(chats), short, chats.to_string()]
}

/// What the toggle does, shown over it.
pub(crate) fn toggle_hint(chats: usize) -> String {
    let reach = wording(chats, "both chats", "all # chats");
    format!("Send each prompt to {reach}, each with its own agent and model")
}

/// [`toggle_label`] for the command in the menu and the palette, which capitalize their names.
pub(crate) fn command_label(chats: usize) -> String {
    wording(chats, "Send to Both", "Send to All (#)")
}

impl OxiApp {
    /// The chats Send to all reaches from the composer of the chat at `from`: that one first,
    /// then the others on screen in reading order. Not a view-only owned chat, which its lead
    /// drives. Empty while it isn't offered there.
    fn send_to_all_chats(&self, from: SessionKey) -> Vec<SessionKey> {
        let Some(layout) = self.active_layout() else {
            return Vec::new();
        };
        let sendable = |group: GroupId| {
            let tab = layout.group(group)?.active()?;
            if layout.tab(tab)?.view_only() {
                return None;
            }
            self.group_chat(group)
        };
        let mut chats: Vec<_> = layout.groups().into_iter().filter_map(sendable).collect();
        // The chat can be behind another tab, with no composer to send from.
        let Some(at) = chats.iter().position(|chat| *chat == from) else {
            return Vec::new();
        };
        chats[..=at].rotate_right(1);
        if chats.len() < 2 {
            chats.clear();
        }
        chats
    }

    /// How many chats Send to all would reach from the current one, which is included. `None`
    /// while it isn't offered.
    pub(crate) fn send_to_all_offered(&self) -> Option<usize> {
        self.send_to_all_offered_from(self.current_chat_key()?)
    }

    /// The same from the composer of the chat at `key`.
    pub(crate) fn send_to_all_offered_from(&self, key: SessionKey) -> Option<usize> {
        Some(self.send_to_all_chats(key).len()).filter(|chats| *chats > 0)
    }

    /// Whether the toggle is on, which only counts while it is offered.
    pub(crate) fn send_to_all_on(&self) -> bool {
        self.layouts.groups.send_to_all
    }

    /// Whether prompts sent in the current chat go to all of them now. Not while its composer is
    /// too narrow to say so.
    pub(crate) fn sending_to_all(&self) -> bool {
        self.send_to_all_on()
            && !self.current_composer().send_to_all_hidden
            && self.send_to_all_offered().is_some()
    }

    pub(crate) fn toggle_send_to_all(&mut self) {
        let groups = &mut self.layouts.groups;
        groups.send_to_all = !groups.send_to_all;
    }

    /// The composer's contents and the other chats they go to as well.
    pub(crate) fn mirror_payload(&self) -> Option<MirrorPayload> {
        if !self.sending_to_all() {
            return None;
        }
        let composer = self.current_composer();
        let text = composer.input.trim();
        // Slash commands act on one chat (and `/new` adds one).
        if text.starts_with('/') {
            return None;
        }
        let prompt = QueuedSend {
            text: text.to_owned(),
            images: composer.pending_images.clone(),
            texts: composer.pending_texts.clone(),
        };
        if prompt.is_empty() {
            return None;
        }
        Some(MirrorPayload {
            chats: self
                .send_to_all_chats(self.active_session_key())
                .split_off(1),
            prompt,
        })
    }

    /// Sends `payload` into each of its chats, with that chat's own agent and model.
    pub(crate) fn send_to_other_chats(&mut self, payload: MirrorPayload) {
        for key in payload.chats {
            self.send_or_queue(key, payload.prompt.clone());
            self.transcript_mut(key).scroll_to_bottom_once = true;
        }
    }
}

#[cfg(test)]
mod tests;
