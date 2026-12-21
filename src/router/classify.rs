//! Heuristic task classification: how hard is the next turn, and how much effort does it need?
//!
//! Deliberately cheap and explainable: every signal that moved the decision is returned so the
//! chat can show *why* a model was chosen. Keywords cover English and Romanian.

use serde::{Deserialize, Serialize};

use super::bench::TaskKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Light,
    Standard,
    Heavy,
}

impl Tier {
    pub fn label(self) -> &'static str {
        match self {
            Tier::Light => "light",
            Tier::Standard => "standard",
            Tier::Heavy => "heavy",
        }
    }

    /// Minimum [`super::catalog::Quality`] a model needs for this tier.
    pub fn required_quality(self) -> u8 {
        match self {
            Tier::Light => 2,
            Tier::Standard => 3,
            Tier::Heavy => 4,
        }
    }

    pub fn effort(self) -> &'static str {
        match self {
            Tier::Light => "low",
            Tier::Standard => "medium",
            Tier::Heavy => "high",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskProfile {
    pub tier: Tier,
    pub kind: TaskKind,
    /// Prompt size the next request will carry (history + new message), in tokens.
    pub est_input_tokens: u64,
    /// Expected output for the whole turn, in tokens.
    pub est_output_tokens: u64,
    pub has_images: bool,
    /// Human-readable reasons, most important first.
    pub signals: Vec<String>,
}

pub struct ClassifyInput<'a> {
    pub text: &'a str,
    pub has_images: bool,
    pub plan_mode: bool,
    /// Characters of earlier conversation that will be resent.
    pub history_chars: usize,
    pub chars_per_token: f32,
    /// Tool calls in the previous assistant turn.
    pub prior_tool_calls: usize,
    /// Tier the router picked for the previous turn of this chat.
    pub previous_tier: Option<Tier>,
    /// Kind of task the router saw in the previous turn of this chat.
    pub previous_kind: Option<TaskKind>,
}

const UI_WORDS: &[&str] = &[
    "css",
    "frontend",
    "front-end",
    "layout",
    "button",
    "website",
    "landing page",
    "animation",
    "responsive",
    "redesign",
    "user interface",
    "color scheme",
    "sidebar",
    "pixel",
    // Romanian
    "interfaț",
    "interfat",
    "buton",
    "meniu",
    "animaț",
    "animat",
    "culori",
    "pagina web",
];

const DEBUG_WORDS: &[&str] = &[
    "bug",
    "debug",
    "crash",
    "error",
    "failing",
    "fails",
    "broken",
    "doesn't work",
    "not working",
    "panic",
    "race condition",
    "deadlock",
    "memory leak",
    "root cause",
    "stack trace",
    "regression",
    // Romanian
    "eroare",
    "erori",
    "nu merge",
    "nu mai merge",
    "nu funcț",
    "nu funct",
    "se blochează",
    "se blocheaza",
    "repar",
    "crapă",
    "crapa",
];

const CODE_WORDS: &[&str] = &[
    "implement",
    "refactor",
    "migrat",
    "rewrite",
    "feature",
    "function",
    "code",
    "script",
    "test",
    "commit",
    "compile",
    "build",
    "deploy",
    "database",
    "endpoint",
    "api",
    "rename",
    "fix",
    // Romanian
    "codul",
    "funcți",
    "functi",
    "rescrie",
    "adaug",
    "modific",
    "schimb",
];

const RESEARCH_WORDS: &[&str] = &[
    "how does",
    "where is",
    "find out",
    "look into",
    "investigat",
    "research",
    "compare",
    "analyze",
    "analyse",
    "review",
    "documentation",
    // Romanian
    "cum funcț",
    "cum funct",
    "unde este",
    "unde e ",
    "verific",
    "analiz",
    "compar",
    "cercet",
    "investigh",
    "document",
];

/// Whether `word` starts a word of `text` ("api" is in "the API" but not in "rapid").
fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word)
        .any(|(i, _)| !text[..i].ends_with(|c: char| c.is_alphanumeric()))
}

/// What a message asks for, from its words alone. Without any hint a short message is
/// conversation, unless it goes on with earlier work.
pub fn kind_of(text: &str, previous: Option<TaskKind>) -> TaskKind {
    let lower = text.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| has_word(&lower, w));
    if lower.contains("panicked at") || lower.contains("traceback") || lower.contains("error[e") {
        TaskKind::Debug
    } else if any(UI_WORDS) {
        TaskKind::Ui
    } else if any(DEBUG_WORDS) {
        TaskKind::Debug
    } else if any(CODE_WORDS) || lower.contains("```") {
        TaskKind::Code
    } else if any(RESEARCH_WORDS) {
        TaskKind::Research
    } else {
        previous.unwrap_or(TaskKind::Chat)
    }
}

const HEAVY_WORDS: &[&str] = &[
    "refactor",
    "architect",
    "implement",
    "migrat",
    "rewrite",
    "redesign",
    "debug",
    "race condition",
    "deadlock",
    "memory leak",
    "performance",
    "optimiz",
    "security",
    "vulnerab",
    "investigat",
    "root cause",
    "end-to-end",
    "from scratch",
    "whole codebase",
    "entire",
    // Romanian
    "implementeaz",
    "refactoriz",
    "arhitectur",
    "rescrie",
    "investigheaz",
    "optimizeaz",
    "performan",
    "securitat",
    "de la zero",
    "tot proiectul",
    "toate fișierele",
    "toate fisierele",
];

const STANDARD_WORDS: &[&str] = &[
    "fix", "bug", "add ", "test", "feature", "update", "change", "error", "repar", "adaug",
    "modific", "schimb", "eroare", "funcți", "functi",
];

const LIGHT_WORDS: &[&str] = &[
    "rename",
    "typo",
    "explain",
    "what is",
    "what's",
    "what does",
    "how do i",
    "translate",
    "summar",
    "commit message",
    "format",
    "thanks",
    "thank you",
    // Romanian
    "redenume",
    "explică",
    "explica",
    "ce este",
    "ce e ",
    "ce face",
    "cum fac",
    "tradu",
    "rezum",
    "mulțum",
    "multum",
    "mersi",
];

const CONTINUE_WORDS: &[&str] = &[
    "continue",
    "go on",
    "go ahead",
    "keep going",
    "proceed",
    "yes",
    "ok",
    "do it",
    "continuă",
    "continua",
    "mergi mai departe",
    "da",
    "fă-o",
    "fa-o",
    "fă ",
    "fa ",
    "hai",
];

pub(super) fn estimate_input(input: &ClassifyInput<'_>) -> u64 {
    let cpt = if input.chars_per_token.is_finite() {
        input.chars_per_token.max(1.0)
    } else {
        1.0
    };
    let bytes = input.history_chars.saturating_add(input.text.len());
    ((bytes as f64 / f64::from(cpt)).ceil() as u64).saturating_add(4_000)
}

pub fn classify(input: &ClassifyInput<'_>) -> TaskProfile {
    let text = input.text.trim();
    let lower = text.to_lowercase();
    let chars = text.chars().count();
    let est_input_tokens = estimate_input(input);

    let kind = kind_of(text, input.previous_kind);

    let mut signals: Vec<String> = Vec::new();
    let mut heavy = 0i32;

    // A short "continue / yes, do it" keeps the previous turn's difficulty: the work is the
    // same task, only the prompt is short.
    let is_continuation = chars <= 40
        && CONTINUE_WORDS.iter().any(|w| {
            lower
                .strip_prefix(w.trim_end())
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric()))
        });
    if is_continuation
        && let Some(prev) = input.previous_tier
        && !input.plan_mode
        && !input.has_images
        && !HEAVY_WORDS.iter().any(|w| lower.contains(w))
        && est_input_tokens <= 80_000
    {
        return TaskProfile {
            tier: prev,
            kind: input.previous_kind.unwrap_or(kind),
            est_input_tokens,
            est_output_tokens: output_estimate(prev),
            has_images: input.has_images,
            signals: vec![format!("continues the previous {} task", prev.label())],
        };
    }

    let heavy_hits: Vec<&str> = HEAVY_WORDS
        .iter()
        .copied()
        .filter(|w| lower.contains(w))
        .collect();
    if !heavy_hits.is_empty() {
        heavy += 2 + (heavy_hits.len() as i32 - 1).min(2);
        signals.push(format!(
            "asks to {}",
            heavy_hits
                .iter()
                .take(3)
                .map(|w| w.trim())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if input.has_images {
        heavy += 1;
        signals.push("image attached".into());
    }
    if input.plan_mode {
        heavy += 2;
        signals.push("plan mode".into());
    }
    if chars > 1_500 {
        heavy += 2;
        signals.push(format!("long prompt ({chars} chars)"));
    } else if chars > 500 {
        heavy += 1;
        signals.push(format!("detailed prompt ({chars} chars)"));
    }
    let has_code = text.contains("```")
        || lower.contains("panicked at")
        || lower.contains("traceback")
        || lower.contains("error[e")
        || lower.contains("exception");
    if has_code {
        heavy += 1;
        signals.push("includes code / a stack trace".into());
    }
    if input.prior_tool_calls >= 8 {
        heavy += 1;
        signals.push(format!(
            "previous turn needed {} tool calls",
            input.prior_tool_calls
        ));
    }
    if est_input_tokens > 80_000 {
        heavy += 1;
        signals.push(format!(
            "large context (~{}k tokens)",
            est_input_tokens / 1000
        ));
    }
    let numbered_steps = text
        .lines()
        .filter(|l| {
            let l = l.trim_start();
            l.starts_with("- ")
                || l.starts_with("* ")
                || l.split_once('.')
                    .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
        .count();
    if numbered_steps >= 3 {
        heavy += 1;
        signals.push(format!("{numbered_steps} listed requirements"));
    }

    let light_hit = LIGHT_WORDS.iter().find(|w| lower.contains(*w));
    let standard_hit = STANDARD_WORDS.iter().any(|w| lower.contains(w));
    let tier = if heavy >= 3 {
        Tier::Heavy
    } else if heavy == 0 && chars <= 200 && !standard_hit && (light_hit.is_some() || chars <= 60) {
        match light_hit {
            Some(w) => signals.push(format!("simple request (\"{}\")", w.trim())),
            None => signals.push("short message".into()),
        }
        Tier::Light
    } else {
        if signals.is_empty() {
            signals.push("regular coding request".into());
        }
        Tier::Standard
    };

    TaskProfile {
        tier,
        kind,
        est_input_tokens,
        est_output_tokens: output_estimate(tier),
        has_images: input.has_images,
        signals,
    }
}

/// Rough output for a whole turn including tool-call arguments.
pub(super) fn output_estimate(tier: Tier) -> u64 {
    match tier {
        Tier::Light => 800,
        Tier::Standard => 4_000,
        Tier::Heavy => 12_000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> TaskProfile {
        classify(&ClassifyInput {
            text,
            has_images: false,
            plan_mode: false,
            history_chars: 0,
            chars_per_token: 4.0,
            prior_tool_calls: 0,
            previous_tier: None,
            previous_kind: None,
        })
    }

    #[test]
    fn tiers_follow_the_request() {
        assert_eq!(run("ce este un trait?").tier, Tier::Light);
        assert_eq!(run("thanks!").tier, Tier::Light);
        assert_eq!(
            run("fix the failing test in parser.rs").tier,
            Tier::Standard
        );
        assert_eq!(
            run("refactor the session store and implement a migration for the old format").tier,
            Tier::Heavy
        );
        assert_eq!(
            run("hai sa implementam toate astea, refactorizeaza modulul de provideri").tier,
            Tier::Heavy
        );
    }

    #[test]
    fn kinds_follow_the_words() {
        for (text, kind) in [
            ("ce părere ai despre filmul ăsta?", TaskKind::Chat),
            ("give me rapid advice", TaskKind::Chat),
            ("fix the failing test in parser.rs", TaskKind::Debug),
            ("nu mai merge conexiunea", TaskKind::Debug),
            ("implement OAuth for the server", TaskKind::Code),
            ("refă meniul din setări, e urât", TaskKind::Ui),
            ("how does the session store work?", TaskKind::Research),
        ] {
            assert_eq!(kind_of(text, None), kind, "{text}");
        }
        assert_eq!(kind_of("da, hai", Some(TaskKind::Ui)), TaskKind::Ui);
    }

    #[test]
    fn short_image_continuations_and_large_context_are_not_light() {
        let mut input = ClassifyInput {
            text: "yes",
            has_images: true,
            plan_mode: false,
            history_chars: 0,
            chars_per_token: 4.0,
            prior_tool_calls: 0,
            previous_tier: Some(Tier::Light),
            previous_kind: None,
        };
        assert!(classify(&input).tier >= Tier::Standard);
        input.has_images = false;
        input.text = "yes, implement the migration";
        assert_eq!(classify(&input).tier, Tier::Heavy);
        input.history_chars = usize::MAX;
        input.chars_per_token = f32::INFINITY;
        assert!(classify(&input).est_input_tokens > 80_000);
    }

    #[test]
    fn continuation_keeps_previous_tier() {
        let p = classify(&ClassifyInput {
            text: "da, continuă",
            has_images: false,
            plan_mode: false,
            history_chars: 0,
            chars_per_token: 4.0,
            prior_tool_calls: 0,
            previous_tier: Some(Tier::Heavy),
            previous_kind: None,
        });
        assert_eq!(p.tier, Tier::Heavy);
    }

    #[test]
    fn plan_mode_and_long_prompt_are_heavy() {
        let p = classify(&ClassifyInput {
            text: &"x ".repeat(900),
            has_images: false,
            plan_mode: true,
            history_chars: 0,
            chars_per_token: 4.0,
            prior_tool_calls: 0,
            previous_tier: None,
            previous_kind: None,
        });
        assert_eq!(p.tier, Tier::Heavy);
        assert!(p.signals.iter().any(|s| s == "plan mode"));
    }
}
