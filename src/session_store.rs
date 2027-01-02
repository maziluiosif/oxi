mod dedupe;
mod format;
pub(crate) use format::chat_message_to_json_entries;
mod io;
mod paths;
mod removed_worktrees;
pub mod run_journal;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::model::{Session, make_session_title};

#[cfg(test)]
pub use dedupe::chat_messages_equal;
#[cfg(test)]
pub use io::load_session_messages;
pub use io::{load_session_messages_with_wire, save_session_messages};
pub(crate) use paths::default_session_dir;
use paths::{agent_dir, configured_session_dir, legacy_unshortened_session_dir};
pub use removed_worktrees::{
    RemovedWorktree, continue_in_project, keep_chats_of, moved_note, project_of_removed,
    remember_worktree, removed_worktree_files, removed_worktree_of,
};

/// `path` without trailing separators, so `/a/b/` and `/a/b` name the same workspace. The
/// filesystem root and a remote host's root keep theirs.
pub fn normalize_root(path: &str) -> String {
    let trimmed = path.trim_end_matches(std::path::is_separator);
    let keeps_separator = trimmed.is_empty()
        || trimmed.ends_with(':')
        || crate::remote::is_remote(path) != crate::remote::is_remote(trimmed);
    if keeps_separator { path } else { trimmed }.to_string()
}

pub fn load_workspace_sessions(root_path: &str) -> Vec<Session> {
    let root = Path::new(root_path);
    load_workspace_sessions_from(root, &agent_dir())
}

/// The folder holding this workspace's session files.
pub fn workspace_session_dir(root_path: &str) -> PathBuf {
    let root = Path::new(root_path);
    let agent_dir = agent_dir();
    configured_session_dir(root, &agent_dir)
        .unwrap_or_else(|| default_session_dir(root, &agent_dir))
}

/// The session files in `dir` with their mtimes, `None` when the folder can't be read. Cheap
/// enough to poll: one directory read, no file is opened.
pub fn list_session_files(dir: &Path) -> Option<Vec<(String, SystemTime)>> {
    let entries = fs::read_dir(dir).ok()?;
    let files = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((entry.path().to_string_lossy().to_string(), modified))
        })
        .collect();
    Some(files)
}

/// The folder chats are saved under (one sub-folder per workspace).
pub fn sessions_root() -> PathBuf {
    agent_dir().join("sessions")
}

/// Every chat file in the default session store, plus those in `extra` (a workspace with its own
/// session folder), with their mtimes.
pub fn all_session_files(extra: Option<&Path>) -> Vec<(String, SystemTime)> {
    let store = agent_dir().join("sessions");
    let dirs = fs::read_dir(&store)
        .into_iter()
        .flatten()
        .filter_map(Result::ok);
    let mut dirs: Vec<PathBuf> = dirs.map(|dir| dir.path()).collect();
    dirs.extend(
        extra
            .filter(|dir| !dir.starts_with(&store))
            .map(Path::to_path_buf),
    );
    dirs.iter()
        .filter_map(|dir| list_session_files(dir))
        .flatten()
        .collect()
}

/// The workspace folder a chat file belongs to, for showing: its project when its work tree is
/// gone, its header's `cwd`, else the folder its session folder's name was made from, else that
/// name.
pub fn session_file_workspace(file: &str) -> String {
    let file = Path::new(file);
    let name = || Some(file.parent()?.file_name()?.to_string_lossy().to_string());
    file.parent()
        .and_then(|dir| removed_worktrees::project_of_dir(dir, &agent_dir()))
        .map(|project| project.to_string_lossy().to_string())
        .or_else(|| header_cwd(file))
        .or_else(|| folder_from_session_dir_name(&name()?, Path::new("/")))
        .or_else(name)
        .unwrap_or_default()
}

/// Folders that have chats in the default session store, newest chat first, with that
/// chat's mtime and the number of chats. Those of a work tree that is gone count for its project.
pub fn workspaces_with_chats() -> Vec<(String, SystemTime, usize)> {
    let agent_dir = agent_dir();
    let Ok(dirs) = fs::read_dir(agent_dir.join("sessions")) else {
        return Vec::new();
    };
    let mut found: HashMap<String, (SystemTime, usize)> = HashMap::new();
    for dir in dirs.filter_map(Result::ok).map(|dir| dir.path()) {
        let files = list_session_files(&dir).unwrap_or_default();
        let Some(modified) = files.iter().map(|(_, modified)| *modified).max() else {
            continue;
        };
        let root = removed_worktrees::project_of_dir(&dir, &agent_dir)
            .map(|project| project.to_string_lossy().to_string())
            .or_else(|| session_dir_workspace(&dir));
        if let Some(root) = root {
            let entry = found.entry(root).or_insert((modified, 0));
            entry.0 = entry.0.max(modified);
            entry.1 += files.len();
        }
    }
    let mut out: Vec<(String, SystemTime, usize)> = found
        .into_iter()
        .map(|(root, (modified, chats))| (root, modified, chats))
        .collect();
    out.sort_by_key(|(_, modified, _)| std::cmp::Reverse(*modified));
    out
}

/// The folder the chats in session folder `dir` ran in: the `cwd` in the newest file's header
/// when it has one, else the existing folder `dir`'s name was made from.
fn session_dir_workspace(dir: &Path) -> Option<String> {
    let files = list_session_files(dir)?;
    let (newest, _) = files.iter().max_by_key(|(_, modified)| *modified)?;
    header_cwd(Path::new(newest)).or_else(|| {
        let name = dir.file_name()?.to_string_lossy().to_string();
        folder_from_session_dir_name(&name, Path::new("/"))
    })
}

fn header_cwd(file: &Path) -> Option<String> {
    let file = fs::File::open(file).ok()?;
    let mut header = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(file), &mut header).ok()?;
    let header: serde_json::Value = serde_json::from_str(&header).ok()?;
    header["cwd"].as_str().map(str::to_string)
}

/// Undo [`paths::default_session_dir`]'s naming (`--Users-me-my-app--`), which turned the
/// separators into dashes: the existing folder under `base` whose path gives that name.
fn folder_from_session_dir_name(name: &str, base: &Path) -> Option<String> {
    let inner = name.strip_prefix("--")?.strip_suffix("--")?;
    let parts: Vec<&str> = inner.split('-').collect();
    fn walk(dir: &Path, parts: &[&str]) -> Option<PathBuf> {
        if parts.is_empty() {
            return Some(dir.to_path_buf());
        }
        // Longest component first: `my-app` before `my/app`.
        (1..=parts.len()).rev().find_map(|n| {
            let next = dir.join(parts[..n].join("-"));
            next.is_dir().then(|| walk(&next, &parts[n..])).flatten()
        })
    }
    walk(base, &parts).map(|p| p.to_string_lossy().to_string())
}

fn load_workspace_sessions_from(root_path: &Path, agent_dir: &Path) -> Vec<Session> {
    let mut session_dirs = Vec::with_capacity(2);
    match configured_session_dir(root_path, agent_dir) {
        Some(dir) => session_dirs.push(dir),
        None => {
            let dir = default_session_dir(root_path, agent_dir);
            session_dirs.push(dir.clone());
            let legacy = legacy_unshortened_session_dir(root_path, agent_dir);
            if legacy != dir {
                session_dirs.push(legacy);
            }
            // Work trees used to be opened as `/a/b/`, whose chats went to `--a-b---`.
            let root = root_path.to_string_lossy();
            if !root.ends_with(std::path::is_separator) {
                let slashed = format!("{root}{}", std::path::MAIN_SEPARATOR);
                session_dirs.push(default_session_dir(Path::new(&slashed), agent_dir));
            }
        }
    }

    let paths: Vec<PathBuf> = session_dirs
        .iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
        .chain(removed_worktrees::files_in(root_path, agent_dir))
        .collect();
    let mut sessions = parse_session_files(&paths);

    sessions.sort_by_key(|b| std::cmp::Reverse(b.modified));

    sessions.into_iter().map(unloaded_session).collect()
}

/// A sidebar entry for one session file: title and config only, the transcript is read when
/// the chat is opened.
pub fn load_session_summary(path: &str) -> Option<Session> {
    parse_session_file(Path::new(path)).map(unloaded_session)
}

fn unloaded_session(session: LoadedSession) -> Session {
    Session {
        chat_id: crate::model::ChatId::fresh(),
        delegated: Default::default(),
        title: session.title,
        messages: Vec::new(),
        config: session.config,
        session_file: Some(session.path),
        messages_loaded: false,
        modified: session.modified,
        chars_per_token: None,
        agent_context: None,
        wire_cache: None,
        disk_mtime: Some(session.modified),
        previous_chapter: None,
    }
}

/// One chat read from its session file, transcript and provider cache included.
pub fn load_session(path: &str) -> Option<Session> {
    let summary = parse_session_file(Path::new(path))?;
    let (loaded, wire_cache) = load_session_messages_with_wire(path)?;
    Some(Session {
        chat_id: crate::model::ChatId::fresh(),
        delegated: loaded.delegated,
        title: summary.title,
        messages: loaded.messages,
        config: loaded.config.or(summary.config),
        session_file: Some(summary.path),
        messages_loaded: true,
        modified: summary.modified,
        chars_per_token: None,
        agent_context: None,
        wire_cache,
        disk_mtime: Some(summary.modified),
        previous_chapter: loaded.previous_chapter,
    })
}

struct LoadedSession {
    path: String,
    title: String,
    config: Option<crate::model::SessionConfig>,
    modified: SystemTime,
}

/// Summarise session files on a few threads: startup lists every chat, and a busy workspace
/// holds hundreds of files that are independent of each other.
fn parse_session_files(paths: &[PathBuf]) -> Vec<LoadedSession> {
    const MIN_PER_THREAD: usize = 16;
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(paths.len().div_ceil(MIN_PER_THREAD))
        .max(1);
    if threads == 1 {
        return paths.iter().filter_map(|p| parse_session_file(p)).collect();
    }
    let chunk = paths.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let workers: Vec<_> = paths
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .filter_map(|p| parse_session_file(p))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    })
}

fn parse_session_file(path: &Path) -> Option<LoadedSession> {
    let summary = io::scan_session_summary(path)?;
    let config = summary.config;
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    // Older versions could save an agent's first prompt line (e.g. <project_rules>)
    // as the name. Recover on read, without rewriting files or changing their order.
    let title = summary
        .name
        .filter(|name| !crate::agent::acp::is_preamble_title(name))
        .or_else(|| {
            let text = summary.first_user_message.as_deref()?;
            let request = crate::agent::acp::without_oxi_preamble(text);
            Some(make_session_title(
                crate::app::mentions::strip_mention_context(request),
            ))
        })
        .unwrap_or_else(|| "New chat".to_string());

    Some(LoadedSession {
        path: path.to_string_lossy().to_string(),
        title,
        config,
        modified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hydrate;
    use crate::model::{
        AssistantBlock, ChatMessage, MsgRole, Session, SessionConfig, UserAttachment, WireCache,
    };
    use crate::settings::LlmProviderKind;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    fn session_dir_names_map_back_to_existing_folders() {
        let base = temp_root("dirname");
        fs::create_dir_all(base.join("Users/me/my-app/src")).unwrap();
        fs::create_dir_all(base.join("Users/me/notes")).unwrap();
        let found = |name: &str| folder_from_session_dir_name(name, &base).map(PathBuf::from);
        assert_eq!(
            found("--Users-me-my-app--"),
            Some(base.join("Users/me/my-app"))
        );
        assert_eq!(
            found("--Users-me-my-app-src--"),
            Some(base.join("Users/me/my-app/src"))
        );
        assert_eq!(
            found("--Users-me-notes--"),
            Some(base.join("Users/me/notes"))
        );
        assert_eq!(found("--Users-me-gone--"), None);
        assert_eq!(found("not-a-session-dir"), None);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn workspace_roots_lose_trailing_separators_but_roots_keep_theirs() {
        assert_eq!(normalize_root("/a/b/"), "/a/b");
        assert_eq!(normalize_root("/a/b"), "/a/b");
        assert_eq!(normalize_root("/"), "/");
        assert_eq!(normalize_root("ssh://host/a/"), "ssh://host/a");
        assert_eq!(normalize_root("ssh://host/"), "ssh://host/");
    }

    #[test]
    fn a_workspace_lists_chats_saved_while_its_root_ended_in_a_slash() {
        let agent = temp_root("slash-agent");
        let root = temp_root("slash-root");
        fs::remove_dir_all(root.join(".pi")).unwrap();
        let slashed = format!("{}/", root.to_string_lossy());
        let legacy = paths::default_session_dir(Path::new(&slashed), &agent);
        fs::create_dir_all(&legacy).unwrap();
        let mut session = Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: "Before the fix".into(),
            messages: vec![ChatMessage::user("hello", &[])],
            config: None,
            session_file: Some(legacy.join("old.jsonl").to_string_lossy().into_owned()),
            messages_loaded: true,
            chars_per_token: None,
            agent_context: None,
            wire_cache: None,
            modified: SystemTime::now(),
            disk_mtime: None,
            previous_chapter: None,
        };
        save_session_messages(&slashed, &mut session).unwrap();

        let titles: Vec<_> = load_workspace_sessions_from(&root, &agent)
            .into_iter()
            .map(|s| s.title)
            .collect();
        assert_eq!(titles, ["Before the fix"]);
        let _ = fs::remove_dir_all(agent);
        let _ = fs::remove_dir_all(root);
    }

    /// A throwaway workspace whose chats are stored inside it (via `.pi/settings.json`), so
    /// tests never write into the real `~/.config/oxi/sessions`.
    fn temp_root(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_else(|_| Duration::from_secs(0))
            .as_nanos();
        let path = std::env::temp_dir().join(format!("oxi-{name}-{nanos}"));
        fs::create_dir_all(path.join(".pi")).unwrap();
        fs::write(
            path.join(".pi/settings.json"),
            r#"{"sessionDir": "sessions"}"#,
        )
        .unwrap();
        path
    }

    #[test]
    fn recovers_old_prompt_titles_without_rewriting_chats() {
        let root = temp_root("prompt-title");
        let path = root.join("chat.jsonl");
        let file = path.to_str().unwrap();
        let prompt = "Verifică  @src/main.rs\n\n---\nAttached context from @mentions:\nprivate";
        for (name, text, expected) in [
            ("<project_rules>", prompt, "Verifică @src/main.rs"),
            (r"\<project_rules>", prompt, "Verifică @src/main.rs"),
            (
                "<project_rules> Rules the user set for this project",
                "<project_rules>\r\nRules the user set for this project after earlier corrections.\r\n- Rule\r\n</project_rules>\r\n\r\nFix login",
                "Fix login",
            ),
            ("Explain <project_rules>", prompt, "Explain <project_rules>"),
            (
                "<project_rules> parser bug",
                prompt,
                "<project_rules> parser bug",
            ),
        ] {
            let content = [
                json!({"type": "session", "id": "test"}),
                json!({"type": "session_info", "name": name}),
                json!({"type": "message", "message": {"role":"user", "summary":true, "content":"Earlier summary"}}),
                json!({"type": "message", "message": {"role":"user", "content":"[Delegated task] report"}}),
                json!({"type": "message", "message": {"role":"user", "content":[{"type":"text", "text":text}]}}),
            ].map(|line| line.to_string()).join("\r\n");
            fs::write(&path, &content).unwrap();
            let summary = load_session_summary(file).unwrap();
            assert!(!summary.messages_loaded);
            assert_eq!(summary.title, expected);
            let loaded = load_session(file).unwrap();
            assert_eq!(loaded.title, expected);
            assert_eq!(loaded.messages.last().unwrap().text, text);
            assert_eq!(fs::read_to_string(&path).unwrap(), content);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dedupe_trailing_duplicate_messages_removes_repeated_history() {
        let user = ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            text: "hello".into(),
            is_summary: false,
            attachments: vec![UserAttachment::Image {
                mime: "image/png".into(),
                data: vec![1, 2, 3],
            }],
            blocks: vec![],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        };
        let assistant = ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::Assistant,
            text: String::new(),
            is_summary: false,
            attachments: vec![],
            blocks: vec![
                AssistantBlock::Thinking("plan".into()),
                AssistantBlock::Tool {
                    tool_call_id: "call_1".into(),
                    name: "bash".into(),
                    args_summary: Some("{\"command\":\"pwd\"}".into()),
                    output: "/tmp\n".into(),
                    diff: None,
                    is_error: Some(false),
                    full_output_path: Some("/tmp/out.txt".into()),
                    output_truncated: false,
                    metadata: None,
                },
                AssistantBlock::Answer("done".into()),
            ],
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        };
        let mut messages = vec![user.clone(), assistant.clone(), user, assistant];

        crate::session_store::dedupe::dedupe_trailing_duplicate_messages(&mut messages);

        assert_eq!(messages.len(), 2);
    }

    #[test]
    fn dedupe_trailing_duplicate_messages_keeps_distinct_history() {
        let mut messages = vec![
            ChatMessage {
                msg_id: crate::model::new_message_id(),
                created_at: chrono::Utc::now().timestamp_micros(),
                role: MsgRole::User,
                text: "hello".into(),
                is_summary: false,
                attachments: vec![],
                blocks: vec![],
                streaming: false,
                started_at: None,
                worked_duration: None,
                route: None,
                changes: None,
                evidence: None,
            },
            ChatMessage {
                msg_id: crate::model::new_message_id(),
                created_at: chrono::Utc::now().timestamp_micros(),
                role: MsgRole::Assistant,
                text: String::new(),
                is_summary: false,
                attachments: vec![],
                blocks: vec![AssistantBlock::Answer("first".into())],
                streaming: false,
                started_at: None,
                worked_duration: None,
                route: None,
                changes: None,
                evidence: None,
            },
            ChatMessage {
                msg_id: crate::model::new_message_id(),
                created_at: chrono::Utc::now().timestamp_micros(),
                role: MsgRole::User,
                text: "hello".into(),
                is_summary: false,
                attachments: vec![],
                blocks: vec![],
                streaming: false,
                started_at: None,
                worked_duration: None,
                route: None,
                changes: None,
                evidence: None,
            },
            ChatMessage {
                msg_id: crate::model::new_message_id(),
                created_at: chrono::Utc::now().timestamp_micros(),
                role: MsgRole::Assistant,
                text: String::new(),
                is_summary: false,
                attachments: vec![],
                blocks: vec![AssistantBlock::Answer("second".into())],
                streaming: false,
                started_at: None,
                worked_duration: None,
                route: None,
                changes: None,
                evidence: None,
            },
        ];

        crate::session_store::dedupe::dedupe_trailing_duplicate_messages(&mut messages);

        assert_eq!(messages.len(), 4);
    }

    #[test]
    fn save_and_reload_preserves_wire_cache() {
        let root = temp_root("wire-cache-roundtrip");
        let mut session = Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: "Chat".into(),
            messages: vec![],
            config: None,
            session_file: None,
            messages_loaded: true,
            chars_per_token: None,
            agent_context: None,
            wire_cache: Some(WireCache {
                fingerprint: "v1:sha256:abcd".into(),
                messages: vec![json!({"role":"system","content":"s"})],
            }),
            modified: SystemTime::now(),
            disk_mtime: None,
            previous_chapter: None,
        };

        save_session_messages(root.to_str().unwrap(), &mut session).unwrap();
        let (_, loaded) =
            load_session_messages_with_wire(session.session_file.as_deref().unwrap()).unwrap();
        let loaded = loaded.unwrap();
        assert_eq!(loaded.fingerprint, "v1:sha256:abcd");
        assert_eq!(
            loaded.messages,
            vec![json!({"role":"system","content":"s"})]
        );
    }

    #[test]
    fn save_and_reload_preserves_session_config() {
        let root = temp_root("session-config-roundtrip");
        let config = SessionConfig {
            provider: LlmProviderKind::OpenRouter,
            model_id: "anthropic/claude-sonnet-5".into(),
            effort: "high".into(),
            context_window: Some(200_000),
            lead: Some("lead.jsonl#lead".into()),
            worker_access: crate::orchestrator::Access::ReadOnly,
        };
        let mut session = Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: "Chat".into(),
            messages: vec![],
            config: Some(config.clone()),
            session_file: None,
            messages_loaded: true,
            chars_per_token: None,
            agent_context: None,
            wire_cache: None,
            disk_mtime: None,
            modified: SystemTime::now(),
            previous_chapter: None,
        };

        save_session_messages(root.to_str().unwrap(), &mut session).unwrap();
        let (loaded, _) =
            load_session_messages_with_wire(session.session_file.as_deref().unwrap()).unwrap();

        assert_eq!(loaded.config, Some(config));
    }

    #[test]
    fn save_session_messages_dedupes_duplicate_full_history_before_writing() {
        let root = temp_root("save-dedupe");
        let mut session = Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: "Chat".into(),
            config: None,
            messages: hydrate::messages_from_get_messages(&json!({
                "messages": [
                    { "role": "user", "content": "hello" },
                    { "role": "assistant", "content": [{ "type": "text", "text": "hi" }] },
                    { "role": "user", "content": "hello" },
                    { "role": "assistant", "content": [{ "type": "text", "text": "hi" }] }
                ]
            })),
            session_file: None,
            messages_loaded: true,
            chars_per_token: None,
            agent_context: None,
            wire_cache: None,
            disk_mtime: None,
            modified: SystemTime::now(),
            previous_chapter: None,
        };

        save_session_messages(root.to_str().unwrap(), &mut session).unwrap();

        assert_eq!(session.messages.len(), 2);
        let loaded = load_session_messages(session.session_file.as_deref().unwrap()).unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(chat_messages_equal(&loaded[0], &session.messages[0]));
        assert!(chat_messages_equal(&loaded[1], &session.messages[1]));
    }

    /// A stale copy saved over a chat another process extended keeps the newer file aside.
    #[test]
    fn stale_save_keeps_the_newer_copy() {
        let root = temp_root("stale-save");
        let session_with = |turns: &[&str]| Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: "Chat".into(),
            config: None,
            messages: hydrate::messages_from_get_messages(&json!({
                "messages": turns
                    .iter()
                    .map(|t| json!({ "role": "user", "content": t }))
                    .collect::<Vec<_>>()
            })),
            session_file: None,
            messages_loaded: true,
            chars_per_token: None,
            agent_context: None,
            wire_cache: None,
            disk_mtime: None,
            modified: SystemTime::now(),
            previous_chapter: None,
        };
        let mut ours = session_with(&["one"]);
        save_session_messages(root.to_str().unwrap(), &mut ours).unwrap();
        let file = ours.session_file.clone().unwrap();
        // Elsewhere: the same chat grows by two turns.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut theirs = session_with(&["one", "two", "three"]);
        theirs.session_file = Some(file.clone());
        save_session_messages(root.to_str().unwrap(), &mut theirs).unwrap();
        // Our stale copy saves again.
        save_session_messages(root.to_str().unwrap(), &mut ours).unwrap();
        let dir = std::path::Path::new(&file).parent().unwrap();
        let backups: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".jsonl.bak-"))
            .collect();
        assert_eq!(backups.len(), 1);
        let kept = load_session_messages(backups[0].path().to_str().unwrap()).unwrap();
        assert_eq!(kept.len(), 3);
    }

    /// The app and the headless daemon can save one chat at the same moment: every result on
    /// disk must still be one whole save, and no temporary files may be left behind.
    #[test]
    fn concurrent_saves_of_one_chat_never_mix() {
        let root = temp_root("concurrent-saves");
        let session_for = |text: &str| Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: "Chat".into(),
            config: None,
            messages: hydrate::messages_from_get_messages(&json!({
                "messages": [{ "role": "user", "content": text }]
            })),
            session_file: None,
            messages_loaded: true,
            chars_per_token: None,
            agent_context: None,
            wire_cache: None,
            disk_mtime: None,
            modified: SystemTime::now(),
            previous_chapter: None,
        };
        let mut first = session_for("seed");
        save_session_messages(root.to_str().unwrap(), &mut first).unwrap();
        let file = first.session_file.clone().unwrap();

        let writers: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|name| {
                let root = root.clone();
                let file = file.clone();
                let mut session = session_for(&name.repeat(50_000));
                session.session_file = Some(file);
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        save_session_messages(root.to_str().unwrap(), &mut session).unwrap();
                    }
                })
            })
            .collect();
        for _ in 0..200 {
            let loaded = load_session_messages(&file).expect("a whole session on disk");
            assert_eq!(loaded.len(), 1);
            let text = &loaded[0].text;
            assert!(text == "seed" || text.chars().all(|c| c == text.chars().next().unwrap()));
        }
        for writer in writers {
            writer.join().unwrap();
        }
        let dir = std::path::Path::new(&file).parent().unwrap();
        let leftovers: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temporary files left: {leftovers:?}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn save_and_reload_preserves_assistant_block_formatting() {
        let root = temp_root("formatting-roundtrip");
        let mut session = Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: "Chat".into(),
            config: None,
            messages: vec![
                ChatMessage {
                    msg_id: crate::model::new_message_id(),
                    created_at: chrono::Utc::now().timestamp_micros(),
                    role: MsgRole::User,
                    text: "look".into(),
                    is_summary: false,
                    attachments: vec![UserAttachment::Image {
                        mime: "image/png".into(),
                        data: vec![1, 2, 3, 4],
                    }],
                    blocks: vec![],
                    streaming: false,
                    started_at: None,
                    worked_duration: None,
                    route: None,
                    changes: None,
                    evidence: None,
                },
                ChatMessage {
                    msg_id: crate::model::new_message_id(),
                    created_at: chrono::Utc::now().timestamp_micros(),
                    role: MsgRole::Assistant,
                    text: String::new(),
                    is_summary: false,
                    attachments: vec![],
                    blocks: vec![
                        AssistantBlock::Thinking("thinking".into()),
                        AssistantBlock::Tool {
                            tool_call_id: "call_123".into(),
                            name: "edit".into(),
                            args_summary: Some("{\"path\":\"src/main.rs\"}".into()),
                            output: "changed file".into(),
                            diff: Some("+new\n-old".into()),
                            is_error: Some(false),
                            full_output_path: Some("/tmp/tool-output.txt".into()),
                            output_truncated: true,
                            metadata: None,
                        },
                        AssistantBlock::Answer("done".into()),
                    ],
                    streaming: false,
                    started_at: None,
                    worked_duration: None,
                    route: None,
                    changes: None,
                    evidence: None,
                },
            ],
            session_file: None,
            messages_loaded: true,
            chars_per_token: None,
            agent_context: None,
            wire_cache: None,
            disk_mtime: None,
            modified: SystemTime::now(),
            previous_chapter: None,
        };

        save_session_messages(root.to_str().unwrap(), &mut session).unwrap();
        let loaded = load_session_messages(session.session_file.as_deref().unwrap()).unwrap();

        assert_eq!(loaded.len(), session.messages.len());
        assert!(chat_messages_equal(&loaded[0], &session.messages[0]));
        assert!(chat_messages_equal(&loaded[1], &session.messages[1]));
    }

    #[test]
    fn save_and_reload_preserves_worked_duration() {
        // The collapsed "Worked for Xs" summary depends on `worked_duration` surviving
        // a save/reload round-trip (the live `started_at` Instant cannot be persisted).
        let root = temp_root("worked-duration-roundtrip");
        let mut session = Session {
            chat_id: crate::model::ChatId::fresh(),
            delegated: Default::default(),
            title: "Chat".into(),
            config: None,
            messages: vec![
                ChatMessage {
                    msg_id: crate::model::new_message_id(),
                    created_at: chrono::Utc::now().timestamp_micros(),
                    role: MsgRole::User,
                    text: "hello".into(),
                    is_summary: false,
                    attachments: vec![],
                    blocks: vec![],
                    streaming: false,
                    started_at: None,
                    worked_duration: None,
                    route: None,
                    changes: None,
                    evidence: None,
                },
                ChatMessage {
                    msg_id: crate::model::new_message_id(),
                    created_at: chrono::Utc::now().timestamp_micros(),
                    role: MsgRole::Assistant,
                    text: String::new(),
                    is_summary: false,
                    attachments: vec![],
                    blocks: vec![AssistantBlock::Answer("hi there".into())],
                    streaming: false,
                    started_at: None,
                    worked_duration: Some(Duration::from_secs(67)),
                    route: None,
                    changes: None,
                    evidence: None,
                },
            ],
            session_file: None,
            messages_loaded: true,
            chars_per_token: None,
            agent_context: None,
            wire_cache: None,
            disk_mtime: None,
            modified: SystemTime::now(),
            previous_chapter: None,
        };

        save_session_messages(root.to_str().unwrap(), &mut session).unwrap();
        let loaded = load_session_messages(session.session_file.as_deref().unwrap()).unwrap();

        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[1].worked_duration, Some(Duration::from_secs(67)));
    }
}
