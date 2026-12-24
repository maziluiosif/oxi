//! Text formatting for tool calls: short argument previews, one-line summaries, diff/
//! output layout jobs, and the Nerd Font icon per tool name.

use eframe::egui::FontId;
use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};

use crate::theme::*;

pub(super) fn diff_counts(diff: &str) -> (usize, usize) {
    let mut added = 0;
    let mut removed = 0;
    for line in diff.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

/// Workspace root prefixes (as typed, canonical, and the macOS `/private` alias) stripped from
/// tool output for display, so a Read or Edit result shows `src/lib.rs` rather than the full
/// absolute path. Stored per frame in egui temp data by the transcript view.
#[derive(Clone, Default)]
struct DisplayRoot {
    raw: String,
    prefixes: std::sync::Arc<Vec<String>>,
}

pub fn set_display_root(ctx: &eframe::egui::Context, root: &str) {
    let id = eframe::egui::Id::new("oxi_display_root");
    let unchanged = ctx.data(|d| {
        d.get_temp::<DisplayRoot>(id)
            .is_some_and(|current| current.raw == root)
    });
    if unchanged {
        return;
    }
    fn push(prefixes: &mut Vec<String>, p: &str) {
        let p = p.trim_end_matches('/');
        if p.len() > 1 && !prefixes.iter().any(|q| q == p) {
            prefixes.push(p.to_string());
        }
    }
    let mut prefixes = Vec::new();
    push(&mut prefixes, root);
    if let Ok(canonical) = std::fs::canonicalize(root) {
        push(&mut prefixes, &canonical.to_string_lossy());
    }
    for p in prefixes.clone() {
        match p.strip_prefix("/private") {
            Some(stripped) => push(&mut prefixes, stripped),
            None => push(&mut prefixes, &format!("/private{p}")),
        }
    }
    // Longest first so `/private/var/x` is replaced before `/var/x` can match inside it.
    prefixes.sort_by_key(|p| std::cmp::Reverse(p.len()));
    ctx.data_mut(|d| {
        d.insert_temp(
            id,
            DisplayRoot {
                raw: root.to_string(),
                prefixes: std::sync::Arc::new(prefixes),
            },
        )
    });
}

/// `text` with the workspace root prefix removed from absolute paths (see [`set_display_root`]).
pub(super) fn relativize_paths<'a>(
    ctx: &eframe::egui::Context,
    text: &'a str,
) -> std::borrow::Cow<'a, str> {
    let prefixes = ctx.data(|d| {
        d.get_temp::<DisplayRoot>(eframe::egui::Id::new("oxi_display_root"))
            .map(|r| r.prefixes)
    });
    let Some(prefixes) = prefixes else {
        return text.into();
    };
    let mut out = std::borrow::Cow::Borrowed(text);
    for prefix in prefixes.iter() {
        let with_sep = format!("{prefix}/");
        if out.contains(&with_sep) {
            out = out.replace(&with_sep, "").into();
        }
    }
    out
}

fn short_path(path: &str, max_segments: usize) -> String {
    let segs: Vec<&str> = path
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    if segs.len() > max_segments && max_segments > 0 {
        let start = segs.len() - max_segments;
        format!("…/{}", segs[start..].join("/"))
    } else {
        path.to_string()
    }
}

/// "https://www.example.com/a/b?x=1" → "example.com/a/b?x=1…" (scheme + www stripped, truncated).
fn short_url(url: &str, max_chars: usize) -> String {
    let s = url
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let s = s.strip_prefix("www.").unwrap_or(s);
    let s = s.trim_end_matches('/');
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn command_preview(command: &str, max_chars: usize) -> String {
    let first_line = command.lines().next().unwrap_or(command).trim();
    let mut out: String = first_line.chars().take(max_chars).collect();
    if first_line.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn count_output_lines(output: &str) -> usize {
    if output.trim().is_empty() {
        0
    } else {
        output.lines().count().max(1)
    }
}

/// Past-tense verb for a finished tool call. Unknown tools (MCP, ACP-provided) fall back to their
/// humanized name, so the pill always says which tool ran.
fn tool_action_label(name: &str) -> String {
    match name {
        "read" => "Read",
        "write" => "Wrote",
        "edit" => "Edited",
        "delete" => "Deleted",
        "move" => "Moved",
        "mkdir" => "Created",
        "bash" => "Ran",
        "grep" => "Searched",
        "codebase_search" => "Searched code",
        "find" => "Found files",
        "ls" => "Listed",
        "git_status" => "Git status",
        "git_diff" => "Git diff",
        "web_search" => "Searched the web",
        "web_fetch" => "Fetched",
        "todo_write" => "Updated tasks",
        "scratchpad" => "Updated scratchpad",
        "scratchpad_read" => "Read scratchpad",
        "chat_read" => "Read earlier turns",
        "chat_search" => "Searched past chats",
        "list_projects" => "Listed projects",
        "create_project" => "Created project",
        "remove_project" => "Removed project",
        "worktree_list" => "Listed worktrees",
        "worktree_discard" => "Discarded worktree",
        "worktree_merge" => "Merged worktree",
        "list_chats" => "Listed chats",
        "start_work" => "Started work",
        "message_chat" => "Wrote to a chat",
        "schedule_create" => "Scheduled",
        "schedule_update" => "Changed schedule",
        "schedule_delete" => "Deleted schedule",
        "memory_save" => "Saved memory",
        "memory_forget" => "Forgot memory",
        "memory_search" => "Searched memory",
        "memory_read" => "Read memory",
        "settings_list" => "Read settings",
        "settings_set" => "Changed settings",
        "models_list" => "Listed models",
        "model_set" => "Changed model",
        "learn_rules" => "Saved rules",
        "guardian_review" => "Guardian review",
        "diagnostics" => "Checked",
        "task" => "Sub-agent",
        "generate_image" => "Generated image",
        _ => return other_tool_label(name),
    }
    .to_string()
}

/// Label for tools oxi doesn't know by name: MCP tools (`mcp_<server>_<tool>`) and whatever an
/// ACP agent reports.
fn other_tool_label(name: &str) -> String {
    match name.strip_prefix("mcp_") {
        Some(rest) => format!("MCP {}", rest.replace('_', " ")),
        None => tool_status_label(name),
    }
}

/// Present-progressive verb and optional short target for a running tool call, shared between
/// tool pills and the composer micro-status strip.
pub fn running_tool_caption(name: &str, args_summary: Option<&String>) -> (String, Option<String>) {
    (tool_running_label(name), tool_target(name, args_summary))
}

/// Present-progressive verb shown while a tool call is still in flight.
fn tool_running_label(name: &str) -> String {
    match name {
        "read" => "Reading",
        "write" => "Writing",
        "edit" => "Editing",
        "delete" => "Deleting",
        "move" => "Moving",
        "mkdir" => "Creating",
        "generate_image" => "Generating image",
        "bash" => "Running",
        "grep" => "Searching",
        "codebase_search" => "Searching code",
        "find" => "Finding files",
        "ls" => "Listing",
        "git_status" => "Git status",
        "git_diff" => "Git diff",
        "web_search" => "Searching the web",
        "web_fetch" => "Fetching",
        "todo_write" => "Updating tasks",
        "scratchpad" => "Updating scratchpad",
        "scratchpad_read" => "Reading scratchpad",
        "chat_read" => "Reading earlier turns",
        "chat_search" => "Searching past chats",
        "list_projects" => "Listing projects",
        "create_project" => "Creating project",
        "remove_project" => "Removing project",
        "worktree_list" => "Listing worktrees",
        "worktree_discard" => "Discarding worktree",
        "worktree_merge" => "Merging worktree",
        "list_chats" => "Listing chats",
        "start_work" => "Starting work",
        "message_chat" => "Writing to a chat",
        "schedule_create" => "Scheduling",
        "schedule_update" => "Changing schedule",
        "schedule_delete" => "Deleting schedule",
        "memory_save" => "Saving memory",
        "memory_forget" => "Forgetting memory",
        "memory_search" => "Searching memory",
        "memory_read" => "Reading memory",
        "settings_list" => "Reading settings",
        "settings_set" => "Changing settings",
        "models_list" => "Listing models",
        "model_set" => "Changing model",
        "learn_rules" => "Saving rules",
        "guardian_review" => "Guardian reviewing",
        "diagnostics" => "Checking",
        "task" => "Sub-agent working",
        _ => return other_tool_label(name),
    }
    .to_string()
}

/// One-line description of a tool call, split so the verb can be set in the UI font and the
/// target (path, command, query) in monospace.
pub(super) struct ToolSummary {
    /// "Ran", "Edited", "Reading"… (or "Failed" when the call errored).
    pub action: String,
    /// The call's target plus a short result meta, e.g. `stats.py · 25 lines`. May be empty.
    pub detail: String,
}

/// Summarize a tool call for its pill/header. Diff counts are not part of the text: callers show
/// them as colored `+N -M` badges.
pub(super) fn tool_summary(
    name: &str,
    args_summary: Option<&String>,
    output: &str,
    diff: Option<&String>,
    is_error: Option<bool>,
    running: bool,
) -> ToolSummary {
    if running {
        return ToolSummary {
            action: tool_running_label(name),
            detail: tool_target(name, args_summary).unwrap_or_default(),
        };
    }

    let action = if is_error == Some(true) {
        format!("{} failed", other_tool_label(name))
    } else {
        tool_action_label(name)
    };
    let mut parts: Vec<String> = tool_target(name, args_summary).into_iter().collect();
    if name == "read" {
        // The output starts with a header naming the lines actually read; counting output
        // lines would include that header and misreport the range.
        if let Some(range) = read_line_range(output) {
            parts.push(range);
        }
    } else if diff.is_none_or(|d| d.trim().is_empty()) {
        let lines = count_output_lines(output);
        if lines > 0 && !matches!(name, "write" | "edit" | "delete" | "move" | "mkdir") {
            parts.push(format!("{lines} line{}", if lines == 1 { "" } else { "s" }));
        }
    }
    ToolSummary {
        action,
        detail: parts.join(" · "),
    }
}

/// ACP titles and locations complement the same summaries used by native tools.
pub(super) fn tool_display_summary(
    block: &crate::model::AssistantBlock,
    running: bool,
) -> ToolSummary {
    let crate::model::AssistantBlock::Tool {
        name,
        args_summary,
        output,
        diff,
        is_error,
        metadata,
        ..
    } = block
    else {
        return ToolSummary {
            action: String::new(),
            detail: String::new(),
        };
    };
    let mut summary = tool_summary(
        name,
        args_summary.as_ref(),
        output,
        diff.as_ref(),
        *is_error,
        running,
    );
    if let Some(meta) = metadata {
        if !meta.title.is_empty() {
            summary.action = meta.title.clone();
        }
        let status = match meta.status {
            crate::model::ToolStatus::Pending => "Waiting",
            crate::model::ToolStatus::Failed => "Failed",
            crate::model::ToolStatus::Interrupted => "Interrupted",
            _ => "",
        };
        if !status.is_empty() {
            summary.action = format!("{} · {status}", summary.action);
        }
        if tool_target(name, args_summary.as_ref()).is_none() && !meta.locations.is_empty() {
            summary.detail = meta
                .locations
                .iter()
                .map(|loc| {
                    let path = short_path(&loc.path, 2);
                    match loc.line {
                        Some(line) => format!("{path}:{line}"),
                        None => path,
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
        }
    }
    summary
}

/// `"lines 12–40"` from the `read` tool's `Lines 12-40` header line.
fn read_line_range(output: &str) -> Option<String> {
    let header = output
        .lines()
        .take(3)
        .find_map(|l| l.strip_prefix("Lines "))?;
    let (start, end) = header.trim().split_once('-')?;
    let (start, end) = (start.parse::<usize>().ok()?, end.parse::<usize>().ok()?);
    Some(if start == end {
        format!("line {start}")
    } else {
        format!("lines {start}–{end}")
    })
}

/// The call's main argument, shortened for a one-line pill: path, command, pattern, query, URL.
fn tool_target(name: &str, args_summary: Option<&String>) -> Option<String> {
    let raw = args_summary?;
    let v = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    let str_arg = |key: &str| {
        v.get(key)
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
    };
    let target = match name {
        "read" => short_path(
            str_arg("path")
                .or_else(|| str_arg("Path"))
                .or_else(|| str_arg("file_path"))
                .or_else(|| str_arg("filePath"))?,
            2,
        ),
        "bash" => command_preview(str_arg("command").or_else(|| str_arg("CommandLine"))?, 80),
        "grep" | "codebase_search" => {
            let pattern = str_arg("pattern").or_else(|| str_arg("query"))?;
            match str_arg("path") {
                Some(path) if path != "." => {
                    format!(
                        "{}  in {}",
                        command_preview(pattern, 40),
                        short_path(path, 2)
                    )
                }
                _ => command_preview(pattern, 48),
            }
        }
        "move" => {
            let from = short_path(str_arg("from")?, 2);
            match str_arg("to") {
                Some(to) => format!("{from} → {}", short_path(to, 2)),
                None => from,
            }
        }
        "web_search" => command_preview(str_arg("query")?, 60),
        "web_fetch" => short_url(str_arg("url")?, 56),
        "task" => command_preview(str_arg("description").or_else(|| str_arg("prompt"))?, 60),
        "scratchpad" => str_arg("mode").unwrap_or("notes").to_string(),
        "start_work" => match str_arg("title") {
            Some(title) => format!("{}: {}", str_arg("project")?, command_preview(title, 60)),
            None => str_arg("project")?.to_string(),
        },
        "list_chats" => str_arg("project")?.to_string(),
        "create_project" => str_arg("name").or_else(|| str_arg("path"))?.to_string(),
        "remove_project" => str_arg("project")?.to_string(),
        "worktree_list" => str_arg("project")?.to_string(),
        "worktree_discard" | "worktree_merge" => {
            str_arg("branch").or_else(|| str_arg("path"))?.to_string()
        }
        "message_chat" => command_preview(str_arg("text")?, 60),
        "schedule_create" | "schedule_update" => command_preview(str_arg("title")?, 60),
        "memory_save" | "memory_forget" | "memory_read" => {
            command_preview(str_arg("key").or_else(|| str_arg("id"))?, 60)
        }
        "memory_search" => command_preview(str_arg("query")?, 60),
        "settings_list" => command_preview(str_arg("query")?, 60),
        "settings_set" => match str_arg("key") {
            Some(key) => key.to_string(),
            None => {
                let keys: Vec<&String> = v.get("changes")?.as_object()?.keys().collect();
                command_preview(
                    &keys
                        .iter()
                        .map(|k| k.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    60,
                )
            }
        },
        "model_set" => {
            let target = str_arg("target").unwrap_or("default");
            match str_arg("model").or_else(|| str_arg("provider")) {
                Some(what) => format!("{target}: {}", command_preview(what, 50)),
                None => target.to_string(),
            }
        }
        "todo_write" => {
            let todos = crate::agent::tools::parse_todos(&v)?;
            let done = todos
                .iter()
                .filter(|t| t.status == crate::agent::tools::TodoStatus::Completed)
                .count();
            format!("{done}/{} done", todos.len())
        }
        "diagnostics" => str_arg("checker")
            .or_else(|| str_arg("path"))
            .unwrap_or("project")
            .to_string(),
        _ => return tool_short_arg(name, args_summary),
    };
    Some(target)
}

/// Tool icons — Nerd Font PUA codepoints rendered with the dedicated `icons` font family.
pub(super) fn tool_icon(name: &str) -> &'static str {
    match name {
        "read" => "\u{f09ee}",  // nf-md-file_document_outline
        "write" => "\u{f0dc9}", // nf-md-file_document_edit_outline
        "edit" => "\u{f03eb}",  // nf-md-pencil
        "bash" => "\u{f018d}",  // nf-md-console
        "grep" => "\u{f021e}",  // nf-md-file_find
        "find" => "\u{f0349}",  // nf-md-magnify
        "ls" => "\u{f0645}",    // nf-md-file_tree
        "web_search" => crate::theme::ICON_WEB_SEARCH,
        "web_fetch" => crate::theme::ICON_GLOBE,
        "browser_screenshot" => crate::theme::ICON_CAMERA,
        "browser_console" => crate::theme::ICON_TERMINAL,
        n if n.starts_with("browser_") => crate::theme::ICON_GLOBE,
        "todo_write" => crate::theme::ICON_TASKS,
        "scratchpad" | "scratchpad_read" => crate::theme::ICON_PROMPTS,
        "diagnostics" => "\u{f04d9}", // nf-md-stethoscope
        "task" => "\u{f167a}",        // nf-md-robot_outline
        _ => "\u{f0214}",             // nf-md-file
    }
}

/// Short, relevant argument from the `args_summary` JSON: path > command > first value.
fn tool_short_arg(name: &str, args_summary: Option<&String>) -> Option<String> {
    let raw = args_summary?;
    let v = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    // path / Path / file_path / filePath for read/write/edit/find
    if let Some(p) = v
        .get("path")
        .or_else(|| v.get("Path"))
        .or_else(|| v.get("file_path"))
        .or_else(|| v.get("filePath"))
        .and_then(|x| x.as_str())
    {
        // Show only the last 2 path segments.
        let segs: Vec<&str> = p.trim_start_matches('/').split('/').collect();
        let short = if segs.len() > 2 {
            format!("…/{}/{}", segs[segs.len() - 2], segs[segs.len() - 1])
        } else {
            p.to_string()
        };
        // Append the line range when present.
        let offset = v.get("offset").and_then(|x| x.as_u64());
        let limit = v.get("limit").and_then(|x| x.as_u64());
        return Some(match (offset, limit) {
            (Some(o), Some(l)) => format!("{short}  L{o}–{}", o + l - 1),
            (Some(o), None) => format!("{short}  L{o}+"),
            _ => short,
        });
    }
    // command / CommandLine for bash
    if let Some(cmd) = v
        .get("command")
        .or_else(|| v.get("CommandLine"))
        .and_then(|x| x.as_str())
    {
        let tok: String = cmd.split_whitespace().take(6).collect::<Vec<_>>().join(" ");
        let mut s: String = tok.chars().take(60).collect();
        if tok.chars().count() > 60 {
            s.push('…');
        }
        return Some(s);
    }
    // pattern + path for grep
    if name == "grep" {
        let pat = v.get("pattern").and_then(|x| x.as_str()).unwrap_or("");
        let dir = v.get("path").and_then(|x| x.as_str()).unwrap_or("");
        if !pat.is_empty() {
            return Some(if dir.is_empty() {
                format!("`{pat}`")
            } else {
                format!("`{pat}`  in {dir}")
            });
        }
    }
    // Shortened URL for web_fetch and browser_navigate / browser_tabs.
    if matches!(name, "web_fetch" | "browser_navigate" | "browser_tabs")
        && let Some(u) = v.get("url").and_then(|x| x.as_str())
    {
        return Some(short_url(u, 44));
    }
    if name == "browser_click" {
        if let Some(r) = v.get("ref").and_then(|x| x.as_str()) {
            return Some(format!("[{r}]"));
        }
        if let Some(sel) = v.get("selector").and_then(|x| x.as_str()) {
            return Some(sel.chars().take(44).collect());
        }
        if let (Some(x), Some(y)) = (
            v.get("x").and_then(|x| x.as_f64()),
            v.get("y").and_then(|x| x.as_f64()),
        ) {
            return Some(format!("({x:.0}, {y:.0})"));
        }
    }
    if name == "browser_type"
        && let Some(t) = v.get("text").and_then(|x| x.as_str())
    {
        let preview: String = t.chars().take(32).collect();
        let ellipsis = if t.chars().count() > 32 { "…" } else { "" };
        if let Some(r) = v.get("ref").and_then(|x| x.as_str()) {
            return Some(format!("[{r}] \"{preview}{ellipsis}\""));
        }
        return Some(format!("\"{preview}{ellipsis}\""));
    }
    // Fallback: the first string value in the object.
    if let serde_json::Value::Object(map) = &v
        && let Some(s) = map.values().find_map(|x| x.as_str())
    {
        let mut t: String = s.chars().take(48).collect();
        if s.chars().count() > 48 {
            t.push('…');
        }
        return Some(t);
    }
    None
}

/// Plain monospace layout job for raw tool output shown under an expanded tool pill.
pub(super) fn mono_output_job(text: &str, wrap_width: f32) -> LayoutJob {
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: wrap_width,
            ..Default::default()
        },
        break_on_newline: true,
        ..Default::default()
    };
    job.append(
        text,
        0.0,
        TextFormat {
            font_id: FontId::monospace(FS_TINY),
            color: c_text_muted(),
            line_height: Some(FS_TINY * 1.45),
            ..Default::default()
        },
    );
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(name: &str, args: &str, output: &str) -> String {
        let args = args.to_string();
        let s = tool_summary(name, Some(&args), output, None, Some(false), false);
        format!("{} | {}", s.action, s.detail)
    }

    #[test]
    fn summaries_name_the_action_once() {
        assert_eq!(
            summary(
                "read",
                r#"{"path":"src/stats.py"}"#,
                "File: /x/src/stats.py\nLines 1-22\n---\n1\tfoo"
            ),
            "Read | src/stats.py · lines 1–22"
        );
        assert_eq!(
            summary("bash", r#"{"command":"cargo test"}"#, "ok\nok"),
            "Ran | cargo test · 2 lines"
        );
        assert_eq!(
            summary("bash", r#"{"CommandLine":"cargo test --lib"}"#, "ok"),
            "Ran | cargo test --lib · 1 line"
        );
        assert_eq!(
            summary("read", r#"{"Path":"/repo/src/main.rs"}"#, ""),
            "Read | …/src/main.rs"
        );
        assert_eq!(
            summary("mcp_github_search", r#"{"q":"oxi"}"#, ""),
            "MCP github search | oxi"
        );
        let running = tool_summary("edit", None, "", None, None, true);
        assert_eq!(running.action, "Editing");
    }
}
