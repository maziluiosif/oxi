//! Where a clicked link goes.
//!
//! - Standard web links (`http`, `https`, `mailto`) go to the browser, except direct `.pdf` web
//!   URLs which open in an oxi browser tab.
//! - Links to files in the active workspace (`src/main.rs`, `src/main.rs#L42`, `src/main.rs:42:7`,
//!   `file:///…/src/main.rs`) open in an Oxi editor or preview tab at that line.
//! - Explicit local file links outside the workspace (`file:///…`, `~/…`, or absolute paths)
//!   pointing at safe in-app viewable documents, PDFs, images/GIFs, or readable notes open directly
//!   inside Oxi in a read-only viewer tab rather than being handed to the OS.
//! - Anything else (custom URL schemes, relative `../` escapes, missing files, executables,
//!   system files like `/etc/passwd`) is dropped to protect against prompt-injected links.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eframe::egui;

use super::OxiApp;
use super::file_explorer::MediaKind;
use super::layout::TabId;

enum RemoteOpenOutcome {
    Image {
        bytes: Vec<u8>,
    },
    File {
        cached_path: PathBuf,
        line: Option<usize>,
        /// The worktree the link was clicked in, which another can have replaced on screen.
        worktree: PathBuf,
        /// The chat tab it was clicked in: the file opens beside it while split.
        from: Option<TabId>,
    },
}

type RemoteOpenQueue = Arc<Mutex<Vec<Result<RemoteOpenOutcome, String>>>>;

fn remote_open_queue(ctx: &egui::Context) -> RemoteOpenQueue {
    let id = egui::Id::new("oxi_remote_chat_file_opens");
    ctx.data_mut(|d| {
        if let Some(q) = d.get_temp::<RemoteOpenQueue>(id) {
            return q;
        }
        let q = Arc::new(Mutex::new(Vec::new()));
        d.insert_temp(id, q.clone());
        q
    })
}

/// Plain-text document extensions safe to preview in-app even when referenced outside the
/// workspace (never executables, shell scripts, or arbitrary system files).
const SAFE_EXTERNAL_TEXT_EXTENSIONS: &[&str] = &[
    "md", "markdown", "mdown", "txt", "csv", "tsv", "json", "yaml", "yml", "toml", "xml", "html",
    "htm", "log",
];

impl OxiApp {
    /// Active remote `(host, remote_root, remote_chat)` if the active workspace lives on a remote
    /// SSH daemon.
    fn active_remote_chat_target(&self) -> Option<(String, String, Option<String>)> {
        if self.conv.no_workspace {
            return None;
        }
        let ws = self.conv.workspaces.get(self.conv.active_workspace)?;
        let (host, remote_root) = crate::remote::split(&ws.root_path)?;
        let remote_chat = ws
            .sessions
            .get(ws.active)
            .and_then(|s| s.session_file.as_deref())
            .map(|f| crate::remote::path_of(f).into_owned());
        Some((host.to_string(), remote_root.into_owned(), remote_chat))
    }

    fn drain_remote_chat_opens(&mut self, ctx: &egui::Context) {
        let queue = remote_open_queue(ctx);
        let ready: Vec<_> = queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for item in ready {
            match item {
                Ok(RemoteOpenOutcome::Image { bytes }) => {
                    crate::ui::image_viewer::open(ctx, &bytes);
                }
                Ok(RemoteOpenOutcome::File {
                    cached_path,
                    line,
                    worktree,
                    from,
                }) => {
                    if worktree == self.layout_root(self.conv.active_workspace) {
                        self.routed_from(from, |app| {
                            app.open_external_preview_file(cached_path, line);
                        });
                    } else {
                        self.open_file_out_of_sight(cached_path, &worktree, from);
                    }
                }
                Err(msg) => {
                    crate::ui::chrome::show_error_toast(ctx, msg.clone());
                    self.notify_composer(msg);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_and_open_remote_link(
        &mut self,
        ctx: &egui::Context,
        host: String,
        remote_root: String,
        remote_chat: Option<String>,
        remote_path: String,
        line: Option<usize>,
        in_chat: bool,
    ) {
        let queue = remote_open_queue(ctx);
        let repaint = ctx.clone();
        let worktree = self.layout_root(self.conv.active_workspace);
        let from = self
            .current_chat_key()
            .filter(|_| in_chat)
            .and_then(|key| self.chat_tab_of(key.workspace_idx, key.session_idx));
        let file_name = Path::new(&remote_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| remote_path.clone());
        self.notify_composer(format!("Fetching {file_name} from {host}\u{2026}"));
        let spawned = std::thread::Builder::new()
            .name("oxi-remote-chat-open".into())
            .spawn(move || {
                let res = crate::chat_files::fetch_remote_chat_file(
                    &host,
                    Some(&remote_root),
                    remote_chat.as_deref(),
                    &remote_path,
                )
                .map(|(bytes, cached_path, is_image, _name)| {
                    if is_image {
                        RemoteOpenOutcome::Image { bytes }
                    } else {
                        RemoteOpenOutcome::File {
                            cached_path,
                            line,
                            worktree,
                            from,
                        }
                    }
                });
                queue.lock().unwrap_or_else(|e| e.into_inner()).push(res);
                repaint.request_repaint();
            });
        if let Err(e) = spawned {
            let msg = format!("Could not fetch {file_name}: {e}");
            crate::ui::chrome::show_error_toast(ctx, msg.clone());
            self.notify_composer(msg);
        }
    }

    /// Take this frame's link clicks away from eframe's default browser handling where they
    /// should go elsewhere. Call after everything that can emit a link has been drawn.
    pub(crate) fn route_opened_links(&mut self, ctx: &egui::Context) {
        self.drain_remote_chat_opens(ctx);
        let mut files = Vec::new();
        let mut in_app_web_docs = Vec::new();
        ctx.output_mut(|output| {
            output.commands.retain(|command| match command {
                egui::OutputCommand::OpenUrl(open) if is_in_app_web_pdf_link(&open.url) => {
                    in_app_web_docs.push(open.url.clone());
                    false
                }
                egui::OutputCommand::OpenUrl(open) if !is_web_link(&open.url) => {
                    files.push(open.url.clone());
                    false
                }
                _ => true,
            });
        });

        let from_chat = std::mem::take(&mut self.layouts.groups.chat_links);
        for url in in_app_web_docs {
            self.open_link(from_chat.contains(&url), |app| app.open_browser_url(&url));
        }

        let remote_target = self.active_remote_chat_target();
        let root = PathBuf::from(&self.active_workspace().root_path);
        for link in files {
            let in_chat = from_chat.contains(&link);
            if let Some((ref host, ref remote_root, ref remote_chat)) = remote_target
                && let Some(local_ref) = crate::chat_files::parse_local_file_ref(&link)
            {
                let in_ws = crate::chat_files::is_within_remote_root(&local_ref.path, remote_root);
                if in_ws && !crate::chat_files::is_image_path(Path::new(&local_ref.path)) {
                    let remote_uri = PathBuf::from(crate::remote::location(host, &local_ref.path));
                    self.open_link(in_chat, |app| {
                        app.open_file_at_line(remote_uri, local_ref.line);
                    });
                } else {
                    self.fetch_and_open_remote_link(
                        ctx,
                        host.clone(),
                        remote_root.clone(),
                        remote_chat.clone(),
                        local_ref.path,
                        local_ref.line,
                        in_chat,
                    );
                }
                continue;
            }
            if let Some((path, line)) = workspace_file_link(&link, &root) {
                if crate::chat_files::is_image_path(&path)
                    && let Ok(bytes) = std::fs::read(&path)
                {
                    crate::ui::image_viewer::open(ctx, &bytes);
                } else {
                    self.open_link(in_chat, |app| {
                        app.open_file_at_line(path, line);
                    });
                }
            } else if let Some((path, line)) = external_preview_file_link(&link) {
                if crate::chat_files::is_image_path(&path)
                    && let Ok(bytes) = std::fs::read(&path)
                {
                    crate::ui::image_viewer::open(ctx, &bytes);
                } else {
                    self.open_link(in_chat, |app| app.open_external_preview_file(path, line));
                }
            } else if let Some(local_ref) = crate::chat_files::parse_local_file_ref(&link) {
                let p = crate::chat_files::expand_tilde_with_home(
                    &local_ref.path,
                    crate::app_dirs::home_dir().as_deref(),
                )
                .unwrap_or_else(|| PathBuf::from(&local_ref.path));
                let msg = if !p.exists() {
                    format!(
                        "File not found: {}",
                        crate::logging::excerpt(&local_ref.path)
                    )
                } else {
                    format!(
                        "Not opened: {} is not a viewable file type",
                        crate::logging::excerpt(&local_ref.path)
                    )
                };
                crate::ui::chrome::show_error_toast(ctx, msg.clone());
                self.notify_composer(msg);
            } else {
                self.notify_composer(format!(
                    "Not opened: {} is not a web link or a viewable file",
                    crate::logging::excerpt(&link)
                ));
            }
        }
    }

    /// Runs `open` for a clicked link. What the chat links to opens beside it while split.
    fn open_link(&mut self, in_chat: bool, open: impl FnOnce(&mut Self)) {
        if in_chat {
            self.routed_from_chat(open);
        } else {
            open(self);
        }
    }

    /// Open a truncated tool's full output file: inside the workspace it opens in an editor tab;
    /// temporary spill files open in the built-in text viewer modal.
    pub(crate) fn open_tool_output_file(&mut self, ctx: &egui::Context, raw_path: &str) {
        const MAX_VIEW_BYTES: usize = 512 * 1024;
        let root = PathBuf::from(&self.active_workspace().root_path);
        if let Some((path, line)) = workspace_file_link(raw_path, &root) {
            // The chat's link: beside it while split.
            self.routed_from_chat(|app| {
                app.open_file_at_line(path, line);
            });
            return;
        }
        let path = Path::new(raw_path);
        if !path.is_file() {
            crate::ui::chrome::show_error_toast(ctx, "Full output file is no longer available");
            return;
        }
        match std::fs::read(path) {
            Ok(bytes) => {
                let truncated = bytes.len() > MAX_VIEW_BYTES;
                let slice = &bytes[..bytes.len().min(MAX_VIEW_BYTES)];
                let mut text = String::from_utf8_lossy(slice).into_owned();
                if truncated {
                    text.push_str(&format!(
                        "\n\n… (showing first {} KiB of {} KiB)",
                        MAX_VIEW_BYTES / 1024,
                        bytes.len().div_ceil(1024)
                    ));
                }
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| raw_path.to_owned());
                crate::ui::text_attachment::open(ctx, &name, &text);
            }
            Err(e) => {
                crate::ui::chrome::show_error_toast(ctx, format!("Could not read output: {e}"));
            }
        }
    }
}

fn is_web_link(link: &str) -> bool {
    let lower = link.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

/// Direct web PDF links (`https://.../paper.pdf`) open in a browser tab, so the user can
/// read them without leaving oxi.
fn is_in_app_web_pdf_link(link: &str) -> bool {
    let trimmed = link.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    parsed.path().to_ascii_lowercase().ends_with(".pdf")
}

/// Split optional `#L42` fragment and `:line[:col]` suffix off a link body.
fn split_location(link: &str) -> (&str, Option<usize>) {
    let link = link.trim();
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

fn expand_tilde(body: &str) -> Option<PathBuf> {
    let rest = body
        .strip_prefix("~/")
        .or_else(|| body.strip_prefix("~\\"))?;
    let home = dirs::home_dir()?;
    Some(home.join(rest))
}

/// The workspace file `link` points at, with its 1-based line when the link names one.
fn workspace_file_link(link: &str, root: &Path) -> Option<(PathBuf, Option<usize>)> {
    let (body, line) = split_location(link);
    if body.is_empty() {
        return None;
    }
    let path = if body.to_ascii_lowercase().starts_with("file://") {
        url::Url::parse(body).ok()?.to_file_path().ok()?
    } else if let Some(expanded) = expand_tilde(body) {
        expanded
    } else if is_windows_drive_path(body) {
        PathBuf::from(body)
    } else if has_url_scheme(body) {
        return None;
    } else {
        // Resolve like a browser would, which also decodes `%20` and friends.
        let base = url::Url::from_directory_path(root).ok()?;
        base.join(body).ok()?.to_file_path().ok()?
    };
    let root = std::fs::canonicalize(root).ok()?;
    let path = std::fs::canonicalize(path).ok()?;
    (path.starts_with(&root) && path.is_file()).then_some((path, line))
}

/// An explicit local file outside the workspace (`file://`, `~/`, or absolute path) that is a
/// safe in-app previewable document, PDF, image/GIF, media, or readable note.
fn external_preview_file_link(link: &str) -> Option<(PathBuf, Option<usize>)> {
    let (body, line) = split_location(link);
    if body.is_empty() {
        return None;
    }
    let path = if body.to_ascii_lowercase().starts_with("file://") {
        url::Url::parse(body).ok()?.to_file_path().ok()?
    } else if let Some(expanded) = expand_tilde(body) {
        expanded
    } else if is_windows_drive_path(body) || body.starts_with('/') {
        // Decode percent-encoded spaces (`%20`) in bare absolute paths when present.
        let decoded = percent_decode_path(body);
        PathBuf::from(decoded)
    } else {
        // Never allow relative traversal (`../...`) or unknown URL schemes outside workspace.
        return None;
    };
    let canonical = std::fs::canonicalize(path).ok()?;
    if !canonical.is_file() || !is_safe_external_preview(&canonical) {
        return None;
    }
    Some((canonical, line))
}

fn is_safe_external_preview(path: &Path) -> bool {
    if MediaKind::from_path(path).is_some_and(MediaKind::is_previewable) {
        return true;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SAFE_EXTERNAL_TEXT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn percent_decode_path(input: &str) -> String {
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

/// `L42` / `L42-L50` (GitHub style) or a bare `42`.
fn fragment_line(fragment: &str) -> Option<usize> {
    let digits: String = fragment
        .trim_start_matches(['L', 'l'])
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok().filter(|line| *line > 0)
}

/// Split a trailing `:line` or `:line:column` off a path.
fn split_line_suffix(body: &str) -> (&str, Option<usize>) {
    let mut parts = body.rsplitn(3, ':');
    let last = parts.next().unwrap_or_default();
    let middle = parts.next();
    let rest = parts.next();
    let is_number = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    match (middle, rest) {
        // `path:line:column`
        (Some(line), Some(path)) if is_number(line) && is_number(last) && !path.is_empty() => {
            (path, line.parse().ok())
        }
        // `path:line`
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

/// `scheme:` at the start, per RFC 3986 (`vscode://`, `javascript:`, `ms-settings:`).
fn has_url_scheme(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> PathBuf {
        let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-links", "d");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(root.join("src/with space.rs"), "\n").unwrap();
        root
    }

    fn resolve(link: &str, root: &Path) -> Option<(String, Option<usize>)> {
        let canonical_root = std::fs::canonicalize(root).unwrap();
        workspace_file_link(link, root).map(|(path, line)| {
            (
                path.strip_prefix(&canonical_root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
                line,
            )
        })
    }

    #[test]
    fn web_links_keep_going_to_the_browser() {
        assert!(is_web_link("https://example.com"));
        assert!(is_web_link("HTTP://example.com"));
        assert!(is_web_link("mailto:a@b.c"));
        assert!(!is_web_link("src/main.rs"));
        assert!(!is_web_link("file:///etc/passwd"));
        assert!(!is_web_link("javascript:alert(1)"));
    }

    #[test]
    fn web_pdf_links_detected_for_in_app_viewer() {
        assert!(is_in_app_web_pdf_link(
            "https://arxiv.org/pdf/2301.00001.pdf"
        ));
        assert!(is_in_app_web_pdf_link(
            "https://example.com/Report.PDF?download=1#page=2"
        ));
        assert!(!is_in_app_web_pdf_link("https://example.com/docs"));
        assert!(!is_in_app_web_pdf_link("mailto:a@b.c"));
        assert!(!is_in_app_web_pdf_link("/tmp/local.pdf"));
    }

    #[test]
    fn workspace_links_resolve_with_lines() {
        let root = workspace();
        let main = Some(("src/main.rs".to_string(), None));
        assert_eq!(resolve("src/main.rs", &root), main);
        assert_eq!(resolve("./src/main.rs", &root), main);
        assert_eq!(
            resolve("src/main.rs#L42", &root),
            Some(("src/main.rs".into(), Some(42)))
        );
        assert_eq!(
            resolve("src/main.rs#L3-L9", &root),
            Some(("src/main.rs".into(), Some(3)))
        );
        assert_eq!(
            resolve("src/main.rs:12", &root),
            Some(("src/main.rs".into(), Some(12)))
        );
        assert_eq!(
            resolve("src/main.rs:12:5", &root),
            Some(("src/main.rs".into(), Some(12)))
        );
        assert_eq!(
            resolve("src/with%20space.rs", &root),
            Some(("src/with space.rs".into(), None))
        );
        let absolute = url::Url::from_file_path(root.join("src/main.rs")).unwrap();
        assert_eq!(resolve(absolute.as_str(), &root), main);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn external_preview_links_allow_safe_docs_and_reject_unsafe_paths() {
        let dir = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-ext-links", "d");
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("My Report.pdf");
        let docx = dir.join("spec.docx");
        let gif = dir.join("demo.gif");
        let script = dir.join("run.sh");
        let noext = dir.join("passwd");
        std::fs::write(&pdf, b"%PDF-1.4").unwrap();
        std::fs::write(&docx, b"PK").unwrap();
        std::fs::write(&gif, b"GIF89a").unwrap();
        std::fs::write(&script, b"#!/bin/sh").unwrap();
        std::fs::write(&noext, b"root:x:0:0").unwrap();

        let pdf_url = url::Url::from_file_path(&pdf).unwrap();
        assert_eq!(
            external_preview_file_link(pdf_url.as_str()).map(|(p, _)| p),
            Some(std::fs::canonicalize(&pdf).unwrap())
        );
        assert_eq!(
            external_preview_file_link(&docx.to_string_lossy()).map(|(p, _)| p),
            Some(std::fs::canonicalize(&docx).unwrap())
        );
        assert_eq!(
            external_preview_file_link(&gif.to_string_lossy()).map(|(p, _)| p),
            Some(std::fs::canonicalize(&gif).unwrap())
        );
        // Scripts, extensionless system files, relative escapes and custom schemes stay refused.
        assert!(external_preview_file_link(&script.to_string_lossy()).is_none());
        assert!(external_preview_file_link(&noext.to_string_lossy()).is_none());
        assert!(external_preview_file_link("../outside.pdf").is_none());
        assert!(external_preview_file_link("javascript:alert(1)").is_none());
        assert!(external_preview_file_link("vscode://file/tmp/a.pdf").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn other_schemes_and_outside_files_are_refused() {
        let root = workspace();
        assert_eq!(resolve("vscode://file/x", &root), None);
        assert_eq!(resolve("javascript:alert(1)", &root), None);
        assert_eq!(resolve("ms-settings:privacy", &root), None);
        assert_eq!(resolve("../outside.rs", &root), None);
        assert_eq!(resolve("src/missing.rs", &root), None);
        assert_eq!(resolve("src", &root), None);
        assert_eq!(resolve("", &root), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn line_suffixes_split_only_on_numbers() {
        assert_eq!(split_line_suffix("a.rs:10"), ("a.rs", Some(10)));
        assert_eq!(split_line_suffix("a.rs:10:2"), ("a.rs", Some(10)));
        assert_eq!(split_line_suffix("a.rs"), ("a.rs", None));
        assert_eq!(split_line_suffix("a:b.rs"), ("a:b.rs", None));
        assert_eq!(split_line_suffix("C:\\x\\a.rs:7"), ("C:\\x\\a.rs", Some(7)));
        assert_eq!(fragment_line("L0"), None);
        assert_eq!(fragment_line("l15"), Some(15));
    }
}
