//! Live search of the official MCP Registry, for connectors beyond the bundled list.
//!
//! Anyone can publish there (the registry only checks that the publisher owns the name's
//! namespace), so the Connectors page labels these results "Community" and shows the exact
//! command before anything runs.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::Server;

const SEARCH_URL: &str = "https://registry.modelcontextprotocol.io/v0/servers";
const PAGE_SIZE: &str = "60";
/// Results are reused for this long, so retyping a query does not hit the registry again.
const CACHE_FOR: Duration = Duration::from_secs(15 * 60);

/// Recent answers by query.
type Cache = HashMap<String, (Instant, Vec<Server>)>;

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn with_cache<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

/// Servers whose name or description matches `query`, newest version of each, skipping
/// deprecated ones and ones oxi cannot install. Blocks: call from a background thread.
pub fn search(query: &str) -> Result<Vec<Server>, String> {
    let query = query.trim().to_lowercase();
    if let Some(cached) = with_cache(|cache| {
        cache
            .get(&query)
            .filter(|(at, _)| at.elapsed() < CACHE_FOR)
            .map(|(_, servers)| servers.clone())
    }) {
        return Ok(cached);
    }
    let body = crate::runtime::block_on(fetch(query.clone()))??;
    let servers = parse(&body);
    with_cache(|cache| {
        cache.insert(query, (Instant::now(), servers.clone()));
    });
    Ok(servers)
}

async fn fetch(query: String) -> Result<Value, String> {
    let mut params = vec![("version", "latest"), ("limit", PAGE_SIZE)];
    if !query.is_empty() {
        params.push(("search", query.as_str()));
    }
    let response = crate::runtime::http_client()
        .get(SEARCH_URL)
        .query(&params)
        .header(reqwest::header::ACCEPT, "application/json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Could not reach the MCP Registry: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("The MCP Registry answered HTTP {status}."));
    }
    response
        .json()
        .await
        .map_err(|e| format!("Unexpected reply from the MCP Registry: {e}"))
}

/// The usable servers in one page of `GET /v0/servers`. A malformed entry is skipped, not
/// the whole page.
fn parse(body: &Value) -> Vec<Server> {
    let mut out: Vec<Server> = Vec::new();
    for entry in body["servers"].as_array().into_iter().flatten() {
        let official = &entry["_meta"]["io.modelcontextprotocol.registry/official"];
        if official["status"].as_str().is_some_and(|s| s != "active") {
            continue;
        }
        let Ok(server) = serde_json::from_value::<Server>(entry["server"].clone()) else {
            continue;
        };
        if server.name.is_empty()
            || server.install_options().is_empty()
            || out.iter().any(|s| s.name == server.name)
        {
            continue;
        }
        out.push(server);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_active_installable_servers_once() {
        let body = json!({
            "servers": [
                {
                    "server": {
                        "name": "com.example/mcp",
                        "remotes": [{ "type": "streamable-http", "url": "https://mcp.example.com/mcp" }]
                    },
                    "_meta": { "io.modelcontextprotocol.registry/official": { "status": "active" } }
                },
                {
                    "server": {
                        "name": "com.example/mcp",
                        "remotes": [{ "type": "streamable-http", "url": "https://mcp.example.com/mcp" }]
                    }
                },
                {
                    "server": {
                        "name": "com.old/mcp",
                        "remotes": [{ "type": "streamable-http", "url": "https://old.example.com/mcp" }]
                    },
                    "_meta": { "io.modelcontextprotocol.registry/official": { "status": "deprecated" } }
                },
                { "server": { "name": "com.sse/only", "remotes": [{ "type": "sse", "url": "https://x/sse" }] } },
                { "server": { "name": "com.nuget/pkg", "packages": [{ "registryType": "nuget", "identifier": "x" }] } },
                { "server": { "name": 42 } },
                {
                    "server": {
                        "name": "io.github.someone/tool",
                        "packages": [{
                            "registryType": "npm",
                            "identifier": "tool",
                            "version": "1.0.0",
                            "transport": { "type": "stdio" },
                            "environmentVariables": [{ "name": "PORT", "default": 8080 }]
                        }]
                    }
                }
            ]
        });
        let names: Vec<String> = parse(&body).into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["com.example/mcp", "io.github.someone/tool"]);
    }
}
