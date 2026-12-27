//! Which chat a browser call comes from.
//!
//! oxi's own agent passes it along with the call. An external agent's MCP process gets it in its
//! environment ([`CHAT_ENV`]) and sends it over the bridge with every call. What arrives there is
//! untrusted: it only names a chat, and the app decides whether it has that chat in that worktree
//! (see [`super::agent_pages`]).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The chat an MCP process belongs to, as JSON. An older oxi sets none.
pub const CHAT_ENV: &str = "OXI_BROWSER_CHAT";

/// A chat, and the worktree it works in. Both must hold for a call to be let through, so a chat
/// name that is wrong or out of date can't lead to another worktree's pages.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ChatIdentity {
    /// Its session file, or [`crate::model::ChatId::unsaved_key`] while it has none.
    pub chat: String,
    pub worktree: PathBuf,
}

impl ChatIdentity {
    /// The chat whose agent session key is `session_key`, working in `worktree`.
    pub fn new(session_key: &str, worktree: &Path) -> Self {
        Self {
            chat: crate::orchestrator::Role::plain_key(session_key).to_owned(),
            worktree: worktree.to_path_buf(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({ "chat": self.chat, "worktree": self.worktree.to_string_lossy() })
    }

    /// `None` for a caller that sends no identity. One that can't be read is an error, not a
    /// caller without one.
    pub fn from_json(value: &Value) -> Result<Option<Self>, String> {
        if value.is_null() {
            return Ok(None);
        }
        let field = |name: &str| value[name].as_str().filter(|s| !s.trim().is_empty());
        match (field("chat"), field("worktree")) {
            (Some(chat), Some(worktree)) => Ok(Some(Self {
                chat: chat.to_owned(),
                worktree: PathBuf::from(worktree),
            })),
            _ => Err("this browser call names its chat in a way oxi can't read".into()),
        }
    }

    /// The chat this MCP process belongs to.
    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(raw) = std::env::var_os(CHAT_ENV) else {
            return Ok(None);
        };
        // Unreadable JSON is passed on as a value that isn't an identity either.
        let value = serde_json::from_str(&raw.to_string_lossy()).unwrap_or(json!(""));
        match value {
            Value::Null => Self::from_json(&json!("")),
            value => Self::from_json(&value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identity_survives_the_trip_and_names_the_chat_without_its_role() {
        for key in [
            "/chats/a.jsonl",
            "/chats/a.jsonl#lead",
            "/chats/a.jsonl#worker",
        ] {
            let sent = ChatIdentity::new(key, Path::new("/work"));
            assert_eq!(sent.chat, "/chats/a.jsonl");
            assert_eq!(ChatIdentity::from_json(&sent.to_json()), Ok(Some(sent)));
        }
    }

    #[test]
    fn a_broken_identity_is_an_error_and_not_a_caller_without_one() {
        assert_eq!(ChatIdentity::from_json(&Value::Null), Ok(None));
        for broken in [
            json!("a"),
            json!({}),
            json!({"chat": "a"}),
            json!({"chat": "a", "worktree": 3}),
            json!({"chat": " ", "worktree": "/work"}),
        ] {
            assert!(ChatIdentity::from_json(&broken).is_err(), "{broken}");
        }
    }
}
