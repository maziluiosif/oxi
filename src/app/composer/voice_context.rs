//! Voice dictation and context-usage estimates.

use super::*;

const WAVE_WIDTH: f32 = 60.0;
const LISTENING_WIDTH: f32 = 122.0;

pub(super) fn mic_width(recording: bool, width: f32, budget: f32) -> f32 {
    if recording && width >= 480.0 {
        LISTENING_WIDTH
    } else if recording && budget >= WAVE_WIDTH + 6.0 {
        WAVE_WIDTH
    } else {
        MIC_DIAM
    }
}

impl OxiApp {
    pub(super) fn render_mic_button(&mut self, ui: &mut Ui, key: SessionKey, width: f32) {
        // There is one microphone, and only the current chat can have it.
        let current = key == self.active_session_key();
        let voice = &mut self.conv.voice_ui;
        let rounding = CornerRadius::same((MIC_DIAM * 0.5) as u8);
        let time = ui.input(|i| i.time);
        if current && voice.transcribing {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(MIC_DIAM, MIC_DIAM), Sense::hover());
            ui.painter().rect_filled(rect, rounding, c_bg_elevated_2());
            paint_three_dots(ui.painter(), rect.center(), time, c_text_muted(), 1.6);
            response.on_hover_text("Transcribing…");
            return;
        }

        let mic = if current && voice.recording {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, MIC_DIAM), Sense::click());
            let listening = voice.meter.is_some();
            let label = if listening {
                "Listening"
            } else {
                "Starting…"
            };
            let color = if listening {
                c_danger()
            } else {
                c_text_muted()
            };
            let painter = ui.painter();
            let hover = response.hovered();
            painter.rect_filled(
                rect,
                rounding,
                color.gamma_multiply(if hover { 0.21 } else { 0.1 }),
            );
            painter.rect_stroke(
                rect,
                rounding,
                Stroke::new(1.0, color.gamma_multiply(if hover { 0.8 } else { 0.36 })),
                egui::StrokeKind::Inside,
            );

            // The stop target stays next to Send. Its pulse continues in silence,
            // while only actual microphone samples drive the waveform.
            let stop = egui::pos2(rect.right() - MIC_DIAM * 0.5, rect.center().y);
            let pulse = (time * 3.6).sin() as f32 * 0.5 + 0.5;
            painter.circle_filled(
                stop,
                7.0 + 3.0 * pulse,
                color.gamma_multiply(0.25 - 0.15 * pulse),
            );
            painter.rect_filled(
                egui::Rect::from_center_size(stop, egui::Vec2::splat(9.0)),
                2.0,
                color,
            );
            if width >= WAVE_WIDTH {
                if let Some(meter) = &mut voice.meter {
                    if time - voice.last_level_at >= 0.045 {
                        voice.last_level_at = time;
                        voice.levels.rotate_left(1);
                        voice.levels[6] = meter.level();
                    }
                    for (i, level) in voice.levels.iter().enumerate() {
                        let center =
                            egui::pos2(rect.left() + 10.0 + i as f32 * 3.6, rect.center().y);
                        painter.rect_filled(
                            egui::Rect::from_center_size(
                                center,
                                egui::vec2(2.2, 3.0 + level * 14.0),
                            ),
                            1.0,
                            color,
                        );
                    }
                } else {
                    paint_three_dots(
                        painter,
                        rect.left_center() + egui::vec2(20.0, 0.0),
                        time,
                        color,
                        1.6,
                    );
                }
            }
            if width >= LISTENING_WIDTH {
                painter.text(
                    rect.left_center() + egui::vec2(67.0, 0.0),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(FS_TINY),
                    c_text(),
                );
            }
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    format!("{label} · Stop recording"),
                )
            });
            crate::ui::chrome::keyboard_focus_ring(ui, &response, rounding);
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(voice.error.as_ref().map_or_else(
                    || "Stop recording".to_owned(),
                    |err| format!("Stop recording\n{err}"),
                ))
        } else {
            crate::ui::chrome::icon_button_core(
                ui,
                ICON_MIC,
                egui::Vec2::splat(MIC_DIAM),
                14.0,
                false,
                &crate::ui::chrome::IconButtonLook {
                    fill: c_bg_input(),
                    hover_fill: c_row_hover(),
                    stroke: c_border_subtle(),
                    hover_stroke: c_border(),
                    rounding,
                    glyph: c_text_muted(),
                },
            )
            .on_hover_text(voice.error.as_ref().map_or_else(
                || "Dictate · Hold Space to talk".to_owned(),
                |err| format!("Dictation: {err}"),
            ))
        };
        if mic.clicked() {
            self.act_in(key, |app| {
                app.toggle_dictation();
                app.conv.composers.focus_next_frame = true;
            });
        }
    }

    /// Path of the downloaded model selected in Settings → Voice, if any.
    fn active_voice_model_path(&self) -> Option<std::path::PathBuf> {
        let id = self.conv.settings.dictation.model_id.as_ref()?;
        self.conv
            .voice_ui
            .downloaded
            .iter()
            .find(|m| &m.id == id)
            .map(|m| std::path::PathBuf::from(&m.path))
    }

    fn active_local_voice_model(&self) -> Option<crate::voice_engine::LocalModel> {
        Some(crate::voice_engine::LocalModel {
            path: self.active_voice_model_path()?,
            keep_loaded: self.conv.settings.dictation.keep_loaded,
        })
    }

    pub(crate) fn toggle_dictation(&mut self) {
        use crate::settings::DictationBackend;
        if self.conv.voice_ui.transcribing {
            return;
        }
        if self.conv.voice_ui.recording {
            let local = self.active_local_voice_model();
            self.conv.voice_ui.recording = false;
            self.conv.voice_ui.transcribing = true;
            self.conv.voice_ui.meter = None;
            self.voice
                .stop_and_transcribe(local, self.conv.settings.dictation.language.clone());
            return;
        }
        let backend = self.conv.settings.dictation.backend;
        if backend == DictationBackend::Local && self.active_voice_model_path().is_none() {
            self.open_settings_page();
            self.conv.settings_page.tab = crate::app::state::SettingsTab::Voice;
            return;
        }
        self.conv.voice_ui.owner = Some(self.active_session_key());
        self.conv.voice_ui.recording = true;
        self.start_voice_segment(backend);
    }

    /// Dictation for this chat is still listening or finalizing.
    pub(crate) fn dictation_active_here(&self) -> bool {
        let voice = &self.conv.voice_ui;
        (voice.recording || voice.transcribing) && voice.owner == Some(self.active_session_key())
    }

    /// Send pressed while dictating: stop the mic like the Stop button does, so the final
    /// pass can correct the live text, then send from [`Self::drain_voice`]. Typing before
    /// it lands cancels the dictation and with it the pending send.
    pub(crate) fn defer_send_for_dictation(&mut self) -> bool {
        if !self.dictation_active_here() {
            return false;
        }
        if self.conv.voice_ui.recording {
            self.toggle_dictation();
        }
        self.conv.voice_ui.send_when_done = true;
        true
    }

    fn start_voice_segment(&mut self, backend: crate::settings::DictationBackend) {
        let input = self.current_composer().input.clone();
        let voice = &mut self.conv.voice_ui;
        voice.error = None;
        voice.last_input = input;
        voice.live_base = (backend == crate::settings::DictationBackend::Claude)
            .then(|| voice.last_input.clone());
        voice.results = Some(
            self.voice
                .start_recording(backend, self.conv.settings.dictation.language.clone()),
        );
    }

    /// Keep exactly what is visible. Disconnect first, including during finalization,
    /// so the next draft can never receive an old live update, error or final result.
    pub(crate) fn cancel_dictation(&mut self) {
        let voice = &mut self.conv.voice_ui;
        voice.results = None;
        if voice.recording {
            self.voice.cancel();
        }
        if std::mem::take(&mut voice.send_when_done) {
            self.conv.composers.alternate_send = false;
        }
        voice.owner = None;
        voice.recording = false;
        voice.transcribing = false;
        voice.meter = None;
        voice.levels = [0.0; 7];
        voice.live_base = None;
        voice.last_input.clear();
        voice.hold_space_active = false;
        voice.hold_space_draft = None;
        voice.hold_space_pressed_at = None;
    }

    /// A manual edit wins over a cumulative transcript. Freeze the edited text and
    /// start fresh audio only once, not for each keystroke while typing a correction.
    fn reconcile_dictation(&mut self) {
        let voice = &self.conv.voice_ui;
        if voice.owner.is_none() {
            return;
        }
        if voice.owner != Some(self.active_session_key()) || !self.conv.settings.dictation.enabled {
            self.cancel_dictation();
            return;
        }
        let chat = self.active_session().chat_id;
        let input = &self.conv.composers.chat(chat).input;
        if input == &voice.last_input {
            return;
        }
        if voice.transcribing {
            self.cancel_dictation();
        } else if let Some(base) = &voice.live_base {
            if base != &voice.last_input || input.is_empty() {
                self.start_voice_segment(crate::settings::DictationBackend::Claude);
            } else {
                self.conv.voice_ui.live_base = Some(input.clone());
                self.conv.voice_ui.last_input.clone_from(input);
            }
        } else {
            self.conv.voice_ui.last_input.clone_from(input);
        }
    }

    pub(crate) fn drain_voice(&mut self, ctx: &egui::Context) {
        use crate::voice_engine::VoiceMsg;
        use std::sync::mpsc::TryRecvError;
        self.reconcile_dictation();
        while let Some(rx) = &self.conv.voice_ui.results {
            match rx.try_recv() {
                Ok(VoiceMsg::RecordingStarted(Ok(meter))) => {
                    if self.conv.voice_ui.recording {
                        self.conv.voice_ui.meter = Some(meter);
                    }
                }
                Ok(VoiceMsg::RecordingStarted(Err(e))) => {
                    self.cancel_dictation();
                    crate::ui::chrome::show_toast(ctx, format!("Dictation: {e}"));
                    self.conv.voice_ui.error = Some(e);
                }
                Ok(VoiceMsg::ModelLoading) => {}
                Ok(VoiceMsg::LiveTranscript(text)) => {
                    let chat = self.active_session().chat_id;
                    let voice = &mut self.conv.voice_ui;
                    if let Some(base) = &voice.live_base {
                        voice.last_input = join_dictation(base, &text);
                        let input = &mut self.conv.composers.chat_mut(chat).input;
                        replace_transcript(
                            ctx,
                            composers::input_id(chat),
                            input,
                            &voice.last_input,
                        );
                    }
                }
                Ok(VoiceMsg::StreamFailed(e)) => {
                    if self.conv.voice_ui.recording {
                        if self.active_voice_model_path().is_some() {
                            self.conv.voice_ui.error =
                                Some(format!("{e} Using the local Whisper model instead."));
                        } else {
                            self.cancel_dictation();
                            self.conv.voice_ui.error = Some(e.clone());
                            crate::ui::chrome::show_toast(ctx, format!("Dictation: {e}"));
                        }
                    }
                }
                Ok(VoiceMsg::TranscriptionDone(result)) => {
                    let base = self.conv.voice_ui.live_base.take();
                    let requested = std::mem::take(&mut self.conv.voice_ui.send_when_done);
                    let mut send = requested;
                    self.cancel_dictation();
                    match result {
                        Ok(text) => {
                            let chat = self.active_session().chat_id;
                            let input = &mut self.conv.composers.chat_mut(chat).input;
                            // An empty final pass after live text heard nothing new: keep (and
                            // send) what the user saw instead of falling back to the text from
                            // before the dictation, which lost whole messages.
                            if !(text.trim().is_empty() && base.is_some()) {
                                let final_text =
                                    join_dictation(base.as_deref().unwrap_or(input), text.trim());
                                replace_transcript(
                                    ctx,
                                    composers::input_id(chat),
                                    input,
                                    &final_text,
                                );
                            }
                            self.conv.voice_ui.error = None;
                        }
                        Err(e) => {
                            // The live text is still visible, so a failed final pass can send
                            // it. Without live text the dictation is lost; leave the draft.
                            send &= base.is_some();
                            crate::ui::chrome::show_toast(ctx, format!("Dictation: {e}"));
                            self.conv.voice_ui.error = Some(e);
                        }
                    }
                    if send && self.composer_has_message(self.active_session_key()) {
                        self.send_message();
                    } else if requested {
                        self.conv.composers.alternate_send = false;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.cancel_dictation();
                    self.conv.voice_ui.error = Some("Voice engine disconnected".into());
                }
            }
            ctx.request_repaint();
        }
    }

    pub(crate) fn estimated_active_context_chars(&self) -> usize {
        let key = self.active_session_key();
        let current_input = self.current_composer().input.len()
            + self
                .current_composer()
                .pending_images
                .iter()
                .map(|(_, data)| data.len() * 4 / 3)
                .sum::<usize>();
        // Report the true estimated usage (system + tools + history + pending input). The meter
        // clamps the displayed percentage to 100%, so it can now approach full instead of being
        // capped at the trim ceiling — the reading lines up with the compaction/trim ladder.
        self.estimated_session_context_chars(key) + current_input
    }

    /// The calibrated chars-per-token ratio for a session (measured from the last provider
    /// `Usage` event), or the conservative default before any turn has reported usage.
    pub(crate) fn calibrated_chars_per_token(&self, key: SessionKey) -> f32 {
        self.session_by_key(key)
            .chars_per_token
            .unwrap_or(crate::agent::DEFAULT_CHARS_PER_TOKEN)
    }

    /// Estimated size (chars) of what a run for `key` sends: system prompt + tool definitions
    /// + all persisted messages. Excludes unsent composer input.
    pub(crate) fn estimated_session_context_chars(&self, key: SessionKey) -> usize {
        let messages_chars = self
            .session_by_key(key)
            .messages
            .iter()
            .map(estimate_message_chars)
            .sum::<usize>();
        self.context_overhead_chars(key.workspace_idx) + messages_chars
    }

    /// System prompt + tool definitions, in chars. Building the prompt reads AGENTS.md and the
    /// rules folders from disk and the tool list is serialized to JSON, so the result is cached:
    /// recomputed when a setting that shapes it changes, or after a few seconds so edits to
    /// AGENTS.md / rules still show up.
    fn context_overhead_chars(&self, workspace_idx: usize) -> usize {
        const TTL: std::time::Duration = std::time::Duration::from_secs(5);
        let settings = &self.conv.settings;
        let root = self.conv.workspaces[workspace_idx].root_path.as_str();
        let mut hasher = DefaultHasher::new();
        root.hash(&mut hasher);
        settings.system_prompt.hash(&mut hasher);
        settings.tools_enabled.hash(&mut hasher);
        settings.include_agents_md.hash(&mut hasher);
        settings.include_oxi_rules.hash(&mut hasher);
        settings.bash_timeout_cap_secs.hash(&mut hasher);
        let key = hasher.finish();
        if let Some(cached) = self.context_overhead_cache.borrow().as_ref()
            && cached.key == key
            && cached.at.elapsed() < TTL
        {
            return cached.chars;
        }
        let system_chars = crate::agent::prompt::build_system_prompt_for_workspace(
            settings,
            std::path::Path::new(root),
        )
        .len();
        let tools_chars = crate::agent::tools::tool_definitions_json(
            &settings.tools_enabled,
            settings.bash_timeout_cap_secs,
        )
        .iter()
        .map(|v| v.to_string().len())
        .sum::<usize>();
        let chars = system_chars + tools_chars;
        *self.context_overhead_cache.borrow_mut() = Some(ContextOverhead {
            key,
            at: std::time::Instant::now(),
            chars,
        });
        chars
    }

    /// Estimated tokens currently in a session's context, using the calibrated ratio.
    pub(crate) fn estimated_session_context_tokens(&self, key: SessionKey) -> usize {
        let cpt = self.calibrated_chars_per_token(key).max(0.1);
        ((self.estimated_session_context_chars(key) as f32) / cpt).ceil() as usize
    }
}

/// Follow the live text only when the caret was already at the end. Leave an
/// in-progress correction or selection alone, and never steal keyboard focus.
fn replace_transcript(ctx: &egui::Context, id: Id, input: &mut String, text: &str) {
    if let Some(mut state) = TextEdit::load_state(ctx, id)
        && let Some(range) = state.cursor.char_range()
        && range.is_empty()
        && range.primary.index.0 == input.chars().count()
    {
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(text.chars().count()))));
        state.store(ctx, id);
    }
    text.clone_into(input);
}

/// `base` followed by dictated `text`, separated by a space unless `base` already ends in
/// whitespace.
fn join_dictation(base: &str, text: &str) -> String {
    if text.is_empty() {
        return base.to_string();
    }
    if base.is_empty() || base.ends_with(char::is_whitespace) {
        format!("{base}{text}")
    } else {
        format!("{base} {text}")
    }
}

#[cfg(test)]
mod dictation_tests {
    use super::*;
    use crate::voice_engine::{VoiceCmd, VoiceManager, VoiceMsg};
    use std::sync::mpsc::{Receiver, Sender};

    fn test_app() -> (OxiApp, Receiver<VoiceCmd>) {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.settings.dictation.enabled = true;
        app.conv.settings.dictation.backend = crate::settings::DictationBackend::Claude;
        app.conv.no_workspace = false;
        app.conv.composers = Default::default();
        app.flow.sessions.clear();
        let workspace = app.active_workspace_mut();
        workspace.root_path = ".".into();
        workspace.active = 0;
        workspace.sessions = vec![OxiApp::blank_session("First")];
        let (manager, commands) = VoiceManager::for_test();
        app.voice = manager;
        (app, commands)
    }

    fn segment(commands: &Receiver<VoiceCmd>) -> Sender<VoiceMsg> {
        let VoiceCmd::StartRecording {
            backend: crate::settings::DictationBackend::Claude,
            result_tx,
            ..
        } = commands.try_recv().unwrap()
        else {
            panic!("expected Claude recording")
        };
        result_tx
            .send(VoiceMsg::RecordingStarted(Ok(Default::default())))
            .unwrap();
        result_tx
    }

    fn live(app: &mut OxiApp, tx: &Sender<VoiceMsg>, text: &str) {
        tx.send(VoiceMsg::LiveTranscript(text.into())).unwrap();
        app.drain_voice(&egui::Context::default());
    }

    #[test]
    fn clear_and_correct_while_listening_ignore_old_audio() {
        let (mut app, commands) = test_app();
        let ctx = egui::Context::default();
        app.current_composer_mut().input = "prefix".into();
        app.toggle_dictation();
        let first = segment(&commands);
        live(&mut app, &first, "vechi");
        assert_eq!(app.current_composer().input, "prefix vechi");
        app.current_composer_mut().input.clear();
        first
            .send(VoiceMsg::LiveTranscript("vechi întârziat".into()))
            .unwrap();
        app.drain_voice(&ctx);
        assert!(app.current_composer().input.is_empty());
        assert!(app.conv.voice_ui.recording);
        let second = segment(&commands);
        assert!(first.send(VoiceMsg::StreamFailed("old".into())).is_err());
        live(&mut app, &second, "nou");
        assert_eq!(app.current_composer().input, "nou");
        app.current_composer_mut().input = "corect".into();
        app.drain_voice(&ctx);
        let third = segment(&commands);
        app.current_composer_mut().input.push_str("at");
        app.drain_voice(&ctx);
        assert!(commands.try_recv().is_err());
        live(&mut app, &third, "și");
        live(&mut app, &third, "și încă");
        assert_eq!(app.current_composer().input, "corectat și încă");
        app.toggle_dictation();
        third
            .send(VoiceMsg::TranscriptionDone(Ok("și încă ceva.".into())))
            .unwrap();
        app.drain_voice(&ctx);
        assert_eq!(app.current_composer().input, "corectat și încă ceva.");
        assert!(!app.conv.voice_ui.transcribing);
    }

    #[test]
    fn send_while_listening_sends_the_final_transcript_once() {
        let (mut app, commands) = test_app();
        let key = app.active_session_key();
        app.run_state_mut(key).begin_waiting_response();
        app.toggle_dictation();
        let first = segment(&commands);
        live(&mut app, &first, "trimite");
        app.conv.voice_ui.hold_space_active = true;
        app.conv.voice_ui.hold_space_draft = Some("old".into());
        app.send_message();
        // Stopped like the Stop button, nothing sent yet.
        assert!(matches!(
            commands.try_recv(),
            Ok(VoiceCmd::StopAndTranscribe { .. })
        ));
        assert!(app.conv.voice_ui.transcribing);
        assert!(app.run_state(key).unwrap().queued.is_empty());
        // A second Send while finalizing still sends only once.
        app.send_message();
        first
            .send(VoiceMsg::TranscriptionDone(Ok("Trimite și asta.".into())))
            .unwrap();
        app.drain_voice(&egui::Context::default());
        let queued = &app.run_state(key).unwrap().queued;
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].text, "Trimite și asta.");
        assert!(app.current_composer().input.is_empty());
        assert!(!app.conv.voice_ui.transcribing);
        assert!(!app.conv.voice_ui.send_when_done);
        assert!(!app.conv.voice_ui.hold_space_active);
        app.toggle_dictation();
        let second = segment(&commands);
        live(&mut app, &second, "altceva");
        assert_eq!(app.current_composer().input, "altceva");
    }

    #[test]
    fn failed_final_pass_sends_live_text_and_edits_cancel_the_send() {
        let (mut app, commands) = test_app();
        let key = app.active_session_key();
        app.run_state_mut(key).begin_waiting_response();
        app.toggle_dictation();
        let tx = segment(&commands);
        live(&mut app, &tx, "text live");
        app.send_message();
        tx.send(VoiceMsg::TranscriptionDone(Err("offline".into())))
            .unwrap();
        app.drain_voice(&egui::Context::default());
        assert_eq!(app.run_state(key).unwrap().queued[0].text, "text live");

        app.toggle_dictation();
        let _ = commands.try_recv();
        let tx = segment(&commands);
        live(&mut app, &tx, "ciornă");
        app.send_message();
        app.current_composer_mut().input.push_str(" corectată");
        app.drain_voice(&egui::Context::default());
        assert!(!app.conv.voice_ui.send_when_done);
        assert!(
            tx.send(VoiceMsg::TranscriptionDone(Ok("ciornă".into())))
                .is_err()
        );
        assert_eq!(app.run_state(key).unwrap().queued.len(), 1);
        assert_eq!(app.current_composer().input, "ciornă corectată");
    }

    #[test]
    fn an_empty_final_pass_sends_the_live_text_instead_of_dropping_it() {
        let (mut app, commands) = test_app();
        let key = app.active_session_key();
        app.run_state_mut(key).begin_waiting_response();
        app.current_composer_mut().input = "Context:".into();
        app.toggle_dictation();
        let tx = segment(&commands);
        live(&mut app, &tx, "trimite asta");
        assert_eq!(app.current_composer().input, "Context: trimite asta");
        app.send_message();
        tx.send(VoiceMsg::TranscriptionDone(Ok("  ".into())))
            .unwrap();
        app.drain_voice(&egui::Context::default());
        let queued = &app.run_state(key).unwrap().queued;
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].text, "Context: trimite asta");
        assert!(app.current_composer().input.is_empty());
    }

    #[test]
    fn edits_after_stop_win_over_late_final_text() {
        let (mut app, commands) = test_app();
        app.toggle_dictation();
        let tx = segment(&commands);
        live(&mut app, &tx, "vechi");
        app.toggle_dictation();
        assert!(app.conv.voice_ui.transcribing);
        app.current_composer_mut().input.clear();
        tx.send(VoiceMsg::TranscriptionDone(Ok("vechi".into())))
            .unwrap();
        app.drain_voice(&egui::Context::default());
        assert!(app.current_composer().input.is_empty());
        assert!(!app.conv.voice_ui.transcribing);
    }

    #[test]
    fn new_chat_and_switch_preserve_each_draft_and_disconnect_results() {
        let (mut app, commands) = test_app();
        app.toggle_dictation();
        let tx = segment(&commands);
        live(&mut app, &tx, "first");
        app.new_chat();
        assert!(app.current_composer().input.is_empty());
        assert!(matches!(commands.try_recv(), Ok(VoiceCmd::Cancel)));
        assert!(tx.send(VoiceMsg::LiveTranscript("old".into())).is_err());
        app.toggle_dictation();
        let tx = segment(&commands);
        live(&mut app, &tx, "second");
        app.toggle_dictation();
        app.select_session_in_workspace(app.conv.active_workspace, 1);
        assert!(
            tx.send(VoiceMsg::TranscriptionDone(Ok("late".into())))
                .is_err()
        );
        assert_eq!(app.current_composer().input, "first");
        assert_eq!(
            app.composer(app.session_key(app.conv.active_workspace, 0))
                .input,
            "second"
        );
    }

    #[test]
    #[ignore = "renders the actual composer controls with simulated microphone input"]
    fn render_dictation_controls() {
        use egui_kittest::kittest::Queryable;
        let dir = std::path::PathBuf::from(std::env::var("OXI_VOICE_PREVIEW").unwrap());
        for (theme, width) in [
            ("dark", 720.0),
            ("dark", 320.0),
            ("light", 480.0),
            ("light", 180.0),
        ] {
            let (mut app, commands) = test_app();
            app.toggle_dictation();
            let tx = segment(&commands);
            live(&mut app, &tx, "Test");
            let samples = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            app.conv.voice_ui.meter = Some(crate::voice_engine::InputMeter::simulated(&samples));
            let mut initialized = false;
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(width + 24.0, 60.0))
                .with_step_dt(0.05)
                .wgpu()
                .build_ui_state(
                    |ui, app: &mut OxiApp| {
                        if !initialized {
                            apply_theme(ui.ctx(), theme);
                            initialized = true;
                            return;
                        }
                        ui.set_width(width);
                        app.render_controls_row(ui, app.active_session_key(), false);
                    },
                    app,
                );
            harness.run_steps(4);
            // 50 ms blocks of synthetic input, with a pause between phrases.
            let animated = width == 720.0;
            for frame in 0..if animated { 70 } else { 7 } {
                let gain = if (25..38).contains(&frame) || frame >= 61 {
                    0.0
                } else {
                    [0.006, 0.05, 0.15, 0.02, 0.08, 0.01, 0.003][frame % 7]
                };
                samples.lock().unwrap().extend([gain; 800]);
                harness.step();
                if animated {
                    harness
                        .render()
                        .unwrap()
                        .save(dir.join(format!("frame-{frame:02}.png")))
                        .unwrap();
                }
            }
            if width >= 320.0 {
                let levels = &harness.state().conv.voice_ui.levels;
                assert_eq!(levels.iter().all(|&x| x == 0.0), animated);
            }
            let stop = harness.get_by_label("Listening · Stop recording").rect();
            let send = harness.get_by_label("Send message").rect();
            assert!(stop.right() < send.left() && send.right() <= width + 24.0);
            harness
                .render()
                .unwrap()
                .save(dir.join(format!("voice-{theme}-{width}.png")))
                .unwrap();
        }
    }

    #[test]
    fn cursor_follows_the_end_but_leaves_corrections_alone() {
        let ctx = egui::Context::default();
        let id = Id::new("composer_input");
        let mut input = "fără".to_string();
        for (start, text, expected) in [(4, "fără șir", 8), (2, "fără șir lung", 2)] {
            let mut state = egui::text_edit::TextEditState::default();
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(start))));
            state.store(&ctx, id);
            replace_transcript(&ctx, id, &mut input, text);
            let state = TextEdit::load_state(&ctx, id).unwrap();
            assert_eq!(state.cursor.char_range().unwrap().primary.index.0, expected);
        }
    }

    #[test]
    fn joins_with_one_space() {
        assert_eq!(join_dictation("", "hi"), "hi");
        assert_eq!(join_dictation("a", "hi"), "a hi");
        assert_eq!(join_dictation("a\n", "hi"), "a\nhi");
        assert_eq!(join_dictation("a", ""), "a");
    }

    #[test]
    fn codex_dictation_starts_without_whisper_and_appends_final_text() {
        let (mut app, commands) = test_app();
        app.conv.settings.dictation.backend = crate::settings::DictationBackend::Codex;
        app.conv.settings.dictation.model_id = None;
        app.current_composer_mut().input = "prefix".into();
        app.toggle_dictation();
        assert!(app.conv.voice_ui.recording);
        assert!(app.conv.voice_ui.live_base.is_none());
        let VoiceCmd::StartRecording {
            backend: crate::settings::DictationBackend::Codex,
            result_tx,
            ..
        } = commands.try_recv().unwrap()
        else {
            panic!("expected Codex recording")
        };
        result_tx
            .send(VoiceMsg::RecordingStarted(Ok(Default::default())))
            .unwrap();
        app.drain_voice(&egui::Context::default());
        app.toggle_dictation();
        assert!(matches!(
            commands.try_recv(),
            Ok(VoiceCmd::StopAndTranscribe { .. })
        ));
        result_tx
            .send(VoiceMsg::TranscriptionDone(Ok("din Codex.".into())))
            .unwrap();
        app.drain_voice(&egui::Context::default());
        assert_eq!(app.current_composer().input, "prefix din Codex.");
        assert!(!app.conv.voice_ui.transcribing);
    }
}
