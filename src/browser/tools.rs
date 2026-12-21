//! Agent browser tool definitions and execution shared by Oxi's built-in agent and `oxi_mcp`.

use serde_json::{Value, json};

pub const NAVIGATE: &str = "browser_navigate";
pub const SNAPSHOT: &str = "browser_snapshot";
pub const CLICK: &str = "browser_click";
pub const TYPE: &str = "browser_type";
pub const PRESS: &str = "browser_press";
pub const SCROLL: &str = "browser_scroll";
pub const EVAL: &str = "browser_eval";
pub const SCREENSHOT: &str = "browser_screenshot";
pub const TABS: &str = "browser_tabs";
pub const CONSOLE: &str = "browser_console";
pub const WAIT: &str = "browser_wait";

pub const NAMES: [&str; 11] = [
    NAVIGATE, SNAPSHOT, CLICK, TYPE, PRESS, SCROLL, EVAL, SCREENSHOT, TABS, CONSOLE, WAIT,
];

pub(crate) const BROWSER_INTRO: &str =
    "Whenever a browser is needed, use oxi's integrated Browser panel";

/// Keep the default visible even to agents that defer discovery of MCP tools.
pub(crate) fn browser_rule(enabled: &[&str]) -> Option<String> {
    let open = if enabled.contains(&NAVIGATE) {
        " Use browser_navigate to open a site or URL, even when the user just says \"open\"."
    } else if enabled.contains(&TABS) {
        " Use browser_tabs with action=open to open a site or URL."
    } else if NAMES.iter().any(|name| enabled.contains(name)) {
        ""
    } else {
        return None;
    };
    Some(format!(
        "{BROWSER_INTRO} via oxi's browser_* tools, including for localhost and web UI testing.{open} \
         Do not use Computer Use, desktop automation, shell open commands or an external browser \
         for browsing unless the user explicitly requests it. If blocked, explain why and ask before switching."
    ))
}

/// Both MCP clients and the built-in agent can also have desktop automation enabled.
pub(crate) fn guidance(enabled: &[&str]) -> Option<String> {
    let mut guide = browser_rule(enabled)?;
    let names: Vec<_> = NAMES.into_iter().filter(|n| enabled.contains(n)).collect();
    guide.push_str(&format!(" Available tools: {}.", names.join(", ")));
    if names.contains(&SNAPSHOT) {
        guide.push_str(
            " Use browser_snapshot to inspect the current page and get element refs like [e1].",
        );
    }
    if names.contains(&CONSOLE) {
        guide.push_str(" Use browser_console for JS errors and failed requests.");
    }
    Some(guide)
}

/// Tool schemas in MCP format (`{ name, description, inputSchema }`).
pub fn mcp_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": NAVIGATE,
            "description": "Open a website in Oxi's integrated Browser panel by default. Navigate to a URL (http://, https://, or about:blank), or perform back/forward/reload. Returns the page title, URL, numbered interactive elements ([e1], [e2], ...), and visible text.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "URL to open (e.g. \"http://localhost:3000\" or \"https://example.com\"). Omit when using action back/forward/reload." },
                    "action": { "type": "string", "enum": ["goto", "back", "forward", "reload"], "description": "Navigation action (defaults to \"goto\")." }
                }
            }
        }),
        json!({
            "name": SNAPSHOT,
            "description": "Capture a structured snapshot of the current page in Oxi's built-in browser: URL, title, numbered interactive elements ([e1], [e2], ...) for browser_click/browser_type, visible text, and error count.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": CLICK,
            "description": "Click an element in Oxi's built-in browser using a ref from browser_snapshot (e.g. \"e3\"), a CSS selector, or viewport x/y coordinates.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ref": { "type": "string", "description": "Element ref from browser_snapshot, e.g. \"e3\"." },
                    "selector": { "type": "string", "description": "CSS selector if ref is not provided." },
                    "x": { "type": "number", "description": "Viewport X coordinate (pixels) if clicking by coordinates." },
                    "y": { "type": "number", "description": "Viewport Y coordinate (pixels) if clicking by coordinates." },
                    "button": { "type": "string", "enum": ["left", "right", "middle"], "description": "Mouse button (default: \"left\")." },
                    "double_click": { "type": "boolean", "description": "Double-click instead of single-click (default: false)." }
                }
            }
        }),
        json!({
            "name": TYPE,
            "description": "Type text into an input or focused element in Oxi's built-in browser. Optionally clears the existing value and/or presses Enter to submit.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Text to insert." },
                    "ref": { "type": "string", "description": "Element ref from browser_snapshot, e.g. \"e2\"." },
                    "selector": { "type": "string", "description": "CSS selector if ref is not provided." },
                    "clear": { "type": "boolean", "description": "Clear existing input content before typing (default: false)." },
                    "submit": { "type": "boolean", "description": "Press Enter after typing (default: false)." }
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": PRESS,
            "description": "Press a keyboard key in Oxi's built-in browser (e.g. Enter, Escape, Tab, Backspace, ArrowDown, PageDown, Space).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Key name such as Enter, Escape, Tab, Backspace, ArrowDown." }
                },
                "required": ["key"]
            }
        }),
        json!({
            "name": SCROLL,
            "description": "Scroll the current page in Oxi's built-in browser.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "direction": { "type": "string", "enum": ["down", "up", "left", "right", "top", "bottom"], "description": "Scroll direction (default: \"down\")." },
                    "amount": { "type": "number", "description": "Scroll distance in pixels for directional scroll (default: 500)." }
                }
            }
        }),
        json!({
            "name": EVAL,
            "description": "Evaluate a JavaScript expression in the active browser tab (supports Promises) and return the JSON-serialized result.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "expression": { "type": "string", "description": "JavaScript expression or IIFE to run in the page." }
                },
                "required": ["expression"]
            }
        }),
        json!({
            "name": SCREENSHOT,
            "description": "Take a PNG screenshot of the active tab in Oxi's built-in browser and save it to disk, returning the file path and dimensions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "full_page": { "type": "boolean", "description": "Capture the full scrollable page instead of just the viewport (default: false)." }
                }
            }
        }),
        json!({
            "name": TABS,
            "description": "Manage tabs in Oxi's built-in browser: list open tabs, open a new tab, switch active tab, or close a tab.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "open", "switch", "close"], "description": "Tab operation (default: \"list\")." },
                    "url": { "type": "string", "description": "URL for action=\"open\" (optional)." },
                    "tab_id": { "type": "string", "description": "Tab ID for action=\"switch\" or \"close\"." }
                }
            }
        }),
        json!({
            "name": CONSOLE,
            "description": "Read recent browser console logs (log, warn, error, uncaught exceptions) and failed network requests (HTTP 4xx/5xx or failed loads) from the active tab.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clear": { "type": "boolean", "description": "Clear the log buffer after reading (default: false)." }
                }
            }
        }),
        json!({
            "name": WAIT,
            "description": "Wait for a CSS selector or text to appear in the active tab, or wait briefly for async UI updates (max 30 seconds).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "description": "CSS selector to wait for." },
                    "text": { "type": "string", "description": "Visible text substring to wait for." },
                    "timeout_ms": { "type": "integer", "description": "Maximum wait time in milliseconds (default: 5000, max: 30000)." }
                }
            }
        }),
    ]
}

/// Tool schemas in OpenAI function-calling format for Oxi's built-in agent loop.
pub fn openai_tool_definitions() -> Vec<Value> {
    mcp_tool_definitions()
        .into_iter()
        .map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": tool["name"],
                    "description": tool["description"],
                    "parameters": tool["inputSchema"],
                }
            })
        })
        .collect()
}

/// Dispatch a browser tool call. When invoked from an external `oxi acp-todo-mcp` process with
/// a running Oxi GUI bridge, forwards over localhost HTTP so the GUI's live Browser panel updates;
/// otherwise executes directly in-process.
pub fn call(name: &str, args: &Value) -> Result<String, String> {
    if let Some(remote_result) = super::ipc::try_call_remote(name, args) {
        return remote_result;
    }
    call_local(name, args)
}

/// Execute a browser tool directly against this process's [`super::BrowserManager`].
pub(crate) fn call_local(name: &str, args: &Value) -> Result<String, String> {
    let mgr = super::BrowserManager::shared();
    mgr.load_settings_if_headless();
    let rt = crate::runtime::runtime()?;

    let activity_label = describe_activity(name, args);
    mgr.note_agent_activity(activity_label);

    rt.block_on(async move {
        match name {
            NAVIGATE => {
                let action = args["action"].as_str().unwrap_or("goto");
                match action {
                    "back" => mgr.history_step(-1).await,
                    "forward" => mgr.history_step(1).await,
                    "reload" => mgr.reload().await,
                    _ => {
                        let url = args["url"]
                            .as_str()
                            .ok_or_else(|| "missing required `url` argument".to_string())?;
                        mgr.navigate(url).await
                    }
                }
            }
            SNAPSHOT => mgr.snapshot().await,
            CLICK => {
                let element_ref = args["ref"].as_str();
                let selector = args["selector"].as_str();
                let coords = match (args["x"].as_f64(), args["y"].as_f64()) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                };
                let button = args["button"].as_str().unwrap_or("left");
                let double_click = args["double_click"].as_bool().unwrap_or(false);
                mgr.click(element_ref, selector, coords, button, double_click)
                    .await
            }
            TYPE => {
                let text = args["text"]
                    .as_str()
                    .ok_or_else(|| "missing required `text` argument".to_string())?;
                let element_ref = args["ref"].as_str();
                let selector = args["selector"].as_str();
                let clear = args["clear"].as_bool().unwrap_or(false);
                let submit = args["submit"].as_bool().unwrap_or(false);
                mgr.type_text(element_ref, selector, text, clear, submit)
                    .await
            }
            PRESS => {
                let key = args["key"]
                    .as_str()
                    .ok_or_else(|| "missing required `key` argument".to_string())?;
                mgr.press_key(key).await
            }
            SCROLL => {
                let direction = args["direction"].as_str().unwrap_or("down");
                let amount = args["amount"].as_f64().unwrap_or(500.0);
                mgr.scroll(direction, amount).await
            }
            EVAL => {
                let expr = args["expression"]
                    .as_str()
                    .ok_or_else(|| "missing required `expression` argument".to_string())?;
                mgr.eval_js(expr).await
            }
            SCREENSHOT => {
                let full_page = args["full_page"].as_bool().unwrap_or(false);
                mgr.screenshot(full_page).await
            }
            TABS => {
                let action = args["action"].as_str().unwrap_or("list");
                let url = args["url"].as_str();
                let tab_id = args["tab_id"].as_str();
                mgr.tabs_action(action, url, tab_id).await
            }
            CONSOLE => {
                let clear = args["clear"].as_bool().unwrap_or(false);
                mgr.console_logs(clear).await
            }
            WAIT => {
                let selector = args["selector"].as_str();
                let text = args["text"].as_str();
                let timeout_ms = args["timeout_ms"].as_u64().unwrap_or(5_000);
                mgr.wait_for(selector, text, timeout_ms).await
            }
            other => Err(format!("unknown browser tool `{other}`")),
        }
    })
}

fn describe_activity(name: &str, args: &Value) -> String {
    match name {
        NAVIGATE => match args["action"].as_str() {
            Some("back") => "Agent navigating back".to_string(),
            Some("forward") => "Agent navigating forward".to_string(),
            Some("reload") => "Agent reloading page".to_string(),
            _ => format!("Agent opening {}", args["url"].as_str().unwrap_or("page")),
        },
        SNAPSHOT => "Agent reading page snapshot".to_string(),
        CLICK => format!(
            "Agent clicking {}",
            args["ref"]
                .as_str()
                .or_else(|| args["selector"].as_str())
                .unwrap_or("page")
        ),
        TYPE => "Agent typing into page".to_string(),
        PRESS => format!("Agent pressing {}", args["key"].as_str().unwrap_or("key")),
        SCROLL => format!(
            "Agent scrolling {}",
            args["direction"].as_str().unwrap_or("down")
        ),
        EVAL => "Agent evaluating JavaScript".to_string(),
        SCREENSHOT => "Agent capturing screenshot".to_string(),
        TABS => "Agent managing tabs".to_string(),
        CONSOLE => "Agent inspecting console".to_string(),
        WAIT => "Agent waiting on page".to_string(),
        _ => "Agent controlling browser".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_definitions_match_names_and_schemas() {
        let mcp = mcp_tool_definitions();
        let openai = openai_tool_definitions();
        assert_eq!(mcp.len(), NAMES.len());
        assert_eq!(openai.len(), NAMES.len());
        for (i, name) in NAMES.iter().enumerate() {
            assert_eq!(mcp[i]["name"].as_str(), Some(*name));
            assert_eq!(openai[i]["function"]["name"].as_str(), Some(*name));
            assert_eq!(mcp[i]["inputSchema"]["type"].as_str(), Some("object"));
        }
    }
}
