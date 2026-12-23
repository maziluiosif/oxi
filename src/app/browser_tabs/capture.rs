//! Add to Chat with what a page shows: its selected text, or a screenshot. Getting it from the
//! page takes a moment, so what it is of is noted at once, and the picker opens when it is there.

use std::sync::mpsc;
use std::time::Duration;

use eframe::egui;

use super::super::OxiApp;
use super::super::attachments::too_large_as_text;
use super::super::layout::TabId;
use super::super::selection_to_chat::ChatContent;
use super::TabAt;
use super::pages::page_action;
use super::view::page_text;
use crate::browser::{PageInfo, Selection};

/// Something being taken from a page for a chat.
pub(super) struct Capture {
    of: TabAt,
    /// The page as it was when the user asked.
    page: PageInfo,
    /// Hangs up without anything when it couldn't be taken, which the page then says.
    taken: mpsc::Receiver<Taken>,
}

enum Taken {
    Text(String),
    /// More text is selected than a chat takes.
    TooMuchText,
    /// The PNG.
    Screenshot(Vec<u8>),
}

impl OxiApp {
    /// Adds the text selected in browser tab `tab` of the active worktree to a chat, with the
    /// title and address the page has now. Without any, or when it can't be read, it does what
    /// the camera button does.
    pub(crate) fn add_page_to_chat(&mut self, ctx: &egui::Context, tab: TabId) {
        self.capture_page(ctx, tab, true);
    }

    /// Saves a screenshot of the visible part of browser tab `tab` of the active worktree, then
    /// adds it to a chat, with the title and address the page has now.
    pub(crate) fn add_page_screenshot_to_chat(&mut self, ctx: &egui::Context, tab: TabId) {
        self.capture_page(ctx, tab, false);
    }

    fn capture_page(&mut self, ctx: &egui::Context, tab: TabId, selection_first: bool) {
        let of = (self.layout_root(self.conv.active_workspace), tab);
        let capturing = self.browser_tabs.capture.as_ref();
        if capturing.is_some_and(|capture| capture.of == of) {
            return;
        }
        let page = self.browser_tabs.tab(&of.0, tab);
        let Some(page) = page.and_then(|tab| tab.info.clone()) else {
            self.add_to_chat(ctx, Err("This tab has no page yet.".to_owned()));
            return;
        };
        let (done, taken) = mpsc::channel();
        page_action(
            &self.browser_tabs.engine,
            &page.id,
            move |engine, id| async move {
                let selection = if selection_first {
                    engine.selection(&id).await.unwrap_or(Selection::None)
                } else {
                    Selection::None
                };
                let _ = done.send(match selection {
                    Selection::Text(text) => Taken::Text(text),
                    Selection::TooLong => Taken::TooMuchText,
                    Selection::None => Taken::Screenshot(engine.capture(&id, false).await?.png),
                });
                engine.request_repaint();
                Ok(())
            },
        );
        let capture = Capture { of, page, taken };
        if self.browser_tabs.capture.replace(capture).is_some() {
            let why = "The other page wasn't added: only one can be added at a time.";
            crate::ui::chrome::show_error_toast(ctx, why);
        }
    }

    /// Every frame: opens the picker once what a chat gets from a page is there, and no dialog or
    /// other picker is open. It isn't wanted any more when the user has gone elsewhere or closed
    /// the tab.
    pub(super) fn follow_capture(&mut self, ctx: &egui::Context) {
        let Some(capture) = self.browser_tabs.capture.take() else {
            return;
        };
        let here = self.layout_root(self.conv.active_workspace) == capture.of.0
            && !self.conv.settings_page.open;
        if !here || !self.browser_tabs.tabs.contains_key(&capture.of) {
            return;
        }
        if self.dialog_or_picker_open(ctx) {
            // Some dialogs still count as open in the frame after they close, and nothing else
            // may ask for another one.
            ctx.request_repaint_after(Duration::from_millis(100));
            self.browser_tabs.capture = Some(capture);
            return;
        }
        match capture.taken.try_recv() {
            Ok(taken) => self.add_to_chat(ctx, content(&capture.page, taken)),
            Err(mpsc::TryRecvError::Empty) => self.browser_tabs.capture = Some(capture),
            Err(mpsc::TryRecvError::Disconnected) => {}
        }
    }
}

/// What a chat gets of what was `taken` from `page`; `Err` says why it gets nothing.
fn content(page: &PageInfo, taken: Taken) -> Result<ChatContent, String> {
    let about = about(page);
    match taken {
        Taken::Text(selected) => {
            let text = format!("{about}\n\n{selected}");
            let text = page_text("selection", &page.url, &text);
            Ok(ChatContent::Text(text))
        }
        Taken::TooMuchText => Err(too_large_as_text("The selected text")),
        Taken::Screenshot(bytes) => Ok(ChatContent::Image {
            name: "The screenshot".to_owned(),
            bytes,
            about: Some(page_text("screenshot", &page.url, &about)),
        }),
    }
}

/// Which page something is from.
fn about(page: &PageInfo) -> String {
    let url = format!("URL: {}", page.url);
    if page.failed_to_load || page.title.is_empty() {
        return url;
    }
    format!("Title: {}\n{url}", page.title)
}
