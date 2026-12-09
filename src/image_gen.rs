//! Image generation: OpenAI-compatible `/v1/images/generations` endpoints (a home AI gateway,
//! LAN/Tailscale servers, the OpenAI API), a local `mflux` CLI, or an SSH host (its HTTP
//! endpoint through a tunnel, or a remote CLI).
//!
//! No egui here: the `/image` command, Settings → Image generation and the agent's
//! `generate_image` tool all call [`generate_image`] and [`probe_server`].

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use crate::compute::TunnelManager;
use crate::settings::{
    IMAGE_GEN_CREDENTIAL_KEY, ImageGenSettings, ImageGenTarget, LlmProviderKind, ProviderConfig,
    parse_size, url_host,
};

/// Swapping a 27B LLM out of RAM and running diffusion takes 20–90 s on a 16 GB Mac.
const GENERATE_TIMEOUT: Duration = Duration::from_secs(300);
/// A CLI loads its model from disk first, so it gets longer than the HTTP request.
const CLI_TIMEOUT: Duration = Duration::from_secs(600);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Default image model on the OpenAI API, used when the configured one is oxi's local default.
const OPENAI_IMAGE_MODEL: &str = "gpt-image-1";
/// Folder (under `<workspace>/.oxi/`) generated images are saved in.
pub const GENERATED_DIR: &str = "generated-images";

/// Local CLI names tried in order when no binary is configured.
const CLI_CANDIDATES: [&str; 3] = [
    "mflux-generate-flux2",
    "mflux-generate-z-image-turbo",
    "mflux-generate",
];

// ── Endpoint normalization ────────────────────────────────────────────────────────────────

/// Normalize what a user types for an OpenAI-compatible server into `http(s)://host[:port]/v1`:
/// `100.121.160.28:8080`, `manus-mac-mini`, `http://host:8080`, `https://api.openai.com/v1/`.
/// A missing scheme becomes `http://` (`https://` for well-known public API hosts), a missing
/// port on plain-http shorthand gets `default_port`, an empty path gets `/v1`; an existing path
/// is kept. Endpoint suffixes pasted by mistake (`/chat/completions`, `/images/generations`,
/// `/models`) are dropped.
pub fn normalize_openai_base_url(raw: &str, default_port: u16) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    let (scheme, rest, had_scheme) = match raw.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest, true),
        None => (String::new(), raw, false),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let authority = authority.trim();
    let host = url_host(authority);
    let scheme = if had_scheme {
        scheme
    } else if is_public_api_host(&host) {
        "https".to_string()
    } else {
        "http".to_string()
    };
    let has_port = if authority.starts_with('[') {
        authority.contains("]:")
    } else {
        authority.contains(':')
    };
    let authority = if !had_scheme && !has_port && scheme == "http" && default_port != 0 {
        format!("{authority}:{default_port}")
    } else {
        authority.to_string()
    };
    let mut path = path.trim_end_matches('/').to_string();
    for suffix in [
        "/chat/completions",
        "/images/generations",
        "/completions",
        "/models",
    ] {
        if let Some(stripped) = path.strip_suffix(suffix) {
            path = stripped.trim_end_matches('/').to_string();
            break;
        }
    }
    if path.is_empty() {
        path = "/v1".to_string();
    }
    format!("{scheme}://{authority}{path}")
}

fn is_public_api_host(host: &str) -> bool {
    matches!(
        host,
        "api.openai.com" | "openrouter.ai" | "api.together.xyz" | "api.fireworks.ai"
    )
}

fn is_openai_api(base_url: &str) -> bool {
    url_host(base_url) == "api.openai.com"
}

/// `scheme://authority` of a URL (no path).
fn url_root(base_url: &str) -> String {
    let (scheme, rest) = base_url.split_once("://").unwrap_or(("http", base_url));
    let authority = rest.split('/').next().unwrap_or(rest);
    format!("{scheme}://{authority}")
}

fn gateway_status_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/gateway/status")
    } else {
        format!("{}/v1/gateway/status", url_root(base))
    }
}

// ── Configuration snapshot ────────────────────────────────────────────────────────────────

/// Everything a generation needs, captured from settings when a run starts: the image
/// settings, the chat provider `Auto` reuses, and the tunnel manager for SSH targets.
#[derive(Clone)]
pub struct ImageGenContext {
    pub settings: ImageGenSettings,
    /// The chat's provider config, reused by [`ImageGenTarget::Auto`].
    pub active_provider: Option<ProviderConfig>,
    pub tunnels: Option<TunnelManager>,
}

impl std::fmt::Debug for ImageGenContext {
    // Hand-written so the API key never lands in a log line.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageGenContext")
            .field("enabled", &self.settings.enabled)
            .field("target", &self.settings.target)
            .field("model", &self.settings.model)
            .field(
                "active_provider",
                &self.active_provider.as_ref().map(|p| p.provider),
            )
            .finish_non_exhaustive()
    }
}

impl ImageGenContext {
    pub fn new(
        settings: ImageGenSettings,
        active_provider: Option<ProviderConfig>,
        tunnels: Option<TunnelManager>,
    ) -> Self {
        Self {
            settings,
            active_provider,
            tunnels,
        }
    }
}

/// Providers whose server speaks OpenAI HTTP, so `Auto` can ask it for images.
pub fn provider_serves_openai_http(kind: LlmProviderKind) -> bool {
    matches!(
        kind,
        LlmProviderKind::LlamaCpp
            | LlmProviderKind::Ollama
            | LlmProviderKind::LmStudio
            | LlmProviderKind::OpenAi
            | LlmProviderKind::LocalHf
            | LlmProviderKind::RemoteHf
    )
}

/// Where an HTTP generation goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpEndpoint {
    /// A URL reachable directly.
    Direct {
        base_url: String,
        api_key: String,
        allow_self_signed: bool,
    },
    /// The chat provider's runtime behind its SSH tunnel.
    ProviderTunnel { provider: LlmProviderKind },
    /// The image settings' own SSH host, tunnelled to `remote_runtime_port`.
    ImageTunnel,
}

/// How a request will be served, resolved from settings without any I/O.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedTarget {
    Http(HttpEndpoint),
    LocalCli,
    RemoteCli,
}

/// Resolve the target, or say what to configure.
pub fn resolve_target(
    settings: &ImageGenSettings,
    active: Option<&ProviderConfig>,
) -> Result<ResolvedTarget, String> {
    match settings.target {
        ImageGenTarget::Auto => {
            if let Some(cfg) = active.filter(|c| provider_serves_openai_http(c.provider)) {
                if cfg.ssh_config().is_some() {
                    return Ok(ResolvedTarget::Http(HttpEndpoint::ProviderTunnel {
                        provider: cfg.provider,
                    }));
                }
                let base_url = cfg.effective_base_url();
                let api_key = first_non_empty(&settings.api_key, &cfg.api_key);
                return Ok(ResolvedTarget::Http(HttpEndpoint::Direct {
                    allow_self_signed: settings
                        .allow_self_signed_tls
                        .unwrap_or_else(|| cfg.allows_self_signed_tls()),
                    api_key: with_env_fallback(api_key, &base_url),
                    base_url,
                }));
            }
            direct_from_settings(settings).ok_or_else(|| {
                "The active model provider doesn't serve images over HTTP. Set a server address \
                 in Settings → Image generation, or pick Direct URL / Remote SSH / Local CLI."
                    .to_string()
            })
        }
        ImageGenTarget::DirectUrl => direct_from_settings(settings).ok_or_else(|| {
            "Set the image server address in Settings → Image generation \
             (for example 100.121.160.28:8080)."
                .to_string()
        }),
        ImageGenTarget::LocalCli => Ok(ResolvedTarget::LocalCli),
        ImageGenTarget::RemoteSsh => {
            if !settings.ssh_configured() {
                return Err(
                    "Set the SSH host in Settings → Image generation → Remote SSH.".to_string(),
                );
            }
            Ok(if settings.cli_binary.trim().is_empty() {
                ResolvedTarget::Http(HttpEndpoint::ImageTunnel)
            } else {
                ResolvedTarget::RemoteCli
            })
        }
    }
}

fn direct_from_settings(settings: &ImageGenSettings) -> Option<ResolvedTarget> {
    let base_url = normalize_openai_base_url(
        &settings.base_url,
        crate::settings::DEFAULT_IMAGE_GATEWAY_PORT,
    );
    if base_url.is_empty() {
        return None;
    }
    Some(ResolvedTarget::Http(HttpEndpoint::Direct {
        allow_self_signed: settings.allows_self_signed_tls_for(&base_url),
        api_key: with_env_fallback(settings.api_key.trim().to_string(), &base_url),
        base_url,
    }))
}

fn first_non_empty(a: &str, b: &str) -> String {
    let a = a.trim();
    if a.is_empty() { b.trim() } else { a }.to_string()
}

/// The OpenAI API needs a key; take `OPENAI_API_KEY` when none is configured.
fn with_env_fallback(key: String, base_url: &str) -> String {
    if key.is_empty() && is_openai_api(base_url) {
        std::env::var("OPENAI_API_KEY").unwrap_or_default()
    } else {
        key
    }
}

/// One line for Settings and errors: where images go right now.
pub fn describe_target(settings: &ImageGenSettings, active: Option<&ProviderConfig>) -> String {
    match resolve_target(settings, active) {
        Err(e) => e,
        Ok(ResolvedTarget::Http(HttpEndpoint::Direct { base_url, .. })) => {
            match (settings.target, active) {
                (ImageGenTarget::Auto, Some(cfg)) if provider_serves_openai_http(cfg.provider) => {
                    format!("Using {} \u{2192} {base_url}", cfg.provider.label())
                }
                _ => format!("Using {base_url}"),
            }
        }
        Ok(ResolvedTarget::Http(HttpEndpoint::ProviderTunnel { provider })) => {
            let host = active
                .and_then(|c| c.ssh_config())
                .map(|s| s.host.clone())
                .unwrap_or_default();
            format!(
                "Using {} through its SSH tunnel to {host}",
                provider.label()
            )
        }
        Ok(ResolvedTarget::Http(HttpEndpoint::ImageTunnel)) => format!(
            "SSH tunnel to {}:{}",
            settings.ssh.host.trim(),
            settings.ssh.remote_runtime_port
        ),
        Ok(ResolvedTarget::LocalCli) => match find_local_cli(settings) {
            Some(cli) => format!("Local CLI {}", cli.program.display()),
            None => "Local CLI: mflux not found (install mflux or set the binary path)".into(),
        },
        Ok(ResolvedTarget::RemoteCli) => format!(
            "`{}` on {} over SSH",
            settings.cli_binary.trim(),
            settings.ssh.host.trim()
        ),
    }
}

// ── Requests and results ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageGenRequest {
    pub prompt: String,
    pub model: Option<String>,
    pub size: Option<String>,
    pub steps: Option<u32>,
    pub seed: Option<u64>,
    /// Absolute path to save to; `None` picks [`default_output_path`].
    pub output_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageGenOutput {
    pub path: PathBuf,
    /// `file://` URI (percent-encoded) for a Markdown image.
    pub file_uri: String,
    pub model: String,
    pub size: String,
    pub elapsed_ms: u64,
    pub revised_prompt: Option<String>,
    pub bytes_len: usize,
}

impl ImageGenOutput {
    /// `![alt](file://…)` for the chat transcript.
    pub fn markdown_image(&self, alt: &str) -> String {
        format!("![{}]({})", markdown_alt(alt), self.file_uri)
    }

    /// Seconds with one decimal, e.g. `"12.4"`.
    pub fn elapsed_secs(&self) -> String {
        format!("{:.1}", self.elapsed_ms as f64 / 1000.0)
    }
}

/// The values a request resolves to after defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Params {
    prompt: String,
    model: String,
    size: String,
    width: u32,
    height: u32,
    steps: u32,
    seed: Option<u64>,
}

fn resolve_params(settings: &ImageGenSettings, req: &ImageGenRequest) -> Result<Params, String> {
    let prompt = req.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err("The image prompt is empty.".into());
    }
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| settings.effective_model())
        .to_string();
    let size = req
        .size
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| settings.effective_size())
        .to_string();
    let (width, height) =
        parse_size(&size).ok_or_else(|| format!("Invalid size `{size}`; use WIDTHxHEIGHT."))?;
    let steps = req
        .steps
        .filter(|s| *s > 0)
        .unwrap_or_else(|| settings.effective_steps())
        .min(crate::settings::IMAGE_STEPS_MAX);
    Ok(Params {
        prompt,
        model,
        size: format!("{width}x{height}"),
        width,
        height,
        steps,
        seed: req.seed,
    })
}

/// Request body for `POST /images/generations`. The OpenAI API rejects parameters it doesn't
/// know, so `steps`/`seed` are left out there, and `response_format` is sent only to DALL·E
/// (gpt-image models always answer in base64 and reject the field).
fn request_body(params: &Params, base_url: &str) -> Value {
    let openai = is_openai_api(base_url);
    let mut body = json!({
        "prompt": params.prompt,
        "model": params.model,
        "size": params.size,
        "n": 1,
    });
    if !openai || params.model.starts_with("dall-e") {
        body["response_format"] = json!("b64_json");
    }
    if !openai {
        body["steps"] = json!(params.steps);
        if let Some(seed) = params.seed {
            body["seed"] = json!(seed);
        }
    }
    body
}

/// The model to send: the OpenAI API doesn't know oxi's local default, so use its own.
fn model_for_endpoint(model: &str, base_url: &str) -> String {
    if is_openai_api(base_url) && model == crate::settings::DEFAULT_IMAGE_MODEL {
        OPENAI_IMAGE_MODEL.to_string()
    } else {
        model.to_string()
    }
}

/// Image data from a generations response.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ImagePayload {
    Base64(String),
    Url(String),
}

fn parse_generation_response(body: &Value) -> Result<(ImagePayload, Option<String>), String> {
    if let Some(msg) = api_error_message(body) {
        return Err(msg);
    }
    let first = body
        .get("data")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .ok_or_else(|| "The server's answer has no image (`data` is empty).".to_string())?;
    let revised = first
        .get("revised_prompt")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    if let Some(b64) = first.get("b64_json").and_then(Value::as_str) {
        return Ok((ImagePayload::Base64(b64.to_string()), revised));
    }
    if let Some(url) = first.get("url").and_then(Value::as_str) {
        return Ok((ImagePayload::Url(url.to_string()), revised));
    }
    Err("The server's answer has neither `b64_json` nor `url`.".into())
}

fn api_error_message(body: &Value) -> Option<String> {
    let err = body.get("error")?;
    Some(
        err.get("message")
            .and_then(Value::as_str)
            .or_else(|| err.as_str())
            .unwrap_or("unknown error")
            .to_string(),
    )
}

fn decode_base64(data: &str) -> Result<Vec<u8>, String> {
    let data = data
        .split_once(";base64,")
        .map_or(data, |(_, rest)| rest)
        .trim();
    let cleaned: String = data.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .map_err(|e| format!("Could not decode the image data: {e}"))
}

fn http_client(timeout: Duration, allow_self_signed: bool) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(10))
        .tls_danger_accept_invalid_certs(allow_self_signed)
        .build()
        .map_err(|e| format!("HTTP client: {e}"))
}

/// Short, readable error from a failed request.
fn request_error(e: &reqwest::Error, url: &str) -> String {
    if e.is_timeout() {
        format!("{url} did not answer in time.")
    } else if e.is_connect() {
        format!("Could not connect to {url}. Is the server running and reachable?")
    } else {
        format!("Request to {url} failed: {e}")
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}\u{2026}", s.chars().take(max).collect::<String>())
    }
}

// ── Generation ────────────────────────────────────────────────────────────────────────────

/// Generate one image and save it. `workspace` (a local folder) decides the default output
/// location; see [`default_output_path`].
pub async fn generate_image(
    ctx: &ImageGenContext,
    req: &ImageGenRequest,
    workspace: Option<&Path>,
) -> Result<ImageGenOutput, String> {
    let settings = &ctx.settings;
    if !settings.enabled {
        return Err("Image generation is turned off in Settings → Image generation.".into());
    }
    let mut params = resolve_params(settings, req)?;
    let started = Instant::now();
    let target = resolve_target(settings, ctx.active_provider.as_ref())?;
    let (bytes, revised) = match target {
        ResolvedTarget::Http(endpoint) => {
            let (base_url, api_key, allow_self_signed) = endpoint_url(ctx, endpoint).await?;
            params.model = model_for_endpoint(&params.model, &base_url);
            generate_http(&base_url, &api_key, allow_self_signed, &params).await?
        }
        ResolvedTarget::LocalCli => (generate_local_cli(settings, &params).await?, None),
        ResolvedTarget::RemoteCli => (generate_remote_cli(settings, &params).await?, None),
    };
    let path = match &req.output_path {
        Some(p) => p.clone(),
        None => default_output_path(workspace, &params.prompt, image_extension(&bytes)),
    };
    save_image(&path, &bytes, workspace)?;
    Ok(ImageGenOutput {
        file_uri: file_uri(&path),
        path,
        model: params.model,
        size: params.size,
        elapsed_ms: started.elapsed().as_millis() as u64,
        revised_prompt: revised,
        bytes_len: bytes.len(),
    })
}

/// `(base_url, api_key, allow_self_signed)` for an HTTP endpoint, opening tunnels as needed.
async fn endpoint_url(
    ctx: &ImageGenContext,
    endpoint: HttpEndpoint,
) -> Result<(String, String, bool), String> {
    match endpoint {
        HttpEndpoint::Direct {
            base_url,
            api_key,
            allow_self_signed,
        } => Ok((base_url, api_key, allow_self_signed)),
        HttpEndpoint::ProviderTunnel { .. } => {
            let cfg = ctx
                .active_provider
                .as_ref()
                .ok_or("No active provider to tunnel to.")?;
            let tunnels = ctx
                .tunnels
                .as_ref()
                .ok_or("SSH tunnels are not available here.")?;
            let base_url = crate::compute::resolve_base_url(cfg, tunnels).await?;
            let key = first_non_empty(&ctx.settings.api_key, &cfg.api_key);
            Ok((base_url, key, false))
        }
        HttpEndpoint::ImageTunnel => {
            let tunnels = ctx
                .tunnels
                .as_ref()
                .ok_or("SSH tunnels are not available here.")?;
            let password = ssh_password();
            let port = tunnels
                .ensure_tunnel(IMAGE_GEN_CREDENTIAL_KEY, &ctx.settings.ssh, &password)
                .await
                .map_err(|e| e.to_string())?;
            Ok((
                format!("http://127.0.0.1:{port}/v1"),
                ctx.settings.api_key.trim().to_string(),
                false,
            ))
        }
    }
}

/// `(base_url, api_key, allow_self_signed)` of the HTTP server the settings resolve to, with
/// tunnels opened; an error for the CLI sources, which have no server to ask.
pub async fn resolve_http_endpoint(
    ctx: &ImageGenContext,
) -> Result<(String, String, bool), String> {
    match resolve_target(&ctx.settings, ctx.active_provider.as_ref())? {
        ResolvedTarget::Http(endpoint) => endpoint_url(ctx, endpoint).await,
        ResolvedTarget::LocalCli | ResolvedTarget::RemoteCli => Err(
            "This source runs a CLI rather than a server; use \"Generate test image\" to try it."
                .into(),
        ),
    }
}

/// The saved SSH password for the image host (empty when keys are used).
pub fn ssh_password() -> String {
    crate::compute::load_ssh_credentials()
        .get(IMAGE_GEN_CREDENTIAL_KEY)
        .unwrap_or_default()
        .to_string()
}

async fn generate_http(
    base_url: &str,
    api_key: &str,
    allow_self_signed: bool,
    params: &Params,
) -> Result<(Vec<u8>, Option<String>), String> {
    let url = format!("{}/images/generations", base_url.trim_end_matches('/'));
    let client = http_client(GENERATE_TIMEOUT, allow_self_signed)?;
    let mut request = client.post(&url).json(&request_body(params, base_url));
    if !api_key.is_empty() {
        request = request.bearer_auth(api_key);
    }
    let response = request.send().await.map_err(|e| request_error(&e, &url))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| format!("Reading the answer from {url} failed: {e}"))?;
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() {
        let detail = api_error_message(&body).unwrap_or_else(|| truncate_chars(text.trim(), 300));
        return Err(if status.as_u16() == 404 {
            format!(
                "{url} returned 404: this server has no image endpoint. Point image generation \
                 at an AI gateway or another OpenAI-compatible image server. {detail}"
            )
        } else {
            format!("Image server returned {status}: {detail}")
        });
    }
    let (payload, revised) = parse_generation_response(&body)?;
    let bytes = match payload {
        ImagePayload::Base64(b64) => decode_base64(&b64)?,
        ImagePayload::Url(u) if u.starts_with("data:") => decode_base64(&u)?,
        ImagePayload::Url(u) => {
            let response = client
                .get(&u)
                .send()
                .await
                .map_err(|e| request_error(&e, &u))?;
            if !response.status().is_success() {
                return Err(format!(
                    "Downloading the image failed: {}",
                    response.status()
                ));
            }
            response
                .bytes()
                .await
                .map_err(|e| format!("Downloading the image failed: {e}"))?
                .to_vec()
        }
    };
    ensure_image(&bytes)?;
    Ok((bytes, revised))
}

fn ensure_image(bytes: &[u8]) -> Result<(), String> {
    image::guess_format(bytes)
        .map(|_| ())
        .map_err(|_| "The server sent data that is not an image.".to_string())
}

/// `png`, `jpg` or `webp` by content (PNG when unknown).
fn image_extension(bytes: &[u8]) -> &'static str {
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Jpeg) => "jpg",
        Ok(image::ImageFormat::WebP) => "webp",
        _ => "png",
    }
}

// ── CLI generation ────────────────────────────────────────────────────────────────────────

/// A located CLI: the program plus any arguments typed after it in settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliCommand {
    pub program: PathBuf,
    pub extra_args: Vec<String>,
}

fn expand_home(s: &str) -> PathBuf {
    match s.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map_or_else(|| PathBuf::from(s), |h| h.join(rest)),
        None => PathBuf::from(s),
    }
}

/// Split a configured command into program and arguments. A value naming an existing file is
/// taken whole, so a path with spaces needs no quoting.
fn split_cli(configured: &str) -> Option<(String, Vec<String>)> {
    let configured = configured.trim();
    if configured.is_empty() {
        return None;
    }
    if expand_home(configured).is_file() {
        return Some((configured.to_string(), Vec::new()));
    }
    let mut parts = configured.split_whitespace().map(str::to_string);
    let program = parts.next()?;
    Some((program, parts.collect()))
}

pub(crate) fn find_on_path(name: &str, path_var: &str) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|d| d.is_absolute())
        .flat_map(|d| {
            let exts: &[&str] = if cfg!(windows) {
                &["", ".exe", ".cmd", ".bat"]
            } else {
                &[""]
            };
            exts.iter()
                .map(|ext| d.join(format!("{name}{ext}")))
                .collect::<Vec<_>>()
        })
        .find(|p| p.is_file())
}

/// The process `PATH` plus the login shell's and common install folders (Finder-launched apps
/// see a minimal `PATH`).
pub(crate) fn search_path() -> String {
    let mut parts: Vec<PathBuf> = Vec::new();
    if let Some(p) = crate::shell_env::vars().get("PATH") {
        parts.extend(std::env::split_paths(p));
    }
    if let Some(p) = std::env::var_os("PATH") {
        parts.extend(std::env::split_paths(&p));
    }
    if let Some(home) = dirs::home_dir() {
        parts.push(home.join("ai-gateway/.venv/bin"));
        parts.push(home.join(".local/bin"));
    }
    parts.push(PathBuf::from("/opt/homebrew/bin"));
    parts.push(PathBuf::from("/usr/local/bin"));
    std::env::join_paths(parts)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// The local CLI to run: the configured one, else the first installed candidate (preferring
/// `z-image-turbo` for a z-image model). Blocking (filesystem and login-shell `PATH`).
pub fn find_local_cli(settings: &ImageGenSettings) -> Option<CliCommand> {
    let path_var = search_path();
    if let Some((program, extra_args)) = split_cli(&settings.cli_binary) {
        let expanded = expand_home(&program);
        let program = if expanded.is_absolute() || program.contains('/') {
            expanded
        } else {
            find_on_path(&program, &path_var).unwrap_or(expanded)
        };
        return Some(CliCommand {
            program,
            extra_args,
        });
    }
    let mut candidates: Vec<&str> = CLI_CANDIDATES.to_vec();
    if settings.effective_model().contains("z-image") {
        candidates.sort_by_key(|c| !c.contains("z-image"));
    }
    candidates
        .into_iter()
        .find_map(|name| find_on_path(name, &path_var))
        .map(|program| CliCommand {
            program,
            extra_args: Vec::new(),
        })
}

/// Arguments for an `mflux-generate*` run writing to `output`.
fn cli_args(
    settings: &ImageGenSettings,
    params: &Params,
    program: &str,
    output: &str,
) -> Vec<String> {
    let mut args = vec![
        "--prompt".to_string(),
        params.prompt.clone(),
        "--width".to_string(),
        params.width.to_string(),
        "--height".to_string(),
        params.height.to_string(),
        "--steps".to_string(),
        params.steps.to_string(),
    ];
    if let Some(seed) = params.seed {
        args.extend(["--seed".to_string(), seed.to_string()]);
    }
    let local_model = settings.local_model_path.trim();
    let bin = Path::new(program)
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    // The generic `mflux-generate` needs a model; the per-family CLIs know theirs.
    if !local_model.is_empty() {
        args.extend(["--model".to_string(), local_model.to_string()]);
    } else if bin == "mflux-generate" {
        args.extend(["--model".to_string(), params.model.clone()]);
    }
    args.extend(["--output".to_string(), output.to_string()]);
    args
}

async fn generate_local_cli(
    settings: &ImageGenSettings,
    params: &Params,
) -> Result<Vec<u8>, String> {
    let settings_owned = settings.clone();
    let cli = tokio::task::spawn_blocking(move || find_local_cli(&settings_owned))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| {
            "No mflux CLI found. Install mflux (`uv tool install mflux`) or set the binary path \
             in Settings → Image generation → Local CLI."
                .to_string()
        })?;
    let tmp_dir = std::env::temp_dir().join(format!("oxi-image-{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("Temp folder: {e}"))?;
    let output = crate::fsutil::unique_temp_path(&tmp_dir, "img", "png");
    let _cleanup = crate::fsutil::RemoveOnDrop::new(&output);
    let program = cli.program.to_string_lossy().to_string();
    let mut cmd = tokio::process::Command::new(&cli.program);
    crate::shell_env::apply_async(&mut cmd).await;
    cmd.args(&cli.extra_args)
        .args(cli_args(
            settings,
            params,
            &program,
            &output.to_string_lossy(),
        ))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // No console window for the CLI on a Windows GUI process.
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {program}: {e}"))?;
    let out = tokio::time::timeout(CLI_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| format!("{program} took longer than {} s.", CLI_TIMEOUT.as_secs()))?
        .map_err(|e| format!("{program} failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "{program} exited with {}: {}",
            out.status,
            truncate_chars(last_lines(&stderr, 6).trim(), 600)
        ));
    }
    let bytes = std::fs::read(&output)
        .map_err(|e| format!("{program} finished but wrote no image ({e})."))?;
    ensure_image(&bytes)?;
    Ok(bytes)
}

fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Quote a remote path, keeping a leading `~/` expandable.
fn sh_quote_path(s: &str) -> String {
    match s.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{}", sh_quote(rest)),
        None => sh_quote(s),
    }
}

/// Shell script run on the SSH host: generate into a temp folder, print the PNG as base64.
fn remote_cli_script(settings: &ImageGenSettings, params: &Params) -> String {
    let (program, extra) =
        split_cli(&settings.cli_binary).unwrap_or_else(|| (CLI_CANDIDATES[0].to_string(), vec![]));
    let mut words = vec![sh_quote_path(&program)];
    words.extend(extra.iter().map(|a| sh_quote(a)));
    words.extend(
        cli_args(settings, params, &program, "__OUT__")
            .iter()
            .map(|a| {
                if a == "__OUT__" {
                    "\"$tmp/out.png\"".to_string()
                } else {
                    sh_quote(a)
                }
            }),
    );
    format!(
        "set -eu\n\
         export PATH=\"$HOME/ai-gateway/.venv/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\"\n\
         tmp=$(mktemp -d 2>/dev/null || mktemp -d -t oxi-img)\n\
         trap 'rm -rf \"$tmp\"' EXIT\n\
         {} >&2\n\
         base64 < \"$tmp/out.png\"\n",
        words.join(" ")
    )
}

async fn generate_remote_cli(
    settings: &ImageGenSettings,
    params: &Params,
) -> Result<Vec<u8>, String> {
    let script = remote_cli_script(settings, params);
    let password = ssh_password();
    let run = crate::compute::ssh_exec(IMAGE_GEN_CREDENTIAL_KEY, &settings.ssh, &password, &script);
    let out = tokio::time::timeout(CLI_TIMEOUT, run)
        .await
        .map_err(|_| {
            format!(
                "The remote CLI took longer than {} s.",
                CLI_TIMEOUT.as_secs()
            )
        })?
        .map_err(|e| e.to_string())?;
    if out.status != 0 {
        return Err(format!(
            "Remote image command failed (exit {}): {}",
            out.status,
            truncate_chars(last_lines(&out.stderr, 6).trim(), 600)
        ));
    }
    let bytes = decode_base64(&out.stdout)?;
    ensure_image(&bytes)?;
    Ok(bytes)
}

// ── Saving ────────────────────────────────────────────────────────────────────────────────

/// Up to 40 characters of lowercase words from the prompt, joined by `-`.
pub fn prompt_slug(prompt: &str) -> String {
    let mut slug = String::new();
    for word in prompt
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let word: String = word
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if word.is_empty() {
            continue;
        }
        if slug.len() + word.len() + 1 > 40 {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&word);
    }
    if slug.is_empty() {
        "image".to_string()
    } else {
        slug
    }
}

/// Folder images are saved in: `<workspace>/.oxi/generated-images`, or the app data folder
/// when there is no local workspace.
pub fn output_dir(workspace: Option<&Path>) -> PathBuf {
    match workspace.filter(|w| w.is_dir()) {
        Some(ws) => ws.join(".oxi").join(GENERATED_DIR),
        None => crate::app_dirs::data_dir().join(GENERATED_DIR),
    }
}

/// `img-<timestamp>-<slug>.<ext>` in [`output_dir`], never an existing file.
pub fn default_output_path(workspace: Option<&Path>, prompt: &str, ext: &str) -> PathBuf {
    let dir = output_dir(workspace);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let base = format!("img-{stamp}-{}", prompt_slug(prompt));
    let mut path = dir.join(format!("{base}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base}-{n}.{ext}"));
        n += 1;
    }
    path
}

/// Make sure `<workspace>/.oxi/.gitignore` ignores the generated images.
fn ensure_gitignore(workspace: &Path) -> Result<(), String> {
    let path = workspace.join(".oxi").join(".gitignore");
    let line = format!("{GENERATED_DIR}/");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    if existing
        .lines()
        .any(|l| l.trim() == line || l.trim() == GENERATED_DIR)
    {
        return Ok(());
    }
    let mut content = existing;
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(&line);
    content.push('\n');
    crate::fsutil::write_atomic(&path, content.as_bytes())
}

fn save_image(path: &Path, bytes: &[u8], workspace: Option<&Path>) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    if let Some(ws) = workspace.filter(|ws| path.starts_with(ws.join(".oxi").join(GENERATED_DIR))) {
        // Not fatal: the image is still useful without the ignore rule.
        if let Err(e) = ensure_gitignore(ws) {
            log::warn!("image_gen: could not update .oxi/.gitignore: {e}");
        }
    }
    crate::fsutil::write_atomic(path, bytes)
        .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

/// Percent-encoded `file://` URI (spaces and parentheses escaped, so Markdown keeps it whole).
pub fn file_uri(path: &Path) -> String {
    let uri = url::Url::from_file_path(path)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| format!("file://{}", path.display().to_string().replace(' ', "%20")));
    uri.replace('(', "%28").replace(')', "%29")
}

/// Markdown alt text: one line, no brackets, at most 120 characters.
pub fn markdown_alt(prompt: &str) -> String {
    let flat: String = prompt
        .chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            '[' | ']' => ' ',
            c => c,
        })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&flat, 120)
}

/// `path` relative to `workspace` when inside it, else absolute.
pub fn display_path(path: &Path, workspace: Option<&Path>) -> String {
    workspace
        .and_then(|ws| path.strip_prefix(ws).ok())
        .map(|rel| rel.display().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

// ── Server probe ──────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageModelInfo {
    pub id: String,
    pub ready: Option<bool>,
    pub default_steps: Option<u32>,
    pub default_size: Option<String>,
    pub description: Option<String>,
}

/// `GET /v1/gateway/status` of the AI gateway.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GatewayStatus {
    pub status: String,
    pub gateway: String,
    /// `llm`, `image` or `switching`.
    pub mode: String,
    pub llm_state: String,
    pub image_state: String,
    pub llm_model: String,
    pub image_models: Vec<ImageModelInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerProbeResult {
    pub base_url: String,
    pub chat_models: Vec<String>,
    pub image_models: Vec<ImageModelInfo>,
    pub gateway: Option<GatewayStatus>,
    /// The AI gateway answered: it pauses the LLM while generating images.
    pub auto_swap: bool,
    pub latency_ms: u64,
    /// `/models` failed although the gateway answered (shown as a warning).
    pub models_error: Option<String>,
}

impl ServerProbeResult {
    pub fn has_images(&self) -> bool {
        !self.image_models.is_empty()
    }

    pub fn mode(&self) -> Option<&str> {
        self.gateway
            .as_ref()
            .map(|g| g.mode.as_str())
            .filter(|m| !m.is_empty())
    }

    /// One line: "Connected · 3 models · 42 ms".
    pub fn summary(&self) -> String {
        let total = self.chat_models.len() + self.image_models.len();
        let mut s = format!(
            "Connected \u{00b7} {total} model{} \u{00b7} {} ms",
            if total == 1 { "" } else { "s" },
            self.latency_ms
        );
        if let Some(mode) = self.mode() {
            s.push_str(&format!(" \u{00b7} gateway mode: {mode}"));
        }
        s
    }
}

fn str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn parse_image_model(v: &Value) -> Option<ImageModelInfo> {
    let id = match v {
        Value::String(s) => s.clone(),
        _ => v.get("id").and_then(Value::as_str)?.to_string(),
    };
    Some(ImageModelInfo {
        id,
        ready: v.get("ready").and_then(Value::as_bool),
        default_steps: v
            .get("default_steps")
            .and_then(Value::as_u64)
            .map(|n| n as u32),
        default_size: v
            .get("default_size")
            .and_then(Value::as_str)
            .map(str::to_string),
        description: v
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// Parse the gateway's status JSON; `None` when it doesn't look like the gateway.
pub fn parse_gateway_status(v: &Value) -> Option<GatewayStatus> {
    let obj = v.as_object()?;
    if !["gateway", "mode", "llm_state", "image_models"]
        .iter()
        .any(|k| obj.contains_key(*k))
    {
        return None;
    }
    Some(GatewayStatus {
        status: str_field(v, "status"),
        gateway: str_field(v, "gateway"),
        mode: str_field(v, "mode"),
        llm_state: str_field(v, "llm_state"),
        image_state: str_field(v, "image_state"),
        llm_model: str_field(v, "llm_model"),
        image_models: v
            .get("image_models")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(parse_image_model).collect())
            .unwrap_or_default(),
    })
}

fn is_image_model_entry(v: &Value) -> bool {
    let typed = v
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("image"));
    let capable = v
        .get("capabilities")
        .and_then(Value::as_array)
        .is_some_and(|caps| caps.iter().any(|c| c.as_str() == Some("image_generation")));
    let id = v.get("id").and_then(Value::as_str).unwrap_or("");
    typed || capable || id.starts_with("dall-e") || id.starts_with("gpt-image")
}

/// Split `/v1/models` into chat model ids and image models (by `type`/`capabilities`, the
/// OpenAI image model names, or the gateway's list).
pub fn parse_models_response(
    v: &Value,
    gateway_images: &[ImageModelInfo],
) -> (Vec<String>, Vec<ImageModelInfo>) {
    let entries = v
        .get("data")
        .or_else(|| v.get("models"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut chat = Vec::new();
    let mut images: Vec<ImageModelInfo> = gateway_images.to_vec();
    for entry in &entries {
        let Some(id) = entry
            .get("id")
            .or_else(|| entry.get("name"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let known_image = gateway_images.iter().any(|m| m.id == id);
        if known_image {
            continue;
        }
        if is_image_model_entry(entry) {
            images.push(ImageModelInfo {
                id: id.to_string(),
                description: entry
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                ..Default::default()
            });
        } else if !chat.iter().any(|c| c == id) {
            chat.push(id.to_string());
        }
    }
    (chat, images)
}

/// Ask an OpenAI-compatible server what it serves: `/v1/gateway/status` (optional) and
/// `/models`, each with a short timeout.
pub async fn probe_server(
    base_url: &str,
    api_key: &str,
    allow_self_signed: bool,
) -> Result<ServerProbeResult, String> {
    let base_url = base_url.trim().trim_end_matches('/').to_string();
    if base_url.is_empty() {
        return Err("Enter a server address first.".into());
    }
    let client = http_client(PROBE_TIMEOUT, allow_self_signed)?;
    let started = Instant::now();
    let get = |url: String| {
        let mut req = client.get(url);
        if !api_key.trim().is_empty() {
            req = req.bearer_auth(api_key.trim());
        }
        req.send()
    };
    let status_url = gateway_status_url(&base_url);
    let models_url = format!("{base_url}/models");
    let (status_res, models_res) = tokio::join!(get(status_url), get(models_url.clone()));
    let latency_ms = started.elapsed().as_millis() as u64;

    let gateway = match status_res {
        Ok(resp) if resp.status().is_success() => resp
            .json::<Value>()
            .await
            .ok()
            .as_ref()
            .and_then(parse_gateway_status),
        _ => None,
    };
    let gateway_images = gateway
        .as_ref()
        .map(|g| g.image_models.clone())
        .unwrap_or_default();

    let models = match models_res {
        Ok(resp) if resp.status().is_success() => resp
            .json::<Value>()
            .await
            .map_err(|e| format!("{models_url} did not return JSON: {e}")),
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let detail =
                api_error_message(&parsed).unwrap_or_else(|| truncate_chars(body.trim(), 200));
            Err(if status.as_u16() == 401 || status.as_u16() == 403 {
                format!("{models_url} refused the request ({status}). Check the API key.")
            } else {
                format!("{models_url} returned {status}. {detail}")
            })
        }
        Err(e) => Err(request_error(&e, &base_url)),
    };
    let (chat_models, image_models, models_error) = match models {
        Ok(v) => {
            let (c, i) = parse_models_response(&v, &gateway_images);
            (c, i, None)
        }
        Err(e) if gateway.is_some() => (Vec::new(), gateway_images, Some(e)),
        Err(e) => return Err(e),
    };
    Ok(ServerProbeResult {
        base_url,
        chat_models,
        image_models,
        auto_swap: gateway.is_some(),
        gateway,
        latency_ms,
        models_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> ImageGenSettings {
        ImageGenSettings::default()
    }

    #[test]
    fn normalizes_shorthand_and_full_urls() {
        let n = |s| normalize_openai_base_url(s, 8080);
        assert_eq!(n("100.121.160.28:8080"), "http://100.121.160.28:8080/v1");
        assert_eq!(n("100.121.160.28"), "http://100.121.160.28:8080/v1");
        assert_eq!(n("manus-mac-mini:8080"), "http://manus-mac-mini:8080/v1");
        assert_eq!(n("manus-mac-mini"), "http://manus-mac-mini:8080/v1");
        assert_eq!(
            n("http://100.121.160.28:8080"),
            "http://100.121.160.28:8080/v1"
        );
        assert_eq!(
            n("http://100.121.160.28:8080/v1"),
            "http://100.121.160.28:8080/v1"
        );
        assert_eq!(n("https://api.openai.com/v1/"), "https://api.openai.com/v1");
        assert_eq!(n("api.openai.com"), "https://api.openai.com/v1");
        assert_eq!(n("http://host:1234/api/v1"), "http://host:1234/api/v1");
        assert_eq!(
            n("http://host:8080/v1/chat/completions"),
            "http://host:8080/v1"
        );
        assert_eq!(
            n("http://host:8080/v1/images/generations"),
            "http://host:8080/v1"
        );
        assert_eq!(n("http://host/"), "http://host/v1");
        assert_eq!(n("  "), "");
        assert_eq!(n("[::1]:9000"), "http://[::1]:9000/v1");
        assert_eq!(n("[::1]"), "http://[::1]:8080/v1");
        assert_eq!(
            normalize_openai_base_url("localhost", 11434),
            "http://localhost:11434/v1"
        );
    }

    #[test]
    fn gateway_status_url_uses_v1() {
        assert_eq!(
            gateway_status_url("http://h:8080/v1"),
            "http://h:8080/v1/gateway/status"
        );
        assert_eq!(
            gateway_status_url("http://h:8080/api"),
            "http://h:8080/v1/gateway/status"
        );
    }

    fn provider(kind: LlmProviderKind, base: &str) -> ProviderConfig {
        ProviderConfig {
            base_url: base.into(),
            ..ProviderConfig::new(kind)
        }
    }

    #[test]
    fn auto_reuses_http_providers() {
        let s = settings();
        let p = provider(LlmProviderKind::LlamaCpp, "http://100.121.160.28:8080/v1");
        match resolve_target(&s, Some(&p)).unwrap() {
            ResolvedTarget::Http(HttpEndpoint::Direct {
                base_url,
                allow_self_signed,
                ..
            }) => {
                assert_eq!(base_url, "http://100.121.160.28:8080/v1");
                assert!(allow_self_signed);
            }
            other => panic!("{other:?}"),
        }
        assert!(
            describe_target(&s, Some(&p)).contains("llama.cpp / local server"),
            "{}",
            describe_target(&s, Some(&p))
        );
    }

    #[test]
    fn auto_uses_provider_tunnel_for_ssh_providers() {
        let s = settings();
        let p = ProviderConfig::new(LlmProviderKind::RemoteHf);
        assert_eq!(
            resolve_target(&s, Some(&p)).unwrap(),
            ResolvedTarget::Http(HttpEndpoint::ProviderTunnel {
                provider: LlmProviderKind::RemoteHf
            })
        );
    }

    #[test]
    fn auto_falls_back_to_base_url_or_errors() {
        let mut s = settings();
        let acp = ProviderConfig::new(LlmProviderKind::ClaudeCodeAcp);
        assert!(resolve_target(&s, Some(&acp)).is_err());
        assert!(resolve_target(&s, None).is_err());
        s.base_url = "mini:8080".into();
        match resolve_target(&s, Some(&acp)).unwrap() {
            ResolvedTarget::Http(HttpEndpoint::Direct { base_url, .. }) => {
                assert_eq!(base_url, "http://mini:8080/v1")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn explicit_targets() {
        let mut s = settings();
        s.target = ImageGenTarget::DirectUrl;
        assert!(resolve_target(&s, None).is_err());
        s.base_url = "https://api.openai.com/v1".into();
        s.api_key = "sk-x".into();
        match resolve_target(&s, None).unwrap() {
            ResolvedTarget::Http(HttpEndpoint::Direct {
                api_key,
                allow_self_signed,
                ..
            }) => {
                assert_eq!(api_key, "sk-x");
                assert!(!allow_self_signed);
            }
            other => panic!("{other:?}"),
        }
        s.target = ImageGenTarget::RemoteSsh;
        assert!(resolve_target(&s, None).is_err());
        s.ssh.host = "mini".into();
        assert_eq!(
            resolve_target(&s, None).unwrap(),
            ResolvedTarget::Http(HttpEndpoint::ImageTunnel)
        );
        s.cli_binary = "mflux-generate-flux2".into();
        assert_eq!(resolve_target(&s, None).unwrap(), ResolvedTarget::RemoteCli);
        s.target = ImageGenTarget::LocalCli;
        assert_eq!(resolve_target(&s, None).unwrap(), ResolvedTarget::LocalCli);
    }

    fn params() -> Params {
        resolve_params(
            &settings(),
            &ImageGenRequest {
                prompt: " a red fox ".into(),
                seed: Some(7),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn params_take_defaults_and_validate() {
        let p = params();
        assert_eq!(p.prompt, "a red fox");
        assert_eq!(p.model, "flux2-klein-4b");
        assert_eq!((p.width, p.height, p.steps), (1024, 1024, 4));
        let err = resolve_params(
            &settings(),
            &ImageGenRequest {
                prompt: "x".into(),
                size: Some("wide".into()),
                ..Default::default()
            },
        );
        assert!(err.is_err());
        assert!(resolve_params(&settings(), &ImageGenRequest::default()).is_err());
        let p = resolve_params(
            &settings(),
            &ImageGenRequest {
                prompt: "x".into(),
                size: Some("768X512".into()),
                steps: Some(99),
                model: Some("z-image-turbo".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(p.size, "768x512");
        assert_eq!(p.steps, 50);
        assert_eq!(p.model, "z-image-turbo");
    }

    #[test]
    fn body_omits_unknown_params_for_openai() {
        let p = params();
        let local = request_body(&p, "http://100.121.160.28:8080/v1");
        assert_eq!(local["steps"], 4);
        assert_eq!(local["seed"], 7);
        assert_eq!(local["response_format"], "b64_json");
        assert_eq!(local["n"], 1);
        let openai = request_body(&p, "https://api.openai.com/v1");
        assert!(openai.get("steps").is_none());
        assert!(openai.get("seed").is_none());
        assert!(openai.get("response_format").is_none());
        let dalle = request_body(
            &Params {
                model: "dall-e-3".into(),
                ..p
            },
            "https://api.openai.com/v1",
        );
        assert_eq!(dalle["response_format"], "b64_json");
    }

    #[test]
    fn openai_gets_its_own_default_model() {
        assert_eq!(
            model_for_endpoint("flux2-klein-4b", "https://api.openai.com/v1"),
            "gpt-image-1"
        );
        assert_eq!(
            model_for_endpoint("dall-e-3", "https://api.openai.com/v1"),
            "dall-e-3"
        );
        assert_eq!(
            model_for_endpoint("flux2-klein-4b", "http://mini:8080/v1"),
            "flux2-klein-4b"
        );
    }

    #[test]
    fn parses_generation_responses() {
        let v = json!({"created": 1, "model": "m", "data": [{"b64_json": "aGk=", "revised_prompt": "rp"}]});
        assert_eq!(
            parse_generation_response(&v).unwrap(),
            (ImagePayload::Base64("aGk=".into()), Some("rp".into()))
        );
        let v = json!({"data": [{"url": "https://x/y.png"}]});
        assert_eq!(
            parse_generation_response(&v).unwrap(),
            (ImagePayload::Url("https://x/y.png".into()), None)
        );
        assert!(parse_generation_response(&json!({"data": []})).is_err());
        let err = parse_generation_response(&json!({"error": {"message": "nope"}})).unwrap_err();
        assert_eq!(err, "nope");
    }

    #[test]
    fn base64_decoding_tolerates_wrapping_and_data_urls() {
        assert_eq!(decode_base64("aGVs\nbG8=\n").unwrap(), b"hello");
        assert_eq!(
            decode_base64("data:image/png;base64,aGVsbG8=").unwrap(),
            b"hello"
        );
        assert!(decode_base64("!!!").is_err());
    }

    #[test]
    fn gateway_status_and_models_parse() {
        let status = json!({
            "status": "ok", "gateway": "local-ai-gateway", "mode": "llm",
            "llm_state": "ready", "image_state": "idle", "llm_model": "bonsai-27b",
            "image_models": [{"id": "flux2-klein-4b", "ready": true, "default_steps": 4,
                              "default_size": "1024x1024", "description": "FLUX.2 Klein"}]
        });
        let g = parse_gateway_status(&status).unwrap();
        assert_eq!(g.mode, "llm");
        assert_eq!(g.llm_model, "bonsai-27b");
        assert_eq!(g.image_models.len(), 1);
        assert_eq!(g.image_models[0].default_steps, Some(4));
        assert_eq!(g.image_models[0].ready, Some(true));
        assert!(parse_gateway_status(&json!({"ok": true})).is_none());
        assert!(parse_gateway_status(&json!([1])).is_none());

        let models = json!({"data": [
            {"id": "bonsai-27b", "object": "model"},
            {"id": "flux2-klein-4b", "type": "image"},
            {"id": "z-image-turbo", "capabilities": ["image_generation"]},
            {"id": "gpt-image-1"},
            {"id": "bonsai-27b"}
        ]});
        let (chat, images) = parse_models_response(&models, &g.image_models);
        assert_eq!(chat, vec!["bonsai-27b".to_string()]);
        let ids: Vec<_> = images.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["flux2-klein-4b", "z-image-turbo", "gpt-image-1"]);
        // The gateway's richer entry wins over the plain /models one.
        assert_eq!(images[0].default_steps, Some(4));
    }

    #[test]
    fn probe_summary() {
        let r = ServerProbeResult {
            chat_models: vec!["a".into()],
            latency_ms: 12,
            ..Default::default()
        };
        assert_eq!(r.summary(), "Connected \u{b7} 1 model \u{b7} 12 ms");
        assert!(!r.has_images());
    }

    #[test]
    fn slugs_and_alt_text() {
        assert_eq!(
            prompt_slug("A cozy cabin, in the snowy woods!"),
            "a-cozy-cabin-in-the-snowy-woods"
        );
        assert_eq!(prompt_slug("???"), "image");
        assert!(prompt_slug(&"word ".repeat(40)).len() <= 40);
        assert_eq!(markdown_alt("a [red]\nfox"), "a red fox");
        assert!(markdown_alt(&"x".repeat(500)).chars().count() <= 121);
    }

    #[test]
    fn file_uri_is_encoded() {
        let p = if cfg!(windows) {
            PathBuf::from(r"C:\my pics\a (1).png")
        } else {
            PathBuf::from("/tmp/my pics/a (1).png")
        };
        let uri = file_uri(&p);
        assert!(uri.starts_with("file://"));
        assert!(!uri.contains(' '));
        assert!(!uri.contains('(') && !uri.contains(')'));
        assert!(uri.contains("my%20pics"));
        let md = ImageGenOutput {
            path: p,
            file_uri: uri.clone(),
            model: "m".into(),
            size: "1x1".into(),
            elapsed_ms: 1234,
            revised_prompt: None,
            bytes_len: 1,
        };
        assert_eq!(md.markdown_image("fox"), format!("![fox]({uri})"));
        assert_eq!(md.elapsed_secs(), "1.2");
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "oxi-image-gen-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn default_paths_and_gitignore() {
        let ws = temp_dir("ws");
        let path = default_output_path(Some(&ws), "A red fox", "png");
        assert!(path.starts_with(ws.join(".oxi").join(GENERATED_DIR)));
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(
            name.starts_with("img-") && name.ends_with("-a-red-fox.png"),
            "{name}"
        );
        save_image(&path, b"\x89PNG\r\n\x1a\n", Some(&ws)).unwrap();
        let ignore = std::fs::read_to_string(ws.join(".oxi/.gitignore")).unwrap();
        assert_eq!(ignore, "generated-images/\n");
        // Idempotent, and keeps existing rules.
        std::fs::write(ws.join(".oxi/.gitignore"), "rules-cache").unwrap();
        ensure_gitignore(&ws).unwrap();
        ensure_gitignore(&ws).unwrap();
        let ignore = std::fs::read_to_string(ws.join(".oxi/.gitignore")).unwrap();
        assert_eq!(ignore, "rules-cache\ngenerated-images/\n");
        // A second image in the same second gets its own name.
        let again = default_output_path(Some(&ws), "A red fox", "png");
        if again.file_name() == path.file_name() {
            panic!("collision");
        }
        assert_eq!(
            display_path(&path, Some(&ws)),
            Path::new(".oxi")
                .join(GENERATED_DIR)
                .join(path.file_name().unwrap())
                .display()
                .to_string()
        );
        let _ = std::fs::remove_dir_all(&ws);
        // No workspace: the app data folder.
        assert!(output_dir(None).ends_with(GENERATED_DIR));
        assert!(output_dir(Some(Path::new("/definitely/not/here"))).ends_with(GENERATED_DIR));
    }

    #[test]
    fn cli_arguments() {
        let mut s = settings();
        let p = params();
        let args = cli_args(&s, &p, "/x/mflux-generate-flux2", "/tmp/o.png");
        assert_eq!(
            args,
            [
                "--prompt",
                "a red fox",
                "--width",
                "1024",
                "--height",
                "1024",
                "--steps",
                "4",
                "--seed",
                "7",
                "--output",
                "/tmp/o.png"
            ]
        );
        let args = cli_args(&s, &p, "mflux-generate", "o.png");
        assert!(args.windows(2).any(|w| w == ["--model", "flux2-klein-4b"]));
        s.local_model_path = "~/models/klein".into();
        let args = cli_args(&s, &p, "mflux-generate-flux2", "o.png");
        assert!(args.windows(2).any(|w| w == ["--model", "~/models/klein"]));
    }

    #[test]
    fn configured_cli_splits_arguments() {
        assert_eq!(
            split_cli("mflux-generate-flux2 -q 4"),
            Some((
                "mflux-generate-flux2".to_string(),
                vec!["-q".to_string(), "4".to_string()]
            ))
        );
        assert_eq!(split_cli("  "), None);
        let dir = temp_dir("cli");
        let bin = dir.join("my tool");
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        let configured = bin.to_string_lossy().to_string();
        assert_eq!(split_cli(&configured), Some((configured.clone(), vec![])));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_script_quotes_everything() {
        let s = ImageGenSettings {
            cli_binary: "~/ai-gateway/.venv/bin/mflux-generate-flux2 -q 4".into(),
            ..settings()
        };
        let p = Params {
            prompt: "it's a 'test'; rm -rf /".into(),
            ..params()
        };
        let script = remote_cli_script(&s, &p);
        assert!(script.contains("\"$HOME\"/'ai-gateway/.venv/bin/mflux-generate-flux2' '-q' '4'"));
        assert!(script.contains("'it'\\''s a '\\''test'\\''; rm -rf /'"));
        assert!(script.contains("--output' \"$tmp/out.png\""));
        assert!(script.contains("base64 < \"$tmp/out.png\""));
    }

    #[test]
    fn debug_hides_api_key() {
        let ctx = ImageGenContext::new(
            ImageGenSettings {
                api_key: "sk-very-secret".into(),
                ..settings()
            },
            None,
            None,
        );
        assert!(!format!("{ctx:?}").contains("sk-very-secret"));
    }

    #[test]
    fn disabled_settings_refuse() {
        let ctx = ImageGenContext::new(
            ImageGenSettings {
                enabled: false,
                ..settings()
            },
            None,
            None,
        );
        let req = ImageGenRequest {
            prompt: "x".into(),
            ..Default::default()
        };
        let err = crate::runtime::block_on(generate_image(&ctx, &req, None))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("turned off"));
    }

    /// End-to-end against a tiny local HTTP server speaking the gateway's protocol.
    #[test]
    fn generates_and_probes_against_a_local_server() {
        use std::io::{Read, Write};
        let png = {
            let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = vec![0u8; 65536];
                let mut req = Vec::new();
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&req);
                    if let Some(head_end) = text.find("\r\n\r\n") {
                        let len = text[..head_end]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if req.len() >= head_end + 4 + len {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&req).to_string();
                let body = if text.starts_with("GET /v1/gateway/status") {
                    json!({"gateway": "local-ai-gateway", "mode": "llm",
                           "image_models": [{"id": "flux2-klein-4b", "ready": true}]})
                } else if text.starts_with("GET /v1/models") {
                    json!({"data": [{"id": "bonsai-27b"}, {"id": "flux2-klein-4b", "type": "image"}]})
                } else {
                    assert!(text.starts_with("POST /v1/images/generations"), "{text}");
                    assert!(text.contains("\"steps\":4"));
                    json!({"created": 1, "model": "flux2-klein-4b",
                           "data": [{"b64_json": b64, "revised_prompt": "a red fox"}]})
                }
                .to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let base = format!("http://127.0.0.1:{port}/v1");
        let probe = crate::runtime::block_on(probe_server(&base, "", false))
            .unwrap()
            .unwrap();
        assert!(probe.auto_swap);
        assert_eq!(probe.chat_models, vec!["bonsai-27b".to_string()]);
        assert_eq!(probe.image_models.len(), 1);
        assert_eq!(probe.mode(), Some("llm"));

        let ws = temp_dir("e2e");
        let ctx = ImageGenContext::new(
            ImageGenSettings {
                target: ImageGenTarget::DirectUrl,
                base_url: format!("127.0.0.1:{port}"),
                ..settings()
            },
            None,
            None,
        );
        let out = crate::runtime::block_on(generate_image(
            &ctx,
            &ImageGenRequest {
                prompt: "a red fox".into(),
                ..Default::default()
            },
            Some(&ws),
        ))
        .unwrap()
        .unwrap();
        server.join().unwrap();
        assert_eq!(std::fs::read(&out.path).unwrap(), png);
        assert_eq!(out.bytes_len, png.len());
        assert_eq!(out.model, "flux2-klein-4b");
        assert_eq!(out.size, "1024x1024");
        assert_eq!(out.revised_prompt.as_deref(), Some("a red fox"));
        assert!(out.path.starts_with(ws.join(".oxi/generated-images")));
        assert!(ws.join(".oxi/.gitignore").is_file());
        let _ = std::fs::remove_dir_all(&ws);
    }
}
