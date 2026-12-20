//! Interactive in-app Browser panel docked on the right side of the workspace.
//!
//! Renders the live viewport of [`crate::browser::BrowserManager`], forwards user mouse/scroll/key
//! events straight into the managed Chromium page, and shows live agent browsing activity plus a
//! collapsible console & network error drawer.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, FontId, Frame, Key, Layout, Margin, RichText,
    Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2,
};

use crate::browser::BrowserManager;
use crate::theme::*;

use super::OxiApp;

pub const BROWSER_W_MIN: f32 = 340.0;
pub const BROWSER_W_MAX: f32 = 1100.0;
pub const BROWSER_W_DEFAULT: f32 = 520.0;

pub struct BrowserPanelState {
    pub open: bool,
    pub width: f32,
    pub url_draft: String,
    pub last_synced_url: String,
    pub console_open: bool,
    pub viewport_focused: bool,
    pub texture: Option<TextureHandle>,
    pub uploaded_frame_seq: u64,
    pub last_refresh: Option<Instant>,
    pub last_resize: Option<(u32, u32, Instant)>,
    pub status_toast: Option<(String, Instant)>,
    /// Logical `egui` rect claimed by the embedded native WebView viewport this frame.
    pub native_viewport_rect: Option<egui::Rect>,
}

impl Default for BrowserPanelState {
    fn default() -> Self {
        Self {
            open: false,
            width: BROWSER_W_DEFAULT,
            url_draft: String::new(),
            last_synced_url: String::new(),
            console_open: false,
            viewport_focused: false,
            texture: None,
            uploaded_frame_seq: 0,
            last_refresh: None,
            last_resize: None,
            status_toast: None,
            native_viewport_rect: None,
        }
    }
}

impl OxiApp {
    /// Attach the main-thread native WebView host once the real desktop GUI window exists.
    /// Left unattached in headless/server/test runs so [`BrowserManager`] uses Chromium CDP there.
    pub(crate) fn attach_native_webview(&mut self) {
        if crate::settings::BrowserBackend::native_supported() && self.native_webview.is_none() {
            self.native_webview = Some(crate::browser::webview::NativeWebViewHost::new());
            BrowserManager::shared().set_backend(self.conv.settings.browser_backend);
        }
    }

    /// Synchronize the embedded native OS WebView (`WKWebView` / `WebView2`) with this frame's
    /// `egui` viewport rectangle, z-order visibility, and parent focus hand-off.
    pub(crate) fn sync_native_webview(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.native_webview.is_none() {
            return;
        }
        let mgr = BrowserManager::shared();
        mgr.set_repaint_ctx(ctx.clone());
        mgr.set_backend(self.conv.settings.browser_backend);

        let obstructed = !self.conv.browser_ui.open
            || self.conv.settings_page.open
            || self.conv.shortcuts_query.is_some()
            || self.conv.editor.file_picker_open
            || self.any_modal_open(ctx)
            || super::activity_window::activity_window_open(ctx)
            || egui::Popup::is_any_open(ctx);

        let viewport_rect = self.conv.browser_ui.native_viewport_rect;
        let ppp = ctx.pixels_per_point();
        let bounds_px = viewport_rect.map(|r| {
            let x = (r.min.x * ppp).round() as i32;
            let y = (r.min.y * ppp).round() as i32;
            let w = (r.width() * ppp).round().max(0.0) as u32;
            let h = (r.height() * ppp).round().max(0.0) as u32;
            (x, y, w, h)
        });

        let clicked_outside_webview = ctx.input(|i| {
            i.pointer.any_pressed()
                && match (i.pointer.interact_pos(), viewport_rect) {
                    (Some(pos), Some(rect)) => !rect.contains(pos),
                    _ => true,
                }
        });

        let Some(host) = self.native_webview.as_mut() else {
            return;
        };
        let reclaim_focus =
            host.is_running() && (clicked_outside_webview || ctx.egui_wants_keyboard_input());

        let visible = !obstructed && mgr.use_native_webview() && bounds_px.is_some();
        host.sync(frame, bounds_px, visible, reclaim_focus);
    }
    pub(crate) fn toggle_browser_panel(&mut self) {
        self.conv.browser_ui.open = !self.conv.browser_ui.open;
        self.conv.settings.browser_panel_open = self.conv.browser_ui.open;
        self.save_settings_quietly();
    }

    pub(crate) fn open_browser_url(&mut self, url: &str) {
        self.conv.browser_ui.open = true;
        self.conv.settings.browser_panel_open = true;
        self.save_settings_quietly();
        let trimmed = url.trim().to_string();
        if !trimmed.is_empty() {
            self.conv.browser_ui.url_draft = trimmed.clone();
            let mgr = BrowserManager::shared();
            mgr.set_backend(self.conv.settings.browser_backend);
            mgr.set_custom_binary_path(&self.conv.settings.browser_binary_path);
            mgr.spawn_ui_action(move |m| async move { m.navigate(&trimmed).await.map(|_| ()) });
        }
    }

    /// Sync browser panel auto-open requests from agents and keep backend/binary settings in sync.
    pub(crate) fn poll_browser_panel(&mut self, ctx: &egui::Context) {
        let mgr = BrowserManager::shared();
        mgr.set_repaint_ctx(ctx.clone());
        mgr.set_backend(self.conv.settings.browser_backend);
        mgr.set_custom_binary_path(&self.conv.settings.browser_binary_path);
        if self.conv.settings.browser_auto_open
            && !self.conv.settings_page.open
            && mgr.take_auto_open_request()
            && !self.conv.browser_ui.open
        {
            self.conv.browser_ui.open = true;
            self.conv.settings.browser_panel_open = true;
            self.save_settings_quietly();
        }
    }

    pub(crate) fn render_browser_panel(&mut self, ui: &mut Ui) {
        let mgr = BrowserManager::shared();
        mgr.set_repaint_ctx(ui.ctx().clone());
        mgr.set_backend(self.conv.settings.browser_backend);
        mgr.set_custom_binary_path(&self.conv.settings.browser_binary_path);
        let snap = mgr.ui_snapshot();

        // Keep URL bar in sync with real page navigation unless the user is typing in it.
        let url_bar_id = ui.make_persistent_id("oxi_browser_url_bar");
        let url_bar_focused = ui.ctx().memory(|m| m.has_focus(url_bar_id));
        if !url_bar_focused && snap.url != self.conv.browser_ui.last_synced_url {
            self.conv.browser_ui.url_draft = snap.url.clone();
            self.conv.browser_ui.last_synced_url = snap.url.clone();
        }

        // Upload new live frame into egui texture only when frame_seq changes.
        if let Some(frame) = &snap.frame
            && snap.frame_seq != self.conv.browser_ui.uploaded_frame_seq
        {
            let img = ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
            match &mut self.conv.browser_ui.texture {
                Some(tex) => tex.set(img, TextureOptions::LINEAR),
                None => {
                    self.conv.browser_ui.texture = Some(ui.ctx().load_texture(
                        "oxi_browser_live_frame",
                        img,
                        TextureOptions::LINEAR,
                    ));
                }
            }
            self.conv.browser_ui.uploaded_frame_seq = snap.frame_seq;
        }

        // Periodic gentle frame refresh while the panel is open and the CDP browser is running.
        // Native WebViews render directly through the OS compositor and need no frame polling.
        if snap.running && !snap.using_native_webview {
            let interval = if ui.ctx().input(|i| i.focused) {
                Duration::from_millis(750)
            } else {
                Duration::from_secs(2)
            };
            let should_refresh = self
                .conv
                .browser_ui
                .last_refresh
                .is_none_or(|t| t.elapsed() >= interval);
            if should_refresh {
                self.conv.browser_ui.last_refresh = Some(Instant::now());
                mgr.request_frame_refresh();
            }
            ui.ctx().request_repaint_after(interval);
        }

        let mut close_panel = false;

        Frame::new()
            .fill(c_bg_main())
            .inner_margin(Margin::same(0))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.set_min_height(ui.available_height());

                // 1. Header bar aligned with the chat header / window title bar.
                let header_h = crate::ui::window_chrome::CHAT_HEADER_H;
                let (h_rect, _) = ui
                    .allocate_exact_size(Vec2::new(ui.available_width(), header_h), Sense::hover());
                ui.painter().rect_filled(h_rect, 0.0, c_bg_sidebar());
                ui.painter().hline(
                    h_rect.x_range(),
                    h_rect.bottom() - 0.5,
                    Stroke::new(1.0, c_border_subtle()),
                );
                let right_pad = if self.conv.right_sidebar.open {
                    10.0
                } else {
                    crate::ui::window_chrome::RIGHT_CONTROLS_W + 4.0
                };
                let inner_h = egui::Rect::from_min_max(
                    egui::pos2(h_rect.left() + 10.0, h_rect.top()),
                    egui::pos2(
                        (h_rect.right() - right_pad).max(h_rect.left() + 80.0),
                        h_rect.bottom(),
                    ),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(inner_h)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(
                            RichText::new(ICON_GLOBE)
                                .font(FontId::new(FS_SMALL, icon_font()))
                                .color(if snap.running {
                                    c_accent()
                                } else {
                                    c_text_muted()
                                }),
                        );
                        ui.label(
                            RichText::new("Browser")
                                .size(FS_SMALL)
                                .strong()
                                .color(c_text()),
                        );
                        let engine_badge = if snap.using_native_webview {
                            snap.binary_name.as_deref().or(Some(
                                crate::browser::webview::WebViewBridge::engine_display_name(),
                            ))
                        } else {
                            snap.binary_name
                                .as_deref()
                                .or(snap.detected_binary.as_deref())
                        };
                        if let Some(bin) = engine_badge {
                            ui.label(RichText::new(bin).size(FS_TINY).color(c_text_muted()));
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if crate::ui::chrome::icon_button_plain(ui, ICON_CLOSE, 22.0, false)
                                .on_hover_text("Close browser panel")
                                .clicked()
                            {
                                close_panel = true;
                            }
                            if snap.running
                                && !snap.url.is_empty()
                                && snap.url != "about:blank"
                                && crate::ui::chrome::icon_button_plain(
                                    ui,
                                    ICON_EXTERNAL,
                                    22.0,
                                    false,
                                )
                                .on_hover_text("Open current URL in system browser")
                                .clicked()
                            {
                                let _ = webbrowser::open(&snap.url);
                            }
                            if snap.running
                                && crate::ui::chrome::icon_button_plain(ui, ICON_STOP, 22.0, false)
                                    .on_hover_text("Stop browser process")
                                    .clicked()
                            {
                                BrowserManager::shared().shutdown();
                                self.conv.browser_ui.texture = None;
                                self.conv.browser_ui.uploaded_frame_seq = 0;
                                self.conv.browser_ui.viewport_focused = false;
                                self.conv.browser_ui.status_toast =
                                    Some(("Browser stopped".to_string(), Instant::now()));
                            }
                            if snap.running
                                && crate::ui::chrome::icon_button_plain(
                                    ui,
                                    ICON_CAMERA,
                                    22.0,
                                    false,
                                )
                                .on_hover_text("Save viewport screenshot")
                                .clicked()
                            {
                                let mgr_c = BrowserManager::shared();
                                mgr_c.spawn_ui_action(|m| async move {
                                    let _ = m.screenshot(false).await?;
                                    Ok(())
                                });
                                self.conv.browser_ui.status_toast =
                                    Some(("Screenshot saved".to_string(), Instant::now()));
                            }
                            let console_color = if snap.error_count > 0 {
                                c_error_fg()
                            } else if self.conv.browser_ui.console_open {
                                c_accent()
                            } else {
                                c_text_muted()
                            };
                            let console_label = if snap.error_count > 0 {
                                crate::ui::chrome::icon_label_job(
                                    ICON_WARNING,
                                    &snap.error_count.to_string(),
                                    FS_TINY,
                                    console_color,
                                )
                            } else {
                                RichText::new(ICON_TERMINAL)
                                    .font(FontId::new(FS_TINY, icon_font()))
                                    .color(console_color)
                                    .into()
                            };
                            let console_btn = ui
                                .add(egui::Button::new(console_label).frame(false))
                                .on_hover_text("Toggle console & network errors");
                            if console_btn.clicked() {
                                self.conv.browser_ui.console_open =
                                    !self.conv.browser_ui.console_open;
                            }
                        });
                    },
                );

                // 2. Tab strip (when running and tabs exist).
                if snap.running && !snap.tabs.is_empty() {
                    Frame::new()
                        .fill(c_bg_sidebar())
                        .inner_margin(Margin::symmetric(8, 3))
                        .stroke(Stroke::new(0.5, c_border_subtle()))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(4.0, 2.0);
                                for tab in &snap.tabs {
                                    let short_title = truncate_chars(
                                        if tab.title.is_empty() {
                                            "New Tab"
                                        } else {
                                            &tab.title
                                        },
                                        22,
                                    );
                                    let fill = if tab.active {
                                        c_bg_main()
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    let stroke = if tab.active {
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
                                                let tab_resp = ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&short_title)
                                                            .size(FS_TINY)
                                                            .color(if tab.active {
                                                                c_text()
                                                            } else {
                                                                c_text_muted()
                                                            }),
                                                    )
                                                    .sense(Sense::click()),
                                                );
                                                if tab_resp.clicked() && !tab.active {
                                                    let id = tab.id.clone();
                                                    mgr.spawn_ui_action(move |m| async move {
                                                        m.tabs_action("switch", None, Some(&id))
                                                            .await
                                                            .map(|_| ())
                                                    });
                                                }
                                                if snap.tabs.len() > 1 {
                                                    let x_resp = ui.add(
                                                        egui::Label::new(
                                                            RichText::new(ICON_CLOSE)
                                                                .font(FontId::new(9.0, icon_font()))
                                                                .color(c_text_muted()),
                                                        )
                                                        .sense(Sense::click()),
                                                    );
                                                    if x_resp.clicked() {
                                                        let id = tab.id.clone();
                                                        mgr.spawn_ui_action(move |m| async move {
                                                            m.tabs_action("close", None, Some(&id))
                                                                .await
                                                                .map(|_| ())
                                                        });
                                                    }
                                                }
                                            });
                                        });
                                }
                                if crate::ui::chrome::icon_button_plain(ui, ICON_PLUS, 18.0, false)
                                    .on_hover_text("Open new tab")
                                    .clicked()
                                {
                                    mgr.spawn_ui_action(|m| async move {
                                        m.tabs_action("open", Some("about:blank"), None)
                                            .await
                                            .map(|_| ())
                                    });
                                }
                            });
                        });
                }

                // 3. Address / navigation bar.
                Frame::new()
                    .fill(c_bg_main())
                    .inner_margin(Margin::symmetric(8, 6))
                    .stroke(Stroke::new(0.5, c_border_subtle()))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.add_enabled_ui(snap.running && snap.can_go_back, |ui| {
                                if crate::ui::chrome::icon_button_plain(
                                    ui,
                                    ICON_CHEVRON_LEFT,
                                    22.0,
                                    false,
                                )
                                .on_hover_text("Back")
                                .clicked()
                                {
                                    mgr.spawn_ui_action(|m| async move {
                                        m.history_step(-1).await.map(|_| ())
                                    });
                                }
                            });
                            ui.add_enabled_ui(snap.running && snap.can_go_forward, |ui| {
                                if crate::ui::chrome::icon_button_plain(
                                    ui,
                                    ICON_CHEVRON_RIGHT,
                                    22.0,
                                    false,
                                )
                                .on_hover_text("Forward")
                                .clicked()
                                {
                                    mgr.spawn_ui_action(|m| async move {
                                        m.history_step(1).await.map(|_| ())
                                    });
                                }
                            });
                            ui.add_enabled_ui(snap.running, |ui| {
                                if crate::ui::chrome::icon_button_plain(
                                    ui,
                                    ICON_REFRESH,
                                    22.0,
                                    false,
                                )
                                .on_hover_text("Reload")
                                .clicked()
                                {
                                    mgr.spawn_ui_action(
                                        |m| async move { m.reload().await.map(|_| ()) },
                                    );
                                }
                            });

                            let input_w = (ui.available_width() - 36.0).max(80.0);
                            let url_edit = ui.add_sized(
                                [input_w, 24.0],
                                egui::TextEdit::singleline(&mut self.conv.browser_ui.url_draft)
                                    .id(url_bar_id)
                                    .hint_text("Enter URL (e.g. localhost:3000)...")
                                    .font(egui::FontId::proportional(FS_SMALL)),
                            );
                            let enter_pressed =
                                url_edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                            let go_clicked =
                                crate::ui::chrome::icon_button_plain(ui, ICON_PLAY, 22.0, false)
                                    .on_hover_text("Go")
                                    .clicked();
                            if (enter_pressed || go_clicked)
                                && !self.conv.browser_ui.url_draft.trim().is_empty()
                            {
                                let target = self.conv.browser_ui.url_draft.trim().to_string();
                                mgr.spawn_ui_action(move |m| async move {
                                    m.navigate(&target).await.map(|_| ())
                                });
                            }
                        });
                    });

                // 4. Live agent activity strip or transient toast / error banner.
                if let Some(act) = &snap.agent_activity {
                    Frame::new()
                        .fill(c_accent().linear_multiply(0.14))
                        .inner_margin(Margin::symmetric(10, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(&act.label).size(FS_TINY).color(c_text()));
                            });
                        });
                }
                if let Some((msg, ts)) = &self.conv.browser_ui.status_toast {
                    if ts.elapsed() < Duration::from_secs(3) {
                        Frame::new()
                            .fill(c_bg_sidebar())
                            .inner_margin(Margin::symmetric(10, 4))
                            .show(ui, |ui| {
                                ui.label(RichText::new(msg).size(FS_TINY).color(c_text_muted()));
                            });
                    } else {
                        self.conv.browser_ui.status_toast = None;
                    }
                }
                if let Some(err) = &snap.last_error {
                    Frame::new()
                        .fill(c_error_bg())
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.label(RichText::new(err).size(FS_TINY).color(c_error_fg()));
                        });
                }

                // 5. Main viewport + optional bottom console drawer.
                let console_h = if self.conv.browser_ui.console_open {
                    170.0_f32.min(ui.available_height() * 0.35)
                } else {
                    0.0
                };
                let vp_h = (ui.available_height() - console_h).max(120.0);
                let vp_w = ui.available_width().max(120.0);

                // Keep Chromium CDP viewport synced with the panel dimensions (debounced).
                if snap.running && !snap.using_native_webview {
                    let target_w = (vp_w.round() as u32).clamp(400, 2000);
                    let target_h = (vp_h.round() as u32).clamp(300, 1400);
                    let diff_w = target_w.abs_diff(snap.viewport_w);
                    let diff_h = target_h.abs_diff(snap.viewport_h);
                    if diff_w >= 32 || diff_h >= 32 {
                        let ready = self.conv.browser_ui.last_resize.is_none_or(|(lw, lh, t)| {
                            (lw != target_w || lh != target_h)
                                && t.elapsed() >= Duration::from_millis(350)
                        });
                        if ready {
                            self.conv.browser_ui.last_resize =
                                Some((target_w, target_h, Instant::now()));
                            mgr.spawn_ui_action(move |m| async move {
                                m.resize_viewport(target_w, target_h).await
                            });
                        }
                    }
                }

                ui.allocate_ui(Vec2::new(vp_w, vp_h), |ui| {
                    if snap.starting {
                        ui.centered_and_justified(|ui| {
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Starting built-in browser...")
                                        .size(FS_SMALL)
                                        .color(c_text_muted()),
                                );
                            });
                        });
                    } else if snap.running && snap.using_native_webview {
                        let (area_rect, _) =
                            ui.allocate_exact_size(Vec2::new(vp_w, vp_h), Sense::hover());
                        ui.painter().rect_filled(area_rect, 0.0, c_bg_main());
                        self.conv.browser_ui.native_viewport_rect = Some(area_rect);
                    } else if snap.running {
                        self.render_live_viewport(ui, &snap, vp_w, vp_h);
                    } else {
                        self.render_browser_empty_state(ui, &snap);
                    }
                });

                if self.conv.browser_ui.console_open {
                    self.render_browser_console_drawer(ui, &snap, console_h);
                }
            });

        if close_panel {
            self.conv.browser_ui.open = false;
            self.conv.settings.browser_panel_open = false;
            self.save_settings_quietly();
        }
    }

    fn render_live_viewport(
        &mut self,
        ui: &mut Ui,
        snap: &crate::browser::BrowserUiSnapshot,
        vp_w: f32,
        vp_h: f32,
    ) {
        let Some(tex) = self.conv.browser_ui.texture.as_ref() else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("Loading page preview...")
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                );
            });
            return;
        };

        let tex_size = tex.size_vec2();
        let scale = (vp_w / tex_size.x.max(1.0)).min(vp_h / tex_size.y.max(1.0));
        let draw_size = Vec2::new((tex_size.x * scale).max(1.0), (tex_size.y * scale).max(1.0));

        let (area_rect, response) =
            ui.allocate_exact_size(Vec2::new(vp_w, vp_h), Sense::click_and_drag());
        let img_pos = egui::pos2(
            area_rect.left() + ((vp_w - draw_size.x) * 0.5).max(0.0),
            area_rect.top(),
        );
        let img_rect = egui::Rect::from_min_size(img_pos, draw_size);

        ui.painter().rect_filled(area_rect, 0.0, c_bg_main());
        ui.painter().image(
            tex.id(),
            img_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        if self.conv.browser_ui.viewport_focused {
            ui.painter().rect_stroke(
                img_rect,
                0.0,
                Stroke::new(1.5, c_accent()),
                egui::StrokeKind::Inside,
            );
        }

        let map_pos = |pos: egui::Pos2| -> Option<(f64, f64)> {
            if !img_rect.contains(pos) {
                return None;
            }
            let nx = ((pos.x - img_rect.left()) / img_rect.width().max(1.0)) as f64;
            let ny = ((pos.y - img_rect.top()) / img_rect.height().max(1.0)) as f64;
            Some((nx * (snap.viewport_w as f64), ny * (snap.viewport_h as f64)))
        };

        let mgr = BrowserManager::shared();
        if response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((x, y)) = map_pos(pos)
        {
            self.conv.browser_ui.viewport_focused = true;
            mgr.spawn_ui_action(move |m| async move { m.user_click(x, y, "left", 2).await });
        } else if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((x, y)) = map_pos(pos)
        {
            self.conv.browser_ui.viewport_focused = true;
            mgr.spawn_ui_action(move |m| async move { m.user_click(x, y, "left", 1).await });
        } else if response.secondary_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((x, y)) = map_pos(pos)
        {
            self.conv.browser_ui.viewport_focused = true;
            mgr.spawn_ui_action(move |m| async move { m.user_click(x, y, "right", 1).await });
        } else if ui.input(|i| i.pointer.any_pressed())
            && !response.hovered()
            && self.conv.browser_ui.viewport_focused
        {
            self.conv.browser_ui.viewport_focused = false;
        }

        // Scroll forwarding when hovering over the browser viewport.
        if response.hovered() {
            let (scroll_delta, pointer_pos) = ui.input(|i| {
                (
                    i.smooth_scroll_delta,
                    i.pointer.hover_pos().unwrap_or(img_rect.center()),
                )
            });
            if scroll_delta.length_sq() > 1.0
                && let Some((x, y)) = map_pos(pointer_pos)
            {
                let dx = -(scroll_delta.x as f64);
                let dy = -(scroll_delta.y as f64);
                mgr.spawn_ui_action(move |m| async move { m.user_wheel(x, y, dx, dy).await });
            }
        }

        // Keyboard forwarding when the browser viewport has focus (and URL bar does not).
        if self.conv.browser_ui.viewport_focused && !ui.ctx().egui_wants_keyboard_input() {
            let mut text_to_send = String::new();
            let mut keys_to_send: Vec<&'static str> = Vec::new();
            ui.input(|i| {
                for ev in &i.events {
                    match ev {
                        egui::Event::Text(t) | egui::Event::Paste(t) if !t.is_empty() => {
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
                mgr.spawn_ui_action(
                    move |m| async move { m.user_insert_text(&text_to_send).await },
                );
            }
            for k in keys_to_send {
                mgr.spawn_ui_action(move |m| async move { m.user_press_key(k).await });
            }
        }
    }

    fn render_browser_empty_state(
        &mut self,
        ui: &mut Ui,
        snap: &crate::browser::BrowserUiSnapshot,
    ) {
        let mgr = BrowserManager::shared();
        ui.vertical_centered(|ui| {
            ui.add_space(48.0);
            ui.label(
                RichText::new(ICON_GLOBE)
                    .font(FontId::new(28.0, icon_font()))
                    .color(c_text_muted()),
            );
            ui.add_space(10.0);
            ui.label(
                RichText::new("Built-in Agent Browser")
                    .size(15.0)
                    .strong()
                    .color(c_text()),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Agents can open URLs, inspect interactive elements, click, type,\nread console/network errors, and capture screenshots right here.",
                )
                .size(FS_SMALL)
                .color(c_text_muted()),
            );
            ui.add_space(14.0);

            let ready_engine = if snap.using_native_webview {
                Some(crate::browser::webview::WebViewBridge::engine_display_name())
            } else {
                snap.detected_binary.as_deref()
            };

            if let Some(bin) = ready_engine {
                ui.label(crate::ui::chrome::icon_label_job(
                    ICON_CHECK_CIRCLE,
                    &format!("Engine ready: {bin}"),
                    FS_TINY,
                    c_accent(),
                ));
                ui.add_space(12.0);
                if ui.button("Start Browser").clicked() {
                    mgr.spawn_ui_action(|m| async move { m.start().await.map(|_| ()) });
                }
                ui.add_space(14.0);
                ui.label(
                    RichText::new("Quick open:")
                        .size(FS_TINY)
                        .color(c_text_muted()),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 250.0).max(0.0) * 0.5);
                    for preset in ["localhost:3000", "localhost:5173", "localhost:8080"] {
                        if ui.small_button(preset).clicked() {
                            let u = format!("http://{preset}");
                            self.conv.browser_ui.url_draft = u.clone();
                            mgr.spawn_ui_action(move |m| async move {
                                m.navigate(&u).await.map(|_| ())
                            });
                        }
                    }
                });
            } else {
                ui.label(crate::ui::chrome::icon_label_job(
                    ICON_WARNING,
                    "No Chromium browser found (Chrome, Brave, Edge, Chromium, or Arc).",
                    FS_SMALL,
                    c_error_fg(),
                ));
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Install any Chromium browser or set a custom path in Settings → Tools & MCP.",
                    )
                    .size(FS_TINY)
                    .color(c_text_muted()),
                );
                ui.add_space(10.0);
                if ui.button("Open Browser Settings").clicked() {
                    self.conv.settings_page.open = true;
                    self.conv.settings_page.tab = super::state::SettingsTab::Agent;
                }
            }
        });
    }

    fn render_browser_console_drawer(
        &mut self,
        ui: &mut Ui,
        snap: &crate::browser::BrowserUiSnapshot,
        height: f32,
    ) {
        let mgr = BrowserManager::shared();
        Frame::new()
            .fill(c_bg_sidebar())
            .stroke(Stroke::new(1.0, c_border_subtle()))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_min_height((height - 12.0).max(60.0));
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Console ({}) · Network errors ({})",
                            snap.console_logs.len(),
                            snap.network_errors.len()
                        ))
                        .size(FS_TINY)
                        .strong()
                        .color(c_text()),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Clear").clicked() {
                            mgr.spawn_ui_action(|m| async move {
                                m.console_logs(true).await.map(|_| ())
                            });
                        }
                        if snap.using_native_webview
                            && snap.running
                            && ui.small_button("DevTools").clicked()
                        {
                            mgr.open_devtools();
                        }
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height((height - 42.0).max(40.0))
                    .show(ui, |ui| {
                        if snap.console_logs.is_empty() && snap.network_errors.is_empty() {
                            ui.label(
                                RichText::new("No console messages or network errors yet.")
                                    .size(FS_TINY)
                                    .color(c_text_muted()),
                            );
                            return;
                        }
                        for err in &snap.network_errors {
                            let status = err.status.map(|s| format!("{s} ")).unwrap_or_default();
                            ui.label(
                                RichText::new(format!(
                                    "[net] {} {} -> {}{}",
                                    err.method, err.url, status, err.reason
                                ))
                                .monospace()
                                .size(FS_TINY)
                                .color(c_error_fg()),
                            );
                        }
                        for entry in &snap.console_logs {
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
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}
