//! Shared chrome widgets (sidebar fields, buttons, pill tabs, cards, overlays, …).

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Response, RichText, Sense, Stroke, Ui,
};

use crate::theme::*;

mod buttons;
pub use buttons::*;
mod copy_modal;
pub use copy_modal::*;
mod inputs;
pub use inputs::*;
mod overlays;
pub use overlays::*;
mod primitives;
pub use primitives::*;
mod settings_kit;
pub use settings_kit::*;

/// A keyboard focus ring shared by hand-painted controls. Draw inside their allocation so
/// tightly clipped toolbar and list rows keep the entire ring visible.
pub fn keyboard_focus_ring(ui: &Ui, response: &Response, radius: CornerRadius) {
    if response.has_focus() && ui.is_enabled() {
        ui.painter().rect_stroke(
            response.rect.shrink(1.0),
            radius,
            Stroke::new(1.0, c_accent()),
            egui::StrokeKind::Inside,
        );
    }
}

/// Horizontal rule that matches the subtle border color.
pub fn hairline(ui: &mut Ui) {
    let w = if ui.is_sizing_pass() {
        0.0
    } else {
        ui.available_width()
    };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0, c_border_subtle()),
    );
}

/// A thin tab-close cross, `arm` px from the center to each tip. The icon font's xmark is a
/// heavy solid glyph that looks oversized next to a tab label; this stays light at any DPI.
pub fn paint_close_mark(painter: &egui::Painter, center: egui::Pos2, arm: f32, color: Color32) {
    let stroke = Stroke::new(1.25, color);
    painter.line_segment(
        [
            center + egui::vec2(-arm, -arm),
            center + egui::vec2(arm, arm),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + egui::vec2(-arm, arm),
            center + egui::vec2(arm, -arm),
        ],
        stroke,
    );
}

/// Paint an icon-font glyph centered at `center`. The close icon is drawn as the thin
/// [`paint_close_mark`] cross instead, so every "×" in the app has the same light weight.
pub fn paint_icon_glyph(
    painter: &egui::Painter,
    center: egui::Pos2,
    icon: &str,
    glyph_size: f32,
    color: Color32,
) {
    if icon == ICON_CLOSE {
        paint_close_mark(painter, center, (glyph_size * 0.3).max(2.5), color);
    } else {
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            icon,
            FontId::new(glyph_size, icon_font()),
            color,
        );
    }
}

/// Render `icon` (Nerd-Font glyph) as a leading span followed by `label` text, each laid out with
/// its own font family (icon family + proportional), sharing `color`/`size`. Returned as a layout
/// job so it can be passed straight to [`egui::Button::new`] / [`egui::Label`].
pub fn icon_label_job(icon: &str, label: &str, size: f32, color: Color32) -> egui::WidgetText {
    use egui::WidgetText;
    use egui::text::{LayoutJob, TextFormat};
    if icon.is_empty() {
        return WidgetText::from(RichText::new(label).size(size).color(color));
    }
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    // Center the icon span vertically: the Nerd-Font glyph box has a deeper descent than the
    // proportional text font, so baseline alignment (the `TextFormat::simple` default) leaves
    // the icon visually riding below the label.
    let icon_fmt = TextFormat {
        font_id: FontId::new(size, icon_font()),
        color,
        valign: Align::Center,
        ..Default::default()
    };
    let label_fmt = TextFormat::simple(FontId::proportional(size), color);
    job.append(icon, 0.0, icon_fmt);
    job.append(" ", 0.0, label_fmt.clone());
    job.append(label, 0.0, label_fmt);
    WidgetText::LayoutJob(std::sync::Arc::new(job))
}

/// A shortcut such as `⇧⌘P` laid out for display. The text fonts have no ⌘⇧⌃⌥, so the fallback
/// font drew them small and low; they come from the icon font instead, centered on the keys.
pub fn shortcut_job(shortcut: &str, size: f32, color: Color32) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let text = TextFormat::simple(FontId::proportional(size), color);
    let glyph = TextFormat {
        font_id: FontId::new(size, icon_font()),
        color,
        valign: Align::Center,
        ..Default::default()
    };
    for ch in shortcut.chars() {
        let icon = match ch {
            '⌘' => "\u{f0633}",
            '⌃' => "\u{f0634}",
            '⌥' => "\u{f0635}",
            '⇧' => "\u{f0636}",
            _ => {
                let mut buf = [0u8; 4];
                job.append(ch.encode_utf8(&mut buf), 0.0, text.clone());
                continue;
            }
        };
        job.append(icon, 0.0, glyph.clone());
    }
    job
}

/// Render `icon` with the dedicated icon font family (no trailing label) at the given size/color.
pub fn icon_glyph_rich(icon: &str, size: f32, color: Color32) -> RichText {
    RichText::new(icon)
        .size(size)
        .color(color)
        .font(FontId::new(size, icon_font()))
}
