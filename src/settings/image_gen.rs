//! Image generation preferences (`AppSettings::image_gen`): where images are generated (the
//! active chat server, an explicit OpenAI-compatible URL, a local `mflux` CLI or an SSH host)
//! and the defaults used by `/image` and the agent's `generate_image` tool.
//!
//! Every field has a serde default, so `settings.json` files written before this existed load
//! unchanged. The API key is held in memory only and lives in the OS keychain (see
//! `AppSettings::load` / `AppSettings::save`); the SSH password goes through
//! `crate::compute::{load,save}_ssh_credentials` under [`IMAGE_GEN_CREDENTIAL_KEY`].

use serde::{Deserialize, Serialize};

use super::provider::SshConfig;

/// Keychain key for the image endpoint's API key (in the unified secrets' provider-key map)
/// and for its SSH password (in the SSH credential store). Also the host-key pin namespace.
pub const IMAGE_GEN_CREDENTIAL_KEY: &str = "imagegen";

/// Model id the AI Gateway (and the local mflux CLI) use for FLUX.2 Klein 4B.
pub const DEFAULT_IMAGE_MODEL: &str = "flux2-klein-4b";
pub const DEFAULT_IMAGE_SIZE: &str = "1024x1024";
pub const DEFAULT_IMAGE_STEPS: u32 = 4;
/// Port the AI Gateway listens on (and the default remote runtime port for SSH image hosts).
pub const DEFAULT_IMAGE_GATEWAY_PORT: u16 = 8080;
/// Sizes offered in Settings and accepted without warning.
pub const IMAGE_SIZES: [&str; 5] = ["1024x1024", "768x768", "1024x768", "768x1024", "512x512"];
pub const IMAGE_STEPS_MAX: u32 = 50;

/// Where images are generated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageGenTarget {
    /// The active chat provider's HTTP endpoint when it has one (llama.cpp, Ollama, LM Studio,
    /// OpenAI compatible, Remote HF tunnel), else [`ImageGenSettings::base_url`].
    #[default]
    Auto,
    /// An explicit OpenAI-compatible endpoint ([`ImageGenSettings::base_url`]).
    DirectUrl,
    /// A local CLI (`mflux-generate-flux2` and friends).
    LocalCli,
    /// An SSH host: its HTTP image endpoint through a tunnel, or a remote CLI when
    /// [`ImageGenSettings::cli_binary`] is set.
    RemoteSsh,
}

impl ImageGenTarget {
    pub const ALL: [ImageGenTarget; 4] = [
        ImageGenTarget::Auto,
        ImageGenTarget::DirectUrl,
        ImageGenTarget::RemoteSsh,
        ImageGenTarget::LocalCli,
    ];

    /// Pill label in Settings → Image generation.
    /// Compact name for the source picker's segmented control.
    pub fn short_label(self) -> &'static str {
        match self {
            ImageGenTarget::Auto => "Auto",
            ImageGenTarget::DirectUrl => "Direct URL",
            ImageGenTarget::RemoteSsh => "Remote SSH",
            ImageGenTarget::LocalCli => "Local CLI",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ImageGenTarget::Auto => "Same as active server (Auto)",
            ImageGenTarget::DirectUrl => "Direct URL (Tailscale / LAN / API)",
            ImageGenTarget::RemoteSsh => "Remote SSH",
            ImageGenTarget::LocalCli => "Local CLI (mflux)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageGenSettings {
    /// Off hides `/image` and the `generate_image` tool's effect (it reports it is disabled).
    pub enabled: bool,
    pub target: ImageGenTarget,
    /// OpenAI-compatible base URL (`http://100.121.160.28:8080/v1`, `https://api.openai.com/v1`).
    /// Shorthand such as `host:8080` is normalized when used.
    pub base_url: String,
    pub model: String,
    pub default_size: String,
    pub default_steps: u32,
    /// CLI binary (local, or on the SSH host for [`ImageGenTarget::RemoteSsh`]). Empty
    /// auto-detects locally and uses the HTTP tunnel remotely.
    pub cli_binary: String,
    /// Local model path or id handed to the CLI (`--model`); empty uses the model id.
    pub local_model_path: String,
    pub ssh: SshConfig,
    /// Stop oxi's own `llama-server` (local or remote) while a CLI/SSH image is generated and
    /// start it again afterwards, so both models never sit in RAM together.
    pub auto_pause_llm: bool,
    /// `None`: accept self-signed certificates on local/private hosts, never on public ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_self_signed_tls: Option<bool>,
    /// Kept in the OS keychain under [`IMAGE_GEN_CREDENTIAL_KEY`]; never written to JSON.
    #[serde(skip)]
    pub api_key: String,
}

impl Default for ImageGenSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            target: ImageGenTarget::Auto,
            base_url: String::new(),
            model: DEFAULT_IMAGE_MODEL.to_string(),
            default_size: DEFAULT_IMAGE_SIZE.to_string(),
            default_steps: DEFAULT_IMAGE_STEPS,
            cli_binary: String::new(),
            local_model_path: String::new(),
            ssh: SshConfig {
                remote_runtime_port: DEFAULT_IMAGE_GATEWAY_PORT,
                ..SshConfig::default()
            },
            auto_pause_llm: true,
            allow_self_signed_tls: None,
            api_key: String::new(),
        }
    }
}

impl ImageGenSettings {
    /// The model id to request: the configured one, else [`DEFAULT_IMAGE_MODEL`].
    pub fn effective_model(&self) -> &str {
        let m = self.model.trim();
        if m.is_empty() { DEFAULT_IMAGE_MODEL } else { m }
    }

    /// The default size, falling back to [`DEFAULT_IMAGE_SIZE`] when the field is not `WxH`.
    pub fn effective_size(&self) -> &str {
        let s = self.default_size.trim();
        if parse_size(s).is_some() {
            s
        } else {
            DEFAULT_IMAGE_SIZE
        }
    }

    /// Steps clamped to `1..=IMAGE_STEPS_MAX` (0 means the default).
    pub fn effective_steps(&self) -> u32 {
        match self.default_steps {
            0 => DEFAULT_IMAGE_STEPS,
            n => n.min(IMAGE_STEPS_MAX),
        }
    }

    /// Whether TLS certificate errors are ignored for `url`: the explicit choice, else only for
    /// loopback, private (RFC 1918 / Tailscale CGNAT), `.local` and bare host names.
    pub fn allows_self_signed_tls_for(&self, url: &str) -> bool {
        self.allow_self_signed_tls
            .unwrap_or_else(|| is_private_endpoint(url))
    }

    /// The SSH host is filled in.
    pub fn ssh_configured(&self) -> bool {
        !self.ssh.host.trim().is_empty()
    }
}

/// `"1024x768"` → `(1024, 768)`. Accepts `x`, `X` or `×` and rejects zero or absurd sizes.
pub fn parse_size(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    let (w, h) = s
        .split_once(['x', 'X', '×'])
        .map(|(w, h)| (w.trim(), h.trim()))?;
    let w: u32 = w.parse().ok()?;
    let h: u32 = h.parse().ok()?;
    ((16..=8192).contains(&w) && (16..=8192).contains(&h)).then_some((w, h))
}

/// Host of an `http(s)://host[:port]/…` URL (or bare `host:port`), lowercased, without
/// brackets for IPv6.
pub fn url_host(url: &str) -> String {
    let rest = url
        .trim()
        .split_once("://")
        .map_or(url.trim(), |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host.to_ascii_lowercase()
}

/// Loopback, RFC 1918, link-local, Tailscale's 100.64/10, `.local`/`.lan`/`.ts.net`/`.internal`
/// names and dotless host names (LAN / MagicDNS short names).
pub fn is_private_endpoint(url: &str) -> bool {
    let host = url_host(url);
    if host.is_empty() {
        return false;
    }
    if host == "localhost" || host == "::1" {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        let [a, b, ..] = ip.octets();
        return ip.is_loopback()
            || ip.is_private()
            || ip.is_link_local()
            || (a == 100 && (64..=127).contains(&b));
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        let first = ip.segments()[0];
        return ip.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80;
    }
    !host.contains('.')
        || [
            ".local",
            ".lan",
            ".home",
            ".internal",
            ".ts.net",
            ".home.arpa",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_gateway() {
        let s = ImageGenSettings::default();
        assert!(s.enabled);
        assert_eq!(s.target, ImageGenTarget::Auto);
        assert_eq!(s.model, "flux2-klein-4b");
        assert_eq!(s.default_size, "1024x1024");
        assert_eq!(s.default_steps, 4);
        assert_eq!(s.ssh.remote_runtime_port, 8080);
        assert_eq!(s.ssh.port, 22);
        assert!(s.auto_pause_llm);
        assert_eq!(s.allow_self_signed_tls, None);
    }

    #[test]
    fn empty_json_loads_defaults_and_api_key_is_never_serialized() {
        let s: ImageGenSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, ImageGenSettings::default());
        let with_key = ImageGenSettings {
            api_key: "sk-secret".into(),
            ..Default::default()
        };
        let json = serde_json::to_string(&with_key).unwrap();
        assert!(!json.contains("sk-secret"));
        assert!(!json.contains("api_key"));
        assert!(!json.contains("allow_self_signed_tls"));
        let back: ImageGenSettings = serde_json::from_str(&json).unwrap();
        assert!(back.api_key.is_empty());
    }

    #[test]
    fn target_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&ImageGenTarget::DirectUrl).unwrap(),
            "\"direct_url\""
        );
        assert_eq!(
            serde_json::to_string(&ImageGenTarget::RemoteSsh).unwrap(),
            "\"remote_ssh\""
        );
        assert_eq!(
            serde_json::from_str::<ImageGenTarget>("\"local_cli\"").unwrap(),
            ImageGenTarget::LocalCli
        );
        assert_eq!(
            serde_json::from_str::<ImageGenTarget>("\"auto\"").unwrap(),
            ImageGenTarget::Auto
        );
    }

    #[test]
    fn partial_json_keeps_other_defaults() {
        let s: ImageGenSettings =
            serde_json::from_str(r#"{"target":"direct_url","base_url":"mini:8080"}"#).unwrap();
        assert_eq!(s.target, ImageGenTarget::DirectUrl);
        assert_eq!(s.base_url, "mini:8080");
        assert_eq!(s.model, DEFAULT_IMAGE_MODEL);
        assert!(s.auto_pause_llm);
    }

    #[test]
    fn size_parsing() {
        assert_eq!(parse_size("1024x768"), Some((1024, 768)));
        assert_eq!(parse_size(" 512 X 512 "), Some((512, 512)));
        assert_eq!(parse_size("768×1024"), Some((768, 1024)));
        assert_eq!(parse_size("0x512"), None);
        assert_eq!(parse_size("big"), None);
        assert_eq!(parse_size("1024"), None);
    }

    #[test]
    fn effective_values_fall_back() {
        let s = ImageGenSettings {
            model: "  ".into(),
            default_size: "huge".into(),
            default_steps: 0,
            ..Default::default()
        };
        assert_eq!(s.effective_model(), DEFAULT_IMAGE_MODEL);
        assert_eq!(s.effective_size(), DEFAULT_IMAGE_SIZE);
        assert_eq!(s.effective_steps(), DEFAULT_IMAGE_STEPS);
        let s = ImageGenSettings {
            default_steps: 500,
            ..Default::default()
        };
        assert_eq!(s.effective_steps(), IMAGE_STEPS_MAX);
    }

    #[test]
    fn host_extraction() {
        assert_eq!(url_host("http://100.121.160.28:8080/v1"), "100.121.160.28");
        assert_eq!(url_host("https://API.openai.com/v1"), "api.openai.com");
        assert_eq!(url_host("manus-mac-mini:8080"), "manus-mac-mini");
        assert_eq!(url_host("http://[::1]:8080/v1"), "::1");
        assert_eq!(url_host("http://user@host.local/v1"), "host.local");
    }

    #[test]
    fn private_endpoints() {
        for url in [
            "http://100.121.160.28:8080/v1",
            "http://127.0.0.1:8080/v1",
            "http://localhost:8080",
            "http://192.168.1.10:8080/v1",
            "http://10.0.0.2/v1",
            "http://manus-mac-mini:8080/v1",
            "https://mini.tail1234.ts.net/v1",
            "http://studio.local:8080/v1",
            "http://[::1]:8080/v1",
        ] {
            assert!(is_private_endpoint(url), "{url}");
        }
        for url in [
            "https://api.openai.com/v1",
            "https://8.8.8.8/v1",
            "https://example.com/v1",
            "",
        ] {
            assert!(!is_private_endpoint(url), "{url}");
        }
    }

    #[test]
    fn self_signed_follows_override_then_host() {
        let mut s = ImageGenSettings::default();
        assert!(s.allows_self_signed_tls_for("https://100.121.160.28:8080/v1"));
        assert!(!s.allows_self_signed_tls_for("https://api.openai.com/v1"));
        s.allow_self_signed_tls = Some(false);
        assert!(!s.allows_self_signed_tls_for("https://100.121.160.28:8080/v1"));
        s.allow_self_signed_tls = Some(true);
        assert!(s.allows_self_signed_tls_for("https://api.openai.com/v1"));
    }
}
