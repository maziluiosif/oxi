//! Read-only document previews. The tab owns the parse result; closing or reloading a tab
//! drops the data without waiting on I/O. No document-wide copy on a repaint.
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use super::media_view::{MediaKind, external_actions, file_size_label, file_uri, ql_preview_for};
use crate::documents::{SheetData, SlideData};
use crate::theme::*;
use crate::ui::chrome::mini_button_icon_enabled;
use eframe::egui::{
    self, Align, CornerRadius, Frame, Image, Layout, Margin, Rect, RichText, ScrollArea, Stroke,
    Ui, UiBuilder,
};

mod pdf;
mod spreadsheet;

const DOC_COLUMN_MAX_W: f32 = 820.0;

pub(crate) struct DocumentPreview {
    path: PathBuf,
    modified: Option<SystemTime>,
    pdf: Option<pdf::Viewer>,
    content: Arc<OnceLock<Content>>,
    sheet: spreadsheet::View,
    search: String,
}

enum Content {
    Markdown(String),
    Sheets(Vec<SheetData>),
    Slides(Vec<SlideData>),
    QuickLook(PathBuf),
    Error(String),
}

fn parse(path: &Path, modified: Option<SystemTime>, kind: MediaKind) -> Content {
    let bytes = match crate::vfs::read(path) {
        Ok(data) => data,
        Err(e) => return Content::Error(format!("Could not read document: {e}")),
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let parsed = match kind {
        MediaKind::Document => {
            crate::documents::extract_rich_markdown(&name, &bytes).map(Content::Markdown)
        }
        MediaKind::Spreadsheet => crate::documents::extract_spreadsheet(&name, &bytes)
            .filter(|s| !s.is_empty())
            .map(Content::Sheets),
        MediaKind::Presentation => {
            crate::documents::extract_slides(&name, &bytes).map(Content::Slides)
        }
        _ => None,
    };
    parsed
        .or_else(|| ql_preview_for(path, modified).map(Content::QuickLook))
        .unwrap_or_else(|| Content::Error("No inline preview available for this document.".into()))
}

pub(super) fn show(ui: &mut Ui, document: &mut crate::app::state::EditorDocument, kind: MediaKind) {
    let path = &document.path;
    let modified = document.disk_modified;
    if document
        .preview
        .as_ref()
        .is_some_and(|p| p.path != *path || p.modified != modified)
    {
        document.preview = None;
    }
    let preview = document.preview.get_or_insert_with(|| {
        let content = Arc::new(OnceLock::new());
        let pdf = if kind == MediaKind::Pdf {
            Some(pdf::Viewer::open(ui.ctx().clone(), path.clone()))
        } else {
            let dest = Arc::downgrade(&content);
            let ctx = ui.ctx().clone();
            let path = path.clone();
            std::thread::spawn(move || {
                let result = parse(&path, modified, kind);
                if let Some(dest) = dest.upgrade() {
                    let _ = dest.set(result);
                    ctx.request_repaint();
                }
            });
            None
        };
        Box::new(DocumentPreview {
            path: path.clone(),
            modified,
            pdf,
            content,
            sheet: Default::default(),
            search: String::new(),
        })
    });
    if let Some(pdf) = preview.pdf.as_mut() {
        pdf.show(ui, path);
        return;
    }
    let Some(content) = preview.content.get() else {
        ui.centered_and_justified(|ui| crate::theme::spinner(ui, 22.0, c_text_muted()));
        return;
    };
    let size = file_size_label(path);
    let title = match content {
        Content::Markdown(_) => format!(
            "{} Document · {size}",
            path.extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_uppercase()
        ),
        Content::Sheets(sheets) => format!(
            "Spreadsheet · {} {} · {} rows · {size}",
            sheets.len(),
            if sheets.len() == 1 { "sheet" } else { "sheets" },
            sheets[preview.sheet.active].rows.len()
        ),
        Content::Slides(slides) => format!(
            "Presentation · {} {} · {size}",
            slides.len(),
            if slides.len() == 1 { "slide" } else { "slides" }
        ),
        Content::QuickLook(_) | Content::Error(_) => size,
    };
    ui.horizontal(|ui| {
        ui.set_height(30.0);
        ui.label(RichText::new(title).size(FS_SMALL).color(c_text_muted()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            external_actions(ui, path);
            let label = match content {
                Content::Sheets(_) => "Copy CSV",
                Content::Markdown(_) | Content::Slides(_) => "Copy text",
                _ => return,
            };
            if mini_button_icon_enabled(ui, ICON_COPY, label, true).clicked() {
                let text = match content {
                    Content::Markdown(md) => md.clone(),
                    Content::Sheets(sheets) => {
                        spreadsheet::sheet_to_csv(&sheets[preview.sheet.active])
                    }
                    Content::Slides(slides) => slides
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
                        .join("\n\n"),
                    _ => return,
                };
                ui.ctx().copy_text(text);
                crate::ui::chrome::show_toast(ui.ctx(), "Copied to clipboard");
            }
        });
    });
    ui.separator();
    match content {
        Content::Markdown(md) => {
            render_searchable_text_body(ui, path, md, &mut preview.search, true)
        }
        Content::Sheets(sheets) => preview.sheet.show(ui, path, sheets),
        Content::Slides(slides) => presentation_view(ui, path, slides),
        Content::QuickLook(png) => render_quicklook_fallback(ui, png, path),
        Content::Error(message) => centered_status_card(ui, message, path),
    }
}

fn presentation_view(ui: &mut Ui, path: &Path, slides: &[SlideData]) {
    ScrollArea::vertical()
        .id_salt(("slides_scroll", path))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let card_w = (ui.available_width() - 48.0).clamp(260.0, 780.0);
            ui.add_space(16.0);
            for slide in slides {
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
}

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
