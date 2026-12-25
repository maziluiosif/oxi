//! Composer state per chat: the draft with its attachments, the notice, the place in the prompt
//! history and the measurements of each chat's composer (see [`ComposerState`]). A chat keeps
//! its own while others are current, so making one current moves no draft.
//!
//! Reach a chat's composer by row with [`OxiApp::composer`] / [`OxiApp::composer_mut`], by chat
//! with [`ChatComposers::chat`] / [`ChatComposers::chat_mut`], and the current chat's with
//! [`OxiApp::current_composer`] / [`OxiApp::current_composer_mut`]. Rows can move while a message
//! is sent (`/new` adds one), so code that does so holds on to the [`ChatId`].

use std::collections::HashMap;
use std::sync::LazyLock;

use eframe::egui::{Context, Id};

use super::OxiApp;
use super::compaction::QueuedSend;
use super::state::{ComposerState, SessionKey};
use crate::model::{ChatId, Session};

/// Prompts kept for ↑ and ↓.
const HISTORY_LEN: usize = 100;

/// What a chat nothing was written in has.
static BLANK: LazyLock<ComposerState> = LazyLock::new(ComposerState::default);

/// The text field of `chat`'s composer. It depends on the chat only: a press on it still counts
/// when it is also what makes the chat the current one.
pub(crate) fn input_id(chat: ChatId) -> Id {
    Id::new(("composer_input", chat))
}

/// Every chat's composer, and what the composers share.
#[derive(Default)]
pub struct ChatComposers {
    chats: HashMap<ChatId, ComposerState>,
    /// Drafts put aside with Cmd/Ctrl+Shift+S (see `app::stash`), oldest first.
    pub stash: Vec<QueuedSend>,
    /// Prompts sent from any chat, newest first.
    pub history: Vec<String>,
    /// The next send was made with Cmd/Ctrl+Enter: while the chat answers, it does the opposite
    /// of the "Send follow-ups into the running response" setting.
    pub alternate_send: bool,
    /// Set when navigation should hand keyboard focus back to the current chat's composer.
    pub focus_next_frame: bool,
    /// The current chat when its composer was last drawn: the keyboard follows from there.
    pub last_current: Option<ChatId>,
}

impl ChatComposers {
    /// The composer of `chat`; a blank one when nothing was written in it yet.
    pub fn chat(&self, chat: ChatId) -> &ComposerState {
        self.chats.get(&chat).unwrap_or(&BLANK)
    }

    pub fn chat_mut(&mut self, chat: ChatId) -> &mut ComposerState {
        self.chats.entry(chat).or_default()
    }

    /// Every chat's composer that has any state.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut ComposerState> {
        self.chats.values_mut()
    }

    /// Drop the composers of chats `keep` turns down.
    pub fn retain(&mut self, mut keep: impl FnMut(ChatId) -> bool) {
        self.chats.retain(|&chat, _| keep(chat));
    }

    /// Adds a sent prompt to the history all chats share. A chat that is going through the
    /// history stays on the prompt it shows.
    pub fn remember_prompt(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() || self.history.first().is_some_and(|last| last == text) {
            return;
        }
        self.history.insert(0, text.to_string());
        self.history.truncate(HISTORY_LEN);
        for composer in self.chats.values_mut() {
            if let Some(index) = &mut composer.history_index {
                *index = (*index + 1).min(self.history.len() - 1);
            }
        }
    }
}

impl ComposerState {
    /// Whether something is written or attached. Diff review comments, which go out with the
    /// next message, are not part of a chat's composer.
    pub fn has_draft(&self) -> bool {
        !self.input.trim().is_empty() || self.has_attachments()
    }

    pub fn has_attachments(&self) -> bool {
        !self.pending_images.is_empty() || !self.pending_texts.is_empty()
    }

    /// Moves the text and attachments out, leaving none.
    pub fn take_draft(&mut self) -> QueuedSend {
        QueuedSend {
            text: std::mem::take(&mut self.input),
            images: std::mem::take(&mut self.pending_images),
            texts: std::mem::take(&mut self.pending_texts),
        }
    }

    /// [`Self::take_draft`] as a message to send: without the space around its text.
    pub fn take_message(&mut self) -> QueuedSend {
        let mut message = self.take_draft();
        message.text = message.text.trim().to_string();
        message
    }

    /// Puts `draft` in the place of what is written and attached.
    pub fn put_draft(&mut self, draft: QueuedSend) {
        self.input = draft.text;
        self.pending_images = draft.images;
        self.pending_texts = draft.texts;
    }

    /// Stops going through the prompt history: ↑ starts at the newest prompt again.
    pub fn leave_history(&mut self) {
        self.history_index = None;
        self.history_draft.clear();
    }
}

impl OxiApp {
    /// The composer of the chat at `key`, which need not be the current one.
    pub(crate) fn composer(&self, key: SessionKey) -> &ComposerState {
        self.composer_of(self.session_by_key(key))
    }

    pub(crate) fn composer_mut(&mut self, key: SessionKey) -> &mut ComposerState {
        let chat = self.session_by_key(key).chat_id;
        self.conv.composers.chat_mut(chat)
    }

    pub(crate) fn composer_of(&self, session: &Session) -> &ComposerState {
        self.conv.composers.chat(session.chat_id)
    }

    /// The row of `chat`, unless it is gone. For code that holds on to a chat while rows move.
    pub(crate) fn row_of_chat(&self, chat: ChatId) -> Option<SessionKey> {
        let find = |workspace_idx: usize| {
            let sessions = &self.conv.workspaces.get(workspace_idx)?.sessions;
            let session_idx = sessions
                .iter()
                .position(|session| session.chat_id == chat)?;
            Some(self.session_key(workspace_idx, session_idx))
        };
        // Nearly always the active workspace's.
        find(self.conv.active_workspace).or_else(|| (0..self.conv.workspaces.len()).find_map(find))
    }

    /// The text field of `key`'s composer.
    pub(crate) fn composer_input_id(&self, key: SessionKey) -> Id {
        input_id(self.session_by_key(key).chat_id)
    }

    /// Whether the keyboard is in the current chat's composer.
    pub(crate) fn composer_focused(&self, ctx: &Context) -> bool {
        let input = self.composer_input_id(self.active_session_key());
        ctx.memory(|memory| memory.has_focus(input))
    }

    /// The current chat's composer.
    pub(crate) fn current_composer(&self) -> &ComposerState {
        self.composer_of(self.active_session())
    }

    pub(crate) fn current_composer_mut(&mut self) -> &mut ComposerState {
        self.composer_mut(self.active_session_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::Workspace;

    fn chat(name: &str) -> Session {
        let mut session = OxiApp::blank_session(name);
        session.session_file = Some(format!("/chats/composers/{name}.jsonl"));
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

    /// `/a` with chats A0, A1, A2 and `/b` with B0; A0 is current.
    fn app() -> OxiApp {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.workspaces = vec![
            workspace("/tmp/oxi-composers-a", &["A0", "A1", "A2"]),
            workspace("/tmp/oxi-composers-b", &["B0"]),
        ];
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        app.conv.composers = Default::default();
        app.flow.sessions.clear();
        app
    }

    fn write(app: &mut OxiApp, text: &str) {
        let composer = app.current_composer_mut();
        composer.input = text.into();
        composer.pending_images = vec![(text.into(), vec![1])];
    }

    /// Text and first image name of the chat titled `name`.
    fn draft<'a>(app: &'a OxiApp, name: &str) -> (&'a str, Option<&'a str>) {
        let mut chats = app.conv.workspaces.iter().flat_map(|ws| &ws.sessions);
        let composer = app.composer_of(chats.find(|chat| chat.title == name).unwrap());
        let image = composer.pending_images.first();
        (&composer.input, image.map(|(name, _)| name.as_str()))
    }

    #[test]
    fn each_chat_keeps_its_own_draft_while_others_are_current() {
        let mut app = app();
        write(&mut app, "for A0");
        app.select_session_in_workspace(0, 1);
        assert_eq!(app.current_composer().input, "");
        write(&mut app, "for A1");
        app.select_workspace(1);
        write(&mut app, "for B0");

        assert_eq!(draft(&app, "A0"), ("for A0", Some("for A0")));
        assert_eq!(draft(&app, "A1"), ("for A1", Some("for A1")));
        assert_eq!(draft(&app, "B0"), ("for B0", Some("for B0")));
        app.select_session_in_workspace(0, 0);
        assert_eq!(app.current_composer().input, "for A0");
    }

    #[test]
    fn drafts_follow_their_chats_when_rows_move_and_go_with_deleted_ones() {
        let mut app = app();
        write(&mut app, "for A0");
        app.select_session_in_workspace(0, 2);
        write(&mut app, "for A2");

        app.new_chat();
        assert_eq!(app.current_composer().input, "", "a new chat starts blank");
        assert_eq!(draft(&app, "A0"), ("for A0", Some("for A0")));
        assert_eq!(draft(&app, "A2"), ("for A2", Some("for A2")));

        let row = |app: &OxiApp, name: &str| {
            let chats = &app.conv.workspaces[0].sessions;
            chats.iter().position(|chat| chat.title == name).unwrap()
        };
        let gone = app.conv.workspaces[0].sessions[row(&app, "A0")].chat_id;
        app.delete_session(row(&app, "A0"));
        assert_eq!(draft(&app, "A2"), ("for A2", Some("for A2")));
        assert!(!app.conv.composers.chats.contains_key(&gone));
    }

    #[test]
    fn a_prompt_edit_waits_in_its_chat() {
        let mut app = app();
        write(&mut app, "the old prompt");
        app.current_composer_mut().editing_last_prompt = Some(crate::app::state::PromptEditState {
            previous_input: "a draft".into(),
            previous_images: Vec::new(),
            previous_texts: Vec::new(),
        });
        app.select_session_in_workspace(0, 1);
        assert!(app.current_composer().editing_last_prompt.is_none());
        assert!(app.chat_is_busy(app.session_key(0, 0)));
        assert!(!app.chat_is_busy(app.session_key(0, 1)));

        app.select_session_in_workspace(0, 0);
        assert_eq!(app.current_composer().input, "the old prompt");
        app.cancel_edit_last_prompt();
        assert_eq!(app.current_composer().input, "a draft");
    }

    #[test]
    fn a_new_chat_command_waiting_in_a_queue_leaves_every_draft_alone() {
        let mut app = app();
        // A folder that exists: a chat whose folder is gone keeps the message.
        app.conv.workspaces[0].root_path = std::env::temp_dir().to_string_lossy().into_owned();
        write(&mut app, "for A0");
        let message = QueuedSend {
            text: "/new".into(),
            images: Vec::new(),
            texts: Vec::new(),
        };
        app.send_queued(app.session_key(0, 0), message, false);

        assert_eq!(app.conv.workspaces[0].sessions.len(), 4);
        assert_eq!(app.current_composer().input, "");
        assert_eq!(draft(&app, "A0"), ("for A0", Some("for A0")));
        assert_eq!(draft(&app, "A1"), ("", None));
    }

    #[test]
    fn a_prompt_sent_elsewhere_leaves_a_chats_place_in_the_history() {
        let mut composers = ChatComposers::default();
        let (reading, other) = (ChatId::fresh(), ChatId::fresh());
        composers.remember_prompt("older");
        composers.remember_prompt("newer");
        composers.chat_mut(reading).history_index = Some(1);
        composers.chat_mut(other).history_index = None;

        composers.remember_prompt("newest");
        let index = composers.chat(reading).history_index.unwrap();
        assert_eq!(composers.history[index], "older");
        assert_eq!(composers.chat(other).history_index, None);

        for i in 0..2 * HISTORY_LEN {
            composers.remember_prompt(&format!("prompt {i}"));
        }
        assert_eq!(composers.history.len(), HISTORY_LEN);
        let index = composers.chat(reading).history_index.unwrap();
        assert!(index < HISTORY_LEN);
    }
}
