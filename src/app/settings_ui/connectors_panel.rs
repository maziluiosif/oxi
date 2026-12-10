//! Settings → Connectors: add MCP servers from a catalog in a couple of clicks.
//!
//! "Your connectors" lists the servers added here (status, sign-in, on/off, remove). "Browse"
//! shows the bundled list by category and, while searching, the official MCP Registry too.
//! Adding one opens a short form: how to run it (hosted or local), the few values it needs,
//! and a name. Hosted servers that want a sign-in send the user to their browser once; oxi
//! keeps the token fresh from then on (`crate::oauth::mcp`, `crate::connectors::bridge`).

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, ScrollArea, Sense,
    Stroke, Ui,
};

use super::super::OxiApp;
use super::layout::{inactive_pill, success_pill};
use crate::connectors::{self, Field, InstallOption, Server, Source};
use crate::oauth::mcp::{self as mcp_oauth, Probe, SignInStep};
use crate::settings::{McpServerConfig, McpTransport};
use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, card_divider_color, field_hint, field_label, ghost_button, ghost_button_icon,
    icon_label_job, mini_button_icon_accent, modal_backdrop, modal_frame, modal_title, pill_tab,
    primary_button_widget, setting_item, settings_password_field, settings_section,
    settings_section_title, settings_text_area, settings_text_field, sidebar_text_field, toggle,
};

const CARD_H: f32 = 126.0;
const CARD_GAP: f32 = 10.0;
const MODAL_W: f32 = 480.0;
/// Quiet time after typing before the registry is searched.
const SEARCH_DEBOUNCE_SECS: f64 = 0.35;
/// Answer key for the optional token of a hosted connector that declares none.
const TOKEN_KEY: &str = "\u{0}token";

#[derive(Default)]
pub(crate) struct ConnectorsState {
    query: String,
    /// Selected category chip; `None` is "All".
    category: Option<&'static str>,
    query_edited_at: f64,
    registry: Option<RegistrySearch>,
    install: Option<InstallForm>,
    /// A "Sign in" started from the list: server name and progress.
    sign_in: Option<(String, Job)>,
    /// Message under "Your connectors" (`true`: an error).
    notice: Option<(String, bool)>,
    /// Servers with a saved sign-in, and when that was read (the token file is not read
    /// every frame).
    signed_in: Option<(f64, Vec<String>)>,
}

impl ConnectorsState {
    fn is_signed_in(&mut self, now: f64, servers: &[McpServerConfig], name: &str) -> bool {
        if self.signed_in.as_ref().is_none_or(|(at, _)| now - at > 2.0) {
            let names = servers
                .iter()
                .filter(|s| s.oauth && mcp_oauth::signed_in(s.name.trim(), s.url.trim()))
                .map(|s| s.name.clone())
                .collect();
            self.signed_in = Some((now, names));
        }
        self.signed_in
            .as_ref()
            .is_some_and(|(_, names)| names.iter().any(|n| n == name))
    }
}

struct RegistrySearch {
    query: String,
    rx: Option<Receiver<Result<Vec<Server>, String>>>,
    result: Option<Result<Vec<Server>, String>>,
}

struct InstallForm {
    server: Server,
    options: Vec<InstallOption>,
    picked: usize,
    name: String,
    answers: BTreeMap<String, String>,
    error: Option<String>,
    job: Option<Job>,
}

/// Background work for one connector: checking a hosted server and signing in.
struct Job {
    rx: Receiver<JobEvent>,
    stage: String,
    browser: Option<String>,
}

enum JobEvent {
    Stage(String),
    Browser(String),
    Done(Result<McpServerConfig, String>),
}

impl InstallForm {
    fn new(server: Server, taken: &[String]) -> Self {
        let options = server.install_options();
        let name = connectors::unique_name(&server.suggested_name(), taken);
        Self {
            server,
            options,
            picked: 0,
            name,
            answers: BTreeMap::new(),
            error: None,
            job: None,
        }
    }

    fn source(&self) -> Option<Source> {
        self.options.get(self.picked).map(|o| o.source)
    }
}

/// Start `work` on a thread; its progress and result arrive through the returned job.
fn spawn_job(
    ctx: &egui::Context,
    stage: &str,
    work: impl FnOnce(&Sender<JobEvent>, &egui::Context) -> Result<McpServerConfig, String>
    + Send
    + 'static,
) -> Job {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let result = work(&tx, &ctx);
        let _ = tx.send(JobEvent::Done(result));
        ctx.request_repaint();
    });
    Job {
        rx,
        stage: stage.to_string(),
        browser: None,
    }
}

/// Check a hosted server and sign in when it asks for it. Local servers and servers with a
/// token pass straight through.
fn connect(
    mut config: McpServerConfig,
    tx: &Sender<JobEvent>,
    ctx: &egui::Context,
) -> Result<McpServerConfig, String> {
    let has_auth = !config.bearer_token.trim().is_empty()
        || config
            .header_pairs()
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
    if config.transport != McpTransport::Http || has_auth {
        return Ok(config);
    }
    crate::runtime::block_on(async {
        match mcp_oauth::probe(&config.url, &config.header_pairs()).await? {
            Probe::Open => Ok(config),
            Probe::NeedsAuth(challenge) => {
                let _ = tx.send(JobEvent::Stage(
                    "Finish signing in in your browser\u{2026}".into(),
                ));
                ctx.request_repaint();
                mcp_oauth::sign_in(&config.name, &config.url, &challenge, |step| {
                    let SignInStep::Browser(url) = step;
                    let _ = tx.send(JobEvent::Browser(url));
                    ctx.request_repaint();
                })
                .await?;
                config.oauth = true;
                Ok(config)
            }
        }
    })?
}

/// Drain a job's events; `Some` once it finished.
fn poll(job: &mut Job) -> Option<Result<McpServerConfig, String>> {
    while let Ok(event) = job.rx.try_recv() {
        match event {
            JobEvent::Stage(stage) => job.stage = stage,
            JobEvent::Browser(url) => job.browser = Some(url),
            JobEvent::Done(result) => return Some(result),
        }
    }
    None
}

impl OxiApp {
    pub(super) fn render_settings_connectors_panel(&mut self, ui: &mut Ui) {
        settings_section_title(
            ui,
            "Connectors",
            Some(
                "Give your agents tools for the apps and services you use, in a couple of clicks.",
            ),
        );
        self.poll_connector_jobs(ui.ctx());
        self.render_your_connectors(ui);
        self.render_browse_connectors(ui);
        self.render_install_modal(ui.ctx());
    }

    fn poll_connector_jobs(&mut self, ctx: &egui::Context) {
        let state = &mut self.conv.settings_page.connectors;
        if let Some(search) = &mut state.registry
            && let Some(rx) = &search.rx
            && let Ok(result) = rx.try_recv()
        {
            search.result = Some(result);
            search.rx = None;
        }
        let mut added = None;
        if let Some(form) = &mut state.install
            && let Some(job) = &mut form.job
            && let Some(result) = poll(job)
        {
            form.job = None;
            match result {
                Ok(config) => added = Some(config),
                Err(e) => form.error = Some(e),
            }
        }
        let mut signed_in = None;
        if let Some((name, job)) = &mut state.sign_in
            && let Some(result) = poll(job)
        {
            let name = name.clone();
            state.sign_in = None;
            match result {
                Ok(config) => signed_in = Some((name, config.oauth)),
                Err(e) => state.notice = Some((e, true)),
            }
        }
        if added.is_some() || signed_in.is_some() {
            self.conv.settings_page.connectors.signed_in = None;
        }
        if let Some(mut config) = added {
            let state = &mut self.conv.settings_page.connectors;
            let title = state
                .install
                .take()
                .map(|f| f.server.display_title())
                .unwrap_or_else(|| config.name.clone());
            let taken: Vec<String> = self
                .conv
                .settings
                .mcp_servers
                .iter()
                .map(|s| s.name.clone())
                .collect();
            config.name = connectors::unique_name(&config.name, &taken);
            self.conv.settings.mcp_servers.push(config);
            self.conv.settings_page.connectors.notice = Some((
                format!("{title} is added. Agents can use it from your next chat."),
                false,
            ));
            self.save_settings_page();
            self.check_connectors(ctx, false);
        }
        if let Some((name, oauth)) = signed_in {
            // The sign-in replaces a token that stopped working.
            if oauth
                && let Some(server) = self
                    .conv
                    .settings
                    .mcp_servers
                    .iter_mut()
                    .find(|s| s.name == name)
            {
                server.oauth = true;
                server.bearer_token.clear();
            }
            let text = if oauth {
                format!("Signed in to {name}.")
            } else {
                format!("{name} answers without a sign-in.")
            };
            self.conv.settings_page.connectors.notice = Some((text, false));
            self.save_settings_page();
            self.check_connectors(ctx, true);
        }
        let state = &self.conv.settings_page.connectors;
        let busy = state.registry.as_ref().is_some_and(|s| s.rx.is_some())
            || state.install.as_ref().is_some_and(|f| f.job.is_some())
            || state.sign_in.is_some();
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// Connect oxi's own agent to the current servers so the list shows live status.
    /// `restart` starts unchanged servers again too (after a sign-in, or when asked).
    fn check_connectors(&self, ctx: &egui::Context, restart: bool) {
        let mcp = self.mcp.clone();
        let servers = self.conv.settings.effective_mcp_servers();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if restart {
                mcp.reconnect_all(&servers);
            } else {
                mcp.sync_servers(&servers);
            }
            ctx.request_repaint();
        });
    }

    fn render_your_connectors(&mut self, ui: &mut Ui) {
        let installed: Vec<usize> = self
            .conv
            .settings
            .mcp_servers
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.catalog_id.is_empty())
            .map(|(i, _)| i)
            .collect();
        if installed.is_empty() && self.conv.settings_page.connectors.notice.is_none() {
            return;
        }
        let statuses = self.mcp.statuses();
        let now = ui.input(|i| i.time);
        let signed_in: Vec<bool> = installed
            .iter()
            .map(|&i| {
                let servers = &self.conv.settings.mcp_servers;
                let name = servers[i].name.clone();
                self.conv
                    .settings_page
                    .connectors
                    .is_signed_in(now, servers, &name)
            })
            .collect();
        let mut remove = None;
        let mut sign_in = None;
        let mut sign_out = None;
        let mut check = false;
        settings_section(
            ui,
            "Your connectors",
            Some("Turn one off to keep its tools away from agents without removing it."),
            |ui| {
                if let Some((text, error)) = &self.conv.settings_page.connectors.notice {
                    setting_item(ui, |ui| alert_banner(ui, text, *error));
                }
                let signing_in = self
                    .conv
                    .settings_page
                    .connectors
                    .sign_in
                    .as_ref()
                    .map(|(name, job)| (name.clone(), job.stage.clone(), job.browser.clone()));
                for (row, i) in installed.iter().copied().enumerate() {
                    let server = &mut self.conv.settings.mcp_servers[i];
                    let status = statuses.iter().find(|s| s.name == server.name);
                    let featured = connectors::featured_by_name(&server.catalog_id);
                    let title = featured.map_or_else(|| server.name.clone(), |f| f.title.clone());
                    let needs_sign_in = server.oauth && !signed_in[row];
                    setting_item(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            avatar(ui, &title, 30.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(strong_rich(&title, FS_SMALL, c_text_strong()));
                                let kind = match server.transport {
                                    McpTransport::Http => "Hosted",
                                    McpTransport::Stdio => "Runs on this computer",
                                };
                                ui.label(
                                    RichText::new(format!("{} \u{00b7} {kind}", server.name))
                                        .size(FS_TINY)
                                        .color(c_text_muted()),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ghost_button(ui, "Remove", true).clicked() {
                                    remove = Some(i);
                                }
                                if server.oauth && !needs_sign_in {
                                    if ghost_button(ui, "Sign out", false).clicked() {
                                        sign_out = Some(i);
                                    }
                                } else if (needs_sign_in
                                    || status.is_some_and(|s| {
                                        s.error.as_deref().is_some_and(is_auth_error)
                                    }))
                                    && server.transport == McpTransport::Http
                                    && signing_in.is_none()
                                    && mini_button_icon_accent(ui, ICON_LOCK_OPEN, "Sign in")
                                        .clicked()
                                {
                                    sign_in = Some(i);
                                }
                                toggle(ui, &mut server.enabled, "");
                                if needs_sign_in {
                                    super::layout::warning_pill(ui, "Signed out");
                                } else {
                                    connector_status_pill(ui, server, status);
                                }
                            });
                        });
                        if let Some((_, stage, browser)) = signing_in
                            .as_ref()
                            .filter(|(name, ..)| *name == server.name)
                        {
                            ui.add_space(6.0);
                            job_progress(ui, stage, browser.as_deref());
                        } else if let Some(err) = status
                            .filter(|s| server.enabled && !s.connected && !s.connecting)
                            .and_then(|s| s.error.as_deref())
                        {
                            ui.add_space(6.0);
                            alert_banner(ui, err, true);
                        }
                    });
                }
                if !installed.is_empty() {
                    setting_item(ui, |ui| {
                        ui.horizontal(|ui| {
                            if ghost_button(ui, "Check connections", false)
                                .on_hover_text("Start each connector and count its tools.")
                                .clicked()
                            {
                                check = true;
                            }
                            ui.label(
                                RichText::new(
                                    "Settings and tokens for each one are in Tools & MCP.",
                                )
                                .size(FS_TINY)
                                .color(c_text_muted()),
                            );
                        });
                    });
                }
            },
        );
        if statuses.iter().any(|s| s.connecting) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        let ctx = ui.ctx().clone();
        if let Some(i) = sign_in {
            let server = self.conv.settings.mcp_servers[i].clone();
            let name = server.name.clone();
            let job = spawn_job(&ctx, "Checking\u{2026}", move |tx, ctx| {
                let mut server = server;
                // A sign-in that was turned down or forgotten: start over.
                server.oauth = false;
                server.bearer_token.clear();
                connect(server, tx, ctx)
            });
            self.conv.settings_page.connectors.sign_in = Some((name, job));
            self.conv.settings_page.connectors.notice = None;
        }
        if sign_out.is_some() || remove.is_some() {
            self.conv.settings_page.connectors.signed_in = None;
        }
        if let Some(i) = sign_out {
            let name = self.conv.settings.mcp_servers[i].name.clone();
            if let Err(e) = crate::runtime::block_on(mcp_oauth::sign_out(&name)).and_then(|r| r) {
                self.conv.settings_page.connectors.notice = Some((e, true));
            }
            self.check_connectors(&ctx, true);
        }
        if let Some(i) = remove {
            let server = self.conv.settings.mcp_servers.remove(i);
            if server.oauth {
                let _ = crate::runtime::block_on(mcp_oauth::sign_out(&server.name));
            }
            self.conv.settings_page.connectors.notice = None;
            self.save_settings_page();
            self.check_connectors(&ctx, false);
        }
        if check {
            self.check_connectors(&ctx, true);
        }
    }

    fn render_browse_connectors(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        let installed: Vec<String> = self
            .conv
            .settings
            .mcp_servers
            .iter()
            .map(|s| s.catalog_id.clone())
            .filter(|id| !id.is_empty())
            .collect();
        let mut open: Option<Server> = None;
        let state = &mut self.conv.settings_page.connectors;
        settings_section(
            ui,
            "Browse",
            Some(
                "Hand-picked connectors first; searching also looks through the official MCP Registry.",
            ),
            |ui| {
                setting_item(ui, |ui| {
                    let response = sidebar_text_field(
                        ui,
                        &mut state.query,
                        "Search connectors (Gmail, Bitwarden, Notion, GitHub, \u{2026})",
                    );
                    if response.changed() {
                        state.query_edited_at = now;
                    }
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                        if pill_tab(ui, "All", state.category.is_none()) {
                            state.category = None;
                        }
                        for category in connectors::CATEGORIES {
                            if pill_tab(ui, category, state.category == Some(*category)) {
                                state.category = Some(category);
                            }
                        }
                    });
                });
                let query = state.query.trim().to_string();
                let featured: Vec<&connectors::Featured> = connectors::featured()
                    .iter()
                    .filter(|f| state.category.is_none_or(|c| f.category == c))
                    .filter(|f| connectors::matches(&f.server, &query))
                    .collect();
                // Search the registry once typing settles.
                if query.is_empty() {
                    state.registry = None;
                } else if state.registry.as_ref().is_none_or(|s| s.query != query) {
                    let wait = SEARCH_DEBOUNCE_SECS - (now - state.query_edited_at);
                    if wait <= 0.0 {
                        let (tx, rx) = channel();
                        let ctx = ui.ctx().clone();
                        let q = query.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(connectors::registry::search(&q));
                            ctx.request_repaint();
                        });
                        state.registry = Some(RegistrySearch {
                            query: query.clone(),
                            rx: Some(rx),
                            result: None,
                        });
                    } else {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_secs_f64(wait + 0.02));
                    }
                }
                let mut cards: Vec<(&Server, bool)> =
                    featured.iter().map(|f| (&f.server, true)).collect();
                let community: Vec<&Server> = match state.registry.as_ref() {
                    Some(RegistrySearch {
                        result: Some(Ok(found)),
                        ..
                    }) if state.category.is_none() => found
                        .iter()
                        .filter(|s| connectors::featured_by_name(&s.name).is_none())
                        .collect(),
                    _ => Vec::new(),
                };
                cards.extend(community.iter().map(|s| (*s, false)));
                setting_item(ui, |ui| {
                    if cards.is_empty() {
                        let text = if query.is_empty() {
                            "Nothing in this category yet."
                        } else {
                            "No connectors match yet."
                        };
                        ui.label(RichText::new(text).size(FS_SMALL).color(c_text_muted()));
                    }
                    if let Some(server) = card_grid(ui, &cards, &installed) {
                        open = Some(server.clone());
                    }
                    match state.registry.as_ref() {
                        Some(RegistrySearch { rx: Some(_), .. }) => {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                spinner(ui, 12.0, c_text_muted());
                                ui.label(
                                    RichText::new("Searching the MCP Registry\u{2026}")
                                        .size(FS_TINY)
                                        .color(c_text_muted()),
                                );
                            });
                        }
                        Some(RegistrySearch {
                            result: Some(Err(e)),
                            ..
                        }) => {
                            ui.add_space(6.0);
                            alert_banner(
                                ui,
                                &format!("Could not search the MCP Registry: {e}"),
                                false,
                            );
                        }
                        _ => {}
                    }
                    if !community.is_empty() {
                        ui.add_space(6.0);
                        field_hint(
                            ui,
                            "Community connectors come from the MCP Registry, which checks who published them but not what they do. Add the ones you trust.",
                        );
                    }
                });
            },
        );
        if let Some(server) = open {
            let taken: Vec<String> = self
                .conv
                .settings
                .mcp_servers
                .iter()
                .map(|s| s.name.clone())
                .collect();
            self.conv.settings_page.connectors.install = Some(InstallForm::new(server, &taken));
        }
    }

    fn render_install_modal(&mut self, ctx: &egui::Context) {
        let Some(form) = self.conv.settings_page.connectors.install.as_mut() else {
            return;
        };
        let mut close = modal_backdrop(ctx, "connector_install_backdrop") && form.job.is_none();
        let mut submit = false;
        let max_h = (ctx.content_rect().height() - 120.0).max(240.0);
        egui::Area::new(egui::Id::new("connector_install"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                modal_frame(ui).show(ui, |ui| {
                    ui.set_width(MODAL_W);
                    let title = form.server.display_title();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        avatar(ui, &title, 36.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            modal_title(ui, &format!("Add {title}"));
                            ui.label(
                                RichText::new(form.server.publisher())
                                    .size(FS_TINY)
                                    .color(c_text_muted()),
                            );
                        });
                    });
                    ui.add_space(8.0);
                    ScrollArea::vertical()
                        .max_height(max_h - 140.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| install_form_body(ui, form));
                    ui.add_space(10.0);
                    if let Some(job) = &form.job {
                        job_progress(ui, &job.stage, job.browser.as_deref());
                        ui.add_space(8.0);
                    } else if let Some(error) = &form.error {
                        alert_banner(ui, error, true);
                        ui.add_space(8.0);
                    }
                    let row = egui::vec2(ui.available_width(), 28.0);
                    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                        let busy = form.job.is_some();
                        let label = if busy {
                            "Adding\u{2026}"
                        } else {
                            "Add connector"
                        };
                        if ui
                            .add_enabled(
                                !busy && !form.options.is_empty(),
                                primary_button_widget(label),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            submit = true;
                        }
                        if ghost_button(ui, "Cancel", false).clicked() {
                            close = true;
                        }
                    });
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if close {
            // A sign-in still waiting in the browser just times out on its own.
            self.conv.settings_page.connectors.install = None;
            return;
        }
        if submit {
            let Some(source) = form.source() else {
                return;
            };
            let mut answers = form.answers.clone();
            let token = answers.remove(TOKEN_KEY).unwrap_or_default();
            match form.server.build(source, &form.name, &answers) {
                Ok(mut config) => {
                    if config.transport == McpTransport::Http && !token.trim().is_empty() {
                        config.bearer_token =
                            token.trim().trim_start_matches("Bearer ").to_string();
                    }
                    if self
                        .conv
                        .settings
                        .mcp_servers
                        .iter()
                        .any(|s| s.name.trim() == config.name)
                    {
                        form.error = Some(format!(
                            "You already have a server named `{}`. Pick another name.",
                            config.name
                        ));
                        return;
                    }
                    form.error = None;
                    form.job = Some(spawn_job(ctx, "Connecting\u{2026}", move |tx, ctx| {
                        connect(config, tx, ctx)
                    }));
                }
                Err(e) => form.error = Some(e),
            }
        }
    }
}

fn install_form_body(ui: &mut Ui, form: &mut InstallForm) {
    if !form.server.description.trim().is_empty() {
        ui.label(
            RichText::new(form.server.description.trim())
                .size(FS_SMALL)
                .color(c_text()),
        );
        ui.add_space(8.0);
    }
    if form.options.is_empty() {
        alert_banner(
            ui,
            "oxi cannot run this connector: it only offers a kind of server oxi does not support yet.",
            true,
        );
        return;
    }
    if form.options.len() > 1 {
        field_label(ui, "How to run it");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for (i, option) in form.options.iter().enumerate() {
                if pill_tab(ui, &option.label, form.picked == i) && form.picked != i {
                    form.picked = i;
                    form.error = None;
                }
            }
        });
    }
    let option = form.options[form.picked].clone();
    ui.add_space(4.0);
    ui.label(
        RichText::new(&option.detail)
            .size(FS_TINY)
            .monospace()
            .color(c_text_muted()),
    );
    if let Some(runtime) = option.runtime {
        field_hint(
            ui,
            "Runs on this computer, with the version shown, whenever an agent needs it.",
        );
        if !connectors::runtime_installed(runtime) {
            ui.add_space(4.0);
            alert_banner(
                ui,
                &format!(
                    "`{runtime}` was not found on this computer. {}",
                    connectors::runtime_hint(runtime)
                ),
                false,
            );
        }
    } else {
        field_hint(
            ui,
            "Hosted by the publisher. If it needs a sign-in, your browser opens once.",
        );
    }

    ui.add_space(8.0);
    field_label(ui, "Name");
    settings_text_field(ui, &mut form.name, "short name");
    field_hint(ui, "Agents see its tools as mcp_<name>_<tool>.");

    let fields = form.server.fields(option.source);
    let (required, optional): (Vec<&Field>, Vec<&Field>) =
        fields.iter().partition(|f| f.required && !f.boolean);
    for field in required {
        field_input(ui, field, &mut form.answers);
    }
    let declares_auth = fields.iter().any(|f| {
        matches!(&f.target, connectors::Target::Header(h) if h.eq_ignore_ascii_case("authorization"))
    });
    let token_field = (option.runtime.is_none() && !declares_auth).then(|| Field {
        key: TOKEN_KEY.to_string(),
        label: "API key or token".into(),
        help: "Only if the publisher gave you one. Leave empty to sign in instead.".into(),
        placeholder: String::new(),
        secret: true,
        required: false,
        boolean: false,
        path: false,
        repeated: false,
        choices: Vec::new(),
        target: connectors::Target::Header("Authorization".into()),
        variable: None,
    });
    let extra = optional.len() + usize::from(token_field.is_some());
    if extra > 0 {
        ui.add_space(6.0);
        let id = ui.id().with(("connector_optional", &form.server.name));
        if crate::ui::chrome::disclosure_row(ui, id, &format!("More options ({extra})"), false) {
            for field in optional {
                field_input(ui, field, &mut form.answers);
            }
            if let Some(field) = &token_field {
                field_input(ui, field, &mut form.answers);
            }
        }
    }
    if let Some(Source::Package(_)) = form.source()
        && let Ok(config) = form.server.build(option.source, &form.name, &form.answers)
    {
        ui.add_space(8.0);
        field_label(ui, "Command");
        let mut line = std::iter::once(config.command.as_str())
            .chain(config.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        if line.len() > 400 {
            line.truncate(400);
            line.push('\u{2026}');
        }
        ui.label(
            RichText::new(line)
                .size(FS_TINY)
                .monospace()
                .color(c_text_muted()),
        );
    }
}

fn field_input(ui: &mut Ui, field: &Field, answers: &mut BTreeMap<String, String>) {
    ui.add_space(6.0);
    let value = answers.entry(field.key.clone()).or_default();
    if field.boolean {
        let mut on = value == "true";
        if toggle(ui, &mut on, field.label.as_str()).changed() {
            *value = if on { "true".into() } else { String::new() };
        }
    } else {
        let label = if field.required {
            format!("{} *", field.label)
        } else {
            field.label.clone()
        };
        field_label(ui, &label);
        if !field.choices.is_empty() && field.choices.len() <= 6 {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for choice in &field.choices {
                    if pill_tab(ui, choice, value == choice) {
                        *value = choice.clone();
                    }
                }
            });
        } else if field.repeated {
            let hint = if field.path {
                "one folder per line"
            } else {
                "one per line"
            };
            settings_text_area(ui, value, hint, 2);
        } else if field.secret && !field.path {
            settings_password_field(ui, value, &field.placeholder);
        } else {
            settings_text_field(ui, value, &field.placeholder);
        }
        if field.path {
            let label_lower = field.label.to_ascii_lowercase();
            let help_lower = field.help.to_ascii_lowercase();
            let wants_folder = field.repeated
                || label_lower.contains("dir")
                || label_lower.contains("folder")
                || help_lower.contains("directory")
                || help_lower.contains("folder");
            let button_label = if wants_folder {
                "Choose folder\u{2026}"
            } else {
                "Choose file\u{2026}"
            };
            if ghost_button_icon(ui, ICON_FOLDER_OPEN, button_label, false).clicked() {
                let picked = if wants_folder {
                    rfd::FileDialog::new().pick_folder()
                } else {
                    rfd::FileDialog::new().pick_file()
                };
                if let Some(path) = picked {
                    let path = path.to_string_lossy().into_owned();
                    if field.repeated && !value.trim().is_empty() {
                        value.push('\n');
                        value.push_str(&path);
                    } else {
                        *value = path;
                    }
                }
            }
        }
    }
    if !field.help.is_empty() {
        let mut help: String = field.help.chars().take(240).collect();
        if help.len() < field.help.len() {
            help.push('\u{2026}');
        }
        field_hint(ui, &help);
    }
}

fn job_progress(ui: &mut Ui, stage: &str, browser: Option<&str>) {
    ui.horizontal(|ui| {
        spinner(ui, 13.0, c_text_muted());
        ui.label(RichText::new(stage).size(FS_SMALL).color(c_text()));
    });
    if let Some(url) = browser {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Browser did not open?")
                    .size(FS_TINY)
                    .color(c_text_muted()),
            );
            ui.hyperlink_to(RichText::new("Open the sign-in page").size(FS_TINY), url);
        });
    }
}

fn is_auth_error(error: &str) -> bool {
    error.contains("signed out") || error.contains("401") || error.contains("403")
}

fn connector_status_pill(
    ui: &mut Ui,
    server: &McpServerConfig,
    status: Option<&crate::agent::mcp::McpServerStatus>,
) {
    if !server.enabled {
        inactive_pill(ui, "Off");
        return;
    }
    match status {
        Some(s) if s.connecting => inactive_pill(ui, "Connecting\u{2026}"),
        Some(s) if s.connected => success_pill(ui, &format!("{} tools", s.tools)),
        Some(s) if s.error.is_some() => super::layout::warning_pill(ui, "Error"),
        _ => inactive_pill(ui, "Not checked"),
    }
}

/// A rounded square with the connector's first letter, tinted from its name.
fn avatar(ui: &mut Ui, title: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let hash = title
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    let hue = (hash % 360) as f32 / 360.0;
    let fill: Color32 = egui::ecolor::Hsva::new(hue, 0.45, 0.62, 1.0).into();
    ui.painter()
        .rect_filled(rect, CornerRadius::same((size * 0.25) as u8), fill);
    let letter = title
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into());
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        letter,
        FontId::proportional(size * 0.48),
        Color32::WHITE,
    );
}

/// Cards in rows of two (one when narrow). Returns the card whose Add was clicked.
fn card_grid<'a>(
    ui: &mut Ui,
    cards: &[(&'a Server, bool)],
    installed: &[String],
) -> Option<&'a Server> {
    let width = ui.available_width();
    let columns = if width >= 520.0 { 2 } else { 1 };
    let card_w = (width - CARD_GAP * (columns as f32 - 1.0)) / columns as f32;
    let mut clicked = None;
    for row in cards.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = CARD_GAP;
            for (server, featured) in row {
                let added = installed.contains(&server.name);
                if connector_card(ui, card_w, server, *featured, added) {
                    clicked = Some(*server);
                }
            }
        });
        ui.add_space(CARD_GAP);
    }
    clicked
}

fn connector_card(ui: &mut Ui, width: f32, server: &Server, featured: bool, added: bool) -> bool {
    let title = server.display_title();
    let options = server.install_options();
    let hosted = options.iter().any(|o| o.runtime.is_none());
    let local = options.iter().any(|o| o.runtime.is_some());
    let response = ui
        .allocate_ui_with_layout(
            egui::vec2(width, CARD_H),
            Layout::top_down(Align::Min),
            |ui| {
                Frame::new()
                    .fill(c_bg_main())
                    .stroke(Stroke::new(1.0, card_divider_color()))
                    .corner_radius(CornerRadius::same(RADIUS_BUTTON))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(width - 24.0);
                        ui.set_height(CARD_H - 24.0);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            avatar(ui, &title, 28.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.add(
                                    egui::Label::new(strong_rich(
                                        &title,
                                        FS_SMALL,
                                        c_text_strong(),
                                    ))
                                    .truncate()
                                    .selectable(false),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(server.publisher())
                                            .size(FS_TINY)
                                            .color(c_text_muted()),
                                    )
                                    .truncate()
                                    .selectable(false),
                                );
                            });
                        });
                        ui.add_space(4.0);
                        let mut job = egui::text::LayoutJob::simple(
                            server.description.trim().replace('\n', " "),
                            FontId::proportional(FS_TINY),
                            c_text_muted(),
                            width - 24.0,
                        );
                        job.wrap.max_rows = 2;
                        job.wrap.break_anywhere = false;
                        job.wrap.overflow_character = Some('\u{2026}');
                        ui.add(egui::Label::new(job).selectable(false));
                        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let mut tags = Vec::new();
                                if featured {
                                    tags.push("Featured");
                                } else {
                                    tags.push("Community");
                                }
                                if hosted {
                                    tags.push("Hosted");
                                }
                                if local {
                                    tags.push("Local");
                                }
                                for tag in tags {
                                    badge(ui, tag);
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if added {
                                        ui.add(
                                            egui::Label::new(icon_label_job(
                                                ICON_CHECK,
                                                "Added",
                                                FS_TINY,
                                                c_success(),
                                            ))
                                            .selectable(false),
                                        );
                                    } else {
                                        ui.add(
                                            egui::Label::new(icon_label_job(
                                                ICON_PLUS,
                                                "Add",
                                                FS_TINY,
                                                c_accent(),
                                            ))
                                            .selectable(false),
                                        );
                                    }
                                });
                            });
                        });
                    })
            },
        )
        .response;
    let response = ui.interact(response.rect, response.id.with("card"), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::same(RADIUS_BUTTON),
            Stroke::new(1.0, c_border()),
            egui::StrokeKind::Inside,
        );
    }
    response.clicked()
}

fn badge(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(c_bg_elevated())
        .stroke(Stroke::new(1.0, c_border_subtle()))
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(FS_MICRO).color(c_text_muted()));
        });
}
