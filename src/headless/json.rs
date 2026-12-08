use super::*;

pub(super) fn git_state_json(state: &crate::git::GitState) -> Value {
    let entries = |entries: &[crate::git::GitEntry]| {
        entries
            .iter()
            .map(|e| json!({"path": e.path, "status": e.status.to_string()}))
            .collect::<Vec<_>>()
    };
    json!({
        "repo": state.repo,
        "branch": state.branch,
        "branches": state.branches,
        "ahead": state.ahead,
        "behind": state.behind,
        "staged": entries(&state.staged),
        "unstaged": entries(&state.unstaged),
        "log": state.log.iter().map(|c| json!({
            "hash": c.hash,
            "date": c.date,
            "author": c.author,
            "message": c.message,
        })).collect::<Vec<_>>(),
        "diff": state.diff.as_ref().map(|(title, text)| json!({"title": title, "text": text})),
        "error": state.error,
    })
}

pub(super) fn quota_json(
    kind: LlmProviderKind,
    enabled: Option<bool>,
    snapshot: Option<crate::router::quota::QuotaSnapshot>,
) -> Value {
    let now = crate::router::quota::now_secs();
    let Some(snap) = snapshot else {
        return json!({
            "provider": kind.slug(),
            "supported": enabled.is_some(),
            "enabled": enabled.unwrap_or(false),
            "windows": [],
        });
    };
    let windows: Vec<Value> = snap
        .windows
        .iter()
        .map(|w| {
            // A window whose reset already passed is empty again.
            let (used, resets_in) = match w.resets_at {
                Some(t) if t <= now => (0.0, None),
                Some(t) => (w.used_pct, Some(t - now)),
                None => (w.used_pct, None),
            };
            json!({
                "label": w.label,
                "used_pct": used,
                "resets_in": resets_in,
                "scope": w.model_scope,
            })
        })
        .collect();
    json!({
        "provider": kind.slug(),
        "supported": true,
        "enabled": true,
        "windows": windows,
        "plan": snap.plan,
        "credits_left": snap.credits_left,
        "limit_reached": snap.limit_reached,
        "error": snap.error,
    })
}

pub(super) fn config_json(config: &SessionConfig) -> Value {
    json!({
        "provider": config.provider.slug(),
        "label": crate::app::composer::composer_provider_label(config.provider),
        "model": config.model_id,
        "effort": config.effort,
    })
}

pub(super) fn head(s: &str, max_chars: usize) -> (&str, bool) {
    match s.char_indices().nth(max_chars) {
        Some((end, _)) => (&s[..end], true),
        None => (s, false),
    }
}

pub(super) fn tail(s: &str, max_chars: usize) -> (&str, bool) {
    let count = s.chars().count();
    if count <= max_chars {
        return (s, false);
    }
    let start = s
        .char_indices()
        .nth(count - max_chars)
        .map_or(0, |(i, _)| i);
    (&s[start..], true)
}

/// One line saying what a tool call is about: the command, path or query.
pub(super) fn tool_subject(name: &str, args: Option<&Value>) -> String {
    let Some(args) = args else {
        return String::new();
    };
    let keys: &[&str] = match name {
        "bash" => &["command"],
        "move" => &["from"],
        _ => &[
            "path",
            "file_path",
            "command",
            "pattern",
            "query",
            "url",
            "description",
        ],
    };
    keys.iter()
        .find_map(|key| args.get(key).and_then(Value::as_str))
        .map(|s| s.lines().next().unwrap_or_default().to_string())
        .unwrap_or_default()
}

pub(super) fn message_json(message: &ChatMessage) -> Value {
    if message.role == MsgRole::User {
        let attachments: Vec<Value> = message
            .attachments
            .iter()
            .map(|a| match a {
                UserAttachment::Text { name, .. } => json!(name),
                UserAttachment::Image { mime, .. } => json!(format!("image ({mime})")),
            })
            .collect();
        let images: Vec<Value> = message
            .attachments
            .iter()
            .enumerate()
            .filter_map(|(index, a)| match a {
                UserAttachment::Image { mime, .. } => Some(json!({"index": index, "mime": mime})),
                UserAttachment::Text { .. } => None,
            })
            .collect();
        return json!({
            "role": "user",
            "text": crate::app::mentions::strip_mention_context(&message.text),
            "summary": message.is_summary,
            "attachments": attachments,
            "images": images,
        });
    }
    let blocks: Vec<Value> = message
        .blocks
        .iter()
        .map(|block| match block {
            AssistantBlock::Thinking(text) => json!({"type": "thinking", "text": text}),
            AssistantBlock::Answer(text) => json!({"type": "answer", "text": text}),
            AssistantBlock::Tool {
                tool_call_id,
                name,
                args_summary,
                output,
                diff,
                is_error,
                full_output_path,
                output_truncated,
                metadata,
            } => {
                let args: Option<Value> = args_summary
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok());
                let status = match (metadata.as_deref().map(|m| m.status), is_error) {
                    (Some(ToolStatus::Pending), _) => "pending",
                    (Some(ToolStatus::InProgress), _) => "in_progress",
                    (Some(ToolStatus::Failed), _) | (None, Some(true)) => "failed",
                    (Some(ToolStatus::Interrupted), _) => "interrupted",
                    (Some(ToolStatus::Completed), _) | (None, Some(false)) => "completed",
                    (None, None) if message.streaming => "in_progress",
                    (None, None) => "completed",
                };
                let title = metadata
                    .as_deref()
                    .map(|m| m.title.trim())
                    .filter(|t| !t.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| tool_subject(name, args.as_ref()));
                let (output, output_cut) = tail(output, TOOL_OUTPUT_TAIL);
                let (diff, diff_cut) = diff
                    .as_deref()
                    .map(|d| head(d, DIFF_MAX))
                    .map_or((None, false), |(d, cut)| (Some(d), cut));
                // The checklist is rebuilt from `todo_write` args, so those stay whole.
                let args_text = args_summary.as_deref().map(|s| {
                    if name == "todo_write" {
                        s
                    } else {
                        head(s, TOOL_ARGS_MAX).0
                    }
                });
                json!({
                    "type": "tool",
                    "id": tool_call_id,
                    "name": metadata.as_deref().and_then(|m| m.name.clone()).unwrap_or_else(|| name.clone()),
                    "kind": metadata.as_deref().map(|m| m.kind.as_str()).unwrap_or_default(),
                    "title": title,
                    "status": status,
                    "args": args_text,
                    "output": output,
                    "output_truncated": *output_truncated || output_cut,
                    "diff": diff,
                    "diff_truncated": diff_cut,
                    "full_output_path": full_output_path,
                    "locations": metadata.as_deref().map(|m| {
                        m.locations.iter().map(|l| json!({"path": l.path, "line": l.line})).collect::<Vec<_>>()
                    }).unwrap_or_default(),
                })
            }
        })
        .collect();
    json!({
        "role": "assistant",
        "streaming": message.streaming,
        "blocks": blocks,
        "evidence": message.evidence,
        "route": message.route.as_deref().map(|route| json!({
            "provider": route.provider.slug(),
            "label": crate::app::composer::composer_provider_label(route.provider),
            "model": route.model,
            "reason": route.reason,
            "failover_from": route.failover_from,
            "direct": route.direct,
        })),
        "worked_secs": message.worked_duration.map(|d| d.as_secs()),
    })
}
