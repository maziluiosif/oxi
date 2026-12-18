//! Full-size viewer for image (and animated GIF) attachments in the transcript.
//!
//! Clicking a thumbnail calls [`open`], which decodes the original bytes into one or more
//! textures and parks them in egui temp data; [`show`] (called once per frame from the app's
//! top-level `ui`) draws it in a modal, fitted to the window. Animated GIFs play smoothly in a
//! loop. Escape, a backdrop click, or a click on the image closes it. Living outside the
//! transcript keeps it open while the message scrolls away.

use std::io::Cursor;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, Frame, Id, Image, Sense, TextureHandle};
use image::AnimationDecoder as _;

/// Longest side of the decoded full-size texture; keeps GPU memory bounded for huge photos.
const MAX_TEXTURE_SIDE: u32 = 4096;
/// Cap decoded GIF frames so a massive GIF never exhausts GPU memory.
const MAX_GIF_FRAMES: usize = 300;

#[derive(Clone)]
struct ViewerState {
    frames: Vec<(TextureHandle, Duration)>,
    started_at: Instant,
    total_duration: Duration,
}

fn state_id() -> Id {
    Id::new("oxi_image_viewer")
}

/// Decode `data` at full resolution (including all frames for animated GIFs) and open it in the
/// viewer.
pub fn open(ctx: &egui::Context, data: &[u8]) {
    if let Ok(image::ImageFormat::Gif) = image::guess_format(data)
        && let Ok(decoder) = image::codecs::gif::GifDecoder::new(Cursor::new(data))
    {
        let mut frames = Vec::new();
        let mut total = Duration::ZERO;
        for (i, frame) in decoder.into_frames().take(MAX_GIF_FRAMES).enumerate() {
            let Ok(frame) = frame else {
                break;
            };
            let delay: Duration = frame.delay().into();
            let delay = if delay.is_zero() {
                Duration::from_millis(100)
            } else {
                delay.max(Duration::from_millis(20))
            };
            let img = image::DynamicImage::ImageRgba8(frame.into_buffer());
            let img = clamp_size(img);
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let tex = ctx.load_texture(
                format!("image_viewer_gif_{i}"),
                color,
                egui::TextureOptions::LINEAR,
            );
            total += delay;
            frames.push((tex, delay));
        }
        if !frames.is_empty() {
            ctx.data_mut(|d| {
                d.insert_temp(
                    state_id(),
                    ViewerState {
                        frames,
                        started_at: Instant::now(),
                        total_duration: total,
                    },
                )
            });
            return;
        }
    }

    let Ok(img) = image::load_from_memory(data) else {
        return;
    };
    let img = clamp_size(img);
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    let tex = ctx.load_texture("image_viewer", color_image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            ViewerState {
                frames: vec![(tex, Duration::ZERO)],
                started_at: Instant::now(),
                total_duration: Duration::ZERO,
            },
        )
    });
}

fn clamp_size(img: image::DynamicImage) -> image::DynamicImage {
    if img.width().max(img.height()) > MAX_TEXTURE_SIDE {
        img.resize(
            MAX_TEXTURE_SIDE,
            MAX_TEXTURE_SIDE,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    }
}

/// Render the viewer modal if an image is open.
pub fn show(ctx: &egui::Context) {
    let Some(state) = ctx.data(|d| d.get_temp::<ViewerState>(state_id())) else {
        return;
    };
    let Some((tex, remaining)) = current_frame(&state) else {
        return;
    };
    if let Some(wait) = remaining {
        ctx.request_repaint_after(wait);
    }

    let screen = ctx.content_rect();
    let max = egui::vec2(screen.width() * 0.9, screen.height() * 0.9);
    let mut sz = tex.size_vec2();
    let scale = (max.x / sz.x).min(max.y / sz.y).min(1.0);
    sz *= scale;

    let mut close = false;
    crate::ui::chrome::mark_modal_shown(ctx);
    let radius = CornerRadius::same(crate::theme::RADIUS_CARD);
    let modal = egui::Modal::new(state_id())
        .frame(Frame::new().corner_radius(radius))
        .backdrop_color(Color32::from_black_alpha(200))
        .show(ctx, |ui| {
            let resp = ui
                .add(
                    Image::new((tex.id(), sz))
                        .corner_radius(radius)
                        .sense(Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::ZoomOut);
            close |= resp.clicked();
        });
    if close || modal.should_close() {
        ctx.data_mut(|d| d.remove::<ViewerState>(state_id()));
    }
}

fn current_frame(state: &ViewerState) -> Option<(&TextureHandle, Option<Duration>)> {
    if state.frames.is_empty() {
        return None;
    }
    if state.frames.len() == 1 || state.total_duration.is_zero() {
        return Some((&state.frames[0].0, None));
    }
    let elapsed_ms = state.started_at.elapsed().as_millis();
    let total_ms = state.total_duration.as_millis().max(1);
    let pos_ms = elapsed_ms % total_ms;
    let mut acc = 0u128;
    for (tex, delay) in &state.frames {
        let d = delay.as_millis().max(1);
        if pos_ms < acc + d {
            let wait = Duration::from_millis((acc + d - pos_ms).max(10) as u64);
            return Some((tex, Some(wait)));
        }
        acc += d;
    }
    Some((&state.frames[0].0, Some(Duration::from_millis(50))))
}
