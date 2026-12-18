//! Native macOS drag-and-drop bridge for Oxi's root `NSView`.
//!
//! `winit` 0.30 registers only the legacy `NSFilenamesPboardType` on `NSWindow` and reads it via
//! `propertyListForType:`, which misses modern macOS drags carrying `public.file-url`
//! (`NSPasteboardTypeFileURL`), file-reference URLs (`file:///.file/id=...`), screenshot preview
//! thumbnails, and raw image drags (`public.png`, `public.tiff`) from browsers, Preview, Photos,
//! or capture tools.
//!
//! Installing `NSDraggingDestination` directly on `WinitView` (the window's `contentView`, which
//! does not implement `NSDraggingDestination` itself) captures all file URLs and raw images cleanly
//! alongside the exact window drop position, while leaving child `WKWebView` subviews free to handle
//! drags over the Browser panel.

#![cfg(target_os = "macos")]

use std::ffi::{CStr, c_char};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use eframe::egui;
use objc2::ffi::{class_addMethod, object_getClass};
use objc2::runtime::{AnyObject, Bool, Imp, ProtocolObject, Sel};
use objc2::{AnyThread, ClassType, sel};
#[allow(deprecated)]
use objc2_app_kit::NSFilenamesPboardType;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSDragOperation, NSDraggingInfo, NSImage,
    NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeTIFF, NSView,
};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString, NSURL};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// One dropped payload captured by AppKit.
#[derive(Debug, Clone)]
pub(crate) struct NativeDrop {
    pub paths: Vec<PathBuf>,
    /// Raw image bytes when the drag carried image data without a backing file URL.
    pub raw_images: Vec<(String, Vec<u8>)>,
    /// Drop location in top-left AppKit logical window points (divide by `ctx.zoom_factor()` for
    /// egui coordinates).
    pub window_pos: egui::Pos2,
}

/// Active drag hover state over Oxi's window.
#[derive(Debug, Clone)]
pub(crate) struct NativeDragHover {
    /// Cursor position in top-left AppKit logical window points.
    pub window_pos: egui::Pos2,
    pub item_count: usize,
}

#[derive(Default)]
struct DndState {
    ctx: Option<egui::Context>,
    hover: Option<NativeDragHover>,
    drops: Vec<NativeDrop>,
}

fn state() -> &'static Mutex<DndState> {
    static STATE: OnceLock<Mutex<DndState>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

static METHODS_INSTALLED: AtomicBool = AtomicBool::new(false);
static REGISTERED_VIEW: AtomicUsize = AtomicUsize::new(0);

/// Attach the native macOS `NSDraggingDestination` handler to `frame`'s `NSView` once.
pub(crate) fn install_for_frame(ctx: &egui::Context, frame: &eframe::Frame) {
    if let Ok(mut guard) = state().lock()
        && guard.ctx.is_none()
    {
        guard.ctx = Some(ctx.clone());
    }

    let Ok(handle) = frame.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    let view_ptr = appkit.ns_view.as_ptr();
    let view_addr = view_ptr as usize;
    if REGISTERED_VIEW.load(Ordering::Relaxed) == view_addr {
        return;
    }

    // SAFETY: Called on the main GUI thread with a live `NSView` owned by winit's `NSWindow`.
    unsafe {
        if !METHODS_INSTALLED.swap(true, Ordering::AcqRel) {
            let cls = object_getClass(view_ptr.cast());
            if !cls.is_null() {
                let cls_mut = cls.cast_mut();
                add_method(
                    cls_mut,
                    sel!(draggingEntered:),
                    dragging_entered as *const () as usize,
                    c"Q@:@",
                );
                add_method(
                    cls_mut,
                    sel!(draggingUpdated:),
                    dragging_updated as *const () as usize,
                    c"Q@:@",
                );
                add_method(
                    cls_mut,
                    sel!(prepareForDragOperation:),
                    prepare_for_drag_operation as *const () as usize,
                    c"B@:@",
                );
                add_method(
                    cls_mut,
                    sel!(performDragOperation:),
                    perform_drag_operation as *const () as usize,
                    c"B@:@",
                );
                add_method(
                    cls_mut,
                    sel!(draggingExited:),
                    dragging_exited as *const () as usize,
                    c"v@:@",
                );
                add_method(
                    cls_mut,
                    sel!(concludeDragOperation:),
                    conclude_drag_operation as *const () as usize,
                    c"v@:@",
                );
            }
        }

        let ns_view: &NSView = &*view_ptr.cast::<NSView>();
        #[allow(deprecated)]
        let types = NSArray::from_slice(&[
            NSPasteboardTypeFileURL,
            NSFilenamesPboardType,
            NSPasteboardTypePNG,
            NSPasteboardTypeTIFF,
        ]);
        ns_view.registerForDraggedTypes(&types);
        REGISTERED_VIEW.store(view_addr, Ordering::Release);
    }
}

/// Take all native drops queued since the previous frame.
pub(crate) fn take_drops() -> Vec<NativeDrop> {
    state()
        .lock()
        .map(|mut g| std::mem::take(&mut g.drops))
        .unwrap_or_default()
}

/// Current active drag-hover state over the window, if any.
pub(crate) fn current_hover() -> Option<NativeDragHover> {
    state().lock().ok().and_then(|g| g.hover.clone())
}

/// Decode any macOS-supported image format (HEIC, HEIF, TIFF, WebP, etc.) into PNG bytes using
/// AppKit's `NSImage` + `NSBitmapImageRep`.
pub(crate) fn decode_image_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let data = NSData::with_bytes(bytes);
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    let tiff = image.TIFFRepresentation()?;
    tiff_to_png(&tiff)
}

fn tiff_to_png(tiff: &NSData) -> Option<Vec<u8>> {
    let rep = NSBitmapImageRep::imageRepWithData(tiff)?;
    let props = NSDictionary::new();
    // SAFETY: `props` is a valid empty NSDictionary; `PNG` requires no properties.
    let png_data =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
    Some(png_data.to_vec())
}

unsafe fn add_method(
    cls: *mut objc2::runtime::AnyClass,
    selector: Sel,
    func_ptr: usize,
    types: &CStr,
) {
    // SAFETY: `func_ptr` is a valid `extern "C-unwind"` function pointer matching `types`.
    let imp: Imp = unsafe { std::mem::transmute(func_ptr) };
    let _ = unsafe { class_addMethod(cls, selector, imp, types.as_ptr().cast::<c_char>()) };
}

fn drag_window_pos(this: &NSView, drag_info: &ProtocolObject<dyn NSDraggingInfo>) -> egui::Pos2 {
    let loc = drag_info.draggingLocation();
    let pt = this.convertPoint_fromView(loc, None);
    let bounds = this.bounds();
    let y = if this.isFlipped() {
        pt.y as f32
    } else {
        (bounds.size.height - pt.y) as f32
    };
    egui::pos2(pt.x as f32, y)
}

unsafe fn collect_paths(pb: &NSPasteboard) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    // SAFETY: `NSURL` implements `NSPasteboardReading`; `readObjectsForClasses:options:` handles
    // both modern `public.file-url` items (including file reference URLs) and legacy Finder drags.
    unsafe {
        let url_classes = NSArray::from_slice(&[NSURL::class()]);
        if let Some(items) = pb.readObjectsForClasses_options(&url_classes, None) {
            for item in items.iter() {
                if let Some(url) = item.downcast_ref::<NSURL>() {
                    if !url.isFileURL() {
                        continue;
                    }
                    if let Some(path) = url.filePathURL().and_then(|u| u.path()) {
                        let s = CStr::from_ptr(path.UTF8String()).to_string_lossy();
                        if !s.is_empty() {
                            paths.push(PathBuf::from(s.into_owned()));
                        }
                    }
                }
            }
        }
        if !paths.is_empty() {
            return paths;
        }
        #[allow(deprecated)]
        {
            let types = NSArray::from_slice(&[NSFilenamesPboardType]);
            if pb.availableTypeFromArray(&types).is_some()
                && let Some(plist) = pb.propertyListForType(NSFilenamesPboardType)
                && let Ok(arr) = plist.downcast::<NSArray<AnyObject>>()
            {
                for item in arr.iter() {
                    if let Some(s) = item.downcast_ref::<NSString>() {
                        let text = CStr::from_ptr(s.UTF8String()).to_string_lossy();
                        if !text.is_empty() {
                            paths.push(PathBuf::from(text.into_owned()));
                        }
                    }
                }
            }
        }
    }
    paths
}

unsafe fn has_image_data(pb: &NSPasteboard) -> bool {
    // SAFETY: Pasteboard type constants are valid AppKit strings.
    let types = unsafe { NSArray::from_slice(&[NSPasteboardTypePNG, NSPasteboardTypeTIFF]) };
    pb.availableTypeFromArray(&types).is_some()
}

unsafe fn collect_raw_images(pb: &NSPasteboard) -> Vec<(String, Vec<u8>)> {
    // SAFETY: Pasteboard type constants are valid AppKit strings.
    unsafe {
        if let Some(png) = pb.dataForType(NSPasteboardTypePNG) {
            return vec![("dropped-image.png".to_string(), png.to_vec())];
        }
        if let Some(tiff) = pb.dataForType(NSPasteboardTypeTIFF)
            && let Some(png_bytes) = tiff_to_png(&tiff)
        {
            return vec![("dropped-image.png".to_string(), png_bytes)];
        }
    }
    Vec::new()
}

fn request_repaint() {
    if let Ok(guard) = state().lock()
        && let Some(ctx) = &guard.ctx
    {
        ctx.request_repaint();
    }
}

extern "C-unwind" fn dragging_entered(
    this: &NSView,
    _cmd: Sel,
    drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> NSDragOperation {
    let pb = drag_info.draggingPasteboard();
    // SAFETY: `pb` is a valid NSPasteboard owned by the dragging session.
    let paths = unsafe { collect_paths(&pb) };
    let count = if !paths.is_empty() {
        paths.len()
    } else if unsafe { has_image_data(&pb) } {
        1
    } else {
        0
    };
    if count == 0 {
        return NSDragOperation::None;
    }
    let window_pos = drag_window_pos(this, drag_info);
    if let Ok(mut guard) = state().lock() {
        guard.hover = Some(NativeDragHover {
            window_pos,
            item_count: count,
        });
    }
    request_repaint();
    NSDragOperation::Copy
}

extern "C-unwind" fn dragging_updated(
    this: &NSView,
    _cmd: Sel,
    drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> NSDragOperation {
    let window_pos = drag_window_pos(this, drag_info);
    let active = if let Ok(mut guard) = state().lock() {
        if let Some(hover) = &mut guard.hover {
            hover.window_pos = window_pos;
            true
        } else {
            false
        }
    } else {
        false
    };
    if active {
        request_repaint();
        NSDragOperation::Copy
    } else {
        dragging_entered(this, _cmd, drag_info)
    }
}

extern "C-unwind" fn prepare_for_drag_operation(
    _this: &NSView,
    _cmd: Sel,
    _drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> Bool {
    Bool::YES
}

extern "C-unwind" fn perform_drag_operation(
    this: &NSView,
    _cmd: Sel,
    drag_info: &ProtocolObject<dyn NSDraggingInfo>,
) -> Bool {
    let pb = drag_info.draggingPasteboard();
    let window_pos = drag_window_pos(this, drag_info);
    // SAFETY: `pb` is a valid NSPasteboard owned by the dragging session.
    let paths = unsafe { collect_paths(&pb) };
    let raw_images = if paths.is_empty() {
        unsafe { collect_raw_images(&pb) }
    } else {
        Vec::new()
    };
    if paths.is_empty() && raw_images.is_empty() {
        if let Ok(mut guard) = state().lock() {
            guard.hover = None;
        }
        request_repaint();
        return Bool::NO;
    }
    if let Ok(mut guard) = state().lock() {
        guard.hover = None;
        guard.drops.push(NativeDrop {
            paths,
            raw_images,
            window_pos,
        });
    }
    request_repaint();
    Bool::YES
}

extern "C-unwind" fn dragging_exited(
    _this: &NSView,
    _cmd: Sel,
    _drag_info: Option<&ProtocolObject<dyn NSDraggingInfo>>,
) {
    if let Ok(mut guard) = state().lock() {
        guard.hover = None;
    }
    request_repaint();
}

extern "C-unwind" fn conclude_drag_operation(
    _this: &NSView,
    _cmd: Sel,
    _drag_info: Option<&ProtocolObject<dyn NSDraggingInfo>>,
) {
    if let Ok(mut guard) = state().lock() {
        guard.hover = None;
    }
    request_repaint();
}
