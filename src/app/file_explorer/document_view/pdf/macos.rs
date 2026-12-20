use super::*;
use std::ffi::c_void;
use std::sync::Weak;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGAffineTransform {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    tx: f64,
    ty: f64,
}

const K_CG_PDF_MEDIA_BOX: i32 = 0;
const K_CG_PDF_CROP_BOX: i32 = 1;
const K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;
const K_CG_INTERPOLATION_HIGH: i32 = 3;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGDataProviderCreateWithCFData(data: *const c_void) -> *const c_void;
    fn CGDataProviderRelease(provider: *const c_void);
    fn CGPDFDocumentCreateWithProvider(provider: *const c_void) -> *const c_void;
    fn CGPDFDocumentRelease(doc: *const c_void);
    fn CGPDFDocumentGetNumberOfPages(doc: *const c_void) -> usize;
    fn CGPDFDocumentGetPage(doc: *const c_void, page_number: usize) -> *const c_void;
    fn CGPDFPageGetBoxRect(page: *const c_void, box_type: i32) -> CGRect;
    fn CGPDFPageGetRotationAngle(page: *const c_void) -> i32;
    fn CGPDFPageGetDrawingTransform(
        page: *const c_void,
        box_type: i32,
        rect: CGRect,
        rotate: i32,
        preserve_aspect_ratio: bool,
    ) -> CGAffineTransform;
    fn CGColorSpaceCreateDeviceRGB() -> *const c_void;
    fn CGColorSpaceRelease(space: *const c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: *const c_void,
        bitmap_info: u32,
    ) -> *const c_void;
    fn CGContextRelease(context: *const c_void);
    fn CGContextSetRGBFillColor(context: *const c_void, r: f64, g: f64, b: f64, a: f64);
    fn CGContextFillRect(context: *const c_void, rect: CGRect);
    fn CGContextConcatCTM(context: *const c_void, transform: CGAffineTransform);
    fn CGContextSetInterpolationQuality(context: *const c_void, quality: i32);
    fn CGContextDrawPDFPage(context: *const c_void, page: *const c_void);
}

// The document and color space stay on their creating worker thread.
pub(super) struct Renderer {
    doc: *const c_void,
    color_space: *const c_void,
}
impl Drop for Renderer {
    fn drop(&mut self) {
        // SAFETY: both owned Create references outlive all borrowed page pointers.
        unsafe {
            CGColorSpaceRelease(self.color_space);
            CGPDFDocumentRelease(self.doc);
        }
    }
}
impl Renderer {
    pub(super) fn open(
        _path: &Path,
        bytes: &[u8],
        alive: &Weak<()>,
    ) -> Result<(Self, Vec<Vec2>), String> {
        // SAFETY: CoreGraphics/CoreFoundation pointers are checked for null and released before return.
        unsafe {
            let cf_data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
            if cf_data.is_null() {
                return Err("Could not allocate PDF buffer.".to_string());
            }
            let provider = CGDataProviderCreateWithCFData(cf_data);
            CFRelease(cf_data);
            if provider.is_null() {
                return Err("Could not open PDF data provider.".to_string());
            }
            let doc = CGPDFDocumentCreateWithProvider(provider);
            CGDataProviderRelease(provider);
            if doc.is_null() {
                return Err("This file is not a valid PDF document.".to_string());
            }

            let total_pages = CGPDFDocumentGetNumberOfPages(doc);
            if total_pages == 0 {
                CGPDFDocumentRelease(doc);
                return Err("This PDF has no pages.".to_string());
            }

            let color_space = CGColorSpaceCreateDeviceRGB();
            if color_space.is_null() {
                CGPDFDocumentRelease(doc);
                return Err("Could not create RGB color space.".to_string());
            }

            let renderer = Self { doc, color_space };
            let mut sizes = Vec::new();
            for n in 1..=total_pages {
                if alive.strong_count() == 0 {
                    return Err("Tab closed".into());
                }
                // Avoid rasterizing or allocating any bitmap while reading page metadata.
                let size = renderer
                    .page(n)
                    .map_or(egui::vec2(612., 792.), |(_, _, size)| size);
                sizes.push(size);
            }
            Ok((renderer, sizes))
        }
    }

    fn page(&self, number: usize) -> Option<(*const c_void, i32, Vec2)> {
        // SAFETY: pages are borrowed from the live document on this thread.
        unsafe {
            let page = CGPDFDocumentGetPage(self.doc, number);
            if page.is_null() {
                return None;
            }
            let mut box_rect = CGPDFPageGetBoxRect(page, K_CG_PDF_CROP_BOX);
            let mut box_type = K_CG_PDF_CROP_BOX;
            if box_rect.size.width <= 1.0 || box_rect.size.height <= 1.0 {
                box_rect = CGPDFPageGetBoxRect(page, K_CG_PDF_MEDIA_BOX);
                box_type = K_CG_PDF_MEDIA_BOX;
            }
            let rotation = CGPDFPageGetRotationAngle(page).rem_euclid(360);
            let (pt_w, pt_h) = if rotation == 90 || rotation == 270 {
                (box_rect.size.height.max(1.0), box_rect.size.width.max(1.0))
            } else {
                (box_rect.size.width.max(1.0), box_rect.size.height.max(1.0))
            };

            Some((page, box_type, egui::vec2(pt_w as f32, pt_h as f32)))
        }
    }

    pub(super) fn render(&self, request: Request, _alive: &Weak<()>) -> Result<ColorImage, String> {
        let (page, box_type, size) = self.page(request.index + 1).ok_or("Missing PDF page")?;
        let scale = request.side as f32 / size.x.max(size.y);
        let px_w = ((size.x * scale).round() as usize).clamp(1, request.side);
        let px_h = ((size.y * scale).round() as usize).clamp(1, request.side);
        // SAFETY: the bitmap buffer is kept alive and unmodified until CGContextRelease.
        unsafe {
            let mut rgba = vec![255u8; px_w * px_h * 4];

            let cg = CGBitmapContextCreate(
                rgba.as_mut_ptr().cast(),
                px_w,
                px_h,
                8,
                px_w * 4,
                self.color_space,
                K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
            );
            if cg.is_null() {
                return Err("Could not create PDF bitmap".into());
            }

            let dst_rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: px_w as f64,
                    height: px_h as f64,
                },
            };
            CGContextSetRGBFillColor(cg, 1.0, 1.0, 1.0, 1.0);
            CGContextFillRect(cg, dst_rect);
            CGContextSetInterpolationQuality(cg, K_CG_INTERPOLATION_HIGH);
            let transform = CGPDFPageGetDrawingTransform(page, box_type, dst_rect, 0, true);
            CGContextConcatCTM(cg, transform);
            CGContextDrawPDFPage(cg, page);
            CGContextRelease(cg);

            Ok(ColorImage::from_rgba_unmultiplied([px_w, px_h], &rgba))
        }
    }
}
