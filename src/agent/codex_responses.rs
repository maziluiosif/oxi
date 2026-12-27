//! OpenAI Codex ChatGPT backend (`/codex/responses` SSE) — OAuth access token + `chatgpt-account-id`.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::time::Instant;

use futures_util::StreamExt;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::activity_log::{self, ActivityKind, StreamCapture};
use super::dispatch::{parse_tool_args, replay_tool_args, run_gated_tool, spawn_readonly_tool};
use super::events::{AgentEvent, TokenUsage};
use super::loop_ctx::LoopCtx;
use super::net::{MAX_STREAM_RETRIES, backoff_delay, send_with_retry, sleep_cancellable};
use super::tools::{MAX_TOOL_OUTPUT_CHARS, ToolResult};

#[derive(Default, Clone)]
struct ToolCallAccum {
    id: String,
    name: String,
    arguments: String,
}

/// Deduplicate `output_item.done` reasoning summary when streaming deltas already filled thinking.
#[derive(Default)]
struct CodexStreamState {
    got_thinking_delta: bool,
    /// Completed reasoning items (with `encrypted_content`) to replay in the next round's input.
    reasoning_items: Vec<Value>,
}

/// Find first SSE record boundary (`\r\n\r\n` or `\n\n`).
fn sse_record_end(buffer: &str) -> Option<(usize, usize)> {
    if let Some(i) = buffer.find("\r\n\r\n") {
        return Some((i, 4));
    }
    buffer.find("\n\n").map(|i| (i, 2))
}

/// Parse buffered SSE like `packages/ai` `parseSSE`: each record is separated by blank line;
/// only `data:` lines are joined and JSON-parsed (`event:` lines are ignored).
fn drain_codex_sse_blocks(
    buffer: &mut String,
    assistant_text: &mut String,
    pending_tools: &mut Vec<ToolCallAccum>,
    sse_state: &mut CodexStreamState,
    stream_error: &mut Option<String>,
    usage: &mut TokenUsage,
    tx: &Sender<AgentEvent>,
) {
    while let Some((idx, sep_len)) = sse_record_end(buffer) {
        let chunk = buffer[..idx].to_string();
        buffer.drain(..idx + sep_len);
        let data_payload: String = chunk
            .lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| l.starts_with("data:"))
            .map(|l| l.strip_prefix("data:").unwrap_or(l).trim())
            .collect::<Vec<_>>()
            .join("\n");
        if data_payload.is_empty() || data_payload == "[DONE]" {
            continue;
        }
        let v: Value = match serde_json::from_str(&data_payload) {
            Ok(v) => v,
            Err(_) => continue,
        };
        process_responses_event(
            &v,
            assistant_text,
            pending_tools,
            sse_state,
            stream_error,
            usage,
            tx,
        );
    }
}

fn format_codex_http_error(status: reqwest::StatusCode, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(d) = v.get("detail").and_then(|x| x.as_str()) {
            let mut s = format!("HTTP {}: {}", status.as_u16(), d);
            if d.contains("not supported") && d.contains("Codex") {
                s.push_str(
                    " Pick a model allowed for ChatGPT + Codex (not all GPT-5.x ids work with this account).",
                );
            }
            return s;
        }
        if let Some(m) = v.get("message").and_then(|x| x.as_str()) {
            return format!("HTTP {}: {}", status.as_u16(), m);
        }
    }
    format!("HTTP {}: {}", status.as_u16(), body)
}

/// Re-parse a `"HTTP {status}: {body}"` string from `send_with_retry` so the
/// Codex-specific hints in [`format_codex_http_error`] still apply.
fn reformat_codex_error(err: String) -> String {
    let Some(rest) = err.strip_prefix("HTTP ") else {
        return err;
    };
    let Some((status, body)) = rest.split_once(": ") else {
        return err;
    };
    // `StatusCode` displays as e.g. "429 Too Many Requests": take the leading number.
    let code = status
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .and_then(|c| reqwest::StatusCode::from_u16(c).ok());
    match code {
        Some(code) => format_codex_http_error(code, body),
        None => err,
    }
}

fn resolve_codex_post_url(base_url: &str) -> String {
    let raw = base_url.trim().trim_end_matches('/');
    if raw.ends_with("/codex/responses") {
        return raw.to_string();
    }
    if raw.ends_with("/codex") {
        return format!("{}/responses", raw);
    }
    format!("{}/codex/responses", raw)
}

fn responses_tools(tools: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for t in tools {
        if let Some(f) = t.get("function") {
            let name = f.get("name").and_then(|x| x.as_str()).unwrap_or("");
            let desc = f.get("description").and_then(|x| x.as_str()).unwrap_or("");
            let params = f.get("parameters").cloned().unwrap_or(json!({}));
            out.push(json!({
                "type": "function",
                "name": name,
                "description": desc,
                "parameters": params,
                "strict": false
            }));
        }
    }
    out
}

fn split_system(messages: &[Value]) -> (String, Vec<Value>) {
    let mut rest = messages.to_vec();
    if rest
        .first()
        .and_then(|m| m.get("role"))
        .and_then(|r| r.as_str())
        == Some("system")
    {
        let sys = rest
            .remove(0)
            .get("content")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string();
        return (sys, rest);
    }
    (String::new(), rest)
}

/// Reasoning items for replay. With `store: false` the server cannot resolve item ids, so the id
/// is dropped and the item travels by its `encrypted_content`.
fn replayable_reasoning(item: &Value) -> Option<Value> {
    item.get("encrypted_content")?.as_str()?;
    let mut item = item.clone();
    item.as_object_mut()?.remove("id");
    Some(item)
}

/// Stable per-conversation cache key: the Codex backend routes prompt caching by it, so every
/// round (and every later turn) of one chat should send the same value.
fn prompt_cache_key(instructions: &str, input: &[Value]) -> String {
    let first_user = input
        .iter()
        .find(|v| v.get("role").and_then(|r| r.as_str()) == Some("user"));
    let mut hasher = Sha256::new();
    hasher.update(instructions.as_bytes());
    hasher.update(first_user.map(|v| v.to_string()).unwrap_or_default());
    hasher.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `reasoning` maps an assistant turn's first tool call id to the reasoning items the model
/// produced before it, so tool rounds keep the model's chain of thought instead of re-deriving it.
fn chat_to_input(
    messages: &[Value],
    reasoning: &HashMap<String, Vec<Value>>,
) -> Result<Vec<Value>, String> {
    let mut input = Vec::new();
    for m in messages {
        let role = m.get("role").and_then(|x| x.as_str()).unwrap_or("");
        if role == "user" {
            input.push(json!({
                "role": "user",
                "content": openai_user_to_responses_input(m.get("content"))
            }));
            continue;
        }
        if role == "assistant" {
            if let Some(tcs) = m.get("tool_calls").and_then(|x| x.as_array()) {
                if let Some(items) = tcs
                    .first()
                    .and_then(|tc| tc.get("id"))
                    .and_then(|x| x.as_str())
                    .and_then(|id| reasoning.get(id))
                {
                    input.extend(items.iter().cloned());
                }
                if let Some(content) = m.get("content").and_then(|c| c.as_str())
                    && !content.is_empty()
                {
                    input.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": [{"type": "output_text", "text": content, "annotations": []}],
                        "status": "completed"
                    }));
                }
                for tc in tcs {
                    let id = tc.get("id").and_then(|x| x.as_str()).unwrap_or("");
                    let name = tc
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    let args = tc
                        .get("function")
                        .and_then(|f| f.get("arguments"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("{}");
                    input.push(json!({
                        "type": "function_call",
                        "call_id": id,
                        "name": name,
                        "arguments": args
                    }));
                }
            } else {
                let text = m
                    .get("content")
                    .and_then(|c| c.as_str())
                    .unwrap_or("")
                    .to_string();
                if !text.is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": [{"type": "output_text", "text": text, "annotations": []}],
                        "status": "completed"
                    }));
                }
            }
            continue;
        }
        if role == "tool" {
            let call_id = m.get("tool_call_id").and_then(|x| x.as_str()).unwrap_or("");
            let output = m.get("content").and_then(|x| x.as_str()).unwrap_or("");
            input.push(json!({
                "type": "function_call_output",
                "call_id": call_id,
                "output": output
            }));
            continue;
        }
    }
    Ok(input)
}

fn openai_user_to_responses_input(content: Option<&Value>) -> Vec<Value> {
    match content {
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for item in items {
                let typ = item.get("type").and_then(|x| x.as_str()).unwrap_or("");
                match typ {
                    "text" => {
                        if let Some(text) = item.get("text").and_then(|x| x.as_str()) {
                            out.push(json!({ "type": "input_text", "text": text }));
                        }
                    }
                    "image_url" => {
                        if let Some(url) = item
                            .get("image_url")
                            .and_then(|x| x.get("url"))
                            .and_then(|x| x.as_str())
                        {
                            out.push(json!({ "type": "input_image", "image_url": url }));
                        }
                    }
                    _ => {}
                }
            }
            if out.is_empty() {
                vec![json!({ "type": "input_text", "text": "" })]
            } else {
                out
            }
        }
        Some(Value::String(s)) => vec![json!({ "type": "input_text", "text": s })],
        _ => vec![json!({ "type": "input_text", "text": "" })],
    }
}

/// Text chunk from Responses API stream events (`delta` string or `delta.text`).
fn responses_stream_text_chunk(v: &Value) -> Option<&str> {
    match v.get("delta") {
        Some(d) => d
            .as_str()
            .or_else(|| d.get("text").and_then(|x| x.as_str())),
        None => v.get("text").and_then(|x| x.as_str()),
    }
}

/// Join `item.summary[].text` from a completed reasoning output item (pi-mono `output_item.done`).
fn reasoning_item_summary_joined(item: &Value) -> Option<String> {
    let arr = item.get("summary")?.as_array()?;
    let parts: Vec<&str> = arr
        .iter()
        .filter_map(|p| p.get("text").and_then(|x| x.as_str()))
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("\n\n"))
}

fn process_responses_event(
    v: &Value,
    assistant_text: &mut String,
    pending_tools: &mut Vec<ToolCallAccum>,
    state: &mut CodexStreamState,
    stream_error: &mut Option<String>,
    usage: &mut TokenUsage,
    tx: &Sender<AgentEvent>,
) {
    let typ = v.get("type").and_then(|x| x.as_str()).unwrap_or("");

    match typ {
        "response.completed" => {
            if let Some(u) = v.pointer("/response/usage") {
                read_responses_usage(u, usage);
            }
        }
        "response.created" | "response.incomplete" => {}
        // Surface function calls as soon as their output item is announced. Large edit/write
        // argument payloads can take seconds to stream, so waiting for `output_item.done` makes the
        // chat look idle until the operation is effectively ready to execute.
        "response.output_item.added" => {
            if let Some(item) = v.get("item") {
                match item.get("type").and_then(|x| x.as_str()) {
                    Some("reasoning") => state.got_thinking_delta = false,
                    Some("function_call") => {
                        let name = item.get("name").and_then(|x| x.as_str()).unwrap_or("");
                        let call_id = item.get("call_id").and_then(|x| x.as_str()).unwrap_or("");
                        if !call_id.is_empty() && !name.is_empty() {
                            let _ = tx.send(AgentEvent::ToolStart {
                                name: name.to_string(),
                                tool_call_id: call_id.to_string(),
                                args: None,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        "response.output_text.delta" => {
            if let Some(d) = responses_stream_text_chunk(v) {
                assistant_text.push_str(d);
                let _ = tx.send(AgentEvent::TextDelta(d.to_string()));
            }
        }
        // ChatGPT Codex / Responses API (pi-mono `processResponsesStream`).
        "response.reasoning_summary_text.delta" => {
            if let Some(d) = responses_stream_text_chunk(v)
                && !d.is_empty()
            {
                state.got_thinking_delta = true;
                let _ = tx.send(AgentEvent::ThinkingDelta(d.to_string()));
            }
        }
        // Alternate / older event names (direct deltas without summary-part handshake).
        "response.reasoning.delta"
        | "response.reasoning_text.delta"
        | "response.reasoning_text_delta"
        | "response.reasoning_summary_text_delta" => {
            if let Some(d) = responses_stream_text_chunk(v)
                && !d.is_empty()
            {
                state.got_thinking_delta = true;
                let _ = tx.send(AgentEvent::ThinkingDelta(d.to_string()));
            }
        }
        "response.output_item.done" => {
            if let Some(item) = v.get("item") {
                match item.get("type").and_then(|x| x.as_str()) {
                    Some("reasoning") => {
                        if !state.got_thinking_delta
                            && let Some(text) = reasoning_item_summary_joined(item)
                            && !text.is_empty()
                        {
                            let _ = tx.send(AgentEvent::ThinkingDelta(text));
                        }
                        state.reasoning_items.extend(replayable_reasoning(item));
                    }
                    Some("function_call") => {
                        let name = item.get("name").and_then(|x| x.as_str()).unwrap_or("");
                        let args = item
                            .get("arguments")
                            .and_then(|x| x.as_str())
                            .unwrap_or("{}");
                        let call_id = item.get("call_id").and_then(|x| x.as_str()).unwrap_or("");
                        // A second ToolStart updates the early pill with complete arguments. The
                        // app routes it by call id, so this never creates a duplicate block.
                        if !call_id.is_empty() && !name.is_empty() {
                            let parsed_args = parse_tool_args(name, args).unwrap_or(json!({}));
                            let _ = tx.send(AgentEvent::ToolStart {
                                name: name.to_string(),
                                tool_call_id: call_id.to_string(),
                                args: Some(parsed_args),
                            });
                        }
                        pending_tools.push(ToolCallAccum {
                            id: call_id.to_string(),
                            name: name.to_string(),
                            arguments: args.to_string(),
                        });
                    }
                    _ => {}
                }
            }
        }
        // In-band failures: surface for the round-retry logic instead of aborting.
        "error" => {
            *stream_error = Some(crate::router::quota::provider_error(v, "Codex API error"));
        }
        "response.failed" => {
            *stream_error = Some(crate::router::quota::provider_error(
                &v["response"]["error"],
                "response.failed",
            ));
        }
        _ => {}
    }
}

fn read_responses_usage(v: &Value, usage: &mut TokenUsage) {
    if let Some(n) = v.get("input_tokens").and_then(|x| x.as_u64()) {
        usage.input_tokens = n;
    }
    if let Some(n) = v.get("output_tokens").and_then(|x| x.as_u64()) {
        usage.output_tokens = n;
    }
    if let Some(n) = v
        .pointer("/input_tokens_details/cached_tokens")
        .and_then(|x| x.as_u64())
    {
        usage.cache_read_input_tokens = n;
        usage.input_tokens = usage.input_tokens.saturating_sub(n);
    }
}

pub async fn run_codex_responses_loop(
    ctx: &mut LoopCtx<'_>,
    access_token: &str,
    account_id: &str,
    messages: &mut Vec<Value>,
    tools: &[Value],
) -> Result<(), String> {
    let client = ctx.client;
    let base_url = ctx.base_url;
    let model = ctx.model;
    let cwd = ctx.cwd;
    let env = ctx.env;
    let tx = ctx.tx;
    let cancel = ctx.cancel;
    let steer = ctx.steer;
    let max_rounds = ctx.max_rounds;
    let gate = &mut *ctx.gate;
    let effort_override = ctx.effort_override;
    let context_char_budget = ctx.context_char_budget;
    let url = resolve_codex_post_url(base_url);
    let mut reasoning_by_call: HashMap<String, Vec<Value>> = HashMap::new();
    let mut round = 0u32;
    let mut evidence_followups = 0;
    let mut stream_retries = 0u32;
    loop {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        // Messages the user sent into this turn join it before the next request.
        if round > 0 {
            super::steer::deliver(steer, messages, tx);
        }
        round += 1;
        if max_rounds != 0 && round > max_rounds {
            return Err(format!("Too many tool rounds (>{max_rounds})"));
        }
        let tools = super::dispatch::tools_for_round(tools, env);
        let tools_chars = tools
            .iter()
            .map(|t| t.to_string().len())
            .sum::<usize>()
            .max(ctx.tools_chars);
        let rtools = responses_tools(&tools);
        // Trim the canonical history under the context ceiling before splitting it, so a long
        // multi-round run can't overflow the window mid-flight. A no-op until it's needed.
        crate::agent::history::trim_wire_history_to_budget(
            messages,
            tools_chars,
            context_char_budget,
        );
        let (instructions, rest) = split_system(messages);
        let input = chat_to_input(&rest, &reasoning_by_call)?;
        let cache_key = prompt_cache_key(&instructions, &input);
        let reasoning_effort = effort_override
            .filter(|e| crate::agent::openai::is_valid_reasoning_effort(e))
            .unwrap_or("medium");
        let body = json!({
            "model": model,
            "stream": true,
            "store": false,
            "instructions": instructions,
            "input": input,
            "tools": rtools,
            "tool_choice": "auto",
            "parallel_tool_calls": true,
            "text": { "verbosity": "medium" },
            "reasoning": { "effort": reasoning_effort, "summary": "auto" },
            "include": ["reasoning.encrypted_content"],
            "prompt_cache_key": cache_key,
        });
        let _ = tx.send(AgentEvent::AgentStart);
        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {access_token}")).map_err(|e| e.to_string())?,
        );
        headers.insert(
            reqwest::header::HeaderName::from_static("chatgpt-account-id"),
            HeaderValue::from_str(account_id).map_err(|e| e.to_string())?,
        );
        headers.insert(
            reqwest::header::HeaderName::from_static("originator"),
            HeaderValue::from_static("oxi"),
        );
        headers.insert(
            reqwest::header::HeaderName::from_static("openai-beta"),
            HeaderValue::from_static("responses=experimental"),
        );
        headers.insert("accept", HeaderValue::from_static("text/event-stream"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

        let res =
            match send_with_retry(client.post(&url).headers(headers).json(&body), cancel).await {
                Ok(r) => r,
                // Re-shape "HTTP {status}: {body}" errors with the Codex-specific hints.
                Err(e) => return Err(reformat_codex_error(e)),
            };
        let mut capture = StreamCapture::new();
        let capture_title = format!("HTTP {} · {} · round {round}", res.status(), url);
        let mut stream = res.bytes_stream();
        let mut buffer = String::new();
        let mut assistant_text = String::new();
        let mut pending_tools: Vec<ToolCallAccum> = Vec::new();
        let mut sse_state = CodexStreamState::default();
        let mut stream_error: Option<String> = None;
        let mut round_usage = TokenUsage::default();
        // Output throughput is measured from the first streamed chunk to the end of the
        // stream, so request setup, tool runs and approvals never count against it.
        let mut first_chunk_at: Option<Instant> = None;
        let _ = tx.send(AgentEvent::TextStart);
        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            let chunk = match chunk {
                Ok(c) => {
                    first_chunk_at.get_or_insert_with(Instant::now);
                    c
                }
                Err(e) => {
                    stream_error = Some(e.to_string());
                    break;
                }
            };
            let s = String::from_utf8_lossy(&chunk);
            capture.push(&s);
            buffer.push_str(&s);
            drain_codex_sse_blocks(
                &mut buffer,
                &mut assistant_text,
                &mut pending_tools,
                &mut sse_state,
                &mut stream_error,
                &mut round_usage,
                tx,
            );
        }
        if stream_error.is_none() && !buffer.trim().is_empty() {
            buffer.push('\n');
            buffer.push('\n');
            drain_codex_sse_blocks(
                &mut buffer,
                &mut assistant_text,
                &mut pending_tools,
                &mut sse_state,
                &mut stream_error,
                &mut round_usage,
                tx,
            );
        }
        capture.finish(capture_title);
        if let Some(err) = &stream_error {
            activity_log::log(ActivityKind::Error, "Response stream failed", err);
        }
        // The stream died (dropped connection or in-band error event) before the round
        // completed. No tool has been executed yet, so re-sending the round is safe.
        if let Some(err) = stream_error {
            if crate::router::quota::is_quota_error(&err) {
                if !round_usage.is_zero() {
                    let _ = tx.send(AgentEvent::Usage(round_usage));
                }
                return Err(err);
            }
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            stream_retries += 1;
            if stream_retries > MAX_STREAM_RETRIES {
                return Err(err);
            }
            let _ = tx.send(AgentEvent::StreamRetry {
                attempt: stream_retries,
                reason: err,
            });
            if !sleep_cancellable(backoff_delay(stream_retries), cancel).await {
                break;
            }
            round -= 1;
            continue;
        }
        stream_retries = 0;
        if let Some(started) = first_chunk_at {
            round_usage.record_generation(started.elapsed());
        }
        if !round_usage.is_zero() {
            let _ = tx.send(AgentEvent::Usage(round_usage));
        }
        let _ = tx.send(AgentEvent::AssistantMessageDone);

        let mut tool_calls = pending_tools;
        if let Some(first) = tool_calls.first()
            && !sse_state.reasoning_items.is_empty()
        {
            reasoning_by_call.insert(first.id.clone(), sse_state.reasoning_items);
        }

        if !tool_calls.is_empty() {
            // Parse before recording the turn, so the replayed history only holds valid arguments.
            let parsed_args: Vec<Result<Value, String>> = tool_calls
                .iter_mut()
                .map(|t| {
                    let parsed = parse_tool_args(&t.name, &t.arguments);
                    t.arguments = replay_tool_args(&t.arguments, &parsed);
                    parsed
                })
                .collect();
            let mut msg = json!({ "role": "assistant", "content": assistant_text });
            let arr: Vec<Value> = tool_calls
                .iter()
                .filter(|t| !t.id.is_empty())
                .map(|t| {
                    json!({
                        "id": &t.id,
                        "type": "function",
                        "function": { "name": &t.name, "arguments": &t.arguments }
                    })
                })
                .collect();
            if !arr.is_empty() {
                if let Some(obj) = msg.as_object_mut() {
                    obj.insert("tool_calls".into(), Value::Array(arr));
                } else {
                    return Err("internal: assistant message is not a JSON object".into());
                }
            }
            messages.push(msg);
            // Execute tool calls in parallel where safe.
            let is_readonly = crate::agent::tools::tool_is_parallel_safe;
            struct ToolCallP {
                id: String,
                name: String,
                args: Value,
                /// Set when the arguments were not valid JSON: reported back instead of running.
                bad_args: Option<String>,
            }
            let parsed: Vec<ToolCallP> = tool_calls
                .into_iter()
                .zip(parsed_args)
                .map(|(tc, parsed)| {
                    let (args, bad_args) = match parsed {
                        Ok(args) => (args, None),
                        Err(msg) => (json!({}), Some(msg)),
                    };
                    ToolCallP {
                        id: tc.id,
                        name: tc.name,
                        args,
                        bad_args,
                    }
                })
                .collect();

            let mut i = 0;
            while i < parsed.len() {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                if parsed[i].bad_args.is_none() && is_readonly(&parsed[i].name) {
                    let batch_start = i;
                    while i < parsed.len()
                        && parsed[i].bad_args.is_none()
                        && is_readonly(&parsed[i].name)
                    {
                        i += 1;
                    }
                    let batch = &parsed[batch_start..i];
                    for tc in batch {
                        let _ = tx.send(AgentEvent::ToolStart {
                            name: tc.name.clone(),
                            tool_call_id: tc.id.clone(),
                            args: Some(tc.args.clone()),
                        });
                    }
                    // Each call reports its own end as soon as it finishes (see `spawn_readonly_tool`).
                    let handles: Vec<_> = batch
                        .iter()
                        .map(|tc| spawn_readonly_tool(cwd, &tc.id, &tc.name, &tc.args, env, tx))
                        .collect();
                    for (j, handle) in handles.into_iter().enumerate() {
                        let tc = &batch[j];
                        let result = handle.await.map_err(|e| e.to_string())?;
                        let text = result.output.clone();
                        messages.push(json!({
                            "role": "tool",
                            "tool_call_id": tc.id,
                            "content": text,
                        }));
                    }
                } else {
                    let tc = &parsed[i];
                    let _ = tx.send(AgentEvent::ToolStart {
                        name: tc.name.clone(),
                        tool_call_id: tc.id.clone(),
                        args: Some(tc.args.clone()),
                    });
                    let result = match &tc.bad_args {
                        Some(msg) => ToolResult {
                            output: msg.clone(),
                            is_error: true,
                            diff: None,
                            full_output_path: None,
                        },
                        None => {
                            run_gated_tool(gate, tx, cancel, cwd, &tc.id, &tc.name, &tc.args, env)
                        }
                    };
                    let text = result.output.clone();
                    let is_err = result.is_error;
                    let _ = tx.send(AgentEvent::ToolOutput {
                        tool_call_id: tc.id.clone(),
                        text: text.clone(),
                        truncated: text.len() >= MAX_TOOL_OUTPUT_CHARS,
                    });
                    let _ = tx.send(AgentEvent::ToolEnd {
                        tool_call_id: tc.id.clone(),
                        is_error: Some(is_err),
                        full_output_path: result.full_output_path,
                        diff: result.diff,
                    });
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": tc.id,
                        "content": text,
                    }));
                    i += 1;
                }
            }
            continue;
        }
        messages.push(json!({
            "role": "assistant",
            "content": assistant_text,
        }));
        if (max_rounds == 0 || round < max_rounds)
            && super::dispatch::evidence_followup(
                env,
                tx,
                cancel,
                messages,
                &mut evidence_followups,
            )
        {
            continue;
        }
        // The model answered, but the user wrote to it meanwhile: go on in the same turn.
        if (max_rounds == 0 || round < max_rounds) && super::steer::waiting(steer) {
            continue;
        }
        break;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_is_replayed_before_its_tool_calls_without_id() {
        let item = json!({
            "type": "reasoning",
            "id": "rs_1",
            "summary": [],
            "encrypted_content": "opaque",
        });
        let replay = replayable_reasoning(&item).unwrap();
        assert!(replay.get("id").is_none());
        assert!(replayable_reasoning(&json!({"type": "reasoning", "id": "rs_2"})).is_none());

        let messages = vec![
            json!({"role": "user", "content": "hi"}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "ls", "arguments": "{}"}}
            ]}),
            json!({"role": "tool", "tool_call_id": "call_1", "content": "a.rs"}),
        ];
        let reasoning = HashMap::from([("call_1".to_string(), vec![replay])]);
        let input = chat_to_input(&messages, &reasoning).unwrap();
        let types: Vec<&str> = input
            .iter()
            .map(|v| v.get("type").and_then(|t| t.as_str()).unwrap_or("message"))
            .collect();
        assert_eq!(
            types,
            [
                "message",
                "reasoning",
                "function_call",
                "function_call_output"
            ]
        );
    }

    #[test]
    fn prompt_cache_key_is_stable_across_rounds() {
        let first =
            vec![json!({"role": "user", "content": [{"type": "input_text", "text": "hi"}]})];
        let mut later = first.clone();
        later.push(json!({"type": "function_call_output", "call_id": "c", "output": "x"}));
        assert_eq!(
            prompt_cache_key("sys", &first),
            prompt_cache_key("sys", &later)
        );
        assert_ne!(
            prompt_cache_key("sys", &first),
            prompt_cache_key("other", &first)
        );
    }

    #[tokio::test]
    async fn malformed_arguments_are_reported_to_the_model_without_running_the_tool() {
        use crate::agent::approval::{ApprovalGate, ApprovalPolicy};
        use crate::agent::tools::ToolEnv;
        use crate::settings::{ALL_TOOL_NAMES, WebSearchBackend};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        use std::sync::mpsc;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

        struct Rounds(AtomicUsize);
        impl Respond for Rounds {
            fn respond(&self, _req: &Request) -> ResponseTemplate {
                let events = if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                    let call =
                        json!({"type": "function_call", "name": "write", "call_id": "call_1"});
                    let mut done = call.clone();
                    done["arguments"] = json!("{\"path\":\"hello.txt\",\"content\":\"hi");
                    vec![
                        json!({"type": "response.output_item.added", "item": call}),
                        json!({"type": "response.output_item.done", "item": done}),
                        json!({"type": "response.completed", "response": {}}),
                    ]
                } else {
                    vec![
                        json!({"type": "response.output_text.delta", "delta": "Done!"}),
                        json!({"type": "response.completed", "response": {}}),
                    ]
                };
                let body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body)
            }
        }

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/codex/responses"))
            .respond_with(Rounds(AtomicUsize::new(0)))
            .mount(&server)
            .await;
        let cwd = std::env::temp_dir().join(format!(
            "oxi-codex-garbage-args-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&cwd).unwrap();
        let client = reqwest::Client::new();
        let (tx, rx) = mpsc::channel::<AgentEvent>();
        let (_approval_tx, approval_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut gate = ApprovalGate::new(ApprovalPolicy::disabled(), approval_rx);
        let env = ToolEnv {
            enabled: vec![true; ALL_TOOL_NAMES.len()],
            web_search_url: String::new(),
            web_search_backend: WebSearchBackend::default(),
            bash_timeout_cap_secs: 300,
            mcp: None,
            undo_journal: None,
            subagent: None,
            evidence: None,
            delegation: None,
            image_gen: None,
            browser_chat: None,
        };
        let mut messages = vec![json!({"role": "user", "content": "write hello.txt"})];
        let tools = vec![json!({
            "type": "function",
            "function": {"name": "write", "description": "write a file",
                          "parameters": {"type": "object", "properties": {}}}
        })];
        let base_url = server.uri();
        let mut ctx = LoopCtx {
            client: &client,
            base_url: &base_url,
            model: "test-model",
            cwd: &cwd,
            env: &env,
            tx: &tx,
            cancel: &cancel,
            gate: &mut gate,
            max_rounds: 10,
            effort_override: None,
            context_char_budget: usize::MAX,
            tools_chars: 0,
            steer: None,
        };
        let result =
            run_codex_responses_loop(&mut ctx, "token", "account", &mut messages, &tools).await;
        assert!(result.is_ok(), "agent loop failed: {result:?}");

        assert!(!cwd.join("hello.txt").exists());
        let content = messages
            .iter()
            .find(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
            .and_then(|m| m.get("content").and_then(Value::as_str))
            .unwrap_or_default();
        assert!(
            content.contains("The arguments for `write` were not valid JSON ("),
            "unexpected content: {content}"
        );
        assert_eq!(
            messages[1].pointer("/tool_calls/0/function/arguments"),
            Some(&json!("{}"))
        );
        let events: Vec<AgentEvent> = rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::ToolEnd {
                is_error: Some(true),
                ..
            }
        )));
        assert!(matches!(messages.last(), Some(m) if m["content"] == "Done!"));
    }
}
