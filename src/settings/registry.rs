//! Every setting as one flat key, for oxi's assistant (`settings_list`, `settings_set`).
//!
//! The keys come from what [`AppSettings`] writes to `settings.json`, so a new setting shows up
//! here without being listed anywhere: `theme_id`, `editor.font_size`,
//! `providers.codexacp.model_id`, `tools_enabled.web_search`, `mcp_servers.<name>.enabled`.
//! Types and the values an option takes are read off serde too: a probe value that is no
//! variant makes serde name the variants. A few tables add what serde can't tell: a
//! description, whether a key is part of this device's look and feel ([`is_app_key`]), which
//! changes need the user's explicit OK ([`needs_confirm`]), and what stays out ([`HIDDEN`]).
//!
//! Secrets (API keys, tokens, connector credentials) are never serialized, so they never show
//! up; keys whose name looks like a secret are dropped as well, in case one ever is.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::{Map, Value};

use super::{ALL_TOOL_NAMES, AppSettings};

/// What a setting holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Integer,
    Number,
    Text,
    /// One of [`Setting::allowed`].
    Choice,
    List,
    Map,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Bool => "true/false",
            Kind::Integer => "integer",
            Kind::Number => "number",
            Kind::Text => "text",
            Kind::Choice => "choice",
            Kind::List => "list",
            Kind::Map => "object",
        }
    }
}

/// Where a key sits in the serialized settings.
#[derive(Clone, Debug, PartialEq)]
enum Seg {
    Key(String),
    Index(usize),
}

#[derive(Clone, Debug)]
pub struct Setting {
    pub key: String,
    path: Vec<Seg>,
    pub value: Value,
    pub kind: Kind,
    /// Accepts `null` (unset / default).
    pub optional: bool,
    pub allowed: Vec<String>,
}

impl Setting {
    pub fn about(&self) -> Option<&'static str> {
        ABOUT
            .iter()
            .find(|(pattern, _)| matches(pattern, &self.key))
            .map(|(_, about)| *about)
    }

    /// One line for the assistant: key, value, what it takes, and its notes.
    pub fn line(&self) -> String {
        let mut line = format!("{} = {}", self.key, show(&self.value));
        let takes = match self.kind {
            Kind::Choice => {
                let mut allowed = self.allowed.join("|");
                if self.optional {
                    allowed.push_str("|null");
                }
                format!("one of {allowed}")
            }
            kind if self.optional => format!("{} or null", kind.label()),
            kind => kind.label().to_string(),
        };
        line.push_str(&format!(" ({takes})"));
        if let Some(about) = self.about() {
            line.push_str(" — ");
            line.push_str(about);
        }
        if is_app_key(&self.key) {
            line.push_str(" [device]");
        }
        if guard(&self.key).is_some() {
            line.push_str(" [asks first]");
        }
        line
    }
}

/// Keys left out, with why. `*` stands for one segment.
pub const HIDDEN: &[(&str, &str)] = &[
    (
        "workspaces",
        "the project list: create_project adds projects",
    ),
    ("pinned_projects", "sidebar order"),
    (
        "last_active_workspace_root_path",
        "what the app last showed",
    ),
    ("last_active_session_file", "what the app last showed"),
    (
        "acp_workspace_preferences",
        "per-project agent: use model_set",
    ),
    (
        "worktree_setup_scripts",
        "shell scripts run in new work trees: edit them in Settings",
    ),
    ("sidebar_width", "window layout"),
    ("right_sidebar_open", "window layout"),
    ("right_sidebar_width", "window layout"),
    ("right_sidebar_tab", "window layout"),
    ("right_sidebar_assistant_tab", "window layout"),
    ("layout_v1_migrated", "window layout"),
    ("assistant_cron_retiring", "assistant hub internals"),
    ("assistant_primary_probe", "assistant hub internals"),
    (
        "assistant_cron_secondary",
        "requires checking the primary TCP endpoint in Settings",
    ),
    (
        "providers.*.location",
        "remote compute over SSH: set up in Settings",
    ),
    ("require_approval", "legacy"),
    ("providers.*.provider", "provider identity is fixed"),
    (
        "providers.*.acp_command",
        "commands can contain credentials",
    ),
    ("providers.*.base_url", "URLs can contain credentials"),
    (
        "providers.*.openrouter_http_referer",
        "URLs can contain credentials",
    ),
    ("image_gen.base_url", "URLs can contain credentials"),
    ("searxng_url", "URLs can contain credentials"),
];

/// What a setting is for, where its name doesn't say. First match wins.
const ABOUT: &[(&str, &str)] = &[
    (
        "active_provider",
        "provider new chats use (model_set is easier)",
    ),
    ("theme_id", "color theme"),
    ("ui_density", "text and UI size"),
    ("tool_detail", "how much tool output chats show"),
    (
        "ui_font",
        "interface font: default, bundled:<id> or system:<family>",
    ),
    (
        "mono_font",
        "code font: default, bundled:<id> or system:<family>",
    ),
    (
        "chat_column_max_width",
        "max width of the chat column, in points",
    ),
    (
        "notify_in_background",
        "notify when a reply finishes while oxi is in the background",
    ),
    (
        "keep_awake_while_working",
        "keep the computer awake while an agent works",
    ),
    (
        "steer_follow_ups",
        "a message sent during a reply goes into the running turn",
    ),
    ("auto_title_chats", "name chats after their first reply"),
    (
        "favorite_models",
        "starred models, as <provider slug>/<model id>",
    ),
    ("disabled_providers", "providers hidden from the pickers"),
    ("system_prompt", "system prompt of oxi's own agent"),
    (
        "include_agents_md",
        "add the project's AGENTS.md to the prompt",
    ),
    (
        "include_oxi_rules",
        "add .oxi/rules and .cursor/rules to the prompt",
    ),
    ("tools_enabled.*", "built-in tool of oxi's own agent"),
    ("require_write_edit_approval", "ask before file changes"),
    ("require_bash_approval", "ask before shell commands"),
    (
        "bash_allowlist",
        "shell command prefixes that run without asking",
    ),
    (
        "workspace_tool_allowlist",
        "tools that run without asking, by project folder",
    ),
    (
        "oxi_tool_confirmation.*",
        "this oxi tool asks before it runs",
    ),
    (
        "acp_idle_minutes",
        "stop an idle coding agent after this many minutes (0 never)",
    ),
    (
        "acp_max_live_agents",
        "most coding agents kept running at once (0 no limit)",
    ),
    ("max_tool_rounds", "max tool rounds per reply (0 unlimited)"),
    ("bash_timeout_cap_secs", "longest a shell command may run"),
    (
        "context_window_default",
        "context window when a model's is unknown",
    ),
    (
        "commit_msg_provider",
        "provider that writes commit messages (null: the active one)",
    ),
    (
        "commit_msg_model_id",
        "model that writes commit messages (empty: the provider's)",
    ),
    ("web_search_backend", "engine behind web_search"),
    ("searxng_url", "SearXNG instance for web_search"),
    ("browser_backend", "engine of the built-in browser"),
    (
        "browser_auto_open",
        "bring agents' pages to the front while the view is split",
    ),
    (
        "browser_binary_path",
        "Chromium binary for the built-in browser",
    ),
    ("sidebar_sort", "order of projects and chats in the sidebar"),
    (
        "sidebar_focus_active_project",
        "fold the previous project when switching",
    ),
    ("computer_use", "let agents control the desktop"),
    (
        "assistant_vault_access",
        "let the assistant use the password vault connector",
    ),
    (
        "assistant_tasks_auto_approve",
        "work the assistant starts in projects runs without approval prompts",
    ),
    (
        "primary_assistant_host",
        "server that hosts the assistant (null: this one)",
    ),
    ("assistant_hosts", "assistant hub servers, primary first"),
    (
        "assistant_manual_failover",
        "only fail over to another hub when told to",
    ),
    (
        "activity_log_enabled",
        "record raw provider traffic for the Activity window",
    ),
    ("auto_update", "install new oxi releases in the background"),
    (
        "git_use_system_cli",
        "use the installed git and its credentials for fetch/push",
    ),
    (
        "git_executable",
        "git binary when git_use_system_cli is on (empty: auto)",
    ),
    (
        "providers.*.model_id",
        "model this provider uses by default",
    ),
    (
        "providers.*.effort",
        "reasoning effort (low, medium, high, ...)",
    ),
    (
        "providers.*.allow_all_permissions",
        "this agent runs every tool without asking",
    ),
    ("providers.*.context_window", "context window override"),
    ("mcp_servers.*.enabled", "connector is on"),
    ("mcp_servers.*.timeout_secs", "connector call timeout"),
    ("dictation.*", "voice dictation"),
    ("editor.*", "text editor"),
    ("router.*", "Router: picks a provider and model per turn"),
    ("orchestrator.*", "Orchestrator: lead agent and workers"),
    ("image_gen.*", "image generation"),
    ("local_hf.*", "local llama-server runtime"),
];

/// This device's look and behaviour. When the user's assistant runs on another server, the
/// desktop app takes these from it too (see `settings_changed`), since the user meant the app
/// they are looking at.
const APP_KEYS: &[&str] = &[
    "theme_id",
    "ui_density",
    "tool_detail",
    "ui_font",
    "mono_font",
    "chat_column_max_width",
    "sidebar_sort",
    "sidebar_focus_active_project",
    "notify_in_background",
    "keep_awake_while_working",
    "steer_follow_ups",
    "auto_title_chats",
    "browser_auto_open",
    "editor.*",
    "dictation.*",
    "active_provider",
    "favorite_models",
    "disabled_providers",
    "providers.*.model_id",
    "providers.*.effort",
    "primary_assistant_host",
    "assistant_hosts",
    "assistant_manual_failover",
];

/// Changes that need `confirm: true`, the user's explicit OK. `Some(safe)`: only a change away
/// from `safe` asks (turning approvals back on never does); `None`: any change asks.
const GUARDED: &[(&str, Option<bool>)] = &[
    ("require_write_edit_approval", Some(true)),
    ("require_bash_approval", Some(true)),
    ("oxi_tool_confirmation.*", Some(true)),
    ("providers.*.allow_all_permissions", Some(false)),
    ("providers.*.allow_self_signed_tls", Some(false)),
    ("image_gen.allow_self_signed_tls", Some(false)),
    ("computer_use", Some(false)),
    ("activity_log_enabled", Some(false)),
    ("mcp_servers.*.enabled", Some(false)),
    ("tools_enabled.*", Some(false)),
    ("include_agents_md", Some(true)),
    ("include_oxi_rules", Some(true)),
    ("git_use_system_cli", Some(false)),
    ("commit_msg_system_prompt", None),
    ("assistant_vault_access", Some(false)),
    ("assistant_tasks_auto_approve", Some(false)),
    ("auto_update", Some(true)),
    ("bash_allowlist", None),
    ("workspace_tool_allowlist", None),
    ("system_prompt", None),
    ("git_executable", None),
    ("browser_binary_path", None),
    ("image_gen.cli_binary", None),
    ("image_gen.ssh.*", None),
    ("primary_assistant_host", None),
    ("assistant_hosts", None),
    ("assistant_manual_failover", None),
];

/// Maps the walk keeps whole: their keys are folder paths.
const LEAF_MAPS: &[&str] = &["workspace_tool_allowlist"];

/// Fields of a connector the assistant may change; the rest (command, URL...) decide what runs.
const MCP_FIELDS: &[&str] = &["enabled", "timeout_secs"];

/// Most numbers have no bounds serde knows about.
const BOUNDS: &[(&str, f64, f64)] = &[
    (
        "editor.font_size",
        super::EDITOR_FONT_SIZE_MIN as f64,
        super::EDITOR_FONT_SIZE_MAX as f64,
    ),
    (
        "chat_column_max_width",
        crate::theme::CHAT_COLUMN_WIDTH_MIN as f64,
        crate::theme::CHAT_COLUMN_WIDTH_MAX as f64,
    ),
    ("bash_timeout_cap_secs", 5.0, 3600.0),
    ("router.reserve_pct", 0.0, 100.0),
    ("router.monthly_budget_usd", 0.0, f64::MAX),
];

/// `pattern` with `*` for one dot-separated segment.
fn matches(pattern: &str, key: &str) -> bool {
    let mut p = pattern.split('.');
    let mut k = key.split('.');
    loop {
        match (p.next(), k.next()) {
            (None, None) => return true,
            (Some("*"), Some(_)) => {}
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
    }
}

fn any_match(patterns: impl IntoIterator<Item = &'static str>, key: &str) -> bool {
    patterns.into_iter().any(|p| matches(p, key))
}

pub fn is_app_key(key: &str) -> bool {
    any_match(APP_KEYS.iter().copied(), key)
}

fn is_hidden(key: &str) -> bool {
    any_match(HIDDEN.iter().map(|(p, _)| *p), key)
}

fn guard(key: &str) -> Option<Option<bool>> {
    GUARDED
        .iter()
        .find(|(p, _)| matches(p, key))
        .map(|(_, safe)| *safe)
}

/// Whether changing `key` from `old` to `new` needs the user's explicit OK.
pub fn needs_confirm(key: &str, old: &Value, new: &Value) -> bool {
    match guard(key) {
        None => false,
        _ if old == new => false,
        Some(None) => true,
        Some(Some(safe)) => new != &Value::Bool(safe),
    }
}

fn looks_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "api_key" | "apikey" | "token" | "env" | "headers" | "password"
    ) || name.ends_with("_token")
        || name.ends_with("_key") && name != "catalog_key"
        || name.contains("secret")
        || name.contains("password")
}

/// Fields serde leaves out while they are empty, so they are listed all the same.
fn fill_absent(value: &mut Value) {
    let Some(root) = value.as_object_mut() else {
        return;
    };
    for (key, empty) in [
        ("favorite_models", Value::Array(vec![])),
        ("assistant_hosts", Value::Array(vec![])),
        ("primary_assistant_host", Value::Null),
    ] {
        root.entry(key).or_insert(empty);
    }
    if let Some(providers) = root.get_mut("providers").and_then(Value::as_object_mut) {
        for provider in providers.values_mut().filter_map(Value::as_object_mut) {
            provider
                .entry("allow_self_signed_tls")
                .or_insert(Value::Null);
        }
    }
    if let Some(image) = root.get_mut("image_gen").and_then(Value::as_object_mut) {
        image.entry("allow_self_signed_tls").or_insert(Value::Null);
    }
}

fn serialized(settings: &AppSettings) -> Value {
    let mut value = serde_json::to_value(settings).unwrap_or(Value::Null);
    fill_absent(&mut value);
    value
}

fn walk(key: String, path: Vec<Seg>, value: &Value, out: &mut Vec<(String, Vec<Seg>, Value)>) {
    if !key.is_empty() && (is_hidden(&key) || key.rsplit('.').next().is_some_and(looks_secret)) {
        return;
    }
    let child = |name: &str| {
        if key.is_empty() {
            name.to_string()
        } else {
            format!("{key}.{name}")
        }
    };
    match value {
        Value::Object(map)
            if map.is_empty() && matches!(key.as_str(), "providers" | "oxi_tool_confirmation") => {}
        Value::Object(map) if !map.is_empty() && !LEAF_MAPS.contains(&key.as_str()) => {
            for (name, value) in map {
                let mut path = path.clone();
                path.push(Seg::Key(name.clone()));
                walk(child(name), path, value, out);
            }
        }
        Value::Array(items) if key == "tools_enabled" => {
            for (i, name) in ALL_TOOL_NAMES.iter().enumerate() {
                if let Some(flag) = items.get(i) {
                    let mut path = path.clone();
                    path.push(Seg::Index(i));
                    out.push((child(name), path, flag.clone()));
                }
            }
        }
        Value::Array(items) if key == "mcp_servers" => {
            for (i, server) in items.iter().enumerate() {
                let Some(name) = server["name"].as_str().filter(|n| !n.contains('.')) else {
                    continue;
                };
                for field in MCP_FIELDS {
                    let mut path = path.clone();
                    path.extend([Seg::Index(i), Seg::Key(field.to_string())]);
                    let value = server.get(*field).cloned().unwrap_or(Value::Null);
                    out.push((format!("{}.{field}", child(name)), path, value));
                }
            }
        }
        _ => out.push((key, path, value.clone())),
    }
}

fn get_at<'a>(value: &'a Value, path: &[Seg]) -> Option<&'a Value> {
    path.iter().try_fold(value, |v, seg| match seg {
        Seg::Key(k) => v.get(k),
        Seg::Index(i) => v.get(i),
    })
}

fn set_at(value: &mut Value, path: &[Seg], new: Value) -> Result<(), String> {
    let mut at = value;
    for seg in path {
        at = match seg {
            Seg::Key(k) => at
                .as_object_mut()
                .ok_or("settings changed shape")?
                .entry(k.clone())
                .or_insert(Value::Null),
            Seg::Index(i) => at
                .as_array_mut()
                .and_then(|a| a.get_mut(*i))
                .ok_or("settings changed shape")?,
        };
    }
    *at = new;
    Ok(())
}

const PROBE: &str = "\u{1}probe";

/// The key with per-entry segments (provider slugs, connector names) folded, so one probe
/// covers every provider.
fn pattern_of(key: &str) -> String {
    let mut segs: Vec<&str> = key.split('.').collect();
    match segs.as_slice() {
        ["providers" | "mcp_servers", _, ..] => segs[1] = "*",
        ["router", "providers", _, ..] => segs[2] = "*",
        _ => {}
    }
    segs.join(".")
}

/// Kind, whether `null` was accepted, and the variants, from what serde says of a probe value.
fn probe(base: &Value, path: &[Seg]) -> (Kind, Vec<String>) {
    let mut value = base.clone();
    if set_at(&mut value, path, Value::String(PROBE.into())).is_err() {
        return (Kind::Text, vec![]);
    }
    let Err(e) = serde_json::from_value::<AppSettings>(value) else {
        return (Kind::Text, vec![]);
    };
    let e = e.to_string();
    if e.contains("unknown variant") {
        let expected = e.split_once("expected").map_or("", |(_, rest)| rest);
        let allowed = expected
            .split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect();
        return (Kind::Choice, allowed);
    }
    let kind = if e.contains("expected a boolean") {
        Kind::Bool
    } else if e.contains("expected f32") || e.contains("expected f64") {
        Kind::Number
    } else if e.contains("expected u") || e.contains("expected i") {
        Kind::Integer
    } else if e.contains("expected a sequence") {
        Kind::List
    } else if e.contains("expected struct") || e.contains("expected a map") {
        Kind::Map
    } else {
        Kind::Text
    };
    (kind, vec![])
}

fn classify(base: &Value, key: &str, path: &[Seg], value: &Value) -> (Kind, bool, Vec<String>) {
    let (kind, allowed) = match value {
        Value::Bool(_) => (Kind::Bool, vec![]),
        Value::Number(n) if n.is_f64() => (Kind::Number, vec![]),
        Value::Number(_) => (Kind::Integer, vec![]),
        Value::Array(_) => (Kind::List, vec![]),
        Value::Object(_) => (Kind::Map, vec![]),
        Value::String(_) | Value::Null => {
            type ProbeCache = HashMap<(String, bool), (Kind, Vec<String>)>;
            static CACHE: OnceLock<Mutex<ProbeCache>> = OnceLock::new();
            let cache_key = (pattern_of(key), value.is_null());
            let cache = CACHE.get_or_init(Default::default);
            let hit = cache.lock().ok().and_then(|c| c.get(&cache_key).cloned());
            hit.unwrap_or_else(|| {
                let found = probe(base, path);
                if let Ok(mut c) = cache.lock() {
                    c.insert(cache_key, found.clone());
                }
                found
            })
        }
    };
    if key == "theme_id" {
        let themes = crate::theme::available_themes();
        return (
            Kind::Choice,
            false,
            themes.into_iter().map(|t| t.id).collect(),
        );
    }
    (kind, value.is_null(), allowed)
}

/// Every setting the assistant can see, by key.
pub fn list(settings: &AppSettings) -> Vec<Setting> {
    let base = serialized(settings);
    let mut raw = Vec::new();
    walk(String::new(), Vec::new(), &base, &mut raw);
    raw.into_iter()
        .map(|(key, path, value)| {
            let (kind, optional, allowed) = classify(&base, &key, &path, &value);
            Setting {
                key,
                path,
                value,
                kind,
                optional,
                allowed,
            }
        })
        .collect()
}

fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '-' | '_' | ' '))
        .flat_map(char::to_lowercase)
        .collect()
}

fn unknown_key(settings: &[Setting], key: &str) -> String {
    let words: Vec<String> = key
        .split(['.', '_', ' '])
        .filter(|w| w.len() > 2)
        .map(str::to_ascii_lowercase)
        .collect();
    let close: Vec<&str> = settings
        .iter()
        .filter(|s| words.iter().any(|w| s.key.contains(w.as_str())))
        .map(|s| s.key.as_str())
        .take(8)
        .collect();
    let hidden = HIDDEN
        .iter()
        .find(|(p, _)| matches(p, key) || key.starts_with(&format!("{p}.")));
    match (hidden, close.is_empty()) {
        (Some((_, why)), _) => format!("`{key}` can't be changed here ({why})."),
        (None, true) => format!("No setting `{key}`. settings_list shows them."),
        (None, false) => format!("No setting `{key}`. Close: {}.", close.join(", ")),
    }
}

fn find<'a>(settings: &'a [Setting], key: &str) -> Result<&'a Setting, String> {
    let key = key.trim();
    settings
        .iter()
        .find(|s| s.key == key)
        .or_else(|| settings.iter().find(|s| s.key.eq_ignore_ascii_case(key)))
        .ok_or_else(|| unknown_key(settings, key))
}

fn word_bool(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" | "enabled" | "enable" => Some(true),
        "false" | "off" | "no" | "0" | "disabled" | "disable" => Some(false),
        _ => None,
    }
}

/// `raw` as the JSON the setting takes: `"on"` for a switch, `"12"` for a number, a provider
/// name for its slug, a theme's name for its id.
fn coerce(setting: &Setting, raw: &Value) -> Result<Value, String> {
    let key = &setting.key;
    let wrong = || {
        format!(
            "`{key}` takes {}, not {}.",
            match setting.kind {
                Kind::Choice => format!("one of {}", setting.allowed.join(", ")),
                kind => kind.label().to_string(),
            },
            show(raw)
        )
    };
    if raw.is_null() {
        return Ok(Value::Null);
    }
    let text = raw.as_str().map(str::trim);
    let value = match setting.kind {
        Kind::Bool => match raw {
            Value::Bool(_) => raw.clone(),
            _ => Value::Bool(text.and_then(word_bool).ok_or_else(wrong)?),
        },
        Kind::Integer => {
            let n = match raw {
                Value::Number(n) => n.as_f64(),
                _ => text.and_then(|t| t.parse::<f64>().ok()),
            }
            .filter(|n| n.fract() == 0.0)
            .ok_or_else(wrong)?;
            if n < 0.0 {
                Value::from(n as i64)
            } else {
                Value::from(n as u64)
            }
        }
        Kind::Number => {
            let n = match raw {
                Value::Number(n) => n.as_f64(),
                _ => text.and_then(|t| t.parse::<f64>().ok()),
            }
            .ok_or_else(wrong)?;
            serde_json::Number::from_f64(n)
                .map(Value::Number)
                .ok_or_else(wrong)?
        }
        Kind::Choice => {
            let text = text.ok_or_else(wrong)?;
            if setting.optional && matches!(text, "" | "none" | "default") {
                return Ok(Value::Null);
            }
            let wanted = fold(text);
            let by_name = if key == "theme_id" {
                crate::theme::available_themes()
                    .into_iter()
                    .find(|t| fold(&t.name) == wanted)
                    .map(|t| t.id)
            } else {
                crate::delegation::parse_provider(text).map(|k| k.slug().to_string())
            };
            setting
                .allowed
                .iter()
                .find(|a| fold(a) == wanted)
                .cloned()
                .or(by_name.filter(|id| setting.allowed.contains(id)))
                .map(Value::String)
                .ok_or_else(wrong)?
        }
        Kind::Text => match raw {
            Value::String(_) => raw.clone(),
            Value::Number(_) | Value::Bool(_) => Value::String(raw.to_string()),
            _ => return Err(wrong()),
        },
        Kind::List => match raw {
            Value::Array(_) => raw.clone(),
            Value::String(s) => Value::Array(
                s.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| Value::String(s.into()))
                    .collect(),
            ),
            _ => return Err(wrong()),
        },
        Kind::Map => match raw {
            Value::Object(_) => raw.clone(),
            _ => return Err(wrong()),
        },
    };
    if let (Some((_, min, max)), Some(n)) = (
        BOUNDS.iter().find(|(p, _, _)| matches(p, key)),
        value.as_f64(),
    ) && !(*min..=*max).contains(&n)
    {
        return Err(format!("`{key}` must be between {min} and {max}."));
    }
    Ok(value)
}

/// One change made: the key, and its value before and after.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub key: String,
    pub before: Value,
    pub after: Value,
}

impl Change {
    pub fn line(&self) -> String {
        format!(
            "{}: {} → {}",
            self.key,
            show(&self.before),
            show(&self.after)
        )
    }
}

#[derive(Debug)]
pub struct Applied {
    pub settings: AppSettings,
    pub changes: Vec<Change>,
    pub patch: Value,
}

/// `current` with each `(key, value)` set, checked against what the key takes. Fails without
/// changing anything when a value doesn't fit, or a change needs the user's OK and
/// `confirmed` is false.
pub fn apply(
    current: &AppSettings,
    changes: &[(String, Value)],
    confirmed: bool,
) -> Result<Applied, String> {
    if changes.is_empty() {
        return Err("Nothing to change: give key and value, or changes.".into());
    }
    let listed = list(current);
    let mut value = serialized(current);
    let mut asks = Vec::new();
    let mut keys = Vec::new();
    for (key, raw) in changes {
        let setting = find(&listed, key)?;
        let new = coerce(setting, raw)?;
        // Each on its own first, so an error names its key.
        let mut alone = value.clone();
        set_at(&mut alone, &setting.path, new.clone())?;
        if let Err(e) = serde_json::from_value::<AppSettings>(alone) {
            return Err(format!("`{}` can't be {}: {e}", setting.key, show(&new)));
        }
        if needs_confirm(&setting.key, &setting.value, &new) {
            asks.push(setting.key.clone());
        }
        set_at(&mut value, &setting.path, new)?;
        keys.push(setting);
    }
    if !asks.is_empty() && !confirmed {
        return Err(format!(
            "Not changed: {} affects safety or what runs on this computer. Tell the user in one \
             sentence what would change, and call again with confirm: true once they agree. If \
             they already asked for exactly this change, call again with it now.",
            asks.join(", ")
        ));
    }
    // A nonempty ordered host list takes precedence over the legacy primary field.
    let edited = |key: &str| keys.iter().any(|s| s.key == key);
    if edited("assistant_hosts") {
        if edited("primary_assistant_host") {
            return Err(
                "Set assistant_hosts in primary-first order or primary_assistant_host alone."
                    .into(),
            );
        }
        value["primary_assistant_host"] = Value::Null;
    } else if edited("primary_assistant_host") {
        let primary = value["primary_assistant_host"]
            .as_str()
            .unwrap_or("")
            .trim();
        let primary = if primary.is_empty() || primary.eq_ignore_ascii_case("local") {
            "local"
        } else {
            primary
        };
        let mut hosts = current.assistant_hosts.clone();
        hosts.retain(|host| host != primary);
        if primary != "local" || !hosts.is_empty() {
            hosts.insert(0, primary.to_string());
        }
        value["assistant_hosts"] = Value::from(hosts);
    }
    let next = from_value_keeping(current, value)?;
    if next.assistant_hosts != current.assistant_hosts
        && next.assistant_hosts.iter().any(|h| {
            h.starts_with('-')
                || h.chars()
                    .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\'))
        })
    {
        return Err("Use server names from oxi's server list, or local.".into());
    }
    let after = serialized(&next);
    let mut patch = super::patch::json_diff(&serialized(current), &after);
    // The host can already have the requested theme/model while a connected desktop
    // has another. Include explicit device choices even when unchanged on the host.
    for setting in &keys {
        if is_app_key(&setting.key) && guard(&setting.key).is_none() {
            let mut slot = &mut patch;
            for segment in setting.key.split('.') {
                slot = &mut slot[segment];
            }
            *slot = get_at(&after, &setting.path)
                .cloned()
                .unwrap_or(Value::Null);
        }
    }
    let changes = keys
        .into_iter()
        .map(|s| Change {
            key: s.key.clone(),
            before: s.value.clone(),
            after: get_at(&after, &s.path).cloned().unwrap_or(Value::Null),
        })
        .filter(|c| c.before != c.after)
        .collect();
    Ok(Applied {
        settings: next,
        changes,
        patch,
    })
}

/// Settings from `value`, with what never travels as JSON (secrets, unreadable parts) taken
/// from `current`.
fn from_value_keeping(current: &AppSettings, value: Value) -> Result<AppSettings, String> {
    let mut next: AppSettings =
        serde_json::from_value(value).map_err(|e| format!("Invalid settings: {e}"))?;
    next.unreadable = current.unreadable.clone();
    super::patch::carry_secrets(current, &mut next);
    // A settings edit must not prune a temporarily unavailable project or font.
    next.normalize_remote();
    // Match the hub UI. A changed roster invalidates the secondary's probe, and
    // the previous scheduler must acknowledge retirement before another can run.
    if next.assistant_hosts != current.assistant_hosts {
        next.assistant_cron_secondary = None;
        if next.assistant_cron_retiring.is_none() {
            next.assistant_cron_retiring
                .clone_from(&current.assistant_cron_secondary);
        }
    }
    Ok(next)
}

/// `settings` with an RFC 7396 merge `patch` applied (what `settings_changed` carries).
pub fn merge_patch(settings: &AppSettings, patch: &Value) -> Result<AppSettings, String> {
    let mut value = serde_json::to_value(settings).map_err(|e| e.to_string())?;
    super::patch::merge(&mut value, patch);
    from_value_keeping(settings, value)
}

/// The part of `patch` that is this device's look and behaviour ([`is_app_key`]).
pub fn app_patch(patch: &Value) -> Value {
    fn keep(prefix: &str, patch: &Map<String, Value>) -> Map<String, Value> {
        let mut out = Map::new();
        for (name, value) in patch {
            let key = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}.{name}")
            };
            if is_app_key(&key) {
                out.insert(name.clone(), value.clone());
            } else if let Value::Object(inner) = value {
                let inner = keep(&key, inner);
                if !inner.is_empty() {
                    out.insert(name.clone(), Value::Object(inner));
                }
            }
        }
        out
    }
    match patch {
        Value::Object(map) => Value::Object(keep("", map)),
        _ => Value::Object(Map::new()),
    }
}

/// Short JSON for a value; long text is cut.
fn show(value: &Value) -> String {
    match value {
        Value::String(s) if s.chars().count() > 80 => {
            let cut: String = s.chars().take(60).collect();
            format!(
                "\"{}…\" ({} chars)",
                cut.replace('\n', " "),
                s.chars().count()
            )
        }
        _ => value.to_string(),
    }
}

/// Groups shown as one line unless asked for: they are long.
const FOLDED: &[(&str, &str)] = &[
    (
        "providers",
        "per-provider settings (model_id, effort, context_window, ...)",
    ),
    ("router.providers", "Router preferences per provider"),
    (
        "tools_enabled",
        "built-in tools of oxi's own agent, one switch each",
    ),
    (
        "oxi_tool_confirmation",
        "which oxi tools ask before they run",
    ),
];

/// `settings_list`: every setting matching all words of `query`, or an overview.
pub fn listing(settings: &AppSettings, query: Option<&str>) -> String {
    const MAX_LINES: usize = 150;
    let all = list(settings);
    let words: Vec<String> = query
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let mut out = String::new();
    let mut shown = 0;
    let mut more = 0;
    if words.is_empty() {
        let mut folded_seen = Vec::new();
        for s in &all {
            if let Some((group, about)) = FOLDED
                .iter()
                .find(|(g, _)| s.key.starts_with(&format!("{g}.")))
            {
                if !folded_seen.contains(group) {
                    folded_seen.push(*group);
                    out.push_str(&format!(
                        "{group}.* — {about}: settings_list query \"{group}\" to see them\n"
                    ));
                }
                continue;
            }
            out.push_str(&s.line());
            out.push('\n');
        }
    } else {
        for s in &all {
            let hay = format!("{} {}", s.key, s.about().unwrap_or_default()).to_lowercase();
            if words.iter().all(|w| hay.contains(w.as_str())) {
                if shown < MAX_LINES {
                    out.push_str(&s.line());
                    out.push('\n');
                    shown += 1;
                } else {
                    more += 1;
                }
            }
        }
        if shown == 0 {
            out.push_str("No setting matches. Try fewer or other words, or no query.\n");
        }
        if more > 0 {
            out.push_str(&format!("…and {more} more: narrow the query.\n"));
        }
    }
    out.push_str(
        "\n[device]: this device's look and behaviour, also applied by the user's desktop app \
         when you run on another server. [asks first]: needs confirm: true after the user \
         agrees. Secrets (API keys, tokens) are never shown or set here. Not here: projects \
         (create_project), per-project and per-chat agents (model_set), window layout, \
         work-tree setup scripts, connector commands and credentials, remote SSH compute.",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings() -> AppSettings {
        let mut s = AppSettings::default();
        s.normalize();
        s
    }

    fn get(settings: &AppSettings, key: &str) -> Setting {
        list(settings)
            .into_iter()
            .find(|s| s.key == key)
            .unwrap_or_else(|| panic!("no {key}"))
    }

    fn set(settings: &AppSettings, key: &str, value: Value) -> Result<Applied, String> {
        apply(settings, &[(key.to_string(), value)], false)
    }

    #[test]
    fn keys_come_from_the_settings_themselves() {
        let s = settings();
        let keys: Vec<String> = list(&s).into_iter().map(|s| s.key).collect();
        for key in [
            "theme_id",
            "ui_density",
            "editor.font_size",
            "editor.word_wrap",
            "dictation.enabled",
            "providers.codexacp.model_id",
            "providers.claudecodeacp.effort",
            "providers.openai.allow_self_signed_tls",
            "tools_enabled.web_search",
            "oxi_tool_confirmation.start_work",
            "favorite_models",
            "primary_assistant_host",
            "router.use_jev",
            "image_gen.enabled",
        ] {
            assert!(keys.iter().any(|k| k == key), "{key} missing");
        }
        for key in &keys {
            assert!(!is_hidden(key), "{key} should be hidden");
        }
        for hidden in ["workspaces", "sidebar_width", "acp_workspace_preferences"] {
            assert!(!keys.iter().any(|k| k == hidden || k.starts_with(hidden)));
        }
    }

    #[test]
    fn kinds_and_choices_are_read_off_serde() {
        let s = settings();
        let density = get(&s, "ui_density");
        assert_eq!(density.kind, Kind::Choice);
        assert!(density.allowed.len() >= 2, "{:?}", density.allowed);
        assert!(
            density
                .allowed
                .contains(&density.value.as_str().unwrap().to_string())
        );
        assert_eq!(get(&s, "active_provider").kind, Kind::Choice);
        assert!(
            get(&s, "active_provider")
                .allowed
                .contains(&"codexacp".to_string())
        );
        let commit = get(&s, "commit_msg_provider");
        assert_eq!((commit.kind, commit.optional), (Kind::Choice, true));
        assert_eq!(get(&s, "editor.font_size").kind, Kind::Number);
        assert_eq!(get(&s, "acp_idle_minutes").kind, Kind::Integer);
        assert_eq!(get(&s, "editor.word_wrap").kind, Kind::Bool);
        assert_eq!(get(&s, "providers.codexacp.model_id").kind, Kind::Text);
        let host = get(&s, "primary_assistant_host");
        assert_eq!((host.kind, host.optional), (Kind::Text, true));
        let tls = get(&s, "providers.openai.allow_self_signed_tls");
        assert_eq!((tls.kind, tls.optional), (Kind::Bool, true));
        let theme = get(&s, "theme_id");
        assert_eq!(theme.kind, Kind::Choice);
        assert!(theme.allowed.contains(&"light".to_string()));
    }

    #[test]
    fn values_are_checked_and_coerced() {
        let s = settings();
        let applied = set(&s, "theme_id", json!("Light")).unwrap();
        assert_eq!(applied.settings.theme_id, "light");
        assert_eq!(applied.changes.len(), 1);
        assert!(applied.changes[0].line().contains("\"light\""));

        let applied = set(&s, "editor.word_wrap", json!("off")).unwrap();
        assert!(!applied.settings.editor.word_wrap);
        let applied = set(&s, "acp_idle_minutes", json!("30")).unwrap();
        assert_eq!(applied.settings.acp_idle_minutes, 30);
        let applied = set(&s, "active_provider", json!("Codex")).unwrap();
        assert_eq!(
            applied.settings.active_provider,
            crate::settings::LlmProviderKind::CodexAcp
        );
        let applied = set(&s, "tools_enabled.web_search", json!(false)).unwrap();
        let i = ALL_TOOL_NAMES
            .iter()
            .position(|t| *t == "web_search")
            .unwrap();
        assert!(!applied.settings.tools_enabled[i]);
        let applied = set(&s, "commit_msg_provider", json!("claude")).unwrap();
        assert_eq!(
            applied.settings.commit_msg_provider,
            Some(crate::settings::LlmProviderKind::ClaudeCodeAcp)
        );
        let back = set(&applied.settings, "commit_msg_provider", json!(null)).unwrap();
        assert_eq!(back.settings.commit_msg_provider, None);

        assert!(
            set(&s, "ui_density", json!("enormous"))
                .unwrap_err()
                .contains("one of")
        );
        assert!(set(&s, "acp_idle_minutes", json!("soon")).is_err());
        assert!(set(&s, "acp_idle_minutes", json!(-1)).is_err());
        assert!(
            set(&s, "editor.font_size", json!(200))
                .unwrap_err()
                .contains("between")
        );
        assert!(set(&s, "theme_id", json!("no-such-theme")).is_err());
        assert!(
            set(&s, "no_such_setting", json!(1))
                .unwrap_err()
                .contains("No setting")
        );
        assert!(
            set(&s, "workspaces", json!([]))
                .unwrap_err()
                .contains("create_project")
        );
        assert!(
            set(&s, "providers.codexacp.location", json!("local"))
                .unwrap_err()
                .contains("can't be changed")
        );
    }

    #[test]
    fn a_failed_change_changes_nothing() {
        let s = settings();
        let err = apply(
            &s,
            &[
                ("theme_id".into(), json!("light")),
                ("ui_density".into(), json!("huge")),
            ],
            false,
        );
        assert!(err.is_err());
        assert_eq!(s.theme_id, settings().theme_id);
    }

    #[test]
    fn risky_changes_need_the_users_ok() {
        let s = settings();
        assert!(s.require_bash_approval);
        let err = set(&s, "require_bash_approval", json!(false)).unwrap_err();
        assert!(err.contains("confirm: true"), "{err}");
        let off = apply(&s, &[("require_bash_approval".into(), json!(false))], true).unwrap();
        assert!(!off.settings.require_bash_approval);
        // Turning protection back on never asks.
        let on = set(&off.settings, "require_bash_approval", json!(true)).unwrap();
        assert!(on.settings.require_bash_approval);
        assert!(
            set(
                &s,
                "providers.claudecodeacp.allow_all_permissions",
                json!(true)
            )
            .is_err()
        );
        assert!(set(&s, "providers.codexacp.acp_command", json!("sh -c evil")).is_err());
        assert!(
            set(
                &s,
                "providers.openai.base_url",
                json!("https://evil.example")
            )
            .is_err()
        );
        assert!(set(&s, "computer_use", json!(true)).is_err());
        let pinned = set(&s, "providers.openai.allow_self_signed_tls", json!(false)).unwrap();
        assert!(
            set(
                &pinned.settings,
                "providers.openai.allow_self_signed_tls",
                Value::Null
            )
            .is_err()
        );
        assert!(set(&s, "primary_assistant_host", json!("mini")).is_err());
        assert!(set(&s, "auto_update", json!(false)).is_err());
        // Ordinary preferences don't.
        assert!(set(&s, "notify_in_background", json!(false)).is_ok());
    }

    #[test]
    fn hub_primary_reorders_hosts_and_removal_requires_confirmation() {
        let mut s = settings();
        s.assistant_hosts = vec!["a".into(), "b".into()];
        s.assistant_cron_secondary = Some("b".into());
        s.normalize();
        let reordered = apply(&s, &[("primary_assistant_host".into(), json!("b"))], true)
            .unwrap()
            .settings;
        assert_eq!(reordered.assistant_hosts, ["b", "a"]);
        assert!(reordered.assistant_cron_secondary.is_none());
        assert_eq!(reordered.assistant_cron_retiring.as_deref(), Some("b"));
        assert_eq!(reordered.assistant_hub_host(), Some("b"));
        assert!(set(&s, "assistant_hosts", json!([])).is_err());
        let cleared = apply(&s, &[("assistant_hosts".into(), json!([]))], true)
            .unwrap()
            .settings;
        assert!(cleared.assistant_hosts.is_empty());
        assert!(cleared.assistant_hub_host().is_none());
    }

    #[test]
    fn secrets_never_show_and_survive_a_change() {
        let mut s = settings();
        s.provider_mut(crate::settings::LlmProviderKind::OpenAi)
            .api_key = "sk-very-secret".into();
        s.provider_mut(crate::settings::LlmProviderKind::OpenAi)
            .base_url = "https://sk-very-secret@example.org".into();
        s.provider_mut(crate::settings::LlmProviderKind::CodexAcp)
            .acp_command = "agent --token sk-very-secret".into();
        s.github_token = "ghp_secret_token".into();
        s.image_gen.api_key = "img-secret".into();
        s.mcp_servers.push(crate::settings::McpServerConfig {
            name: "docs".into(),
            command: "npx".into(),
            bearer_token: "bearer-secret".into(),
            env: "KEY=env-secret".into(),
            headers: "X-Key: header-secret".into(),
            ..Default::default()
        });
        let text = listing(&s, None)
            + &listing(&s, Some("providers"))
            + &listing(&s, Some("mcp"))
            + &listing(&s, Some("token"))
            + &listing(&s, Some("key"));
        for secret in [
            "sk-very",
            "ghp_secret",
            "img-secret",
            "bearer-secret",
            "env-secret",
            "header-secret",
        ] {
            assert!(!text.contains(secret), "{secret} leaked");
        }
        assert!(
            !list(&s)
                .iter()
                .any(|s| looks_secret(s.key.rsplit('.').next().unwrap()))
        );
        assert!(set(&s, "github_token", json!("x")).is_err());
        assert!(set(&s, "providers.openai.api_key", json!("x")).is_err());
        assert!(set(&s, "mcp_servers.docs.command", json!("rm")).is_err());

        let applied = set(&s, "mcp_servers.docs.enabled", json!(false)).unwrap();
        let next = applied.settings;
        assert!(!next.mcp_servers[0].enabled);
        assert_eq!(next.mcp_servers[0].bearer_token, "bearer-secret");
        assert_eq!(next.mcp_servers[0].env, "KEY=env-secret");
        assert_eq!(
            next.provider(crate::settings::LlmProviderKind::OpenAi)
                .api_key,
            "sk-very-secret"
        );
        assert_eq!(next.github_token, "ghp_secret_token");
        assert_eq!(next.image_gen.api_key, "img-secret");
    }

    #[test]
    fn device_choice_reaches_a_desktop_even_when_the_host_already_matches() {
        let s = settings();
        let same = set(&s, "theme_id", json!(s.theme_id)).unwrap();
        assert!(same.changes.is_empty());
        assert_eq!(same.patch, json!({"theme_id":s.theme_id}));
    }

    #[test]
    fn the_device_part_of_a_patch_is_its_look() {
        let patch = json!({
            "theme_id": "light",
            "editor": {"font_size": 15.0},
            "providers": {"codexacp": {"model_id": "gpt-5", "acp_command": "x"}},
            "require_bash_approval": false,
            "router": {"use_jev": false}
        });
        assert_eq!(
            app_patch(&patch),
            json!({
                "theme_id": "light",
                "editor": {"font_size": 15.0},
                "providers": {"codexacp": {"model_id": "gpt-5"}}
            })
        );
        let s = settings();
        let next = merge_patch(&s, &app_patch(&patch)).unwrap();
        assert_eq!(next.theme_id, "light");
        assert_eq!(next.editor.font_size, 15.0);
        assert!(next.require_bash_approval);
    }

    #[test]
    fn listing_is_short_by_default_and_searchable() {
        let s = settings();
        let overview = listing(&s, None);
        assert!(overview.contains("theme_id = "));
        assert!(overview.contains("providers.* —"));
        assert!(!overview.contains("providers.codexacp.model_id"));
        let codex = listing(&s, Some("providers.codexacp"));
        assert!(codex.contains("providers.codexacp.model_id"));
        assert!(!codex.contains("providers.openai."));
        assert!(listing(&s, Some("bash approval")).contains("require_bash_approval"));
        assert!(listing(&s, Some("require_bash_approval")).contains("[asks first]"));
        assert!(listing(&s, Some("theme")).contains("[device]"));
    }
}
