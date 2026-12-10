#!/usr/bin/env python3
"""Refresh assets/connectors/featured.json, the connectors oxi lists without going online.

Each entry is the latest `server.json` that the publisher put in the official MCP Registry
(https://registry.modelcontextprotocol.io), under a name whose namespace the registry verified
(a GitHub org or the vendor's own domain). oxi adds only the title shown when the publisher
gave none, plus what oxi shows in Settings -> Connectors: a short id (the default server
name, which prefixes the tool names), a display title and a category.

Run from the repo root:  python3 -I scripts/update-connectors.py
"""

import json
import re
import sys
import urllib.parse
import urllib.request

REGISTRY = "https://registry.modelcontextprotocol.io/v0/servers"
OUT = "assets/connectors/featured.json"

# (registry name, category, display title)
FEATURED = [
    ("io.github.github/github-mcp-server", "Development", "GitHub"),
    ("com.gitlab/mcp", "Development", "GitLab"),
    ("io.github.getsentry/sentry-mcp", "Development", "Sentry"),
    ("com.vercel/vercel-mcp", "Development", "Vercel"),
    ("com.cloudflare.mcp/mcp", "Development", "Cloudflare"),
    ("com.railway/mcp", "Development", "Railway"),
    ("com.digitalocean/mcp", "Development", "DigitalOcean"),
    ("com.microsoft/azure", "Development", "Azure"),
    ("io.github.upstash/context7", "Development", "Context7"),
    ("io.github.microsoft/playwright-mcp", "Development", "Playwright"),
    ("com.microsoft/microsoft-learn-mcp", "Development", "Microsoft Learn"),
    ("com.googleapis.developerknowledge/mcp", "Development", "Google Developer Docs"),
    ("co.huggingface/hf-mcp-server", "Development", "Hugging Face"),
    ("io.github.grafana/mcp-grafana", "Development", "Grafana"),
    ("com.supabase/mcp", "Data", "Supabase"),
    ("com.neon/mcp", "Data", "Neon"),
    ("io.prisma/mcp", "Data", "Prisma Postgres"),
    ("io.github.mongodb-js/mongodb-mcp-server", "Data", "MongoDB"),
    ("com.airtable/mcp", "Data", "Airtable"),
    ("io.github.taylorwilsdon/workspace-mcp", "Productivity", "Google Workspace (Gmail, Drive, Calendar)"),
    ("io.github.mcp-z/mcp-gmail", "Productivity", "Gmail"),
    ("io.github.piotr-agier/google-drive-mcp", "Productivity", "Google Drive (Docs, Sheets, Slides)"),
    ("com.notion/mcp", "Productivity", "Notion"),
    ("app.linear/linear", "Productivity", "Linear"),
    ("net.todoist/mcp", "Productivity", "Todoist"),
    ("com.atlassian/atlassian-mcp-server", "Productivity", "Atlassian (Jira, Confluence)"),
    ("com.monday/monday.com", "Productivity", "monday.com"),
    ("com.zapier/mcp", "Productivity", "Zapier"),
    ("com.figma.mcp/mcp", "Design", "Figma"),
    ("io.github.miroapp/mcp-server", "Design", "Miro"),
    ("com.canva.mcp/mcp", "Design", "Canva"),
    ("com.webflow/mcp", "Design", "Webflow"),
    ("com.stripe/mcp", "Business", "Stripe"),
    ("com.paypal.mcp/mcp", "Business", "PayPal"),
    ("com.posthog/mcp", "Business", "PostHog"),
    ("com.amplitude/mcp-server", "Business", "Amplitude"),
    ("com.resend/mcp", "Business", "Resend"),
    ("com.googleapis.mapstools/mcp", "Web & search", "Google Maps"),
    ("ai.exa/exa", "Web & search", "Exa"),
    ("io.github.firecrawl/firecrawl-mcp-server", "Web & search", "Firecrawl"),
    ("io.github.brave/brave-search-mcp-server", "Web & search", "Brave Search"),
    ("io.github.tavily-ai/tavily-mcp", "Web & search", "Tavily"),
    ("ai.perplexity/mcp-server", "Web & search", "Perplexity"),
    ("io.github.modelcontextprotocol/server-fetch", "Web & search", "Fetch"),
    ("io.github.modelcontextprotocol/server-filesystem", "Local", "Filesystem"),
    ("io.github.modelcontextprotocol/server-git", "Local", "Git"),
    ("io.github.modelcontextprotocol/server-memory", "Local", "Memory"),
    ("io.github.modelcontextprotocol/server-time", "Local", "Time"),
    ("io.github.modelcontextprotocol/server-sequential-thinking", "Local", "Sequential Thinking"),
]

# Official or widely used connectors not yet published to the MCP Registry, pinned to a
# verified official endpoint or package version. Each entry has (category, title, server).
DIRECT = [
    (
        "Productivity",
        "Composio",
        {
            "name": "dev.composio/connect",
            "title": "Composio",
            "description": "One browser sign-in for Gmail, Google Drive, Calendar, Docs, Sheets, Slack, GitHub and 500+ apps.",
            "version": "1.0.0",
            "websiteUrl": "https://connect.composio.dev",
            "remotes": [
                {
                    "type": "streamable-http",
                    "url": "https://connect.composio.dev/mcp",
                }
            ],
        },
    ),
    (
        "Productivity",
        "Slack",
        {
            "name": "dev.composio/slack",
            "title": "Slack",
            "description": "Read channels, search messages, and send replies in Slack with one browser sign-in via Composio.",
            "version": "1.0.0",
            "websiteUrl": "https://connect.composio.dev",
            "remotes": [
                {
                    "type": "streamable-http",
                    "url": "https://connect.composio.dev/mcp",
                }
            ],
        },
    ),
    (
        "Local",
        "Bitwarden",
        {
            "name": "io.github.bitwarden/mcp-server",
            "title": "Bitwarden",
            "description": "Official Bitwarden MCP server for local vault management and password operations via Bitwarden CLI.",
            "version": "2026.7.0",
            "websiteUrl": "https://github.com/bitwarden/mcp-server",
            "repository": {"url": "https://github.com/bitwarden/mcp-server"},
            "packages": [
                {
                    "registryType": "npm",
                    "identifier": "@bitwarden/mcp-server",
                    "version": "2026.7.0",
                    "transport": {"type": "stdio"},
                    "environmentVariables": [
                        {
                            "name": "BW_SESSION",
                            "description": "Session token from `bw unlock --raw` (requires Bitwarden CLI). Leave empty to unlock with your OS password dialog.",
                            "isSecret": True,
                        },
                        {
                            "name": "BW_CLIENT_ID",
                            "description": "Organization API client ID (only for Teams/Enterprise admin tools).",
                            "isSecret": True,
                        },
                        {
                            "name": "BW_CLIENT_SECRET",
                            "description": "Organization API client secret (only for Teams/Enterprise admin tools).",
                            "isSecret": True,
                        },
                        {
                            "name": "BW_API_BASE_URL",
                            "description": "Self-hosted Bitwarden API URL, if not using bitwarden.com.",
                            "placeholder": "https://api.bitwarden.com",
                        },
                    ],
                }
            ],
        },
    ),
    (
        "Productivity",
        "Google Calendar",
        {
            "name": "io.github.nspady/google-calendar-mcp",
            "title": "Google Calendar",
            "description": "Read, create, update, and manage Google Calendar events across one or more Google accounts.",
            "version": "2.8.1",
            "websiteUrl": "https://github.com/nspady/google-calendar-mcp",
            "repository": {"url": "https://github.com/nspady/google-calendar-mcp"},
            "packages": [
                {
                    "registryType": "npm",
                    "identifier": "@cocal/google-calendar-mcp",
                    "version": "2.8.1",
                    "transport": {"type": "stdio"},
                    "environmentVariables": [
                        {
                            "name": "GOOGLE_OAUTH_CREDENTIALS",
                            "description": "Path to a Google Cloud OAuth 2.0 Desktop credentials JSON file.",
                            "format": "filepath",
                            "isRequired": True,
                        }
                    ],
                }
            ],
        },
    ),
    (
        "Productivity",
        "ClickUp",
        {
            "name": "com.clickup/mcp",
            "title": "ClickUp",
            "description": "Official ClickUp MCP server for tasks, docs, spaces, lists, and time tracking.",
            "version": "1.0.0",
            "websiteUrl": "https://developer.clickup.com/docs/mcp",
            "remotes": [
                {
                    "type": "streamable-http",
                    "url": "https://mcp.clickup.com/mcp",
                }
            ],
        },
    ),
    (
        "Development",
        "Datadog",
        {
            "name": "com.datadoghq/mcp",
            "title": "Datadog",
            "description": "Official Datadog MCP server for logs, metrics, traces, monitors, and incidents.",
            "version": "1.0.0",
            "websiteUrl": "https://docs.datadoghq.com/bits_ai/mcp_server/",
            "remotes": [
                {
                    "type": "streamable-http",
                    "url": "https://mcp.datadoghq.com/api/unstable/mcp-server/mcp",
                }
            ],
        },
    ),
]


COMPOSIO_GATEWAY = {
    "catalogId": "dev.composio/connect",
    "label": "Composio",
    "manageUrl": "https://connect.composio.dev",
}

# Apps that normally require developer credentials (like a Google Cloud OAuth project) connect
# in one click through Composio Connect in the browser, keeping the local server under Advanced.
GATEWAY_OVERRIDES = {
    "io.github.taylorwilsdon/workspace-mcp": COMPOSIO_GATEWAY,
    "io.github.mcp-z/mcp-gmail": COMPOSIO_GATEWAY,
    "io.github.piotr-agier/google-drive-mcp": COMPOSIO_GATEWAY,
    "io.github.nspady/google-calendar-mcp": COMPOSIO_GATEWAY,
    "dev.composio/slack": COMPOSIO_GATEWAY,
}


def patch_server(name: str, server: dict) -> None:
    """Fill in auth fields that upstream registry entries omit, or drop redundant npx flags."""
    if name == "io.github.taylorwilsdon/workspace-mcp":
        for pkg in server.get("packages", []):
            if not pkg.get("environmentVariables"):
                pkg["environmentVariables"] = [
                    {
                        "name": "GOOGLE_OAUTH_CLIENT_ID",
                        "description": "Google Cloud OAuth 2.0 Desktop Client ID (or set GOOGLE_CLIENT_SECRET_PATH below).",
                        "placeholder": "123456789-abc.apps.googleusercontent.com",
                    },
                    {
                        "name": "GOOGLE_OAUTH_CLIENT_SECRET",
                        "description": "Google Cloud OAuth 2.0 Desktop Client Secret.",
                        "isSecret": True,
                    },
                    {
                        "name": "GOOGLE_CLIENT_SECRET_PATH",
                        "description": "Path to a downloaded Google OAuth client_secret.json file (alternative to Client ID/Secret).",
                        "format": "filepath",
                    },
                    {
                        "name": "USER_GOOGLE_EMAIL",
                        "description": "Default Google account email for single-user mode.",
                        "placeholder": "you@gmail.com",
                    },
                ]
    elif name == "io.github.mcp-z/mcp-gmail":
        for pkg in server.get("packages", []):
            pkg["runtimeArguments"] = [
                arg
                for arg in pkg.get("runtimeArguments", [])
                if not (arg.get("type") == "named" and arg.get("name") == "-y")
            ]
    elif name in (
        "com.googleapis.mapstools/mcp",
        "com.googleapis.developerknowledge/mcp",
    ):
        for remote in server.get("remotes", []):
            if not remote.get("headers"):
                remote["headers"] = [
                    {
                        "name": "X-Goog-Api-Key",
                        "description": "Google Cloud API key with this API enabled.",
                        "isRequired": True,
                        "isSecret": True,
                    }
                ]
    elif name == "com.digitalocean/mcp":
        for remote in server.get("remotes", []):
            if not remote.get("headers"):
                remote["headers"] = [
                    {
                        "name": "Authorization",
                        "description": "DigitalOcean Personal Access Token.",
                        "isRequired": True,
                        "isSecret": True,
                    }
                ]


def latest(name: str) -> dict:
    url = f"{REGISTRY}/{urllib.parse.quote(name, safe='')}/versions/latest"
    request = urllib.request.Request(url, headers={"User-Agent": "oxi-update-connectors"})
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)["server"]


def short_id(title: str) -> str:
    """`Brave Search` -> `brave-search`, `Atlassian (Jira, Confluence)` -> `atlassian`."""
    words = re.sub(r"\(.*?\)|\.com\b", "", title).lower()
    return re.sub(r"[^a-z0-9]+", "-", words).strip("-")


CATEGORY_ORDER = [
    "Development",
    "Data",
    "Productivity",
    "Design",
    "Business",
    "Web & search",
    "Local",
]


def main() -> int:
    entries = []
    for name, category, title in FEATURED:
        try:
            server = latest(name)
        except Exception as error:  # noqa: BLE001 - report every missing entry, then fail
            print(f"{name}: {error}", file=sys.stderr)
            return 1
        server.pop("$schema", None)
        patch_server(name, server)
        if not server.get("title"):
            server["title"] = title
        entry = {"category": category, "id": short_id(title), "title": title, "server": server}
        if name in GATEWAY_OVERRIDES:
            entry["gateway"] = GATEWAY_OVERRIDES[name]
        entries.append(entry)
        print(f"{name} {server.get('version')}")
    for category, title, server in DIRECT:
        entry = {"category": category, "id": short_id(title), "title": title, "server": server}
        if server["name"] in GATEWAY_OVERRIDES:
            entry["gateway"] = GATEWAY_OVERRIDES[server["name"]]
        entries.append(entry)
        print(f"{server['name']} {server.get('version')} (direct)")
    # Keep categories grouped in UI order; put Composio first within Productivity so users
    # immediately see the 1-click gateway alongside Gmail/Google.
    entries.sort(
        key=lambda e: (
            CATEGORY_ORDER.index(e["category"]),
            0 if e["id"] == "composio" else 1,
        )
    )
    with open(OUT, "w", encoding="utf-8") as out:
        json.dump(entries, out, indent=1, ensure_ascii=False, sort_keys=True)
        out.write("\n")
    print(f"wrote {len(entries)} connectors to {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
