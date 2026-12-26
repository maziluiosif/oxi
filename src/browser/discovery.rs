//! Cross-platform discovery and launch of a Chromium-based browser for CDP control.

use std::fs::{File, OpenOptions};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_STDERR_BYTES: usize = 8 * 1024;
const PROFILE_LOCK_FILE: &str = ".oxi-browser.lock";
static ISOLATED_PROFILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrowserBinary {
    pub name: String,
    pub path: PathBuf,
}

/// Find a usable Chromium-based browser binary. An explicit non-empty `custom_path` takes
/// priority; otherwise common system installs (Chrome, Brave, Edge, Chromium, Arc, Vivaldi) and
/// Playwright/Puppeteer caches are checked.
pub(crate) fn discover_browser(custom_path: &str) -> Option<BrowserBinary> {
    let trimmed = custom_path.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_file() {
            let name = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Custom Browser")
                .to_string();
            return Some(BrowserBinary { name, path: p });
        }
    }

    for (name, candidate) in platform_candidates() {
        if candidate.is_file() {
            return Some(BrowserBinary {
                name: name.to_string(),
                path: candidate,
            });
        }
    }

    if let Some(path) = discover_playwright_chromium() {
        return Some(BrowserBinary {
            name: "Chromium (Playwright)".to_string(),
            path,
        });
    }

    None
}

#[cfg(target_os = "macos")]
fn platform_candidates() -> Vec<(&'static str, PathBuf)> {
    let mut out = vec![
        (
            "Google Chrome",
            PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        ),
        (
            "Brave Browser",
            PathBuf::from("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
        ),
        (
            "Chromium",
            PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
        ),
        (
            "Microsoft Edge",
            PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
        ),
        (
            "Arc",
            PathBuf::from("/Applications/Arc.app/Contents/MacOS/Arc"),
        ),
        (
            "Vivaldi",
            PathBuf::from("/Applications/Vivaldi.app/Contents/MacOS/Vivaldi"),
        ),
        (
            "Google Chrome Canary",
            PathBuf::from(
                "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
            ),
        ),
    ];
    if let Some(home) = dirs::home_dir() {
        for (name, rel) in [
            (
                "Google Chrome",
                "Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            ),
            (
                "Brave Browser",
                "Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            ),
            (
                "Chromium",
                "Applications/Chromium.app/Contents/MacOS/Chromium",
            ),
        ] {
            out.push((name, home.join(rel)));
        }
    }
    out
}

#[cfg(target_os = "windows")]
fn platform_candidates() -> Vec<(&'static str, PathBuf)> {
    let mut roots = Vec::new();
    for var in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        if let Ok(val) = std::env::var(var) {
            roots.push(PathBuf::from(val));
        }
    }
    let rels = [
        ("Google Chrome", r"Google\Chrome\Application\chrome.exe"),
        ("Microsoft Edge", r"Microsoft\Edge\Application\msedge.exe"),
        (
            "Brave Browser",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
        ),
        ("Chromium", r"Chromium\Application\chrome.exe"),
        ("Vivaldi", r"Vivaldi\Application\vivaldi.exe"),
    ];
    let mut out = Vec::new();
    for (name, rel) in rels {
        for root in &roots {
            out.push((name, root.join(rel)));
        }
    }
    out
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn platform_candidates() -> Vec<(&'static str, PathBuf)> {
    let bins = [
        ("Google Chrome", "google-chrome"),
        ("Google Chrome", "google-chrome-stable"),
        ("Chromium", "chromium"),
        ("Chromium", "chromium-browser"),
        ("Brave Browser", "brave-browser"),
        ("Microsoft Edge", "microsoft-edge"),
        ("Vivaldi", "vivaldi"),
    ];
    let mut out = Vec::new();
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path_var).collect();
    for (name, bin) in bins {
        for dir in &dirs {
            out.push((name, dir.join(bin)));
        }
        out.push((name, PathBuf::from("/usr/bin").join(bin)));
        out.push((name, PathBuf::from("/snap/bin").join(bin)));
    }
    out
}

fn discover_playwright_chromium_in(cache_dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(cache_dir).ok()?;
    let mut full_dirs: Vec<PathBuf> = Vec::new();
    let mut shell_dirs: Vec<PathBuf> = Vec::new();
    for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("chromium-") {
            full_dirs.push(path);
        } else if name.starts_with("chromium_headless_shell-") {
            shell_dirs.push(path);
        }
    }
    full_dirs.sort();
    full_dirs.reverse();
    shell_dirs.sort();
    shell_dirs.reverse();

    let rels = [
        "chrome-mac/Chromium.app/Contents/MacOS/Chromium",
        "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "chrome-linux/chrome",
        "chrome-linux64/chrome",
        "chrome-win/chrome.exe",
        "chrome-win64/chrome.exe",
        "chrome-headless-shell-mac-arm64/chrome-headless-shell",
        "chrome-headless-shell-mac-x64/chrome-headless-shell",
        "chrome-headless-shell-linux64/chrome-headless-shell",
        "chrome-headless-shell-win64/chrome-headless-shell.exe",
    ];
    for dir in full_dirs.into_iter().chain(shell_dirs) {
        for rel in rels {
            let candidate = dir.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn discover_playwright_chromium() -> Option<PathBuf> {
    discover_playwright_chromium_in(&dirs::cache_dir()?.join("ms-playwright"))
}

/// Holds the advisory OS lock for a Chromium profile directory. When a second concurrent `oxi`
/// process cannot acquire the shared persistent profile lock, it gets an isolated temporary
/// profile directory that is removed automatically on drop so processes never kill each other.
pub(crate) struct ProfileGuard {
    pub path: PathBuf,
    _lock: File,
    cleanup_on_drop: bool,
}

impl Drop for ProfileGuard {
    fn drop(&mut self) {
        if self.cleanup_on_drop {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn acquire_profile_guard(base_profile_dir: &Path) -> Result<ProfileGuard, String> {
    std::fs::create_dir_all(base_profile_dir)
        .map_err(|e| format!("failed to create browser profile directory: {e}"))?;
    let lock_path = base_profile_dir.join(PROFILE_LOCK_FILE);
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|e| format!("failed to open browser profile lock: {e}"))?;

    match lock_file.try_lock() {
        Ok(()) => Ok(ProfileGuard {
            path: base_profile_dir.to_path_buf(),
            _lock: lock_file,
            cleanup_on_drop: false,
        }),
        Err(std::fs::TryLockError::WouldBlock) => {
            let parent = base_profile_dir
                .parent()
                .unwrap_or(base_profile_dir)
                .join("browser-profiles");
            std::fs::create_dir_all(&parent)
                .map_err(|e| format!("failed to create isolated browser profile root: {e}"))?;
            let seq = ISOLATED_PROFILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let iso_dir = parent.join(format!("pid-{}-{seq}", std::process::id()));
            let _ = std::fs::remove_dir_all(&iso_dir);
            std::fs::create_dir_all(&iso_dir)
                .map_err(|e| format!("failed to create isolated browser profile: {e}"))?;
            let iso_lock = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(iso_dir.join(PROFILE_LOCK_FILE))
                .map_err(|e| format!("failed to open isolated browser profile lock: {e}"))?;
            let _ = iso_lock.try_lock();
            log::info!(
                "browser: persistent profile is locked by another oxi process; using isolated profile {}",
                iso_dir.display()
            );
            Ok(ProfileGuard {
                path: iso_dir,
                _lock: iso_lock,
                cleanup_on_drop: true,
            })
        }
        Err(std::fs::TryLockError::Error(e)) => Err(format!("failed to lock browser profile: {e}")),
    }
}

pub(crate) struct LaunchedBrowser {
    pub child: Child,
    pub profile_guard: ProfileGuard,
    pub port: u16,
    /// Path of the browser-wide DevTools websocket (`/devtools/browser/<id>`).
    pub ws_path: String,
    pub binary_name: String,
}

fn build_chromium_args(
    profile_dir: &Path,
    width: u32,
    height: u32,
    disable_dev_shm: bool,
    no_sandbox: bool,
) -> Vec<String> {
    let mut args = vec![
        "--headless=new".to_string(),
        "--remote-debugging-port=0".to_string(),
        "--remote-debugging-address=127.0.0.1".to_string(),
        format!("--user-data-dir={}", profile_dir.display()),
        format!("--window-size={width},{height}"),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-background-networking".to_string(),
        "--disable-sync".to_string(),
        "--disable-translate".to_string(),
        "--metrics-recording-only".to_string(),
        "--mute-audio".to_string(),
        // Every page has its own window, and windows overlap: without this only the top one
        // renders, and the others stream no frames.
        "--disable-backgrounding-occluded-windows".to_string(),
        "--password-store=basic".to_string(),
        "--use-mock-keychain".to_string(),
    ];
    if disable_dev_shm {
        args.push("--disable-dev-shm-usage".to_string());
    }
    if no_sandbox {
        args.push("--no-sandbox".to_string());
    }
    args.push("about:blank".to_string());
    args
}

#[cfg(target_os = "linux")]
fn linux_needs_no_sandbox() -> Option<&'static str> {
    // SAFETY: geteuid has no preconditions or side effects.
    if unsafe { libc::geteuid() } == 0 {
        return Some("running as root");
    }
    if let Ok(val) = std::fs::read_to_string("/proc/sys/kernel/unprivileged_userns_clone")
        && val.trim() == "0"
    {
        return Some("unprivileged_userns_clone is disabled");
    }
    if let Ok(val) = std::fs::read_to_string("/proc/sys/user/max_user_namespaces")
        && val.trim() == "0"
    {
        return Some("max_user_namespaces is 0");
    }
    None
}

fn spawn_stderr_collector(stderr: std::process::ChildStderr) -> Arc<Mutex<Vec<u8>>> {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let buf_clone = Arc::clone(&buf);
    std::thread::spawn(move || {
        let mut reader = stderr;
        let mut chunk = [0u8; 1024];
        while let Ok(n) = reader.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let mut g = buf_clone.lock().unwrap_or_else(|e| e.into_inner());
            if g.len() < MAX_STDERR_BYTES {
                let keep = n.min(MAX_STDERR_BYTES - g.len());
                g.extend_from_slice(&chunk[..keep]);
            }
        }
    });
    buf
}

fn format_stderr_suffix(buf: &Arc<Mutex<Vec<u8>>>) -> String {
    let raw = buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let text = String::from_utf8_lossy(&raw).trim().to_string();
    if text.is_empty() {
        String::new()
    } else {
        let tail: String = text
            .chars()
            .rev()
            .take(600)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        format!("\nstderr:\n{tail}")
    }
}

/// Spawn a managed headless Chromium process with a locked profile directory (falling back to an
/// isolated per-process profile when another live `oxi` process holds the persistent lock) and
/// return its ephemeral localhost CDP port once ready.
pub(crate) fn launch_headless(
    binary: &BrowserBinary,
    base_profile_dir: &Path,
    width: u32,
    height: u32,
) -> Result<LaunchedBrowser, String> {
    let profile_guard = acquire_profile_guard(base_profile_dir)?;
    let profile_dir = profile_guard.path.as_path();

    // Only reclaim orphaned Chromium instances on the persistent profile once we hold its OS lock,
    // so another live `oxi` process's Chromium is never terminated.
    #[cfg(unix)]
    if !profile_guard.cleanup_on_drop {
        stop_stale_profile_owner(profile_dir);
    }

    // Remove stale DevToolsActivePort so we never read a port from a previous run.
    let active_port_file = profile_dir.join("DevToolsActivePort");
    let _ = std::fs::remove_file(&active_port_file);

    let disable_dev_shm = cfg!(target_os = "linux");
    #[cfg(target_os = "linux")]
    let no_sandbox = if let Some(reason) = linux_needs_no_sandbox() {
        log::warn!("browser: passing --no-sandbox to Chromium ({reason})");
        true
    } else {
        false
    };
    #[cfg(not(target_os = "linux"))]
    let no_sandbox = false;

    let mut cmd = Command::new(&binary.path);
    cmd.args(build_chromium_args(
        profile_dir,
        width,
        height,
        disable_dev_shm,
        no_sandbox,
    ));
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch {}: {e}", binary.name))?;
    let stderr_buf = child.stderr.take().map(spawn_stderr_collector);

    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            let detail = stderr_buf
                .as_ref()
                .map(format_stderr_suffix)
                .unwrap_or_default();
            return Err(format!(
                "{} exited early while starting (status: {status}){detail}",
                binary.name
            ));
        }
        if let Ok(contents) = std::fs::read_to_string(&active_port_file)
            && let Some((port, ws_path)) = parse_active_port(&contents)
        {
            return Ok(LaunchedBrowser {
                child,
                profile_guard,
                port,
                ws_path,
                binary_name: binary.name.clone(),
            });
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    let _ = child.kill();
    let _ = child.wait();
    let detail = stderr_buf
        .as_ref()
        .map(format_stderr_suffix)
        .unwrap_or_default();
    Err(format!(
        "timed out waiting for {} remote debugging port{detail}",
        binary.name
    ))
}

/// Read `DevToolsActivePort`: the port, then the browser websocket path. `None` while Chromium is
/// still writing it.
fn parse_active_port(contents: &str) -> Option<(u16, String)> {
    let mut lines = contents.lines().map(str::trim);
    let port = lines.next()?.parse::<u16>().ok().filter(|p| *p > 0)?;
    let ws_path = lines.next().filter(|p| p.starts_with("/devtools/"))?;
    Some((port, ws_path.to_string()))
}

/// Normalize and validate a user or agent URL before navigating.
/// Blocks dangerous non-web schemes (`file:`, `javascript:`, `chrome:`, etc.).
pub(crate) fn sanitize_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_string());
    }
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return Ok("about:blank".to_string());
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else if trimmed.starts_with("localhost")
        || trimmed.starts_with("127.0.0.1")
        || trimmed.starts_with("[::1]")
        || trimmed.starts_with("0.0.0.0")
    {
        format!("http://{trimmed}")
    } else if trimmed.contains(':') && !trimmed.contains('/') && !trimmed.contains('.') {
        // Explicit unknown scheme like `javascript:alert(1)` or `data:text/html,...`
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };

    let parsed = url::Url::parse(&with_scheme).map_err(|e| format!("invalid URL `{raw}`: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed.to_string()),
        other => Err(format!(
            "blocked URL scheme `{other}:` (only http://, https://, and about:blank are allowed)"
        )),
    }
}

/// PID from Chromium's `SingletonLock` symlink (`<host>-<pid>`).
#[cfg(unix)]
fn profile_lock_pid(profile_dir: &Path) -> Option<i32> {
    let target = std::fs::read_link(profile_dir.join("SingletonLock")).ok()?;
    let target = target.to_string_lossy();
    target
        .rsplit('-')
        .next()?
        .parse::<i32>()
        .ok()
        .filter(|p| *p > 1)
}

/// Stop the process holding this profile's lock, but only if it is a headless browser started
/// on exactly this profile (so the person's own browser is never touched).
#[cfg(unix)]
fn stop_stale_profile_owner(profile_dir: &Path) {
    let Some(pid) = profile_lock_pid(profile_dir) else {
        return;
    };
    let Ok(out) = Command::new("ps")
        .args(["-o", "args=", "-p", &pid.to_string()])
        .output()
    else {
        return;
    };
    let args = String::from_utf8_lossy(&out.stdout);
    let profile_arg = format!("--user-data-dir={}", profile_dir.display());
    if !is_stale_owner_cmdline(&args, &profile_arg) {
        return;
    }
    log::info!("browser: stopping leftover headless browser {pid} that holds oxi's profile");
    // SAFETY: plain signal delivery to a PID we just verified.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(3);
    // SAFETY: signal 0 only checks that the process exists.
    while Instant::now() < deadline && unsafe { libc::kill(pid, 0) } == 0 {
        std::thread::sleep(Duration::from_millis(100));
    }
    if unsafe { libc::kill(pid, 0) } == 0 {
        // SAFETY: as above.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(unix)]
fn is_stale_owner_cmdline(args: &str, profile_arg: &str) -> bool {
    args.contains("--headless")
        && args.contains("--remote-debugging-port")
        && args.contains(profile_arg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_urls_and_blocks_unsafe_schemes() {
        assert_eq!(
            sanitize_url("localhost:3000").unwrap(),
            "http://localhost:3000/"
        );
        assert_eq!(
            sanitize_url("127.0.0.1:5173/app").unwrap(),
            "http://127.0.0.1:5173/app"
        );
        assert_eq!(
            sanitize_url("example.com/docs").unwrap(),
            "https://example.com/docs"
        );
        assert_eq!(
            sanitize_url("https://rust-lang.org").unwrap(),
            "https://rust-lang.org/"
        );
        assert_eq!(sanitize_url("about:blank").unwrap(), "about:blank");

        assert!(sanitize_url("file:///etc/passwd").is_err());
        assert!(sanitize_url("javascript:alert(1)").is_err());
        assert!(sanitize_url("chrome://settings").is_err());
        assert!(sanitize_url("   ").is_err());
    }

    #[test]
    fn a_half_written_port_file_is_not_ready() {
        assert_eq!(parse_active_port(""), None);
        assert_eq!(parse_active_port("55617"), None);
        assert_eq!(
            parse_active_port("55617\n/devtools/browser/a976"),
            Some((55617, "/devtools/browser/a976".to_string()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn only_a_headless_browser_on_our_profile_counts_as_stale() {
        let ours = "--user-data-dir=/x/oxi/browser-profile";
        assert!(is_stale_owner_cmdline(
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser --headless=new \
             --remote-debugging-port=0 --user-data-dir=/x/oxi/browser-profile about:blank",
            ours
        ));
        assert!(!is_stale_owner_cmdline(
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            ours
        ));
        assert!(!is_stale_owner_cmdline(
            "Brave --headless=new --remote-debugging-port=0 --user-data-dir=/other",
            ours
        ));
    }

    #[cfg(unix)]
    #[test]
    fn reads_pid_from_singleton_lock() {
        let dir = std::env::temp_dir().join(format!("oxi-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("my-host.local-4242", dir.join("SingletonLock")).unwrap();
        assert_eq!(profile_lock_pid(&dir), Some(4242));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovers_playwright_full_and_headless_shell_chromium() {
        let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-pw-disc", "d");
        let shell_bin = root
            .join("chromium_headless_shell-1200")
            .join("chrome-headless-shell-linux64")
            .join("chrome-headless-shell");
        std::fs::create_dir_all(shell_bin.parent().unwrap()).unwrap();
        std::fs::write(&shell_bin, b"shell").unwrap();
        assert_eq!(discover_playwright_chromium_in(&root), Some(shell_bin));

        let full_bin = root
            .join("chromium-1199")
            .join("chrome-linux64")
            .join("chrome");
        std::fs::create_dir_all(full_bin.parent().unwrap()).unwrap();
        std::fs::write(&full_bin, b"full").unwrap();
        // Prefer full chromium over headless shell when both are present.
        assert_eq!(discover_playwright_chromium_in(&root), Some(full_bin));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn builds_linux_headless_flags_conditionally() {
        let dir = Path::new("/tmp/oxi-profile");
        let plain = build_chromium_args(dir, 1280, 800, false, false);
        assert!(plain.contains(&"--headless=new".to_string()));
        assert!(!plain.contains(&"--disable-dev-shm-usage".to_string()));
        assert!(!plain.contains(&"--no-sandbox".to_string()));
        assert!(plain.contains(&"--disable-backgrounding-occluded-windows".to_string()));

        let linux = build_chromium_args(dir, 1280, 800, true, true);
        assert!(linux.contains(&"--disable-dev-shm-usage".to_string()));
        assert!(linux.contains(&"--no-sandbox".to_string()));
        assert_eq!(linux.last().map(String::as_str), Some("about:blank"));
    }

    #[test]
    fn concurrent_profile_guard_isolates_second_owner_and_cleans_up() {
        let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-prof-lock", "d");
        let base = root.join("browser-profile");
        let g1 = acquire_profile_guard(&base).unwrap();
        assert_eq!(g1.path, base);
        assert!(!g1.cleanup_on_drop);

        let g2 = acquire_profile_guard(&base).unwrap();
        assert_ne!(g2.path, base);
        assert!(g2.cleanup_on_drop);
        let iso_path = g2.path.clone();
        assert!(iso_path.is_dir());

        drop(g2);
        assert!(!iso_path.exists());
        drop(g1);
        assert!(base.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
