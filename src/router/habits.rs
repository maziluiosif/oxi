//! Which models the user picks by hand, so the Router can lean towards them.
//!
//! Only picks made in the model menu count: learning from the Router's own choices would make
//! it repeat itself. Each chat counts once per model, and a pick loses half its weight every
//! [`HALF_LIFE_DAYS`], so the taste follows whatever the user moved to lately.
//!
//! ```text
//! <config_dir>/oxi/router-picks.jsonl   one [`Pick`] per line, model ids only, never messages
//! ```

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::bench::{TaskKind, identity, is_newer};
use super::quota::now_secs;
use crate::settings::LlmProviderKind;

const HALF_LIFE_DAYS: f64 = 7.0;
/// Picks older than this weigh next to nothing.
const KEEP_SECS: u64 = 42 * 86_400;
/// What a pick for another kind of task still says about this one.
const OTHER_KIND: f64 = 0.4;
/// Picks imported from chats saved before the kind was recorded.
const UNKNOWN_KIND: f64 = 0.7;
/// What picking an older version says about its successor.
const PREDECESSOR: f64 = 0.5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    /// Unix seconds.
    pub ts: u64,
    pub provider: LlmProviderKind,
    pub model: String,
    /// Which chat, as an opaque number: a chat counts once per model.
    pub chat: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<TaskKind>,
}

/// Serializes this process's writes.
static WRITE: Mutex<()> = Mutex::new(());

fn path() -> PathBuf {
    crate::app_dirs::config_dir().join("router-picks.jsonl")
}

fn chat_id(chat: &str) -> u64 {
    // FNV-1a: unlike std's hasher, the same in every process and version.
    chat.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// Recent picks, one per chat and model. Read from disk each time: the server process that runs
/// some chats writes the same file.
pub fn load() -> Vec<Pick> {
    load_from(&path(), now_secs())
}

fn load_from(path: &Path, now: u64) -> Vec<Pick> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut picks: Vec<Pick> = Vec::new();
    for pick in raw
        .lines()
        .filter_map(|l| serde_json::from_str::<Pick>(l).ok())
        .filter(|p| p.ts <= now && now - p.ts <= KEEP_SECS)
    {
        match picks
            .iter_mut()
            .find(|p| p.chat == pick.chat && p.model == pick.model)
        {
            Some(known) if known.ts <= pick.ts => *known = pick,
            Some(_) => {}
            None => picks.push(pick),
        }
    }
    picks
}

/// Remember that the user sent a message to a model they picked themselves.
pub fn record(provider: LlmProviderKind, model: &str, chat: &str, text: &str) {
    if provider.is_pseudo() || model.trim().is_empty() || model == "default" {
        return;
    }
    let pick = Pick {
        ts: now_secs(),
        provider,
        model: model.trim().to_string(),
        chat: chat_id(chat),
        kind: Some(super::classify::kind_of(text, None)),
    };
    // Reading old chats and writing files stay off the caller's (UI) thread.
    std::thread::spawn(move || {
        import_once();
        append(&path(), &[pick]);
    });
}

fn append(path: &Path, picks: &[Pick]) {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let lines: String = picks
        .iter()
        .filter_map(|p| serde_json::to_string(p).ok())
        .map(|l| l + "\n")
        .collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(lines.as_bytes()));
    if let Err(e) = written {
        log::warn!("could not save the Router's model picks: {e}");
    }
}

/// First run: learn from the chats already saved here. Reads files, so call it off the UI thread.
pub fn import_once() {
    static IMPORT: Mutex<()> = Mutex::new(());
    let _guard = IMPORT.lock().unwrap_or_else(|e| e.into_inner());
    let path = path();
    if !path.exists() {
        append(
            &path,
            &picks_in(&crate::session_store::all_session_files(None), now_secs()),
        );
    }
}

/// Models picked by hand in saved chats. Old replies carry no date of their own, so each counts
/// from the chat's last change.
fn picks_in(files: &[(String, std::time::SystemTime)], now: u64) -> Vec<Pick> {
    #[derive(Deserialize)]
    struct Line {
        message: Message,
    }
    #[derive(Deserialize)]
    struct Message {
        route: crate::model::RouteNote,
    }
    let mut picks: Vec<Pick> = Vec::new();
    for (file, modified) in files {
        let ts = modified
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if now.saturating_sub(ts) > KEEP_SECS {
            continue;
        }
        let Ok(f) = std::fs::File::open(file) else {
            continue;
        };
        let chat = chat_id(file);
        for line in std::io::BufReader::new(f).lines().map_while(Result::ok) {
            if !line.contains("\"direct\"") {
                continue;
            }
            let Ok(Line { message }) = serde_json::from_str::<Line>(&line) else {
                continue;
            };
            let route = message.route;
            if route.direct
                && !route.provider.is_pseudo()
                && !route.model.is_empty()
                && route.model != "default"
                && !picks
                    .iter()
                    .any(|p| p.chat == chat && p.model == route.model)
            {
                picks.push(Pick {
                    ts,
                    provider: route.provider,
                    model: route.model,
                    chat,
                    kind: None,
                });
            }
        }
    }
    picks
}

/// How much the user favors `model` for this kind of task lately: 1 for their most used model,
/// 0 for one they never pick. A handful of picks only counts partly.
pub fn preference(picks: &[Pick], model: &str, kind: TaskKind, now: u64) -> f64 {
    let weight = |p: &Pick| {
        let days = now.saturating_sub(p.ts) as f64 / 86_400.0;
        let about = match p.kind {
            Some(k) if k == kind => 1.0,
            Some(_) => OTHER_KIND,
            None => UNKNOWN_KIND,
        };
        0.5f64.powf(days / HALF_LIFE_DAYS) * about
    };
    // The same model counts whichever provider or alias it was picked through.
    let mut versions: Vec<((String, Vec<u32>), f64)> = Vec::new();
    for p in picks {
        let id = identity(&p.model);
        match versions.iter_mut().find(|(known, _)| *known == id) {
            Some((_, w)) => *w += weight(p),
            None => versions.push((id, weight(p))),
        }
    }
    let (line, version) = identity(model);
    let mine: f64 = versions
        .iter()
        .filter(|((l, _), _)| *l == line)
        .map(|((_, v), w)| {
            if *v == version {
                *w
            } else if is_newer(&version, v) {
                w * PREDECESSOR
            } else {
                0.0
            }
        })
        .sum();
    let top = versions.iter().map(|(_, w)| *w).fold(0.0, f64::max);
    if top <= 0.0 {
        return 0.0;
    }
    (mine / top).min(1.0) * (top / 3.0).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;
    const NOW: u64 = 100 * DAY;

    fn picks(model: &str, n: u64, days_ago: u64, kind: Option<TaskKind>) -> Vec<Pick> {
        (0..n)
            .map(|i| Pick {
                ts: NOW - days_ago * DAY,
                provider: LlmProviderKind::AntigravityAcp,
                model: model.into(),
                chat: i + days_ago * 1000 + model.len() as u64 * 100_000,
                kind,
            })
            .collect()
    }

    #[test]
    fn recent_picks_outweigh_a_long_history() {
        let mut all = picks("opus", 40, 35, None);
        all.extend(picks("gemini-4-neon", 8, 2, None));
        let p = |m| preference(&all, m, TaskKind::Chat, NOW);
        assert_eq!(p("gemini-4-neon"), 1.0);
        assert!(p("opus") < 0.3, "{}", p("opus"));
        assert_eq!(p("haiku"), 0.0);
        assert_eq!(preference(&[], "opus", TaskKind::Chat, NOW), 0.0);
    }

    #[test]
    fn a_new_version_inherits_part_and_kinds_are_told_apart() {
        let all = picks("gpt-6.1-sol", 10, 0, Some(TaskKind::Code));
        let p = |m, k| preference(&all, m, k, NOW);
        assert_eq!(p("gpt-6.1-sol", TaskKind::Code), 1.0);
        assert_eq!(p("gpt-6.2-sol", TaskKind::Code), 0.5);
        assert_eq!(p("gpt-6-sol", TaskKind::Code), 0.0);
        let mut mixed = all.clone();
        mixed.extend(picks("gemini-helium", 6, 0, Some(TaskKind::Chat)));
        assert!(
            preference(&mixed, "gemini-helium", TaskKind::Chat, NOW)
                > preference(&mixed, "gpt-6.1-sol", TaskKind::Chat, NOW)
        );
        assert!(
            preference(&mixed, "gemini-helium", TaskKind::Code, NOW)
                < preference(&mixed, "gpt-6.1-sol", TaskKind::Code, NOW)
        );
    }

    #[test]
    fn a_single_pick_only_counts_partly() {
        let one = picks("gemini-helium", 1, 0, Some(TaskKind::Chat));
        assert!(preference(&one, "gemini-helium", TaskKind::Chat, NOW) < 0.5);
    }

    #[test]
    fn saved_chats_and_the_file_count_each_chat_once() {
        let dir = crate::app_dirs::data_dir().join("habits-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let chat = dir.join("a.jsonl");
        let reply = |direct: bool, model: &str| {
            let mut note =
                crate::model::RouteNote::direct(LlmProviderKind::AntigravityAcp, model, "");
            note.direct = direct;
            serde_json::json!({"type": "message", "message": {"role": "assistant", "content": [], "route": note}})
                .to_string()
        };
        let lines = [
            r#"{"type":"session","id":"x"}"#.to_string(),
            reply(true, "gemini-helium"),
            reply(true, "gemini-helium"),
            reply(false, "gemini-4-neon"),
            reply(true, "default"),
        ];
        std::fs::write(&chat, lines.join("\n")).unwrap();
        let now = now_secs();
        let modified = std::fs::metadata(&chat).unwrap().modified().unwrap();
        let found = picks_in(&[(chat.display().to_string(), modified)], now + 5);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].model, "gemini-helium");

        let store = dir.join("picks.jsonl");
        append(&store, &found);
        append(&store, &found);
        assert_eq!(load_from(&store, now + 5), found);
        assert!(load_from(&store, now + KEEP_SECS + 60).is_empty());
    }
}
