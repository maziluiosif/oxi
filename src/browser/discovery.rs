//! Cross-platform discovery and launch of a Chromium-based browser for CDP control.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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

fn discover_playwright_chromium() -> Option<PathBuf> {
    let cache_dir = dirs::cache_dir()?.join("ms-playwright");
    let entries = std::fs::read_dir(cache_dir).ok()?;
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("chromium-"))
        })
        .collect();
    dirs.sort();
    dirs.reverse();
    for dir in dirs {
        for rel in [
            "chrome-mac/Chromium.app/Contents/MacOS/Chromium",
            "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
            "chrome-linux/chrome",
            "chrome-win/chrome.exe",
        ] {
            let candidate = dir.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub(crate) struct LaunchedBrowser {
    pub child: Child,
    pub port: u16,
    pub binary_name: String,
}

/// Spawn a managed headless Chromium process with an isolated user-data-dir and return its
/// ephemeral localhost CDP port once ready.
pub(crate) fn launch_headless(
    binary: &BrowserBinary,
    profile_dir: &Path,
    width: u32,
    height: u32,
) -> Result<LaunchedBrowser, String> {
    std::fs::create_dir_all(profile_dir)
        .map_err(|e| format!("failed to create browser profile directory: {e}"))?;

    // Remove stale DevToolsActivePort so we never read a port from a previous run.
    let active_port_file = profile_dir.join("DevToolsActivePort");
    let _ = std::fs::remove_file(&active_port_file);

    let mut cmd = Command::new(&binary.path);
    cmd.args([
        "--headless=new",
        "--remote-debugging-port=0",
        "--remote-debugging-address=127.0.0.1",
        &format!("--user-data-dir={}", profile_dir.display()),
        &format!("--window-size={width},{height}"),
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-sync",
        "--disable-translate",
        "--metrics-recording-only",
        "--mute-audio",
        "--password-store=basic",
        "--use-mock-keychain",
        "about:blank",
    ]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch {}: {e}", binary.name))?;

    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "{} exited early while starting (status: {status})",
                binary.name
            ));
        }
        if let Ok(contents) = std::fs::read_to_string(&active_port_file)
            && let Some(first_line) = contents.lines().next()
            && let Ok(port) = first_line.trim().parse::<u16>()
            && port > 0
        {
            return Ok(LaunchedBrowser {
                child,
                port,
                binary_name: binary.name.clone(),
            });
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    let _ = child.kill();
    let _ = child.wait();
    Err(format!(
        "timed out waiting for {} remote debugging port",
        binary.name
    ))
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
}
