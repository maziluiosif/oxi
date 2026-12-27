//! Live remote server browser view inside a browser tab of an `ssh://<host>/...` worktree.
//!
//! When connected to a server that advertises `remote-browser-1`, browser tabs in that server's
//! worktrees automatically show the server's persistent headless Chromium CDP session (tabs,
//! URL bar, live JPEG viewport, console/network errors) and forward legitimate manual user
//! interactions (navigation, tab control, clicks, scrolling, typing, keys) to the server.
//! Local worktrees—or remote tabs where the user explicitly selects `Local`—keep using local
//! `NativeWebView` / `ChromiumCdp` unchanged.

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, FontId, Frame, Key, Layout, Margin,
    RichText, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2,
};
use serde_json::{Value, json};

use super::super::OxiApp;
use super::super::layout::TabId;
use super::keys::{hold_focus, page_widget};
use crate::remote::protocol::RemoteBrowserState;
use crate::theme::*;

const TOOL_H: f32 = 22.0;
const NOTICE_FOR: Duration = Duration::from_secs(3);
const WHEEL_FLUSH_INTERVAL: Duration = Duration::from_millis(50);
const QUICK_OPEN: [&str; 3] = ["localhost:3000", "localhost:5173", "localhost:8080"];

/// Which browser engine a browser tab currently targets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum BrowserSource {
    #[default]
    Local,
    Remote {
        host: String,
    },
}

/// Availability of the remote server's browser streaming capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrowserRemoteStatus {
    Local,
    Connecting,
    Ready,
    Outdated,
}

/// Decide between local browser and the remote server's live session.
pub(crate) fn select_browser_source(
    remote_host: Option<&str>,
    prefer_local: bool,
    server_supported: Option<bool>,
) -> (BrowserSource, BrowserRemoteStatus) {
    let Some(host) = remote_host else {
        return (BrowserSource::Local, BrowserRemoteStatus::Local);
    };
    if prefer_local {
        return (BrowserSource::Local, BrowserRemoteStatus::Local);
    }
    let status = match server_supported {
        Some(true) => BrowserRemoteStatus::Ready,
        Some(false) => BrowserRemoteStatus::Outdated,
        None => BrowserRemoteStatus::Connecting,
    };
    (
        BrowserSource::Remote {
            host: host.to_string(),
        },
        status,
    )
}

#[derive(Default)]
pub(crate) struct RemoteTabView {
    /// When viewing a remote worktree, let the user opt into this computer's local browser.
    pub(crate) prefer_local: bool,
    /// Host that currently has an active `browser.subscribe`.
    pub(crate) subscribed_host: Option<String>,
    active_host: Option<String>,
    last_seen_frame: Option<u64>,
    texture: Option<TextureHandle>,
    uploaded_frame_seq: u64,
    address: String,
    synced_address: String,
    console_open: bool,
    notice: Option<(String, Instant)>,
    last_resize: Option<(u32, u32, Instant)>,
    pending_wheel: Option<(f64, f64, f64, f64, Instant)>,
}

impl RemoteTabView {
    pub(crate) fn notify(&mut self, text: String) {
        self.notice = Some((text, Instant::now()));
    }

    fn reset_for_host(&mut self, host: Option<String>) {
        self.active_host = host;
        self.texture = None;
        self.uploaded_frame_seq = 0;
        self.address.clear();
        self.synced_address.clear();
        self.last_resize = None;
        self.pending_wheel = None;
    }

    fn drop_picture(&mut self) {
        self.texture = None;
        self.uploaded_frame_seq = 0;
    }
}

impl OxiApp {
    /// Remote SSH host owning the active workspace (ignores Settings scope).
    pub(crate) fn browser_remote_host(&self) -> Option<&str> {
        if !self.conv.no_workspace
            && let Some(ws) = self.conv.workspaces.get(self.conv.active_workspace)
            && let Some(host) = crate::remote::host_of(&ws.root_path)
        {
            return Some(host);
        }
        self.conv.servers.active.host()
    }

    /// Reveal or open a browser tab when an agent on `host` invokes `browser_*`.
    pub(crate) fn reveal_remote_browser_for_activity(&mut self, host: &str) {
        if !self.conv.settings.browser_auto_open
            || self.conv.settings_page.open
            || self.browser_tabs.remote.prefer_local
            || self.browser_remote_host() != Some(host)
        {
            return;
        }
        if self.browser_tab_in_front().is_some() {
            return;
        }
        let wi = self.conv.active_workspace;
        let root = self.layout_root(wi);
        let existing = self
            .layouts
            .store
            .layout(&root)
            .and_then(|layout| layout.find(&super::super::layout::TabKey::Browser));
        if let Some(tab) = existing {
            self.show_browser_tab(tab);
        } else {
            self.open_browser_tab(None, self.page_place());
        }
    }

    /// Unsubscribe from `browser.subscribe` once no remote browser tab was rendered recently.
    pub(super) fn sync_remote_browser_subscription(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        let recently_drawn = self
            .browser_tabs
            .remote
            .last_seen_frame
            .is_some_and(|seen| seen + 1 >= frame);
        let active_host = if recently_drawn && !self.browser_tabs.remote.prefer_local {
            self.browser_tabs.remote.active_host.clone()
        } else {
            None
        };
        if !recently_drawn {
            self.browser_tabs.remote.drop_picture();
        }
        let desired = active_host.filter(|h| self.remote_browser_supported(h) == Some(true));
        if self.browser_tabs.remote.subscribed_host == desired {
            return;
        }
        if let Some(prev) = self.browser_tabs.remote.subscribed_host.take() {
            self.remote_browser_unsubscribe(&prev);
        }
        if let Some(host) = desired
            && self.remote.connected(&host).is_some()
        {
            self.remote_browser_subscribe(&host, 1280, 800);
            self.browser_tabs.remote.subscribed_host = Some(host);
        }
    }

    /// Whether a browser tab in `root` should display a remote server's browser instead of local.
    pub(super) fn remote_host_for_tab(&self, root: &Path) -> Option<String> {
        let raw = root.to_string_lossy();
        let host = crate::remote::host_of(&raw)?;
        if self.browser_tabs.remote.prefer_local {
            return None;
        }
        Some(host.to_string())
    }

    /// Render a remote server's live browser session inside browser tab `tab` of `root`.
    pub(super) fn render_remote_browser_tab(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        tab: TabId,
        host: &str,
    ) {
        let frame = ui.ctx().cumulative_frame_nr();
        if self.browser_tabs.remote.active_host.as_deref() != Some(host) {
            self.browser_tabs
                .remote
                .reset_for_host(Some(host.to_string()));
        }
        self.browser_tabs.remote.last_seen_frame = Some(frame);

        let supported = self.remote_browser_supported(host);
        let (_, status) = select_browser_source(Some(host), false, supported);
        if status == BrowserRemoteStatus::Ready
            && self.browser_tabs.remote.subscribed_host.as_deref() != Some(host)
            && self.remote.connected(host).is_some()
        {
            self.remote_browser_subscribe(host, 1280, 800);
            self.browser_tabs.remote.subscribed_host = Some(host.to_string());
        }

        // Flush coalesced mouse-wheel delta.
        let flush_wheel = self
            .browser_tabs
            .remote
            .pending_wheel
            .is_some_and(|(_, _, _, _, at)| at.elapsed() >= WHEEL_FLUSH_INTERVAL);
        if flush_wheel
            && let Some((x, y, dx, dy, _)) = self.browser_tabs.remote.pending_wheel.take()
        {
            self.remote_browser_action(
                host,
                json!({"action": "wheel", "x": x, "y": y, "dx": dx, "dy": dy}),
            );
        }
        if self.browser_tabs.remote.pending_wheel.is_some() {
            ui.ctx().request_repaint_after(WHEEL_FLUSH_INTERVAL);
        }

        let (state, activity, decoded_frame, decoded_seq) =
            if let Some(entry) = self.remote.browser.get_mut(host) {
                entry.absorb_decoded_frame();
                (
                    entry.state.clone(),
                    entry.current_activity().map(str::to_string),
                    entry.decoded_frame.clone(),
                    entry.decoded_seq,
                )
            } else {
                (RemoteBrowserState::default(), None, None, 0)
            };

        if let Some(frame_img) = &decoded_frame
            && decoded_seq != self.browser_tabs.remote.uploaded_frame_seq
        {
            let img = ColorImage::from_rgba_unmultiplied(
                [frame_img.width, frame_img.height],
                &frame_img.rgba,
            );
            match &mut self.browser_tabs.remote.texture {
                Some(tex) => tex.set(img, TextureOptions::LINEAR),
                None => {
                    self.browser_tabs.remote.texture = Some(ui.ctx().load_texture(
                        "oxi_remote_browser_live_frame",
                        img,
                        TextureOptions::LINEAR,
                    ));
                }
            }
            self.browser_tabs.remote.uploaded_frame_seq = decoded_seq;
        }

        let host_label = self.conv.servers.display_name(host).to_string();
        let controls_enabled = status == BrowserRemoteStatus::Ready;
        let in_front = self.browser_tab_in_front() == Some(tab);
        let at = (root.to_path_buf(), tab);
        let mut actions: Vec<Value> = Vec::new();
        let mut switch_to_local = false;

        let tab_rect = ui.available_rect_before_wrap();
        Frame::new().fill(c_bg_main()).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;

            // Optional strip of open tabs on the server browser.
            if state.running && !state.tabs.is_empty() {
                Frame::new()
                    .fill(c_bg_sidebar())
                    .inner_margin(Margin::symmetric(8, 3))
                    .stroke(Stroke::new(0.5, c_border_subtle()))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 2.0);
                            for t in &state.tabs {
                                let short = truncate_chars(
                                    if t.title.is_empty() {
                                        "New Tab"
                                    } else {
                                        &t.title
                                    },
                                    24,
                                );
                                let fill = if t.active {
                                    c_bg_main()
                                } else {
                                    Color32::TRANSPARENT
                                };
                                let stroke = if t.active {
                                    Stroke::new(1.0, c_border_subtle())
                                } else {
                                    Stroke::NONE
                                };
                                Frame::new()
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            let r = ui.add(
                                                egui::Label::new(
                                                    RichText::new(&short).size(FS_TINY).color(
                                                        if t.active {
                                                            c_text()
                                                        } else {
                                                            c_text_muted()
                                                        },
                                                    ),
                                                )
                                                .sense(Sense::click()),
                                            );
                                            if r.clicked() && !t.active {
                                                actions.push(json!({
                                                    "action": "tab_switch",
                                                    "tab_id": t.id,
                                                }));
                                            }
                                            if state.tabs.len() > 1 {
                                                let x = ui.add(
                                                    egui::Label::new(
                                                        RichText::new(ICON_CLOSE)
                                                            .font(FontId::new(9.0, icon_font()))
                                                            .color(c_text_muted()),
                                                    )
                                                    .sense(Sense::click()),
                                                );
                                                if x.clicked() {
                                                    actions.push(json!({
                                                        "action": "tab_close",
                                                        "tab_id": t.id,
                                                    }));
                                                }
                                            }
                                        });
                                    });
                            }
                            if crate::ui::chrome::icon_button_plain(ui, ICON_PLUS, 18.0, false)
                                .on_hover_text("Open new tab on server")
                                .clicked()
                            {
                                actions.push(json!({"action": "tab_open", "url": "about:blank"}));
                            }
                        });
                    });
            }

            // Toolbar row.
            Frame::new()
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if tool(
                            ui,
                            ICON_CHEVRON_LEFT,
                            "Back",
                            controls_enabled && state.running && state.can_go_back,
                        )
                        .clicked()
                        {
                            actions.push(json!({"action": "back"}));
                        }
                        if tool(
                            ui,
                            ICON_CHEVRON_RIGHT,
                            "Forward",
                            controls_enabled && state.running && state.can_go_forward,
                        )
                        .clicked()
                        {
                            actions.push(json!({"action": "forward"}));
                        }
                        if tool(
                            ui,
                            ICON_REFRESH,
                            "Reload",
                            controls_enabled && state.running,
                        )
                        .clicked()
                        {
                            actions.push(json!({"action": "reload"}));
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if tool(
                                ui,
                                ICON_EXTERNAL,
                                "Open in local system browser",
                                !state.url.is_empty() && state.url != "about:blank",
                            )
                            .clicked()
                            {
                                let _ = webbrowser::open(&state.url);
                            }
                            if tool(
                                ui,
                                ICON_STOP,
                                "Stop server browser",
                                controls_enabled && state.running,
                            )
                            .clicked()
                            {
                                actions.push(json!({"action": "stop"}));
                                self.browser_tabs.remote.drop_picture();
                            }
                            if tool(
                                ui,
                                ICON_CAMERA,
                                "Save screenshot on server",
                                controls_enabled && state.running,
                            )
                            .clicked()
                            {
                                actions.push(json!({"action": "screenshot"}));
                            }
                            // Console button
                            let c_color = if state.error_count > 0 {
                                c_error_fg()
                            } else if self.browser_tabs.remote.console_open {
                                c_accent()
                            } else {
                                c_text_muted()
                            };
                            let c_label = if state.error_count > 0 {
                                crate::ui::chrome::icon_label_job(
                                    ICON_WARNING,
                                    &state.error_count.to_string(),
                                    FS_TINY,
                                    c_color,
                                )
                            } else {
                                RichText::new(ICON_TERMINAL)
                                    .font(FontId::new(FS_TINY, icon_font()))
                                    .color(c_color)
                                    .into()
                            };
                            if ui
                                .add(egui::Button::new(c_label).frame(false))
                                .on_hover_text("Console and errors")
                                .clicked()
                            {
                                self.browser_tabs.remote.console_open =
                                    !self.browser_tabs.remote.console_open;
                            }
                            if crate::ui::chrome::mini_button(ui, "Local")
                                .on_hover_text("Switch to this computer's local browser")
                                .clicked()
                            {
                                switch_to_local = true;
                            }
                            ui.label(
                                RichText::new(match &state.binary_name {
                                    Some(bin) => format!("{host_label} · {bin}"),
                                    None => host_label.clone(),
                                })
                                .size(FS_TINY)
                                .color(c_text_muted()),
                            );
                            // Address bar
                            let addr_id = egui::Id::new(("remote_browser_address", &at));
                            if state.url != self.browser_tabs.remote.synced_address
                                && !ui.memory(|m| m.has_focus(addr_id))
                            {
                                self.browser_tabs.remote.address = state.url.clone();
                                self.browser_tabs.remote.synced_address = state.url.clone();
                            }
                            let field = ui.add_enabled(
                                controls_enabled,
                                egui::TextEdit::singleline(&mut self.browser_tabs.remote.address)
                                    .id(addr_id)
                                    .hint_text("Enter URL on server (e.g. localhost:3000)...")
                                    .font(FontId::proportional(FS_SMALL))
                                    .desired_width(ui.available_width().max(80.0)),
                            );
                            if controls_enabled
                                && field.lost_focus()
                                && ui.input(|i| i.key_pressed(Key::Enter))
                            {
                                let target = self.browser_tabs.remote.address.trim().to_string();
                                if !target.is_empty() {
                                    actions.push(json!({"action": "navigate", "url": target}));
                                }
                            }
                        });
                    });
                });
            ui.painter().hline(
                ui.max_rect().x_range(),
                ui.min_rect().bottom() - 0.5,
                Stroke::new(1.0, c_border_subtle()),
            );

            // Agent activity, notice, error banners.
            let strip = |ui: &mut Ui, fill: Color32, add: &mut dyn FnMut(&mut Ui)| {
                Frame::new()
                    .fill(fill)
                    .inner_margin(Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| add(ui));
                    });
            };
            if let Some(act) = &activity {
                strip(ui, c_accent().linear_multiply(0.14), &mut |ui| {
                    ui.spinner();
                    ui.label(RichText::new(act).size(FS_TINY).color(c_text()));
                });
            }
            self.browser_tabs
                .remote
                .notice
                .take_if(|(_, at)| at.elapsed() >= NOTICE_FOR);
            if let Some((text, at)) = &self.browser_tabs.remote.notice {
                strip(ui, c_bg_sidebar(), &mut |ui| {
                    ui.label(RichText::new(text).size(FS_TINY).color(c_text_muted()));
                });
                ui.ctx()
                    .request_repaint_after(NOTICE_FOR.saturating_sub(at.elapsed()));
            }
            if let Some(err) = &state.last_error {
                strip(ui, c_error_bg(), &mut |ui| {
                    ui.label(RichText::new(err).size(FS_TINY).color(c_error_fg()));
                });
            }

            // Viewport + optional console drawer.
            let area = tab_rect.with_min_y(ui.cursor().top().min(tab_rect.bottom()));
            let console_h = if self.browser_tabs.remote.console_open {
                (area.height() * 0.35).min(170.0)
            } else {
                0.0
            };
            let (content, console) = area.split_top_bottom_at_y(area.bottom() - console_h);
            let mut content_ui = ui.new_child(egui::UiBuilder::new().max_rect(content));
            content_ui.shrink_clip_rect(content);

            if status == BrowserRemoteStatus::Connecting {
                content_ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.3).clamp(24.0, 120.0));
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("Connecting to browser on {host_label}..."))
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                    );
                    ui.add_space(12.0);
                    if crate::ui::chrome::ghost_button(ui, "Use local browser", false).clicked() {
                        switch_to_local = true;
                    }
                });
            } else if status == BrowserRemoteStatus::Outdated {
                content_ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.25).clamp(24.0, 120.0));
                    ui.label(
                        RichText::new(ICON_WARNING)
                            .font(FontId::new(26.0, icon_font()))
                            .color(c_warning_fg()),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!("Update oxi on {host_label}"))
                            .size(14.0)
                            .strong()
                            .color(c_text()),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "The oxi server on this host is too old to stream its browser session.\nUpdate it in Settings → Server & phone, or switch to your local browser.",
                        )
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                    );
                    ui.add_space(12.0);
                    if crate::ui::chrome::ghost_button(ui, "Use local browser", false).clicked() {
                        switch_to_local = true;
                    }
                });
            } else if state.starting {
                content_ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.4);
                    ui.spinner();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Starting browser on {host_label}..."))
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                    );
                });
            } else if state.running {
                // Debounced resize to match the tab dimensions.
                let (tw, th) = crate::browser::page_size(
                    content.width().round() as u32,
                    content.height().round() as u32,
                );
                if (tw.abs_diff(state.viewport_w) >= 32 || th.abs_diff(state.viewport_h) >= 32)
                    && self
                        .browser_tabs
                        .remote
                        .last_resize
                        .is_none_or(|(w, h, at)| {
                            (w, h) != (tw, th) && at.elapsed() >= Duration::from_millis(350)
                        })
                {
                    self.browser_tabs.remote.last_resize = Some((tw, th, Instant::now()));
                    actions.push(json!({"action": "resize", "width": tw, "height": th}));
                }

                let widget = content_ui.interact(content, page_widget(&at), Sense::click_and_drag());
                if widget.clicked() || widget.secondary_clicked() {
                    widget.request_focus();
                } else if !in_front {
                    widget.surrender_focus();
                }
                hold_focus(&content_ui, widget.id);

                content_ui.painter().rect_filled(content, 0.0, c_bg_main());
                if let Some(tex) = self.browser_tabs.remote.texture.as_ref() {
                    let tex_size = tex.size_vec2();
                    let scale = (content.width() / tex_size.x.max(1.0))
                        .min(content.height() / tex_size.y.max(1.0));
                    let draw_size = (tex_size * scale).max(Vec2::splat(1.0));
                    let img_pos = egui::pos2(
                        content.left() + ((content.width() - draw_size.x) * 0.5).max(0.0),
                        content.top(),
                    );
                    let img_rect = egui::Rect::from_min_size(img_pos, draw_size);
                    content_ui.painter().image(
                        tex.id(),
                        img_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    if widget.has_focus() {
                        content_ui.painter().rect_stroke(
                            img_rect,
                            0.0,
                            Stroke::new(1.5, c_accent()),
                            egui::StrokeKind::Inside,
                        );
                    }

                    let on_page = |pos: egui::Pos2| -> Option<(f64, f64)> {
                        if !img_rect.contains(pos) {
                            return None;
                        }
                        let norm = (pos - img_rect.min) / img_rect.size();
                        Some((
                            f64::from(norm.x) * f64::from(state.viewport_w.max(1)),
                            f64::from(norm.y) * f64::from(state.viewport_h.max(1)),
                        ))
                    };
                    let click = if widget.double_clicked() {
                        Some(("left", 2))
                    } else if widget.clicked() {
                        Some(("left", 1))
                    } else if widget.secondary_clicked() {
                        Some(("right", 1))
                    } else {
                        None
                    };
                    if let Some((button, clicks)) = click
                        && let Some((x, y)) = widget.interact_pointer_pos().and_then(on_page)
                    {
                        actions.push(json!({
                            "action": "click",
                            "x": x,
                            "y": y,
                            "button": button,
                            "clicks": clicks,
                        }));
                    }
                    if widget.hovered() {
                        let (scroll, pointer) =
                            content_ui.input(|i| (i.smooth_scroll_delta, i.pointer.hover_pos()));
                        if scroll.length_sq() > 1.0
                            && let Some((x, y)) = pointer.and_then(on_page)
                        {
                            let dx = -f64::from(scroll.x);
                            let dy = -f64::from(scroll.y);
                            match &mut self.browser_tabs.remote.pending_wheel {
                                Some((_, _, acc_dx, acc_dy, _)) => {
                                    *acc_dx += dx;
                                    *acc_dy += dy;
                                }
                                slot => {
                                    *slot = Some((x, y, dx, dy, Instant::now()));
                                }
                            }
                        }
                    }
                    if widget.has_focus() && !content_ui.ctx().egui_wants_keyboard_input() {
                        let mut text_to_send = String::new();
                        let mut keys_to_send: Vec<&'static str> = Vec::new();
                        content_ui.input(|i| {
                            for ev in &i.events {
                                match ev {
                                    egui::Event::Text(t) | egui::Event::Paste(t)
                                        if !t.is_empty() =>
                                    {
                                        text_to_send.push_str(t)
                                    }
                                    egui::Event::Key {
                                        key,
                                        pressed: true,
                                        modifiers,
                                        ..
                                    } if !modifiers.command && !modifiers.ctrl => {
                                        let mapped = match key {
                                            Key::Enter => Some("Enter"),
                                            Key::Backspace => Some("Backspace"),
                                            Key::Delete => Some("Delete"),
                                            Key::Tab => Some("Tab"),
                                            Key::Escape => Some("Escape"),
                                            Key::ArrowUp => Some("ArrowUp"),
                                            Key::ArrowDown => Some("ArrowDown"),
                                            Key::ArrowLeft => Some("ArrowLeft"),
                                            Key::ArrowRight => Some("ArrowRight"),
                                            Key::Home => Some("Home"),
                                            Key::End => Some("End"),
                                            Key::PageUp => Some("PageUp"),
                                            Key::PageDown => Some("PageDown"),
                                            _ => None,
                                        };
                                        if let Some(k) = mapped {
                                            keys_to_send.push(k);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        });
                        if !text_to_send.is_empty() {
                            actions
                                .push(json!({"action": "insert_text", "text": text_to_send}));
                        }
                        for key in keys_to_send {
                            actions.push(json!({"action": "press_key", "key": key}));
                        }
                    }
                } else {
                    content_ui.painter().text(
                        content.center(),
                        Align2::CENTER_CENTER,
                        "Loading server page preview...",
                        FontId::proportional(FS_SMALL),
                        c_text_muted(),
                    );
                }
            } else {
                content_ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.22).clamp(16.0, 120.0));
                    ui.label(
                        RichText::new(ICON_GLOBE)
                            .font(FontId::new(28.0, icon_font()))
                            .color(c_text_muted()),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!("Server Browser ({host_label})"))
                            .size(15.0)
                            .strong()
                            .color(c_text()),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Runs Chromium on the server with its persistent profile.\nView agent browsing live and take manual control right here.",
                        )
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                    );
                    ui.add_space(12.0);
                    if let Some(bin) = &state.detected_binary {
                        ui.label(crate::ui::chrome::icon_label_job(
                            ICON_CHECK_CIRCLE,
                            &format!("Engine ready on {host_label}: {bin}"),
                            FS_TINY,
                            c_accent(),
                        ));
                        ui.add_space(12.0);
                        if crate::ui::chrome::primary_button(ui, "Start browser").clicked() {
                            actions.push(json!({"action": "start"}));
                        }
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.add_space((ui.available_width() - 300.0).max(0.0) * 0.5);
                            for preset in QUICK_OPEN {
                                if crate::ui::chrome::mini_button(ui, preset).clicked() {
                                    actions.push(json!({
                                        "action": "navigate",
                                        "url": format!("http://{preset}"),
                                    }));
                                }
                            }
                        });
                    } else {
                        ui.label(crate::ui::chrome::icon_label_job(
                            ICON_WARNING,
                            &format!("No Chromium browser found on {host_label}."),
                            FS_SMALL,
                            c_error_fg(),
                        ));
                    }
                });
            }

            if self.browser_tabs.remote.console_open {
                let mut console_ui = ui.new_child(egui::UiBuilder::new().max_rect(console));
                console_ui.shrink_clip_rect(console);
                Frame::new()
                    .fill(c_bg_sidebar())
                    .stroke(Stroke::new(1.0, c_border_subtle()))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(&mut console_ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Console ({}) · Network errors ({})",
                                    state.console_logs.len(),
                                    state.network_errors.len()
                                ))
                                .size(FS_TINY)
                                .strong()
                                .color(c_text()),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if crate::ui::chrome::mini_button(ui, "Clear").clicked() {
                                    actions.push(json!({"action": "console_clear"}));
                                }
                            });
                        });
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .id_salt(("remote_browser_console", &at))
                            .auto_shrink(false)
                            .show(ui, |ui| {
                                if state.console_logs.is_empty() && state.network_errors.is_empty()
                                {
                                    ui.label(
                                        RichText::new("No console messages or network errors yet.")
                                            .size(FS_TINY)
                                            .color(c_text_muted()),
                                    );
                                }
                                for err in &state.network_errors {
                                    let status =
                                        err.status.map(|s| format!("{s} ")).unwrap_or_default();
                                    ui.label(
                                        RichText::new(format!(
                                            "[net] {} {} -> {status}{}",
                                            err.method, err.url, err.reason
                                        ))
                                        .monospace()
                                        .size(FS_TINY)
                                        .color(c_error_fg()),
                                    );
                                }
                                for entry in &state.console_logs {
                                    let color = match entry.level.as_str() {
                                        "error" | "exception" => c_error_fg(),
                                        "warning" | "warn" => c_warning_fg(),
                                        _ => c_text_muted(),
                                    };
                                    ui.label(
                                        RichText::new(format!("[{}] {}", entry.level, entry.text))
                                            .monospace()
                                            .size(FS_TINY)
                                            .color(color),
                                    );
                                }
                            });
                    });
            }
            ui.advance_cursor_after_rect(area);
        });

        if switch_to_local {
            self.browser_tabs.remote.prefer_local = true;
            if let Some(prev) = self.browser_tabs.remote.subscribed_host.take() {
                self.remote_browser_unsubscribe(&prev);
            }
        } else {
            for params in actions {
                self.remote_browser_action(host, params);
            }
        }
    }
}

fn tool(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> egui::Response {
    crate::ui::chrome::icon_button_plain_enabled(ui, icon, TOOL_H, false, enabled)
        .on_hover_text(label)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_browser_source_handles_local_remote_connecting_and_outdated() {
        assert_eq!(
            select_browser_source(None, false, None),
            (BrowserSource::Local, BrowserRemoteStatus::Local)
        );
        assert_eq!(
            select_browser_source(Some("dev-box"), false, Some(true)),
            (
                BrowserSource::Remote {
                    host: "dev-box".into()
                },
                BrowserRemoteStatus::Ready
            )
        );
        assert_eq!(
            select_browser_source(Some("dev-box"), false, Some(false)),
            (
                BrowserSource::Remote {
                    host: "dev-box".into()
                },
                BrowserRemoteStatus::Outdated
            )
        );
        assert_eq!(
            select_browser_source(Some("dev-box"), false, None),
            (
                BrowserSource::Remote {
                    host: "dev-box".into()
                },
                BrowserRemoteStatus::Connecting
            )
        );
        assert_eq!(
            select_browser_source(Some("dev-box"), true, Some(true)),
            (BrowserSource::Local, BrowserRemoteStatus::Local)
        );
    }

    #[test]
    fn remote_browser_cache_applies_state_and_accepts_frames_monotonically() {
        let mut cache = crate::app::remote::RemoteBrowserCache::default();
        cache.apply_state(RemoteBrowserState {
            running: true,
            url: "http://localhost:5173/".into(),
            title: "Vite".into(),
            viewport_w: 1024,
            viewport_h: 768,
            agent_activity: Some("Agent opening http://localhost:5173/".into()),
            ..Default::default()
        });
        assert!(cache.current_activity().is_some());

        let frame_v2 = std::sync::Arc::new(crate::browser::FrameImage {
            width: 2,
            height: 2,
            rgba: vec![255; 16],
        });
        *cache.frame_slot.lock().unwrap() = Some((2, frame_v2));
        cache.absorb_decoded_frame();
        assert_eq!(cache.decoded_seq, 2);

        // Older frame must never overwrite a newer frame.
        let frame_v1 = std::sync::Arc::new(crate::browser::FrameImage {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        });
        *cache.frame_slot.lock().unwrap() = Some((1, frame_v1));
        cache.absorb_decoded_frame();
        assert_eq!(cache.decoded_seq, 2);
        assert_eq!(cache.decoded_frame.as_ref().unwrap().width, 2);
    }
}
