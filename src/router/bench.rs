//! How good a model is at each kind of task, from published benchmarks.
//!
//! [`super::catalog::quality`] says whether a model is strong enough at all; this says which of
//! the strong ones suits the task, and at which reasoning effort: some models drop far more
//! than others below `high`.
//!
//! Sources, read 2026-12-21:
//! - chat and UI: Arena text and WebDev ratings (2026-12-18 via benchleader.com; the text
//!   ratings below 1466 are from noometry.com, 2026-12-15)
//! - code, debugging, code questions: Artificial Analysis Coding Agent Index v2.1 components
//!   (FrontierCode 2.0, Terminal-Bench 4, SWE-Atlas-QnA), each model in its default harness
//!
//! Results come from different harnesses, so they only move a score by a few points.

use serde::{Deserialize, Serialize};

use super::catalog;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskKind {
    /// Conversation, advice, writing, translation: nothing to build.
    Chat,
    Code,
    Debug,
    Ui,
    /// Understanding code or a topic without changing anything.
    Research,
}

impl TaskKind {
    pub const ALL: [TaskKind; 5] = [
        TaskKind::Chat,
        TaskKind::Code,
        TaskKind::Debug,
        TaskKind::Ui,
        TaskKind::Research,
    ];

    pub fn id(self) -> &'static str {
        match self {
            TaskKind::Chat => "chat",
            TaskKind::Code => "code",
            TaskKind::Debug => "debug",
            TaskKind::Ui => "ui",
            TaskKind::Research => "research",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskKind::Chat => "chat",
            TaskKind::Code => "coding",
            TaskKind::Debug => "debugging",
            TaskKind::Ui => "UI",
            TaskKind::Research => "research",
        }
    }

    pub fn from_id(id: &str) -> Option<TaskKind> {
        TaskKind::ALL.into_iter().find(|k| k.id() == id)
    }
}

/// Scores at low, medium, high and xhigh/max effort; 0 = not published.
type ByEffort = [u8; 4];

struct Row {
    id: &'static str,
    /// Arena text rating; 0 = not published.
    chat: u16,
    /// Arena WebDev rating; 0 = not published.
    web: u16,
    code: ByEffort,
    terminal: ByEffort,
    qna: ByEffort,
}

const fn row(
    id: &'static str,
    chat: u16,
    web: u16,
    code: ByEffort,
    terminal: ByEffort,
    qna: ByEffort,
) -> Row {
    Row {
        id,
        chat,
        web,
        code,
        terminal,
        qna,
    }
}

const NONE: ByEffort = [0; 4];

/// Newest version of each line first: a newer one that is not listed yet borrows its scores.
#[rustfmt::skip]
const ROWS: &[Row] = &[
    row("gpt-6-3-astra", 1550, 1942, [26, 40, 44, 45], [44, 63, 67, 66], [33, 47, 50, 55]),
    row("gpt-6-2-astra", 1406, 1777, [27, 40, 42, 42], [44, 54, 60, 64], [36, 54, 55, 55]),
    row("gpt-6-astra", 1478, 1766, [0, 0, 0, 43], [0, 0, 0, 58], [0, 0, 0, 59]),
    row("gpt-6-2-sol", 1415, 1755, [28, 36, 38, 40], [41, 49, 54, 58], [42, 50, 51, 51]),
    row("gpt-6-1-sol", 1482, 1751, [0, 0, 0, 42], [0, 0, 0, 54], [0, 0, 0, 60]),
    row("gpt-6-sol", 1399, 1673, NONE, NONE, NONE),
    row("gpt-6-1-terra", 1475, 1692, [0, 0, 0, 41], [0, 0, 0, 51], [0, 0, 0, 54]),
    row("gpt-6-luna", 1389, 0, [0, 0, 0, 24], [0, 0, 0, 15], [0, 0, 0, 38]),
    row("fable-5-2", 1507, 1818, [31, 36, 49, 49], [53, 60, 64, 64], [60, 64, 62, 62]),
    row("fable-5-1", 1501, 1743, [0, 0, 0, 33], [0, 0, 0, 58], [0, 0, 0, 66]),
    row("opus-5-5", 1504, 1819, [0, 26, 0, 44], [0, 54, 0, 65], [0, 60, 0, 66]),
    row("opus-5", 1490, 1692, NONE, NONE, NONE),
    row("sonnet-5-5", 1473, 1771, [0, 12, 0, 39], [0, 34, 0, 66], [0, 42, 0, 64]),
    row("haiku-5-5", 1399, 1595, [0, 0, 0, 23], [0, 0, 0, 32], [0, 0, 0, 34]),
    row("gemini-4-neon", 1514, 1759, [0, 0, 41, 43], [0, 0, 65, 65], [0, 0, 59, 68]),
    row("gemini-4-carbon", 1527, 1757, [0, 0, 38, 0], [0, 0, 65, 0], [0, 0, 64, 0]),
    row("gemini-helium", 1496, 1755, [9, 24, 35, 40], [14, 47, 60, 60], [19, 31, 46, 51]),
    row("gemini-4-hydrogen", 1495, 1699, [0, 0, 38, 37], [0, 0, 59, 60], [0, 0, 55, 60]),
    row("gemini-4-argon", 1523, 1684, [0, 0, 25, 0], [0, 0, 57, 0], [0, 0, 55, 0]),
    row("muse-wonder", 1513, 1643, [0, 0, 0, 24], [0, 0, 0, 47], [0, 0, 0, 62]),
    row("kimi-k3-1-pro", 1485, 1682, [0, 0, 17, 22], [0, 0, 43, 67], [0, 0, 57, 57]),
    row("glm-5-3", 1482, 1622, [0, 0, 0, 21], [0, 0, 0, 40], [0, 0, 0, 59]),
    row("glm-5-3-flash", 1474, 1612, [0, 0, 0, 19], [0, 0, 0, 41], [0, 0, 0, 55]),
    row("deepseek-v4-1-flash", 0, 1710, [0, 0, 25, 29], [0, 0, 55, 54], [0, 0, 59, 63]),
    row("grok-4-7", 1399, 1641, [0, 0, 0, 30], [0, 0, 0, 32], [0, 0, 0, 63]),
];

/// `anthropic/claude-opus-5.5` and `claude-opus-5-5-high` both become `opus-5-5`.
fn canonical(model: &str) -> String {
    let m = model.trim().to_ascii_lowercase().replace('.', "-");
    let m = m.rsplit('/').next().unwrap_or_default();
    let m = m.split(['[', ':']).next().unwrap_or_default();
    let m = m.strip_prefix("claude-").unwrap_or(m);
    let m = ["-minimal", "-low", "-medium", "-xhigh", "-high", "-max"]
        .iter()
        .find_map(|e| m.strip_suffix(e))
        .unwrap_or(m);
    // A release date (`haiku-4-5-20251001`) is not a version.
    match m.rsplit_once('-') {
        Some((head, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => {
            head.to_string()
        }
        _ => m.to_string(),
    }
}

/// A model id split into the line it belongs to and its version: `gpt-6.2-sol` is version 6.2
/// of `gpt-sol`. An alias without a number (`opus`) has no version and means the newest.
pub fn line_and_version(model: &str) -> (String, Vec<u32>) {
    let id = canonical(model);
    let mut line = Vec::new();
    let mut version = Vec::new();
    for token in id.split('-') {
        // `v4` and `k3` are versions too.
        let digits = token.trim_start_matches(['v', 'k', 'm']);
        match digits.parse::<u32>() {
            Ok(n) if token.len() - digits.len() <= 1 => version.push(n),
            _ => line.push(token),
        }
    }
    (line.join("-"), version)
}

/// [`line_and_version`] with an alias resolved to the version it stands for today.
pub fn identity(model: &str) -> (String, Vec<u32>) {
    let (line, version) = line_and_version(model);
    if version.is_empty()
        && let Some(row) = ROWS.iter().find(|r| line_and_version(r.id).0 == line)
    {
        return line_and_version(row.id);
    }
    (line, version)
}

/// Whether `a` is a newer version than `b` within one line.
pub fn is_newer(a: &[u32], b: &[u32]) -> bool {
    match (a.is_empty(), b.is_empty()) {
        (true, false) => true,
        (_, true) => false,
        _ => a > b,
    }
}

fn find(model: &str) -> Option<&'static Row> {
    let id = canonical(model);
    if let Some(row) = ROWS.iter().find(|r| r.id == id) {
        return Some(row);
    }
    let (line, version) = line_and_version(model);
    let newest = ROWS.iter().find(|r| line_and_version(r.id).0 == line)?;
    is_newer(&version, &line_and_version(newest.id).1).then_some(newest)
}

fn effort_index(effort: &str) -> usize {
    match effort {
        "minimal" | "low" => 0,
        "high" => 2,
        "xhigh" | "max" => 3,
        _ => 1,
    }
}

/// The score at `effort`, estimated from the nearest published ones when it is missing.
fn at_effort(scores: &ByEffort, effort: &str) -> Option<f64> {
    let i = effort_index(effort);
    let known = |j: &usize| scores[*j] > 0;
    let below = (0..=i).rev().find(known);
    let above = (i..4).find(known);
    match (below, above) {
        (Some(a), Some(b)) if a == b => Some(f64::from(scores[a])),
        (Some(a), Some(b)) => {
            let t = (i - a) as f64 / (b - a) as f64;
            Some(f64::from(scores[a]) * (1.0 - t) + f64::from(scores[b]) * t)
        }
        (None, Some(b)) => Some(f64::from(scores[b]) * 0.8f64.powi((b - i) as i32)),
        (Some(a), None) => Some(f64::from(scores[a])),
        (None, None) => None,
    }
}

/// Published fit of a model for a task, 0–100 with the best models near 100.
pub fn measured(model: &str, kind: TaskKind, effort: &str) -> Option<f64> {
    let row = find(model)?;
    let rating =
        |r: u16, floor: f64, span: f64| (r > 0).then(|| (f64::from(r) - floor) / span * 100.0);
    let fit = match kind {
        TaskKind::Chat => rating(row.chat, 1380.0, 170.0),
        TaskKind::Ui => rating(row.web, 1550.0, 270.0),
        TaskKind::Code => at_effort(&row.code, effort).map(|v| v * 2.0),
        TaskKind::Debug => at_effort(&row.terminal, effort).map(|v| v * 1.5),
        TaskKind::Research => at_effort(&row.qna, effort).map(|v| v * 1.5),
    }?;
    Some(fit.clamp(0.0, 100.0))
}

/// [`measured`], or a guess from the model's quality tier.
pub fn fit(model: &str, kind: TaskKind, effort: &str) -> f64 {
    measured(model, kind, effort).unwrap_or(match catalog::quality(model) {
        5.. => 70.0,
        4 => 55.0,
        3 => 40.0,
        2 => 20.0,
        _ => 5.0,
    })
}

/// The kinds of task a model is among the best at, for the settings list.
pub fn strengths(model: &str) -> Vec<&'static str> {
    TaskKind::ALL
        .into_iter()
        .filter(|k| measured(model, *k, "high").is_some_and(|f| f >= 75.0))
        .map(TaskKind::label)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_resolve_across_providers_aliases_and_versions() {
        for id in [
            "opus",
            "claude-opus-5-5",
            "anthropic/claude-opus-5.5",
            "claude-opus-5-5-high",
        ] {
            assert_eq!(find(id).map(|r| r.id), Some("opus-5-5"), "{id}");
        }
        assert_eq!(find("gemini-helium-medium").unwrap().id, "gemini-helium");
        assert_eq!(find("gpt-6.2-sol").unwrap().id, "gpt-6-2-sol");
        assert_eq!(find("grok-4.7[effort=high]").unwrap().id, "grok-4-7");
        // A version newer than the table borrows its line's newest scores; an older one doesn't.
        assert_eq!(find("gpt-7-sol").unwrap().id, "gpt-6-2-sol");
        assert!(find("claude-opus-4-6").is_none());
        assert!(find("qwen2.5-coder:7b").is_none());
        assert_eq!(
            line_and_version("claude-haiku-4-5-20251001"),
            ("haiku".into(), vec![4, 5])
        );
    }

    #[test]
    fn effort_changes_the_fit_and_gaps_are_estimated() {
        let helium = |e| measured("gemini-helium", TaskKind::Code, e).unwrap();
        assert!(helium("high") > helium("medium") + 15.0);
        // Opus has no published `high` run: between medium and max.
        assert_eq!(measured("opus", TaskKind::Code, "high"), Some(70.0));
        // Neon has nothing below `high`: discounted, never better than `high`.
        let neon = |e| measured("gemini-4-neon", TaskKind::Code, e).unwrap();
        assert!(neon("medium") < neon("high") && neon("low") < neon("medium"));
        assert!(measured("local-model", TaskKind::Chat, "low").is_none());
        assert!(
            fit("claude-opus-4-6", TaskKind::Code, "high") > fit("haiku", TaskKind::Code, "high")
        );
    }
}
