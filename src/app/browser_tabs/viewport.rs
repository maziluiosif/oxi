//! A Chromium page inside its tab: its live picture, and the clicks, scrolling and keys that go to
//! it. A native WebView draws itself and takes its input from the OS.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, ColorImage, Key, RichText, Sense, Stroke, TextureHandle, TextureOptions, Ui,
    Vec2,
};

use super::pages::page_action;
use crate::browser::{BrowserManager, PageId, PageSnapshot};
use crate::theme::*;

#[derive(Default)]
pub(super) struct Viewport {
    /// The page has keyboard focus.
    focused: bool,
    texture: Option<TextureHandle>,
    uploaded_frame_seq: u64,
    last_refresh: Option<Instant>,
    last_resize: Option<(u32, u32, Instant)>,
}

impl Viewport {
    /// A page that isn't drawn needs no picture. The engine keeps its last one.
    pub(super) fn drop_picture(&mut self) {
        self.texture = None;
        self.uploaded_frame_seq = 0;
    }

    fn upload_frame(&mut self, ctx: &egui::Context, snap: &PageSnapshot) {
        let Some(frame) = &snap.frame else {
            self.drop_picture();
            return;
        };
        if snap.frame_seq == self.uploaded_frame_seq {
            return;
        }
        let img = ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
        match &mut self.texture {
            Some(texture) => texture.set(img, TextureOptions::LINEAR),
            None => {
                self.texture =
                    Some(ctx.load_texture("oxi_browser_live_frame", img, TextureOptions::LINEAR));
            }
        }
        self.uploaded_frame_seq = snap.frame_seq;
    }

    /// Asks for a new picture now and then, for when the page doesn't stream any.
    fn refresh(&mut self, ctx: &egui::Context, engine: &Arc<BrowserManager>, page: &PageId) {
        let interval = if ctx.input(|i| i.focused) {
            Duration::from_millis(750)
        } else {
            Duration::from_secs(2)
        };
        if self.last_refresh.is_none_or(|t| t.elapsed() >= interval) {
            self.last_refresh = Some(Instant::now());
            engine.request_frame_refresh(page);
        }
        ctx.request_repaint_after(interval);
    }

    /// Gives the page the size it is drawn at, once a resize has settled a little.
    fn fit_page(
        &mut self,
        engine: &Arc<BrowserManager>,
        page: &PageId,
        snap: &PageSnapshot,
        size: Vec2,
    ) {
        let width = (size.x.round() as u32).clamp(400, 2000);
        let height = (size.y.round() as u32).clamp(300, 1400);
        if width.abs_diff(snap.viewport_w) < 32 && height.abs_diff(snap.viewport_h) < 32 {
            return;
        }
        let ready = self.last_resize.is_none_or(|(w, h, at)| {
            (w, h) != (width, height) && at.elapsed() >= Duration::from_millis(350)
        });
        if ready {
            self.last_resize = Some((width, height, Instant::now()));
            page_action(engine, page, move |m, id| async move {
                m.resize_page(&id, width, height).await
            });
        }
    }

    /// Draws `page` into the rest of `ui` and sends it the input meant for it.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        engine: &Arc<BrowserManager>,
        page: &PageId,
        snap: &PageSnapshot,
    ) {
        let Vec2 { x: vp_w, y: vp_h } = ui.available_size();
        self.upload_frame(ui.ctx(), snap);
        self.refresh(ui.ctx(), engine, page);
        self.fit_page(engine, page, snap, Vec2::new(vp_w, vp_h));
        let Some(tex) = self.texture.as_ref() else {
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
        if self.focused {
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

        if response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((x, y)) = map_pos(pos)
        {
            self.focused = true;
            page_action(engine, page, move |m, id| async move {
                m.user_click(&id, x, y, "left", 2).await
            });
        } else if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((x, y)) = map_pos(pos)
        {
            self.focused = true;
            page_action(engine, page, move |m, id| async move {
                m.user_click(&id, x, y, "left", 1).await
            });
        } else if response.secondary_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((x, y)) = map_pos(pos)
        {
            self.focused = true;
            page_action(engine, page, move |m, id| async move {
                m.user_click(&id, x, y, "right", 1).await
            });
        } else if ui.input(|i| i.pointer.any_pressed()) && !response.hovered() && self.focused {
            self.focused = false;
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
                page_action(engine, page, move |m, id| async move {
                    m.user_wheel(&id, x, y, dx, dy).await
                });
            }
        }

        // Keyboard forwarding when the browser viewport has focus (and URL bar does not).
        if self.focused && !ui.ctx().egui_wants_keyboard_input() {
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
                page_action(engine, page, move |m, id| async move {
                    m.user_insert_text(&id, &text_to_send).await
                });
            }
            for k in keys_to_send {
                page_action(engine, page, move |m, id| async move {
                    m.user_press_key(&id, k).await
                });
            }
        }
    }
}
