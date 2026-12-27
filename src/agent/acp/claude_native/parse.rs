use super::*;

/// Build CLI flags for `claude --output-format stream-json --input-format stream-json`.
pub(in crate::agent::acp) fn build_claude_args(
    extra_args: &[String],
    mcp_config_path: &Path,
    resume_id: Option<&str>,
    model: &str,
    effort: &str,
) -> Vec<String> {
    let mut args = vec![
        "--output-format".into(),
        "stream-json".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--include-partial-messages".into(),
        "--permission-prompt-tool".into(),
        "stdio".into(),
        "--mcp-config".into(),
        mcp_config_path.to_string_lossy().into_owned(),
    ];
    if let Some(id) = resume_id.filter(|s| !s.is_empty()) {
        args.push("--resume".into());
        args.push(id.to_owned());
    }
    let m = model.trim();
    if !m.is_empty() && m != "default" {
        args.push("--model".into());
        args.push(m.to_owned());
    }
    let e = effort.trim();
    if !e.is_empty() && e != "default" {
        args.push("--effort".into());
        args.push(e.to_owned());
    }
    // Preserve custom user flags (e.g. --chrome, --add-dir) without duplicating managed flags.
    let mut skip_next = false;
    for arg in extra_args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(
            arg.as_str(),
            "--output-format" | "--input-format" | "--permission-prompt-tool"
        ) {
            skip_next = true;
            continue;
        }
        if arg == "--verbose" || arg == "--include-partial-messages" {
            continue;
        }
        args.push(arg.clone());
    }
    args
}

/// Write a temporary `--mcp-config` JSON file for Claude Code containing `oxi` + user servers.
pub(in crate::agent::acp) fn write_claude_mcp_config(
    dir: &Path,
    servers: &[McpServerConfig],
    evidence_dir: Option<&Path>,
    delegation_dir: Option<&Path>,
    chat: Option<&crate::browser::chat_identity::ChatIdentity>,
) -> Result<PathBuf, String> {
    let mut map = serde_json::Map::new();
    if let Some(oxi_mcp::ServerSpec {
        command,
        args,
        env: env_pairs,
    }) = oxi_mcp::server_spec(evidence_dir, delegation_dir, chat)
    {
        let env: serde_json::Map<String, Value> = env_pairs
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        map.insert(
            "oxi".into(),
            json!({
                "type": "stdio",
                "command": command,
                "args": args,
                "env": env,
            }),
        );
    }
    for s in mcp_servers::usable(servers) {
        let name = s.name.trim();
        if name.is_empty() || name == "oxi" {
            continue;
        }
        match s.transport {
            McpTransport::Stdio => {
                let (command, args) = if cfg!(windows) {
                    let mut wrapped = vec!["/D".into(), "/S".into(), "/C".into()];
                    wrapped.push(s.command.trim().to_owned());
                    wrapped.extend(s.args.iter().cloned());
                    ("cmd".to_owned(), wrapped)
                } else {
                    (s.command.trim().to_owned(), s.args.clone())
                };
                let env: serde_json::Map<String, Value> = s
                    .env_pairs()
                    .into_iter()
                    .map(|(k, v)| (k, Value::String(v)))
                    .collect();
                map.insert(
                    name.to_owned(),
                    json!({
                        "type": "stdio",
                        "command": command,
                        "args": args,
                        "env": env,
                    }),
                );
            }
            McpTransport::Http => {
                let mut headers = serde_json::Map::new();
                let token = s.bearer_token.trim();
                if !token.is_empty() {
                    headers.insert("Authorization".into(), json!(format!("Bearer {token}")));
                }
                map.insert(
                    name.to_owned(),
                    json!({
                        "type": "http",
                        "url": s.url.trim(),
                        "headers": headers,
                    }),
                );
            }
        }
    }
    let path = dir.join("claude-mcp-config.json");
    let bytes = serde_json::to_vec_pretty(&json!({ "mcpServers": map }))
        .map_err(|e| format!("Could not serialize Claude MCP config: {e}"))?;
    crate::fsutil::write_atomic(&path, &bytes)
        .map_err(|e| format!("Could not write Claude MCP config: {e}"))?;
    Ok(path)
}

pub(super) fn build_claude_user_content(
    text: &str,
    images: &[(String, Vec<u8>)],
    resources: &[PathBuf],
) -> Vec<Value> {
    let mut blocks = Vec::new();
    let mut full_text = text.to_owned();
    for path in resources {
        if let Ok(meta) = std::fs::metadata(path)
            && meta.is_file()
            && meta.len() <= super::super::EMBED_RESOURCE_MAX_BYTES
            && let Ok(content) = std::fs::read_to_string(path)
        {
            full_text.push_str(&format!(
                "\n\n<attached_file path=\"{}\">\n{}\n</attached_file>",
                path.display(),
                content
            ));
            continue;
        }
        full_text.push_str(&format!(
            "\n\n<attached_path>{}</attached_path>",
            path.display()
        ));
    }
    if !full_text.trim().is_empty() {
        blocks.push(json!({ "type": "text", "text": full_text }));
    }
    for (mime, data) in images {
        let b64 = base64::engine::general_purpose::STANDARD.encode(data);
        blocks.push(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": mime,
                "data": b64,
            }
        }));
    }
    if blocks.is_empty() {
        blocks.push(json!({ "type": "text", "text": "" }));
    }
    blocks
}

pub(super) fn parse_claude_models(v: &Value) -> Vec<ClaudeModel> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let value = m["value"].as_str()?.to_owned();
            let display_name = m["displayName"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&value)
                .to_owned();
            let description = m["description"].as_str().unwrap_or("").to_owned();
            let efforts: Vec<String> = m["supportedEffortLevels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            Some(ClaudeModel {
                value,
                display_name,
                description,
                efforts,
                supports_fast: m["supportsFastMode"].as_bool() == Some(true),
                supports_auto: m["supportsAutoMode"].as_bool() == Some(true),
            })
        })
        .collect()
}

pub(super) fn parse_claude_commands(v: &Value) -> Vec<AcpSlashCommand> {
    let mut cmds: Vec<AcpSlashCommand> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c["name"].as_str()?.trim().trim_start_matches('/');
            if name.is_empty() || name.contains(char::is_whitespace) {
                return None;
            }
            let description = c["description"].as_str().unwrap_or("").trim().to_owned();
            let hint = c["argumentHint"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            Some(AcpSlashCommand {
                name: name.to_owned(),
                description,
                hint,
            })
        })
        .collect();
    cmds.sort_by(|a, b| a.name.cmp(&b.name));
    cmds.dedup_by(|a, b| a.name == b.name);
    cmds
}

/// Map a Claude tool name to `(oxi_name, acp_kind, is_read_only)`.
pub(super) fn map_claude_tool_name(raw: &str) -> (String, &'static str, bool) {
    if let Some(oxi) = oxi_mcp::oxi_tool_name(raw) {
        // Evidence tools may run a command, which plan mode refuses like `bash`.
        let ro = crate::settings::oxi_tool_is_read_only(oxi)
            && !crate::evidence::tools::NAMES.contains(&oxi);
        return (oxi.to_owned(), "other", ro);
    }
    match raw {
        "Bash" => ("bash".into(), "execute", false),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => ("edit".into(), "edit", false),
        "Read" => ("read".into(), "read", true),
        "Grep" | "Glob" | "LS" => ("grep".into(), "search", true),
        "WebFetch" | "WebSearch" => ("web_fetch".into(), "fetch", true),
        "Agent" | "Task" | "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet" | "TodoWrite"
        | "EnterPlanMode" | "ExitPlanMode" | "AskUserQuestion" => ("task".into(), "think", true),
        other => (other.to_owned(), "other", false),
    }
}

pub(super) fn summarize_claude_tool_input(
    raw_name: &str,
    input: Option<&Value>,
) -> (String, Option<String>, Vec<ToolLocation>) {
    let Some(inp) = input else {
        return (String::new(), None, Vec::new());
    };
    let mut locations = Vec::new();
    let mut diff = None;
    let file_path = inp["file_path"]
        .as_str()
        .or_else(|| inp["path"].as_str())
        .or_else(|| inp["notebook_path"].as_str());
    if let Some(p) = file_path
        && !p.is_empty()
    {
        let line = inp["offset"].as_u64();
        locations.push(ToolLocation {
            path: p.to_owned(),
            line,
        });
    }
    match raw_name {
        "Bash" => {
            let title = inp["description"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| inp["command"].as_str())
                .unwrap_or("Bash")
                .to_owned();
            return (title, None, locations);
        }
        "Edit" => {
            if let (Some(path), Some(old), Some(new)) = (
                file_path,
                inp["old_string"].as_str(),
                inp["new_string"].as_str(),
            ) {
                let d = crate::agent::tools::make_unified_diff(path, old, new);
                if !d.is_empty() {
                    diff = Some(d);
                }
            }
            let title = file_path
                .map(|p| format!("Edit {p}"))
                .unwrap_or_else(|| "Edit".into());
            return (title, diff, locations);
        }
        "Write" => {
            if let (Some(path), Some(content)) = (file_path, inp["content"].as_str()) {
                let d = crate::agent::tools::make_unified_diff(path, "", content);
                if !d.is_empty() {
                    diff = Some(d);
                }
            }
            let title = file_path
                .map(|p| format!("Write {p}"))
                .unwrap_or_else(|| "Write".into());
            return (title, diff, locations);
        }
        "Read" => {
            let title = file_path
                .map(|p| format!("Read {p}"))
                .unwrap_or_else(|| "Read".into());
            return (title, None, locations);
        }
        "Grep" | "Glob" => {
            let pat = inp["pattern"].as_str().unwrap_or("");
            let title = if pat.is_empty() {
                raw_name.to_owned()
            } else {
                format!("{raw_name} {pat}")
            };
            return (title, None, locations);
        }
        _ => {}
    }
    (raw_name.to_owned(), diff, locations)
}

pub(super) fn is_claude_plan_file_edit(tool_name: &str, input: &Value) -> bool {
    if !matches!(tool_name, "Edit" | "Write" | "MultiEdit") {
        return false;
    }
    let Some(dir) = dirs::home_dir().map(|h| h.join(".claude").join("plans")) else {
        return false;
    };
    input["file_path"]
        .as_str()
        .is_some_and(|p| Path::new(p).starts_with(&dir))
}

pub(super) fn is_computer_use_tool(tool_name: &str) -> bool {
    let synthetic = json!({
        "name": tool_name,
        "_meta": { "claudeCode": { "toolName": tool_name } }
    });
    crate::computer_use::is_acp_tool(&synthetic)
}

/// Convert Claude `AskUserQuestion` `questions` array into oxi's `elicitation/create` form schema.
pub(in crate::agent::acp) fn claude_questions_to_elicitation(questions: &[Value]) -> Value {
    let mut properties = serde_json::Map::new();
    for (idx, q) in questions.iter().enumerate() {
        let key = format!("question_{idx}");
        let header = q["header"].as_str().unwrap_or("");
        let prompt = q["question"].as_str().unwrap_or("");
        let title = if header.is_empty() {
            prompt.to_owned()
        } else {
            format!("{header}: {prompt}")
        };
        let multi = q["multiSelect"].as_bool() == Some(true);
        let opts: Vec<Value> = q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                let label = o["label"].as_str()?;
                let mut entry = json!({
                    "const": label,
                    "title": label,
                    "description": o["description"].as_str().unwrap_or(""),
                });
                if let Some(preview) = o["preview"].as_str().filter(|p| !p.is_empty()) {
                    entry["_meta"] = json!({
                        "_claude/askUserQuestionOption": { "preview": preview }
                    });
                }
                Some(entry)
            })
            .collect();
        if multi {
            properties.insert(
                key.clone(),
                json!({
                    "type": "array",
                    "title": title,
                    "items": { "anyOf": opts },
                }),
            );
        } else {
            properties.insert(
                key.clone(),
                json!({
                    "type": "string",
                    "title": title,
                    "oneOf": opts,
                }),
            );
        }
        properties.insert(
            format!("{key}_custom"),
            json!({
                "type": "string",
                "title": "Other (optional)",
            }),
        );
    }
    json!({
        "mode": "form",
        "message": "Claude has a question for you:",
        "requestedSchema": {
            "type": "object",
            "properties": properties,
            "required": [],
        }
    })
}

/// Convert oxi's `ApprovalDecision::Elicitation` back into Claude's `AskUserQuestion` `answers` map.
pub(in crate::agent::acp) fn elicitation_to_claude_answers(
    questions: &[Value],
    decision: Option<ApprovalDecision>,
) -> Option<Value> {
    let resp = crate::agent::elicitation::response(decision);
    if resp["action"].as_str() != Some("accept") {
        return None;
    }
    let content = resp["content"].as_object()?;
    let mut answers = serde_json::Map::new();
    for (idx, q) in questions.iter().enumerate() {
        let Some(qtext) = q["question"].as_str() else {
            continue;
        };
        let key = format!("question_{idx}");
        let custom = content
            .get(&format!("{key}_custom"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(c) = custom {
            answers.insert(qtext.to_owned(), json!(c));
            continue;
        }
        match content.get(&key) {
            Some(Value::String(s)) if !s.trim().is_empty() => {
                answers.insert(qtext.to_owned(), json!(s.trim()));
            }
            Some(Value::Array(arr)) => {
                let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
                if !joined.is_empty() {
                    answers.insert(qtext.to_owned(), json!(joined.join(", ")));
                }
            }
            _ => {}
        }
    }
    Some(Value::Object(answers))
}

pub(super) fn extract_tool_result_text(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn parse_claude_usage(v: &Value) -> Option<TokenUsage> {
    let usage = TokenUsage {
        input_tokens: v["input_tokens"].as_u64().unwrap_or(0),
        output_tokens: v["output_tokens"].as_u64().unwrap_or(0),
        cache_read_input_tokens: v["cache_read_input_tokens"].as_u64().unwrap_or(0),
        cache_creation_input_tokens: v["cache_creation_input_tokens"].as_u64().unwrap_or(0),
        ..TokenUsage::default()
    };
    (!usage.is_zero()).then_some(usage)
}

/// The largest `contextWindow` in a `result`'s `modelUsage` (the main model; helpers such as
/// title generation run on smaller ones).
pub(super) fn model_context_window(model_usage: &Value) -> Option<u64> {
    model_usage
        .as_object()?
        .values()
        .filter_map(|e| e["contextWindow"].as_u64())
        .max()
        .filter(|w| *w > 0)
}

pub(super) fn claude_assistant_error_text(code: &str) -> &'static str {
    match code {
        "authentication_failed" => {
            "Claude Code authentication failed. Sign in again with `claude auth login`."
        }
        "billing_error" => "Claude Code billing error. Check your account or API credits.",
        "rate_limit" => "Claude Code rate limit exceeded. Try again later.",
        "overloaded" => "Claude API is temporarily overloaded. Try again shortly.",
        "model_not_found" => "Selected Claude model was not found.",
        "max_output_tokens" => "Claude reached its maximum output tokens.",
        _ => "Claude Code encountered an API error.",
    }
}

pub(super) fn extract_result_error(msg: &Value) -> Option<String> {
    if let Some(arr) = msg["errors"].as_array() {
        let joined: Vec<String> = arr
            .iter()
            .map(|err| crate::router::quota::provider_error(err, ""))
            .filter(|s| !s.trim().is_empty())
            .collect();
        if !joined.is_empty() {
            return Some(joined.join("\n"));
        }
    }
    msg["result"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod quota_tests {
    use super::*;
    #[test]
    fn structured_error_wins_over_generic_result() {
        let error = extract_result_error(
            &json!({"errors":[{"type":"rate_limit_error","message":"denied"}],"result":"failed"}),
        )
        .unwrap();
        assert!(crate::router::quota::is_quota_error(&error));
        assert_eq!(
            extract_result_error(&json!({"errors":["a","b"]})).unwrap(),
            "a\nb"
        );
    }
}
