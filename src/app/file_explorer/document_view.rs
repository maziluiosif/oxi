//! Built-in viewers for PDFs, rich documents (Word/ODT/RTF/EPUB), spreadsheets (Excel/ODS),
//! and presentations (PowerPoint/ODP) inside Oxi editor tabs.
//!
//! All file parsing and page rasterization run on background worker threads so opening large
//! PDFs or Office files never blocks the UI thread. On macOS, PDFs render page-by-page through
//! CoreGraphics (`CGPDFDocument`), giving crisp Preview-quality output with zoom, continuous
//! scrolling, and a toggleable searchable text view. On Linux and Windows, `pdftoppm` / `mutool`
//! render pages when available, falling back automatically to the extracted text view.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, Frame, Image, Layout, Margin, Rect, RichText,
    ScrollArea, Stroke, TextureHandle, TextureOptions, Ui, UiBuilder, Vec2,
};

use crate::documents::{SheetData, SlideData};
use crate::theme::*;
use crate::ui::chrome::mini_button_icon_enabled;

use super::media_view::{external_actions, file_size_label, file_uri, ql_preview_for};

/// Cap initial auto-rendered PDF pages so a 500-page book stays fast and bounded in memory.
const INITIAL_PDF_PAGE_LIMIT: usize = 60;
const PDF_MIN_ZOOM: f32 = 0.25;
const PDF_MAX_ZOOM: f32 = 4.0;
const DOC_COLUMN_MAX_W: f32 = 820.0;
const MAX_GRID_ROWS: usize = 2_000;
const MAX_GRID_COLS: usize = 64;

#[derive(Clone, Hash, PartialEq, Eq)]
struct CacheKey {
    path: PathBuf,
    modified: Option<SystemTime>,
}

// ---------------------------------------------------------------------------
// PDF viewer
// ---------------------------------------------------------------------------

struct RenderedPage {
    /// 1-based page number.
    number: usize,
    /// Natural page size in PDF points (72 DPI).
    points: Vec2,
    image: ColorImage,
}

struct PdfEntry {
    loading: bool,
    total_pages: usize,
    rendered_limit: usize,
    pages: Vec<RenderedPage>,
    extracted_text: Option<String>,
    error: Option<String>,
}

impl Default for PdfEntry {
    fn default() -> Self {
        Self {
            loading: true,
            total_pages: 0,
            rendered_limit: INITIAL_PDF_PAGE_LIMIT,
            pages: Vec::new(),
            extracted_text: None,
            error: None,
        }
    }
}

fn pdf_cache() -> &'static Mutex<HashMap<CacheKey, Arc<Mutex<PdfEntry>>>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Arc<Mutex<PdfEntry>>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

#[derive(Clone, Default)]
struct PdfViewState {
    zoom: Option<f32>,
    text_mode: bool,
    search: String,
    jump_to_page: Option<usize>,
    current_page: usize,
    textures: HashMap<usize, TextureHandle>,
}

pub(super) fn forget_document_cache(path: &Path) {
    if let Ok(mut cache) = pdf_cache().lock() {
        cache.retain(|k, _| k.path != path);
    }
    if let Ok(mut cache) = doc_cache().lock() {
        cache.retain(|k, _| k.path != path);
    }
    if let Ok(mut cache) = sheet_cache().lock() {
        cache.retain(|k, _| k.path != path);
    }
    if let Ok(mut cache) = slide_cache().lock() {
        cache.retain(|k, _| k.path != path);
    }
}

fn pdf_entry_for(
    ctx: &egui::Context,
    path: &Path,
    modified: Option<SystemTime>,
) -> Arc<Mutex<PdfEntry>> {
    let key = CacheKey {
        path: path.to_path_buf(),
        modified,
    };
    let mut cache = pdf_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = cache.get(&key) {
        return Arc::clone(existing);
    }
    let entry = Arc::new(Mutex::new(PdfEntry::default()));
    cache.insert(key, Arc::clone(&entry));
    drop(cache);

    spawn_pdf_worker(
        ctx.clone(),
        path.to_path_buf(),
        Arc::clone(&entry),
        1,
        INITIAL_PDF_PAGE_LIMIT,
    );
    entry
}

fn spawn_pdf_worker(
    ctx: egui::Context,
    path: PathBuf,
    entry: Arc<Mutex<PdfEntry>>,
    start_page: usize,
    end_page_limit: usize,
) {
    std::thread::spawn(move || {
        let bytes = match crate::vfs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                if let Ok(mut g) = entry.lock() {
                    g.loading = false;
                    g.error = Some(format!("Could not read PDF: {e}"));
                }
                ctx.request_repaint();
                return;
            }
        };

        // Extract text once on initial load so the "Text" mode & Copy button are ready.
        if start_page == 1 {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "document.pdf".to_string());
            let extracted = crate::documents::extract_text(&name, &bytes);
            if let Ok(mut g) = entry.lock() {
                g.extracted_text = extracted;
            }
            ctx.request_repaint();
        }

        let render_result =
            render_pdf_pages(&ctx, &path, &bytes, &entry, start_page, end_page_limit);
        if let Ok(mut g) = entry.lock() {
            g.loading = false;
            if let Err(err) = render_result
                && g.pages.is_empty()
                && g.extracted_text.is_none()
            {
                g.error = Some(err);
            }
        }
        ctx.request_repaint();
    });
}

#[cfg(target_os = "macos")]
fn render_pdf_pages(
    ctx: &egui::Context,
    _path: &Path,
    bytes: &[u8],
    entry: &Arc<Mutex<PdfEntry>>,
    start_page: usize,
    end_page_limit: usize,
) -> Result<(), String> {
    macos_pdf::render_pages(ctx, bytes, entry, start_page, end_page_limit)
}

#[cfg(not(target_os = "macos"))]
fn render_pdf_pages(
    ctx: &egui::Context,
    path: &Path,
    bytes: &[u8],
    entry: &Arc<Mutex<PdfEntry>>,
    start_page: usize,
    end_page_limit: usize,
) -> Result<(), String> {
    cli_pdf::render_pages(ctx, path, bytes, entry, start_page, end_page_limit)
}

pub(super) fn pdf_view(ui: &mut Ui, path: &Path, modified: Option<SystemTime>) {
    let ctx = ui.ctx().clone();
    let entry = pdf_entry_for(&ctx, path, modified);
    let state_id = egui::Id::new(("oxi_pdf_view_state", path, modified));
    let mut state: PdfViewState = ctx
        .data(|d| d.get_temp::<Arc<Mutex<PdfViewState>>>(state_id))
        .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .unwrap_or_default();

    let (loading, total_pages, rendered_count, rendered_limit, has_text, extracted_text, error) = {
        let g = entry.lock().unwrap_or_else(|e| e.into_inner());
        (
            g.loading,
            g.total_pages,
            g.pages.len(),
            g.rendered_limit,
            g.extracted_text.is_some(),
            g.extracted_text.clone(),
            g.error.clone(),
        )
    };

    // Upload newly rendered pages as GPU textures (at most a few per frame to stay silky smooth).
    {
        let g = entry.lock().unwrap_or_else(|e| e.into_inner());
        let mut uploaded = 0;
        for page in &g.pages {
            if let std::collections::hash_map::Entry::Vacant(slot) =
                state.textures.entry(page.number)
            {
                let tex = ctx.load_texture(
                    format!("pdf_{}_p{}", path.display(), page.number),
                    page.image.clone(),
                    TextureOptions::LINEAR,
                );
                slot.insert(tex);
                uploaded += 1;
                if uploaded >= 4 {
                    ctx.request_repaint();
                    break;
                }
            }
        }
    }

    // If rasterization wasn't available (e.g. Linux without pdftoppm) but text extracted, default
    // to text mode automatically so the user sees content right away.
    if !loading && rendered_count == 0 && has_text {
        state.text_mode = true;
    }

    let toolbar_h = 34.0;
    let full = ui.available_rect_before_wrap();
    let toolbar_rect = Rect::from_min_size(full.min, egui::vec2(full.width(), toolbar_h));
    let body_rect = Rect::from_min_max(egui::pos2(full.left(), toolbar_rect.bottom()), full.max);

    // Toolbar
    let mut toolbar = ui.new_child(
        UiBuilder::new()
            .max_rect(toolbar_rect.shrink2(egui::vec2(10.0, 4.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let size_label = file_size_label(path);
    let pages_info = if total_pages > 0 {
        format!(
            "PDF · {} {} · {}",
            total_pages,
            if total_pages == 1 { "page" } else { "pages" },
            size_label
        )
    } else if loading {
        format!("PDF · Loading… · {size_label}")
    } else {
        format!("PDF · {size_label}")
    };
    toolbar.label(
        RichText::new(pages_info)
            .size(FS_SMALL)
            .color(c_text_muted()),
    );

    if rendered_count > 0 && has_text {
        toolbar.add_space(10.0);
        if mini_button_icon_enabled(&mut toolbar, "", "Pages", state.text_mode).clicked() {
            state.text_mode = false;
        }
        toolbar.add_space(2.0);
        if mini_button_icon_enabled(&mut toolbar, "", "Text", !state.text_mode).clicked() {
            state.text_mode = true;
        }
    }

    let mut load_more_requested = false;
    toolbar.with_layout(Layout::right_to_left(Align::Center), |ui| {
        external_actions(ui, path);
        ui.add_space(8.0);
        if state.text_mode {
            if let Some(ref text) = extracted_text
                && mini_button_icon_enabled(ui, ICON_COPY, "Copy text", true).clicked()
            {
                ui.ctx().copy_text(text.clone());
                crate::ui::chrome::show_toast(ui.ctx(), "Copied PDF text");
            }
        } else if rendered_count > 0 {
            let cur_zoom = state.zoom.unwrap_or(1.0);
            if mini_button_icon_enabled(ui, "", "+", cur_zoom < PDF_MAX_ZOOM).clicked() {
                state.zoom = Some((cur_zoom * 1.2).min(PDF_MAX_ZOOM));
            }
            let zoom_label = match state.zoom {
                Some(z) => format!("{:.0}%", z * 100.0),
                None => "Fit".to_string(),
            };
            ui.label(RichText::new(zoom_label).size(FS_SMALL).color(c_text()));
            if mini_button_icon_enabled(ui, "", "−", cur_zoom > PDF_MIN_ZOOM).clicked() {
                state.zoom = Some((cur_zoom / 1.2).max(PDF_MIN_ZOOM));
            }
            if mini_button_icon_enabled(ui, "", "Fit", state.zoom.is_some()).clicked() {
                state.zoom = None;
            }
            if total_pages > 1 {
                ui.add_space(8.0);
                let cur = state.current_page.clamp(1, total_pages);
                if mini_button_icon_enabled(ui, "", "›", cur < rendered_count).clicked() {
                    state.jump_to_page = Some((cur + 1).min(rendered_count));
                }
                ui.label(
                    RichText::new(format!("{cur} / {total_pages}"))
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                );
                if mini_button_icon_enabled(ui, "", "‹", cur > 1).clicked() {
                    state.jump_to_page = Some(cur.saturating_sub(1).max(1));
                }
            }
        }
    });

    ui.painter()
        .rect_filled(body_rect, CornerRadius::ZERO, c_bg_sidebar());
    ui.painter().line_segment(
        [
            egui::pos2(full.left(), toolbar_rect.bottom()),
            egui::pos2(full.right(), toolbar_rect.bottom()),
        ],
        Stroke::new(1.0, c_border()),
    );

    let mut body_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(body_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    body_ui.shrink_clip_rect(body_rect);

    if let Some(err) = error {
        centered_status_card(&mut body_ui, &err, path);
    } else if state.text_mode {
        if let Some(ref text) = extracted_text {
            render_searchable_text_body(&mut body_ui, path, text, &mut state.search, false);
        } else {
            centered_status_card(
                &mut body_ui,
                "No selectable text found in this PDF (it may be a scanned image).",
                path,
            );
        }
    } else if rendered_count == 0 && loading {
        body_ui.centered_and_justified(|ui| {
            crate::theme::spinner(ui, 22.0, c_text_muted());
        });
    } else {
        // Cmd/Ctrl+scroll zoom over PDF viewport.
        if body_ui.rect_contains_pointer(body_rect) {
            let zoom_delta = ctx.input(|i| i.zoom_delta());
            if zoom_delta != 1.0 {
                let cur = state.zoom.unwrap_or(1.0);
                state.zoom = Some((cur * zoom_delta).clamp(PDF_MIN_ZOOM, PDF_MAX_ZOOM));
            }
        }

        let page_metas: Vec<(usize, Vec2)> = {
            let g = entry.lock().unwrap_or_else(|e| e.into_inner());
            g.pages.iter().map(|p| (p.number, p.points)).collect()
        };
        let viewport_w = (body_rect.width() - 48.0).max(200.0);
        let jump_target = state.jump_to_page.take();

        ScrollArea::both()
            .id_salt(("pdf_pages_scroll", path))
            .auto_shrink([false, false])
            .show(&mut body_ui, |ui| {
                ui.add_space(16.0);
                let mut best_page = state.current_page.max(1);
                let mut best_dist = f32::INFINITY;
                let viewport_center_y = body_rect.center().y;

                for (page_num, pts) in &page_metas {
                    let base_w = pts.x.max(100.0);
                    let base_h = pts.y.max(100.0);
                    let aspect = base_h / base_w;
                    let target_w = match state.zoom {
                        None => viewport_w.min(920.0),
                        Some(z) => (base_w * 1.25 * z).max(160.0),
                    };
                    let target_h = target_w * aspect;
                    let row_w = ui.available_width().max(target_w + 32.0);

                    ui.allocate_ui_with_layout(
                        egui::vec2(row_w, target_h + 26.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                            let card = Frame::new()
                                .fill(Color32::WHITE)
                                .stroke(Stroke::new(1.0, c_border()))
                                .corner_radius(CornerRadius::same(4))
                                .shadow(egui::epaint::Shadow {
                                    offset: [0, 3],
                                    blur: 12,
                                    spread: 0,
                                    color: Color32::from_black_alpha(60),
                                })
                                .show(ui, |ui| {
                                    if let Some(tex) = state.textures.get(page_num) {
                                        ui.add(Image::new((
                                            tex.id(),
                                            egui::vec2(target_w, target_h),
                                        )));
                                    } else {
                                        let (r, _) = ui.allocate_exact_size(
                                            egui::vec2(target_w, target_h),
                                            egui::Sense::hover(),
                                        );
                                        crate::theme::paint_spinner(
                                            ui,
                                            Rect::from_center_size(r.center(), Vec2::splat(18.0)),
                                            c_text_muted(),
                                        );
                                    }
                                });

                            let dist = (card.response.rect.center().y - viewport_center_y).abs();
                            if dist < best_dist {
                                best_dist = dist;
                                best_page = *page_num;
                            }
                            if jump_target == Some(*page_num) {
                                card.response.scroll_to_me(Some(Align::TOP));
                                best_page = *page_num;
                            }

                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!("Page {page_num} of {total_pages}"))
                                    .size(FS_TINY)
                                    .color(c_text_faint()),
                            );
                        },
                    );
                    ui.add_space(12.0);
                }

                state.current_page = best_page;

                if loading {
                    ui.vertical_centered(|ui| {
                        ui.add_space(8.0);
                        crate::theme::spinner(ui, 16.0, c_text_muted());
                        ui.add_space(8.0);
                    });
                } else if total_pages > rendered_count && rendered_count >= rendered_limit {
                    ui.vertical_centered(|ui| {
                        ui.add_space(8.0);
                        if mini_button_icon_enabled(
                            ui,
                            "",
                            &format!(
                                "Load next {} pages ({} remaining)",
                                INITIAL_PDF_PAGE_LIMIT.min(total_pages - rendered_count),
                                total_pages - rendered_count
                            ),
                            true,
                        )
                        .clicked()
                        {
                            load_more_requested = true;
                        }
                        ui.add_space(16.0);
                    });
                }
                ui.add_space(16.0);
            });
    }

    if load_more_requested {
        let next_start = rendered_count + 1;
        let next_limit = rendered_count + INITIAL_PDF_PAGE_LIMIT;
        if let Ok(mut g) = entry.lock() {
            g.loading = true;
            g.rendered_limit = next_limit;
        }
        spawn_pdf_worker(
            ctx.clone(),
            path.to_path_buf(),
            Arc::clone(&entry),
            next_start,
            next_limit,
        );
    }

    ctx.data_mut(|d| {
        d.insert_temp(state_id, Arc::new(Mutex::new(state)));
    });
}

// ---------------------------------------------------------------------------
// Rich Document Viewer (Word, ODT, RTF, EPUB, Pages)
// ---------------------------------------------------------------------------

enum DocEntry {
    Loading,
    Markdown(String),
    FallbackPreview(Option<PathBuf>),
    Error(String),
}

fn doc_cache() -> &'static Mutex<HashMap<CacheKey, Arc<Mutex<DocEntry>>>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Arc<Mutex<DocEntry>>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn doc_entry_for(
    ctx: &egui::Context,
    path: &Path,
    modified: Option<SystemTime>,
) -> Arc<Mutex<DocEntry>> {
    let key = CacheKey {
        path: path.to_path_buf(),
        modified,
    };
    let mut cache = doc_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = cache.get(&key) {
        return Arc::clone(existing);
    }
    let entry = Arc::new(Mutex::new(DocEntry::Loading));
    cache.insert(key, Arc::clone(&entry));
    drop(cache);

    let (ctx, path, entry_bg) = (ctx.clone(), path.to_path_buf(), Arc::clone(&entry));
    std::thread::spawn(move || {
        let next = match crate::vfs::read(&path) {
            Ok(bytes) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match crate::documents::extract_rich_markdown(&name, &bytes) {
                    Some(md) => DocEntry::Markdown(md),
                    None => DocEntry::FallbackPreview(ql_preview_for(&path, modified)),
                }
            }
            Err(e) => DocEntry::Error(format!("Could not read document: {e}")),
        };
        if let Ok(mut g) = entry_bg.lock() {
            *g = next;
        }
        ctx.request_repaint();
    });
    entry
}

pub(super) fn document_view(ui: &mut Ui, path: &Path, modified: Option<SystemTime>) {
    let ctx = ui.ctx().clone();
    let entry = doc_entry_for(&ctx, path, modified);
    let search_id = egui::Id::new(("oxi_doc_search", path));
    let mut search: String = ctx.data(|d| d.get_temp(search_id)).unwrap_or_default();

    let toolbar_h = 34.0;
    let full = ui.available_rect_before_wrap();
    let toolbar_rect = Rect::from_min_size(full.min, egui::vec2(full.width(), toolbar_h));
    let body_rect = Rect::from_min_max(egui::pos2(full.left(), toolbar_rect.bottom()), full.max);

    let ext_label = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_uppercase())
        .unwrap_or_else(|| "DOC".to_string());
    let size_label = file_size_label(path);

    let snapshot = {
        let g = entry.lock().unwrap_or_else(|e| e.into_inner());
        match &*g {
            DocEntry::Loading => (true, None, None, None),
            DocEntry::Markdown(md) => (false, Some(md.clone()), None, None),
            DocEntry::FallbackPreview(preview) => (false, None, preview.clone(), None),
            DocEntry::Error(e) => (false, None, None, Some(e.clone())),
        }
    };

    let mut toolbar = ui.new_child(
        UiBuilder::new()
            .max_rect(toolbar_rect.shrink2(egui::vec2(10.0, 4.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    toolbar.label(
        RichText::new(format!("{ext_label} Document · {size_label}"))
            .size(FS_SMALL)
            .color(c_text_muted()),
    );
    toolbar.with_layout(Layout::right_to_left(Align::Center), |ui| {
        external_actions(ui, path);
        if let Some(ref md) = snapshot.1 {
            ui.add_space(6.0);
            if mini_button_icon_enabled(ui, ICON_COPY, "Copy text", true).clicked() {
                ui.ctx().copy_text(md.clone());
                crate::ui::chrome::show_toast(ui.ctx(), "Copied document text");
            }
        }
    });

    ui.painter()
        .rect_filled(body_rect, CornerRadius::ZERO, c_bg_main());
    ui.painter().line_segment(
        [
            egui::pos2(full.left(), toolbar_rect.bottom()),
            egui::pos2(full.right(), toolbar_rect.bottom()),
        ],
        Stroke::new(1.0, c_border()),
    );

    let mut body_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(body_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    body_ui.shrink_clip_rect(body_rect);

    if snapshot.0 {
        body_ui.centered_and_justified(|ui| {
            crate::theme::spinner(ui, 22.0, c_text_muted());
        });
    } else if let Some(err) = snapshot.3 {
        centered_status_card(&mut body_ui, &err, path);
    } else if let Some(md) = snapshot.1 {
        render_searchable_text_body(&mut body_ui, path, &md, &mut search, true);
    } else if let Some(preview_png) = snapshot.2 {
        render_quicklook_fallback(&mut body_ui, &preview_png, path);
    } else {
        centered_status_card(
            &mut body_ui,
            "No extractable text found in this document.",
            path,
        );
    }

    ctx.data_mut(|d| d.insert_temp(search_id, search));
}

// ---------------------------------------------------------------------------
// Spreadsheet Viewer (Excel, ODS)
// ---------------------------------------------------------------------------

enum SheetEntry {
    Loading,
    Ready(Vec<SheetData>),
    FallbackPreview(Option<PathBuf>),
    Error(String),
}

fn sheet_cache() -> &'static Mutex<HashMap<CacheKey, Arc<Mutex<SheetEntry>>>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Arc<Mutex<SheetEntry>>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn sheet_entry_for(
    ctx: &egui::Context,
    path: &Path,
    modified: Option<SystemTime>,
) -> Arc<Mutex<SheetEntry>> {
    let key = CacheKey {
        path: path.to_path_buf(),
        modified,
    };
    let mut cache = sheet_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = cache.get(&key) {
        return Arc::clone(existing);
    }
    let entry = Arc::new(Mutex::new(SheetEntry::Loading));
    cache.insert(key, Arc::clone(&entry));
    drop(cache);

    let (ctx, path, entry_bg) = (ctx.clone(), path.to_path_buf(), Arc::clone(&entry));
    std::thread::spawn(move || {
        let next = match crate::vfs::read(&path) {
            Ok(bytes) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match crate::documents::extract_spreadsheet(&name, &bytes) {
                    Some(sheets) => SheetEntry::Ready(sheets),
                    None => SheetEntry::FallbackPreview(ql_preview_for(&path, modified)),
                }
            }
            Err(e) => SheetEntry::Error(format!("Could not read spreadsheet: {e}")),
        };
        if let Ok(mut g) = entry_bg.lock() {
            *g = next;
        }
        ctx.request_repaint();
    });
    entry
}

#[derive(Clone, Default)]
struct SheetViewState {
    active_sheet: usize,
    filter: String,
}

pub(super) fn spreadsheet_view(ui: &mut Ui, path: &Path, modified: Option<SystemTime>) {
    let ctx = ui.ctx().clone();
    let entry = sheet_entry_for(&ctx, path, modified);
    let state_id = egui::Id::new(("oxi_sheet_state", path));
    let mut state: SheetViewState = ctx.data(|d| d.get_temp(state_id)).unwrap_or_default();

    let snapshot = {
        let g = entry.lock().unwrap_or_else(|e| e.into_inner());
        match &*g {
            SheetEntry::Loading => (true, None, None, None),
            SheetEntry::Ready(sheets) => (false, Some(sheets.clone()), None, None),
            SheetEntry::FallbackPreview(preview) => (false, None, preview.clone(), None),
            SheetEntry::Error(e) => (false, None, None, Some(e.clone())),
        }
    };

    let toolbar_h = 34.0;
    let full = ui.available_rect_before_wrap();
    let toolbar_rect = Rect::from_min_size(full.min, egui::vec2(full.width(), toolbar_h));
    let body_rect = Rect::from_min_max(egui::pos2(full.left(), toolbar_rect.bottom()), full.max);

    let size_label = file_size_label(path);
    let mut toolbar = ui.new_child(
        UiBuilder::new()
            .max_rect(toolbar_rect.shrink2(egui::vec2(10.0, 4.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let header_info = if let Some(ref sheets) = snapshot.1 {
        let idx = state.active_sheet.min(sheets.len().saturating_sub(1));
        let rows = sheets.get(idx).map_or(0, |s| s.rows.len());
        format!(
            "Spreadsheet · {} {} · {rows} rows · {size_label}",
            sheets.len(),
            if sheets.len() == 1 { "sheet" } else { "sheets" }
        )
    } else {
        format!("Spreadsheet · {size_label}")
    };
    toolbar.label(
        RichText::new(header_info)
            .size(FS_SMALL)
            .color(c_text_muted()),
    );

    toolbar.with_layout(Layout::right_to_left(Align::Center), |ui| {
        external_actions(ui, path);
        if let Some(ref sheets) = snapshot.1 {
            let idx = state.active_sheet.min(sheets.len().saturating_sub(1));
            if let Some(sheet) = sheets.get(idx) {
                ui.add_space(6.0);
                if mini_button_icon_enabled(ui, ICON_COPY, "Copy CSV", true).clicked() {
                    let csv = sheet_to_csv(sheet);
                    ui.ctx().copy_text(csv);
                    crate::ui::chrome::show_toast(ui.ctx(), "Copied sheet as CSV");
                }
            }
        }
    });

    ui.painter()
        .rect_filled(body_rect, CornerRadius::ZERO, c_bg_main());
    ui.painter().line_segment(
        [
            egui::pos2(full.left(), toolbar_rect.bottom()),
            egui::pos2(full.right(), toolbar_rect.bottom()),
        ],
        Stroke::new(1.0, c_border()),
    );

    let mut body_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(body_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    body_ui.shrink_clip_rect(body_rect);

    if snapshot.0 {
        body_ui.centered_and_justified(|ui| {
            crate::theme::spinner(ui, 22.0, c_text_muted());
        });
    } else if let Some(err) = snapshot.3 {
        centered_status_card(&mut body_ui, &err, path);
    } else if let Some(sheets) = snapshot.1 {
        if state.active_sheet >= sheets.len() {
            state.active_sheet = 0;
        }
        // Sheet tab strip + filter bar
        Frame::new()
            .fill(c_bg_sidebar())
            .inner_margin(Margin::symmetric(10, 6))
            .show(&mut body_ui, |ui| {
                ui.horizontal(|ui| {
                    if sheets.len() > 1 {
                        for (i, sheet) in sheets.iter().enumerate() {
                            let active = i == state.active_sheet;
                            let btn = egui::Button::new(
                                RichText::new(&sheet.name).size(FS_SMALL).color(if active {
                                    c_text_strong()
                                } else {
                                    c_text_muted()
                                }),
                            )
                            .fill(if active {
                                c_bg_elevated()
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(if active {
                                Stroke::new(1.0, c_border())
                            } else {
                                Stroke::NONE
                            })
                            .corner_radius(CornerRadius::same(6));
                            if ui.add(btn).clicked() {
                                state.active_sheet = i;
                            }
                        }
                        ui.add_space(8.0);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut state.filter)
                                .desired_width(180.0)
                                .hint_text("Filter rows…"),
                        );
                    });
                });
            });

        let sheet = &sheets[state.active_sheet];
        let needle = state.filter.trim().to_ascii_lowercase();
        let col_count = sheet
            .rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .min(MAX_GRID_COLS);

        let filtered_rows: Vec<(usize, &Vec<String>)> = sheet
            .rows
            .iter()
            .enumerate()
            .filter(|(i, row)| {
                *i == 0
                    || needle.is_empty()
                    || row
                        .iter()
                        .any(|cell| cell.to_ascii_lowercase().contains(&needle))
            })
            .take(MAX_GRID_ROWS)
            .collect();

        ScrollArea::both()
            .id_salt(("sheet_grid_scroll", path, state.active_sheet))
            .auto_shrink([false, false])
            .show(&mut body_ui, |ui| {
                Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                    egui::Grid::new(("oxi_sheet_grid", path, state.active_sheet))
                        .striped(true)
                        .min_col_width(48.0)
                        .spacing(egui::vec2(12.0, 5.0))
                        .show(ui, |ui| {
                            // Column letter header row (A, B, C, ...)
                            ui.label(RichText::new("#").size(FS_TINY).color(c_text_faint()));
                            for c in 0..col_count {
                                ui.label(
                                    RichText::new(excel_col_name(c))
                                        .size(FS_TINY)
                                        .strong()
                                        .color(c_text_faint()),
                                );
                            }
                            ui.end_row();

                            for (row_idx, row) in &filtered_rows {
                                let is_header = *row_idx == 0;
                                ui.label(
                                    RichText::new(format!("{}", row_idx + 1))
                                        .size(FS_TINY)
                                        .color(c_text_faint()),
                                );
                                for c in 0..col_count {
                                    let val = row.get(c).map(String::as_str).unwrap_or("");
                                    let mut rt = RichText::new(val).size(FS_SMALL);
                                    if is_header {
                                        rt = rt.strong().color(c_text_strong());
                                    } else {
                                        rt = rt.color(c_text());
                                    }
                                    let resp =
                                        ui.add(egui::Label::new(rt).sense(egui::Sense::click()));
                                    if !val.is_empty() && resp.clicked() {
                                        ui.ctx().copy_text(val.to_string());
                                        crate::ui::chrome::show_toast(ui.ctx(), "Copied cell");
                                    }
                                }
                                ui.end_row();
                            }
                        });
                    if sheet.rows.len() > MAX_GRID_ROWS {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!(
                                "Showing first {MAX_GRID_ROWS} of {} rows.",
                                sheet.rows.len()
                            ))
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                        );
                    }
                });
            });
    } else if let Some(preview_png) = snapshot.2 {
        render_quicklook_fallback(&mut body_ui, &preview_png, path);
    } else {
        centered_status_card(
            &mut body_ui,
            "This spreadsheet format can't be parsed inline.",
            path,
        );
    }

    ctx.data_mut(|d| d.insert_temp(state_id, state));
}

fn excel_col_name(mut col: usize) -> String {
    let mut name = String::new();
    loop {
        name.insert(0, (b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    name
}

fn sheet_to_csv(sheet: &SheetData) -> String {
    sheet
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| {
                    if cell.contains(',') || cell.contains('"') || cell.contains('\n') {
                        format!("\"{}\"", cell.replace('"', "\"\""))
                    } else {
                        cell.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// Presentation Viewer (PowerPoint, ODP)
// ---------------------------------------------------------------------------

enum SlideEntry {
    Loading,
    Ready(Vec<SlideData>),
    FallbackPreview(Option<PathBuf>),
    Error(String),
}

fn slide_cache() -> &'static Mutex<HashMap<CacheKey, Arc<Mutex<SlideEntry>>>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Arc<Mutex<SlideEntry>>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn slide_entry_for(
    ctx: &egui::Context,
    path: &Path,
    modified: Option<SystemTime>,
) -> Arc<Mutex<SlideEntry>> {
    let key = CacheKey {
        path: path.to_path_buf(),
        modified,
    };
    let mut cache = slide_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = cache.get(&key) {
        return Arc::clone(existing);
    }
    let entry = Arc::new(Mutex::new(SlideEntry::Loading));
    cache.insert(key, Arc::clone(&entry));
    drop(cache);

    let (ctx, path, entry_bg) = (ctx.clone(), path.to_path_buf(), Arc::clone(&entry));
    std::thread::spawn(move || {
        let next = match crate::vfs::read(&path) {
            Ok(bytes) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match crate::documents::extract_slides(&name, &bytes) {
                    Some(slides) => SlideEntry::Ready(slides),
                    None => SlideEntry::FallbackPreview(ql_preview_for(&path, modified)),
                }
            }
            Err(e) => SlideEntry::Error(format!("Could not read presentation: {e}")),
        };
        if let Ok(mut g) = entry_bg.lock() {
            *g = next;
        }
        ctx.request_repaint();
    });
    entry
}

pub(super) fn presentation_view(ui: &mut Ui, path: &Path, modified: Option<SystemTime>) {
    let ctx = ui.ctx().clone();
    let entry = slide_entry_for(&ctx, path, modified);

    let snapshot = {
        let g = entry.lock().unwrap_or_else(|e| e.into_inner());
        match &*g {
            SlideEntry::Loading => (true, None, None, None),
            SlideEntry::Ready(slides) => (false, Some(slides.clone()), None, None),
            SlideEntry::FallbackPreview(preview) => (false, None, preview.clone(), None),
            SlideEntry::Error(e) => (false, None, None, Some(e.clone())),
        }
    };

    let toolbar_h = 34.0;
    let full = ui.available_rect_before_wrap();
    let toolbar_rect = Rect::from_min_size(full.min, egui::vec2(full.width(), toolbar_h));
    let body_rect = Rect::from_min_max(egui::pos2(full.left(), toolbar_rect.bottom()), full.max);

    let size_label = file_size_label(path);
    let mut toolbar = ui.new_child(
        UiBuilder::new()
            .max_rect(toolbar_rect.shrink2(egui::vec2(10.0, 4.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let info = if let Some(ref slides) = snapshot.1 {
        format!(
            "Presentation · {} {} · {size_label}",
            slides.len(),
            if slides.len() == 1 { "slide" } else { "slides" }
        )
    } else {
        format!("Presentation · {size_label}")
    };
    toolbar.label(RichText::new(info).size(FS_SMALL).color(c_text_muted()));

    toolbar.with_layout(Layout::right_to_left(Align::Center), |ui| {
        external_actions(ui, path);
        if let Some(ref slides) = snapshot.1 {
            ui.add_space(6.0);
            if mini_button_icon_enabled(ui, ICON_COPY, "Copy text", true).clicked() {
                let all = slides
                    .iter()
                    .map(|s| {
                        let mut out = format!("## Slide {}: {}", s.number, s.title);
                        for line in &s.body {
                            out.push_str(&format!("\n- {line}"));
                        }
                        if let Some(notes) = &s.notes {
                            out.push_str(&format!("\n\nNotes:\n{notes}"));
                        }
                        out
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                ui.ctx().copy_text(all);
                crate::ui::chrome::show_toast(ui.ctx(), "Copied presentation text");
            }
        }
    });

    ui.painter()
        .rect_filled(body_rect, CornerRadius::ZERO, c_bg_sidebar());
    ui.painter().line_segment(
        [
            egui::pos2(full.left(), toolbar_rect.bottom()),
            egui::pos2(full.right(), toolbar_rect.bottom()),
        ],
        Stroke::new(1.0, c_border()),
    );

    let mut body_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(body_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    body_ui.shrink_clip_rect(body_rect);

    if snapshot.0 {
        body_ui.centered_and_justified(|ui| {
            crate::theme::spinner(ui, 22.0, c_text_muted());
        });
    } else if let Some(err) = snapshot.3 {
        centered_status_card(&mut body_ui, &err, path);
    } else if let Some(slides) = snapshot.1 {
        ScrollArea::vertical()
            .id_salt(("slides_scroll", path))
            .auto_shrink([false, false])
            .show(&mut body_ui, |ui| {
                let card_w = (ui.available_width() - 48.0).clamp(260.0, 780.0);
                ui.add_space(16.0);
                for slide in &slides {
                    ui.vertical_centered(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(card_w, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                Frame::new()
                                    .fill(c_bg_elevated())
                                    .stroke(Stroke::new(1.0, c_border()))
                                    .corner_radius(CornerRadius::same(RADIUS_CARD))
                                    .inner_margin(Margin::same(20))
                                    .show(ui, |ui| {
                                        ui.set_width((card_w - 40.0).max(120.0));
                                        ui.label(
                                            RichText::new(format!("SLIDE {}", slide.number))
                                                .size(FS_TINY)
                                                .strong()
                                                .color(c_accent()),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(&slide.title)
                                                .size(FS_H3)
                                                .strong()
                                                .color(c_text_strong()),
                                        );
                                        if !slide.body.is_empty() {
                                            ui.add_space(10.0);
                                            for line in &slide.body {
                                                ui.horizontal_top(|ui| {
                                                    ui.label(
                                                        RichText::new("•")
                                                            .size(FS_BODY)
                                                            .color(c_text_muted()),
                                                    );
                                                    ui.label(
                                                        RichText::new(line)
                                                            .size(FS_BODY)
                                                            .color(c_text()),
                                                    );
                                                });
                                                ui.add_space(3.0);
                                            }
                                        }
                                        if let Some(notes) = &slide.notes {
                                            ui.add_space(12.0);
                                            Frame::new()
                                                .fill(c_bg_sidebar())
                                                .corner_radius(CornerRadius::same(6))
                                                .inner_margin(Margin::same(10))
                                                .show(ui, |ui| {
                                                    ui.set_width((card_w - 60.0).max(100.0));
                                                    ui.label(
                                                        RichText::new("Speaker notes")
                                                            .size(FS_TINY)
                                                            .strong()
                                                            .color(c_text_muted()),
                                                    );
                                                    ui.add_space(2.0);
                                                    ui.label(
                                                        RichText::new(notes)
                                                            .size(FS_SMALL)
                                                            .color(c_text_muted()),
                                                    );
                                                });
                                        }
                                    });
                            },
                        );
                    });
                    ui.add_space(14.0);
                }
                ui.add_space(16.0);
            });
    } else if let Some(preview_png) = snapshot.2 {
        render_quicklook_fallback(&mut body_ui, &preview_png, path);
    } else {
        centered_status_card(
            &mut body_ui,
            "This presentation format can't be parsed inline.",
            path,
        );
    }
}

// ---------------------------------------------------------------------------
// Shared UI helpers
// ---------------------------------------------------------------------------

fn render_searchable_text_body(
    ui: &mut Ui,
    path: &Path,
    content: &str,
    search: &mut String,
    as_markdown: bool,
) {
    // Slim filter bar at top
    Frame::new()
        .fill(c_bg_sidebar())
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(search)
                        .desired_width(240.0)
                        .hint_text("Filter paragraphs…"),
                );
                if !search.is_empty() && mini_button_icon_enabled(ui, "", "Clear", true).clicked() {
                    search.clear();
                }
            });
        });

    let needle = search.trim().to_ascii_lowercase();
    let display_text: std::borrow::Cow<'_, str> = if needle.is_empty() {
        std::borrow::Cow::Borrowed(content)
    } else {
        let matched: Vec<&str> = content
            .split("\n\n")
            .filter(|block| block.to_ascii_lowercase().contains(&needle))
            .collect();
        if matched.is_empty() {
            std::borrow::Cow::Owned(format!("No paragraphs matching \"{needle}\"."))
        } else {
            std::borrow::Cow::Owned(matched.join("\n\n"))
        }
    };

    ScrollArea::vertical()
        .id_salt(("doc_text_scroll", path, as_markdown))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let col_w = ui.available_width().clamp(200.0, DOC_COLUMN_MAX_W + 32.0);
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(col_w, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                            ui.set_width((col_w - 36.0).max(100.0));
                            if as_markdown {
                                crate::markdown::render_markdown_for_file(ui, &display_text, path);
                            } else {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(display_text.as_ref())
                                            .size(FS_BODY)
                                            .color(c_text()),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            }
                        });
                    },
                );
            });
        });
}

fn render_quicklook_fallback(ui: &mut Ui, preview_png: &Path, original_path: &Path) {
    ScrollArea::vertical()
        .id_salt(("ql_fallback", original_path))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                let max = egui::vec2((ui.available_width() - 48.0).clamp(240.0, 900.0), 1100.0);
                ui.add(
                    Image::from_uri(file_uri(preview_png))
                        .max_size(max)
                        .corner_radius(CornerRadius::same(RADIUS_CARD)),
                );
                ui.add_space(12.0);
                ui.label(
                    RichText::new(
                        "Quick Look preview · open in default app to edit or inspect all pages.",
                    )
                    .size(FS_SMALL)
                    .color(c_text_muted()),
                );
                ui.add_space(16.0);
            });
        });
}

fn centered_status_card(ui: &mut Ui, message: &str, path: &Path) {
    ui.vertical_centered(|ui| {
        ui.add_space(48.0);
        ui.label(RichText::new(message).size(FS_BODY).color(c_text_muted()));
        ui.add_space(12.0);
        ui.allocate_ui_with_layout(
            egui::vec2(330.0, 28.0),
            Layout::right_to_left(Align::Center),
            |ui| external_actions(ui, path),
        );
    });
}

// ---------------------------------------------------------------------------
// macOS native CoreGraphics PDF rasterizer
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod macos_pdf {
    use std::ffi::c_void;
    use std::sync::{Arc, Mutex};

    use eframe::egui::{self, ColorImage, Vec2};

    use super::{PdfEntry, RenderedPage};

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
        fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize)
        -> *const c_void;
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

    pub(super) fn render_pages(
        ctx: &egui::Context,
        bytes: &[u8],
        entry: &Arc<Mutex<PdfEntry>>,
        start_page: usize,
        end_page_limit: usize,
    ) -> Result<(), String> {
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
            if let Ok(mut g) = entry.lock() {
                g.total_pages = total_pages;
            }
            ctx.request_repaint();

            if total_pages == 0 {
                CGPDFDocumentRelease(doc);
                return Err("This PDF has no pages.".to_string());
            }

            let color_space = CGColorSpaceCreateDeviceRGB();
            if color_space.is_null() {
                CGPDFDocumentRelease(doc);
                return Err("Could not create RGB color space.".to_string());
            }

            let end_page = end_page_limit.min(total_pages);
            for page_num in start_page.max(1)..=end_page {
                let page = CGPDFDocumentGetPage(doc, page_num);
                if page.is_null() {
                    continue;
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

                // Render at crisp Retina resolution while keeping huge pages bounded.
                let max_side = pt_w.max(pt_h);
                let scale = (1440.0 / max_side).clamp(1.25, 2.25);
                let px_w = ((pt_w * scale).round() as usize).clamp(32, 2200);
                let px_h = ((pt_h * scale).round() as usize).clamp(32, 2200);
                let mut rgba = vec![255u8; px_w * px_h * 4];

                let cg = CGBitmapContextCreate(
                    rgba.as_mut_ptr().cast(),
                    px_w,
                    px_h,
                    8,
                    px_w * 4,
                    color_space,
                    K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
                );
                if cg.is_null() {
                    continue;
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

                let image = ColorImage::from_rgba_unmultiplied([px_w, px_h], &rgba);
                let rendered = RenderedPage {
                    number: page_num,
                    points: Vec2::new(pt_w as f32, pt_h as f32),
                    image,
                };
                if let Ok(mut g) = entry.lock()
                    && !g.pages.iter().any(|p| p.number == page_num)
                {
                    g.pages.push(rendered);
                }
                ctx.request_repaint();
            }

            CGColorSpaceRelease(color_space);
            CGPDFDocumentRelease(doc);
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Cross-platform PDF rasterizer fallback (pdftoppm / mutool)
// ---------------------------------------------------------------------------

#[cfg(not(target_os = "macos"))]
mod cli_pdf {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use eframe::egui::{self, ColorImage, Vec2};

    use super::{PdfEntry, RenderedPage};

    pub(super) fn render_pages(
        ctx: &egui::Context,
        path: &Path,
        bytes: &[u8],
        entry: &Arc<Mutex<PdfEntry>>,
        start_page: usize,
        end_page_limit: usize,
    ) -> Result<(), String> {
        let scratch = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-pdf", "dir");
        std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
        let pdf_file = if path.is_file() && !crate::vfs::is_remote(path) {
            path.to_path_buf()
        } else {
            let tmp = scratch.join("input.pdf");
            crate::fsutil::write_atomic(&tmp, bytes).map_err(|e| e.to_string())?;
            tmp
        };
        let prefix = scratch.join("page");
        let ok = run_quiet(
            std::process::Command::new("pdftoppm")
                .args([
                    "-png",
                    "-r",
                    "144",
                    "-f",
                    &start_page.to_string(),
                    "-l",
                    &end_page_limit.to_string(),
                ])
                .arg(&pdf_file)
                .arg(&prefix),
        ) || run_quiet(
            std::process::Command::new("mutool")
                .args([
                    "draw",
                    "-r",
                    "144",
                    "-o",
                    &format!("{}-%d.png", prefix.display()),
                ])
                .arg(&pdf_file)
                .arg(format!("{start_page}-{end_page_limit}")),
        );

        if !ok {
            let _ = std::fs::remove_dir_all(&scratch);
            return Err("Install poppler-utils (pdftoppm) or mupdf to render PDF pages.".into());
        }

        let mut pngs: Vec<(usize, std::path::PathBuf)> = std::fs::read_dir(&scratch)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let p = e.ok()?.path();
                if p.extension()?.to_str()? != "png" {
                    return None;
                }
                let stem = p.file_stem()?.to_str()?;
                let num: usize = stem.rsplit('-').next()?.parse().ok()?;
                Some((num, p))
            })
            .collect();
        pngs.sort_by_key(|(n, _)| *n);

        let count = pngs.len();
        if let Ok(mut g) = entry.lock() {
            g.total_pages = g.total_pages.max(start_page.saturating_sub(1) + count);
        }

        for (page_num, png_path) in pngs {
            if let Ok(raw) = std::fs::read(&png_path)
                && let Ok(img) = image::load_from_memory(&raw)
            {
                let rgba = img.to_rgba8();
                let (w, h) = (rgba.width() as usize, rgba.height() as usize);
                let color = ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw());
                if let Ok(mut g) = entry.lock()
                    && !g.pages.iter().any(|p| p.number == page_num)
                {
                    g.pages.push(RenderedPage {
                        number: page_num,
                        points: Vec2::new(w as f32 * 0.5, h as f32 * 0.5),
                        image: color,
                    });
                }
                ctx.request_repaint();
            }
        }
        let _ = std::fs::remove_dir_all(&scratch);
        Ok(())
    }

    fn run_quiet(cmd: &mut std::process::Command) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excel_column_names() {
        assert_eq!(excel_col_name(0), "A");
        assert_eq!(excel_col_name(25), "Z");
        assert_eq!(excel_col_name(26), "AA");
        assert_eq!(excel_col_name(27), "AB");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn coregraphics_renders_pdf_page() {
        let stream = "BT /F1 18 Tf 72 720 Td (Hello Oxi PDF) Tj ET";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );

        let ctx = egui::Context::default();
        let entry = Arc::new(Mutex::new(PdfEntry::default()));
        macos_pdf::render_pages(&ctx, &pdf, &entry, 1, 10).unwrap();
        let g = entry.lock().unwrap();
        assert_eq!(g.total_pages, 1);
        assert_eq!(g.pages.len(), 1);
        assert!(g.pages[0].image.width() >= 100);
        assert!(g.pages[0].image.height() >= 100);
    }
}
