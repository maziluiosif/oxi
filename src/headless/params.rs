use super::*;

pub(super) fn settings_mtime() -> Option<SystemTime> {
    std::fs::metadata(AppSettings::config_path())
        .and_then(|m| m.modified())
        .ok()
}

pub(super) fn secrets_mtime() -> Option<SystemTime> {
    crate::secrets::server_file_mtime()
}

pub(super) fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

pub(super) fn non_empty(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

pub(super) fn str_param(params: &Value, name: &str) -> Result<String, String> {
    params[name]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("missing parameter: {name}"))
}

/// The workspace folder, canonicalized like the app does so both find the same chats.
pub(super) fn root_param(params: &Value) -> Result<String, String> {
    let root = str_param(params, "root")?;
    let path = PathBuf::from(root.trim());
    if !path.is_dir() {
        return Err(format!("Not a folder: {root}"));
    }
    Ok(std::fs::canonicalize(&path)
        .unwrap_or(path)
        .to_string_lossy()
        .to_string())
}

/// The folder of the chat in `params`: its workspace, or its project once the work tree it ran in
/// is gone. Clients still ask for such a chat in the folder they knew it by.
pub(super) fn chat_root_param(params: &Value) -> Result<String, String> {
    root_param(params).or_else(|e| {
        let gone = params["chat"]
            .as_str()
            .and_then(session_store::removed_worktree_of)
            .ok_or(e)?;
        root_param(&json!({"root": gone.project}))
    })
}

pub(super) fn provider_from_slug(slug: &str) -> Result<LlmProviderKind, String> {
    LlmProviderKind::ALL
        .into_iter()
        .find(|kind| kind.slug() == slug)
        .ok_or_else(|| format!("unknown provider: {slug}"))
}

/// The image in the clipboard, as an attachment for `prompt.send`; null when there is none.
/// Editors read text from the clipboard themselves, but most cannot read images.
pub(super) fn clipboard_image() -> Result<Value, String> {
    use base64::Engine as _;
    Ok(match crate::app::sessions::clipboard_image_png()? {
        Some(png) => json!({
            "mime": "image/png",
            "data": base64::engine::general_purpose::STANDARD.encode(png),
        }),
        None => Value::Null,
    })
}

/// A prompt attachment: `{"name", "text"}` for text, `{"mime", "data"}` (base64) for images.
pub(super) fn attachment_param(value: &Value) -> Option<UserAttachment> {
    use base64::Engine as _;
    if let Some(data) = value["data"].as_str() {
        let mime = value["mime"].as_str().unwrap_or("image/png");
        if !mime.starts_with("image/") {
            return None;
        }
        let data = base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .ok()?;
        return Some(UserAttachment::Image {
            mime: mime.to_string(),
            data,
        });
    }
    Some(UserAttachment::Text {
        name: value["name"]
            .as_str()
            .unwrap_or("Attached text")
            .to_string(),
        text: value["text"].as_str()?.to_string(),
    })
}

/// Largest file a prompt may carry.
pub(super) const MAX_FILE_ATTACHMENT: usize = 30 * 1024 * 1024;
/// Text of an attached document that goes into the prompt; the agent reads the rest from the file.
pub(super) const MAX_DOCUMENT_TEXT: usize = 100_000;
/// Where attached files are kept, under the workspace root, so the agent's tools reach them.
pub(super) const ATTACHMENTS_DIR: &str = ".oxi/attachments";

/// A file sent with a prompt (`{"name", "file": base64}`, from a phone): saved in the
/// workspace, and passed to the agent as a note with its path and, for documents oxi can
/// read (PDF, Office, OpenDocument, plain text), their text.
pub(super) fn file_attachment(root: &str, value: &Value) -> Result<UserAttachment, String> {
    use base64::Engine as _;
    let name = attachment_file_name(value["name"].as_str().unwrap_or_default());
    let data = base64::engine::general_purpose::STANDARD
        .decode(value["file"].as_str().unwrap_or_default().trim())
        .map_err(|e| format!("{name}: bad data: {e}"))?;
    if data.len() > MAX_FILE_ATTACHMENT {
        return Err(format!(
            "{name} is larger than {} MB",
            MAX_FILE_ATTACHMENT / (1024 * 1024)
        ));
    }
    let dir = Path::new(root).join(ATTACHMENTS_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        // Attachments are the user's files, not the project's: keep them out of commits.
        let _ = crate::fsutil::write_atomic(&ignore, b"*\n");
    }
    let path = unique_file(&dir, &name);
    crate::fsutil::save(&path, &data).map_err(|e| format!("{}: {e}", path.display()))?;
    let shown = path
        .strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.display().to_string());
    let mut text = format!(
        "The user attached {name} ({}). It is saved in the workspace at `{shown}`.",
        human_size(data.len())
    );
    let content = crate::documents::extract_text(&name, &data).or_else(|| {
        // Text files (code, CSV, Markdown...) need no extracting.
        (!data.contains(&0))
            .then(|| String::from_utf8(data).ok())
            .flatten()
            .filter(|t| !t.trim().is_empty())
    });
    match content {
        Some(content) => {
            let cut = content.len() > MAX_DOCUMENT_TEXT;
            let mut end = MAX_DOCUMENT_TEXT.min(content.len());
            while !content.is_char_boundary(end) {
                end -= 1;
            }
            text.push_str(" Its text:\n\n");
            text.push_str(&content[..end]);
            if cut {
                text.push_str("\n\n[The text is cut off here; read the file for the rest.]");
            }
        }
        None => text.push_str(
            " oxi could not read its text; open the file with your tools if you need its content.",
        ),
    }
    Ok(UserAttachment::Text { name, text })
}

/// A file name safe on every OS, from what a client sent.
pub(super) fn attachment_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let clean = clean.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let clean: String = if clean.chars().count() > 120 {
        // Keep the extension: it says what the file is.
        let ext = clean
            .rsplit_once('.')
            .map(|(_, e)| e)
            .filter(|e| e.len() <= 10);
        let stem: String = clean.chars().take(100).collect();
        ext.map_or(stem.clone(), |e| format!("{stem}.{e}"))
    } else {
        clean.to_string()
    };
    if clean.is_empty() {
        "attachment".into()
    } else {
        clean
    }
}

/// `dir/name`, or `dir/stem-2.ext` and so on when that is taken.
pub(super) fn unique_file(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    if !path.exists() {
        return path;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (2..)
        .map(|n| dir.join(format!("{stem}-{n}{ext}")))
        .find(|p| !p.exists())
        .expect("a free name")
}

pub(super) fn human_size(bytes: usize) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{:.0} KB", b as f64 / 1024.0),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

pub(super) fn paths_param(params: &Value) -> Result<Vec<String>, String> {
    let paths: Vec<String> = params["paths"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return Err("missing parameter: paths".into());
    }
    Ok(paths)
}

pub(super) fn git_op_param(params: &Value) -> Result<crate::git::GitOp, String> {
    use crate::git::GitOp;
    Ok(match params["op"].as_str().unwrap_or("refresh") {
        "refresh" => GitOp::Refresh,
        "stage" => GitOp::Stage(paths_param(params)?),
        "unstage" => GitOp::Unstage(paths_param(params)?),
        "discard" => GitOp::Discard(paths_param(params)?),
        "commit" => {
            let message = str_param(params, "message")?;
            if message.trim().is_empty() {
                return Err("The commit message is empty".into());
            }
            GitOp::Commit(message)
        }
        "checkout" => GitOp::Checkout(str_param(params, "branch")?),
        "new_branch" => GitOp::NewBranch(str_param(params, "branch")?.trim().to_string()),
        "delete_branch" => GitOp::DeleteBranch {
            name: str_param(params, "branch")?,
            force: params["force"].as_bool().unwrap_or(false),
        },
        "diff" => GitOp::ShowDiff {
            path: str_param(params, "path")?,
            staged: params["staged"].as_bool().unwrap_or(false),
        },
        "show_commit" => GitOp::ShowCommit(str_param(params, "hash")?),
        "fetch" => GitOp::Fetch,
        "pull" => GitOp::Pull,
        "push" => GitOp::Push,
        other => return Err(format!("unknown git op: {other}")),
    })
}
