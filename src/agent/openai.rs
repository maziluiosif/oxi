//! OpenAI Chat Completions streaming (used for OpenAI, OpenRouter, GPT Codex via same API).

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::time::Instant;

use futures_util::StreamExt;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};

use super::activity_log::{self, ActivityKind, StreamCapture};
use super::dispatch::{parse_tool_args, replay_tool_args, run_gated_tool, spawn_readonly_tool};
use super::events::{AgentEvent, TokenUsage};
use super::loop_ctx::LoopCtx;
use super::net::{MAX_STREAM_RETRIES, backoff_delay, send_with_retry, sleep_cancellable};
use super::tools::{MAX_TOOL_OUTPUT_CHARS, ToolResult};

pub(crate) fn openai_supports_reasoning_effort(model: &str) -> bool {
    let m = model
        .trim()
        .strip_prefix("openai/")
        .unwrap_or(model.trim())
        .to_ascii_lowercase();
    m.starts_with("gpt-5") || m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4")
}

pub(crate) fn is_valid_reasoning_effort(effort: &str) -> bool {
    matches!(effort.trim(), "low" | "medium" | "high")
}

#[derive(Default, Clone)]
struct ToolCallAccum {
    id: String,
    name: String,
    arguments: String,
    /// Whether we already emitted an early [`AgentEvent::ToolStart`] for this call
    /// while arguments were still streaming (so the UI can show a running pill immediately).
    started: bool,
}

pub async fn run_chat_loop(
    ctx: &mut LoopCtx<'_>,
    api_key: &str,
    extra_headers: &[(String, String)],
    messages: &mut Vec<Value>,
    tools: &[Value],
) -> Result<(), String> {
    let url = format!("{}/chat/completions", ctx.base_url.trim_end_matches('/'));
    run_chat_loop_at(ctx, &url, api_key, true, extra_headers, messages, tools).await
}

pub async fn run_azure_chat_loop(
    ctx: &mut LoopCtx<'_>,
    api_key: &str,
    api_version: &str,
    messages: &mut Vec<Value>,
    tools: &[Value],
) -> Result<(), String> {
    let sep = if ctx.base_url.contains('?') { "&" } else { "?" };
    let url = format!(
        "{}/chat/completions{sep}api-version={}",
        ctx.base_url.trim_end_matches('/'),
        api_version
    );
    run_chat_loop_at(ctx, &url, api_key, false, &[], messages, tools).await
}

async fn run_chat_loop_at(
    ctx: &mut LoopCtx<'_>,
    url: &str,
    api_key: &str,
    bearer_auth: bool,
    extra_headers: &[(String, String)],
    messages: &mut Vec<Value>,
    tools: &[Value],
) -> Result<(), String> {
    let client = ctx.client;
    let model = ctx.model;
    let cwd = ctx.cwd;
    let env = ctx.env;
    let tx = ctx.tx;
    let cancel = ctx.cancel;
    let steer = ctx.steer;
    let max_rounds = ctx.max_rounds;
    let mut context_char_budget = ctx.context_char_budget;
    let gate = &mut *ctx.gate;
    // Reasoning the model streamed before each tool round, keyed by the round's first tool call
    // id: `(field it arrived in, text)`. Replayed only within this run, so the persisted wire
    // history stays plain Chat Completions.
    let mut reasoning_by_call: HashMap<String, (&'static str, String)> = HashMap::new();
    let mut round = 0u32;
    let mut evidence_followups = 0;
    let mut stream_retries = 0u32;
    let mut overflow_retries = 0u32;
    // A round whose "final answer" was really a tool call written out as text (the server's
    // tool-call parser didn't recognise the model's syntax). It is sent back once with a
    // correction instead of ending the turn as if the model were done.
    let mut leaked_tool_call: Option<String> = None;
    let mut leak_retries = 0u32;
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
        // Keep the accumulating history under the context ceiling as tool rounds pile up, so a
        // long multi-round run can't overflow the window mid-flight. A no-op until it's needed.
        crate::agent::history::trim_wire_history_to_budget(
            messages,
            tools_chars,
            context_char_budget,
        );
        let _ = tx.send(AgentEvent::AgentStart);
        let mut wire_messages = with_replayed_reasoning(messages, &reasoning_by_call);
        if let Some(leaked) = &leaked_tool_call {
            wire_messages.push(json!({ "role": "assistant", "content": leaked }));
            wire_messages.push(json!({ "role": "user", "content": LEAKED_TOOL_CALL_NUDGE }));
        }
        let mut body = json!({
            "model": model,
            "messages": wire_messages,
            "tools": tools,
            "tool_choice": "auto",
            "stream": true,
            // Ask for a final usage chunk. Servers that don't support it either
            // ignore the field or omit usage; parsing tolerates both.
            "stream_options": { "include_usage": true },
            "parallel_tool_calls": true,
        });
        if openai_supports_reasoning_effort(model)
            && let Some(effort) = ctx.effort_override.filter(|e| is_valid_reasoning_effort(e))
        {
            body["reasoning_effort"] = json!(effort);
        }
        let mut headers = HeaderMap::new();
        if bearer_auth {
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {api_key}")).map_err(|e| e.to_string())?,
            );
        } else {
            headers.insert(
                HeaderName::from_static("api-key"),
                HeaderValue::from_str(api_key).map_err(|e| e.to_string())?,
            );
        }
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        for (k, v) in extra_headers {
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|e| e.to_string())?;
            let val = HeaderValue::from_str(v).map_err(|e| e.to_string())?;
            headers.insert(name, val);
        }
        let res = match send_with_retry(client.post(url).headers(headers).json(&body), cancel).await
        {
            Ok(res) => res,
            Err(err) => {
                if !crate::router::quota::is_quota_error(&err)
                    && crate::agent::history::is_context_overflow_error(&err)
                    && let Some(smaller) = crate::agent::history::shrink_budget_after_overflow(
                        context_char_budget,
                        &mut overflow_retries,
                    )
                {
                    context_char_budget = smaller;
                    let _ = tx.send(AgentEvent::StreamRetry {
                        attempt: overflow_retries,
                        reason: format!("context window full, trimming history ({err})"),
                    });
                    round -= 1;
                    continue;
                }
                return Err(err);
            }
        };
        let mut capture = StreamCapture::new();
        let capture_title = format!("HTTP {} · {} · round {round}", res.status(), url);
        let mut stream = res.bytes_stream();
        let mut buffer = String::new();
        let mut assistant_text = String::new();
        let mut tool_map: HashMap<u64, ToolCallAccum> = HashMap::new();
        let mut finish_reason: Option<String> = None;
        let mut stream_error: Option<String> = None;
        let mut round_usage = TokenUsage::default();
        let mut reasoning: Option<(&'static str, String)> = None;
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
            while let Some(pos) = buffer.find('\n') {
                let line = buffer[..pos].trim_end_matches('\r').to_string();
                buffer.drain(..=pos);
                process_sse_line(
                    &line,
                    &mut assistant_text,
                    &mut tool_map,
                    &mut reasoning,
                    &mut finish_reason,
                    &mut stream_error,
                    &mut round_usage,
                    tx,
                );
            }
        }
        if stream_error.is_none() && !buffer.trim().is_empty() {
            for line in buffer.lines() {
                process_sse_line(
                    line.trim(),
                    &mut assistant_text,
                    &mut tool_map,
                    &mut reasoning,
                    &mut finish_reason,
                    &mut stream_error,
                    &mut round_usage,
                    tx,
                );
            }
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
            if crate::agent::history::is_context_overflow_error(&err)
                && let Some(smaller) = crate::agent::history::shrink_budget_after_overflow(
                    context_char_budget,
                    &mut overflow_retries,
                )
            {
                context_char_budget = smaller;
                let _ = tx.send(AgentEvent::StreamRetry {
                    attempt: overflow_retries,
                    reason: format!("context window full, trimming history ({err})"),
                });
                round -= 1;
                continue;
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
        let mut pairs: Vec<(u64, ToolCallAccum)> = tool_map.into_iter().collect();
        pairs.sort_by_key(|(i, _)| *i);
        let mut tool_calls: Vec<ToolCallAccum> = pairs.into_iter().map(|(_, v)| v).collect();
        if let (Some(first), Some(r)) = (tool_calls.first(), reasoning) {
            reasoning_by_call.insert(first.id.clone(), r);
        }
        let fr = finish_reason.as_deref().unwrap_or("stop");
        if fr == "tool_calls" && tool_calls.is_empty() {
            return Err("Model requested tool_calls but no tool calls were parsed".into());
        }
        if fr == "tool_calls" || !tool_calls.is_empty() {
            leaked_tool_call = None;
            leak_retries = 0;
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
            if !tool_calls.is_empty() {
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
                if let Some(obj) = msg.as_object_mut() {
                    obj.insert("tool_calls".into(), Value::Array(arr));
                } else {
                    return Err("internal: assistant message is not a JSON object".into());
                }
            }
            messages.push(msg);
            // Execute tool calls in parallel where safe.
            // Mutating tools (write, edit, bash) are run sequentially to avoid races.
            // Read-only tools (read, grep, find, ls) can run concurrently.
            let is_readonly = crate::agent::tools::tool_is_parallel_safe;

            // Split into consecutive groups: each group is either all-readonly (parallel) or a single mutating call.
            struct ToolCall {
                id: String,
                name: String,
                args: Value,
                /// Set when the arguments were not valid JSON: reported back instead of running.
                bad_args: Option<String>,
            }
            let parsed: Vec<ToolCall> = tool_calls
                .into_iter()
                .zip(parsed_args)
                .map(|(tc, parsed)| {
                    let (args, bad_args) = match parsed {
                        Ok(args) => (args, None),
                        Err(msg) => (json!({}), Some(msg)),
                    };
                    ToolCall {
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
                    // Collect consecutive readonly calls
                    let batch_start = i;
                    while i < parsed.len()
                        && parsed[i].bad_args.is_none()
                        && is_readonly(&parsed[i].name)
                    {
                        i += 1;
                    }
                    let batch = &parsed[batch_start..i];
                    // Send all ToolStart events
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
                    // Collect results in order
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
                    // Mutating tool: request approval, then run sequentially.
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
        if !tools.is_empty() && looks_like_leaked_tool_call(&assistant_text) {
            if leak_retries >= MAX_LEAKED_TOOL_CALL_RETRIES {
                return Err(LEAKED_TOOL_CALL_ERROR.into());
            }
            leak_retries += 1;
            activity_log::log(
                ActivityKind::Error,
                "Tool call arrived as plain text",
                &assistant_text,
            );
            let _ = tx.send(AgentEvent::StreamRetry {
                attempt: leak_retries,
                reason: "the model wrote its tool call as plain text, asking it to resend".into(),
            });
            leaked_tool_call = Some(assistant_text);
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

const MAX_LEAKED_TOOL_CALL_RETRIES: u32 = 2;

const LEAKED_TOOL_CALL_NUDGE: &str = "Your last message contains a tool call written as plain \
text, so it was not executed. Call the tool again using the native function-calling interface \
(not text markup), or answer without tools if you are done.";

const LEAKED_TOOL_CALL_ERROR: &str = "The model kept writing its tool calls as plain text \
instead of calling the tools, so nothing was run. Its tool-call format isn't understood by the \
server; try a model trained for tool calling, or the base model if this is a fine-tune.";

/// Tool-call markup from common chat templates (Gemma 4, Hermes/Qwen, Llama 3, Mistral,
/// DeepSeek, Kimi). When one of these shows up in a plain answer, the server failed to parse
/// the model's tool call and passed it through as text.
const TOOL_CALL_MARKERS: &[&str] = &[
    "<|tool_call>",
    "<tool_call|>",
    "<tool_call>",
    "</tool_call>",
    "<|python_tag|>",
    "[TOOL_CALLS]",
    "<｜tool▁calls▁begin｜>",
    "<｜tool▁call▁begin｜>",
    "<|tool_calls_section_begin|>",
    "<|tool_call_begin|>",
];

/// Whether a final answer is really a tool call the server didn't recognise. Markup inside
/// code fences or inline code is ignored, so explaining these formats doesn't trip it.
fn looks_like_leaked_tool_call(text: &str) -> bool {
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let outside_code: String = line
            .split('`')
            .enumerate()
            .filter(|(i, _)| i % 2 == 0)
            .map(|(_, part)| part)
            .collect();
        if TOOL_CALL_MARKERS.iter().any(|m| outside_code.contains(m)) {
            return true;
        }
    }
    false
}

/// `messages` with in-run reasoning re-attached to the assistant tool-call turns that produced
/// it. Reasoning models served over Chat Completions (DeepSeek, Kimi, GLM, Qwen, …) expect their
/// reasoning back during a tool loop; without it they re-derive the plan every round.
fn with_replayed_reasoning(
    messages: &[Value],
    reasoning: &HashMap<String, (&'static str, String)>,
) -> Vec<Value> {
    let mut out = messages.to_vec();
    if reasoning.is_empty() {
        return out;
    }
    for m in &mut out {
        let Some((key, text)) = m
            .pointer("/tool_calls/0/id")
            .and_then(|x| x.as_str())
            .and_then(|id| reasoning.get(id))
        else {
            continue;
        };
        if let Some(obj) = m.as_object_mut() {
            obj.insert((*key).to_string(), Value::String(text.clone()));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn process_sse_line(
    line: &str,
    assistant_text: &mut String,
    tool_map: &mut HashMap<u64, ToolCallAccum>,
    reasoning_out: &mut Option<(&'static str, String)>,
    finish_reason: &mut Option<String>,
    stream_error: &mut Option<String>,
    usage: &mut TokenUsage,
    tx: &Sender<AgentEvent>,
) {
    let line = line.trim();
    if line.is_empty() || line == "data: [DONE]" {
        return;
    }
    if line.starts_with(':') {
        return;
    }
    let Some(data) = line.strip_prefix("data:") else {
        return;
    };
    let data = data.trim();
    if data == "[DONE]" || data.is_empty() {
        return;
    }
    // A malformed line from a flaky provider should not kill the whole run.
    let v: Value = match serde_json::from_str(data) {
        Ok(v) => v,
        Err(e) => {
            log::warn!(
                "skipping malformed SSE line ({e}): {}",
                crate::logging::excerpt(data)
            );
            return;
        }
    };
    if let Some(err) = v.get("error").filter(|err| !err.is_null()) {
        *stream_error = Some(crate::router::quota::provider_error(err, "API error"));
        return;
    }
    if let Some(u) = v.get("usage") {
        read_openai_usage(u, usage);
    }
    // llama.cpp reports its own decode timing; it excludes prompt processing and network.
    if let Some(ms) = v.pointer("/timings/predicted_ms").and_then(|x| x.as_f64())
        && ms > 0.0
    {
        usage.generation_ms = ms.round() as u64;
        if usage.output_tokens == 0
            && let Some(n) = v.pointer("/timings/predicted_n").and_then(|x| x.as_u64())
        {
            usage.output_tokens = n;
        }
    }
    if let Some(fr) = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("finish_reason"))
        .and_then(|x| x.as_str())
        && !fr.is_empty()
    {
        *finish_reason = Some(fr.to_string());
    }
    let delta = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("delta"));
    if let Some(d) = delta {
        if let Some(tc) = d.get("tool_calls").and_then(|x| x.as_array()) {
            for t in tc {
                let idx = t.get("index").and_then(|x| x.as_u64()).unwrap_or(0);
                let entry = tool_map.entry(idx).or_default();
                if let Some(id) = t.get("id").and_then(|x| x.as_str())
                    && !id.is_empty()
                {
                    entry.id = id.to_string();
                }
                if let Some(f) = t.get("function") {
                    if let Some(n) = f.get("name").and_then(|x| x.as_str())
                        && !n.is_empty()
                    {
                        entry.name = n.to_string();
                    }
                    if let Some(a) = f.get("arguments").and_then(|x| x.as_str()) {
                        entry.arguments.push_str(a);
                    }
                }
                // Surface the tool pill as soon as name+id are known — don't wait for the
                // full arguments JSON (which can take seconds for large write/edit payloads).
                if !entry.started && !entry.id.is_empty() && !entry.name.is_empty() {
                    entry.started = true;
                    let _ = tx.send(AgentEvent::ToolStart {
                        name: entry.name.clone(),
                        tool_call_id: entry.id.clone(),
                        args: None,
                    });
                }
            }
        }
        if let Some(content) = d.get("content").and_then(|x| x.as_str()) {
            assistant_text.push_str(content);
            let _ = tx.send(AgentEvent::TextDelta(content.to_string()));
        }
        // Extended thinking / reasoning (OpenAI o-series models send `reasoning_content`)
        let field = ["reasoning_content", "reasoning"]
            .into_iter()
            .find_map(|k| Some((k, d.get(k)?.as_str()?)));
        if let Some((key, reasoning)) = field
            && !reasoning.is_empty()
        {
            reasoning_out
                .get_or_insert_with(|| (key, String::new()))
                .1
                .push_str(reasoning);
            let _ = tx.send(AgentEvent::ThinkingDelta(reasoning.to_string()));
        }
    }
}

fn read_openai_usage(v: &Value, usage: &mut TokenUsage) {
    if let Some(n) = v.get("prompt_tokens").and_then(|x| x.as_u64()) {
        usage.input_tokens = n;
    }
    if let Some(n) = v.get("completion_tokens").and_then(|x| x.as_u64()) {
        usage.output_tokens = n;
    }
    if let Some(n) = v
        .pointer("/prompt_tokens_details/cached_tokens")
        .and_then(|x| x.as_u64())
    {
        usage.cache_read_input_tokens = n;
        usage.input_tokens = usage.input_tokens.saturating_sub(n);
    }
}

#[cfg(test)]
mod early_tool_start_tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn tool_start_emitted_when_name_and_id_first_appear_before_args() {
        let (tx, rx) = mpsc::channel::<AgentEvent>();
        let mut assistant_text = String::new();
        let mut tool_map = HashMap::new();
        let mut finish_reason = None;
        let mut stream_error = None;
        let mut usage = TokenUsage::default();

        // Name+id arrive first (typical OpenAI streaming shape).
        process_sse_line(
            &format!(
                "data: {}",
                json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                    {"index": 0, "id": "call_1", "type": "function",
                     "function": {"name": "web_search", "arguments": ""}}
                ]}}]})
            ),
            &mut assistant_text,
            &mut tool_map,
            &mut None,
            &mut finish_reason,
            &mut stream_error,
            &mut usage,
            &tx,
        );
        let early: Vec<_> = rx.try_iter().collect();
        assert!(
            matches!(
                &early[..],
                [AgentEvent::ToolStart {
                    name,
                    tool_call_id,
                    args: None
                }] if name == "web_search" && tool_call_id == "call_1"
            ),
            "expected early ToolStart with no args, got {early:?}"
        );

        // Argument deltas must not re-emit ToolStart.
        process_sse_line(
            &format!(
                "data: {}",
                json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                    {"index": 0, "function": {"arguments": "{\"query\":\"rust\"}"}}
                ]}}]})
            ),
            &mut assistant_text,
            &mut tool_map,
            &mut None,
            &mut finish_reason,
            &mut stream_error,
            &mut usage,
            &tx,
        );
        assert!(
            rx.try_iter().next().is_none(),
            "no duplicate ToolStart on args"
        );
        assert_eq!(tool_map[&0].arguments, "{\"query\":\"rust\"}");
        assert!(tool_map[&0].started);
    }

    #[test]
    fn leaked_tool_call_markup_is_detected_outside_code_only() {
        // Issue #249: a Gemma 4 fine-tune's call the server didn't parse.
        assert!(looks_like_leaked_tool_call(
            r#"<call:bash{command: "ls -F"}><tool_call|>"#
        ));
        assert!(looks_like_leaked_tool_call(
            "Let me look.\n<tool_call>\n{\"name\": \"ls\", \"arguments\": {}}\n</tool_call>"
        ));
        assert!(!looks_like_leaked_tool_call("All done, the app builds."));
        assert!(!looks_like_leaked_tool_call(
            "Hermes wraps calls in `<tool_call>` tags."
        ));
        assert!(!looks_like_leaked_tool_call(
            "Example:\n```\n<tool_call>{}</tool_call>\n```\nThat's it."
        ));
    }

    #[test]
    fn reasoning_is_collected_and_replayed_under_its_own_field() {
        let (tx, _rx) = mpsc::channel::<AgentEvent>();
        let mut reasoning = None;
        for chunk in ["look ", "first"] {
            process_sse_line(
                &format!(
                    "data: {}",
                    json!({"choices": [{"index": 0, "delta": {"reasoning_content": chunk}}]})
                ),
                &mut String::new(),
                &mut HashMap::new(),
                &mut reasoning,
                &mut None,
                &mut None,
                &mut TokenUsage::default(),
                &tx,
            );
        }
        let (key, text) = reasoning.unwrap();
        assert_eq!((key, text.as_str()), ("reasoning_content", "look first"));

        let messages = vec![
            json!({"role": "user", "content": "hi"}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "ls", "arguments": "{}"}}
            ]}),
        ];
        let map = HashMap::from([("call_1".to_string(), (key, text))]);
        let sent = with_replayed_reasoning(&messages, &map);
        assert_eq!(sent[1]["reasoning_content"], "look first");
        assert!(messages[1].get("reasoning_content").is_none());
    }
}

/// End-to-end coverage for the full agent turn: fake provider SSE response -> tool-call
/// parsing -> the approval gate -> a real tool execution against the filesystem -> the
/// tool result serialized back into the next request -> a second round producing the
/// final answer. Every other test in this module/crate exercises one of these pieces in
/// isolation (SSE parsing here, `ApprovalGate` in `approval.rs`, tool dispatch in
/// `tools/tests.rs`); this is the one place that proves they actually fit together.
#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::agent::approval::{ApprovalDecision, ApprovalGate, ApprovalPolicy};
    use crate::agent::loop_ctx::LoopCtx;
    use crate::agent::tools::ToolEnv;
    use crate::settings::{ALL_TOOL_NAMES, WebSearchBackend};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};
    use std::sync::mpsc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use wiremock::matchers::{method, path as path_matcher};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    fn temp_workspace(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_else(|_| Duration::from_secs(0))
            .as_nanos();
        // The clock alone is not unique (macOS reports microseconds) across parallel tests.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let seq = NEXT.fetch_add(1, AtomicOrdering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "oxi-agent-loop-test-{name}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sse_body(chunks: &[Value]) -> String {
        let mut body = String::new();
        for chunk in chunks {
            body.push_str("data: ");
            body.push_str(&chunk.to_string());
            body.push_str("\n\n");
        }
        body.push_str("data: [DONE]\n\n");
        body
    }

    /// First request served returns a streamed `write` tool call; every request after
    /// that returns a final text answer. Mirrors a real two-round agent turn (tool call
    /// -> tool result -> final answer) without depending on wiremock's mock
    /// ordering/priority rules for sequencing responses.
    struct RoundResponder {
        call_count: AtomicUsize,
    }

    impl Respond for RoundResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let n = self.call_count.fetch_add(1, AtomicOrdering::SeqCst);
            let body = if n == 0 {
                sse_body(&[
                    json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                        {"index": 0, "id": "call_1", "type": "function",
                         "function": {"name": "write", "arguments": ""}}
                    ]}}]}),
                    json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                        {"index": 0, "function": {"arguments":
                            "{\"path\":\"hello.txt\",\"content\":\"hi from the model\"}"}}
                    ]}}]}),
                    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
                ])
            } else {
                sse_body(&[
                    json!({"choices": [{"index": 0, "delta": {"content": "Done!"}}]}),
                    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
                ])
            };
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body)
        }
    }

    #[tokio::test]
    async fn full_loop_drives_tool_call_through_approval_to_final_answer() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_matcher("/chat/completions"))
            .respond_with(RoundResponder {
                call_count: AtomicUsize::new(0),
            })
            .mount(&server)
            .await;

        let cwd = temp_workspace("full-loop");
        let client = reqwest::Client::new();
        let (tx, rx) = mpsc::channel::<AgentEvent>();
        let (approval_tx, approval_rx) = mpsc::channel::<ApprovalDecision>();
        // `ApprovalGate::request` blocks on this channel; since it's an unbounded std
        // channel, sending the decision before the gate asks for it is fine — it's just
        // sitting in the buffer by the time `write` triggers the approval request.
        approval_tx.send(ApprovalDecision::Approve).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut gate = ApprovalGate::new(ApprovalPolicy::new(true, true), approval_rx);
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
            "function": {
                "name": "write",
                "description": "write a file",
                "parameters": {"type": "object", "properties": {}}
            }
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
        let result = run_chat_loop(&mut ctx, "test-key", &[], &mut messages, &tools).await;
        assert!(result.is_ok(), "agent loop failed: {result:?}");

        // The `write` tool call actually ran against the real filesystem after approval.
        let written = std::fs::read_to_string(cwd.join("hello.txt")).unwrap();
        assert_eq!(written, "hi from the model");

        // The tool result made it back into the conversation history sent to the model.
        let tool_messages: Vec<&Value> = messages
            .iter()
            .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
            .collect();
        assert_eq!(tool_messages.len(), 1);

        // The event stream reflects the full round trip: an approval request for the
        // mutating tool, the regular tool lifecycle, then the final answer.
        let events: Vec<AgentEvent> = rx.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::ApprovalRequest { name, .. } if name == "write"))
        );
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::ToolEnd {
                is_error: Some(false),
                ..
            }
        )));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::AssistantMessageDone))
        );
    }

    /// Answers every request with plain text, keeping the request bodies.
    struct RecordingResponder {
        bodies: Arc<std::sync::Mutex<Vec<Value>>>,
    }

    impl Respond for RecordingResponder {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            let mut bodies = self.bodies.lock().unwrap();
            bodies.push(serde_json::from_slice(&req.body).unwrap_or_default());
            let body = sse_body(&[
                json!({"choices": [{"index": 0, "delta": {"content": format!("Answer {}", bodies.len())}}]}),
                json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
            ]);
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body)
        }
    }

    #[tokio::test]
    async fn a_message_sent_into_the_turn_is_answered_in_the_same_turn() {
        let server = MockServer::start().await;
        let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
        Mock::given(method("POST"))
            .and(path_matcher("/chat/completions"))
            .respond_with(RecordingResponder {
                bodies: bodies.clone(),
            })
            .mount(&server)
            .await;
        let cwd = temp_workspace("steer");
        let client = reqwest::Client::new();
        let (tx, rx) = mpsc::channel::<AgentEvent>();
        let (_approval_tx, approval_rx) = mpsc::channel::<ApprovalDecision>();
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
        let inbox = crate::agent::steer::SteerInbox::default();
        // Written while the first request was on its way.
        inbox.push("Use tabs, not spaces".into());
        let mut messages = vec![json!({"role": "user", "content": "Format the file"})];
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
            steer: Some(&inbox),
        };
        run_chat_loop(&mut ctx, "test-key", &[], &mut messages, &[])
            .await
            .unwrap();
        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2, "the turn went on after the first answer");
        let second: Vec<(&str, &str)> = bodies[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["role"].as_str().unwrap(),
                    m["content"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            second,
            [
                ("user", "Format the file"),
                ("assistant", "Answer 1"),
                ("user", "Use tabs, not spaces"),
            ]
        );
        let steered: Vec<String> = rx
            .try_iter()
            .filter_map(|e| match e {
                AgentEvent::Steered(text) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(steered, ["Use tabs, not spaces"]);
        assert!(inbox.is_empty());
    }

    #[tokio::test]
    async fn full_loop_denied_approval_reports_error_to_model_without_running_tool() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_matcher("/chat/completions"))
            .respond_with(RoundResponder {
                call_count: AtomicUsize::new(0),
            })
            .mount(&server)
            .await;

        let cwd = temp_workspace("full-loop-denied");
        let client = reqwest::Client::new();
        let (tx, _rx) = mpsc::channel::<AgentEvent>();
        let (approval_tx, approval_rx) = mpsc::channel::<ApprovalDecision>();
        approval_tx.send(ApprovalDecision::Deny).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut gate = ApprovalGate::new(ApprovalPolicy::new(true, true), approval_rx);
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
        let result = run_chat_loop(&mut ctx, "test-key", &[], &mut messages, &tools).await;
        assert!(result.is_ok(), "agent loop failed: {result:?}");

        // Denied: the file must never have been written...
        assert!(!cwd.join("hello.txt").exists());
        // ...but the model still gets a tool-result message explaining the denial, so it
        // can react instead of the conversation just hanging.
        let tool_message = messages
            .iter()
            .find(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
            .expect("a tool result message for the denied call");
        let content = tool_message
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(content.contains("denied"), "unexpected content: {content}");
    }

    #[tokio::test]
    async fn full_loop_plan_mode_refuses_writes_even_without_approval() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_matcher("/chat/completions"))
            .respond_with(RoundResponder {
                call_count: AtomicUsize::new(0),
            })
            .mount(&server)
            .await;

        let cwd = temp_workspace("full-loop-plan-mode");
        let client = reqwest::Client::new();
        let (tx, _rx) = mpsc::channel::<AgentEvent>();
        let (_approval_tx, approval_rx) = mpsc::channel::<ApprovalDecision>();
        let cancel = Arc::new(AtomicBool::new(false));
        // Approvals are off: only plan mode stands between the model and the write.
        let mut gate =
            ApprovalGate::new(ApprovalPolicy::disabled(), approval_rx).with_plan_mode(true);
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
        let result = run_chat_loop(&mut ctx, "test-key", &[], &mut messages, &tools).await;
        assert!(result.is_ok(), "agent loop failed: {result:?}");
        assert!(!cwd.join("hello.txt").exists());
        let content = messages
            .iter()
            .find(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
            .and_then(|m| m.get("content").and_then(Value::as_str))
            .unwrap_or_default();
        assert_eq!(content, crate::agent::approval::PLAN_MODE_REFUSAL);
    }

    /// First request returns a `read` call whose arguments are cut off mid-object, the way small
    /// local models sometimes stop; later requests answer with text.
    struct BrokenArgsResponder {
        call_count: AtomicUsize,
    }

    impl Respond for BrokenArgsResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let n = self.call_count.fetch_add(1, AtomicOrdering::SeqCst);
            let body = if n == 0 {
                sse_body(&[
                    json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                        {"index": 0, "id": "call_1", "type": "function",
                         "function": {"name": "read", "arguments": "{\"path\": \"hello"}}
                    ]}}]}),
                    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
                ])
            } else {
                sse_body(&[
                    json!({"choices": [{"index": 0, "delta": {"content": "Retrying."}}]}),
                    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
                ])
            };
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body)
        }
    }

    #[tokio::test]
    async fn full_loop_reports_invalid_tool_arguments_back_to_the_model() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_matcher("/chat/completions"))
            .respond_with(BrokenArgsResponder {
                call_count: AtomicUsize::new(0),
            })
            .mount(&server)
            .await;

        let cwd = temp_workspace("full-loop-broken-args");
        let client = reqwest::Client::new();
        let (tx, rx) = mpsc::channel::<AgentEvent>();
        let (_approval_tx, approval_rx) = mpsc::channel::<ApprovalDecision>();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut gate = ApprovalGate::new(ApprovalPolicy::new(true, true), approval_rx);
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
        let mut messages = vec![json!({"role": "user", "content": "read hello.txt"})];
        let tools = vec![json!({
            "type": "function",
            "function": {"name": "read", "description": "read a file",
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
        let result = run_chat_loop(&mut ctx, "test-key", &[], &mut messages, &tools).await;
        assert!(result.is_ok(), "agent loop failed: {result:?}");

        let content = messages
            .iter()
            .find(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
            .and_then(|m| m.get("content").and_then(Value::as_str))
            .unwrap_or_default();
        assert!(content.contains("not valid JSON"), "{content}");
        assert!(
            content.contains(r#"Received: {"path": "hello"#),
            "{content}"
        );
        // The replayed assistant turn must not carry the unparseable arguments.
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
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, AgentEvent::ApprovalRequest { .. }))
        );
    }

    /// Every request answers with a tool call leaked as text, until `fixed_after` requests have
    /// been served; from then on it returns a real `ls` tool call, then a final answer.
    struct LeakResponder {
        call_count: AtomicUsize,
        fixed_after: usize,
    }

    impl Respond for LeakResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let n = self.call_count.fetch_add(1, AtomicOrdering::SeqCst);
            let body = if n < self.fixed_after {
                sse_body(&[
                    json!({"choices": [{"index": 0, "delta": {"content":
                        "<call:bash{command: \"ls -F\"}><tool_call|>"}}]}),
                    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
                ])
            } else if n == self.fixed_after {
                sse_body(&[
                    json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                        {"index": 0, "id": "call_1", "type": "function",
                         "function": {"name": "ls", "arguments": "{\"path\":\".\"}"}}
                    ]}}]}),
                    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
                ])
            } else {
                sse_body(&[
                    json!({"choices": [{"index": 0, "delta": {"content": "Listed."}}]}),
                    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
                ])
            };
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body)
        }
    }

    async fn run_leak_scenario(
        name: &str,
        fixed_after: usize,
    ) -> (Result<(), String>, Vec<Value>, Vec<Value>, Vec<AgentEvent>) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_matcher("/chat/completions"))
            .respond_with(LeakResponder {
                call_count: AtomicUsize::new(0),
                fixed_after,
            })
            .mount(&server)
            .await;

        let cwd = temp_workspace(name);
        let client = reqwest::Client::new();
        let (tx, rx) = mpsc::channel::<AgentEvent>();
        let (_approval_tx, approval_rx) = mpsc::channel::<ApprovalDecision>();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut gate = ApprovalGate::new(ApprovalPolicy::new(true, true), approval_rx);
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
        let mut messages = vec![json!({"role": "user", "content": "make an app"})];
        let tools = vec![json!({
            "type": "function",
            "function": {
                "name": "ls",
                "description": "list a directory",
                "parameters": {"type": "object", "properties": {}}
            }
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
        let result = run_chat_loop(&mut ctx, "test-key", &[], &mut messages, &tools).await;
        let bodies = server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            // Pooled mock servers are shared between tests: an earlier test's MCP client can
            // still close its session (`DELETE /mcp`) on this one.
            .filter(|r| r.url.path() == "/chat/completions")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        (result, messages, bodies, rx.try_iter().collect())
    }

    #[tokio::test]
    async fn full_loop_asks_again_when_a_tool_call_comes_back_as_text() {
        let (result, messages, bodies, events) = run_leak_scenario("leak-recovers", 1).await;
        assert!(result.is_ok(), "agent loop failed: {result:?}");
        assert_eq!(bodies.len(), 3);

        // The retry shows the model its leaked call and asks for a real one.
        let retry = bodies[1]["messages"].as_array().unwrap();
        let n = retry.len();
        assert_eq!(retry[n - 2]["role"], "assistant");
        assert!(
            retry[n - 2]["content"]
                .as_str()
                .unwrap()
                .contains("<tool_call|>")
        );
        assert_eq!(retry[n - 1]["content"], LEAKED_TOOL_CALL_NUDGE);

        // The correction is transient: neither later requests nor the history keep it.
        assert!(!bodies[2].to_string().contains("<tool_call|>"));
        assert!(
            !serde_json::to_string(&messages)
                .unwrap()
                .contains("<tool_call|>")
        );
        assert!(messages.iter().any(|m| m["role"] == "tool"));
        assert_eq!(messages.last().unwrap()["content"], "Listed.");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::StreamRetry { attempt: 1, .. }))
        );
    }

    #[tokio::test]
    async fn full_loop_fails_clearly_when_tool_calls_keep_coming_back_as_text() {
        let (result, messages, bodies, _) = run_leak_scenario("leak-gives-up", usize::MAX).await;
        assert_eq!(result, Err(LEAKED_TOOL_CALL_ERROR.to_string()));
        assert_eq!(bodies.len(), 1 + MAX_LEAKED_TOOL_CALL_RETRIES as usize);
        assert_eq!(messages.len(), 1);
    }
}
