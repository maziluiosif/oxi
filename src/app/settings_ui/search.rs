//! Settings search: a small hand-kept index of every setting, so "wrap", "sleep" or "token"
//! finds the page and card it lives on without the user knowing where oxi filed it.

use crate::settings::LlmProviderKind;

use super::super::state::SettingsTab;

/// Where a search hit leads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsTarget {
    /// A page, scrolled to the card (or caption) titled `card` when there is one.
    Page {
        tab: SettingsTab,
        card: Option<&'static str>,
    },
    /// The Models & providers page showing `kind` (`None`: the provider form already open,
    /// see `go_to_settings_target`), scrolled to `card` when there is one.
    Provider {
        kind: Option<LlmProviderKind>,
        card: Option<&'static str>,
    },
}

pub(super) struct SettingsHit {
    pub label: &'static str,
    /// "Page › Card" breadcrumb shown under the label.
    pub page: &'static str,
    pub card: Option<&'static str>,
    /// Specific row or disclosure title to reveal when it differs from `card`.
    pub reveal: Option<&'static str>,
    pub target: SettingsTarget,
}

/// (page, section title as painted by `settings_card_header` — or a folded group's or a row's
/// title, which a search hit also reveals — setting label,
/// extra words people search for).
type Entry = (SettingsTab, &'static str, &'static str, &'static str);

const ENTRIES: &[Entry] = &[
    // Image generation
    (
        SettingsTab::ImageGen,
        "Image generation",
        "Enable image generation",
        "image picture diffusion flux mflux dall-e gpt-image draw generate",
    ),
    (
        SettingsTab::ImageGen,
        "Image generation",
        "Image source",
        "gateway tailscale lan ssh cli mflux server url endpoint",
    ),
    (
        SettingsTab::ImageGen,
        "Defaults",
        "Image model, size and steps",
        "flux2 klein z-image resolution steps",
    ),
    (
        SettingsTab::ImageGen,
        "Quick test",
        "Generate test image",
        "image try preview",
    ),
    // Server
    (
        SettingsTab::Server,
        "Run the oxi server",
        "Start at login and keep running",
        "daemon background service launchagent systemd remote ssh",
    ),
    (
        SettingsTab::Server,
        "Phone access",
        "Allow phones to connect",
        "android mobile pair qr tailscale token",
    ),
    (
        SettingsTab::Server,
        "Phone access",
        "Also allow phones on my local network",
        "lan wifi local network phone android",
    ),
    // Prompts
    (
        SettingsTab::Prompts,
        "System prompt",
        "System prompt",
        "instructions persona agent",
    ),
    (
        SettingsTab::Prompts,
        "Agent system prompt",
        "Include project AGENTS.md",
        "agents md rules context",
    ),
    (
        SettingsTab::Prompts,
        "Agent system prompt",
        "Include .oxi/rules and .cursor/rules",
        "rules cursor context",
    ),
    (
        SettingsTab::Prompts,
        "Commit message prompt",
        "Commit message prompt",
        "git generate",
    ),
    (
        SettingsTab::Prompts,
        "Commit messages & chat titles",
        "Name new chats with this model",
        "chat title naming",
    ),
    (
        SettingsTab::Prompts,
        "Commit messages & chat titles",
        "Helper model provider",
        "commit message title provider model",
    ),
    // Tools
    (
        SettingsTab::Agent,
        "Built-in tools",
        "Enabled tools",
        "read grep find ls bash edit write delete move mkdir diagnostics web_search web_fetch codebase_search task todo_write scratchpad git_status git_diff delegate_task task_status task_cancel generate_image",
    ),
    (
        SettingsTab::Agent,
        "Computer use",
        "Let agents use the desktop",
        "agent-desktop accessibility automation screen click apps",
    ),
    (
        SettingsTab::Agent,
        "Web search",
        "Web search backend",
        "searxng duckduckgo bing internet",
    ),
    // Connectors
    (
        SettingsTab::Connectors,
        "Your connectors",
        "MCP servers",
        "model context protocol stdio http server custom configure edit env token bw_session",
    ),
    (
        SettingsTab::Connectors,
        "Browse",
        "Browse connectors",
        "marketplace catalog registry integrations apps plugins gmail google drive calendar bitwarden composio zapier slack notion github linear figma stripe sentry",
    ),
    // Permissions
    (
        SettingsTab::Permissions,
        "Approvals",
        "File changes",
        "ask approval permission confirm write edit auto",
    ),
    (
        SettingsTab::Permissions,
        "Approvals",
        "Shell commands",
        "ask approval permission confirm bash command shell auto",
    ),
    (
        SettingsTab::Permissions,
        "Approvals",
        "Always allowed commands",
        "allowlist bash whitelist",
    ),
    (
        SettingsTab::Permissions,
        "Approvals",
        "Always allowed workspace tools",
        "allowlist workspace tools approve",
    ),
    (
        SettingsTab::Permissions,
        "Built-in tool permissions",
        "Assistant's work in projects",
        "assistant tasks approval permission auto ask project chats start_work",
    ),
    (
        SettingsTab::Permissions,
        "Built-in tool permissions",
        "Built-in tool permissions",
        "ask before oxi tools confirmation approval permission mcp orchestrator delegation notes chat evidence auto assistant allow all",
    ),
    (
        SettingsTab::Permissions,
        "Limits",
        "Max tool calls per run",
        "limit loop",
    ),
    (
        SettingsTab::Permissions,
        "Limits",
        "Bash timeout cap (seconds)",
        "seconds limit",
    ),
    (
        SettingsTab::Permissions,
        "Limits",
        "Max ACP agents running",
        "limit external agents",
    ),
    (
        SettingsTab::Permissions,
        "Limits",
        "Stop idle ACP agents after (minutes)",
        "idle reaper minutes",
    ),
    // GitHub
    (
        SettingsTab::GitHub,
        "Commit identity",
        "Author name and email",
        "git user commit identity",
    ),
    (
        SettingsTab::GitHub,
        "GitHub authentication",
        "GitHub username",
        "account login handle",
    ),
    (
        SettingsTab::GitHub,
        "GitHub authentication",
        "Personal access token",
        "pat token login username account",
    ),
    (
        SettingsTab::GitHub,
        "System Git",
        "Use system Git for push, pull, and fetch",
        "git executable ssh remote libgit2 native engine",
    ),
    (
        SettingsTab::GitHub,
        "System Git",
        "Git executable",
        "git path binary cli",
    ),
    // Voice
    (
        SettingsTab::Voice,
        "Dictation",
        "Enable dictation",
        "microphone mic voice speech",
    ),
    (
        SettingsTab::Voice,
        "Dictation",
        "Engine",
        "whisper claude codex chatgpt dictation voice",
    ),
    (
        SettingsTab::Voice,
        "Dictation",
        "Keep model loaded after use",
        "memory whisper",
    ),
    (
        SettingsTab::Voice,
        "Dictation",
        "Dictation language",
        "language auto",
    ),
    (
        SettingsTab::Voice,
        "Whisper model",
        "Whisper model",
        "speech download model",
    ),
    // Editor
    (
        SettingsTab::Editor,
        "Text",
        "Editor font size",
        "zoom text code points",
    ),
    (SettingsTab::Editor, "Layout", "Word wrap", "wrap lines"),
    (
        SettingsTab::Editor,
        "Layout",
        "Indent wrapped lines",
        "wrap indent",
    ),
    (SettingsTab::Editor, "Layout", "Minimap", "overview"),
    (
        SettingsTab::Editor,
        "Layout",
        "Scroll past end",
        "scrolling",
    ),
    (
        SettingsTab::Editor,
        "Editing",
        "Auto complete",
        "completion suggestions",
    ),
    (
        SettingsTab::Editor,
        "Editing",
        "Highlight current line",
        "caret line",
    ),
    (
        SettingsTab::Editor,
        "Editing",
        "Draw white space",
        "whitespace tabs spaces invisibles",
    ),
    (
        SettingsTab::Editor,
        "On save",
        "Trim trailing white space",
        "whitespace save",
    ),
    (
        SettingsTab::Editor,
        "On save",
        "Ensure newline at end of file",
        "eof save",
    ),
    // Terminal
    (
        SettingsTab::Editor,
        "Terminal",
        "Shell",
        "terminal zsh bash powershell wsl cmd login",
    ),
    // Appearance
    (
        SettingsTab::Appearance,
        "Appearance",
        "Theme",
        "dark light color sublime mariana midnight",
    ),
    (
        SettingsTab::Appearance,
        "Appearance",
        "Interface font",
        "typeface inter",
    ),
    (
        SettingsTab::Appearance,
        "Appearance",
        "Code font",
        "monospace typeface jetbrains",
    ),
    (
        SettingsTab::Appearance,
        "Appearance",
        "Text size",
        "zoom density scale ui",
    ),
    (
        SettingsTab::Appearance,
        "Chat",
        "Tool calls",
        "minimal balanced expanded pills",
    ),
    (
        SettingsTab::Appearance,
        "Chat",
        "Chat width",
        "column message",
    ),
    (
        SettingsTab::Appearance,
        "Chat",
        "Collapse other projects when switching",
        "sidebar fold focus active project",
    ),
    (
        SettingsTab::Appearance,
        "While agents work",
        "Notify me in the background",
        "notification desktop alert",
    ),
    (
        SettingsTab::Appearance,
        "While agents work",
        "Keep the computer awake while an agent works",
        "sleep caffeinate power",
    ),
    (
        SettingsTab::Appearance,
        "While agents work",
        "Send follow-ups into the running response",
        "steer queue follow up interrupt mid-turn",
    ),
    (
        SettingsTab::Appearance,
        "Assistant hub",
        "Primary assistant host",
        "assistant hub primary fallback standby failover cron global shared remote server mac mini schedule memory sync",
    ),
    // Storage
    (
        SettingsTab::Storage,
        "Disk usage",
        "Disk usage",
        "storage space disk full clean free cache logs adapters evidence images",
    ),
    (
        SettingsTab::Storage,
        "Settings backup",
        "Export settings",
        "backup export move another computer sync json",
    ),
    (
        SettingsTab::Storage,
        "Settings backup",
        "Import settings",
        "restore backup import json",
    ),
    // About
    (
        SettingsTab::About,
        "Updates",
        "Install updates automatically",
        "update version release check",
    ),
    (
        SettingsTab::About,
        "Diagnostics",
        "Diagnostics",
        "activity log logs debug config folder copy",
    ),
    (
        SettingsTab::About,
        "Keyboard shortcuts",
        "Keyboard shortcuts",
        "keybindings hotkeys keys",
    ),
    (
        SettingsTab::About,
        "Bundled font licenses",
        "Bundled font licenses",
        "ofl ufl legal fonts credits",
    ),
];

/// Settings inside the provider forms and the Router page: (provider, card, label, keywords).
/// `None` is any provider's form; those cards are shared by every provider kind.
type ProviderEntry = (
    Option<LlmProviderKind>,
    &'static str,
    &'static str,
    &'static str,
);

const PROVIDER_ENTRIES: &[ProviderEntry] = &[
    (None, "Model", "Model id", "model name"),
    (None, "Model", "Context window", "tokens context length"),
    (
        None,
        "Model",
        "Thinking / reasoning level",
        "reasoning effort thinking",
    ),
    (None, "Connection", "Base URL", "endpoint url host server"),
    (
        None,
        "Connection",
        "API key / token",
        "api key secret credentials keychain",
    ),
    (
        None,
        "Connection",
        "Accept self-signed TLS certificates",
        "tls ssl certificate insecure https",
    ),
    (
        None,
        "Connection",
        "Agent command",
        "acp npx command launch",
    ),
    (
        None,
        "Connection",
        "This machine / Network / SSH tunnel",
        "ssh remote host tunnel tailscale lan network port compute target server address test detect",
    ),
    (
        Some(LlmProviderKind::OpenRouter),
        "OpenRouter headers",
        "OpenRouter headers (HTTP-Referer & X-Title)",
        "openrouter headers referer title ranking",
    ),
    (
        Some(LlmProviderKind::GptCodex),
        "Sign-in",
        "ChatGPT / Codex OAuth sign-in",
        "oauth login browser chatgpt codex account",
    ),
    (
        Some(LlmProviderKind::LocalHf),
        "Advanced",
        "Local HF runtime (port, context, GPU layers)",
        "local hf llama-server port context tokens gpu layers gguf",
    ),
    (
        Some(LlmProviderKind::Orchestrator),
        "Lead",
        "Lead agent",
        "orchestrator lead model main agent",
    ),
    (
        Some(LlmProviderKind::Orchestrator),
        "Lead",
        "Lead model",
        "orchestrator lead model override",
    ),
    (
        Some(LlmProviderKind::Orchestrator),
        "Lead",
        "Workers at once",
        "orchestrator parallel workers limit",
    ),
    (
        Some(LlmProviderKind::Orchestrator),
        "Team",
        "Team",
        "orchestrator workers subscriptions models notes",
    ),
    (
        Some(LlmProviderKind::Orchestrator),
        "Tool permissions",
        "Tool permissions",
        "orchestrator approval permission confirmation oxi tools spawn_workers merge_worker message_worker stop_worker worker_status worker_diff team auto ask",
    ),
    (
        Some(LlmProviderKind::Router),
        "Advanced",
        "Default routing strategy",
        "router strategy jev classification",
    ),
    (
        Some(LlmProviderKind::Router),
        "Advanced",
        "Use Jev to classify tasks",
        "router jev classifier openrouter multilingual",
    ),
    (
        Some(LlmProviderKind::Router),
        "Advanced",
        "Subscription reserve",
        "router quota",
    ),
    (
        Some(LlmProviderKind::Router),
        "Advanced",
        "Monthly pay-per-use budget",
        "router budget cost spend",
    ),
    (
        Some(LlmProviderKind::Router),
        "Advanced",
        "Continue with another provider when quota is reached",
        "router failover switch",
    ),
    (
        Some(LlmProviderKind::Router),
        "Advanced",
        "Wait for quota to reset when every provider is out",
        "router wait quota reset",
    ),
    (
        Some(LlmProviderKind::Router),
        "Advanced",
        "Billing per provider",
        "router subscription pay per use local plan",
    ),
    (
        Some(LlmProviderKind::ClaudeCodeAcp),
        "CLI & account",
        "Read subscription usage",
        "claude usage quota limits subscription /usage",
    ),
    (
        Some(LlmProviderKind::CodexAcp),
        "CLI & account",
        "Read subscription usage",
        "codex usage quota limits subscription /status",
    ),
    (
        Some(LlmProviderKind::AntigravityAcp),
        "CLI & account",
        "Read subscription usage",
        "antigravity agy usage quota limits subscription /usage",
    ),
    (
        Some(LlmProviderKind::Router),
        "Usage & quota",
        "Usage & quota",
        "router claude codex antigravity agy usage quota limits",
    ),
    (
        Some(LlmProviderKind::Router),
        "Models",
        "Preferred models",
        "router providers enabled candidates star favorite preferred priority",
    ),
];

pub(super) fn tab_title(tab: SettingsTab) -> &'static str {
    match tab {
        SettingsTab::Providers => "Providers",
        SettingsTab::ImageGen => "Image generation",
        SettingsTab::Prompts => "Prompts",
        SettingsTab::Agent => "Tools",
        SettingsTab::Connectors => "Connectors",
        SettingsTab::Permissions => "Permissions",
        SettingsTab::GitHub => "Git & GitHub",
        SettingsTab::Voice => "Voice",
        SettingsTab::Editor => "Editor & terminal",
        SettingsTab::Appearance => "General",
        SettingsTab::Server => "Server & phone",
        SettingsTab::Storage => "Storage",
        SettingsTab::About => "About",
    }
}

/// Every hit whose words contain all of the query's words, best first: a label that starts
/// with the query beats one that merely mentions it, which beats a keyword-only match.
pub(super) fn search(query: &str) -> Vec<SettingsHit> {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let matches = |haystack: &str| terms.iter().all(|t| haystack.contains(t.as_str()));

    let mut hits: Vec<(u8, SettingsHit)> = Vec::new();
    for &(tab, card, label, keywords) in ENTRIES {
        let page = tab_title(tab);
        let haystack = format!("{label} {card} {page} {keywords}").to_lowercase();
        if !matches(&haystack) {
            continue;
        }
        hits.push((
            rank(label, &terms),
            SettingsHit {
                label,
                page,
                card: (card != label).then_some(card),
                reveal: Some(if label == "Enabled tools" {
                    "Enabled tools"
                } else {
                    card
                }),
                target: SettingsTarget::Page {
                    tab,
                    card: Some(card),
                },
            },
        ));
    }
    for info in crate::settings::OXI_TOOLS {
        if info.group == crate::settings::OxiToolGroup::Assistant {
            continue;
        }
        let page = tab_title(SettingsTab::Permissions);
        let group = info.group.label();
        let haystack = format!(
            "{} {} {} {} Built-in tool permissions confirmation approval permission mcp auto ask {}",
            info.name, info.label, info.description, group, page
        )
        .to_lowercase();
        if matches(&haystack) {
            hits.push((
                rank(info.name, &terms).min(rank(info.label, &terms)),
                SettingsHit {
                    label: info.name,
                    page,
                    card: Some(group),
                    reveal: Some(info.name),
                    target: SettingsTarget::Page {
                        tab: SettingsTab::Permissions,
                        card: Some(info.name),
                    },
                },
            ));
        }
    }
    for kind in LlmProviderKind::ALL {
        let label = kind.label();
        let haystack = format!("{label} provider model {}", kind_keywords(kind)).to_lowercase();
        if matches(&haystack) {
            hits.push((
                rank(label, &terms),
                SettingsHit {
                    label,
                    page: tab_title(SettingsTab::Providers),
                    card: None,
                    reveal: None,
                    target: SettingsTarget::Provider {
                        kind: Some(kind),
                        card: None,
                    },
                },
            ));
        }
    }
    for &(kind, card, label, keywords) in PROVIDER_ENTRIES {
        let owner = kind.map_or("provider", |kind| kind.label());
        let haystack = format!("{label} {card} {owner} {keywords}").to_lowercase();
        if matches(&haystack) {
            let reveal = match label {
                "Agent command" => Some("Agent command"),
                "This machine / Network / SSH tunnel" => Some("Connection mode"),
                _ => Some(card),
            };
            hits.push((
                rank(label, &terms),
                SettingsHit {
                    label,
                    page: kind.map_or(tab_title(SettingsTab::Providers), |kind| kind.label()),
                    card: (card != label).then_some(card),
                    reveal,
                    target: SettingsTarget::Provider {
                        kind,
                        card: Some(card),
                    },
                },
            ));
        }
    }
    // Page names themselves, so "voice" or "about" lists the page even past its settings.
    for tab in [
        SettingsTab::Providers,
        SettingsTab::ImageGen,
        SettingsTab::Prompts,
        SettingsTab::Agent,
        SettingsTab::Connectors,
        SettingsTab::Permissions,
        SettingsTab::GitHub,
        SettingsTab::Voice,
        SettingsTab::Editor,
        SettingsTab::Appearance,
        SettingsTab::Server,
        SettingsTab::Storage,
        SettingsTab::About,
    ] {
        let page = tab_title(tab);
        if matches(&page.to_lowercase()) {
            hits.push((
                0,
                SettingsHit {
                    label: page,
                    page: "Page",
                    card: None,
                    reveal: None,
                    target: SettingsTarget::Page { tab, card: None },
                },
            ));
        }
    }
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, hit)| hit).collect()
}

fn rank(label: &str, terms: &[String]) -> u8 {
    let label = label.to_lowercase();
    let first = terms.first().map_or("", String::as_str);
    if label.starts_with(first) {
        1
    } else if label.split_whitespace().any(|w| w.starts_with(first)) {
        2
    } else if terms.iter().all(|t| label.contains(t.as_str())) {
        3
    } else {
        4
    }
}

/// Words a provider goes by that its label doesn't spell out.
fn kind_keywords(kind: LlmProviderKind) -> &'static str {
    match kind {
        LlmProviderKind::ClaudeCodeAcp => {
            "anthropic acp agent subscription cli login sign in update"
        }
        LlmProviderKind::CodexAcp | LlmProviderKind::GptCodex => {
            "openai chatgpt gpt cli login sign in update oauth"
        }
        LlmProviderKind::AntigravityAcp => "google gemini agy acp agent subscription cli update",
        LlmProviderKind::CopilotAcp => "github copilot acp agent cli",
        LlmProviderKind::OpenCodeAcp | LlmProviderKind::OpenCodeGo => "opencode agent cli api",
        LlmProviderKind::CustomAnthropic => "anthropic claude api key custom endpoint",
        LlmProviderKind::OpenAi => "openai gpt api key compatible endpoint",
        LlmProviderKind::OpenRouter => "openrouter api key multi-model",
        LlmProviderKind::AzureOpenAi => "azure microsoft openai deployment",
        LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf => {
            "huggingface hf gguf local llama-server runtime self-hosted"
        }
        LlmProviderKind::Ollama | LlmProviderKind::LmStudio | LlmProviderKind::LlamaCpp => {
            "local self-hosted ssh tailscale lan open models"
        }
        LlmProviderKind::Router => "auto routing quota failover budget",
        LlmProviderKind::Orchestrator => "lead team workers parallel agents worktree delegate",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_settings_by_label_keyword_and_page() {
        let first = |q: &str| search(q).into_iter().next().map(|hit| hit.label);
        assert_eq!(first("wrap"), Some("Word wrap"));
        assert_eq!(
            first("sleep"),
            Some("Keep the computer awake while an agent works")
        );
        assert_eq!(first("voice"), Some("Voice"));
        assert!(search("claude").iter().any(|hit| matches!(
            hit.target,
            SettingsTarget::Provider {
                kind: Some(LlmProviderKind::ClaudeCodeAcp),
                card: None,
            }
        )));
        for query in ["gemini", "agy"] {
            assert!(
                search(query).iter().any(|hit| matches!(
                    hit.target,
                    SettingsTarget::Provider {
                        kind: Some(LlmProviderKind::AntigravityAcp),
                        card: None,
                    }
                )),
                "{query}"
            );
        }
        // Fields inside the provider forms and the Router page are searchable too.
        for (query, card) in [
            ("api key", "Connection"),
            ("base url", "Connection"),
            ("tls", "Connection"),
            ("budget", "Advanced"),
            ("failover", "Advanced"),
        ] {
            assert!(
                search(query).iter().any(|hit| matches!(
                    hit.target,
                    SettingsTarget::Provider { card: Some(c), .. } if c == card
                )),
                "{query}"
            );
        }
        assert!(search("flux").iter().any(|hit| matches!(
            hit.target,
            SettingsTarget::Page {
                tab: SettingsTab::ImageGen,
                ..
            }
        )));
        assert!(search("tailscale").iter().any(|hit| matches!(
            hit.target,
            SettingsTarget::Provider {
                card: Some("Connection"),
                ..
            }
        )));
        assert!(search("   ").is_empty());
        assert!(search("no such setting zzz").is_empty());
    }

    #[test]
    fn finds_oxi_tool_confirmation_settings_and_individual_tools() {
        for query in ["oxi tools", "confirmation", "approval"] {
            assert!(
                search(query).iter().any(|hit| matches!(
                    hit.target,
                    SettingsTarget::Page {
                        tab: SettingsTab::Permissions,
                        card: Some("Built-in tool permissions"),
                    }
                )),
                "{query}"
            );
        }
        for tool in [
            "spawn_workers",
            "merge_worker",
            "todo_write",
            "delegate_task",
        ] {
            assert!(
                search(tool).iter().any(|hit| {
                    hit.label == tool
                        && matches!(
                            hit.target,
                            SettingsTarget::Page {
                                tab: SettingsTab::Permissions,
                                card: Some(c),
                            } if c == tool
                        )
                }),
                "{tool}"
            );
        }
        for query in ["orchestrator", "confirmation", "spawn_workers"] {
            assert!(
                search(query).iter().any(|hit| matches!(
                    hit.target,
                    SettingsTarget::Provider {
                        kind: Some(LlmProviderKind::Orchestrator),
                        card: Some("Tool permissions"),
                    }
                )),
                "{query}"
            );
        }
    }
}
