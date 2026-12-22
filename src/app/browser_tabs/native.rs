//! Native WebViews (`WKWebView` / `WebView2`) in the window: where each page goes, and when it
//! hides. They sit above everything oxi draws.

use std::time::Duration;

use eframe::egui;

use super::super::OxiApp;
use super::super::tab_strip::TabDrag;
use crate::browser::PageId;
use crate::browser::webview::NativeWebViewHost;

impl OxiApp {
    /// Attach the main-thread native WebView host once the real desktop GUI window exists.
    /// Left unattached in headless/server/test runs, where pages run in Chromium instead.
    pub(crate) fn attach_native_webview(&mut self) {
        if crate::settings::BrowserBackend::native_supported() && self.native_webview.is_none() {
            self.native_webview = Some(NativeWebViewHost::new());
            self.browser_tabs
                .engine
                .set_backend(self.conv.settings.browser_backend);
        }
    }

    /// The pages drawn this frame that nothing covers, and where. The rest must be hidden, or
    /// they would cover what is over them.
    pub(super) fn uncovered_pages(&self, ctx: &egui::Context) -> Vec<(PageId, egui::Rect)> {
        let all_hidden = self.conv.settings_page.open
            || self.conv.shortcuts_query.is_some()
            || self.conv.editor.file_picker_open
            || self.any_modal_open(ctx)
            || super::super::activity_window::activity_window_open(ctx)
            || egui::Popup::is_any_open(ctx)
            || egui::DragAndDrop::has_payload_of_type::<TabDrag>(ctx);
        if all_hidden {
            return Vec::new();
        }
        let floating = floating_rects(ctx);
        self.browser_tabs
            .drawn
            .iter()
            .filter(|(_, rect)| !floating.iter().any(|over| over.intersects(*rect)))
            .cloned()
            .collect()
    }

    /// Tells the engine which pages are on screen, and places the native ones: each at its tab's
    /// rect, or hidden. Call after everything has been drawn.
    pub(crate) fn sync_native_webview(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let engine = std::sync::Arc::clone(&self.browser_tabs.engine);
        let drawn = &self.browser_tabs.drawn;
        let on_screen: Vec<PageId> = drawn.iter().map(|(page, _)| page.clone()).collect();
        engine.set_shown(&on_screen);
        if self.native_webview.is_none() {
            return;
        }
        let mut shown = Vec::new();
        if engine.use_native_webview() {
            shown = self.uncovered_pages(ctx);
            if shown.len() < on_screen.len() {
                // What covers a page counts as visible for one frame after it goes.
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let clicked_outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_none_or(|pos| !self.browser_tabs.drawn.iter().any(|(_, r)| r.contains(pos)))
        });
        let ppp = ctx.pixels_per_point();
        let bounds: Vec<_> = shown
            .into_iter()
            .map(|(page, rect)| (page, to_px(rect, ppp)))
            .collect();
        if let Some(host) = self.native_webview.as_mut() {
            let reclaim_focus =
                host.is_running() && (clicked_outside || ctx.egui_wants_keyboard_input());
            host.sync(frame, &bounds, reclaim_focus);
        }
    }
}

/// Where menus, dialogs and floating windows are. Tooltips and the toast, which come and go by
/// themselves, are left under the page.
fn floating_rects(ctx: &egui::Context) -> Vec<egui::Rect> {
    let toast = egui::Id::new("oxi_global_toast_area");
    ctx.memory(|memory| {
        memory
            .areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|layer| {
                matches!(layer.order, egui::Order::Middle | egui::Order::Foreground)
                    && layer.id != toast
            })
            .filter_map(|layer| memory.area_rect(layer.id))
            .collect()
    })
}

fn to_px(r: egui::Rect, ppp: f32) -> crate::browser::webview::Bounds {
    (
        (r.min.x * ppp).round() as i32,
        (r.min.y * ppp).round() as i32,
        (r.width() * ppp).round().max(0.0) as u32,
        (r.height() * ppp).round().max(0.0) as u32,
    )
}
