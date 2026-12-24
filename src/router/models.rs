//! Which models of a provider the Router chooses from. Nothing to configure: subscriptions
//! offer the newest version of every line they advertise, and anything starred is always in.

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::bench::{is_newer, line_and_version};
use crate::agent::acp::config_options::{self, AcpConfigKind};
use crate::settings::{AppSettings, Billing, LlmProviderKind};

/// Model lists of subscriptions reached over HTTP, by provider slug. ACP agents' lists are
/// already kept by [`config_options`].
static HTTP_MODELS: Mutex<Option<BTreeMap<String, Vec<String>>>> = Mutex::new(None);

fn http_models_path() -> std::path::PathBuf {
    crate::app_dirs::data_dir().join("router-models.json")
}

fn read_http_models() -> BTreeMap<String, Vec<String>> {
    std::fs::read_to_string(http_models_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Providers whose whole list is covered by the plan, so the Router may use any of it.
/// OpenCode is left out: its list mixes in models billed per token.
fn offers_whole_list(settings: &AppSettings, kind: LlmProviderKind) -> bool {
    settings.router.billing(kind) == Billing::Subscription && kind != LlmProviderKind::OpenCodeAcp
}

/// Keep a freshly fetched model list for later sessions.
pub fn remember(settings: &AppSettings, kind: LlmProviderKind, models: &[String]) {
    if kind.is_acp() || models.is_empty() || !offers_whole_list(settings, kind) {
        return;
    }
    let mut known = HTTP_MODELS.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_with(read_http_models);
    if known.get(kind.slug()).is_some_and(|old| old == models) {
        return;
    }
    known.insert(kind.slug().to_string(), models.to_vec());
    let written = serde_json::to_vec_pretty(known)
        .map_err(|e| e.to_string())
        .and_then(|json| crate::fsutil::write_atomic(&http_models_path(), &json));
    if let Err(e) = written {
        log::warn!("could not save the Router's model list: {e}");
    }
}

/// `(id, name)` of every model the provider last advertised.
fn advertised(settings: &AppSettings, kind: LlmProviderKind) -> Vec<(String, String)> {
    if kind.is_acp() {
        let command = settings.provider(kind).effective_acp_command();
        return config_options::before_launch("", &command)
            .iter()
            .flat_map(|options| options.iter())
            .find(|o| o.is_model())
            .map(|o| match &o.kind {
                AcpConfigKind::Select { values, .. } => values
                    .iter()
                    .map(|v| (v.value.clone(), v.name.clone()))
                    .collect(),
                AcpConfigKind::Boolean(_) => Vec::new(),
            })
            .unwrap_or_default();
    }
    let mut known = HTTP_MODELS.lock().unwrap_or_else(|e| e.into_inner());
    known
        .get_or_insert_with(read_http_models)
        .get(kind.slug())
        .into_iter()
        .flatten()
        .map(|id| (id.clone(), id.clone()))
        .collect()
}

/// The newest version of each line the Router knows how to rate.
fn newest_of_each_line(models: Vec<(String, String)>) -> Vec<String> {
    let mut lines: Vec<(String, Vec<u32>, String)> = Vec::new();
    for (id, _) in models {
        // `default` stands for one of the others. Orchestrators run several agents for one
        // answer, and Fable can bill past the plan, so both need a star.
        let lower = id.to_ascii_lowercase();
        if matches!(lower.as_str(), "default" | "auto")
            || lower.contains("orchestrator")
            || lower.contains("fable")
            || !super::catalog::is_known(&id)
        {
            continue;
        }
        let (line, version) = line_and_version(&id);
        match lines.iter_mut().find(|(l, ..)| *l == line) {
            Some(known) if is_newer(&version, &known.1) => *known = (line, version, id),
            Some(_) => {}
            None => lines.push((line, version, id)),
        }
    }
    lines.into_iter().map(|(_, _, id)| id).collect()
}

/// Every model the Router may pick from `kind`: starred ones first, then the provider's
/// selected model, then the rest of a subscription's current models.
pub fn candidates(settings: &AppSettings, kind: LlmProviderKind) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |id: &str| {
        let id = id.trim();
        if !id.is_empty() && !out.iter().any(|o| o == id) {
            out.push(id.to_string());
        }
    };
    let prefix = format!("{}/", kind.slug());
    for key in &settings.favorite_models {
        if let Some(id) = key.strip_prefix(&prefix) {
            add(id);
        }
    }
    add(&settings.provider(kind).model_id);
    if offers_whole_list(settings, kind) {
        let mut newest = newest_of_each_line(advertised(settings, kind));
        // Claude Code takes these aliases before it has ever advertised a list.
        if newest.is_empty() && kind == LlmProviderKind::ClaudeCodeAcp {
            newest = ["opus", "sonnet", "haiku"].map(String::from).to_vec();
        }
        newest.iter().for_each(|id| add(id));
    }
    // `default` only repeats another entry once the real names are known.
    if out.len() > 1 {
        out.retain(|id| id != "default");
    }
    out
}

/// What the provider calls a model, else its id.
pub fn display_names(settings: &AppSettings, kind: LlmProviderKind) -> BTreeMap<String, String> {
    advertised(settings, kind)
        .into_iter()
        .filter(|(_, name)| !name.trim().is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_version_of_each_line_is_offered() {
        let list = |ids: &[&str]| {
            newest_of_each_line(
                ids.iter()
                    .map(|id| (id.to_string(), id.to_string()))
                    .collect(),
            )
        };
        assert_eq!(
            list(&[
                "gpt-6.3-astra",
                "gpt-6.2-astra",
                "gpt-6.1-sol",
                "gpt-6.2-sol",
                "gpt-6-luna",
                "gpt-5.6-luna"
            ]),
            ["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6-luna"]
        );
        assert_eq!(
            list(&[
                "default",
                "opus",
                "claude-opus-5",
                "fable",
                "haiku",
                "claude-haiku-4-5-20251001"
            ]),
            ["opus", "haiku"]
        );
        assert_eq!(
            list(&["gemini-4-neon", "gemini-helium", "gemini-pro-orchestrator"]),
            ["gemini-4-neon", "gemini-helium"]
        );
    }

    #[test]
    fn metered_providers_only_offer_the_selected_and_starred_models() {
        let mut s = AppSettings::default();
        let k = LlmProviderKind::OpenRouter;
        s.provider_mut(k).model_id = "a/one".into();
        s.favorite_models = vec!["openrouter/b/two".into(), "codexacp/gpt-6.2-sol".into()];
        remember(&s, k, &["c/three".into()]);
        assert_eq!(candidates(&s, k), ["b/two", "a/one"]);
        assert!(candidates(&s, LlmProviderKind::CodexAcp).contains(&"gpt-6.2-sol".to_string()));
        let claude = candidates(&s, LlmProviderKind::ClaudeCodeAcp);
        assert!(claude.contains(&"opus".to_string()) && !claude.contains(&"default".to_string()));
    }

    #[test]
    fn subscription_lists_over_http_are_remembered() {
        let mut s = AppSettings::default();
        let k = LlmProviderKind::OpenCodeGo;
        s.provider_mut(k).model_id = "glm-5.3".into();
        remember(
            &s,
            k,
            &["glm-5.3".into(), "kimi-k3.1-pro".into(), "glm-5.2".into()],
        );
        assert_eq!(candidates(&s, k), ["glm-5.3", "kimi-k3.1-pro"]);
    }
}
