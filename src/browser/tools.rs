//! Agent browser tool definitions and execution shared by Oxi's built-in agent and `oxi_mcp`.

use std::sync::Arc;

use serde_json::{Value, json};

use super::BrowserManager;
use super::agent_pages::{self, Scope};
use super::chat_identity::ChatIdentity;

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

/// How the rule starts, in every version that sent one: imported chats are recognised by it.
pub(crate) const BROWSER_INTRO: &str = "Whenever a browser is needed, use oxi's integrated";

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
        "{BROWSER_INTRO} browser tabs via oxi's browser_* tools, including for localhost and web UI testing.{open} \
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
    if names.contains(&TABS) {
        guide.push_str(
            " Each chat has its own current page, the one it last opened or switched to, and every \
             browser tool acts on that. To work in a page the user has open, find it with \
             browser_tabs and switch to it. You can close only pages this chat opened.",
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
            "description": "Open a website in an integrated Oxi browser tab by default. Navigates this chat's current page to a URL (http://, https://, or about:blank), opening a new page if the chat has none; or goes back/forward or reloads. Returns the page title, URL, numbered interactive elements ([e1], [e2], ...), and visible text.",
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
            "description": "Capture a structured snapshot of this chat's current page in Oxi's built-in browser: URL, title, numbered interactive elements ([e1], [e2], ...) for browser_click/browser_type, visible text, and error count.",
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
            "description": "Evaluate a JavaScript expression in this chat's current page (supports Promises) and return the JSON-serialized result.",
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
            "description": "Take a PNG screenshot of this chat's current page in Oxi's built-in browser and save it to disk, returning the file path and dimensions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "full_page": { "type": "boolean", "description": "Capture the full scrollable page instead of just the viewport (default: false)." }
                }
            }
        }),
        json!({
            "name": TABS,
            "description": "Manage this worktree's tabs in Oxi's built-in browser. `list` shows them all, the user's included, with this chat's current page marked *. The other browser tools act on the current page: the one this chat last opened or switched to. `switch` makes any listed tab the current page, for example one the user asks you to look at. `open` opens a new one. `close` works only on tabs this chat opened.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "open", "switch", "close"], "description": "Tab operation (default: \"list\")." },
                    "url": { "type": "string", "description": "URL for action=\"open\" (optional)." },
                    "tab_id": { "type": "string", "description": "Tab ID from the list, for action=\"switch\" or \"close\" (close: the current page if omitted)." }
                }
            }
        }),
        json!({
            "name": CONSOLE,
            "description": "Read recent browser console logs (log, warn, error, uncaught exceptions) and failed network requests (HTTP 4xx/5xx or failed loads) from this chat's current page.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clear": { "type": "boolean", "description": "Clear the log buffer after reading (default: false)." }
                }
            }
        }),
        json!({
            "name": WAIT,
            "description": "Wait for a CSS selector or text to appear in this chat's current page, or wait briefly for async UI updates (max 30 seconds).",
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

/// Dispatch a browser tool call from `chat`. When invoked from an external `oxi acp-todo-mcp`
/// process with a running Oxi GUI bridge, forwards over localhost HTTP so the page opens in one of
/// its browser tabs; otherwise executes directly in-process.
pub fn call(chat: Option<&ChatIdentity>, name: &str, args: &Value) -> Result<String, String> {
    if let Some(remote_result) = super::ipc::try_call_remote(chat, name, args) {
        return remote_result;
    }
    call_local(chat, name, args)
}

/// Execute a browser tool directly against this process's [`BrowserManager`].
pub(crate) fn call_local(
    chat: Option<&ChatIdentity>,
    name: &str,
    args: &Value,
) -> Result<String, String> {
    let mgr = BrowserManager::shared();
    mgr.load_settings_if_headless();
    crate::runtime::runtime()?.block_on(run(&mgr, chat, name, args))
}

/// Run a tool for `chat`, on its current page.
pub(crate) async fn run(
    mgr: &Arc<BrowserManager>,
    chat: Option<&ChatIdentity>,
    name: &str,
    args: &Value,
) -> Result<String, String> {
    if !NAMES.contains(&name) {
        return Err(format!("unknown browser tool `{name}`"));
    }
    let scope = &mgr.agents.scope(mgr, chat).await?;
    if name == TABS {
        return tabs(mgr, scope, args).await;
    }
    let activity = describe_activity(name, args);
    if name == NAVIGATE && !matches!(args["action"].as_str(), Some("back" | "forward" | "reload")) {
        let url = args["url"]
            .as_str()
            .ok_or_else(|| "missing required `url` argument".to_string())?;
        return mgr.agents.navigate(mgr, scope, url, activity).await;
    }

    let page = &mgr.agents.require_current(mgr, scope)?;
    let working = mgr.agents.work_in(mgr, scope, page, activity.clone());
    match name {
        NAVIGATE => match args["action"].as_str() {
            Some("back") => mgr.history_step(page, -1).await,
            Some("forward") => mgr.history_step(page, 1).await,
            _ => mgr.reload(page).await,
        },
        SNAPSHOT => mgr.snapshot(page).await,
        CLICK => {
            let element_ref = args["ref"].as_str();
            let selector = args["selector"].as_str();
            let coords = match (args["x"].as_f64(), args["y"].as_f64()) {
                (Some(x), Some(y)) => Some((x, y)),
                _ => None,
            };
            let button = args["button"].as_str().unwrap_or("left");
            let double_click = args["double_click"].as_bool().unwrap_or(false);
            let clicked = mgr
                .click(page, element_ref, selector, coords, button, double_click)
                .await?;
            // The click opened a page that later calls will act on, so show that one too.
            match mgr.agents.current(mgr, scope) {
                Some(popup) if popup != *page => {
                    drop(working);
                    let _working = mgr.agents.work_in(mgr, scope, &popup, activity);
                    let _ = mgr.wait_loaded(&popup).await;
                    let snap = mgr.snapshot(&popup).await?;
                    Ok(format!("{clicked}\n\nNow on tab {popup}\n\n{snap}"))
                }
                _ => Ok(clicked),
            }
        }
        TYPE => {
            let text = args["text"]
                .as_str()
                .ok_or_else(|| "missing required `text` argument".to_string())?;
            let element_ref = args["ref"].as_str();
            let selector = args["selector"].as_str();
            let clear = args["clear"].as_bool().unwrap_or(false);
            let submit = args["submit"].as_bool().unwrap_or(false);
            mgr.type_text(page, element_ref, selector, text, clear, submit)
                .await
        }
        PRESS => {
            let key = args["key"]
                .as_str()
                .ok_or_else(|| "missing required `key` argument".to_string())?;
            mgr.press_key(page, key).await
        }
        SCROLL => {
            let direction = args["direction"].as_str().unwrap_or("down");
            let amount = args["amount"].as_f64().unwrap_or(500.0);
            mgr.scroll(page, direction, amount).await
        }
        EVAL => {
            let expr = args["expression"]
                .as_str()
                .ok_or_else(|| "missing required `expression` argument".to_string())?;
            mgr.eval_js(page, expr).await
        }
        SCREENSHOT => {
            let full_page = args["full_page"].as_bool().unwrap_or(false);
            mgr.screenshot(page, full_page).await
        }
        CONSOLE => {
            let clear = args["clear"].as_bool().unwrap_or(false);
            mgr.console_logs(page, clear).await
        }
        WAIT => {
            let selector = args["selector"].as_str();
            let text = args["text"].as_str();
            let timeout_ms = args["timeout_ms"].as_u64().unwrap_or(5_000);
            mgr.wait_for(page, selector, text, timeout_ms).await
        }
        other => Err(format!("unknown browser tool `{other}`")),
    }
}

async fn tabs(mgr: &Arc<BrowserManager>, scope: &Scope, args: &Value) -> Result<String, String> {
    let agents = &mgr.agents;
    let activity = describe_activity(TABS, args);
    let named = args["tab_id"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    match args["action"].as_str().unwrap_or("list") {
        "open" | "new" => {
            let page = agents.open(mgr, scope, args["url"].as_str()).await?;
            let _working = agents.work_in(mgr, scope, &page, activity);
            // A page that fails to load is still open, and its snapshot says what happened.
            let _ = mgr.wait_loaded(&page).await;
            let url = mgr.page_snapshot(&page).map(|p| p.url).unwrap_or_default();
            Ok(format!("Opened tab {page} ({url})"))
        }
        "switch" | "activate" => {
            let id = named.ok_or_else(|| "missing `tab_id` for switch action".to_string())?;
            let page = agents.switch(mgr, scope, id).await?;
            let _working = agents.work_in(mgr, scope, &page, activity);
            let _ = mgr.wait_loaded(&page).await;
            let snap = mgr.snapshot(&page).await.unwrap_or_default();
            Ok(format!("Switched to tab {page}\n\n{snap}")
                .trim_end()
                .to_string())
        }
        "close" => {
            let page = agents.close(mgr, scope, named).await?;
            Ok(format!("Closed tab {page}"))
        }
        _ => {
            let pages = agents.list(mgr, scope);
            if pages.is_empty() {
                return Ok("No open tabs.".to_string());
            }
            Ok(agent_pages::describe(&pages))
        }
    }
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

    use std::path::Path;

    use crate::browser::PageId;
    use crate::browser::fake_chromium::FakeChromium;

    const FIRST: &str = "http://localhost:3000/first";
    const SECOND: &str = "http://localhost:3000/second";

    fn chat(name: &str) -> ChatIdentity {
        ChatIdentity::new(name, Path::new("/work"))
    }

    /// The page the listing for `who` marks as current.
    async fn current(mgr: &Arc<BrowserManager>, who: &ChatIdentity) -> Option<PageId> {
        let scope = mgr.agents.scope(mgr, Some(who)).await.unwrap();
        mgr.agents.current(mgr, &scope)
    }

    #[tokio::test]
    async fn tools_act_on_the_page_the_chat_last_opened_or_switched_to() {
        let (_fake, mgr) = FakeChromium::start().await;
        let me = chat("a");
        let call = async |name: &str, args: Value| run(&mgr, Some(&me), name, &args).await;

        assert_eq!(call(TABS, json!({})).await.unwrap(), "No open tabs.");
        let snap = call(NAVIGATE, json!({"url": FIRST})).await.unwrap();
        assert!(snap.contains(FIRST), "{snap}");
        let a = current(&mgr, &me).await.unwrap();
        let opened = call(TABS, json!({"action": "open", "url": SECOND})).await;
        let b = current(&mgr, &me).await.unwrap();
        assert_eq!(opened.unwrap(), format!("Opened tab {b} ({SECOND})"));
        assert!(call(SNAPSHOT, json!({})).await.unwrap().contains(SECOND));

        let switch = json!({"action": "switch", "tab_id": a.to_string()});
        assert!(call(TABS, switch.clone()).await.unwrap().contains(FIRST));
        assert!(call(SNAPSHOT, json!({})).await.unwrap().contains(FIRST));
        let mark = "opened by this chat";
        assert_eq!(
            call(TABS, json!({"action": "list"})).await.unwrap(),
            format!(
                "* [1] Title of {FIRST} — {FIRST} (id: {a}, {mark})\n  [2] Title of {SECOND} — {SECOND} (id: {b}, {mark})"
            )
        );

        // Closing it leaves the chat without one, though it has another page open.
        call(TABS, json!({"action": "close"})).await.unwrap();
        let error = call(SNAPSHOT, json!({})).await.unwrap_err();
        assert!(
            error.contains(SECOND) && error.contains("switch"),
            "{error}"
        );
        assert!(call(TABS, switch).await.is_err());
        call(NAVIGATE, json!({"url": FIRST})).await.unwrap();
        assert_eq!(mgr.pages().len(), 2);
        assert_ne!(current(&mgr, &me).await, Some(b));
    }

    #[tokio::test]
    async fn every_other_tool_needs_a_current_page() {
        let (_fake, mgr) = FakeChromium::start().await;
        let me = chat("a");
        for (name, args) in [
            (NAVIGATE, json!({"action": "reload"})),
            (NAVIGATE, json!({"action": "back"})),
            (SNAPSHOT, json!({})),
            (CLICK, json!({"ref": "e1"})),
            (TYPE, json!({"text": "a"})),
            (PRESS, json!({"key": "Enter"})),
            (SCROLL, json!({})),
            (EVAL, json!({"expression": "1"})),
            (SCREENSHOT, json!({})),
            (CONSOLE, json!({})),
            (WAIT, json!({})),
            (TABS, json!({"action": "close"})),
        ] {
            let error = run(&mgr, Some(&me), name, &args).await.unwrap_err();
            assert!(error.contains(NAVIGATE), "{name}: {error}");
        }
        assert!(mgr.pages().is_empty());
    }

    #[tokio::test]
    async fn a_screenshot_is_saved_and_the_agent_told_its_size_and_path() {
        let (fake, mgr) = FakeChromium::start().await;
        let me = chat("a");
        run(&mgr, Some(&me), NAVIGATE, &json!({"url": FIRST}))
            .await
            .unwrap();
        for (args, kind) in [
            (json!({}), "viewport"),
            (json!({"full_page": true}), "full-page"),
        ] {
            let told = run(&mgr, Some(&me), SCREENSHOT, &args).await.unwrap();
            let path = told
                .strip_prefix(&format!("Saved {kind} screenshot (3x2) to: "))
                .unwrap_or_else(|| panic!("{told}"));
            assert!(Path::new(path).starts_with(BrowserManager::screenshots_dir()));
            assert_eq!(std::fs::read(path).unwrap(), *fake.screenshot);
        }
    }

    #[tokio::test]
    async fn screenshots_taken_at_once_get_a_file_each() {
        let (_fake, mgr) = FakeChromium::start().await;
        let mut shots = Vec::new();
        for _ in 0..12 {
            let page = mgr.open_page(Some(FIRST)).await.unwrap();
            let mgr = Arc::clone(&mgr);
            shots.push(tokio::spawn(
                async move { mgr.screenshot(&page, false).await },
            ));
        }
        let mut files = std::collections::HashSet::new();
        for shot in shots {
            files.insert(shot.await.unwrap().unwrap());
        }
        assert_eq!(files.len(), 12);
    }

    #[tokio::test]
    async fn chats_that_navigate_at_once_stay_apart() {
        let (_fake, mgr) = FakeChromium::start().await;
        let (one, two) = (chat("one"), chat("two"));
        let to = |url: &str| json!({"url": url});
        let (first, second) = (to(FIRST), to(SECOND));
        for _ in 0..2 {
            let (a, b) = tokio::join!(
                run(&mgr, Some(&one), NAVIGATE, &first),
                run(&mgr, Some(&two), NAVIGATE, &second),
            );
            assert!(a.unwrap().contains(FIRST));
            assert!(b.unwrap().contains(SECOND));
        }
        assert_eq!(mgr.pages().len(), 2);

        // Each may look at the other's page, but not close it.
        let theirs = current(&mgr, &two).await.unwrap().to_string();
        let close = json!({"action": "close", "tab_id": theirs});
        let error = run(&mgr, Some(&one), TABS, &close).await.unwrap_err();
        assert!(error.contains("not opened by this chat"), "{error}");
        let switch = json!({"action": "switch", "tab_id": theirs});
        run(&mgr, Some(&one), TABS, &switch).await.unwrap();
        let close = json!({"action": "close"});
        assert!(run(&mgr, Some(&one), TABS, &close).await.is_err());
        assert_eq!(mgr.pages().len(), 2);
        run(&mgr, Some(&two), TABS, &close).await.unwrap();
    }

    #[tokio::test]
    async fn a_chat_reaches_no_page_of_another_worktree() {
        let (_fake, mgr) = FakeChromium::start().await;
        let here = chat("a");
        let there = ChatIdentity::new("b", Path::new("/elsewhere"));
        let args = json!({"url": FIRST});
        run(&mgr, Some(&here), NAVIGATE, &args).await.unwrap();
        let page = current(&mgr, &here).await.unwrap().to_string();
        let list = run(&mgr, Some(&there), TABS, &json!({})).await;
        assert_eq!(list.unwrap(), "No open tabs.");
        for action in ["switch", "close"] {
            let args = json!({"action": action, "tab_id": page});
            let error = run(&mgr, Some(&there), TABS, &args).await.unwrap_err();
            assert!(error.contains("not found"), "{error}");
        }
    }

    async fn popup_of(mgr: &Arc<BrowserManager>, page: &PageId) -> PageId {
        loop {
            let pages = mgr.pages();
            if let Some(popup) = pages.iter().find(|p| p.opener.as_ref() == Some(page)) {
                return popup.id.clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_popup_from_the_driven_page_takes_over_until_it_closes() {
        let (fake, mgr) = FakeChromium::start().await;
        let (me, other) = (chat("a"), chat("b"));
        run(&mgr, Some(&me), NAVIGATE, &json!({"url": FIRST}))
            .await
            .unwrap();
        run(&mgr, Some(&other), NAVIGATE, &json!({"url": SECOND}))
            .await
            .unwrap();
        let page = current(&mgr, &me).await.unwrap();
        let others = current(&mgr, &other).await;

        fake.open_popup(&fake.showing(FIRST));
        let popup = popup_of(&mgr, &page).await;
        assert_eq!(current(&mgr, &me).await, Some(popup.clone()));
        assert_eq!(current(&mgr, &other).await, others);
        // Switching back sticks, though the popup is still open.
        let to = |id: &PageId| json!({"action": "switch", "tab_id": id.to_string()});
        run(&mgr, Some(&me), TABS, &to(&page)).await.unwrap();
        assert_eq!(current(&mgr, &me).await, Some(page.clone()));
        // It belongs to the chat, which can close it.
        let close = json!({"action": "close", "tab_id": popup.to_string()});
        run(&mgr, Some(&me), TABS, &close).await.unwrap();

        fake.open_popup(&fake.showing(FIRST));
        let popup = popup_of(&mgr, &page).await;
        assert_eq!(current(&mgr, &me).await, Some(popup.clone()));
        mgr.close_page(&popup).await.unwrap();
        assert_eq!(current(&mgr, &me).await, Some(page));
    }

    #[tokio::test]
    async fn calls_that_find_no_page_share_the_one_they_open() {
        let (_fake, mgr) = FakeChromium::start().await;
        let me = chat("a");
        let args = json!({"url": FIRST});
        let (one, two) = tokio::join!(
            run(&mgr, Some(&me), NAVIGATE, &args),
            run(&mgr, Some(&me), NAVIGATE, &args),
        );
        assert!(one.is_ok() && two.is_ok());
        assert_eq!(mgr.pages().len(), 1);
    }

    #[tokio::test]
    async fn a_page_whose_tab_the_user_closed_is_out_of_reach_before_it_ends() {
        use crate::browser::agent_pages::{AppTab, AppView};
        let (_fake, mgr) = FakeChromium::start().await;
        let me = chat("a");
        run(&mgr, Some(&me), NAVIGATE, &json!({"url": FIRST}))
            .await
            .unwrap();
        let scope = mgr.agents.scope(&mgr, Some(&me)).await.unwrap();
        let page = mgr.agents.current(&mgr, &scope).unwrap();
        let tab = AppTab {
            worktree: me.worktree.clone(),
            name: "tab-1".into(),
            page: Some(page.clone()),
            url: FIRST.into(),
            title: String::new(),
            error: None,
        };
        let shows = |tabs| AppView { active: None, tabs };
        mgr.agents.follow_app(&mgr, shows(vec![tab]), |_| None);
        assert_eq!(mgr.agents.current(&mgr, &scope), Some(page));
        mgr.agents.follow_app(&mgr, shows(Vec::new()), |_| None);
        assert_eq!(mgr.agents.current(&mgr, &scope), None);
        assert_eq!(mgr.pages().len(), 1);
    }

    #[tokio::test]
    async fn the_marker_leaves_a_page_with_the_agent() {
        let (_fake, mgr) = FakeChromium::start().await;
        let me = chat("a");
        let open = |url: &str| json!({"action": "open", "url": url});
        run(&mgr, Some(&me), TABS, &open(FIRST)).await.unwrap();
        run(&mgr, Some(&me), TABS, &open(SECOND)).await.unwrap();
        let active: Vec<bool> = mgr.pages().iter().map(|p| p.agent_active).collect();
        assert_eq!(active, [false, true]);
    }
}
