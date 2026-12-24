//! Built-in tools (read, write, edit, bash, grep, find, ls).

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::settings::{ALL_TOOL_NAMES, WebSearchBackend};

/// Result returned by [`run_tool`] — carries both the text output and an optional unified diff
/// generated locally for `edit` and `write` so the UI can render a diff block.
pub struct ToolResult {
    pub output: String,
    pub is_error: bool,
    /// Unified diff produced for `edit` / `write`; `None` for all other tools.
    pub diff: Option<String>,
    /// When output was truncated, path to a temp file with the full original text.
    pub full_output_path: Option<String>,
}

pub(crate) const MAX_TOOL_OUTPUT_CHARS: usize = 40_000;

/// Receives cumulative output snapshots while a long-running tool is executing.
pub type ToolOutputCallback = Arc<dyn Fn(String) + Send + Sync>;

/// Side-effect metadata shared by provider orchestration and approval policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolSideEffect {
    ReadOnly,
    WorkspaceMutation,
    Shell,
    UnknownExternal,
}

pub fn tool_side_effect(name: &str) -> ToolSideEffect {
    match name {
        "read" | "grep" | "find" | "ls" | "codebase_search" | "git_status" | "git_diff"
        | "web_search" | "web_fetch" | "todo_write" | "task" | "scratchpad_read" | "chat_read"
        | "chat_search" | "task_status" | "task_cancel" | "list_projects" | "list_chats"
        | "worktree_list" => ToolSideEffect::ReadOnly,
        // Starts another agent, which works on its own: always asked, never in plan mode.
        "delegate_task" => ToolSideEffect::UnknownExternal,
        // `generate_image` writes a PNG into the workspace (and may run a CLI or SSH command).
        "write" | "edit" | "delete" | "move" | "mkdir" | "scratchpad" | "learn_rules"
        | "generate_image" => ToolSideEffect::WorkspaceMutation,
        // Type-checkers run project build scripts (build.rs, npx), so treat them like bash.
        "bash" | "diagnostics" => ToolSideEffect::Shell,
        // Even command-free evidence tools stay serialized: they allocate ids and write reports.
        "evidence_capture"
        | "evidence_run"
        | "evidence_add"
        | "evidence_base_checkout"
        | "evidence_submit" => ToolSideEffect::UnknownExternal,
        _ => ToolSideEffect::UnknownExternal,
    }
}

pub fn tool_is_parallel_safe(name: &str) -> bool {
    tool_side_effect(name) == ToolSideEffect::ReadOnly
}

mod definitions;
mod diagnostics;
mod diff;
mod file_ops;
mod image_gen;
mod paths;
mod scratchpad;
mod shell_search;
pub(crate) use shell_search::{isolate_process_group, sanitize_bash_env, terminate_child_tree};
mod todo;
mod undo;
mod web;
pub use todo::{TodoItem, TodoStatus, parse_todos};
pub(crate) use todo::{todo_write_definition, tool_todo_write};

#[cfg(test)]
mod tests;

pub use definitions::tool_definitions_json;
pub(crate) use diff::make_unified_diff;
pub(crate) use file_ops::{cleanup_stale_spill_files, floor_char_boundary};
pub use paths::resolve_under_cwd;
pub use undo::TurnUndoJournal;

/// Runtime configuration passed to [`run_tool`]: which tools are enabled (one flag per entry in
/// [`ALL_TOOL_NAMES`]) plus any tool-specific settings such as the SearXNG endpoint.
#[derive(Clone, Debug)]
pub struct ToolEnv {
    /// Explicit per-run evidence context; unavailable to completions and research sub-agents.
    pub evidence: Option<crate::evidence::tools::Context>,
    pub enabled: Vec<bool>,
    pub web_search_url: String,
    /// Which zero-config search backend to prefer when `web_search_url` is empty (i.e. not
    /// routing through a user-configured SearXNG instance).
    pub web_search_backend: WebSearchBackend,
    /// Upper bound (seconds) for a single `bash` call; the tool's own `timeout` argument is
    /// clamped to this.
    pub bash_timeout_cap_secs: u32,
    /// Optional MCP manager for `mcp_*` tools.
    pub mcp: Option<crate::agent::mcp::McpManager>,
    /// Runs `task` sub-agents; `None` where sub-agents are unavailable (ACP, completions,
    /// inside a sub-agent).
    pub subagent: Option<Arc<crate::agent::subagent::SubagentRunner>>,
    /// Per-turn rollback journal. Built-in filesystem mutations are tracked; MCP calls mark it
    /// non-reversible because their side effects cannot be observed reliably. Bash is restricted
    /// by the system prompt to non-mutating verification commands.
    pub undo_journal: Option<Arc<Mutex<TurnUndoJournal>>>,
    /// The chat's delegation mailbox (see [`crate::delegation`]); `None` where delegating is
    /// not possible (helpers, sub-agents, a headless server).
    pub delegation: Option<std::path::PathBuf>,
    /// Image generation settings for `generate_image`; `None` where it is unavailable
    /// (sub-agents, helpers) or turned off in Settings.
    pub image_gen: Option<Arc<crate::image_gen::ImageGenContext>>,
    /// The chat whose page the browser tools act on.
    pub browser_chat: Option<crate::browser::chat_identity::ChatIdentity>,
}

pub fn run_tool(cwd: &Path, name: &str, args: &Value, env: &ToolEnv) -> ToolResult {
    run_tool_with_output(cwd, name, args, env, None)
}

/// Run a tool and optionally publish cumulative live output. Currently bash is the only built-in
/// tool that emits incremental snapshots; all tools still return the same final [`ToolResult`].
pub fn run_tool_with_output(
    cwd: &Path,
    name: &str,
    args: &Value,
    env: &ToolEnv,
    on_output: Option<ToolOutputCallback>,
) -> ToolResult {
    let result = run_tool_inner(cwd, name, args, env, on_output);
    if crate::agent::activity_log::is_enabled() {
        let status = if result.is_error { " · error" } else { "" };
        crate::agent::activity_log::log(
            crate::agent::activity_log::ActivityKind::Tool,
            format!("{name}{status}"),
            format!(
                "Arguments:\n{}\n\nResult:\n{}",
                serde_json::to_string_pretty(args).unwrap_or_default(),
                result.output
            ),
        );
    }
    result
}

fn run_tool_inner(
    cwd: &Path,
    name: &str,
    args: &Value,
    env: &ToolEnv,
    on_output: Option<ToolOutputCallback>,
) -> ToolResult {
    if crate::evidence::tools::NAMES.contains(&name) {
        let result = env
            .evidence
            .as_ref()
            .ok_or_else(|| "Evidence is not enabled for this run.".to_string())
            .and_then(|context| {
                if let Some(command) = crate::evidence::tools::command_args(name, args) {
                    let enabled = ALL_TOOL_NAMES
                        .iter()
                        .position(|name| *name == "bash")
                        .is_some_and(|i| env.enabled.get(i).copied().unwrap_or(false));
                    if !enabled {
                        return Err(
                            "Shell commands are disabled in settings, including evidence commands."
                                .into(),
                        );
                    }
                    shell_search::validate_bash_command(
                        command["command"].as_str().unwrap_or_default(),
                    )?;
                    if let Some(journal) = &env.undo_journal {
                        journal.lock().unwrap_or_else(|e| e.into_inner()).mark_non_reversible(
                            "Evidence commands can change files outside the built-in undo journal.",
                        );
                    }
                }
                context.call(name, args)
            });
        let is_error = result.is_err();
        let output = result.unwrap_or_else(|error| error);
        let (output, full_output_path) = file_ops::maybe_spill_truncated(output);
        return ToolResult {
            output,
            is_error,
            diff: None,
            full_output_path,
        };
    }
    if crate::assistant::NAMES.contains(&name) {
        let result = crate::assistant::call(env.delegation.as_deref(), name, args);
        let is_error = result.is_err();
        let output = result.unwrap_or_else(|error| error);
        let (output, full_output_path) = file_ops::maybe_spill_truncated(output);
        return ToolResult {
            output,
            is_error,
            diff: None,
            full_output_path,
        };
    }
    if crate::agent::mcp::McpManager::is_mcp_tool(name) {
        if let Some(journal) = &env.undo_journal {
            journal.lock().unwrap_or_else(|e| e.into_inner()).mark_non_reversible(
                "This response used an MCP tool, whose workspace side effects cannot be restored safely.",
            );
        }
        let Some(mcp) = env.mcp.as_ref() else {
            return ToolResult {
                output: format!("MCP tool `{name}` requested but no MCP manager is configured"),
                is_error: true,
                diff: None,
                full_output_path: None,
            };
        };
        return match mcp.call_tool(name, args) {
            Ok(output) => {
                let (output, full_output_path) = file_ops::maybe_spill_truncated(output);
                ToolResult {
                    output,
                    is_error: false,
                    diff: None,
                    full_output_path,
                }
            }
            Err(output) => ToolResult {
                output,
                is_error: true,
                diff: None,
                full_output_path: None,
            },
        };
    }
    let idx = ALL_TOOL_NAMES.iter().position(|n| *n == name);
    let Some(i) = idx else {
        return ToolResult {
            output: format!("Unknown tool: {name}"),
            is_error: true,
            diff: None,
            full_output_path: None,
        };
    };
    if !env.enabled.get(i).copied().unwrap_or(false) {
        return ToolResult {
            output: format!("Tool {name} is disabled in settings"),
            is_error: true,
            diff: None,
            full_output_path: None,
        };
    }
    match name {
        "scratchpad" => scratchpad::tool_scratchpad(args, env),
        "write" => file_ops::tool_write(cwd, args, env.undo_journal.as_ref()),
        "edit" => file_ops::tool_edit(cwd, args, env.undo_journal.as_ref()),
        "delete" => file_ops::tool_delete(cwd, args, env.undo_journal.as_ref()),
        "move" => file_ops::tool_move(cwd, args, env.undo_journal.as_ref()),
        "mkdir" => file_ops::tool_mkdir(cwd, args, env.undo_journal.as_ref()),
        _ => {
            let result = match name {
                "read" => file_ops::tool_read(cwd, args),
                // The system prompt restricts bash to non-mutating verification commands. File
                // changes must go through the filesystem tools, so merely running bash must not hide the
                // Regenerate action for otherwise read-only turns.
                "bash" => shell_search::tool_bash_streaming(
                    cwd,
                    args,
                    env.bash_timeout_cap_secs,
                    on_output,
                ),
                "grep" => shell_search::tool_grep(cwd, args),
                "find" => shell_search::tool_find(cwd, args),
                "ls" => shell_search::tool_ls(cwd, args),
                "codebase_search" => shell_search::tool_codebase_search(cwd, args),
                "git_status" => shell_search::tool_git_status(cwd, args),
                "git_diff" => shell_search::tool_git_diff(cwd, args),
                "web_search" => {
                    web::tool_web_search(&env.web_search_url, env.web_search_backend, args)
                }
                "web_fetch" => web::tool_web_fetch(args),
                "todo_write" => todo::tool_todo_write(args),
                "diagnostics" => {
                    diagnostics::tool_diagnostics(cwd, args, env.bash_timeout_cap_secs)
                }
                "task" => match env.subagent.as_ref() {
                    Some(runner) => runner.run(args, on_output),
                    None => Err("Sub-agents are not available in this context.".to_string()),
                },
                "delegate_task" | "task_status" | "task_cancel" => {
                    crate::delegation::call(env.delegation.as_deref(), name, args)
                }
                n if crate::browser::tools::NAMES.contains(&n) => {
                    crate::browser::tools::call(env.browser_chat.as_ref(), n, args)
                }
                "generate_image" => image_gen::tool_generate_image(cwd, args, env),
                _ => Err(paths::err("unknown tool")),
            };
            match result {
                Ok(output) => {
                    let (output, full_output_path) = file_ops::maybe_spill_truncated(output);
                    ToolResult {
                        output,
                        is_error: false,
                        diff: None,
                        full_output_path,
                    }
                }
                Err(output) => {
                    let (output, full_output_path) = file_ops::maybe_spill_truncated(output);
                    ToolResult {
                        output,
                        is_error: true,
                        diff: None,
                        full_output_path,
                    }
                }
            }
        }
    }
}
