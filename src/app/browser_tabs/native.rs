//! Native WebViews (`WKWebView` / `WebView2`) in the window: where each page goes, and when it
//! hides, and when it has the keyboard. They sit above everything oxi draws. On macOS they have
//! holes where a menu or a tooltip is.

use std::time::Duration;

use eframe::egui;

use super::super::OxiApp;
use super::super::tab_strip::TabDrag;
use super::keys::{oxi_keeps, page_widget};
use crate::browser::PageId;
use crate::browser::webview::{NativeWebViewHost, Overlays, Shown};

impl OxiApp {
    /// Attach the main-thread native WebView host once the real desktop GUI window exists.
    /// Left unattached in headless/server/test runs, where pages run in Chromium instead.
    pub(crate) fn attach_native_webview(&mut self) {
        if crate::settings::BrowserBackend::native_supported() && self.native_webview.is_none() {
            self.native_webview = Some(NativeWebViewHost::new(|modifiers, key, physical| {
                oxi_keeps(modifiers, key, physical, cfg!(target_os = "macos"))
            }));
            self.browser_tabs
                .engine
                .set_backend(self.conv.settings.browser_backend);
        }
    }

    /// Whether the window is minimized, or something is open that no page may show behind.
    fn hides_pages(&self, ctx: &egui::Context) -> bool {
        minimized(ctx)
            || self.conv.settings_page.open
            || self.dialog_or_picker_open(ctx)
            || super::super::activity_window::activity_window_open(ctx)
            || egui::DragAndDrop::has_payload_of_type::<TabDrag>(ctx)
    }

    /// The pages drawn this frame that nothing covers, and where. The rest have neither the
    /// keyboard nor the mouse.
    pub(super) fn uncovered_pages(&self, ctx: &egui::Context) -> Vec<(PageId, egui::Rect)> {
        if self.hides_pages(ctx) || egui::Popup::is_any_open(ctx) {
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

    /// The native pages to show, where, and whether each is covered. The rest hide. With
    /// `see_through`, a page stays under menus and floating windows, which show through it. Else
    /// it hides, or it would be over them.
    pub(super) fn native_pages(
        &self,
        ctx: &egui::Context,
        see_through: bool,
    ) -> Vec<(PageId, egui::Rect, bool)> {
        let uncovered = self.uncovered_pages(ctx);
        if self.hides_pages(ctx) {
            return Vec::new();
        }
        let drawn = self.browser_tabs.drawn.iter().map(|(page, rect)| {
            let covered = !uncovered.iter().any(|(shown, _)| shown == page);
            (page.clone(), *rect, covered)
        });
        drawn
            .filter(|(_, _, covered)| see_through || !covered)
            .collect()
    }

    /// Tells the engine which pages are on screen, and places the native ones: each at its tab's
    /// rect, or hidden. Then the OS's keyboard focus follows egui's into and out of a page, or
    /// egui's follows a click in one. Call after everything has been drawn.
    pub(crate) fn sync_native_webview(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let engine = std::sync::Arc::clone(&self.browser_tabs.engine);
        let drawn = &self.browser_tabs.drawn;
        let on_screen: Vec<PageId> = drawn.iter().map(|(page, _)| page.clone()).collect();
        engine.set_shown(&on_screen);
        if self.native_webview.is_none() {
            return;
        }
        let native = engine.use_native_webview();
        let mut shown = Vec::new();
        if native {
            shown = self.native_pages(ctx, cfg!(target_os = "macos"));
            let covered = shown.iter().filter(|(_, _, covered)| *covered).count();
            if shown.len() - covered < on_screen.len() {
                // What covers a page counts as visible for one frame after it goes.
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let ppp = ctx.pixels_per_point();
        let shown: Vec<_> = shown
            .into_iter()
            .map(|(page, rect, covered)| Shown {
                page,
                bounds: to_px(rect, ppp),
                covered,
            })
            .collect();
        let over = Overlays {
            rects: rects_over_pages(ctx)
                .into_iter()
                .map(|rect| to_px(rect, ppp))
                .collect(),
            corner: f64::from(crate::theme::RADIUS_CHIP) * f64::from(ctx.zoom_factor()),
        };
        let keys_in = self.page_with_keys(ctx);
        let Some(host) = self.native_webview.as_mut() else {
            return;
        };
        host.sync(frame, &shown, &over);
        if native && cfg!(target_os = "windows") {
            // Not before they are placed: a capture may start as soon as its page is back.
            let shown: Vec<PageId> = shown.into_iter().map(|shown| shown.page).collect();
            engine.hide_except(&shown);
        }
        host.set_drawn_page_has_keys(!native && keys_in.is_some());
        let wanted = keys_in.filter(|_| native);
        let window_focused = ctx.input(|i| i.focused);
        if let Some(page) = host.sync_focus(wanted.as_ref(), window_focused) {
            self.page_clicked(ctx, &page);
            ctx.request_repaint();
        }
    }

    /// The user clicked into native page `page`: it has the keyboard, and its group comes to the
    /// front.
    pub(super) fn page_clicked(&mut self, ctx: &egui::Context, page: &PageId) {
        let Some(at) = self.browser_tabs.tab_of(page).cloned() else {
            return;
        };
        ctx.memory_mut(|memory| memory.request_focus(page_widget(&at)));
        if self.browser_tab_in_front() != Some(at.1) {
            self.focus_group_of(at.1);
        }
    }

    /// Adds the keys oxi kept from a native page to the frame's `input`, as if its own window had
    /// got them. Called from `raw_input_hook`.
    pub(crate) fn take_keys_kept_from_page(&mut self, input: &mut egui::RawInput) {
        let Some(host) = &self.native_webview else {
            return;
        };
        for event in host.take_kept_keys() {
            if let egui::Event::Key { modifiers, .. } = &event {
                // The handlers read the frame's modifiers, which only oxi's window keeps up.
                input.modifiers = *modifiers;
            }
            input.events.push(event);
        }
    }
}

pub(super) fn minimized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().minimized.unwrap_or(false))
}

fn is_toast(layer: egui::LayerId) -> bool {
    layer.id == egui::Id::new("oxi_global_toast_area")
}

fn floats(layer: egui::LayerId) -> bool {
    matches!(layer.order, egui::Order::Middle | egui::Order::Foreground)
}

/// Where oxi has drawn something over its panels in this frame: menus, floating windows, tooltips
/// and the toast.
pub(super) fn rects_over_pages(ctx: &egui::Context) -> Vec<egui::Rect> {
    let mut layers = ctx.memory(|memory| memory.areas().visible_layer_ids());
    layers.retain(|layer| layer.order == egui::Order::Tooltip || floats(*layer));
    // Those of the last frame are among them, and would leave a hole with nothing in it.
    ctx.graphics(|graphics| {
        layers.retain(|layer| {
            graphics
                .get(*layer)
                .is_some_and(|shapes| !shapes.is_empty())
        });
    });
    let mut rects: Vec<_> = ctx.memory(|memory| {
        let rect = |layer: egui::LayerId| memory.area_rect(layer.id);
        layers.into_iter().filter_map(rect).collect()
    });
    rects.sort_by(|a, b| {
        a.min
            .y
            .total_cmp(&b.min.y)
            .then(a.min.x.total_cmp(&b.min.x))
    });
    rects
}

/// Where menus, dialogs and floating windows are: what covers a page. Tooltips and the toast come
/// and go by themselves and take no clicks.
fn floating_rects(ctx: &egui::Context) -> Vec<egui::Rect> {
    ctx.memory(|memory| {
        memory
            .areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|layer| floats(*layer) && !is_toast(*layer))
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
