//! Snapshot on explicit request only. Never rebuild a large transcript while hovering the status bar.
use super::*;
use crate::agent::runner::{HandoffPreview, archive_turn, handoff_preview};
use crate::model::{ChatMessage, UserAttachment};
use crate::ui::scrollbar::ScrollAreaExt as _;

pub(in crate::app) struct Inspector {
    provider: LlmProviderKind,
    count: usize,
    resume: bool,
    preview: HandoffPreview,
    number: usize,
    selected: Option<String>,
}

impl Inspector {
    fn new(messages: &[ChatMessage], provider: LlmProviderKind) -> Self {
        Self {
            provider,
            count: messages.len(),
            resume: false,
            preview: handoff_preview(messages, None),
            number: 1,
            selected: None,
        }
    }
}

impl OxiApp {
    pub(super) fn inspect_handoff(&mut self, ctx: &egui::Context, start: bool) {
        let key = self.active_session_key();
        let saved = self.run_state_mut(key).handoff_inspector.take();
        let provider = self.effective_active_config().provider;
        let messages = &self.session_by_key(key).messages;
        if messages.is_empty() || self.active_waiting_response() || self.compaction_active_for(key)
        {
            return;
        }
        let mut state = if start {
            Box::new(Inspector::new(messages, provider))
        } else if let Some(state) =
            saved.filter(|s| s.provider == provider && s.count == messages.len())
        {
            state
        } else {
            return;
        };
        let mut attach = None;
        let mut done = false;
        let modal = egui::Modal::new(egui::Id::new(("inspect_handoff", key))).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.).clamp(240., 680.));
            ui.heading(format!("Context inspector · {}", provider.label()));
            ui.label("Next turn preview. This shows chat history, not the agent’s private context or system prompt.");
            let resume = state.resume;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut state.resume, false, "New session");
                ui.selectable_value(&mut state.resume, true, "Resumed session");
            });
            if resume != state.resume {
                state.preview = handoff_preview(messages, state.resume.then_some(provider));
                state.selected = None;
            }
            let preview = &state.preview;
            let ratio = self.calibrated_chars_per_token(key);
            let tokens = (preview.text.chars().count() as f32 / ratio).ceil() as usize;
            ui.label(format!(
                "{} included · {} omitted for length · ~{tokens} tokens",
                preview.included, preview.omitted
            ));
            ui.weak("Tool results may be shortened. Earlier turns are available through chat_read.");
            ui.horizontal_wrapped(|ui| {
                ui.label("Archive turn #");
                let number = egui::DragValue::new(&mut state.number).range(1..=messages.len());
                if ui.add(number).changed() {
                    state.selected = None;
                }
                if ui.button("Preview turn").clicked() {
                    state.selected = archive_turn(messages, state.number);
                    if state.selected.is_none() {
                        crate::ui::chrome::show_toast(ctx, "This turn has no shareable content");
                    }
                }
                if state.selected.is_some() && ui.button("Back to handoff").clicked() {
                    state.selected = None;
                }
            });
            ui.separator();
            let body = state.selected.as_deref().unwrap_or(&preview.text);
            let turn = state.selected.as_ref().map(|_| state.number);
            egui::ScrollArea::vertical()
                .id_salt(("history", state.resume, turn))
                .max_height((ctx.content_rect().height() - 320.).clamp(80., 420.))
                .show_in_padding(ui, 10.0, |ui| {
                    if body.is_empty() {
                        ui.weak("No additional history to send for this session.");
                    } else {
                        let text = RichText::new(body).monospace().size(FS_SMALL);
                        ui.add(egui::Label::new(text).wrap().selectable(true));
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if state.selected.is_some()
                    && ui.button("Pin to next prompt")
                        .on_hover_text("Add this archived turn as a removable text attachment to your draft.")
                        .clicked()
                {
                    attach = Some(UserAttachment::Text {
                        name: format!("Chat turn #{}", state.number),
                        text: body.to_string(),
                    });
                }
                if !body.is_empty() && ui.button("Copy").clicked() {
                    ui.ctx().copy_text(body.to_owned());
                }
                done = ui.button("Close").clicked();
            });
        });
        if let Some(attachment) = attach {
            self.current_composer_mut().pending_texts.push(attachment);
            self.conv.composers.focus_next_frame = true;
            crate::ui::chrome::show_toast(ctx, "Attached to next prompt");
        } else if !done && !modal.should_close() {
            self.run_state_mut(key).handoff_inspector = Some(state);
        }
    }
}
