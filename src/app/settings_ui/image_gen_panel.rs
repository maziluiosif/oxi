//! Settings → Image generation: where `/image` and the agent's `generate_image` tool make
//! images (the active server, a direct URL, an SSH host or a local mflux CLI), the defaults
//! they use, and a one-click test that shows the result right here.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, RichText, Ui};

use crate::app::task_runner::spawn_async_task;
use crate::image_gen::{
    ImageGenContext, ImageGenOutput, ImageGenRequest, normalize_openai_base_url,
};
use crate::settings::{
    DEFAULT_IMAGE_GATEWAY_PORT, IMAGE_GEN_CREDENTIAL_KEY, IMAGE_SIZES, IMAGE_STEPS_MAX,
    ImageGenTarget,
};
use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, field_hint, field_label_first, ghost_button, primary_button_widget,
    segmented_control, setting_block, setting_number, setting_row, setting_select, setting_switch,
    settings_password_field, settings_section, settings_section_title, settings_text_field,
};
use crate::ui::select_menu::SelectOption;

use super::super::OxiApp;
use super::connection_helpers::{ProbeTarget, host_chips, ssh_sources};
use super::provider_ssh::{apply_host_suggestion, ssh_fields, ssh_target_label};

const DEFAULT_TEST_PROMPT: &str =
    "A cozy wooden cabin in a snowy forest at dusk, warm light in the windows";
const MODEL_PICKS: [&str; 3] = ["flux2-klein-4b", "z-image-turbo", "gpt-image-1"];

/// Settings-session state of the page. Never persisted.
#[derive(Default)]
pub(crate) struct ImageGenPanelState {
    /// The SSH password, loaded from the keychain on first show.
    ssh_password: Option<String>,
    ssh_testing: bool,
    ssh_result: Option<Result<u16, crate::compute::TunnelError>>,
    ssh_rx: Option<Receiver<Result<u16, crate::compute::TunnelError>>>,
    /// The auto-detected local CLI (`Some(None)`: none found).
    detected_cli: Option<Option<String>>,
    cli_rx: Option<Receiver<Option<String>>>,
    /// What was typed into the Direct URL field (normalized into settings as you type).
    address_draft: Option<String>,
    test_prompt: String,
    test_running: bool,
    test_rx: Option<Receiver<Result<ImageGenOutput, String>>>,
    test_result: Option<Result<ImageGenOutput, String>>,
}

impl OxiApp {
    pub(super) fn render_settings_image_gen_panel(&mut self, ui: &mut Ui) {
        settings_section_title(
            ui,
            "Image generation",
            Some(
                "Type /image <prompt> in a chat, or let the agent call generate_image. Runs on your own hardware or any OpenAI-compatible image API.",
            ),
        );

        settings_section(ui, "Image generation", None, |ui| {
            setting_switch(
                ui,
                &mut self.conv.settings.image_gen.enabled,
                "Enable image generation",
                Some("Adds /image to the composer and the generate_image tool to the agent."),
            );
            let current = self.conv.settings.image_gen.target;
            let mut picked = None;
            setting_block(
                ui,
                "Image source",
                Some(
                    "Where images are generated: the active server (Auto), an OpenAI-compatible URL (Tailscale / LAN / API), a host over SSH, or a local CLI (mflux).",
                ),
                |ui| {
                    let labels = ImageGenTarget::ALL.map(ImageGenTarget::short_label);
                    picked = segmented_control(
                        ui,
                        "image_gen_target",
                        &labels,
                        ImageGenTarget::ALL
                            .iter()
                            .position(|t| *t == current)
                            .unwrap_or(0),
                        None,
                    )
                    .map(|i| ImageGenTarget::ALL[i]);
                },
            );
            if let Some(t) = picked
                && t != current
            {
                self.conv.settings.image_gen.target = t;
                self.conv
                    .settings_page
                    .connection
                    .probes
                    .remove(&ProbeTarget::ImageGen);
            }
            match self.conv.settings.image_gen.target {
                ImageGenTarget::Auto => self.render_image_auto(ui),
                ImageGenTarget::DirectUrl => self.render_image_direct(ui),
                ImageGenTarget::RemoteSsh => self.render_image_ssh(ui),
                ImageGenTarget::LocalCli => self.render_image_cli(ui),
            }
        });

        settings_section(
            ui,
            "Defaults",
            Some("Used by /image and generate_image unless a prompt asks for something else."),
            |ui| self.render_image_defaults(ui),
        );

        if !self.is_remote_settings_scope() {
            settings_section(
                ui,
                "Quick test",
                Some("Generates one image using the settings above."),
                |ui| self.render_image_test(ui),
            );
        }
    }

    fn active_provider_config(&self) -> crate::settings::ProviderConfig {
        self.conv
            .settings
            .provider(self.conv.settings.active_provider)
            .clone()
    }

    fn render_check_server(&mut self, ui: &mut Ui, help: &str) {
        let mut check = false;
        let loading = self
            .conv
            .settings_page
            .connection
            .probes
            .get(&ProbeTarget::ImageGen)
            .is_some_and(|s| s.loading);
        setting_row(ui, "Check server", Some(help), |ui| {
            if ui
                .add_enabled(
                    !loading,
                    crate::ui::chrome::ghost_button_widget("Check server", false),
                )
                .clicked()
            {
                check = true;
            }
        });
        if check {
            self.spawn_image_endpoint_probe(ui.ctx());
        }
        self.render_probe_status(ui, ProbeTarget::ImageGen);
    }

    fn render_image_auto(&mut self, ui: &mut Ui) {
        let active = self.active_provider_config();
        let description =
            crate::image_gen::describe_target(&self.conv.settings.image_gen, Some(&active));
        setting_block(
            ui,
            "Resolved endpoint",
            Some("Follows the active model provider, so a home AI gateway serves chat and images."),
            |ui| {
                ui.label(
                    RichText::new(&description)
                        .size(FS_SMALL)
                        .color(c_text())
                        .monospace(),
                );
            },
        );
        if !crate::image_gen::provider_serves_openai_http(active.provider) {
            setting_block(
                ui,
                "Fallback server address",
                Some(
                    "Used while the active provider has no HTTP server of its own (an ACP agent, a cloud API).",
                ),
                |ui| {
                    settings_text_field(
                        ui,
                        &mut self.conv.settings.image_gen.base_url,
                        "100.121.160.28:8080",
                    );
                },
            );
        }
        self.render_check_server(
            ui,
            "Asks the server for its image models and whether it swaps models in RAM.",
        );
    }

    fn render_image_direct(&mut self, ui: &mut Ui) {
        let hosts = self.host_suggestions(ui.ctx());
        let mut draft = self
            .conv
            .settings_page
            .image_gen
            .address_draft
            .clone()
            .unwrap_or_else(|| self.conv.settings.image_gen.base_url.clone());
        let mut fill: Option<String> = None;
        let mut blurred = false;
        setting_block(
            ui,
            "Server address",
            Some(
                "Any OpenAI-compatible /v1/images/generations server: shorthand like 100.121.160.28:8080 works.",
            ),
            |ui| {
                let resp = settings_text_field(ui, &mut draft, "100.121.160.28:8080");
                if resp.changed() {
                    self.conv.settings.image_gen.base_url =
                        normalize_openai_base_url(&draft, DEFAULT_IMAGE_GATEWAY_PORT);
                }
                blurred = resp.lost_focus();
                let normalized = normalize_openai_base_url(&draft, DEFAULT_IMAGE_GATEWAY_PORT);
                if !normalized.is_empty() && normalized != draft.trim() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("\u{2192} {normalized}"))
                            .size(FS_TINY)
                            .color(c_text_muted())
                            .monospace(),
                    );
                }
                if let Some(h) = host_chips(ui, "Suggestions", &hosts) {
                    fill = Some(format!("http://{}:{DEFAULT_IMAGE_GATEWAY_PORT}/v1", h.host));
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    ui.label(RichText::new("APIs").size(FS_TINY).color(c_text_faint()));
                    if super::layout::tool_chip(ui, "OpenAI API", false)
                        .on_hover_text("https://api.openai.com/v1 (gpt-image-1)")
                        .clicked()
                    {
                        fill = Some("https://api.openai.com/v1".into());
                    }
                });
            },
        );
        if let Some(url) = fill {
            if url.contains("api.openai.com")
                && self.conv.settings.image_gen.model == crate::settings::DEFAULT_IMAGE_MODEL
            {
                self.conv.settings.image_gen.model = "gpt-image-1".into();
            }
            draft = url;
            blurred = true;
        }
        if blurred {
            draft = normalize_openai_base_url(&draft, DEFAULT_IMAGE_GATEWAY_PORT);
            self.conv.settings.image_gen.base_url = draft.clone();
        }
        self.conv.settings_page.image_gen.address_draft = Some(draft);

        if let Some(host) = self.remote_settings_host().map(str::to_string) {
            let name = self.conv.servers.display_name(&host);
            let has_key = self
                .remote_settings_meta()
                .and_then(|m| m["has_image_gen_key"].as_bool())
                .unwrap_or(false);
            let draft_key = format!("{host}:image_gen_api_key");
            let mut draft = self
                .conv
                .settings_page
                .remote_secret_drafts
                .get(&draft_key)
                .cloned()
                .unwrap_or_default();
            let mut do_save = false;
            let mut do_clear = false;
            setting_block(
                ui,
                "API key",
                Some(&format!(
                    "Only if the image endpoint needs one. Stored in {name}'s keychain."
                )),
                |ui| {
                    if has_key {
                        ui.horizontal(|ui| {
                            super::layout::success_pill(ui, &format!("Key saved on {name}"));
                            if ghost_button(ui, "Clear key", true).clicked() {
                                do_clear = true;
                            }
                        });
                        ui.add_space(6.0);
                    }
                    ui.horizontal(|ui| {
                        let resp = settings_password_field(
                            ui,
                            &mut draft,
                            if has_key {
                                "Paste a new key to replace…"
                            } else {
                                "Optional; OPENAI_API_KEY is used for api.openai.com"
                            },
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            do_save = true;
                        }
                        if ui
                            .add_enabled(
                                !draft.trim().is_empty(),
                                primary_button_widget("Save key"),
                            )
                            .clicked()
                        {
                            do_save = true;
                        }
                    });
                },
            );
            if do_clear {
                self.conv
                    .settings_page
                    .remote_secret_drafts
                    .remove(&draft_key);
                self.remote_set_secret(
                    &host,
                    serde_json::json!({"image_gen_api_key": ""}),
                    "image API key",
                );
            } else if do_save && !draft.trim().is_empty() {
                let val = draft.trim().to_string();
                self.conv
                    .settings_page
                    .remote_secret_drafts
                    .remove(&draft_key);
                self.remote_set_secret(
                    &host,
                    serde_json::json!({"image_gen_api_key": val}),
                    "image API key",
                );
            } else {
                self.conv
                    .settings_page
                    .remote_secret_drafts
                    .insert(draft_key, draft);
            }
        } else {
            setting_block(
                ui,
                "API key",
                Some(
                    "Only if the server needs one (the OpenAI API does). Kept in the OS keychain.",
                ),
                |ui| {
                    settings_password_field(
                        ui,
                        &mut self.conv.settings.image_gen.api_key,
                        "Optional; OPENAI_API_KEY is used for api.openai.com",
                    );
                },
            );
        }
        let url = self.conv.settings.image_gen.base_url.clone();
        let mut accept = self
            .conv
            .settings
            .image_gen
            .allows_self_signed_tls_for(&url);
        if setting_switch(
            ui,
            &mut accept,
            "Accept self-signed TLS certificates",
            Some("On by default for LAN and Tailscale addresses, off for public hosts."),
        )
        .changed()
        {
            self.conv.settings.image_gen.allow_self_signed_tls = Some(accept);
        }
        if !self.is_remote_settings_scope() {
            self.render_check_server(ui, "Asks the server for its image models.");
        }
    }

    fn render_image_ssh(&mut self, ui: &mut Ui) {
        let hosts = self.host_suggestions(ui.ctx());
        let sources = ssh_sources(&self.conv.settings, None);
        setting_block(
            ui,
            "SSH host",
            Some(
                "The machine that runs the image model. Without a CLI below, oxi tunnels to its HTTP image server on the remote port.",
            ),
            |ui| {
                let mut copy = None;
                if !sources.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                        ui.label(
                            RichText::new("Copy SSH config from")
                                .size(FS_TINY)
                                .color(c_text_faint()),
                        );
                        for (kind, cfg) in &sources {
                            if super::layout::tool_chip(ui, kind.label(), false)
                                .on_hover_text(ssh_target_label(cfg))
                                .clicked()
                            {
                                copy = Some(cfg.clone());
                            }
                        }
                    });
                }
                let chip = host_chips(ui, "Hosts", &hosts);
                let ssh = &mut self.conv.settings.image_gen.ssh;
                if let Some(src) = copy {
                    ssh.host = src.host;
                    ssh.user = src.user;
                    ssh.port = src.port;
                    ssh.pinned_host_key = src.pinned_host_key;
                }
                if let Some(h) = chip {
                    apply_host_suggestion(ssh, &h);
                }
                ui.add_space(8.0);
                ssh_fields(ui, ssh, true);
            },
        );

        // The password, the test and the check all use this computer's keychain and network:
        // a remote server opens its tunnel with its own SSH keys.
        let remote = self.is_remote_settings_scope();
        if remote {
            let name = self
                .remote_settings_host()
                .map(|h| self.conv.servers.display_name(h))
                .unwrap_or_default();
            field_hint(
                ui,
                &format!(
                    "{name} logs in to this host with its own SSH keys. Set up key access there; passwords are not sent from this computer."
                ),
            );
        }
        let mut password_changed = None;
        if !remote {
            let password = self
                .conv
                .settings_page
                .image_gen
                .ssh_password
                .get_or_insert_with(crate::image_gen::ssh_password);
            setting_block(
                ui,
                "SSH password",
                Some("Optional: SSH keys are tried first. Kept in the OS keychain."),
                |ui| {
                    field_label_first(ui, "Password or key passphrase");
                    if settings_password_field(ui, password, "Optional").changed() {
                        password_changed = Some(password.clone());
                    }
                },
            );
        }
        if let Some(pw) = password_changed {
            let mut creds = crate::compute::load_ssh_credentials();
            if pw.is_empty() {
                creds.clear(IMAGE_GEN_CREDENTIAL_KEY);
            } else {
                creds.set(IMAGE_GEN_CREDENTIAL_KEY, pw);
            }
            if let Err(e) = crate::compute::save_ssh_credentials(&creds) {
                crate::ui::chrome::show_error_toast(ui.ctx(), format!("Save SSH password: {e}"));
            }
        }

        setting_block(
            ui,
            "Remote CLI (optional)",
            Some(
                "Run this command on the host instead of calling its HTTP server, e.g. ~/ai-gateway/.venv/bin/mflux-generate-flux2.",
            ),
            |ui| {
                settings_text_field(
                    ui,
                    &mut self.conv.settings.image_gen.cli_binary,
                    "Empty: use the HTTP image server through the tunnel",
                );
            },
        );
        setting_switch(
            ui,
            &mut self.conv.settings.image_gen.auto_pause_llm,
            "Auto-pause remote llama-server for RAM",
            Some(
                "With a remote CLI: stops oxi's Remote HF model on this host while the image is made, then starts it again.",
            ),
        );

        if remote {
            return;
        }
        let mut test = false;
        let testing = self.conv.settings_page.image_gen.ssh_testing;
        setting_row(
            ui,
            "Test connection",
            Some("Logs in over SSH and opens the tunnel."),
            |ui| {
                if ui
                    .add_enabled(
                        !testing,
                        crate::ui::chrome::ghost_button_widget("Test connection", false),
                    )
                    .clicked()
                {
                    test = true;
                }
            },
        );
        if test {
            self.spawn_image_ssh_test(ui.ctx());
        }
        let state = &self.conv.settings_page.image_gen;
        if state.ssh_testing {
            ui.label(
                RichText::new("Connecting\u{2026}")
                    .size(FS_TINY)
                    .color(c_text_muted()),
            );
        }
        let mut accept_key = None;
        match &state.ssh_result {
            Some(Ok(port)) => {
                ui.label(
                    RichText::new(format!(
                        "{ICON_CHECK} Connected to {} (local tunnel port {port})",
                        ssh_target_label(&self.conv.settings.image_gen.ssh)
                    ))
                    .size(FS_TINY)
                    .color(c_success()),
                );
            }
            Some(Err(crate::compute::TunnelError::HostKeyMismatch { pinned, observed })) => {
                alert_banner(
                    ui,
                    &format!(
                        "Host key changed! Pinned {pinned}, server now presents {observed}. \
                         Accept only if you know the host was rebuilt."
                    ),
                    true,
                );
                if ghost_button(ui, "Accept new key", false).clicked() {
                    accept_key = Some(observed.clone());
                }
            }
            Some(Err(e)) => alert_banner(ui, &e.to_string(), true),
            None => {}
        }
        if let Some(fp) = accept_key {
            self.conv.settings.image_gen.ssh.pinned_host_key = Some(fp);
            self.spawn_image_ssh_test(ui.ctx());
        }
        if self.conv.settings.image_gen.cli_binary.trim().is_empty() {
            self.render_check_server(ui, "Asks the tunnelled server for its image models.");
        }
    }

    fn spawn_image_ssh_test(&mut self, ctx: &egui::Context) {
        let cfg = self.conv.settings.image_gen.ssh.clone();
        let state = &mut self.conv.settings_page.image_gen;
        if state.ssh_testing {
            return;
        }
        if cfg.host.trim().is_empty() {
            state.ssh_result = Some(Err(crate::compute::TunnelError::Other(
                "Enter the SSH host first.".into(),
            )));
            return;
        }
        let password = state.ssh_password.clone().unwrap_or_default();
        state.ssh_testing = true;
        state.ssh_result = None;
        let (tx, rx) = channel();
        state.ssh_rx = Some(rx);
        let tunnels = self.tunnels.clone();
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        let ctx = ctx.clone();
        spawn_async_task(
            move |e| {
                let _ = err_tx.send(Err(crate::compute::TunnelError::Other(e)));
                err_ctx.request_repaint();
            },
            move |rt| {
                let r =
                    rt.block_on(tunnels.ensure_tunnel(IMAGE_GEN_CREDENTIAL_KEY, &cfg, &password));
                let _ = tx.send(r);
                ctx.request_repaint();
            },
        );
    }

    fn render_image_cli(&mut self, ui: &mut Ui) {
        let is_remote = self.is_remote_settings_scope();
        if !is_remote {
            let state = &mut self.conv.settings_page.image_gen;
            if state.detected_cli.is_none() && state.cli_rx.is_none() {
                self.spawn_cli_detect(ui.ctx());
            }
        }
        let detected = (!is_remote)
            .then(|| self.conv.settings_page.image_gen.detected_cli.clone())
            .flatten();
        let hint = match &detected {
            Some(Some(path)) => path.clone(),
            _ => "mflux-generate-flux2 (auto-detected)".to_string(),
        };
        let mut redetect = false;
        setting_block(
            ui,
            "CLI binary",
            Some(
                "Empty finds mflux-generate-flux2, ~/ai-gateway/.venv/bin/mflux-generate-flux2, mflux-generate-z-image-turbo or mflux-generate. Extra arguments may follow the path.",
            ),
            |ui| {
                settings_text_field(ui, &mut self.conv.settings.image_gen.cli_binary, &hint);
                if !is_remote {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        match &detected {
                            None => {
                                ui.label(
                                    RichText::new("Looking for mflux\u{2026}")
                                        .size(FS_TINY)
                                        .color(c_text_muted()),
                                );
                            }
                            Some(Some(path)) => {
                                ui.label(crate::ui::chrome::icon_label_job(
                                    ICON_CHECK,
                                    &format!("Found {path}"),
                                    FS_TINY,
                                    c_success(),
                                ));
                            }
                            Some(None) => {
                                ui.add(
                                    egui::Label::new(crate::ui::chrome::help_text_job(
                                        "mflux not found. Install it with `uv tool install mflux`, or set the path.",
                                        FS_TINY,
                                        c_text_muted(),
                                    ))
                                    .wrap(),
                                );
                            }
                        }
                        if detected.is_some()
                            && crate::ui::chrome::mini_button(ui, "Detect again").clicked()
                        {
                            redetect = true;
                        }
                    });
                }
            },
        );
        if redetect && !is_remote {
            self.conv.settings_page.image_gen.detected_cli = None;
            self.spawn_cli_detect(ui.ctx());
        }
        setting_block(
            ui,
            "Model path or id",
            Some(
                "Passed as --model. Empty uses the CLI's own model (and the model id for plain mflux-generate).",
            ),
            |ui| {
                settings_text_field(
                    ui,
                    &mut self.conv.settings.image_gen.local_model_path,
                    "e.g. ~/models/flux2-klein-4b-4bit",
                );
            },
        );
        setting_switch(
            ui,
            &mut self.conv.settings.image_gen.auto_pause_llm,
            "Auto-pause local llama-server for RAM",
            Some(
                "Stops oxi's Local HF model while the image is made and starts it again afterwards, so both never share memory.",
            ),
        );
    }

    fn spawn_cli_detect(&mut self, ctx: &egui::Context) {
        let settings = crate::settings::ImageGenSettings {
            cli_binary: String::new(),
            ..self.conv.settings.image_gen.clone()
        };
        let (tx, rx) = channel();
        self.conv.settings_page.image_gen.cli_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("oxi-detect-mflux".into())
            .spawn(move || {
                let found = crate::image_gen::find_local_cli(&settings)
                    .map(|c| c.program.display().to_string());
                let _ = tx.send(found);
                ctx.request_repaint();
            })
            .ok();
    }

    fn render_image_defaults(&mut self, ui: &mut Ui) {
        let mut picks: Vec<String> = Vec::new();
        let probes = &self.conv.settings_page.connection.probes;
        for status in probes.values() {
            if let Some(Ok(p)) = &status.result {
                for m in &p.image_models {
                    if !picks.contains(&m.id) {
                        picks.push(m.id.clone());
                    }
                }
            }
        }
        for m in MODEL_PICKS {
            if !picks.iter().any(|p| p == m) {
                picks.push(m.to_string());
            }
        }
        let current_model = self.conv.settings.image_gen.model.clone();
        let mut chosen = None;
        setting_block(
            ui,
            "Model ID",
            Some("The image model the server or CLI should use."),
            |ui| {
                settings_text_field(
                    ui,
                    &mut self.conv.settings.image_gen.model,
                    crate::settings::DEFAULT_IMAGE_MODEL,
                );
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    for p in &picks {
                        if super::layout::tool_chip(ui, p, *p == current_model).clicked() {
                            chosen = Some(p.clone());
                        }
                    }
                });
            },
        );
        if let Some(m) = chosen {
            self.conv.settings.image_gen.model = m;
        }

        let size = self.conv.settings.image_gen.default_size.clone();
        let mut sizes: Vec<String> = IMAGE_SIZES.iter().map(|s| s.to_string()).collect();
        if !sizes.contains(&size) && crate::settings::parse_size(&size).is_some() {
            sizes.push(size.clone());
        }
        if let Some(i) = setting_select(
            ui,
            "image_gen_size",
            "Size",
            Some("Width x height in pixels."),
            &size,
            || {
                sizes
                    .iter()
                    .map(|s| SelectOption::new(s.clone(), *s == size))
                    .collect()
            },
        ) {
            self.conv.settings.image_gen.default_size = sizes[i].clone();
        }
        setting_number(
            ui,
            "Steps",
            Some(
                "Diffusion steps (1\u{2013}50). FLUX.2 Klein and z-image-turbo need about 4; the OpenAI API ignores it.",
            ),
            &mut self.conv.settings.image_gen.default_steps,
            crate::settings::DEFAULT_IMAGE_STEPS,
            1..=IMAGE_STEPS_MAX,
        );
    }

    fn render_image_test(&mut self, ui: &mut Ui) {
        let enabled = self.conv.settings.image_gen.enabled;
        setting_block(ui, "Prompt", None, |ui| {
            settings_text_field(
                ui,
                &mut self.conv.settings_page.image_gen.test_prompt,
                DEFAULT_TEST_PROMPT,
            );
        });
        let running = self.conv.settings_page.image_gen.test_running;
        let mut start = false;
        setting_row(
            ui,
            "Generate test image",
            Some(if running {
                "Generating\u{2026} a server swapping models in RAM can take a minute."
            } else if enabled {
                "Saved under oxi's data folder, not in a project."
            } else {
                "Turn on image generation first."
            }),
            |ui| {
                if ui
                    .add_enabled(
                        enabled && !running,
                        primary_button_widget("Generate test image"),
                    )
                    .clicked()
                {
                    start = true;
                }
            },
        );
        if start {
            self.spawn_image_test(ui.ctx());
        }
        let mut reveal = None;
        match &self.conv.settings_page.image_gen.test_result {
            None => {}
            Some(Err(e)) => {
                ui.add_space(4.0);
                alert_banner(ui, e, true);
            }
            Some(Ok(out)) => {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    // egui's file loader takes a plain path after `file://`.
                    let uri = format!("file://{}", out.path.display());
                    let resp = ui
                        .add(
                            egui::Image::from_uri(uri)
                                .max_size(egui::vec2(160.0, 160.0))
                                .corner_radius(egui::CornerRadius::same(RADIUS_BUTTON))
                                .show_loading_spinner(true)
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::ZoomIn);
                    if resp.clicked()
                        && let Ok(bytes) = std::fs::read(&out.path)
                    {
                        crate::ui::image_viewer::open(ui.ctx(), &bytes);
                    }
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{ICON_CHECK} Generated in {}s",
                                out.elapsed_secs()
                            ))
                            .size(FS_SMALL)
                            .color(c_success()),
                        );
                        ui.label(
                            RichText::new(format!("{} \u{00b7} {}", out.model, out.size))
                                .size(FS_TINY)
                                .color(c_text_muted()),
                        );
                        ui.label(
                            RichText::new(out.path.display().to_string())
                                .size(FS_TINY)
                                .color(c_text_faint())
                                .monospace(),
                        );
                        ui.add_space(4.0);
                        if crate::ui::chrome::mini_button(ui, crate::os_open::reveal_label())
                            .clicked()
                        {
                            reveal = Some(out.path.clone());
                        }
                    });
                });
            }
        }
        if let Some(path) = reveal {
            crate::os_open::reveal_path(&path);
        }
    }

    fn spawn_image_test(&mut self, ctx: &egui::Context) {
        let state = &mut self.conv.settings_page.image_gen;
        let prompt = if state.test_prompt.trim().is_empty() {
            DEFAULT_TEST_PROMPT.to_string()
        } else {
            state.test_prompt.trim().to_string()
        };
        state.test_running = true;
        state.test_result = None;
        let (tx, rx) = channel();
        state.test_rx = Some(rx);
        let image_ctx = ImageGenContext::new(
            self.conv.settings.image_gen.clone(),
            Some(self.active_provider_config()),
            Some(self.tunnels.clone()),
        );
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        let ctx = ctx.clone();
        spawn_async_task(
            move |e| {
                let _ = err_tx.send(Err(e));
                err_ctx.request_repaint();
            },
            move |rt| {
                let req = ImageGenRequest {
                    prompt,
                    ..Default::default()
                };
                let r = rt.block_on(crate::image_gen::generate_image(&image_ctx, &req, None));
                let _ = tx.send(r);
                ctx.request_repaint();
            },
        );
    }

    /// Drain the page's background work (SSH test, CLI detection, test image).
    pub(crate) fn drain_image_panel(&mut self, ctx: &egui::Context) {
        let state = &mut self.conv.settings_page.image_gen;
        let mut changed = false;
        if let Some(rx) = state.ssh_rx.take() {
            match rx.try_recv() {
                Ok(r) => {
                    state.ssh_testing = false;
                    state.ssh_result = Some(r);
                    changed = true;
                }
                Err(TryRecvError::Empty) => state.ssh_rx = Some(rx),
                Err(TryRecvError::Disconnected) => state.ssh_testing = false,
            }
        }
        if let Some(rx) = state.cli_rx.take() {
            match rx.try_recv() {
                Ok(found) => {
                    state.detected_cli = Some(found);
                    changed = true;
                }
                Err(TryRecvError::Empty) => state.cli_rx = Some(rx),
                Err(TryRecvError::Disconnected) => state.detected_cli = Some(None),
            }
        }
        if let Some(rx) = state.test_rx.take() {
            match rx.try_recv() {
                Ok(r) => {
                    state.test_running = false;
                    state.test_result = Some(r);
                    changed = true;
                }
                Err(TryRecvError::Empty) => state.test_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    state.test_running = false;
                    state.test_result = Some(Err("The test stopped unexpectedly.".into()));
                }
            }
        }
        if changed {
            ctx.request_repaint();
        }
    }
}
