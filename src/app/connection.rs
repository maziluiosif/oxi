use crate::model::MsgRole;
use crate::session_store;

use super::{OxiApp, SessionKey};

impl OxiApp {
    /// Stop the local agent run for the active session.
    pub(crate) fn send_abort(&mut self) {
        let key = self.active_session_key();
        self.stop_agent_run(key);
    }

    pub(crate) fn stop_agent_run(&mut self, key: SessionKey) {
        if self.remote_offline(key) {
            self.notify_chat(
                key,
                "Couldn’t stop the remote task. Reconnect and try again.",
            );
            return;
        }
        // The daemon stops it and sends the end of the turn like for any other turn.
        if self.is_daemon_key(key) && self.remote_cancel(key) {
            return;
        }
        // Kept on the chat's tab, so it outlives the run entry pruned below.
        if self.run_state(key).is_some_and(|run| run.waiting_response) {
            self.record_outcome(key, super::layout::Outcome::Stopped);
        }
        self.invalidate_wire_cache(key);
        self.close_turn_bookkeeping(key);
        if let Some(state) = self.flow.sessions.get_mut(&key) {
            state.clear_agent();
            state.reset_after_disconnect();
        }

        if let Some(last) = self.conv.workspaces[key.workspace_idx].sessions[key.session_idx]
            .messages
            .iter_mut()
            .rev()
            .find(|m| m.role == MsgRole::Assistant)
        {
            last.finish_streaming();
        }

        let root_path = self.conv.workspaces[key.workspace_idx].root_path.clone();
        if self.is_daemon_key(key) {
        } else if let Err(e) =
            session_store::save_session_messages(&root_path, self.session_mut_by_key(key))
        {
            self.run_state_mut(key).stream_error = Some(format!("Save session: {e}"));
        }

        self.flow.sessions.retain(|_, state| {
            state.agent_rx.is_some()
                || state.waiting_response
                || state.stream_error.is_some()
                || state.keeps_chat_modes()
        });
    }
}
