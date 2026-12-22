//! "Add to Chat": the one path from what a surface shows to a chat's draft. A surface captures
//! its content as [`ChatContent`] when the action is triggered and calls
//! [`OxiApp::add_to_chat`]; which chat gets it, opening one, limits, notices and focus are
//! decided here. It never sends a message.
//!
//! The editor's surface is here too (Cmd/Ctrl+Alt+L; Cmd+Shift+L is Sublime's Split into Lines):
//! its selection becomes a text attachment named `path:start-end`.

use std::path::Path;

use eframe::egui;

use super::OxiApp;
use super::attachments::Outcome;
use super::layout::ChatRef;
use crate::model::UserAttachment;

/// A text attachment.
pub(crate) struct ChatText {
    pub(crate) name: String,
    pub(crate) text: String,
}

impl ChatText {
    /// `text` in a code fence.
    pub(crate) fn fenced(name: String, lang: &str, text: &str) -> Self {
        Self {
            name,
            text: format!("```{lang}\n{}\n```", text.trim_end_matches('\n')),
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

/// The chat of the active worktree that gets the content.
enum ChatTarget {
    New,
    /// By reference, since chat rows shift.
    Open(ChatRef),
}

impl OxiApp {
    /// Adds captured `content` to a chat of the active worktree: the current one, or a new one
    /// when none is open. `Err` says why there is nothing to add; the user is told, and no chat
    /// changes.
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
        let target = match self.current_chat_key() {
            Some(key) => ChatTarget::Open(self.tab_chat_ref(key.workspace_idx, key.session_idx)),
            None => ChatTarget::New,
        };
        self.add_to_chosen_chat(ctx, target, content);
    }

    /// Brings `target` forward with its composer focused, then adds `content` after the draft
    /// and attachments it has.
    fn add_to_chosen_chat(
        &mut self,
        ctx: &egui::Context,
        target: ChatTarget,
        content: ChatContent,
    ) {
        // Selecting swaps the chat's draft into the composer, so it comes first.
        match target {
            ChatTarget::New => self.new_chat(),
            ChatTarget::Open(chat) => {
                let wi = self.conv.active_workspace;
                let Some(si) = self.session_of_chat(wi, &chat) else {
                    crate::ui::chrome::show_error_toast(
                        ctx,
                        "That chat is gone, so nothing was added.",
                    );
                    return;
                };
                self.select_session_in_workspace(wi, si);
            }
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
mod tests;
