//! The part of the window a page has to itself on macOS.
//!
//! WebKit docks a page's inspector (DevTools) in the view the page is in, along that view's whole
//! side, and gives the page what is left. In oxi's own view that is the whole window. So each page
//! is in a view of its own, at its tab's place, and the inspector stays inside the tab.

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use objc2_core_graphics::CGMutablePath;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::{CAShapeLayer, kCAFillRuleEvenOdd};
use wry::{WebView, WebViewExtMacOS as _};

/// Physical pixels from the top left of oxi's view: x, y, width, height.
type Bounds = (i32, i32, u32, u32);

/// A view with one page in it, and the page's inspector while that is docked.
pub(crate) struct Slot {
    view: Retained<NSView>,
}

impl Slot {
    /// Moves `webview` from the view it was made in to a hidden slot there, at `bounds`. From then on the slot is placed, shown and hidden instead.
    pub(crate) fn around(webview: &WebView, bounds: Bounds) -> Option<Self> {
        let main = MainThreadMarker::new()?;
        let page = webview.webview();
        // SAFETY: on the main thread, where views are.
        let parent = unsafe { page.superview() }?;
        let slot = Self {
            view: NSView::new(main),
        };
        slot.view.setHidden(true);
        slot.view.setWantsLayer(true);
        parent.addSubview(&slot.view);
        slot.place(bounds);
        slot.view.addSubview(&page);
        page.setFrame(slot.view.bounds());
        page.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        page.setHidden(false);
        Some(slot)
    }

    /// Moves the slot. The page and its inspector share the new size between them.
    pub(crate) fn place(&self, (x, y, width, height): Bounds) {
        let (Some(window), Some(parent)) = (self.view.window(), self.parent()) else {
            return;
        };
        let scale = window.backingScaleFactor();
        let size = NSSize::new(f64::from(width) / scale, f64::from(height) / scale);
        let top = f64::from(y) / scale;
        let y = if parent.isFlipped() {
            top
        } else {
            parent.bounds().size.height - top - size.height
        };
        self.view
            .setFrame(NSRect::new(NSPoint::new(f64::from(x) / scale, y), size));
    }

    /// Leaves `holes` out of a slot at `place`, so what oxi draws there shows through. Only for
    /// what takes no clicks: they still go to the page.
    pub(crate) fn cut(&self, place: Bounds, holes: &[Bounds], corner: f64) {
        let (Some(window), Some(layer)) = (self.view.window(), self.view.layer()) else {
            return;
        };
        if holes.is_empty() {
            // SAFETY: no mask at all is always valid.
            unsafe { layer.setMask(None) };
            return;
        }
        let scale = window.backingScaleFactor();
        let all = self.view.bounds();
        let path = CGMutablePath::new();
        // SAFETY: a null transform means none, and the path is this function's own.
        unsafe { CGMutablePath::add_rect(Some(&path), std::ptr::null(), all) };
        for &(x, y, width, height) in holes {
            let size = NSSize::new(f64::from(width) / scale, f64::from(height) / scale);
            let left = f64::from(x - place.0) / scale;
            let top = f64::from(y - place.1) / scale;
            // The slot's own coordinates go up from the bottom.
            let origin = NSPoint::new(left, all.size.height - top - size.height);
            let corner = corner.min(size.width / 2.0).min(size.height / 2.0);
            let hole = NSRect::new(origin, size);
            // SAFETY: as above, and the corners are no larger than half the hole.
            unsafe {
                CGMutablePath::add_rounded_rect(
                    Some(&path),
                    std::ptr::null(),
                    hole,
                    corner,
                    corner,
                );
            }
        }
        let mask = CAShapeLayer::new();
        mask.setFrame(all);
        mask.setPath(Some(&path));
        // SAFETY: a constant of the system's, and a mask that is in no other layer.
        unsafe {
            mask.setFillRule(kCAFillRuleEvenOdd);
            layer.setMask(Some(&mask));
        }
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        self.view.setHidden(!visible);
    }

    /// Whether the page or its docked inspector has the keyboard.
    pub(crate) fn has_keys(&self) -> bool {
        self.view
            .window()
            .and_then(|window| window.firstResponder())
            .and_then(|responder| responder.downcast::<NSView>().ok())
            .is_some_and(|responder| responder.isDescendantOf(&self.view))
    }

    /// Oxi's own view.
    pub(crate) fn parent(&self) -> Option<Retained<NSView>> {
        // SAFETY: a slot is only made on the main thread, and can't leave it.
        unsafe { self.view.superview() }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.view.removeFromSuperview();
    }
}
