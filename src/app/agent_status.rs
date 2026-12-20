//! Each chat's status on its tab and sidebar row, in Orca's vocabulary: NeedsYou, Working,
//! Monitoring, Failed, Stopped, Done or Idle.
//!
//! The status comes from [`ChatSignals`]: the chat's run state right now, plus how its last turn
//! ended, which its tab keeps (and `layout.json` saves). A turn's end records that outcome: its
//! `Finished` event, the agent going away mid-turn, a local Stop, or a crash journal found at
//! start. The stream-error field plays no part: it also holds save, rename and title errors.

use eframe::egui;

use super::layout::{ChatRef, ChatSignals, ChatStatus, Outcome, RollUp, TabId, TabKey, roll_up};
use super::{OxiApp, SessionKey};
use crate::agent::AgentOutcome;
use crate::model::MsgRole;
use crate::theme::*;

/// The side of a status glyph's square on a tab.
pub(crate) const GLYPH: f32 = 12.0;

/// The outcome a finished turn leaves: a cancelled turn was stopped, a failed one failed, and
/// anything else is done.
pub(crate) fn turn_outcome(outcome: &AgentOutcome) -> Outcome {
    match outcome {
        AgentOutcome::Cancelled => Outcome::Stopped,
        AgentOutcome::Failed { .. } => Outcome::Failed,
        AgentOutcome::Success { .. } => Outcome::Done,
    }
}

impl OxiApp {
    /// What chat `si` of workspace `wi` is doing, and how its last turn ended.
    pub(crate) fn chat_signals(&self, wi: usize, si: usize) -> ChatSignals {
        let Some(session) = self
            .conv
            .workspaces
            .get(wi)
            .and_then(|w| w.sessions.get(si))
        else {
            return ChatSignals::default();
        };
        let key = self.session_key(wi, si);
        let run = self.run_state(key);
        let streaming = session
            .messages
            .last()
            .is_some_and(|m| m.role == MsgRole::Assistant && m.streaming);
        let compacting = self.conv.compaction.as_ref().is_some_and(|c| c.key == key);
        ChatSignals {
            needs_you: run.is_some_and(|r| r.pending_approval.is_some()),
            working: run.is_some_and(|r| r.waiting_response)
                || streaming
                || compacting
                || session.delegated.working(),
            monitoring: self.session_has_acp_background_tools(key),
            last_outcome: self.last_outcome(wi, si),
        }
    }

    pub(crate) fn chat_status(&self, wi: usize, si: usize) -> ChatStatus {
        self.chat_signals(wi, si).status()
    }

    /// Keeps on chat `key`'s tab how its turn ended. A chat without a tab keeps nothing.
    pub(crate) fn record_outcome(&mut self, key: SessionKey, outcome: Outcome) {
        let Some(tab) = self.status_tab(key.workspace_idx, key.session_idx) else {
            return;
        };
        let root = self.layout_root(key.workspace_idx);
        if self.layouts.store.record_outcome(&root, tab, outcome) {
            self.layouts.changed();
        }
    }

    /// At start: a chat tab whose turn an earlier process left unfinished (its crash journal
    /// says so) shows Failed, even before its messages are read. Reading them reports the turn
    /// as before ([`OxiApp::recover_interrupted_run`]).
    pub(crate) fn mark_crashed_turns_failed(&mut self) {
        let mut crashed = Vec::new();
        for (wi, ws) in self.conv.workspaces.iter().enumerate() {
            if crate::remote::is_remote(&ws.root_path) {
                continue;
            }
            for (si, session) in ws.sessions.iter().enumerate() {
                if let Some(file) = &session.session_file
                    && self.status_tab(wi, si).is_some()
                    && crate::session_store::run_journal::left_unfinished(file)
                {
                    crashed.push(self.session_key(wi, si));
                }
            }
        }
        for key in crashed {
            self.record_outcome(key, Outcome::Failed);
            // It failed while nobody looked.
            self.set_chat_unseen(key, true);
        }
    }

    /// Whether chat `si` of workspace `wi` finished, failed or started needing the user while
    /// nobody looked: its tab's flag, which `layout.json` keeps. A chat without a tab never is.
    pub(crate) fn chat_unseen(&self, wi: usize, si: usize) -> bool {
        let Some(tab) = self.status_tab(wi, si) else {
            return false;
        };
        let layout = self.layouts.store.layout(&self.layout_root(wi));
        layout.and_then(|l| l.tab(tab)).is_some_and(|t| t.unseen())
    }

    /// Mark Read / Mark Unread. An owned chat, or one without a tab, keeps nothing.
    pub(crate) fn set_chat_unseen(&mut self, key: SessionKey, unseen: bool) {
        let Some(tab) = self.status_tab(key.workspace_idx, key.session_idx) else {
            return;
        };
        let root = self.layout_root(key.workspace_idx);
        if self.layouts.store.set_unseen(&root, tab, unseen) {
            self.layouts.changed();
        }
    }

    /// What sidebar rows `rows` (checkouts and work trees) show of the chats they list: each
    /// row's chat tabs, owned ones left out, or before its chat list has loaded its chats not
    /// archived (none unseen yet). A collapsed project rolls up its checkout and work trees.
    pub(crate) fn roll_up_rows(&self, rows: impl IntoIterator<Item = usize>) -> RollUp {
        let mut chats = Vec::new();
        for wi in rows {
            match self.chat_tabs(wi) {
                Some(tabs) => {
                    let listed = tabs.into_iter().filter(|tab| !tab.view_only);
                    chats.extend(listed.map(|tab| (wi, tab.si)));
                }
                None => {
                    let ws = &self.conv.workspaces[wi];
                    let listed = (0..ws.sessions.len()).filter(|&si| {
                        let file = ws.sessions[si].session_file.as_ref();
                        !file.is_some_and(|f| ws.archived.contains(f))
                            && self.chat_owner(wi, si).is_none()
                    });
                    chats.extend(listed.map(|si| (wi, si)));
                }
            }
        }
        roll_up(
            chats
                .into_iter()
                .map(|(wi, si)| (self.chat_status(wi, si), self.chat_unseen(wi, si))),
        )
    }

    /// Every frame, once the agents' events are in: shows each chat tab's status to the
    /// layout, with whether the user is looking at it (it is the current chat in front, or the
    /// split's other pane drawn last frame, in a focused window with nothing covering it). That sets
    /// and clears the tabs' unseen flags ([`super::layout::LayoutStore::watch_chat`]).
    pub(crate) fn watch_unseen(&mut self, ctx: &egui::Context) {
        let shown = self.active_chat_is_visible(ctx);
        let current = self.current_chat_key();
        let partner_drawn = self
            .conv
            .split
            .as_mut()
            .is_some_and(|split| std::mem::take(&mut split.partner_drawn));
        let partner = self.split_partner_peek().filter(|_| partner_drawn);
        let mut changed = false;
        for wi in 0..self.conv.workspaces.len() {
            let Some(tabs) = self.chat_tabs(wi) else {
                continue;
            };
            let root = self.layout_root(wi);
            for tab in tabs {
                let key = self.session_key(wi, tab.si);
                let looking = shown && (current == Some(key) || partner == Some(key));
                let status = self.chat_status(wi, tab.si);
                changed |= self
                    .layouts
                    .store
                    .watch_chat(&root, tab.tab, status, looking);
            }
        }
        if changed {
            self.layouts.changed();
        }
    }

    fn last_outcome(&self, wi: usize, si: usize) -> Option<Outcome> {
        let tab = self.status_tab(wi, si)?;
        let layout = self.layouts.store.layout(&self.layout_root(wi))?;
        layout.tab(tab)?.last_outcome()
    }

    /// Chat `si`'s tab, also while it still names the chat by its in-memory id: a new chat's
    /// tab takes its session file on the frame after the file appears.
    fn status_tab(&self, wi: usize, si: usize) -> Option<TabId> {
        let session = self.conv.workspaces.get(wi)?.sessions.get(si)?;
        let layout = self.layouts.store.layout(&self.layout_root(wi))?;
        layout
            .find(&TabKey::Chat(self.tab_chat_ref(wi, si)))
            .or_else(|| layout.find(&TabKey::Chat(ChatRef::InMemory(session.chat_id.raw()))))
    }
}

/// Draws `status`'s glyph in `response`'s rect, names it for screen readers and says what it
/// means on hover. Idle has no glyph.
pub(crate) fn paint_status_glyph(ui: &egui::Ui, response: egui::Response, status: ChatStatus) {
    let (name, hover) = match status {
        ChatStatus::NeedsYou => ("Needs you", "Waiting for your approval or answer"),
        ChatStatus::Working => ("Working", "The agent is working"),
        ChatStatus::Monitoring => (
            "Monitoring",
            "The turn finished; background commands are still running",
        ),
        ChatStatus::Failed => ("Failed", "The last turn failed"),
        ChatStatus::Stopped => ("Stopped", "The last turn was stopped"),
        ChatStatus::Done => ("Done", "The last turn finished"),
        ChatStatus::Idle => return,
    };
    let rect = response.rect;
    let center = rect.center();
    let painter = ui.painter();
    let dot = |color| {
        painter.circle_filled(center, 3.5, color);
    };
    match status {
        ChatStatus::NeedsYou => {
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                "?",
                egui::FontId::proportional(FS_SMALL),
                c_agent_question(),
            );
        }
        ChatStatus::Working => paint_spinner(ui, rect.shrink(1.0), c_agent_working()),
        ChatStatus::Monitoring => {
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                ICON_ACTIVITY,
                egui::FontId::new(FS_TINY, icon_font()),
                c_agent_working(),
            );
        }
        ChatStatus::Failed => dot(c_agent_failed()),
        ChatStatus::Stopped => dot(c_agent_stopped()),
        ChatStatus::Done => dot(c_agent_done()),
        ChatStatus::Idle => {}
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Image, true, format!("Status: {name}"))
    });
    response.on_hover_text(hover);
}

#[cfg(test)]
mod tests;
