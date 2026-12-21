//! Editor tab strip and tab-level actions.

use std::path::{Path, PathBuf};

use eframe::egui::scroll_area::{DragScroll, ScrollBarVisibility, ScrollSource};
use eframe::egui::{self, Align, FontId, Frame, Layout, Margin, ScrollArea, Ui};

use crate::theme::*;
use crate::ui::chrome::icon_glyph_rich;

use super::super::{EditorDocument, OxiApp, state::FileOperation};

const LAST_ACTIVE_TAB: &str = "editor_tabs_last_active";

fn disambiguated_tab_labels(paths: &[&Path]) -> Vec<String> {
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

fn copy_path_label(root: &Path, path: &Path) -> String {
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

#[derive(Clone, Copy)]
enum BulkTabClose {
    All,
    Others(usize),
    RightOf(usize),
}

impl BulkTabClose {
    fn includes(self, index: usize) -> bool {
        match self {
            Self::All => true,
            Self::Others(origin) => index != origin,
            Self::RightOf(origin) => index > origin,
        }
    }
}

struct DocumentTabDrag(PathBuf);

fn document_tab_drop(
    ui: &Ui,
    target: &egui::Response,
    documents: &[EditorDocument],
    index: usize,
) -> Option<(usize, usize)> {
    let pointer = ui.input(|input| input.pointer.interact_pos())?;
    let before = pointer.x < target.rect.center().x;
    let insertion = if before { index } else { index + 1 };
    let destination = |drag: &DocumentTabDrag| {
        let from = documents.iter().position(|doc| doc.path == drag.0)?;
        let to = insertion - usize::from(from < insertion);
        (from != to && documents[from].pinned == documents[index].pinned).then_some((from, to))
    };
    if ui.input(|input| input.pointer.primary_released())
        && let Some(drag) = target.dnd_release_payload::<DocumentTabDrag>()
    {
        return destination(&drag);
    }
    if target
        .dnd_hover_payload::<DocumentTabDrag>()
        .is_some_and(|drag| destination(&drag).is_some())
    {
        let clip = ui.clip_rect();
        let x = if before {
            target.rect.left() + 1.0
        } else {
            target.rect.right() - 1.0
        };
        if clip.width() >= 2.0 {
            ui.painter().vline(
                x.clamp(clip.left() + 1.0, clip.right() - 1.0),
                target.rect.y_range().shrink(7.0),
                egui::Stroke::new(2.0, c_accent()),
            );
        }
    }
    None
}

fn scroll_while_dragging_tabs(ui: &Ui) {
    if !egui::DragAndDrop::has_payload_of_type::<DocumentTabDrag>(ui.ctx()) {
        return;
    }
    if let Some(pointer) = ui.input(|input| input.pointer.hover_pos()) {
        let clip = ui.clip_rect();
        if clip.contains(pointer) {
            const EDGE: f32 = 18.0;
            let left = (EDGE - (pointer.x - clip.left())).max(0.0);
            let right = (EDGE - (clip.right() - pointer.x)).max(0.0);
            if left != right {
                ui.scroll_with_delta_animation(
                    egui::vec2((left - right) * 0.6, 0.0),
                    egui::style::ScrollAnimation::none(),
                );
                ui.ctx().request_repaint();
            }
        }
    }
}

impl OxiApp {
    pub(super) fn render_editor_tabs(&mut self, ui: &mut Ui) {
        let mut select = None;
        let mut close = None;
        let mut select_preview = None;
        let mut close_preview = None;
        let mut save = false;
        let mut reveal = false;
        let mut diff_request: Option<(usize, Option<super::DiffSource>)> = None;
        let mut select_git_diff = false;
        let mut close_git_diff = false;
        let mut bulk_close = None;
        let mut toggle_pin = None;
        let mut reorder = None;
        let mut new_file = false;
        let mut navigate_back = false;
        let mut navigate_forward = false;
        let git_diff_tab = self.conv.diff_view.open && self.conv.git.diff.is_some();
        let git_diff_active = git_diff_tab && self.conv.editor.diff_tab_active;
        let can_go_back = !self.conv.editor.navigation_back.is_empty();
        let can_go_forward = !self.conv.editor.navigation_forward.is_empty();
        let sidebar_open = self.conv.sidebar.open;
        let git_open = self.conv.git_ui.open;
        let split_rendered = self.conv.editor.split_rendered;
        let split_with_chat = self.conv.editor.split_with_chat;
        let split_fits = self.conv.editor.split_fits;
        let editor_touches_left = !sidebar_open && !split_rendered;
        let active_key = self.active_session_key();
        let chat_streaming =
            self.active_waiting_response() || self.session_has_acp_background_tools(active_key);
        let chat_needs_approval = self
            .run_state(active_key)
            .is_some_and(|r| r.pending_approval.is_some());
        let chat_unseen = self
            .run_state(active_key)
            .is_some_and(|r| r.completion_unseen);
        let mut return_to_chat = false;
        let mut set_split_chat: Option<bool> = None;
        let workspace_root = PathBuf::from(&self.active_workspace().root_path);
        let tab_paths = self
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
            .collect::<Vec<_>>();
        let tab_labels = disambiguated_tab_labels(&tab_paths);
        let markdown_available = !git_diff_active
            && self
                .conv
                .editor
                .active_document()
                .is_some_and(|document| document.supports_markdown_preview());
        // The tabs get whatever the right-hand buttons leave, measured last frame (they change
        // with the Markdown Preview button and the git panel), instead of a fixed guess.
        let right_buttons_id = egui::Id::new("editor_tabs_right_buttons_w");
        let right_buttons_w = ui
            .data(|d| d.get_temp::<f32>(right_buttons_id))
            .unwrap_or(if markdown_available { 160.0 } else { 90.0 })
            + if git_open {
                0.0
            } else {
                crate::ui::window_chrome::RIGHT_CONTROLS_W
            };
        let mut right_buttons_used = None;

        Frame::new()
            .fill(c_bg_elevated_2())
            .inner_margin(Margin::symmetric(6, 0))
            .show(ui, |ui| {
                ui.set_height(crate::ui::window_chrome::CHAT_HEADER_H);
                // Not `ui.horizontal`: that caps the row at `interact_size.y`, so the tabs would
                // stop short of the strip's lower edge and a hovered tab would float above it.
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if editor_touches_left {
                        // The top-left window controls (traffic lights on macOS + sidebar toggle)
                        // sit over this corner.
                        ui.add_space(crate::ui::window_chrome::WINDOW_CONTROLS_W);
                    }
                    if !split_rendered {
                        if editor_chat_pill(ui, chat_streaming, chat_needs_approval, chat_unseen)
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
                    if back.clicked() {
                        navigate_back = true;
                    }
                    let forward = crate::ui::chrome::icon_button_plain_enabled(
                        ui,
                        ICON_CHEVRON_RIGHT,
                        26.0,
                        false,
                        can_go_forward,
                    )
                    .on_hover_text("Navigate forward");
                    if forward.clicked() {
                        navigate_forward = true;
                    }

                    let tab_strip_width = (ui.available_width()
                        - right_buttons_w
                        - ui.spacing().item_spacing.x * 2.0)
                        .max(80.0);
                    ScrollArea::horizontal()
                        .id_salt("editor_tabs")
                        .max_width(tab_strip_width)
                        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
                        .scroll_source(ScrollSource {
                            drag: DragScroll::Never,
                            ..ScrollSource::default()
                        })
                        .show(ui, |ui| {
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                for (index, document) in
                                    self.conv.editor.documents.iter().enumerate()
                                {
                                    let name = &tab_labels[index];
                                    let label = match &document.diff {
                                        Some(diff) => std::borrow::Cow::Owned(format!(
                                            "{name} ({})",
                                            diff.source.tab_label()
                                        )),
                                        None => std::borrow::Cow::Borrowed(name.as_str()),
                                    };
                                    let active = !git_diff_active
                                        && !self.conv.editor.markdown_preview_active
                                        && self.conv.editor.active == Some(index);
                                    let tab = editor_tab(
                                        ui,
                                        ui.id().with(("editor_tab", &document.path)),
                                        &label,
                                        active,
                                        !document.is_scratchpad && document.is_dirty(),
                                        EditorTabKind::Document {
                                            pinned: document.pinned,
                                        },
                                    );
                                    let response = tab.response;
                                    if response.drag_started_by(egui::PointerButton::Primary) {
                                        response.dnd_set_drag_payload(DocumentTabDrag(
                                            document.path.clone(),
                                        ));
                                    }
                                    if tab.close_clicked
                                        || (!document.pinned && response.middle_clicked())
                                    {
                                        close = Some(index);
                                    } else if response.clicked() {
                                        select = Some(index);
                                    }
                                    // The path helps only where it says more than the tab.
                                    let tooltip = (response.hovered() && !document.is_scratchpad)
                                        .then(|| {
                                            super::support::display_path(
                                                &workspace_root,
                                                &document.path,
                                            )
                                        })
                                        .filter(|path| tab.elided || **path != *label);
                                    let response = match tooltip {
                                        Some(path) => response.on_hover_text(path),
                                        None => response,
                                    };
                                    crate::ui::chrome::context_menu(&response, |ui| {
                                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                        let save_label = if document.is_scratchpad {
                                            "Save As…"
                                        } else {
                                            "Save"
                                        };
                                        if ui.button(save_label).clicked() {
                                            select = Some(index);
                                            save = true;
                                            ui.close();
                                        }
                                        if !document.is_scratchpad
                                            && ui.button("Reveal in Explorer").clicked()
                                        {
                                            select = Some(index);
                                            reveal = true;
                                            ui.close();
                                        }
                                        if document.diff.is_some() {
                                            if ui.button("Close diff").clicked() {
                                                select = Some(index);
                                                diff_request = Some((index, None));
                                                ui.close();
                                            }
                                        } else if document.media == Some(super::MediaKind::Image) {
                                            if ui.button("Show Git changes").clicked() {
                                                select = Some(index);
                                                diff_request = Some((
                                                    index,
                                                    Some(super::DiffSource::WorkTree),
                                                ));
                                                ui.close();
                                            }
                                        } else if !document.is_scratchpad
                                            && document.media.is_none()
                                        {
                                            if ui.button("Show Git changes").clicked() {
                                                select = Some(index);
                                                diff_request = Some((
                                                    index,
                                                    Some(super::DiffSource::WorkTree),
                                                ));
                                                ui.close();
                                            }
                                            if ui.button("Compare with saved").clicked() {
                                                select = Some(index);
                                                diff_request =
                                                    Some((index, Some(super::DiffSource::Unsaved)));
                                                ui.close();
                                            }
                                        }
                                        if ui.button("Copy relative path").clicked() {
                                            ui.ctx().copy_text(copy_path_label(
                                                &workspace_root,
                                                &document.path,
                                            ));
                                            ui.close();
                                        }
                                        ui.separator();
                                        let pin_label = if document.pinned {
                                            "Unpin tab"
                                        } else {
                                            "Pin tab"
                                        };
                                        if ui.button(pin_label).clicked() {
                                            toggle_pin = Some(index);
                                            ui.close();
                                        }
                                        if ui.button("Close").clicked() {
                                            close = Some(index);
                                            ui.close();
                                        }
                                        if ui
                                            .button("Close others")
                                            .on_hover_text(
                                                "Keeps pinned tabs and tabs with unsaved edits",
                                            )
                                            .clicked()
                                        {
                                            bulk_close = Some(BulkTabClose::Others(index));
                                            ui.close();
                                        }
                                        if ui
                                            .button("Close to the right")
                                            .on_hover_text(
                                                "Keeps pinned tabs and tabs with unsaved edits",
                                            )
                                            .clicked()
                                        {
                                            bulk_close = Some(BulkTabClose::RightOf(index));
                                            ui.close();
                                        }
                                        if ui.button("Close all tabs").clicked() {
                                            bulk_close = Some(BulkTabClose::All);
                                            ui.close();
                                        }
                                    });
                                    let mut drop_target = response;
                                    if document.markdown_preview_open
                                        && document.supports_markdown_preview()
                                    {
                                        let label = format!("{name} (Preview)");
                                        let tab = editor_tab(
                                            ui,
                                            ui.id().with(("markdown_preview_tab", &document.path)),
                                            &label,
                                            !git_diff_active
                                                && self.conv.editor.markdown_preview_active
                                                && self.conv.editor.active == Some(index),
                                            false,
                                            EditorTabKind::Auxiliary,
                                        );
                                        if tab.close_clicked || tab.response.middle_clicked() {
                                            close_preview = Some(index);
                                        } else if tab.response.clicked() {
                                            select_preview = Some(index);
                                        }
                                        let preview = tab.response.on_hover_text(
                                            "Markdown preview · includes unsaved changes",
                                        );
                                        drop_target = drop_target.union(preview);
                                    }
                                    reorder = document_tab_drop(
                                        ui,
                                        &drop_target,
                                        &self.conv.editor.documents,
                                        index,
                                    )
                                    .or(reorder);
                                }
                                scroll_while_dragging_tabs(ui);

                                // Git diff pseudo-tab: keeps the diff one click away from the
                                // editable file tabs instead of replacing the whole chat area.
                                if git_diff_tab {
                                    let label = self.git_diff_tab_label();
                                    let tab = editor_tab(
                                        ui,
                                        ui.id().with("editor_git_diff_tab"),
                                        &label,
                                        git_diff_active,
                                        false,
                                        EditorTabKind::Auxiliary,
                                    );
                                    let response = tab.response;
                                    if tab.close_clicked || response.middle_clicked() {
                                        close_git_diff = true;
                                    } else if response.clicked() {
                                        select_git_diff = true;
                                    }
                                    let hover = self.git_diff_tab_hover();
                                    response.on_hover_text(hover);
                                }
                            });
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !git_open {
                            // The title-bar git panel toggle sits over the top-right corner.
                            ui.add_space(crate::ui::window_chrome::RIGHT_CONTROLS_W);
                        }
                        if markdown_available
                            && text_tab_button(ui, "Preview")
                                .on_hover_text("Open Markdown preview in a separate tab")
                                .clicked()
                        {
                            select_preview = self.conv.editor.active;
                        }
                        // Frameless like the neighbouring buttons: a boxed button here read
                        // as a stray rectangle at the end of the tab strip.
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
                            for (index, name) in tab_labels.iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        !git_diff_active
                                            && !self.conv.editor.markdown_preview_active
                                            && self.conv.editor.active == Some(index),
                                        name,
                                    )
                                    .clicked()
                                {
                                    select = Some(index);
                                    ui.close();
                                }
                            }
                            if !self.conv.editor.documents.is_empty() || git_diff_tab {
                                ui.separator();
                                if ui.button("Close all tabs").clicked() {
                                    bulk_close = Some(BulkTabClose::All);
                                    ui.close();
                                }
                            }
                        })
                        .0
                        .on_hover_text("Open tabs");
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
                        right_buttons_used = Some(ui.max_rect().right() - ui.cursor().max.x);
                    });
                });
            });
        if let Some(used) = right_buttons_used {
            let used = used
                - if git_open {
                    0.0
                } else {
                    crate::ui::window_chrome::RIGHT_CONTROLS_W
                };
            let previous = ui.data(|d| d.get_temp::<f32>(right_buttons_id));
            if previous.is_none_or(|p| (p - used).abs() > 0.5) {
                ui.data_mut(|d| d.insert_temp(right_buttons_id, used));
                ui.ctx().request_repaint();
            }
        }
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
        if let Some(index) = select {
            self.select_editor_tab(index);
        }
        if let Some(index) = select_preview {
            self.conv.editor.documents[index].markdown_preview_open = true;
            self.conv.editor.active = Some(index);
            self.conv.editor.markdown_preview_active = true;
            self.conv.editor.diff_tab_active = false;
            self.conv.editor.focus_editor_next_frame = false;
        }
        if let Some(index) = close_preview {
            self.conv.editor.documents[index].markdown_preview_open = false;
            if self.conv.editor.active == Some(index) {
                self.conv.editor.markdown_preview_active = false;
                self.conv.editor.focus_editor_next_frame = true;
            }
        }
        if select_git_diff {
            self.conv.editor.diff_tab_active = true;
        }
        if close_git_diff {
            self.close_editor_git_diff();
        }
        if save {
            self.save_editor_file(ui.ctx());
        }
        if reveal {
            self.reveal_active_file();
            if let Some(path) = self
                .conv
                .editor
                .active_document()
                .map(|doc| doc.path.clone())
            {
                self.conv.explorer.filter.clear();
                self.conv.explorer.filter_open = false;
                self.reveal_editor_file_in_explorer(&path);
            }
        }
        match diff_request {
            Some((index, Some(source))) => self.open_document_diff(index, source),
            Some((index, None)) => self.close_document_diff(index),
            None => {}
        }
        if let Some(index) = close {
            self.request_close_editor_tab(index);
        } else if let Some(action) = bulk_close {
            self.close_tabs_from_strip(action);
        } else if let Some(index) = toggle_pin {
            let was_active = self.conv.editor.active == Some(index);
            self.conv.editor.toggle_document_pin(index);
            if was_active {
                ui.data_mut(|data| data.remove::<egui::Id>(egui::Id::new(LAST_ACTIVE_TAB)));
            }
        } else if let Some((from, to)) = reorder {
            self.conv.editor.move_document(from, to);
        }
    }

    fn close_tabs_from_strip(&mut self, action: BulkTabClose) {
        if matches!(action, BulkTabClose::All) {
            self.request_close_all_editor_tabs();
            return;
        }
        for index in (0..self.conv.editor.documents.len()).rev() {
            let document = &self.conv.editor.documents[index];
            if action.includes(index)
                && !document.pinned
                && (document.is_scratchpad || !document.is_dirty())
            {
                self.request_close_editor_tab(index);
            }
        }
    }

    /// Show document `index` as the active tab, as a click on it does.
    fn select_editor_tab(&mut self, index: usize) {
        self.conv.editor.git_full_highlight_path = None;
        self.conv.editor.active = Some(index);
        self.conv.editor.diff_tab_active = false;
        self.conv.editor.markdown_preview_active = false;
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

    /// Sublime's tab keys while a document shows: Cmd+Shift+] / [ and Cmd+Alt+Right / Left for
    /// the next / previous tab (Ctrl+PageDown / PageUp elsewhere), Cmd+1…9 (Alt+1…9 elsewhere)
    /// for the nth tab, 9 being the last.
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
                tab_key(*key, *physical_key, *modifiers, mac).is_some()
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
            Some(TabKey::Next) => self.cycle_editor_tab(false),
            Some(TabKey::Previous) => self.cycle_editor_tab(true),
            Some(TabKey::Back) => self.navigate_editor_history(false),
            Some(TabKey::Forward) => self.navigate_editor_history(true),
            Some(TabKey::Nth(n)) if count > 0 => {
                let index = if n == 9 { count - 1 } else { n - 1 };
                if index < count {
                    self.select_editor_tab(index);
                }
            }
            _ => {}
        }
    }

    /// Cmd/Ctrl+W: close whatever tab is showing — the git diff tab, a Markdown preview, or the
    /// active document (asking first when it has unsaved edits).
    pub(crate) fn close_active_editor_tab(&mut self) {
        if self.conv.editor.diff_tab_active {
            self.close_editor_git_diff();
            return;
        }
        let Some(index) = self.conv.editor.active else {
            return;
        };
        if self.conv.editor.markdown_preview_active {
            self.conv.editor.documents[index].markdown_preview_open = false;
            self.conv.editor.markdown_preview_active = false;
            self.conv.editor.focus_editor_next_frame = true;
        } else {
            self.request_close_editor_tab(index);
        }
    }

    /// VS Code-style diff tab title: `stats.py (Working Tree)`, `stats.py (Staged)` or
    /// `Commit 1a2b3c4`.
    fn git_diff_tab_label(&self) -> String {
        let title = self.conv.git.diff.as_ref().map_or("", |(title, _)| title);
        if let Some(hash) = title.strip_prefix("Commit ") {
            return format!("Commit {}", &hash[..hash.len().min(7)]);
        }
        let path = self.conv.git.current_diff_path.as_deref().unwrap_or("diff");
        let file = path.rsplit_once('/').map_or(path, |(_, file)| file);
        if let Some(base) = compare_base(title) {
            format!("{file} (vs {})", crate::git::checkpoint::base_label(base))
        } else if self.conv.git.current_diff_staged == Some(true) {
            format!("{file} (Staged)")
        } else {
            format!("{file} (Working Tree)")
        }
    }

    /// Diff tab tooltip: the full repo-relative path and side (the tab itself only fits the
    /// file name), or the full hash and subject for a commit.
    fn git_diff_tab_hover(&self) -> String {
        let title = self.conv.git.diff.as_ref().map_or("", |(title, _)| title);
        let path = self
            .conv
            .git
            .current_diff_path
            .as_deref()
            .unwrap_or_default();
        if title.starts_with("Commit ") {
            return title.to_owned();
        }
        if let Some(base) = compare_base(title) {
            format!(
                "{path} · Changes since {}",
                crate::git::checkpoint::base_label(base)
            )
        } else if self.conv.git.current_diff_staged == Some(true) {
            format!("{path} · Staged changes")
        } else {
            format!("{path} · Working tree changes")
        }
    }
}

/// The base branch of a branch-compare diff title.
pub(crate) fn compare_base(title: &str) -> Option<&str> {
    let rest = title.strip_prefix(crate::git::COMPARE_TITLE_PREFIX)?;
    rest.split_once(": ").map(|(base, _)| base)
}

/// A frameless text button for the tab strip. Painted by hand: an `egui::Button` grows by
/// its hover expansion, which nudged the strip when the pointer crossed it.
fn text_tab_button(ui: &mut Ui, label: &str) -> egui::Response {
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
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let hovered = response.hovered() || response.has_focus();
    let radius = egui::CornerRadius::same(RADIUS_CHIP);
    if hovered {
        ui.painter().rect_filled(rect, radius, c_row_hover());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);
    ui.painter().galley_with_override_text_color(
        rect.center() - galley.size() / 2.0,
        galley,
        if hovered { c_text() } else { c_text_muted() },
    );
    response
}

struct EditorTab {
    response: egui::Response,
    /// The label didn't fit.
    elided: bool,
    close_clicked: bool,
}

enum EditorTabKind {
    Document { pinned: bool },
    Auxiliary,
}

/// One editor tab: a [`CONTROL_HEIGHT`] chip centered on the strip, like the Chat pill and the
/// terminal's tabs beside it, so the strip has one control height and one text line. The active
/// tab takes the editor's background; a hovered tab lights up within its own outline only.
/// The close button shows on the active and hovered tabs; an unsaved tab shows a dot there
/// instead until hovered.
fn editor_tab(
    ui: &mut Ui,
    id: egui::Id,
    label: &str,
    active: bool,
    dirty: bool,
    kind: EditorTabKind,
) -> EditorTab {
    const PADDING_LEFT: f32 = 10.0;
    const CLOSE_SLOT: f32 = 20.0;
    /// Long file names elide instead of pushing every other tab out of the strip.
    const MAX_LABEL_W: f32 = 180.0;
    let pinned = matches!(kind, EditorTabKind::Document { pinned: true });
    let label_inset = PADDING_LEFT + if pinned { 15.0 } else { 0.0 };
    let right_slot = if pinned { 14.0 } else { CLOSE_SLOT };
    let font = FontId::proportional(FS_SMALL);
    // PLACEHOLDER so the paint-time active/hovered/muted text color applies below.
    let galley = ui.fonts_mut(|fonts| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_owned(),
            font,
            egui::Color32::PLACEHOLDER,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(MAX_LABEL_W);
        fonts.layout_job(job)
    });
    // A short name still gets a tab wide enough to hit comfortably, but no wider: a roomy
    // minimum left most of a short tab empty and pushed later tabs out of view.
    let elided = galley.elided;
    let width =
        (galley.rect.width() + label_inset + right_slot).max(if pinned { 56.0 } else { 72.0 });
    let (_, rect) = ui.allocate_space(egui::vec2(width, ui.available_height()));
    let response = ui.interact(
        rect,
        id,
        match kind {
            EditorTabKind::Document { .. } => egui::Sense::click_and_drag(),
            EditorTabKind::Auxiliary => egui::Sense::click(),
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            label,
        )
    });
    if active {
        // A tab activated from elsewhere (Ctrl+Tab, Goto Anything, the explorer) may sit
        // outside the scrolled strip: bring it into view once, when it becomes the active one.
        let slot = egui::Id::new(LAST_ACTIVE_TAB);
        let previous = ui.data(|data| data.get_temp::<egui::Id>(slot));
        if previous != Some(id) {
            ui.data_mut(|data| data.insert_temp(slot, id));
            ui.scroll_to_rect(rect, None);
        }
    }
    // The close target overlaps the tab; test the whole tab so both share one hover state.
    let hovered = ui.rect_contains_pointer(rect);
    // The whole strip height stays clickable; only the painted chip is CONTROL_HEIGHT tall.
    let body = egui::Rect::from_center_size(
        rect.center(),
        egui::vec2(rect.width(), CONTROL_HEIGHT.min(rect.height())),
    );
    let mid_y = body.center().y;
    let radius = egui::CornerRadius::same(RADIUS_CHIP);
    if active {
        ui.painter().rect_filled(body, radius, c_bg_main());
    } else if hovered {
        // Well short of the active tab's color so a hovered tab next to the active one never
        // reads as one merged shape.
        let fill = c_bg_elevated_2().lerp_to_gamma(c_bg_main(), 0.3);
        ui.painter().rect_filled(body, radius, fill);
    }
    let text_color = if active {
        c_text_strong()
    } else if hovered {
        c_text()
    } else {
        c_text_muted()
    };
    ui.painter().galley(
        egui::pos2(body.left() + label_inset, mid_y - galley.size().y / 2.0),
        galley,
        text_color,
    );

    if pinned {
        ui.painter().text(
            egui::pos2(body.left() + PADDING_LEFT, mid_y),
            egui::Align2::LEFT_CENTER,
            ICON_PIN,
            FontId::new(FS_TINY, icon_font()),
            if active { c_accent() } else { c_text_muted() },
        );
        if dirty {
            ui.painter().circle_filled(
                egui::pos2(body.right() - right_slot / 2.0, mid_y),
                2.5,
                text_color,
            );
        }
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        return EditorTab {
            response,
            elided,
            close_clicked: false,
        };
    }

    let close_rect = egui::Rect::from_center_size(
        egui::pos2(body.right() - CLOSE_SLOT / 2.0, mid_y),
        egui::vec2(16.0, 16.0),
    );
    let close = ui.interact(close_rect, id.with("close"), egui::Sense::click());
    close.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("Close {label}"),
        )
    });
    if close.hovered() {
        ui.painter().rect_filled(
            close_rect,
            egui::CornerRadius::same(4),
            c_bg_elevated_2().lerp_to_gamma(c_text_faint(), 0.25),
        );
    }
    if hovered || active && !dirty {
        crate::ui::chrome::paint_close_mark(
            ui.painter(),
            close_rect.center(),
            3.0,
            if close.hovered() {
                c_text_strong()
            } else if active {
                c_text_muted()
            } else {
                c_text_faint()
            },
        );
    } else if dirty {
        ui.painter().circle_filled(
            close_rect.center(),
            3.0,
            if active { c_text() } else { c_text_muted() },
        );
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    EditorTab {
        response,
        elided,
        close_clicked: close.clicked(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabKey {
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
) -> Option<TabKey> {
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
            TabKey::Forward
        } else {
            TabKey::Back
        });
    }
    if mac {
        let cmd = modifiers.mac_cmd && !modifiers.ctrl;
        if cmd && modifiers.shift && !modifiers.alt {
            return match physical {
                Key::CloseBracket => Some(TabKey::Next),
                Key::OpenBracket => Some(TabKey::Previous),
                _ => None,
            };
        }
        if cmd && modifiers.alt && !modifiers.shift {
            return match key {
                Key::ArrowRight => Some(TabKey::Next),
                Key::ArrowLeft => Some(TabKey::Previous),
                _ => None,
            };
        }
        if cmd && !modifiers.alt && !modifiers.shift {
            return digit(physical).map(TabKey::Nth);
        }
        return None;
    }
    if modifiers.ctrl && !modifiers.alt && !modifiers.shift {
        return match key {
            Key::PageDown => Some(TabKey::Next),
            Key::PageUp => Some(TabKey::Previous),
            _ => None,
        };
    }
    if modifiers.alt && !modifiers.ctrl && !modifiers.shift {
        return digit(physical).map(TabKey::Nth);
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
    use super::{TabKey, tab_key};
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
            Some(TabKey::Next)
        );
        assert_eq!(
            tab_key(Key::OpenBracket, None, shifted, true),
            Some(TabKey::Previous)
        );
        assert_eq!(tab_key(Key::Num3, None, cmd, true), Some(TabKey::Nth(3)));
        // Cmd+] alone is Indent.
        assert_eq!(tab_key(Key::CloseBracket, None, cmd, true), None);
        assert_eq!(
            tab_key(Key::ArrowLeft, None, cmd.plus(Modifiers::ALT), true),
            Some(TabKey::Previous)
        );
        assert_eq!(
            tab_key(
                Key::PageDown,
                None,
                Modifiers::CTRL.plus(Modifiers::COMMAND),
                false
            ),
            Some(TabKey::Next)
        );
        assert_eq!(
            tab_key(Key::Num9, None, Modifiers::ALT, false),
            Some(TabKey::Nth(9))
        );
    }
}

#[cfg(test)]
mod tab_tests {
    use super::*;
    use crate::app::state::EditorState;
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
    fn moving_tabs_preserves_each_selected_document() {
        for (from, to, expected) in [
            (0, 2, ["b", "c", "a", "d"]),
            (3, 0, ["d", "a", "b", "c"]),
            (1, 1, ["a", "b", "c", "d"]),
            (4, 1, ["a", "b", "c", "d"]),
            (2, 4, ["a", "b", "c", "d"]),
        ] {
            for index in 0..4 {
                let mut editor = editor();
                editor.active = Some(index);
                editor.hidden_active = Some(3 - index);
                editor.file_picker_previous_active = Some((index + 1) % 4);
                editor.markdown_preview_active = true;
                let path_at = |editor: &EditorState, index: Option<usize>| {
                    editor.documents[index.unwrap()].path.clone()
                };
                let active = path_at(&editor, editor.active);
                let hidden = path_at(&editor, editor.hidden_active);
                let picker = path_at(&editor, editor.file_picker_previous_active);
                editor.move_document(from, to);
                assert_eq!(
                    editor
                        .documents
                        .iter()
                        .map(|doc| doc.path.as_path())
                        .collect::<Vec<_>>(),
                    expected.map(Path::new)
                );
                assert_eq!(path_at(&editor, editor.active), active);
                assert_eq!(path_at(&editor, editor.hidden_active), hidden);
                assert_eq!(path_at(&editor, editor.file_picker_previous_active), picker);
                assert!(editor.markdown_preview_active);
            }
        }
        let mut editor = editor();
        editor.move_document(1, 3);
        assert_eq!(editor.active, None);
        assert_eq!(editor.hidden_active, None);
        assert_eq!(editor.file_picker_previous_active, None);
    }

    #[test]
    fn toggling_pin_moves_tabs_to_the_group_boundary() {
        let mut editor = editor();
        editor.active = Some(2);
        editor.hidden_active = Some(1);
        editor.file_picker_previous_active = Some(0);
        editor.toggle_document_pin(2);
        editor.toggle_document_pin(3);
        assert_eq!(editor.active, Some(0));
        assert_eq!(editor.hidden_active, Some(3));
        assert_eq!(editor.file_picker_previous_active, Some(2));
        assert_eq!(
            editor
                .documents
                .iter()
                .map(|doc| (doc.path.as_path(), doc.pinned))
                .collect::<Vec<_>>(),
            [
                (Path::new("c"), true),
                (Path::new("d"), true),
                (Path::new("a"), false),
                (Path::new("b"), false)
            ]
        );
        editor.toggle_document_pin(0);
        assert_eq!(editor.active, Some(1));
        assert_eq!(editor.hidden_active, Some(3));
        assert_eq!(editor.file_picker_previous_active, Some(2));
        assert_eq!(editor.documents[0].path, Path::new("d"));
        assert!(editor.documents[0].pinned);
        assert_eq!(editor.documents[1].path, Path::new("c"));
        assert!(!editor.documents[1].pinned);
    }

    #[test]
    fn tab_strip_drag_reorders_only_within_the_same_pin_group() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.editor = editor();
        app.conv.editor.documents[0].pinned = true;
        app.conv.editor.documents[1].pinned = true;
        app.conv.editor.active = Some(0);
        let mut theme_ready = false;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1_000.0, 100.0))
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

        for (from, target, expected) in [
            ("a", "b", ["b", "a", "c", "d"]),
            ("c", "a", ["b", "a", "c", "d"]),
            ("c", "d", ["b", "a", "d", "c"]),
        ] {
            let from = harness.get_by_label(from).rect().center();
            let target = harness.get_by_label(target).rect().center() + egui::vec2(5.0, 0.0);
            harness.event(egui::Event::PointerMoved(from));
            harness.run_steps(1);
            harness.event(egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run_steps(1);
            harness.event(egui::Event::PointerMoved(target));
            harness.run_steps(2);
            harness.event(egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run_steps(2);
            let editor = &harness.state().conv.editor;
            assert_eq!(
                editor
                    .documents
                    .iter()
                    .map(|doc| doc.path.as_path())
                    .collect::<Vec<_>>(),
                expected.map(Path::new)
            );
            assert_eq!(editor.active_document().unwrap().path, Path::new("a"));
        }
    }

    #[test]
    fn tab_strip_bulk_close_preserves_pins_and_unsaved_edits() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        for (action, expected) in [
            (BulkTabClose::Others(3), vec!["a", "c", "d"]),
            (BulkTabClose::RightOf(1), vec!["a", "b", "c"]),
        ] {
            app.conv.editor = editor();
            app.conv.editor.documents[0].pinned = true;
            app.conv.editor.documents[2].dirty = true;
            app.close_tabs_from_strip(action);
            assert_eq!(
                app.conv
                    .editor
                    .documents
                    .iter()
                    .map(|doc| doc.path.as_path())
                    .collect::<Vec<_>>(),
                expected.into_iter().map(Path::new).collect::<Vec<_>>()
            );
            assert!(app.conv.editor.documents[0].pinned);
            assert!(
                app.conv
                    .editor
                    .documents
                    .iter()
                    .any(|doc| doc.path == Path::new("c") && doc.is_dirty())
            );
        }
    }

    #[test]
    fn tab_strip_close_all_prompts_and_saves_only_unpinned_tabs() {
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
        app.close_tabs_from_strip(BulkTabClose::All);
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

        harness.state_mut().close_tabs_from_strip(BulkTabClose::All);
        assert!(harness.state().conv.editor.prompt.is_none());
        assert_eq!(harness.state().conv.editor.documents.len(), 1);
    }

    #[test]
    fn open_tabs_and_tab_context_menus_stay_compact() {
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

        // Open the "Open tabs" dropdown button (chevron icon at the end of the tab strip).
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

        // Dismiss and verify the tab right-click context menu also stays compact.
        harness.key_press(egui::Key::Escape);
        harness.run_steps(2);
        let tab_pos = harness.get_by_label("a").rect().center();
        harness.event(egui::Event::PointerMoved(tab_pos));
        harness.event(egui::Event::PointerButton {
            pos: tab_pos,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        harness.event(egui::Event::PointerButton {
            pos: tab_pos,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(3);

        let tab_menu_close_all = harness.get_by_label("Close all tabs").rect();
        assert!(
            tab_menu_close_all.width() < 260.0,
            "tab context menu inflated to {:.1}px wide",
            tab_menu_close_all.width()
        );
    }
}
