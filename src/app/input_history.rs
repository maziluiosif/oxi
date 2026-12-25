//! Composer input history (↑/↓ navigation like a shell).

use eframe::egui::{self, Response, Ui};

use super::OxiApp;

impl OxiApp {
    /// ArrowUp / ArrowDown while the composer is focused: walk `input_history`.
    /// Only for single-line drafts (or with Cmd/Ctrl held), so multi-line editing
    /// still moves the caret normally.
    pub(crate) fn handle_composer_history_keys(&mut self, ui: &mut Ui, response: &Response) {
        if !response.has_focus() || self.conv.composers.history.is_empty() {
            return;
        }

        let (up, down, force) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.modifiers.command || i.modifiers.ctrl,
            )
        });
        if !up && !down {
            return;
        }

        let single_line = !self.current_composer().input.contains('\n');
        if !single_line && !force {
            return;
        }

        if up {
            match self.current_composer().history_index {
                None => {
                    self.current_composer_mut().history_draft =
                        self.current_composer().input.clone();
                    self.current_composer_mut().history_index = Some(0);
                    if let Some(entry) = self.conv.composers.history.first() {
                        self.current_composer_mut().input = entry.clone();
                    }
                }
                Some(i) => {
                    let next = (i + 1).min(self.conv.composers.history.len().saturating_sub(1));
                    self.current_composer_mut().history_index = Some(next);
                    if let Some(entry) = self.conv.composers.history.get(next) {
                        self.current_composer_mut().input = entry.clone();
                    }
                }
            }
        } else if down {
            match self.current_composer().history_index {
                None => {}
                Some(0) => {
                    self.current_composer_mut().history_index = None;
                    self.current_composer_mut().input =
                        std::mem::take(&mut self.current_composer_mut().history_draft);
                }
                Some(i) => {
                    let next = i.saturating_sub(1);
                    self.current_composer_mut().history_index = Some(next);
                    if let Some(entry) = self.conv.composers.history.get(next) {
                        self.current_composer_mut().input = entry.clone();
                    }
                }
            }
        }
    }
}
