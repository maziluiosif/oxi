//! Sign-in for remote MCP servers (connectors), per the MCP authorization spec: OAuth 2.1 with
//! PKCE, the server's protected-resource metadata (RFC 9728) pointing at its authorization
//! server (RFC 8414 / OpenID discovery), dynamic client registration (RFC 7591), a loopback
//! redirect (RFC 8252) and resource indicators (RFC 8707).
//!
//! Tokens live in `mcp-tokens.json` in oxi's config folder, readable by the owner only. Not
//! in the keychain blob: every `oxi mcp-bridge` process refreshes tokens on its own, and
//! refresh tokens rotate, so all processes must see each other's writes at once; a lock file
//! keeps two of them from spending the same refresh token.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use super::codex::{generate_pkce, random_state, wait_localhost_callback};

const CALLBACK_PATH: &str = "/callback";
/// Refresh this long before the access token runs out, so a call in flight does not fail.
const EXPIRY_MARGIN_MS: i64 = 60_000;
/// A lock older than this belongs to a process that died mid-refresh.
const STALE_LOCK: Duration = Duration::from_secs(30);
const LOCK_WAIT: Duration = Duration::from_secs(20);
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// One server's sign-in, keyed by the server's name in `mcp-tokens.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct McpToken {
    /// The MCP endpoint this sign-in is for; a token is never sent to another URL.
    pub url: String,
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    /// How the client proves itself at the token endpoint: `none`, `client_secret_post` or
    /// `client_secret_basic`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub auth_method: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resource: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    pub access_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refresh_token: String,
    /// Unix milliseconds; 0 when the server did not say.
    #[serde(default)]
    pub expires_ms: i64,
}

impl McpToken {
    fn fresh(&self, now_ms: i64) -> bool {
        self.expires_ms == 0 || now_ms < self.expires_ms - EXPIRY_MARGIN_MS
    }
}

fn tokens_path() -> PathBuf {
    crate::app_dirs::config_dir().join("mcp-tokens.json")
}

fn lock_path() -> PathBuf {
    crate::app_dirs::config_dir().join("mcp-tokens.lock")
}

fn load_all() -> BTreeMap<String, McpToken> {
    std::fs::read_to_string(tokens_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_all(all: &BTreeMap<String, McpToken>) -> Result<(), String> {
    let json = serde_json::to_string_pretty(all).map_err(|e| e.to_string())?;
    crate::fsutil::write_atomic_private(&tokens_path(), json.as_bytes())
}

/// Holds `mcp-tokens.lock` until dropped.
struct TokenLock(PathBuf);

impl Drop for TokenLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// One attempt at `mcp-tokens.lock`: `None` while another process holds it.
fn try_lock_tokens(path: &std::path::Path) -> Result<Option<TokenLock>, String> {
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => Ok(Some(TokenLock(path.to_path_buf()))),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let stale = std::fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > STALE_LOCK);
            if stale {
                let _ = std::fs::remove_file(path);
            }
            Ok(None)
        }
        Err(e) => Err(format!("sign-in lock: {e}")),
    }
}

fn lock_dir_ready() -> PathBuf {
    let path = lock_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    path
}

async fn lock_tokens() -> Result<TokenLock, String> {
    let path = lock_dir_ready();
    let deadline = tokio::time::Instant::now() + LOCK_WAIT;
    loop {
        if let Some(lock) = try_lock_tokens(&path)? {
            return Ok(lock);
        }
        if tokio::time::Instant::now() > deadline {
            return Err("another oxi process is holding the sign-in lock".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// [`lock_tokens`] for callers outside an async runtime (the headless server's main thread).
fn lock_tokens_blocking() -> Result<TokenLock, String> {
    let path = lock_dir_ready();
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    loop {
        if let Some(lock) = try_lock_tokens(&path)? {
            return Ok(lock);
        }
        if std::time::Instant::now() > deadline {
            return Err("another oxi process is holding the sign-in lock".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Save a sign-in made elsewhere: the desktop app signs in to a remote server's connector in
/// its own browser and hands the token to that server (`settings.set_secret`).
pub fn store_token(name: &str, token: McpToken) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("missing connector name".into());
    }
    if token.url.trim().is_empty() || token.access_token.trim().is_empty() {
        return Err("the sign-in is missing its URL or access token".into());
    }
    let _lock = lock_tokens_blocking()?;
    let mut all = load_all();
    all.insert(name.trim().to_string(), token);
    save_all(&all)
}

/// [`sign_out`] outside an async runtime.
pub fn forget_token(name: &str) -> Result<(), String> {
    let _lock = lock_tokens_blocking()?;
    let mut all = load_all();
    if all.remove(name.trim()).is_some() {
        save_all(&all)?;
    }
    Ok(())
}

/// Whether `name` has a sign-in for `url`.
pub fn signed_in(name: &str, url: &str) -> bool {
    load_all()
        .get(name)
        .is_some_and(|t| same_endpoint(&t.url, url))
}

/// Forget `name`'s sign-in.
pub async fn sign_out(name: &str) -> Result<(), String> {
    let _lock = lock_tokens().await?;
    let mut all = load_all();
    if all.remove(name).is_some() {
        save_all(&all)?;
    }
    Ok(())
}

fn same_endpoint(a: &str, b: &str) -> bool {
    a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/')
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A valid access token for `name`, refreshed first when it is about to run out (or when
/// `force`, after the server turned the current one down).
pub async fn access_token(name: &str, url: &str, force: bool) -> Result<String, String> {
    let current = load_all().get(name).cloned();
    let Some(seen) = current.filter(|t| same_endpoint(&t.url, url)) else {
        return Err(signed_out_message(name));
    };
    if !force && seen.fresh(now_ms()) {
        return Ok(seen.access_token);
    }
    let _lock = lock_tokens().await?;
    // Another process may have refreshed while this one waited for the lock: use its token
    // instead of spending the (now rotated) refresh token again.
    let mut all = load_all();
    let Some(token) = all.get(name).cloned() else {
        return Err(signed_out_message(name));
    };
    let refreshed_meanwhile = token.access_token != seen.access_token;
    if token.fresh(now_ms()) && (!force || refreshed_meanwhile) {
        return Ok(token.access_token);
    }
    if token.refresh_token.is_empty() {
        return Err(signed_out_message(name));
    }
    let client = http_client()?;
    let mut form = vec![
        ("grant_type", "refresh_token".to_string()),
        ("refresh_token", token.refresh_token.clone()),
    ];
    if !token.resource.is_empty() {
        form.push(("resource", token.resource.clone()));
    }
    let response = token_request(&client, &token, form).await.map_err(|e| {
        if e.invalid_grant {
            signed_out_message(name)
        } else {
            e.message
        }
    })?;
    let mut updated = token;
    apply_token_response(&mut updated, response);
    let access = updated.access_token.clone();
    all.insert(name.to_string(), updated);
    save_all(&all)?;
    Ok(access)
}

fn signed_out_message(name: &str) -> String {
    format!("`{name}` is signed out. Sign in again in Settings → Connectors.")
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())
}

/// What an MCP endpoint says when called without credentials.
#[derive(Debug, Clone, PartialEq)]
pub enum Probe {
    /// It answered: no sign-in needed.
    Open,
    /// 401: it wants a token. Carries the `WWW-Authenticate` header, if any.
    NeedsAuth(String),
}

/// Call `initialize` on `url` without credentials (plus the `headers` the user filled in).
pub async fn probe(url: &str, headers: &[(String, String)]) -> Result<Probe, String> {
    let client = http_client()?;
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "oxi", "version": env!("CARGO_PKG_VERSION") },
        },
    });
    let mut request = client
        .post(url)
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .json(&body);
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let response = request.send().await.map_err(|e| e.to_string())?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        let challenge = response
            .headers()
            .get(reqwest::header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        return Ok(Probe::NeedsAuth(challenge));
    }
    if status.is_success() {
        return Ok(Probe::Open);
    }
    let text = response.text().await.unwrap_or_default();
    let snippet: String = text.trim().chars().take(200).collect();
    Err(if snippet.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {snippet}")
    })
}

/// A `key="value"` (or bare `key=value`) parameter of a `WWW-Authenticate: Bearer ...` header.
fn challenge_param(header: &str, key: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let needle = format!("{key}=");
    let mut from = 0;
    while let Some(pos) = lower[from..].find(&needle) {
        let start = from + pos;
        let boundary = start == 0 || matches!(lower.as_bytes()[start - 1], b' ' | b',' | b'\t');
        let rest = &header[start + needle.len()..];
        from = start + needle.len();
        if !boundary {
            continue;
        }
        let value = if let Some(quoted) = rest.strip_prefix('"') {
            quoted.split('"').next().unwrap_or_default()
        } else {
            rest.split([',', ' ']).next().unwrap_or_default()
        };
        return Some(value.to_string());
    }
    None
}

#[derive(Debug, Default, Deserialize)]
struct ResourceMetadata {
    #[serde(default)]
    resource: String,
    #[serde(default)]
    authorization_servers: Vec<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

#[derive(Debug, Default, Clone, Deserialize)]
struct ServerMetadata {
    #[serde(default)]
    authorization_endpoint: String,
    #[serde(default)]
    token_endpoint: String,
    #[serde(default)]
    registration_endpoint: String,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

/// `https://host/a/b` → (`https://host`, `/a/b`), with no trailing slash on the path.
fn split_origin(url: &url::Url) -> (String, String) {
    let origin = url.origin().ascii_serialization();
    let path = url.path().trim_end_matches('/').to_string();
    (origin, path)
}

/// Where RFC 9728 puts the protected-resource metadata for `url`: the path-specific
/// location first, then the host root.
fn resource_metadata_urls(url: &url::Url) -> Vec<String> {
    let (origin, path) = split_origin(url);
    let mut urls = Vec::new();
    if !path.is_empty() {
        urls.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
    }
    urls.push(format!("{origin}/.well-known/oauth-protected-resource"));
    urls
}

/// Where RFC 8414 and OpenID discovery put an authorization server's metadata.
fn server_metadata_urls(issuer: &url::Url) -> Vec<String> {
    let (origin, path) = split_origin(issuer);
    if path.is_empty() {
        vec![
            format!("{origin}/.well-known/oauth-authorization-server"),
            format!("{origin}/.well-known/openid-configuration"),
        ]
    } else {
        vec![
            format!("{origin}/.well-known/oauth-authorization-server{path}"),
            format!("{origin}/.well-known/openid-configuration{path}"),
            format!("{origin}{path}/.well-known/openid-configuration"),
        ]
    }
}

async fn get_json<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
) -> Option<T> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header("MCP-Protocol-Version", "2025-06-18")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json().await.ok()
}

/// Everything the browser sign-in needs, found from the MCP endpoint alone.
#[derive(Debug, Clone)]
struct Discovery {
    server: ServerMetadata,
    resource: String,
    scope: String,
}

async fn discover(
    client: &reqwest::Client,
    url: &str,
    challenge: &str,
) -> Result<Discovery, String> {
    let endpoint = url::Url::parse(url).map_err(|e| format!("bad URL {url}: {e}"))?;
    let mut candidates = Vec::new();
    if let Some(from_header) = challenge_param(challenge, "resource_metadata") {
        candidates.push(from_header);
    }
    candidates.extend(resource_metadata_urls(&endpoint));
    let mut resource_meta = None;
    for candidate in candidates {
        if let Some(meta) = get_json::<ResourceMetadata>(client, &candidate).await {
            resource_meta = Some(meta);
            break;
        }
    }
    // Servers from before RFC 9728 support (MCP 2025-03-26) are their own authorization
    // server, at the endpoint's host.
    let (issuer, resource, mut scopes) = match resource_meta {
        Some(meta) if !meta.authorization_servers.is_empty() => (
            meta.authorization_servers[0].clone(),
            if meta.resource.is_empty() {
                url.to_string()
            } else {
                meta.resource
            },
            meta.scopes_supported,
        ),
        _ => (
            endpoint.origin().ascii_serialization(),
            url.to_string(),
            Vec::new(),
        ),
    };
    let issuer_url =
        url::Url::parse(&issuer).map_err(|e| format!("bad authorization server {issuer}: {e}"))?;
    let mut server = None;
    for candidate in server_metadata_urls(&issuer_url) {
        if let Some(meta) = get_json::<ServerMetadata>(client, &candidate).await
            && !meta.authorization_endpoint.is_empty()
            && !meta.token_endpoint.is_empty()
        {
            server = Some(meta);
            break;
        }
    }
    let server = match server {
        Some(server) => server,
        None => {
            // MCP 2025-03-26 fallback: default endpoints at the server's root.
            let (origin, _) = split_origin(&issuer_url);
            ServerMetadata {
                authorization_endpoint: format!("{origin}/authorize"),
                token_endpoint: format!("{origin}/token"),
                registration_endpoint: format!("{origin}/register"),
                ..Default::default()
            }
        }
    };
    if !server.code_challenge_methods_supported.is_empty()
        && !server
            .code_challenge_methods_supported
            .iter()
            .any(|m| m == "S256")
    {
        return Err(format!(
            "{} does not support secure sign-in (PKCE S256).",
            issuer_url.host_str().unwrap_or(&issuer)
        ));
    }
    if scopes.is_empty() {
        scopes = server.scopes_supported.clone();
    }
    let scope = challenge_param(challenge, "scope").unwrap_or_else(|| scopes.join(" "));
    Ok(Discovery {
        server,
        resource,
        scope,
    })
}

#[derive(Debug, Deserialize)]
struct Registration {
    client_id: String,
    #[serde(default)]
    client_secret: String,
    #[serde(default)]
    token_endpoint_auth_method: String,
}

async fn register_client(
    client: &reqwest::Client,
    endpoint: &str,
    redirect_uri: &str,
    scope: &str,
) -> Result<Registration, String> {
    let mut body = json!({
        "client_name": "oxi",
        "client_uri": "https://github.com/maziluiosif/oxi",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "application_type": "native",
    });
    if !scope.is_empty() {
        body["scope"] = Value::String(scope.to_string());
    }
    let response = client
        .post(endpoint)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("registering oxi with the service: {e}"))?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.trim().chars().take(200).collect();
        return Err(format!(
            "the service did not let oxi register for sign-in (HTTP {status}): {snippet}"
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("registration reply: {e}"))
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    scope: Option<String>,
}

struct TokenError {
    message: String,
    invalid_grant: bool,
}

async fn token_request(
    client: &reqwest::Client,
    token: &McpToken,
    mut form: Vec<(&str, String)>,
) -> Result<TokenResponse, TokenError> {
    let basic = token.auth_method == "client_secret_basic" && !token.client_secret.is_empty();
    if !basic {
        form.push(("client_id", token.client_id.clone()));
        if !token.client_secret.is_empty() {
            form.push(("client_secret", token.client_secret.clone()));
        }
    }
    let mut request = client
        .post(&token.token_endpoint)
        .header(reqwest::header::ACCEPT, "application/json")
        .form(&form);
    if basic {
        request = request.basic_auth(&token.client_id, Some(&token.client_secret));
    }
    let response = request.send().await.map_err(|e| TokenError {
        message: format!("token request: {e}"),
        invalid_grant: false,
    })?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let error = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_string))
            .unwrap_or_default();
        let snippet: String = text.trim().chars().take(200).collect();
        return Err(TokenError {
            invalid_grant: error == "invalid_grant" || status.as_u16() == 401,
            message: format!("token request failed (HTTP {status}): {snippet}"),
        });
    }
    serde_json::from_str(&text).map_err(|e| TokenError {
        message: format!("token reply: {e}"),
        invalid_grant: false,
    })
}

fn apply_token_response(token: &mut McpToken, response: TokenResponse) {
    token.access_token = response.access_token;
    if let Some(refresh) = response.refresh_token.filter(|r| !r.is_empty()) {
        token.refresh_token = refresh;
    }
    token.expires_ms = response
        .expires_in
        .filter(|s| *s > 0)
        .map_or(0, |s| now_ms() + s * 1000);
    if let Some(scope) = response.scope {
        token.scope = scope;
    }
}

/// Progress of a browser sign-in, for the UI.
#[derive(Debug, Clone)]
pub enum SignInStep {
    /// The browser was sent to this URL (shown in case it did not open).
    Browser(String),
}

/// Sign `name` in to the MCP server at `url` in the browser and save the token. `challenge`
/// is the `WWW-Authenticate` header from [`probe`], when there was one.
pub async fn sign_in(
    name: &str,
    url: &str,
    challenge: &str,
    progress: impl Fn(SignInStep),
) -> Result<(), String> {
    let token = sign_in_token(url, challenge, progress).await?;
    let _lock = lock_tokens().await?;
    let mut all = load_all();
    all.insert(name.to_string(), token);
    save_all(&all)
}

/// The browser sign-in of [`sign_in`] without saving the token here: for a connector of a
/// remote oxi server, whose token belongs on that server (see [`store_token`]).
pub async fn sign_in_token(
    url: &str,
    challenge: &str,
    progress: impl Fn(SignInStep),
) -> Result<McpToken, String> {
    let client = http_client()?;
    let found = discover(&client, url, challenge).await?;
    if found.server.registration_endpoint.is_empty() {
        let host = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| url.to_string());
        return Err(format!(
            "{host} does not let apps like oxi sign in on their own. Add an API key or token instead."
        ));
    }
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("could not open the sign-in callback: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");
    let registration = register_client(
        &client,
        &found.server.registration_endpoint,
        &redirect_uri,
        &found.scope,
    )
    .await?;
    let (verifier, code_challenge) = generate_pkce();
    let state = random_state();
    let mut authorize = url::Url::parse(&found.server.authorization_endpoint)
        .map_err(|e| format!("bad authorization endpoint: {e}"))?;
    {
        let mut query = authorize.query_pairs_mut();
        query
            .append_pair("response_type", "code")
            .append_pair("client_id", &registration.client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &state)
            .append_pair("resource", &found.resource);
        if !found.scope.is_empty() {
            query.append_pair("scope", &found.scope);
        }
    }
    let authorize = authorize.to_string();
    progress(SignInStep::Browser(authorize.clone()));
    let _ = webbrowser::open(&authorize);
    let code = wait_localhost_callback(listener, &state, CALLBACK_PATH).await?;
    let mut token = McpToken {
        url: url.to_string(),
        token_endpoint: found.server.token_endpoint.clone(),
        client_id: registration.client_id,
        client_secret: registration.client_secret,
        auth_method: registration.token_endpoint_auth_method,
        resource: found.resource.clone(),
        scope: found.scope.clone(),
        ..Default::default()
    };
    let form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("code_verifier", verifier),
        ("resource", found.resource),
    ];
    let response = token_request(&client, &token, form)
        .await
        .map_err(|e| e.message)?;
    apply_token_response(&mut token, response);
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_parameters_from_www_authenticate() {
        let header = r#"Bearer realm="mcp", resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource/mcp", scope="read write""#;
        assert_eq!(
            challenge_param(header, "resource_metadata").as_deref(),
            Some("https://mcp.example.com/.well-known/oauth-protected-resource/mcp")
        );
        assert_eq!(
            challenge_param(header, "scope").as_deref(),
            Some("read write")
        );
        assert_eq!(challenge_param(header, "error"), None);
        // `xscope=` must not match `scope=`.
        assert_eq!(challenge_param("Bearer xscope=a", "scope"), None);
        assert_eq!(
            challenge_param("Bearer error=invalid_token, scope=a", "scope").as_deref(),
            Some("a")
        );
    }

    #[test]
    fn metadata_locations_follow_the_rfcs() {
        let url = url::Url::parse("https://mcp.example.com/v1/mcp/").unwrap();
        assert_eq!(
            resource_metadata_urls(&url),
            vec![
                "https://mcp.example.com/.well-known/oauth-protected-resource/v1/mcp",
                "https://mcp.example.com/.well-known/oauth-protected-resource",
            ]
        );
        let root = url::Url::parse("https://auth.example.com").unwrap();
        assert_eq!(
            server_metadata_urls(&root),
            vec![
                "https://auth.example.com/.well-known/oauth-authorization-server",
                "https://auth.example.com/.well-known/openid-configuration",
            ]
        );
        let tenant = url::Url::parse("https://auth.example.com/tenant1").unwrap();
        assert_eq!(
            server_metadata_urls(&tenant)[0],
            "https://auth.example.com/.well-known/oauth-authorization-server/tenant1"
        );
    }

    #[test]
    fn tokens_without_an_expiry_count_as_fresh() {
        let mut token = McpToken::default();
        assert!(token.fresh(1_000));
        token.expires_ms = 1_000 + EXPIRY_MARGIN_MS + 1;
        assert!(token.fresh(1_000));
        token.expires_ms = 1_000 + EXPIRY_MARGIN_MS;
        assert!(!token.fresh(1_000));
    }

    #[test]
    fn a_token_is_only_used_for_its_own_endpoint() {
        assert!(same_endpoint(
            "https://mcp.notion.com/mcp",
            "https://mcp.notion.com/mcp/"
        ));
        assert!(!same_endpoint(
            "https://mcp.notion.com/mcp",
            "https://evil.example.com/mcp"
        ));
    }
}
