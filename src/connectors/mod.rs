//! Connectors: MCP servers added from a catalog instead of typed in by hand.
//!
//! The catalog is the official MCP Registry (<https://registry.modelcontextprotocol.io>). A
//! curated list ships with oxi (`assets/connectors/featured.json`, refreshed by
//! `scripts/update-connectors.py`) so the page works offline and opens instantly; the
//! registry itself is searched live for everything else ([`registry`]).
//!
//! Each registry entry (`server.json`) describes how to reach the server: hosted endpoints
//! (`remotes`) and packages to run locally (`packages`, via `npx`, `uvx` or Docker), with
//! the headers, environment variables and arguments they need. [`Server::install_options`]
//! lists the ways oxi supports, [`Server::fields`] what the user has to fill in for one, and
//! [`Server::build`] turns the answers into an [`McpServerConfig`]. Package versions stay
//! pinned to the version the registry lists, so a connector never changes under the user.

pub mod bitwarden;
pub mod bridge;
pub mod registry;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

use crate::settings::{McpServerConfig, McpTransport};

const FEATURED_JSON: &str = include_str!("../../assets/connectors/featured.json");

/// Category chips on the Connectors page, in order.
pub const CATEGORIES: &[&str] = &[
    "Development",
    "Data",
    "Productivity",
    "Design",
    "Business",
    "Web & search",
    "Local",
];

/// A hosted gateway (such as Composio) that connects an app with one browser sign-in instead
/// of asking the user for developer credentials.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gateway {
    /// Registry name (`catalog_id`) of the shared gateway connector, e.g. `dev.composio/connect`.
    pub catalog_id: String,
    /// Short label shown in the UI, e.g. `Composio`.
    pub label: String,
    /// Dashboard URL where the user links or manages accounts on the gateway.
    pub manage_url: String,
}

/// One connector from the bundled list.
#[derive(Debug, Clone, Deserialize)]
pub struct Featured {
    pub category: String,
    /// Default server name (prefixes the tool names), e.g. `notion`.
    pub id: String,
    pub title: String,
    pub server: Server,
    #[serde(default)]
    pub gateway: Option<Gateway>,
}

/// How a connector connects for everyday users, used for card badges and choosing 1-click vs
/// guided setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectKind {
    /// Hosted HTTP server with zero required fields: signs in directly in the browser.
    BrowserSignIn,
    /// Connects through a hosted gateway (such as Composio) with one browser sign-in.
    ViaGateway,
    /// Needs an API key or access token.
    ApiKey,
    /// Runs locally on this computer with guided setup.
    Local,
}

pub const BITWARDEN_CATALOG_ID: &str = "io.github.bitwarden/mcp-server";
pub const COMPOSIO_CATALOG_ID: &str = "dev.composio/connect";

/// The bundled gateway metadata for a connector, if it connects through a shared gateway.
pub fn gateway_for(name: &str) -> Option<&'static Gateway> {
    featured_by_name(name).and_then(|f| f.gateway.as_ref())
}

/// The bundled gateway metadata whose own catalog id is `catalog_id` (e.g. Composio itself).
pub fn gateway_by_catalog_id(catalog_id: &str) -> Option<&'static Gateway> {
    featured()
        .iter()
        .find_map(|f| f.gateway.as_ref().filter(|g| g.catalog_id == catalog_id))
}

/// Display title for an installed connector from the bundled catalog, falling back to `fallback`.
pub fn display_title_for(catalog_id: &str, fallback: &str) -> String {
    featured_by_name(catalog_id)
        .map(|f| f.title.clone())
        .unwrap_or_else(|| fallback.to_string())
}

/// True when `name` is the HTTP `Authorization` header (case-insensitive).
pub fn is_auth_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("authorization")
}

/// The connectors that ship with oxi.
pub fn featured() -> &'static [Featured] {
    static LIST: OnceLock<Vec<Featured>> = OnceLock::new();
    LIST.get_or_init(|| {
        serde_json::from_str(FEATURED_JSON).unwrap_or_else(|e| {
            log::error!("connectors: bundled catalog is invalid: {e}");
            Vec::new()
        })
    })
}

/// The bundled connector for a registry name, if there is one.
pub fn featured_by_name(name: &str) -> Option<&'static Featured> {
    featured().iter().find(|f| f.server.name == name)
}

/// A `server.json` from the MCP Registry: the parts oxi uses.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Server {
    /// Reverse-DNS name whose namespace the registry verified, e.g. `com.notion/mcp`.
    pub name: String,
    pub title: String,
    pub description: String,
    pub website_url: String,
    pub remotes: Vec<Remote>,
    pub packages: Vec<Package>,
}

/// A hosted endpoint.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Remote {
    /// `streamable-http` or `sse`.
    #[serde(rename = "type")]
    pub kind: String,
    /// May hold `{name}` placeholders filled from [`Self::variables`].
    pub url: String,
    pub headers: Vec<Input>,
    pub variables: BTreeMap<String, Input>,
}

/// A package to run locally.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Package {
    /// `npm`, `pypi`, `oci`, …
    pub registry_type: String,
    pub identifier: String,
    pub version: String,
    pub transport: Transport,
    pub runtime_arguments: Vec<Input>,
    pub package_arguments: Vec<Input>,
    pub environment_variables: Vec<Input>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Transport {
    #[serde(rename = "type")]
    pub kind: String,
}

/// A header, environment variable, argument or template variable: something with a value
/// that is either fixed (`value`, maybe with `{name}` placeholders) or asked of the user.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Input {
    /// Header or variable name, or the flag of a `named` argument (`--port`).
    pub name: String,
    /// `positional` or `named`, for arguments.
    #[serde(rename = "type")]
    pub kind: String,
    pub description: String,
    pub is_required: bool,
    pub is_secret: bool,
    pub is_repeated: bool,
    /// `string`, `number`, `boolean` or `filepath`.
    pub format: String,
    pub value_hint: String,
    pub placeholder: String,
    #[serde(deserialize_with = "lenient_string")]
    pub default: Option<String>,
    #[serde(deserialize_with = "lenient_string")]
    pub value: Option<String>,
    pub choices: Vec<Value>,
    pub variables: BTreeMap<String, Input>,
}

/// Registry entries are written by hand: take `true` or `8080` where a string belongs instead
/// of dropping the whole entry.
fn lenient_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s),
        Some(other) => Some(other.to_string()),
    })
}

/// The program that runs a package type locally.
pub fn runtime_for(registry_type: &str) -> Option<&'static str> {
    match registry_type {
        "npm" => Some("npx"),
        "pypi" => Some("uvx"),
        "oci" => Some("docker"),
        _ => None,
    }
}

/// What to install for runtimes the user does not have yet.
pub fn runtime_hint(runtime: &str) -> &'static str {
    match runtime {
        "npx" => "Needs Node.js (nodejs.org).",
        "uvx" => "Needs uv (docs.astral.sh/uv).",
        "docker" => "Needs Docker Desktop (docker.com).",
        _ => "",
    }
}

/// Locate `program` on the login shell's PATH (honoring `PATHEXT` on Windows).
pub fn find_program(program: &str) -> Option<PathBuf> {
    let path = crate::shell_env::vars()
        .get("PATH")
        .cloned()
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
            .split(';')
            .map(|e| e.to_ascii_lowercase())
            .chain(std::iter::once(String::new()))
            .collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(&path).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{program}{ext}")))
            .find(|candidate| candidate.is_file())
    })
}

/// Whether `program` is on the login shell's PATH.
pub fn runtime_installed(program: &str) -> bool {
    find_program(program).is_some()
}

/// One way to install a connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// `remotes[i]`, a hosted endpoint.
    Remote(usize),
    /// `packages[i]`, run on this computer.
    Package(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstallOption {
    pub source: Source,
    /// "Hosted by mcp.notion.com", "Run locally with npx".
    pub label: String,
    /// The endpoint, or the package with its pinned version.
    pub detail: String,
    /// `npx`, `uvx` or `docker` for local packages.
    pub runtime: Option<&'static str>,
}

/// Where a field's answer goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    UrlVariable(String),
    Header(String),
    Env(String),
    /// `runtime_arguments[i]` (`runtime`) or `package_arguments[i]`.
    Argument {
        runtime: bool,
        index: usize,
    },
}

/// Something the user fills in before the connector is added.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// Unique within one install option; the key of the answers map.
    pub key: String,
    pub label: String,
    pub help: String,
    pub placeholder: String,
    pub secret: bool,
    pub required: bool,
    /// A yes/no switch.
    pub boolean: bool,
    /// A folder or file path (gets a Browse button).
    pub path: bool,
    /// Several values, one per line.
    pub repeated: bool,
    pub choices: Vec<String>,
    pub target: Target,
    /// For a fixed value with placeholders: the placeholder this field fills.
    pub variable: Option<String>,
}

impl Field {
    /// Plain-language label for settings forms (turns `BRAVE_API_KEY` into `Brave API key`).
    pub fn display_label(&self) -> String {
        humanize_label(&self.label)
    }

    /// True when the user must fill in this field (boolean toggles always have a default).
    pub fn is_required_input(&self) -> bool {
        self.required && !self.boolean
    }

    /// True when this field fills the HTTP `Authorization` header.
    pub fn is_authorization_header(&self) -> bool {
        matches!(&self.target, Target::Header(h) if is_auth_header(h))
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Turn an environment variable name or CLI flag into a readable label for non-technical users.
pub fn humanize_label(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed {
        "X-Goog-Api-Key" => return "Google API key".into(),
        "GOOGLE_OAUTH_CLIENT_ID" | "GOOGLE_CLIENT_ID" => return "Google OAuth Client ID".into(),
        "GOOGLE_OAUTH_CLIENT_SECRET" | "GOOGLE_CLIENT_SECRET" => {
            return "Google OAuth Client Secret".into();
        }
        "GOOGLE_CLIENT_SECRET_PATH"
        | "GOOGLE_OAUTH_CREDENTIALS"
        | "GOOGLE_DRIVE_OAUTH_CREDENTIALS" => return "Google credentials file".into(),
        "USER_GOOGLE_EMAIL" => return "Google account email".into(),
        "BW_SESSION" => return "Bitwarden session key".into(),
        "BW_CLIENT_ID" => return "Bitwarden organization Client ID".into(),
        "BW_CLIENT_SECRET" => return "Bitwarden organization Client Secret".into(),
        "BW_API_BASE_URL" => return "Self-hosted Bitwarden URL".into(),
        "allowed directories" | "directory" | "directories" | "path" | "paths" => {
            return "Folders agents can access".into();
        }
        _ => {}
    }
    if trimmed.contains(' ') {
        return capitalize_first(trimmed);
    }
    let clean = trimmed.trim_start_matches('-');
    let words: Vec<String> = clean
        .split(['_', '-'])
        .filter(|w| !w.is_empty())
        .enumerate()
        .map(|(i, w)| {
            let lower = w.to_ascii_lowercase();
            match lower.as_str() {
                "api" => "API".into(),
                "url" => "URL".into(),
                "uri" => "URI".into(),
                "id" => "ID".into(),
                "oauth" => "OAuth".into(),
                "mcp" => "MCP".into(),
                "http" => "HTTP".into(),
                "ssh" => "SSH".into(),
                "pat" => "PAT".into(),
                "cli" => "CLI".into(),
                "json" => "JSON".into(),
                _ if i == 0 => capitalize_first(&lower),
                _ => lower,
            }
        })
        .collect();
    if words.is_empty() {
        trimmed.to_string()
    } else {
        words.join(" ")
    }
}

impl Server {
    /// The name shown on cards: the publisher's title, else the last part of the name.
    pub fn display_title(&self) -> String {
        if let Some(featured) = featured_by_name(&self.name) {
            return featured.title.clone();
        }
        if !self.title.trim().is_empty() {
            return self.title.trim().to_string();
        }
        self.name
            .rsplit('/')
            .next()
            .unwrap_or(&self.name)
            .to_string()
    }

    /// Who published it, from the verified namespace: `com.notion/mcp` → `notion.com`,
    /// `io.github.getsentry/sentry-mcp` → `github.com/getsentry`.
    pub fn publisher(&self) -> String {
        let namespace = self.name.split('/').next().unwrap_or_default();
        let parts: Vec<&str> = namespace.split('.').collect();
        if parts.len() >= 3 && parts[0] == "io" && parts[1] == "github" {
            return format!("github.com/{}", parts[2..].join("."));
        }
        parts.iter().rev().copied().collect::<Vec<_>>().join(".")
    }

    /// A short server name for tool names: the bundled id, else derived from the name.
    pub fn suggested_name(&self) -> String {
        if let Some(featured) = featured_by_name(&self.name) {
            return featured.id.clone();
        }
        let (namespace, last) = self.name.split_once('/').unwrap_or(("", &self.name));
        let mut short = last.to_ascii_lowercase();
        for noise in [
            "-mcp-server",
            "mcp-server-",
            "-mcp",
            "mcp-",
            "server-",
            "-server",
        ] {
            short = short.replace(noise, "");
        }
        if short.is_empty() || short == "mcp" || short == "server" {
            // `com.notion/mcp` → `notion`.
            let parts: Vec<&str> = namespace.split('.').collect();
            short = parts
                .iter()
                .rev()
                .find(|p| !matches!(**p, "mcp" | "com" | "io" | "ai" | "app" | "dev" | "co"))
                .or(parts.last())
                .copied()
                .unwrap_or("connector")
                .to_string();
        }
        sanitize_name(&short)
    }

    /// How this connector connects by default.
    pub fn connect_kind(&self) -> ConnectKind {
        if gateway_for(&self.name).is_some() {
            return ConnectKind::ViaGateway;
        }
        let options = self.install_options();
        let Some(first) = options.first() else {
            return ConnectKind::Local;
        };
        let fields = self.fields(first.source);
        let has_required = fields.iter().any(Field::is_required_input);
        let has_required_secret = fields.iter().any(|f| f.required && f.secret);
        if first.runtime.is_none() {
            if has_required {
                ConnectKind::ApiKey
            } else {
                ConnectKind::BrowserSignIn
            }
        } else if has_required_secret {
            ConnectKind::ApiKey
        } else {
            ConnectKind::Local
        }
    }

    /// True when clicking Connect can go straight into browser sign-in without showing a form.
    pub fn is_one_click_hosted(&self) -> bool {
        self.connect_kind() == ConnectKind::BrowserSignIn
    }

    /// The ways oxi can install this connector, hosted endpoints first.
    pub fn install_options(&self) -> Vec<InstallOption> {
        let mut options = Vec::new();
        for (i, remote) in self.remotes.iter().enumerate() {
            if !matches!(remote.kind.as_str(), "streamable-http" | "http") {
                continue;
            }
            let host = parse_template_url(&remote.url)
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_else(|| remote.url.clone());
            options.push(InstallOption {
                source: Source::Remote(i),
                label: format!("Hosted by {host}"),
                detail: remote.url.clone(),
                runtime: None,
            });
        }
        for (i, package) in self.packages.iter().enumerate() {
            if !matches!(package.transport.kind.as_str(), "stdio" | "") {
                continue;
            }
            let Some(runtime) = runtime_for(&package.registry_type) else {
                continue;
            };
            let label = match runtime {
                "docker" => "Run locally in Docker".to_string(),
                other => format!("Run locally with {other}"),
            };
            let detail = if package.version.is_empty() || package.identifier.contains(':') {
                package.identifier.clone()
            } else {
                format!("{} {}", package.identifier, package.version)
            };
            options.push(InstallOption {
                source: Source::Package(i),
                label,
                detail,
                runtime: Some(runtime),
            });
        }
        // Several hosted endpoints on one host (Linear's full and read-only, Cloudflare's
        // products): name each by its path.
        let remote_count = options.iter().filter(|o| o.runtime.is_none()).count();
        if remote_count > 1 {
            for option in options.iter_mut().filter(|o| o.runtime.is_none()) {
                if let Some(url) = parse_template_url(&option.detail) {
                    let host = url.host_str().unwrap_or_default();
                    let path = url.path().trim_end_matches('/');
                    option.label = format!("Hosted: {host}{path}");
                }
            }
        }
        options
    }

    /// What the user fills in for `source`.
    pub fn fields(&self, source: Source) -> Vec<Field> {
        let mut fields = Vec::new();
        match source {
            Source::Remote(i) => {
                let Some(remote) = self.remotes.get(i) else {
                    return fields;
                };
                for (name, input) in &remote.variables {
                    let mut field = field_for(
                        input,
                        &format!("url:{name}"),
                        name,
                        Target::UrlVariable(name.clone()),
                    );
                    field.required = input.is_required || input.default.is_none();
                    fields.push(field);
                }
                for header in &remote.headers {
                    let target = Target::Header(header.name.clone());
                    let label = if is_auth_header(&header.name) {
                        "API key or token".to_string()
                    } else {
                        header.name.clone()
                    };
                    push_input_fields(
                        &mut fields,
                        header,
                        &format!("header:{}", header.name),
                        &label,
                        target,
                    );
                }
            }
            Source::Package(i) => {
                let Some(package) = self.packages.get(i) else {
                    return fields;
                };
                for (runtime, list) in [
                    (true, &package.runtime_arguments),
                    (false, &package.package_arguments),
                ] {
                    for (index, arg) in list.iter().enumerate() {
                        let label = argument_label(arg, index);
                        let prefix = if runtime { "rarg" } else { "parg" };
                        push_input_fields(
                            &mut fields,
                            arg,
                            &format!("{prefix}:{index}"),
                            &label,
                            Target::Argument { runtime, index },
                        );
                    }
                }
                for env in &package.environment_variables {
                    push_input_fields(
                        &mut fields,
                        env,
                        &format!("env:{}", env.name),
                        &env.name,
                        Target::Env(env.name.clone()),
                    );
                }
            }
        }
        fields
    }

    /// The server config for `source`, named `name`, from the user's `answers` (by
    /// [`Field::key`]). Fails with a readable message when something required is missing.
    pub fn build(
        &self,
        source: Source,
        name: &str,
        answers: &BTreeMap<String, String>,
    ) -> Result<McpServerConfig, String> {
        let name = sanitize_name(name);
        if name.is_empty() {
            return Err("Give the connector a name.".into());
        }
        let fields = self.fields(source);
        for field in &fields {
            if field.is_required_input() && trimmed_answer(answers, &field.key).is_none() {
                return Err(format!("{} is required.", field.label));
            }
        }
        let mut config = McpServerConfig {
            name,
            catalog_id: self.name.clone(),
            ..Default::default()
        };
        match source {
            Source::Remote(i) => {
                let remote = self.remotes.get(i).ok_or("unknown endpoint")?;
                let mut url = remote.url.clone();
                for (var, input) in &remote.variables {
                    let answer = trimmed_answer(answers, &format!("url:{var}"))
                        .or_else(|| input.default.clone())
                        .unwrap_or_default();
                    url = url.replace(&format!("{{{var}}}"), &answer);
                }
                config.transport = McpTransport::Http;
                config.url = url;
                let mut headers = Vec::new();
                for header in &remote.headers {
                    let key = format!("header:{}", header.name);
                    let Some(value) = resolve(header, &key, answers) else {
                        continue;
                    };
                    if is_auth_header(&header.name) {
                        config.bearer_token = strip_bearer(&value);
                        if config.bearer_token.is_empty() {
                            // `Basic …` and other schemes go as typed.
                            headers.push(format!("{}: {value}", header.name));
                        }
                    } else {
                        headers.push(format!("{}: {value}", header.name));
                    }
                }
                config.headers = headers.join("\n");
            }
            Source::Package(i) => {
                let package = self.packages.get(i).ok_or("unknown package")?;
                let runtime = runtime_for(&package.registry_type).ok_or_else(|| {
                    format!("{} packages are not supported", package.registry_type)
                })?;
                let runtime_args = render_arguments(&package.runtime_arguments, true, answers);
                let package_args = render_arguments(&package.package_arguments, false, answers);
                let mut env = Vec::new();
                for var in &package.environment_variables {
                    let key = format!("env:{}", var.name);
                    if let Some(value) = resolve(var, &key, answers) {
                        env.push((var.name.clone(), value));
                    }
                }
                config.command = runtime.to_string();
                config.args = match runtime {
                    // Authors often list the server's own flags as runtime arguments; npx and
                    // uvx would take them as their own, so they go after the package.
                    "npx" | "uvx" => {
                        let mut args = if runtime == "npx" {
                            vec!["-y".to_string(), pinned(package, "@")]
                        } else {
                            vec![pinned(package, "==")]
                        };
                        args.extend(runtime_args);
                        args.extend(package_args);
                        args
                    }
                    _ => {
                        let mut args = vec!["run".into(), "-i".into(), "--rm".into()];
                        args.extend(runtime_args);
                        // Docker passes these through from its own environment.
                        for (var, _) in &env {
                            args.push("-e".into());
                            args.push(var.clone());
                        }
                        args.push(pinned(package, ":"));
                        args.extend(package_args);
                        args
                    }
                };
                config.env = env
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("\n");
            }
        }
        Ok(config)
    }
}

/// `@scope/pkg@1.2.3`, `pkg==1.2.3`, `image:1.2.3`; an identifier that already carries a
/// version (a Docker tag) is left alone.
fn pinned(package: &Package, sep: &str) -> String {
    let id = package.identifier.trim();
    let tagged = match sep {
        ":" => id
            .rsplit('/')
            .next()
            .is_some_and(|last| last.contains(':') || last.contains('@')),
        "@" => id.trim_start_matches('@').contains('@'),
        _ => id.contains("=="),
    };
    if package.version.is_empty() || tagged {
        id.to_string()
    } else {
        format!("{id}{sep}{}", package.version)
    }
}

/// Server names become part of tool names: keep them short and plain.
pub fn sanitize_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if matches!(c, '-' | '_' | ' ' | '.') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(32).collect()
}

/// `name`, or `name-2`, `name-3`, … when it is taken.
pub fn unique_name(name: &str, taken: &[String]) -> String {
    let base = sanitize_name(name);
    if !taken.iter().any(|t| t.trim() == base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|candidate| !taken.iter().any(|t| t.trim() == *candidate))
        .unwrap_or(base)
}

fn strip_bearer(value: &str) -> String {
    let value = value.trim();
    if let Some((scheme, rest)) = value.split_once(' ') {
        if scheme.eq_ignore_ascii_case("bearer") {
            return rest.trim().to_string();
        }
        // Another scheme (`Basic …`): not a bearer token.
        if !rest.trim().is_empty() && scheme.chars().all(|c| c.is_ascii_alphabetic()) {
            return String::new();
        }
    }
    value.to_string()
}

fn argument_label(arg: &Input, index: usize) -> String {
    if arg.kind == "named" && !arg.name.is_empty() {
        arg.name.clone()
    } else if !arg.value_hint.is_empty() {
        arg.value_hint.replace('_', " ")
    } else if !arg.name.is_empty() {
        arg.name.clone()
    } else {
        format!("Argument {}", index + 1)
    }
}

fn parse_template_url(raw: &str) -> Option<url::Url> {
    url::Url::parse(&raw.replace(['{', '}'], "")).ok()
}

fn trimmed_answer(answers: &BTreeMap<String, String>, key: &str) -> Option<String> {
    answers
        .get(key)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn field_for(input: &Input, key: &str, label: &str, target: Target) -> Field {
    Field {
        key: key.to_string(),
        label: label.to_string(),
        help: input.description.trim().to_string(),
        placeholder: if !input.placeholder.is_empty() {
            input.placeholder.clone()
        } else {
            input.default.clone().unwrap_or_default()
        },
        secret: input.is_secret,
        required: input.is_required,
        boolean: input.format == "boolean",
        path: input.format == "filepath",
        repeated: input.is_repeated,
        choices: input
            .choices
            .iter()
            .map(|c| c.as_str().map_or_else(|| c.to_string(), str::to_string))
            .collect(),
        target,
        variable: None,
    }
}

/// Fields for one input: the whole value, or one per placeholder of a fixed template.
/// Fixed values without placeholders ask nothing.
fn push_input_fields(
    fields: &mut Vec<Field>,
    input: &Input,
    key: &str,
    label: &str,
    target: Target,
) {
    match &input.value {
        None => {
            fields.push(field_for(input, key, label, target));
        }
        Some(template) => {
            for var in placeholders(template) {
                let spec = input.variables.get(&var).cloned().unwrap_or_default();
                let mut field = field_for(
                    &spec,
                    &format!("{key}:{var}"),
                    &var.replace('_', " "),
                    target.clone(),
                );
                if field.help.is_empty() {
                    field.help = input.description.trim().to_string();
                }
                field.secret |= input.is_secret;
                field.variable = Some(var);
                fields.push(field);
            }
        }
    }
}

/// `{name}` placeholders in `template`, in order, without repeats.
fn placeholders(template: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else { break };
        let name = &after[..end];
        if !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            && !out.iter().any(|n| n == name)
        {
            out.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

/// The final value of `input`, or `None` to leave it out: an optional input left empty, or
/// a template with an empty optional placeholder.
fn resolve(input: &Input, key: &str, answers: &BTreeMap<String, String>) -> Option<String> {
    match &input.value {
        None => {
            let value = trimmed_answer(answers, key)?;
            if input.format == "boolean" && value != "true" {
                return None;
            }
            Some(value)
        }
        Some(template) => {
            let mut value = template.clone();
            for var in placeholders(template) {
                let spec = input.variables.get(&var);
                let filled = trimmed_answer(answers, &format!("{key}:{var}"))
                    .or_else(|| spec.and_then(|s| s.default.clone()))?;
                value = value.replace(&format!("{{{var}}}"), &filled);
            }
            Some(value)
        }
    }
}

fn render_arguments(
    list: &[Input],
    runtime: bool,
    answers: &BTreeMap<String, String>,
) -> Vec<String> {
    let prefix = if runtime { "rarg" } else { "parg" };
    let mut out = Vec::new();
    for (index, arg) in list.iter().enumerate() {
        let key = format!("{prefix}:{index}");
        let Some(value) = resolve(arg, &key, answers) else {
            continue;
        };
        let values: Vec<String> = if arg.is_repeated && arg.value.is_none() {
            value
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        } else {
            vec![value]
        };
        for value in values {
            if arg.kind == "named" && !arg.name.is_empty() {
                out.push(arg.name.clone());
                // A switch is just its flag.
                if !(arg.format == "boolean" && arg.value.is_none()) {
                    out.push(value);
                }
            } else {
                out.push(value);
            }
        }
    }
    out
}

/// Keywords a search matches: name, title, description and publisher.
pub fn matches(server: &Server, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {}",
        server.name,
        server.display_title(),
        server.description,
        server.publisher()
    )
    .to_lowercase();
    query.split_whitespace().all(|word| haystack.contains(word))
}

#[cfg(test)]
mod tests;
