//! ACP `session/request_permission` handling: map the agent's tool call onto oxi's approval
//! policy, ask the UI when needed, and answer with the matching permission option.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver as StdReceiver, Sender as StdSender, TryRecvError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::ChildStdin;
use tokio::sync::Mutex as AsyncMutex;

use super::write_line;
use crate::agent::approval::{ApprovalDecision, ApprovalPolicy};
use crate::agent::events::AgentEvent;

/// ACP tool kinds that cannot change anything, so plan mode lets their permission requests
/// through to the normal policy.
fn acp_kind_is_read_only(kind: &str) -> bool {
    matches!(kind, "read" | "search" | "think" | "fetch")
}

/// Claude Code's plan mode writes the plan to `~/.claude/plans/`; that edit is part of planning.
pub(super) fn is_plan_file_edit(tool: &Value) -> bool {
    let Some(dir) = dirs::home_dir().map(|h| h.join(".claude").join("plans")) else {
        return false;
    };
    let mut paths: Vec<&str> = tool["locations"]
        .as_array()
        .map(|l| l.iter().filter_map(|x| x["path"].as_str()).collect())
        .unwrap_or_default();
    if paths.is_empty() {
        paths.extend(tool["rawInput"]["file_path"].as_str());
    }
    tool["kind"].as_str() == Some("edit")
        && !paths.is_empty()
        && paths
            .iter()
            .all(|p| std::path::Path::new(p).starts_with(&dir))
}

/// A `session/request_permission` request forwarded from the reader task to the prompt task.
pub(super) struct PermReq {
    pub(super) id: Value,
    pub(super) params: Value,
    pub(super) child_cancel: Option<Arc<AtomicBool>>,
    /// Set when the agent stops waiting for this elicitation.
    pub(super) withdrawn: Option<Arc<AtomicBool>>,
}

/// Adjust oxi's base approval policy to match the agent's active composer permission mode.
///
/// The composer picker controls the agent's mode (`default`, `acceptEdits`, `auto`,
/// `bypassPermissions`/`full_access`, …), while Settings → Permissions holds oxi's global
/// defaults and per-oxi-tool toggles. Respecting the active mode here guarantees:
/// - manual/supervised modes always ask even if global Settings approvals are turned off;
/// - `acceptEdits` lets edits through without asking while still asking for commands;
/// - `bypassPermissions`/`full_access` auto-approves external tools even if an adapter escalates
///   a permission request (while explicit per-oxi-tool toggles continue to apply).
///
/// Returns `(effective_policy, bypass_external)`. `plan` mode is handled before policy checks.
pub(super) fn effective_policy_for_mode(
    base: ApprovalPolicy,
    mode: Option<&str>,
) -> (ApprovalPolicy, bool) {
    if base.allow_all {
        return (base, true);
    }
    let Some(raw) = mode.map(str::trim).filter(|m| !m.is_empty()) else {
        return (base, false);
    };
    let mode = raw.rsplit_once('#').map_or(raw, |(_, frag)| frag);
    match mode {
        "default" | "ask" | "supervised" | "untrusted" | "on-request" | "auto" => (
            ApprovalPolicy {
                write_edit: true,
                bash: true,
                oxi_tools: base.oxi_tools,
                allow_all: false,
            },
            false,
        ),
        "acceptEdits" | "accept_edits" | "auto_edit" | "autoEdit" => (
            ApprovalPolicy {
                write_edit: false,
                bash: true,
                oxi_tools: base.oxi_tools,
                allow_all: false,
            },
            false,
        ),
        "bypassPermissions" | "full_access" | "full-access" | "yolo" | "never" => (
            ApprovalPolicy {
                write_edit: false,
                bash: false,
                oxi_tools: base.oxi_tools,
                allow_all: false,
            },
            true,
        ),
        _ => (base, false),
    }
}

/// Resolve one forwarded `session/request_permission` request: ask the UI (unless approval is
/// disabled or already auto-approved), then answer the agent with the selected option.
#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_permission(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    event_tx: StdSender<AgentEvent>,
    approval_rx: &mut StdReceiver<ApprovalDecision>,
    approval_policy: ApprovalPolicy,
    bash_allowlist: &mut Vec<String>,
    allowed_tools: &mut Vec<String>,
    plan_mode: bool,
    current_mode: Option<&str>,
    cancel: &Arc<AtomicBool>,
    auto_approve: &mut bool,
    pr: PermReq,
) {
    if crate::agent::elicitation::is_request(&pr.params) {
        return handle_elicitation(stdin, event_tx, approval_rx, cancel, pr).await;
    }
    let (name, args) = permission_name_args(&pr.params["toolCall"]);
    let options = pr.params["options"].as_array().cloned().unwrap_or_default();
    let kind = pr.params["toolCall"]["kind"].as_str().unwrap_or("");
    let (effective_policy, bypass_external) =
        effective_policy_for_mode(approval_policy, current_mode);

    // oxi's own tools ask per Settings > Agent > "Ask before oxi tools" (through
    // `requires_approval`); its read-only ones may run in plan mode whatever kind the agent
    // reports.
    let oxi_tool = super::oxi_mcp::oxi_tool(&pr.params["toolCall"]);
    let oxi_read_only =
        oxi_tool.is_some_and(|tool| tool == name && crate::settings::oxi_tool_is_read_only(tool));
    let is_oxi_tool = oxi_tool.is_some();
    let bash_read_only = name == "bash"
        && args
            .as_ref()
            .and_then(crate::agent::approval::bash_command_arg)
            .is_some_and(crate::agent::approval::bash_command_is_read_only);
    let decision = if plan_mode && (is_plan_file_edit(&pr.params["toolCall"]) || bash_read_only) {
        Some(ApprovalDecision::Approve)
    } else if plan_mode && !acp_kind_is_read_only(kind) && !oxi_read_only {
        Some(ApprovalDecision::Deny)
    } else if effective_policy.allow_all {
        // Answer with `allow_always` when offered so the agent stops asking too.
        Some(ApprovalDecision::ApproveRest)
    } else if *auto_approve
        || (bypass_external && !is_oxi_tool)
        || crate::computer_use::is_acp_tool(&pr.params["toolCall"])
        || !effective_policy.requires_approval(&name)
        || crate::agent::approval::tool_allowed(&name, allowed_tools)
        || (name == "bash"
            && args
                .as_ref()
                .and_then(crate::agent::approval::bash_command_arg)
                .is_some_and(|c| {
                    crate::agent::approval::bash_command_allowlisted(c, bash_allowlist)
                }))
    {
        Some(ApprovalDecision::Approve)
    } else {
        let _ = event_tx.send(AgentEvent::ApprovalRequest { name, args });
        wait_decision(approval_rx, cancel, pr.child_cancel.as_deref(), None).await
    };

    let outcome = match decision {
        None => json!({ "outcome": "cancelled" }),
        Some(d) => {
            let wanted: &[&str] = match &d {
                ApprovalDecision::Approve
                | ApprovalDecision::AllowPrefix(_)
                | ApprovalDecision::AllowTool(_) => &["allow_once", "allow"],
                ApprovalDecision::ApproveRest => &["allow_always", "allow_once", "allow"],
                ApprovalDecision::Deny | ApprovalDecision::Elicitation(_) => {
                    &["reject_once", "reject"]
                }
            };
            match pick_option(&options, wanted) {
                Some(option_id) => {
                    match d {
                        ApprovalDecision::ApproveRest => *auto_approve = true,
                        ApprovalDecision::AllowPrefix(prefix) => bash_allowlist.push(prefix),
                        ApprovalDecision::AllowTool(tool) => allowed_tools.push(tool),
                        ApprovalDecision::Approve
                        | ApprovalDecision::Deny
                        | ApprovalDecision::Elicitation(_) => {}
                    }
                    json!({ "outcome": "selected", "optionId": option_id })
                }
                None => json!({ "outcome": "cancelled" }),
            }
        }
    };
    let _ = event_tx.send(AgentEvent::ApprovalResolved);
    let _ = write_line(
        stdin,
        &json!({"jsonrpc":"2.0","id": pr.id, "result": { "outcome": outcome }}),
    )
    .await;
}

/// Ask the user what the agent wants to know. Questions always reach the user: approval settings
/// and "allow the rest of this turn" are about running tools, not about answering for them.
async fn handle_elicitation(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    event_tx: StdSender<AgentEvent>,
    approval_rx: &mut StdReceiver<ApprovalDecision>,
    cancel: &Arc<AtomicBool>,
    pr: PermReq,
) {
    let withdrawn = pr.withdrawn.as_deref();
    let decision = if withdrawn.is_some_and(|w| w.load(Ordering::SeqCst)) {
        None
    } else {
        let _ = event_tx.send(AgentEvent::ElicitationRequest {
            params: pr.params.clone(),
        });
        wait_decision(approval_rx, cancel, pr.child_cancel.as_deref(), withdrawn).await
    };
    let _ = event_tx.send(AgentEvent::ApprovalResolved);
    let response = crate::agent::elicitation::response(decision);
    let _ = write_line(
        stdin,
        &json!({"jsonrpc":"2.0","id": pr.id, "result": response}),
    )
    .await;
}

/// Poll the approval back-channel until a decision arrives or the wait is called off.
pub(super) async fn wait_decision(
    rx: &mut StdReceiver<ApprovalDecision>,
    cancel: &Arc<AtomicBool>,
    child_cancel: Option<&AtomicBool>,
    withdrawn: Option<&AtomicBool>,
) -> Option<ApprovalDecision> {
    loop {
        if cancel.load(Ordering::SeqCst)
            || child_cancel.is_some_and(|c| c.load(Ordering::SeqCst))
            || withdrawn.is_some_and(|w| w.load(Ordering::SeqCst))
        {
            return None;
        }
        match rx.try_recv() {
            Ok(d) => return Some(d),
            Err(TryRecvError::Empty) => tokio::time::sleep(Duration::from_millis(80)).await,
            Err(TryRecvError::Disconnected) => return None,
        }
    }
}

/// Choose a permission `optionId` from the offered options, preferring the given option `kind`s
/// in order, then any matching allow/reject option. Never select the opposite decision.
pub(super) fn pick_option(options: &[Value], wanted_kinds: &[&str]) -> Option<String> {
    for want in wanted_kinds {
        if let Some(id) = options
            .iter()
            .filter(|o| o.get("kind").and_then(|k| k.as_str()) == Some(*want))
            .find_map(|o| {
                o.get("optionId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
            })
        {
            return Some(id.to_string());
        }
    }
    // Fall back to any option whose kind starts with the same allow/reject prefix.
    let prefix = if wanted_kinds.iter().any(|k| k.starts_with("allow")) {
        "allow"
    } else {
        "reject"
    };
    options
        .iter()
        .filter(|o| {
            o.get("kind")
                .and_then(|k| k.as_str())
                .is_some_and(|k| k.starts_with(prefix))
        })
        .find_map(|o| {
            o.get("optionId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        })
        .map(str::to_owned)
}

/// Map an ACP `toolCall` object to the (name, args) shape oxi's approval UI expects.
pub(super) fn permission_name_args(tool: &Value) -> (String, Option<Value>) {
    let kind = tool.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    let title = tool.get("title").and_then(|t| t.as_str()).unwrap_or("");
    let raw_input = tool
        .get("rawInput")
        .filter(|v| !v.is_null())
        .or_else(|| tool.get("args").filter(|v| !v.is_null()));
    // Same names as oxi's own tools, so the approval settings mean the same thing for both.
    if let Some(name) = super::oxi_mcp::oxi_tool(tool) {
        // Evidence tools that run a shell command are approved like `bash` running it.
        if let Some(args) =
            raw_input.and_then(|input| crate::evidence::tools::command_args(name, input))
        {
            return ("bash".to_string(), Some(args));
        }
        return (name.to_string(), raw_input.cloned());
    }
    let name = match kind {
        "execute" => "bash".to_string(),
        "edit" | "delete" | "move" => "edit".to_string(),
        "read" => "read".to_string(),
        "search" => "grep".to_string(),
        "fetch" => "web_fetch".to_string(),
        "think" => "task".to_string(),
        // MCP tools carry their full name (`mcp__server__tool` or `mcp_server_tool`), which
        // stays the same from call to call where the title may not, so an allowed tool keeps
        // matching.
        "" | "other" => {
            if let Some(tool) = tool["_meta"]["claudeCode"]["toolName"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| tool["name"].as_str().filter(|s| !s.is_empty()))
            {
                tool.to_string()
            } else if title.is_empty() {
                "tool".to_string()
            } else {
                title.to_string()
            }
        }
        other => other.to_string(),
    };
    (name, raw_input.cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_policy_follows_composer_mode_and_keeps_oxi_tools() {
        let mut settings = crate::settings::AppSettings {
            require_write_edit_approval: false,
            require_bash_approval: false,
            ..Default::default()
        };
        settings.oxi_tool_confirmation.insert("team".into(), true);
        let base = ApprovalPolicy::from_settings(&settings);

        for manual in [
            "default",
            "ask",
            "supervised",
            "untrusted",
            "on-request",
            "auto",
            "https://agentclientprotocol.com/protocol/session-modes#ask",
        ] {
            let (p, bypass) = effective_policy_for_mode(base, Some(manual));
            assert!(p.write_edit && p.bash, "{manual} must ask");
            assert!(!bypass, "{manual} must not bypass");
            assert!(p.requires_approval("bash"));
            assert!(p.requires_approval("edit"));
            assert!(p.requires_approval("team"));
        }

        let (edits, bypass) = effective_policy_for_mode(base, Some("acceptEdits"));
        assert!(!edits.write_edit && edits.bash);
        assert!(!bypass);
        assert!(!edits.requires_approval("edit"));
        assert!(edits.requires_approval("bash"));

        for full in [
            "bypassPermissions",
            "full_access",
            "full-access",
            "yolo",
            "never",
            "https://agentclientprotocol.com/protocol/session-modes#yolo",
        ] {
            let (p, bypass) = effective_policy_for_mode(base, Some(full));
            assert!(!p.write_edit && !p.bash);
            assert!(bypass, "{full} must bypass external");
            assert!(p.requires_approval("team"), "explicit oxi toggle stays on");
        }

        let (fallback, bypass) = effective_policy_for_mode(base, None);
        assert_eq!(fallback, base);
        assert!(!bypass);
        let (unknown, bypass) = effective_policy_for_mode(base, Some("custom_mode"));
        assert_eq!(unknown, base);
        assert!(!bypass);

        // allow_all overrides every mode and covers built-in oxi and unknown MCP tools too.
        let allow_all = ApprovalPolicy::allow_all();
        for mode in [None, Some("default"), Some("ask"), Some("custom_mode")] {
            let (p, bypass) = effective_policy_for_mode(allow_all, mode);
            assert!(p.allow_all && bypass, "{mode:?} must bypass everything");
            assert!(!p.requires_approval("bash"));
            assert!(!p.requires_approval("edit"));
            assert!(!p.requires_approval("team"));
            assert!(!p.requires_approval("mcp_custom_tool"));
        }
    }
}
