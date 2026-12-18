//! Shared pieces of the connection cards (self-hosted providers, Remote HF, image generation):
//! "Test & detect" server probes, host suggestions from `~/.ssh/config`, other providers and
//! Tailscale peers, and the chips and status banners that show them.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, RichText, Ui};

use crate::app::task_runner::spawn_async_task;
use crate::image_gen::ServerProbeResult;
use crate::settings::{ComputeLocation, LlmProviderKind, SshConfig};
use crate::theme::*;
use crate::ui::chrome::alert_banner;

use super::super::OxiApp;
use super::layout::{active_pill, inactive_pill};

/// What a probe checked: a provider's server, or the image generation endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ProbeTarget {
    Provider(LlmProviderKind),
    ImageGen,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ProbeStatus {
    pub loading: bool,
    pub result: Option<Result<ServerProbeResult, String>>,
}

pub(crate) struct ProbeMsg {
    target: ProbeTarget,
    result: Result<ServerProbeResult, String>,
}

/// Where a suggested host came from (shown as the chip's hover text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostSource {
    SshConfig,
    Provider,
    Tailscale,
}

/// A host the user may want to connect to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostSuggestion {
    /// Chip text.
    pub label: String,
    /// Address to connect to (an `~/.ssh/config` entry's `HostName`, else its alias).
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub source: HostSource,
}

/// The connection cards' session state. Never persisted.
#[derive(Default)]
pub(crate) struct ConnectionUiState {
    pub probes: HashMap<ProbeTarget, ProbeStatus>,
    probe_rxs: Vec<Receiver<ProbeMsg>>,
    /// `~/.ssh/config` hosts, read once per Settings session.
    ssh_hosts: Option<Vec<HostSuggestion>>,
    /// Tailscale peers: `None` until the background `tailscale status` probe finishes (empty
    /// when Tailscale isn't installed or running).
    tailscale: Option<Vec<HostSuggestion>>,
    tailscale_rx: Option<Receiver<Vec<HostSuggestion>>>,
    /// What the user typed into "Server address", by provider, so the field isn't rewritten
    /// with the normalized URL while they type.
    pub address_drafts: HashMap<LlmProviderKind, String>,
    /// The connection mode the user picked when it can't be told from the settings ("Network"
    /// with no address yet).
    pub mode_override: HashMap<LlmProviderKind, super::provider_connection::ConnectionMode>,
    /// SSH settings set aside when switching away from "SSH tunnel", restored on return.
    pub ssh_stash: HashMap<LlmProviderKind, SshConfig>,
    /// Remote HF: the SSH form is open even though the host is connected.
    pub editing_remote_hf: bool,
}

/// Parse `~/.ssh/config`: one suggestion per concrete `Host` alias, with the `HostName`,
/// `User` and `Port` given in its block.
pub(crate) fn parse_ssh_config(text: &str) -> Vec<HostSuggestion> {
    let mut out: Vec<HostSuggestion> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (
                k.to_ascii_lowercase(),
                v.trim().trim_start_matches('=').trim(),
            ),
            None => continue,
        };
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) || out.iter().any(|h| h.label == alias) {
                        continue;
                    }
                    current.push(out.len());
                    out.push(HostSuggestion {
                        label: alias.to_string(),
                        host: alias.to_string(),
                        user: None,
                        port: None,
                        source: HostSource::SshConfig,
                    });
                }
            }
            "match" => current.clear(),
            "hostname" => current
                .iter()
                .for_each(|&i| out[i].host = value.to_string()),
            "user" => current
                .iter()
                .for_each(|&i| out[i].user = Some(value.to_string())),
            "port" => {
                if let Ok(port) = value.parse() {
                    current.iter().for_each(|&i| out[i].port = Some(port));
                }
            }
            _ => {}
        }
    }
    out
}

fn read_ssh_config_hosts() -> Vec<HostSuggestion> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    std::fs::read_to_string(home.join(".ssh/config"))
        .map(|text| parse_ssh_config(&text))
        .unwrap_or_default()
}

/// Peers from `tailscale status --json`: online ones first, each by its first IPv4 address.
pub(crate) fn parse_tailscale_status(v: &serde_json::Value) -> Vec<HostSuggestion> {
    let Some(peers) = v.get("Peer").and_then(|p| p.as_object()) else {
        return Vec::new();
    };
    let mut out: Vec<(bool, HostSuggestion)> = peers
        .values()
        .filter_map(|peer| {
            let name = peer
                .get("HostName")
                .and_then(|n| n.as_str())
                .filter(|n| !n.is_empty())
                .or_else(|| {
                    peer.get("DNSName")
                        .and_then(|n| n.as_str())
                        .and_then(|n| n.split('.').next())
                })?;
            let ip = peer
                .get("TailscaleIPs")
                .and_then(|ips| ips.as_array())
                .and_then(|ips| {
                    ips.iter()
                        .filter_map(|ip| ip.as_str())
                        .find(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())
                })?;
            let online = peer
                .get("Online")
                .and_then(|o| o.as_bool())
                .unwrap_or(false);
            Some((
                online,
                HostSuggestion {
                    label: name.to_string(),
                    host: ip.to_string(),
                    user: None,
                    port: None,
                    source: HostSource::Tailscale,
                },
            ))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
    out.into_iter().map(|(_, h)| h).collect()
}

/// `tailscale status --json`, or nothing when the CLI is missing or Tailscale is down.
fn tailscale_peers() -> Vec<HostSuggestion> {
    let path = crate::image_gen::search_path();
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(p) = crate::image_gen::find_on_path("tailscale", &path) {
        candidates.push(p);
    }
    if cfg!(target_os = "macos") {
        candidates.push("/Applications/Tailscale.app/Contents/MacOS/Tailscale".into());
    }
    if cfg!(windows) {
        candidates.push(r"C:\Program Files\Tailscale\tailscale.exe".into());
    }
    for program in candidates.into_iter().filter(|p| p.is_file()) {
        let mut cmd = std::process::Command::new(&program);
        cmd.args(["status", "--json"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let Ok(out) = cmd.output() else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
            return parse_tailscale_status(&v);
        }
    }
    Vec::new()
}

/// Hosts other providers (and image generation) already point at, skipping loopback.
fn configured_hosts(settings: &crate::settings::AppSettings) -> Vec<HostSuggestion> {
    let mut out: Vec<HostSuggestion> = Vec::new();
    let mut push = |label: String, host: String, user: Option<String>, port: Option<u16>| {
        let host = host.trim().to_string();
        if host.is_empty()
            || matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "0.0.0.0")
            || out.iter().any(|h| h.host == host)
        {
            return;
        }
        out.push(HostSuggestion {
            label,
            host,
            user,
            port,
            source: HostSource::Provider,
        });
    };
    for kind in [
        LlmProviderKind::RemoteHf,
        LlmProviderKind::LlamaCpp,
        LlmProviderKind::Ollama,
        LlmProviderKind::LmStudio,
        LlmProviderKind::OpenAi,
    ] {
        let cfg = settings.provider(kind);
        match &cfg.location {
            ComputeLocation::RemoteSsh(ssh) => push(
                ssh.host.trim().to_string(),
                ssh.host.clone(),
                Some(ssh.user.clone()).filter(|u| !u.trim().is_empty()),
                Some(ssh.port),
            ),
            ComputeLocation::Local if !cfg.base_url.trim().is_empty() => {
                let host = crate::settings::url_host(&cfg.base_url);
                if kind != LlmProviderKind::OpenAi || crate::settings::is_private_endpoint(&host) {
                    push(host.clone(), host, None, None);
                }
            }
            ComputeLocation::Local => {}
        }
    }
    let image = &settings.image_gen;
    if image.ssh_configured() {
        push(
            image.ssh.host.trim().to_string(),
            image.ssh.host.clone(),
            Some(image.ssh.user.clone()).filter(|u| !u.trim().is_empty()),
            Some(image.ssh.port),
        );
    }
    if !image.base_url.trim().is_empty() {
        let host = crate::settings::url_host(&image.base_url);
        push(host.clone(), host, None, None);
    }
    out
}

/// Providers (other than `except`) with an SSH host set, to copy from.
pub(crate) fn ssh_sources(
    settings: &crate::settings::AppSettings,
    except: Option<LlmProviderKind>,
) -> Vec<(LlmProviderKind, SshConfig)> {
    [
        LlmProviderKind::RemoteHf,
        LlmProviderKind::LlamaCpp,
        LlmProviderKind::Ollama,
        LlmProviderKind::LmStudio,
    ]
    .into_iter()
    .filter(|k| Some(*k) != except)
    .filter_map(|k| {
        settings
            .provider(k)
            .ssh_config()
            .filter(|s| !s.host.trim().is_empty())
            .map(|s| (k, s.clone()))
    })
    .collect()
}

impl OxiApp {
    /// Host chips for the connection cards: `~/.ssh/config`, hosts other providers use, and
    /// Tailscale peers (probed once in the background; silent when Tailscale isn't there).
    pub(crate) fn host_suggestions(&mut self, ctx: &egui::Context) -> Vec<HostSuggestion> {
        let conn = &mut self.conv.settings_page.connection;
        if conn.tailscale.is_none() && conn.tailscale_rx.is_none() {
            let (tx, rx) = channel();
            conn.tailscale_rx = Some(rx);
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("oxi-tailscale-peers".into())
                .spawn(move || {
                    let _ = tx.send(tailscale_peers());
                    ctx.request_repaint();
                })
                .ok();
        }
        let ssh = conn
            .ssh_hosts
            .get_or_insert_with(read_ssh_config_hosts)
            .clone();
        let tailscale = conn.tailscale.clone().unwrap_or_default();
        let mut all = configured_hosts(&self.conv.settings);
        for h in ssh.into_iter().chain(tailscale) {
            if !all.iter().any(|a| a.host == h.host || a.label == h.label) {
                all.push(h);
            }
        }
        all
    }

    /// Start a "Test & detect" probe of `base_url` for `target` (one at a time per target).
    pub(crate) fn spawn_server_probe(
        &mut self,
        ctx: &egui::Context,
        target: ProbeTarget,
        base_url: String,
        api_key: String,
        allow_self_signed: bool,
    ) {
        let conn = &mut self.conv.settings_page.connection;
        let status = conn.probes.entry(target).or_default();
        if status.loading {
            return;
        }
        status.loading = true;
        status.result = None;
        let (tx, rx) = channel();
        conn.probe_rxs.push(rx);
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        let ctx = ctx.clone();
        spawn_async_task(
            move |e| {
                let _ = err_tx.send(ProbeMsg {
                    target,
                    result: Err(e),
                });
                err_ctx.request_repaint();
            },
            move |rt| {
                let result = rt.block_on(crate::image_gen::probe_server(
                    &base_url,
                    &api_key,
                    allow_self_signed,
                ));
                let _ = tx.send(ProbeMsg { target, result });
                ctx.request_repaint();
            },
        );
    }

    /// Probe the image endpoint the settings resolve to (opening tunnels as needed).
    pub(crate) fn spawn_image_endpoint_probe(&mut self, ctx: &egui::Context) {
        let conn = &mut self.conv.settings_page.connection;
        let status = conn.probes.entry(ProbeTarget::ImageGen).or_default();
        if status.loading {
            return;
        }
        status.loading = true;
        status.result = None;
        let image_ctx = crate::image_gen::ImageGenContext::new(
            self.conv.settings.image_gen.clone(),
            Some(
                self.conv
                    .settings
                    .provider(self.conv.settings.active_provider)
                    .clone(),
            ),
            Some(self.tunnels.clone()),
        );
        let (tx, rx) = channel();
        conn.probe_rxs.push(rx);
        let err_tx = tx.clone();
        let err_ctx = ctx.clone();
        let ctx = ctx.clone();
        spawn_async_task(
            move |e| {
                let _ = err_tx.send(ProbeMsg {
                    target: ProbeTarget::ImageGen,
                    result: Err(e),
                });
                err_ctx.request_repaint();
            },
            move |rt| {
                let result = rt.block_on(async {
                    let (base, key, tls) =
                        crate::image_gen::resolve_http_endpoint(&image_ctx).await?;
                    crate::image_gen::probe_server(&base, &key, tls).await
                });
                let _ = tx.send(ProbeMsg {
                    target: ProbeTarget::ImageGen,
                    result,
                });
                ctx.request_repaint();
            },
        );
    }

    /// Drain probe results, Tailscale peers and the image panel's background work.
    pub(crate) fn drain_settings_probes(&mut self, ctx: &egui::Context) {
        let conn = &mut self.conv.settings_page.connection;
        if let Some(rx) = conn.tailscale_rx.take() {
            match rx.try_recv() {
                Ok(peers) => conn.tailscale = Some(peers),
                Err(TryRecvError::Empty) => conn.tailscale_rx = Some(rx),
                Err(TryRecvError::Disconnected) => conn.tailscale = Some(Vec::new()),
            }
        }
        let mut done = Vec::new();
        conn.probe_rxs.retain(|rx| match rx.try_recv() {
            Ok(msg) => {
                done.push(msg);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for msg in done {
            if let (ProbeTarget::Provider(kind), Ok(probe)) = (msg.target, &msg.result) {
                self.apply_provider_probe(kind, probe);
            }
            let status = self
                .conv
                .settings_page
                .connection
                .probes
                .entry(msg.target)
                .or_default();
            status.loading = false;
            status.result = Some(msg.result);
            ctx.request_repaint();
        }
        self.drain_image_panel(ctx);
    }

    /// A provider's probe answered: fill its model list, and pick the first chat model when the
    /// model id is still the placeholder.
    fn apply_provider_probe(&mut self, kind: LlmProviderKind, probe: &ServerProbeResult) {
        let models = if probe.chat_models.is_empty() {
            probe.image_models.iter().map(|m| m.id.clone()).collect()
        } else {
            probe.chat_models.clone()
        };
        let entry = self.conv.fetched_models.entry(kind).or_default();
        entry.models = models;
        entry.error = None;
        entry.loading = false;
        let cfg = self.conv.settings.provider_mut(kind);
        let placeholder = cfg.model_id.trim().is_empty()
            || cfg.model_id == kind.default_model_id()
            || cfg.model_id == "local-model";
        if placeholder && let Some(first) = probe.chat_models.first() {
            cfg.model_id = first.clone();
        }
    }

    /// Status line + badges for a probe: connected/model count/latency, image support.
    pub(crate) fn render_probe_status(&self, ui: &mut Ui, target: ProbeTarget) {
        let Some(status) = self.conv.settings_page.connection.probes.get(&target) else {
            return;
        };
        if status.loading {
            ui.add_space(6.0);
            ui.label(
                RichText::new("Checking the server\u{2026}")
                    .size(FS_TINY)
                    .color(c_text_muted()),
            );
            return;
        }
        match &status.result {
            None => {}
            Some(Err(e)) => {
                ui.add_space(6.0);
                alert_banner(ui, e, true);
            }
            Some(Ok(probe)) => {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::ui::chrome::icon_label_job(
                        ICON_CHECK,
                        &probe.summary(),
                        FS_TINY,
                        c_success(),
                    ));
                });
                if probe.has_images() || probe.auto_swap {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if probe.has_images() {
                            active_pill(
                                ui,
                                if probe.auto_swap {
                                    "Image generation available (auto RAM swap)"
                                } else {
                                    "Image generation available"
                                },
                            );
                        }
                        for m in probe.image_models.iter().take(4) {
                            let label = match m.ready {
                                Some(false) => format!("{} (loading)", m.id),
                                _ => m.id.clone(),
                            };
                            inactive_pill(ui, &label);
                        }
                    });
                }
                if let Some(e) = &probe.models_error {
                    ui.add_space(4.0);
                    alert_banner(ui, e, false);
                }
            }
        }
    }

    /// The last successful probe for `target`.
    pub(crate) fn probe_result(&self, target: ProbeTarget) -> Option<&ServerProbeResult> {
        self.conv
            .settings_page
            .connection
            .probes
            .get(&target)
            .and_then(|s| s.result.as_ref())
            .and_then(|r| r.as_ref().ok())
    }
}

/// A row of clickable host chips; returns the clicked one.
pub(crate) fn host_chips(
    ui: &mut Ui,
    caption: &str,
    hosts: &[HostSuggestion],
) -> Option<HostSuggestion> {
    if hosts.is_empty() {
        return None;
    }
    let mut clicked = None;
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        ui.label(RichText::new(caption).size(FS_TINY).color(c_text_faint()));
        for h in hosts.iter().take(12) {
            let source = match h.source {
                HostSource::SshConfig => "~/.ssh/config",
                HostSource::Provider => "used by another provider",
                HostSource::Tailscale => "Tailscale peer",
            };
            let label = if h.label == h.host {
                h.label.clone()
            } else {
                format!("{} \u{00b7} {}", h.label, h.host)
            };
            if super::layout::tool_chip(ui, &label, false)
                .on_hover_text(format!("{} ({source})", h.host))
                .clicked()
            {
                clicked = Some(h.clone());
            }
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ssh_config_entries() {
        let text = "\
# comment
Host mini manus-mac-mini
  HostName 100.121.160.28
  User manu
  Port 2222

Host *.corp
  User nobody

Host gpu
    HostName=gpu.lan
Match host foo
  User ignored
Host mini
  User dup
";
        let hosts = parse_ssh_config(text);
        assert_eq!(hosts.len(), 3);
        assert_eq!(hosts[0].label, "mini");
        assert_eq!(hosts[0].host, "100.121.160.28");
        assert_eq!(hosts[0].user.as_deref(), Some("manu"));
        assert_eq!(hosts[0].port, Some(2222));
        assert_eq!(hosts[1].label, "manus-mac-mini");
        assert_eq!(hosts[1].host, "100.121.160.28");
        assert_eq!(hosts[2].host, "gpu.lan");
        assert_eq!(hosts[2].user, None);
        assert!(parse_ssh_config("").is_empty());
    }

    #[test]
    fn tailscale_peers_parse_online_first() {
        let v = json!({
            "Self": {"HostName": "laptop"},
            "Peer": {
                "a": {"HostName": "old-box", "TailscaleIPs": ["100.64.0.9", "fd7a::1"], "Online": false},
                "b": {"HostName": "manus-mac-mini", "DNSName": "manus-mac-mini.tail.ts.net.",
                      "TailscaleIPs": ["100.121.160.28"], "Online": true},
                "c": {"HostName": "", "DNSName": "phone.tail.ts.net.", "TailscaleIPs": ["100.70.1.2"]},
                "d": {"HostName": "v6only", "TailscaleIPs": ["fd7a::2"]}
            }
        });
        let peers = parse_tailscale_status(&v);
        let labels: Vec<_> = peers.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["manus-mac-mini", "old-box", "phone"]);
        assert_eq!(peers[0].host, "100.121.160.28");
        assert_eq!(peers[0].source, HostSource::Tailscale);
        assert!(parse_tailscale_status(&json!({})).is_empty());
    }

    #[test]
    fn configured_hosts_skip_loopback_and_public() {
        let mut s = crate::settings::AppSettings::default();
        s.provider_mut(LlmProviderKind::LlamaCpp).base_url = "http://100.121.160.28:8080/v1".into();
        s.provider_mut(LlmProviderKind::Ollama).base_url = "http://localhost:11434/v1".into();
        s.provider_mut(LlmProviderKind::OpenAi).base_url = "https://api.openai.com/v1".into();
        if let ComputeLocation::RemoteSsh(ssh) =
            &mut s.provider_mut(LlmProviderKind::RemoteHf).location
        {
            ssh.host = "mini".into();
            ssh.user = "manu".into();
        }
        let hosts = configured_hosts(&s);
        let names: Vec<_> = hosts.iter().map(|h| h.host.as_str()).collect();
        assert_eq!(names, ["mini", "100.121.160.28"]);
        assert_eq!(hosts[0].user.as_deref(), Some("manu"));
        let sources = ssh_sources(&s, None);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].0, LlmProviderKind::RemoteHf);
        assert!(ssh_sources(&s, Some(LlmProviderKind::RemoteHf)).is_empty());
    }
}
