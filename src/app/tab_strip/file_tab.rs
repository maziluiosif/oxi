//! A file tab of the strip: the file's icon and name, a dot while it has unsaved changes, a ✕
//! on hover (a pin when pinned), struck through once the file is gone from disk, in italics
//! while it is a preview (a double click keeps it). The scratchpad, untitled buffers, diffs
//! (`x.rs (Working Tree)`) and commits (`Commit a1b2c3d`) draw the same way.

use eframe::egui::{self, FontId, Ui};

use super::super::OxiApp;
use super::super::add_to_chat::add_to_chat_label;
use super::super::file_explorer::{FileTabAction, FileTabLook, file_icon};
use super::tab_shell::{TabShell, label_job};
use super::{StripAction, StripTab, TabState, corner_action};
use crate::theme::*;

impl OxiApp {
    /// One file tab. Returns what it asks for this frame.
    pub(super) fn file_tab(
        &self,
        ui: &mut Ui,
        tab: &StripTab,
        label: &str,
        state: TabState,
    ) -> Option<StripAction> {
        let active = state.active;
        let id = tab.tab();
        let look = self.file_tab_look(tab);
        let (glyph, glyph_color) = match tab {
            StripTab::File { path, .. } => file_icon(path),
            StripTab::Diff { .. } | StripTab::Commit { .. } => (ICON_GIT, c_text_muted()),
            _ => (ICON_FILE, c_text_muted()),
        };
        let text_color = if active { c_text() } else { c_text_muted() };
        let mut job = label_job(label, FontId::proportional(FS_SMALL), text_color, 0.0);
        for section in &mut job.sections {
            if look.gone {
                section.format.strikethrough = egui::Stroke::new(1.0, text_color);
            }
            section.format.italics = look.preview;
        }
        let galley = ui.painter().layout_job(job);
        let cut_short = galley.elided;
        let mut announced = label.to_owned();
        for (on, note) in [
            (look.dirty, ", unsaved"),
            (look.gone, ", deleted"),
            (look.preview, ", preview"),
        ] {
            if on {
                announced.push_str(note);
            }
        }
        let shell = TabShell::new(ui, galley.size().x, &announced, state);
        ui.painter().text(
            shell.icon_center(),
            egui::Align2::CENTER_CENTER,
            glyph,
            FontId::new(FS_SMALL, icon_font()),
            if active {
                glyph_color
            } else {
                glyph_color.gamma_multiply(0.8)
            },
        );
        shell.paint_label(ui, shell.after_icon(), galley, text_color);
        let pinned = self.tab_pinned(self.conv.active_workspace, id);
        let mut action = shell
            .corner(ui, label, pinned, look.dirty)
            .map(|click| corner_action(click, id, StripAction::File(id, FileTabAction::Close)));
        let mut response = shell.response;
        if action.is_none() && response.double_clicked() {
            action = Some(StripAction::File(id, FileTabAction::Promote));
        } else if action.is_none() && response.clicked() {
            action = Some(StripAction::File(id, FileTabAction::Show));
        }
        if let Some(dropped) = self.tab_drop(ui, &response, id, label) {
            action = Some(dropped);
        }
        if response.hovered() {
            // The name helps only where it says more than the tab.
            let mut hover: Vec<String> = match tab {
                StripTab::File { path, .. } | StripTab::Diff { path, .. } => {
                    let path = self.file_tab_path(path);
                    let says_more = label != path && !label.starts_with(&format!("{path} ("));
                    (cut_short || says_more).then_some(path)
                }
                StripTab::Commit { hash, .. } => Some(format!("Commit {hash}")),
                _ => cut_short.then(|| label.to_owned()),
            }
            .into_iter()
            .collect();
            if look.gone && matches!(tab, StripTab::File { .. }) {
                hover.push("Deleted from disk".to_owned());
            }
            if matches!(tab, StripTab::Untitled(..)) {
                hover.push("Not saved yet".to_owned());
            }
            if look.preview {
                hover.push("Preview: double-click to keep it open".to_owned());
            }
            if !hover.is_empty() {
                response = response.on_hover_text(hover.join("\n"));
            }
        }
        crate::ui::chrome::context_menu(&response, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let picked = self.tab_menu(ui, id, pinned).or_else(|| {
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
        item(ui, add_to_chat_label(false), FileTabAction::AddToChat);
    }
    picked
}
