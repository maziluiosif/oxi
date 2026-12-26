//! JSON-RPC over the agent's stdio: outgoing requests, the reader loop that routes responses,
//! notifications and agent→client requests, and the stderr tail kept for launch errors.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdin;
use tokio::sync::{Mutex as AsyncMutex, oneshot};

use super::client_fs::fs_read_text;
use super::modes::SharedModes;
use super::permissions::PermReq;
use super::{Pending, PromptCtx, commands};
use crate::agent::activity_log::{self, ActivityKind};

/// Send a client→agent request and await its response.
pub(super) async fn request(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    next_id: &Arc<AtomicI64>,
    pending: &Pending,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let id = next_id.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = oneshot::channel();
    pending.lock().await.insert(id, tx);
    write_line(
        stdin,
        &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
    )
    .await?;
    match rx.await {
        Ok(r) => r,
        Err(_) => Err("ACP connection closed".to_string()),
    }
}

pub(super) async fn write_line(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    msg: &Value,
) -> Result<(), String> {
    if activity_log::is_enabled() {
        activity_log::log_json(
            ActivityKind::Acp,
            format!("→ {}", activity_log::rpc_title(msg)),
            msg,
        );
    }
    let mut line = serde_json::to_string(msg).map_err(|e| e.to_string())?;
    line.push('\n');
    let mut guard = stdin.lock().await;
    guard
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("ACP write failed: {e}"))?;
    guard
        .flush()
        .await
        .map_err(|e| format!("ACP flush failed: {e}"))?;
    Ok(())
}

/// Read newline-delimited JSON-RPC messages from the agent until stdout closes, dispatching
/// each. On close, fail every outstanding request so callers don't hang.
#[allow(clippy::too_many_arguments)]
pub(super) async fn read_loop(
    stdout: tokio::process::ChildStdout,
    pending: Pending,
    prompt_ctx: Arc<AsyncMutex<Option<PromptCtx>>>,
    stdin: Arc<AsyncMutex<ChildStdin>>,
    alive: Arc<AtomicBool>,
    modes: SharedModes,
    held: Arc<super::autonomous::Held>,
    activity: Arc<super::reaper::Activity>,
    commands_key: CommandsKey,
) {
    let mut lines = BufReader::new(stdout).lines();
    let terminals = super::terminals::Terminals::default();
    // Streaming text arrives as one `session/update` per token chunk; logging each would push
    // everything else out of the activity log, so consecutive chunks become one entry.
    let mut chunks = String::new();
    let mut chunk_count = 0usize;
    let flush_chunks = |chunks: &mut String, count: &mut usize| {
        if *count > 0 {
            activity_log::log(
                ActivityKind::Acp,
                format!("← session/update · {count} streamed chunks"),
                &*chunks,
            );
            chunks.clear();
            *count = 0;
        }
    };
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        if activity_log::is_enabled() {
            if is_streamed_chunk(&line) {
                chunks.push_str(&line);
                chunks.push('\n');
                chunk_count += 1;
            } else {
                flush_chunks(&mut chunks, &mut chunk_count);
                match serde_json::from_str::<Value>(&line) {
                    Ok(v) => activity_log::log_json(
                        ActivityKind::Acp,
                        format!("← {}", activity_log::rpc_title(&v)),
                        &v,
                    ),
                    Err(_) => activity_log::log(ActivityKind::Acp, "← (unparsed line)", &line),
                }
            }
        }
        // Waiting for a terminal must not block session updates or later kill requests.
        let request: Option<Value> = serde_json::from_str(&line).ok();
        if let Some(msg) = &request
            && activity.note(msg)
        {
            super::autonomous::wake();
        }
        if let Some(request) = request.filter(|v| {
            v["method"]
                .as_str()
                .is_some_and(|m| m.starts_with("terminal/"))
                && !v["id"].is_null()
        }) {
            let terminals = terminals.clone();
            let prompt_ctx = prompt_ctx.clone();
            let stdin = stdin.clone();
            tokio::spawn(async move {
                let method = request["method"].as_str().unwrap();
                let params = &request["params"];
                let result = if method == "terminal/create" {
                    let context = prompt_ctx.lock().await;
                    context
                        .as_ref()
                        .ok_or_else(|| "No active ACP prompt".to_string())
                        .and_then(|ctx| terminals.create(params, ctx))
                } else {
                    terminals.request(method, params).await
                };
                match result {
                    Ok(result) => reply_ok(&stdin, request["id"].clone(), result).await,
                    Err(error) => reply_err(&stdin, request["id"].clone(), -32000, &error).await,
                }
            });
        } else {
            dispatch(
                &line,
                &pending,
                &prompt_ctx,
                &stdin,
                &modes,
                &held,
                &commands_key,
            )
            .await;
        }
    }
    flush_chunks(&mut chunks, &mut chunk_count);
    terminals.close();
    alive.store(false, Ordering::SeqCst);
    if super::reaper::is_current(held.session_key(), &alive) {
        held.disconnected();
    }
    let mut p = pending.lock().await;
    for (_, tx) in p.drain() {
        let _ = tx.send(Err("ACP agent closed the connection".to_string()));
    }
}

/// Cheap pre-parse check for streamed message/thought chunks (the bulk of ACP traffic).
pub(super) fn is_streamed_chunk(line: &str) -> bool {
    line.contains("\"session/update\"")
        && (line.contains("\"agent_message_chunk\"") || line.contains("\"agent_thought_chunk\""))
}

/// Where a connection's advertised slash commands are recorded (see [`commands`]).
pub(super) struct CommandsKey {
    pub(super) command_line: String,
    pub(super) cwd: PathBuf,
}

pub(super) async fn dispatch(
    line: &str,
    pending: &Pending,
    prompt_ctx: &Arc<AsyncMutex<Option<PromptCtx>>>,
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    modes: &SharedModes,
    held: &super::autonomous::Held,
    commands_key: &CommandsKey,
) {
    let v: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return,
    };
    if let Some(method) = v.get("method").and_then(|m| m.as_str()) {
        let id = v.get("id").cloned().filter(|x| !x.is_null());
        if let Some(id) = id {
            let params = v.get("params").cloned().unwrap_or(Value::Null);
            let cwd = &commands_key.cwd;
            handle_agent_request(method, id, params, cwd, stdin, prompt_ctx, held).await;
        } else if method == "elicitation/complete" || method == "$/cancel_request" {
            // The login finished in the browser, or the agent stopped waiting: drop the card.
            let params = &v["params"];
            let key = params["elicitationId"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| params.get("requestId").map(Value::to_string));
            if let Some(key) = key {
                held.withdraw_elicitation(&key);
            }
        } else if method == "session/update" {
            let update = &v["params"]["update"];
            let session_id = v["params"]["sessionId"].as_str().unwrap_or_default();
            let delegated = held.note_child(&v["params"]);
            if delegated {
                match prompt_ctx.lock().await.as_mut() {
                    Some(ctx) => ctx.emit_notification(&v["params"]),
                    None => held.hold(&v["params"]),
                }
                return;
            }
            if super::session_info::note(held.session_key(), session_id, update) {
                super::autonomous::wake();
            }
            // Commands usually arrive right after session setup and modes can change between
            // turns, so both are handled regardless of whether a turn is in flight. Titles come
            // once a turn is over and were recorded above.
            match update["sessionUpdate"].as_str() {
                Some("session_info_update") => {}
                Some("available_commands_update") => {
                    if let Some(list) = commands::parse_update(update) {
                        commands::store(&commands_key.command_line, &commands_key.cwd, list);
                    }
                }
                Some("config_option_update" | "current_mode_update") => {
                    modes
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .apply_notification(update);
                }
                // Between turns the agent may be running a turn of its own: hold it for the UI.
                _ => match prompt_ctx.lock().await.as_mut() {
                    Some(ctx) => ctx.emit_notification(&v["params"]),
                    None => held.hold(&v["params"]),
                },
            }
        }
    } else if let Some(id) = v.get("id").and_then(|x| x.as_i64()) {
        let waiter = pending.lock().await.remove(&id);
        if let Some(w) = waiter {
            if let Some(err) = v.get("error") {
                let msg = crate::router::quota::provider_error(err, "ACP error");
                let _ = w.send(Err(msg));
            } else {
                let _ = w.send(Ok(v.get("result").cloned().unwrap_or(Value::Null)));
            }
        }
    }
}

/// Handle an agent→client request (`fs/*`, `session/request_permission`) from an agent working
/// in `cwd`.
pub(super) async fn handle_agent_request(
    method: &str,
    id: Value,
    params: Value,
    cwd: &std::path::Path,
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    prompt_ctx: &Arc<AsyncMutex<Option<PromptCtx>>>,
    held: &super::autonomous::Held,
) {
    match method {
        "fs/read_text_file" => match fs_read_text(cwd, &params) {
            Ok(content) => reply_ok(stdin, id, json!({ "content": content })).await,
            Err(e) => reply_err(stdin, id, -32000, &e).await,
        },
        "fs/write_text_file" => {
            let result = {
                let ctx = prompt_ctx.lock().await;
                ctx.as_ref()
                    .ok_or_else(|| "fs/write_text_file: no active prompt".to_string())
                    .and_then(|ctx| ctx.write_text_file(&params))
            };
            match result {
                Ok(()) => reply_ok(stdin, id, Value::Null).await,
                Err(e) => reply_err(stdin, id, -32000, &e).await,
            }
        }
        "session/request_permission" | "elicitation/create" => {
            let elicitation = method == "elicitation/create";
            let withdrawn = held.elicitation_flag(&id, &params);
            let forwarded = {
                let mut ctx = prompt_ctx.lock().await;
                match ctx.as_mut() {
                    Some(c) => c
                        .accepts_session(&params)
                        .then(|| {
                            c.emit_permission_tool(&params);
                            c.perm_tx.send(PermReq {
                                child_cancel: held.permission_cancel(&params),
                                withdrawn,
                                id: id.clone(),
                                params,
                            })
                        })
                        .is_some_and(|sent| sent.is_ok()),
                    // A turn the agent started itself asks: kept for the turn the UI attaches
                    // to show it (under this lock, so it can't miss the request).
                    None => held.hold_permission(id.clone(), params),
                }
            };
            // The prompt task is gone, or the session is still being set up: cancel the request
            // so the agent doesn't block forever.
            if !forwarded {
                let cancelled = if elicitation {
                    crate::agent::elicitation::response(None)
                } else {
                    json!({ "outcome": { "outcome": "cancelled" } })
                };
                reply_ok(stdin, id, cancelled).await;
            }
        }
        _ => {
            reply_err(
                stdin,
                id,
                -32601,
                &format!("method not supported: {method}"),
            )
            .await
        }
    }
}

pub(super) async fn reply_ok(stdin: &Arc<AsyncMutex<ChildStdin>>, id: Value, result: Value) {
    let _ = write_line(stdin, &json!({"jsonrpc":"2.0","id":id,"result":result})).await;
}

pub(super) async fn reply_err(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    id: Value,
    code: i64,
    message: &str,
) {
    let _ = write_line(
        stdin,
        &json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}),
    )
    .await;
}

/// Lines of agent stderr kept for error messages.
const STDERR_TAIL_LINES: usize = 12;

pub(super) async fn drain_stderr(
    stderr: tokio::process::ChildStderr,
    tail: Arc<std::sync::Mutex<std::collections::VecDeque<String>>>,
) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if !line.trim().is_empty() {
            log::info!(target: "oxi::acp::stderr", "{line}");
            activity_log::log(ActivityKind::Acp, "stderr", &line);
            let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
            if tail.len() == STDERR_TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(line);
        }
    }
}
