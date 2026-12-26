//! One renderer per tab, one page in flight. All page bounds are known before rasterization,
//! so the scrollbar and navigation cover the entire file even when only one page is cached.
use super::*;
use crate::ui::scrollbar::{LANE, ScrollAreaExt as _};
use eframe::egui::{Color32, ColorImage, TextureHandle, TextureOptions, Vec2};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc;

#[cfg(any(not(target_os = "macos"), test))]
mod cli;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(target_os = "macos"))]
use cli::Renderer;
#[cfg(target_os = "macos")]
use macos::Renderer;

const CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_SIDE: usize = 1440;
const PREFETCH: usize = 2;
const PDF_MIN_ZOOM: f32 = 0.25;
const PDF_MAX_ZOOM: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Request {
    index: usize,
    side: usize,
}

enum Event {
    Opened(Result<Vec<Vec2>, String>),
    Text(Option<String>),
    Page(Request, Result<ColorImage, String>),
}

/// The channel closes when the tab goes away. Avoid retaining the UI or the PDF through
/// a worker reference; even an in-progress render can only publish to its original tab.
fn worker(
    ctx: egui::Context,
    path: PathBuf,
    requests: mpsc::Receiver<Request>,
    events: mpsc::Sender<Event>,
    alive: std::sync::Weak<()>,
) {
    let send = |event| {
        let sent = events.send(event).is_ok();
        if sent {
            ctx.request_repaint();
        }
        sent
    };
    let bytes = match crate::vfs::read(&path) {
        Ok(data) => data,
        Err(e) => {
            // No text extractor will run when the source itself is missing.
            send(Event::Text(None));
            send(Event::Opened(Err(format!("Could not read PDF: {e}"))));
            return;
        }
    };
    if alive.strong_count() == 0 {
        return;
    }
    let opened = Renderer::open(&path, &bytes, &alive);
    if alive.strong_count() == 0 {
        return;
    }
    let text_tx = events.clone();
    let text_ctx = ctx.clone();
    let text_alive = alive.clone();
    std::thread::spawn(move || {
        if text_alive.strong_count() == 0 {
            return;
        }
        let text =
            crate::documents::extract_text("file.pdf", &bytes).filter(|s| !s.trim().is_empty());
        if text_tx.send(Event::Text(text)).is_ok() {
            text_ctx.request_repaint();
        }
    });
    let (renderer, sizes) = match opened {
        Ok(r) => r,
        Err(e) => {
            send(Event::Opened(Err(e)));
            return;
        }
    };
    if !send(Event::Opened(Ok(sizes))) {
        return;
    }
    while let Ok(request) = requests.recv() {
        if alive.strong_count() == 0 {
            break;
        }
        let page = renderer.render(request, &alive);
        if !send(Event::Page(request, page)) {
            break;
        }
    }
}

#[derive(Default)]
struct LayoutCache {
    key: Option<(f32, Option<f32>)>,
    pages: Vec<Rect>,
    extent: Vec2,
}

impl LayoutCache {
    fn update(&mut self, sizes: &[Vec2], width: f32, zoom: Option<f32>) {
        if self.key == Some((width, zoom)) && self.pages.len() == sizes.len() {
            return;
        }
        self.key = Some((width, zoom));
        self.pages.clear();
        let mut y = 16.;
        let mut w = width;
        for size in sizes {
            let pw = zoom.map_or_else(
                || (width - 48.).clamp(160., 920.),
                |z| (size.x * 1.25 * z).clamp(160., 32000.),
            );
            let ph = (pw * size.y / size.x.max(1.)).clamp(24., 32000.);
            self.pages
                .push(Rect::from_min_size(egui::pos2(0., y), egui::vec2(pw, ph)));
            w = w.max(pw + 32.);
            y += ph + 42.;
        }
        for page in &mut self.pages {
            *page = page.translate(egui::vec2((w - page.width()) * 0.5, 0.));
        }
        self.extent = egui::vec2(w, y);
    }
    fn visible(&self, viewport: Rect) -> Range<usize> {
        let first = self
            .pages
            .partition_point(|p| p.bottom() + 22. < viewport.top());
        let end = self.pages.partition_point(|p| p.top() < viewport.bottom());
        first..end.max(first)
    }
}

/// Quantize the resolution to avoid re-rendering every time an extra row becomes visible.
fn window(visible: Range<usize>, total: usize) -> (Range<usize>, usize) {
    let pages = visible.start.saturating_sub(PREFETCH)..(visible.end + PREFETCH).min(total);
    let mut side = MAX_SIDE;
    while side > 1 && side * side * 4 > CACHE_BYTES / pages.len().max(1) {
        side /= 2;
    }
    (pages, side)
}

pub(super) struct Viewer {
    _alive: Arc<()>,
    requests: mpsc::Sender<Request>,
    events: mpsc::Receiver<Event>,
    pending: bool,
    sizes: Vec<Vec2>,
    layout: LayoutCache,
    textures: HashMap<usize, Result<TextureHandle, String>>,
    side: usize,
    text: Option<String>,
    text_ready: bool,
    error: Option<String>,
    zoom: Option<f32>,
    text_mode: bool,
    search: String,
    current_page: usize,
    jump_to_page: Option<usize>,
}

impl Viewer {
    pub(super) fn open(ctx: egui::Context, path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let (out, events) = mpsc::channel();
        let alive = Arc::new(());
        let weak = Arc::downgrade(&alive);
        std::thread::spawn(move || worker(ctx, path, rx, out, weak));
        Self {
            _alive: alive,
            requests: tx,
            events,
            pending: false,
            sizes: Vec::new(),
            layout: Default::default(),
            textures: HashMap::new(),
            side: 0,
            text: None,
            text_ready: false,
            error: None,
            zoom: None,
            text_mode: false,
            search: String::new(),
            current_page: 1,
            jump_to_page: None,
        }
    }

    fn show_pages(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        returned: Option<(Request, Result<ColorImage, String>)>,
    ) {
        if ui.rect_contains_pointer(ui.max_rect()) {
            let delta = ui.input(|i| i.zoom_delta());
            if delta != 1.0 {
                self.zoom =
                    Some((self.zoom.unwrap_or(1.0) * delta).clamp(PDF_MIN_ZOOM, PDF_MAX_ZOOM));
            }
        }
        let total = self.sizes.len();
        let old = self.layout.key;
        self.layout
            .update(&self.sizes, ui.available_width() - LANE - 16., self.zoom);
        let mut area = ScrollArea::both()
            .id_salt(("pdf_pages_scroll", path))
            .auto_shrink([false, false]);
        if let Some(page) = self
            .jump_to_page
            .take()
            .or_else(|| (old.is_some() && self.layout.key != old).then_some(self.current_page))
        {
            area = area.vertical_scroll_offset(self.layout.pages[page - 1].top() - 16.);
        }
        area.show_both_ways(ui, |ui, viewport| {
            let origin = ui.max_rect().min.to_vec2();
            ui.set_min_size(self.layout.extent);
            let visible = self.layout.visible(viewport);
            let (keep, side) = window(visible.clone(), total);
            if self.side != side {
                self.textures.clear();
                self.side = side;
            }
            self.textures.retain(|i, _| keep.contains(i));
            if let Some((r, result)) = returned
                && r.side == side
                && keep.contains(&r.index)
            {
                let texture = result.and_then(|image| {
                    if image.width() > side || image.height() > side {
                        return Err("PDF renderer exceeded page size limit".into());
                    }
                    Ok(ui.ctx().load_texture(
                        format!("pdf_{}_{}", path.display(), r.index),
                        image,
                        TextureOptions::LINEAR,
                    ))
                });
                if let Err(err) = &texture
                    && self.textures.is_empty()
                    && r.index == 0
                {
                    self.error = Some(err.clone());
                }
                self.textures.insert(r.index, texture);
            }
            // Re-evaluate the viewport after every render, not after a queue of obsolete pages.
            if self.error.is_none()
                && !self.pending
                && let Some(index) = visible
                    .clone()
                    .chain(keep)
                    .find(|i| !self.textures.contains_key(i))
            {
                self.pending = self.requests.send(Request { index, side }).is_ok();
                if !self.pending {
                    self.error = Some("PDF renderer stopped.".into());
                }
            }
            let mut distance = f32::INFINITY;
            for i in visible {
                let page = self.layout.pages[i];
                let dist = (page.center().y - viewport.center().y).abs();
                if dist < distance {
                    distance = dist;
                    self.current_page = i + 1;
                }
                let rect = page.translate(origin);
                ui.painter().rect_filled(rect, 4., Color32::WHITE);
                match self.textures.get(&i) {
                    Some(Ok(tex)) => {
                        let ratio = tex.size_vec2();
                        let scaled = ratio * (rect.width() / ratio.x).min(rect.height() / ratio.y);
                        ui.painter().image(
                            tex.id(),
                            Rect::from_center_size(rect.center(), scaled),
                            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                            Color32::WHITE,
                        );
                    }
                    Some(Err(e)) => {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            e,
                            egui::FontId::proportional(FS_SMALL),
                            Color32::DARK_GRAY,
                        );
                    }
                    None => crate::theme::paint_spinner(
                        ui,
                        Rect::from_center_size(rect.center(), Vec2::splat(18.)),
                        c_text_muted(),
                    ),
                }
                ui.painter().text(
                    rect.center_bottom() + egui::vec2(0., 12.),
                    egui::Align2::CENTER_CENTER,
                    format!("Page {} of {total}", i + 1),
                    egui::FontId::proportional(FS_TINY),
                    c_text_faint(),
                );
            }
        });
    }

    pub(super) fn show(&mut self, ui: &mut Ui, path: &Path) {
        let mut returned = None;
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Opened(Ok(sizes)) => self.sizes = sizes,
                Event::Opened(Err(e)) => self.error = Some(e),
                Event::Text(text) => {
                    self.text = text;
                    self.text_ready = true;
                }
                Event::Page(r, page) => {
                    self.pending = false;
                    returned = Some((r, page));
                }
            }
        }
        let total_pages = self.sizes.len();
        let has_text = self.text.is_some();
        if self.error.is_some() && has_text {
            self.text_mode = true;
        }
        let loading = total_pages == 0 && (self.error.is_none() || !self.text_ready);
        let toolbar_h = 34.0;
        let full = ui.available_rect_before_wrap();
        let toolbar_rect = Rect::from_min_size(full.min, egui::vec2(full.width(), toolbar_h));
        let body_rect =
            Rect::from_min_max(egui::pos2(full.left(), toolbar_rect.bottom()), full.max);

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

        if total_pages > 0 && self.error.is_none() && has_text {
            toolbar.add_space(10.0);
            if mini_button_icon_enabled(&mut toolbar, "", "Pages", self.text_mode).clicked() {
                self.text_mode = false;
            }
            toolbar.add_space(2.0);
            if mini_button_icon_enabled(&mut toolbar, "", "Text", !self.text_mode).clicked() {
                self.text_mode = true;
            }
        }

        toolbar.with_layout(Layout::right_to_left(Align::Center), |ui| {
            external_actions(ui, path);
            ui.add_space(8.0);
            if self.text_mode {
                if let Some(ref text) = self.text
                    && mini_button_icon_enabled(ui, ICON_COPY, "Copy text", true).clicked()
                {
                    ui.ctx().copy_text(text.clone());
                    crate::ui::chrome::show_toast(ui.ctx(), "Copied PDF text");
                }
            } else if total_pages > 0 {
                let cur_zoom = self.zoom.unwrap_or(1.0);
                if mini_button_icon_enabled(ui, "", "+", cur_zoom < PDF_MAX_ZOOM).clicked() {
                    self.zoom = Some((cur_zoom * 1.2).min(PDF_MAX_ZOOM));
                }
                let zoom_label = match self.zoom {
                    Some(z) => format!("{:.0}%", z * 100.0),
                    None => "Fit".to_string(),
                };
                ui.label(RichText::new(zoom_label).size(FS_SMALL).color(c_text()));
                if mini_button_icon_enabled(ui, "", "−", cur_zoom > PDF_MIN_ZOOM).clicked() {
                    self.zoom = Some((cur_zoom / 1.2).max(PDF_MIN_ZOOM));
                }
                if mini_button_icon_enabled(ui, "", "Fit", self.zoom.is_some()).clicked() {
                    self.zoom = None;
                }
                if total_pages > 1 {
                    ui.add_space(8.0);
                    let cur = self.current_page.clamp(1, total_pages);
                    if mini_button_icon_enabled(ui, "", "›", cur < total_pages).clicked() {
                        self.jump_to_page = Some((cur + 1).min(total_pages));
                    }
                    ui.label(
                        RichText::new(format!("{cur} / {total_pages}"))
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                    );
                    if mini_button_icon_enabled(ui, "", "‹", cur > 1).clicked() {
                        self.jump_to_page = Some(cur.saturating_sub(1).max(1));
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

        if self.text_mode
            && let Some(text) = &self.text
        {
            self.textures.clear();
            render_searchable_text_body(&mut body_ui, path, text, &mut self.search, false);
        } else if loading {
            body_ui.centered_and_justified(|ui| crate::theme::spinner(ui, 22., c_text_muted()));
        } else if let Some(e) = &self.error {
            centered_status_card(&mut body_ui, e, path);
        } else {
            self.show_pages(&mut body_ui, path, returned);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf(count: usize) -> Vec<u8> {
        let pages = (3..3 + count)
            .map(|id| format!("{id} 0 R"))
            .collect::<Vec<_>>()
            .join(" ");
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!("<< /Type /Pages /MediaBox [0 0 612 792] /Kids [{pages}] /Count {count} >>"),
        ];
        let contents = count + 3;
        for i in 0..count {
            let rotation = if i == count - 1 { 90 } else { 0 };
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /Rotate {rotation} /Resources << >> /Contents {contents} 0 R >>"
            ));
        }
        let stream = "0 0 0 rg 72 72 100 100 re f";
        objects.push(format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        ));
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
        pdf
    }

    #[test]
    fn missing_file_finishes_both_loading_paths() {
        let alive = Arc::new(());
        let (_tx, requests) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        let path = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "missing", "pdf");
        worker(
            egui::Context::default(),
            path,
            requests,
            events,
            Arc::downgrade(&alive),
        );
        let events = rx.into_iter().collect::<Vec<_>>();
        assert!(events.iter().any(|e| matches!(e, Event::Text(None))));
        assert!(events.iter().any(|e| matches!(e, Event::Opened(Err(_)))));
    }

    #[test]
    fn portable_page_tree_and_scroll_reach_the_last_page() {
        for count in [60, 61, 120, 500] {
            let alive = Arc::new(());
            let weak = Arc::downgrade(&alive);
            let (renderer, sizes) =
                cli::Renderer::open(Path::new("not-a-local-pdf"), &pdf(count), &weak).unwrap();
            assert_eq!(sizes.len(), count);
            assert_eq!(sizes[0], egui::vec2(612., 792.));
            assert_eq!(sizes[count - 1], egui::vec2(792., 612.));
            let mut layout = LayoutCache::default();
            layout.update(&sizes, 800., None);
            let visible = layout.visible(layout.pages[count - 1]);
            assert_eq!(visible, count - 1..count);
            assert_eq!(window(visible, count).0, count - 3..count);
            // Cancel before launching any external helper, even if installed.
            drop(alive);
            assert!(
                renderer
                    .render(
                        Request {
                            index: count - 1,
                            side: 720
                        },
                        &weak
                    )
                    .is_err()
            );
        }
    }

    #[test]
    #[ignore = "requires pdftoppm or mutool; Linux CI installs Poppler"]
    fn portable_renderer_opens_page_61() {
        let alive = Arc::new(());
        let weak = Arc::downgrade(&alive);
        let (renderer, _) = cli::Renderer::open(Path::new("fixture.pdf"), &pdf(61), &weak).unwrap();
        let image = renderer
            .render(
                Request {
                    index: 60,
                    side: 720,
                },
                &weak,
            )
            .unwrap();
        assert!(image.width() > image.height() && image.width() <= 720);
        assert!(image.pixels.contains(&Color32::BLACK));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn coregraphics_renders_pdf_page() {
        let alive = Arc::new(());
        let weak = Arc::downgrade(&alive);
        let (renderer, sizes) = Renderer::open(Path::new("fixture.pdf"), &pdf(61), &weak).unwrap();
        assert_eq!(sizes.len(), 61);
        let image = renderer
            .render(
                Request {
                    index: 60,
                    side: 720,
                },
                &weak,
            )
            .unwrap();
        assert!(image.pixels.contains(&Color32::BLACK));
        assert_eq!(image.width(), 720);
        assert!(image.height() < image.width());
    }

    #[test]
    fn cache_window_stays_within_budget_at_all_zoom_levels() {
        for count in [1, 2, 4, 5, 12, 24, 100, 500] {
            let (range, side) = window(10..10 + count, 1000);
            assert_eq!(range, 8..12 + count);
            assert!(range.len() * side * side * 4 <= CACHE_BYTES);
        }
    }
}
