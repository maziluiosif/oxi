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
    ("io.github.upstash/context7", "Development", "Context7"),
    ("io.github.microsoft/playwright-mcp", "Development", "Playwright"),
    ("com.microsoft/microsoft-learn-mcp", "Development", "Microsoft Learn"),
    ("co.huggingface/hf-mcp-server", "Development", "Hugging Face"),
    ("io.github.grafana/mcp-grafana", "Development", "Grafana"),
    ("com.supabase/mcp", "Data", "Supabase"),
    ("com.neon/mcp", "Data", "Neon"),
    ("io.prisma/mcp", "Data", "Prisma Postgres"),
    ("io.github.mongodb-js/mongodb-mcp-server", "Data", "MongoDB"),
    ("com.airtable/mcp", "Data", "Airtable"),
    ("com.notion/mcp", "Productivity", "Notion"),
    ("app.linear/linear", "Productivity", "Linear"),
    ("com.atlassian/atlassian-mcp-server", "Productivity", "Atlassian (Jira, Confluence)"),
    ("com.monday/monday.com", "Productivity", "monday.com"),
    ("com.zapier/mcp", "Productivity", "Zapier"),
    ("com.figma.mcp/mcp", "Design", "Figma"),
    ("com.canva.mcp/mcp", "Design", "Canva"),
    ("com.webflow/mcp", "Design", "Webflow"),
    ("com.stripe/mcp", "Business", "Stripe"),
    ("com.paypal.mcp/mcp", "Business", "PayPal"),
    ("com.posthog/mcp", "Business", "PostHog"),
    ("com.amplitude/mcp-server", "Business", "Amplitude"),
    ("com.resend/mcp", "Business", "Resend"),
    ("ai.exa/exa", "Web & search", "Exa"),
    ("io.github.firecrawl/firecrawl-mcp-server", "Web & search", "Firecrawl"),
    ("io.github.brave/brave-search-mcp-server", "Web & search", "Brave Search"),
    ("io.github.tavily-ai/tavily-mcp", "Web & search", "Tavily"),
    ("ai.perplexity/mcp-server", "Web & search", "Perplexity"),
    ("io.github.modelcontextprotocol/server-fetch", "Web & search", "Fetch"),
    ("io.github.modelcontextprotocol/server-filesystem", "Local", "Filesystem"),
    ("io.github.modelcontextprotocol/server-sequential-thinking", "Local", "Sequential Thinking"),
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


def main() -> int:
    entries = []
    for name, category, title in FEATURED:
        try:
            server = latest(name)
        except Exception as error:  # noqa: BLE001 - report every missing entry, then fail
            print(f"{name}: {error}", file=sys.stderr)
            return 1
        server.pop("$schema", None)
        if not server.get("title"):
            server["title"] = title
        entries.append({"category": category, "id": short_id(title), "title": title, "server": server})
        print(f"{name} {server.get('version')}")
    with open(OUT, "w", encoding="utf-8") as out:
        json.dump(entries, out, indent=1, ensure_ascii=False, sort_keys=True)
        out.write("\n")
    print(f"wrote {len(entries)} connectors to {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
