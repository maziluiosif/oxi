use super::migration::LegacyAppSettings;
use super::*;
use serde_json::json;

#[test]
fn default_has_all_provider_kinds() {
    let s = AppSettings::default();
    for kind in LlmProviderKind::ALL {
        assert_eq!(s.provider(kind).provider, kind);
    }
    assert_eq!(s.active_config().provider, s.active_provider);
}

#[test]
fn fresh_install_starts_on_the_antigravity_theme_and_fonts() {
    let s = AppSettings::default();
    assert_eq!(s.theme_id, "antigravity");
    assert_eq!(s.ui_font, "bundled:ibm_plex_sans");
    assert_eq!(s.mono_font, "bundled:lilex");
    assert!(crate::theme::ui_font_is_known(&s.ui_font));
    assert!(crate::theme::mono_font_is_known(&s.mono_font));
    let mut migrated = s.clone();
    migrated.normalize();
    assert_eq!(
        (migrated.ui_font, migrated.mono_font),
        (s.ui_font, s.mono_font)
    );
}

#[test]
fn antigravity_settings_preserve_command_and_keep_api_key_in_environment_only() {
    let kind = LlmProviderKind::AntigravityAcp;
    let mut settings = AppSettings {
        active_provider: kind,
        ..Default::default()
    };
    let config = settings.provider_mut(kind);
    config.acp_command = "\"/custom path/agy_acp_server.par\" --debug".into();
    config.api_key = "gemini-secret".into();
    assert_eq!(
        config.acp_env(),
        [("GEMINI_API_KEY".into(), "gemini-secret".into())]
    );
    let command = config.effective_acp_command();
    let json = serde_json::to_string(&settings).unwrap();
    assert!(!json.contains("gemini-secret"));
    let mut restored: AppSettings = serde_json::from_str(&json).unwrap();
    restored.normalize();
    assert_eq!(restored.active_provider, kind);
    assert_eq!(restored.active_config().effective_acp_command(), command);
    assert_eq!(restored.active_config().provider, kind);
    assert!(settings.provider_is_configured(kind, &crate::oauth::OAuthStore::default()));
}

/// Provider API keys must never be written to `settings.json` — they live in the OS
/// keychain (see `migrate_secrets_to_keychain`). This doesn't touch the real keychain,
/// just the serde attribute on `ProviderConfig::api_key`.
#[test]
fn api_key_not_serialized_to_json() {
    let mut s = AppSettings::default();
    s.provider_mut(LlmProviderKind::OpenAi).api_key = "sk-super-secret-value".to_string();
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("sk-super-secret-value"));
    assert!(!json.contains("api_key"));
}

#[test]
fn github_token_not_serialized_to_json() {
    let s = AppSettings {
        github_token: "github_pat_super-secret-value".to_string(),
        ..Default::default()
    };
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("github_pat_super-secret-value"));
    assert!(!json.contains("github_token"));
}

/// The new shape must round-trip: the `#[serde(skip)]`ped `provider` field comes back
/// via `normalize()` re-stamping it from the map key.
#[test]
fn new_shape_roundtrips() {
    let mut s = AppSettings {
        active_provider: LlmProviderKind::OpenRouter,
        ..Default::default()
    };
    s.provider_mut(LlmProviderKind::OpenRouter).model_id = "anthropic/claude-sonnet-5".into();
    s.provider_mut(LlmProviderKind::Ollama).base_url = "http://box:11434/v1".into();
    let json = serde_json::to_string(&s).unwrap();
    let mut back: AppSettings = serde_json::from_str(&json).unwrap();
    back.normalize();
    assert_eq!(back, s);
}

#[test]
fn normalize_fills_missing_provider_kinds() {
    // A new-shape file listing only one provider still normalizes to all kinds.
    let json = r#"{
            "active_provider": "ollama",
            "providers": {"ollama": {"model_id": "qwen3:14b"}},
            "system_prompt": "hi"
        }"#;
    let mut s: AppSettings = serde_json::from_str(json).unwrap();
    s.normalize();
    assert_eq!(s.provider(LlmProviderKind::Ollama).model_id, "qwen3:14b");
    for kind in LlmProviderKind::ALL {
        assert_eq!(s.provider(kind).provider, kind);
        assert!(!s.provider(kind).model_id.is_empty());
    }
}

#[test]
fn commit_msg_config_defaults_to_active() {
    let s = AppSettings {
        active_provider: LlmProviderKind::Ollama,
        ..Default::default()
    };
    let cfg = s.commit_msg_config();
    assert_eq!(cfg.provider, LlmProviderKind::Ollama);
    assert_eq!(cfg.model_id, s.active_config().model_id);
}

#[test]
fn commit_msg_config_pins_provider_and_model() {
    let s = AppSettings {
        commit_msg_provider: Some(LlmProviderKind::OpenRouter),
        commit_msg_model_id: "openai/gpt-4o-mini".to_string(),
        ..Default::default()
    };
    let cfg = s.commit_msg_config();
    assert_eq!(cfg.provider, LlmProviderKind::OpenRouter);
    assert_eq!(cfg.model_id, "openai/gpt-4o-mini");
}

/// Profiles-era migration: the active profile wins for its kind, even when another
/// profile of the same kind comes first in the list.
#[test]
fn migrates_profiles_era_active_profile_wins_for_its_kind() {
    let json: serde_json::Value = serde_json::from_str(
            r#"{
            "active_profile_id": "openrouter-work",
            "profiles": [
                {"id":"openai-default","name":"OpenAI default","provider":"openai","model_id":"gpt-4o-mini","base_url":"","api_key":"","openrouter_http_referer":"","openrouter_title":""},
                {"id":"openrouter-default","name":"OpenRouter default","provider":"openrouter","model_id":"openai/gpt-4o-mini","base_url":"","api_key":"","openrouter_http_referer":"","openrouter_title":""},
                {"id":"openrouter-work","name":"Work","provider":"openrouter","model_id":"anthropic/claude-sonnet-5","base_url":"https://proxy.example.com/v1","api_key":"","openrouter_http_referer":"","openrouter_title":""}
            ],
            "system_prompt": "hi",
            "tools_enabled": [true, true, true, true, true, true, true, true, true]
        }"#,
        )
        .unwrap();
    let (mut s, renames) = AppSettings::from_profiles_era(json, |_| String::new());
    s.normalize();
    assert!(renames.is_empty());
    assert_eq!(s.active_provider, LlmProviderKind::OpenRouter);
    let or = s.provider(LlmProviderKind::OpenRouter);
    assert_eq!(or.model_id, "anthropic/claude-sonnet-5");
    assert_eq!(or.base_url, "https://proxy.example.com/v1");
    // Shared fields carried over.
    assert_eq!(s.system_prompt, "hi");
}

/// A profile with a configured key beats an earlier empty placeholder of the same kind.
#[test]
fn migrates_profiles_era_prefers_profile_with_key() {
    let json: serde_json::Value = serde_json::from_str(
            r#"{
            "active_profile_id": "ollama-default",
            "profiles": [
                {"id":"ollama-default","name":"Ollama","provider":"ollama","model_id":"qwen3:14b","base_url":"","api_key":"","openrouter_http_referer":"","openrouter_title":""},
                {"id":"openai-default","name":"OpenAI default","provider":"openai","model_id":"gpt-4o-mini","base_url":"","api_key":"","openrouter_http_referer":"","openrouter_title":""},
                {"id":"openai-real","name":"Real","provider":"openai","model_id":"gpt-4.1","base_url":"","api_key":"","openrouter_http_referer":"","openrouter_title":""}
            ],
            "system_prompt": "hi",
            "tools_enabled": [true, true, true, true, true, true, true, true, true]
        }"#,
        )
        .unwrap();
    // Simulate the keychain holding a key only for "openai-real".
    let (mut s, _) = AppSettings::from_profiles_era(json, |id| {
        if id == "openai-real" {
            "sk-real".to_string()
        } else {
            String::new()
        }
    });
    s.normalize();
    assert_eq!(s.active_provider, LlmProviderKind::Ollama);
    let oa = s.provider(LlmProviderKind::OpenAi);
    assert_eq!(oa.model_id, "gpt-4.1");
    assert_eq!(oa.api_key, "sk-real");
}

/// `commit_msg_profile_id` intent survives migration as (provider, model) even when
/// the referenced profile is not the one chosen as that kind's config.
#[test]
fn migrates_profiles_era_commit_msg_intent() {
    let json: serde_json::Value = serde_json::from_str(
            r#"{
            "active_profile_id": "openrouter-main",
            "profiles": [
                {"id":"openrouter-main","name":"Main","provider":"openrouter","model_id":"anthropic/claude-sonnet-5","base_url":"","api_key":"","openrouter_http_referer":"","openrouter_title":""},
                {"id":"openrouter-cheap","name":"Cheap","provider":"openrouter","model_id":"openai/gpt-4o-mini","base_url":"","api_key":"","openrouter_http_referer":"","openrouter_title":""}
            ],
            "commit_msg_profile_id": "openrouter-cheap",
            "system_prompt": "hi",
            "tools_enabled": [true, true, true, true, true, true, true, true, true]
        }"#,
        )
        .unwrap();
    let (mut s, _) = AppSettings::from_profiles_era(json, |_| String::new());
    s.normalize();
    // The kind's config came from the active profile...
    assert_eq!(
        s.provider(LlmProviderKind::OpenRouter).model_id,
        "anthropic/claude-sonnet-5"
    );
    // ...but the commit-msg generator still targets the cheap model.
    assert_eq!(s.commit_msg_provider, Some(LlmProviderKind::OpenRouter));
    assert_eq!(s.commit_msg_model_id, "openai/gpt-4o-mini");
    assert_eq!(s.commit_msg_config().model_id, "openai/gpt-4o-mini");
}

/// SSH-backed profiles report their old id for credential re-keying.
#[test]
fn migrates_profiles_era_reports_ssh_renames() {
    let json: serde_json::Value = serde_json::from_str(
            r#"{
            "active_profile_id": "ollama-box",
            "profiles": [
                {"id":"ollama-box","name":"Box","provider":"ollama","model_id":"qwen3:14b","base_url":"","api_key":"","openrouter_http_referer":"","openrouter_title":"",
                 "location":{"kind":"remote_ssh","host":"box.local","port":22,"user":"me","remote_runtime_port":11434}}
            ],
            "system_prompt": "hi",
            "tools_enabled": [true, true, true, true, true, true, true, true, true]
        }"#,
        )
        .unwrap();
    let (mut s, renames) = AppSettings::from_profiles_era(json, |_| String::new());
    s.normalize();
    assert_eq!(
        renames,
        vec![("ollama-box".to_string(), LlmProviderKind::Ollama)]
    );
    assert!(s.provider(LlmProviderKind::Ollama).ssh_config().is_some());
}

/// The oldest flat single-provider shape still migrates into the new one.
#[test]
fn migrates_flat_legacy_shape() {
    let old = LegacyAppSettings {
        provider: LlmProviderKind::OpenRouter,
        model_id: "openai/gpt-4o-mini".to_string(),
        base_url: "https://openrouter.ai/api/v1".to_string(),
        system_prompt: "legacy prompt".to_string(),
        openai_api_key: String::new(),
        openrouter_api_key: "sk-or-legacy".to_string(),
        openrouter_http_referer: "https://example.com".to_string(),
        openrouter_title: "oxi".to_string(),
        tools_enabled: [true; 7],
    };
    let mut s = AppSettings::from_legacy(old);
    s.normalize();
    assert_eq!(s.active_provider, LlmProviderKind::OpenRouter);
    let or = s.provider(LlmProviderKind::OpenRouter);
    assert_eq!(or.model_id, "openai/gpt-4o-mini");
    assert_eq!(or.api_key, "sk-or-legacy");
    assert_eq!(or.openrouter_http_referer, "https://example.com");
    assert_eq!(s.system_prompt, "legacy prompt");
}

#[test]
fn tools_enabled_default_all_true() {
    let s = AppSettings::default();
    assert_eq!(s.tools_enabled.len(), ALL_TOOL_NAMES.len());
    assert!(s.tools_enabled.iter().all(|&t| t));
}

#[test]
fn all_tool_names_has_expected_tools() {
    assert_eq!(ALL_TOOL_NAMES.len(), 34);
    // Positional flags: new tools are appended after the original ones.
    assert_eq!(
        &ALL_TOOL_NAMES[15..],
        [
            "todo_write",
            "diagnostics",
            "task",
            "scratchpad",
            "delegate_task",
            "task_status",
            "task_cancel",
            "generate_image",
            "browser_navigate",
            "browser_snapshot",
            "browser_click",
            "browser_type",
            "browser_press",
            "browser_scroll",
            "browser_eval",
            "browser_screenshot",
            "browser_tabs",
            "browser_console",
            "browser_wait",
        ]
    );
    assert!(ALL_TOOL_NAMES.contains(&"bash"));
    assert!(ALL_TOOL_NAMES.contains(&"codebase_search"));
    assert!(ALL_TOOL_NAMES.contains(&"git_status"));
    assert!(ALL_TOOL_NAMES.contains(&"git_diff"));
    assert!(ALL_TOOL_NAMES.contains(&"web_search"));
    assert!(ALL_TOOL_NAMES.contains(&"web_fetch"));
}

#[test]
fn bash_timeout_cap_defaults_to_300() {
    let s = AppSettings::default();
    assert_eq!(s.bash_timeout_cap_secs, 300);
}

#[test]
fn normalize_fixes_and_clamps_bash_timeout_cap() {
    let base = r#"{
            "active_provider": "openai",
            "providers": {"openai": {"model_id":"gpt-4o-mini","base_url":""}},
            "system_prompt": "hi""#;
    // 0 → default
    let mut s: AppSettings =
        serde_json::from_str(&format!("{base}, \"bash_timeout_cap_secs\": 0 }}")).unwrap();
    s.normalize();
    assert_eq!(s.bash_timeout_cap_secs, 300);
    // below floor → 5
    let mut s: AppSettings =
        serde_json::from_str(&format!("{base}, \"bash_timeout_cap_secs\": 4 }}")).unwrap();
    s.normalize();
    assert_eq!(s.bash_timeout_cap_secs, 5);
    // above ceiling → 3600
    let mut s: AppSettings =
        serde_json::from_str(&format!("{base}, \"bash_timeout_cap_secs\": 999999 }}")).unwrap();
    s.normalize();
    assert_eq!(s.bash_timeout_cap_secs, 3600);
}

#[test]
fn normalize_pads_short_tools_enabled() {
    let json = r#"{
            "active_provider": "openai",
            "providers": {"openai": {"model_id":"gpt-4o-mini","base_url":""}},
            "system_prompt": "hi",
            "tools_enabled": [true, false, true, true, true, true, true]
        }"#;
    let mut s: AppSettings = serde_json::from_str(json).unwrap();
    s.normalize();
    assert_eq!(s.tools_enabled.len(), ALL_TOOL_NAMES.len());
    // Pre-existing flags are preserved.
    assert!(!s.tools_enabled[1]);
    // Newly-added tools default to enabled.
    assert!(s.tools_enabled[7]);
    assert!(s.tools_enabled[8]);
    assert!(s.tools_enabled[18]);
    // Missing searxng_url falls back to the default.
    assert_eq!(s.searxng_url, default_searxng_url());
}

#[test]
fn effective_web_search_url_duckduckgo_is_empty() {
    let s = AppSettings {
        web_search_backend: WebSearchBackend::DuckDuckGo,
        searxng_url: "https://searxng.example.com".to_string(),
        ..Default::default()
    };
    // Even with a URL set, DuckDuckGo backend ignores it.
    assert_eq!(s.effective_web_search_url(), "");
}

#[test]
fn effective_web_search_url_searxng_returns_url() {
    let s = AppSettings {
        web_search_backend: WebSearchBackend::SearXng,
        searxng_url: "https://searxng.example.com/".to_string(),
        ..Default::default()
    };
    // Trailing slash trimmed.
    assert_eq!(s.effective_web_search_url(), "https://searxng.example.com");
}

#[test]
fn effective_web_search_url_searxng_empty_returns_empty_for_tool_error() {
    let s = AppSettings {
        web_search_backend: WebSearchBackend::SearXng,
        searxng_url: String::new(),
        ..Default::default()
    };
    // Empty URL is passed through so the tool can report a SearXNG configuration error.
    assert_eq!(s.effective_web_search_url(), "");
}

#[test]
fn normalize_keeps_explicit_duckduckgo_with_searxng_url() {
    // DuckDuckGo is the default now, so an explicit `"duckduckgo"` next to a leftover
    // searxng_url is a real choice and must not be flipped to SearXNG.
    let json = r#"{
            "active_provider": "openai",
            "providers": {"openai": {"model_id":"gpt-4o-mini","base_url":""}},
            "system_prompt": "hi",
            "tools_enabled": [true, true, true, true, true, true, true, true, true],
            "web_search_backend": "duckduckgo",
            "searxng_url": "https://searxng.example.com"
        }"#;
    let mut s: AppSettings = serde_json::from_str(json).unwrap();
    s.normalize();
    assert_eq!(s.web_search_backend, WebSearchBackend::DuckDuckGo);
    assert_eq!(s.effective_web_search_url(), "");
}

#[test]
fn normalize_upgrades_legacy_default_prompt_but_keeps_custom() {
    use crate::agent::prompt::{DEFAULT_AGENT_SYSTEM_PROMPT, LEGACY_DEFAULT_SYSTEM_PROMPTS};

    // A stored prompt equal to an old shipped default is upgraded to the current default.
    let mut s = AppSettings {
        system_prompt: LEGACY_DEFAULT_SYSTEM_PROMPTS[0].to_string(),
        ..Default::default()
    };
    s.normalize();
    assert_eq!(s.system_prompt, DEFAULT_AGENT_SYSTEM_PROMPT);

    // An empty prompt is restored to the current default.
    s.system_prompt = "   ".to_string();
    s.normalize();
    assert_eq!(s.system_prompt, DEFAULT_AGENT_SYSTEM_PROMPT);

    // A genuinely custom prompt is left untouched.
    s.system_prompt = "You are my custom agent. {tools_list}".to_string();
    s.normalize();
    assert_eq!(s.system_prompt, "You are my custom agent. {tools_list}");
}

#[test]
fn normalize_keeps_default_when_no_url() {
    // Older settings.json: no `web_search_backend` field and empty searxng_url.
    // Deserializes to DuckDuckGo (current default) and stays there.
    let json = r#"{
            "active_provider": "openai",
            "providers": {"openai": {"model_id":"gpt-4o-mini","base_url":""}},
            "system_prompt": "hi",
            "tools_enabled": [true, true, true, true, true, true, true, true, true]
        }"#;
    let mut s: AppSettings = serde_json::from_str(json).unwrap();
    s.normalize();
    assert_eq!(s.web_search_backend, WebSearchBackend::DuckDuckGo);
    assert_eq!(s.effective_web_search_url(), "");
}

#[test]
fn system_git_defaults_off_and_loads_from_files_without_the_fields() {
    let s = AppSettings::default();
    assert!(!s.git_use_system_cli);
    assert!(s.git_executable.is_empty());

    // Settings files written before the option existed must keep libgit2 + token auth.
    let json = r#"{"providers": {}, "system_prompt": "hi", "github_username": "octocat"}"#;
    let s: AppSettings = serde_json::from_str(json).unwrap();
    assert!(!s.git_use_system_cli);
    assert!(s.git_executable.is_empty());
}

#[test]
fn system_git_settings_roundtrip() {
    let s = AppSettings {
        git_use_system_cli: true,
        git_executable: "/opt/homebrew/bin/git".into(),
        ..Default::default()
    };
    let json = serde_json::to_string(&s).unwrap();
    let back: AppSettings = serde_json::from_str(&json).unwrap();
    assert!(back.git_use_system_cli);
    assert_eq!(back.git_executable, "/opt/homebrew/bin/git");
}

#[test]
fn acp_preferences_are_separate_per_workspace_and_survive_restart() {
    let mut settings = AppSettings::default();
    for (root, provider, model, plan_mode) in [
        (
            "/workspace/one",
            LlmProviderKind::ClaudeCodeAcp,
            "first",
            true,
        ),
        ("/workspace/two", LlmProviderKind::CodexAcp, "second", false),
    ] {
        let mut config = crate::model::SessionConfig::from_provider(settings.provider(provider));
        config.model_id = model.into();
        config.effort = "high".into();
        settings
            .acp_workspace_preferences
            .insert(root.into(), AcpWorkspacePreference { config, plan_mode });
    }
    let serialized = serde_json::to_string(&settings).unwrap();
    let restored: AppSettings = serde_json::from_str(&serialized).unwrap();
    assert_eq!(
        restored.acp_workspace_preferences,
        settings.acp_workspace_preferences
    );
    assert_eq!(
        restored.acp_workspace_preferences["/workspace/one"]
            .config
            .model_id,
        "first"
    );
    assert!(restored.acp_workspace_preferences["/workspace/one"].plan_mode);
    assert!(!restored.acp_workspace_preferences["/workspace/two"].plan_mode);
    let mut legacy = serde_json::to_value(AppSettings::default()).unwrap();
    legacy
        .as_object_mut()
        .unwrap()
        .remove("acp_workspace_preferences");
    let legacy: AppSettings = serde_json::from_value(legacy).unwrap();
    assert!(legacy.acp_workspace_preferences.is_empty());
}

#[test]
fn local_provider_placeholders_are_hidden_until_configured() {
    let mut settings = AppSettings::default();
    let oauth = crate::oauth::OAuthStore::default();
    for kind in [
        LlmProviderKind::Ollama,
        LlmProviderKind::LmStudio,
        LlmProviderKind::LlamaCpp,
        LlmProviderKind::RemoteHf,
    ] {
        assert!(!settings.provider_is_configured(kind, &oauth), "{kind:?}");
        settings.provider_mut(kind).model_id = "my-model".into();
        assert!(settings.provider_is_configured(kind, &oauth), "{kind:?}");
    }
}

#[test]
fn custom_local_endpoint_and_ssh_host_count_as_configured() {
    let mut settings = AppSettings::default();
    let oauth = crate::oauth::OAuthStore::default();
    settings.provider_mut(LlmProviderKind::Ollama).base_url = "http://server.local:11434/v1".into();
    assert!(settings.provider_is_configured(LlmProviderKind::Ollama, &oauth));
    if let crate::settings::ComputeLocation::RemoteSsh(ssh) =
        &mut settings.provider_mut(LlmProviderKind::RemoteHf).location
    {
        ssh.host = "gpu.local".into();
    }
    assert!(settings.provider_is_configured(LlmProviderKind::RemoteHf, &oauth));
}

#[test]
fn azure_requires_credentials_and_a_real_endpoint() {
    let mut settings = AppSettings::default();
    let kind = LlmProviderKind::AzureOpenAi;
    let oauth = crate::oauth::OAuthStore::default();
    assert!(!settings.provider_is_configured(kind, &oauth));
    settings.provider_mut(kind).api_key = "key".into();
    assert!(!settings.provider_is_configured(kind, &oauth));
    settings.provider_mut(kind).base_url =
        "https://resource.openai.azure.com/openai/deployments/model".into();
    assert!(settings.provider_is_configured(kind, &oauth));
    settings.provider_mut(kind).api_key = "  ".into();
    assert!(!settings.provider_is_configured(kind, &oauth));
}

/// Settings JSON written by a newer oxi: a provider kind, an option value and a field this
/// version doesn't know, next to settings it reads fine.
fn newer_settings_json() -> serde_json::Value {
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    value["theme_id"] = json!("my-theme");
    value["ui_density"] = json!("ultra-dense");
    value["shiny_new_feature"] = json!({"on": true});
    value["providers"]["futurellm"] = json!({"provider": "futurellm", "model_id": "f-1"});
    value
}

fn load_from_value(value: serde_json::Value) -> AppSettings {
    let (mut settings, _) = AppSettings::from_current_value(value);
    settings.normalize();
    settings.remember_fallbacks();
    settings
}

#[test]
fn settings_from_a_newer_version_keep_what_this_one_can_read() {
    let (settings, error) = AppSettings::from_current_value(newer_settings_json());
    assert!(error.is_some(), "the strict parse must report the problem");
    assert_eq!(settings.theme_id, "my-theme");
    assert_eq!(settings.ui_density, UiDensity::Normal);
}

#[test]
fn saving_in_an_older_version_writes_back_what_it_could_not_read() {
    let settings = load_from_value(newer_settings_json());
    let saved: serde_json::Value =
        serde_json::from_str(&settings.to_json_string().unwrap()).unwrap();
    assert_eq!(saved["ui_density"], "ultra-dense");
    assert_eq!(saved["shiny_new_feature"], json!({"on": true}));
    assert_eq!(saved["providers"]["futurellm"]["model_id"], "f-1");
    assert_eq!(saved["theme_id"], "my-theme");
    // And the newer version reads its own values again.
    let again = load_from_value(saved);
    assert_eq!(again.theme_id, "my-theme");
}

#[test]
fn a_change_made_in_the_older_version_wins_over_the_kept_value() {
    let mut settings = load_from_value(newer_settings_json());
    settings.ui_density = UiDensity::Compact;
    let saved: serde_json::Value =
        serde_json::from_str(&settings.to_json_string().unwrap()).unwrap();
    assert_eq!(saved["ui_density"], "compact");
    assert_eq!(saved["providers"]["futurellm"]["model_id"], "f-1");
}

#[test]
fn readable_settings_save_exactly_as_before() {
    let settings = load_from_value(serde_json::to_value(AppSettings::default()).unwrap());
    assert!(settings.unreadable.is_empty());
    assert_eq!(
        settings.to_json_string().unwrap(),
        serde_json::to_string_pretty(&settings).unwrap()
    );
}

#[test]
fn fields_never_saved_on_purpose_are_not_kept_as_unknown() {
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    value["github_token"] = json!("ghp_secret");
    value["require_approval"] = json!(true);
    value["providers"]["futurellm"] = json!({"api_key": "sk-secret", "model_id": "f-1"});
    let settings = load_from_value(value);
    let saved = settings.to_json_string().unwrap();
    assert!(!saved.contains("ghp_secret"));
    assert!(!saved.contains("sk-secret"));
    assert!(!saved.contains("require_approval"));
    assert!(saved.contains("futurellm"));
}

#[test]
fn oxi_tool_confirmation_defaults_and_roundtrips() {
    let mut s = AppSettings::default();
    assert!(s.oxi_tool_asks("spawn_workers"));
    assert!(s.oxi_tool_asks("merge_worker"));
    assert!(s.oxi_tool_asks("delegate_task"));
    assert!(s.oxi_tool_asks("scratchpad"));
    assert!(s.oxi_tool_asks("learn_rules"));
    assert!(!s.oxi_tool_asks("team"));
    assert!(!s.oxi_tool_asks("worker_status"));
    assert!(!s.oxi_tool_asks("todo_write"));
    assert!(!s.oxi_tool_asks("evidence_run"));

    s.oxi_tool_confirmation
        .insert("spawn_workers".into(), false);
    s.oxi_tool_confirmation.insert("todo_write".into(), true);
    s.normalize();
    assert_eq!(
        s.oxi_tool_confirmation.len(),
        crate::settings::OXI_TOOLS.len()
    );
    assert!(!s.oxi_tool_asks("spawn_workers"));
    assert!(s.oxi_tool_asks("todo_write"));
    assert!(s.oxi_tool_asks("merge_worker"));

    let json = serde_json::to_string(&s).unwrap();
    let mut restored: AppSettings = serde_json::from_str(&json).unwrap();
    restored.normalize();
    assert_eq!(restored.oxi_tool_confirmation, s.oxi_tool_confirmation);
    assert!(!restored.oxi_tool_asks("spawn_workers"));
    assert!(restored.oxi_tool_asks("todo_write"));
    assert!(restored.oxi_tool_asks("merge_worker"));
}

#[test]
fn oxi_tool_confirmation_deserializes_leniently() {
    let json = r#"{
        "active_provider": "openai",
        "providers": {"openai": {"model_id": "gpt-4o-mini", "base_url": ""}},
        "system_prompt": "hi",
        "oxi_tool_confirmation": {
            "spawn_workers": false,
            "todo_write": true,
            "merge_worker": "yes",
            "team": 1,
            "worker_status": null,
            "stop_worker": {"ask": false}
        }
    }"#;
    let mut s: AppSettings = serde_json::from_str(json).unwrap();
    assert_eq!(s.oxi_tool_confirmation.get("spawn_workers"), Some(&false));
    assert_eq!(s.oxi_tool_confirmation.get("todo_write"), Some(&true));
    // Non-bool values are dropped without discarding valid entries.
    assert!(!s.oxi_tool_confirmation.contains_key("merge_worker"));
    assert!(!s.oxi_tool_confirmation.contains_key("team"));
    assert!(!s.oxi_tool_confirmation.contains_key("worker_status"));
    assert!(!s.oxi_tool_confirmation.contains_key("stop_worker"));

    s.normalize();
    assert!(!s.oxi_tool_asks("spawn_workers"));
    assert!(s.oxi_tool_asks("todo_write"));
    assert!(s.oxi_tool_asks("merge_worker"));
    assert!(!s.oxi_tool_asks("team"));

    // A non-object value falls back cleanly to defaults.
    let bad_shape = r#"{
        "active_provider": "openai",
        "providers": {"openai": {"model_id": "gpt-4o-mini", "base_url": ""}},
        "system_prompt": "hi",
        "oxi_tool_confirmation": ["spawn_workers"]
    }"#;
    let mut s: AppSettings = serde_json::from_str(bad_shape).unwrap();
    assert!(s.oxi_tool_confirmation.is_empty());
    s.normalize();
    assert!(s.oxi_tool_asks("spawn_workers"));
    assert!(!s.oxi_tool_asks("team"));
}

#[test]
fn normalize_migrates_oxi_tool_confirmation_from_file_edit_and_legacy_approval() {
    // Legacy settings without `oxi_tool_confirmation` and with file edits off: tools that used
    // to follow the file-edit switch (`scratchpad`, `learn_rules`) freeze at `false`, while
    // orchestrator/delegation defaults stay `true`.
    let json = r#"{
        "active_provider": "openai",
        "providers": {"openai": {"model_id": "gpt-4o-mini", "base_url": ""}},
        "system_prompt": "hi",
        "require_write_edit_approval": false
    }"#;
    let mut s: AppSettings = serde_json::from_str(json).unwrap();
    s.normalize();
    assert_eq!(
        s.oxi_tool_confirmation.len(),
        crate::settings::OXI_TOOLS.len()
    );
    assert_eq!(s.oxi_tool_confirmation.get("scratchpad"), Some(&false));
    assert_eq!(s.oxi_tool_confirmation.get("learn_rules"), Some(&false));
    assert_eq!(s.oxi_tool_confirmation.get("spawn_workers"), Some(&true));
    assert_eq!(s.oxi_tool_confirmation.get("delegate_task"), Some(&true));
    assert_eq!(s.oxi_tool_confirmation.get("team"), Some(&false));

    // Flipping `require_write_edit_approval` later no longer changes the written-down entries.
    s.require_write_edit_approval = true;
    assert!(!s.oxi_tool_asks("scratchpad"));
    assert!(!s.oxi_tool_asks("learn_rules"));

    // Legacy single `require_approval: false` migrates before oxi tool defaults are written.
    let legacy = r#"{
        "active_provider": "openai",
        "providers": {"openai": {"model_id": "gpt-4o-mini", "base_url": ""}},
        "system_prompt": "hi",
        "require_approval": false
    }"#;
    let mut s: AppSettings = serde_json::from_str(legacy).unwrap();
    s.normalize();
    assert!(!s.require_write_edit_approval);
    assert!(!s.require_bash_approval);
    assert!(!s.oxi_tool_asks("scratchpad"));
    assert!(!s.oxi_tool_asks("learn_rules"));
    assert!(s.oxi_tool_asks("spawn_workers"));
}

#[test]
fn disabled_providers_hide_configured_provider_without_losing_credentials() {
    let mut s = AppSettings::default();
    s.provider_mut(LlmProviderKind::OpenAi).api_key = "sk-test".into();
    let oauth = crate::oauth::OAuthStore::default();
    assert!(s.is_provider_enabled(LlmProviderKind::OpenAi));
    assert!(s.provider_is_configured(LlmProviderKind::OpenAi, &oauth));

    s.set_provider_enabled(LlmProviderKind::OpenAi, false);
    assert!(!s.is_provider_enabled(LlmProviderKind::OpenAi));
    assert!(!s.provider_is_configured(LlmProviderKind::OpenAi, &oauth));
    assert_eq!(s.provider(LlmProviderKind::OpenAi).api_key, "sk-test");

    // Idempotent disable and re-enable.
    s.set_provider_enabled(LlmProviderKind::OpenAi, false);
    assert_eq!(s.disabled_providers.len(), 1);
    s.set_provider_enabled(LlmProviderKind::OpenAi, true);
    assert!(s.is_provider_enabled(LlmProviderKind::OpenAi));
    assert!(s.provider_is_configured(LlmProviderKind::OpenAi, &oauth));
}

#[test]
fn a_work_tree_saved_with_and_without_a_trailing_slash_is_one_workspace() {
    let dir = std::env::temp_dir().join(format!("oxi-slash-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    let plain = dir.to_string_lossy().into_owned();
    let slashed = format!("{plain}/");
    let entry = |root: &str, pinned: &str, added_at| WorkspaceEntry {
        root_path: root.to_owned(),
        folded: false,
        pinned: vec![pinned.to_owned()],
        archived: Vec::new(),
        folded_groups: Vec::new(),
        added_at,
    };
    let mut s = AppSettings {
        workspaces: vec![
            entry(&plain, "a.jsonl", Some(200)),
            entry(&slashed, "b.jsonl", Some(100)),
        ],
        last_active_workspace_root_path: Some(slashed.clone()),
        ..AppSettings::default()
    };
    let config = crate::model::SessionConfig::from_provider(s.active_config());
    s.acp_workspace_preferences.insert(
        slashed.clone(),
        AcpWorkspacePreference {
            config,
            plan_mode: true,
        },
    );
    s.normalize();
    assert_eq!(s.workspaces.len(), 1);
    assert_eq!(s.workspaces[0].root_path, plain);
    assert_eq!(s.workspaces[0].pinned, ["a.jsonl", "b.jsonl"]);
    assert_eq!(
        s.workspaces[0].added_at,
        Some(100),
        "the earlier of the two"
    );
    assert_eq!(s.last_active_workspace_root_path.as_deref(), Some(&*plain));
    assert!(s.acp_workspace_preferences[&plain].plan_mode);
    assert!(!s.acp_workspace_preferences.contains_key(&slashed));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_project_saved_without_added_at_dates_from_its_folder() {
    let dir = std::env::temp_dir().join(format!("oxi-added-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    let meta = std::fs::metadata(&dir).unwrap();
    let made = super::migration::unix_secs(meta.created().or_else(|_| meta.modified()).unwrap());
    let mut s = AppSettings {
        workspaces: vec![WorkspaceEntry {
            root_path: dir.to_string_lossy().into_owned(),
            folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: Vec::new(),
            added_at: None,
        }],
        ..AppSettings::default()
    };
    s.normalize();
    assert_eq!(s.workspaces[0].added_at, Some(made));
    // Set once, it is kept as it is.
    s.workspaces[0].added_at = Some(42);
    s.normalize();
    assert_eq!(s.workspaces[0].added_at, Some(42));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn sidebar_sort_round_trips_and_defaults_to_last_activity() {
    assert_eq!(
        AppSettings::default().sidebar_sort,
        SidebarSort::LastActivity
    );
    let sort: SidebarSort = serde_json::from_value(serde_json::json!("date_created")).unwrap();
    assert_eq!(sort, SidebarSort::DateCreated);
    assert_eq!(
        serde_json::to_value(SidebarSort::LastActivity).unwrap(),
        "last_activity"
    );
    let sort: SidebarSort = serde_json::from_value(serde_json::json!("smart")).unwrap();
    assert_eq!(sort, SidebarSort::Smart);
}

#[test]
fn fold_keys_of_the_old_date_groups_are_dropped() {
    let dir = std::env::temp_dir().join(format!("oxi-folds-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = AppSettings {
        workspaces: vec![WorkspaceEntry {
            root_path: dir.to_string_lossy().into_owned(),
            folded: false,
            pinned: Vec::new(),
            archived: Vec::new(),
            folded_groups: vec!["today".into(), CHECKOUT_FOLD.into(), "older".into()],
            added_at: None,
        }],
        ..AppSettings::default()
    };
    s.normalize();
    assert_eq!(s.workspaces[0].folded_groups, [CHECKOUT_FOLD]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn settings_without_image_gen_load_with_defaults() {
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    let obj = value.as_object_mut().unwrap();
    obj.remove("image_gen");
    // An older file: one tool flag short (no `generate_image`).
    obj.insert("tools_enabled".into(), json!(vec![true; 22]));
    let (mut s, error) = AppSettings::from_current_value(value);
    assert!(error.is_none());
    assert!(s.unreadable.is_empty());
    assert_eq!(s.image_gen, crate::settings::ImageGenSettings::default());
    s.normalize();
    assert_eq!(s.tools_enabled.len(), ALL_TOOL_NAMES.len());
    let i = ALL_TOOL_NAMES
        .iter()
        .position(|n| *n == "generate_image")
        .unwrap();
    assert!(s.tools_enabled[i]);
}

#[test]
fn image_gen_round_trips_without_its_api_key() {
    let mut s = AppSettings::default();
    s.image_gen.target = crate::settings::ImageGenTarget::DirectUrl;
    s.image_gen.base_url = "http://100.121.160.28:8080/v1".into();
    s.image_gen.api_key = "sk-image-secret".into();
    let json = s.to_json_string().unwrap();
    assert!(!json.contains("sk-image-secret"));
    assert!(json.contains("\"direct_url\""));
    let (back, error) = AppSettings::from_current_value(serde_json::from_str(&json).unwrap());
    assert!(error.is_none());
    assert_eq!(back.image_gen.base_url, s.image_gen.base_url);
    assert!(back.image_gen.api_key.is_empty());
}

/// A `settings.json` written before the right sidebar existed: the git panel had its own keys.
fn settings_before_the_right_sidebar(git_open: bool, git_width: f32) -> serde_json::Value {
    json!({
        "active_provider": "openai",
        "providers": {"openai": {"model_id": "gpt-4o-mini", "base_url": ""}},
        "system_prompt": "hi",
        "sidebar_width": 200.0,
        "git_open": git_open,
        "git_width": git_width
    })
}

fn saved_json(settings: &AppSettings) -> serde_json::Value {
    serde_json::from_str(&settings.to_json_string().unwrap()).unwrap()
}

#[test]
fn the_first_launch_after_the_upgrade_opens_the_right_sidebar_on_explorer() {
    for git_open in [true, false] {
        let settings = load_from_value(settings_before_the_right_sidebar(git_open, 420.0));
        assert!(
            settings.right_sidebar_open,
            "the first launch after the upgrade opens it (git panel open: {git_open})"
        );
        assert_eq!(settings.right_sidebar_width, 420.0);
        assert_eq!(settings.right_sidebar_tab, RightSidebarTab::Explorer);

        let saved = saved_json(&settings);
        assert_eq!(saved["right_sidebar_open"], true);
        assert_eq!(saved["right_sidebar_width"], 420.0);
        assert_eq!(saved["right_sidebar_tab"], "explorer");
        assert!(saved.get("git_open").is_none(), "the old keys are dropped");
        assert!(saved.get("git_width").is_none(), "the old keys are dropped");
    }
}

#[test]
fn the_right_sidebar_migration_runs_once() {
    let mut settings = load_from_value(settings_before_the_right_sidebar(true, 420.0));
    settings.right_sidebar_open = false;
    settings.right_sidebar_width = 300.0;
    settings.right_sidebar_tab = RightSidebarTab::SourceControl;

    let again = load_from_value(saved_json(&settings));
    assert!(!again.right_sidebar_open, "closing it afterwards sticks");
    assert_eq!(again.right_sidebar_width, 300.0);
    assert_eq!(again.right_sidebar_tab, RightSidebarTab::SourceControl);
}

#[test]
fn search_is_remembered_as_the_right_sidebars_tab() {
    let mut settings = load_from_value(settings_before_the_right_sidebar(true, 420.0));
    settings.right_sidebar_tab = RightSidebarTab::Search;

    let saved = saved_json(&settings);
    assert_eq!(saved["right_sidebar_tab"], "search");
    let again = load_from_value(saved);
    assert_eq!(again.right_sidebar_tab, RightSidebarTab::Search);
}

/// What an oxi from before the Search tab does with `search`.
#[test]
fn a_right_sidebar_tab_this_version_does_not_know_leaves_the_other_settings() {
    let mut settings = load_from_value(settings_before_the_right_sidebar(true, 420.0));
    settings.theme_id = "my-theme".into();
    settings.right_sidebar_open = false;
    let mut file = saved_json(&settings);
    file["right_sidebar_tab"] = json!("from_a_newer_oxi");

    let settings = load_from_value(file);
    assert_eq!(settings.right_sidebar_tab, RightSidebarTab::Explorer);
    assert_eq!(settings.theme_id, "my-theme");
    assert!(!settings.right_sidebar_open);
    assert_eq!(settings.right_sidebar_width, 420.0);
    let saved = saved_json(&settings);
    assert_eq!(saved["right_sidebar_tab"], "from_a_newer_oxi", "kept too");
}

#[test]
fn a_fresh_install_starts_with_the_right_sidebar_closed() {
    let mut settings = AppSettings::default();
    settings.normalize();
    assert!(!settings.right_sidebar_open);
    assert_eq!(settings.right_sidebar_width, 360.0);
    assert_eq!(saved_json(&settings)["layout_v1_migrated"], true);
}

#[test]
fn a_carried_over_width_outside_the_sidebar_bounds_is_clamped() {
    let wide = load_from_value(settings_before_the_right_sidebar(true, 2000.0));
    assert_eq!(wide.right_sidebar_width, RIGHT_SIDEBAR_W_MAX);
    let narrow = load_from_value(settings_before_the_right_sidebar(true, 10.0));
    assert_eq!(narrow.right_sidebar_width, RIGHT_SIDEBAR_W_MIN);
}

#[test]
fn an_old_file_this_version_cannot_fully_read_still_moves_the_git_panel() {
    let mut value = settings_before_the_right_sidebar(false, 480.0);
    value["ui_density"] = json!("ultra-dense");
    let settings = load_from_value(value);
    assert!(settings.right_sidebar_open);
    assert_eq!(settings.right_sidebar_width, 480.0);
}

#[test]
fn the_removed_terminal_panels_settings_are_ignored_and_no_longer_saved() {
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    value["theme_id"] = json!("my-theme");
    value["terminal_open"] = json!(true);
    value["terminal_height"] = json!(420.0);

    let (_, error) = AppSettings::from_current_value(value.clone());
    assert!(error.is_none(), "{error:?}");
    let settings = load_from_value(value);
    assert_eq!(settings.theme_id, "my-theme");

    let saved = saved_json(&settings);
    assert!(saved.get("terminal_open").is_none());
    assert!(saved.get("terminal_height").is_none());
}

/// Settings left out of the file while empty: clearing one must not bring its old value back.
#[test]
fn cleared_lists_stay_cleared() {
    let file = serde_json::json!({
        "favorite_models": ["openai/x"],
        "pinned_projects": ["/p"],
        "assistant_hosts": ["mini"],
        "from_a_newer_oxi": 1,
    });
    let (mut s, _) = AppSettings::from_current_value(file);
    assert_eq!(s.favorite_models, ["openai/x"]);
    s.favorite_models.clear();
    s.pinned_projects.clear();
    s.set_primary_assistant_host(None);
    let saved: serde_json::Value = serde_json::from_str(&s.to_json_string().unwrap()).unwrap();
    for cleared in ["favorite_models", "pinned_projects", "assistant_hosts"] {
        assert!(saved.get(cleared).is_none(), "{cleared} came back");
    }
    assert_eq!(saved["from_a_newer_oxi"], 1, "still kept for the newer oxi");
}

#[test]
fn primary_assistant_host_round_trips_and_normalizes_local() {
    let mut s = AppSettings::default();
    assert!(s.primary_assistant_host.is_none());
    assert!(s.assistant_hub_host().is_none());
    let default_json = s.to_json_string().unwrap();
    assert!(
        !default_json.contains("primary_assistant_host"),
        "default omitted for backward compatibility"
    );

    s.set_primary_assistant_host(Some("  manus-mac-mini  ".into()));
    assert_eq!(s.assistant_hub_host(), Some("manus-mac-mini"));
    let json = s.to_json_string().unwrap();
    let (mut back, error) = AppSettings::from_current_value(serde_json::from_str(&json).unwrap());
    assert!(error.is_none());
    assert_eq!(back.assistant_hub_host(), Some("manus-mac-mini"));

    back.normalize();
    assert_eq!(back.assistant_hosts, ["manus-mac-mini"]);
    back.assistant_hosts.clear();
    back.primary_assistant_host = Some("LOCAL".into());
    back.normalize();
    assert!(back.primary_assistant_host.is_none());
    assert!(back.assistant_hub_host().is_none());

    back.primary_assistant_host = Some("   ".into());
    back.normalize();
    assert!(back.primary_assistant_host.is_none());
}
