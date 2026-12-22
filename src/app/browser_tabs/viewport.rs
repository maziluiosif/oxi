//! A Chromium page inside its tab: its live picture, and the clicks and scrolling that go to
//! it. A native WebView draws itself and takes its input from the OS.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, ColorImage, FontId, Response, Stroke, TextureHandle, TextureOptions, Ui,
    Vec2,
};

use super::pages::page_action;
use crate::browser::{BrowserManager, PageId, PageSnapshot, UserInput};
use crate::theme::*;

#[derive(Default)]
pub(super) struct Viewport {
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

    /// Draws `page` over `widget`, and sends it the clicks and scrolling there. Its keys go
    /// another way ([`super::keys`]).
    pub(super) fn show(
        &mut self,
        ui: &Ui,
        widget: &Response,
        engine: &Arc<BrowserManager>,
        page: &PageId,
        snap: &PageSnapshot,
    ) {
        let area = widget.rect;
        self.upload_frame(ui.ctx(), snap);
        self.refresh(ui.ctx(), engine, page);
        self.fit_page(engine, page, snap, area.size());
        ui.painter().rect_filled(area, 0.0, c_bg_main());
        let Some(tex) = self.texture.as_ref() else {
            ui.painter().text(
                area.center(),
                Align2::CENTER_CENTER,
                "Loading page preview...",
                FontId::proportional(FS_SMALL),
                c_text_muted(),
            );
            return;
        };

        let tex_size = tex.size_vec2();
        let scale = (area.width() / tex_size.x.max(1.0)).min(area.height() / tex_size.y.max(1.0));
        let draw_size = (tex_size * scale).max(Vec2::splat(1.0));
        let img_pos = egui::pos2(
            area.left() + ((area.width() - draw_size.x) * 0.5).max(0.0),
            area.top(),
        );
        let img_rect = egui::Rect::from_min_size(img_pos, draw_size);
        ui.painter().image(
            tex.id(),
            img_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        if widget.has_focus() {
            ui.painter().rect_stroke(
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
            let at = (pos - img_rect.min) / img_rect.size();
            Some((
                f64::from(at.x) * f64::from(snap.viewport_w),
                f64::from(at.y) * f64::from(snap.viewport_h),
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
        let mut inputs = Vec::new();
        if let Some((button, clicks)) = click
            && let Some(at) = widget.interact_pointer_pos().and_then(on_page)
        {
            inputs.push(UserInput::Click { at, button, clicks });
        }
        if widget.hovered() {
            let (scroll, pointer) = ui.input(|i| (i.smooth_scroll_delta, i.pointer.hover_pos()));
            if scroll.length_sq() > 1.0
                && let Some(at) = pointer.and_then(on_page)
            {
                let delta = (-f64::from(scroll.x), -f64::from(scroll.y));
                inputs.push(UserInput::Wheel { at, delta });
            }
        }
        for input in inputs {
            // It fails only for a page that has just closed.
            let _ = engine.user_input(page, input);
        }
    }
}
