//! Folders oxi keeps its own files in.
//!
//! Under `cargo test` every lookup lands in a scratch folder owned by the test process instead,
//! so running the tests can never touch the user's settings, chats, caches or work trees.

use std::path::PathBuf;

/// `<platform config dir>/oxi`: settings, themes, the usage ledger and the logs.
pub fn config_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = TEST_CONFIG_DIR.with_borrow(Clone::clone) {
        return dir;
    }
    root(Kind::Config).join("oxi")
}

/// `<platform data dir>/oxi`: downloaded models, ACP adapters and caches, work trees.
pub fn data_dir() -> PathBuf {
    root(Kind::Data).join("oxi")
}

/// `<platform cache dir>/oxi`: throwaway files (browser profiles for captures and the like).
pub fn cache_dir() -> PathBuf {
    root(Kind::Cache).join("oxi")
}

/// `~/.config/oxi` on every platform: where chats are stored by default (see
/// `session_store::paths::agent_dir`).
pub fn home_config_dir() -> PathBuf {
    root(Kind::HomeConfig).join("oxi")
}

/// `~/oxi-general`: where general chats run, the ones not about any project. A folder of their
/// own rather than the home folder, so agents don't index, watch or write into all of `~`.
pub fn general_chats_dir() -> PathBuf {
    root(Kind::Home).join("oxi-general")
}

/// Whether workspace `root_path` is the general chats folder.
pub fn is_general_chats_dir(root_path: &str) -> bool {
    std::path::Path::new(root_path) == general_chats_dir()
}

/// `~/oxi-assistant`: where the assistant's chats run (see [`crate::assistant`]).
pub fn assistant_chats_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = TEST_ASSISTANT_DIR.with_borrow(Clone::clone) {
        return dir;
    }
    root(Kind::Home).join("oxi-assistant")
}

#[cfg(test)]
thread_local! {
    static TEST_ASSISTANT_DIR: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
    static TEST_CONFIG_DIR: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Give this test's thread an assistant folder of its own: the newest chat in it is the
/// assistant's, so tests sharing one would take over each other's conversation.
#[cfg(test)]
pub fn isolate_assistant_dir(name: &str) {
    let dir = crate::fsutil::unique_temp_path(&test_root(), name, "asst").join("oxi-assistant");
    TEST_ASSISTANT_DIR.set(Some(dir));
}

/// Give this test's thread a settings folder of its own: a project it opens is saved there, and
/// another test's app would start with it.
#[cfg(test)]
pub fn isolate_config_dir(name: &str) {
    let dir = crate::fsutil::unique_temp_path(&test_root(), name, "config");
    TEST_CONFIG_DIR.set(Some(dir));
}

/// The user's home folder: `$HOME` when set, else the platform's profile folder. Windows rarely
/// sets `HOME`; falling back to the working directory there scattered chats into whatever folder
/// oxi was started from.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
}

#[derive(Clone, Copy)]
enum Kind {
    Config,
    Data,
    Cache,
    HomeConfig,
    Home,
}

#[cfg(not(test))]
fn root(kind: Kind) -> PathBuf {
    let dir = match kind {
        Kind::Config => dirs::config_dir(),
        Kind::Data => dirs::data_dir(),
        Kind::Cache => dirs::cache_dir(),
        Kind::HomeConfig => home_dir().map(|home| home.join(".config")),
        Kind::Home => home_dir(),
    };
    dir.unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
fn root(kind: Kind) -> PathBuf {
    let name = match kind {
        Kind::Config => "config",
        Kind::Data => "data",
        Kind::Cache => "cache",
        Kind::HomeConfig => "home-config",
        Kind::Home => "home",
    };
    test_root().join(name)
}

/// Scratch folder standing in for the user's folders while this test process runs.
#[cfg(test)]
pub fn test_root() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| std::env::temp_dir().join(format!("oxi-test-dirs-{}", std::process::id())))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_never_resolve_to_the_real_folders() {
        for dir in [
            config_dir(),
            data_dir(),
            cache_dir(),
            home_config_dir(),
            general_chats_dir(),
            assistant_chats_dir(),
        ] {
            assert!(dir.starts_with(test_root()), "{}", dir.display());
        }
        assert_ne!(config_dir(), data_dir());
    }
}
