//! A file tab of the strip: the file's icon and name, a dot while it has unsaved changes, a ✕
//! on hover (a pin when pinned), struck through once the file is gone from disk, in italics
//! while it is a preview (a double click keeps it). The scratchpad, untitled buffers, diffs
//! (`x.rs (Working Tree)`) and commits (`Commit a1b2c3d`) draw the same way.

use eframe::egui::{self, CornerRadius, FontId, Sense, Ui};

use super::super::OxiApp;
use super::super::file_explorer::{FileTabAction, FileTabLook, StripTab, file_icon};
use super::{GAP, ICON, STRIP_H, StripAction, TAB_MAX_W, TAB_PAD_X, pin_button, tab_menu};
use crate::theme::*;

/// Room for the ✕ or the unsaved dot at the right of a file tab.
const CLOSE_SLOT: f32 = 18.0;

impl OxiApp {
    /// One file tab. Returns what it asks for this frame.
    pub(super) fn file_tab(
        &self,
        ui: &mut Ui,
        tab: &StripTab,
        label: &str,
        (active, reveal): (bool, bool),
        splits: (bool, bool),
    ) -> Option<StripAction> {
        let id = tab.tab();
        let look = self.file_tab_look(tab);
        let (glyph, glyph_color) = match tab {
            StripTab::File { path, .. } => file_icon(path),
            StripTab::Diff { .. } | StripTab::Commit { .. } => (ICON_GIT, c_text_muted()),
            _ => (ICON_FILE, c_text_muted()),
        };
        let text_color = if active { c_text() } else { c_text_muted() };
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_owned(),
            FontId::proportional(FS_SMALL),
            text_color,
        );
        for section in &mut job.sections {
            if look.gone {
                section.format.strikethrough = egui::Stroke::new(1.0, text_color);
            }
            section.format.italics = look.preview;
        }
        job.wrap = egui::text::TextWrapping::truncate_at_width(
            TAB_MAX_W - ICON - GAP - CLOSE_SLOT - TAB_PAD_X * 2.0,
        );
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        let width = TAB_PAD_X * 2.0 + ICON + GAP + galley.size().x + CLOSE_SLOT;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, STRIP_H - 4.0), Sense::click_and_drag());
        let mut state = label.to_owned();
        for (on, note) in [
            (look.dirty, ", unsaved"),
            (look.gone, ", deleted"),
            (look.preview, ", preview"),
        ] {
            if on {
                state.push_str(note);
            }
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, &state)
        });
        if active && reveal {
            response.scroll_to_me(None);
        }
        let hovered = ui.rect_contains_pointer(rect) || response.context_menu_opened();
        let fill = if active {
            c_row_active()
        } else if hovered {
            c_row_hover()
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(RADIUS_ROW), fill);
        if active {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
                egui::vec2(rect.width() - 8.0, 2.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(1), c_accent());
        }
        let icon_center = egui::pos2(rect.left() + TAB_PAD_X + ICON / 2.0, rect.center().y);
        ui.painter().text(
            icon_center,
            egui::Align2::CENTER_CENTER,
            glyph,
            FontId::new(FS_SMALL, icon_font()),
            if active {
                glyph_color
            } else {
                glyph_color.gamma_multiply(0.8)
            },
        );
        let text_left = icon_center.x + ICON / 2.0 + GAP;
        ui.painter().galley(
            egui::pos2(text_left, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );

        let close_rect = egui::Rect::from_center_size(
            egui::pos2(
                rect.right() - TAB_PAD_X - CLOSE_SLOT / 2.0 + 6.0,
                rect.center().y,
            ),
            egui::vec2(16.0, 16.0),
        );
        let pinned = self.tab_pinned(self.conv.active_workspace, id);
        let mut action = if pinned {
            // The unsaved dot shows until the pointer is over the tab, then the pin.
            let pin_shown = hovered || !look.dirty;
            let pin = pin_button(ui, response.id.with("pin"), close_rect, label, pin_shown);
            if !pin_shown && !pin.hovered() {
                ui.painter()
                    .circle_filled(close_rect.center(), 3.0, text_color);
            }
            pin.clicked().then_some(StripAction::Pin(id, false))
        } else {
            let close = ui.interact(close_rect, response.id.with("close"), Sense::click());
            close.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    format!("Close {label}"),
                )
            });
            if close.hovered() {
                ui.painter()
                    .rect_filled(close_rect, CornerRadius::same(4), c_row_hover());
            }
            if hovered || (active && !look.dirty) {
                crate::ui::chrome::paint_close_mark(
                    ui.painter(),
                    close_rect.center(),
                    3.0,
                    if close.hovered() {
                        c_text_strong()
                    } else {
                        c_text_muted()
                    },
                );
            } else if look.dirty {
                ui.painter()
                    .circle_filled(close_rect.center(), 3.0, text_color);
            }
            (close.clicked() || response.middle_clicked())
                .then_some(StripAction::File(id, FileTabAction::Close))
        };
        if action.is_none() && response.double_clicked() {
            action = Some(StripAction::File(id, FileTabAction::Promote));
        } else if action.is_none() && response.clicked() {
            action = Some(StripAction::File(id, FileTabAction::Show));
        }
        if let Some(dropped) = self.tab_drop(ui, &response, id) {
            action = Some(dropped);
        }
        let mut hover = match tab {
            StripTab::File { path, .. } if look.gone => {
                format!("{}\nDeleted from disk", path.display())
            }
            StripTab::File { path, .. } | StripTab::Diff { path, .. } => path.display().to_string(),
            StripTab::Commit { hash, .. } => format!("Commit {hash}"),
            StripTab::Untitled(..) => format!("{label}\nNot saved yet"),
            _ => "Scratchpad".to_owned(),
        };
        if look.preview {
            hover.push_str("\nPreview: double-click to keep it open");
        }
        let response = response.on_hover_text(hover);
        response.context_menu(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let picked = tab_menu(ui, id, pinned, splits).or_else(|| {
                ui.separator();
                file_tab_menu(ui, &look).map(|a| StripAction::File(id, a))
            });
            if let Some(picked) = picked {
                action = Some(picked);
                ui.close();
            }
        });
        action
    }
}

/// A file, untitled buffer, scratchpad, diff or commit tab's own menu items, after the ones
/// every tab has.
fn file_tab_menu(ui: &mut Ui, look: &FileTabLook) -> Option<FileTabAction> {
    let mut picked = None;
    let mut item = |ui: &mut Ui, label: &str, action: FileTabAction| {
        if ui.button(label).clicked() {
            picked = Some(action);
        }
    };
    if look.preview {
        item(ui, "Keep Open", FileTabAction::Promote);
    }
    if look.commit {
        item(ui, "Copy Commit Hash", FileTabAction::CopyPath);
    } else if look.diff {
        item(ui, "Open File", FileTabAction::OpenFile);
        item(ui, "Reveal in Explorer", FileTabAction::Reveal);
        item(ui, "Copy Path", FileTabAction::CopyPath);
    } else {
        if look.open {
            item(
                ui,
                if look.scratchpad || look.untitled {
                    "Save As…"
                } else {
                    "Save"
                },
                FileTabAction::Save,
            );
        }
        // The scratchpad and an untitled buffer have no file of their own.
        let file = !look.scratchpad && !look.untitled;
        if file {
            item(ui, "Reveal in Explorer", FileTabAction::Reveal);
        }
        if file && (look.image || look.text) {
            item(ui, "Show Git changes", FileTabAction::GitChanges);
            if look.text {
                item(ui, "Compare with saved", FileTabAction::CompareWithSaved);
            }
        }
        if file {
            item(ui, "Copy Path", FileTabAction::CopyPath);
        }
    }
    picked
}
