//! Voice dictation and context-usage estimates.

use super::*;

impl OxiApp {
    /// Round mic button: idle → click starts recording (lazy-loads the whisper model on
    /// first use if needed); recording → click stops and transcribes into `conv.composer.input`.
    ///
    /// While `transcribing` (mic just turned off, waiting on model load + inference — can
    /// take a few seconds on first use) the button shows three pulsing dots instead of the
    /// mic glyph so it's clear the app is still working, not stuck.
    pub(super) fn render_mic_button(&mut self, ui: &mut Ui) {
        let recording = self.conv.voice_ui.recording;
        let transcribing = self.conv.voice_ui.transcribing;
        let rounding = CornerRadius::same((MIC_DIAM * 0.5) as u8);

        if transcribing {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(MIC_DIAM, MIC_DIAM), Sense::hover());
            ui.painter().rect_filled(rect, rounding, c_bg_elevated_2());
            ui.painter().rect_stroke(
                rect,
                rounding,
                Stroke::new(1.0, c_border_subtle()),
                egui::StrokeKind::Middle,
            );
            let time = ui.input(|i| i.time);
            crate::theme::paint_three_dots(ui.painter(), rect.center(), time, c_text_faint(), 1.6);
            response.on_hover_text("Transcribing…");
            return;
        }

        let (fill, stroke, glyph, hover) = if recording {
            (c_danger(), c_danger(), c_on_accent(), "Stop recording")
        } else {
            (c_bg_input(), c_border_subtle(), c_text_muted(), "Dictate")
        };
        let hover = self
            .conv
            .voice_ui
            .error
            .as_ref()
            .map(|err| format!("Dictation: {err}"))
            .unwrap_or_else(|| hover.to_string());
        let mic = crate::ui::chrome::icon_button_core_with_hover(
            ui,
            ICON_MIC,
            egui::vec2(MIC_DIAM, MIC_DIAM),
            14.0,
            false,
            !recording,
            &crate::ui::chrome::IconButtonLook {
                fill,
                hover_fill: c_row_hover(),
                stroke,
                hover_stroke: c_border(),
                rounding,
                glyph,
            },
        )
        .on_hover_text(hover);
        if mic.clicked() {
            self.toggle_dictation();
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
        let claude = self.conv.settings.dictation.backend == DictationBackend::Claude;
        let local = self.active_local_voice_model();
        if !claude && local.is_none() && !self.conv.voice_ui.recording {
            self.open_settings_page();
            self.conv.settings_page.tab = crate::app::state::SettingsTab::Voice;
            return;
        }
        let language = self.conv.settings.dictation.language.clone();
        if self.conv.voice_ui.recording {
            self.conv.voice_ui.recording = false;
            self.conv.voice_ui.transcribing = true;
            self.voice.stop_and_transcribe(local, language);
        } else {
            self.conv.voice_ui.error = None;
            self.conv.voice_ui.recording = true;
            self.conv.voice_ui.live_text.clear();
            self.conv.voice_ui.live_base = claude.then(|| self.conv.composer.input.clone());
            self.voice.start_recording(claude.then_some(language));
        }
    }

    /// The composer text with Claude's live transcript after the pre-recording draft, while a
    /// Claude dictation is in progress.
    pub(crate) fn live_dictation_text(&self) -> Option<String> {
        let base = self.conv.voice_ui.live_base.as_ref()?;
        Some(join_dictation(base, &self.conv.voice_ui.live_text))
    }

    /// Drain results from the background voice engine (see [`crate::voice_engine`]),
    /// called once per frame from the main update loop.
    pub(crate) fn drain_voice(&mut self, ctx: &egui::Context) {
        use crate::voice_engine::VoiceMsg;
        loop {
            match self.conv.voice_rx.try_recv() {
                Ok(VoiceMsg::RecordingStarted(Ok(()))) => {
                    ctx.request_repaint();
                }
                Ok(VoiceMsg::RecordingStarted(Err(e))) => {
                    self.conv.voice_ui.recording = false;
                    self.conv.voice_ui.live_base = None;
                    self.conv.voice_ui.error = Some(e);
                    ctx.request_repaint();
                }
                Ok(VoiceMsg::ModelLoading) => {
                    ctx.request_repaint();
                }
                Ok(VoiceMsg::LiveTranscript(text)) => {
                    self.conv.voice_ui.live_text = text;
                    if let Some(live) = self.live_dictation_text() {
                        self.conv.composer.input = live;
                        self.conv.composer.focus_next_frame = true;
                    }
                    ctx.request_repaint();
                }
                Ok(VoiceMsg::StreamFailed(e)) => {
                    if self.conv.voice_ui.recording {
                        if self.active_voice_model_path().is_some() {
                            // Keep recording: the engine transcribes with Whisper on stop.
                            self.conv.voice_ui.error =
                                Some(format!("{e} Using the local Whisper model instead."));
                        } else {
                            self.conv.voice_ui.recording = false;
                            self.conv.voice_ui.hold_space_active = false;
                            self.conv.voice_ui.live_base = None;
                            self.conv.voice_ui.error = Some(e.clone());
                            self.voice.cancel();
                            crate::ui::chrome::show_toast(ctx, format!("Dictation: {e}"));
                        }
                    }
                    ctx.request_repaint();
                }
                Ok(VoiceMsg::TranscriptionDone(result)) => {
                    self.conv.voice_ui.transcribing = false;
                    self.conv.voice_ui.recording = false;
                    let live_base = self.conv.voice_ui.live_base.take();
                    self.conv.voice_ui.live_text.clear();
                    match result {
                        Ok(text) if !text.trim().is_empty() => {
                            let text = text.trim();
                            // Claude: the final transcript replaces the live one after the
                            // draft; Whisper: append to whatever the composer holds now.
                            let base =
                                live_base.unwrap_or_else(|| self.conv.composer.input.clone());
                            self.conv.composer.input = join_dictation(&base, text);
                            self.conv.composer.focus_next_frame = true;
                            self.conv.voice_ui.error = None;
                        }
                        Ok(_) => {
                            if let Some(base) = live_base {
                                self.conv.composer.input = base;
                            }
                        }
                        // On a failure keep whatever live text was shown.
                        Err(e) => {
                            crate::ui::chrome::show_toast(ctx, format!("Dictation: {e}"));
                            self.conv.voice_ui.error = Some(e);
                        }
                    }
                    ctx.request_repaint();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            }
        }
    }

    pub(crate) fn estimated_active_context_chars(&self) -> usize {
        let key = self.active_session_key();
        let current_input = self.conv.composer.input.len()
            + self
                .conv
                .composer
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
    use super::join_dictation;

    #[test]
    fn joins_with_one_space() {
        assert_eq!(join_dictation("", "hi"), "hi");
        assert_eq!(join_dictation("a", "hi"), "a hi");
        assert_eq!(join_dictation("a\n", "hi"), "a\nhi");
        assert_eq!(join_dictation("a", ""), "a");
    }
}
