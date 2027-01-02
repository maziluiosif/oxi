//! Which of oxi's own tools (the ones it hands agents through its MCP server, and the same
//! built-in tools of oxi's own agent) ask the user before they run: Settings > Agent >
//! "Ask before oxi tools". Stored as `oxi_tool_confirmation` in `settings.json`, one entry
//! per tool name; a missing entry means the tool's default.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// Settings page groups, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OxiToolGroup {
    Assistant,
    Orchestrator,
    Delegation,
    Browser,
    NotesAndChat,
    Other,
}

impl OxiToolGroup {
    pub const ALL: [Self; 6] = [
        Self::Assistant,
        Self::Orchestrator,
        Self::Delegation,
        Self::Browser,
        Self::NotesAndChat,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Assistant => "Assistant",
            Self::Orchestrator => "Orchestrator",
            Self::Delegation => "Delegation",
            Self::Browser => "Browser",
            Self::NotesAndChat => "Notes & chat",
            Self::Other => "Evidence",
        }
    }
}

pub struct OxiToolInfo {
    pub name: &'static str,
    pub label: &'static str,
    pub group: OxiToolGroup,
    pub description: &'static str,
    /// Asks by default. [`FOLLOWS_FILE_EDIT_APPROVAL`] tools default to the file-edit switch.
    pub asks_by_default: bool,
    /// Changes nothing, so plan mode lets it run.
    pub read_only: bool,
}

const fn tool(
    name: &'static str,
    label: &'static str,
    group: OxiToolGroup,
    asks_by_default: bool,
    read_only: bool,
    description: &'static str,
) -> OxiToolInfo {
    OxiToolInfo {
        name,
        label,
        group,
        description,
        asks_by_default,
        read_only,
    }
}

use OxiToolGroup::{Assistant, Browser, Delegation, NotesAndChat, Orchestrator, Other};

/// Every oxi tool the setting covers. Defaults keep what oxi did before the setting existed.
pub const OXI_TOOLS: &[OxiToolInfo] = &[
    tool(
        "list_projects",
        "List projects",
        Assistant,
        false,
        true,
        "Lists your projects and what runs in them.",
    ),
    tool(
        "create_project",
        "Create project",
        Assistant,
        true,
        false,
        "Creates, clones, or registers a project folder in oxi.",
    ),
    tool(
        "remove_project",
        "Remove project",
        Assistant,
        true,
        false,
        "Removes a project from oxi; moves its folder to the Trash only when asked and safe.",
    ),
    tool(
        "worktree_list",
        "List worktrees",
        Assistant,
        false,
        true,
        "Lists oxi-managed git worktrees and their status.",
    ),
    tool(
        "worktree_discard",
        "Discard worktree",
        Assistant,
        true,
        false,
        "Deletes an inactive oxi-managed git worktree and the branch oxi made for it.",
    ),
    tool(
        "worktree_merge",
        "Merge worktree",
        Assistant,
        true,
        false,
        "Merges an oxi-managed git worktree into its main checkout.",
    ),
    tool(
        "list_chats",
        "List chats",
        Assistant,
        false,
        true,
        "Lists a project's chats.",
    ),
    tool(
        "start_work",
        "Start work in a project",
        Assistant,
        true,
        false,
        "Starts an agent in one of your projects, in a new chat.",
    ),
    tool(
        "message_chat",
        "Message a chat",
        Assistant,
        true,
        false,
        "Sends a message to one of your existing chats.",
    ),
    // Assistant attempts override per-tool confirmations, including scheduled runs.
    tool(
        "schedule_create",
        "Create schedule",
        Assistant,
        false,
        false,
        "Has the assistant do something later or regularly.",
    ),
    tool(
        "schedule_update",
        "Change schedule",
        Assistant,
        false,
        false,
        "Changes, pauses or resumes a schedule.",
    ),
    tool(
        "schedule_delete",
        "Delete schedule",
        Assistant,
        false,
        false,
        "Deletes a schedule.",
    ),
    tool(
        "memory_save",
        "Save memory",
        Assistant,
        false,
        false,
        "Saves or updates a lasting memory entry for the assistant.",
    ),
    tool(
        "memory_forget",
        "Forget memory",
        Assistant,
        false,
        false,
        "Deletes an outdated or resolved memory entry.",
    ),
    tool(
        "memory_search",
        "Search memory",
        Assistant,
        false,
        true,
        "Searches the assistant's saved memories and notes.",
    ),
    tool(
        "memory_read",
        "Read memory",
        Assistant,
        false,
        true,
        "Reads a saved memory or note in full.",
    ),
    // The assistant asks the user itself before risky changes (`confirm`).
    tool(
        "settings_list",
        "List settings",
        Assistant,
        false,
        true,
        "Lists oxi's settings and their values, without secrets.",
    ),
    tool(
        "settings_set",
        "Change settings",
        Assistant,
        false,
        false,
        "Changes oxi settings; risky ones need your explicit OK.",
    ),
    tool(
        "models_list",
        "List models",
        Assistant,
        false,
        true,
        "Lists the providers set up and their default models.",
    ),
    tool(
        "model_set",
        "Change model",
        Assistant,
        false,
        false,
        "Changes the provider or model of new chats, the assistant, a project or a chat.",
    ),
    tool(
        "team",
        "List team",
        Orchestrator,
        false,
        true,
        "Lists the agents the lead may start.",
    ),
    tool(
        "spawn_workers",
        "Spawn workers",
        Orchestrator,
        true,
        false,
        "Starts worker agents (in their own work trees when they edit).",
    ),
    tool(
        "worker_status",
        "Check worker status",
        Orchestrator,
        false,
        true,
        "Reads what the workers are doing.",
    ),
    tool(
        "worker_diff",
        "Read worker diff",
        Orchestrator,
        false,
        true,
        "Reads a worker's changes.",
    ),
    tool(
        "message_worker",
        "Message worker",
        Orchestrator,
        true,
        false,
        "Sends a worker a follow-up.",
    ),
    tool(
        "stop_worker",
        "Stop worker",
        Orchestrator,
        true,
        false,
        "Stops a worker.",
    ),
    tool(
        "merge_worker",
        "Merge worker changes",
        Orchestrator,
        true,
        false,
        "Brings a worker's changes into the workspace, uncommitted.",
    ),
    tool(
        "delegate_task",
        "Delegate task",
        Delegation,
        true,
        false,
        "Hands a task to another agent, in a chat of its own.",
    ),
    tool(
        "task_status",
        "Check task status",
        Delegation,
        false,
        true,
        "Reads a delegated task's progress and report.",
    ),
    tool(
        "task_cancel",
        "Cancel task",
        Delegation,
        false,
        false,
        "Stops a delegated task.",
    ),
    tool(
        "browser_navigate",
        "Navigate browser",
        Browser,
        false,
        false,
        "Opens a URL or navigates back, forward, or reloads in oxi's browser.",
    ),
    tool(
        "browser_snapshot",
        "Inspect page",
        Browser,
        false,
        true,
        "Reads the current page URL, title, interactive elements, and visible text.",
    ),
    tool(
        "browser_click",
        "Click element",
        Browser,
        false,
        false,
        "Clicks an element or coordinate in oxi's browser.",
    ),
    tool(
        "browser_type",
        "Type into page",
        Browser,
        false,
        false,
        "Types text into an input field in oxi's browser.",
    ),
    tool(
        "browser_press",
        "Press key",
        Browser,
        false,
        false,
        "Sends a keyboard key press to oxi's browser.",
    ),
    tool(
        "browser_scroll",
        "Scroll page",
        Browser,
        false,
        false,
        "Scrolls the active page in oxi's browser.",
    ),
    tool(
        "browser_eval",
        "Run JavaScript",
        Browser,
        true,
        false,
        "Evaluates arbitrary JavaScript inside the active browser tab.",
    ),
    tool(
        "browser_screenshot",
        "Capture screenshot",
        Browser,
        false,
        true,
        "Saves a PNG screenshot of the active browser page.",
    ),
    tool(
        "browser_tabs",
        "Manage tabs",
        Browser,
        false,
        false,
        "Lists, opens, switches, or closes tabs in oxi's browser.",
    ),
    tool(
        "browser_console",
        "Read console logs",
        Browser,
        false,
        true,
        "Reads console messages and failed network requests from the active tab.",
    ),
    tool(
        "browser_wait",
        "Wait on page",
        Browser,
        false,
        true,
        "Waits for a selector or text to appear in oxi's browser.",
    ),
    tool(
        "todo_write",
        "Update checklist",
        NotesAndChat,
        false,
        true,
        "Updates the checklist above the composer.",
    ),
    tool(
        "scratchpad_read",
        "Read scratchpad",
        NotesAndChat,
        false,
        true,
        "Reads your global scratchpad.",
    ),
    tool(
        "scratchpad",
        "Edit scratchpad",
        NotesAndChat,
        true,
        false,
        "Writes to your global scratchpad.",
    ),
    tool(
        "chat_read",
        "Read chat history",
        NotesAndChat,
        false,
        true,
        "Reads earlier turns of the same chat.",
    ),
    tool(
        "chat_search",
        "Search saved chats",
        NotesAndChat,
        false,
        true,
        "Searches your other saved chats.",
    ),
    tool(
        "learn_rules",
        "Save learned rules",
        NotesAndChat,
        true,
        false,
        "Saves rules found by /learn.",
    ),
    tool(
        "evidence_capture",
        "Capture screenshot or video",
        Other,
        false,
        true,
        "Takes screenshots or recordings as proof. A command it runs asks like bash.",
    ),
    tool(
        "evidence_run",
        "Run verification check",
        Other,
        false,
        true,
        "Runs a check as proof; the command asks like bash.",
    ),
    tool(
        "evidence_add",
        "Attach proof file",
        Other,
        false,
        true,
        "Attaches a file as proof.",
    ),
    tool(
        "evidence_base_checkout",
        "Checkout baseline copy",
        Other,
        false,
        true,
        "Checks out the pre-change code in a scratch copy for \u{201c}before\u{201d} captures.",
    ),
    tool(
        "evidence_submit",
        "Submit evidence",
        Other,
        false,
        true,
        "Shows the proof next to the reply.",
    ),
];

/// These used to ask only when "Ask before file changes" was on; until the user picks, they
/// still follow it.
pub const FOLLOWS_FILE_EDIT_APPROVAL: [&str; 2] = ["scratchpad", "learn_rules"];

const _: () = assert!(OXI_TOOLS.len() <= 64, "OxiToolConfirm is a u64 bit set");

pub fn oxi_tool_info(name: &str) -> Option<&'static OxiToolInfo> {
    OXI_TOOLS.iter().find(|t| t.name == name)
}

/// The tool's default when the user never picked: see [`OxiToolInfo::asks_by_default`].
pub fn oxi_tool_default(info: &OxiToolInfo, file_edit_approval: bool) -> bool {
    if FOLLOWS_FILE_EDIT_APPROVAL.contains(&info.name) {
        file_edit_approval
    } else {
        info.asks_by_default
    }
}

/// Whether oxi's own tool `name` changes nothing (so plan mode may run it).
pub fn oxi_tool_is_read_only(name: &str) -> bool {
    oxi_tool_info(name).is_some_and(|t| t.read_only)
}

/// The resolved per-tool switches, cheap to copy into every agent run's approval policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OxiToolConfirm {
    /// Bit `i` set: [`OXI_TOOLS`]`[i]` asks first.
    asks: u64,
}

impl OxiToolConfirm {
    /// Nothing asks (for runs with approvals off).
    pub const fn none() -> Self {
        Self { asks: 0 }
    }

    /// The defaults, with the file-edit switch at `file_edit_approval`.
    pub fn defaults(file_edit_approval: bool) -> Self {
        Self::resolve(&BTreeMap::new(), file_edit_approval)
    }

    /// The user's choices in `chosen`, defaults for the rest.
    pub fn resolve(chosen: &BTreeMap<String, bool>, file_edit_approval: bool) -> Self {
        let asks = OXI_TOOLS
            .iter()
            .enumerate()
            .filter(|(_, info)| {
                chosen
                    .get(info.name)
                    .copied()
                    .unwrap_or_else(|| oxi_tool_default(info, file_edit_approval))
            })
            .fold(0u64, |bits, (i, _)| bits | 1 << i);
        Self { asks }
    }

    /// `Some(asks first)` for oxi's own tools, `None` for any other tool.
    pub fn asks(self, name: &str) -> Option<bool> {
        OXI_TOOLS
            .iter()
            .position(|t| t.name == name)
            .map(|i| self.asks & (1 << i) != 0)
    }
}

/// Lenient reader for `oxi_tool_confirmation`: keeps every `"tool": bool` entry and drops
/// anything else, so one odd value never resets the user's other choices.
pub(crate) fn deserialize_choices<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, bool>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Object(map) => map
            .into_iter()
            .filter_map(|(name, value)| value.as_bool().map(|b| (name, b)))
            .collect(),
        _ => BTreeMap::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_names_are_unique_and_known_to_oxi() {
        let mut names: Vec<&str> = OXI_TOOLS.iter().map(|t| t.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), OXI_TOOLS.len());
        for name in crate::orchestrator::NAMES
            .into_iter()
            .chain(crate::assistant::NAMES)
            .chain(crate::delegation::NAMES)
            .chain(crate::browser::tools::NAMES)
            .chain(crate::evidence::tools::NAMES)
        {
            assert!(oxi_tool_info(name).is_some(), "{name} missing");
        }
        for group in OxiToolGroup::ALL {
            assert!(OXI_TOOLS.iter().any(|t| t.group == group));
        }
    }

    #[test]
    fn defaults_keep_the_old_behavior() {
        let on = OxiToolConfirm::defaults(true);
        for name in [
            "spawn_workers",
            "message_worker",
            "stop_worker",
            "merge_worker",
            "delegate_task",
            "scratchpad",
            "learn_rules",
        ] {
            assert_eq!(on.asks(name), Some(true), "{name}");
        }
        for name in [
            "team",
            "worker_status",
            "worker_diff",
            "task_status",
            "task_cancel",
            "todo_write",
            "scratchpad_read",
            "chat_read",
            "chat_search",
            "evidence_submit",
        ] {
            assert_eq!(on.asks(name), Some(false), "{name}");
        }
        let edits_off = OxiToolConfirm::defaults(false);
        assert_eq!(edits_off.asks("scratchpad"), Some(false));
        assert_eq!(edits_off.asks("learn_rules"), Some(false));
        assert_eq!(edits_off.asks("delegate_task"), Some(true));
        assert_eq!(on.asks("bash"), None);
        assert_eq!(OxiToolConfirm::none().asks("merge_worker"), Some(false));
    }

    #[test]
    fn choices_override_defaults() {
        let chosen = BTreeMap::from([
            ("merge_worker".to_string(), false),
            ("todo_write".to_string(), true),
            ("not_a_tool".to_string(), true),
        ]);
        let c = OxiToolConfirm::resolve(&chosen, true);
        assert_eq!(c.asks("merge_worker"), Some(false));
        assert_eq!(c.asks("todo_write"), Some(true));
        assert_eq!(c.asks("spawn_workers"), Some(true));
    }
}
