//! oxi is a GUI program on Windows (`windows_subsystem = "windows"`), and so is every helper mode
//! it runs as (`oxi computer-use-mcp`, `oxi acp-todo-mcp`). A console program it starts without
//! `CREATE_NO_WINDOW` gets a console of its own, which shows up as a stray cmd window. This
//! check reads the sources: every file that starts processes outside its tests must also hide
//! their windows, unless it only does so on macOS or Linux.

use std::path::{Path, PathBuf};

/// Files whose processes start only on macOS or Linux, or are GUI programs on Windows.
const NOT_ON_WINDOWS: &[&str] = &[
    "src/askpass.rs",          // ps to identify the requester, Unix only
    "src/claude_code_auth.rs", // security to read Keychain, macOS only
    "src/documents.rs",        // textutil for legacy .doc/.rtf, macOS only
    "src/app/notify.rs",       // notify-send, Linux only
    "src/keep_awake.rs",       // systemd-inhibit, Linux only
    "src/shell_env.rs",        // login shell, not on Windows
    "src/os_open.rs",          // explorer.exe is a GUI program
    "src/git/checkpoint.rs",   // git gc in a test only
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The file without its `#[cfg(test)] mod tests` block, which conventionally ends the file.
fn non_test_part(source: &str) -> &str {
    source
        .find("#[cfg(test)]\nmod ")
        .map_or(source, |at| &source[..at])
}

#[test]
fn every_process_oxi_starts_on_windows_hides_its_console() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    let mut missing = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if NOT_ON_WINDOWS.contains(&rel.as_str())
            || rel.contains("/tests/")
            || rel.ends_with("/tests.rs")
            || rel.contains("demo_recording")
        {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let code = non_test_part(&source);
        let spawns = code.contains("Command::new(");
        let hides = code.contains("creation_flags") || code.contains("CREATE_NO_WINDOW");
        if spawns && !hides {
            missing.push(rel);
        }
    }
    assert!(
        missing.is_empty(),
        "these files start processes without CREATE_NO_WINDOW, so Windows shows a cmd window \
         for each one (add the flag, or list the file in NOT_ON_WINDOWS if it never runs \
         there): {missing:?}"
    );
}
