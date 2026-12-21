//! All reads and writes run on the server event loop, between turns. The client
//! relays snapshots. No credentials, workspace sessions or provider caches travel.
use super::*;
use crate::assistant::replica::{Replica, digest};
use crate::remote::protocol;
use std::collections::BTreeSet;

#[derive(Default, Serialize, Deserialize, PartialEq, Clone)]
struct Role {
    assistant_hosts: Vec<String>,
    host: String,
    #[serde(default)]
    cron_probe: Option<std::net::SocketAddr>,
    #[serde(default)]
    cron_secondary: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Hub {
    pub(super) host_id: String,
    role: Role,
    // Last primary generation and mirrored ids on a standby. On primary, the
    // cumulative ids acknowledge retries even after a later compaction.
    base: Option<String>,
    /// Include turns saved in another fallback chapter since the last handshake.
    #[serde(default)]
    standby_since: i64,
    seen: BTreeSet<String>,
    #[serde(default)]
    receipts: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    broken: bool,
    #[serde(skip)]
    guard: CronGuard,
    #[serde(skip)]
    path: Option<PathBuf>,
    #[serde(skip)]
    resumed: Option<Instant>,
}

impl Hub {
    fn path() -> PathBuf {
        crate::assistant::data_dir().join("hub.json")
    }
    pub(super) fn load() -> Self {
        match std::fs::read(Self::path()) {
            Ok(bytes) => {
                if let Ok(state) = serde_json::from_slice(&bytes) {
                    return state;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Self {
                    host_id: crate::model::new_message_id(),
                    ..Self::default()
                };
            }
            _ => {}
        }
        log::error!("Unreadable assistant hub state. Automatic schedules disabled.");
        Self {
            broken: true,
            ..Self::default()
        }
    }
    fn save(&self) -> Result<(), String> {
        if self.broken {
            return Err("Unreadable assistant hub state".into());
        }
        let path = self.path.clone().unwrap_or_else(Self::path);
        std::fs::create_dir_all(path.parent().ok_or("Missing parent")?)
            .map_err(|e| e.to_string())?;
        crate::fsutil::write_atomic(&path, &serde_json::to_vec(self).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())
    }
    pub(super) fn alias(&self) -> &str {
        &self.role.host
    }
    fn standby(&self) -> bool {
        self.role
            .assistant_hosts
            .first()
            .is_some_and(|p| p != &self.role.host)
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    host_id: String,
    fallback_mode: bool,
    generation: String,
    base: Option<String>,
    compactions: u32,
    chapters_rotated: u32,
    messages: Value,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    receipts: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    chapters: Vec<Chapter>,
    memory: Replica<memory::MemoryEntry>,
    schedules: Replica<Schedule>,
}

#[derive(Serialize, Deserialize)]
struct Chapter {
    name: String,
    title: String,
    messages: Value,
}

fn ids(messages: &[ChatMessage]) -> BTreeSet<String> {
    messages.iter().map(|m| m.msg_id.clone()).collect()
}

fn merge_chat(
    local: &[ChatMessage],
    incoming: Vec<ChatMessage>,
    seen: &BTreeSet<String>,
) -> Vec<ChatMessage> {
    let mut existing = ids(local);
    let mut fresh: Vec<_> = incoming
        .into_iter()
        .filter(|m| !seen.contains(&m.msg_id) && existing.insert(m.msg_id.clone()))
        .collect();
    fresh.sort_by_key(|m| m.created_at);
    fresh
}

impl super::AssistantState {
    pub(in crate::headless) fn hub_hosts_empty(&self) -> bool {
        self.hub.role.assistant_hosts.is_empty()
    }
}
impl Server {
    pub(super) fn assistant_hosts(&self) -> Vec<String> {
        let hosts = &self.assistant.hub.role.assistant_hosts;
        if !hosts.is_empty() {
            hosts.clone()
        } else if !self.settings.assistant_hosts.is_empty() {
            self.settings.assistant_hosts.clone()
        } else {
            self.settings
                .assistant_hub_host()
                .map(str::to_string)
                .into_iter()
                .collect()
        }
    }
    pub(super) fn fallback_mode(&self) -> bool {
        let hub = &self.assistant.hub;
        hub.broken
            || hub.standby()
            || (hub.role.assistant_hosts.is_empty() && self.settings.assistant_hub_host().is_some())
    }
    pub(in crate::headless) fn assistant_sync(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        let root = assistant_root()?;
        self.sync_in(&root, method, params)
    }
    fn sync_in(&mut self, root: &str, method: &str, params: &Value) -> Result<Value, String> {
        if self.assistant.hub.broken {
            return Err("Unreadable hub state".into());
        }
        if method == "assistant.cron_disable" {
            let hub = &mut self.assistant.hub;
            hub.role.cron_probe = None;
            hub.role.cron_secondary = None;
            hub.guard = Default::default();
            hub.save()?;
            return Ok(json!({"disabled":true}));
        }
        if method == "assistant.sync_configure" {
            let role: Role = serde_json::from_value(params.clone()).map_err(|e| e.to_string())?;
            if !role.assistant_hosts.contains(&role.host)
                || role.host.is_empty()
                || (role.cron_probe.is_some()
                    && (role.host == "local"
                        || role.cron_secondary.as_ref() != Some(&role.host)
                        || role.assistant_hosts.first() == Some(&role.host)))
            {
                return Err("Invalid hub priority".into());
            }
            let hub = &mut self.assistant.hub;
            if role != hub.role {
                let was_standby = hub.standby();
                let old = std::mem::replace(&mut hub.role, role);
                if !was_standby && hub.standby() {
                    hub.standby_since = chrono::Utc::now().timestamp_micros();
                }
                hub.guard = Default::default();
                if let Err(e) = hub.save() {
                    hub.role = old;
                    return Err(e);
                }
            }
            let standby = hub.standby();
            if params["primary_online"] == true && hub.guard.missing.is_some() {
                hub.guard.missing = None;
                hub.guard.probe = None;
            }
            let pending = self.assistant.routes.advertise(if standby {
                params["task_target"].as_str()
            } else {
                None
            })?;
            return Ok(
                json!({"host_id":hub.host_id,"fallback_mode":self.fallback_mode(),"routes":pending}),
            );
        }
        let chat = self.assistant_chat(root);
        if self.assistant.context_job.is_some()
            || chat.as_ref().is_some_and(|id| self.chat_is_busy(id))
        {
            return Err("Assistant busy. Retry after this turn.".into());
        }
        let mut local = match &chat {
            Some(id) => self.load_chat(root, id)?.session.messages.clone(),
            None => vec![],
        };
        let fallback = self.fallback_mode();
        let meta = self.assistant.context_meta.meta();
        let generation = format!(
            "{}:{}:{}:{}",
            self.assistant.hub.host_id,
            chat.as_deref().map(short_id).unwrap_or_default(),
            meta.chapters_rotated,
            meta.compactions
        );
        let hub = &self.assistant.hub;
        let mut chapters = vec![];
        let mut other_turns = vec![];
        if fallback && hub.standby_since > 0 {
            // A user can start fresh on the standby, and a delegated task
            // can still report to the previous chat while the primary is away.
            let since = std::time::UNIX_EPOCH + Duration::from_micros(hub.standby_since as u64);
            for (file, modified) in
                session_store::list_session_files(&session_store::workspace_session_dir(root))
                    .unwrap_or_default()
            {
                if modified < since
                    || chat.as_ref() == Some(&file)
                    || short_id(&file).starts_with("session-sync-")
                {
                    continue;
                }
                if self.chat_is_busy(&file) {
                    return Err("A previous chapter is still busy".into());
                }
                let archived =
                    session_store::load_session(&file).ok_or("Cannot load standby chapter")?;
                other_turns.extend(
                    archived
                        .messages
                        .into_iter()
                        .filter(|m| !hub.seen.contains(&m.msg_id)),
                );
            }
            other_turns.sort_by_key(|m| m.created_at);
        }
        if !fallback && method == "assistant.sync_export" {
            let previous = chat
                .as_ref()
                .and_then(|id| self.chats.get(id))
                .and_then(|c| c.session.previous_chapter.as_ref());
            let mut files =
                session_store::list_session_files(&session_store::workspace_session_dir(root))
                    .unwrap_or_default();
            files.sort_by_key(|(_, time)| std::cmp::Reverse(*time));
            for (file, _) in files
                .into_iter()
                .filter(|(file, _)| {
                    previous.is_some_and(|link| link.id == *file)
                        || (short_id(file).starts_with("session-sync-")
                            && local
                                .iter()
                                .any(|m| m.is_summary && m.text.contains(short_id(file))))
                })
                .take(4)
            {
                let archived =
                    session_store::load_session(&file).ok_or("Cannot read assistant chapter")?;
                chapters.push(Chapter {
                    name: short_id(&file).to_owned(),
                    title: archived.title,
                    messages: protocol::messages_to_json(&archived.messages),
                });
            }
        }
        let snapshot = Snapshot {
            revision: String::new(),
            receipts: hub.receipts.clone(),
            chapters,
            version: 1,
            host_id: hub.host_id.clone(),
            fallback_mode: fallback,
            generation: generation.clone(),
            base: hub.base.clone(),
            compactions: meta.compactions,
            chapters_rotated: meta.chapters_rotated,
            messages: protocol::messages_to_json(&local),
            memory: self.assistant.memory.snapshot()?,
            schedules: self.assistant.schedules.snapshot()?,
        };
        let revision =
            digest(serde_json::to_vec(&(&snapshot, ids(&other_turns))).map_err(|e| e.to_string())?);
        if method == "assistant.sync_export" {
            let mut out = json!(snapshot);
            out["revision"] = json!(revision);
            if fallback {
                // Only unsynced messages can flow upstream, never old summarized content.
                local.extend(other_turns);
                local.retain(|m| !hub.seen.contains(&m.msg_id));
                out["messages"] = protocol::messages_to_json(&local);
            }
            return Ok(out);
        }
        let peer: Snapshot =
            serde_json::from_value(params["snapshot"].clone()).map_err(|e| e.to_string())?;
        if peer.version != 1
            || peer.host_id == hub.host_id
            || peer.fallback_mode == fallback
            || !peer.messages.is_array()
        {
            return Err("Incompatible snapshot or assistant roles".into());
        }
        let incoming = protocol::messages_from_json(&peer.messages);
        if peer
            .messages
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] != "toolResult" && m["msg_id"].as_str().is_none_or(str::is_empty))
        {
            return Err("Missing message id".into());
        }
        let old = ids(&local);
        let mut seen = hub.seen.clone();
        let mut base = hub.base.clone();
        let mut receipts = hub.receipts.clone();
        if fallback {
            // A replace is only legal after the primary has accepted exactly
            // this revision. A new task report arriving mid-sync forces a retry.
            if params["expected_revision"] != revision
                && (old != ids(&incoming) || !other_turns.is_empty())
            {
                return Err("Standby changed during sync. Retry.".into());
            }
            let incoming_ids = ids(&incoming);
            if (!other_turns.is_empty()
                || old.difference(&incoming_ids).any(|id| !seen.contains(id)))
                && peer.receipts.get(&hub.host_id) != Some(&revision)
            {
                return Err("Primary has not acknowledged local messages".into());
            }
            for chapter in peer.chapters {
                let messages = protocol::messages_from_json(&chapter.messages);
                let name = if chapter.name.starts_with("session-sync-")
                    && chapter.name.len() == 77
                    && chapter.name[13..].bytes().all(|c| c.is_ascii_hexdigit())
                {
                    chapter.name
                } else {
                    format!("session-sync-{}", digest(chapter.name))
                };
                let path = session_store::workspace_session_dir(root).join(format!("{name}.jsonl"));
                if !path.try_exists().map_err(|e| e.to_string())? {
                    let mut session = empty_session(chapter.title, self.default_config(root));
                    session.session_file = Some(path.to_string_lossy().to_string());
                    session.messages = messages;
                    Chat::new(root.into(), session).save()?;
                }
            }
            local = incoming;
            seen.extend(ids(&other_turns));
            seen.extend(old.iter().cloned());
            seen.extend(incoming_ids);
            base = Some(peer.generation);
        } else {
            receipts.insert(peer.host_id, peer.revision);
            let fresh = merge_chat(&local, incoming, &seen);
            seen.extend(ids(&fresh));
            seen.extend(old.iter().cloned());
            if !fresh.is_empty()
                && peer.base.as_ref().is_some_and(|b| *b != generation)
                && !local.is_empty()
            {
                let key = digest(serde_json::to_vec(&ids(&fresh)).unwrap());
                let name = format!("session-sync-{key}");
                let title = "Fallback conversation";
                let path = session_store::workspace_session_dir(root).join(format!("{name}.jsonl"));
                let mut summary = ChatMessage::user(
                    &context::chapter_handoff_message(
                        title,
                        &name,
                        &context::fallback_handoff(&fresh),
                    ),
                    &[],
                );
                summary.is_summary = true;
                summary.msg_id = format!("handoff-{key}");
                if !path.exists() {
                    let mut session = empty_session(title.into(), self.default_config(root));
                    session.session_file = Some(path.to_string_lossy().to_string());
                    session.messages = fresh;
                    Chat::new(root.into(), session).save()?;
                }
                if !old.contains(&summary.msg_id) {
                    local.push(summary);
                }
            } else if !fresh.is_empty() {
                local.extend(fresh);
                // Keep the chapter's opening summary at the front.
                let start = usize::from(local.first().is_some_and(|m| m.is_summary));
                local[start..].sort_by_key(|m| m.created_at);
            }
        }
        // Each component commits atomically. A failed operation is never
        // acknowledged. A retry can safely replay the other components.

        self.assistant.memory.merge(peer.memory)?;
        self.assistant.schedules.merge(peer.schedules)?;
        let memory_changed = snapshot.memory != self.assistant.memory.snapshot()?;
        let schedules_changed = snapshot.schedules != self.assistant.schedules.snapshot()?;
        if (chat.is_some() && (memory_changed || schedules_changed))
            || old != ids(&local)
            || (fallback && protocol::messages_to_json(&local) != snapshot.messages)
        {
            self.write_synced_chat(root, chat.as_deref(), local)?;
        }
        let hub = &mut self.assistant.hub;
        if hub.seen != seen || hub.base != base || hub.receipts != receipts {
            let old_receipts = std::mem::replace(&mut hub.receipts, receipts);
            let old_seen = std::mem::replace(&mut hub.seen, seen);
            let old_base = std::mem::replace(&mut hub.base, base);
            if let Err(e) = hub.save() {
                hub.receipts = old_receipts;
                hub.seen = old_seen;
                hub.base = old_base;
                return Err(e);
            }
        }
        if memory_changed {
            self.notify_memory();
        }
        if schedules_changed {
            self.notify_schedules();
        }
        Ok(json!({"ok":true}))
    }
    fn write_synced_chat(
        &mut self,
        root: &str,
        id: Option<&str>,
        messages: Vec<ChatMessage>,
    ) -> Result<(), String> {
        let id = if let Some(id) = id {
            let chat = self.load_chat(root, id)?;
            let previous = std::mem::replace(&mut chat.session.messages, messages);
            chat.session.wire_cache = None;
            let key = acp_session_key_for(id, chat.session.config.as_ref());
            if let Err(e) = chat.save() {
                chat.session.messages = previous;
                return Err(e);
            }
            self.acp.close(&key);
            id.to_string()
        } else {
            let mut session = empty_session(
                context::chapter_title(Local::now().timestamp()),
                self.default_config(root),
            );
            session.messages = messages;
            let mut chat = Chat::new(root.into(), session);
            chat.save()?;
            let id = chat.id().ok_or("Missing chat id")?.to_owned();
            self.chats.insert(id.clone(), chat);
            id
        };
        self.assistant
            .context_meta
            .sync_active(&id, Local::now().timestamp());
        self.notify("chat_reloaded", json!({"chat":id}));
        self.notify("chats_changed", json!({"root":root}));
        self.notify_assistant_context(root, Some(&id));
        Ok(())
    }
}

// TCP reachability only. Never log in to, or run a command on, the primary.
// Require an observed success before trusting this address. An unknown network
// error, a refused connection (the host responded), or a stale result vetoes a run.
#[derive(Default)]
struct CronGuard {
    verified: bool,
    missing: Option<Instant>,
    last: Option<Instant>,
    probe: Option<std::sync::mpsc::Receiver<(Instant, bool, bool)>>,
}
impl CronGuard {
    fn observe(&mut self, now: Instant, timeout: bool) -> bool {
        if !timeout {
            self.missing = None;
            return false;
        }
        self.verified
            && now.saturating_duration_since(*self.missing.get_or_insert(now))
                >= Duration::from_secs(900)
    }
}
impl Hub {
    // Give the client time to reconcile last_run after startup or wake.
    pub(super) fn primary_ready(&mut self, gap: Duration) -> bool {
        if self.role.cron_secondary.is_none() {
            return true;
        }
        if gap >= Duration::from_secs(60) {
            self.resumed = None;
        }
        self.resumed.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(60)
    }
    pub(super) fn allow_cron(&mut self, due: bool) -> bool {
        let Some(address) = self.role.cron_probe.filter(|_| {
            self.standby()
                && self.base.is_some()
                && !self.broken
                && self.role.host != "local"
                && self.role.cron_secondary.as_ref() == Some(&self.role.host)
        }) else {
            return false;
        };
        let guard = &mut self.guard;
        if let Some(rx) = guard.probe.take() {
            match rx.try_recv() {
                Ok((at, timeout, success)) if at.elapsed() < Duration::from_secs(4) => {
                    guard.verified |= success;
                    let ready = guard.observe(at, timeout);
                    if ready && due {
                        return true;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    guard.probe = Some(rx);
                    return false;
                }
                _ => guard.missing = None,
            }
        }
        if guard
            .last
            .is_some_and(|t| t.elapsed() > Duration::from_secs(90))
        {
            guard.missing = None;
        }
        if guard
            .last
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(if due { 5 } else { 30 }))
        {
            let (tx, rx) = std::sync::mpsc::channel();
            guard.last = Some(Instant::now());
            guard.probe = Some(rx);
            std::thread::spawn(move || {
                let result = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(2));
                let _ = tx.send((
                    Instant::now(),
                    result
                        .as_ref()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::TimedOut),
                    result.is_ok(),
                ));
            });
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn isolated(name: &str) -> (Server, String) {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), name, "dir");
        std::fs::create_dir_all(&dir).unwrap();
        let mut server = super::super::tests::test_server();
        server.assistant.hub = Hub {
            host_id: name.into(),
            path: Some(dir.join("hub.json")),
            ..Default::default()
        };
        server.assistant.context_meta = MetaStore::load(dir.join("context.json"));
        server.assistant.memory = MemoryStore::load(dir.join("memory.json"));
        server.assistant.schedules = Store::load(dir.join("schedules.json"));
        let root = dir.to_string_lossy().to_string();
        server
            .sync_in(
                &root,
                "assistant.sync_configure",
                &json!({"host":name,"assistant_hosts":["main","backup"]}),
            )
            .unwrap();
        (server, root)
    }
    fn export(server: &mut Server, root: &str) -> Value {
        server
            .sync_in(root, "assistant.sync_export", &json!({}))
            .unwrap()
    }
    fn import(server: &mut Server, root: &str, snapshot: &Value, revision: &Value) {
        server
            .sync_in(
                root,
                "assistant.sync_import",
                &json!({"snapshot":snapshot,"expected_revision":revision}),
            )
            .unwrap();
    }
    #[test]
    fn warm_merge_retry_then_compaction_and_handoff() {
        let (mut hub, h) = isolated("main");
        let (mut backup, b) = isolated("backup");
        let mut msg = ChatMessage::user("before", &[]);
        msg.created_at = 1;
        hub.write_synced_chat(&h, None, vec![msg.clone()]).unwrap();
        let first = export(&mut hub, &h);
        let empty = export(&mut backup, &b);
        import(&mut backup, &b, &first, &empty["revision"]);
        assert_eq!(export(&mut backup, &b)["messages"], json!([]));
        let bid = backup.assistant_chat(&b).unwrap();
        let hid = hub.assistant_chat(&h).unwrap();
        let mut later = ChatMessage::user("later", &[]);
        later.created_at = 4;
        hub.write_synced_chat(&h, Some(&hid), vec![msg.clone(), later])
            .unwrap();
        let mut report = ChatMessage::user("[Work finished] first", &[]);
        report.created_at = 2;
        backup
            .write_synced_chat(&b, Some(&bid), vec![msg.clone(), report.clone()])
            .unwrap();
        let delta = export(&mut backup, &b);
        import(&mut hub, &h, &delta, &Value::Null);
        let merged = export(&mut hub, &h);
        assert_eq!(merged["messages"][1]["content"], report.text);
        import(&mut hub, &h, &delta, &Value::Null);
        assert_eq!(merged, export(&mut hub, &h));
        // Interrupted after upstream commit. A later report must survive a stale downlink.
        backup
            .write_synced_chat(
                &b,
                Some(&bid),
                vec![msg, report, ChatMessage::user("new offline topic", &[])],
            )
            .unwrap();
        assert!(
            backup
                .sync_in(
                    &b,
                    "assistant.sync_import",
                    &json!({"snapshot":merged,"expected_revision":delta["revision"]})
                )
                .is_err()
        );
        hub.finish_assistant_compaction(&h, &hid, 2, Ok("summary".into()));
        let pending = export(&mut backup, &b);
        import(&mut hub, &h, &pending, &Value::Null);
        import(&mut hub, &h, &pending, &Value::Null);
        assert_eq!(hub.assistant_chat(&h), Some(hid.clone()));
        let after = export(&mut hub, &h);
        assert_eq!(after["messages"].as_array().unwrap().len(), 3);
        assert!(
            after["messages"][2]["content"]
                .as_str()
                .unwrap()
                .contains("new offline topic")
        );
        let files =
            session_store::list_session_files(&session_store::workspace_session_dir(&h)).unwrap();
        assert_eq!(files.len(), 2);
        let archive = files.iter().find(|f| f.0 != hid).unwrap();
        let messages = session_store::load_session_messages(&archive.0).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "new offline topic");
        import(&mut backup, &b, &after, &pending["revision"]);
        assert_eq!(export(&mut backup, &b)["messages"], json!([]));
    }
    #[test]
    fn rotation_preserves_primary_handoff_and_archives_offline_delta_once() {
        let (mut hub, h) = isolated("main");
        let (mut backup, b) = isolated("backup");
        hub.write_synced_chat(&h, None, vec![ChatMessage::user("early", &[])])
            .unwrap();
        let old = hub.assistant_chat(&h).unwrap();
        let first = export(&mut hub, &h);
        let empty = export(&mut backup, &b);
        import(&mut backup, &b, &first, &empty["revision"]);
        let previous = backup.assistant_chat(&b).unwrap();
        let mut turns = backup.chats[&previous].session.messages.clone();
        turns.push(ChatMessage::user("fallback report", &[]));
        backup
            .write_synced_chat(&b, Some(&previous), turns)
            .unwrap();
        hub.finish_assistant_rotation(&h, &old, "Before", Ok("primary handoff".into()));
        let current = hub.assistant_chat(&h).unwrap();
        assert_ne!(old, current);
        let delta = export(&mut backup, &b);
        import(&mut hub, &h, &delta, &Value::Null);
        import(&mut hub, &h, &delta, &Value::Null);
        let merged = export(&mut hub, &h);
        assert!(
            merged["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("primary handoff")
        );
        assert_eq!(merged["messages"].as_array().unwrap().len(), 2);
        assert_eq!(merged["chapters"].as_array().unwrap().len(), 2);
        assert_eq!(hub.assistant_chat(&h).unwrap(), current);
        import(&mut backup, &b, &merged, &delta["revision"]);
        import(&mut backup, &b, &merged, &delta["revision"]);
        assert_eq!(export(&mut backup, &b)["messages"], json!([]));
    }
    #[test]
    fn secondary_requires_verification_grace_and_latest_probe() {
        let mut hub = Hub::default();
        hub.role.host = "second".into();
        hub.role.assistant_hosts = vec!["primary".into(), "second".into()];
        assert!(!hub.allow_cron(true));
        let now = Instant::now();
        let mut guard = CronGuard::default();
        assert!(!guard.observe(now, true));
        assert!(!guard.observe(now + Duration::from_secs(901), true));
        guard.verified = true;
        assert!(!guard.observe(now, false));
        assert!(!guard.observe(now, true));
        assert!(!guard.observe(now + Duration::from_secs(899), true));
        assert!(guard.observe(now + Duration::from_secs(900), true));
        assert!(!guard.observe(now + Duration::from_secs(901), false));
        assert!(!guard.observe(now + Duration::from_secs(902), true));
    }
}
