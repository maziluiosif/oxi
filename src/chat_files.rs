//! Safe parsing, validation, chunked RPC serving, and local caching for chat-referenced
//! images and `file://` links (both local and on remote daemons).
//!
//! Security boundaries enforced by [`read_chat_file_chunk`] on the daemon:
//! - Only absolute paths (or `file://` / `~/` references) without NUL bytes.
//! - Target is canonicalized and must be a regular file inside one of the allowed roots:
//!   the session's workspace root, agent artifact/brain dirs (`~/.gemini/antigravity-cli/brain`,
//!   `~/.gemini/antigravity/brain`), or oxi's image/generated-image/cache dirs.
//! - Symlinks escaping allowed roots are rejected because the canonical target is checked.
//! - Sensitive paths/filenames (`.ssh`, `.gnupg`, `.aws`, `.kube`, `Keychains`, `phone.json`,
//!   `server-secrets.json`, `oauth.json`, SSH private keys, `<config_dir>/oxi`) are always denied.
//! - Outside the workspace root, only safe previewable extensions are permitted.
//! - Hard size cap ([`CHAT_FILE_MAX_BYTES`]) and per-response chunk cap ([`CHAT_FILE_CHUNK_BYTES`]).

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Maximum total file size served via `chat.file` (20 MiB).
pub const CHAT_FILE_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// Maximum payload bytes returned in a single `chat.file` RPC chunk (4 MiB).
pub const CHAT_FILE_CHUNK_BYTES: u64 = 4 * 1024 * 1024;
/// Per-chunk RPC timeout on the client.
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// Maximum cached bytes kept under `<cache_dir>/oxi/remote-chat-files`.
const DISK_CACHE_MAX_BYTES: u64 = 200 * 1024 * 1024;

/// Feature flag announced by daemons implementing `chat.file`.
pub const CHAT_FILES_FEATURE: &str = "chat_files";

/// Image extensions supported for inline previews and lightbox zoom.
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "heic", "heif", "avif",
];

/// Safe document/text/media extensions allowed when a file resides outside the workspace root
/// (never executables, shell scripts, or arbitrary system files).
const SAFE_EXTERNAL_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "svg", "heic", "heif",
    "avif", "pdf", "docx", "docm", "dotx", "doc", "odt", "rtf", "epub", "pages", "xlsx", "xlsm",
    "xls", "ods", "numbers", "pptx", "pptm", "ppt", "odp", "key", "mp4", "m4v", "mov", "webm",
    "mkv", "avi", "mpg", "mpeg", "mp3", "wav", "flac", "ogg", "oga", "m4a", "aac", "opus", "aiff",
    "md", "markdown", "mdown", "txt", "csv", "tsv", "json", "yaml", "yml", "toml", "xml", "html",
    "htm", "log",
];

/// Directory/file components that must never be served via `chat.file`.
const SENSITIVE_DIR_COMPONENTS: &[&str] = &[".ssh", ".gnupg", ".aws", ".kube", ".docker"];
const SENSITIVE_FILE_NAMES: &[&str] = &[
    "phone.json",
    "server-secrets.json",
    "oauth.json",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    ".netrc",
    "authorized_keys",
    "known_hosts",
    "credentials",
    "credentials.json",
];

/// Active chat context exposed to the Markdown renderer for the current frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatFileContext {
    /// Owning SSH host when rendering a remote chat (`None` for local sessions).
    pub remote_host: Option<String>,
    /// Daemon-side workspace root path (without `ssh://host`).
    pub remote_root: Option<String>,
    /// Daemon-side session file path (without `ssh://host`).
    pub remote_chat: Option<String>,
}

/// Parsed local/daemon file reference from a Markdown image destination or link target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalFileRef {
    /// Decoded path string (may start with `/`, a Windows drive like `C:\`, or `~/`).
    pub path: String,
    /// Optional 1-based line number extracted from `#L42` or `:42[:col]`.
    pub line: Option<usize>,
}

/// Parse a Markdown image/link destination that refers to an explicit local/daemon path:
/// `file://...`, `~/...`, Unix absolute `/...`, or Windows drive path `C:\...` / `C:/...`.
///
/// Rejects web URLs, `data:` URIs, custom schemes (`javascript:`, `vscode://`), relative paths,
/// empty strings, and NUL bytes.
pub fn parse_local_file_ref(input: &str) -> Option<LocalFileRef> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let (body, line) = split_location(trimmed);
    if body.is_empty() || body.contains('\0') {
        return None;
    }
    let lower = body.to_ascii_lowercase();
    let path = if lower.starts_with("file://") {
        let parsed = url::Url::parse(body).ok()?;
        let host = parsed.host_str().unwrap_or("");
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            // Preserve UNC paths on Windows only; refuse arbitrary remote hosts on Unix.
            if !cfg!(windows) {
                return None;
            }
        }
        let decoded = percent_decode(parsed.path());
        if decoded.is_empty() || decoded.contains('\0') {
            return None;
        }
        normalize_file_url_path(&decoded, host)
    } else if body.starts_with("~/")
        || body.starts_with("~\\")
        || is_windows_drive_path(body)
        || body.starts_with('/')
    {
        let decoded = percent_decode(body);
        if decoded.contains('\0') {
            return None;
        }
        decoded
    } else {
        return None;
    };
    Some(LocalFileRef { path, line })
}

fn normalize_file_url_path(decoded_path: &str, host: &str) -> String {
    // Strip leading slash before Windows drive letter (`file:///C:/foo` -> `C:/foo`).
    let bytes = decoded_path.as_bytes();
    if bytes.len() >= 4
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes[3] == b'/' || bytes[3] == b'\\')
    {
        return decoded_path[1..].to_string();
    }
    if cfg!(windows) && !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return format!("//{host}{decoded_path}");
    }
    decoded_path.to_string()
}

/// Convert a local filesystem path into the unencoded `file://` URI expected by egui's loader.
pub fn to_loader_file_uri(path: &Path) -> String {
    #[cfg(windows)]
    {
        let p = path.to_string_lossy().replace('\\', "/");
        if p.starts_with("//") {
            format!("file:{p}")
        } else {
            format!("file:///{p}")
        }
    }
    #[cfg(not(windows))]
    {
        format!("file://{}", path.display())
    }
}

pub fn expand_tilde_with_home(raw: &str, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return Some(home?.join(rest));
    }
    Some(PathBuf::from(raw))
}

pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn is_safe_external_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SAFE_EXTERNAL_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn mime_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("ico") => "image/x-icon",
        Some("tif" | "tiff") => "image/tiff",
        Some("svg") => "image/svg+xml",
        Some("heic") => "image/heic",
        Some("heif") => "image/heif",
        Some("avif") => "image/avif",
        Some("pdf") => "application/pdf",
        Some("md" | "markdown" | "mdown") => "text/markdown",
        Some("txt" | "log") => "text/plain",
        Some("csv") => "text/csv",
        Some("tsv") => "text/tab-separated-values",
        Some("json") => "application/json",
        Some("yaml" | "yml") => "application/yaml",
        Some("toml") => "application/toml",
        Some("xml") => "application/xml",
        Some("html" | "htm") => "text/html",
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg" | "oga") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("flac") => "audio/flac",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

/// Normalize a POSIX path string lexically (`..` and `.` resolved without filesystem I/O).
/// Used to check whether a remote path stays within a remote workspace root string.
pub fn normalize_remote_path(path: &str) -> Option<String> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    if !path.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    Some(format!("/{}", parts.join("/")))
}

/// True when `remote_path` is strictly inside `remote_root` after lexical normalization.
pub fn is_within_remote_root(remote_path: &str, remote_root: &str) -> bool {
    let Some(norm_path) = normalize_remote_path(remote_path) else {
        return false;
    };
    let Some(norm_root) = normalize_remote_path(remote_root) else {
        return false;
    };
    if norm_root == "/" {
        return false;
    }
    norm_path == norm_root || norm_path.starts_with(&format!("{norm_root}/"))
}

/// Compute the daemon's allowed roots for `chat.file`.
pub fn allowed_roots(
    workspace_root: Option<&Path>,
    home_dir: Option<&Path>,
    extra_roots: &[PathBuf],
) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(ws) = workspace_root
        && ws.is_dir()
    {
        candidates.push(ws.to_path_buf());
    }
    if let Some(home) = home_dir {
        candidates.push(home.join(".gemini").join("antigravity-cli").join("brain"));
        candidates.push(home.join(".gemini").join("antigravity").join("brain"));
    }
    for root in extra_roots {
        candidates.push(root.clone());
    }
    let mut out = Vec::new();
    for dir in candidates {
        if let Ok(canon) = std::fs::canonicalize(&dir)
            && !out.contains(&canon)
        {
            out.push(canon);
        }
    }
    out
}

/// Default oxi artifact/media directories allowed on a daemon (never `config_dir()`, which holds
/// `phone.json` and `server-secrets.json`, and never the client-side `remote-chat-files` cache).
pub fn default_oxi_artifact_roots() -> Vec<PathBuf> {
    vec![
        crate::app_dirs::data_dir().join("images"),
        crate::app_dirs::data_dir().join(crate::image_gen::GENERATED_DIR),
    ]
}

/// True when `path` hits a sensitive credential/key/config location that must never be served.
pub fn is_sensitive_path(path: &Path, config_dir: Option<&Path>) -> bool {
    if let Some(cfg) = config_dir {
        if let Ok(canon_cfg) = std::fs::canonicalize(cfg) {
            if path.starts_with(&canon_cfg) {
                return true;
            }
        } else if path.starts_with(cfg) {
            return true;
        }
    }
    for comp in path.components() {
        if let Component::Normal(name) = comp {
            let s = name.to_string_lossy();
            let lower = s.to_ascii_lowercase();
            if SENSITIVE_DIR_COMPONENTS.iter().any(|d| *d == lower) {
                return true;
            }
            if lower == "keychains" {
                return true;
            }
        }
    }
    if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = file_name.to_ascii_lowercase();
        if SENSITIVE_FILE_NAMES.iter().any(|n| *n == lower) {
            return true;
        }
    }
    false
}

/// Validate a requested chat file path against allowed roots, symlink escapes, sensitivity rules,
/// and extension allowlist (outside workspace root). Returns the canonical regular file path.
pub fn validate_chat_file_path(
    raw_ref: &str,
    workspace_root: Option<&Path>,
    home_dir: Option<&Path>,
    extra_roots: &[PathBuf],
    config_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let parsed = parse_local_file_ref(raw_ref)
        .ok_or_else(|| format!("invalid_path: not a valid absolute file path: {raw_ref}"))?;
    let path_buf = expand_tilde_with_home(&parsed.path, home_dir)
        .ok_or_else(|| "invalid_path: cannot resolve home directory".to_string())?;
    if !path_buf.is_absolute() {
        return Err(format!("invalid_path: path must be absolute: {raw_ref}"));
    }

    let canonical = match std::fs::canonicalize(&path_buf) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("not_found: {}", path_buf.display()));
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(format!("access_denied: {}", path_buf.display()));
        }
        Err(e) => return Err(format!("other: {}: {e}", path_buf.display())),
    };

    let meta = std::fs::metadata(&canonical)
        .map_err(|e| format!("other: {}: {e}", canonical.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "access_denied: not a regular file: {}",
            canonical.display()
        ));
    }

    if is_sensitive_path(&canonical, config_dir) {
        return Err(format!(
            "access_denied: sensitive path is blocked: {}",
            canonical.display()
        ));
    }

    let canon_ws = workspace_root.and_then(|ws| std::fs::canonicalize(ws).ok());
    let in_workspace = canon_ws
        .as_ref()
        .is_some_and(|ws| canonical.starts_with(ws));

    if !in_workspace {
        let roots = allowed_roots(None, home_dir, extra_roots);
        if !roots.iter().any(|root| canonical.starts_with(root)) {
            return Err(format!(
                "access_denied: path is outside allowed directories: {}",
                canonical.display()
            ));
        }
        if !is_safe_external_extension(&canonical) {
            return Err(format!(
                "access_denied: file type is not allowed outside workspace: {}",
                canonical.display()
            ));
        }
    }

    Ok(canonical)
}

/// Serve a single chunk of a validated chat file for the `chat.file` RPC.
pub fn read_chat_file_chunk(
    params: &Value,
    home_dir: Option<&Path>,
    extra_roots: &[PathBuf],
    config_dir: Option<&Path>,
) -> Result<Value, String> {
    let raw_path = params["path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "invalid_path: missing parameter: path".to_string())?;
    let ws_root = params["root"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(Path::new);
    let canonical = validate_chat_file_path(raw_path, ws_root, home_dir, extra_roots, config_dir)?;

    let meta = std::fs::metadata(&canonical)
        .map_err(|e| format!("other: {}: {e}", canonical.display()))?;
    let max_bytes = params["max"]
        .as_u64()
        .unwrap_or(CHAT_FILE_MAX_BYTES)
        .min(CHAT_FILE_MAX_BYTES);
    if meta.len() > max_bytes {
        return Err(format!(
            "too_large: file is {} bytes (limit {} bytes)",
            meta.len(),
            max_bytes
        ));
    }

    let offset = params["offset"].as_u64().unwrap_or(0);
    if offset > meta.len() {
        return Err(format!(
            "invalid_path: offset {offset} exceeds file length {}",
            meta.len()
        ));
    }
    let limit = params["limit"]
        .as_u64()
        .unwrap_or(CHAT_FILE_CHUNK_BYTES)
        .clamp(1, CHAT_FILE_CHUNK_BYTES);

    let mut file = std::fs::File::open(&canonical)
        .map_err(|e| format!("other: {}: {e}", canonical.display()))?;
    if offset > 0 {
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("other: seek failed: {e}"))?;
    }
    let mut buf = Vec::with_capacity((meta.len().saturating_sub(offset)).min(limit) as usize);
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(|e| format!("other: read failed: {e}"))?;
    let next_offset = offset + buf.len() as u64;
    let eof = next_offset >= meta.len();

    let name = canonical
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);

    Ok(json!({
        "data": base64::engine::general_purpose::STANDARD.encode(&buf),
        "mime": mime_for_path(&canonical),
        "name": name,
        "len": meta.len(),
        "offset": offset,
        "eof": eof,
        "modified": modified,
        "is_image": is_image_path(&canonical),
    }))
}

/// Human-readable message for a `chat.file` RPC error.
pub fn format_remote_file_error(host: &str, err: &str) -> String {
    let lower = err.to_ascii_lowercase();
    if lower.starts_with("not_found:") {
        format!("File not found on {host}")
    } else if lower.starts_with("access_denied:") {
        if lower.contains("sensitive") {
            "Access denied: sensitive file blocked".to_string()
        } else if lower.contains("file type") {
            "Access denied: file type not allowed".to_string()
        } else if lower.contains("outside allowed") {
            "Access denied: outside allowed folders".to_string()
        } else {
            format!("Access denied on {host}")
        }
    } else if lower.starts_with("too_large:") {
        "File is too large to preview (max 20 MB)".to_string()
    } else if lower.contains("unknown method") {
        format!("Update oxi on {host} to view remote chat files")
    } else if lower.contains("not connected") || lower.contains("did not answer") {
        format!("{host} is offline or unreachable")
    } else {
        err.to_string()
    }
}

/// Fetch a complete file from `host` using chunked `chat.file` RPC calls and persist it in the
/// local client cache. Returns `(bytes, cached_path, is_image, filename)`.
pub fn fetch_remote_chat_file(
    host: &str,
    root: Option<&str>,
    chat: Option<&str>,
    remote_path: &str,
) -> Result<(Vec<u8>, PathBuf, bool, String), String> {
    let cached_path = remote_cache_path(host, remote_path);
    if cached_path.is_file()
        && let Ok(meta) = std::fs::metadata(&cached_path)
        && meta.len() > 0
        && meta.len() <= CHAT_FILE_MAX_BYTES
        && let Ok(bytes) = std::fs::read(&cached_path)
    {
        let name = cached_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let is_img = is_image_path(&cached_path);
        return Ok((bytes, cached_path, is_img, name));
    }

    let mut all_bytes = Vec::new();
    let mut offset = 0u64;
    let mut name = String::new();
    let mut is_img = is_image_path(Path::new(remote_path));
    loop {
        let mut params = json!({
            "path": remote_path,
            "offset": offset,
            "limit": CHAT_FILE_CHUNK_BYTES,
            "max": CHAT_FILE_MAX_BYTES,
        });
        if let Some(r) = root {
            params["root"] = json!(r);
        }
        if let Some(c) = chat {
            params["chat"] = json!(c);
        }
        let resp = crate::remote::client::call(host, "chat.file", params, FETCH_TIMEOUT)
            .map_err(|e| format_remote_file_error(host, &e))?;
        let data_b64 = resp["data"].as_str().unwrap_or_default();
        let chunk = base64::engine::general_purpose::STANDARD
            .decode(data_b64.as_bytes())
            .map_err(|e| format!("Invalid file payload from {host}: {e}"))?;
        let total = resp["len"].as_u64().unwrap_or(0);
        if total > CHAT_FILE_MAX_BYTES
            || (all_bytes.len() + chunk.len()) as u64 > CHAT_FILE_MAX_BYTES
        {
            return Err("File is too large to preview (max 20 MB)".to_string());
        }
        if name.is_empty()
            && let Some(n) = resp["name"].as_str()
            && !n.is_empty()
        {
            name = n.to_string();
        }
        if let Some(img_flag) = resp["is_image"].as_bool() {
            is_img = img_flag;
        }
        let chunk_len = chunk.len() as u64;
        all_bytes.extend_from_slice(&chunk);
        offset += chunk_len;
        let eof = resp["eof"].as_bool().unwrap_or(true);
        if eof || chunk_len == 0 {
            break;
        }
    }

    if !name.is_empty() {
        let dir = cached_path.parent().unwrap_or_else(|| Path::new("."));
        let target = dir.join(sanitize_cache_filename(&name));
        let _ = crate::fsutil::write_atomic(&target, &all_bytes);
        prune_disk_cache();
        return Ok((all_bytes, target, is_img, name));
    }
    let _ = crate::fsutil::write_atomic(&cached_path, &all_bytes);
    prune_disk_cache();
    let fallback_name = cached_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    Ok((all_bytes, cached_path, is_img, fallback_name))
}

/// Stable local cache path for a remote file.
pub fn remote_cache_path(host: &str, remote_path: &str) -> PathBuf {
    let host_hash = short_sha256(host);
    let path_hash = short_sha256(remote_path);
    let raw_name = Path::new(remote_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let safe_name = sanitize_cache_filename(&raw_name);
    crate::app_dirs::cache_dir()
        .join("remote-chat-files")
        .join(host_hash)
        .join(path_hash)
        .join(safe_name)
}

pub fn sanitize_cache_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(
                c,
                '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
            ) || c.is_control()
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches([' ', '.']);
    if trimmed.is_empty() || trimmed == ".." {
        "file".to_string()
    } else {
        trimmed.chars().take(180).collect()
    }
}

fn short_sha256(s: &str) -> String {
    let digest = Sha256::digest(s.as_bytes());
    let mut out = String::with_capacity(24);
    for b in &digest[..12] {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn prune_disk_cache() {
    let root = crate::app_dirs::cache_dir().join("remote-chat-files");
    if !root.is_dir() {
        return;
    }
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total = 0u64;
    collect_files(&root, &mut files, &mut total);
    if total <= DISK_CACHE_MAX_BYTES {
        return;
    }
    files.sort_by_key(|(_, _, modified)| *modified);
    for (path, len, _) in files {
        if total <= DISK_CACHE_MAX_BYTES {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

fn collect_files(
    dir: &Path,
    out: &mut Vec<(PathBuf, u64, std::time::SystemTime)>,
    total: &mut u64,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            collect_files(&p, out, total);
        } else if meta.is_file() {
            let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            *total = total.saturating_add(meta.len());
            out.push((p, meta.len(), mtime));
        }
    }
}

// ---- In-memory state for async inline remote image rendering -------------------------------

#[derive(Clone)]
pub enum RemoteImageEntry {
    Loading,
    Ready { uri: String, bytes: Arc<[u8]> },
    Error(String),
}

type RemoteImageMap = HashMap<(String, String), RemoteImageEntry>;

fn image_cache() -> &'static Mutex<RemoteImageMap> {
    static CACHE: OnceLock<Mutex<RemoteImageMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Look up (and start fetching in the background if missing) a remote chat image.
pub fn poll_remote_image(
    ctx: &eframe::egui::Context,
    host: &str,
    root: Option<&str>,
    chat: Option<&str>,
    remote_path: &str,
) -> RemoteImageEntry {
    let key = (host.to_string(), remote_path.to_string());
    {
        let mut cache = image_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(&key) {
            return entry.clone();
        }
        cache.insert(key.clone(), RemoteImageEntry::Loading);
    }

    let host_owned = host.to_string();
    let root_owned = root.map(str::to_string);
    let chat_owned = chat.map(str::to_string);
    let path_owned = remote_path.to_string();
    let uri = format!(
        "bytes://remote-chat-{}-{}",
        short_sha256(&host_owned),
        short_sha256(&path_owned)
    );
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("oxi-remote-chat-image".into())
        .spawn(move || {
            let result = fetch_remote_chat_file(
                &host_owned,
                root_owned.as_deref(),
                chat_owned.as_deref(),
                &path_owned,
            );
            let entry = match result {
                Ok((bytes, _, _, _)) => {
                    let bytes: Arc<[u8]> = bytes.into();
                    repaint.include_bytes(uri.clone(), bytes.clone());
                    RemoteImageEntry::Ready { uri, bytes }
                }
                Err(msg) => RemoteImageEntry::Error(msg),
            };
            image_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, entry);
            repaint.request_repaint();
        });
    if spawned.is_err() {
        let entry = RemoteImageEntry::Error("Could not start image loader thread".to_string());
        image_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((host.to_string(), remote_path.to_string()), entry.clone());
        return entry;
    }
    RemoteImageEntry::Loading
}

/// Remove a cached error/entry so the next frame retries fetching from the remote daemon.
pub fn clear_remote_image_entry(host: &str, remote_path: &str) {
    let key = (host.to_string(), remote_path.to_string());
    image_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&key);
}

#[cfg(test)]
pub(crate) fn insert_remote_image_for_test(host: &str, remote_path: &str, entry: RemoteImageEntry) {
    image_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((host.to_string(), remote_path.to_string()), entry);
}

// ---- Small URL/path splitting helpers ------------------------------------------------------

fn split_location(link: &str) -> (&str, Option<usize>) {
    let (body, fragment) = match link.split_once('#') {
        Some((body, fragment)) => (body, Some(fragment)),
        None => (link, None),
    };
    let mut line = fragment.and_then(fragment_line);
    let body = match split_line_suffix(body) {
        (body, Some(suffix_line)) => {
            line = line.or(Some(suffix_line));
            body
        }
        (body, None) => body,
    };
    (body, line)
}

fn fragment_line(fragment: &str) -> Option<usize> {
    let digits: String = fragment
        .trim_start_matches(['L', 'l'])
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok().filter(|line| *line > 0)
}

fn split_line_suffix(body: &str) -> (&str, Option<usize>) {
    let mut parts = body.rsplitn(3, ':');
    let last = parts.next().unwrap_or_default();
    let middle = parts.next();
    let rest = parts.next();
    let is_number = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    match (middle, rest) {
        (Some(line), Some(path)) if is_number(line) && is_number(last) && !path.is_empty() => {
            (path, line.parse().ok())
        }
        (Some(_), _) if is_number(last) => {
            let path = &body[..body.len() - last.len() - 1];
            if path.is_empty() || is_windows_drive_path(body) && path.len() == 1 {
                (body, None)
            } else {
                (path, last.parse().ok())
            }
        }
        _ => (body, None),
    }
}

fn is_windows_drive_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

pub fn percent_decode(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = crate::fsutil::unique_temp_path(&std::env::temp_dir(), tag, "d");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_local_and_file_uri_references_and_rejects_unsafe_schemes() {
        assert_eq!(
            parse_local_file_ref("/Users/manu/.gemini/antigravity-cli/brain/id/img.jpg"),
            Some(LocalFileRef {
                path: "/Users/manu/.gemini/antigravity-cli/brain/id/img.jpg".into(),
                line: None,
            })
        );
        assert_eq!(
            parse_local_file_ref("file:///Users/manu/my%20pics/floating%20island.jpg"),
            Some(LocalFileRef {
                path: "/Users/manu/my pics/floating island.jpg".into(),
                line: None,
            })
        );
        assert_eq!(
            parse_local_file_ref("file:///Users/manu/src/main.rs#L42"),
            Some(LocalFileRef {
                path: "/Users/manu/src/main.rs".into(),
                line: Some(42),
            })
        );
        assert_eq!(
            parse_local_file_ref("~/Pictures/cat.png"),
            Some(LocalFileRef {
                path: "~/Pictures/cat.png".into(),
                line: None,
            })
        );
        assert_eq!(
            parse_local_file_ref("file:///C:/Users/me/pic.png"),
            Some(LocalFileRef {
                path: "C:/Users/me/pic.png".into(),
                line: None,
            })
        );

        for rejected in [
            "",
            "relative/path.png",
            "../escape.png",
            "https://example.com/a.png",
            "http://example.com/a.png",
            "data:image/png;base64,AAAA",
            "javascript:alert(1)",
            "vscode://file/etc/passwd",
            "/tmp/a\0b.png",
        ] {
            assert_eq!(
                parse_local_file_ref(rejected),
                None,
                "should reject {rejected}"
            );
        }
    }

    #[test]
    fn remote_root_containment_blocks_traversal() {
        assert!(is_within_remote_root(
            "/Users/manu/proj/a.rs",
            "/Users/manu/proj"
        ));
        assert!(is_within_remote_root(
            "/Users/manu/proj/sub/../a.rs",
            "/Users/manu/proj"
        ));
        assert!(!is_within_remote_root(
            "/Users/manu/proj-other/a.rs",
            "/Users/manu/proj"
        ));
        assert!(!is_within_remote_root(
            "/Users/manu/proj/../secret",
            "/Users/manu/proj"
        ));
        assert!(!is_within_remote_root("/etc/passwd", "/"));
    }

    #[test]
    fn validation_allows_workspace_and_brain_dirs_and_blocks_escapes_and_secrets() {
        let base = temp_dir("oxi-chat-files-sec");
        let ws = base.join("ws");
        let home = base.join("home");
        let brain = home.join(".gemini/antigravity-cli/brain/conv-1");
        let outside = base.join("outside");
        let cfg = base.join("cfg/oxi");
        let ssh = home.join(".ssh");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&brain).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&ssh).unwrap();

        let ws_code = ws.join("main.rs");
        let brain_img = brain.join("floating.jpg");
        let brain_script = brain.join("bad.sh");
        let outside_img = outside.join("secret.png");
        let secret_phone = cfg.join("phone.json");
        let ws_phone = ws.join("phone.json");
        let ssh_key = ssh.join("id_ed25519");

        std::fs::write(&ws_code, b"fn main() {}").unwrap();
        std::fs::write(&brain_img, b"fakejpg").unwrap();
        std::fs::write(&brain_script, b"#!/bin/sh").unwrap();
        std::fs::write(&outside_img, b"fakepng").unwrap();
        std::fs::write(&secret_phone, b"{}").unwrap();
        std::fs::write(&ws_phone, b"{}").unwrap();
        std::fs::write(&ssh_key, b"KEY").unwrap();

        // Allowed: file in workspace (even source code).
        assert!(
            validate_chat_file_path(
                &ws_code.to_string_lossy(),
                Some(&ws),
                Some(&home),
                &[],
                Some(&cfg),
            )
            .is_ok()
        );

        // Allowed: image in antigravity-cli brain dir.
        assert!(
            validate_chat_file_path(
                &format!("file://{}", brain_img.display()),
                Some(&ws),
                Some(&home),
                &[],
                Some(&cfg),
            )
            .is_ok()
        );

        // Denied: executable/script outside workspace even inside brain dir.
        assert!(
            validate_chat_file_path(
                &brain_script.to_string_lossy(),
                Some(&ws),
                Some(&home),
                &[],
                Some(&cfg),
            )
            .unwrap_err()
            .starts_with("access_denied:")
        );

        // Denied: path traversal escaping allowed root.
        let traversal = format!("{}/../../../../outside/secret.png", brain.display());
        assert!(
            validate_chat_file_path(&traversal, Some(&ws), Some(&home), &[], Some(&cfg),).is_err()
        );

        // Denied: outside all allowed roots.
        assert!(
            validate_chat_file_path(
                &outside_img.to_string_lossy(),
                Some(&ws),
                Some(&home),
                &[],
                Some(&cfg),
            )
            .unwrap_err()
            .starts_with("access_denied:")
        );

        // Denied: sensitive files even inside workspace or home.
        for bad in [&secret_phone, &ws_phone, &ssh_key] {
            assert!(
                validate_chat_file_path(
                    &bad.to_string_lossy(),
                    Some(&ws),
                    Some(&home),
                    &[],
                    Some(&cfg),
                )
                .unwrap_err()
                .starts_with("access_denied:")
            );
        }

        // Denied: symlink inside brain/workspace pointing outside allowed roots.
        #[cfg(unix)]
        {
            let escape_link = brain.join("escape.png");
            std::os::unix::fs::symlink(&outside_img, &escape_link).unwrap();
            assert!(
                validate_chat_file_path(
                    &escape_link.to_string_lossy(),
                    Some(&ws),
                    Some(&home),
                    &[],
                    Some(&cfg),
                )
                .unwrap_err()
                .starts_with("access_denied:")
            );
        }

        // Not found.
        assert!(
            validate_chat_file_path(
                &brain.join("missing.jpg").to_string_lossy(),
                Some(&ws),
                Some(&home),
                &[],
                Some(&cfg),
            )
            .unwrap_err()
            .starts_with("not_found:")
        );

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn chunked_read_respects_offset_limit_and_max() {
        let base = temp_dir("oxi-chat-files-chunk");
        let ws = base.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let file = ws.join("sample.bin");
        std::fs::write(&file, b"0123456789abcdef").unwrap();

        let first = read_chat_file_chunk(
            &json!({
                "path": file.to_string_lossy(),
                "root": ws.to_string_lossy(),
                "offset": 0,
                "limit": 6,
            }),
            None,
            &[],
            None,
        )
        .unwrap();
        assert_eq!(first["eof"], false);
        assert_eq!(first["len"], 16);
        let d1 = base64::engine::general_purpose::STANDARD
            .decode(first["data"].as_str().unwrap())
            .unwrap();
        assert_eq!(&d1, b"012345");

        let second = read_chat_file_chunk(
            &json!({
                "path": file.to_string_lossy(),
                "root": ws.to_string_lossy(),
                "offset": 6,
                "limit": 20,
            }),
            None,
            &[],
            None,
        )
        .unwrap();
        assert_eq!(second["eof"], true);
        let d2 = base64::engine::general_purpose::STANDARD
            .decode(second["data"].as_str().unwrap())
            .unwrap();
        assert_eq!(&d2, b"6789abcdef");

        let too_big = read_chat_file_chunk(
            &json!({
                "path": file.to_string_lossy(),
                "root": ws.to_string_lossy(),
                "max": 4,
            }),
            None,
            &[],
            None,
        )
        .unwrap_err();
        assert!(too_big.starts_with("too_large:"));

        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn sanitize_filename_and_error_formatting() {
        assert_eq!(sanitize_cache_filename("a/b:c*?.png"), "a_b_c__.png");
        assert_eq!(sanitize_cache_filename(".."), "file");
        assert!(format_remote_file_error("mini", "not_found: /x").contains("not found"));
        assert!(format_remote_file_error("mini", "access_denied: sensitive").contains("sensitive"));
        assert!(format_remote_file_error("mini", "too_large: 999").contains("too large"));
        assert!(
            format_remote_file_error("mini", "unknown method: chat.file").contains("Update oxi")
        );
        assert!(format_remote_file_error("mini", "Not connected to mini").contains("offline"));
    }
}
