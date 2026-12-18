//! `settings.*`: the app's settings for frontends that edit them (the Tauri app).
//!
//! `settings.get` returns `settings.json` as the app writes it plus what a settings screen needs
//! around it: the provider catalog, which providers have a key, the tool names. Secrets never
//! leave the process; `settings.set_secret` writes them. `settings.set` merges a JSON patch into
//! the stored settings, so a frontend only sends what it changed and keeps edits the app made.

use serde_json::{Value, json};

use crate::settings::patch::merge;
use crate::settings::{ALL_TOOL_NAMES, AppSettings, LlmProviderKind, ProviderConfig};

use super::{Input, ReplyTo, Server, provider_from_slug, str_param};

impl Server {
    pub(super) fn settings_get(&mut self) -> Result<Value, String> {
        self.refresh_settings();
        settings_json(&self.settings)
    }

    pub(super) fn settings_set(&mut self, params: &Value) -> Result<Value, String> {
        let patch = params.get("patch").ok_or("missing parameter: patch")?;
        if !patch.is_object() {
            return Err("patch must be an object".into());
        }
        let current = AppSettings::load();
        let mut value = serde_json::to_value(&current).map_err(|e| e.to_string())?;
        merge(&mut value, patch);
        let mut next: AppSettings =
            serde_json::from_value(value).map_err(|e| format!("Invalid settings: {e}"))?;
        next.unreadable = current.unreadable.clone();
        next.normalize();
        carry_secrets(&current, &mut next);
        next.save()?;
        self.settings = next;
        self.settings_mtime = super::settings_mtime();
        self.secrets_mtime = super::secrets_mtime();
        self.notify("settings_changed", Value::Null);
        settings_json(&self.settings)
    }

    /// `{"enabled": bool, "guide": bool}`: take the app's Computer use switch, which covers this
    /// machine's agents, and report the tool here. `guide` opens the Accessibility grant on this
    /// machine's desktop.
    pub(super) fn computer_use_sync(&mut self, params: &Value, to: ReplyTo) -> Result<(), String> {
        self.refresh_settings();
        let enabled = params["enabled"]
            .as_bool()
            .ok_or("missing parameter: enabled")?;
        if enabled != self.settings.computer_use {
            let mut settings = AppSettings::load();
            settings.computer_use = enabled;
            settings.save()?;
            self.settings = settings;
            self.settings_mtime = super::settings_mtime();
            self.secrets_mtime = super::secrets_mtime();
            self.notify("settings_changed", Value::Null);
        }
        let guide = params["guide"].as_bool() == Some(true);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = crate::computer_use::refresh(enabled, guide);
            let _ = tx.send(Input::Reply { to, result });
        });
        Ok(())
    }

    /// Write a secret into the server's keychain without sending secrets over the wire in
    /// `settings.get`. Supports:
    /// - `{"github_token": "..."}`
    /// - `{"image_gen_api_key": "..."}`
    /// - `{"provider": slug, "key": "..."}`
    /// - `{"mcp_server": name, "bearer_token"?: "...", "env"?: {...}, "headers"?: {...}}`
    ///
    /// - `{"codex_oauth": {refresh_token, access_token, expires_ms, account_id}}`: a ChatGPT
    ///   sign-in the desktop app made in its browser for this server (`null` signs out)
    /// - `{"mcp_oauth": name, "token": {...}}`: a connector sign-in made the same way
    ///   (`"token": null` signs the connector out)
    ///
    /// An empty value clears the target secret.
    pub(super) fn settings_set_secret(&mut self, params: &Value) -> Result<Value, String> {
        if let Some(update) = parse_oauth_secret(params)? {
            apply_oauth_secret(update)?;
            self.refresh_settings();
            self.secrets_mtime = super::secrets_mtime();
            self.notify("settings_changed", Value::Null);
            return settings_json(&self.settings);
        }
        let mut settings = AppSettings::load();
        apply_secret_update(&mut settings, params)?;
        settings.save()?;
        self.settings = settings;
        self.settings_mtime = super::settings_mtime();
        self.secrets_mtime = super::secrets_mtime();
        self.notify("settings_changed", Value::Null);
        settings_json(&self.settings)
    }

    /// Probe installed coding-agent CLIs (binary, version, auth) on this host in the background.
    pub(super) fn providers_cli_status(&mut self, to: ReplyTo) -> Result<(), String> {
        self.refresh_settings();
        let configs: Vec<(LlmProviderKind, ProviderConfig)> =
            crate::agent::acp::cli_manage::CODING_AGENTS
                .iter()
                .map(|&kind| (kind, self.settings.provider(kind).clone()))
                .collect();
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("oxi-headless-cli-probe".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("runtime: {e}"))
                    .map(|rt| {
                        let probes =
                            rt.block_on(crate::agent::acp::cli_manage::probe_all_agents(configs));
                        json!({
                            "probes": probes.iter().map(cli_probe_to_json).collect::<Vec<_>>()
                        })
                    });
                let _ = tx.send(Input::Reply { to, result });
            })
            .map_err(|e| format!("spawn cli probe: {e}"))?;
        Ok(())
    }
}

pub(crate) fn cli_probe_to_json(probe: &crate::agent::acp::cli_manage::CliProbeInfo) -> Value {
    use crate::agent::acp::cli_manage::CliAuthState;
    let auth = match &probe.auth {
        CliAuthState::SignedIn { short, detail } => json!({
            "state": "signed_in",
            "short": short,
            "detail": detail,
        }),
        CliAuthState::SignedOut => json!({"state": "signed_out"}),
        CliAuthState::Unknown => json!({"state": "unknown"}),
    };
    json!({
        "id": probe.kind.slug(),
        "expected_binary": probe.expected_binary,
        "binary_path": probe.binary_path.as_ref().map(|p| p.to_string_lossy().to_string()),
        "version": probe.version,
        "auth": auth,
        "supports_login": probe.supports_login,
        "update_hint": probe.update_method.as_ref().map(|m| m.command_hint()),
    })
}

pub(crate) fn cli_probe_from_json(
    v: &Value,
) -> Option<crate::agent::acp::cli_manage::CliProbeInfo> {
    use crate::agent::acp::cli_manage::{CliAuthState, CliProbeInfo, expected_binary};
    let slug = v["id"].as_str()?;
    let kind = LlmProviderKind::ALL
        .into_iter()
        .find(|k| k.slug() == slug)?;
    let binary_path = v["binary_path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    let version = v["version"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let auth = match v["auth"]["state"].as_str() {
        Some("signed_in") => CliAuthState::SignedIn {
            short: v["auth"]["short"].as_str().unwrap_or_default().to_string(),
            detail: v["auth"]["detail"].as_str().unwrap_or_default().to_string(),
        },
        Some("signed_out") => CliAuthState::SignedOut,
        _ => CliAuthState::Unknown,
    };
    Some(CliProbeInfo {
        kind,
        expected_binary: expected_binary(kind),
        binary_path,
        version,
        auth,
        update_method: None,
        supports_login: v["supports_login"].as_bool().unwrap_or(false),
    })
}

/// A sign-in token for this server, which lives outside `settings.json`.
#[derive(Debug, PartialEq)]
enum OAuthSecret {
    Codex(Option<crate::oauth::CodexOAuthRecord>),
    Mcp {
        name: String,
        token: Option<crate::oauth::mcp::McpToken>,
    },
}

fn parse_oauth_secret(params: &Value) -> Result<Option<OAuthSecret>, String> {
    if let Some(record) = params.get("codex_oauth") {
        if record.is_null() || record.as_str() == Some("") {
            return Ok(Some(OAuthSecret::Codex(None)));
        }
        let record: crate::oauth::CodexOAuthRecord = serde_json::from_value(record.clone())
            .map_err(|e| format!("invalid ChatGPT sign-in: {e}"))?;
        if record.refresh_token.trim().is_empty() || record.access_token.trim().is_empty() {
            return Err("the ChatGPT sign-in is missing its tokens".into());
        }
        return Ok(Some(OAuthSecret::Codex(Some(record))));
    }
    if let Some(name) = params.get("mcp_oauth") {
        let name = name
            .as_str()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or("mcp_oauth must name a connector")?
            .to_string();
        let token = match params.get("token") {
            None | Some(Value::Null) => None,
            Some(token) => {
                let token: crate::oauth::mcp::McpToken = serde_json::from_value(token.clone())
                    .map_err(|e| format!("invalid connector sign-in: {e}"))?;
                if token.url.trim().is_empty() || token.access_token.trim().is_empty() {
                    return Err("the connector sign-in is missing its URL or token".into());
                }
                Some(token)
            }
        };
        return Ok(Some(OAuthSecret::Mcp { name, token }));
    }
    Ok(None)
}

fn apply_oauth_secret(update: OAuthSecret) -> Result<(), String> {
    match update {
        OAuthSecret::Codex(record) => {
            let mut store = crate::oauth::load_oauth_store();
            match record {
                Some(record) => crate::oauth::merge_codex(&mut store, record),
                None => crate::oauth::clear_codex(&mut store),
            }
            crate::oauth::save_oauth_store(&store)
        }
        OAuthSecret::Mcp {
            name,
            token: Some(token),
        } => crate::oauth::mcp::store_token(&name, token),
        OAuthSecret::Mcp { name, token: None } => crate::oauth::mcp::forget_token(&name),
    }
}

fn apply_secret_update(settings: &mut AppSettings, params: &Value) -> Result<(), String> {
    if let Some(token) = params["github_token"].as_str() {
        settings.github_token = token.trim().to_string();
    } else if let Some(key) = params["image_gen_api_key"].as_str() {
        settings.image_gen.api_key = key.trim().to_string();
    } else if let Some(name) = params["mcp_server"].as_str() {
        let name = name.trim();
        let server = settings
            .mcp_servers
            .iter_mut()
            .find(|s| s.name == name)
            .ok_or_else(|| format!("unknown MCP server: {name}"))?;
        if let Some(bearer) = params["bearer_token"].as_str() {
            server.bearer_token = bearer.trim().to_string();
        }
        if let Some(env) = params["env"].as_str() {
            server.env = env.trim().to_string();
        }
        if let Some(headers) = params["headers"].as_str() {
            server.headers = headers.trim().to_string();
        }
    } else {
        let kind = provider_from_slug(&str_param(params, "provider")?)?;
        let key = str_param(params, "key")?.trim().to_string();
        settings
            .providers
            .entry(kind)
            .or_insert_with(|| ProviderConfig::new(kind))
            .api_key = key;
    }
    Ok(())
}

fn settings_json(settings: &AppSettings) -> Result<Value, String> {
    let oauth = crate::oauth::load_oauth_store();
    let providers: Vec<Value> = LlmProviderKind::ALL
        .into_iter()
        .map(|kind| {
            let cfg = settings.provider(kind);
            json!({
                "id": kind.slug(),
                "label": kind.label(),
                "short": crate::app::composer::composer_provider_label(kind),
                "acp": kind.is_acp(),
                "configured": settings.provider_is_configured(kind, &oauth),
                "has_key": !cfg.api_key.trim().is_empty(),
                "default_base_url": kind.default_base_url(),
                "default_model": kind.default_model_id(),
                "default_acp_command": kind.is_acp().then(|| cfg.default_acp_command()),
            })
        })
        .collect();
    let mut mcp_secrets = serde_json::Map::new();
    for server in &settings.mcp_servers {
        mcp_secrets.insert(
            server.name.clone(),
            json!({
                "has_bearer": !server.bearer_token.trim().is_empty(),
                "has_env": !server.env.trim().is_empty(),
                "has_headers": !server.headers.trim().is_empty(),
                "oauth_signed_in": !server.url.trim().is_empty()
                    && crate::oauth::mcp::signed_in(&server.name, &server.url),
            }),
        );
    }
    Ok(json!({
        "settings": serde_json::to_value(settings).map_err(|e| e.to_string())?,
        "providers": providers,
        "codex_oauth_signed_in": oauth.openai_codex.is_some(),
        "tools": ALL_TOOL_NAMES.as_slice(),
        "has_github_token": !settings.github_token.trim().is_empty(),
        "has_image_gen_key": !settings.image_gen.api_key.trim().is_empty(),
        "mcp_secrets": Value::Object(mcp_secrets),
        "path": AppSettings::config_path().to_string_lossy(),
    }))
}

/// The secrets aren't serialized, so the patched settings come back without them.
fn carry_secrets(from: &AppSettings, to: &mut AppSettings) {
    for (kind, cfg) in &from.providers {
        if let Some(next) = to.providers.get_mut(kind) {
            next.api_key = cfg.api_key.clone();
        }
    }
    to.github_token = from.github_token.clone();
    to.image_gen.api_key = from.image_gen.api_key.clone();
    for server in &mut to.mcp_servers {
        if let Some(old) = from.mcp_servers.iter().find(|s| s.name == server.name) {
            server.bearer_token = old.bearer_token.clone();
            server.env = old.env.clone();
            server.headers = old.headers.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patched_settings_keep_their_secrets_and_image_key() {
        let mut from = AppSettings::default();
        from.normalize();
        from.providers
            .get_mut(&LlmProviderKind::OpenAi)
            .unwrap()
            .api_key = "sk-1".into();
        from.github_token = "ghp".into();
        from.image_gen.api_key = "img-secret".into();
        let mut value = serde_json::to_value(&from).unwrap();
        merge(&mut value, &json!({"theme_id": "light"}));
        let mut to: AppSettings = serde_json::from_value(value).unwrap();
        to.normalize();
        carry_secrets(&from, &mut to);
        assert_eq!(to.theme_id, "light");
        assert_eq!(to.provider(LlmProviderKind::OpenAi).api_key, "sk-1");
        assert_eq!(to.github_token, "ghp");
        assert_eq!(to.image_gen.api_key, "img-secret");
    }

    #[test]
    fn secret_update_supports_image_gen_and_mcp() {
        let mut settings = AppSettings::default();
        settings.normalize();
        settings.mcp_servers.push(crate::settings::McpServerConfig {
            name: "linear".into(),
            ..Default::default()
        });
        apply_secret_update(&mut settings, &json!({"image_gen_api_key": " img-key "})).unwrap();
        assert_eq!(settings.image_gen.api_key, "img-key");

        apply_secret_update(
            &mut settings,
            &json!({
                "mcp_server": "linear",
                "bearer_token": "tok-123",
                "env": "API_KEY=e1",
                "headers": "X-Auth: h1"
            }),
        )
        .unwrap();
        let mcp = &settings.mcp_servers[0];
        assert_eq!(mcp.bearer_token, "tok-123");
        assert_eq!(mcp.env, "API_KEY=e1");
        assert_eq!(mcp.headers, "X-Auth: h1");

        // Clearing via empty string works cleanly.
        apply_secret_update(
            &mut settings,
            &json!({
                "mcp_server": "linear",
                "bearer_token": "",
                "env": ""
            }),
        )
        .unwrap();
        let mcp = &settings.mcp_servers[0];
        assert!(mcp.bearer_token.is_empty());
        assert!(mcp.env.is_empty());
        assert_eq!(mcp.headers, "X-Auth: h1");
    }

    #[test]
    fn settings_json_reports_secret_presence_without_leaking_values() {
        let mut settings = AppSettings::default();
        settings.normalize();
        settings.image_gen.api_key = "super-secret-img".into();
        settings.mcp_servers.push(crate::settings::McpServerConfig {
            name: "docs".into(),
            bearer_token: "super-secret-mcp".into(),
            env: "SECRET=val".into(),
            ..Default::default()
        });
        let val = settings_json(&settings).unwrap();
        let dumped = serde_json::to_string(&val).unwrap();
        assert!(!dumped.contains("super-secret-img"));
        assert!(!dumped.contains("super-secret-mcp"));
        assert!(!dumped.contains("SECRET=val"));
        assert_eq!(val["has_image_gen_key"], json!(true));
        assert_eq!(val["mcp_secrets"]["docs"]["has_bearer"], json!(true));
        assert_eq!(val["mcp_secrets"]["docs"]["has_env"], json!(true));
        assert!(val["codex_oauth_signed_in"].is_boolean());
    }

    #[test]
    fn oauth_secrets_parse_sign_ins_and_sign_outs() {
        assert_eq!(
            parse_oauth_secret(&json!({"github_token": "x"})).unwrap(),
            None
        );
        let record = json!({
            "refresh_token": "r1",
            "access_token": "a1",
            "expires_ms": 42,
            "account_id": "acct"
        });
        match parse_oauth_secret(&json!({"codex_oauth": record})).unwrap() {
            Some(OAuthSecret::Codex(Some(rec))) => {
                assert_eq!(rec.refresh_token, "r1");
                assert_eq!(rec.account_id, "acct");
                assert_eq!(rec.expires_ms, 42);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            parse_oauth_secret(&json!({"codex_oauth": null})).unwrap(),
            Some(OAuthSecret::Codex(None))
        );
        assert!(
            parse_oauth_secret(&json!({"codex_oauth": {"refresh_token": "", "access_token": "a", "expires_ms": 0, "account_id": ""}}))
                .is_err()
        );

        let token = json!({
            "url": "https://mcp.example.com/mcp",
            "token_endpoint": "https://auth.example.com/token",
            "client_id": "cid",
            "access_token": "at",
            "refresh_token": "rt",
            "expires_ms": 1
        });
        match parse_oauth_secret(&json!({"mcp_oauth": " linear ", "token": token})).unwrap() {
            Some(OAuthSecret::Mcp {
                name,
                token: Some(token),
            }) => {
                assert_eq!(name, "linear");
                assert_eq!(token.url, "https://mcp.example.com/mcp");
                assert_eq!(token.refresh_token, "rt");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            parse_oauth_secret(&json!({"mcp_oauth": "linear", "token": null})).unwrap(),
            Some(OAuthSecret::Mcp {
                name: "linear".into(),
                token: None
            })
        );
        assert!(parse_oauth_secret(&json!({"mcp_oauth": ""})).is_err());
        assert!(
            parse_oauth_secret(&json!({"mcp_oauth": "x", "token": {"url": "", "token_endpoint": "", "client_id": "", "access_token": "a"}}))
                .is_err()
        );
    }

    #[test]
    fn cli_probe_json_round_trips_auth_and_version() {
        use crate::agent::acp::cli_manage::{CliAuthState, CliProbeInfo, expected_binary};
        let probe = CliProbeInfo {
            kind: LlmProviderKind::ClaudeCodeAcp,
            expected_binary: expected_binary(LlmProviderKind::ClaudeCodeAcp),
            binary_path: Some(std::path::PathBuf::from("/usr/local/bin/claude")),
            version: Some("2.1.40".into()),
            auth: CliAuthState::SignedIn {
                short: "pro".into(),
                detail: "user@example.com · pro".into(),
            },
            update_method: None,
            supports_login: true,
        };
        let encoded = cli_probe_to_json(&probe);
        let decoded = cli_probe_from_json(&encoded).unwrap();
        assert_eq!(decoded.kind, LlmProviderKind::ClaudeCodeAcp);
        assert_eq!(
            decoded.binary_path.as_deref(),
            Some(std::path::Path::new("/usr/local/bin/claude"))
        );
        assert_eq!(decoded.version.as_deref(), Some("2.1.40"));
        assert_eq!(decoded.auth, probe.auth);
        assert!(decoded.supports_login);
    }
}
