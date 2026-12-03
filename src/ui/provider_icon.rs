//! Embedded SVG logos and fallback monograms for every [`LlmProviderKind`].
//!
//! Full-color brand marks (Claude, Codex, Antigravity, Azure, HuggingFace, Meta, Muse,
//! llama.cpp, Router, Orchestrator) render in their official colors; monochrome brand marks
//! (OpenAI, Anthropic, Cursor, GitHub Copilot, OpenCode, OpenRouter, Ollama, LM Studio) are
//! stored white and tinted to match the active dark/light theme or brand accent.

use std::borrow::Cow;

use eframe::egui::load::{Bytes, TexturePoll};
use eframe::egui::{self, Color32, CornerRadius, Image, ImageSource, Rect, Stroke, Vec2};

use crate::settings::LlmProviderKind;
use crate::theme::{active_palette, c_text_faint, c_text_muted, c_text_strong, strong_font};

/// How an embedded provider SVG should be tinted before painting.
#[derive(Clone, Copy)]
enum LogoTint {
    /// Full-color SVG: keep original colors when active, dim alpha when inactive.
    FullColor,
    /// White monochrome SVG: adapt to the theme's foreground ink (dark on light, light on dark).
    ThemeInk,
    /// White monochrome SVG: use an explicit brand color for dark and light themes.
    Brand { dark: Color32, light: Color32 },
}

struct LogoAsset {
    uri: &'static str,
    bytes: &'static [u8],
    tint: LogoTint,
}

fn logo_asset(kind: LlmProviderKind) -> LogoAsset {
    match kind {
        LlmProviderKind::ClaudeCodeAcp => LogoAsset {
            uri: "bytes://provider/claude.svg",
            bytes: include_bytes!("../../assets/providers/claude.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::CodexAcp => LogoAsset {
            uri: "bytes://provider/codex.svg",
            bytes: include_bytes!("../../assets/providers/codex.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::AntigravityAcp => LogoAsset {
            uri: "bytes://provider/antigravity.svg",
            bytes: include_bytes!("../../assets/providers/antigravity.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::CursorAcp => LogoAsset {
            uri: "bytes://provider/cursor.svg",
            bytes: include_bytes!("../../assets/providers/cursor.svg"),
            tint: LogoTint::ThemeInk,
        },
        LlmProviderKind::CopilotAcp => LogoAsset {
            uri: "bytes://provider/copilot.svg",
            bytes: include_bytes!("../../assets/providers/copilot.svg"),
            tint: LogoTint::ThemeInk,
        },
        LlmProviderKind::OpenCodeAcp => LogoAsset {
            uri: "bytes://provider/opencode.svg",
            bytes: include_bytes!("../../assets/providers/opencode.svg"),
            tint: LogoTint::ThemeInk,
        },
        LlmProviderKind::OpenCodeGo => LogoAsset {
            uri: "bytes://provider/opencode.svg",
            bytes: include_bytes!("../../assets/providers/opencode.svg"),
            tint: LogoTint::Brand {
                dark: Color32::from_rgb(56, 189, 248),
                light: Color32::from_rgb(2, 132, 199),
            },
        },
        LlmProviderKind::MuseCodeAcp => LogoAsset {
            uri: "bytes://provider/muse.svg",
            bytes: include_bytes!("../../assets/providers/muse.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::MetaMuse => LogoAsset {
            uri: "bytes://provider/meta.svg",
            bytes: include_bytes!("../../assets/providers/meta.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::GptCodex => LogoAsset {
            uri: "bytes://provider/openai.svg",
            bytes: include_bytes!("../../assets/providers/openai.svg"),
            tint: LogoTint::Brand {
                dark: Color32::from_rgb(16, 163, 127),
                light: Color32::from_rgb(13, 148, 114),
            },
        },
        LlmProviderKind::OpenAi => LogoAsset {
            uri: "bytes://provider/openai.svg",
            bytes: include_bytes!("../../assets/providers/openai.svg"),
            tint: LogoTint::ThemeInk,
        },
        LlmProviderKind::OpenRouter => LogoAsset {
            uri: "bytes://provider/openrouter.svg",
            bytes: include_bytes!("../../assets/providers/openrouter.svg"),
            tint: LogoTint::ThemeInk,
        },
        LlmProviderKind::CustomAnthropic => LogoAsset {
            uri: "bytes://provider/anthropic.svg",
            bytes: include_bytes!("../../assets/providers/anthropic.svg"),
            tint: LogoTint::ThemeInk,
        },
        LlmProviderKind::AzureOpenAi => LogoAsset {
            uri: "bytes://provider/azure.svg",
            bytes: include_bytes!("../../assets/providers/azure.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::LocalHf => LogoAsset {
            uri: "bytes://provider/huggingface.svg",
            bytes: include_bytes!("../../assets/providers/huggingface.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::RemoteHf => LogoAsset {
            uri: "bytes://provider/huggingface_remote.svg",
            bytes: include_bytes!("../../assets/providers/huggingface_remote.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::Ollama => LogoAsset {
            uri: "bytes://provider/ollama.svg",
            bytes: include_bytes!("../../assets/providers/ollama.svg"),
            tint: LogoTint::ThemeInk,
        },
        LlmProviderKind::LmStudio => LogoAsset {
            uri: "bytes://provider/lmstudio.svg",
            bytes: include_bytes!("../../assets/providers/lmstudio.svg"),
            tint: LogoTint::Brand {
                dark: Color32::from_rgb(129, 140, 248),
                light: Color32::from_rgb(91, 92, 230),
            },
        },
        LlmProviderKind::LlamaCpp => LogoAsset {
            uri: "bytes://provider/llamacpp.svg",
            bytes: include_bytes!("../../assets/providers/llamacpp.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::Router => LogoAsset {
            uri: "bytes://provider/router.svg",
            bytes: include_bytes!("../../assets/providers/router.svg"),
            tint: LogoTint::FullColor,
        },
        LlmProviderKind::Orchestrator => LogoAsset {
            uri: "bytes://provider/orchestrator.svg",
            bytes: include_bytes!("../../assets/providers/orchestrator.svg"),
            tint: LogoTint::FullColor,
        },
    }
}

/// Visual emphasis when painting a provider logo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconTone {
    /// Full brand strength (selected tab, active button, configured provider).
    Active,
    /// Slightly softened (unselected tab in the picker rail).
    Subtle,
    /// Dimmed (disabled / unconfigured provider in Settings).
    Muted,
}

fn resolved_tint(tint: LogoTint, tone: IconTone) -> Color32 {
    let dark = active_palette().dark_base;
    match (tint, tone) {
        (LogoTint::FullColor, IconTone::Active) => Color32::WHITE,
        (LogoTint::FullColor, IconTone::Subtle) => Color32::from_white_alpha(220),
        (LogoTint::FullColor, IconTone::Muted) => Color32::from_white_alpha(115),
        (LogoTint::ThemeInk, IconTone::Active) => c_text_strong(),
        (LogoTint::ThemeInk, IconTone::Subtle) => c_text_muted(),
        (LogoTint::ThemeInk, IconTone::Muted) => c_text_faint(),
        (LogoTint::Brand { dark: d, light: l }, IconTone::Active) => {
            if dark {
                d
            } else {
                l
            }
        }
        (LogoTint::Brand { dark: d, light: l }, IconTone::Subtle) => {
            let c = if dark { d } else { l };
            Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 215)
        }
        (LogoTint::Brand { .. }, IconTone::Muted) => c_text_faint(),
    }
}

/// Two-letter monogram + brand tint for every provider (used as fallback if SVG loaders are absent).
pub fn provider_badge(kind: LlmProviderKind) -> (&'static str, Color32) {
    match kind {
        LlmProviderKind::ClaudeCodeAcp => ("CC", Color32::from_rgb(217, 119, 87)),
        LlmProviderKind::CodexAcp => ("CX", Color32::from_rgb(122, 157, 255)),
        LlmProviderKind::AntigravityAcp => ("AG", Color32::from_rgb(96, 152, 245)),
        LlmProviderKind::CursorAcp => ("CU", Color32::from_rgb(156, 163, 175)),
        LlmProviderKind::CopilotAcp => ("GH", Color32::from_rgb(139, 148, 158)),
        LlmProviderKind::OpenCodeAcp => ("OC", Color32::from_rgb(148, 163, 184)),
        LlmProviderKind::MuseCodeAcp => ("MC", Color32::from_rgb(0, 130, 251)),
        LlmProviderKind::Router => ("RT", Color32::from_rgb(167, 139, 250)),
        LlmProviderKind::Orchestrator => ("TM", Color32::from_rgb(56, 189, 248)),
        LlmProviderKind::LocalHf => ("HF", Color32::from_rgb(245, 158, 11)),
        LlmProviderKind::RemoteHf => ("RH", Color32::from_rgb(251, 146, 60)),
        LlmProviderKind::Ollama => ("OL", Color32::from_rgb(56, 189, 248)),
        LlmProviderKind::LmStudio => ("LM", Color32::from_rgb(129, 140, 248)),
        LlmProviderKind::LlamaCpp => ("LC", Color32::from_rgb(52, 211, 153)),
        LlmProviderKind::GptCodex => ("GC", Color32::from_rgb(16, 163, 127)),
        LlmProviderKind::OpenAi => ("OA", Color32::from_rgb(16, 163, 127)),
        LlmProviderKind::OpenRouter => ("OR", Color32::from_rgb(192, 132, 252)),
        LlmProviderKind::CustomAnthropic => ("AN", Color32::from_rgb(217, 119, 87)),
        LlmProviderKind::AzureOpenAi => ("AZ", Color32::from_rgb(14, 165, 233)),
        LlmProviderKind::OpenCodeGo => ("OG", Color32::from_rgb(56, 189, 248)),
        LlmProviderKind::MetaMuse => ("MM", Color32::from_rgb(0, 129, 251)),
    }
}

/// Paint `kind`'s SVG logo aspect-fitted inside `rect`.
///
/// Returns `true` if the SVG texture is ready (or still pending a decode), or `false` if no
/// SVG loader is installed in `ctx` (e.g. bare unit tests), allowing callers to fall back.
pub fn paint_provider_logo(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    kind: LlmProviderKind,
    tone: IconTone,
) -> bool {
    let asset = logo_asset(kind);
    let source = ImageSource::Bytes {
        uri: Cow::Borrowed(asset.uri),
        bytes: Bytes::Static(asset.bytes),
    };
    let image = Image::new(source);
    match image.load_for_size(ctx, rect.size()) {
        Ok(TexturePoll::Ready { texture }) => {
            let fitted = fit_aspect(rect, texture.size);
            let tint = resolved_tint(asset.tint, tone);
            let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            painter.image(texture.id, fitted, uv, tint);
            true
        }
        Ok(TexturePoll::Pending { .. }) => {
            ctx.request_repaint();
            true
        }
        Err(_) => false,
    }
}

/// Paint `kind`'s logo inside `rect`, falling back to its rounded-square monogram if SVG
/// loaders are unavailable in `ctx`.
pub fn paint_provider_icon(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    kind: LlmProviderKind,
    tone: IconTone,
) {
    if paint_provider_logo(ctx, painter, rect, kind, tone) {
        return;
    }
    let (monogram, tint) = provider_badge(kind);
    let strong = tone == IconTone::Active;
    let alpha = if strong { 38 } else { 22 };
    painter.rect(
        rect,
        CornerRadius::same((rect.height() * 0.3) as u8),
        Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), alpha),
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 80),
        ),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        monogram,
        egui::FontId::new((rect.height() * 0.5).clamp(8.5, 13.0), strong_font()),
        if tone == IconTone::Muted {
            c_text_faint()
        } else {
            tint
        },
    );
}

fn fit_aspect(bounds: Rect, intrinsic: Vec2) -> Rect {
    if intrinsic.x <= 0.0 || intrinsic.y <= 0.0 {
        return bounds;
    }
    let scale = (bounds.width() / intrinsic.x).min(bounds.height() / intrinsic.y);
    Rect::from_center_size(bounds.center(), intrinsic * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_provider_svgs_decode_through_egui_resvg() {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);

        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            for kind in LlmProviderKind::ALL {
                let asset = logo_asset(kind);
                let source = ImageSource::Bytes {
                    uri: Cow::Borrowed(asset.uri),
                    bytes: Bytes::Static(asset.bytes),
                };
                let poll = Image::new(source)
                    .load_for_size(ui.ctx(), egui::vec2(24.0, 24.0))
                    .unwrap_or_else(|e| panic!("failed to decode SVG for {kind:?}: {e}"));
                match poll {
                    TexturePoll::Ready { texture } => {
                        assert!(
                            texture.size.x > 0.0 && texture.size.y > 0.0,
                            "empty texture for {kind:?}"
                        );
                    }
                    TexturePoll::Pending { .. } => {
                        panic!("static SVG bytes unexpectedly pending for {kind:?}");
                    }
                }
            }
        });
    }

    #[test]
    #[ignore = "UI review artifact; run with --ignored"]
    fn render_provider_icons_review() {
        for theme_id in ["dark", "light"] {
            let mut setup_done = false;
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(840.0, 560.0))
                .with_pixels_per_point(2.0)
                .wgpu()
                .build_ui(move |ui| {
                    if !setup_done {
                        crate::theme::apply_theme(ui.ctx(), theme_id);
                        egui_extras::install_image_loaders(ui.ctx());
                        setup_done = true;
                        return;
                    }
                    egui::Frame::new()
                        .fill(crate::theme::c_bg_main())
                        .inner_margin(egui::Margin::same(18))
                        .show(ui, |ui| {
                            ui.label(crate::theme::strong_rich(
                                format!("Provider Logos ({theme_id})"),
                                crate::theme::FS_H1,
                                crate::theme::c_text_strong(),
                            ));
                            ui.add_space(12.0);
                            egui::Grid::new(("icons_grid", theme_id))
                                .spacing(egui::vec2(14.0, 14.0))
                                .show(ui, |ui| {
                                    for (i, kind) in LlmProviderKind::ALL.iter().enumerate() {
                                        egui::Frame::new()
                                            .fill(crate::theme::c_bg_elevated())
                                            .stroke(Stroke::new(
                                                1.0,
                                                crate::theme::c_border_subtle(),
                                            ))
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(egui::Margin::symmetric(10, 8))
                                            .show(ui, |ui| {
                                                ui.set_min_width(142.0);
                                                ui.horizontal(|ui| {
                                                    let (rect, _) = ui.allocate_exact_size(
                                                        egui::vec2(30.0, 30.0),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().rect(
                                                        rect,
                                                        CornerRadius::same(7),
                                                        crate::theme::c_bg_elevated_2(),
                                                        Stroke::new(1.0, crate::theme::c_border()),
                                                        egui::StrokeKind::Inside,
                                                    );
                                                    let icon = Rect::from_center_size(
                                                        rect.center(),
                                                        egui::vec2(19.0, 19.0),
                                                    );
                                                    paint_provider_icon(
                                                        ui.ctx(),
                                                        ui.painter(),
                                                        icon,
                                                        *kind,
                                                        IconTone::Active,
                                                    );
                                                    ui.add_space(6.0);
                                                    ui.label(
                                                        egui::RichText::new(kind.label())
                                                            .size(crate::theme::FS_SMALL)
                                                            .color(crate::theme::c_text_strong()),
                                                    );
                                                });
                                            });
                                        if i % 4 == 3 {
                                            ui.end_row();
                                        }
                                    }
                                });
                        });
                });
            harness.run_steps(4);
            harness
                .render()
                .unwrap()
                .save(format!("/tmp/oxi-provider-icons-{theme_id}.png"))
                .unwrap();
        }
    }
}
