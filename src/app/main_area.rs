//! Central region layout: sidebar | chat (or editor, diff, settings) | right sidebar, with the
//! draggable separators between them.

use eframe::egui::{self, Color32, Frame, Margin, Sense, Stroke, Ui};

use crate::theme::*;

use super::OxiApp;

impl OxiApp {
    /// Central region manual split: sidebar | chat.
    pub(super) fn render_main_area(&mut self, ui: &mut Ui) {
        // Never narrower than the window controls and buttons over its header.
        const SIDEBAR_W_MIN: f32 = crate::ui::window_chrome::WINDOW_CONTROLS_W.max(120.0);
        const SIDEBAR_W_MAX: f32 = 520.0;
        let full_h = ui.available_height();

        ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
            ui.set_min_height(full_h);
            ui.spacing_mut().item_spacing.x = 0.0;

            self.conv.sidebar.drawn_right = None;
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
                self.conv.sidebar.drawn_right = Some(sidebar_rect.right());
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
                Frame::new()
                    .fill(c_bg_main())
                    .inner_margin(Margin::same(0))
                    .show(ui, |ui| {
                        if self.render_groups(ui) {
                            return;
                        }
                        // Before the worktree's tabs have loaded: an empty title-bar band where
                        // the strip goes, so nothing slides under the window controls.
                        super::tab_strip::title_band(ui);
                        // Before the worktree's tabs have loaded: the editor or the chat. No
                        // right margin over the editor: its scrollbar sits on the pane's edge,
                        // like Sublime's, instead of leaving an empty strip after it.
                        if self.editor_in_front() {
                            self.render_text_editor(ui);
                        } else {
                            Frame::new()
                                .fill(c_bg_main())
                                .inner_margin(Margin {
                                    left: CHAT_VIEW_MARGIN_LEFT as i8,
                                    right: crate::theme::CHAT_VIEW_MARGIN_RIGHT_CHAT as i8,
                                    top: CHAT_FRAME_TOP as i8,
                                    bottom: CHAT_FRAME_BOTTOM as i8,
                                })
                                .show(ui, |ui| self.render_chat_column(ui));
                        }
                    });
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
                // The links the transcript opens this frame are the chat's: they open beside it.
                let opened_before = ui.ctx().output(|output| output.commands.len());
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
                let links: Vec<String> = ui.ctx().output(|output| {
                    output.commands[opened_before.min(output.commands.len())..]
                        .iter()
                        .filter_map(|command| match command {
                            egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
                            _ => None,
                        })
                        .collect()
                });
                self.layouts.groups.chat_links.extend(links);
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
