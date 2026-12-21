//! RFC 7396 JSON Merge Patch helpers shared between the headless server (`settings.set`)
//! and the desktop client when editing a remote server's settings.

use serde_json::{Map, Value};

/// RFC 7396 merge patch: objects merge key by key, `null` removes, anything else replaces.
pub fn merge(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let target = target.as_object_mut().expect("made an object above");
    for (key, value) in patch {
        if value.is_null() {
            target.remove(key);
        } else {
            merge(target.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}

/// Build the smallest RFC 7396 merge patch that turns `before` into `after`.
/// Returns an empty JSON object when nothing changed.
///
/// Sending a diff rather than the full settings object ensures that if the remote server
/// runs a newer `oxi` version with extra fields, untouched fields are left intact.
pub fn json_diff(before: &Value, after: &Value) -> Value {
    match (before, after) {
        (Value::Object(b), Value::Object(a)) => {
            let mut diff = Map::new();
            for (k, av) in a {
                match b.get(k) {
                    Some(bv) if bv == av => {}
                    Some(bv) => {
                        let sub = json_diff(bv, av);
                        if !sub.as_object().is_some_and(Map::is_empty) {
                            diff.insert(k.clone(), sub);
                        }
                    }
                    None => {
                        if !av.is_null() {
                            diff.insert(k.clone(), av.clone());
                        }
                    }
                }
            }
            for k in b.keys() {
                if !a.contains_key(k) {
                    diff.insert(k.clone(), Value::Null);
                }
            }
            Value::Object(diff)
        }
        _ => after.clone(),
    }
}

/// True when `patch` is an empty JSON object (no changes to send).
pub fn is_empty_patch(patch: &Value) -> bool {
    patch.as_object().is_some_and(Map::is_empty)
}

/// The secrets aren't serialized, so the patched settings come back without them.
pub(crate) fn carry_secrets(from: &super::AppSettings, to: &mut super::AppSettings) {
    for (kind, cfg) in &from.providers {
        if let Some(next) = to.providers.get_mut(kind) {
            next.api_key = cfg.api_key.clone();
        }
    }
    to.github_token = from.github_token.clone();
    to.image_gen.api_key = from.image_gen.api_key.clone();
    for server in &mut to.mcp_servers {
        if let Some(old) = from.mcp_servers.iter().find(|s| s.name == server.name) {
            server.bearer_token = old.bearer_token.clone();
            server.env = old.env.clone();
            server.headers = old.headers.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn merge_patch_replaces_merges_and_removes() {
        let mut target = json!({"a": 1, "b": {"c": 2, "d": 3}, "e": [1]});
        merge(
            &mut target,
            &json!({"a": 5, "b": {"c": null, "x": 1}, "e": [2, 3]}),
        );
        assert_eq!(target, json!({"a": 5, "b": {"d": 3, "x": 1}, "e": [2, 3]}));
    }

    #[test]
    fn diff_round_trips_nested_objects_arrays_and_removals() {
        let before = json!({
            "theme": "dark",
            "nested": {"keep": 1, "change": "old", "drop": true},
            "list": [1, 2],
            "same": {"x": 9}
        });
        let after = json!({
            "theme": "light",
            "nested": {"keep": 1, "change": "new", "added": 42},
            "list": [1, 2, 3],
            "same": {"x": 9}
        });
        let patch = json_diff(&before, &after);
        assert_eq!(
            patch,
            json!({
                "theme": "light",
                "nested": {"change": "new", "added": 42, "drop": null},
                "list": [1, 2, 3]
            })
        );
        let mut applied = before.clone();
        merge(&mut applied, &patch);
        assert_eq!(applied, after);
    }

    #[test]
    fn identical_values_produce_empty_patch() {
        let v = json!({"a": 1, "b": {"c": [1, 2]}});
        let patch = json_diff(&v, &v);
        assert!(is_empty_patch(&patch));
    }

    #[test]
    fn diff_preserves_unknown_server_fields_when_applied() {
        let client_before = json!({"a": 1, "b": "old"});
        let client_after = json!({"a": 1, "b": "new"});
        let patch = json_diff(&client_before, &client_after);
        let mut server = json!({"a": 1, "b": "old", "future_field": {"v": 99}});
        merge(&mut server, &patch);
        assert_eq!(
            server,
            json!({"a": 1, "b": "new", "future_field": {"v": 99}})
        );
    }
}
