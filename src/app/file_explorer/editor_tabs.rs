//! The editor's Markdown header row, its jump and close keys, and file tab labels.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, FontId, Frame, Layout, Margin, Ui};

use crate::theme::*;

use super::super::OxiApp;

pub(super) fn disambiguated_tab_labels(paths: &[&Path]) -> Vec<String> {
    paths
        .iter()
        .map(|&path| {
            let Some(name) = path.file_name() else {
                return path.display().to_string();
            };
            let mut peers = paths
                .iter()
                .copied()
                .filter(|&other| other != path && other.file_name() == Some(name))
                .peekable();
            if peers.peek().is_none() {
                return name.to_string_lossy().into_owned();
            }
            let components = path.components().collect::<Vec<_>>();
            let mut peers = peers.collect::<Vec<_>>();
            for start in (0..components.len() - 1).rev() {
                let suffix = components[start..].iter().collect::<PathBuf>();
                peers.retain(|other| other.ends_with(&suffix));
                if peers.is_empty() || start == 0 {
                    return suffix
                        .to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/");
                }
            }
            name.to_string_lossy().into_owned()
        })
        .collect()
}

pub(super) fn copy_path_label(root: &Path, path: &Path) -> String {
    if let Ok(relative) = path.strip_prefix(root) {
        return relative.display().to_string();
    }
    if !crate::vfs::is_remote(root)
        && let Ok(canonical_root) = root.canonicalize()
        && let Ok(relative) = path.strip_prefix(canonical_root)
    {
        return relative.display().to_string();
    }
    path.display().to_string()
}

impl OxiApp {
    /// The editor's header row: the Markdown preview toggle, and no row at all for any other
    /// document. The open files, diffs and commits are tabs of the strip above (see
    /// `file_tabs`), with back / forward at its left.
    pub(super) fn render_editor_tabs(&mut self, ui: &mut Ui) {
        let Some(index) = self.conv.editor.active else {
            return;
        };
        let Some(document) = self.conv.editor.documents.get_mut(index) else {
            return;
        };
        // A diff shows the file's changes, not its preview.
        if document.diff.is_some() || !document.supports_markdown_preview() {
            return;
        }
        let preview_on = document.markdown_preview_open;
        let mut toggled = false;
        Frame::new()
            .fill(c_bg_elevated_2())
            .inner_margin(Margin::symmetric(6, 0))
            .show(ui, |ui| {
                ui.set_height(crate::ui::window_chrome::TITLEBAR_H);
                // Not `ui.horizontal`: that caps the row at `interact_size.y`.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    toggled = text_toggle_button(ui, "Preview", preview_on)
                        .on_hover_text(if preview_on {
                            "Show the Markdown source"
                        } else {
                            "Show the Markdown preview · includes unsaved changes"
                        })
                        .clicked();
                });
            });
        if toggled {
            document.markdown_preview_open = !preview_on;
            self.conv.editor.focus_editor_next_frame = preview_on;
        }
    }

    /// Sublime's Jump Back / Forward through the navigation history, while a document shows.
    pub(crate) fn handle_jump_keys(&mut self, ctx: &egui::Context) {
        if self.conv.editor.active.is_none()
            || super::chord_pending(ctx)
            || self.conv.settings_page.open
            || self.conv.editor.file_picker_open
        {
            return;
        }
        let mac = cfg!(target_os = "macos");
        let jump = ctx.input_mut(|input| {
            let (position, jump) = input.events.iter().enumerate().find_map(|(at, event)| {
                let egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    return None;
                };
                Some((at, jump_key(*key, *physical_key, *modifiers, mac)?))
            })?;
            input.events.remove(position);
            Some(jump)
        });
        if let Some(jump) = jump {
            self.navigate_editor_history(jump == Jump::Forward);
        }
    }

    /// Cmd/Ctrl+W: close the file, untitled, scratchpad, diff or commit tab in front (asking
    /// first when it has unsaved edits no other tab shows). A file tab closes even before its
    /// document has loaded, or when it failed to.
    pub(crate) fn close_active_editor_tab(&mut self) {
        if let Some((tab, key)) = self.front_tab()
            && key.in_editor()
        {
            self.request_close_tab(tab);
        }
    }
}

/// A frameless text button of the header that stays lit while `on`. Painted by hand: an
/// `egui::Button` grows by its hover expansion, which nudged the row when the pointer crossed it.
fn text_toggle_button(ui: &mut Ui, label: &str, on: bool) -> egui::Response {
    let galley = ui.fonts_mut(|fonts| {
        fonts.layout_no_wrap(
            label.to_owned(),
            FontId::proportional(FS_SMALL),
            c_text_muted(),
        )
    });
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 16.0, CONTROL_HEIGHT),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), on, label)
    });
    let hovered = response.hovered() || response.has_focus();
    let radius = egui::CornerRadius::same(RADIUS_CHIP);
    if on {
        ui.painter().rect_filled(rect, radius, c_row_active());
    } else if hovered {
        ui.painter().rect_filled(rect, radius, c_row_hover());
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);
    ui.painter().galley_with_override_text_color(
        rect.center() - galley.size() / 2.0,
        galley,
        if on || hovered {
            c_text()
        } else {
            c_text_muted()
        },
    );
    response
}

/// Sublime's Jump Back / Jump Forward through the navigation history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Jump {
    Back,
    Forward,
}

/// Ctrl+- on macOS, Alt+- elsewhere, jumps back; with Shift, forward.
fn jump_key(
    key: egui::Key,
    physical_key: Option<egui::Key>,
    modifiers: egui::Modifiers,
    mac: bool,
) -> Option<Jump> {
    let held = if mac {
        modifiers.ctrl && !modifiers.mac_cmd && !modifiers.alt
    } else {
        modifiers.alt && !modifiers.ctrl
    };
    if !held || physical_key.unwrap_or(key) != egui::Key::Minus {
        return None;
    }
    Some(if modifiers.shift {
        Jump::Forward
    } else {
        Jump::Back
    })
}

/// The digit keys 1…9, in order.
pub(crate) const DIGIT_KEYS: [egui::Key; 9] = [
    egui::Key::Num1,
    egui::Key::Num2,
    egui::Key::Num3,
    egui::Key::Num4,
    egui::Key::Num5,
    egui::Key::Num6,
    egui::Key::Num7,
    egui::Key::Num8,
    egui::Key::Num9,
];

/// The digit 1…9 `key` types.
pub(crate) fn digit(key: egui::Key) -> Option<usize> {
    DIGIT_KEYS.iter().position(|&k| k == key).map(|at| at + 1)
}

#[cfg(test)]
mod jump_key_tests {
    use super::{Jump, jump_key};
    use eframe::egui::{Key, Modifiers};

    #[test]
    fn sublime_jump_bindings() {
        let ctrl_shift = Modifiers::CTRL.plus(Modifiers::SHIFT);
        assert_eq!(
            jump_key(Key::Minus, None, Modifiers::CTRL, true),
            Some(Jump::Back)
        );
        // Shift+- arrives as `_` on a US layout; the physical key is still `-`.
        assert_eq!(
            jump_key(Key::Minus, Some(Key::Minus), ctrl_shift, true),
            Some(Jump::Forward)
        );
        assert_eq!(
            jump_key(Key::Minus, None, Modifiers::ALT, false),
            Some(Jump::Back)
        );
        assert_eq!(
            jump_key(Key::Minus, None, Modifiers::CTRL, false),
            None,
            "Ctrl+- zooms off macOS"
        );
        assert_eq!(jump_key(Key::Num3, None, Modifiers::CTRL, true), None);
    }
}

#[cfg(test)]
mod tab_tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    fn labels(paths: &[&str]) -> Vec<String> {
        let paths = paths.iter().map(Path::new).collect::<Vec<_>>();
        disambiguated_tab_labels(&paths)
    }

    #[test]
    fn tab_labels_only_add_parents_when_needed() {
        assert!(labels(&[]).is_empty());
        assert_eq!(labels(&["src/app/main.rs"]), ["main.rs"]);
        assert_eq!(
            labels(&["src/app/mod.rs", "src/ui/mod.rs", "src/app/main.rs"]),
            ["app/mod.rs", "ui/mod.rs", "main.rs"]
        );
        assert_eq!(
            labels(&["a/x/mod.rs", "b/x/mod.rs", "src/c/mod.rs", "r/x/lib.rs"]),
            ["a/x/mod.rs", "b/x/mod.rs", "c/mod.rs", "lib.rs"]
        );
    }

    #[test]
    fn tab_labels_handle_suffix_paths_repeated_paths_and_unnamed_paths() {
        assert_eq!(
            labels(&[
                "x/mod.rs",
                "src/x/mod.rs",
                "src/x/mod.rs",
                "other/mod.rs",
                "",
            ]),
            [
                "x/mod.rs",
                "src/x/mod.rs",
                "src/x/mod.rs",
                "other/mod.rs",
                ""
            ]
        );
        assert_eq!(labels(&["a/main.rs", "a/main.rs"]), ["main.rs", "main.rs"]);
    }

    #[cfg(unix)]
    #[test]
    fn tab_labels_can_include_the_root() {
        assert_eq!(
            labels(&["/x/mod.rs", "x/mod.rs", "/src/x/mod.rs", "/"]),
            ["/x/mod.rs", "x/mod.rs", "src/x/mod.rs", "/"]
        );
    }

    #[test]
    fn close_all_tabs_prompts_and_saves_only_unpinned_tabs() {
        use super::super::file_tabs::tests::{Folder, app, tab};
        use crate::app::state::EditorPrompt;

        let folder = Folder::new(&["pinned.txt", "unpinned.txt", "clean.txt"]);
        let pinned = folder.join("pinned.txt");
        let unpinned = folder.join("unpinned.txt");
        let mut app = app(&[&folder]);
        app.restore_layouts();
        for path in [&pinned, &unpinned, &folder.join("clean.txt")] {
            app.open_editor_file(path.clone());
        }
        for document in &mut app.conv.editor.documents[..2] {
            document.content = "edited\n".into();
            document.dirty = true;
        }
        let tab = tab(&app, "pinned.txt").tab();
        app.pin_tab(0, tab, true);
        app.show_tab(tab);
        app.request_close_all_editor_tabs();
        assert!(matches!(
            app.conv.editor.prompt,
            Some(EditorPrompt::CloseAll)
        ));
        assert_eq!(app.conv.editor.documents.len(), 3);

        let mut theme_ready = false;
        let mut harness = egui_kittest::Harness::builder().build_ui_state(
            |ui, app| {
                if !theme_ready {
                    crate::theme::apply_theme(ui.ctx(), "dark");
                    theme_ready = true;
                    return;
                }
                app.render_editor_prompt(ui.ctx());
            },
            app,
        );
        harness.run_steps(3);
        assert!(harness.query_by_label(pinned.to_str().unwrap()).is_none());
        assert!(harness.query_by_label(unpinned.to_str().unwrap()).is_some());
        harness.get_by_label("Save all & close").click();
        harness.run_steps(3);

        let editor = &harness.state().conv.editor;
        assert!(editor.prompt.is_none());
        assert_eq!(editor.documents.len(), 1);
        let remaining = editor.active_document().unwrap();
        assert_eq!(remaining.path, pinned);
        assert!(remaining.is_dirty());
        assert_eq!(
            std::fs::read_to_string(pinned).unwrap(),
            "pinned.txt on disk"
        );
        assert_eq!(std::fs::read_to_string(unpinned).unwrap(), "edited\n");

        harness.state_mut().request_close_all_editor_tabs();
        assert!(harness.state().conv.editor.prompt.is_none());
        assert_eq!(harness.state().conv.editor.documents.len(), 1);
    }
}
