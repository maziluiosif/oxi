//! The part of the window a page has to itself on macOS.
//!
//! WebKit docks a page's inspector (DevTools) in the view the page is in, along that view's whole
//! side, and gives the page what is left. In oxi's own view that is the whole window. So each page
//! is in a view of its own, at its tab's place, and the inspector stays inside the tab.

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use wry::{WebView, WebViewExtMacOS as _};

/// A view with one page in it, and the page's inspector while that is docked.
pub(crate) struct Slot {
    view: Retained<NSView>,
}

impl Slot {
    /// Moves `webview` from the view it was made in to a hidden slot there, at `bounds` (physical
    /// pixels from the top left). From then on the slot is placed, shown and hidden instead.
    pub(crate) fn around(webview: &WebView, bounds: (i32, i32, u32, u32)) -> Option<Self> {
        let main = MainThreadMarker::new()?;
        let page = webview.webview();
        // SAFETY: on the main thread, where views are.
        let parent = unsafe { page.superview() }?;
        let slot = Self {
            view: NSView::new(main),
        };
        slot.view.setHidden(true);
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
    pub(crate) fn place(&self, (x, y, width, height): (i32, i32, u32, u32)) {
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
