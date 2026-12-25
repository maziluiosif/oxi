//! Keep API keys and tokens out of chat messages.
//!
//! A key pasted into the composer would be sent to the model (and kept in the chat
//! history). When the whole message is a provider key oxi knows, it is saved to that
//! provider instead, the way the "needs an API key" banner asks for. Any other key or
//! token in a message holds the send once with a warning; sending the same text again
//! goes ahead.

use std::hash::{Hash, Hasher};

use crate::settings::LlmProviderKind;

use super::OxiApp;

/// A key or token found in a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyHit {
    /// What it looks like, for the notice ("an OpenRouter API key").
    pub what: &'static str,
    /// The provider it can be saved to, when oxi can tell.
    pub provider: Option<LlmProviderKind>,
}

/// Characters that make up a key; anything else separates tokens.
fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// Classify one token. Prefixes are the published ones; the length floors keep placeholders
/// like `sk-...` or `ghp_xxx` in docs and code from tripping it.
fn classify(token: &str) -> Option<KeyHit> {
    let hit = |what, provider| Some(KeyHit { what, provider });
    let len = token.len();
    if token.starts_with("sk-or-") && len >= 40 {
        return hit("an OpenRouter API key", Some(LlmProviderKind::OpenRouter));
    }
    if token.starts_with("sk-ant-") && len >= 40 {
        return hit("an Anthropic API key", None);
    }
    if token.starts_with("sk-") && len >= 40 {
        return hit("an OpenAI API key", Some(LlmProviderKind::OpenAi));
    }
    if ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"]
        .iter()
        .any(|p| token.starts_with(p))
        && len >= 36
    {
        return hit("a GitHub token", None);
    }
    if token.starts_with("hf_") && len >= 34 {
        return hit("a Hugging Face token", None);
    }
    if token.starts_with("AIza") && len == 39 {
        return hit("a Google API key", None);
    }
    if ["xoxb-", "xoxp-", "xoxa-", "xoxs-"]
        .iter()
        .any(|p| token.starts_with(p))
        && len >= 24
    {
        return hit("a Slack token", None);
    }
    if (token.starts_with("AKIA") || token.starts_with("ASIA"))
        && len == 20
        && token[4..]
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return hit("an AWS access key", None);
    }
    None
}

/// The first key or token in `text`, and whether it is the whole message.
pub(crate) fn find_key(text: &str) -> Option<(KeyHit, bool)> {
    let trimmed = text.trim();
    if trimmed.contains("PRIVATE KEY-----") {
        let what = KeyHit {
            what: "a private key",
            provider: None,
        };
        return Some((what, false));
    }
    trimmed
        .split(|c: char| !is_key_char(c))
        .find_map(classify)
        .map(|hit| (hit, trimmed.chars().all(is_key_char)))
}

fn text_fingerprint(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl OxiApp {
    /// Run before a send. Returns true when the send should stop here: a bare provider key
    /// was saved to its provider, or the message holds a key and this is the first try.
    pub(crate) fn guard_keys_in_composer(&mut self) -> bool {
        let input = self.current_composer().input.clone();
        let Some((hit, whole)) = find_key(&input) else {
            self.current_composer_mut().key_warned = None;
            return false;
        };
        let attachments = !self.current_composer().pending_images.is_empty()
            || !self.current_composer().pending_texts.is_empty();
        if let (true, false, Some(kind)) = (whole, attachments, hit.provider)
            && self.key_fits_provider(kind)
        {
            self.save_pasted_key(kind, input.trim());
            return true;
        }
        let fingerprint = text_fingerprint(&input);
        if self.current_composer().key_warned == Some(fingerprint) {
            self.current_composer_mut().key_warned = None;
            return false;
        }
        self.current_composer_mut().key_warned = Some(fingerprint);
        self.notify_composer(format!(
            "This message has what looks like {}. The model would see it. Remove it, or send \
             again to send it anyway.",
            hit.what
        ));
        true
    }

    /// Only save a key where it will be used: the OpenAI-compatible provider pointed at a
    /// custom server keeps whatever token that server wants.
    fn key_fits_provider(&self, kind: LlmProviderKind) -> bool {
        let base_url = self
            .conv
            .settings
            .provider(kind)
            .base_url
            .trim()
            .to_ascii_lowercase();
        match kind {
            LlmProviderKind::OpenAi => base_url.is_empty() || base_url.contains("api.openai.com"),
            _ => true,
        }
    }

    fn save_pasted_key(&mut self, kind: LlmProviderKind, key: &str) {
        self.conv.settings.provider_mut(kind).api_key = key.to_string();
        // A provider that could not send yet switches to the one that now can.
        let switched = !self.active_provider_ready() && self.conv.settings.active_provider != kind;
        if switched {
            self.set_active_session_provider(kind);
        }
        self.save_settings_quietly();
        // A model list that failed for want of a key would otherwise stay failed: the
        // composer only loads it again when nothing is cached.
        if !self
            .conv
            .fetched_models
            .get(&kind)
            .is_some_and(|f| f.loading)
        {
            self.conv.fetched_models.remove(&kind);
        }
        self.current_composer_mut().input.clear();
        self.current_composer_mut().key_warned = None;
        let label = kind.label();
        self.notify_composer(if switched {
            format!("Saved your {label} key and switched to {label}. It was not sent to the chat.")
        } else {
            format!("Saved your {label} key in the keychain. It was not sent to the chat.")
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up key: a real prefix padded with `x`. Built at run time so no key-shaped
    /// string sits in the source, where secret scanners would flag it.
    fn fake_key(prefix: &str) -> String {
        format!("{prefix}{}", "x".repeat(48))
    }

    fn app() -> OxiApp {
        crate::secrets::use_mock_store();
        OxiApp::new()
    }

    #[test]
    fn known_keys_are_recognised() {
        assert_eq!(
            find_key(&fake_key("sk-or-v1-")),
            Some((
                KeyHit {
                    what: "an OpenRouter API key",
                    provider: Some(LlmProviderKind::OpenRouter)
                },
                true
            ))
        );
        assert_eq!(
            find_key(&fake_key("sk-proj-")).map(|(h, _)| h.provider),
            Some(Some(LlmProviderKind::OpenAi))
        );
        let gh = format!("use {} for the API", fake_key("ghp_"));
        assert_eq!(
            find_key(&gh).map(|(h, w)| (h.what, w)),
            Some(("a GitHub token", false))
        );
        assert!(find_key(&format!("AKIA{}", "X".repeat(16))).is_some());
        assert!(find_key("-----BEGIN OPENSSH PRIVATE KEY-----\nabc").is_some());
    }

    #[test]
    fn placeholders_and_ordinary_text_pass() {
        for text in [
            "set OPENAI_API_KEY=sk-... and run it",
            "the token looks like ghp_xxx",
            "rename sk-button-primary to sk-btn",
            "fix the flaky test in hf_loader.rs",
            "AKIA is the AWS access key prefix",
            "",
        ] {
            assert_eq!(find_key(text), None, "{text}");
        }
    }

    #[test]
    fn a_bare_provider_key_is_saved_not_sent() {
        let mut app = app();
        let key = fake_key("sk-or-v1-");
        // The model list had failed for want of a key.
        app.conv.fetched_models.insert(
            LlmProviderKind::OpenRouter,
            crate::app::state::FetchedModels {
                error: Some("Set an API key to list models.".into()),
                ..Default::default()
            },
        );
        app.current_composer_mut().input = format!("  {key}\n");
        assert!(app.guard_keys_in_composer());
        // ...and is loaded again with the new key.
        assert!(
            !app.conv
                .fetched_models
                .contains_key(&LlmProviderKind::OpenRouter)
        );
        assert_eq!(
            app.conv
                .settings
                .provider(LlmProviderKind::OpenRouter)
                .api_key,
            key
        );
        assert!(app.current_composer().input.is_empty());
        assert!(app.current_composer().notice.is_some());
        // Tests share one settings dir: don't leave a key behind for the others.
        app.conv
            .settings
            .provider_mut(LlmProviderKind::OpenRouter)
            .api_key
            .clear();
        app.save_settings_quietly();
    }

    #[test]
    fn a_key_inside_a_message_holds_the_first_send_only() {
        let mut app = app();
        // Tests share one settings dir; start from no key whatever another test saved.
        app.conv
            .settings
            .provider_mut(LlmProviderKind::OpenRouter)
            .api_key
            .clear();
        app.current_composer_mut().input =
            format!("my key is {}, why does it fail?", fake_key("sk-or-v1-"));
        assert!(app.guard_keys_in_composer(), "first send is held");
        assert!(app.current_composer().notice.is_some());
        assert!(
            app.conv
                .settings
                .provider(LlmProviderKind::OpenRouter)
                .api_key
                .is_empty(),
            "nothing saved from a sentence"
        );
        assert!(!app.guard_keys_in_composer(), "sending again goes ahead");
        app.current_composer_mut().input.push('!');
        assert!(app.guard_keys_in_composer(), "edited text warns again");
    }

    #[test]
    fn an_openai_key_is_not_saved_over_a_custom_server() {
        let mut app = app();
        app.conv
            .settings
            .provider_mut(LlmProviderKind::OpenAi)
            .base_url = "http://localhost:8080/v1".into();
        let key = fake_key("sk-proj-");
        app.current_composer_mut().input = key.clone();
        assert!(app.guard_keys_in_composer(), "held with a warning instead");
        assert!(
            app.conv
                .settings
                .provider(LlmProviderKind::OpenAi)
                .api_key
                .is_empty()
        );
        assert_eq!(app.current_composer().input, key);
    }

    #[test]
    fn plain_messages_send() {
        let mut app = app();
        app.current_composer_mut().input = "explain the reporting module".into();
        assert!(!app.guard_keys_in_composer());
    }
}
