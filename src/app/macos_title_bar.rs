//! Keeps drags that start in the title-bar band for oxi on macOS.
//!
//! The window has a full-size content view under a transparent title bar, so the tab strip and
//! other widgets sit in AppKit's title-bar area. There AppKit moves the window on any drag that
//! starts over a view whose `mouseDownCanMoveWindow` is YES, which `NSView` answers for every
//! non-opaque view, winit's included, before oxi sees the drag. Answering NO hands those drags
//! to oxi: tabs drag themselves, and `window_chrome::title_bar_drag_strip` moves the window from
//! empty band space only.

#![cfg(target_os = "macos")]

use std::sync::atomic::{AtomicBool, Ordering};

use objc2::ffi::{class_addMethod, object_getClass};
use objc2::runtime::{Bool, Imp, Sel};
use objc2::sel;
use objc2_app_kit::NSView;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Makes `frame`'s view refuse AppKit's title-bar window drag, once.
pub(crate) fn keep_title_bar_drags(frame: &eframe::Frame) {
    if INSTALLED.load(Ordering::Acquire) {
        return;
    }
    let Ok(handle) = frame.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    INSTALLED.store(true, Ordering::Release);
    // SAFETY: called on the main thread with the live `NSView` winit made for the window.
    // `mouse_down_can_move_window` matches the `B@:` signature it is added under; the class
    // (winit's view) does not implement the selector itself, so adding it overrides `NSView`'s.
    unsafe {
        let class = object_getClass(appkit.ns_view.as_ptr().cast());
        if class.is_null() {
            return;
        }
        let imp: Imp = std::mem::transmute(
            mouse_down_can_move_window as extern "C-unwind" fn(&NSView, Sel) -> Bool,
        );
        class_addMethod(
            class.cast_mut(),
            sel!(mouseDownCanMoveWindow),
            imp,
            c"B@:".as_ptr(),
        );
    }
}

extern "C-unwind" fn mouse_down_can_move_window(_this: &NSView, _cmd: Sel) -> Bool {
    Bool::NO
}
