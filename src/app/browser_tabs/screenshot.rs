//! Add to Chat with a page's screenshot. Taking it takes a moment, so what it is of is noted at
//! once, and the picker opens when it is there.

use std::sync::mpsc;

use eframe::egui;

use super::super::OxiApp;
use super::super::layout::TabId;
use super::super::selection_to_chat::{ChatContent, ChatText};
use super::TabAt;
use super::pages::page_action;
use super::view::page_text;
use crate::browser::PageInfo;

/// A screenshot being taken for a chat.
pub(super) struct Capture {
    of: TabAt,
    about: ChatText,
    /// Gets the PNG. Hangs up without one when it couldn't be taken, which the page then says.
    picture: mpsc::Receiver<Vec<u8>>,
}

impl OxiApp {
    /// Saves a screenshot of the visible part of browser tab `tab` of the active worktree, then
    /// adds it to a chat, with the title and address the page has now.
    pub(crate) fn add_page_screenshot_to_chat(&mut self, ctx: &egui::Context, tab: TabId) {
        let of = (self.layout_root(self.conv.active_workspace), tab);
        let capturing = self.browser_tabs.capture.as_ref();
        if capturing.is_some_and(|capture| capture.of == of) {
            return;
        }
        let page = self.browser_tabs.tab(&of.0, tab);
        let Some(page) = page.and_then(|tab| tab.info.as_ref()) else {
            self.add_to_chat(ctx, Err("This tab has no page yet.".to_owned()));
            return;
        };
        let (done, picture) = mpsc::channel();
        page_action(
            &self.browser_tabs.engine,
            &page.id,
            |engine, id| async move {
                let shot = engine.capture(&id, false).await?;
                let _ = done.send(shot.png);
                engine.request_repaint();
                Ok(())
            },
        );
        self.browser_tabs.capture = Some(Capture {
            of,
            about: about(page),
            picture,
        });
    }

    /// Every frame: opens the picker once the screenshot for a chat is there. It isn't wanted any
    /// more when the user has gone elsewhere or closed the tab.
    pub(super) fn follow_capture(&mut self, ctx: &egui::Context) {
        let Some(capture) = self.browser_tabs.capture.take() else {
            return;
        };
        let here = self.layout_root(self.conv.active_workspace) == capture.of.0
            && !self.conv.settings_page.open;
        if !here || !self.browser_tabs.tabs.contains_key(&capture.of) {
            return;
        }
        match capture.picture.try_recv() {
            Ok(bytes) => {
                let content = ChatContent::Image {
                    name: "The screenshot".to_owned(),
                    bytes,
                    about: Some(capture.about),
                };
                self.add_to_chat(ctx, Ok(content));
            }
            Err(mpsc::TryRecvError::Empty) => self.browser_tabs.capture = Some(capture),
            Err(mpsc::TryRecvError::Disconnected) => {}
        }
    }
}

/// Which page a screenshot is of.
fn about(page: &PageInfo) -> ChatText {
    let mut text = format!("URL: {}", page.url);
    if !page.failed_to_load && !page.title.is_empty() {
        text = format!("Title: {}\n{text}", page.title);
    }
    page_text("screenshot", &page.url, &text)
}
