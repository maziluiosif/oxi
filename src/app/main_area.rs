//! Central region layout: sidebar | chat (or editor, diff, settings) | right sidebar, with the
//! draggable separators between them.

use eframe::egui::{self, Color32, Frame, Margin, Sense, Stroke, Ui};

use crate::theme::*;

use super::OxiApp;

/// Chat share of the Chat+Editor split when it has never been dragged (or after a double-click
/// on the splitter).
const CHAT_EDITOR_DEFAULT_RATIO: f32 = 0.46;

/// Popup id of the chat header's project quick-switcher.
fn workspace_switcher_id() -> egui::Id {
    egui::Id::new("chat_header_workspace_switcher")
}

/// One row of the header's project quick-switcher.
struct SwitcherRow {
    wi: usize,
    label: String,
    branch: Option<String>,
    color: Color32,
    /// A linked work tree, drawn indented under its project.
    worktree: bool,
    active: bool,
}

/// What the user picked in the quick-switcher this frame.
enum SwitcherPick {
    Workspace { wi: usize, project: bool },
    RevealExplorer,
}

impl OxiApp {
    /// Central region manual split: sidebar | chat.
    pub(super) fn render_main_area(&mut self, ui: &mut Ui) {
        const SIDEBAR_W_MIN: f32 = 120.0;
        const SIDEBAR_W_MAX: f32 = 520.0;
        let full_h = ui.available_height();

        ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
            ui.set_min_height(full_h);
            ui.spacing_mut().item_spacing.x = 0.0;

            // The chat list holds its order only while it is under the pointer.
            if !self.conv.sidebar.open {
                self.conv.sidebar.held_order = None;
            }
            if self.conv.sidebar.open {
                let w = self.conv.sidebar.width.clamp(SIDEBAR_W_MIN, SIDEBAR_W_MAX);
                // Like the chat/git split below, the sidebar owns an exact column. A long session
                // list can report a wider `min_rect` when its floating scrollbar wakes on hover;
                // letting that propagate through `allocate_ui_with_layout` steals a few pixels
                // from the chat and re-wraps borderline transcript lines.
                let sidebar_rect =
                    egui::Rect::from_min_size(ui.cursor().min, egui::vec2(w, full_h));
                let mut sidebar_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("fixed_left_sidebar")
                        .max_rect(sidebar_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                sidebar_ui.shrink_clip_rect(sidebar_rect);
                Frame::new()
                    .fill(c_bg_sidebar())
                    .inner_margin(Margin {
                        left: 8,
                        right: 8,
                        top: 8 + crate::ui::window_chrome::TITLEBAR_H as i8,
                        bottom: 8,
                    })
                    .show(&mut sidebar_ui, |ui| {
                        ui.set_min_width(ui.max_rect().width());
                        ui.set_min_height(ui.max_rect().height());
                        self.render_sidebar(ui);
                    });
                drop(sidebar_ui);
                ui.advance_cursor_after_rect(sidebar_rect);
                self.render_sidebar_resize_sep(ui, full_h, SIDEBAR_W_MIN, SIDEBAR_W_MAX);
            }

            let right_open = self.conv.right_sidebar.open;
            let right_w = if right_open {
                self.conv.right_sidebar.clamped_width()
            } else {
                0.0
            };
            let browser_open = self.conv.browser_ui.open;
            let browser_w = if browser_open {
                self.conv.browser_ui.width.clamp(
                    crate::app::browser_panel::BROWSER_W_MIN,
                    crate::app::browser_panel::BROWSER_W_MAX,
                )
            } else {
                0.0
            };
            let chat_w = (ui.available_width() - right_w - browser_w).max(60.0);
            // `allocate_ui_with_layout` grows its parent allocation when a child reports a wider
            // `min_rect`. That is normally useful, but here it lets a narrow transcript (notably
            // while its scrollbar appears and text re-wraps) push the fixed-width right sidebar to
            // the right. Keep the split geometry authoritative: chat content may reflow inside
            // this rect, but it must never participate in sizing the sibling right column.
            let chat_rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(chat_w, full_h));
            let mut chat_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("fixed_chat_column")
                    .max_rect(chat_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            chat_ui.shrink_clip_rect(chat_rect);
            {
                let ui = &mut chat_ui;
                // A file tab in front, or an active git-diff tab, is an "editor open" state, even
                // with no file document behind it: the diff should render in the editor pane (as
                // its own tab) rather than falling back to the in-chat diff view. This makes the
                // editor the default home for every diff, whether or not a file was already open.
                let editor_open = self.editor_in_front();
                self.conv.editor.split_fits = chat_w >= 640.0;
                let show_split_chat_editor =
                    editor_open && self.conv.editor.split_with_chat && self.conv.editor.split_fits;
                self.conv.editor.split_rendered = show_split_chat_editor;
                if show_split_chat_editor {
                    let ratio = if self.conv.editor.split_ratio > 0.0 {
                        self.conv.editor.split_ratio.clamp(0.28, 0.72)
                    } else {
                        CHAT_EDITOR_DEFAULT_RATIO
                    };
                    let sep_w = SIDEBAR_RESIZE_SEP_W;
                    let left_w = ((chat_w - sep_w) * ratio).clamp(260.0, chat_w - sep_w - 280.0);
                    let right_w = (chat_w - sep_w - left_w).max(200.0);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let left_rect =
                            egui::Rect::from_min_size(ui.cursor().min, egui::vec2(left_w, full_h));
                        let mut left_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt("split_chat_pane")
                                .max_rect(left_rect)
                                .layout(egui::Layout::top_down(egui::Align::Min)),
                        );
                        left_ui.shrink_clip_rect(left_rect);
                        Frame::new()
                            .fill(c_bg_main())
                            .inner_margin(Margin::same(0))
                            .show(&mut left_ui, |ui| {
                                self.render_chat_header(ui);
                                self.render_tab_strip(ui);
                                Frame::new()
                                    .fill(c_bg_main())
                                    .inner_margin(Margin {
                                        left: CHAT_VIEW_MARGIN_LEFT as i8,
                                        right: crate::theme::CHAT_VIEW_MARGIN_RIGHT_CHAT as i8,
                                        top: CHAT_FRAME_TOP as i8,
                                        bottom: CHAT_FRAME_BOTTOM as i8,
                                    })
                                    .show(ui, |ui| {
                                        if !self.render_terminal_tab_in_front(ui) {
                                            self.render_chat_column(ui);
                                        }
                                    });
                            });
                        drop(left_ui);
                        ui.advance_cursor_after_rect(left_rect);

                        // Draggable splitter between Chat and Editor; double-click restores
                        // the default split.
                        let mut split_ratio = ratio;
                        if crate::ui::chrome::vertical_splitter(
                            ui,
                            ui.id().with("chat_editor_sep"),
                            left_rect.left(),
                            chat_w,
                            left_rect.top(),
                            full_h,
                            sep_w,
                            260.0,
                            280.0,
                            0.28,
                            0.72,
                            CHAT_EDITOR_DEFAULT_RATIO,
                            &mut split_ratio,
                        ) {
                            self.conv.editor.split_ratio = split_ratio;
                        }

                        let right_rect =
                            egui::Rect::from_min_size(ui.cursor().min, egui::vec2(right_w, full_h));
                        let mut right_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt("split_editor_pane")
                                .max_rect(right_rect)
                                .layout(egui::Layout::top_down(egui::Align::Min)),
                        );
                        right_ui.shrink_clip_rect(right_rect);
                        Frame::new().fill(c_bg_main()).show(&mut right_ui, |ui| {
                            self.render_text_editor(ui);
                        });
                        drop(right_ui);
                        ui.advance_cursor_after_rect(right_rect);
                    });
                } else if editor_open {
                    // The same header and strip as over the chat, so the tabs stay put when a
                    // file comes to the front. No right margin: the editor's scrollbar sits on
                    // the pane's edge, like Sublime's, instead of leaving an empty strip after it.
                    Frame::new().fill(c_bg_main()).show(ui, |ui| {
                        self.render_chat_header(ui);
                        self.render_tab_strip(ui);
                        self.render_text_editor(ui);
                    });
                } else {
                    Frame::new()
                        .fill(c_bg_main())
                        .inner_margin(Margin::same(0))
                        .show(ui, |ui| {
                            self.render_chat_header(ui);
                            self.render_tab_strip(ui);
                            Frame::new()
                                .fill(c_bg_main())
                                .inner_margin(Margin {
                                    left: CHAT_VIEW_MARGIN_LEFT as i8,
                                    right: crate::theme::CHAT_VIEW_MARGIN_RIGHT_CHAT as i8,
                                    top: CHAT_FRAME_TOP as i8,
                                    bottom: CHAT_FRAME_BOTTOM as i8,
                                })
                                .show(ui, |ui| {
                                    // No chat (the landing view): no split either.
                                    if !self.render_terminal_tab_in_front(ui)
                                        && (self.current_chat_key().is_none()
                                            || !self.render_split_chat(ui))
                                    {
                                        self.render_chat_column(ui);
                                    }
                                });
                        });
                }
                ui.expand_to_include_rect(ui.max_rect());
            }
            drop(chat_ui);
            ui.advance_cursor_after_rect(chat_rect);

            // Right browser panel (sits next to chat so user can watch agents browse live).
            if browser_open {
                self.render_browser_resize_sep(ui, full_h, right_w);
                let browser_rect =
                    egui::Rect::from_min_size(ui.cursor().min, egui::vec2(browser_w, full_h));
                let mut browser_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("fixed_browser_column")
                        .max_rect(browser_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                browser_ui.shrink_clip_rect(browser_rect);
                self.render_browser_panel(&mut browser_ui);
                drop(browser_ui);
                ui.advance_cursor_after_rect(browser_rect);
            }

            // Right sidebar
            if right_open {
                self.render_right_sidebar_resize_sep(ui, full_h);
                ui.allocate_ui_with_layout(
                    egui::vec2(right_w, full_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_height(full_h);
                        self.render_right_sidebar(ui);
                        ui.expand_to_include_rect(ui.max_rect());
                    },
                );
            }
        });
    }

    /// Top breadcrumb bar over the chat column (`workspace / conversation title`) with quick
    /// toggles for real oxi workspace panels, aligned with the top title bar strip.
    fn render_chat_header(&mut self, ui: &mut Ui) {
        let h = crate::ui::window_chrome::CHAT_HEADER_H;
        let full_w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(full_w, h), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, c_bg_main());
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0, c_border_subtle()),
        );

        let left_inset = if self.conv.sidebar.open {
            16.0
        } else {
            crate::ui::window_chrome::WINDOW_CONTROLS_W + 8.0
        };
        let right_inset = if self.conv.right_sidebar.open
            || self.conv.browser_ui.open
            || self.conv.editor.split_rendered
        {
            10.0
        } else {
            crate::ui::window_chrome::RIGHT_CONTROLS_W + 4.0
        };
        let inner = egui::Rect::from_min_max(
            egui::pos2(rect.left() + left_inset, rect.top()),
            egui::pos2(
                (rect.right() - right_inset).max(rect.left() + left_inset),
                rect.bottom(),
            ),
        );

        let ws_root = self.active_workspace().root_path.clone();
        let ws_name = workspace_short_label(&ws_root);
        // Over a file the header names the file, and the chat's own buttons stay away. With no
        // chat in front (the landing view, a terminal) it names nothing.
        let file_title = (!self.conv.editor.split_rendered && self.editor_in_front())
            .then(|| self.editor_title());
        let shows_title = file_title.is_some() || self.current_chat_key().is_some();
        let over_chat = file_title.is_none() && shows_title;
        let session_title = file_title
            .unwrap_or_else(|| sidebar_session_title_display(&self.active_session().title));
        let find_open = self.chat_find_open();
        let split_open = self.conv.split.is_some();
        // Without a tab strip (a worktree whose tabs have not loaded), a button leads back to
        // the editor.
        let has_hidden_editor = over_chat
            && !self.conv.editor.split_rendered
            && self.strip_tabs(self.conv.active_workspace).is_none()
            && (self.conv.editor.hidden_active.is_some() || !self.conv.editor.documents.is_empty());

        let rename_id = egui::Id::new("chat_header_rename_state");
        let active_key = self.active_session_key();
        let mut renaming = ui
            .ctx()
            .data(|d| d.get_temp::<(super::state::SessionKey, String)>(rename_id))
            .filter(|(k, _)| over_chat && *k == active_key);

        let show_project_dot = !self.conv.no_workspace;
        let ws_color =
            self.sidebar_project_color(self.sidebar_top_project(self.conv.active_workspace));
        let ws_branch = (!self.conv.no_workspace)
            .then(|| self.workspace_branch_tag(self.conv.active_workspace))
            .flatten();
        let mut switcher_pick: Option<SwitcherPick> = None;

        let mut toggle_find = false;
        let mut open_palette = false;
        let mut toggle_split = false;
        let mut reopen_editor = false;
        let mut commit_rename: Option<String> = None;
        let mut cancel_rename = false;
        let mut start_rename = false;

        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let find_shortcut = if cfg!(target_os = "macos") {
                    "\u{2318}F"
                } else {
                    "Ctrl+F"
                };
                if over_chat
                    && crate::ui::chrome::icon_button_plain(ui, ICON_SEARCH, 26.0, find_open)
                        .on_hover_text(if find_open {
                            "Close find in chat (Esc)".to_string()
                        } else {
                            format!("Find in chat ({find_shortcut})")
                        })
                        .clicked()
                {
                    toggle_find = true;
                }
                if over_chat
                    && !self.conv.editor.split_rendered
                    && crate::ui::chrome::split_pane_button(
                        ui,
                        if split_open {
                            "Close split chat"
                        } else {
                            "New chat side by side"
                        },
                        split_open,
                        false,
                    )
                    .on_hover_text(if split_open {
                        "Close split chat"
                    } else {
                        "Split chat side by side (compare two agents)"
                    })
                    .clicked()
                {
                    toggle_split = true;
                }
                if has_hidden_editor
                    && crate::ui::chrome::icon_button_plain(ui, ICON_FILE, 26.0, false)
                        .on_hover_text("Return to open editor tabs")
                        .clicked()
                {
                    reopen_editor = true;
                }
                if header_palette_button(ui)
                    .on_hover_text(if cfg!(target_os = "macos") {
                        "Command palette (\u{2318}\u{21e7}P)"
                    } else {
                        "Command palette (Ctrl+Shift+P)"
                    })
                    .clicked()
                {
                    open_palette = true;
                }
                ui.add_space(6.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // Project breadcrumb: color dot, name and branch tag. A click opens the
                    // project quick-switcher (with "Reveal in Explorer" at its bottom).
                    // Reserved so the hover fill paints under the breadcrumb, not over it.
                    let crumb_bg = ui.painter().add(egui::Shape::Noop);
                    let dot = show_project_dot.then(|| {
                        let (dot_rect, dot_resp) =
                            ui.allocate_exact_size(egui::vec2(8.0, 14.0), Sense::click());
                        ui.painter().circle_filled(dot_rect.center(), 3.5, ws_color);
                        dot_resp
                    });
                    // Leave room for the title even with a long SSH host or branch.
                    let name_budget = (ui.available_width() * 0.53).max(1.0);
                    let name_resp = ui
                        .scope(|ui| {
                            ui.set_max_width(name_budget);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&ws_name)
                                        .size(FS_SMALL)
                                        .color(c_text_muted()),
                                )
                                .truncate()
                                .halign(egui::Align::LEFT)
                                .sense(Sense::click())
                                .selectable(false),
                            )
                        })
                        .inner;
                    let tag = ws_branch
                        .as_deref()
                        .filter(|branch| {
                            let text = ui.painter().layout_no_wrap(
                                truncate_branch(branch),
                                egui::FontId::monospace(FS_TINY),
                                c_text_muted(),
                            );
                            ui.available_width() >= text.size().x + 124.0
                        })
                        .map(|branch| branch_tag(ui, branch, false));
                    let mut crumb = name_resp;
                    if let Some(dot) = dot {
                        crumb = crumb.union(dot);
                    }
                    if let Some(tag) = tag {
                        crumb = crumb.union(tag);
                    }
                    let switcher_open = egui::Popup::is_id_open(ui.ctx(), workspace_switcher_id());
                    if crumb.hovered() || switcher_open {
                        ui.painter().set(
                            crumb_bg,
                            egui::Shape::rect_filled(
                                crumb.rect.expand2(egui::vec2(4.0, 1.0)),
                                egui::CornerRadius::same(RADIUS_CHIP),
                                c_row_hover(),
                            ),
                        );
                    }
                    let crumb = if switcher_open {
                        crumb
                    } else {
                        crumb.on_hover_text(match &ws_branch {
                            Some(branch) => {
                                format!("{ws_root}\nBranch: {branch}\nClick to switch project")
                            }
                            None => format!("{ws_root}\nClick to switch project"),
                        })
                    };
                    let crumb = crumb.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if let Some(pick) = self.show_workspace_switcher(&crumb) {
                        switcher_pick = Some(pick);
                    }
                    if !shows_title {
                        return;
                    }
                    ui.label(
                        egui::RichText::new("/")
                            .size(FS_SMALL)
                            .color(c_text_faint()),
                    );
                    if let Some((_, ref mut draft)) = renaming {
                        let field_id = egui::Id::new("chat_header_rename_input");
                        let (_, edit) = crate::ui::chrome::framed_singleline_input(
                            ui,
                            field_id,
                            draft,
                            "",
                            (ui.available_width() - 8.0).clamp(80.0, 260.0),
                            8,
                        );
                        if !edit.has_focus() && !edit.lost_focus() {
                            edit.request_focus();
                        }
                        // Take the keys so nothing drawn later this frame (an approval
                        // card's Enter / Escape) acts on them too.
                        let enter = ui
                            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                        let esc = ui
                            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                        if esc {
                            cancel_rename = true;
                        } else if enter || edit.lost_focus() {
                            commit_rename = Some(draft.clone());
                        }
                    } else if !over_chat {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&session_title)
                                    .size(FS_SMALL)
                                    .color(c_text()),
                            )
                            .truncate()
                            .selectable(false),
                        );
                    } else {
                        let title_resp = ui
                            .add(
                                egui::Label::new(
                                    egui::RichText::new(&session_title)
                                        .size(FS_SMALL)
                                        .color(c_text()),
                                )
                                .truncate()
                                .sense(Sense::click())
                                .selectable(false),
                            )
                            .on_hover_cursor(egui::CursorIcon::Text)
                            .on_hover_text(format!("{session_title}\nDouble-click to rename"));
                        if title_resp.double_clicked() {
                            start_rename = true;
                        }
                    }
                });
            },
        );

        if cancel_rename {
            ui.ctx()
                .data_mut(|d| d.remove::<(super::state::SessionKey, String)>(rename_id));
        } else if let Some(new_title) = commit_rename {
            ui.ctx()
                .data_mut(|d| d.remove::<(super::state::SessionKey, String)>(rename_id));
            let trimmed = new_title.trim().to_owned();
            if !trimmed.is_empty() && trimmed != self.active_session().title {
                self.rename_session(active_key, trimmed);
                crate::ui::chrome::show_toast(ui.ctx(), "Chat renamed");
            }
        } else if start_rename {
            let current = self.active_session().title.clone();
            ui.ctx()
                .data_mut(|d| d.insert_temp(rename_id, (active_key, current)));
        } else if let Some(state) = renaming {
            ui.ctx().data_mut(|d| d.insert_temp(rename_id, state));
        }

        if toggle_find {
            if find_open {
                self.close_chat_find(active_key);
            } else {
                self.open_chat_find();
            }
        }
        match switcher_pick {
            Some(SwitcherPick::RevealExplorer) => {
                self.request_settings_exit(super::state::SettingsExitAction::ShowExplorer {
                    toggle: false,
                });
            }
            Some(SwitcherPick::Workspace { wi, project }) => self.switch_from_header(wi, project),
            None => {}
        }
        if open_palette {
            self.open_file_picker_with(">");
        }
        if toggle_split {
            if split_open {
                self.close_split();
            } else {
                self.new_chat_split();
            }
        }
        if reopen_editor {
            let idx = self
                .conv
                .editor
                .hidden_active
                .take()
                .filter(|&i| i < self.conv.editor.documents.len())
                .or_else(|| (!self.conv.editor.documents.is_empty()).then_some(0));
            if let Some(i) = idx {
                self.conv.editor.active = Some(i);
                self.conv.editor.focus_editor_next_frame = true;
            }
        }
    }

    /// The active chat's transcript with the composer floating over its bottom edge.
    pub(super) fn render_chat_column(&mut self, ui: &mut Ui) {
        // A worktree with no tabs: the landing view instead of a chat.
        if self.current_chat_key().is_none() {
            self.render_landing_view(ui);
            return;
        }
        let key = self.active_session_key();
        if self.render_subagent_chat(ui, key, ui.available_height()) {
            return;
        }
        let style = (*ui.style()).clone();
        let column_center_w = crate::theme::chat_column_center_width(ui.available_width(), &style);

        const COMPOSER_GAP: f32 = 16.0;
        let composer_overlay_h = (self.conv.composer.measured_full_h + COMPOSER_GAP).max(88.0);
        let conversation_h = ui.available_height().max(48.0);
        let chat_rect = ui.max_rect();
        let composer_h = self.conv.composer.measured_full_h.max(80.0);
        let composer_top = chat_rect.bottom() - composer_h;
        let composer_rect = egui::Rect::from_min_size(
            egui::pos2(chat_rect.left(), composer_top),
            egui::vec2(chat_rect.width(), composer_h),
        );
        // The composer (including its scrollable tray and prompt input) floats over the bottom of
        // the chat ScrollArea in the same layer. Keep the transcript from stealing mouse-wheel
        // events while the pointer rests over the composer card so scrolling up inside Subagents,
        // Tasks, or a multi-line draft works in both directions.
        let chat_column_max = crate::theme::chat_column_max_width(ui.ctx());
        let composer_w = chat_column_max.min(column_center_w);
        let composer_pad = ((column_center_w - composer_w) * 0.5).max(0.0);
        let composer_card_left = chat_rect.left()
            + if composer_pad > 0.0 {
                composer_pad + ui.spacing().item_spacing.x
            } else {
                0.0
            };
        let composer_card_rect = egui::Rect::from_min_size(
            egui::pos2(composer_card_left, composer_top),
            egui::vec2(composer_w, composer_h),
        )
        .expand(2.0);
        let pointer_over_composer = ui.input(|i| {
            i.pointer
                .hover_pos()
                .is_some_and(|p| composer_card_rect.contains(p))
        });
        let transcript_id = super::transcripts::transcript_ui_id(self.active_session().chat_id);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), conversation_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.scope_builder(egui::UiBuilder::new().id(transcript_id), |ui| {
                    self.render_conversation(
                        ui,
                        key,
                        column_center_w,
                        conversation_h,
                        composer_overlay_h,
                        !pointer_over_composer,
                    );
                });
            },
        );

        // Soft scrim so transcript text doesn't compete with the input.
        // If TextEdit changes height while rendering, `render_composer` asks
        // egui for a second layout pass in the same frame. That keeps this
        // previous measurement safe for hard newlines, wrapping, deletion,
        // sending, attachments, and notices without predicting individual keys.
        let scrim_h = (composer_h + 28.0).min(conversation_h * 0.45);
        let scrim_top = chat_rect.bottom() - scrim_h;
        let scrim_rect = egui::Rect::from_min_max(
            egui::pos2(chat_rect.left(), scrim_top),
            egui::pos2(chat_rect.right(), chat_rect.bottom()),
        );
        paint_composer_scrim(ui, scrim_rect);

        ui.scope_builder(egui::UiBuilder::new().max_rect(composer_rect), |ui| {
            self.render_composer(ui, column_center_w);
        });
    }

    pub(super) fn render_browser_resize_sep(&mut self, ui: &mut Ui, full_h: f32, right_w: f32) {
        const SEP_W: f32 = 6.0;
        let boundary_x = ui.cursor().min.x;
        let sep_rect = egui::Rect::from_min_max(
            egui::pos2(boundary_x - SEP_W * 0.5, ui.min_rect().top()),
            egui::pos2(boundary_x + SEP_W * 0.5, ui.min_rect().top() + full_h),
        );
        let sep = ui.interact(sep_rect, ui.id().with("browser_sep"), Sense::drag());
        if sep.hovered() || sep.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if sep.dragged()
            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        {
            self.conv.browser_ui.width = (ui.max_rect().right() - right_w - pos.x).clamp(
                crate::app::browser_panel::BROWSER_W_MIN,
                crate::app::browser_panel::BROWSER_W_MAX,
            );
            self.conv.settings.browser_panel_width = self.conv.browser_ui.width;
        }
        if sep.drag_stopped() {
            self.save_settings_quietly();
        }
        let col = if sep.hovered() || sep.dragged() {
            c_accent()
        } else {
            c_border_subtle()
        };
        ui.painter().vline(
            sep_rect.center().x,
            sep_rect.y_range(),
            Stroke::new(1.0, col),
        );
    }

    pub(super) fn render_right_sidebar_resize_sep(&mut self, ui: &mut Ui, full_h: f32) {
        const SEP_W: f32 = 6.0;
        let boundary_x = ui.cursor().min.x;
        let sep_rect = egui::Rect::from_min_max(
            egui::pos2(boundary_x - SEP_W * 0.5, ui.min_rect().top()),
            egui::pos2(boundary_x + SEP_W * 0.5, ui.min_rect().top() + full_h),
        );
        let sep = ui.interact(sep_rect, ui.id().with("right_sidebar_sep"), Sense::drag());
        if sep.hovered() || sep.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if sep.dragged()
            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        {
            // Position-based like the sidebar sep (see there for why deltas jitter).
            // The panel's right edge is pinned to the window, so width = right - pointer.
            self.conv.right_sidebar.width = (ui.max_rect().right() - pos.x).clamp(
                crate::settings::RIGHT_SIDEBAR_W_MIN,
                crate::settings::RIGHT_SIDEBAR_W_MAX,
            );
            self.conv.settings.right_sidebar_width = self.conv.right_sidebar.width;
        }
        if sep.drag_stopped()
            && let Err(e) = self.conv.settings.save()
        {
            self.run_state_mut(self.active_session_key()).stream_error =
                Some(format!("Save settings: {e}"));
        }
        let col = if sep.hovered() || sep.dragged() {
            c_accent()
        } else {
            c_border_subtle()
        };
        ui.painter().vline(
            sep_rect.center().x,
            sep_rect.y_range(),
            Stroke::new(1.0, col),
        );
    }

    pub(super) fn render_sidebar_resize_sep(
        &mut self,
        ui: &mut Ui,
        full_h: f32,
        min_w: f32,
        max_w: f32,
    ) {
        let boundary_x = ui.cursor().min.x;
        let sep_rect = egui::Rect::from_min_max(
            egui::pos2(boundary_x - SIDEBAR_RESIZE_SEP_W * 0.5, ui.min_rect().top()),
            egui::pos2(
                boundary_x + SIDEBAR_RESIZE_SEP_W * 0.5,
                ui.min_rect().top() + full_h,
            ),
        );
        let sep = ui.interact(sep_rect, ui.id().with("sidebar_sep"), Sense::drag());
        if sep.dragged()
            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        {
            // Track the pointer's absolute position, not per-frame deltas: deltas keep
            // applying while the width is clamped, so over-dragging past the minimum
            // desyncs the edge from the pointer and the sidebar jitters on any
            // back-and-forth pointer movement.
            self.conv.sidebar.width = (pos.x - ui.min_rect().left()).clamp(min_w, max_w);
            self.conv.settings.sidebar_width = self.conv.sidebar.width;
        }
        if sep.drag_stopped()
            && let Err(e) = self.conv.settings.save()
        {
            self.run_state_mut(self.active_session_key()).stream_error =
                Some(format!("Save settings: {e}"));
        }
        if sep.hovered() || sep.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        let col = if sep.hovered() || sep.dragged() {
            c_accent()
        } else {
            crate::theme::c_border_subtle()
        };
        ui.painter()
            .vline(boundary_x, sep_rect.y_range(), Stroke::new(1.0, col));
    }
}

pub(super) fn paint_composer_scrim(ui: &mut Ui, rect: egui::Rect) {
    if rect.height() < 4.0 || rect.width() <= 0.0 {
        return;
    }
    let base = c_bg_main();
    // Smooth GPU-interpolated vertical gradient (ease-in stops from transparent at the top to
    // opaque behind the composer), avoiding visible horizontal step bands on dark themes.
    const STOPS: usize = 5;
    let mut mesh = egui::Mesh::default();
    for i in 0..=STOPS {
        let t = i as f32 / STOPS as f32;
        let alpha = (t * t * 235.0).round() as u8;
        let color = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha);
        let y = egui::lerp(rect.top()..=rect.bottom(), t);
        mesh.colored_vertex(egui::pos2(rect.left(), y), color);
        mesh.colored_vertex(egui::pos2(rect.right(), y), color);
        if i > 0 {
            let row = (i as u32) * 2;
            let prev = row - 2;
            mesh.add_triangle(prev, prev + 1, row + 1);
            mesh.add_triangle(prev, row + 1, row);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Compact command-palette icon button for the chat header, matching `icon_button_plain`.
fn header_palette_button(ui: &mut Ui) -> egui::Response {
    let size = egui::vec2(26.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Command palette")
    });
    let hovered = ui.is_enabled() && (resp.hovered() || resp.has_focus());
    let radius = egui::CornerRadius::same(RADIUS_CHIP);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, radius, c_row_hover());
    }
    let color = if hovered {
        c_accent()
    } else {
        c_sidebar_section()
    };
    let glyph = if cfg!(target_os = "macos") {
        "\u{f0633}"
    } else {
        ICON_TERMINAL
    };
    crate::ui::chrome::paint_icon_glyph(ui.painter(), rect.center(), glyph, FS_SMALL, color);
    crate::ui::chrome::keyboard_focus_ring(ui, &resp, radius);
    resp
}

impl OxiApp {
    /// Branch shown next to workspace `wi`'s name: a work tree's own branch, the git panel's
    /// branch for the open workspace, else the sidebar's background branch cache.
    pub(super) fn workspace_branch_tag(&self, wi: usize) -> Option<String> {
        let ws = self.conv.workspaces.get(wi)?;
        if let Some(info) = &ws.worktree {
            return (!info.branch.is_empty()).then(|| info.branch.clone());
        }
        if wi == self.conv.active_workspace
            && self.conv.git.repo
            && !self.conv.git.branch.is_empty()
        {
            return Some(self.conv.git.branch.clone());
        }
        self.conv
            .sidebar
            .branches
            .values
            .get(&ws.root_path)
            .cloned()
            .flatten()
            .filter(|branch| !branch.is_empty())
    }

    /// Projects in sidebar order, each followed by its linked work trees (the same ones the
    /// sidebar lists under it).
    fn workspace_switcher_rows(&self) -> Vec<SwitcherRow> {
        let active = self.conv.active_workspace;
        let mut rows = Vec::new();
        for wi in self.sidebar_projects() {
            let color = self.sidebar_project_color(wi);
            let worktrees = self.sidebar_worktrees(wi);
            rows.push(SwitcherRow {
                wi,
                label: self.sidebar_project_label(wi),
                branch: self.workspace_branch_tag(wi),
                color,
                worktree: false,
                active: wi == active,
            });
            for child in worktrees {
                let ws = &self.conv.workspaces[child];
                let label = ws.worktree.as_ref().map_or_else(
                    || workspace_short_label(&ws.root_path),
                    crate::app::worktrees::worktree_label,
                );
                let branch = self
                    .workspace_branch_tag(child)
                    .filter(|branch| *branch != label);
                rows.push(SwitcherRow {
                    wi: child,
                    label,
                    branch,
                    color,
                    worktree: true,
                    active: child == active,
                });
            }
        }
        rows
    }

    /// The header's project quick-switcher, anchored under `crumb` and toggled by its clicks.
    fn show_workspace_switcher(&self, crumb: &egui::Response) -> Option<SwitcherPick> {
        let popup_id = workspace_switcher_id();
        let mut pick = None;
        egui::Popup::from_toggle_button_response(crumb)
            .id(popup_id)
            .align(egui::RectAlign::BOTTOM_START)
            .align_alternatives(&[egui::RectAlign::BOTTOM_END, egui::RectAlign::TOP_START])
            .gap(6.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(crate::ui::chrome::popup_frame().inner_margin(Margin::same(4)))
            .show(|ui| {
                ui.set_min_width(240.0);
                ui.set_max_width(360.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                let rows = self.workspace_switcher_rows();
                let max_h = (ui.ctx().content_rect().height() * 0.6).max(160.0);
                egui::ScrollArea::vertical()
                    .max_height(max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if rows.is_empty() {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new("No projects open")
                                    .size(FS_SMALL)
                                    .color(c_text_faint()),
                            );
                            ui.add_space(4.0);
                        }
                        for row in &rows {
                            if switcher_row(ui, row).clicked() {
                                pick = Some(SwitcherPick::Workspace {
                                    wi: row.wi,
                                    project: !row.worktree,
                                });
                            }
                        }
                    });
                ui.add_space(4.0);
                let (line, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().hline(
                    line.x_range().shrink(4.0),
                    line.center().y,
                    Stroke::new(1.0, c_border_subtle()),
                );
                ui.add_space(4.0);
                let shortcut =
                    crate::app::commands::shortcut_label(egui::Modifiers::COMMAND, egui::Key::E);
                if switcher_action_row(ui, ICON_FOLDER_OPEN, "Reveal in Explorer", &shortcut)
                    .clicked()
                {
                    pick = Some(SwitcherPick::RevealExplorer);
                }
            });
        if pick.is_some() {
            egui::Popup::close_id(&crumb.ctx, popup_id);
        }
        pick
    }

    /// Open the workspace picked in the header switcher the way the sidebar does: a project
    /// goes to its last-used checkout (or its main checkout when already inside it), a work
    /// tree opens directly.
    fn switch_from_header(&mut self, wi: usize, project: bool) {
        if wi >= self.conv.workspaces.len() {
            return;
        }
        if project && self.sidebar_top_project(self.conv.active_workspace) != wi {
            self.switch_to_project(wi);
            return;
        }
        if wi != self.conv.active_workspace {
            self.select_workspace(wi);
        }
        // Switching is refused while a file has unsaved changes; the editor stays then.
        if self.conv.active_workspace == wi {
            self.reveal_chat_view();
            self.focus_active_view_next_frame();
        }
    }
}

/// Branch names longer than this are cut with an ellipsis in tags.
const BRANCH_TAG_MAX_CHARS: usize = 28;

fn truncate_branch(branch: &str) -> String {
    if branch.chars().count() <= BRANCH_TAG_MAX_CHARS {
        return branch.to_owned();
    }
    let mut short: String = branch.chars().take(BRANCH_TAG_MAX_CHARS - 1).collect();
    short.push('…');
    short
}

/// A calm monospace branch pill, like the sidebar's branch tags. Sensed for clicks so the
/// header breadcrumb can treat it as part of the project name.
fn branch_tag(ui: &mut Ui, branch: &str, strong: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        truncate_branch(branch),
        egui::FontId::monospace(FS_TINY),
        if strong { c_text() } else { c_text_muted() },
    );
    let pad = egui::vec2(5.0, 1.5);
    let size = galley.size() + pad * 2.0;
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        ui.painter().rect(
            rect,
            egui::CornerRadius::same(RADIUS_CHIP),
            c_bg_elevated(),
            Stroke::new(1.0, c_border_subtle()),
            egui::StrokeKind::Inside,
        );
        let pos = rect.center() - galley.size() * 0.5;
        ui.painter().galley(pos, galley, c_text_muted());
    }
    resp
}

/// One quick-switcher row: project dot (or branch glyph for a work tree), name, branch tag
/// and a check mark on the open workspace.
fn switcher_row(ui: &mut Ui, row: &SwitcherRow) -> egui::Response {
    const ROW_H: f32 = 26.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            row.active,
            &row.label,
        )
    });
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    if resp.hovered() || resp.has_focus() {
        painter.rect_filled(rect, egui::CornerRadius::same(RADIUS_ROW), c_row_hover());
    }
    let indent = if row.worktree { 16.0 } else { 0.0 };
    let lead_x = rect.left() + 10.0 + indent;
    let cy = rect.center().y;
    if row.worktree {
        painter.text(
            egui::pos2(lead_x, cy),
            egui::Align2::CENTER_CENTER,
            ICON_BRANCH,
            egui::FontId::new(FS_TINY, icon_font()),
            if row.active {
                c_accent()
            } else {
                c_sidebar_section()
            },
        );
    } else {
        painter.circle_filled(egui::pos2(lead_x, cy), 3.5, row.color);
    }
    let check_w = 22.0;
    let mut x = lead_x + 10.0;
    let right = rect.right() - check_w;
    let label_font = if row.worktree {
        egui::FontId::monospace(FS_TINY)
    } else {
        egui::FontId::proportional(FS_SMALL)
    };
    let label_color = if row.active {
        c_text_strong()
    } else if row.worktree {
        c_text_muted()
    } else {
        c_text()
    };
    let mut job = egui::text::LayoutJob::single_section(
        row.label.clone(),
        egui::TextFormat::simple(label_font, label_color),
    );
    job.wrap.max_width = (right - x).max(20.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let label = painter.layout_job(job);
    let label_w = label.size().x;
    painter.galley(egui::pos2(x, cy - label.size().y * 0.5), label, label_color);
    x += label_w + 8.0;
    if let Some(branch) = &row.branch {
        let galley = painter.layout_no_wrap(
            truncate_branch(branch),
            egui::FontId::monospace(FS_TINY),
            c_text_faint(),
        );
        if x + galley.size().x <= right {
            painter.galley(
                egui::pos2(x, cy - galley.size().y * 0.5),
                galley,
                c_text_faint(),
            );
        }
    }
    if row.active {
        painter.text(
            egui::pos2(rect.right() - 10.0, cy),
            egui::Align2::CENTER_CENTER,
            ICON_CHECK,
            egui::FontId::new(FS_TINY, icon_font()),
            c_accent(),
        );
    }
    resp
}

/// A plain action row at the bottom of the quick-switcher (icon, label, shortcut hint).
fn switcher_action_row(ui: &mut Ui, icon: &str, label: &str, shortcut: &str) -> egui::Response {
    const ROW_H: f32 = 26.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    let hovered = resp.hovered() || resp.has_focus();
    if hovered {
        painter.rect_filled(rect, egui::CornerRadius::same(RADIUS_ROW), c_row_hover());
    }
    let cy = rect.center().y;
    painter.text(
        egui::pos2(rect.left() + 10.0, cy),
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::new(FS_TINY, icon_font()),
        if hovered {
            c_accent()
        } else {
            c_sidebar_section()
        },
    );
    painter.text(
        egui::pos2(rect.left() + 20.0, cy),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(FS_SMALL),
        if hovered { c_text_strong() } else { c_text() },
    );
    if !shortcut.is_empty() {
        let galley = painter.layout_job(crate::ui::chrome::shortcut_job(
            shortcut,
            FS_TINY,
            c_text_faint(),
        ));
        painter.galley(
            egui::pos2(
                rect.right() - 10.0 - galley.size().x,
                cy - galley.size().y * 0.5,
            ),
            galley,
            c_text_faint(),
        );
    }
    resp
}
