//! Conversation transcript view (scroll area, messages, status banner).

use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::{
    self, Align, CornerRadius, Frame, Label, Margin, RichText, ScrollArea, Stroke, Ui,
};

use crate::agent::ApprovalDecision;
use crate::model::MsgRole;
use crate::theme::*;
use crate::ui::messages::{
    is_previous_chapter_handoff, render_assistant_message_run, render_chapter_divider,
    render_message, set_rendering_archived,
};

use super::state::SessionKey;
use super::{OxiApp, PendingApproval};

/// Extra vertical margin (in points) around the scroll viewport inside which transcript units
/// are still rendered for real. Units beyond it advance the cursor by their cached height only,
/// so a fast scroll never reveals an unrendered gap at the edges.
/// Temp-memory key: the pending approval/question card's screen rect this frame.
const PENDING_CARD_RECT: &str = "pending_card_rect";
const TRANSCRIPT_CULL_MARGIN: f32 = 600.0;
/// Seconds the chat column width must stay unchanged before off-screen units measured at another
/// width are laid out again. See `render_conversation`.
const TRANSCRIPT_RESIZE_SETTLE: f64 = 0.25;

#[path = "conversation/transcript_model.rs"]
mod transcript_model;
use transcript_model::{transcript_unit_fingerprint, transcript_units};

#[path = "conversation/elicitation.rs"]
mod elicitation;

#[path = "conversation/stall.rs"]
mod stall;

#[path = "conversation/find.rs"]
pub(crate) mod find;

#[path = "conversation/turn_rail.rs"]
mod turn_rail;

/// Seconds a prompt reached by a jump stays softly lit.
const PROMPT_FLASH_SECS: f64 = 1.2;
/// A jump within this many seconds of the previous one steps from that prompt rather than from
/// the viewport, which may still be animating towards it.
const PROMPT_JUMP_CHAIN_SECS: f64 = 1.0;

/// A request to move the transcript to a user prompt, consumed by the next transcript pass.
#[derive(Clone, Copy, Debug)]
enum PromptJump {
    Step { back: bool },
    To(usize),
}

/// Where a user prompt unit was laid out this pass (screen coordinates).
#[derive(Clone, Copy)]
struct PromptMark {
    start: usize,
    top: f32,
    height: f32,
}

/// Transient prompt-navigation state lives in egui temp data, keyed by the transcript's
/// scroll id, so each split pane keeps its own.
fn prompt_jump_request_id(scroll_id: egui::Id) -> egui::Id {
    scroll_id.with("prompt_jump_request")
}

fn prompt_jump_last_id(scroll_id: egui::Id) -> egui::Id {
    scroll_id.with("prompt_jump_last")
}

fn request_prompt_jump(ctx: &egui::Context, scroll_id: egui::Id, jump: PromptJump) {
    ctx.data_mut(|d| d.insert_temp(prompt_jump_request_id(scroll_id), jump));
    ctx.request_repaint();
}

impl OxiApp {
    /// ⌥⇧⌘↑ / ⌥⇧⌘↓ (Ctrl+Shift+Alt+Up / Down elsewhere): scroll the active transcript to the
    /// previous or next user prompt.
    pub(crate) fn request_user_prompt_step(&mut self, ctx: &egui::Context, back: bool) {
        let Some(key) = self.current_chat_key() else {
            return;
        };
        let scroll_id = self.transcript_mut(key).scroll_id;
        request_prompt_jump(ctx, scroll_id, PromptJump::Step { back });
    }

    /// Notices about the app or the connection, pinned above the transcript of the chat at `key`:
    /// inside it they would scroll away with the first message and go unseen at the end of a long
    /// chat.
    pub(crate) fn render_status_banner(&mut self, ui: &mut Ui, key: SessionKey) {
        self.render_disk_full_banner(ui);
        self.render_update_probation_banner(ui);
        self.render_computer_use_access_banner(ui);
        if let Some(e) = self.conn.connect_error.clone() {
            let actions = ErrorActions {
                settings: true,
                ..ErrorActions::default()
            };
            match error_card(
                ui,
                ErrorCategory::Network,
                "Connection problem",
                &e,
                actions,
                true,
            ) {
                Some(ErrorAction::Dismiss) => self.conn.connect_error = None,
                Some(ErrorAction::OpenSettings) => self.open_provider_settings_for(key),
                _ => {}
            }
        }
    }

    /// The failure the chat at `key` is stopped on: one oxi reported outside the transcript
    /// (which can be dismissed), or the error note a failed reply ends with (which is part of
    /// the chat).
    fn chat_error(&self, key: SessionKey) -> Option<ChatError> {
        let reply = (!self.waiting_response(key))
            .then(|| self.session_by_key(key).messages.last())
            .flatten()
            .filter(|m| m.role == MsgRole::Assistant && !m.streaming)
            .and_then(|m| crate::model::last_answer(std::slice::from_ref(m)))
            .and_then(|answer| crate::ui::messages::split_error_tail(answer).1);
        let reported = self
            .run_state(key)
            .and_then(|run| run.stream_error.as_deref());
        match (reported, reply) {
            (Some(text), reply) => Some(ChatError {
                text: text.to_owned(),
                dismissible: true,
                covers_reply: reply == Some(text),
            }),
            (None, Some(text)) => Some(ChatError {
                text: text.to_owned(),
                dismissible: false,
                covers_reply: true,
            }),
            (None, None) => None,
        }
    }

    /// What went wrong with the last reply and the ways out of it, right after that reply.
    fn render_chat_error(&mut self, ui: &mut Ui, key: SessionKey, error: ChatError) {
        ui.spacing_mut().item_spacing.y = 4.0;
        let e = error.text;
        {
            let idle = !self.waiting_response(key)
                && !self.compaction_active_for(key)
                && self.last_user_prompt_index(key).is_some();
            let category = classify_error(&e);
            let actions = ErrorActions {
                retry: idle,
                continue_here: idle,
                settings: error_suggests_settings(&e),
                switch_to: idle.then(|| self.other_agent_in_chat(key)).flatten(),
                compact: idle
                    && category == ErrorCategory::ContextTooLong
                    && self.can_compact_before_last_prompt(key),
                storage: category == ErrorCategory::DiskFull,
            };
            match error_card(
                ui,
                category,
                category.title(),
                &e,
                actions,
                error.dismissible,
            ) {
                Some(ErrorAction::Dismiss) => self.run_state_mut(key).stream_error = None,
                Some(ErrorAction::OpenSettings) => self.open_provider_settings_for(key),
                Some(ErrorAction::OpenStorage) => self.open_storage_settings(),
                // The rest send through the composer, which works on the active chat.
                Some(ErrorAction::Retry) if self.focus_chat(key) => self.retry_last_prompt(),
                Some(ErrorAction::Continue) if self.focus_chat(key) => {
                    let current = self.ensure_session_config(key).provider;
                    self.continue_with_agent(current, &e);
                }
                Some(ErrorAction::SwitchAgent(kind)) if self.focus_chat(key) => {
                    self.continue_with_agent(kind, &e)
                }
                Some(ErrorAction::CompactRetry) if self.focus_chat(key) => self.compact_and_retry(),
                _ => {}
            }
        }
    }

    /// After an update, when its earlier launches ended before it could be trusted (a crash,
    /// most likely): offer the previous version back.
    fn render_update_probation_banner(&mut self, ui: &mut Ui) {
        let Some(pending) = self.conv.update.probation.clone() else {
            return;
        };
        if pending.attempts < 3 || self.conv.update.probation_dismissed {
            return;
        }
        let detail = format!(
            "oxi v{} closed unexpectedly the last {} times it started. The previous version, v{}, \
             is still on disk.",
            pending.to,
            pending.attempts - 1,
            pending.from
        );
        let mut revert = false;
        let mut dismiss = false;
        Frame::new()
            .fill(crate::theme::c_warning_bg())
            .stroke(Stroke::new(1.0, crate::theme::c_warning_stroke()))
            .corner_radius(CornerRadius::same(RADIUS_CARD))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(strong_rich(
                    "This update may be broken",
                    FS_SMALL,
                    c_text_strong(),
                ));
                ui.label(RichText::new(&detail).size(FS_SMALL).color(c_text()));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    revert = crate::ui::chrome::mini_button_icon_accent(
                        ui,
                        ICON_UNDO,
                        &format!("Revert to v{}", pending.from),
                    )
                    .clicked();
                    dismiss = crate::ui::chrome::mini_button(ui, "Keep this version").clicked();
                });
            });
        ui.add_space(4.0);
        if revert {
            self.revert_update();
            self.restart_to_update(ui.ctx());
        }
        if dismiss {
            self.conv.update.probation_dismissed = true;
        }
    }

    /// Computer use is on but this computer has not given oxi Accessibility access (often after an
    /// update: the grant belonged to the previous version). Hidden for the session once dismissed.
    fn render_computer_use_access_banner(&mut self, ui: &mut Ui) {
        if !self.conv.settings.computer_use {
            return;
        }
        let local = crate::app::remote::LOCAL_MACHINE;
        let missing = self
            .remote
            .computer_use
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(local)
            .is_some_and(|state| state.as_ref().is_ok_and(crate::computer_use::needs_access));
        let dismissed_id = egui::Id::new("computer_use_access_banner_dismissed");
        if !missing || ui.ctx().data(|d| d.get_temp::<bool>(dismissed_id)) == Some(true) {
            return;
        }
        let mut grant = false;
        let mut check = false;
        let mut dismiss = false;
        Frame::new()
            .fill(crate::theme::c_warning_bg())
            .stroke(Stroke::new(1.0, crate::theme::c_warning_stroke()))
            .corner_radius(CornerRadius::same(RADIUS_CARD))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(strong_rich(
                    "Computer use needs Accessibility access",
                    FS_SMALL,
                    c_text_strong(),
                ));
                let detail = if cfg!(target_os = "macos") {
                    "Agents can't see or operate apps until macOS lets oxi do it. If oxi already \
                     looks switched on in System Settings, that access belongs to an earlier \
                     version; Open System Settings clears it so you can give it again."
                } else {
                    "Agents can't see or operate apps until this computer gives oxi \
                     Accessibility access."
                };
                ui.label(RichText::new(detail).size(FS_SMALL).color(c_text()));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    grant = crate::ui::chrome::mini_button_accent(
                        ui,
                        crate::app::remote::GRANT_ACCESS_LABEL,
                    )
                    .clicked();
                    check = crate::ui::chrome::mini_button(ui, "Check again").clicked();
                    dismiss = crate::ui::chrome::mini_button(ui, "Not now").clicked();
                });
            });
        ui.add_space(4.0);
        if grant {
            self.sync_computer_use(local, true);
        } else if check {
            self.sync_computer_use(local, false);
        }
        if dismiss {
            ui.ctx().data_mut(|d| d.insert_temp(dismissed_id, true));
        }
    }

    /// "Disk full" banner while oxi's own writes fail for lack of space. Dismissing hides it
    /// until the next failed write.
    fn render_disk_full_banner(&mut self, ui: &mut Ui) {
        let Some((at, path)) = crate::fsutil::disk_full() else {
            return;
        };
        let dismissed_id = egui::Id::new("disk_full_banner_dismissed");
        if ui.ctx().data(|d| d.get_temp::<u64>(dismissed_id)) == Some(at) {
            return;
        }
        let detail = match path {
            Some(path) => format!(
                "Chats, drafts and settings can't be saved until some space is freed. \
                 Last failed write: {}",
                path.display()
            ),
            None => {
                "Chats, drafts and settings can't be saved until some space is freed.".to_string()
            }
        };
        let actions = ErrorActions {
            storage: true,
            ..ErrorActions::default()
        };
        match error_card(
            ui,
            ErrorCategory::DiskFull,
            "Disk full",
            &detail,
            actions,
            true,
        ) {
            Some(ErrorAction::Dismiss) => {
                ui.ctx().data_mut(|d| d.insert_temp(dismissed_id, at));
            }
            Some(ErrorAction::OpenStorage) => self.open_storage_settings(),
            _ => {}
        }
    }

    /// Opens Settings → Providers on the provider the chat at `key` uses.
    fn open_provider_settings_for(&mut self, key: SessionKey) {
        let provider = self.ensure_session_config(key).provider;
        self.open_settings_page();
        self.conv.settings_page.tab = super::state::SettingsTab::Providers;
        self.conv.settings_page.provider_tab = provider;
        self.conv.settings_page.provider_detail_open = true;
    }

    /// The parent's approval prompt under an open sub-chat transcript: a subagent's requests
    /// use the parent's approval channel.
    pub(super) fn render_subagent_approval(
        &mut self,
        ui: &mut Ui,
        key: SessionKey,
        pa: PendingApproval,
    ) {
        self.render_approval_card(ui, key, pa);
    }

    /// Approve/deny prompt for a shell or built-in filesystem mutation tool.
    /// Rendered at the bottom of the transcript (above the floating composer) so it stays in
    /// view while the run is paused — `stick_to_bottom` keeps the tail visible during a run.
    /// It answers the chat at `key`.
    fn render_approval_card(&mut self, ui: &mut Ui, key: SessionKey, pa: PendingApproval) {
        if pa.elicitation.is_some() {
            return self.render_elicitation_card(ui, key, pa);
        }
        let danger = crate::agent::destructive_reason(&pa.name, &pa.summary);
        // Keys answer the card only once it has been on screen for a moment: an Enter meant for
        // something else (pressed as the card pops up) must not approve a command unseen.
        let settled = approval_card_settled(ui.ctx(), &pa);
        let kb_ready = settled && self.approval_keys_free(ui.ctx(), key);
        let (enter_approve, esc_deny) = if kb_ready {
            ui.input_mut(|i| {
                let none = egui::Modifiers::NONE;
                (
                    // A destructive call takes a click: Enter is too easy to press by habit.
                    danger.is_none() && i.consume_key(none, egui::Key::Enter),
                    i.consume_key(none, egui::Key::Escape),
                )
            })
        } else {
            (false, false)
        };
        if enter_approve {
            self.respond_to_approval(key, ApprovalDecision::Approve);
            return;
        }
        if esc_deny {
            self.respond_to_approval(key, ApprovalDecision::Deny);
            return;
        }
        let (card_fill, card_stroke, icon, icon_color) = match danger {
            Some(_) => (
                crate::theme::c_error_bg(),
                crate::theme::c_error_stroke(),
                ICON_WARNING,
                crate::theme::c_error_fg(),
            ),
            None => (
                crate::theme::c_info_bg(),
                c_accent(),
                ICON_AGENT,
                c_accent(),
            ),
        };
        Frame::new()
            .fill(card_fill)
            .stroke(Stroke::new(1.0, card_stroke))
            .corner_radius(CornerRadius::same(RADIUS_CARD))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    ui.label(crate::ui::chrome::icon_glyph_rich(
                        icon, FS_SMALL, icon_color,
                    ));
                    ui.label(strong_rich(
                        approval_question(&pa.name),
                        FS_SMALL,
                        c_text_strong(),
                    ));
                    if let Some(reason) = danger {
                        ui.label(
                            RichText::new(reason)
                                .size(FS_SMALL)
                                .color(crate::theme::c_error_fg()),
                        );
                    }
                    // Only while the keys really answer the card (not while typing in the
                    // composer, or with a menu or modal up).
                    if kb_ready {
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(if danger.is_some() {
                                    "Click to allow · Esc deny"
                                } else {
                                    "Enter allow · Esc deny"
                                })
                                .size(FS_TINY)
                                .color(c_text_faint()),
                            );
                        });
                    }
                });
                if !pa.summary.is_empty() {
                    ui.add_space(6.0);
                    let display_summary = if pa.name == "bash" && !pa.summary.starts_with("$ ") {
                        format!("$ {}", pa.summary)
                    } else {
                        pa.summary.clone()
                    };
                    Frame::new()
                        .fill(c_bg_input())
                        .stroke(Stroke::new(1.0, c_border_subtle()))
                        .corner_radius(CornerRadius::same(RADIUS_CHIP))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                Label::new(
                                    RichText::new(&display_summary)
                                        .size(FS_SMALL)
                                        .color(c_text())
                                        .monospace(),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    // A destructive call gets no highlighted default: Allow is a plain button
                    // next to Deny, so neither habit nor Enter picks it.
                    let allow = if danger.is_some() {
                        crate::ui::chrome::ghost_button(ui, "Allow once", false)
                            .on_hover_text("Run this call anyway; ask again next time")
                    } else {
                        crate::ui::chrome::primary_button(ui, "Allow once")
                            .on_hover_text("Run this call; ask again next time (Enter)")
                    };
                    if allow.clicked() {
                        self.respond_to_approval(key, ApprovalDecision::Approve);
                    }
                    // A destructive call is a one-time decision: no turn-wide or standing
                    // allow next to it.
                    if danger.is_none()
                        && crate::ui::chrome::ghost_button(ui, "Allow for this turn", false)
                            .on_hover_text(
                                "Run this and allow the rest of this turn without asking",
                            )
                            .clicked()
                    {
                        self.respond_to_approval(key, ApprovalDecision::ApproveRest);
                    }
                    if let Some(prefix) = pa.allow_prefix.as_ref().filter(|_| danger.is_none())
                        && crate::ui::chrome::ghost_button(
                            ui,
                            &format!("Always allow \u{201c}{prefix}\u{201d}"),
                            false,
                        )
                        .on_hover_text(
                            "Run this and never ask again for simple commands starting with it \
                             (edit the list in Settings → Permissions → Approvals)",
                        )
                        .clicked()
                    {
                        if !self.conv.settings.bash_allowlist.contains(prefix) {
                            self.conv.settings.bash_allowlist.push(prefix.clone());
                            self.save_settings_quietly();
                        }
                        self.respond_to_approval(
                            key,
                            ApprovalDecision::AllowPrefix(prefix.clone()),
                        );
                    }
                    // Bash is allowed by command prefix instead: one rule for every command
                    // would be a blank cheque.
                    if pa.name != "bash"
                        && !pa.name.trim().is_empty()
                        && crate::ui::chrome::ghost_button(
                            ui,
                            "Always allow in this project",
                            false,
                        )
                        .on_hover_text(format!(
                            "Run this and never ask again for \u{201c}{}\u{201d} in this project \
                                 (edit the list in Settings → Permissions → Approvals)",
                            pa.name
                        ))
                        .clicked()
                    {
                        let root = std::path::PathBuf::from(
                            self.conv.workspaces[key.workspace_idx]
                                .root_path
                                .trim()
                                .to_owned(),
                        );
                        if self.conv.settings.allow_tool_in(&root, &pa.name) {
                            self.save_settings_quietly();
                        }
                        self.respond_to_approval(key, ApprovalDecision::AllowTool(pa.name.clone()));
                    }
                    if crate::ui::chrome::ghost_button(ui, "Deny", true)
                        .on_hover_text("Skip this call; the agent is told it was denied (Esc)")
                        .clicked()
                    {
                        self.respond_to_approval(key, ApprovalDecision::Deny);
                    }
                });
            });
        ui.add_space(4.0);
    }

    /// Enter / Escape answer the approval card only when nothing else would take them: no
    /// focused field, popup, dropdown, modal, file picker or context menu, nor a find bar that
    /// shows over its chat or the file in front. The card is drawn before those overlays in a
    /// frame, so it would otherwise steal their keys. `key` is the chat whose card asks.
    fn approval_keys_free(&self, ctx: &egui::Context, key: SessionKey) -> bool {
        !ctx.egui_wants_keyboard_input()
            && !self.confirm_prompt_open()
            && !egui::Popup::is_any_open(ctx)
            && ctx.memory(|m| m.top_modal_layer()).is_none()
            && !crate::ui::chrome::modal_shown_recently(ctx)
            && !self.conv.editor.file_picker_open
            && !self.file_in_front_shows_find(ctx)
            && self
                .transcript(key)
                .is_none_or(|t| !t.find.bar.has_room() && t.message_menu.is_none())
            && self.conv.comment_draft.is_none()
    }

    /// The greeting of the chat at `key` while it has no messages.
    pub(crate) fn render_empty_state(&mut self, ui: &mut Ui, key: SessionKey, usable_h: f32) {
        let col_w = content_wrap_width(ui);
        let compact = col_w < 560.0;
        let root = self.conv.workspaces[key.workspace_idx].root_path.clone();
        let general = crate::app_dirs::is_general_chats_dir(&root);
        let assistant = crate::assistant::is_assistant_workspace(&root);
        let estimated_h = if general {
            90.0
        } else if compact {
            240.0
        } else {
            236.0
        };
        // Position the greeting gently centered in the open canvas above the floating composer.
        let top_space = ((usable_h - estimated_h) * 0.38).clamp(
            if compact { 16.0 } else { 28.0 },
            if compact { 72.0 } else { 150.0 },
        );
        ui.add_space(top_space);
        ui.set_max_width(col_w.min(640.0));
        ui.vertical(|ui| {
            ui.label(strong_rich(
                if assistant {
                    "What can I do for you?"
                } else {
                    "What should oxi help with?"
                },
                if compact { FS_H2 } else { FS_H1 },
                c_text_strong(),
            ));
            ui.add_space(5.0);
            let subtitle = if assistant {
                "I know all your projects and chats, can start work in any of them, and do things \
                 on a schedule."
                    .to_string()
            } else if general {
                "Files created in this chat go to ~/oxi-general.".to_string()
            } else {
                let workspace = match &self.conv.workspaces[key.workspace_idx].worktree {
                    Some(info) if info.record.is_named() => info.label_in_project(),
                    // Its name is the branch, which follows.
                    Some(info) => workspace_short_label(&info.main_root.to_string_lossy()),
                    None => workspace_short_label(&root),
                };
                if self.conv.git.repo && !self.conv.git.branch.is_empty() {
                    format!("Working in {workspace} on {}", self.conv.git.branch)
                } else {
                    format!("Working in {workspace}")
                }
            };
            ui.add(
                egui::Label::new(
                    RichText::new(&subtitle)
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                )
                .truncate(),
            )
            .on_hover_text(&root);
            ui.add_space(if compact { SPACE_MD } else { SPACE_LG });

            // Sending would fail right away without credentials: say so up front, with the fix
            // one click away, instead of leaving the user to discover it from an error. Agents
            // already installed and signed in on this computer are offered first.
            if key == self.active_session_key() {
                self.first_run_pick_agent(ui.ctx());
            }
            let provider = self.chat_provider(key);
            let ready = self.chat_provider_ready(key);
            let found_agents: Vec<crate::settings::LlmProviderKind> = if ready {
                Vec::new()
            } else {
                ready_alternatives(&self.cached_configured_providers(ui.ctx()), provider)
            };
            if !ready {
                Frame::new()
                    .fill(crate::theme::c_warning_bg())
                    .stroke(Stroke::new(1.0, crate::theme::c_warning_stroke()))
                    .corner_radius(CornerRadius::same(RADIUS_CARD))
                    .inner_margin(egui::Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            ui.label(crate::ui::chrome::icon_glyph_rich(
                                ICON_WARNING,
                                FS_SMALL,
                                crate::theme::c_warning_fg(),
                            ));
                            ui.label(strong_rich(
                                format!("{} needs an API key", provider.label()),
                                FS_SMALL,
                                c_text_strong(),
                            ));
                        });
                        ui.add_space(2.0);
                        // A key pasted into the message box is saved, not sent (key_guard).
                        let pasteable = matches!(
                            provider,
                            crate::settings::LlmProviderKind::OpenRouter
                                | crate::settings::LlmProviderKind::OpenAi
                        );
                        ui.label(
                            RichText::new(match (found_agents.is_empty(), pasteable) {
                                (true, true) => {
                                    "Paste it into the message box below and press Enter, or \
                                     switch to a local model or an agent you are signed in to."
                                }
                                (true, false) => {
                                    "Add one in Settings, or switch to a local model or an \
                                     agent you are already signed in to."
                                }
                                (false, true) => {
                                    "Paste the key into the message box below, or use one \
                                     that is already set up on this computer."
                                }
                                (false, false) => {
                                    "Or use one that is already set up on this computer; it \
                                     keeps using your own sign-in or key."
                                }
                            })
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                        );
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                            let mut picked = None;
                            // One highlighted choice: the first agent found (the best one),
                            // the others plain next to it.
                            for (i, kind) in found_agents.iter().enumerate() {
                                let label = format!("Use {}", kind.label());
                                let button = if i == 0 {
                                    crate::ui::chrome::primary_button_widget(&label)
                                } else {
                                    crate::ui::chrome::ghost_button_widget(&label, false)
                                };
                                if ui
                                    .add(button)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    picked = Some(*kind);
                                }
                            }
                            // The composer's agent is the active chat's.
                            if let Some(kind) = picked
                                && self.focus_chat(key)
                            {
                                self.set_active_session_provider(kind);
                                self.save_settings_quietly();
                            }
                            let add_key = format!("Add {} key", provider.label());
                            // Named after what it opens, the same with or without agents.
                            let setup = if found_agents.is_empty() {
                                crate::ui::chrome::primary_button_widget(&add_key)
                            } else {
                                crate::ui::chrome::ghost_button_widget(&add_key, false)
                            };
                            if ui
                                .add(setup)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.open_settings_page();
                                self.conv.settings_page.tab = super::state::SettingsTab::Providers;
                                self.conv.settings_page.provider_tab = provider;
                                self.conv.settings_page.provider_detail_open = true;
                                self.conv.settings_page.focus_key = true;
                            }
                        });
                    });
                ui.add_space(if compact { 12.0 } else { 18.0 });
            }

            // The suggestions are all about a project.
            if general {
                return;
            }
            let prompts = if assistant {
                [
                    (
                        ICON_ACTIVITY,
                        "Status",
                        "What is running right now, and does anything need me?",
                    ),
                    (
                        ICON_UNDO,
                        "Catch up",
                        "What changed in my projects since yesterday?",
                    ),
                    (
                        ICON_MAGIC,
                        "Every morning",
                        "Every morning, tell me what is left to finish in my projects",
                    ),
                    (
                        ICON_SEARCH,
                        "Find",
                        "Find the chat where we last worked on ",
                    ),
                ]
            } else {
                [
                    (
                        ICON_MAGIC,
                        "Improve",
                        "Suggest the changes that would help this project most",
                    ),
                    (
                        ICON_SEARCH,
                        "Review",
                        "Find TODOs and risky code in this project",
                    ),
                    (
                        ICON_EXPLORER,
                        "Explain",
                        "Explain how this project is structured",
                    ),
                    (
                        ICON_PLAY,
                        "Fix tests",
                        "Run the tests and fix the first failing issue",
                    ),
                ]
            };
            let columns = if ui.available_width() < 284.0 { 1 } else { 2 };
            const GAP: f32 = SPACE_SM;
            let card_w = (ui.available_width() - GAP * (columns - 1) as f32) / columns as f32;
            for row in prompts.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    // Cards in a row share the tallest one's height, whatever their prompts wrap to.
                    let card_h = if compact {
                        44.0
                    } else {
                        row.iter()
                            .map(|&(_, _, prompt)| suggestion_card_height(ui, card_w, prompt))
                            .fold(0.0, f32::max)
                    };
                    for &(icon, title, prompt) in row {
                        if suggestion_card(
                            ui,
                            egui::vec2(card_w, card_h),
                            icon,
                            title,
                            prompt,
                            compact,
                        )
                        .clicked()
                            // The prompt goes into the composer, the active chat's.
                            && self.focus_chat(key)
                        {
                            let draft = &mut self.current_composer_mut().input;
                            if draft.trim().is_empty() {
                                draft.clear();
                            } else if !draft.ends_with('\n') {
                                draft.push('\n');
                            }
                            draft.push_str(prompt);
                            // A suggestion is a starting point, not a terminal action: put
                            // the caret in the composer so the user can tailor it.
                            self.conv.composers.focus_next_frame = true;
                        }
                    }
                });
                ui.add_space(GAP);
            }
        });
    }

    /// [`Self::render_status_banner`] in the chat column, taking no room when there is nothing
    /// to say.
    fn render_pinned_banners(&mut self, ui: &mut Ui, key: SessionKey, column_center_w: f32) {
        let col_w = column_center_w.min(crate::theme::chat_column_max_width(ui.ctx()));
        let pad = ((column_center_w - col_w) * 0.5).max(0.0);
        let area = ui.available_rect_before_wrap();
        let top = area.top() + SPACE_SM;
        let rect = egui::Rect::from_min_max(
            egui::pos2(area.left() + pad, top),
            egui::pos2(area.left() + pad + col_w, area.bottom()),
        );
        let mut column = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        self.render_status_banner(&mut column, key);
        let used = column.min_rect();
        if used.height() > 1.0 {
            ui.add_space(used.bottom() - area.top());
        }
    }

    /// Draw the transcript of the chat at `key` (need not be the current one) from its own
    /// view state in the per-chat store.
    pub(crate) fn render_conversation(
        &mut self,
        ui: &mut Ui,
        key: SessionKey,
        column_center_w: f32,
        scroll_budget: f32,
        bottom_overlay_h: f32,
        allow_wheel_scroll: bool,
    ) {
        if self.render_subagent_chat(ui, key, scroll_budget) {
            return;
        }
        self.render_subagent_roster(ui, key);
        self.render_pinned_banners(ui, key, column_center_w);
        let transcript_h = scroll_budget.min(ui.available_height()).max(40.0);
        let copy_selection = self.hold_selection_for_message_menu(ui.ctx(), key);
        let SessionKey {
            workspace_idx: wi,
            session_idx: si,
        } = key;
        // The view state below is this chat's own entry (`chat_mut(chat)`), current or not.
        let chat = self.session_by_key(key).chat_id;
        let is_assistant_ws = self.is_assistant_workspace(wi);
        if is_assistant_ws {
            self.sync_chapter_history(key);
        }
        let mut request_load_prev_chapter = false;

        // A failure adds its card below the reply just as streaming (which kept the view at the
        // bottom) ends; without this the card would appear hidden behind the composer.
        let chat_error = self.chat_error(key);
        crate::ui::messages::set_covered_error(
            ui.ctx(),
            chat_error
                .as_ref()
                .filter(|e| e.covers_reply)
                .map(|_| self.session_by_key(key).messages.len()),
        );
        let error_shown = chat_error.as_ref().map(|e| (key, e.text.clone()));
        let transcript = self.conv.transcripts.chat_mut(chat);
        if transcript.error_shown != error_shown {
            if error_shown.is_some() && transcript.at_bottom {
                transcript.scroll_to_bottom_once = true;
            }
            transcript.error_shown = error_shown;
        }

        let scroll_outer_w = ui.available_width();
        let force_scroll_bottom = self.conv.transcripts.chat_mut(chat).scroll_to_bottom_once;
        // Suppress auto-stick whenever the user has an active text selection
        // (dragging or just holding one) so streaming growth doesn't yank the
        // viewport away from their selection.
        let transcript_has_selection = ui
            .ctx()
            .plugin::<egui::text_selection::LabelSelectionState>()
            .lock()
            .has_selection();
        let user_has_selection = transcript_has_selection || {
            let ctx = ui.ctx();
            let primary_down = ctx.input(|i| i.pointer.primary_down());
            let dragged_far =
                ctx.input(
                    |i| match (i.pointer.press_origin(), i.pointer.interact_pos()) {
                        (Some(origin), Some(pos)) => {
                            origin.distance(pos) > SELECTION_SCROLL_MIN_DRAG_PX
                        }
                        _ => false,
                    },
                );
            primary_down && dragged_far
        };

        // A manual expand/collapse changes a transcript unit's height. Suppress bottom-clamping
        // for the transition frames so content below the clicked thinking/tool block stays visually
        // anchored instead of jumping down and back while a response is streaming.
        let frame = ui.ctx().cumulative_frame_nr();
        let manual_layout_change = ui.ctx().data_mut(|d| {
            let cached_id = egui::Id::new("transcript_manual_layout_frame");
            if let Some((cached_frame, active)) = d.get_temp::<(u64, bool)>(cached_id)
                && cached_frame == frame
            {
                return active;
            }
            let id = egui::Id::new("transcript_manual_layout_change");
            let frames = d.get_temp::<u8>(id).unwrap_or(0);
            if frames > 1 {
                d.insert_temp(id, frames - 1);
            } else if frames == 1 {
                d.remove::<u8>(id);
            }
            d.insert_temp(cached_id, (frame, frames > 0));
            frames > 0
        });

        // Prompt navigation (keyboard steps and the turn outline) for this transcript.
        let scroll_id = self.conv.transcripts.chat_mut(chat).scroll_id;
        let now = ui.input(|input| input.time);
        let jump_request: Option<PromptJump> = ui.ctx().data_mut(|d| {
            let id = prompt_jump_request_id(scroll_id);
            let jump = d.get_temp(id);
            d.remove::<PromptJump>(id);
            jump
        });
        let last_jump: Option<(usize, f64)> = ui
            .ctx()
            .data(|d| d.get_temp(prompt_jump_last_id(scroll_id)))
            .filter(|&(_, at): &(usize, f64)| {
                now - at < PROMPT_FLASH_SECS.max(PROMPT_JUMP_CHAIN_SECS)
            });
        let flash = last_jump.filter(|&(_, at)| now - at < PROMPT_FLASH_SECS);
        if flash.is_some() {
            ui.ctx().request_repaint();
        }
        let mut prompt_marks: Vec<PromptMark> = Vec::new();
        // Not while it has no room to show.
        let find_shows = self.conv.transcripts.chat_mut(chat).find.bar.has_room();

        // Hold stick-to-bottom for a few frames while a newly opened/session-loaded
        // conversation settles its layout.
        let hold_stick = self
            .conv
            .transcripts
            .chat_mut(chat)
            .stick_bottom_hold_frames
            > 0;
        // While finding, the view belongs to the match, not to the streaming tail.
        let stick_bottom = !manual_layout_change
            && !user_has_selection
            && !find_shows
            && !self
                .conv
                .transcripts
                .chat_mut(chat)
                .chapter_history
                .awaiting_prepend_delta
            && jump_request.is_none()
            && last_jump.is_none()
            && (force_scroll_bottom
                || hold_stick
                || self.waiting_response(key)
                || self.conv.workspaces[wi].sessions[si]
                    .messages
                    .last()
                    .is_some_and(|m| m.role == MsgRole::Assistant && m.streaming));

        let stall = self.stall_for(key);
        let bg_tools = self.session_acp_background_tools(key);
        let bg_tool_ids: std::collections::HashSet<String> =
            bg_tools.iter().map(|t| t.tool_call_id.clone()).collect();
        crate::ui::messages::set_turn_busy(ui.ctx(), self.waiting_response(key));
        crate::ui::messages::set_background_tools(ui.ctx(), bg_tool_ids);
        let mut painted_scroll_offset = 0.0;
        // Where Find's current match is.
        let mut find_match = None;
        let scroll_output = ScrollArea::vertical()
            .max_width(scroll_outer_w)
            .id_salt(scroll_id)
            .max_height(transcript_h)
            // Keep full height when the transcript is short so the composer stays bottom-anchored.
            .auto_shrink([false, false])
            // The column leaves room for the bar (`chat_column_center_width`).
            .content_margin(egui::Margin::ZERO)
            .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
            .scroll_source(egui::containers::scroll_area::ScrollSource {
                drag: egui::containers::scroll_area::DragScroll::Never,
                mouse_wheel: allow_wheel_scroll,
                ..Default::default()
            })
            .stick_to_bottom(stick_bottom)
            .show_viewport(ui, |ui, viewport| {
                painted_scroll_offset = viewport.min.y;
                let viewport_w = ui.max_rect().width();
                ui.set_max_width(viewport_w);
                let col_w = column_center_w.min(crate::theme::chat_column_max_width(ui.ctx()));
                let pad = ((column_center_w - col_w) * 0.5).max(0.0);

                ui.add_space(20.0);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if pad > 0.0 {
                        ui.add_space(pad);
                    }
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        let transcript_id = super::transcripts::transcript_ui_id(chat);
                        crate::ui::messages::set_transcript(ui.ctx(), transcript_id);
                        crate::ui::messages::set_display_root(
                            ui.ctx(),
                            &self.conv.workspaces[wi].root_path,
                        );
                        let chat_file_ctx =
                            crate::remote::split(&self.conv.workspaces[wi].root_path).map(
                                |(host, remote_root)| crate::chat_files::ChatFileContext {
                                    remote_host: Some(host.to_string()),
                                    remote_root: Some(remote_root.into_owned()),
                                    remote_chat: self.conv.workspaces[wi].sessions[si]
                                        .session_file
                                        .as_deref()
                                        .map(|f| crate::remote::path_of(f).into_owned()),
                                },
                            );
                        crate::markdown::set_chat_file_context(ui.ctx(), chat_file_ctx);
                        let message_count = self.conv.workspaces[wi].sessions[si].messages.len();
                        let has_archived_chapters = is_assistant_ws
                            && !self
                                .conv
                                .transcripts
                                .chat_mut(chat)
                                .chapter_history
                                .chapters
                                .is_empty();
                        if message_count == 0 && !has_archived_chapters {
                            // For the bar, which also tells an invalid pattern.
                            self.search_chat(key, &[]);
                            let usable_h = (transcript_h - bottom_overlay_h - 20.0).max(0.0);
                            self.render_empty_state(ui, key, usable_h);
                        } else {
                            // The whole history is walked every frame, but only units near the
                            // viewport are actually rendered; the rest advance the cursor by
                            // their cached measured height. This keeps per-frame cost O(visible)
                            // regardless of conversation length.
                            let viewport = ui
                                .clip_rect()
                                .expand2(egui::vec2(0.0, TRANSCRIPT_CULL_MARGIN));
                            let width_bits = col_w.round().to_bits();
                            // A new width invalidates every cached height, and re-measuring the
                            // whole history on each frame of a window resize drag made resizing
                            // lag (~25 ms/frame at 300 turns). While the width keeps changing,
                            // off-screen units reuse their height from the old width as an
                            // estimate; once it settles they are all measured again in one frame.
                            let now = ui.input(|input| input.time);
                            let tool_detail = self.conv.settings.tool_detail;
                            crate::ui::messages::set_tool_detail(ui.ctx(), tool_detail);
                            let transcript = self.conv.transcripts.chat_mut(chat);
                            if transcript.tool_detail != tool_detail {
                                transcript.tool_detail = tool_detail;
                                transcript.heights.clear();
                                transcript.chapter_history.heights.clear();
                            }
                            if transcript.width_bits != width_bits {
                                transcript.width_bits = width_bits;
                                transcript.width_changed_at = now;
                            }
                            let resizing =
                                now - transcript.width_changed_at < TRANSCRIPT_RESIZE_SETTLE;
                            if resizing {
                                ui.ctx()
                                    .request_repaint_after(std::time::Duration::from_secs_f64(
                                        TRANSCRIPT_RESIZE_SETTLE,
                                    ));
                            }
                            // Normally cull to keep per-frame cost O(visible). Two exceptions keep
                            // text selection working:
                            //   1. While a selection or drag-select exists, render every unit so
                            //      egui does not drop an off-screen endpoint (it deselects the moment
                            //      either endpoint's label is not rendered this frame).
                            //   2. While the pointer rests over the transcript (not scrolling),
                            //      never cull a unit that was rendered last frame. egui latches a
                            //      press to a widget using the PREVIOUS frame's rects, so the
                            //      message under the pointer must already be a real laid-out widget
                            //      before the click; with stick-to-bottom nudging the offset every
                            //      frame, plain culling made units near the margin flip between a
                            //      label and an `add_space` placeholder. Keeping the rendered set
                            //      sticky gives the same stability as rendering everything, at the
                            //      cost of only the units that have actually been on screen —
                            //      rendering the whole history cost ~27 ms/frame at 300 turns.
                            let cull_enabled = !user_has_selection;
                            let (pointer_over_transcript, scrolling) = ui.ctx().input(|input| {
                                (
                                    input
                                        .pointer
                                        .interact_pos()
                                        .is_some_and(|pos| ui.clip_rect().contains(pos)),
                                    input.smooth_scroll_delta.y.abs() > 0.5,
                                )
                            });
                            let keep_rendered = pointer_over_transcript && !scrolling;
                            let previously_rendered =
                                std::mem::take(&mut self.conv.transcripts.chat_mut(chat).rendered);

                            // UI-only archived Assistant chapters + simple divider bar above the
                            // active chapter. Never concatenated into `session.messages`.
                            if is_assistant_ws {
                                let active_prev_link = self.conv.workspaces[wi].sessions[si]
                                    .previous_chapter
                                    .clone();
                                let prefix_top = ui.cursor().min.y;
                                let history =
                                    &mut self.conv.transcripts.chat_mut(chat).chapter_history;
                                let oldest_prev = history
                                    .chapters
                                    .first()
                                    .map(|c| c.previous_chapter.as_ref())
                                    .unwrap_or(active_prev_link.as_ref());
                                let can_load_more = history.loading_prev.is_none()
                                    && oldest_prev.is_some_and(|l| {
                                        !history.failed.contains(&l.id)
                                            && !history.chapters.iter().any(|c| c.id == l.id)
                                    });
                                if history.loading_prev.is_some() || can_load_more {
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.set_width(col_w);
                                        ui.with_layout(
                                            egui::Layout::top_down(Align::Center),
                                            |ui| {
                                                if history.loading_prev.is_some() {
                                                    ui.label(
                                                        RichText::new("Loading earlier chapter…")
                                                            .size(FS_TINY)
                                                            .color(c_text_muted()),
                                                    );
                                                } else if crate::ui::chrome::ghost_button(
                                                    ui,
                                                    "Load earlier chapter",
                                                    false,
                                                )
                                                .clicked()
                                                {
                                                    request_load_prev_chapter = true;
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(6.0);
                                }
                                if !history.chapters.is_empty() {
                                    set_rendering_archived(ui.ctx(), true);
                                    let chapter_count = history.chapters.len();
                                    for ci in 0..chapter_count {
                                        if ci > 0 {
                                            let prev_rotated = history.chapters[ci - 1].rotated_at;
                                            let divider_at = history.chapters[ci]
                                                .previous_chapter
                                                .as_ref()
                                                .map(|l| l.rotated_at)
                                                .filter(|&t| t > 0)
                                                .unwrap_or(prev_rotated);
                                            render_chapter_divider(ui, divider_at);
                                        }
                                        let ch_id = history.chapters[ci].id.clone();
                                        crate::ui::messages::set_transcript(
                                            ui.ctx(),
                                            transcript_id.with(&ch_id),
                                        );
                                        let ch_units =
                                            transcript_units(&history.chapters[ci].messages);
                                        let hide_handoff = ci > 0
                                            && history.chapters[ci]
                                                .messages
                                                .first()
                                                .is_some_and(is_previous_chapter_handoff);
                                        for (start, end) in ch_units {
                                            if hide_handoff && start == 0 {
                                                continue;
                                            }
                                            let ch_msgs = &history.chapters[ci].messages;
                                            let fingerprint =
                                                transcript_unit_fingerprint(&ch_msgs[start..end]);
                                            let h_key = (ch_id.clone(), start);
                                            let top = ui.cursor().min.y;
                                            let cached_height = history
                                                .heights
                                                .get(&h_key)
                                                .filter(|entry| {
                                                    (entry.width_bits == width_bits || resizing)
                                                        && entry.fingerprint == fingerprint
                                                })
                                                .map(|entry| entry.height);
                                            if cull_enabled
                                                && let Some(height) = cached_height
                                                && (top > viewport.bottom()
                                                    || top + height < viewport.top())
                                            {
                                                ui.add_space(height);
                                                continue;
                                            }
                                            let unit_id =
                                                ui.id().with(("archived_chapter", &ch_id, start));
                                            in_column(ui, unit_id, |ui| {
                                                if ch_msgs[start].role == MsgRole::Assistant {
                                                    let previous_agent = ch_msgs[..start]
                                                        .iter()
                                                        .rev()
                                                        .filter(|m| m.role == MsgRole::Assistant)
                                                        .find_map(|m| m.route.as_deref())
                                                        .map(|r| r.provider);
                                                    render_assistant_message_run(
                                                        ui,
                                                        start,
                                                        &ch_msgs[start..end],
                                                        previous_agent,
                                                    );
                                                } else {
                                                    render_message(ui, start, &ch_msgs[start]);
                                                }
                                            });
                                            let height = ui.cursor().min.y - top;
                                            history.heights.insert(
                                                h_key,
                                                super::state::TranscriptUnitHeight {
                                                    width_bits,
                                                    fingerprint,
                                                    height,
                                                },
                                            );
                                        }
                                    }
                                    set_rendering_archived(ui.ctx(), false);
                                    crate::ui::messages::set_transcript(ui.ctx(), transcript_id);
                                    let fallback_at =
                                        history.chapters.last().map_or(0, |c| c.rotated_at);
                                    let active_divider_at = active_prev_link
                                        .as_ref()
                                        .map(|l| l.rotated_at)
                                        .filter(|&t| t > 0)
                                        .unwrap_or(fallback_at);
                                    render_chapter_divider(ui, active_divider_at);
                                }
                                let prefix_height = ui.cursor().min.y - prefix_top;
                                if history.awaiting_prepend_delta {
                                    let delta = prefix_height - history.last_prefix_height;
                                    if !stick_bottom
                                        && delta > 0.5
                                        && let Some(mut state) =
                                            egui::scroll_area::State::load(ui.ctx(), scroll_id)
                                    {
                                        state.offset.y += delta;
                                        state.store(ui.ctx(), scroll_id);
                                        ui.ctx().request_repaint();
                                    }
                                    history.awaiting_prepend_delta = false;
                                }
                                history.last_prefix_height = prefix_height;
                            }

                            let hide_active_handoff = has_archived_chapters
                                && self.conv.workspaces[wi].sessions[si]
                                    .messages
                                    .first()
                                    .is_some_and(is_previous_chapter_handoff);
                            let units =
                                transcript_units(&self.conv.workspaces[wi].sessions[si].messages);
                            self.search_chat(key, &units);
                            let find = &self.conv.transcripts.chat_mut(chat).find;
                            let find_target = find.current_match();
                            let mut find_reveal = find.reveal;
                            // What floats over the transcript's top.
                            let clearance = if find_shows {
                                find.bar.clearance()
                            } else {
                                SPACE_SM
                            };
                            let find_pattern = find.pattern();
                            // Find matches are marked inside the transcript's text only; the
                            // pattern is cleared again right after the units are drawn.
                            crate::theme::set_text_highlight(ui.ctx(), find_pattern);
                            for (start, end) in units {
                                if hide_active_handoff && start == 0 {
                                    continue;
                                }
                                let messages = &self.conv.workspaces[wi].sessions[si].messages;
                                let fingerprint =
                                    transcript_unit_fingerprint(&messages[start..end]);
                                let unit_key = (wi, si, start);
                                let top = ui.cursor().min.y;
                                let cached_height = self
                                    .conv
                                    .transcripts
                                    .chat_mut(chat)
                                    .heights
                                    .get(&unit_key)
                                    .filter(|entry| {
                                        (entry.width_bits == width_bits || resizing)
                                            && entry.fingerprint == fingerprint
                                    })
                                    .map(|entry| entry.height);
                                let is_find_target = find_target == Some(start);
                                let is_prompt = messages[start].role == MsgRole::User;
                                if cull_enabled
                                    && !is_find_target
                                    && let Some(height) = cached_height
                                    && (top > viewport.bottom() || top + height < viewport.top())
                                    && !(keep_rendered && previously_rendered.contains(&unit_key))
                                {
                                    if is_prompt {
                                        prompt_marks.push(PromptMark { start, top, height });
                                    }
                                    ui.add_space(height);
                                    continue;
                                }
                                let flash_slot = (is_prompt
                                    && flash.is_some_and(|(target, _)| target == start))
                                .then(|| ui.painter().add(egui::Shape::Noop));
                                // Give every unit an explicit id keyed by its start index, so a
                                // message's inner auto-id widgets do not depend on how many earlier
                                // units were rendered vs replaced by `add_space` (which changes as
                                // units scroll in and out of the culled region). `push_id` is not
                                // enough: egui salts a child's ids with the parent's running child
                                // count, so every label's id shifted whenever culling changed —
                                // which dropped a text selection the moment a drag began.
                                let unit_id = ui.id().with(unit_key);
                                let find_slot =
                                    is_find_target.then(|| ui.painter().add(egui::Shape::Noop));
                                let evidence: Vec<crate::evidence::EvidenceReport> = messages
                                    [start..end]
                                    .iter()
                                    .filter(|m| !m.streaming)
                                    .filter_map(|m| m.evidence.as_deref().cloned())
                                    .collect();
                                let review_followup = (end == message_count
                                    && messages[start].role == MsgRole::Assistant)
                                    .then(|| super::review::review_followup(messages, start))
                                    .flatten();
                                in_column(ui, unit_id, |ui| {
                                    if messages[start].role == MsgRole::Assistant {
                                        let previous_agent = messages[..start]
                                            .iter()
                                            .rev()
                                            .filter(|m| m.role == MsgRole::Assistant)
                                            .find_map(|m| m.route.as_deref())
                                            .map(|r| r.provider);
                                        render_assistant_message_run(
                                            ui,
                                            start,
                                            &self.conv.workspaces[wi].sessions[si].messages
                                                [start..end],
                                            previous_agent,
                                        );
                                    } else {
                                        render_message(
                                            ui,
                                            start,
                                            &self.conv.workspaces[wi].sessions[si].messages[start],
                                        );
                                    }
                                });
                                if !evidence.is_empty() {
                                    in_column(ui, unit_id.with("evidence"), |ui| {
                                        let chat = self.conv.workspaces[wi].sessions[si].chat_id;
                                        for report in &evidence {
                                            self.render_evidence(ui, chat, report);
                                        }
                                    });
                                }
                                if let Some(followup) = review_followup
                                    && !self.waiting_response(key)
                                {
                                    in_column(ui, unit_id.with("review"), |ui| {
                                        self.render_review_followup(ui, key, followup)
                                    });
                                }
                                let height = ui.cursor().min.y - top;
                                if is_prompt {
                                    prompt_marks.push(PromptMark { start, top, height });
                                }
                                if let Some(slot) = flash_slot
                                    && let Some((_, at)) = flash
                                {
                                    let rect = egui::Rect::from_min_max(
                                        egui::pos2(ui.max_rect().left(), top),
                                        egui::pos2(ui.max_rect().right(), top + height),
                                    );
                                    let fade = 1.0 - ((now - at) / PROMPT_FLASH_SECS) as f32;
                                    paint_prompt_flash(ui, slot, rect, fade.clamp(0.0, 1.0));
                                }
                                if let Some(slot) = find_slot {
                                    let rect = egui::Rect::from_min_max(
                                        egui::pos2(ui.max_rect().left(), top),
                                        egui::pos2(ui.max_rect().right(), top + height),
                                    );
                                    find::paint_match(ui, slot, rect);
                                    find_match = Some(rect);
                                    if std::mem::take(&mut find_reveal) {
                                        // Land below the floating find bar, not under it.
                                        let clear = rect.with_min_y(rect.top() - clearance);
                                        ui.scroll_to_rect(clear, Some(Align::TOP));
                                    }
                                }
                                if !messages_streaming(
                                    &self.conv.workspaces[wi].sessions[si].messages[start..end],
                                ) {
                                    let unit_rect = egui::Rect::from_min_max(
                                        egui::pos2(ui.max_rect().left(), top),
                                        egui::pos2(ui.max_rect().right(), top + height),
                                    );
                                    self.detect_message_menu(ui, unit_rect, key, (start, end));
                                }
                                // Sticky only if it was actually near the viewport: units rendered
                                // just to measure a missing height (e.g. right after a session
                                // loads) must not pin the whole history as rendered.
                                let near_viewport =
                                    top <= viewport.bottom() && top + height >= viewport.top();
                                if near_viewport
                                    || (keep_rendered && previously_rendered.contains(&unit_key))
                                {
                                    self.conv
                                        .transcripts
                                        .chat_mut(chat)
                                        .rendered
                                        .insert(unit_key);
                                }
                                self.conv.transcripts.chat_mut(chat).heights.insert(
                                    unit_key,
                                    super::state::TranscriptUnitHeight {
                                        width_bits,
                                        fingerprint,
                                        height,
                                    },
                                );
                            }
                            crate::theme::set_text_highlight(ui.ctx(), None);
                            crate::markdown::set_chat_file_context(ui.ctx(), None);
                            if let Some(jump) = jump_request {
                                let at = ui.clip_rect().top() + clearance;
                                let tops: Vec<f32> =
                                    prompt_marks.iter().map(|mark| mark.top).collect();
                                let target = match jump {
                                    PromptJump::To(start) => {
                                        prompt_marks.iter().position(|mark| mark.start == start)
                                    }
                                    PromptJump::Step { back } => {
                                        // Rapid presses chain from the prompt just jumped to.
                                        let anchor = last_jump
                                            .filter(|&(_, t)| now - t < PROMPT_JUMP_CHAIN_SECS)
                                            .and_then(|(start, _)| {
                                                prompt_marks.iter().find(|m| m.start == start)
                                            })
                                            .map_or(at, |mark| mark.top);
                                        if back {
                                            find::prev_user_prompt(&tops, anchor)
                                        } else {
                                            find::next_user_prompt(&tops, anchor)
                                        }
                                    }
                                };
                                if let Some(mark) = target.map(|i| prompt_marks[i]) {
                                    let rect = egui::Rect::from_min_max(
                                        egui::pos2(ui.max_rect().left(), mark.top - clearance),
                                        egui::pos2(
                                            ui.max_rect().right(),
                                            mark.top + mark.height.max(1.0),
                                        ),
                                    );
                                    ui.scroll_to_rect(rect, Some(Align::TOP));
                                    ui.ctx().data_mut(|d| {
                                        d.insert_temp(
                                            prompt_jump_last_id(scroll_id),
                                            (mark.start, now),
                                        )
                                    });
                                    ui.ctx().request_repaint();
                                }
                            }
                            if let Some((fork_start, fork_end)) =
                                crate::ui::messages::take_fork_message(ui.ctx())
                            {
                                self.fork_chat(key, fork_start, fork_end, false);
                                crate::ui::chrome::show_toast(ui.ctx(), "Forked chat");
                            }
                            if let Some(act) =
                                crate::ui::messages::take_user_message_action(ui.ctx())
                            {
                                match act {
                                    crate::ui::messages::UserMessageAction::Fork(idx) => {
                                        self.fork_chat(key, idx, idx + 1, true);
                                        crate::ui::chrome::show_toast(ui.ctx(), "Forked chat");
                                    }
                                    crate::ui::messages::UserMessageAction::Rewind(index) => {
                                        self.request_confirm(super::state::ConfirmAction::Rewind {
                                            wi,
                                            si,
                                            index,
                                            restore_files: false,
                                        });
                                    }
                                }
                            }
                            // The match was laid out (it is never culled), so its reveal is done.
                            self.conv.transcripts.chat_mut(chat).find.reveal =
                                find_reveal && find_target.is_none();
                            if let Some(quiet) = stall {
                                self.render_stall_notice(ui, key, quiet);
                            } else if !self.waiting_response(key) && !bg_tools.is_empty() {
                                self.render_background_wait_notice(ui, key, &bg_tools);
                            }
                            if let Some(chat_changes) = super::turn_changes::collect_chat_changes(
                                &self.conv.workspaces[wi].sessions[si].messages,
                            ) {
                                in_column(ui, ui.id().with("chat_changes"), |ui| {
                                    self.render_chat_changes(ui, key, &chat_changes)
                                });
                            }
                        }
                    });
                    if pad > 0.0 {
                        ui.add_space(pad);
                    }
                });

                // Pending approval prompt: shown at the tail of the transcript so it is visible
                // just above the floating composer while the agent run is blocked on the user.
                // Where the card landed this frame, for the "Question waiting" pill below.
                ui.ctx()
                    .data_mut(|d| d.remove::<egui::Rect>(egui::Id::new(PENDING_CARD_RECT)));
                if let Some(pa) = self
                    .run_state(key)
                    .and_then(|run| run.pending_approval.clone())
                {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if pad > 0.0 {
                            ui.add_space(pad);
                        }
                        let card = ui.vertical(|ui| {
                            ui.set_width(col_w);
                            self.render_approval_card(ui, key, pa);
                        });
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(egui::Id::new(PENDING_CARD_RECT), card.response.rect)
                        });
                        if pad > 0.0 {
                            ui.add_space(pad);
                        }
                    });
                }

                if let Some(error) = chat_error {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if pad > 0.0 {
                            ui.add_space(pad);
                        }
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            self.render_chat_error(ui, key, error);
                        });
                    });
                }

                // The composer is floating over the transcript. Add scrollable tail padding so
                // the last messages can move above/behind it instead of being permanently hidden
                // at the bottom edge.
                ui.add_space(bottom_overlay_h.max(0.0));

                let (sel_scroll, consume) = conversation_selection_scroll_delta(ui);
                if sel_scroll != egui::Vec2::ZERO {
                    // Apply instantly (no egui scroll animation): we feed a small per-frame delta
                    // every frame, so egui's built-in smoothing would re-ease each step and stutter.
                    // Our own time-based velocity already produces smooth motion.
                    ui.scroll_with_delta_animation(
                        sel_scroll,
                        egui::style::ScrollAnimation::none(),
                    );
                    if consume {
                        ui.ctx().input_mut(|i| {
                            i.smooth_scroll_delta = egui::Vec2::ZERO;
                        });
                    }
                    ui.ctx().request_repaint();
                }

                if (force_scroll_bottom || hold_stick) && !user_has_selection {
                    // Request the bottom using the final in-content cursor, after every message
                    // and the composer overlay spacer have been laid out. Repeat during the short
                    // startup hold because markdown/code blocks can settle over several frames.
                    ui.scroll_to_cursor(Some(Align::BOTTOM));
                }
            });

        self.conv.transcripts.chat_mut(chat).viewport = Some((
            ui.layer_id(),
            scroll_output.inner_rect.intersect(ui.clip_rect()),
        ));

        if request_load_prev_chapter {
            self.load_previous_chapter(key);
            ui.ctx().request_repaint();
        }

        // ScrollArea clamps to the new bottom after painting. Resizing or streaming can
        // reflow the transcript substantially, so present the pass using that final offset
        // instead of flashing one frame at the previous width's scroll position.
        if !manual_layout_change
            && !user_has_selection
            && (scroll_output.state.offset.y - painted_scroll_offset).abs()
                > 0.5 / ui.pixels_per_point()
        {
            ui.ctx().request_discard("transcript scroll changed");
        }

        // What floats over everything shows only where the transcript has room for it: in a small
        // group it would cover the group's tabs or the group beside it.
        let room = scroll_output.inner_rect.intersect(ui.clip_rect());
        // Mirrors the real composer height (see `render_composer`).
        let composer_h = self.composer(key).measured_full_h.max(80.0);
        let above_composer = scroll_output.inner_rect.bottom() - composer_h - 6.0;
        // Above the button to scroll to the bottom too.
        let above = room.with_max_y(above_composer - FLOATING_BTN);
        let scrolled = egui::vec2(0.0, painted_scroll_offset);
        let find_match = find_match.map(|rect| rect.translate(scrolled));
        self.render_chat_find_bar(ui.ctx(), key, room, above, find_match);

        // Floating "scroll to bottom" jump button and left-edge turn rail.
        let max_offset =
            (scroll_output.content_size.y - scroll_output.inner_rect.height()).max(0.0);
        let from_bottom = max_offset - scroll_output.state.offset.y;
        self.conv.transcripts.chat_mut(chat).at_bottom = from_bottom <= 80.0;

        if prompt_marks.len() >= turn_rail::RAIL_MIN_PROMPTS && bottom_overlay_h > 20.0 {
            let messages = &self.conv.workspaces[wi].sessions[si].messages;
            if let Some(start) = turn_rail::render_turn_rail(
                ui,
                scroll_id,
                scroll_output.inner_rect,
                bottom_overlay_h,
                &prompt_marks,
                messages,
                from_bottom <= 16.0,
            ) {
                request_prompt_jump(ui.ctx(), scroll_id, PromptJump::To(start));
            }
        }

        if copy_selection {
            // The labels have gathered the selected text; nothing outside the transcript (the
            // terminal reads Copy as Ctrl+C) may see the synthetic event.
            ui.ctx()
                .input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Copy)));
        }
        self.render_message_menu(ui.ctx(), key);

        // A blocked agent (approval or question card at the tail) turns the plain arrow into an
        // accent pill that says why: otherwise a user scrolled up never learns the run is waiting.
        let waiting_label = self.run_state(key).and_then(|run| {
            run.pending_approval.as_ref().map(|p| {
                if p.elicitation.is_some() {
                    "Question waiting"
                } else {
                    "Approval needed"
                }
            })
        });
        if from_bottom > 80.0 {
            const BTN: f32 = FLOATING_BTN;
            // The pill only says why when the card is out of sight: over a card that is already
            // on screen it just covers the question it points at.
            let visible_bottom = scroll_output.inner_rect.bottom() - composer_h;
            let card_in_view = ui
                .ctx()
                .data(|d| d.get_temp::<egui::Rect>(egui::Id::new(PENDING_CARD_RECT)))
                .is_some_and(|r| {
                    r.top() < visible_bottom - 24.0 && r.bottom() > scroll_output.inner_rect.top()
                });
            let waiting_label = waiting_label.filter(|_| !card_in_view);
            // Sit the button docked just above the composer's top edge.
            let bottom_y = above_composer;
            let center_x = scroll_output.inner_rect.center().x;
            let col_w = column_center_w.min(crate::theme::chat_column_max_width(ui.ctx()));
            let col_right = scroll_output.inner_rect.left()
                + ((column_center_w - col_w) * 0.5).max(0.0)
                + col_w;
            let fits = |pos, size| room.contains_rect(egui::Rect::from_min_size(pos, size));
            let mut jump = false;
            if let Some(label) = waiting_label {
                let galley = ui.painter().layout_no_wrap(
                    label.to_owned(),
                    egui::FontId::proportional(FS_SMALL),
                    c_on_accent(),
                );
                let size = egui::vec2(galley.size().x + 14.0 + 12.0 + 6.0 + 12.0, BTN - 4.0);
                let pos = egui::pos2(center_x - size.x * 0.5, bottom_y - size.y);
                if fits(pos, size) {
                    egui::Area::new(ui.id().with("scroll_to_bottom_btn"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(pos)
                        .show(ui.ctx(), |ui| {
                            let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                            let rounding = CornerRadius::same((size.y * 0.5) as u8);
                            ui.painter().add(
                                egui::epaint::Shadow {
                                    offset: [0, 2],
                                    blur: 12,
                                    spread: 0,
                                    color: egui::Color32::from_black_alpha(110),
                                }
                                .as_shape(rect, rounding),
                            );
                            let fill = if resp.hovered() {
                                c_accent().gamma_multiply(0.85)
                            } else {
                                c_accent()
                            };
                            ui.painter().rect_filled(rect, rounding, fill);
                            let icon_pos = egui::pos2(rect.left() + 12.0 + 7.0, rect.center().y);
                            ui.painter().text(
                                icon_pos,
                                egui::Align2::CENTER_CENTER,
                                ICON_ARROW_DOWN,
                                egui::FontId::new(FS_SMALL, crate::theme::icon_font()),
                                c_on_accent(),
                            );
                            ui.painter().galley(
                                egui::pos2(
                                    rect.left() + 12.0 + 14.0 + 6.0,
                                    rect.center().y - galley.size().y * 0.5,
                                ),
                                galley,
                                c_on_accent(),
                            );
                            let resp = resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("The agent is waiting for you. Jump to it");
                            resp.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label)
                            });
                            jump = resp.clicked();
                        });
                }
            } else {
                // When the chat column has a right margin (normal/wide windows), park the jump
                // button in that empty gutter beside the composer's top-right corner so it never
                // overlaps right-aligned user bubbles or assistant text. On narrow panes with no
                // margin, dock it centered right above the composer's top border.
                let gutter_room = scroll_output.inner_rect.right() - col_right;
                let pos = if gutter_room >= BTN + 20.0 {
                    egui::pos2(
                        col_right + 12.0,
                        scroll_output.inner_rect.bottom() - composer_h,
                    )
                } else {
                    egui::pos2(center_x - BTN * 0.5, bottom_y - BTN)
                };
                if fits(pos, egui::Vec2::splat(BTN)) {
                    egui::Area::new(ui.id().with("scroll_to_bottom_btn"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(pos)
                        .show(ui.ctx(), |ui| {
                            jump = floating_round_button(ui, ICON_ARROW_DOWN, "Jump to latest")
                                .on_hover_text("Jump to latest")
                                .clicked();
                        });
                }
            }
            if jump {
                self.conv.transcripts.chat_mut(chat).scroll_to_bottom_once = true;
                ui.ctx().request_repaint();
            }
        }

        // Only clear the flag consumed this frame — the jump button above may have just
        // re-armed it for the next frame.
        let transcript = self.conv.transcripts.chat_mut(chat);
        if force_scroll_bottom && transcript.scroll_to_bottom_once {
            transcript.scroll_to_bottom_once = false;
            // Startup/session-load layout is not stable in one pass. Holding stick-to-bottom
            // briefly ensures the restored conversation opens at its actual final message.
            transcript.stick_bottom_hold_frames = transcript.stick_bottom_hold_frames.max(3);
        }
        if transcript.stick_bottom_hold_frames > 0 && ui.ctx().current_pass_index() == 0 {
            transcript.stick_bottom_hold_frames -= 1;
            ui.ctx().request_repaint();
        }
    }
}

/// Draws a part of the transcript that may be wider than the chat column, without widening the
/// column. Otherwise the text after it would wrap at another width whenever that part is drawn,
/// and it is skipped while out of view.
fn in_column(ui: &mut Ui, id: egui::Id, add_contents: impl FnOnce(&mut Ui)) {
    let right = ui.max_rect().right();
    let mut part = ui.new_child(egui::UiBuilder::new().id(id));
    add_contents(&mut part);
    let drawn = part.min_rect();
    ui.advance_cursor_after_rect(drawn.with_max_x(drawn.right().min(right)));
}

/// Size of the round button floating over the transcript.
const FLOATING_BTN: f32 = 32.0;

/// A round button floating over the transcript ("Jump to latest"), at the
/// cursor of `ui` (an `Area`'s). An opaque backdrop and soft shadow separate it crisply from
/// whatever text, tables or code scroll underneath it.
fn floating_round_button(ui: &mut Ui, icon: &str, label: &str) -> egui::Response {
    let size = egui::vec2(FLOATING_BTN, FLOATING_BTN);
    let rounding = CornerRadius::same((FLOATING_BTN * 0.5) as u8);
    let look = crate::ui::chrome::IconButtonLook {
        fill: c_bg_elevated_2(),
        hover_fill: crate::theme::c_row_hover(),
        stroke: c_border(),
        hover_stroke: c_text_faint(),
        rounding,
        glyph: c_text(),
    };
    let rect = egui::Rect::from_min_size(ui.cursor().min, size);
    ui.painter().add(
        egui::epaint::Shadow {
            offset: [0, 3],
            blur: 14,
            spread: 1,
            color: egui::Color32::from_black_alpha(135),
        }
        .as_shape(rect, rounding),
    );
    ui.painter().rect_filled(
        rect.expand(1.5),
        CornerRadius::same(((FLOATING_BTN + 3.0) * 0.5) as u8),
        c_bg_main().gamma_multiply(0.92),
    );
    let response = crate::ui::chrome::icon_button_core(ui, icon, size, FS_SMALL, false, &look)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response
}

/// The modifiers of the prompt-step keys: ⌥⇧⌘ on macOS, Ctrl+Shift+Alt elsewhere.
pub(crate) fn prompt_step_modifiers() -> egui::Modifiers {
    if cfg!(target_os = "macos") {
        egui::Modifiers::MAC_CMD
            .plus(egui::Modifiers::COMMAND)
            .plus(egui::Modifiers::ALT)
            .plus(egui::Modifiers::SHIFT)
    } else {
        egui::Modifiers::CTRL
            .plus(egui::Modifiers::COMMAND)
            .plus(egui::Modifiers::ALT)
            .plus(egui::Modifiers::SHIFT)
    }
}

/// Soft backdrop under a prompt reached by a jump, fading out.
fn paint_prompt_flash(ui: &Ui, slot: egui::layers::ShapeIdx, rect: egui::Rect, fade: f32) {
    ui.painter().set(
        slot,
        egui::Shape::rect_filled(
            rect.expand2(egui::vec2(8.0, 4.0)),
            RADIUS_CARD,
            c_accent().gamma_multiply(0.16 * fade),
        ),
    );
}

/// Starter-prompt card for the empty chat state: icon, short title, and the prompt itself.
/// Plain-language question for an approval prompt.
fn approval_question(tool: &str) -> String {
    match tool {
        "bash" => "Run this command?".to_string(),
        "write" => "Write this file?".to_string(),
        "edit" => "Edit this file?".to_string(),
        "delete" => "Delete this?".to_string(),
        "move" => "Move this?".to_string(),
        "mkdir" => "Create this folder?".to_string(),
        "generate_image" => "Generate this image?".to_string(),
        other => format!("Allow {}?", tool_status_label(other)),
    }
}

/// A failure of the active chat, shown at the end of its transcript.
#[derive(Clone, PartialEq, Eq, Debug)]
struct ChatError {
    text: String,
    /// False for the note a failed reply ends with, which lasts as long as the reply does.
    dismissible: bool,
    /// The last reply ends with this same error; the card replaces the note there.
    covers_reply: bool,
}

/// What the error banner can offer for the failure at hand.
#[derive(Clone, Copy, Default)]
struct ErrorActions {
    retry: bool,
    /// Ask the same agent to finish the request, keeping the failed turn and its file changes.
    continue_here: bool,
    settings: bool,
    /// Another agent this chat used, offered to carry on from where the failed one stopped.
    switch_to: Option<crate::settings::LlmProviderKind>,
    /// Summarize the older turns, then send the failed prompt again.
    compact: bool,
    /// Open Settings → Storage to free space.
    storage: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ErrorAction {
    Dismiss,
    Retry,
    Continue,
    OpenSettings,
    SwitchAgent(crate::settings::LlmProviderKind),
    CompactRetry,
    OpenStorage,
}

/// True when the error text points at provider configuration (credentials, endpoint, model id)
/// rather than a transient failure, so the banner offers a shortcut to the provider settings.
fn error_suggests_settings(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    [
        "401",
        "403",
        "404",
        "unauthorized",
        "forbidden",
        "api key",
        "api_key",
        "apikey",
        "invalid key",
        "authentication",
        "not signed in",
        "connection refused",
        "could not connect",
        "failed to connect",
        "dns",
        "model not found",
        "no such model",
        "does not exist",
        "endpoint",
        "base url",
    ]
    .iter()
    .any(|needle| e.contains(needle))
}

/// Coding agents offered (and picked on first run) when the active provider can't be used, best
/// first: they run on the user's own subscription and need no key.
const PREFERRED_AGENTS: [crate::settings::LlmProviderKind; 7] = [
    crate::settings::LlmProviderKind::ClaudeCodeAcp,
    crate::settings::LlmProviderKind::CodexAcp,
    crate::settings::LlmProviderKind::AntigravityAcp,
    crate::settings::LlmProviderKind::CursorAcp,
    crate::settings::LlmProviderKind::CopilotAcp,
    crate::settings::LlmProviderKind::OpenCodeAcp,
    crate::settings::LlmProviderKind::MuseCodeAcp,
];

/// Hosted APIs worth offering when their key is already on this computer (an environment
/// variable such as `OPENAI_API_KEY`, or one saved earlier). Their default address works as is.
const KEY_PROVIDERS: [crate::settings::LlmProviderKind; 3] = [
    crate::settings::LlmProviderKind::OpenAi,
    crate::settings::LlmProviderKind::OpenRouter,
    crate::settings::LlmProviderKind::OpenCodeGo,
];

/// Up to three ready providers to offer instead of `active`, which can't send yet: coding
/// agents found on this computer first, then hosted APIs whose key is already here.
fn ready_alternatives(
    found: &[crate::settings::LlmProviderKind],
    active: crate::settings::LlmProviderKind,
) -> Vec<crate::settings::LlmProviderKind> {
    PREFERRED_AGENTS
        .iter()
        .chain(KEY_PROVIDERS.iter())
        .filter(|k| found.contains(k) && **k != active)
        .take(3)
        .copied()
        .collect()
}

#[cfg(test)]
mod ready_alternatives_tests {
    use super::ready_alternatives;
    use crate::settings::LlmProviderKind as K;

    #[test]
    fn agents_come_first_then_hosted_keys() {
        let found = [K::OpenAi, K::CodexAcp, K::Ollama];
        assert_eq!(
            ready_alternatives(&found, K::OpenRouter),
            vec![K::CodexAcp, K::OpenAi]
        );
    }

    #[test]
    fn a_hosted_key_alone_is_offered_but_never_the_active_one() {
        assert_eq!(
            ready_alternatives(&[K::OpenAi], K::OpenRouter),
            vec![K::OpenAi]
        );
        assert!(ready_alternatives(&[K::OpenRouter], K::OpenRouter).is_empty());
        // A local server's default address is a guess, so it isn't offered on its own.
        assert!(ready_alternatives(&[K::CustomAnthropic], K::OpenRouter).is_empty());
    }
}

impl OxiApp {
    /// On the very first launch, switch to the best coding agent found on this computer as
    /// soon as discovery knows, unless the default provider already works (a key in the env).
    /// With no agent, a hosted API whose key is already here (`OPENAI_API_KEY`, ...) will do.
    fn first_run_pick_agent(&mut self, ctx: &egui::Context) {
        if !self.conv.first_run_pick_pending {
            return;
        }
        let Some(found) = self.configured_providers_if_known(ctx) else {
            return;
        };
        self.conv.first_run_pick_pending = false;
        if self.active_provider_ready() {
            return;
        }
        let active = self.conv.settings.active_provider;
        if let Some(kind) = ready_alternatives(&found, active).first().copied() {
            self.set_active_session_provider(kind);
            self.save_settings_quietly();
            crate::ui::chrome::show_toast(
                ctx,
                format!("Using {}, already set up on this computer", kind.label()),
            );
        }
    }
}

/// How long an approval card shows before Enter/Esc answer it.
const APPROVAL_KEY_DELAY: f64 = 0.45;

/// Whether `pa`'s card has been on screen for [`APPROVAL_KEY_DELAY`]; schedules the frame that
/// arms the keys otherwise. Keyed by the request's content, so a new request starts over.
fn approval_card_settled(ctx: &egui::Context, pa: &PendingApproval) -> bool {
    let id = egui::Id::new(("approval_card_shown", &pa.name, &pa.summary));
    let now = ctx.input(|i| i.time);
    // (first shown, last drawn): the same request asked again later starts a fresh delay.
    let shown = ctx.data_mut(|d| {
        let entry = d.get_temp_mut_or_insert_with(id, || (now, now));
        if now - entry.1 > 1.0 {
            *entry = (now, now);
        }
        entry.1 = now;
        entry.0
    });
    let left = APPROVAL_KEY_DELAY - (now - shown);
    if left > 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        false
    } else {
        true
    }
}

/// The kind of failure, which decides the banner's headline and its one highlighted action.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ErrorCategory {
    ContextTooLong,
    RateLimit,
    Billing,
    Auth,
    Access,
    NotFound,
    Network,
    DiskFull,
    Other,
}

impl ErrorCategory {
    /// A headline that says what kind of failure this is, so the banner can be read at a
    /// glance before the provider's own wording below it.
    fn title(self) -> &'static str {
        match self {
            Self::ContextTooLong => "Conversation too long for this model",
            Self::RateLimit => "Rate limit or quota reached",
            Self::Billing => "Out of credits on this account",
            Self::Auth => "Sign-in or API key rejected",
            Self::Access => "Access denied",
            Self::NotFound => "Model or endpoint not found",
            Self::Network => "Could not reach the provider",
            Self::DiskFull => "Disk full",
            Self::Other => "Something went wrong",
        }
    }

    /// What to do about it, in plain words, shown above the provider's own wording.
    fn advice(self) -> Option<&'static str> {
        Some(match self {
            Self::ContextTooLong => {
                "Compact this chat or start a new one, then try again. A model with a bigger \
                 context window also works."
            }
            Self::RateLimit => "Wait a minute and retry, or switch to another agent meanwhile.",
            Self::Billing => "Add credits with the provider, or continue with another agent.",
            Self::Auth => "Check the API key, or sign in again, in the provider's settings.",
            Self::Access => {
                "This account can't use this model. Pick another model or check \
                 your plan."
            }
            Self::NotFound => "Check the model name and the base URL in the provider's settings.",
            Self::Network => {
                "Check the internet connection, or that the provider is running, \
                 then retry."
            }
            Self::DiskFull => "Free some space on this disk, then retry.",
            Self::Other => return None,
        })
    }
}

/// Longest provider message the error banner shows in full; the rest is on hover.
const BANNER_DETAIL_CHARS: usize = 400;

/// `detail` cut to [`BANNER_DETAIL_CHARS`] (an HTML error page can run for pages), and
/// whether it was cut.
fn banner_detail(detail: &str) -> (std::borrow::Cow<'_, str>, bool) {
    let detail = detail.trim();
    match detail.char_indices().nth(BANNER_DETAIL_CHARS) {
        Some((at, _)) => (format!("{}\u{2026}", detail[..at].trim_end()).into(), true),
        None => (detail.into(), false),
    }
}

/// Sort an error into an [`ErrorCategory`]. Checked in order: the first family that matches
/// wins, and anything unrecognised is [`ErrorCategory::Other`].
pub(super) fn classify_error(err: &str) -> ErrorCategory {
    let e = err.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| e.contains(needle));
    if has(&[
        "no space left",
        "disk full",
        "disk is full",
        "storage full",
        "not enough space on the disk",
        "quota exceeded on",
    ]) {
        ErrorCategory::DiskFull
    } else if has(&[
        "context length",
        "context window",
        "maximum context",
        "prompt is too long",
        "too many tokens",
    ]) {
        ErrorCategory::ContextTooLong
    } else if has(&[
        // Checked before rate limits: OpenAI's "insufficient_quota" is a billing problem
        // that waiting will not fix, unlike a 429 rate limit.
        "402",
        "payment required",
        "insufficient credits",
        "insufficient_quota",
        "insufficient balance",
        "credit balance is too low",
        "out of credits",
        "check your plan and billing",
    ]) {
        ErrorCategory::Billing
    } else if has(&[
        "429",
        "rate limit",
        "rate_limit",
        "too many requests",
        "quota",
        "overloaded",
        "usage limit",
    ]) {
        ErrorCategory::RateLimit
    } else if has(&[
        "401",
        "unauthorized",
        "api key",
        "api_key",
        "apikey",
        "invalid key",
        "authentication",
        "not signed in",
    ]) {
        ErrorCategory::Auth
    } else if has(&["403", "forbidden", "permission denied"]) {
        ErrorCategory::Access
    } else if has(&[
        "model not found",
        "no such model",
        "model does not exist",
        "404",
    ]) {
        ErrorCategory::NotFound
    } else if has(&[
        "connection refused",
        "could not connect",
        "failed to connect",
        "error sending request",
        "dns",
        "timed out",
        "timeout",
        "connection reset",
        "network",
    ]) {
        ErrorCategory::Network
    } else {
        ErrorCategory::Other
    }
}

#[cfg(test)]
fn stream_error_title(err: &str) -> &'static str {
    classify_error(err).title()
}

/// One button the banner can show: what it does, its label, icon and tooltip.
struct BannerButton {
    action: ErrorAction,
    label: String,
    icon: &'static str,
    hint: &'static str,
}

/// The banner's buttons, best first for `category`: the first is drawn highlighted, the next
/// one plain, and the rest go behind "More" (with Copy), so a 401 leads with the settings and a
/// context overflow with Compact instead of five equal buttons.
fn banner_buttons(category: ErrorCategory, actions: ErrorActions) -> Vec<BannerButton> {
    let compact = actions.compact.then(|| BannerButton {
        action: ErrorAction::CompactRetry,
        label: "Compact & retry".into(),
        icon: ICON_MAGIC,
        hint: "Summarize the older turns, then send the last prompt again",
    });
    let resume = actions.continue_here.then(|| BannerButton {
        action: ErrorAction::Continue,
        label: "Resume".into(),
        icon: ICON_PLAY,
        hint: "Keep what was done so far and let the agent finish the request",
    });
    let retry = actions.retry.then(|| BannerButton {
        action: ErrorAction::Retry,
        label: "Send again".into(),
        icon: ICON_REFRESH,
        hint: "Drop the failed turn and send the last prompt again from scratch (files already \
               changed stay on disk)",
    });
    let switch = actions.switch_to.map(|kind| BannerButton {
        action: ErrorAction::SwitchAgent(kind),
        label: format!(
            "Continue with {}",
            crate::app::composer::composer_provider_label(kind)
        ),
        icon: ICON_PROVIDERS,
        hint: "Keep what was done so far and let this agent finish the request",
    });
    let settings = actions.settings.then(|| BannerButton {
        action: ErrorAction::OpenSettings,
        label: "Provider settings".into(),
        icon: ICON_SETTINGS,
        hint: "Check the sign-in, API key, endpoint and model id",
    });
    let storage = actions.storage.then(|| BannerButton {
        action: ErrorAction::OpenStorage,
        label: "Free up space".into(),
        icon: ICON_TRASH,
        hint: "See what oxi stores on disk and clear what it no longer needs",
    });
    let order = match category {
        ErrorCategory::DiskFull => vec![storage, retry, resume, switch, settings, compact],
        ErrorCategory::ContextTooLong => vec![compact, switch, retry, resume, settings, storage],
        ErrorCategory::RateLimit => vec![switch, retry, resume, settings, compact, storage],
        ErrorCategory::Billing => vec![switch, settings, retry, resume, compact, storage],
        ErrorCategory::Auth | ErrorCategory::Access | ErrorCategory::NotFound => {
            vec![settings, switch, retry, resume, compact, storage]
        }
        ErrorCategory::Network => vec![retry, resume, switch, settings, compact, storage],
        ErrorCategory::Other => vec![resume, retry, switch, settings, compact, storage],
    };
    order.into_iter().flatten().collect()
}

fn error_card(
    ui: &mut Ui,
    category: ErrorCategory,
    title: &str,
    detail: &str,
    actions: ErrorActions,
    dismissible: bool,
) -> Option<ErrorAction> {
    let mut action = None;
    let buttons = banner_buttons(category, actions);
    Frame::new()
        .fill(c_error_bg())
        .stroke(Stroke::new(1.0, c_error_fg().gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(RADIUS_CARD))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(crate::ui::chrome::icon_glyph_rich(
                    ICON_WARNING,
                    FS_SMALL,
                    c_error_fg(),
                ));
                ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
                    if dismissible
                        && crate::ui::chrome::icon_button_plain(ui, ICON_CLOSE, 18.0, false)
                            .on_hover_text("Dismiss")
                            .clicked()
                    {
                        action = Some(ErrorAction::Dismiss);
                    }
                    ui.with_layout(egui::Layout::top_down(Align::Min), |ui| {
                        ui.label(strong_rich(title, FS_SMALL, c_text_strong()));
                        if let Some(advice) = category.advice() {
                            ui.add(
                                Label::new(RichText::new(advice).size(FS_SMALL).color(c_text()))
                                    .wrap(),
                            );
                        }
                        let (shown, cut) = banner_detail(detail);
                        let color = if category.advice().is_some() {
                            c_text_muted()
                        } else {
                            c_text()
                        };
                        let r = ui.add(
                            Label::new(RichText::new(shown.as_ref()).size(FS_SMALL).color(color))
                                .wrap()
                                .selectable(true),
                        );
                        if cut {
                            r.on_hover_text(detail);
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let mut rest = buttons.iter();
                            if let Some(first) = rest.next()
                                && crate::ui::chrome::mini_button_icon_accent(
                                    ui,
                                    first.icon,
                                    &first.label,
                                )
                                .on_hover_text(first.hint)
                                .clicked()
                            {
                                action = Some(first.action);
                            }
                            if let Some(second) = rest.next()
                                && crate::ui::chrome::mini_button_icon_enabled(
                                    ui,
                                    second.icon,
                                    &second.label,
                                    true,
                                )
                                .on_hover_text(second.hint)
                                .clicked()
                            {
                                action = Some(second.action);
                            }
                            // With nothing else to offer, Copy is a plain button instead of a
                            // menu holding one item.
                            if buttons.len() <= 2 {
                                if crate::ui::chrome::mini_button(ui, "Copy error")
                                    .on_hover_text("Copy the error text to share or search it")
                                    .clicked()
                                {
                                    ui.ctx().copy_text(format!("{title}: {detail}"));
                                    crate::ui::chrome::show_toast(ui.ctx(), "Copied error");
                                }
                                return;
                            }
                            let more = crate::ui::chrome::mini_button(ui, "More")
                                .on_hover_text("More ways to recover, and Copy error");
                            crate::ui::chrome::button_menu(&more).show(|ui| {
                                ui.set_min_width(200.0);
                                for button in rest {
                                    if ui
                                        .button(&button.label)
                                        .on_hover_text(button.hint)
                                        .clicked()
                                    {
                                        action = Some(button.action);
                                    }
                                }
                                if ui.button("Copy error").clicked() {
                                    ui.ctx().copy_text(format!("{title}: {detail}"));
                                    crate::ui::chrome::show_toast(ui.ctx(), "Copied error");
                                }
                            });
                        });
                    });
                });
            });
        });
    ui.add_space(4.0);
    action
}

/// On very narrow columns the prompt can need more than two lines. The card grows with it so
/// its text never spills into the next suggestion.
fn suggestion_card_height(ui: &Ui, width: f32, prompt: &str) -> f32 {
    let body = ui.painter().layout(
        prompt.to_owned(),
        egui::FontId::proportional(FS_TINY),
        c_text_muted(),
        (width - 28.0).max(1.0),
    );
    (body.size().y + FS_SMALL * 1.5 + 28.0).max(64.0)
}

fn suggestion_card(
    ui: &mut Ui,
    size: egui::Vec2,
    icon: &str,
    title: &str,
    prompt: &str,
    compact: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    let hovered = response.hovered() || response.has_focus();
    ui.painter().rect(
        rect,
        CornerRadius::same(RADIUS_CARD),
        if hovered { c_row_hover() } else { c_bg_input() },
        Stroke::new(
            1.0,
            if hovered {
                crate::theme::c_pill_selected_border()
            } else {
                c_border_subtle()
            },
        ),
        egui::StrokeKind::Inside,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &response, CornerRadius::same(RADIUS_CARD));
    let inner = rect.shrink2(egui::vec2(14.0, 11.0));
    let layout = egui::Layout::top_down(Align::Min);
    // A child Ui paints inside the allocated card without claiming more parent space.
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(layout));
    ui.set_max_width(inner.width());
    ui.spacing_mut().item_spacing = egui::vec2(7.0, 4.0);
    ui.horizontal(|ui| {
        ui.label(crate::ui::chrome::icon_glyph_rich(
            icon,
            FS_SMALL,
            c_accent(),
        ));
        ui.label(strong_rich(title, FS_SMALL, c_text_strong()));
    });
    if compact {
        return response.on_hover_text(prompt);
    }
    ui.add(
        Label::new(RichText::new(prompt).size(FS_TINY).color(c_text_muted()))
            .wrap()
            .selectable(false),
    );
    response
}

/// Same idea as egui’s default click-vs-drag distance (~6px).
const SELECTION_SCROLL_MIN_DRAG_PX: f32 = 6.0;

/// Vertical edge auto-scroll delta for the transcript while the user is dragging a text
/// selection near the top/bottom of the viewport. Same sign convention as
/// [`eframe::egui::Ui::scroll_with_delta`]: **`y > 0` scrolls the viewport up** (reveals
/// content above), **`y < 0` scrolls down**.
///
/// Returns the delta plus a flag that is `true` while a label selection is being dragged; the
/// caller uses it to zero egui's own `smooth_scroll_delta` so the forwarded wheel/trackpad delta
/// is not applied twice.
pub(crate) fn conversation_selection_scroll_delta(ui: &Ui) -> (egui::Vec2, bool) {
    let ctx = ui.ctx();
    let widget_dragging = ctx.dragged_id().is_some();
    let label_selection_dragging = ctx.input(|i| i.pointer.primary_down())
        && ctx
            .plugin::<egui::text_selection::LabelSelectionState>()
            .lock()
            .has_selection();

    if !widget_dragging && !label_selection_dragging {
        return (egui::Vec2::ZERO, false);
    }

    let mut delta = egui::Vec2::ZERO;
    let wheel_delta = ctx.input(|i| i.smooth_scroll_delta);
    if wheel_delta != egui::Vec2::ZERO {
        delta += wheel_delta;
    }

    if label_selection_dragging {
        // Keep frames flowing for the whole drag so time-based scrolling stays smooth even while
        // the pointer is outside the window, where pointer-move events arrive irregularly.
        ctx.request_repaint();

        // While the button is held the pointer can leave the window (e.g. dragging up past the
        // top). `interact_pos` then returns None on some frames, which made the edge auto-scroll
        // flicker between full speed and zero (the stutter when dragging up). Fall back to the
        // last seen Y so the velocity stays constant across those gaps.
        let last_y_id = egui::Id::new("conv_sel_last_pointer_y");
        let current_y = ctx.input(|i| i.pointer.interact_pos()).map(|p| p.y);
        if let Some(y) = current_y {
            ctx.data_mut(|d| d.insert_temp(last_y_id, y));
        }
        let pointer_y = current_y.or_else(|| ctx.data(|d| d.get_temp::<f32>(last_y_id)));

        if let Some(py) = pointer_y {
            // Use the visible viewport (clip rect) in screen coordinates — `max_rect` is the full
            // scrolled content rect, so its edges fall outside the viewport and would trigger a
            // constant edge-scroll. Only auto-scroll when the pointer reaches a viewport edge, and
            // in the natural direction (positive y reveals earlier content, negative reveals later).
            let rect = ui.clip_rect();
            // Time-based velocity so the speed is independent of frame rate (smooth instead of
            // per-frame jumps). The closer the pointer gets past the edge, the faster it scrolls.
            const EDGE: f32 = 36.0;
            const MAX_SPEED: f32 = 780.0; // points per second at full depth
            let dt = ctx.input(|i| i.stable_dt).clamp(1.0 / 240.0, 1.0 / 30.0);
            let mut velocity = 0.0;
            if py < rect.top() + EDGE {
                let depth = ((rect.top() + EDGE - py) / EDGE).clamp(0.0, 1.0);
                velocity = depth * MAX_SPEED; // positive: reveal earlier content
            } else if py > rect.bottom() - EDGE {
                let depth = ((py - (rect.bottom() - EDGE)) / EDGE).clamp(0.0, 1.0);
                velocity = -depth * MAX_SPEED; // negative: reveal later content
            }
            delta.y += velocity * dt;
        }
    }

    (delta, label_selection_dragging)
}

#[cfg(test)]
#[path = "conversation/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "conversation/chat_view_tests.rs"]
mod chat_view_tests;
#[cfg(test)]
#[path = "conversation/find_tests.rs"]
pub(crate) mod find_tests;

fn messages_streaming(messages: &[crate::model::ChatMessage]) -> bool {
    messages.iter().any(|m| m.streaming)
}
