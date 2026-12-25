//! `/image <prompt>` in the composer: oxi generates the image itself (no agent turn) and the
//! reply shows it inline, so it renders, opens in the image viewer on click and is saved with
//! the chat like any other answer.
//!
//! With `auto_pause_llm`, a CLI or remote-CLI run first stops oxi's own `llama-server` (local or
//! Remote HF on the same host) so the LLM and the diffusion model are never in RAM together,
//! and starts it again afterwards. HTTP endpoints (the AI gateway) swap models themselves.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;

use super::OxiApp;
use super::state::SessionKey;
use super::task_runner::spawn_async_task;
use crate::image_gen::{ImageGenContext, ImageGenOutput, ImageGenRequest};
use crate::local_models::{DownloadedModel, LocalModelMsg};
use crate::model::{AssistantBlock, ChatMessage, MsgRole};
use crate::settings::{LlmProviderKind, SshConfig};

/// `/image` arguments: the prompt plus optional inline flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ImageCommandArgs {
    pub prompt: String,
    pub size: Option<String>,
    pub steps: Option<u32>,
    pub seed: Option<u64>,
    pub model: Option<String>,
}

/// Pull `--size 768x768`, `--steps 4`, `--seed 123`, `--model id` (also `--flag=value`) out of
/// the text; everything else is the prompt. A flag with a missing or unparsable value stays in
/// the prompt, so nothing typed is silently lost.
pub(crate) fn parse_image_args(text: &str) -> ImageCommandArgs {
    let mut args = ImageCommandArgs::default();
    let mut prompt: Vec<&str> = Vec::new();
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let (flag, inline) = match word.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v)),
            _ => (word, None),
        };
        let known = matches!(flag, "--size" | "--steps" | "--seed" | "--model");
        if !known {
            prompt.push(word);
            continue;
        }
        let value = match inline {
            Some(v) => Some(v),
            None => words.next_if(|w| !w.starts_with("--")),
        };
        let Some(value) = value.filter(|v| !v.is_empty()) else {
            prompt.push(word);
            continue;
        };
        let ok = match flag {
            "--size" => crate::settings::parse_size(value)
                .map(|(w, h)| args.size = Some(format!("{w}x{h}")))
                .is_some(),
            "--steps" => value.parse().map(|n| args.steps = Some(n)).is_ok(),
            "--seed" => value.parse().map(|n| args.seed = Some(n)).is_ok(),
            _ => {
                args.model = Some(value.to_string());
                true
            }
        };
        if !ok {
            prompt.push(word);
            if inline.is_none() {
                prompt.push(value);
            }
        }
    }
    args.prompt = prompt.join(" ");
    args
}

const USAGE: &str =
    "Usage: /image <prompt> [--size 1024x1024] [--steps 4] [--seed 123] [--model id]";

/// oxi's own `llama-server` paused for a generation, to start again afterwards.
#[derive(Debug, Clone)]
enum PausedLlm {
    /// The local runtime was stopped; restart this downloaded model.
    Local(String),
    /// Remote HF was stopped over SSH; the job restarts it and reports on `local_model_rxs`.
    Remote,
}

/// Plan for pausing Remote HF from the background task.
struct RemotePause {
    cfg: SshConfig,
    password: String,
    model: DownloadedModel,
    context: usize,
    gpu_layers: i32,
}

/// A running `/image` generation.
pub(crate) struct ImageJob {
    /// The chat's stable id (`OxiApp::acp_session_key`) and its key when it started.
    chat: String,
    key: SessionKey,
    /// Index of the reply in the chat, so concurrent jobs each fill their own.
    message_idx: usize,
    prompt: String,
    workspace: Option<PathBuf>,
    paused: Option<PausedLlm>,
    rx: Receiver<Result<ImageGenOutput, String>>,
}

#[derive(Default)]
pub(crate) struct ImageGenUiState {
    pub jobs: Vec<ImageJob>,
}

/// The assistant reply for a finished image.
pub(crate) fn image_answer(
    prompt: &str,
    out: &ImageGenOutput,
    workspace: Option<&std::path::Path>,
) -> String {
    let mut text = format!(
        "{}\n\nGenerated with `{}` \u{00b7} `{}` \u{00b7} `{}s` \u{00b7} `{}`",
        out.markdown_image(prompt),
        out.model,
        out.size,
        out.elapsed_secs(),
        crate::image_gen::display_path(&out.path, workspace),
    );
    if let Some(revised) = out
        .revised_prompt
        .as_deref()
        .filter(|r| r.trim() != prompt.trim())
    {
        text.push_str(&format!("\n\n*Revised prompt:* {revised}"));
    }
    text
}

impl OxiApp {
    /// Handle `/image` typed into `key`'s chat. Returns once the job is started (or refused).
    pub(crate) fn start_image_command(&mut self, ctx: &egui::Context, key: SessionKey, text: &str) {
        let raw = super::compaction::parse_slash_command(text);
        let Some(super::compaction::SlashCommand::Image(arg)) = raw else {
            return;
        };
        let clear_input = |app: &mut OxiApp| {
            app.push_input_history(text);
            app.current_composer_mut().history_index = None;
            app.current_composer_mut().history_draft.clear();
            app.current_composer_mut().input.clear();
        };
        if !self.conv.settings.image_gen.enabled {
            clear_input(self);
            self.notify_composer(
                "Image generation is off. Turn it on in Settings \u{2192} Image generation.",
            );
            self.open_settings_page();
            self.conv.settings_page.tab = super::state::SettingsTab::ImageGen;
            return;
        }
        let Some(arg) = arg else {
            self.notify_composer(USAGE);
            self.current_composer_mut().input = "/image ".to_string();
            return;
        };
        let args = parse_image_args(&arg);
        if args.prompt.trim().is_empty() {
            self.notify_composer(USAGE);
            return;
        }
        if self.is_remote_key(key) {
            self.notify_composer(
                "/image runs on this machine, so it isn't available in a remote workspace.",
            );
            return;
        }
        clear_input(self);

        let root = self.conv.workspaces[key.workspace_idx].root_path.clone();
        let workspace = Some(PathBuf::from(&root)).filter(|p| p.is_dir());
        if self.session_by_key(key).messages.is_empty()
            && self.session_by_key(key).session_file.is_none()
        {
            self.session_mut_by_key(key).title = crate::model::make_session_title(&args.prompt);
        }
        self.materialize_prompt(key, text.trim(), &[]);
        self.transcript_mut(key).scroll_to_bottom_once = true;

        let settings = self.conv.settings.image_gen.clone();
        let provider = self.ensure_session_config(key).provider;
        let active = self.conv.settings.provider(provider).clone();
        let ctx_snapshot = ImageGenContext::new(
            settings.clone(),
            Some(active.clone()),
            Some(self.tunnels.clone()),
        );
        let target = crate::image_gen::resolve_target(&settings, Some(&active));

        // Pause oxi's own llama-server for CLI runs, which load the model into this RAM.
        let mut paused = None;
        let mut remote_pause = None;
        let mut status = format!(
            "Generating image with `{}`\u{2026}",
            args.model.as_deref().unwrap_or(settings.effective_model())
        );
        if settings.auto_pause_llm {
            match target {
                Ok(crate::image_gen::ResolvedTarget::LocalCli) => {
                    if let Some(id) = self
                        .conv
                        .local_runtime
                        .as_ref()
                        .map(|rt| rt.model_id.clone())
                    {
                        self.stop_local_model();
                        paused = Some(PausedLlm::Local(id.clone()));
                        status.push_str(&format!(
                            "\n\n*Paused local llama-server ({id}) to free memory; it restarts afterwards.*"
                        ));
                    }
                }
                Ok(crate::image_gen::ResolvedTarget::RemoteCli) => {
                    if let Some(plan) = self.remote_pause_plan(&settings.ssh) {
                        status.push_str(&format!(
                            "\n\n*Pausing remote llama-server ({}) to free memory; it restarts afterwards.*",
                            plan.model.id
                        ));
                        paused = Some(PausedLlm::Remote);
                        remote_pause = Some(plan);
                    }
                }
                _ => {}
            }
        }
        if let Some(m) = self.last_assistant_mut(key) {
            m.blocks = vec![AssistantBlock::Answer(status)];
        }
        if let Err(e) =
            crate::session_store::save_session_messages(&root, self.session_mut_by_key(key))
        {
            self.run_state_mut(key).stream_error = Some(format!("Save session: {e}"));
        } else if key == self.active_session_key() {
            self.persist_active_session_selection();
        }

        let req = ImageGenRequest {
            prompt: args.prompt.clone(),
            model: args.model,
            size: args.size,
            steps: args.steps,
            seed: args.seed,
            output_path: None,
        };
        let (tx, rx) = channel();
        let restart_rx = remote_pause.as_ref().map(|_| {
            let (rtx, rrx) = channel();
            self.conv.local_model_rxs.push(rrx);
            rtx
        });
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        let work_ctx = ctx.clone();
        let job_workspace = workspace.clone();
        spawn_async_task(
            move |e| {
                let _ = err_tx.send(Err(e));
                err_ctx.request_repaint();
            },
            move |rt| {
                let result = rt.block_on(async {
                    if let Some(plan) = &remote_pause
                        && let Err(e) =
                            crate::local_models_remote::stop_model(&plan.cfg, &plan.password).await
                    {
                        log::warn!("image_gen: could not pause Remote HF: {e}");
                    }
                    let result = crate::image_gen::generate_image(
                        &ctx_snapshot,
                        &req,
                        job_workspace.as_deref(),
                    )
                    .await;
                    if let (Some(plan), Some(restart)) = (remote_pause, restart_rx) {
                        let r = crate::local_models_remote::start_model(
                            &plan.cfg,
                            &plan.password,
                            &plan.model.path,
                            &plan.model.repo,
                            &plan.model.filename,
                            plan.context,
                            plan.gpu_layers,
                        )
                        .await;
                        let _ = restart.send(LocalModelMsg::RemoteStartDone {
                            model: plan.model,
                            result: r,
                        });
                    }
                    result
                });
                let _ = tx.send(result);
                work_ctx.request_repaint();
            },
        );
        let chat = self.acp_session_key(key);
        let message_idx = self.session_by_key(key).messages.len().saturating_sub(1);
        self.conv.image_gen.jobs.push(ImageJob {
            chat,
            key,
            message_idx,
            prompt: args.prompt,
            workspace,
            paused,
            rx,
        });
    }

    /// Remote HF runs a model on the image host: what to stop and start again.
    fn remote_pause_plan(&self, image_ssh: &SshConfig) -> Option<RemotePause> {
        let running = self.conv.local_models.remote_running_model_id.clone()?;
        let cfg = self
            .conv
            .settings
            .provider(LlmProviderKind::RemoteHf)
            .ssh_config()?
            .clone();
        let same_host = cfg.host.trim().eq_ignore_ascii_case(image_ssh.host.trim())
            && cfg.port == image_ssh.port;
        if !same_host {
            return None;
        }
        let model = self
            .conv
            .local_models
            .remote_downloaded
            .iter()
            .find(|m| m.id == running)?
            .clone();
        Some(RemotePause {
            cfg,
            password: crate::local_models_remote::password_for_remotehf(),
            model,
            context: self.conv.local_models.context_size,
            gpu_layers: self.conv.local_models.gpu_layers,
        })
    }

    /// Finish `/image` jobs whose result arrived: fill in the reply, save the chat, restart a
    /// paused local llama-server.
    pub(crate) fn drain_image_jobs(&mut self, ctx: &egui::Context) {
        if self.conv.image_gen.jobs.is_empty() {
            return;
        }
        let jobs = std::mem::take(&mut self.conv.image_gen.jobs);
        for job in jobs {
            let result = match job.rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => {
                    self.conv.image_gen.jobs.push(job);
                    continue;
                }
                Err(TryRecvError::Disconnected) => {
                    Err("The image generation task stopped unexpectedly.".to_string())
                }
            };
            self.finish_image_job(ctx, job, result);
        }
    }

    fn finish_image_job(
        &mut self,
        ctx: &egui::Context,
        job: ImageJob,
        result: Result<ImageGenOutput, String>,
    ) {
        if let Some(PausedLlm::Local(id)) = &job.paused {
            match self
                .conv
                .local_models
                .downloaded
                .iter()
                .find(|m| &m.id == id)
                .cloned()
            {
                Some(m) => self.start_local_model(ctx, m),
                None => self.notify_composer(format!(
                    "Could not restart {id}: it is no longer downloaded."
                )),
            }
        }
        let answer = match &result {
            Ok(out) => image_answer(&job.prompt, out, job.workspace.as_deref()),
            Err(e) => format!("**Image generation failed.** {e}"),
        };
        // The chat may have moved in the list (or been deleted) while generating.
        let key = self.session_key_for_acp(&job.chat).or_else(|| {
            let valid = self
                .conv
                .workspaces
                .get(job.key.workspace_idx)
                .is_some_and(|w| job.key.session_idx < w.sessions.len());
            valid.then_some(job.key)
        });
        let Some(key) = key else {
            if let Ok(out) = &result {
                crate::ui::chrome::show_toast(
                    ctx,
                    format!("Image saved to {}", out.path.display()),
                );
            }
            return;
        };
        let session = self.session_mut_by_key(key);
        let is_ours = |m: &ChatMessage| m.role == MsgRole::Assistant && is_image_placeholder(m);
        let idx = session
            .messages
            .get(job.message_idx)
            .filter(|m| is_ours(m))
            .map(|_| job.message_idx)
            // The chat changed under it (compaction, rewind, a reload from disk, which also
            // clears `streaming`): take the latest reply still showing the status line.
            .or_else(|| session.messages.iter().rposition(is_ours));
        match idx {
            Some(i) => {
                let m = &mut session.messages[i];
                m.blocks = vec![AssistantBlock::Answer(answer)];
                m.finish_streaming();
            }
            None => {
                let mut m = ChatMessage::streaming_assistant(None);
                m.blocks = vec![AssistantBlock::Answer(answer)];
                m.finish_streaming();
                session.messages.push(m);
            }
        }
        let root = self.conv.workspaces[key.workspace_idx].root_path.clone();
        if let Err(e) =
            crate::session_store::save_session_messages(&root, self.session_mut_by_key(key))
        {
            self.run_state_mut(key).stream_error = Some(format!("Save session: {e}"));
        } else if self.is_daemon_key(key) {
            self.remote_save_session(key);
        }
        self.transcript_mut(key).scroll_to_bottom_once = true;
        if let Err(e) = result {
            log::warn!("image_gen: {e}");
        }
        ctx.request_repaint();
    }
}

/// A reply still showing the `/image` status line.
fn is_image_placeholder(m: &ChatMessage) -> bool {
    matches!(
        m.blocks.first(),
        Some(AssistantBlock::Answer(s)) if s.starts_with("Generating image")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_landing_in_another_chat_leaves_the_chat_on_screen_alone() {
        crate::secrets::use_mock_store();
        let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-image-chat", "d");
        std::fs::create_dir_all(&root).unwrap();
        let mut app = OxiApp::new();
        let sessions = ["Shown", "Drawing"]
            .map(|name| {
                let mut chat = OxiApp::blank_session(name);
                let file = root.join(format!("{name}.jsonl"));
                chat.session_file = Some(file.to_string_lossy().into_owned());
                chat
            })
            .into();
        app.conv.workspaces = vec![crate::app::Workspace {
            root_path: root.to_string_lossy().into_owned(),
            sessions,
            active: 0,
            sidebar_folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            worktree: None,
            added_at: None,
        }];
        app.conv.active_workspace = 0;
        app.conv.no_workspace = false;
        app.flow.sessions.clear();
        let (shown, drawing) = (app.session_key(0, 0), app.session_key(0, 1));
        app.materialize_prompt(drawing, "/image a red fox", &[]);
        // "Drawing" was shown earlier; "Shown" is about to jump to its newest message.
        app.transcript_mut(drawing).scroll_to_bottom_once = false;
        app.transcript_mut(shown).scroll_to_bottom_once = true;

        let (_tx, rx) = std::sync::mpsc::channel();
        let job = ImageJob {
            chat: app.acp_session_key(drawing),
            key: drawing,
            message_idx: 1,
            prompt: "a red fox".into(),
            workspace: None,
            paused: None,
            rx,
        };
        app.finish_image_job(&egui::Context::default(), job, Err("no model".into()));

        assert!(
            app.transcript_mut(shown).scroll_to_bottom_once,
            "still pending"
        );
        assert!(
            app.transcript_mut(drawing).scroll_to_bottom_once,
            "the image shows when Drawing is opened"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn flags_are_pulled_out_of_the_prompt() {
        let a = parse_image_args("a red fox --size 768x768 --steps 8 in snow --seed=123");
        assert_eq!(a.prompt, "a red fox in snow");
        assert_eq!(a.size.as_deref(), Some("768x768"));
        assert_eq!(a.steps, Some(8));
        assert_eq!(a.seed, Some(123));
        assert_eq!(a.model, None);
        let a = parse_image_args("--model z-image-turbo neon city");
        assert_eq!(a.model.as_deref(), Some("z-image-turbo"));
        assert_eq!(a.prompt, "neon city");
    }

    #[test]
    fn bad_or_missing_flag_values_stay_in_the_prompt() {
        let a = parse_image_args("a cat --steps many");
        assert_eq!(a.prompt, "a cat --steps many");
        assert_eq!(a.steps, None);
        let a = parse_image_args("a cat --size");
        assert_eq!(a.prompt, "a cat --size");
        let a = parse_image_args("a cat --size --steps 3");
        assert_eq!(a.prompt, "a cat --size");
        assert_eq!(a.steps, Some(3));
        let a = parse_image_args("a cat --unknown 5");
        assert_eq!(a.prompt, "a cat --unknown 5");
        let a = parse_image_args("x --size 512X512");
        assert_eq!(a.size.as_deref(), Some("512x512"));
    }

    #[test]
    fn answer_embeds_image_and_details() {
        let ws = std::env::temp_dir();
        let path = ws.join(".oxi/generated-images/img-1-fox.png");
        let out = ImageGenOutput {
            file_uri: crate::image_gen::file_uri(&path),
            path,
            model: "flux2-klein-4b".into(),
            size: "1024x1024".into(),
            elapsed_ms: 31_000,
            revised_prompt: None,
            bytes_len: 10,
        };
        let text = image_answer("a red fox", &out, Some(&ws));
        assert!(text.starts_with(&format!("![a red fox]({})\n\n", out.file_uri)));
        assert!(text.contains("Generated with `flux2-klein-4b` \u{b7} `1024x1024` \u{b7} `31.0s`"));
        assert!(text.contains("img-1-fox.png`"));
        assert!(!text.contains("Revised"));
    }

    #[test]
    fn placeholder_detection() {
        let mut m = ChatMessage::streaming_assistant(None);
        assert!(!is_image_placeholder(&m));
        m.blocks = vec![AssistantBlock::Answer("Generating image with `x`…".into())];
        assert!(is_image_placeholder(&m));
    }
}
