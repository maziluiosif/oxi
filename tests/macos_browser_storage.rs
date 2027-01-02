//! oxi's browser tabs keep their data in one folder, whatever app's terminal started oxi and
//! whether or not a notification was posted before the first tab opened. Posting one changes the
//! bundle id the process reports, which WebKit would otherwise name its folder after.
//!
//! WebKit only works on the main thread, so this has its own `main` (`harness = false`). Each case
//! runs in a child process with a temporary home, so nothing lands in the real `~/Library`.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    if std::env::var_os(CHILD).is_some() {
        macos::open_browser_after_a_notification();
        return;
    }
    macos::uses_own_folder(None);
    // Finder stands in for the terminal app: its id is registered on every Mac.
    macos::uses_own_folder(Some("com.apple.finder"));
    println!("macos_browser_storage: ok");
}

#[cfg(target_os = "macos")]
const CHILD: &str = "OXI_TEST_BROWSER_STORAGE_CHILD";

#[cfg(target_os = "macos")]
mod macos {
    use std::process::Command;

    use objc2::MainThreadMarker;
    use objc2_foundation::NSBundle;
    use objc2_web_kit::WKWebsiteDataStore;

    const BUNDLE_ID: &str = "__CFBundleIdentifier";

    pub fn open_browser_after_a_notification() {
        let reported = || NSBundle::mainBundle().bundleIdentifier();
        assert_eq!(reported(), None, "an unbundled binary has no id of its own");
        assert!(oxi::claim_notification_identity());
        let now = reported().expect("posting as an app gives the process an id");
        if let Ok(inherited) = std::env::var(BUNDLE_ID) {
            assert_eq!(now.to_string(), inherited);
        }
        // What wry does for a browser tab. Creating the store creates its folders.
        let main = MainThreadMarker::new().expect("main thread");
        let _ = unsafe { WKWebsiteDataStore::defaultDataStore(main) };
    }

    pub fn uses_own_folder(inherited: Option<&str>) {
        let home = oxi::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-webkit", "d");
        std::fs::create_dir_all(&home).unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut child = Command::new(&exe);
        child
            .env(super::CHILD, "1")
            .env("CFFIXED_USER_HOME", &home)
            .env_remove(BUNDLE_ID);
        if let Some(id) = inherited {
            child.env(BUNDLE_ID, id);
        }
        let status = child.status().unwrap();
        let names = |dir: &str| -> Vec<_> {
            std::fs::read_dir(home.join(dir))
                .map(|entries| entries.flatten().map(|entry| entry.file_name()).collect())
                .unwrap_or_default()
        };
        let (data, caches) = (names("Library/WebKit"), names("Library/Caches"));
        let _ = std::fs::remove_dir_all(&home);

        assert!(status.success(), "{inherited:?}: {status}");
        let own = vec![exe.file_name().unwrap().to_owned()];
        assert_eq!(data, own, "WebKit data folder with {inherited:?}");
        assert_eq!(caches, own, "WebKit cache folder with {inherited:?}");
    }
}
