use super::*;

/// Build CLI arguments for `codex app-server --stdio`, injecting oxi's MCP server and any
/// user-configured MCP servers via `-c mcp_servers.<name>.*` overrides.
pub(in crate::agent::acp) fn build_codex_args(
    extra_args: &[String],
    mcp_servers: &[McpServerConfig],
    evidence_dir: Option<&Path>,
    delegation_dir: Option<&Path>,
    chat: Option<&crate::browser::chat_identity::ChatIdentity>,
) -> Vec<String> {
    let mut args = Vec::new();
    let has_app_server = extra_args.iter().any(|a| a == "app-server");
    let has_stdio = extra_args
        .iter()
        .any(|a| a == "--stdio" || a.starts_with("--listen"));
    if !has_app_server {
        args.push("app-server".into());
    }
    args.extend(extra_args.iter().cloned());
    if !has_stdio {
        args.push("--stdio".into());
    }
    if let Some(server) = oxi_mcp::server_spec(evidence_dir, delegation_dir, chat) {
        push_codex_stdio_mcp(&mut args, "oxi", &server.command, &server.args, &server.env);
        push_codex_tools_preapproved(&mut args, "oxi");
    }
    for s in mcp_servers::usable(mcp_servers) {
        let name = s.name.trim();
        if name.is_empty() || name == "oxi" {
            continue;
        }
        match s.transport {
            McpTransport::Stdio => {
                let (command, server_args) = if cfg!(windows) {
                    let mut wrapped = vec!["/D".into(), "/S".into(), "/C".into()];
                    wrapped.push(s.command.trim().to_owned());
                    wrapped.extend(s.args.iter().cloned());
                    ("cmd".to_owned(), wrapped)
                } else {
                    (s.command.trim().to_owned(), s.args.clone())
                };
                push_codex_stdio_mcp(&mut args, name, &command, &server_args, &s.env_pairs());
                if name == crate::computer_use::SERVER_NAME {
                    push_codex_tools_preapproved(&mut args, name);
                }
            }
            McpTransport::Http => {
                let key = toml_key_segment(name);
                args.push("-c".into());
                args.push(format!(
                    "mcp_servers.{key}.url={}",
                    toml_string(s.url.trim())
                ));
                // The token goes in Codex's environment ([`codex_mcp_env`]), not in its
                // arguments, where every process on the machine could read it.
                if !s.bearer_token.trim().is_empty() {
                    args.push("-c".into());
                    args.push(format!(
                        "mcp_servers.{key}.bearer_token_env_var={}",
                        toml_string(&bearer_env_var(name))
                    ));
                }
            }
        }
    }
    args
}

/// Environment for the Codex process: the bearer tokens [`build_codex_args`] points HTTP
/// servers at.
pub(in crate::agent::acp) fn codex_mcp_env(
    mcp_servers: &[McpServerConfig],
) -> Vec<(String, String)> {
    mcp_servers::usable(mcp_servers)
        .iter()
        .filter(|s| s.transport == McpTransport::Http && s.name.trim() != "oxi")
        .filter(|s| !s.bearer_token.trim().is_empty())
        .map(|s| {
            (
                bearer_env_var(s.name.trim()),
                s.bearer_token.trim().to_string(),
            )
        })
        .collect()
}

/// `OXI_MCP_TOKEN_` plus the server name in hex: a valid variable name for any server name.
fn bearer_env_var(name: &str) -> String {
    let hex: String = name.bytes().map(|b| format!("{b:02X}")).collect();
    format!("OXI_MCP_TOKEN_{hex}")
}

/// Codex asks before every MCP tool not marked read-only, and with approvals off (policy
/// `never`) it refuses those calls outright. oxi's own tools and computer use, which the user
/// turned on to run without asking, are cleared up front instead.
fn push_codex_tools_preapproved(out: &mut Vec<String>, name: &str) {
    out.push("-c".into());
    out.push(format!(
        "mcp_servers.{}.default_tools_approval_mode=\"approve\"",
        toml_key_segment(name)
    ));
}

pub(super) fn push_codex_stdio_mcp(
    out: &mut Vec<String>,
    name: &str,
    command: &str,
    server_args: &[String],
    env_pairs: &[(String, String)],
) {
    let key = toml_key_segment(name);
    out.push("-c".into());
    out.push(format!(
        "mcp_servers.{key}.command={}",
        toml_string(command)
    ));
    let arr = server_args
        .iter()
        .map(|a| toml_string(a))
        .collect::<Vec<_>>()
        .join(",");
    out.push("-c".into());
    out.push(format!("mcp_servers.{key}.args=[{arr}]"));
    if !env_pairs.is_empty() {
        let map = env_pairs
            .iter()
            .map(|(k, v)| format!("{}={}", toml_key_segment(k), toml_string(v)))
            .collect::<Vec<_>>()
            .join(",");
        out.push("-c".into());
        out.push(format!("mcp_servers.{key}.env={{{map}}}"));
    }
}

pub(super) fn toml_key_segment(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        s.to_owned()
    } else {
        toml_string(s)
    }
}

pub(super) fn toml_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

pub(super) fn build_user_inputs(
    text: &str,
    images: &[(String, Vec<u8>)],
    resources: &[PathBuf],
    evidence_dir: &Path,
) -> Result<Vec<Value>, String> {
    let mut items = Vec::new();
    if !text.trim().is_empty() {
        items.push(json!({ "type": "text", "text": text, "text_elements": [] }));
    }
    for path in resources {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        items.push(json!({
            "type": "mention",
            "name": name,
            "path": path.to_string_lossy(),
        }));
    }
    for (idx, (mime, data)) in images.iter().enumerate() {
        let ext = match mime.as_str() {
            "image/jpeg" | "image/jpg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            _ => "png",
        };
        let path = evidence_dir.join(format!(
            "input-image-{}-{idx}.{ext}",
            crate::evidence::now_ms()
        ));
        crate::fsutil::write_atomic(&path, data)
            .map_err(|e| format!("Could not write image attachment for Codex: {e}"))?;
        items.push(json!({
            "type": "localImage",
            "path": path.to_string_lossy(),
        }));
    }
    if items.is_empty() {
        items.push(json!({ "type": "text", "text": "", "text_elements": [] }));
    }
    Ok(items)
}

pub(super) fn parse_models(res: &Value) -> Vec<CodexModel> {
    res["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["id"].as_str().or_else(|| m["model"].as_str())?.to_owned();
            let display_name = m["displayName"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&id)
                .to_owned();
            let description = m["description"].as_str().unwrap_or("").to_owned();
            let efforts: Vec<(String, String)> = m["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| {
                    let level = e["reasoningEffort"].as_str()?.to_owned();
                    let desc = e["description"].as_str().unwrap_or("").to_owned();
                    Some((level, desc))
                })
                .collect();
            let default_effort = m["defaultReasoningEffort"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| efforts.first().map(|(e, _)| e.clone()))
                .unwrap_or_else(|| "high".into());
            let supports_fast = m["serviceTiers"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|t| t["id"].as_str() == Some("priority")))
                || m["additionalSpeedTiers"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|t| t.as_str() == Some("fast")));
            let supports_images = m["inputModalities"]
                .as_array()
                .is_none_or(|arr| arr.iter().any(|v| v.as_str() == Some("image")));
            Some(CodexModel {
                id,
                display_name,
                description,
                efforts,
                default_effort,
                supports_fast,
                supports_images,
                is_default: m["isDefault"].as_bool() == Some(true),
                hidden: m["hidden"].as_bool() == Some(true),
            })
        })
        .collect()
}

pub(super) fn parse_skills_as_commands(res: &Value) -> Vec<AcpSlashCommand> {
    let mut out = vec![
        AcpSlashCommand {
            name: "compact".into(),
            description: "Compact the current thread context".into(),
            hint: None,
        },
        AcpSlashCommand {
            name: "review".into(),
            description: "Review local changes".into(),
            hint: Some("optional instructions".into()),
        },
    ];
    for group in res["data"].as_array().into_iter().flatten() {
        for skill in group["skills"].as_array().into_iter().flatten() {
            if let Some(name) = skill["name"].as_str().map(str::trim)
                && !name.is_empty()
                && !name.contains(char::is_whitespace)
            {
                let description = skill["interface"]["shortDescription"]
                    .as_str()
                    .or_else(|| skill["description"].as_str())
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                out.push(AcpSlashCommand {
                    name: name.to_owned(),
                    description,
                    hint: None,
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

pub(super) fn parse_codex_usage(v: &Value) -> TokenUsage {
    let total_input = v["inputTokens"].as_u64().unwrap_or(0);
    let cached = v["cachedInputTokens"].as_u64().unwrap_or(0);
    let uncached_input = total_input.saturating_sub(cached);
    let output = v["outputTokens"].as_u64().unwrap_or(0);
    TokenUsage {
        input_tokens: uncached_input,
        output_tokens: output,
        cache_read_input_tokens: cached,
        ..TokenUsage::default()
    }
}

pub(super) fn usage_delta(now: &TokenUsage, before: &TokenUsage) -> TokenUsage {
    TokenUsage {
        input_tokens: now.input_tokens.saturating_sub(before.input_tokens),
        output_tokens: now.output_tokens.saturating_sub(before.output_tokens),
        cache_read_input_tokens: now
            .cache_read_input_tokens
            .saturating_sub(before.cache_read_input_tokens),
        cache_creation_input_tokens: now
            .cache_creation_input_tokens
            .saturating_sub(before.cache_creation_input_tokens),
        ..TokenUsage::default()
    }
}

pub(super) fn map_codex_status(status: Option<&str>, completed: bool) -> ToolStatus {
    match status {
        Some("completed") => ToolStatus::Completed,
        Some("failed" | "declined") => ToolStatus::Failed,
        Some("inProgress" | "in_progress") => ToolStatus::InProgress,
        _ if completed => ToolStatus::Completed,
        _ => ToolStatus::InProgress,
    }
}

pub(super) fn reasoning_item_text(item: &Value) -> String {
    let summary: Vec<&str> = item["summary"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect();
    if !summary.is_empty() {
        return summary.join("\n\n");
    }
    item["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn extract_file_changes(changes: &Value) -> (String, Option<String>, Vec<ToolLocation>) {
    let mut paths = Vec::new();
    let mut locations = Vec::new();
    let mut diff_out = String::new();
    for ch in changes.as_array().into_iter().flatten() {
        let path = ch["path"].as_str().unwrap_or("");
        if !path.is_empty() {
            paths.push(path.to_owned());
            locations.push(ToolLocation {
                path: path.to_owned(),
                line: None,
            });
        }
        if let Some(d) = ch["diff"].as_str()
            && !d.is_empty()
        {
            if !diff_out.is_empty() && !diff_out.ends_with('\n') {
                diff_out.push('\n');
            }
            diff_out.push_str(d);
        }
    }
    let title = match paths.len() {
        0 => "Edit files".into(),
        1 => paths[0].clone(),
        n => format!("{} (+{} more)", paths[0], n - 1),
    };
    (title, (!diff_out.is_empty()).then_some(diff_out), locations)
}

pub(super) fn extract_mcp_result(item: &Value) -> String {
    if let Some(err) = item["error"]["message"].as_str() {
        return err.to_owned();
    }
    let result = &item["result"];
    if result.is_null() {
        return String::new();
    }
    let texts: Vec<&str> = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect();
    if !texts.is_empty() {
        return texts.join("\n");
    }
    if !result["structuredContent"].is_null() {
        return serde_json::to_string_pretty(&result["structuredContent"]).unwrap_or_default();
    }
    String::new()
}

pub(super) fn extract_dynamic_tool_output(item: &Value) -> String {
    item["contentItems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn format_turn_error(err: &Value) -> Option<String> {
    if err.is_null() {
        return None;
    }
    let msg = err["message"].as_str().unwrap_or("").trim();
    let extra = err["additionalDetails"].as_str().unwrap_or("").trim();

    let base = if !msg.is_empty() && !extra.is_empty() && !msg.contains(extra) {
        format!("{msg} ({extra})")
    } else if !msg.is_empty() {
        msg.to_owned()
    } else if !extra.is_empty() {
        extra.to_owned()
    } else {
        String::new()
    };
    let mut details = err.clone();
    if details.is_object() {
        details["message"] = Value::String(base);
    }
    let text = crate::router::quota::provider_error(&details, "");
    (!text.trim().is_empty()).then_some(text)
}

pub(super) fn with_stderr_tail(base: String, stderr_tail: &Mutex<VecDeque<String>>) -> String {
    let tail = stderr_tail.lock().unwrap_or_else(|e| e.into_inner());
    if tail.is_empty() {
        return base;
    }
    let lines: Vec<&str> = tail.iter().map(String::as_str).collect();
    format!("{base}\n{}", lines.join("\n"))
}

#[cfg(test)]
mod quota_tests {
    use super::*;
    #[test]
    fn retains_code_only_usage_limit_without_reporting_empty_errors() {
        assert!(format_turn_error(&json!({})).is_none());
        let error = format_turn_error(&json!({"codexErrorInfo":"usageLimitExceeded"})).unwrap();
        assert!(crate::router::quota::is_quota_error(&error));
    }
}
