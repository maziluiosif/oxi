//! Atomic on-disk snapshot. Accept the old bare array indefinitely.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Deletes = BTreeMap<String, i64>;

#[derive(Deserialize, Serialize, Clone, PartialEq)]
pub struct Replica<T> {
    pub items: Vec<T>,
    pub tombstones: Deletes,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Disk<T> {
    Current(Replica<T>),
    Legacy(Vec<T>),
}

pub fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> serde_json::Result<Replica<T>> {
    Ok(match serde_json::from_slice(bytes)? {
        Disk::Current(v) => v,
        Disk::Legacy(items) => Replica {
            items,
            tombstones: Deletes::new(),
        },
    })
}

pub fn merge_deletes(local: &mut Deletes, remote: Deletes) {
    for (key, t) in remote {
        let at = local.entry(key).or_default();
        *at = (*at).max(t);
    }
}

pub fn digest(data: impl AsRef<[u8]>) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::assistant::{memory, schedule};
    use serde_json::json;
    #[test]
    fn old_files_lww_local_ids_and_durable_tombstones() {
        let dir = crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "replica", "dir");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memory.json");
        std::fs::write(
            &path,
            json!([{"id":"m7","section":"profile","key":"Language","content":"en","created":10}])
                .to_string(),
        )
        .unwrap();
        let mut memory = memory::Store::load(path.clone());
        let stale = memory.snapshot().unwrap();
        let mut newer = stale.clone();
        let row = &mut newer.items[0];
        row.id = "m1".into();
        row.key = "language".into();
        row.updated = 20;
        row.content = "ro".into();
        memory.merge(newer.clone()).unwrap();
        memory.merge(stale).unwrap();
        assert_eq!(memory.items()[0].id, "m7");
        assert_eq!(memory.items()[0].content, "ro");
        memory.delete(Some("m7"), None, None).unwrap();
        let mut memory = memory::Store::load(path);
        memory.merge(newer).unwrap();
        assert!(memory.items().is_empty());

        let path = dir.join("schedules.json");
        std::fs::write(&path,json!([{"title":"job","prompt":"hi","cron":"*/10 * * * *","created":100,"enabled":true,"next_run":200,"last_run":1200}]).to_string()).unwrap();
        let mut store = schedule::Store::load(path.clone());
        let old = store.snapshot().unwrap();
        let mut updated = old.clone();
        let row = &mut updated.items[0];
        assert!(!row.id.is_empty());
        row.title = "edited".into();
        row.updated_at = 300;
        row.last_run = Some(600);
        store.merge(updated.clone()).unwrap();
        store.merge(old).unwrap();
        let job = store.items()[0].clone();
        assert_eq!(job.title, "edited");
        assert_eq!(job.last_run, Some(1200));
        assert_eq!(job.next_run, Some(1800));
        store.delete(&job.id).unwrap();
        let mut store = schedule::Store::load(path);
        store.merge(updated).unwrap();
        assert!(store.items().is_empty());
    }
    #[test]
    fn legacy_ids_are_stable_across_loads_and_roundtrip() {
        let path = crate::fsutil::unique_temp_path(
            &crate::app_dirs::test_root(),
            "assistant-legacy",
            "jsonl",
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let header = json!({"type":"session","id":"a"});
        let line = json!({"type":"message","message":{"role":"user","content":"hi"}});
        std::fs::write(&path, format!("{header}\n{line}\n{line}\n")).unwrap();
        let load = || crate::session_store::load_session_messages(path.to_str().unwrap()).unwrap();
        let messages = load();
        assert_eq!(messages[0].msg_id, load()[0].msg_id);
        assert_ne!(messages[0].msg_id, messages[1].msg_id);
        let wire = crate::remote::protocol::messages_to_json(&messages);
        assert_eq!(wire[0]["created_at"], 0);
        assert_eq!(wire[0]["msg_id"], messages[0].msg_id);
    }
}
