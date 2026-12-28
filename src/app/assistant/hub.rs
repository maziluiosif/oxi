//! Desktop owns the order and relays snapshots over already authenticated clients.
use super::*;
use crate::remote::client::Rpc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) fn transport(host: &str) -> &str {
    if host == "local" { LOCAL_MACHINE } else { host }
}
const GRACE: Duration = Duration::from_secs(28);

#[derive(Default)]
struct Cycle {
    revoked: Option<String>,
    online: Vec<String>,
    synced: Vec<String>,
    errors: Vec<String>,
    busy: Vec<String>,
}

#[derive(Default)]
pub(in crate::app) struct HubState {
    hosts: Vec<String>,
    pub(super) fallback: Option<String>,
    missing: Option<Instant>,
    checked: Option<Instant>,
    mirrored: Option<Instant>,
    running: Option<mpsc::Receiver<Cycle>>,
    last: Cycle,
    force: bool,
    manual: Option<String>,
    manual_hold: bool,
    pub(in crate::app) task_target: Option<String>,
    task_hosts: Vec<String>,
}
impl HubState {
    /// The standbys that could take over now.
    pub(super) fn fallback_choices(&self) -> Vec<String> {
        let standbys = self.hosts.iter().skip(1);
        standbys
            .filter(|h| self.last.online.contains(h) && self.fallback.as_ref() != Some(h))
            .cloned()
            .collect()
    }

    /// Move the assistant to `host` at the next check.
    pub(super) fn use_fallback(&mut self, host: String) {
        self.manual = Some(host);
        self.force = true;
    }

    fn needs_sync(&self, now: Instant) -> bool {
        self.force
            || self.fallback.is_some()
            || self
                .mirrored
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(60))
    }
    fn advance(&mut self, now: Instant, busy: bool, automatic: bool) {
        let Some(primary) = self.hosts.first() else {
            return;
        };
        let current = self.fallback.as_ref().unwrap_or(primary);
        let online = self.last.online.contains(current);
        if online {
            self.missing = None;
        } else {
            self.missing.get_or_insert(now);
        }
        if busy || self.last.busy.contains(current) {
            return;
        }
        if let Some(chosen) = self.manual.take()
            && self.last.online.contains(&chosen)
            && !self.last.busy.contains(&chosen)
            && chosen != *primary
        {
            self.manual_hold = self.last.online.contains(primary);
            self.fallback = Some(chosen);
            self.missing = None;
            return;
        }
        self.manual_hold &= self.last.online.contains(primary) && online;
        if !self.manual_hold
            && self
                .fallback
                .as_ref()
                .is_some_and(|h| self.last.synced.contains(h))
        {
            self.fallback = None;
            self.missing = None;
        } else if automatic
            && self
                .missing
                .is_some_and(|at| now.duration_since(at) >= GRACE)
            && let Some(next) = self
                .hosts
                .iter()
                .skip(1)
                .find(|h| self.last.online.contains(h) && !self.last.busy.contains(h))
        {
            self.fallback = Some(next.clone());
            self.missing = None;
        }
    }
}

/// Import all available deltas before exporting so earlier standbys receive
/// reports from later ones in the same round.
fn relay(primary: &Rpc, peers: Vec<(&String, &Rpc)>, cycle: &mut Cycle) {
    let timeout = Duration::from_secs(30);
    let mut accepted = vec![];
    for (host, peer) in peers {
        let result = peer
            .call("assistant.sync_export", json!({}), timeout)
            .and_then(|delta| {
                let revision = delta["revision"].clone();
                primary.call("assistant.sync_import", json!({"snapshot":delta}), timeout)?;
                Ok(revision)
            });
        match result {
            Ok(revision) => accepted.push((host, peer, revision)),
            Err(e) => cycle.errors.push(format!("{host} · {e}")),
        }
    }
    if accepted.is_empty() {
        return;
    }
    let snapshot = match primary.call("assistant.sync_export", json!({}), timeout) {
        Ok(snapshot) => snapshot,
        Err(e) => {
            cycle.errors.push(e);
            return;
        }
    };
    for (host, peer, revision) in accepted {
        match peer.call(
            "assistant.sync_import",
            json!({"snapshot":snapshot,"expected_revision":revision}),
            timeout,
        ) {
            Ok(_) => cycle.synced.push(host.clone()),
            Err(e) => cycle.errors.push(format!("{host} · {e}")),
        }
    }
}

impl OxiApp {
    pub(in crate::app) fn tick_hub(&mut self, ctx: &egui::Context) {
        let settings = self
            .conv
            .settings_page
            .original
            .as_ref()
            .unwrap_or(&self.conv.settings);
        let hosts = &settings.assistant_hosts;
        if *hosts != self.remote.hub.hosts {
            self.remote.hub = HubState {
                hosts: hosts.clone(),
                ..Default::default()
            };
        }
        if hosts.is_empty() && settings.assistant_cron_retiring.is_none() {
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        let now = Instant::now();
        if let Some(rx) = &self.remote.hub.running {
            let cycle = match rx.try_recv() {
                Ok(cycle) => cycle,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Cycle {
                    errors: vec!["Sync interrupted".into()],
                    ..Default::default()
                },
            };
            let shown = self.assistant_shown();
            let busy = self.assistant_info().is_some_and(|info| info.running)
                || self.assistant_workspace().is_some_and(|wi| {
                    let key = self.session_key(wi, self.conv.workspaces[wi].active);
                    self.chat_is_busy(key)
                        || (shown && !self.current_composer().input.trim().is_empty())
                });
            let state = &mut self.remote.hub;
            state.running = None;
            if !cycle.synced.is_empty() && cycle.errors.is_empty() {
                state.mirrored = Some(now);
            }
            if hosts.first().is_none_or(|h| !cycle.online.contains(h)) {
                state.mirrored = None;
            }
            let revoked = cycle.revoked.clone();
            state.last = cycle;
            let old = state.fallback.clone();
            state.advance(now, busy, !settings.assistant_manual_failover);
            if revoked.is_some() && self.conv.settings.assistant_cron_retiring == revoked {
                self.conv.settings.assistant_cron_retiring = None;
                self.save_settings_quietly();
                if let Some(orig) = self.conv.settings_page.original.as_mut() {
                    orig.assistant_cron_retiring = None;
                }
            }
            if old != self.remote.hub.fallback {
                let target = self.assistant_daemon_host().to_string();
                self.remote_fetch_assistant(&target);
                if shown {
                    self.open_assistant();
                }
            }
            return;
        }
        let state = &mut self.remote.hub;
        if !state.force
            && state
                .checked
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(4))
        {
            return;
        }
        let mut mirror = state.needs_sync(now);
        state.force = false;
        state.checked = Some(now);
        let (tx, rx) = mpsc::channel();
        state.running = Some(rx);
        let hosts = hosts.clone();
        let retiring = settings.assistant_cron_retiring.clone();
        let secondary = settings
            .assistant_cron_secondary
            .clone()
            .filter(|_| retiring.is_none());
        let revoke = retiring.as_ref().map(|host| self.remote.client(host).rpc());
        let probe = settings
            .assistant_primary_probe
            .parse::<std::net::SocketAddr>()
            .ok();
        let mut clients = Vec::new();
        for host in &hosts {
            if host == "local" && !self.uses_local_daemon() {
                continue;
            }
            let client = self.remote.client(transport(host));
            if client.state() == ConnState::Connected {
                clients.push((host.clone(), client.rpc()));
                mirror |= !self.remote.hub.last.online.contains(host);
            }
        }
        let task_hosts: Vec<_> = self
            .conv
            .servers
            .servers
            .iter()
            .map(|s| s.host.clone())
            .chain(std::iter::once("local".into()))
            .filter_map(|h| self.remote.connected(transport(&h)).map(|c| (h, c.rpc())))
            .collect();
        let state = &mut self.remote.hub;
        state.task_hosts = task_hosts.iter().map(|(h, _)| h.clone()).collect();
        let selected = state.task_target.clone();
        let active = state.fallback.clone();
        std::thread::spawn(move || {
            let mut cycle = Cycle::default();
            if let (Some(host), Some(client)) = (retiring, revoke) {
                match client.call("assistant.cron_disable", json!({}), Duration::from_secs(4)) {
                    Ok(result) if result["disabled"] == true => cycle.revoked = Some(host),
                    _ => cycle
                        .errors
                        .push(format!("{host} has not confirmed cron shutdown")),
                }
            }
            let mut primary = None;
            let mut peers = vec![];
            let mut identities = std::collections::HashSet::new();
            for (host, rpc) in &clients {
                let cron =
                    if Some(host) == secondary.as_ref() && host != &hosts[0] && host != "local" {
                        probe
                    } else {
                        None
                    };
                let health = Duration::from_secs(4);
                let target = selected
                    .as_ref()
                    .filter(|h| active.as_ref() == Some(host) && *h != host);
                let result = rpc
                    .call("assistant.get", json!({}), health)
                    .and_then(|info| {
                        if info["running"] == true {
                            cycle.busy.push(host.clone());
                        }
                        if !identities.insert(info["host_id"].clone().to_string()) {
                            return Err("Duplicate daemon".into());
                        }
                        let config = json!({
                            "host":host,
                            "assistant_hosts":hosts,
                            "cron_probe":cron,
                            "cron_secondary":secondary,
                            "primary_online":primary.is_some(),
                            "task_target":target
                        });
                        rpc.call("assistant.sync_configure", config, health)
                    });
                match result {
                    Ok(reply) => {
                        if let Some(routes) = reply["routes"].as_object() {
                            for request in routes.values() {
                                let Some(dest) = request["target"].as_str() else {
                                    continue;
                                };
                                if selected.as_deref() != Some(dest) {
                                    cycle
                                        .errors
                                        .push(format!("Select {dest} to resume routed tasks"));
                                    continue;
                                }
                                let Some((_, worker)) = task_hosts.iter().find(|(h, _)| h == dest)
                                else {
                                    cycle.errors.push(format!("Task server {dest} offline"));
                                    continue;
                                };
                                let result = worker
                                    .call(
                                        "assistant.route_task",
                                        request.clone(),
                                        Duration::from_secs(15),
                                    )
                                    .and_then(|result| {
                                        if let Some(report) = result["report"].as_str() {
                                            rpc.call(
                                                "assistant.route_report",
                                                json!({"id":request["id"],"report":report}),
                                                Duration::from_secs(15),
                                            )?;
                                        }
                                        Ok(())
                                    });
                                if let Err(e) = result {
                                    cycle.errors.push(format!("Task on {dest} · {e}"));
                                }
                            }
                        }
                        cycle.online.push(host.clone());
                        if host == &hosts[0] {
                            primary = Some(rpc);
                        } else {
                            peers.push((host, rpc));
                        }
                    }
                    Err(e) => cycle.errors.push(format!("{host} · {e}")),
                }
            }
            if mirror && let Some(primary) = primary {
                relay(primary, peers, &mut cycle);
            }
            let _ = tx.send(cycle);
        });
    }

    pub(in crate::app) fn hub_banner(&mut self, ui: &mut Ui, controls: bool) {
        let hosts = &self.conv.settings.assistant_hosts;
        if hosts.len() < 2 {
            return;
        }
        let state = &mut self.remote.hub;
        let status = if state.running.is_some() && state.needs_sync(Instant::now()) {
            "Syncing…"
        } else if !state.last.errors.is_empty() {
            "Sync error"
        } else if state.fallback.is_some()
            || state.mirrored.is_none()
            || state.last.online.len() < hosts.len()
        {
            "Sync pending"
        } else {
            "Synced"
        };
        if let Some(host) = &state.fallback {
            ui.colored_label(
                c_warning_fg(),
                format!(
                    "Running on fallback · {host}\nWill sync to {} · {status}",
                    hosts[0]
                ),
            );
        } else {
            ui.label(RichText::new(status).size(FS_SMALL).color(c_text_muted()));
        }
        if controls {
            if state.fallback.is_some()
                || state.task_target.is_some()
                || state.last.errors.iter().any(|e| e.contains("routed tasks"))
            {
                ui.label("Run fallback tasks on");
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(state.task_target.is_none(), "Current fallback")
                        .clicked()
                    {
                        state.task_target = None;
                        state.force = true;
                    }
                    for host in &state.task_hosts {
                        if state.fallback.as_ref() != Some(host)
                            && ui
                                .selectable_label(state.task_target.as_ref() == Some(host), host)
                                .clicked()
                        {
                            state.task_target = Some(host.clone());
                            state.force = true;
                        }
                    }
                });
            }
            if let Some(error) = state.last.errors.first() {
                ui.colored_label(c_warning_fg(), error);
            }
            ui.horizontal_wrapped(|ui| {
                if crate::ui::chrome::mini_button(ui, "Sync now").clicked() {
                    state.manual_hold = false;
                    state.force = true;
                }
                for host in state.fallback_choices() {
                    if crate::ui::chrome::mini_button(ui, &format!("Use {host} now")).clicked() {
                        state.use_fallback(host);
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn debounce_busy_manual_and_recovery() {
        let now = Instant::now();
        let mut state = HubState {
            hosts: vec!["hub".into(), "second".into(), "local".into()],
            ..Default::default()
        };
        assert!(state.needs_sync(now));
        state.mirrored = Some(now);
        assert!(!state.needs_sync(now));
        assert!(state.needs_sync(now + Duration::from_secs(61)));
        state.last.online = vec!["local".into(), "second".into()];
        state.advance(now, false, true);
        state.advance(now + Duration::from_secs(27), false, true);
        assert!(state.fallback.is_none());
        state.advance(now + GRACE, true, true);
        assert!(state.fallback.is_none());
        state.advance(now + GRACE, false, true);
        assert_eq!(state.fallback.as_deref(), Some("second"));
        state.last.online.push("hub".into());
        state.advance(now + GRACE, false, true);
        assert!(state.fallback.is_some());
        state.last.synced.push("second".into());
        state.advance(now + GRACE, true, true);
        assert!(state.fallback.is_some());
        state.advance(now + GRACE, false, true);
        assert!(state.fallback.is_none());
        state.manual = Some("local".into());
        state.advance(now + GRACE, false, false);
        assert_eq!(state.fallback.as_deref(), Some("local"));
    }
}
