//! Environment oxi puts on its own process at startup, so every process it starts inherits it,
//! however it is started (agent sessions, usage reads, commit messages, helpers of helpers).
//!
//! On Windows the Antigravity CLI (`agy`) checks for updates when it starts more than 15 minutes
//! after its last check. It does that in a detached `agy --bg-updater` process whose own
//! `agy --version` child has no console, so Windows opens a new terminal window for it. oxi
//! reads Antigravity usage every 5 minutes, so that window kept appearing. `CREATE_NO_WINDOW`
//! on oxi's spawn cannot reach it: the updater is detached from the console oxi hides. agy's
//! documented switch turns the updater off, and agy honours only the exact value `true`.

#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};

/// Turns off agy's self-updater; `1` or `TRUE` are ignored by agy.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const AGY_DISABLE_AUTO_UPDATE: (&str, &str) = ("AGY_CLI_DISABLE_AUTO_UPDATE", "true");

#[cfg(windows)]
static SET_BY_OXI: AtomicBool = AtomicBool::new(false);

/// Call first thing in `run()`, before oxi starts any thread: `set_var` must not race a read.
pub(crate) fn init() {
    #[cfg(windows)]
    {
        let (key, value) = AGY_DISABLE_AUTO_UPDATE;
        if std::env::var_os(key).is_none() {
            // SAFETY: called at the top of `run()`, while the main thread is the only thread.
            unsafe { std::env::set_var(key, value) };
            SET_BY_OXI.store(true, Ordering::Relaxed);
        }
    }
}

/// Variables oxi added for its own children that the user's own shell should not inherit: agy
/// run by hand in the built-in terminal has a console, so it may update itself as usual.
pub(crate) fn added_by_oxi() -> Vec<&'static str> {
    #[cfg(windows)]
    if SET_BY_OXI.load(Ordering::Relaxed) {
        return vec![AGY_DISABLE_AUTO_UPDATE.0];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_updater_switch_uses_the_only_value_agy_honours() {
        assert_eq!(
            AGY_DISABLE_AUTO_UPDATE,
            ("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn nothing_is_added_outside_windows() {
        let before = std::env::var_os(AGY_DISABLE_AUTO_UPDATE.0);
        init();
        assert!(added_by_oxi().is_empty());
        assert_eq!(std::env::var_os(AGY_DISABLE_AUTO_UPDATE.0), before);
    }
}
