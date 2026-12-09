//! Shared provider grouping and presentation metadata used by settings and chat.

use crate::settings::LlmProviderKind;

/// Provider groups keep selectors skimmable.
pub(in crate::app) const PROVIDER_GROUPS: &[(&str, &[LlmProviderKind])] = &[
    (
        "Automatic",
        &[LlmProviderKind::Router, LlmProviderKind::Orchestrator],
    ),
    (
        "Local / self-hosted",
        &[
            LlmProviderKind::LocalHf,
            LlmProviderKind::RemoteHf,
            LlmProviderKind::Ollama,
            LlmProviderKind::LmStudio,
            LlmProviderKind::LlamaCpp,
        ],
    ),
    (
        "Hosted APIs",
        &[
            LlmProviderKind::OpenAi,
            LlmProviderKind::OpenRouter,
            LlmProviderKind::AzureOpenAi,
            LlmProviderKind::CustomAnthropic,
            LlmProviderKind::GptCodex,
            LlmProviderKind::OpenCodeGo,
            LlmProviderKind::MetaMuse,
        ],
    ),
    (
        "Coding agents",
        &[
            LlmProviderKind::ClaudeCodeAcp,
            LlmProviderKind::CursorAcp,
            LlmProviderKind::CodexAcp,
            LlmProviderKind::MuseCodeAcp,
            LlmProviderKind::CopilotAcp,
            LlmProviderKind::OpenCodeAcp,
            LlmProviderKind::AntigravityAcp,
        ],
    ),
];

pub(super) fn provider_blurb(kind: LlmProviderKind) -> &'static str {
    match kind {
        LlmProviderKind::LocalHf => {
            "Download open models from Hugging Face and run them on this computer. No account needed."
        }
        LlmProviderKind::RemoteHf => {
            "Download open models from Hugging Face and run them on a server you reach over SSH."
        }
        LlmProviderKind::Ollama => {
            "Talk to a local or LAN Ollama server (OpenAI-compatible /v1 API)."
        }
        LlmProviderKind::LmStudio => "Talk to a local or LAN LM Studio server (OpenAI-compatible).",
        LlmProviderKind::LlamaCpp => {
            "Talk to a llama.cpp llama-server (or vLLM, TabbyAPI, …) that you run yourself."
        }
        LlmProviderKind::OpenAi => "Any OpenAI-compatible Chat Completions endpoint.",
        LlmProviderKind::OpenRouter => "OpenRouter multi-model router.",
        LlmProviderKind::AzureOpenAi => "Azure OpenAI deployment endpoint.",
        LlmProviderKind::CustomAnthropic => "Any Anthropic Messages-compatible endpoint.",
        LlmProviderKind::GptCodex => "ChatGPT / Codex via OAuth or OpenAI API-key fallback.",
        LlmProviderKind::OpenCodeGo => "OpenCode Go subscription endpoint.",
        LlmProviderKind::MetaMuse => "Meta Model API (Muse Wonder, Muse Spark), pay-as-you-go key.",
        LlmProviderKind::ClaudeCodeAcp => {
            "Drive the official Claude Code CLI (`claude`) directly over its native stream-json protocol."
        }
        LlmProviderKind::CursorAcp => {
            "Drive the installed Cursor CLI through its built-in Agent Client Protocol server."
        }
        LlmProviderKind::CodexAcp => {
            "Drive the official OpenAI Codex CLI directly over `codex app-server`."
        }
        LlmProviderKind::MuseCodeAcp => {
            "Drive Meta's Muse Code CLI (your Muse Code subscription) through the community muse-acp adapter."
        }
        LlmProviderKind::CopilotAcp => {
            "Drive GitHub Copilot CLI (your Copilot plan) through its built-in Agent Client Protocol server."
        }
        LlmProviderKind::OpenCodeAcp => {
            "Drive the OpenCode CLI (any provider it is logged into, free models included) through its built-in Agent Client Protocol server."
        }
        LlmProviderKind::AntigravityAcp => {
            "Drive Google Antigravity through its official native Agent Client Protocol server."
        }
        LlmProviderKind::Orchestrator => {
            "Talk to one lead agent; it hands work to agents on your other subscriptions, in parallel work trees when several edit, follows them and merges their changes."
        }
        LlmProviderKind::Router => {
            "Picks a provider, model and effort per turn from the ones you configured, using subscription quota, spend and task difficulty."
        }
    }
}
