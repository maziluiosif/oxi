//! Settings → Voice: speech-to-text dictation (see [`crate::voice_engine`],
//! [`crate::voice_models`], [`crate::voice_stream`], [`crate::voice_codex`]). Local Whisper
//! (the default), Claude, or Codex.
//! Unlike the local-LLM HF panel there's a small fixed Whisper model catalog instead of a
//! HuggingFace search UI, since there's one canonical upstream repo.

use eframe::egui::{self, RichText, Ui};

use crate::app::task_runner::spawn_async_task;
use crate::settings::DictationBackend;
use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, ghost_button, ghost_button_icon, ghost_button_icon_enabled, setting_row,
    setting_select, setting_switch, settings_section, settings_section_title, show_toast,
};
use crate::ui::select_menu::SelectOption;
use crate::voice_models::{self, VOICE_MODEL_CATALOG, VoiceModelCatalogEntry, VoiceModelMsg};

use super::super::OxiApp;
use super::layout::active_pill;

const DICTATION_LANGUAGES: &[(&str, &str)] = &[
    ("auto", "Auto-detect"),
    ("en", "English"),
    ("ro", "Rom\u{00e2}n\u{0103}"),
    ("de", "Deutsch"),
    ("fr", "Fran\u{00e7}ais"),
    ("es", "Espa\u{00f1}ol"),
    ("it", "Italiano"),
    ("pt", "Portugu\u{00ea}s"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("ru", "Русский"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh", "中文"),
];

impl OxiApp {
    pub(super) fn render_settings_voice_panel(&mut self, ui: &mut Ui) {
        settings_section_title(
            ui,
            "Voice",
            Some("Dictate into the composer, with Whisper on this machine, Claude, or Codex."),
        );

        settings_section(ui, "Dictation", None, |ui| {
            let backend = self.conv.settings.dictation.backend;
            let enable_help = match backend {
                DictationBackend::Local => {
                    "Shows the mic button in the composer. No model is loaded until you dictate."
                }
                DictationBackend::Claude | DictationBackend::Codex => {
                    "Shows the mic button in the composer. Hold Space in the composer to talk."
                }
            };
            setting_switch(
                ui,
                &mut self.conv.settings.dictation.enabled,
                "Enable dictation",
                Some(enable_help),
            );
            if !self.conv.settings.dictation.enabled {
                return;
            }
            let engine_label = match backend {
                DictationBackend::Local => "Whisper (local)",
                DictationBackend::Claude => "Claude",
                DictationBackend::Codex => "Codex",
            };
            let engine_help = match backend {
                DictationBackend::Local => "Private and offline: speech never leaves this machine.",
                DictationBackend::Claude => {
                    "Live text as you speak, no model download. Uses Claude Code's Claude subscription sign-in on this machine and sends the audio to Anthropic."
                }
                DictationBackend::Codex => {
                    "Transcribes when you stop, no model download. Uses your ChatGPT/Codex sign-in (oxi OAuth or ~/.codex/auth.json) and auto-detects the language."
                }
            };
            if let Some(i) = setting_select(
                ui,
                "dictation_backend",
                "Engine",
                Some(engine_help),
                engine_label,
                || {
                    vec![
                        SelectOption::new("Whisper (local)", backend == DictationBackend::Local)
                            .detail("Offline, on this machine"),
                        SelectOption::new("Claude", backend == DictationBackend::Claude)
                            .detail("Live text, with Claude Code's sign-in"),
                        SelectOption::new("Codex", backend == DictationBackend::Codex)
                            .detail("With your ChatGPT/Codex sign-in"),
                    ]
                },
            ) {
                self.conv.settings.dictation.backend = match i {
                    1 => DictationBackend::Claude,
                    2 => DictationBackend::Codex,
                    _ => DictationBackend::Local,
                };
            }
            let backend = self.conv.settings.dictation.backend;
            if backend != DictationBackend::Codex {
                let cur_lang = self.conv.settings.dictation.language.trim().to_lowercase();
                let cur_code = if cur_lang.is_empty() {
                    "auto"
                } else {
                    cur_lang.as_str()
                };
                let current_label = DICTATION_LANGUAGES
                    .iter()
                    .find(|(code, _)| *code == cur_code)
                    .map(|(_, name)| (*name).to_owned())
                    .unwrap_or_else(|| cur_code.to_owned());
                if let Some(i) = setting_select(
                    ui,
                    "dictation_language",
                    "Language",
                    Some("Auto-detect works across languages; picking yours can improve accuracy."),
                    &current_label,
                    || {
                        DICTATION_LANGUAGES
                            .iter()
                            .map(|(code, name)| {
                                let opt = SelectOption::new(*name, *code == cur_code);
                                if *code == "auto" {
                                    opt
                                } else {
                                    opt.badge(*code)
                                }
                            })
                            .collect()
                    },
                ) && let Some((code, _)) = DICTATION_LANGUAGES.get(i)
                {
                    self.conv.settings.dictation.language = (*code).to_owned();
                }
            }
            if backend != DictationBackend::Local {
                return;
            }
            setting_row(
                ui,
                "Keep model loaded after use",
                Some("Faster next time, but holds the model in memory."),
                |ui| {
                    crate::ui::chrome::toggle(
                        ui,
                        &mut self.conv.settings.dictation.keep_loaded,
                        "",
                    );
                    if self.conv.settings.dictation.keep_loaded {
                        ui.add_space(8.0);
                        if ghost_button(ui, "Unload now", false)
                            .on_hover_text("Free the Whisper model from memory now.")
                            .clicked()
                        {
                            self.voice.unload();
                            show_toast(ui.ctx(), "Whisper model unloaded");
                        }
                    }
                },
            );
        });

        if !self.conv.settings.dictation.enabled {
            return;
        }
        let whisper_help = match self.conv.settings.dictation.backend {
            DictationBackend::Local => "Larger models are more accurate and slower.",
            DictationBackend::Claude => {
                "Optional: used when Claude can't be reached. Larger models are more accurate and slower."
            }
            DictationBackend::Codex => {
                "Optional: used when Codex can't be reached. Larger models are more accurate and slower."
            }
        };
        settings_section(ui, "Whisper model", Some(whisper_help), |ui| {
            for entry in VOICE_MODEL_CATALOG.iter() {
                let downloaded = self
                    .conv
                    .voice_ui
                    .downloaded
                    .iter()
                    .find(|m| m.id == entry.id)
                    .cloned();
                let is_active = self.conv.settings.dictation.model_id.as_deref() == Some(entry.id);
                let downloading = self.conv.voice_ui.downloading_id.as_deref() == Some(entry.id);
                let size = format!("~{} MB", entry.approx_mb);

                setting_row(ui, entry.label, Some(&size), |ui| {
                    if let Some(m) = &downloaded {
                        if ghost_button_icon(ui, ICON_TRASH, "Delete", true).clicked() {
                            self.request_confirm(
                                crate::app::state::ConfirmAction::DeleteVoiceModel {
                                    id: m.id.clone(),
                                },
                            );
                        }
                        if is_active {
                            active_pill(ui, "Active");
                        } else if ghost_button(ui, "Make active", false).clicked() {
                            self.conv.settings.dictation.model_id = Some(m.id.clone());
                        }
                    } else if downloading {
                        let (frac, text) = match self.conv.voice_ui.download_progress {
                            Some((done, Some(total))) if total > 0 => (
                                Some((done as f32 / total as f32).clamp(0.0, 1.0)),
                                format!(
                                    "{:.0}% ({}/{})",
                                    done as f64 * 100.0 / total as f64,
                                    fmt_bytes(done),
                                    fmt_bytes(total)
                                ),
                            ),
                            Some((done, _)) => (None, fmt_bytes(done)),
                            None => (None, "Starting\u{2026}".to_string()),
                        };
                        ui.label(RichText::new(text).size(FS_TINY).color(c_text_muted()));
                        if let Some(frac) = frac {
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_width(90.0)
                                    .desired_height(6.0),
                            );
                        } else {
                            small_spinner(ui);
                        }
                    } else if ghost_button_icon_enabled(
                        ui,
                        ICON_DOWNLOAD,
                        "Download",
                        false,
                        self.conv.voice_ui.downloading_id.is_none(),
                    )
                    .clicked()
                    {
                        self.spawn_voice_download(ui.ctx(), entry);
                    }
                });
            }

            if let Some(e) = self.conv.voice_ui.download_error.clone() {
                ui.add_space(6.0);
                alert_banner(ui, &e, true);
            }
            if let Some(e) = self.conv.voice_ui.error.clone() {
                ui.add_space(8.0);
                alert_banner(ui, &format!("Dictation error: {e}"), true);
            }
        });
    }

    fn spawn_voice_download(
        &mut self,
        ctx: &egui::Context,
        entry: &'static VoiceModelCatalogEntry,
    ) {
        self.conv.voice_ui.downloading_id = Some(entry.id.to_string());
        self.conv.voice_ui.download_progress = None;
        self.conv.voice_ui.download_error = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.conv.voice_model_rx = Some(rx);
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        let work_ctx = ctx.clone();
        spawn_async_task(
            move |err| {
                let _ = err_tx.send(VoiceModelMsg::DownloadDone(Err(err)));
                err_ctx.request_repaint();
            },
            move |rt| {
                let client = crate::runtime::http_client();
                let r = rt.block_on(voice_models::download_model(&client, entry, tx.clone()));
                let _ = tx.send(VoiceModelMsg::DownloadDone(r));
                work_ctx.request_repaint();
            },
        );
    }

    /// Drain in-flight voice-model download progress, called once per frame.
    pub(crate) fn drain_voice_models(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.conv.voice_model_rx.take() else {
            return;
        };
        let mut keep = true;
        loop {
            match rx.try_recv() {
                Ok(VoiceModelMsg::DownloadProgress {
                    id,
                    downloaded,
                    total,
                }) => {
                    self.conv.voice_ui.downloading_id = Some(id);
                    self.conv.voice_ui.download_progress = Some((downloaded, total));
                    ctx.request_repaint();
                }
                Ok(VoiceModelMsg::DownloadDone(r)) => {
                    self.conv.voice_ui.downloading_id = None;
                    match r {
                        Ok(m) => {
                            self.conv.voice_ui.downloaded = voice_models::load_manifest().models;
                            if self.conv.settings.dictation.model_id.is_none() {
                                self.conv.settings.dictation.model_id = Some(m.id);
                            }
                        }
                        Err(e) => self.conv.voice_ui.download_error = Some(e),
                    }
                    ctx.request_repaint();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    keep = false;
                    break;
                }
            }
        }
        if keep {
            self.conv.voice_model_rx = Some(rx);
        }
    }
}
