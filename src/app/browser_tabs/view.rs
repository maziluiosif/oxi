//! A browser tab's content: one toolbar row, what its page reports, the page, and its console.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Key, Layout, Margin, RichText, Stroke, Ui,
};

use super::super::OxiApp;
use super::super::add_to_chat::{ChatContent, ChatText, add_to_chat_label};
use super::super::layout::TabId;
use super::TabAt;
use super::keys::{hold_focus, page_widget};
use super::pages::{PageEvent, page_action};
use super::viewport::Viewport;
use crate::browser::{BrowserManager, EngineStatus, PageId, PageSnapshot, format_console_logs};
use crate::theme::*;

const TOOL_H: f32 = 22.0;
const NOTICE_FOR: Duration = Duration::from_secs(3);
const QUICK_OPEN: [&str; 3] = ["localhost:3000", "localhost:5173", "localhost:8080"];

/// What a browser tab shows around its page.
#[derive(Default)]
pub(super) struct PageView {
    /// What the address bar holds.
    address: String,
    /// The page's address when the bar last took it over.
    synced_address: String,
    console_open: bool,
    notice: Option<(String, Instant)>,
    /// The last frame the tab was drawn in.
    seen_in: Option<u64>,
    /// Where keyboard focus goes when next drawn.
    focus: Option<Focus>,
    viewport: Viewport,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Address,
    /// Even before there is a page, so typing never lands in a chat beside it.
    Page,
}

/// What a tab's content asks for.
enum Ask {
    Load(String),
    BrowserSettings,
    AddToChat(Result<ChatContent, String>),
    AddScreenshot,
    UseRemote,
}

impl PageView {
    pub(super) fn focus_next_frame(&mut self, address: bool) {
        self.focus = Some(if address { Focus::Address } else { Focus::Page });
    }

    pub(super) fn notify(&mut self, text: String) {
        self.notice = Some((text, Instant::now()));
    }

    /// Notes that the tab is drawn in `frame`. `true` when it wasn't in the one before.
    fn comes_into_view(&mut self, frame: u64) -> bool {
        let before = self.seen_in.replace(frame);
        before.is_none_or(|before| before + 1 < frame)
    }

    pub(super) fn drop_picture(&mut self) {
        self.viewport.drop_picture();
    }
}

/// A browser tab while it is drawn.
struct Page<'a> {
    at: &'a TabAt,
    engine: &'a Arc<BrowserManager>,
    events: &'a mpsc::Sender<PageEvent>,
    /// The page, once the engine has it open.
    open: Option<(PageId, PageSnapshot)>,
    /// The page's address, or the tab's last one while it has no page.
    url: String,
}

impl OxiApp {
    /// Draws browser tab `tab` of the active worktree into the rest of `ui`.
    pub(crate) fn render_browser_tab(&mut self, ui: &mut Ui, tab: TabId) {
        let root = self.layout_root(self.conv.active_workspace);
        if let Some(host) = self.remote_host_for_tab(&root) {
            self.render_remote_browser_tab(ui, &root, tab, &host);
            return;
        }
        let at = (root.clone(), tab);
        let frame = ui.ctx().cumulative_frame_nr();
        let entry = self.browser_tabs.entry(&root, tab);
        if entry.view.comes_into_view(frame) {
            self.wake_page(&root, tab);
        }
        let engine = Arc::clone(&self.browser_tabs.engine);
        let last_url = self.browser_tab_url(&root, tab).unwrap_or_default();
        let events = self.browser_tabs.events.0.clone();
        // Taken out while it is drawn, and put back.
        let mut entry = self.browser_tabs.tabs.remove(&at).unwrap_or_default();
        let open = entry
            .link
            .page()
            .and_then(|id| Some((id.clone(), engine.page_snapshot(id)?)));
        let url = match &open {
            Some((_, snap)) if snap.url == "about:blank" => String::new(),
            Some((_, snap)) => snap.url.clone(),
            None => last_url,
        };
        let page = Page {
            at: &at,
            engine: &engine,
            events: &events,
            open,
            url,
        };
        let status = engine.engine_status();
        let view = &mut entry.view;
        let mut ask = None;
        let mut drawn = None;
        let mut clicked = false;
        let in_front = self.browser_tab_in_front() == Some(tab);
        if !in_front {
            // Asked for before another tab came to the front.
            view.focus = None;
        }
        // The toolbar doesn't fit in a small group. The page stays in it all the same: a native
        // one would cover the groups beside it.
        let tab_rect = ui.available_rect_before_wrap();
        Frame::new().fill(c_bg_main()).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ask = page.toolbar(ui, view);
            page.reports(ui, view, entry.error.as_deref());

            let area = tab_rect.with_min_y(ui.cursor().top().min(tab_rect.bottom()));
            let console_h = if view.console_open {
                (area.height() * 0.35).min(170.0)
            } else {
                0.0
            };
            let (content, console) = area.split_top_bottom_at_y(area.bottom() - console_h);
            let mut content_ui = ui.new_child(egui::UiBuilder::new().max_rect(content));
            content_ui.shrink_clip_rect(content);
            match &page.open {
                Some((id, snap)) => {
                    // Even before there is a picture: only a page on screen streams one.
                    drawn = content.is_positive().then(|| (id.clone(), content));
                    let widget = page.widget(&content_ui, content, in_front);
                    clicked = widget.clicked() || widget.secondary_clicked();
                    if !status.using_native_webview {
                        view.viewport.show(&content_ui, &widget, &engine, id, snap);
                    }
                }
                None if !entry.link.is_none() => {
                    page.widget(&content_ui, content, in_front);
                    opening(&mut content_ui, &status);
                }
                None => {
                    if !page.url.is_empty() {
                        // Its page stopped or couldn't start. The keyboard stays here for when
                        // it is back.
                        page.widget(&content_ui, content, in_front);
                    }
                    ask = empty_page(&mut content_ui, &status).or(ask.take());
                }
            }
            if view.console_open {
                let mut console_ui = ui.new_child(egui::UiBuilder::new().max_rect(console));
                console_ui.shrink_clip_rect(console);
                ask = page.console(&mut console_ui).or(ask.take());
            }
            ui.advance_cursor_after_rect(area);
        });
        self.browser_tabs.drawn.extend(drawn);
        self.browser_tabs.tabs.insert(at, entry);
        if clicked && !in_front {
            self.focus_group_of(tab);
        }
        match ask {
            Some(Ask::Load(address)) => self.load_in_tab(&root, tab, &address),
            Some(Ask::BrowserSettings) => {
                self.conv.settings_page.tab = super::super::state::SettingsTab::Agent;
                self.open_settings_page();
            }
            Some(Ask::AddToChat(content)) => self.add_to_chat(ui.ctx(), content),
            Some(Ask::AddScreenshot) => self.add_page_screenshot_to_chat(ui.ctx(), tab),
            Some(Ask::UseRemote) => self.browser_tabs.remote.prefer_local = false,
            None => {}
        }
    }
}

impl Page<'_> {
    fn act<F, Fut>(&self, work: F)
    where
        F: FnOnce(Arc<BrowserManager>, PageId) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        if let Some((id, _)) = &self.open {
            page_action(self.engine, id, work);
        }
    }

    /// The page as something that can have keyboard focus and, in Chromium, be clicked. A native
    /// WebView is over it, and takes its clicks from the OS.
    fn widget(&self, ui: &Ui, rect: egui::Rect, in_front: bool) -> egui::Response {
        let sense = if self.engine.use_native_webview() {
            egui::Sense::focusable_noninteractive()
        } else {
            egui::Sense::click_and_drag()
        };
        let widget = ui.interact(rect, page_widget(self.at), sense);
        widget.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), "Web page")
        });
        if widget.clicked() || widget.secondary_clicked() {
            widget.request_focus();
        } else if !in_front {
            // The other group came to the front, and what it shows may not take the keys.
            widget.surrender_focus();
        }
        hold_focus(ui, widget.id);
        widget
    }

    /// Back, forward, reload, the address, console and errors, screenshot, and open in the system
    /// browser.
    fn toolbar(&self, ui: &mut Ui, view: &mut PageView) -> Option<Ask> {
        let snap = self.open.as_ref().map(|(_, snap)| snap);
        let mut ask = None;
        Frame::new()
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let back = snap.is_some_and(|s| s.can_go_back);
                    if tool(ui, ICON_CHEVRON_LEFT, "Back", back).clicked() {
                        self.act(|m, id| async move { m.history_step(&id, -1).await.map(|_| ()) });
                    }
                    let forward = snap.is_some_and(|s| s.can_go_forward);
                    if tool(ui, ICON_CHEVRON_RIGHT, "Forward", forward).clicked() {
                        self.act(|m, id| async move { m.history_step(&id, 1).await.map(|_| ()) });
                    }
                    let can_reload = self.open.is_some() || !self.url.is_empty();
                    if tool(ui, ICON_REFRESH, "Reload", can_reload).clicked() {
                        if self.open.is_some() {
                            self.act(|m, id| async move { m.reload(&id).await.map(|_| ()) });
                        } else {
                            ask = Some(Ask::Load(self.url.clone()));
                        }
                    }
                    if crate::remote::host_of(&self.at.0.to_string_lossy()).is_some()
                        && crate::ui::chrome::mini_button(ui, "Server")
                            .on_hover_text("Switch back to the server's live browser session")
                            .clicked()
                    {
                        ask = Some(Ask::UseRemote);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let hint = "Open in system browser";
                        if tool(ui, ICON_EXTERNAL, hint, !self.url.is_empty()).clicked() {
                            let _ = webbrowser::open(&self.url);
                        }
                        let hint = "Add Screenshot to Chat";
                        let shoot = tool(ui, ICON_CAMERA, hint, self.open.is_some());
                        if shoot.clicked() {
                            ask = Some(Ask::AddScreenshot);
                        }
                        crate::ui::chrome::context_menu(&shoot, |ui| {
                            if ui.button("Save Screenshot").clicked() {
                                self.save_screenshot();
                                ui.close();
                            }
                        });
                        self.console_button(ui, view);
                        ask = self.address_bar(ui, view).map(Ask::Load).or(ask.take());
                    });
                });
            });
        ui.painter().hline(
            ui.max_rect().x_range(),
            ui.min_rect().bottom() - 0.5,
            Stroke::new(1.0, c_border_subtle()),
        );
        ask
    }

    fn save_screenshot(&self) {
        let (at, events) = (self.at.clone(), self.events.clone());
        self.act(|m, id| async move {
            m.capture_shown(&id).await?;
            let _ = events.send(PageEvent::Notice(at, "Screenshot saved".to_owned()));
            m.request_repaint();
            Ok(())
        });
    }

    fn console_button(&self, ui: &mut Ui, view: &mut PageView) {
        let errors = self.open.as_ref().map_or(0, |(_, snap)| snap.error_count);
        let color = if errors > 0 {
            c_error_fg()
        } else if view.console_open {
            c_accent()
        } else {
            c_text_muted()
        };
        let label = if errors > 0 {
            crate::ui::chrome::icon_label_job(ICON_WARNING, &errors.to_string(), FS_TINY, color)
        } else {
            RichText::new(ICON_TERMINAL)
                .font(FontId::new(FS_TINY, icon_font()))
                .color(color)
                .into()
        };
        let button = ui.add(egui::Button::new(label).frame(false));
        button.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                ui.is_enabled(),
                view.console_open,
                "Console and errors",
            )
        });
        if hint_above(button, "Console and errors").clicked() {
            view.console_open = !view.console_open;
        }
    }

    /// The address bar, over the rest of the row. Returns the address entered.
    fn address_bar(&self, ui: &mut Ui, view: &mut PageView) -> Option<String> {
        let (root, tab) = self.at;
        let id = egui::Id::new(("browser_address", root, tab));
        // It follows the page, but never under what is being typed.
        if self.url != view.synced_address && !ui.memory(|m| m.has_focus(id)) {
            view.address.clone_from(&self.url);
            view.synced_address.clone_from(&self.url);
        }
        let field = ui.add_sized(
            [ui.available_width().max(60.0), 24.0],
            egui::TextEdit::singleline(&mut view.address)
                .id(id)
                .hint_text("Enter URL (e.g. localhost:3000)...")
                .font(FontId::proportional(FS_SMALL))
                .vertical_align(Align::Center),
        );
        match view.focus.take() {
            Some(Focus::Address) => field.request_focus(),
            Some(Focus::Page) => ui.memory_mut(|m| m.request_focus(page_widget(self.at))),
            None => {}
        }
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let address = view.address.trim();
        if !entered || address.is_empty() {
            return None;
        }
        view.focus = Some(Focus::Page);
        Some(address.to_owned())
    }

    /// What an agent is doing in the page, a passing notice, and why the page didn't open or load.
    fn reports(&self, ui: &mut Ui, view: &mut PageView, open_error: Option<&str>) {
        let snap = self.open.as_ref().map(|(_, snap)| snap);
        let strip = |ui: &mut Ui, fill: Color32, add: &mut dyn FnMut(&mut Ui)| {
            Frame::new()
                .fill(fill)
                .inner_margin(Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| add(ui));
                });
        };
        if let Some(activity) = snap.and_then(|s| s.agent_activity.as_ref()) {
            strip(ui, c_accent().linear_multiply(0.14), &mut |ui| {
                ui.spinner();
                ui.label(RichText::new(&activity.label).size(FS_TINY).color(c_text()));
            });
        }
        view.notice.take_if(|(_, at)| at.elapsed() >= NOTICE_FOR);
        if let Some((text, at)) = &view.notice {
            strip(ui, c_bg_sidebar(), &mut |ui| {
                ui.label(RichText::new(text).size(FS_TINY).color(c_text_muted()));
            });
            ui.ctx()
                .request_repaint_after(NOTICE_FOR.saturating_sub(at.elapsed()));
        }
        let load_error = snap.and_then(|s| s.last_error.as_deref());
        if let Some(error) = load_error.or(open_error) {
            strip(ui, c_error_bg(), &mut |ui| {
                ui.label(RichText::new(error).size(FS_TINY).color(c_error_fg()));
            });
        }
    }

    /// The page's console messages and network errors.
    fn console(&self, ui: &mut Ui) -> Option<Ask> {
        let mut ask = None;
        let snap = self.open.as_ref().map(|(_, snap)| snap);
        let logs = snap.map_or(&[][..], |s| &s.console_logs);
        let network_errors = snap.map_or(&[][..], |s| &s.network_errors);
        Frame::new()
            .fill(c_bg_sidebar())
            .stroke(Stroke::new(1.0, c_border_subtle()))
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if crate::ui::chrome::mini_button(ui, "Clear").clicked() {
                            self.act(
                                |m, id| async move { m.console_logs(&id, true).await.map(|_| ()) },
                            );
                        }
                        let listed = !logs.is_empty() || !network_errors.is_empty();
                        let label = add_to_chat_label(false);
                        let add =
                            crate::ui::chrome::mini_button_icon_enabled(ui, "", label, listed);
                        if add.clicked() {
                            ask = snap.map(|snap| Ask::AddToChat(console_content(snap)));
                        }
                        if let Some((id, _)) = &self.open
                            && self.engine.use_native_webview()
                            && crate::ui::chrome::mini_button(ui, "DevTools").clicked()
                        {
                            self.engine.open_devtools(id);
                        }
                        // Last, in the room the buttons leave.
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let title = RichText::new(format!(
                                "Console ({}) · Network errors ({})",
                                logs.len(),
                                network_errors.len()
                            ));
                            let title = title.size(FS_TINY).strong().color(c_text());
                            ui.add(egui::Label::new(title).truncate());
                        });
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt(("browser_console", self.at))
                    .auto_shrink(false)
                    .show_in_padding(ui, 8.0, |ui| {
                        if logs.is_empty() && network_errors.is_empty() {
                            ui.label(
                                RichText::new("No console messages or network errors yet.")
                                    .size(FS_TINY)
                                    .color(c_text_muted()),
                            );
                        }
                        let line = |ui: &mut Ui, text: String, color| {
                            ui.label(RichText::new(text).monospace().size(FS_TINY).color(color));
                        };
                        for err in network_errors {
                            let status = err.status.map(|s| format!("{s} ")).unwrap_or_default();
                            let text = format!(
                                "[net] {} {} -> {status}{}",
                                err.method, err.url, err.reason
                            );
                            line(ui, text, c_error_fg());
                        }
                        for entry in logs {
                            let color = match entry.level.as_str() {
                                "error" | "exception" => c_error_fg(),
                                "warning" | "warn" => c_warning_fg(),
                                _ => c_text_muted(),
                            };
                            line(ui, format!("[{}] {}", entry.level, entry.text), color);
                        }
                    });
            });
        ask
    }
}

/// What the console lists for `page`, as a text attachment.
fn console_content(page: &PageSnapshot) -> Result<ChatContent, String> {
    let listed = format_console_logs(&page.console_logs, &page.network_errors);
    let text = format!("Page: {}\n\n{listed}", page.url);
    page_text("console", &page.url, &text).map(ChatContent::Text)
}

/// `text` about the page at `url`, as a text attachment named after the page's host. The address
/// belongs in `text`, inside the fence: a page can put what it likes in it.
pub(super) fn page_text(what: &str, url: &str, text: &str) -> Result<ChatText, String> {
    let host = url::Url::parse(url).ok().filter(url::Url::has_host);
    let name = host.map_or(what.to_owned(), |url| {
        let host = &url[url::Position::BeforeHost..url::Position::AfterPort];
        format!("{what}: {host}")
    });
    ChatText::fenced(name, "", text)
}

/// A toolbar button, named `label` on hover and to screen readers.
fn tool(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> egui::Response {
    let button = crate::ui::chrome::icon_button_plain_enabled(ui, icon, TOOL_H, false, enabled);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    hint_above(button, label)
}

/// Names a toolbar button on hover, away from the page under it: on Windows a native page would
/// cover the name.
fn hint_above(button: egui::Response, label: &str) -> egui::Response {
    for mut hint in [
        egui::Tooltip::for_enabled(&button),
        egui::Tooltip::for_disabled(&button),
    ] {
        hint.popup = hint
            .popup
            .align(egui::RectAlign::TOP)
            // At the window's edges.
            .align_alternatives(&[egui::RectAlign::TOP_START, egui::RectAlign::TOP_END]);
        hint.show(|ui| ui.label(label));
    }
    button
}

fn opening(ui: &mut Ui, engine: &EngineStatus) {
    let text = if engine.starting {
        "Starting built-in browser..."
    } else {
        "Opening page..."
    };
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.4);
        ui.spinner();
        ui.add_space(6.0);
        ui.label(RichText::new(text).size(FS_SMALL).color(c_text_muted()));
    });
}

/// A tab with no page yet: a few local addresses to open, or how to get a browser when there is
/// none.
fn empty_page(ui: &mut Ui, engine: &EngineStatus) -> Option<Ask> {
    let mut ask = None;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.22).clamp(16.0, 120.0));
        ui.label(
            RichText::new(ICON_GLOBE)
                .font(FontId::new(28.0, icon_font()))
                .color(c_text_muted()),
        );
        ui.add_space(12.0);
        if engine.using_native_webview || engine.detected_binary.is_some() {
            ui.label(
                RichText::new("Quick open:")
                    .size(FS_TINY)
                    .color(c_text_muted()),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 330.0).max(0.0) * 0.5);
                for address in QUICK_OPEN {
                    if crate::ui::chrome::mini_button(ui, address).clicked() {
                        ask = Some(Ask::Load(address.to_owned()));
                    }
                }
            });
            return;
        }
        ui.label(crate::ui::chrome::icon_label_job(
            ICON_WARNING,
            "No Chromium browser found (Chrome, Brave, Edge, Chromium, or Arc).",
            FS_SMALL,
            c_error_fg(),
        ));
        ui.add_space(6.0);
        ui.label(
            RichText::new("Install any Chromium browser or set a custom path in Settings → Tools.")
                .size(FS_TINY)
                .color(c_text_muted()),
        );
        ui.add_space(10.0);
        if crate::ui::chrome::ghost_button(ui, "Open browser settings", false).clicked() {
            ask = Some(Ask::BrowserSettings);
        }
    });
    ask
}
