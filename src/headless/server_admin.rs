//! `server.*`: what the desktop app's Server settings drive on a remote oxi server.
//!
//! - `server.service_status`: version, platform, whether the login service runs this daemon,
//!   whether this build can replace itself, and what runs right now.
//! - `server.check_update`: the newest release next to this build's version.
//! - `server.update {force?, restart?}`: install the newest release in place of this one
//!   (a checksum-verified download, or the install script where no prebuilt binary exists),
//!   then with `restart` exit so the service, or the next connection, starts the new build.
//! - `server.restart {force?}`: answer, then exit the same way.
//!
//! Both refuse while turns run here unless `force` is set. Installing or removing the login
//! service replaces the daemon itself, so the app does that over plain SSH instead
//! (`crate::remote::admin`).

use serde_json::{Value, json};

use super::{Input, ReplyTo, Server};

/// Whether the daemon may stop now: refused while chats work, unless forced.
fn check_idle(busy: bool, running: usize, force: bool) -> Result<(), String> {
    if busy && !force {
        return Err(format!(
            "{} running here; wait for {} to finish or restart anyway",
            match running {
                1 => "a chat is".to_string(),
                n => format!("{n} chats are"),
            },
            if running == 1 { "it" } else { "them" },
        ));
    }
    Ok(())
}

/// What `server.service_status` reports, apart from what runs right now.
pub(super) fn service_json() -> Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "managed": crate::remote::service::managed(),
        "can_self_update": crate::update::can_self_update(),
        "can_script_update": cfg!(unix),
        "install": crate::update::running_install().map(|p| p.to_string_lossy().to_string()),
    })
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("runtime: {e}"))
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("oxi/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| e.to_string())
}

/// Install the newest release in place of this build. Returns the version now installed.
fn install_latest(force: bool) -> Result<Value, String> {
    let current = env!("CARGO_PKG_VERSION");
    let rt = runtime()?;
    let client = http_client()?;
    let latest = rt.block_on(crate::update::fetch_latest_release(&client))?;
    if !force && !crate::update::is_newer(&latest.version, current) {
        return Ok(json!({
            "updated": false,
            "from": current,
            "to": latest.version,
            "message": format!("oxi {current} is the latest release"),
        }));
    }
    if crate::update::can_self_update() {
        rt.block_on(crate::update::download_and_install(&client, &latest))?;
        return Ok(json!({
            "updated": true,
            "from": current,
            "to": latest.version,
            "method": "download",
        }));
    }
    // No prebuilt binary for this platform, or not a release install: the install script
    // builds or fetches what fits, as `oxi update` does.
    let output = crate::update::run_install_script_captured(Some(latest.version.clone()))?;
    Ok(json!({
        "updated": true,
        "from": current,
        "to": latest.version,
        "method": "script",
        "output": output,
    }))
}

impl Server {
    fn chats_running(&self) -> usize {
        self.chats
            .values()
            .filter(|c| c.run.is_some() || !c.queued.is_empty())
            .count()
    }

    pub(super) fn server_service_status(&self) -> Value {
        let mut status = service_json();
        status["daemon"] = json!(self.daemon);
        status["pid"] = json!(std::process::id());
        status["busy"] = json!(self.busy());
        status["chats_running"] = json!(self.chats_running());
        status["clients"] = json!(self.clients.len());
        status
    }

    pub(super) fn server_check_update(&self, to: ReplyTo) -> Result<(), String> {
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("oxi-headless-update-check".into())
            .spawn(move || {
                let result = runtime().and_then(|rt| {
                    let client = http_client()?;
                    let latest = rt.block_on(crate::update::fetch_latest_release(&client))?;
                    let current = env!("CARGO_PKG_VERSION");
                    Ok(json!({
                        "current": current,
                        "latest": latest.version,
                        "newer": crate::update::is_newer(&latest.version, current),
                        "url": latest.html_url,
                        "can_self_update": crate::update::can_self_update(),
                    }))
                });
                let _ = tx.send(Input::Reply { to, result });
            })
            .map_err(|e| format!("spawn update check: {e}"))?;
        Ok(())
    }

    /// `server.update`: answered from a worker once the new build is in place; with
    /// `restart`, the server then exits so the new build takes over.
    pub(super) fn server_update(&self, params: &Value, to: ReplyTo) -> Result<(), String> {
        let force = params["force"].as_bool() == Some(true);
        let restart = params["restart"].as_bool() == Some(true);
        if restart {
            check_idle(self.busy(), self.chats_running(), force)?;
        }
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("oxi-headless-update".into())
            .spawn(move || {
                let result = install_latest(force);
                let updated = result
                    .as_ref()
                    .is_ok_and(|r| r["updated"].as_bool() == Some(true));
                let result = result.map(|mut r| {
                    r["restarting"] = json!(restart && updated);
                    r
                });
                let _ = tx.send(Input::Reply { to, result });
                if restart && updated {
                    log::info!("headless: updated; restarting for the new build");
                    let _ = tx.send(Input::Exit);
                }
            })
            .map_err(|e| format!("spawn update: {e}"))?;
        Ok(())
    }

    /// `server.restart`: `Ok(true)` when the server should exit once the answer is out.
    pub(super) fn server_restart(&self, params: &Value) -> Result<Value, String> {
        check_idle(
            self.busy(),
            self.chats_running(),
            params["force"].as_bool() == Some(true),
        )?;
        log::info!("headless: restart requested by an editor");
        Ok(json!({"restarting": true, "managed": crate::remote::service::managed()}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarts_wait_for_running_chats_unless_forced() {
        assert!(check_idle(false, 0, false).is_ok());
        assert!(check_idle(true, 2, true).is_ok());
        let one = check_idle(true, 1, false).unwrap_err();
        assert!(one.contains("a chat is running"), "{one}");
        assert!(one.contains("wait for it"), "{one}");
        let many = check_idle(true, 3, false).unwrap_err();
        assert!(many.contains("3 chats are running"), "{many}");
        assert!(many.contains("wait for them"), "{many}");
    }

    #[test]
    fn service_status_names_this_build() {
        let status = service_json();
        assert_eq!(status["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(status["os"], std::env::consts::OS);
        assert!(status["managed"].is_boolean());
        assert!(status["can_self_update"].is_boolean());
        assert_eq!(status["can_script_update"], json!(cfg!(unix)));
    }
}
