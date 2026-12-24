//! Settings → Connectors: install, configure, and manage all MCP servers in one place.
//!
//! "Your connectors" lists every connected server — catalog connectors and custom servers
//! alike — with live status, sign-in, on/off, a simple Configure modal, and remove. "Browse"
//! shows the bundled catalog by category and, while searching, the official MCP Registry too.
//! Hosted connectors that support OAuth sign-in start directly in the browser with no form;
//! Google apps connect through the Composio gateway in one sign-in; local connectors such as
//! Bitwarden guide the user cleanly without exposing environment variables or CLI flags unless
//! they open Advanced settings.

use crate::ui::scrollbar::ScrollAreaExt as _;
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, ScrollArea, Sense,
    Stroke, Ui,
};

use super::super::OxiApp;
use super::layout::{inactive_pill, success_pill};
use crate::connectors::{
    self, BITWARDEN_CATALOG_ID, COMPOSIO_CATALOG_ID, ConnectKind, Field, Gateway, InstallOption,
    Server, Source,
    bitwarden::{self, BitwardenStatus, LoginError},
};
use crate::oauth::mcp::{self as mcp_oauth, McpToken, Probe, SignInStep};
use crate::settings::{DEFAULT_MCP_TIMEOUT_SECS, McpServerConfig, McpTransport};
use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, card_divider_color, field_hint, field_label, ghost_button, ghost_button_icon,
    icon_label_job, mini_button_icon_accent, modal_backdrop, modal_frame, modal_title, pill_tab,
    primary_button_widget, segmented_control, setting_item, setting_switch,
    settings_password_field, settings_section, settings_section_title, settings_text_area,
    settings_text_field, sidebar_text_field, toggle,
};

const CARD_H: f32 = 126.0;
const CARD_GAP: f32 = 10.0;
const MODAL_W: f32 = 480.0;
/// Quiet time after typing before the registry is searched.
const SEARCH_DEBOUNCE_SECS: f64 = 0.35;
/// Answer key for the optional token of a hosted connector that declares none.
const TOKEN_KEY: &str = "\u{0}token";

fn spawn_task<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(work());
        ctx.request_repaint();
    });
    rx
}

fn poll_rx<T>(slot: &mut Option<Receiver<T>>) -> Option<T> {
    let result = slot.as_ref()?.try_recv().ok()?;
    *slot = None;
    Some(result)
}

#[derive(Default)]
pub(crate) struct ConnectorsState {
    query: String,
    /// Selected category chip; `None` is "All".
    category: Option<&'static str>,
    query_edited_at: f64,
    registry: Option<RegistrySearch>,
    install: Option<InstallForm>,
    edit: Option<EditServerForm>,
    /// A "Sign in" started from the list: server name and progress.
    sign_in: Option<(String, Job)>,
    /// Message under "Your connectors" (`true`: an error).
    notice: Option<(String, bool)>,
    /// Servers with a saved sign-in, and when that was read (the token file is not read
    /// every frame).
    signed_in: Option<(f64, Vec<String>)>,
}

impl ConnectorsState {
    pub(crate) fn has_install_modal(&self) -> bool {
        self.install.is_some() || self.edit.is_some()
    }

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

/// Guided local setup state for Bitwarden (`@bitwarden/mcp-server`).
#[derive(Default)]
struct BitwardenSetup {
    status: Option<BitwardenStatus>,
    check_rx: Option<Receiver<BitwardenStatus>>,
    email: String,
    password: String,
    show_two_step: bool,
    /// `0` = Authenticator app, `1` = Email, `3` = YubiKey.
    two_step_method: u8,
    two_step_code: String,
    login_rx: Option<Receiver<Result<BitwardenStatus, LoginError>>>,
    login_error: Option<String>,
}

impl BitwardenSetup {
    fn start_check(ctx: &egui::Context) -> Self {
        let mut setup = Self::default();
        setup.refresh(ctx);
        setup
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.status = None;
        self.check_rx = Some(spawn_task(ctx, bitwarden::check_status));
        self.login_error = None;
    }

    fn start_login(&mut self, ctx: &egui::Context) {
        let email = self.email.clone();
        let password = self.password.clone();
        let method = self.show_two_step.then_some(self.two_step_method);
        let code = if self.show_two_step {
            self.two_step_code.clone()
        } else {
            String::new()
        };
        self.login_rx = Some(spawn_task(ctx, move || {
            bitwarden::login(&email, &password, method, &code)
        }));
        self.login_error = None;
    }

    fn poll(&mut self) {
        if let Some(status) = poll_rx(&mut self.check_rx) {
            self.status = Some(status);
        }
        if let Some(result) = poll_rx(&mut self.login_rx) {
            match result {
                Ok(status) => {
                    self.password.clear();
                    self.two_step_code.clear();
                    self.login_error = None;
                    self.status = Some(status);
                }
                Err(err) => {
                    if err.needs_two_step {
                        self.show_two_step = true;
                    }
                    self.login_error = Some(err.message);
                }
            }
        }
    }

    fn busy(&self) -> bool {
        self.check_rx.is_some() || self.login_rx.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum QuickFieldTarget {
    Env(String),
    Header(String),
    Bearer,
}

struct QuickField {
    target: QuickFieldTarget,
    label: String,
    help: String,
    placeholder: String,
    secret: bool,
    value: String,
}

/// Simple Configure / Add custom MCP modal. Keeps everyday fields minimal and tucks raw
/// command/args/env/headers/timeout behind Advanced settings.
struct EditServerForm {
    /// `Some(i)` when editing `mcp_servers[i]`; `None` when adding a new custom server.
    index: Option<usize>,
    config: McpServerConfig,
    /// Single command line (`npx -y @org/mcp`) for stdio servers.
    command_line: String,
    /// Friendly fields extracted from catalog metadata (or Bitwarden's `BW_SESSION`).
    quick_fields: Vec<QuickField>,
    error: Option<String>,
    /// `(host, display_name)` when Settings targets a remote SSH host.
    remote: Option<(String, String)>,
    remote_has_env: bool,
    remote_has_bearer: bool,
    remote_has_headers: bool,
    remote_env_draft: String,
    remote_bearer_draft: String,
    remote_headers_draft: String,
    bitwarden: Option<BitwardenSetup>,
}

impl EditServerForm {
    fn edit(
        index: usize,
        config: McpServerConfig,
        ctx: &egui::Context,
        remote: Option<(String, String)>,
        meta: Option<&serde_json::Value>,
    ) -> Self {
        let is_remote = remote.is_some();
        let command_line = join_command_line(&config.command, &config.args);
        let quick_fields = if is_remote {
            // Remote secrets are write-only; start values empty so we never imply we read them.
            build_quick_fields(&config)
                .into_iter()
                .map(|mut f| {
                    f.value.clear();
                    f
                })
                .collect()
        } else {
            build_quick_fields(&config)
        };
        let remote_has_env =
            meta.is_some_and(|m| m["mcp_secrets"][&config.name]["has_env"] == true);
        let remote_has_bearer =
            meta.is_some_and(|m| m["mcp_secrets"][&config.name]["has_bearer"] == true);
        let remote_has_headers =
            meta.is_some_and(|m| m["mcp_secrets"][&config.name]["has_headers"] == true);
        let bitwarden = (!is_remote && config.catalog_id == BITWARDEN_CATALOG_ID)
            .then(|| BitwardenSetup::start_check(ctx));
        Self {
            index: Some(index),
            config,
            command_line,
            quick_fields,
            error: None,
            remote,
            remote_has_env,
            remote_has_bearer,
            remote_has_headers,
            remote_env_draft: String::new(),
            remote_bearer_draft: String::new(),
            remote_headers_draft: String::new(),
            bitwarden,
        }
    }

    fn new_custom(remote: Option<(String, String)>) -> Self {
        let config = McpServerConfig {
            transport: McpTransport::Http,
            enabled: true,
            ..Default::default()
        };
        Self {
            index: None,
            config,
            command_line: String::new(),
            quick_fields: Vec::new(),
            error: None,
            remote,
            remote_has_env: false,
            remote_has_bearer: false,
            remote_has_headers: false,
            remote_env_draft: String::new(),
            remote_bearer_draft: String::new(),
            remote_headers_draft: String::new(),
            bitwarden: None,
        }
    }

    fn is_catalog(&self) -> bool {
        !self.config.catalog_id.is_empty()
    }

    fn title(&self) -> String {
        if self.index.is_none() {
            "Add custom server".to_string()
        } else {
            let display = connectors::display_title_for(&self.config.catalog_id, &self.config.name);
            format!("Configure {display}")
        }
    }

    fn apply_quick_field_to_config(&mut self, idx: usize) {
        if self.remote.is_some() {
            return;
        }
        let field = &self.quick_fields[idx];
        match &field.target {
            QuickFieldTarget::Env(key) => {
                self.config.env = set_env_value(&self.config.env, key, &field.value);
            }
            QuickFieldTarget::Header(name) => {
                self.config.headers = set_header_value(&self.config.headers, name, &field.value);
            }
            QuickFieldTarget::Bearer => {
                self.config.bearer_token = field
                    .value
                    .trim()
                    .trim_start_matches("Bearer ")
                    .trim()
                    .to_string();
            }
        }
    }

    fn sync_quick_fields_from_config(&mut self) {
        if self.remote.is_some() {
            return;
        }
        for field in &mut self.quick_fields {
            field.value = match &field.target {
                QuickFieldTarget::Env(key) => get_env_value(&self.config.env, key),
                QuickFieldTarget::Header(name) => get_header_value(&self.config.headers, name),
                QuickFieldTarget::Bearer => self.config.bearer_token.clone(),
            };
        }
    }

    fn validate_and_build(&self, existing: &[McpServerConfig]) -> Result<McpServerConfig, String> {
        let mut config = self.config.clone();
        config.name = config.name.trim().to_string();
        if config.name.is_empty() {
            return Err("Give this connector a name.".into());
        }
        let duplicate = existing
            .iter()
            .enumerate()
            .any(|(i, s)| Some(i) != self.index && s.name.trim() == config.name);
        if duplicate {
            return Err(format!(
                "You already have a connector named `{}`. Pick another name under Advanced settings.",
                config.name
            ));
        }
        match config.transport {
            McpTransport::Stdio => {
                let (cmd, args) = split_command_line(&self.command_line);
                if cmd.is_empty() {
                    return Err("Enter the command to start this server.".into());
                }
                config.command = cmd;
                config.args = args;
            }
            McpTransport::Http => {
                config.url = config.url.trim().to_string();
                if config.url.is_empty() {
                    return Err("Enter the server URL.".into());
                }
                if !config.url.starts_with("http://") && !config.url.starts_with("https://") {
                    return Err("Server URL must start with http:// or https://.".into());
                }
            }
        }
        Ok(config)
    }

    fn remote_secret_updates(&self, server_name: &str) -> Vec<serde_json::Value> {
        let mut env = self.remote_env_draft.trim().to_string();
        let mut bearer = self.remote_bearer_draft.trim().to_string();
        let mut headers = self.remote_headers_draft.trim().to_string();
        for field in &self.quick_fields {
            let val = field.value.trim();
            if val.is_empty() {
                continue;
            }
            match &field.target {
                QuickFieldTarget::Env(k) => env = set_env_value(&env, k, val),
                QuickFieldTarget::Header(h) => headers = set_header_value(&headers, h, val),
                QuickFieldTarget::Bearer => {
                    bearer = val.trim_start_matches("Bearer ").trim().to_string();
                }
            }
        }
        let mut updates = Vec::new();
        for (key, value) in [("env", env), ("bearer_token", bearer), ("headers", headers)] {
            if !value.is_empty() {
                updates.push(serde_json::json!({
                    "mcp_server": server_name,
                    key: value,
                }));
            }
        }
        updates
    }
}

/// Split a shell-like command line into `(command, args)`, honoring single/double quotes and
/// backslash escapes.
fn split_command_line(line: &str) -> (String, Vec<String>) {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = line.trim().chars().peekable();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            Some(_) => cur.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                in_token = true;
            }
            None if c == '\\' => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                    in_token = true;
                }
            }
            None if c.is_whitespace() => {
                if in_token {
                    parts.push(std::mem::take(&mut cur));
                    in_token = false;
                }
            }
            None => {
                cur.push(c);
                in_token = true;
            }
        }
    }
    if in_token {
        parts.push(cur);
    }
    if parts.is_empty() {
        (String::new(), Vec::new())
    } else {
        let cmd = parts.remove(0);
        (cmd, parts)
    }
}

fn join_command_line(command: &str, args: &[String]) -> String {
    std::iter::once(command)
        .filter(|s| !s.is_empty())
        .chain(args.iter().map(String::as_str))
        .map(|part| {
            if part.chars().any(char::is_whitespace) && !part.contains('"') {
                format!("\"{part}\"")
            } else {
                part.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn get_env_value(env: &str, key: &str) -> String {
    env.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == key).then(|| v.trim().to_string())
        })
        .unwrap_or_default()
}

fn set_env_value(env: &str, key: &str, value: &str) -> String {
    let trimmed = value.trim();
    let mut lines: Vec<String> = Vec::new();
    let mut replaced = false;
    for line in env.lines() {
        let t = line.trim();
        let is_match = !t.is_empty()
            && !t.starts_with('#')
            && t.split_once('=').is_some_and(|(k, _)| k.trim() == key);
        if is_match {
            if !trimmed.is_empty() && !replaced {
                lines.push(format!("{key}={trimmed}"));
                replaced = true;
            }
        } else {
            lines.push(line.to_string());
        }
    }
    if !trimmed.is_empty() && !replaced {
        lines.push(format!("{key}={trimmed}"));
    }
    lines.join("\n")
}

fn get_header_value(headers: &str, name: &str) -> String {
    headers
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_string())
        })
        .unwrap_or_default()
}

fn set_header_value(headers: &str, name: &str, value: &str) -> String {
    let trimmed = value.trim();
    let mut lines: Vec<String> = Vec::new();
    let mut replaced = false;
    for line in headers.lines() {
        let t = line.trim();
        let is_match = !t.is_empty()
            && !t.starts_with('#')
            && t.split_once(':')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(name));
        if is_match {
            if !trimmed.is_empty() && !replaced {
                lines.push(format!("{name}: {trimmed}"));
                replaced = true;
            }
        } else {
            lines.push(line.to_string());
        }
    }
    if !trimmed.is_empty() && !replaced {
        lines.push(format!("{name}: {trimmed}"));
    }
    lines.join("\n")
}

fn build_quick_fields(config: &McpServerConfig) -> Vec<QuickField> {
    if config.catalog_id == BITWARDEN_CATALOG_ID {
        return vec![QuickField {
            target: QuickFieldTarget::Env("BW_SESSION".into()),
            label: "Session token (optional)".into(),
            help: "Paste a token from `bw unlock --raw` to skip the password popup. Leave empty to unlock with your OS dialog.".into(),
            placeholder: "Leave empty for OS password dialog".into(),
            secret: true,
            value: get_env_value(&config.env, "BW_SESSION"),
        }];
    }
    let Some(featured) = connectors::featured_by_name(&config.catalog_id) else {
        return Vec::new();
    };
    let matching_source = featured.server.install_options().into_iter().find(|opt| {
        matches!(
            (config.transport, opt.source),
            (McpTransport::Http, Source::Remote(_)) | (McpTransport::Stdio, Source::Package(_))
        )
    });
    let Some(option) = matching_source else {
        return Vec::new();
    };
    const MAX_QUICK_FIELDS: usize = 4;
    let mut out = Vec::new();
    for field in featured.server.fields(option.source) {
        if out.len() >= MAX_QUICK_FIELDS {
            break;
        }
        if !field.required && !field.secret {
            continue;
        }
        let (target, value) = match &field.target {
            connectors::Target::Env(k) => (
                QuickFieldTarget::Env(k.clone()),
                get_env_value(&config.env, k),
            ),
            connectors::Target::Header(h) if connectors::is_auth_header(h) => {
                (QuickFieldTarget::Bearer, config.bearer_token.clone())
            }
            connectors::Target::Header(h) => (
                QuickFieldTarget::Header(h.clone()),
                get_header_value(&config.headers, h),
            ),
            _ => continue,
        };
        out.push(QuickField {
            target,
            label: field.display_label(),
            help: truncate_with_ellipsis(&field.help, 180),
            placeholder: field.placeholder.clone(),
            secret: field.secret,
            value,
        });
    }
    out
}

struct InstallForm {
    server: Server,
    options: Vec<InstallOption>,
    picked: usize,
    name: String,
    answers: BTreeMap<String, String>,
    error: Option<String>,
    job: Option<Job>,
    /// True when the connector is a 1-click hosted sign-in that launched immediately on card
    /// click (keeps the modal minimal unless the user opens options or falls back to a token).
    quick_connect: bool,
    /// Revealed automatically when a hosted server rejects dynamic browser sign-in (e.g. GitHub
    /// PAT), or when the user chooses to paste a manual token instead.
    token_fallback: bool,
    /// Shared gateway metadata when this app connects through Composio by default.
    gateway: Option<Gateway>,
    /// Whether the user explicitly switched a gateway app to self-hosted local mode.
    use_self_hosted: bool,
    /// Guided Bitwarden local CLI readiness & login state.
    bitwarden: Option<BitwardenSetup>,
    /// Display name of the server this connector is for, when Settings shows a remote host.
    /// Nothing runs on this computer then: local runtimes are not checked and sign-ins are
    /// handed to the server instead of being saved here.
    remote: Option<String>,
    /// Where a browser sign-in for this connector is kept.
    target: SignInTarget,
}

/// Where a connector's browser sign-in ends up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SignInTarget {
    /// Saved on this computer.
    Here,
    /// Handed to the remote server Settings shows.
    Server,
    /// The remote server is too old to keep it: refuse before the browser opens, instead of
    /// signing in for nothing.
    OutdatedServer,
}

/// Background work for one connector: checking a hosted server and signing in.
struct Job {
    rx: Receiver<JobEvent>,
    stage: String,
    browser: Option<String>,
}

/// A connector that is ready to save, with the sign-in made for a remote server (which is
/// not saved on this computer).
struct Connected {
    config: McpServerConfig,
    token: Option<McpToken>,
}

enum JobEvent {
    Stage(String),
    Browser(String),
    Done(Box<Result<Connected, String>>),
}

enum ModalMode {
    Gateway(Gateway),
    QuickConnect,
    TokenFallback,
    Bitwarden,
    Standard,
}

impl InstallForm {
    fn new(
        server: Server,
        taken: &[String],
        ctx: &egui::Context,
        remote: Option<String>,
        target: SignInTarget,
    ) -> Self {
        let options = server.install_options();
        let name = connectors::unique_name(&server.suggested_name(), taken);
        let gateway = connectors::gateway_for(&server.name).cloned();
        let quick_connect = gateway.is_none() && server.is_one_click_hosted();
        // The guided Bitwarden setup checks and signs in the `bw` of this computer.
        let bitwarden = (server.name == BITWARDEN_CATALOG_ID && remote.is_none())
            .then(|| BitwardenSetup::start_check(ctx));
        let mut form = Self {
            server,
            options,
            picked: 0,
            name,
            answers: BTreeMap::new(),
            error: None,
            job: None,
            quick_connect,
            token_fallback: false,
            gateway,
            use_self_hosted: false,
            bitwarden,
            remote,
            target,
        };
        if form.quick_connect
            && let Some(source) = form.source()
            && let Ok(config) = form.server.build(source, &form.name, &BTreeMap::new())
        {
            form.start_connect(ctx, config);
        }
        form
    }

    fn source(&self) -> Option<Source> {
        self.options.get(self.picked).map(|o| o.source)
    }

    fn has_local_self_host(&self) -> bool {
        self.options.iter().any(|o| o.runtime.is_some())
    }

    fn active_gateway(&self) -> Option<&Gateway> {
        (!self.use_self_hosted)
            .then_some(self.gateway.as_ref())
            .flatten()
    }

    fn mode(&self) -> ModalMode {
        if let Some(gw) = self.active_gateway() {
            ModalMode::Gateway(gw.clone())
        } else if self.quick_connect && !self.token_fallback {
            ModalMode::QuickConnect
        } else if self.token_fallback {
            ModalMode::TokenFallback
        } else if self.bitwarden.is_some() {
            ModalMode::Bitwarden
        } else {
            ModalMode::Standard
        }
    }

    fn start_connect(&mut self, ctx: &egui::Context, config: McpServerConfig) {
        self.error = None;
        self.job = Some(Job::connect(ctx, "Connecting\u{2026}", config, self.target));
    }

    fn build_gateway_config(&self, taken: &[String]) -> Result<McpServerConfig, String> {
        let gw = self
            .gateway
            .as_ref()
            .ok_or_else(|| "Gateway connector is missing from the catalog.".to_string())?;
        let gw_featured = connectors::featured_by_name(&gw.catalog_id)
            .ok_or_else(|| "Gateway connector is missing from the catalog.".to_string())?;
        let source = gw_featured
            .server
            .install_options()
            .first()
            .map(|o| o.source)
            .ok_or_else(|| "Gateway connector has no endpoint.".to_string())?;
        let name = connectors::unique_name(&gw_featured.server.suggested_name(), taken);
        gw_featured.server.build(source, &name, &BTreeMap::new())
    }

    fn build_config(&self, taken: &[String]) -> Option<Result<McpServerConfig, String>> {
        let source = self.source()?;
        let mut answers = self.answers.clone();
        let token = answers.remove(TOKEN_KEY).unwrap_or_default();
        Some(self.server.build(source, &self.name, &answers).and_then(|mut config| {
            if config.transport == McpTransport::Http && !token.trim().is_empty() {
                config.bearer_token = token.trim().trim_start_matches("Bearer ").to_string();
            }
            if taken.iter().any(|name| name.trim() == config.name) {
                return Err(format!(
                    "You already have a server named `{}`. Open Advanced settings to pick another name.",
                    config.name
                ));
            }
            Ok(config)
        }))
    }
}

impl Job {
    /// Start connecting `config` on a background thread; progress arrives through the returned job.
    /// `target`: where the sign-in is kept, if the server asks for one.
    fn connect(
        ctx: &egui::Context,
        stage: &str,
        config: McpServerConfig,
        target: SignInTarget,
    ) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = connect(config, target, &tx, &ctx);
            let _ = tx.send(JobEvent::Done(Box::new(result)));
            ctx.request_repaint();
        });
        Self {
            rx,
            stage: stage.to_string(),
            browser: None,
        }
    }

    /// Drain events; `Some` once the job has finished.
    fn poll(&mut self) -> Option<Result<Connected, String>> {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                JobEvent::Stage(stage) => self.stage = stage,
                JobEvent::Browser(url) => self.browser = Some(url),
                JobEvent::Done(result) => return Some(*result),
            }
        }
        None
    }
}

/// Check a hosted server and sign in when it asks for it. Local servers and servers with a
/// token pass straight through. Local (stdio) servers are never started here, so a remote
/// server's `npx`/`uvx` command does not run on this computer either.
///
/// The browser sign-in always happens on this computer. For a server the token comes back in
/// [`Connected::token`] for the server's keychain instead of being saved here.
fn connect(
    mut config: McpServerConfig,
    target: SignInTarget,
    tx: &Sender<JobEvent>,
    ctx: &egui::Context,
) -> Result<Connected, String> {
    let has_auth = !config.bearer_token.trim().is_empty()
        || config
            .header_pairs()
            .iter()
            .any(|(k, _)| connectors::is_auth_header(k));
    if config.transport != McpTransport::Http || has_auth {
        return Ok(Connected {
            config,
            token: None,
        });
    }
    crate::runtime::block_on(async {
        match mcp_oauth::probe(&config.url, &config.header_pairs()).await? {
            Probe::Open => Ok(Connected {
                config,
                token: None,
            }),
            Probe::NeedsAuth(_) if target == SignInTarget::OutdatedServer => {
                Err(crate::remote::protocol::OAUTH_SECRETS_OUTDATED.to_string())
            }
            Probe::NeedsAuth(challenge) => {
                let _ = tx.send(JobEvent::Stage(
                    "Finish signing in in your browser\u{2026}".into(),
                ));
                ctx.request_repaint();
                let progress = |step| {
                    let SignInStep::Browser(url) = step;
                    let _ = tx.send(JobEvent::Browser(url));
                    ctx.request_repaint();
                };
                let token = if target == SignInTarget::Server {
                    Some(mcp_oauth::sign_in_token(&config.url, &challenge, progress).await?)
                } else {
                    mcp_oauth::sign_in(&config.name, &config.url, &challenge, progress).await?;
                    None
                };
                config.oauth = true;
                Ok(Connected { config, token })
            }
        }
    })?
}

/// `settings.set_secret` parameters that hand a connector's secrets to a remote server, and
/// clear them from `config` (they are never part of a settings patch). `None` when it has none.
fn take_remote_secrets(config: &mut McpServerConfig) -> Option<serde_json::Value> {
    let mut params = serde_json::Map::new();
    for (key, value) in [
        ("bearer_token", std::mem::take(&mut config.bearer_token)),
        ("env", std::mem::take(&mut config.env)),
        ("headers", std::mem::take(&mut config.headers)),
    ] {
        if !value.trim().is_empty() {
            params.insert(key.into(), serde_json::Value::String(value));
        }
    }
    if params.is_empty() {
        return None;
    }
    params.insert("mcp_server".into(), config.name.trim().into());
    Some(serde_json::Value::Object(params))
}

/// `settings.set_secret` parameters that save (or, with `None`, forget) a connector sign-in
/// on a remote server.
fn remote_sign_in_secret(name: &str, token: Option<&McpToken>) -> serde_json::Value {
    serde_json::json!({ "mcp_oauth": name.trim(), "token": token })
}

fn needs_manual_token_fallback(error: &str) -> bool {
    error.contains("does not let apps like oxi sign in on their own")
        || error.contains("did not let oxi register for sign-in")
}

impl OxiApp {
    pub(super) fn render_settings_connectors_panel(&mut self, ui: &mut Ui) {
        let subtitle = match self.remote_settings_host() {
            Some(host) => format!(
                "Connect apps and services for agents on {}. Sign-ins open in your browser here and are saved on that server.",
                self.conv.servers.display_name(host)
            ),
            None => "Connect your apps and services in a click. Hosted connectors sign in through your browser."
                .to_string(),
        };
        settings_section_title(ui, "Connectors", Some(&subtitle));
        self.poll_connector_jobs(ui.ctx());
        self.render_your_connectors(ui);
        self.render_assistant_access(ui);
        self.render_browse_connectors(ui);
        self.render_install_modal(ui.ctx());
        self.render_edit_modal(ui.ctx());
    }

    fn server_names(&self) -> Vec<String> {
        self.conv
            .settings
            .mcp_servers
            .iter()
            .map(|s| s.name.clone())
            .collect()
    }

    /// The remote host Settings shows, with its display name.
    fn remote_connectors_host(&self) -> Option<(String, String)> {
        let host = self.remote_settings_host()?;
        Some((host.to_string(), self.conv.servers.display_name(host)))
    }

    /// Where a connector sign-in started now is kept.
    fn connector_sign_in_target(&self) -> SignInTarget {
        match self.remote_settings_host() {
            None => SignInTarget::Here,
            Some(host) if self.remote_takes_sign_ins(host) => SignInTarget::Server,
            Some(_) => SignInTarget::OutdatedServer,
        }
    }

    /// Whether `name` has a saved connector sign-in on the remote host Settings shows.
    fn remote_connector_signed_in(&self, name: &str) -> bool {
        self.remote_settings_meta()
            .and_then(|m| m["mcp_secrets"][name]["oauth_signed_in"].as_bool())
            .unwrap_or(false)
    }

    /// Save a connector added or signed in to for a remote host: the settings patch first
    /// (it creates the server there), then its secrets and sign-in on the same connection.
    fn save_remote_connector(
        &mut self,
        host: &str,
        name: &str,
        secrets: Option<serde_json::Value>,
        token: Option<McpToken>,
    ) {
        if !self.save_settings_page() {
            return;
        }
        if let Some(params) = secrets {
            self.remote_set_secret(host, params, &format!("{name} credentials"));
        }
        if let Some(token) = token {
            self.remote_set_secret(
                host,
                remote_sign_in_secret(name, Some(&token)),
                &format!("{name} sign-in"),
            );
        }
    }

    fn poll_connector_jobs(&mut self, ctx: &egui::Context) {
        let state = &mut self.conv.settings_page.connectors;
        if let Some(search) = &mut state.registry
            && let Some(result) = poll_rx(&mut search.rx)
        {
            search.result = Some(result);
        }
        let mut added = None;
        if let Some(form) = &mut state.edit
            && let Some(bw) = &mut form.bitwarden
        {
            bw.poll();
        }
        if let Some(form) = &mut state.install {
            if let Some(bw) = &mut form.bitwarden {
                bw.poll();
            }
            if let Some(job) = &mut form.job
                && let Some(result) = job.poll()
            {
                form.job = None;
                match result {
                    Ok(config) => added = Some(config),
                    Err(e) => {
                        if needs_manual_token_fallback(&e) {
                            form.token_fallback = true;
                            form.quick_connect = false;
                        }
                        form.error = Some(e);
                    }
                }
            }
        }
        let mut signed_in = None;
        if let Some((name, job)) = &mut state.sign_in
            && let Some(result) = job.poll()
        {
            let name = name.clone();
            state.sign_in = None;
            match result {
                Ok(done) => signed_in = Some((name, done)),
                Err(e) => state.notice = Some((e, true)),
            }
        }
        if added.is_some() || signed_in.is_some() {
            self.conv.settings_page.connectors.signed_in = None;
        }
        let remote = self.remote_connectors_host();
        if let Some(Connected { mut config, token }) = added {
            let state = &mut self.conv.settings_page.connectors;
            let form_title = state
                .install
                .take()
                .map(|f| f.server.display_title())
                .unwrap_or_else(|| config.name.clone());
            let title = connectors::display_title_for(&config.catalog_id, &form_title);
            config.name = connectors::unique_name(&config.name, &self.server_names());
            let notice = if config.catalog_id == COMPOSIO_CATALOG_ID {
                "Composio is connected. Link Gmail, Drive, Calendar or Slack from Manage apps whenever you need them."
                    .to_string()
            } else {
                format!("{title} is connected. Agents can use it from your next chat.")
            };
            self.conv.settings_page.connectors.notice = Some((notice, false));
            if let Some((host, _)) = &remote {
                let secrets = take_remote_secrets(&mut config);
                let name = config.name.clone();
                self.conv.settings.mcp_servers.push(config);
                self.save_remote_connector(host, &name, secrets, token);
            } else {
                self.conv.settings.mcp_servers.push(config);
                self.save_settings_page();
                self.check_connectors(ctx, false);
            }
        }
        if let Some((name, Connected { config, token })) = signed_in {
            let oauth = config.oauth;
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
            let text = match (&remote, oauth) {
                // The server answers the save later; until then the sign-in is only here.
                (Some((_, server)), true) => {
                    format!("Signed in to {name}. Saving it on {server}\u{2026}")
                }
                (None, true) => format!("Signed in to {name}."),
                (_, false) => {
                    format!("{name} answers without a sign-in.")
                }
            };
            self.conv.settings_page.connectors.notice = Some((text, false));
            if let Some((host, _)) = &remote {
                // The sign-in replaces the server's old token too.
                let secrets =
                    oauth.then(|| serde_json::json!({"mcp_server": name, "bearer_token": ""}));
                self.save_remote_connector(host, &name, secrets, token);
            } else {
                self.save_settings_page();
                self.check_connectors(ctx, true);
            }
        }
        let state = &self.conv.settings_page.connectors;
        let busy = state.registry.as_ref().is_some_and(|s| s.rx.is_some())
            || state.install.as_ref().is_some_and(|f| {
                f.job.is_some() || f.bitwarden.as_ref().is_some_and(BitwardenSetup::busy)
            })
            || state
                .edit
                .as_ref()
                .is_some_and(|f| f.bitwarden.as_ref().is_some_and(BitwardenSetup::busy))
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
        let installed: Vec<usize> = (0..self.conv.settings.mcp_servers.len()).collect();
        if installed.is_empty() && self.conv.settings_page.connectors.notice.is_none() {
            return;
        }
        let remote = self.remote_connectors_host();
        // This computer's MCP client knows nothing about a remote server's connectors.
        let statuses = if remote.is_some() {
            Vec::new()
        } else {
            self.mcp.statuses()
        };
        let now = ui.input(|i| i.time);
        let signed_in: Vec<bool> = installed
            .iter()
            .map(|&i| {
                let servers = &self.conv.settings.mcp_servers;
                let name = servers[i].name.clone();
                if remote.is_some() {
                    self.remote_connector_signed_in(&name)
                } else {
                    self.conv
                        .settings_page
                        .connectors
                        .is_signed_in(now, servers, &name)
                }
            })
            .collect();
        let runs_on = match &remote {
            Some((_, name)) => format!("Runs on {name}"),
            None => "Runs on this computer".to_string(),
        };
        let mut remove = None;
        let mut configure = None;
        let mut sign_in = None;
        let mut sign_out = None;
        let mut check = false;
        let mut add_custom = false;
        settings_section(
            ui,
            "Your connectors",
            Some("Turn one off to keep its tools away from agents without removing it."),
            |ui| {
                if let Some((text, error)) = &self.conv.settings_page.connectors.notice {
                    setting_item(ui, |ui| {
                        if *error {
                            alert_banner(ui, text, true);
                        } else {
                            crate::ui::chrome::success_banner(ui, text);
                        }
                    });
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
                    let title = connectors::display_title_for(&server.catalog_id, &server.name);
                    let needs_sign_in = server.oauth && !signed_in[row];
                    let gateway = connectors::gateway_by_catalog_id(&server.catalog_id);
                    setting_item(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            avatar(ui, &title, 30.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(strong_rich(&title, FS_SMALL, c_text_strong()));
                                let kind = if server.catalog_id == COMPOSIO_CATALOG_ID {
                                    "Gmail, Drive, Calendar, Slack & more"
                                } else if server.oauth {
                                    "Browser sign-in"
                                } else {
                                    match server.transport {
                                        McpTransport::Http => "Web link (HTTP)",
                                        McpTransport::Stdio => runs_on.as_str(),
                                    }
                                };
                                muted_tiny(ui, kind);
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ghost_button(ui, "Remove", true).clicked() {
                                    remove = Some(i);
                                }
                                if ghost_button_icon(ui, ICON_SETTINGS, "Configure", false)
                                    .on_hover_text(
                                        "Edit settings, credentials, or advanced options.",
                                    )
                                    .clicked()
                                {
                                    configure = Some(i);
                                }
                                if server.oauth && !needs_sign_in {
                                    if ghost_button(ui, "Sign out", false).clicked() {
                                        sign_out = Some(i);
                                    }
                                    if let Some(gw) = gateway
                                        && ghost_button_icon(
                                            ui,
                                            ICON_EXTERNAL,
                                            "Manage apps",
                                            false,
                                        )
                                        .clicked()
                                    {
                                        let _ = webbrowser::open(&gw.manage_url);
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
                            if remote.is_none()
                                && ghost_button(ui, "Check connections", false)
                                    .on_hover_text("Start each connector and count its tools.")
                                    .clicked()
                            {
                                check = true;
                            }
                            if ghost_button_icon(ui, ICON_PLUS, "Add custom server", false)
                                .on_hover_text("Connect any MCP server by URL or command.")
                                .clicked()
                            {
                                add_custom = true;
                            }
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
        if let Some(i) = configure {
            let config = self.conv.settings.mcp_servers[i].clone();
            let meta = self.remote_settings_meta().cloned();
            self.conv.settings_page.connectors.edit = Some(EditServerForm::edit(
                i,
                config,
                &ctx,
                remote.clone(),
                meta.as_ref(),
            ));
        }
        if add_custom {
            self.conv.settings_page.connectors.edit =
                Some(EditServerForm::new_custom(remote.clone()));
        }
        if let Some(i) = sign_in {
            let mut server = self.conv.settings.mcp_servers[i].clone();
            let name = server.name.clone();
            // A sign-in that was turned down or forgotten: start over.
            server.oauth = false;
            server.bearer_token.clear();
            let target = self.connector_sign_in_target();
            let job = Job::connect(&ctx, "Checking\u{2026}", server, target);
            self.conv.settings_page.connectors.sign_in = Some((name, job));
            self.conv.settings_page.connectors.notice = None;
        }
        if sign_out.is_some() || remove.is_some() {
            self.conv.settings_page.connectors.signed_in = None;
        }
        if let Some(i) = sign_out {
            let name = self.conv.settings.mcp_servers[i].name.clone();
            if let Some((host, _)) = &remote {
                self.remote_set_secret(
                    host,
                    remote_sign_in_secret(&name, None),
                    &format!("{name} sign-out"),
                );
            } else {
                if let Err(e) = crate::runtime::block_on(mcp_oauth::sign_out(&name)).and_then(|r| r)
                {
                    self.conv.settings_page.connectors.notice = Some((e, true));
                }
                self.check_connectors(&ctx, true);
            }
        }
        if let Some(i) = remove {
            let server = self.conv.settings.mcp_servers.remove(i);
            self.conv.settings_page.connectors.notice = None;
            if let Some((host, _)) = &remote {
                if self.save_settings_page() && server.oauth {
                    self.remote_set_secret(
                        host,
                        remote_sign_in_secret(&server.name, None),
                        &format!("{} sign-out", server.name),
                    );
                }
            } else {
                if server.oauth {
                    let _ = crate::runtime::block_on(mcp_oauth::sign_out(&server.name));
                }
                self.save_settings_page();
                self.check_connectors(&ctx, false);
            }
        }
        if check {
            self.check_connectors(&ctx, true);
        }
    }

    /// The assistant gets every connector but the password vault; shown with a vault set up.
    fn render_assistant_access(&mut self, ui: &mut Ui) {
        let vault = (self.conv.settings.mcp_servers.iter()).any(crate::assistant::is_vault);
        if !vault {
            return;
        }
        settings_section(ui, "Assistant", None, |ui| {
            let switch = setting_switch(
                ui,
                &mut self.conv.settings.assistant_vault_access,
                "Let the assistant use the password vault",
                Some(
                    "It has all your other connectors. It also reads email and web pages on its own, so keep Bitwarden from it unless you need it there.",
                ),
            );
            if switch.changed() {
                self.save_settings_page();
            }
        });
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
        let mut add_custom = false;
        let has_any_installed = !self.conv.settings.mcp_servers.is_empty();
        let state = &mut self.conv.settings_page.connectors;
        settings_section(
            ui,
            "Browse",
            Some(
                "Click Connect on any Sign in card to log in via your browser. Search also checks the MCP Registry.",
            ),
            |ui| {
                setting_item(ui, |ui| {
                    let response = sidebar_text_field(
                        ui,
                        &mut state.query,
                        "Search connectors (Gmail, Google Drive, Calendar, Bitwarden, Notion, Slack, \u{2026})",
                    );
                    if response.changed() {
                        state.query_edited_at = now;
                    }
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                        let categories = std::iter::once((None, "All"))
                            .chain(connectors::CATEGORIES.iter().map(|c| (Some(*c), *c)));
                        for (value, label) in categories {
                            if pill_tab(ui, label, value == state.category) {
                                state.category = value;
                            }
                        }
                        if !has_any_installed {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ghost_button_icon(ui, ICON_PLUS, "Add custom server", false)
                                    .on_hover_text("Connect any MCP server by URL or command.")
                                    .clicked()
                                {
                                    add_custom = true;
                                }
                            });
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
                        let q = query.clone();
                        state.registry = Some(RegistrySearch {
                            query,
                            rx: Some(spawn_task(ui.ctx(), move || {
                                connectors::registry::search(&q)
                            })),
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
                        let text = if state.query.trim().is_empty() {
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
                            spinner_row(
                                ui,
                                12.0,
                                "Searching the MCP Registry\u{2026}",
                                FS_TINY,
                                c_text_muted(),
                            );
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
                            "Community connectors come from the MCP Registry, which checks who published them but not what they do. Connect only the ones you trust.",
                        );
                    }
                });
            },
        );
        if let Some(server) = open {
            let taken = self.server_names();
            let remote = self.remote_connectors_host().map(|(_, name)| name);
            let target = self.connector_sign_in_target();
            self.conv.settings_page.connectors.install =
                Some(InstallForm::new(server, &taken, ui.ctx(), remote, target));
        }
        if add_custom {
            let remote = self.remote_connectors_host();
            self.conv.settings_page.connectors.edit = Some(EditServerForm::new_custom(remote));
        }
    }

    fn render_edit_modal(&mut self, ctx: &egui::Context) {
        let Some(form) = self.conv.settings_page.connectors.edit.as_mut() else {
            return;
        };
        let mut close = modal_backdrop(ctx, "connector_edit_backdrop");
        let mut save = false;
        let max_h = (ctx.content_rect().height() - 120.0).max(240.0);
        egui::Area::new(egui::Id::new("connector_edit"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                modal_frame(ui).show(ui, |ui| {
                    ui.set_width(MODAL_W);
                    let title = form.title();
                    let avatar_label = if form.index.is_none() {
                        "MCP".to_string()
                    } else {
                        connectors::display_title_for(&form.config.catalog_id, &form.config.name)
                    };
                    let subtitle = match (form.config.oauth, form.config.transport, &form.remote) {
                        (true, _, _) => "Browser sign-in connector".to_string(),
                        (false, McpTransport::Http, _) => "Web link (HTTP)".to_string(),
                        (false, McpTransport::Stdio, Some((_, host_name))) => {
                            format!("Runs on {host_name}")
                        }
                        (false, McpTransport::Stdio, None) => "Runs on this computer".to_string(),
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        avatar(ui, &avatar_label, 36.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            modal_title(ui, &title);
                            muted_tiny(ui, subtitle);
                        });
                    });
                    ui.add_space(10.0);
                    ScrollArea::vertical()
                        .max_height(max_h - 140.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            edit_form_body(ui, ctx, form);
                        });
                    ui.add_space(10.0);
                    if let Some(error) = &form.error {
                        alert_banner(ui, error, true);
                        ui.add_space(8.0);
                    }
                    let row = egui::vec2(ui.available_width(), 28.0);
                    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                        let save_label = if form.index.is_none() {
                            "Add server"
                        } else {
                            "Save"
                        };
                        if primary_button(ui, true, save_label) {
                            save = true;
                        }
                        if ghost_button(ui, "Cancel", false).clicked() {
                            close = true;
                        }
                    });
                });
            });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            close = true;
        }
        if close {
            self.conv.settings_page.connectors.edit = None;
            return;
        }
        if save {
            let built = self
                .conv
                .settings_page
                .connectors
                .edit
                .as_ref()
                .map(|f| f.validate_and_build(&self.conv.settings.mcp_servers));
            if let Some(result) = built {
                match result {
                    Ok(mut config) => {
                        let form = self
                            .conv
                            .settings_page
                            .connectors
                            .edit
                            .take()
                            .expect("edit form");
                        let display =
                            connectors::display_title_for(&config.catalog_id, &config.name);
                        let name = config.name.clone();
                        let remote_updates = form
                            .remote
                            .as_ref()
                            .map(|_| form.remote_secret_updates(&name))
                            .unwrap_or_default();
                        if form.remote.is_some() {
                            // Never include raw secrets in a remote settings patch.
                            config.bearer_token.clear();
                            config.env.clear();
                            config.headers.clear();
                        }
                        if let Some(i) = form.index {
                            self.conv.settings.mcp_servers[i] = config;
                        } else {
                            self.conv.settings.mcp_servers.push(config);
                        }
                        self.conv.settings_page.connectors.notice =
                            Some((format!("{display} saved."), false));
                        if let Some((host, _)) = &form.remote {
                            if self.save_settings_page() {
                                for params in remote_updates {
                                    self.remote_set_secret(
                                        host,
                                        params,
                                        &format!("{display} credentials"),
                                    );
                                }
                            }
                        } else {
                            self.save_settings_page();
                            self.check_connectors(ctx, true);
                        }
                    }
                    Err(e) => {
                        if let Some(form) = self.conv.settings_page.connectors.edit.as_mut() {
                            form.error = Some(e);
                        }
                    }
                }
            }
        }
    }

    fn render_install_modal(&mut self, ctx: &egui::Context) {
        let gateway_installed = self
            .conv
            .settings_page
            .connectors
            .install
            .as_ref()
            .and_then(InstallForm::active_gateway)
            .is_some_and(|gw| {
                self.conv
                    .settings
                    .mcp_servers
                    .iter()
                    .any(|s| s.catalog_id == gw.catalog_id)
            });
        let Some(form) = self.conv.settings_page.connectors.install.as_mut() else {
            return;
        };
        let mut close = modal_backdrop(ctx, "connector_install_backdrop") && form.job.is_none();
        let mut submit = false;
        let mut connect_gateway = false;
        let max_h = (ctx.content_rect().height() - 120.0).max(240.0);
        egui::Area::new(egui::Id::new("connector_install"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                modal_frame(ui).show(ui, |ui| {
                    ui.set_width(MODAL_W);
                    let title = form.server.display_title();
                    let mode = form.mode();
                    let subtitle = server_subtitle(&form.server, form.active_gateway());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        avatar(ui, &title, 36.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            modal_title(ui, &format!("Connect {title}"));
                            muted_tiny(ui, subtitle);
                        });
                    });
                    ui.add_space(8.0);
                    ScrollArea::vertical()
                        .max_height(max_h - 140.0)
                        .auto_shrink([false, true])
                        .show_in_padding(ui, crate::ui::chrome::MODAL_PADDING, |ui| match &mode {
                            ModalMode::Gateway(gw) => {
                                gateway_form_body(ui, form, gw, gateway_installed);
                            }
                            ModalMode::QuickConnect => quick_connect_body(ui, form),
                            ModalMode::TokenFallback => token_fallback_body(ui, form),
                            ModalMode::Bitwarden => bitwarden_form_body(ui, ctx, form),
                            ModalMode::Standard => install_form_body(ui, form),
                        });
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
                        let mode = form.mode();
                        match &mode {
                            ModalMode::Gateway(gw) => {
                                if gateway_installed {
                                    if primary_button(ui, true, &format!("Open {}", gw.label)) {
                                        let _ = webbrowser::open(&gw.manage_url);
                                        close = true;
                                    }
                                } else {
                                    let label = if busy {
                                        "Signing in\u{2026}".to_string()
                                    } else {
                                        format!("Sign in with {}", gw.label)
                                    };
                                    if primary_button(ui, !busy, &label) {
                                        connect_gateway = true;
                                    }
                                }
                            }
                            ModalMode::QuickConnect => {
                                if !busy && primary_button(ui, true, "Try again") {
                                    submit = true;
                                }
                            }
                            ModalMode::TokenFallback
                            | ModalMode::Bitwarden
                            | ModalMode::Standard => {
                                let bw_ready = form.bitwarden.as_ref().is_none_or(|bw| {
                                    matches!(bw.status, Some(BitwardenStatus::Ready { .. }))
                                });
                                let label = if busy {
                                    "Connecting\u{2026}"
                                } else if form.bitwarden.is_some() {
                                    "Connect Bitwarden"
                                } else {
                                    "Connect"
                                };
                                if primary_button(
                                    ui,
                                    !busy && !form.options.is_empty() && bw_ready,
                                    label,
                                ) {
                                    submit = true;
                                }
                            }
                        }
                        let close_label = if matches!(mode, ModalMode::Gateway(_)) {
                            "Close"
                        } else {
                            "Cancel"
                        };
                        if ghost_button(ui, close_label, false).clicked() {
                            close = true;
                        }
                        if matches!(mode, ModalMode::QuickConnect)
                            && ghost_button(ui, "Use API key / options", false).clicked()
                        {
                            form.job = None;
                            form.quick_connect = false;
                            form.error = None;
                        }
                    });
                });
            });
        if form.job.is_none()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            close = true;
        }
        if close {
            // A sign-in still waiting in the browser just times out on its own.
            self.conv.settings_page.connectors.install = None;
            return;
        }
        if connect_gateway || submit {
            let taken = self.server_names();
            if let Some(form) = self.conv.settings_page.connectors.install.as_mut() {
                let built = if connect_gateway {
                    Some(form.build_gateway_config(&taken))
                } else {
                    form.build_config(&taken)
                };
                if let Some(result) = built {
                    match result {
                        Ok(config) => form.start_connect(ctx, config),
                        Err(e) => form.error = Some(e),
                    }
                }
            }
        }
    }
}

fn edit_form_body(ui: &mut Ui, ctx: &egui::Context, form: &mut EditServerForm) {
    // 1. Minimal default view: only what an everyday user actually needs.
    if let Some(bw) = form.bitwarden.as_mut() {
        if bw.check_rx.is_some() {
            spinner_row(
                ui,
                13.0,
                "Checking Bitwarden CLI\u{2026}",
                FS_SMALL,
                c_text_muted(),
            );
        } else if let Some(status) = bw.status.clone() {
            match status {
                BitwardenStatus::MissingCli => {
                    checklist_row(ui, false, "Bitwarden CLI (bw) is not installed yet");
                    field_hint(ui, bitwarden::install_hint());
                }
                BitwardenStatus::SignedOut => {
                    checklist_row(ui, false, "Bitwarden CLI is signed out");
                    field_hint(
                        ui,
                        "Run `bw login` in your terminal, or reconnect from Browse.",
                    );
                }
                BitwardenStatus::Ready { email, unlocked } => {
                    let msg = if email.is_empty() {
                        "Signed in to Bitwarden".to_string()
                    } else if unlocked {
                        format!("Signed in as {email} (unlocked)")
                    } else {
                        format!("Signed in as {email}")
                    };
                    checklist_row(ui, true, &msg);
                }
                BitwardenStatus::Error(err) => {
                    alert_banner(ui, &err, true);
                }
            }
            if ghost_button_icon(ui, ICON_REFRESH, "Re-check", false).clicked() {
                bw.refresh(ctx);
            }
        }
        ui.add_space(6.0);
    }

    if form.is_catalog() {
        // Catalog connectors already know their URL/command; show only essential fields (if any).
        let remote_has_env = form.remote_has_env;
        let remote_has_bearer = form.remote_has_bearer;
        let remote_has_headers = form.remote_has_headers;
        let remote_host = form.remote.as_ref().map(|(_, name)| name.clone());
        let mut changed_idx = Vec::new();
        for (i, field) in form.quick_fields.iter_mut().enumerate() {
            if i > 0 {
                ui.add_space(6.0);
            }
            field_label(ui, &field.label);
            let placeholder = if let Some(host_name) = &remote_host {
                let saved = match &field.target {
                    QuickFieldTarget::Env(_) => remote_has_env,
                    QuickFieldTarget::Bearer => remote_has_bearer,
                    QuickFieldTarget::Header(_) => remote_has_headers,
                };
                if saved {
                    format!("Saved on {host_name} — paste a new value to replace")
                } else {
                    field.placeholder.clone()
                }
            } else {
                field.placeholder.clone()
            };
            let resp = if field.secret {
                settings_password_field(ui, &mut field.value, &placeholder)
            } else {
                settings_text_field(ui, &mut field.value, &placeholder)
            };
            if resp.changed() {
                changed_idx.push(i);
            }
            if !field.help.is_empty() {
                field_hint(ui, &field.help);
            }
        }
        for i in changed_idx {
            form.apply_quick_field_to_config(i);
        }
        if form.quick_fields.is_empty() {
            let hint = if form.config.oauth {
                "Uses browser sign-in. No extra settings are needed unless you want to customize it under Advanced settings."
            } else {
                "Ready to use with its default settings. Open Advanced settings only if you need to change credentials or connection details."
            };
            field_hint(ui, hint);
        }
    } else {
        // Custom server: strict minimum (Name, Type, URL or Command).
        field_label(ui, "Name");
        settings_text_field(ui, &mut form.config.name, "my-server");
        ui.add_space(8.0);
        field_label(ui, "Connection type");
        let transport_idx = usize::from(form.config.transport == McpTransport::Stdio);
        if let Some(picked) = segmented_control(
            ui,
            "edit_mcp_transport",
            &["Web link (HTTP)", "Local app (Command)"],
            transport_idx,
            None,
        ) {
            form.config.transport = if picked == 0 {
                McpTransport::Http
            } else {
                McpTransport::Stdio
            };
        }
        ui.add_space(8.0);
        match form.config.transport {
            McpTransport::Http => {
                field_label(ui, "Server URL");
                settings_text_field(ui, &mut form.config.url, "https://example.com/mcp");
            }
            McpTransport::Stdio => {
                field_label(ui, "Command");
                settings_text_field(ui, &mut form.command_line, "npx -y @org/mcp-server");
                field_hint(ui, "Paste the full command line used to start this server.");
            }
        }
    }

    // 2. Everything technical stays collapsed until the user asks for it.
    ui.add_space(10.0);
    let adv_id = ui.id().with((
        "connector_edit_advanced",
        form.index,
        &form.config.catalog_id,
    ));
    if !crate::ui::chrome::disclosure_row(ui, adv_id, "Advanced settings", false) {
        return;
    }
    ui.add_space(6.0);

    if form.is_catalog() {
        field_label(ui, "Server name");
        settings_text_field(ui, &mut form.config.name, "short name");
        field_hint(ui, "Agents see its tools as mcp_<name>_<tool>.");
        ui.add_space(6.0);
        field_label(ui, "Connection type");
        let transport_idx = usize::from(form.config.transport == McpTransport::Stdio);
        if let Some(picked) = segmented_control(
            ui,
            "edit_catalog_transport",
            &["Web link (HTTP)", "Local app (Command)"],
            transport_idx,
            None,
        ) {
            form.config.transport = if picked == 0 {
                McpTransport::Http
            } else {
                McpTransport::Stdio
            };
        }
        ui.add_space(6.0);
        match form.config.transport {
            McpTransport::Http => {
                field_label(ui, "Server URL");
                settings_text_field(ui, &mut form.config.url, "https://example.com/mcp");
            }
            McpTransport::Stdio => {
                field_label(ui, "Command");
                settings_text_field(ui, &mut form.command_line, "npx -y @org/mcp-server");
            }
        }
        ui.add_space(6.0);
    }

    match form.config.transport {
        McpTransport::Stdio => {
            if let Some((_, host_name)) = &form.remote {
                field_label(
                    ui,
                    &format!("Environment (KEY=VALUE per line, saved on {host_name})"),
                );
                let placeholder = if form.remote_has_env {
                    "Saved — enter KEY=VALUE lines to replace…"
                } else {
                    "API_KEY=…"
                };
                settings_text_area(ui, &mut form.remote_env_draft, placeholder, 2);
            } else {
                field_label(
                    ui,
                    "Environment variables (KEY=VALUE per line, OS keychain)",
                );
                if settings_text_area(ui, &mut form.config.env, "API_KEY=…", 3).changed() {
                    form.sync_quick_fields_from_config();
                }
            }
        }
        McpTransport::Http => {
            if let Some((_, host_name)) = &form.remote {
                field_label(
                    ui,
                    &format!("Bearer token (optional, saved on {host_name})"),
                );
                let placeholder = if form.remote_has_bearer {
                    "Saved — paste a new token to replace…"
                } else {
                    "token"
                };
                settings_password_field(ui, &mut form.remote_bearer_draft, placeholder);
                ui.add_space(6.0);
                field_label(
                    ui,
                    &format!("Extra headers (Name: value per line, saved on {host_name})"),
                );
                let hdr_placeholder = if form.remote_has_headers {
                    "Saved — enter headers to replace…"
                } else {
                    "X-Api-Key: …"
                };
                settings_text_area(ui, &mut form.remote_headers_draft, hdr_placeholder, 2);
            } else {
                field_label(ui, "Bearer token (optional, OS keychain)");
                if settings_password_field(ui, &mut form.config.bearer_token, "token").changed() {
                    form.sync_quick_fields_from_config();
                }
                ui.add_space(6.0);
                field_label(ui, "Extra headers (Name: value per line, OS keychain)");
                if settings_text_area(ui, &mut form.config.headers, "X-Api-Key: …", 2).changed() {
                    form.sync_quick_fields_from_config();
                }
            }
        }
    }

    ui.add_space(6.0);
    field_label(ui, "Call timeout (seconds)");
    let mut timeout = form
        .config
        .timeout_secs
        .map(|t| t.to_string())
        .unwrap_or_default();
    if settings_text_field(
        ui,
        &mut timeout,
        &format!("Default: {DEFAULT_MCP_TIMEOUT_SECS}"),
    )
    .changed()
    {
        form.config.timeout_secs = timeout.trim().parse::<u32>().ok().filter(|t| *t > 0);
    }
}

fn gateway_form_body(ui: &mut Ui, form: &mut InstallForm, gw: &Gateway, gateway_installed: bool) {
    let title = form.server.display_title();
    let (heading, hint) = if gateway_installed {
        (
            format!(
                "{title} is already covered by your {} connection.",
                gw.label
            ),
            format!(
                "Open {} in your browser to link or switch your account, or simply ask an agent to use {title} and follow the sign-in link it gives you.",
                gw.label
            ),
        )
    } else {
        (
            format!(
                "Connect {title} in your browser through {} with one sign-in.",
                gw.label
            ),
            "One connection covers Gmail, Google Drive, Calendar, Docs, Sheets and Slack, with no Google Cloud setup or developer keys."
                .to_string(),
        )
    };
    ui.label(RichText::new(heading).size(FS_SMALL).color(c_text_strong()));
    ui.add_space(4.0);
    field_hint(ui, &hint);
    if form.has_local_self_host() {
        ui.add_space(10.0);
        let id = ui.id().with(("connector_self_host", &form.server.name));
        if crate::ui::chrome::disclosure_row(ui, id, "Advanced: self-host locally", false) {
            ui.add_space(4.0);
            field_hint(
                ui,
                "Prefer running a local server directly on your machine with your own Google Cloud OAuth credentials?",
            );
            ui.add_space(4.0);
            if ghost_button(ui, "Switch to local setup", false).clicked() {
                form.use_self_hosted = true;
                form.error = None;
            }
        }
    }
}

fn quick_connect_body(ui: &mut Ui, form: &InstallForm) {
    server_description(ui, &form.server, 6.0);
    field_hint(
        ui,
        "Your browser will open once to sign in. oxi keeps the connection refreshed automatically.",
    );
}

fn token_fallback_body(ui: &mut Ui, form: &mut InstallForm) {
    ui.label(
        RichText::new(format!(
            "{} uses a personal access token or API key instead of automatic browser sign-in.",
            form.server.display_title()
        ))
        .size(FS_SMALL)
        .color(c_text()),
    );
    ui.add_space(6.0);
    let key = form
        .source()
        .and_then(|s| {
            form.server
                .fields(s)
                .into_iter()
                .find(Field::is_authorization_header)
        })
        .map(|f| f.key)
        .unwrap_or_else(|| TOKEN_KEY.to_string());
    field_label(ui, "Access token or API key");
    let value = form.answers.entry(key).or_default();
    settings_password_field(ui, value, "Paste token here");
    website_link(
        ui,
        &form.server,
        &format!("Open {} to create a token", form.server.publisher()),
    );
}

fn bitwarden_form_body(ui: &mut Ui, ctx: &egui::Context, form: &mut InstallForm) {
    ui.label(
        RichText::new(
            "Bitwarden keeps your vault encrypted on this computer, so it connects locally instead of through a website.",
        )
        .size(FS_SMALL)
        .color(c_text()),
    );
    ui.add_space(8.0);

    let has_npx = connectors::runtime_installed("npx");
    checklist_row(
        ui,
        has_npx,
        if has_npx {
            "Node.js (npx) is ready"
        } else {
            "Node.js (npx) is needed — install from nodejs.org"
        },
    );
    ui.add_space(6.0);

    let Some(bw) = form.bitwarden.as_mut() else {
        return;
    };

    if bw.check_rx.is_some() {
        spinner_row(
            ui,
            13.0,
            "Checking Bitwarden CLI\u{2026}",
            FS_SMALL,
            c_text_muted(),
        );
    } else if let Some(status) = bw.status.clone() {
        match status {
            BitwardenStatus::MissingCli => {
                checklist_row(ui, false, "Bitwarden CLI (bw) is not installed yet");
                ui.add_space(4.0);
                alert_banner(ui, bitwarden::install_hint(), false);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ghost_button_icon(ui, ICON_REFRESH, "Check again", false).clicked() {
                        bw.refresh(ctx);
                    }
                    ui.hyperlink_to(
                        RichText::new("Bitwarden CLI guide").size(FS_TINY),
                        "https://bitwarden.com/help/cli/",
                    );
                });
            }
            BitwardenStatus::SignedOut => {
                checklist_row(ui, true, "Bitwarden CLI (bw) is installed");
                ui.add_space(4.0);
                checklist_row(ui, false, "Sign in to your Bitwarden account once");
                ui.add_space(6.0);
                field_label(ui, "Bitwarden email");
                settings_text_field(ui, &mut bw.email, "you@example.com");
                ui.add_space(4.0);
                field_label(ui, "Master password");
                settings_password_field(ui, &mut bw.password, "Master password");
                field_hint(
                    ui,
                    "Used once to sign in to Bitwarden CLI on this computer. Never saved by oxi.",
                );
                if bw.show_two_step {
                    ui.add_space(6.0);
                    field_label(ui, "Two-step method");
                    if let Some(code) = pill_row(
                        ui,
                        [(0u8, "Authenticator"), (1u8, "Email"), (3u8, "YubiKey")],
                        bw.two_step_method,
                    ) {
                        bw.two_step_method = code;
                    }
                    ui.add_space(4.0);
                    field_label(ui, "Verification code");
                    settings_text_field(ui, &mut bw.two_step_code, "123456");
                }
                if let Some(err) = &bw.login_error {
                    ui.add_space(6.0);
                    alert_banner(ui, err, true);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let signing_in = bw.login_rx.is_some();
                    let label = if signing_in {
                        "Signing in\u{2026}"
                    } else {
                        "Sign in to Bitwarden"
                    };
                    if primary_button(ui, !signing_in, label) {
                        bw.start_login(ctx);
                    }
                    if !bw.show_two_step && ghost_button(ui, "I use 2FA", false).clicked() {
                        bw.show_two_step = true;
                    }
                    if ghost_button_icon(ui, ICON_REFRESH, "Re-check", false).clicked() {
                        bw.refresh(ctx);
                    }
                });
            }
            BitwardenStatus::Ready { email, unlocked } => {
                let label = if email.is_empty() {
                    "Signed in to Bitwarden".to_string()
                } else {
                    format!("Signed in as {email}")
                };
                checklist_row(ui, true, &label);
                ui.add_space(4.0);
                let note = if unlocked {
                    "Your Bitwarden vault is unlocked and ready. Click Connect Bitwarden below."
                } else {
                    "Ready to connect. When an agent needs a password, Bitwarden will ask for your master password in a normal system popup."
                };
                field_hint(ui, note);
            }
            BitwardenStatus::Error(err) => {
                alert_banner(ui, &err, true);
                ui.add_space(4.0);
                if ghost_button_icon(ui, ICON_REFRESH, "Check again", false).clicked() {
                    bw.refresh(ctx);
                }
            }
        }
    }

    // Keep advanced overrides (BW_SESSION, org API keys, self-hosted URL, name, command) tucked away.
    render_advanced_disclosure(ui, form, true);
}

/// What a connector that runs a local command needs on a remote `server`.
fn remote_runtime_hint(connector: &Server, runtime: &str, server: &str) -> String {
    let mut hint = format!(
        "Runs on {server} with `{runtime}`, not on this computer. Make sure `{runtime}` is installed there. {}",
        connectors::runtime_hint(runtime)
    );
    if connector.name == BITWARDEN_CATALOG_ID {
        hint.push_str(&format!(
            " Bitwarden also needs its CLI signed in on {server}: run `bw login` and `bw unlock` there, or add a BW_SESSION key under Advanced settings."
        ));
    }
    hint
}

fn checklist_row(ui: &mut Ui, ok: bool, text: &str) {
    let (icon, color) = if ok {
        (ICON_CHECK_CIRCLE, c_success())
    } else {
        (ICON_WARNING, c_warning_fg())
    };
    ui.label(icon_label_job(icon, text, FS_SMALL, color));
}

fn install_form_body(ui: &mut Ui, form: &mut InstallForm) {
    server_description(ui, &form.server, 8.0);
    if form.options.is_empty() {
        alert_banner(
            ui,
            "oxi cannot run this connector: it only offers a kind of server oxi does not support yet.",
            true,
        );
        return;
    }
    let option = form.options[form.picked].clone();
    if let (Some(runtime), Some(server)) = (option.runtime, form.remote.as_deref()) {
        // Checking this computer would say nothing about the server.
        alert_banner(
            ui,
            &remote_runtime_hint(&form.server, runtime, server),
            false,
        );
    } else if let Some(runtime) = option.runtime {
        let installed = connectors::runtime_installed(runtime);
        if installed {
            checklist_row(ui, true, "Runs locally on this computer (ready)");
        } else {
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

    let fields = form.server.fields(option.source);
    let required: Vec<&Field> = fields.iter().filter(|f| f.is_required_input()).collect();
    for field in &required {
        field_input(ui, field, &mut form.answers);
    }
    if !required.is_empty() {
        website_link(
            ui,
            &form.server,
            &format!("Open {} website", form.server.publisher()),
        );
    }
    if required.is_empty() && option.runtime.is_some() {
        ui.add_space(4.0);
        field_hint(
            ui,
            "No keys or extra setup needed. Click Connect below to enable it.",
        );
    }

    render_advanced_disclosure(ui, form, false);
}

fn render_advanced_disclosure(ui: &mut Ui, form: &mut InstallForm, skip_required: bool) {
    if form.options.is_empty() {
        return;
    }
    ui.add_space(8.0);
    let id = ui.id().with(("connector_advanced", &form.server.name));
    if !crate::ui::chrome::disclosure_row(ui, id, "Advanced settings", false) {
        return;
    }
    ui.add_space(4.0);
    if form.options.len() > 1 {
        field_label(ui, "How to run it");
        let items = form
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| (i, o.label.as_str()));
        if let Some(i) = pill_row(ui, items, form.picked)
            && form.picked != i
        {
            form.picked = i;
            form.error = None;
        }
        ui.add_space(4.0);
    }
    let option = form.options[form.picked].clone();
    mono_tiny(ui, &option.detail);
    ui.add_space(6.0);
    field_label(ui, "Server name");
    settings_text_field(ui, &mut form.name, "short name");
    field_hint(ui, "Agents see its tools as mcp_<name>_<tool>.");

    let fields = form.server.fields(option.source);
    let optional: Vec<&Field> = fields
        .iter()
        .filter(|f| skip_required || !f.is_required_input())
        .collect();
    let declares_auth = fields.iter().any(Field::is_authorization_header);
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
    // Cap huge upstream schemas (e.g. MongoDB's 200+ tuning flags) so Advanced stays usable.
    const MAX_OPTIONAL_SHOWN: usize = 12;
    for field in optional.iter().take(MAX_OPTIONAL_SHOWN) {
        field_input(ui, field, &mut form.answers);
    }
    if optional.len() > MAX_OPTIONAL_SHOWN {
        ui.add_space(4.0);
        field_hint(
            ui,
            &format!(
                "{} more low-level flags can be edited after connecting under Configure → Advanced settings.",
                optional.len() - MAX_OPTIONAL_SHOWN
            ),
        );
    }
    if let Some(field) = &token_field {
        field_input(ui, field, &mut form.answers);
    }
    if let Some(Source::Package(_)) = form.source()
        && let Ok(config) = form.server.build(option.source, &form.name, &form.answers)
    {
        ui.add_space(8.0);
        field_label(ui, "Command");
        let line = std::iter::once(config.command.as_str())
            .chain(config.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        mono_tiny(ui, truncate_with_ellipsis(&line, 400));
    }
}

fn field_input(ui: &mut Ui, field: &Field, answers: &mut BTreeMap<String, String>) {
    ui.add_space(6.0);
    let value = answers.entry(field.key.clone()).or_default();
    let nice_label = field.display_label();
    if field.boolean {
        let mut on = value == "true";
        if toggle(ui, &mut on, nice_label.as_str()).changed() {
            *value = if on { "true".into() } else { String::new() };
        }
    } else {
        let label = if field.required {
            format!("{nice_label} *")
        } else {
            nice_label
        };
        field_label(ui, &label);
        if !field.choices.is_empty() && field.choices.len() <= 6 {
            if let Some(picked) = pill_row(
                ui,
                field.choices.iter().map(|c| (c.as_str(), c.as_str())),
                value.as_str(),
            ) {
                *value = picked.to_string();
            }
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
        field_hint(ui, &truncate_with_ellipsis(&field.help, 240));
    }
}

fn primary_button(ui: &mut Ui, enabled: bool, label: &str) -> bool {
    let response = if enabled {
        ui.add(primary_button_widget(label))
    } else {
        ui.add_enabled(false, primary_button_widget(label))
    };
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn pill_row<T: Copy + PartialEq>(
    ui: &mut Ui,
    items: impl IntoIterator<Item = (T, impl AsRef<str>)>,
    selected: T,
) -> Option<T> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        for (value, label) in items {
            if pill_tab(ui, label.as_ref(), value == selected) {
                picked = Some(value);
            }
        }
    });
    picked
}

fn spinner_row(ui: &mut Ui, size: f32, text: &str, font_size: f32, color: Color32) {
    ui.horizontal(|ui| {
        spinner(ui, size, c_text_muted());
        ui.label(RichText::new(text).size(font_size).color(color));
    });
}

fn muted_tiny(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).size(FS_TINY).color(c_text_muted()));
}

fn mono_tiny(ui: &mut Ui, text: impl Into<String>) {
    ui.label(
        RichText::new(text)
            .size(FS_TINY)
            .monospace()
            .color(c_text_muted()),
    );
}

fn server_description(ui: &mut Ui, server: &Server, space: f32) {
    let desc = server.description.trim();
    if !desc.is_empty() {
        ui.label(RichText::new(desc).size(FS_SMALL).color(c_text()));
        ui.add_space(space);
    }
}

fn website_link(ui: &mut Ui, server: &Server, label: &str) {
    let url = server.website_url.trim();
    if !url.is_empty() {
        ui.add_space(4.0);
        ui.hyperlink_to(RichText::new(label).size(FS_TINY), url);
    }
}

fn server_subtitle(server: &Server, gateway: Option<&Gateway>) -> String {
    gateway.map_or_else(|| server.publisher(), |gw| format!("via {}", gw.label))
}

fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if out.len() < text.len() {
        out.push('\u{2026}');
    }
    out
}

fn job_progress(ui: &mut Ui, stage: &str, browser: Option<&str>) {
    spinner_row(ui, 13.0, stage, FS_SMALL, c_text());
    if let Some(url) = browser {
        ui.horizontal_wrapped(|ui| {
            muted_tiny(ui, "Browser did not open?");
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

enum CardState {
    Available,
    Connected,
    ViaGateway(&'static str),
}

/// Cards in rows of two (one when narrow). Returns the card that was clicked.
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
                let state = if installed.contains(&server.name) {
                    CardState::Connected
                } else if let Some(gw) = connectors::gateway_for(&server.name)
                    && installed.contains(&gw.catalog_id)
                {
                    CardState::ViaGateway(&gw.label)
                } else {
                    CardState::Available
                };
                if connector_card(ui, card_w, server, *featured, state) {
                    clicked = Some(*server);
                }
            }
        });
        ui.add_space(CARD_GAP);
    }
    clicked
}

fn connector_card(
    ui: &mut Ui,
    width: f32,
    server: &Server,
    featured: bool,
    state: CardState,
) -> bool {
    let title = server.display_title();
    let subtitle = server_subtitle(server, connectors::gateway_for(&server.name));
    let kind = server.connect_kind();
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
                                        RichText::new(&subtitle)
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
                                if !featured {
                                    badge(ui, "Community");
                                }
                                let kind_tag = match kind {
                                    ConnectKind::BrowserSignIn | ConnectKind::ViaGateway => {
                                        "Sign in"
                                    }
                                    ConnectKind::ApiKey => "API key",
                                    ConnectKind::Local => "Local",
                                };
                                badge(ui, kind_tag);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let (icon, label, color) = match state {
                                        CardState::Connected => {
                                            (ICON_CHECK, "Connected".into(), c_success())
                                        }
                                        CardState::ViaGateway(gw_label) => {
                                            (ICON_CHECK, format!("Via {gw_label}"), c_success())
                                        }
                                        CardState::Available => {
                                            (ICON_PLUS, "Connect".into(), c_accent())
                                        }
                                    };
                                    ui.add(
                                        egui::Label::new(icon_label_job(
                                            icon, &label, FS_TINY, color,
                                        ))
                                        .selectable(false),
                                    );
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

#[cfg(test)]
mod tests {
    use super::*;

    fn http(name: &str) -> McpServerConfig {
        McpServerConfig {
            name: name.into(),
            transport: McpTransport::Http,
            url: "https://mcp.example.com/mcp".into(),
            ..Default::default()
        }
    }

    #[test]
    fn remote_secrets_leave_the_config_and_go_to_set_secret() {
        let mut config = http("linear");
        config.bearer_token = "tok".into();
        config.headers = "X-Api-Key: k".into();
        let params = take_remote_secrets(&mut config).expect("secrets");
        assert_eq!(params["mcp_server"], "linear");
        assert_eq!(params["bearer_token"], "tok");
        assert_eq!(params["headers"], "X-Api-Key: k");
        assert!(params.get("env").is_none(), "empty secrets are not sent");
        assert!(config.bearer_token.is_empty() && config.headers.is_empty());

        let mut stdio = McpServerConfig {
            name: "bitwarden".into(),
            transport: McpTransport::Stdio,
            command: "npx".into(),
            env: "BW_SESSION=abc".into(),
            ..Default::default()
        };
        let params = take_remote_secrets(&mut stdio).expect("env");
        assert_eq!(params["env"], "BW_SESSION=abc");
        assert!(stdio.env.is_empty());

        assert!(take_remote_secrets(&mut http("open")).is_none());
    }

    #[test]
    fn remote_sign_ins_are_sent_and_forgotten_by_name() {
        let token = McpToken {
            url: "https://mcp.example.com/mcp".into(),
            access_token: "at".into(),
            ..Default::default()
        };
        let saved = remote_sign_in_secret(" notion ", Some(&token));
        assert_eq!(saved["mcp_oauth"], "notion");
        assert_eq!(saved["token"]["access_token"], "at");
        assert_eq!(saved["token"]["url"], "https://mcp.example.com/mcp");
        let back: McpToken = serde_json::from_value(saved["token"].clone()).expect("token");
        assert_eq!(back, token);

        let forgotten = remote_sign_in_secret("notion", None);
        assert_eq!(forgotten["mcp_oauth"], "notion");
        assert!(forgotten["token"].is_null());
    }

    #[test]
    fn outdated_servers_refuse_a_sign_in_before_the_browser_opens() {
        let ctx = egui::Context::default();
        let (tx, _rx) = channel();
        let token_config = McpServerConfig {
            name: "composio".into(),
            transport: McpTransport::Http,
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "tok".into(),
            ..Default::default()
        };
        // A connector with its own token needs no sign-in, so old servers still take it.
        let done = connect(token_config, SignInTarget::OutdatedServer, &tx, &ctx).expect("token");
        assert!(done.token.is_none());

        // One that answers 401 wants a browser sign-in the old server would lose.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        let (tx, rx) = channel();
        let oauth_config = McpServerConfig {
            name: "composio".into(),
            transport: McpTransport::Http,
            url: format!("http://127.0.0.1:{port}/mcp"),
            ..Default::default()
        };
        let refused = connect(oauth_config, SignInTarget::OutdatedServer, &tx, &ctx)
            .err()
            .expect("refused");
        assert_eq!(refused, crate::remote::protocol::OAUTH_SECRETS_OUTDATED);
        assert!(
            rx.try_iter().all(|e| !matches!(e, JobEvent::Browser(_))),
            "no browser for a sign-in the server would drop"
        );
    }

    #[test]
    fn remote_runtimes_are_explained_not_checked_here() {
        let server = Server {
            name: "io.github.example/thing".into(),
            ..Default::default()
        };
        let hint = remote_runtime_hint(&server, "uvx", "build-box");
        assert!(hint.contains("Runs on build-box with `uvx`"));
        assert!(hint.contains("not on this computer"));
        assert!(!hint.contains("bw login"));

        let bitwarden = Server {
            name: BITWARDEN_CATALOG_ID.into(),
            ..Default::default()
        };
        assert!(remote_runtime_hint(&bitwarden, "npx", "build-box").contains("`bw login`"));
    }

    #[test]
    fn command_line_splits_and_joins_with_quotes() {
        let (cmd, args) = split_command_line(r#"npx -y @org/mcp-server --dir "/tmp/my docs""#);
        assert_eq!(cmd, "npx");
        assert_eq!(args, vec!["-y", "@org/mcp-server", "--dir", "/tmp/my docs"]);
        assert_eq!(
            join_command_line(&cmd, &args),
            r#"npx -y @org/mcp-server --dir "/tmp/my docs""#
        );
        assert_eq!(split_command_line("   "), (String::new(), Vec::new()));
    }

    #[test]
    fn env_and_header_helpers_preserve_other_lines() {
        let env = "# comment\nFOO=bar\nBW_SESSION=old\nBAZ=1";
        assert_eq!(get_env_value(env, "BW_SESSION"), "old");
        let updated = set_env_value(env, "BW_SESSION", "new_tok");
        assert_eq!(updated, "# comment\nFOO=bar\nBW_SESSION=new_tok\nBAZ=1");
        let cleared = set_env_value(&updated, "BW_SESSION", "");
        assert_eq!(cleared, "# comment\nFOO=bar\nBAZ=1");
        let added = set_env_value("FOO=bar", "BW_SESSION", "tok");
        assert_eq!(added, "FOO=bar\nBW_SESSION=tok");

        let hdrs = "X-One: 1\nX-Api-Key: old";
        assert_eq!(get_header_value(hdrs, "x-api-key"), "old");
        assert_eq!(
            set_header_value(hdrs, "X-Api-Key", "new"),
            "X-One: 1\nX-Api-Key: new"
        );
        assert_eq!(set_header_value(hdrs, "X-Api-Key", ""), "X-One: 1");
    }

    #[test]
    fn bitwarden_quick_field_exposes_bw_session_cleanly() {
        let cfg = McpServerConfig {
            name: "bitwarden".into(),
            transport: McpTransport::Stdio,
            command: "npx".into(),
            catalog_id: BITWARDEN_CATALOG_ID.into(),
            env: "OTHER=1\nBW_SESSION=abc".into(),
            ..Default::default()
        };
        let fields = build_quick_fields(&cfg);
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].target, QuickFieldTarget::Env("BW_SESSION".into()));
        assert!(fields[0].secret);
        assert_eq!(fields[0].value, "abc");
    }
}
