//! "Add to Chat": the one path from what a surface shows to a chat's draft. A surface captures
//! its content as [`ChatContent`] when the action is triggered and calls
//! [`OxiApp::add_to_chat`]; asking which chat gets it, opening one, limits, notices and focus
//! are decided here. It never sends a message.
//!
//! The editor's surface is here too (Cmd/Ctrl+Alt+L; Cmd+Shift+L is Sublime's Split into Lines):
//! its selection becomes a text attachment named `path:start-end`.

use std::path::Path;
use std::time::SystemTime;

use eframe::egui;

use super::OxiApp;
use super::attachments::Outcome;
use super::file_explorer::fuzzy_path_score;
use super::layout::ChatRef;
use crate::model::UserAttachment;

/// The most chats the picker lists.
const MAX_CHATS: usize = 100;

/// A text attachment.
pub(crate) struct ChatText {
    pub(crate) name: String,
    pub(crate) text: String,
}

impl ChatText {
    /// `text` in a code fence, longer than any run of backticks in it, so none ends it early.
    pub(crate) fn fenced(name: String, lang: &str, text: &str) -> Self {
        let runs = text.split(|c| c != '`').map(str::len);
        let fence = "`".repeat(runs.max().unwrap_or(0).max(2) + 1);
        Self {
            name,
            text: format!("{fence}{lang}\n{}\n{fence}", text.trim_end_matches('\n')),
        }
    }
}

/// What an Add to Chat adds, as it was when the action was triggered.
pub(crate) enum ChatContent {
    Text(ChatText),
    /// An image. The composer shows images without a name, so `about` can say what it is;
    /// `name` is what the notice calls it when it can't be attached.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no surface captures images yet")
    )]
    Image {
        name: String,
        bytes: Vec<u8>,
        about: Option<ChatText>,
    },
    /// A file or folder of the worktree, mentioned as `@path`: its path from the worktree's
    /// root, with `/` separators and no spaces.
    #[cfg_attr(not(test), expect(dead_code, reason = "no surface captures paths yet"))]
    Path(String),
}

/// The chat that gets the content.
#[derive(Clone, PartialEq)]
pub(crate) enum ChatTarget {
    New,
    /// By reference, since chat rows shift.
    Existing(ChatRef),
}

/// An Add to Chat whose chat is still to be chosen: the picker is open on `choices`.
pub(crate) struct AddingToChat {
    content: ChatContent,
    /// The worktree it was triggered in, by its root.
    root: String,
    /// As they were when the picker opened: a list that changed under the user's Enter could
    /// send the content to another chat.
    choices: Vec<ChatChoice>,
    /// Set by the terminal panel, so focus can go back to it: it is never the view in front.
    pub(crate) from_terminal_panel: bool,
}

/// Where focus goes back to when no chat is chosen.
#[derive(Clone, Copy)]
pub(crate) enum FocusBack {
    Widget(egui::Id),
    TerminalPanel,
    /// The view in front: a click on a menu item or button took focus before it triggered the
    /// action.
    View,
}

/// A chat the picker offers.
pub(crate) struct ChatChoice {
    pub(crate) target: ChatTarget,
    pub(crate) title: String,
    pub(crate) standing: Standing,
    /// `None` for a new chat.
    pub(crate) modified: Option<SystemTime>,
}

/// What a choice is to the user, in the order the picker lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Standing {
    Current,
    New,
    Open,
    Archived,
}

impl OxiApp {
    /// Adds captured `content` to the chat of the active worktree that the user picks, or to a
    /// new one when none is open. `Err` says why there is nothing to add; the user is told, and
    /// no chat changes.
    pub(crate) fn add_to_chat(
        &mut self,
        ctx: &egui::Context,
        content: Result<ChatContent, String>,
    ) {
        let content = match content {
            Ok(content) => content,
            Err(why) => {
                // Not a composer notice: the surface often covers the composer.
                crate::ui::chrome::show_error_toast(ctx, why);
                return;
            }
        };
        if self.no_project_open() {
            crate::ui::chrome::show_error_toast(ctx, "Open a folder to chat about this.");
            return;
        }
        let root = self.active_workspace().root_path.clone();
        if self.current_chat_key().is_none() {
            self.add_to_chosen_chat(ctx, &root, ChatTarget::New, content);
            return;
        }
        let choices = self.chats_to_choose_from();
        self.open_chat_choice_picker();
        self.adding_to_chat = Some(AddingToChat {
            content,
            root,
            choices,
            from_terminal_panel: false,
        });
    }

    /// The chats of the active worktree that an Add to Chat can go to: the open and the archived
    /// ones, but none that a lead owns.
    fn chats_to_choose_from(&self) -> Vec<ChatChoice> {
        let wi = self.conv.active_workspace;
        let ws = &self.conv.workspaces[wi];
        let current = self.current_chat_key().map(|key| key.session_idx);
        let open = self.chat_tabs(wi).unwrap_or_default();
        let new = ChatChoice {
            target: ChatTarget::New,
            title: "New Chat".to_owned(),
            standing: Standing::New,
            modified: None,
        };
        let chats = ws.sessions.iter().enumerate().filter_map(|(si, session)| {
            let file = session.session_file.as_ref();
            let standing = if current == Some(si) {
                Standing::Current
            } else if open.iter().any(|tab| tab.si == si) {
                Standing::Open
            } else if file.is_some_and(|file| ws.archived.contains(file)) {
                Standing::Archived
            } else {
                return None;
            };
            let owned = self.chat_owner(wi, si).is_some()
                || self.hidden_worker_chat(file.map(String::as_str));
            (!owned).then(|| ChatChoice {
                target: ChatTarget::Existing(self.tab_chat_ref(wi, si)),
                title: session.title.clone(),
                standing,
                modified: Some(session.modified),
            })
        });
        std::iter::once(new).chain(chats).collect()
    }

    /// What the picker lists for `query`; nothing when no Add to Chat is waiting for its chat.
    pub(crate) fn chat_choices(&self, query: &str) -> Vec<&ChatChoice> {
        self.adding_to_chat
            .as_ref()
            .map(|adding| rank_choices(&adding.choices, query))
            .unwrap_or_default()
    }

    /// Closes the picker and adds what it was opened for to `target`. With none chosen, or one
    /// that is gone, the content is dropped and focus goes back to where it was.
    pub(crate) fn finish_adding_to_chat(
        &mut self,
        ctx: &egui::Context,
        target: Option<ChatTarget>,
    ) {
        let Some(adding) = self.adding_to_chat.take() else {
            return;
        };
        self.cancel_file_picker();
        let focus = self.conv.editor.file_picker_return_focus.take().flatten();
        if let Some(target) = target
            && self.add_to_chosen_chat(ctx, &adding.root, target, adding.content)
        {
            return;
        }
        let back = match focus {
            Some(id) => FocusBack::Widget(id),
            None if adding.from_terminal_panel => FocusBack::TerminalPanel,
            None => FocusBack::View,
        };
        if ctx.input(|i| i.pointer.any_down()) {
            // egui takes focus from what a click missed, when the button goes up.
            ctx.memory_mut(|memory| memory.stop_text_input());
            self.focus_after_press = Some(back);
        } else {
            self.give_focus_back(ctx, back);
        }
    }

    /// Every frame, after the views: gives focus back once the press that closed the picker is
    /// over, unless it clicked something that took focus.
    pub(crate) fn follow_press_that_closed_picker(&mut self, ctx: &egui::Context) {
        if self.focus_after_press.is_none() || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        if let Some(back) = self.focus_after_press.take()
            && ctx.memory(|memory| memory.focused()).is_none()
        {
            self.give_focus_back(ctx, back);
        }
    }

    fn give_focus_back(&mut self, ctx: &egui::Context, back: FocusBack) {
        match back {
            FocusBack::Widget(id) => ctx.memory_mut(|memory| memory.request_focus(id)),
            FocusBack::TerminalPanel => self.conv.terminal_panel.focus_next_frame = true,
            FocusBack::View => self.focus_active_view_next_frame(),
        }
    }

    /// Brings `target`, a chat of the worktree at `root`, forward with its composer focused,
    /// then adds `content` after the draft and attachments it has. `false` when that chat is
    /// gone.
    fn add_to_chosen_chat(
        &mut self,
        ctx: &egui::Context,
        root: &str,
        target: ChatTarget,
        content: ChatContent,
    ) -> bool {
        // Selecting swaps the chat's draft into the composer, so it comes first.
        if self.bring_forward(root, target).is_none() {
            crate::ui::chrome::show_error_toast(ctx, "That chat is gone, so nothing was added.");
            return false;
        }
        // A subagent's transcript would cover the composer.
        self.close_subagent(ctx, self.active_session_key());
        self.conv.composer.notice = None;
        match content {
            ChatContent::Text(text) => self.attach_text(text),
            ChatContent::Image { name, bytes, about } => {
                match self.attach_image_bytes(&name, bytes) {
                    Outcome::Refused(why) => self.notify_composer(why),
                    _ => {
                        if let Some(about) = about {
                            self.attach_text(about);
                        }
                    }
                }
            }
            ChatContent::Path(path) => self.insert_mention(&path),
        }
        self.terminal_ui.focus_pane_next_frame = None;
        self.focus_active_view_next_frame();
        true
    }

    /// Selects or creates `target` in the worktree at `root`. `None` when it is gone.
    fn bring_forward(&mut self, root: &str, target: ChatTarget) -> Option<()> {
        let mut worktrees = self.conv.workspaces.iter();
        let wi = worktrees.position(|ws| ws.root_path == root)?;
        match target {
            ChatTarget::New => {
                self.select_workspace(wi);
                self.new_chat();
            }
            ChatTarget::Existing(chat) => {
                let si = self.session_of_chat(wi, &chat)?;
                self.select_session_in_workspace(wi, si);
            }
        }
        Some(())
    }

    fn attach_text(&mut self, ChatText { name, text }: ChatText) {
        self.conv
            .composer
            .pending_texts
            .push(UserAttachment::Text { name, text });
    }

    /// Adds the editor's selection to a chat.
    pub(crate) fn add_editor_selection_to_chat(&mut self, ctx: &egui::Context) {
        let Some(document) = self.conv.editor.active_document() else {
            return;
        };
        let root = Path::new(&self.active_workspace().root_path);
        let path = document
            .path
            .strip_prefix(root)
            .unwrap_or(&document.path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = self
            .conv
            .editor
            .editor_selection_chars
            .filter(|(start, end)| start < end)
            .map(|(start, end)| {
                ChatContent::Text(selection_text(&document.content, start, end, &path))
            })
            .ok_or_else(|| "Select some code in the editor first.".to_owned());
        self.add_to_chat(ctx, content);
    }
}

/// `choices` as the picker lists them for `query`. Without one: the current chat, a new one, the
/// other open ones, most recent first. With one: the chats whose title matches, archived ones
/// too, best match first and at most [`MAX_CHATS`], and a new chat last unless it matches as
/// well.
fn rank_choices<'a>(choices: &'a [ChatChoice], query: &str) -> Vec<&'a ChatChoice> {
    let mut ranked: Vec<(Option<i64>, &ChatChoice)> = choices
        .iter()
        .filter_map(|choice| {
            let score = if query.is_empty() {
                (choice.standing != Standing::Archived).then_some(0)
            } else {
                fuzzy_path_score(&choice.title, query)
            };
            (score.is_some() || choice.standing == Standing::New).then_some((score, choice))
        })
        .collect();
    ranked.sort_by(|(a_score, a), (b_score, b)| {
        b_score
            .cmp(a_score)
            .then(a.standing.cmp(&b.standing))
            .then(b.modified.cmp(&a.modified))
    });
    ranked
        .into_iter()
        .enumerate()
        .filter(|(at, (_, choice))| *at < MAX_CHATS || choice.standing == Standing::New)
        .map(|(_, (_, choice))| choice)
        .collect()
}

/// The selected chars `start..end` of `content` as a fenced attachment named after their lines.
fn selection_text(content: &str, start: usize, end: usize, path: &str) -> ChatText {
    let byte = |chars: usize| {
        content
            .char_indices()
            .nth(chars)
            .map_or(content.len(), |(i, _)| i)
    };
    let (from, to) = (byte(start), byte(end));
    let snippet = &content[from..to];
    let first_line = content[..from].matches('\n').count() + 1;
    // A selection ending right after a newline does not reach into the next line.
    let last_line = first_line + snippet.trim_end_matches('\n').matches('\n').count();
    let lang = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let name = if first_line == last_line {
        format!("{path}:{first_line}")
    } else {
        format!("{path}:{first_line}-{last_line}")
    };
    ChatText::fenced(name, lang, snippet)
}

#[cfg(test)]
pub(crate) mod tests;
