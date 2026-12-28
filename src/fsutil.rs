//! Crash-safe file replacement for oxi's own files (settings, manifests, caches) and the agent's
//! file tools.
//!
//! Every write goes to a synced temporary file next to the destination, which is then renamed
//! over it: a crash, a full disk or a killed process leaves either the old content or the new
//! one, never a truncated mix. Files the user saves from the editor go through [`save`], which
//! does the same but follows symlinks and keeps what a rename would lose, falling back to an
//! in-place write where it cannot (hard links, files owned by someone else, bind mounts).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// When a write last failed because the disk (or the user's quota) was full, as Unix seconds;
/// 0 while writes succeed. The UI shows a banner from it: a full disk otherwise only reaches
/// the log, while chats, drafts and settings silently stop being saved.
static DISK_FULL_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The file whose write failed last, for the banner.
static DISK_FULL_PATH: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Whether `error` means there is no room left to write.
pub fn is_disk_full(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    if matches!(
        error.kind(),
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded
    ) {
        return true;
    }
    match error.raw_os_error() {
        // ENOSPC, EDQUOT (Linux 122, macOS/BSD 69).
        #[cfg(unix)]
        Some(code) => code == libc::ENOSPC || code == libc::EDQUOT,
        // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL.
        #[cfg(windows)]
        Some(code) => code == 39 || code == 112,
        _ => false,
    }
}

/// Record a failed write to `path`; a full disk raises the banner. Returns `error` so it can
/// sit in a `map_err`.
pub fn note_write_error(path: &Path, error: std::io::Error) -> std::io::Error {
    if is_disk_full(&error) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_secs().max(1));
        *DISK_FULL_PATH.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.to_path_buf());
        DISK_FULL_AT.store(now, std::sync::atomic::Ordering::Relaxed);
    }
    error
}

/// A write of ours went through, so there is room again.
pub fn note_write_ok() {
    DISK_FULL_AT.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// When writing last failed for lack of space (Unix seconds) and which file it was, while that
/// is still the latest news; `None` once a write succeeds again.
pub fn disk_full() -> Option<(u64, Option<PathBuf>)> {
    let at = DISK_FULL_AT.load(std::sync::atomic::Ordering::Relaxed);
    (at != 0).then(|| {
        let path = DISK_FULL_PATH
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        (at, path)
    })
}

/// Bytes used by the files under `path` (symlinks not followed); 0 when it is missing. Walks
/// the whole tree, so keep it off the UI thread.
pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}

/// Flush `file` to the drive. On macOS `File::sync_all` issues `F_FULLFSYNC`, which also
/// drains the drive's write cache and costs ~5 ms per call on the UI thread (twice per session
/// save). Plain `fsync` gives the same ordering against app and kernel crashes as on Linux;
/// only a power cut can still lose the newest write, and the rename keeps the old file intact.
pub fn sync(file: &fs::File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor is owned by `file` and stays open for the call.
        if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(target_os = "macos"))]
    file.sync_all()
}

/// A fresh, unpredictable sibling path in `dir`, e.g. `.oxi-write-123-<random>.tmp`.
pub fn unique_temp_path(dir: &Path, prefix: &str, extension: &str) -> PathBuf {
    use rand::RngExt;
    let random: u64 = rand::rng().random();
    dir.join(format!(
        "{prefix}-{}-{random:016x}.{extension}",
        std::process::id()
    ))
}

/// Deletes a temporary file when dropped, unless [`RemoveOnDrop::disarm`] was called: keeps
/// failed writes from leaving uniquely named temporary files behind.
pub struct RemoveOnDrop<'a> {
    path: Option<&'a Path>,
}

impl<'a> RemoveOnDrop<'a> {
    pub fn new(path: &'a Path) -> Self {
        Self { path: Some(path) }
    }

    /// The file was moved into place (or is otherwise wanted): keep it.
    pub fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for RemoveOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.path {
            let _ = fs::remove_file(path);
        }
    }
}

/// Replace `path` with `content` atomically. A symlink at `path` is replaced rather than
/// followed. An existing file keeps its permissions; a new one gets the usual
/// `0666 & !umask`.
pub fn write_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    write_atomic_with(path, content, false)
}

/// Like [`write_atomic`], but the result is always readable by the owner only (Unix), for
/// app state such as `settings.json`.
pub fn write_atomic_private(path: &Path, content: &[u8]) -> Result<(), String> {
    write_atomic_with(path, content, true)
}

fn write_atomic_with(path: &Path, content: &[u8], private: bool) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let io = |e: std::io::Error| note_write_error(path, e).to_string();
    fs::create_dir_all(parent).map_err(io)?;
    let tmp = unique_temp_path(parent, ".oxi-write", "tmp");
    let existing_permissions = fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.permissions());
    let result = (|| -> Result<(), String> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Replacing a file: stay private until its own permissions are copied over, so a
            // restrictive original (a key, a .env) is never readable mid-write. A new file
            // gets the usual 0666 & !umask, like any other tool creating it.
            options.mode(if private || existing_permissions.is_some() {
                0o600
            } else {
                0o666
            });
        }
        let mut file = options.open(&tmp).map_err(io)?;
        file.write_all(content).map_err(io)?;
        file.flush().map_err(io)?;
        sync(&file).map_err(io)?;
        if let Some(permissions) = existing_permissions.filter(|_| !private) {
            fs::set_permissions(&tmp, permissions).map_err(io)?;
        }
        // Close the temporary file before renaming it. This is especially important on Windows,
        // where an open handle can make rename semantics more restrictive.
        drop(file);
        install(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    } else {
        note_write_ok();
    }
    result
}

/// Save a user's file the way an editor should: the new bytes go to a synced temporary file
/// that is renamed over the old one, so a full disk or a crash mid-save leaves the old content
/// intact. A symlink is followed and stays a link; the target keeps its permissions, group and
/// (macOS) extended attributes and ACL. Where a rename would break the file instead (a hard
/// link, someone else's file, a folder we may not create files in, a bind mount, a file with
/// Linux extended attributes, anything but a regular file) it is written in place.
// The in-place fallbacks below are the documented exceptions to the atomic rule.
#[allow(clippy::disallowed_methods)]
pub fn save(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let target = match fs::canonicalize(path) {
        Ok(target) => target,
        // A dangling symlink: let the plain write create whatever it points at.
        Err(_) if fs::symlink_metadata(path).is_ok() => return fs::write(path, content),
        Err(_) => path.to_path_buf(),
    };
    let existing = fs::metadata(&target).ok();
    if existing
        .as_ref()
        .is_some_and(|meta| !replaceable(&target, meta))
    {
        return fs::write(&target, content);
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let tmp = unique_temp_path(parent, ".oxi-save", "tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Private until the original's permissions are copied over, so a key or a .env is
        // never readable mid-save. A new file gets the usual 0666 & !umask.
        options.mode(if existing.is_some() { 0o600 } else { 0o666 });
    }
    let mut file = match options.open(&tmp) {
        Ok(file) => file,
        // A folder we can write files in but not create files in, or a missing one: the
        // plain write either works or reports the real problem.
        Err(_) => return fs::write(&target, content),
    };
    let written = (|| -> std::io::Result<()> {
        file.write_all(content)?;
        file.flush()?;
        sync(&file)?;
        if let Some(meta) = &existing {
            // The group first: changing it can clear a setgid bit the permissions restore.
            keep_attributes(&target, &file, meta);
            fs::set_permissions(&tmp, meta.permissions())?;
        }
        Ok(())
    })();
    drop(file);
    if let Err(error) = written {
        // Out of space or a failing drive: the original is untouched, which is the point.
        let _ = fs::remove_file(&tmp);
        return Err(note_write_error(&target, error));
    }
    if install(&tmp, &target).is_err() {
        // A bind mount or a file another program holds open on Windows: the rename cannot
        // replace it, but the content fits, so write it in place.
        let _ = fs::remove_file(&tmp);
        return fs::write(&target, content);
    }
    Ok(())
}

/// Whether replacing `path` with a renamed copy keeps it the same file to everyone else.
fn replaceable(path: &Path, meta: &fs::Metadata) -> bool {
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        if meta.nlink() > 1 || meta.uid() != unsafe { libc::geteuid() } {
            return false;
        }
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::ffi::OsStrExt;
        // Linux has no call that copies them all; keep them by writing in place.
        let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: a NUL-terminated path and a zero-sized query.
        if unsafe { libc::llistxattr(c_path.as_ptr(), std::ptr::null_mut(), 0) } != 0 {
            return false;
        }
    }
    let _ = path;
    true
}

/// Best effort: what the rename would otherwise reset to the defaults for a new file.
#[allow(unused_variables)]
fn keep_attributes(original: &Path, replacement: &fs::File, meta: &fs::Metadata) {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::MetadataExt;
        // SAFETY: the descriptor is owned by `replacement`; -1 keeps the owner as it is.
        unsafe {
            libc::fchown(replacement.as_raw_fd(), u32::MAX, meta.gid());
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        if let Ok(source) = fs::File::open(original) {
            // SAFETY: both descriptors stay open for the call; no state object is used.
            unsafe {
                libc::fcopyfile(
                    source.as_raw_fd(),
                    replacement.as_raw_fd(),
                    std::ptr::null_mut(),
                    libc::COPYFILE_XATTR | libc::COPYFILE_ACL,
                );
            }
        }
    }
}

/// Move a fully written and synced temporary file over `destination`, then sync the directory
/// so the rename itself survives a crash. On failure the temporary file is left for the caller
/// to remove.
pub fn install(tmp: &Path, destination: &Path) -> Result<(), String> {
    // `fs::rename` replaces in one step on Windows too (POSIX-semantics rename, else
    // MoveFileEx with REPLACE_EXISTING): it either succeeds or leaves the original in place,
    // and readers never see the destination missing. Moving the original aside first opened
    // exactly that gap for a concurrent reader. Sharing violations from editors/AV are often
    // very brief, so retry those.
    #[cfg(windows)]
    retry_windows_io("install", destination, || fs::rename(tmp, destination))?;
    #[cfg(not(windows))]
    fs::rename(tmp, destination).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if let Ok(dir) = fs::File::open(parent) {
            let _ = sync(&dir);
        }
    }
    Ok(())
}

/// The longest path a per-workspace folder may have, so that the files in it
/// (`.oxi-write-*.tmp`, `*.jsonl.bak-*`, `terminals/t12.bin`) stay comfortably under Windows's
/// 260-character `MAX_PATH` even for nested work trees under long user profiles.
pub const MAX_WORKSPACE_DIR_LEN: usize = 180;

/// The folder under `parent` that holds workspace `root`'s files: `--<root>--`, with separators
/// and the characters Windows rejects turned into `-`. When that path would be longer than
/// [`MAX_WORKSPACE_DIR_LEN`], the name keeps the end of the root and adds a hash of all of it.
/// Session directories and workspace-state folders both come from here, so a root's folders
/// have the same name.
pub fn workspace_dir(parent: &Path, root: &Path) -> PathBuf {
    let key = workspace_key(root);
    let full = parent.join(format!("--{key}--"));
    if full.as_os_str().len() <= MAX_WORKSPACE_DIR_LEN {
        return full;
    }
    parent.join(bounded_workspace_dir_name(parent, &key))
}

/// [`workspace_dir`]'s name for `root`, never shortened.
pub fn workspace_dir_name(root: &Path) -> String {
    format!("--{}--", workspace_key(root))
}

fn workspace_key(root: &Path) -> String {
    let root = root.to_string_lossy();
    sanitize_path_component(root.trim_start_matches(['/', '\\']))
}

fn bounded_workspace_dir_name(parent: &Path, key: &str) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(key.as_bytes());
    let hash: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    // Reserve space for `parent` + path separator.
    let budget = MAX_WORKSPACE_DIR_LEN.saturating_sub(parent.as_os_str().len() + 1);
    // `--{tail}-{hash}--` uses `tail.len() + 21` bytes (`--` + `-` + 16 hex + `--`).
    let tail_budget = budget.saturating_sub(21);
    if tail_budget > 0 {
        let mut start = key.len().saturating_sub(tail_budget);
        while start < key.len() && !key.is_char_boundary(start) {
            start += 1;
        }
        let tail = key[start..].trim_matches('-');
        if !tail.is_empty() {
            return format!("--{tail}-{hash}--");
        }
    }
    format!("--{hash}--")
}

/// `raw` as one folder name: separators and the characters Windows rejects become dashes.
pub(crate) fn sanitize_path_component(raw: &str) -> String {
    let safe: String = raw
        .chars()
        .map(|ch| {
            if is_invalid_path_component_char(ch) {
                '-'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = safe.trim_matches([' ', '.']);
    if trimmed.is_empty() {
        "workspace".to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_invalid_path_component_char(ch: char) -> bool {
    // Windows rejects these characters in path components; replacing them is safe on Unix too.
    matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control()
}

#[cfg(windows)]
fn retry_windows_io<T>(
    operation: &str,
    path: &Path,
    mut action: impl FnMut() -> std::io::Result<T>,
) -> Result<T, String> {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, and ERROR_LOCK_VIOLATION are commonly
    // transient while an editor, language server, indexer, or antivirus scans a file.
    const RETRY_DELAYS_MS: &[u64] = &[10, 25, 50, 100, 200, 400];
    for delay_ms in RETRY_DELAYS_MS {
        match action() {
            Ok(value) => return Ok(value),
            Err(error) if is_transient_windows_file_error(&error) => {
                std::thread::sleep(std::time::Duration::from_millis(*delay_ms));
            }
            Err(error) => {
                return Err(format!("Could not {operation} {}: {error}", path.display()));
            }
        }
    }
    action().map_err(|error| {
        format!(
            "Could not {operation} {} after {} attempts: {error}",
            path.display(),
            RETRY_DELAYS_MS.len() + 1
        )
    })
}

#[cfg(windows)]
fn is_transient_windows_file_error(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = unique_temp_path(&std::env::temp_dir(), &format!("oxi-fsutil-{name}"), "d");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".oxi-"))
            .collect()
    }

    #[test]
    fn write_atomic_creates_and_replaces_without_leftovers() {
        let dir = temp_dir("replace");
        let path = dir.join("a.txt");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert!(leftovers(&dir).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn write_atomic_creates_missing_parents() {
        let dir = temp_dir("parents");
        let path = dir.join("x/y/z.txt");
        write_atomic(&path, b"deep").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"deep");
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn modes_are_kept_defaulted_or_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("modes");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;

        let reference = dir.join("reference");
        fs::write(&reference, "x").unwrap();
        let fresh = dir.join("fresh");
        write_atomic(&fresh, b"x").unwrap();
        assert_eq!(mode(&fresh), mode(&reference));

        let script = dir.join("run.sh");
        fs::write(&script, "old").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o750)).unwrap();
        write_atomic(&script, b"new").unwrap();
        assert_eq!(mode(&script), 0o750);

        let settings = dir.join("settings.json");
        fs::write(&settings, "{}").unwrap();
        fs::set_permissions(&settings, fs::Permissions::from_mode(0o644)).unwrap();
        write_atomic_private(&settings, b"{}").unwrap();
        assert_eq!(mode(&settings), 0o600);
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_replaces_a_symlink_instead_of_following_it() {
        let dir = temp_dir("replace-link");
        let outside = dir.join("outside.txt");
        fs::write(&outside, "keep").unwrap();
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        write_atomic(&link, b"new").unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"keep");
        assert!(
            !fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&link).unwrap(), b"new");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn save_creates_and_replaces_without_leftovers() {
        let dir = temp_dir("save");
        let path = dir.join("a.txt");
        save(&path, b"one").unwrap();
        save(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert!(leftovers(&dir).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn save_follows_a_symlink_and_keeps_the_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("save-link");
        let target = dir.join("real.sh");
        fs::write(&target, "old").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o750)).unwrap();
        let link = dir.join("link.sh");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        save(&link, b"new").unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o750
        );
        assert!(leftovers(&dir).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn save_writes_a_hard_link_in_place() {
        let dir = temp_dir("save-hardlink");
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        fs::write(&a, "old").unwrap();
        fs::hard_link(&a, &b).unwrap();
        save(&a, b"new").unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"new");
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn save_replaces_the_inode_so_a_failed_write_cannot_truncate() {
        use std::os::unix::fs::MetadataExt;
        let dir = temp_dir("save-inode");
        let path = dir.join("a.txt");
        fs::write(&path, "old").unwrap();
        let before = fs::metadata(&path).unwrap().ino();
        save(&path, b"new").unwrap();
        assert_ne!(fs::metadata(&path).unwrap().ino(), before);
        let _ = fs::remove_dir_all(dir);
    }
}
