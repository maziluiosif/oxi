//! Editor tab strip and tab-level actions.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, FontId, Frame, Layout, Margin, Ui};

use crate::theme::*;
use crate::ui::chrome::icon_glyph_rich;

use super::super::layout::TabKey;
use super::super::{OxiApp, state::FileOperation};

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
    /// The editor's header row: the Markdown preview toggle, the side-by-side chat and New
    /// File. The open files, diffs and commits are tabs of the strip above (see `file_tabs`),
    /// with back / forward at its left. A worktree without a strip gets a Chat pill, back /
    /// forward through the editor's locations and a list of its open documents here instead.
    pub(super) fn render_editor_tabs(&mut self, ui: &mut Ui) {
        let mut toggle_preview = None;
        let mut select_document = None;
        let mut close_all = false;
        let mut new_file = false;
        let mut navigate_back = false;
        let mut navigate_forward = false;
        let can_go_back = !self.conv.editor.navigation_back.is_empty();
        let can_go_forward = !self.conv.editor.navigation_forward.is_empty();
        let right_sidebar_open = self.conv.right_sidebar.open;
        let split_rendered = self.conv.editor.split_rendered;
        let split_with_chat = self.conv.editor.split_with_chat;
        let split_fits = self.conv.editor.split_fits;
        // Beside the chat the row is the top of its column, under the window's right controls;
        // otherwise the header and the strip sit above it.
        let under_right_controls = split_rendered && !right_sidebar_open;
        let strip = self.strip_tabs(self.conv.active_workspace).is_some();
        let active_key = self.active_session_key();
        let chat_streaming =
            self.active_waiting_response() || self.session_has_acp_background_tools(active_key);
        let chat_needs_approval = self
            .run_state(active_key)
            .is_some_and(|r| r.pending_approval.is_some());
        let chat_unseen = self.chat_unseen(active_key.workspace_idx, active_key.session_idx);
        let mut return_to_chat = false;
        let mut set_split_chat: Option<bool> = None;
        let active_index = self.conv.editor.active;
        let active_document = self.conv.editor.active_document();
        // A diff shows the file's changes, not its preview.
        let markdown = active_document
            .filter(|document| document.diff.is_none() && document.supports_markdown_preview());
        let preview_on = markdown.is_some_and(|document| document.markdown_preview_open);
        // Without a strip, the open documents are listed under "⌄" here.
        let document_names: Vec<String> = if strip {
            Vec::new()
        } else {
            let paths: Vec<&Path> = self
                .conv
                .editor
                .documents
                .iter()
                .map(|document| {
                    if document.is_scratchpad {
                        Path::new("Scratchpad")
                    } else {
                        document.path.as_path()
                    }
                })
                .collect();
            disambiguated_tab_labels(&paths)
        };

        Frame::new()
            .fill(c_bg_elevated_2())
            .inner_margin(Margin::symmetric(6, 0))
            .show(ui, |ui| {
                ui.set_height(crate::ui::window_chrome::CHAT_HEADER_H);
                // Not `ui.horizontal`: that caps the row at `interact_size.y`.
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if !strip {
                        if !split_rendered {
                            if editor_chat_pill(
                                ui,
                                chat_streaming,
                                chat_needs_approval,
                                chat_unseen,
                            )
                            .clicked()
                            {
                                return_to_chat = true;
                            }
                            ui.add_space(4.0);
                        }
                        let back = crate::ui::chrome::icon_button_plain_enabled(
                            ui,
                            ICON_CHEVRON_LEFT,
                            26.0,
                            false,
                            can_go_back,
                        )
                        .on_hover_text("Navigate back");
                        navigate_back = back.clicked();
                        let forward = crate::ui::chrome::icon_button_plain_enabled(
                            ui,
                            ICON_CHEVRON_RIGHT,
                            26.0,
                            false,
                            can_go_forward,
                        )
                        .on_hover_text("Navigate forward");
                        navigate_forward = forward.clicked();
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if under_right_controls {
                            // The title-bar right sidebar toggle sits over the top-right corner.
                            ui.add_space(crate::ui::window_chrome::RIGHT_CONTROLS_W);
                        }
                        if markdown.is_some()
                            && text_toggle_button(ui, "Preview", preview_on)
                                .on_hover_text(if preview_on {
                                    "Show the Markdown source"
                                } else {
                                    "Show the Markdown preview · includes unsaved changes"
                                })
                                .clicked()
                        {
                            toggle_preview = active_index;
                        }
                        if !strip {
                            // Frameless like the neighbouring buttons: a boxed button here read
                            // as a stray rectangle at the end of the row.
                            egui::containers::menu::MenuButton::from_button(
                                egui::Button::new(icon_glyph_rich(
                                    ICON_ANGLE_DOWN,
                                    FS_SMALL,
                                    c_text_muted(),
                                ))
                                .frame(false)
                                .min_size(egui::vec2(24.0, CONTROL_HEIGHT)),
                            )
                            .ui(ui, |ui| {
                                ui.set_min_width(180.0);
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                for (index, name) in document_names.iter().enumerate() {
                                    if ui
                                        .selectable_label(active_index == Some(index), name)
                                        .clicked()
                                    {
                                        select_document = Some(index);
                                        ui.close();
                                    }
                                }
                                if !document_names.is_empty() {
                                    ui.separator();
                                    if ui.button("Close all tabs").clicked() {
                                        close_all = true;
                                        ui.close();
                                    }
                                }
                            })
                            .0
                            .on_hover_text("Open files");
                        }
                        // Shown on only while the split really is on screen; without room it
                        // is disabled and says why rather than lighting up with no chat.
                        let split_on = split_with_chat && split_fits;
                        let split_label = if split_on {
                            "Hide side-by-side chat"
                        } else {
                            "Show chat next to editor"
                        };
                        if ui
                            .add_enabled_ui(split_fits, |ui| {
                                crate::ui::chrome::split_pane_button(
                                    ui,
                                    split_label,
                                    split_on,
                                    true,
                                )
                            })
                            .inner
                            .on_hover_text(split_label)
                            .on_disabled_hover_text(
                                "Needs a wider window: close a side panel to make room",
                            )
                            .clicked()
                            && split_fits
                        {
                            set_split_chat = Some(!split_on);
                        }
                        if crate::ui::chrome::icon_button_plain(ui, ICON_PLUS, 26.0, false)
                            .on_hover_text("New file")
                            .clicked()
                        {
                            new_file = true;
                        }
                    });
                });
            });
        if return_to_chat {
            self.conv.editor.split_with_chat = false;
            self.reveal_chat_view();
            self.conv.composer.focus_next_frame = true;
        }
        if let Some(on) = set_split_chat {
            self.conv.editor.split_with_chat = on;
        }
        if new_file {
            let root = PathBuf::from(&self.active_workspace().root_path);
            self.start_file_operation(FileOperation::NewFile(root));
        }
        if navigate_back {
            self.navigate_editor_history(false);
        } else if navigate_forward {
            self.navigate_editor_history(true);
        }
        if let Some(index) = select_document {
            self.select_editor_tab(index);
        }
        if let Some(index) = toggle_preview {
            let document = &mut self.conv.editor.documents[index];
            document.markdown_preview_open = !document.markdown_preview_open;
            self.conv.editor.focus_editor_next_frame = !document.markdown_preview_open;
        }
        if close_all {
            self.request_close_all_editor_tabs();
        }
    }

    /// Show document `index` as the active tab, as a click on it does.
    fn select_editor_tab(&mut self, index: usize) {
        self.conv.editor.git_full_highlight_path = None;
        self.show_document(index);
        self.conv.editor.focus_editor_next_frame = true;
        if let Some(path) = self
            .conv
            .editor
            .documents
            .get(index)
            .filter(|document| !document.is_scratchpad)
            .map(|document| document.path.clone())
        {
            self.reveal_editor_file_in_explorer(&path);
        }
    }

    /// Sublime's Ctrl+Tab in the editor: the next (or previous) document tab, wrapping.
    pub(crate) fn cycle_editor_tab(&mut self, back: bool) {
        let count = self.conv.editor.documents.len();
        let Some(active) = self.conv.editor.active.filter(|_| count > 1) else {
            return;
        };
        let next = if back {
            (active + count - 1) % count
        } else {
            (active + 1) % count
        };
        self.select_editor_tab(next);
    }

    /// Sublime's keys while a document shows: Jump Back / Forward through the navigation
    /// history. A worktree without tabs (the strip steps and picks tabs, chats and files alike)
    /// also gets Cmd+Shift+] / [ for the next / previous document (Ctrl+Tab everywhere) and
    /// Cmd+1…9 (Alt+1…9 elsewhere) for the nth, 9 being the last.
    pub(crate) fn handle_editor_tab_keys(&mut self, ctx: &egui::Context) {
        use egui::Event;
        if self.conv.editor.active.is_none()
            || super::chord_pending(ctx)
            || self.conv.settings_page.open
            || self.conv.editor.file_picker_open
        {
            return;
        }
        let mac = cfg!(target_os = "macos");
        let strip = self.strip_tabs(self.conv.active_workspace).is_some();
        let step = ctx.input_mut(|input| {
            let position = input.events.iter().position(|event| {
                let Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    return false;
                };
                tab_key(*key, *physical_key, *modifiers, mac).is_some_and(|shortcut| {
                    !strip || matches!(shortcut, TabShortcut::Back | TabShortcut::Forward)
                })
            })?;
            let Event::Key {
                key,
                physical_key,
                modifiers,
                ..
            } = input.events.remove(position)
            else {
                return None;
            };
            tab_key(key, physical_key, modifiers, mac)
        });
        let count = self.conv.editor.documents.len();
        match step {
            Some(TabShortcut::Next) => self.cycle_editor_tab(false),
            Some(TabShortcut::Previous) => self.cycle_editor_tab(true),
            Some(TabShortcut::Back) => self.navigate_editor_history(false),
            Some(TabShortcut::Forward) => self.navigate_editor_history(true),
            Some(TabShortcut::Nth(n)) if count > 0 => {
                let index = if n == 9 { count - 1 } else { n - 1 };
                if index < count {
                    self.select_editor_tab(index);
                }
            }
            _ => {}
        }
    }

    /// Cmd/Ctrl+W: close the file, untitled, diff or commit tab in front (asking first when it
    /// has unsaved edits no other tab shows). Without a strip, the active document.
    pub(crate) fn close_active_editor_tab(&mut self) {
        match self.front_tab() {
            Some((
                tab,
                TabKey::File(_)
                | TabKey::Untitled(_)
                | TabKey::Scratchpad
                | TabKey::Diff { .. }
                | TabKey::Commit(_),
            )) => {
                // A file tab closes even before its document has loaded (or when it failed to).
                self.request_close_tab(tab);
            }
            _ => {
                if let Some(index) = self.conv.editor.active {
                    self.request_close_editor_tab(index);
                }
            }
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

/// A tab-switching shortcut. (A tab's identity key is `layout::TabKey`.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabShortcut {
    Next,
    Previous,
    /// Sublime's Jump Back / Jump Forward through the navigation history.
    Back,
    Forward,
    /// 1-based; 9 means the last tab.
    Nth(usize),
}

fn tab_key(
    key: egui::Key,
    physical_key: Option<egui::Key>,
    modifiers: egui::Modifiers,
    mac: bool,
) -> Option<TabShortcut> {
    use egui::Key;
    let physical = physical_key.unwrap_or(key);
    // Jump Back / Forward: Ctrl+- on macOS, Alt+- elsewhere; with Shift, forward.
    let jump = if mac {
        modifiers.ctrl && !modifiers.mac_cmd && !modifiers.alt
    } else {
        modifiers.alt && !modifiers.ctrl
    };
    if jump && physical == Key::Minus {
        return Some(if modifiers.shift {
            TabShortcut::Forward
        } else {
            TabShortcut::Back
        });
    }
    if mac {
        let cmd = modifiers.mac_cmd && !modifiers.ctrl;
        if cmd && modifiers.shift && !modifiers.alt {
            return match physical {
                Key::CloseBracket => Some(TabShortcut::Next),
                Key::OpenBracket => Some(TabShortcut::Previous),
                _ => None,
            };
        }
        // ⌥⌘→ / ← step the sidebar's rows, whatever shows.
        if cmd && !modifiers.alt && !modifiers.shift {
            return digit(physical).map(TabShortcut::Nth);
        }
        return None;
    }
    // Ctrl+PgDn / PgUp step the sidebar's rows, whatever shows.
    if modifiers.alt && !modifiers.ctrl && !modifiers.shift {
        return digit(physical).map(TabShortcut::Nth);
    }
    None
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

/// Pinned "Chat" pill on the left of the editor tab bar so returning to the active conversation
/// never requires closing open files or hunting through the sidebar. Shows live agent status.
fn editor_chat_pill(
    ui: &mut Ui,
    streaming: bool,
    needs_approval: bool,
    unseen_completion: bool,
) -> egui::Response {
    let label = if needs_approval {
        "Chat · Approval"
    } else {
        "Chat"
    };
    let font = FontId::proportional(FS_SMALL);
    let galley =
        ui.fonts_mut(|f| f.layout_no_wrap(label.to_owned(), font, egui::Color32::PLACEHOLDER));
    let indicator_w = 14.0;
    let width = galley.size().x + indicator_w + 18.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(width, CONTROL_HEIGHT), egui::Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let hovered = resp.hovered() || resp.has_focus();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let radius = egui::CornerRadius::same(RADIUS_CHIP);
    let (fill, border, text_col) = if needs_approval {
        let pulse = if ui.input(|i| i.focused) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(60));
            (0.5 + 0.5 * (ui.input(|i| i.time) * 3.6).sin()) as f32
        } else {
            0.7
        };
        (
            blend_color(c_info_bg(), c_accent(), 0.16 + 0.14 * pulse),
            c_accent().gamma_multiply(0.55 + 0.45 * pulse),
            c_text_strong(),
        )
    } else if hovered {
        (c_row_hover(), egui::Color32::TRANSPARENT, c_text_strong())
    } else {
        // Frameless at rest, like the chat header's buttons: only an approval request earns
        // the box, so it stands out when it shows.
        (
            egui::Color32::TRANSPARENT,
            egui::Color32::TRANSPARENT,
            c_text(),
        )
    };
    ui.painter().rect_filled(rect, radius, fill);
    if border != egui::Color32::TRANSPARENT {
        ui.painter().rect_stroke(
            rect,
            radius,
            egui::Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &resp, radius);
    let icon_center = egui::pos2(rect.left() + 12.0, rect.center().y);
    if needs_approval {
        ui.painter().circle_filled(icon_center, 3.5, c_accent());
    } else if streaming {
        let angle = (ui.input(|i| i.time) * 5.0) as f32;
        let r = 4.5;
        let p = egui::pos2(
            icon_center.x + r * angle.cos(),
            icon_center.y + r * angle.sin(),
        );
        ui.painter()
            .circle_stroke(icon_center, r, egui::Stroke::new(1.2, c_border()));
        ui.painter().circle_filled(p, 1.8, c_accent());
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    } else if unseen_completion {
        ui.painter().circle_filled(icon_center, 3.5, c_accent());
    } else {
        ui.painter().text(
            icon_center,
            egui::Align2::CENTER_CENTER,
            ICON_CHEVRON_LEFT,
            FontId::new(FS_TINY, icon_font()),
            if hovered { c_accent() } else { c_text_muted() },
        );
    }
    ui.painter().galley(
        egui::pos2(rect.left() + 21.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_col,
    );
    let hover = if needs_approval {
        "Agent is waiting for approval — return to chat"
    } else if streaming {
        "Agent is working — return to chat (keeps editor tabs open)"
    } else {
        "Return to chat (keeps editor tabs open)"
    };
    resp.on_hover_text(hover)
}

#[cfg(test)]
mod tab_key_tests {
    use super::{TabShortcut, tab_key};
    use eframe::egui::{Key, Modifiers};

    #[test]
    fn sublime_tab_bindings() {
        let cmd = Modifiers::MAC_CMD.plus(Modifiers::COMMAND);
        let shifted = cmd.plus(Modifiers::SHIFT);
        // Shift+] arrives as `}` on a US layout; the physical key is still `]`.
        assert_eq!(
            tab_key(
                Key::CloseCurlyBracket,
                Some(Key::CloseBracket),
                shifted,
                true
            ),
            Some(TabShortcut::Next)
        );
        assert_eq!(
            tab_key(Key::OpenBracket, None, shifted, true),
            Some(TabShortcut::Previous)
        );
        assert_eq!(
            tab_key(Key::Num3, None, cmd, true),
            Some(TabShortcut::Nth(3))
        );
        // Cmd+] alone is Indent.
        assert_eq!(tab_key(Key::CloseBracket, None, cmd, true), None);
        assert_eq!(
            tab_key(Key::ArrowLeft, None, cmd.plus(Modifiers::ALT), true),
            None,
            "⌥⌘← steps the sidebar's rows"
        );
        assert_eq!(
            tab_key(
                Key::PageDown,
                None,
                Modifiers::CTRL.plus(Modifiers::COMMAND),
                false
            ),
            None,
            "Ctrl+PgDn steps the sidebar's rows"
        );
        assert_eq!(
            tab_key(Key::Num9, None, Modifiers::ALT, false),
            Some(TabShortcut::Nth(9))
        );
    }
}

#[cfg(test)]
mod tab_tests {
    use super::*;
    use crate::app::state::{EditorDocument, EditorState};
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

    fn editor() -> EditorState {
        EditorState {
            documents: ["a", "b", "c", "d"]
                .map(|path| EditorDocument {
                    preview: None,
                    pinned: false,
                    markdown_preview_open: false,
                    path: path.into(),
                    is_scratchpad: false,
                    untitled: None,
                    content: String::new(),
                    saved_content: String::new(),
                    disk_modified: None,
                    externally_modified: false,
                    syntax_state: None,
                    content_revision: 0,
                    dirty: false,
                    layout_cache: Default::default(),
                    minimap_cache: None,
                    viewport_width_bits: None,
                    viewport_anchor_line: 0,
                    media: None,
                    diff: None,
                    view: Default::default(),
                })
                .into(),
            ..Default::default()
        }
    }

    #[test]
    fn close_all_tabs_prompts_and_saves_only_unpinned_tabs() {
        use crate::app::state::EditorPrompt;

        struct TestRoot(PathBuf);
        impl Drop for TestRoot {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = TestRoot(crate::fsutil::unique_temp_path(
            &std::env::temp_dir(),
            "oxi-close-all",
            "d",
        ));
        std::fs::create_dir(&root.0).unwrap();
        let pinned = root.0.join("pinned.txt");
        let unpinned = root.0.join("unpinned.txt");
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.editor = editor();
        for (index, path) in [pinned.clone(), unpinned.clone()].into_iter().enumerate() {
            std::fs::write(&path, "original\n").unwrap();
            let document = &mut app.conv.editor.documents[index];
            document.path = path;
            document.pinned = index == 0;
            document.saved_content = "original\n".into();
            document.content = "edited\n".into();
            document.dirty = true;
        }
        app.conv.editor.active = Some(0);
        app.request_close_all_editor_tabs();
        assert!(matches!(
            app.conv.editor.prompt,
            Some(EditorPrompt::CloseAll)
        ));
        assert_eq!(app.conv.editor.documents.len(), 4);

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
        assert_eq!(std::fs::read_to_string(pinned).unwrap(), "original\n");
        assert_eq!(std::fs::read_to_string(unpinned).unwrap(), "edited\n");

        harness.state_mut().request_close_all_editor_tabs();
        assert!(harness.state().conv.editor.prompt.is_none());
        assert_eq!(harness.state().conv.editor.documents.len(), 1);
    }

    #[test]
    fn open_files_menu_stays_compact_without_a_strip() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.editor = editor();
        app.conv.editor.active = Some(0);
        let mut theme_ready = false;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1_000.0, 400.0))
            .build_ui_state(
                |ui, app| {
                    if !theme_ready {
                        crate::theme::apply_theme(ui.ctx(), "dark");
                        theme_ready = true;
                        return;
                    }
                    app.render_editor_tabs(ui);
                },
                app,
            );
        harness.run_steps(3);

        // Without a strip, "⌄" at the end of the editor's header lists the open files.
        harness.get_by_label(ICON_ANGLE_DOWN).click();
        harness.run_steps(3);

        let close_all = harness.get_by_label("Close all tabs").rect();
        assert!(
            close_all.width() < 260.0,
            "open tabs menu inflated to {:.1}px wide",
            close_all.width()
        );
        assert!(
            close_all.height() <= 30.0,
            "Close All Tabs wrapped to {:.1}px tall",
            close_all.height()
        );
    }
}
