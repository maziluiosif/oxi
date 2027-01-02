#[path = "composer/activity.rs"]
mod activity;
#[path = "composer/mention_menu.rs"]
mod mention_menu;
#[path = "composer/plan_tasks.rs"]
mod plan_tasks;
pub(in crate::app) use plan_tasks::tray_fold_header;
#[path = "composer/selectors.rs"]
mod selectors;
#[cfg(test)]
pub(in crate::app) use selectors::selectors_id;
#[path = "composer/slash_menu.rs"]
mod slash_menu;
#[path = "composer/text_menu.rs"]
mod text_menu;
#[path = "composer/voice_context.rs"]
mod voice_context;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::{
    self, Button, Color32, CornerRadius, Frame, Id, Image, Margin, Order, RichText, Sense, Stroke,
    TextEdit, TextureHandle, Ui, text::CCursor, text::CCursorRange,
};

use crate::theme::*;

use super::composer_helpers::estimate_message_chars;
use super::groups::send_to_all::{toggle_hint, toggle_label, toggle_labels};
use super::{OxiApp, SessionKey, composers, state::SendButton};

/// Diameter of the round send button.
const SEND_DIAM: f32 = 28.0;
/// Diameter of the round attach (`+`) button.
const ATTACH_DIAM: f32 = CONTROL_HEIGHT;
/// Diameter of the round mic (dictation) button.
const MIC_DIAM: f32 = CONTROL_HEIGHT;
/// Right of the composer's text and tray, where their scroll bars sit.
const COMPOSER_PAD_RIGHT: f32 = 14.0;
const COMPOSER_FRAME_MARGIN: f32 = SPACE_MD;
const COMPOSER_GAP: f32 = SPACE_SM;
const COMPOSER_CONTROLS_GAP: f32 = 6.0;
/// Fixed height of an attachment thumbnail; width follows the image aspect ratio.
const THUMB_H: f32 = 52.0;
const THUMB_MAX_W: f32 = 132.0;

/// Decode + cache a small thumbnail texture for a pending image attachment.
/// A composer mode switch (Plan, Evidence): just its glyph while off, an accent chip with the
/// glyph and `label` while on, so a mode that is on can't be missed.
pub(super) fn mode_toggle(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    on: bool,
    hover: &str,
) -> egui::Response {
    let resp = if on {
        ui.add(
            Button::new(crate::ui::chrome::icon_label_job(
                icon,
                label,
                FS_SMALL,
                c_accent(),
            ))
            .fill(c_pill_selected_bg())
            .stroke(Stroke::new(1.0, c_pill_selected_border()))
            .corner_radius(CornerRadius::same(255))
            .min_size(egui::vec2(0.0, ATTACH_DIAM)),
        )
    } else {
        crate::ui::chrome::icon_button_core(
            ui,
            icon,
            egui::vec2(ATTACH_DIAM, ATTACH_DIAM),
            14.0,
            false,
            &crate::ui::chrome::IconButtonLook {
                fill: Color32::TRANSPARENT,
                hover_fill: c_row_hover(),
                stroke: Color32::TRANSPARENT,
                hover_stroke: c_border(),
                rounding: CornerRadius::same((ATTACH_DIAM * 0.5) as u8),
                glyph: c_text_muted(),
            },
        )
    };
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hover)
}

fn composer_thumb_texture(ui: &Ui, data: &[u8]) -> Option<TextureHandle> {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    let h = hasher.finish();
    let cache_id = Id::new(("composer_thumb_tex", h));
    if let Some(tex) = ui
        .ctx()
        .data_mut(|d| d.get_persisted::<TextureHandle>(cache_id))
    {
        return Some(tex);
    }
    let dyn_img = image::load_from_memory(data).ok()?;
    let rgba = dyn_img.thumbnail(160, 160).to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    let tex = ui.ctx().load_texture(
        format!("composer_thumb_{h:016x}"),
        color_image,
        egui::TextureOptions::default(),
    );
    ui.ctx()
        .data_mut(|d| d.insert_persisted(cache_id, tex.clone()));
    Some(tex)
}

/// Short provider names for the composer combo — full settings labels like
/// "OpenAI Compatible" / "Claude Code (ACP)" make the bar jump around.
pub(crate) fn composer_provider_label(kind: crate::settings::LlmProviderKind) -> &'static str {
    use crate::settings::LlmProviderKind::*;
    match kind {
        OpenAi => "OpenAI",
        OpenRouter => "OpenRouter",
        AzureOpenAi => "Azure",
        CustomAnthropic => "Anthropic",
        GptCodex => "GPT Codex",
        OpenCodeGo => "OpenCode Go",
        MetaMuse => "Muse",
        LmStudio => "LM Studio",
        LlamaCpp => "llama.cpp",
        Ollama => "Ollama",
        LocalHf => "Local HF",
        RemoteHf => "Remote HF",
        ClaudeCodeAcp => "Claude",
        CursorAcp => "Cursor",
        CodexAcp => "Codex",
        MuseCodeAcp => "Muse Code",
        CopilotAcp => "Copilot",
        OpenCodeAcp => "OpenCode",
        AntigravityAcp => "Antigravity",
        Router => "Router",
        Orchestrator => "Orchestrator",
    }
}

fn composer_provider_groups(
    configured: &[crate::settings::LlmProviderKind],
) -> Vec<(&'static str, Vec<crate::settings::LlmProviderKind>)> {
    super::settings_ui::PROVIDER_GROUPS
        .iter()
        .filter_map(|(label, providers)| {
            let providers: Vec<_> = providers
                .iter()
                .copied()
                .filter(|kind| configured.contains(kind))
                .collect();
            (!providers.is_empty()).then_some((*label, providers))
        })
        .collect()
}

fn composer_text_fits(ui: &Ui, text: &str, extra_gap: f32) -> bool {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(FS_TINY),
        c_text_faint(),
    );
    galley.size().x + ui.spacing().item_spacing.x + extra_gap <= ui.available_width()
}

/// Keep the button, its accessible name and its keyboard hint in sync.
struct SendControl {
    stop: bool,
    enabled: bool,
    label: &'static str,
    hover: &'static str,
    /// Full hint first, then a short version for narrow chat panes.
    hints: &'static [&'static str],
}

const SEND_HINTS: &[&str] = &["Enter to send · Shift+Enter for newline", "Enter sends"];

/// Cached size of the fixed request overhead (system prompt + tool definitions).
pub(crate) struct ContextOverhead {
    /// Hash of the workspace root and the settings that shape the overhead.
    key: u64,
    at: std::time::Instant,
    chars: usize,
}

/// How long a composer notice stays visible.
const COMPOSER_NOTICE_SECS: f32 = 5.0;

fn composer_text_edit(
    ui: &mut Ui,
    input: &mut String,
    input_id: Id,
    lock_focus: bool,
    plan_mode: bool,
) -> egui::text_edit::TextEditOutput {
    let hint = if plan_mode {
        "Describe what to plan…"
    } else {
        "Ask anything, @ to mention, / for actions"
    };
    // Offset this pass paints with: what the scroll area stored at the end of the last pass.
    let painted_offset_id = input_id.with("painted_scroll_offset");
    let painted_offset = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(painted_offset_id))
        .unwrap_or(0.0);
    let scroll = ui
        .scope(|ui| {
            // egui paints edge fades before clamping the caret's requested scroll offset.
            // On a compact one-line editor that temporary offset dims the whole row for
            // the input frame, even though the final offset is zero. Editable text should
            // keep the same contrast while typing and while idle.
            ui.spacing_mut().scroll.fade.strength = 0.0;
            egui::ScrollArea::vertical()
                .id_salt("composer_text_scroll")
                .animated(false)
                .min_scrolled_height(160.0)
                .max_height(160.0)
                .show_in_padding(ui, COMPOSER_PAD_RIGHT, |ui| {
                    let selection_shape = ui.painter().add(egui::Shape::Noop);
                    // Under the TextEdit: painted on top, the hint's first glyph (the stem of
                    // "M") hid the caret, which sits at the same x on an empty draft.
                    let hint_shape = ui.painter().add(egui::Shape::Noop);
                    let output = ui
                        .scope(|ui| {
                            ui.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
                            ui.visuals_mut().selection.stroke.color = c_text();
                            TextEdit::multiline(input)
                                .id(input_id)
                                // Plain Enter submits. Letting TextEdit insert a newline first
                                // would split a word at the caret or erase the selected text.
                                .return_key(egui::KeyboardShortcut::new(
                                    egui::Modifiers::SHIFT,
                                    egui::Key::Enter,
                                ))
                                .lock_focus(lock_focus)
                                .desired_width(f32::INFINITY)
                                .desired_rows(1)
                                .frame(egui::Frame::NONE)
                                .show(ui)
                        })
                        .inner;
                    ui.ctx().accesskit_node_builder(output.response.id, |node| {
                        node.set_placeholder(hint)
                    });
                    // egui's hint path lays out the placeholder before handling input and keeps
                    // the old, empty galley for one frame on the first keystroke. Always lay out
                    // the real editor, then paint a placeholder only if it is still empty.
                    if input.is_empty() {
                        let galley = egui::WidgetText::from(
                            RichText::new(hint).size(FS_BODY).color(c_text_faint()),
                        )
                        .into_galley(
                            ui,
                            Some(egui::TextWrapMode::Truncate),
                            output.response.rect.width(),
                            egui::TextStyle::Body,
                        );
                        ui.painter().with_clip_rect(output.response.rect).set(
                            hint_shape,
                            egui::Shape::galley(output.galley_pos, galley, c_text_faint()),
                        );
                    }
                    if let Some(range) = output.cursor_range
                        && !range.is_empty()
                    {
                        let rects = crate::ui::text_selection::galley_selection_rects(
                            &output.galley,
                            output.galley_pos,
                            range,
                        );
                        ui.painter().set(
                            selection_shape,
                            crate::ui::text_selection::selection_shape(
                                &rects,
                                editor_selection_fill(),
                            ),
                        );
                    }
                    output
                })
        })
        .inner;
    // ScrollArea resolves TextEdit's caret target after painting its contents. Re-layout
    // with the final offset before presenting a frame, so typing never shows stale scroll.
    // Compare offsets, not rects: the content origin is pixel-rounded, so at fractional DPI
    // (125% on Windows) rect positions never match the offset exactly and every pass was
    // discarded — the input flickered while typing.
    let offset = scroll.state.offset.y;
    ui.ctx()
        .data_mut(|d| d.insert_temp(painted_offset_id, offset));
    if (offset - painted_offset).abs() > 0.5 / ui.pixels_per_point() {
        ui.ctx().request_discard("composer input scroll changed");
    }
    scroll.inner
}

impl OxiApp {
    /// The chat whose draft an attachment opened from `key`'s composer is saved back to.
    pub(super) fn text_attachment_scope(&self, key: SessionKey) -> Id {
        self.composer_input_id(key).with("text_attachment")
    }

    /// Runs what was picked in `key`'s composer. That works on the current chat, so it makes
    /// this one current. A press in its pane has done so before; a screen reader's has not.
    fn act_in(&mut self, key: SessionKey, act: impl FnOnce(&mut Self)) {
        if key == self.active_session_key() || self.focus_chat(key) {
            act(self);
        }
    }

    fn render_text_attachments(&mut self, ui: &mut Ui, key: SessionKey) {
        if self.composer(key).pending_texts.is_empty() {
            return;
        }
        let scope = self.text_attachment_scope(key);
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 5.0);
            for (index, attachment) in self.composer(key).pending_texts.iter().enumerate() {
                if let crate::model::UserAttachment::Text { name, text } = attachment {
                    let lines = text.lines().count();
                    Frame::new()
                        .fill(c_bg_input())
                        .stroke(Stroke::new(1.0, c_border()))
                        .corner_radius(CornerRadius::same(RADIUS_CHIP))
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                ui.label(crate::ui::chrome::icon_glyph_rich(
                                    ICON_FILE,
                                    FS_TINY,
                                    c_text_muted(),
                                ));
                                let resp = ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(name).size(FS_TINY).color(c_text()),
                                        )
                                        .sense(Sense::click())
                                        .selectable(false),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text("Click to inspect or edit attached text");
                                if resp.clicked() {
                                    crate::ui::text_attachment::open_draft(
                                        ui.ctx(),
                                        name,
                                        text,
                                        scope,
                                    );
                                }
                                ui.label(
                                    RichText::new(format!("· {lines} lines"))
                                        .size(FS_TINY)
                                        .color(c_text_faint()),
                                );
                                if crate::ui::chrome::dismiss_button(ui)
                                    .on_hover_text("Remove text attachment")
                                    .clicked()
                                {
                                    remove = Some(index);
                                }
                            });
                        });
                }
            }
        });
        ui.add_space(COMPOSER_GAP);
        if let Some(index) = remove {
            self.composer_mut(key).pending_texts.remove(index);
        }
    }

    /// Raise a short-lived inline notice under the composer (blocked send, rejected
    /// attachment, …). Replaces any previous notice.
    pub(crate) fn notify_composer(&mut self, msg: impl Into<String>) {
        self.notify_chat(self.active_session_key(), msg);
    }

    /// The same under the composer of the chat at `key`, which need not be the current one.
    pub(crate) fn notify_chat(&mut self, key: SessionKey, msg: impl Into<String>) {
        self.composer_mut(key).notice = Some((msg.into(), std::time::Instant::now()));
    }

    /// The notice to show, dropped once it has been up long enough.
    pub(super) fn composer_notice(&mut self, key: SessionKey) -> Option<String> {
        let notice = &mut self.composer_mut(key).notice;
        notice.take_if(|(_, raised_at)| raised_at.elapsed().as_secs_f32() > COMPOSER_NOTICE_SECS);
        notice.as_ref().map(|(msg, _)| msg.clone())
    }

    /// Small warning line inside the composer card; auto-expires.
    fn render_composer_notice(&mut self, ui: &mut Ui, key: SessionKey) {
        let Some(msg) = self.composer_notice(key) else {
            return;
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(
                RichText::new(ICON_INFO)
                    .font(egui::FontId::new(FS_TINY, icon_font()))
                    .color(c_warning_fg()),
            );
            ui.label(RichText::new(msg).size(FS_TINY).color(c_warning_fg()));
        });
        ui.add_space(COMPOSER_GAP);
        // Keep frames coming so the notice disappears on time.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }

    /// While one agent is still working and another is picked: who gets the next message.
    fn render_next_agent_hint(&mut self, ui: &mut Ui, key: SessionKey) {
        let next = self.chat_provider_config(key).provider;
        if next == crate::settings::LlmProviderKind::Router {
            return;
        }
        let Some(working) = self
            .run_state(key)
            .filter(|run| run.waiting_response || run.agent_rx.is_some())
            .and_then(|run| run.usage_target.as_ref())
            .map(|(kind, _)| *kind)
            .filter(|kind| *kind != next)
        else {
            return;
        };
        ui.label(
            RichText::new(format!(
                "{} is working · your next message goes to {}",
                composer_provider_label(working),
                composer_provider_label(next)
            ))
            .size(FS_TINY)
            .color(c_text_muted()),
        );
        ui.add_space(COMPOSER_GAP);
    }

    /// What waits on the chat above its text field, scrolling past a third of the window, with
    /// a hairline under it when there is anything.
    fn render_composer_tray(&mut self, ui: &mut Ui, key: SessionKey) {
        let server = self.render_remote_notice(ui, key);
        let max_h = (ui.ctx().content_rect().height() * 0.33).clamp(120.0, 320.0);
        let out = egui::ScrollArea::vertical()
            .id_salt("composer_tray")
            .max_height(max_h)
            .auto_shrink([false, true])
            .show_in_padding(ui, COMPOSER_PAD_RIGHT, |ui| {
                self.render_task_panel(ui, key, server.as_deref());
                self.render_plan_ready_bar(ui, key);
                self.render_removed_worktree_bar(ui, key);
                self.render_interrupted_notice(ui, key);
                self.render_worker_lead_bar(ui, key);
                self.render_delegations(ui, key);
                self.render_worktree_setup(ui, key);
                // These two belong to every chat, so only the current one lists them.
                if key == self.active_session_key() {
                    self.render_review_comments(ui);
                }
                self.render_queue_panel(ui, key);
                if key == self.active_session_key() {
                    self.render_stash(ui);
                }
            });
        if out.content_size.y > 0.5 {
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 7.0), Sense::hover());
            ui.painter().hline(
                rect.x_range(),
                rect.center().y,
                Stroke::new(1.0, c_border_subtle()),
            );
        }
    }

    /// Keep actionable notices outside the dismissible progress row. A healthy
    /// server shares that row with the checklist.
    fn render_remote_notice(&mut self, ui: &mut Ui, key: SessionKey) -> Option<String> {
        use crate::remote::client::ConnState;
        let Some(host) = crate::remote::host_of(&self.conv.workspaces[key.workspace_idx].root_path)
        else {
            if self.uses_local_daemon()
                && let Some(ConnState::Failed(error)) =
                    self.remote.state(super::remote::LOCAL_MACHINE)
            {
                let label = "Local oxi daemon disconnected";
                let clicked = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = SPACE_SM;
                        ui.label(crate::ui::chrome::icon_glyph_rich(
                            ICON_SERVER,
                            FS_TINY,
                            c_warning_fg(),
                        ));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let clicked = crate::ui::chrome::mini_button(ui, "Reconnect").clicked();
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(label)
                                                .size(FS_TINY)
                                                .color(c_text_muted()),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(format!("{label}\n{error}"));
                                },
                            );
                            clicked
                        })
                        .inner
                    })
                    .inner;
                ui.add_space(SPACE_XS);
                if clicked {
                    self.retry_remote_host(super::remote::LOCAL_MACHINE);
                }
            }
            return None;
        };
        let state = self.remote.state(host);
        let name = self.conv.servers.display_name(host);
        let running = self.waiting_response(key);
        let (label, detail, color) = match &state {
            Some(ConnState::Connected) if !running => return None,
            Some(ConnState::Connected) => {
                let accepted = self
                    .session_by_key(key)
                    .session_file
                    .as_deref()
                    .and_then(crate::remote::split)
                    .is_some_and(|(host, chat)| {
                        self.remote
                            .connected(host)
                            .is_some_and(|client| client.follows(&chat))
                    });
                if !accepted {
                    (
                        format!("Sending to {name}…"),
                        "Wait for the server to accept this task before closing oxi.",
                        c_text_muted(),
                    )
                } else if self
                    .run_state(key)
                    .is_some_and(|run| run.pending_approval.is_some())
                {
                    (
                        format!("Waiting for approval on {name}"),
                        "You can reconnect later to answer this request.",
                        c_warning_fg(),
                    )
                } else if self
                    .run_state(key)
                    .is_some_and(|run| !run.queued.is_empty())
                {
                    (
                        format!("Running on {name} · Queue on this device"),
                        "The current task keeps running if you close oxi. Keep this window open to send queued messages.",
                        c_warning_fg(),
                    )
                } else {
                    return Some(name);
                }
            }
            Some(ConnState::Failed(error)) => {
                (format!("Offline · {name}"), error.as_str(), c_warning_fg())
            }
            _ => (
                format!("Connecting to {name}…"),
                "Accepted tasks continue on the server while oxi reconnects.",
                c_text_muted(),
            ),
        };
        let retry = matches!(state, Some(ConnState::Failed(_)));
        let clicked = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = SPACE_SM;
                ui.label(crate::ui::chrome::icon_glyph_rich(
                    ICON_SERVER,
                    FS_TINY,
                    color,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let clicked =
                        retry && crate::ui::chrome::mini_button(ui, "Reconnect").clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&label).size(FS_TINY).color(c_text_muted()),
                            )
                            .truncate(),
                        )
                        .on_hover_text(format!("{label}\n{detail}"));
                    });
                    clicked
                })
                .inner
            })
            .inner;
        ui.add_space(SPACE_XS);
        if clicked {
            self.retry_remote(key.workspace_idx);
        }
        None
    }

    /// The composer of the chat at `key`, which need not be the current one, centred in a column
    /// `column_center_w` wide. Everything in it is that chat's. Only the current chat's takes
    /// keys, and lists the stashed drafts and review comments all chats share.
    pub(crate) fn render_composer(&mut self, ui: &mut Ui, key: SessionKey, column_center_w: f32) {
        // By chat, not by place or focus: the press that makes a chat current is still over the
        // same widget once it is.
        let id = self.composer_input_id(key).with("composer");
        ui.scope_builder(egui::UiBuilder::new().id(id), |ui| {
            self.render_composer_of(ui, key, column_center_w);
        });
    }

    fn render_composer_of(&mut self, ui: &mut Ui, key: SessionKey, column_center_w: f32) {
        let chat_column_max = crate::theme::chat_column_max_width(ui.ctx());
        let pad = ((column_center_w - chat_column_max.min(column_center_w)) * 0.5).max(0.0);
        // A send can move the rows on the way (`/new`, or sending and starting another chat), so
        // the chat is looked up again after what can send.
        let chat = self.session_by_key(key).chat_id;
        let input_id = self.composer_input_id(key);
        let current = key == self.active_session_key();
        self.intercept_large_pastes(ui, key, input_id);
        let mut draft_laid_out = self.composer(key).has_attachments();

        // Focus state persists in egui memory across frames, so reading it here (before
        // the TextEdit runs) is exact, not one frame late.
        let composer_focused = current && ui.ctx().memory(|m| m.has_focus(input_id));
        if composer_focused {
            self.handle_queue_keys(ui);
            self.handle_stash_key(ui);
            // Shift+Tab toggles plan mode, as in Claude Code (and instead of moving focus).
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab)) {
                self.toggle_plan_mode();
            }
        }
        let focus_t =
            ui.ctx()
                .animate_bool_with_time(input_id.with("focus_anim"), composer_focused, 0.12);
        let plan_mode = self.plan_mode_on(key);
        let card_border = blend_color(c_border(), c_composer_focus_border(), focus_t);

        // Top-align the row so a parent `bottom_up` layout cannot vertically stretch/center the
        // block and shift the field off-screen.
        let row = ui.horizontal_top(|ui| {
            if pad > 0.0 {
                ui.add_space(pad);
            }
            ui.vertical(|ui| {
                let composer_w = chat_column_max.min(column_center_w);
                ui.set_width(composer_w);
                self.render_composer_status(ui, key);
                let mut controls_rect = egui::Rect::NOTHING;
                let composer_card = Frame::new()
                    .fill(c_bg_elevated())
                    .stroke(Stroke::new(1.0, card_border))
                    .corner_radius(crate::theme::RADIUS_PANEL)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 4],
                        blur: 18,
                        spread: 0,
                        color: if active_palette().dark_base {
                            Color32::from_black_alpha(95)
                        } else {
                            Color32::from_black_alpha(24)
                        },
                    })
                    .inner_margin(Margin {
                        left: 16,
                        right: COMPOSER_PAD_RIGHT as i8,
                        top: 14,
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        // === Tray: checklist, plan hand-off, recovery, delegated tasks, work
                        // tree setup, review comments, queue. Capped in height so the text
                        // field never gets pushed out of reach.
                        self.render_composer_tray(ui, key);
                        let Some(key) = self.row_of_chat(chat) else {
                            return egui::Rect::NOTHING;
                        };
                        // === Transient notice (blocked send, rejected attachment, …) ===
                        self.render_composer_notice(ui, key);
                        self.render_next_agent_hint(ui, key);
                        if self.composer(key).editing_last_prompt.is_some() {
                            let undo_note = self
                                .run_state(key)
                                .and_then(|run| run.undo_journal.as_ref())
                                .map(|journal| {
                                    journal
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .changed_files()
                                });
                            let label = match undo_note {
                                Some(Some(0)) => "Editing previous prompt".to_string(),
                                Some(Some(1)) => "Editing previous prompt · sending undoes the 1 file it changed".to_string(),
                                Some(Some(n)) => format!(
                                    "Editing previous prompt · sending undoes the {n} files it changed"
                                ),
                                _ => "Editing previous prompt · sending undoes its file changes"
                                    .to_string(),
                            };
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(label)
                                        .size(FS_SMALL)
                                        .color(c_warning_fg()),
                                );
                                if crate::ui::chrome::mini_button(ui, "Cancel").clicked() {
                                    self.act_in(key, Self::cancel_edit_last_prompt);
                                }
                            });
                            ui.add_space(COMPOSER_GAP);
                        }

                        // === Attachment thumbnails (above the text, like Cursor) ===
                        if !self.composer(key).pending_images.is_empty() {
                            self.render_attachment_thumbnails(ui, key);
                            ui.add_space(COMPOSER_GAP);
                        }

                        self.render_text_attachments(ui, key);
                        self.render_mention_chips(ui, key);

                        // === Text area ===
                        // The `/` and `@` menus take their keys first so they don't reach the TextEdit.
                        let slash_menu_open = self.slash_menu_keys(ui, key, input_id, composer_focused);
                        let Some(key) = self.row_of_chat(chat) else {
                            return egui::Rect::NOTHING;
                        };
                        let mention_menu_open = if slash_menu_open {
                            false
                        } else {
                            self.mention_menu_keys(ui, key, input_id, composer_focused)
                        };
                        // desired_rows(1) keeps it compact; it grows naturally
                        // as the user types (both newlines and soft-wrap).
                        let mut te_output = composer_text_edit(
                            ui,
                            &mut self.composer_mut(key).input,
                            input_id,
                            slash_menu_open || mention_menu_open,
                            plan_mode,
                        );
                        draft_laid_out |= !te_output.galley.job.text.is_empty();
                        self.composer_text_menu(
                            ui, key,
                            input_id,
                            &te_output.response,
                            &te_output.galley,
                            te_output.galley_pos,
                        );
                        self.render_slash_menu(
                            ui, key,
                            input_id,
                            te_output.response.rect,
                            te_output.response.has_focus(),
                        );
                        let Some(key) = self.row_of_chat(chat) else {
                            return egui::Rect::NOTHING;
                        };
                        if !slash_menu_open {
                            self.render_mention_menu(
                                ui, key,
                                input_id,
                                te_output.response.rect,
                                te_output.response.has_focus(),
                            );
                        }
                        if current && self.conv.composers.focus_next_frame {
                            // Navigation should put the caret at the end of any existing draft,
                            // not at egui's default/start position.
                            // A press in the text puts it where it was made.
                            if !te_output.response.is_pointer_button_down_on() {
                                let end = self.composer(key).input.chars().count();
                                let end = CCursorRange::one(CCursor::new(end));
                                te_output.state.cursor.set_char_range(Some(end));
                                te_output.state.store(ui.ctx(), input_id);
                            }
                            te_output.response.request_focus();
                            self.conv.composers.focus_next_frame = false;
                        }

                        // Tab brought the keyboard here, so this chat becomes the current one.
                        // Not when it was until now: the keyboard is still to follow from it.
                        if key != self.active_session_key()
                            && te_output.response.has_focus()
                            && self.conv.composers.last_current != Some(chat)
                        {
                            self.focus_chat(key);
                        }

                        let galley_h = te_output.galley.rect.height().min(160.0);
                        self.composer_mut(key).measured_text_h = galley_h;

                        // Enter → send, Shift+Enter → newline; ↑/↓ → input history.
                        // Suppressed while the confirm modal is up: Enter there means
                        // "confirm", not "send".
                        let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let shift_held = ui.input(|i| i.modifiers.shift);
                        if composer_focused
                            && te_output.response.has_focus()
                            && enter_pressed
                            && !shift_held
                            && !self.any_modal_open(ui.ctx())
                            && (self.composer_has_message(key) || self.dictation_active_here())
                        {
                            let (command, alt) =
                                ui.input(|i| (i.modifiers.command, i.modifiers.alt));
                            // Cmd/Ctrl+Alt+Enter: send, then start another chat right away.
                            self.conv.composers.alternate_send = command && !alt;
                            self.send_message();
                            if command && alt && self.composer(key).input.is_empty() {
                                self.new_chat();
                                self.notify_composer(
                                    "Sent. The previous chat keeps working in the sidebar.",
                                );
                            }
                        }
                        if key == self.active_session_key() && te_output.response.has_focus() {
                            self.handle_composer_history_keys(ui, &te_output.response);
                        }
                        let Some(key) = self.row_of_chat(chat) else {
                            return egui::Rect::NOTHING;
                        };

                        ui.add_space(COMPOSER_CONTROLS_GAP);

                        // Selectors and actions share a centered baseline, independent of the
                        // text editor's height and the selected provider's label length.
                        // The open completion menu owns Enter.
                        let show_hint = composer_focused && !slash_menu_open && !mention_menu_open;
                        let builder = egui::UiBuilder::new().id(input_id.with("controls"));
                        let controls = ui.scope_builder(builder, |ui| {
                            ui.spacing_mut().interact_size.y = CONTROL_HEIGHT;
                            self.render_controls_row(ui, key, show_hint)
                        });
                        controls_rect = controls.response.rect;
                        controls.inner
                    });
                // In a small pane part of the card is cut off: what is there belongs to something
                // else.
                let card = composer_card.response.rect.intersect(ui.clip_rect());
                self.conv.composers.chat_mut(chat).last_card_rect =
                    Some(card).filter(egui::Rect::is_positive);
                self.paint_composer_activity(ui, key, composer_card.response.rect, composer_card.inner);

                // The padding is part of the input target. Controls keep their own focus so
                // clicking a picker can be followed by keyboard navigation or Tab.
                let clicked_inside_card = ui.ctx().input(|i| {
                    i.pointer.primary_clicked()
                        && i.pointer
                            .interact_pos()
                            .is_some_and(|pos| card.contains(pos)
                                && !controls_rect.contains(pos))
                });
                if clicked_inside_card {
                    ui.ctx().memory_mut(|m| m.request_focus(input_id));
                }
            });
            if pad > 0.0 {
                ui.add_space(pad);
            }
        });
        let measured_h = row.response.rect.height();
        let composer = self.conv.composers.chat_mut(chat);
        let draft_cleared =
            draft_laid_out && composer.input.is_empty() && !composer.has_attachments();
        if draft_cleared {
            // Sending clears content that was already laid out. Deleting the final character
            // does not: TextEdit has already measured the empty field in this pass, so keep
            // its valid height rather than resetting the floating composer's anchor to zero.
            composer.measured_full_h = 0.0;
            ui.ctx().request_discard("composer draft cleared");
        } else if (measured_h - composer.measured_full_h).abs() > 0.5 {
            composer.measured_full_h = measured_h;
            // The floating rect was positioned earlier in this pass using the old height.
            // Re-run layout before painting instead of exposing one incorrectly anchored frame.
            ui.ctx().request_discard("composer height changed");
        }
    }

    /// The keyboard stays in the composer when another chat becomes the current one, unless
    /// something else took it.
    pub(super) fn follow_current_chat_with_keyboard(&mut self, ctx: &egui::Context) {
        let chat = self.active_session().chat_id;
        let before = self.conv.composers.last_current.replace(chat);
        if let Some(before) = before.filter(|before| *before != chat) {
            ctx.memory_mut(|memory| {
                if memory.has_focus(composers::input_id(before)) {
                    memory.request_focus(composers::input_id(chat));
                }
            });
        }
    }

    /// A fixed-height row whose controls disappear by priority as the column narrows.
    fn render_controls_row(&mut self, ui: &mut Ui, key: SessionKey, show_hint: bool) -> egui::Rect {
        ui.spacing_mut().item_spacing.x = 6.0;
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            egui::vec2(width, SEND_DIAM),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| self.render_action_controls(ui, key, show_hint, width),
        )
        .inner
    }

    /// Round `+` button that opens the image picker.
    fn render_attach_button(&mut self, ui: &mut Ui, key: SessionKey) {
        let attach = crate::ui::chrome::icon_button_core(
            ui,
            ICON_PLUS,
            egui::vec2(ATTACH_DIAM, ATTACH_DIAM),
            13.5,
            false,
            &crate::ui::chrome::IconButtonLook {
                fill: Color32::TRANSPARENT,
                hover_fill: c_row_hover(),
                stroke: Color32::TRANSPARENT,
                hover_stroke: Color32::TRANSPARENT,
                rounding: CornerRadius::same((ATTACH_DIAM * 0.5) as u8),
                glyph: c_text_muted(),
            },
        )
        .on_hover_text("Attach files or images (or drop them here)");
        if attach.clicked() {
            self.act_in(key, Self::pick_attachments);
        }
    }

    /// Evidence mode: a "verified" glyph while off, an accent "Evidence" chip while on.
    fn render_evidence_toggle(&mut self, ui: &mut Ui, key: SessionKey) {
        let on = self
            .run_state(key)
            .is_some_and(|r| r.evidence_mode.enabled());
        let hover = if on {
            "Evidence mode is on: when changes need proof, oxi captures before/after screenshots \
             and runs checks, then shows a verified report under the reply. You can toggle it \
             while the agent works; valid existing evidence is reused. Click (or send /evidence) \
             to turn it off."
        } else {
            "Evidence mode: prove changes work. oxi captures before/after screenshots and runs \
             checks, then shows a verified report under the reply. Informational replies need \
             no proof."
        };
        let button = mode_toggle(ui, ICON_VERIFIED, "Evidence", on, hover);
        button.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                ui.is_enabled(),
                on,
                "Evidence mode",
            )
        });
        if button.clicked() {
            self.act_in(key, |app| {
                app.run_state_mut(key).evidence_mode.toggle();
                app.conv.composers.focus_next_frame = true;
            });
        }
    }

    pub(super) fn composer_has_attachments(&self, key: SessionKey) -> bool {
        // send_message turns review comments into a text attachment just before sending. They go
        // out with the current chat's messages only.
        self.composer(key).has_attachments()
            || (key == self.active_session_key() && self.has_review_comments())
    }

    pub(super) fn composer_has_message(&self, key: SessionKey) -> bool {
        !self.composer(key).input.trim().is_empty() || self.composer_has_attachments(key)
    }

    fn composer_send_control(&self, key: SessionKey) -> SendControl {
        use super::compaction::{SlashCommand, composer_browser_command};

        let offline = self.remote_offline(key);
        let waiting = self.waiting_response(key);
        let setup = self.setup_holding_agent(key.workspace_idx).is_some();
        let dictating = key == self.active_session_key() && self.dictation_active_here();
        let send_pending = self.conv.voice_ui.send_when_done && dictating;
        let can_send = (self.composer_has_message(key) || dictating) && !send_pending;
        let stop = waiting && !can_send && !send_pending;
        let mac = cfg!(target_os = "macos");
        let mut hints: &'static [&'static str] = &[];
        let (label, hover) = if send_pending {
            ("Send message", "Sends when the transcript is ready")
        } else if offline {
            let is_local = self.daemon_host_of_workspace(key.workspace_idx)
                == Some(super::remote::LOCAL_MACHINE);
            (
                if stop {
                    "Stop generation"
                } else {
                    "Send message"
                },
                if is_local {
                    "Reconnecting to the local oxi daemon…"
                } else {
                    "Reconnect to the server first"
                },
            )
        } else if stop {
            (
                "Stop generation",
                if mac {
                    "Stop generation (Cmd+.)"
                } else {
                    "Stop generation (Ctrl+.)"
                },
            )
        } else if can_send
            && self.composer(key).editing_last_prompt.is_none()
            && matches!(
                composer_browser_command(
                    &self.composer(key).input,
                    self.composer_has_attachments(key)
                ),
                Some(SlashCommand::Browser(_))
            )
        {
            ("Open browser", "Open a browser tab (Enter)")
        } else if can_send && (waiting || setup) {
            let attached = self.composer_has_attachments(key);
            let steerable = self
                .run_state(key)
                .is_some_and(|run| run.accepts_follow_up(attached));
            match super::compaction::parse_slash_command(&self.composer(key).input) {
                Some(SlashCommand::Evidence(None)) if !attached => {
                    ("Toggle evidence mode", "Toggle evidence mode (Enter)")
                }
                Some(SlashCommand::Image(_)) => (
                    "Generate image",
                    if waiting {
                        "Wait for the current response to finish before generating an image"
                    } else {
                        "Generate image (Enter)"
                    },
                ),
                _ if setup => {
                    hints = &["Enter queues"];
                    (
                        "Queue message",
                        "Queue until work tree setup finishes (Enter)",
                    )
                }
                _ if steerable && self.conv.settings.steer_follow_ups => {
                    hints = if mac {
                        &["Enter sends now · Cmd+Enter queues", "Enter sends now"]
                    } else {
                        &["Enter sends now · Ctrl+Enter queues", "Enter sends now"]
                    };
                    let hover = if mac {
                        "Add to the current response (Enter)\nCmd+Enter queues it for later"
                    } else {
                        "Add to the current response (Enter)\nCtrl+Enter queues it for later"
                    };
                    ("Steer current response", hover)
                }
                _ if steerable => {
                    hints = if mac {
                        &["Enter queues · Cmd+Enter sends now", "Enter queues"]
                    } else {
                        &["Enter queues · Ctrl+Enter sends now", "Enter queues"]
                    };
                    let hover = if mac {
                        "Queue for later (Enter)\nCmd+Enter adds it to the current response"
                    } else {
                        "Queue for later (Enter)\nCtrl+Enter adds it to the current response"
                    };
                    ("Queue message", hover)
                }
                _ => {
                    hints = &["Enter queues"];
                    (
                        "Queue message",
                        "Queue until the current response finishes (Enter)",
                    )
                }
            }
        } else if self.composer(key).editing_last_prompt.is_some() {
            ("Restore changes and send", "Restore changes and send")
        } else {
            if self.session_by_key(key).messages.is_empty() {
                hints = SEND_HINTS;
            }
            (
                "Send message",
                if can_send {
                    "Send message (Enter)"
                } else {
                    "Type a message or attach a file"
                },
            )
        };
        SendControl {
            stop,
            enabled: !offline && (stop || can_send),
            label,
            hover,
            hints,
        }
    }

    fn render_action_controls(
        &mut self,
        ui: &mut Ui,
        key: SessionKey,
        show_hint: bool,
        width: f32,
    ) -> egui::Rect {
        // Context, usage limits and output speed live in the status bar. Selectors can shed
        // secondary options and truncate the provider in the rest.
        // The narrow selector still has both a model badge and an overflow menu.
        let room = width - SEND_DIAM - 6.0;
        let mut budget = room - selectors::MIN_SELECTOR_WIDTH;
        // Keep Stop available even if a recording was started with Space in a narrow pane.
        let current = key == self.active_session_key();
        let recording = current && self.conv.voice_ui.recording;
        let mut show_mic =
            recording || (self.conv.settings.dictation.enabled && budget >= MIC_DIAM + 6.0);
        let mic_width = voice_context::mic_width(recording, width, budget);
        if show_mic {
            budget -= mic_width + 6.0;
        }
        // "Send to both" while another chat is on screen, right of everything but send / mic.
        // While on, the user has to see it: it gets shorter, and at last takes the place of all
        // but send and Stop.
        let mut show_selector = true;
        let sends_to = self.send_to_all_offered_from(key);
        let send_to_all = sends_to.and_then(|chats| {
            let on = self.send_to_all_on();
            let forms = if on { 3 } else { 1 };
            let labels = toggle_labels(chats).into_iter().take(forms);
            let mut toggles: Vec<_> = labels
                .map(|label| SendToAllToggle::new(ui, chats, on, label))
                .collect();
            if let Some(at) = toggles.iter().position(|t| budget >= t.width() + 6.0) {
                budget -= toggles[at].width() + 6.0;
                return Some(toggles.swap_remove(at));
            }
            let room = room - if recording { mic_width + 6.0 } else { 0.0 };
            let shortest = toggles.pop().filter(|_| on)?;
            let left = room - shortest.width() - 6.0;
            if left < 0.0 {
                return None;
            }
            show_mic = recording;
            show_selector = left >= selectors::MIN_SELECTOR_WIDTH;
            Some(shortest)
        });
        let show_attach = budget >= ATTACH_DIAM + 6.0;
        if show_attach {
            budget -= ATTACH_DIAM + 6.0;
        }
        // Plan and Evidence: a glyph while off, a labelled accent chip while on.
        let plan_w = if self.plan_mode_on(key) {
            62.0
        } else {
            ATTACH_DIAM
        };
        let show_plan = budget >= plan_w + 6.0;
        if show_plan {
            budget -= plan_w + 6.0;
        }
        let evidence_on = self
            .run_state(key)
            .is_some_and(|r| r.evidence_mode.enabled());
        let evidence_w = if evidence_on { 86.0 } else { ATTACH_DIAM };
        let show_evidence = budget >= evidence_w + 6.0;
        // ── Right: round send / stop button ────────────────────────────────
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let control = self.composer_send_control(key);
            // The press can have changed what the button is, by making this chat the current one
            // (review comments then wait to be sent). It does what the user pressed.
            let button = match (control.stop, control.enabled) {
                (_, false) => SendButton::Disabled,
                (true, true) => SendButton::Stop,
                (false, true) => SendButton::Send,
            };
            let composer = self.composer_mut(key);
            let before = std::mem::replace(&mut composer.send_button, button);
            if ui.input(|i| i.pointer.primary_pressed()) {
                composer.send_pressed = Some(before);
            }
            let pressed = composer.send_pressed.unwrap_or(button);
            if !ui.input(|i| i.pointer.primary_down()) {
                composer.send_pressed = None;
            }
            let icon = if control.stop { ICON_STOP } else { ICON_SEND };
            let (fill, fg) = if control.enabled {
                (c_send_bg(), c_send_fg())
            } else {
                (c_bg_elevated_2(), c_text_faint())
            };
            let send = ui
                .add_enabled(
                    control.enabled,
                    Button::new(crate::ui::chrome::icon_glyph_rich(icon, 15.0, fg))
                        .min_size(egui::vec2(SEND_DIAM, SEND_DIAM))
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(SEND_DIAM * 0.5),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(control.hover)
                .on_disabled_hover_text(control.hover);
            send.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    control.enabled && ui.is_enabled(),
                    control.label,
                )
            });
            if send.clicked() {
                match pressed {
                    SendButton::Send => self.act_in(key, Self::send_message),
                    SendButton::Stop if self.waiting_response(key) => {
                        self.act_in(key, Self::send_abort);
                    }
                    SendButton::Stop | SendButton::Disabled => {}
                }
            }

            let toggle = send_to_all.map(|toggle| toggle.show(ui));
            if sends_to.is_some() {
                let seen = |toggle: &egui::Response| ui.clip_rect().contains_rect(toggle.rect);
                self.composer_mut(key).send_to_all_hidden = !toggle.as_ref().is_some_and(seen);
            }
            if toggle.is_some_and(|toggle| toggle.clicked()) {
                self.toggle_send_to_all();
            }

            // ── Mic (dictation) button, only when configured in Settings ──
            if show_mic {
                self.render_mic_button(ui, key, mic_width);
            }

            // With an id of its own, like the row: what comes before it can come and go.
            let left = egui::UiBuilder::new()
                .id(self.composer_input_id(key).with("selectors_row"))
                .layout(egui::Layout::left_to_right(egui::Align::Center));
            ui.scope_builder(left, |ui| {
                if show_attach {
                    self.render_attach_button(ui, key);
                }
                if show_plan {
                    self.render_plan_toggle(ui, key);
                }
                if show_evidence {
                    self.render_evidence_toggle(ui, key);
                }
                if show_selector {
                    self.render_model_selector(ui, key);
                }
                if show_hint {
                    for &hint in control.hints {
                        if composer_text_fits(ui, hint, 8.0) {
                            ui.add_space(8.0);
                            ui.label(RichText::new(hint).size(FS_TINY).color(c_text_muted()));
                            break;
                        }
                    }
                }
            });
            send.rect
        })
        .inner
    }

    /// Image attachment thumbnails shown at the top of the composer, each with a
    /// corner remove button (Cursor-style).
    pub(crate) fn render_attachment_thumbnails(&mut self, ui: &mut Ui, key: SessionKey) {
        let mut remove_idx: Option<usize> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            for (i, (mime, data)) in self.composer(key).pending_images.iter().enumerate() {
                let tex = composer_thumb_texture(ui, data);
                let size = match &tex {
                    Some(tex) => {
                        let mut sz = tex.size_vec2();
                        if sz.y > 0.0 {
                            sz *= THUMB_H / sz.y;
                        }
                        if sz.x > THUMB_MAX_W {
                            sz *= THUMB_MAX_W / sz.x;
                        }
                        sz
                    }
                    None => egui::vec2(THUMB_H * 1.6, THUMB_H),
                };
                // Allocated at its final size so the row wraps: a `Frame` is placed before its
                // size is known, so many images ran off the right and widened the composer.
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let radius = CornerRadius::same(crate::theme::RADIUS_CHIP);
                ui.painter().rect_filled(rect, radius, c_bg_input());
                if let Some(tex) = tex {
                    Image::new((tex.id(), size))
                        .corner_radius(radius)
                        .paint_at(ui, rect);
                } else {
                    let short = mime.strip_prefix("image/").unwrap_or(mime.as_str());
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        short,
                        egui::FontId::proportional(FS_TINY),
                        c_text_muted(),
                    );
                }
                ui.painter().rect_stroke(
                    rect,
                    radius,
                    Stroke::new(1.0, c_border()),
                    egui::StrokeKind::Inside,
                );

                // Corner remove (×) overlay positioned over the top-right of the thumbnail. It
                // floats over everything, so not where a small group cuts the thumbnail off.
                let x_pos = egui::pos2(rect.right() - 18.0, rect.top() + 4.0);
                let x_size = egui::vec2(15.0, 15.0);
                if !ui
                    .clip_rect()
                    .contains_rect(egui::Rect::from_min_size(x_pos, x_size))
                {
                    continue;
                }
                egui::Area::new(self.composer_input_id(key).with(("remove_image", i)))
                    .order(Order::Foreground)
                    .fixed_pos(x_pos)
                    .show(ui.ctx(), |ui| {
                        if crate::ui::chrome::icon_button_core(
                            ui,
                            ICON_CLOSE,
                            x_size,
                            12.0,
                            false,
                            &crate::ui::chrome::IconButtonLook {
                                fill: c_bg_main(),
                                hover_fill: c_bg_main(),
                                stroke: c_border(),
                                hover_stroke: c_border(),
                                rounding: CornerRadius::same(RADIUS_CHIP),
                                glyph: c_text(),
                            },
                        )
                        .on_hover_text("Remove image")
                        .clicked()
                        {
                            remove_idx = Some(i);
                        }
                    });
            }
        });
        if let Some(i) = remove_idx {
            self.composer_mut(key).pending_images.remove(i);
        }
    }
}

/// Room around the "Send to both" label.
const SEND_TO_ALL_PAD: egui::Vec2 = egui::vec2(10.0, 6.0);

/// "Send to both", or "Send to all (3)", beside send while other groups show chats you can send
/// to: a checkbox-like text toggle, accented while on.
struct SendToAllToggle {
    /// The chats it reaches, the current one included.
    chats: usize,
    on: bool,
    galley: std::sync::Arc<egui::Galley>,
}

impl SendToAllToggle {
    /// It says `label`, which can be short; its accessible name is always the whole one.
    fn new(ui: &Ui, chats: usize, on: bool, label: String) -> Self {
        let galley = ui.painter().layout_no_wrap(
            if on {
                format!("\u{2713} {label}")
            } else {
                label
            },
            egui::FontId::proportional(FS_TINY),
            if on { c_accent() } else { c_text_muted() },
        );
        Self { chats, on, galley }
    }

    fn width(&self) -> f32 {
        self.galley.size().x + SEND_TO_ALL_PAD.x
    }

    fn show(self, ui: &mut Ui) -> egui::Response {
        let Self { chats, on, galley } = self;
        let (rect, resp) =
            ui.allocate_exact_size(galley.size() + SEND_TO_ALL_PAD, egui::Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                ui.is_enabled(),
                on,
                toggle_label(chats),
            )
        });
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(RADIUS_ROW), c_row_hover());
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        ui.painter().galley(
            rect.center() - galley.size() * 0.5,
            galley,
            egui::Color32::PLACEHOLDER,
        );
        resp.on_hover_text(toggle_hint(chats))
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn follow_up_controls_only_offer_actions_the_agent_can_take() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.active_workspace_mut().root_path = "project".into();
        app.conv.composers = Default::default();
        app.conv.review_comments.clear();
        let key = app.active_session_key();
        app.run_state_mut(key).begin_waiting_response();
        assert!(app.composer_send_control(key).stop);

        app.conv.settings.steer_follow_ups = true;
        app.current_composer_mut().input = "Include tests".into();
        let queue_only = |app: &OxiApp| {
            let control = app.composer_send_control(key);
            assert!(control.enabled && !control.stop);
            assert_eq!(control.label, "Queue message");
            assert_eq!(control.hints, &["Enter queues"]);
            assert!(!control.hover.contains("+Enter"));
        };
        queue_only(&app);
        app.run_state_mut(key).steer = Some(Default::default());
        let alternate = if cfg!(target_os = "macos") {
            "Cmd+Enter"
        } else {
            "Ctrl+Enter"
        };
        let steer = app.composer_send_control(key);
        assert_eq!(steer.label, "Steer current response");
        assert!(steer.hover.contains(alternate));
        assert_eq!(
            steer.hints[0],
            format!("Enter sends now · {alternate} queues")
        );
        app.conv.settings.steer_follow_ups = false;
        let queue = app.composer_send_control(key);
        assert_eq!(queue.label, "Queue message");
        assert!(queue.hover.contains(alternate));
        assert_eq!(
            queue.hints[0],
            format!("Enter queues · {alternate} sends now")
        );

        app.conv.settings.steer_follow_ups = true;
        app.current_composer_mut()
            .pending_images
            .push(("image/png".into(), vec![1]));
        queue_only(&app);
        app.current_composer_mut().pending_images.clear();
        app.current_composer_mut()
            .pending_texts
            .push(crate::model::UserAttachment::Text {
                name: "test.rs".into(),
                text: "fn test() {}".into(),
            });
        queue_only(&app);
        app.current_composer_mut().pending_texts.clear();
        app.current_composer_mut().input.clear();
        app.conv
            .review_comments
            .push(crate::app::review_comments::lines_target(
                "project",
                "test.rs",
                "HEAD",
                "fn test() {}",
                (0, 0),
                &[],
            ));
        queue_only(&app);

        app.conv.review_comments.clear();
        app.current_composer_mut().input = "/evidence".into();
        assert_eq!(app.composer_send_control(key).label, "Toggle evidence mode");
        app.current_composer_mut().input = "/img a duck".into();
        assert_eq!(app.composer_send_control(key).label, "Generate image");
        app.current_composer_mut().input = "Add tests".into();
        app.active_workspace_mut().root_path = "ssh://example/repo".into();
        let offline = app.composer_send_control(key);
        assert!(!offline.enabled && offline.hints.is_empty());
        assert!(offline.hover.contains("Reconnect"));
    }

    #[test]
    fn preedit_is_in_the_composer_before_send_and_commit_replaces_it() {
        let ctx = egui::Context::default();
        let id = Id::new("composer_input");
        let mut input = String::new();
        for (event, expected) in [
            (
                egui::ImeEvent::Preedit {
                    text: "ciornă".into(),
                    active_range_chars: None,
                },
                "ciornă",
            ),
            (egui::ImeEvent::Commit("final".into()), "final"),
        ] {
            let _ = ctx.run_ui(
                egui::RawInput {
                    events: vec![egui::Event::Ime(event)],
                    ..Default::default()
                },
                |ui| {
                    ctx.memory_mut(|m| m.request_focus(id));
                    composer_text_edit(ui, &mut input, id, false, false);
                },
            );
            assert_eq!(input, expected);
        }
    }

    #[test]
    fn enter_preserves_mid_draft_text_and_selection_until_send() {
        for (modifiers, end, expected) in [
            (egui::Modifiers::NONE, 2, "a nice prompt"),
            (egui::Modifiers::NONE, 6, "a nice prompt"),
            (egui::Modifiers::COMMAND, 6, "a nice prompt"),
            (egui::Modifiers::SHIFT, 2, "a \nnice prompt"),
            (egui::Modifiers::SHIFT, 6, "a \n prompt"),
        ] {
            let ctx = egui::Context::default();
            let id = Id::new("composer_input");
            let mut input = String::from("a nice prompt");
            let _ = ctx.run_ui(
                egui::RawInput {
                    modifiers,
                    events: vec![egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ui| {
                    ctx.memory_mut(|m| m.request_focus(id));
                    let mut state = TextEdit::load_state(&ctx, id).unwrap_or_default();
                    state.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(2),
                        CCursor::new(end),
                    )));
                    state.store(&ctx, id);
                    let output = composer_text_edit(ui, &mut input, id, false, false);
                    assert!(output.response.has_focus());
                    assert!(ui.input(|i| i.key_pressed(egui::Key::Enter)));
                },
            );
            assert_eq!(input, expected, "{modifiers:?}, selection 2..{end}");
        }
    }

    #[test]
    fn typing_does_not_paint_scroll_fades_over_the_editor() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let ctx = egui::Context::default();
            crate::theme::apply_theme(&ctx, "dark");
            ctx.set_pixels_per_point(scale);
            let id = Id::new("composer_input");
            ctx.memory_mut(|m| m.request_focus(id));
            let mut input = String::new();
            for insert in ["", "h", "e", "l", "l", "o", "", "\n", "ă", ""] {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(600.0, 500.0),
                        )),
                        events: if insert.is_empty() {
                            vec![]
                        } else if insert == "\n" {
                            vec![egui::Event::Key {
                                key: egui::Key::Enter,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers::SHIFT,
                            }]
                        } else {
                            vec![egui::Event::Text(insert.into())]
                        },
                        ..Default::default()
                    },
                    |ui| {
                        ui.scope_builder(
                            egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                                egui::pos2(10.0, 300.9375),
                                egui::vec2(550.0, 180.0),
                            )),
                            |ui| {
                                composer_text_edit(ui, &mut input, id, false, false);
                            },
                        );
                    },
                );
                assert!(
                    !output
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape, egui::Shape::Mesh(_))),
                    "unexpected scroll fade on draft {input:?}, scale {scale}"
                );
            }
        }
    }

    #[test]
    fn placeholder_and_first_keystroke_are_painted_in_the_same_frame() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for plan_mode in [false, true] {
                let ctx = egui::Context::default();
                crate::theme::apply_theme(&ctx, "dark");
                ctx.set_pixels_per_point(scale);
                let id = Id::new("composer_input");
                let mut input = String::new();
                ctx.memory_mut(|m| m.request_focus(id));
                for events in [
                    vec![],
                    vec![egui::Event::Text("ă".into())],
                    vec![egui::Event::Key {
                        key: egui::Key::Backspace,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                ] {
                    let full = ctx.run_ui(
                        egui::RawInput {
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            let output = composer_text_edit(ui, &mut input, id, false, plan_mode);
                            assert_eq!(output.galley.job.text, input, "scale {scale}");
                        },
                    );
                    let expected = if input.is_empty() {
                        if plan_mode {
                            "Describe what to plan…"
                        } else {
                            "Ask anything, @ to mention, / for actions"
                        }
                    } else {
                        &input
                    };
                    assert!(full.shapes.iter().any(|shape| {
                        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == expected && shape.clip_rect.width() > 0.0)
                    }), "scale {scale}: missing visible {expected:?}");
                }
            }
        }
    }

    #[test]
    fn single_line_typing_keeps_existing_glyphs_and_height_stable() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let ctx = egui::Context::default();
            crate::theme::apply_theme(&ctx, "dark");
            ctx.set_pixels_per_point(scale);
            let id = Id::new("composer_input");
            let mut input = "a".to_owned();
            let mut height: f32 = 80.0;
            let mut previous = None;
            ctx.memory_mut(|m| m.request_focus(id));
            for (frame, insert) in ["", "", "", "b", "c", "g", "ă", "î", "ș", "ț", " ", "d"]
                .into_iter()
                .enumerate()
            {
                let mut geometry = None;
                let full = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(600.0, 500.0),
                        )),
                        events: if insert.is_empty() {
                            vec![]
                        } else {
                            vec![egui::Event::Text(insert.into())]
                        },
                        ..Default::default()
                    },
                    |ui| {
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(10.0, ui.max_rect().bottom() - height.max(80.0)),
                            egui::vec2(560.0, height.max(80.0)),
                        );
                        let row = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                            Frame::new()
                                .inner_margin(Margin::same(COMPOSER_FRAME_MARGIN as i8))
                                .show(ui, |ui| {
                                    let output =
                                        composer_text_edit(ui, &mut input, id, false, false);
                                    geometry =
                                        Some((output.galley_pos, output.response.rect.height()));
                                    ui.add_space(COMPOSER_GAP);
                                    let _ = ui.button("Send");
                                });
                        });
                        let measured = row.response.rect.height();
                        if (measured - height).abs() > 0.5 {
                            height = measured;
                            ctx.request_discard("composer height changed");
                        }
                    },
                );
                let geometry = geometry.unwrap();
                if frame >= 3
                    && let Some(previous) = previous
                {
                    assert_eq!(geometry, previous, "scale {scale}, draft {input:?}");
                    assert_eq!(full.platform_output.num_completed_passes, 1);
                }
                previous = Some(geometry);
            }
        }
    }

    #[test]
    fn typing_keeps_short_input_visible_in_bottom_anchored_composer() {
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx, "dark");
        let id = Id::new("composer_input");
        let mut input = String::new();
        let mut height: f32 = 80.0;
        let mut observed = Vec::new();
        ctx.memory_mut(|m| m.request_focus(id));
        let mut expected = String::new();
        for insert in [
            "", "a", "b", "c", "\n", "d", "e", "\n", "f", "g", "h", "\n", "i", "j", "\n", "k", "l",
            "\n", "m", "n", "\n", "o", "p",
        ] {
            expected.push_str(insert);
            observed.clear();
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 500.0),
                    )),
                    events: if insert.is_empty() {
                        vec![]
                    } else if insert == "\n" {
                        vec![egui::Event::Key {
                            key: egui::Key::Enter,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::SHIFT,
                        }]
                    } else {
                        vec![egui::Event::Text(insert.into())]
                    },
                    ..Default::default()
                },
                |ui| {
                    let bottom = ui.max_rect().bottom();
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(10.0, bottom - height.max(80.0)),
                        egui::vec2(560.0, height.max(80.0)),
                    );
                    let row = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        Frame::new()
                            .inner_margin(Margin::same(COMPOSER_FRAME_MARGIN as i8))
                            .show(ui, |ui| {
                                let top = ui.cursor().top();
                                let output = composer_text_edit(ui, &mut input, id, false, false);
                                observed.push((
                                    output.galley_pos.y - top,
                                    output.galley.size().y,
                                    output.response.rect,
                                ));
                                ui.add_space(COMPOSER_GAP);
                                ui.horizontal(|ui| {
                                    let _ = ui.button("Send");
                                });
                            });
                    });
                    let measured = row.response.rect.height();
                    if (measured - height).abs() > 0.5 {
                        height = measured;
                        ctx.request_discard("composer height changed");
                    }
                },
            );
            assert_eq!(input, expected);
            let (offset, text_height, rect) = observed.last().unwrap();
            assert!(*text_height <= 160.0);
            assert!(
                offset.abs() < 0.5,
                "visible input moved while typing {input:?}: offset={offset}, rect={rect:?}, passes={observed:?}"
            );
        }
    }

    #[test]
    fn idle_input_settles_in_one_pass_at_fractional_scale() {
        // At 125% the scroll area's pixel-rounded content origin never equals its offset; the
        // stale-scroll check compared rects and discarded every pass, flickering the input.
        for scale in [1.0, 1.25, 1.5, 1.75] {
            let ctx = egui::Context::default();
            crate::theme::apply_theme(&ctx, "dark");
            ctx.set_pixels_per_point(scale);
            let id = Id::new("composer_input");
            let mut input = "a draft that is long enough to wrap in the composer. ".repeat(12);
            let mut passes = Vec::new();
            for _ in 0..6 {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::pos2(0.0, 0.3),
                            egui::vec2(600.0, 500.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        ctx.memory_mut(|m| m.request_focus(id));
                        ui.add_space(37.3);
                        composer_text_edit(ui, &mut input, id, false, false);
                    },
                );
                passes.push(output.platform_output.num_completed_passes);
            }
            assert_eq!(
                passes[3..],
                [1, 1, 1],
                "scale {scale}: passes per frame {passes:?}"
            );
        }
    }

    #[test]
    fn shortening_scrolled_input_does_not_paint_text_above_its_viewport() {
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx, "dark");
        let id = Id::new("composer_input");
        let mut input = "long draft\n".repeat(30);
        let mut frame = |replace: Option<&str>| {
            if let Some(text) = replace {
                input = text.into();
            }
            let mut offset = 0.0;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ctx.memory_mut(|m| m.request_focus(id));
                    let mut state =
                        egui::text_edit::TextEditState::load(&ctx, id).unwrap_or_default();
                    state
                        .cursor
                        .set_char_range(Some(CCursorRange::one(CCursor::new(
                            input.chars().count(),
                        ))));
                    state.store(&ctx, id);
                    let top = ui.cursor().top();
                    let output = composer_text_edit(ui, &mut input, id, false, false);
                    offset = output.galley_pos.y - top;
                },
            );
            offset
        };
        for _ in 0..3 {
            frame(None);
        }
        let offset = frame(Some("a"));
        assert!(
            offset.abs() < 0.5,
            "short text was painted outside viewport: offset={offset}"
        );
        assert!(frame(Some("ab")).abs() < 0.5);
    }

    #[test]
    fn typing_at_scroll_limit_keeps_caret_visible_in_the_same_frame() {
        let ctx = egui::Context::default();
        crate::theme::apply_theme(&ctx, "dark");
        let id = Id::new("composer_input");
        let mut input = "long draft\n".repeat(30);
        let mut frame = |events: Vec<egui::Event>| {
            let mut caret = egui::Rect::NOTHING;
            let full = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 500.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ctx.memory_mut(|m| m.request_focus(id));
                    let mut state =
                        egui::text_edit::TextEditState::load(&ctx, id).unwrap_or_default();
                    state
                        .cursor
                        .set_char_range(Some(CCursorRange::one(CCursor::new(
                            input.chars().count(),
                        ))));
                    state.store(&ctx, id);
                    let output = composer_text_edit(ui, &mut input, id, false, false);
                    let range = output.cursor_range.unwrap();
                    caret = output
                        .galley
                        .pos_from_cursor(range.primary)
                        .translate(output.galley_pos.to_vec2());
                },
            );
            let clip = full
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.job.text == input => Some(s.clip_rect),
                    _ => None,
                })
                .unwrap();
            (caret, clip)
        };
        for _ in 0..3 {
            frame(vec![]);
        }
        for _ in 0..3 {
            let (caret, clip) = frame(vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            }]);
            assert!(
                caret.bottom() <= clip.bottom() + 1.0,
                "caret clipped while typing: {caret:?}, viewport={clip:?}"
            );
        }
    }

    #[test]
    #[ignore = "UI review artifact; run with --ignored"]
    fn render_composer_typing_review() {
        for (width, scale) in [(640.0, 1.0), (320.0, 1.25), (420.0, 1.5)] {
            let id = Id::new("composer_input");
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(width, 400.0))
                .with_pixels_per_point(scale)
                .wgpu()
                .build_ui_state(
                    |ui, state: &mut (String, f32)| {
                        crate::theme::apply_theme(ui.ctx(), "dark");
                        ui.ctx().memory_mut(|m| m.request_focus(id));
                        let mut text_state =
                            egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
                        text_state
                            .cursor
                            .set_char_range(Some(CCursorRange::one(CCursor::new(
                                state.0.chars().count(),
                            ))));
                        text_state.store(ui.ctx(), id);
                        let available = ui.max_rect();
                        let rect = egui::Rect::from_min_max(
                            egui::pos2(available.left(), available.bottom() - state.1.max(80.0)),
                            available.right_bottom(),
                        );
                        let row = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                            Frame::new()
                                .fill(c_bg_elevated())
                                .inner_margin(Margin::same(COMPOSER_FRAME_MARGIN as i8))
                                .show(ui, |ui| {
                                    composer_text_edit(ui, &mut state.0, id, false, false);
                                    ui.add_space(COMPOSER_GAP);
                                    let _ = ui.button("Send");
                                });
                        });
                        let height = row.response.rect.height();
                        if (height - state.1).abs() > 0.5 {
                            state.1 = height;
                            ui.ctx().request_discard("composer height changed");
                        }
                    },
                    (
                        "A long editable draft with wrapping text.\n".repeat(25),
                        80.0,
                    ),
                );
            harness.run_steps(3);
            harness.event(egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            });
            harness.step();
            harness
                .render()
                .unwrap()
                .save(format!("/tmp/oxi-composer-long-{width}.png"))
                .unwrap();
            harness.state_mut().0 = "Text remains visible while typing.".into();
            harness.event(egui::Event::Text(" ă".into()));
            harness.step();
            harness
                .render()
                .unwrap()
                .save(format!("/tmp/oxi-composer-short-{width}.png"))
                .unwrap();
        }
    }

    #[test]
    fn provider_groups_include_every_provider_once() {
        use crate::settings::LlmProviderKind;

        let groups = composer_provider_groups(&LlmProviderKind::ALL);
        assert_eq!(groups.len(), 4);
        let mut grouped: Vec<_> = groups.into_iter().flat_map(|(_, kinds)| kinds).collect();
        let mut expected = LlmProviderKind::ALL.to_vec();
        grouped.sort();
        expected.sort();
        assert_eq!(grouped, expected);
    }

    #[test]
    fn provider_groups_filter_unconfigured_providers_and_empty_categories() {
        use crate::settings::LlmProviderKind::*;

        assert_eq!(
            composer_provider_groups(&[CodexAcp, CursorAcp, Ollama]),
            vec![
                ("Local / self-hosted", vec![Ollama]),
                ("Coding agents", vec![CursorAcp, CodexAcp]),
            ]
        );
        assert!(composer_provider_groups(&[]).is_empty());
    }

    #[test]
    fn optional_hint_never_expands_the_action_row() {
        for width in [40.0, 100.0, 180.0, 300.0, 520.0, 660.0, 800.0] {
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(width + 20.0, 100.0))
                .build_ui_state(
                    |ui, fits: &mut bool| {
                        ui.set_width(width);
                        let row = ui.horizontal(|ui| {
                            let (left, _) =
                                ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::hover());
                            let right = ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let (send, _) = ui.allocate_exact_size(
                                        egui::vec2(30.0, 30.0),
                                        Sense::hover(),
                                    );
                                    for &hint in SEND_HINTS {
                                        if composer_text_fits(ui, hint, 8.0) {
                                            ui.add_space(8.0);
                                            let response =
                                                ui.label(RichText::new(hint).size(FS_TINY));
                                            assert!(response.rect.right() <= send.left());
                                            assert!(response.rect.left() >= left.right());
                                            *fits = true;
                                            break;
                                        }
                                    }
                                },
                            );
                            assert!(right.response.rect.right() <= ui.max_rect().right() + 1.0);
                        });
                        assert!(row.response.rect.width() <= width + 1.0);
                    },
                    false,
                );
            harness.run_steps(3);
            assert_eq!(*harness.state(), width >= 180.0);
        }
    }
}
