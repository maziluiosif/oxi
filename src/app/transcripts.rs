//! Transcript view state per chat: scroll position, layout caches, the find bar, the message
//! menu and the card caches of each chat, kept while other chats are shown (see
//! [`TranscriptState`]). The messages themselves live on the chat's `Session`.
//!
//! [`ChatTranscripts`] stands in for the single transcript the app used to have:
//! `conv.transcript` dereferences to the current chat's state, so code written for one
//! transcript keeps working on the chat on screen. The current chat follows the active one
//! (see [`OxiApp::follow_active_chat`]).

use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};

use eframe::egui;

use super::OxiApp;
use super::state::{SessionKey, TranscriptState};
use crate::model::ChatId;

pub struct ChatTranscripts {
    /// The chat `conv.transcript` reads and writes. Always has an entry in `chats`.
    current: ChatId,
    chats: HashMap<ChatId, TranscriptState>,
}

impl ChatTranscripts {
    pub fn new(current: ChatId) -> Self {
        Self {
            current,
            chats: HashMap::from([(current, TranscriptState::for_chat(current))]),
        }
    }

    /// The state of `chat`, which need not be the current one.
    pub fn chat_mut(&mut self, chat: ChatId) -> &mut TranscriptState {
        self.chats
            .entry(chat)
            .or_insert_with(|| TranscriptState::for_chat(chat))
    }

    /// The state of `chat`, if it has any yet.
    pub fn get(&self, chat: ChatId) -> Option<&TranscriptState> {
        self.chats.get(&chat)
    }

    /// Every chat's state, the current one's included.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut TranscriptState> {
        self.chats.values_mut()
    }

    /// Drop the state of chats `keep` turns down. The current chat's always stays.
    pub fn retain(&mut self, mut keep: impl FnMut(ChatId, &TranscriptState) -> bool) {
        let current = self.current;
        self.chats
            .retain(|&chat, state| chat == current || keep(chat, state));
    }

    /// Make `chat` the one `conv.transcript` stands for. A chat seen for the first time starts
    /// with fresh state; one seen before gets its own back.
    pub fn follow(&mut self, chat: ChatId) {
        self.chat_mut(chat);
        self.current = chat;
    }
}

/// The id `chat`'s transcript is drawn under. It is the same in every pane, so the chat keeps
/// its scroll position (and the blocks unfolded in it) wherever it is shown. A chat is drawn in
/// at most one pane per frame.
pub(crate) fn transcript_ui_id(chat: ChatId) -> egui::Id {
    egui::Id::new("chat_transcript").with(chat)
}

impl Deref for ChatTranscripts {
    type Target = TranscriptState;

    fn deref(&self) -> &TranscriptState {
        &self.chats[&self.current]
    }
}

impl DerefMut for ChatTranscripts {
    fn deref_mut(&mut self) -> &mut TranscriptState {
        self.chats
            .get_mut(&self.current)
            .expect("the current chat has transcript state")
    }
}

impl OxiApp {
    /// The transcript state of the chat at `key`, which need not be the one on screen. A chat
    /// seen for the first time starts with fresh state.
    pub(crate) fn transcript_mut(&mut self, key: SessionKey) -> &mut TranscriptState {
        let chat = self.session_by_key(key).chat_id;
        self.conv.transcript.chat_mut(chat)
    }

    /// The transcript state of the chat at `key`, if it has any yet.
    pub(crate) fn transcript(&self, key: SessionKey) -> Option<&TranscriptState> {
        self.conv.transcript.get(self.session_by_key(key).chat_id)
    }

    /// Drop the transcript state of chats that are no longer listed (deleted, or their project
    /// removed). Call after removing rows.
    pub(crate) fn forget_gone_chat_transcripts(&mut self) {
        let listed: HashSet<ChatId> = self
            .conv
            .workspaces
            .iter()
            .flat_map(|workspace| workspace.sessions.iter().map(|session| session.chat_id))
            .collect();
        // A revert or diff still running from a card finishes first (its outcome is shown).
        self.conv
            .transcript
            .retain(|chat, state| listed.contains(&chat) || state.turn_changes.is_busy());
    }

    /// Point `conv.transcript` at the active chat. Called where the active chat changes, before
    /// anything there touches the transcript, and once per frame for any change that was missed.
    pub(crate) fn follow_active_chat(&mut self) {
        let chat = self.active_session().chat_id;
        self.conv.transcript.follow(chat);
    }
}

#[cfg(test)]
mod tests {
    use crate::app::OxiApp;
    use crate::app::state::{SessionKey, Workspace};
    use crate::model::Session;

    fn chat(name: &str) -> Session {
        let mut session = OxiApp::blank_session(name);
        session.session_file = Some(format!("/chats/transcripts/{name}.jsonl"));
        session
    }

    fn workspace(root: &str, names: &[&str]) -> Workspace {
        Workspace {
            root_path: root.into(),
            sessions: names.iter().map(|name| chat(name)).collect(),
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            worktree: None,
            added_at: None,
        }
    }

    /// `/a` with chats A0, A1, A2 and `/b` with B0, B1; A0 is open.
    fn app() -> OxiApp {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.workspaces = vec![
            workspace("/tmp/oxi-transcripts-a", &["A0", "A1", "A2"]),
            workspace("/tmp/oxi-transcripts-b", &["B0", "B1"]),
        ];
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        app.flow.sessions.clear();
        app.follow_active_chat();
        app
    }

    fn open_find(app: &mut OxiApp, query: &str) {
        app.find_in_chat(query);
    }

    fn find_query(app: &OxiApp) -> Option<&str> {
        app.conv.transcript.find.as_ref().map(|f| f.query.as_str())
    }

    /// The chat on screen was drawn: its one-time jump to the newest message is spent.
    fn drawn(app: &mut OxiApp) {
        app.conv.transcript.scroll_to_bottom_once = false;
    }

    /// Whether `key`'s chat jumps to its newest message the next time it is drawn.
    fn jumps_to_newest(app: &OxiApp, key: SessionKey) -> bool {
        let chat = app.session_by_key(key).chat_id;
        let state = app.conv.transcript.get(chat);
        state.is_none_or(|state| state.scroll_to_bottom_once)
    }

    #[test]
    fn a_turn_streaming_into_another_chat_scrolls_that_chat_not_the_one_on_screen() {
        let mut app = app();
        let (a0, a1) = (app.session_key(0, 0), app.session_key(0, 1));
        app.select_session_in_workspace(0, 1);
        drawn(&mut app);
        app.select_session_in_workspace(0, 0);
        drawn(&mut app);

        // A1's running turn reads a message the user sent into it.
        app.show_steered_message(a1, "and update the docs");

        assert!(!jumps_to_newest(&app, a0), "A0 stays where it was");
        assert!(jumps_to_newest(&app, a1), "A1 opens at its newest message");
    }

    #[test]
    fn switching_back_to_a_chat_shows_it_where_it_was_left() {
        let mut app = app();
        let (a0, a1, b0) = (
            app.session_key(0, 0),
            app.session_key(0, 1),
            app.session_key(1, 0),
        );
        drawn(&mut app);

        app.select_session_in_workspace(0, 1);
        assert!(
            jumps_to_newest(&app, a1),
            "a chat opens at its newest message"
        );
        drawn(&mut app);
        app.select_session_in_workspace(0, 0);
        assert!(!jumps_to_newest(&app, a0));

        app.select_workspace(1);
        assert!(jumps_to_newest(&app, b0));
        drawn(&mut app);
        app.select_workspace(0);
        assert!(!jumps_to_newest(&app, a0));
        app.select_session_in_workspace(0, 1);
        assert!(!jumps_to_newest(&app, a1));
        app.select_session_in_workspace(1, 0);
        assert!(!jumps_to_newest(&app, b0));
    }

    #[test]
    fn switching_chats_keeps_each_chats_transcript_state() {
        let mut app = app();
        open_find(&mut app, "needle");
        app.conv.transcript.stick_bottom_hold_frames = 7;

        app.select_session_in_workspace(0, 1);
        assert_eq!(find_query(&app), None, "A1 does not see A0's find bar");
        assert_eq!(app.conv.transcript.stick_bottom_hold_frames, 0);
        open_find(&mut app, "other");

        app.select_session_in_workspace(0, 0);
        assert_eq!(find_query(&app), Some("needle"), "A0 gets its own back");
        assert_eq!(app.conv.transcript.stick_bottom_hold_frames, 7);

        app.select_session_in_workspace(0, 1);
        assert_eq!(find_query(&app), Some("other"));
    }

    #[test]
    fn switching_projects_keeps_each_chats_transcript_state() {
        let mut app = app();
        open_find(&mut app, "needle");

        app.select_workspace(1);
        assert_eq!(find_query(&app), None, "B0 does not see A0's find bar");
        open_find(&mut app, "in b");

        app.select_workspace(0);
        assert_eq!(find_query(&app), Some("needle"));
        app.select_workspace(1);
        assert_eq!(find_query(&app), Some("in b"));
    }

    #[test]
    fn a_new_chat_starts_fresh_and_the_chat_it_pushed_down_keeps_its_state() {
        let mut app = app();
        open_find(&mut app, "needle");

        app.new_chat();
        assert_eq!(app.active_workspace().active, 0);
        assert_eq!(find_query(&app), None, "the new chat has no find bar");
        assert!(app.conv.transcript.scroll_to_bottom_once);

        app.select_session_in_workspace(0, 1);
        assert_eq!(app.active_session().title, "A0");
        assert_eq!(find_query(&app), Some("needle"));
    }

    #[test]
    fn rows_moving_around_a_chat_keep_its_state_attached() {
        let mut app = app();
        app.select_session_in_workspace(0, 2);
        open_find(&mut app, "two");
        app.select_session_in_workspace(0, 0);

        // Another process adds a chat at the top, then deletes A1 (now below A0).
        app.insert_session_row(0, chat("New"));
        assert_eq!(app.active_session().title, "A0");
        assert_eq!(find_query(&app), None);
        app.remove_session_row(0, 2);

        app.select_session_in_workspace(0, 2);
        assert_eq!(app.active_session().title, "A2");
        assert_eq!(find_query(&app), Some("two"));
        app.select_session_in_workspace(0, 0);
        assert_eq!(app.active_session().title, "New");
        assert_eq!(
            find_query(&app),
            None,
            "the new row did not inherit A0's state"
        );
    }

    #[test]
    fn a_chat_that_goes_away_takes_its_state_with_it() {
        let mut app = app();
        app.select_session_in_workspace(0, 2);
        let a2 = app.active_session().chat_id;
        open_find(&mut app, "two");
        app.select_workspace(1);
        let b0 = app.active_session().chat_id;
        open_find(&mut app, "in b");
        app.select_workspace(0);
        app.select_session_in_workspace(0, 0);

        app.remove_session_row(0, 1);
        assert!(app.conv.transcript.get(a2).is_some(), "only A1 went away");
        app.remove_session_row(0, 1);
        assert!(app.conv.transcript.get(a2).is_none());

        app.delete_workspace(1);
        assert!(app.conv.transcript.get(b0).is_none());
        assert_eq!(find_query(&app), None, "A2's state did not land on A0");
    }
}
