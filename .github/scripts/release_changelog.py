#!/usr/bin/env python3
"""Generate a changelog section and bump the version using an LLM on OpenRouter.

Run from the repo root in CI. Reads commits since the last `v*` tag, asks an
OpenRouter model (Haiku by default) to categorise them in Keep a Changelog
style and recommend a semver bump, then rewrites `CHANGELOG.md`, `Cargo.toml`
and `Cargo.lock`.

Outputs (written to $GITHUB_OUTPUT):
  released = "true" | "false"   whether there was anything to release
  version  = "X.Y.Z"            the new version (only when released)

Side effects when released:
  - CHANGELOG.md updated (new section inserted under [Unreleased])
  - Cargo.toml / Cargo.lock version bumped
  - release_notes.md written (user-facing body for the GitHub release)
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import textwrap
import urllib.request
import urllib.error
from datetime import date
from pathlib import Path

REPO = "maziluiosif/oxi"
MODEL = os.environ.get("OPENROUTER_MODEL", "anthropic/claude-haiku-4.5")
API_URL = "https://openrouter.ai/api/v1/chat/completions"
CATEGORIES = ["Added", "Changed", "Deprecated", "Removed", "Fixed", "Security"]


def run(*args: str) -> str:
    return subprocess.run(args, capture_output=True, text=True, check=True).stdout.strip()


def set_output(name: str, value: str) -> None:
    path = os.environ.get("GITHUB_OUTPUT")
    if path:
        with open(path, "a", encoding="utf-8") as fh:
            fh.write(f"{name}={value}\n")
    print(f"::notice::{name}={value}")


def current_version() -> str:
    text = Path("Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'(?m)^\s*version\s*=\s*"([^"]+)"', text)
    if not m:
        sys.exit("could not find version in Cargo.toml")
    return m.group(1)


def last_tag() -> str | None:
    try:
        return run("git", "describe", "--tags", "--abbrev=0", "--match", "v*")
    except subprocess.CalledProcessError:
        return None


def collect_commits(tag: str | None) -> tuple[str, list[str]]:
    rng = f"{tag}..HEAD" if tag else "HEAD"
    # Separate records before formatting: a body may itself contain a list of
    # bullets or wrapped lines. Keep it for the model and release trailers,
    # but only subjects should ever become deterministic release notes.
    raw = run("git", "log", rng, "--no-merges", "--pretty=format:%s%x00%b%x00")
    fields = raw.split("\0")
    log = "\n".join(
        f"- {subject.strip()}\n{textwrap.indent(body.rstrip(), '    ')}"
        for subject, body in zip(fields[::2], fields[1::2])
    )
    files = run("git", "diff", "--name-only", f"{tag}..HEAD") if tag else run(
        "git", "ls-files"
    )
    file_list = [f for f in files.splitlines() if f][:60]
    return log.strip(), file_list


def requested_version(prev: str, commits: str) -> str | None:
    """An explicit release version, if one was asked for.

    `RELEASE_VERSION` (the release workflow's manual `version` input) wins; otherwise the
    last `Release-As: X.Y.Z` trailer among the commits since the previous tag. Either must
    be newer than `prev`, so a stale trailer can never move the version backwards.
    """
    wanted = os.environ.get("RELEASE_VERSION", "").strip().lstrip("v")
    if not wanted:
        found = re.findall(r"(?mi)^\s*Release-As:\s*v?(\d+\.\d+\.\d+)\s*$", commits)
        wanted = found[0] if found else ""
    if not wanted:
        return None
    if not re.fullmatch(r"\d+\.\d+\.\d+", wanted):
        sys.exit(f"requested release version {wanted!r} is not X.Y.Z")
    as_tuple = lambda v: tuple(int(x) for x in v.split("."))
    if as_tuple(wanted) <= as_tuple(prev):
        sys.exit(f"requested release version {wanted} is not newer than {prev}")
    return wanted


def bump_version(version: str, bump: str) -> str:
    major, minor, patch = (int(x) for x in version.split("."))
    if bump == "major":
        return f"{major + 1}.0.0"
    if bump == "minor":
        return f"{major}.{minor + 1}.0"
    return f"{major}.{minor}.{patch + 1}"


def call_llm(commits: str, files: list[str]) -> dict:
    api_key = os.environ.get("OPENROUTER_API_KEY")
    if not api_key:
        raise RuntimeError("OPENROUTER_API_KEY is not set")

    system = (
        "You write release notes for 'oxi', an open-source desktop coding agent "
        "that runs local or hosted models and has a built-in editor, Git panel "
        "and terminal. You receive the raw git commits merged since the last "
        "release. The notes are read by people who use the app, not by its "
        "developers. Group the changes into Keep a Changelog categories, write "
        "a short highlight, and recommend a Semantic Versioning bump.\n\n"
        "Rules:\n"
        "- bump = 'major' if there is any breaking/removed public behaviour, "
        "'minor' if there are new features, otherwise 'patch'.\n"
        "- Only include changes a user would notice. Drop CI, tests, refactors, "
        "formatting, dependency bumps and docs unless they change what users "
        "see or do. Merge duplicate or related commits into one bullet.\n"
        "- Describe what the user can now do or what got better, in plain "
        "words, not how it was implemented. No internal names (threads, "
        "workers, pathspecs, structs, function names). Bad: 'Git diffs run on "
        "a dedicated worker thread'. Good: 'Diffs open without freezing the "
        "app on large repositories'.\n"
        "- Start each bullet with the area in bold when it helps, e.g. "
        "'**Git:** Compare any two branches side by side'. One sentence each.\n"
        "- highlight: one or two friendly sentences, under 40 words, saying "
        "what this release is about. No hype words like 'exciting' or "
        "'powerful'.\n"
        "- Do NOT invent changes.\n"
        "- Use only these categories: Added, Changed, Deprecated, Removed, "
        "Fixed, Security. Omit empty ones.\n"
        "- Mark breaking changes by ending the bullet with ' **(breaking)**'.\n\n"
        "Respond with ONLY a JSON object of the form:\n"
        '{"bump":"patch","highlight":"...","sections":{"Added":["..."],"Fixed":["..."]}}'
    )
    user = f"Changed files:\n{chr(10).join(files)}\n\nCommits:\n{commits}"

    payload = {
        "model": MODEL,
        "temperature": 0.2,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
    }
    req = urllib.request.Request(
        API_URL,
        data=json.dumps(payload).encode("utf-8"),
        headers={
            "Authorization": f"Bearer {api_key}",
            "Content-Type": "application/json",
            "HTTP-Referer": f"https://github.com/{REPO}",
            "X-Title": "oxi release changelog",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=120) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", "replace")
        raise RuntimeError(f"OpenRouter HTTP {exc.code}: {body}") from exc
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as exc:
        raise RuntimeError(f"OpenRouter request failed: {exc}") from exc

    try:
        content = data["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError) as exc:
        raise RuntimeError("OpenRouter returned an unexpected response shape") from exc
    return parse_llm_json(content)


def parse_llm_json(content: str) -> dict:
    content = content.strip()
    # Strip ```json fences if present, then grab the outermost JSON object.
    content = re.sub(r"^```(?:json)?|```$", "", content, flags=re.MULTILINE).strip()
    start, end = content.find("{"), content.rfind("}")
    if start == -1 or end == -1:
        raise ValueError(f"LLM did not return JSON:\n{content}")
    raw = content[start : end + 1]
    try:
        obj = json.loads(raw)
    except json.JSONDecodeError:
        # Models sometimes emit a bare backslash (e.g. from a code snippet like
        # `.unwrap()` or a Windows path) that isn't a valid JSON escape. Escape
        # any backslash not already part of one before giving up.
        fixed = re.sub(r'\\(?!["\\/bfnrt]|u[0-9a-fA-F]{4})', r"\\\\", raw)
        obj = json.loads(fixed)
    bump = obj.get("bump", "patch")
    if bump not in ("major", "minor", "patch"):
        bump = "patch"
    sections = {
        cat: [str(x).strip() for x in obj.get("sections", {}).get(cat, []) if str(x).strip()]
        for cat in CATEGORIES
    }
    sections = {k: v for k, v in sections.items() if v}
    highlight = str(obj.get("highlight", "")).strip()
    return {"bump": bump, "highlight": highlight, "sections": sections}


def fallback_notes(commits: str) -> dict:
    """Build deterministic release notes when the optional LLM is unavailable.

    Conventional-commit prefixes select a category and semver bump. Unknown but
    non-maintenance commits are retained under Changed, so a merge to master still
    produces a release instead of being blocked by an external API outage.
    """
    sections: dict[str, list[str]] = {}
    bump = "patch"
    breaking = "BREAKING CHANGE" in commits

    for raw in commits.splitlines():
        if not raw.startswith("- "):
            continue
        subject = raw[2:].strip()
        if not subject:
            continue
        match = re.match(r"([a-zA-Z]+)(?:\([^)]*\))?(!)?:\s*(.+)", subject)
        if match:
            kind, bang, text = match.groups()
            kind = kind.lower()
            breaking = breaking or bool(bang)
        else:
            kind, text = "changed", subject

        if kind in {"chore", "ci", "test", "docs", "style"}:
            continue
        if kind == "feat":
            category = "Added"
            if bump == "patch":
                bump = "minor"
        elif kind == "fix":
            category = "Fixed"
        elif kind in {"security", "sec"}:
            category = "Security"
        elif kind in {"remove", "removed"}:
            category = "Removed"
            breaking = True
        elif kind in {"deprecate", "deprecated"}:
            category = "Deprecated"
        else:
            category = "Changed"

        text = text.strip().rstrip(".")
        text = text[:1].upper() + text[1:]
        if text and text not in sections.setdefault(category, []):
            sections[category].append(text)

    if breaking:
        bump = "major"
    if not sections:
        sections = {"Changed": ["Internal maintenance and dependency updates"]}
    return {"bump": bump, "highlight": "", "sections": sections}


def render_section(version: str, sections: dict) -> str:
    lines = [f"## [{version}] - {date.today().isoformat()}", ""]
    for cat in CATEGORIES:
        if cat in sections:
            lines.append(f"### {cat}")
            lines.extend(f"- {item}" for item in sections[cat])
            lines.append("")
    return "\n".join(lines).rstrip() + "\n"


# Friendlier headings for the GitHub release page; CHANGELOG.md keeps Keep a Changelog names.
RELEASE_HEADINGS = {
    "Added": "✨ New",
    "Changed": "⚡ Improved",
    "Deprecated": "⚠️ Deprecated",
    "Removed": "🧹 Removed",
    "Fixed": "🐛 Fixed",
    "Security": "🔒 Security",
}


def render_release_notes(result: dict) -> str:
    """Body of the GitHub release (and the release pull request preview)."""
    site = "https://maziluiosif.github.io/oxi"
    lines: list[str] = []
    if result.get("highlight"):
        lines += [result["highlight"], ""]
    for cat in CATEGORIES:
        if cat in result["sections"]:
            lines.append(f"### {RELEASE_HEADINGS[cat]}")
            lines.extend(f"- {item}" for item in result["sections"][cat])
            lines.append("")
    lines += [
        "### Install or update",
        "",
        "macOS (Apple Silicon) and Linux (x86_64):",
        "",
        "```sh",
        f"curl -fsSL {site}/install.sh | sh",
        "```",
        "",
        "Windows (x86_64), in PowerShell:",
        "",
        "```powershell",
        f"irm {site}/install.ps1 | iex",
        "```",
        "",
        "Or download an archive below. Full history in "
        f"[CHANGELOG.md](https://github.com/{REPO}/blob/master/CHANGELOG.md).",
    ]
    return "\n".join(lines).rstrip() + "\n"


def update_changelog(version: str, prev: str | None, section: str) -> str:
    text = Path("CHANGELOG.md").read_text(encoding="utf-8")

    # Insert the new section directly after the "## [Unreleased]" heading.
    marker = "## [Unreleased]"
    idx = text.find(marker)
    if idx == -1:
        sys.exit("CHANGELOG.md is missing the '## [Unreleased]' heading")
    insert_at = text.find("\n", idx) + 1
    text = text[:insert_at] + "\n" + section + "\n" + text[insert_at:]

    # Maintain the reference links at the bottom of the file.
    base = f"https://github.com/{REPO}"
    text = re.sub(
        r"(?m)^\[Unreleased\]:.*$",
        f"[Unreleased]: {base}/compare/v{version}...HEAD",
        text,
    )
    if prev:
        new_link = f"[{version}]: {base}/compare/v{prev}...v{version}"
    else:
        new_link = f"[{version}]: {base}/releases/tag/v{version}"
    text = re.sub(
        r"(?m)^(\[Unreleased\]:.*)$",
        lambda m: m.group(1) + "\n" + new_link,
        text,
        count=1,
    )

    Path("CHANGELOG.md").write_text(text, encoding="utf-8")
    return section


def update_cargo(prev: str, version: str) -> None:
    toml_path = Path("Cargo.toml")
    toml = toml_path.read_text(encoding="utf-8")
    toml, toml_count = re.subn(
        r'(?m)^(\s*version\s*=\s*)"%s"' % re.escape(prev),
        r'\g<1>"%s"' % version,
        toml,
        count=1,
    )
    if toml_count != 1:
        raise RuntimeError(f"could not bump Cargo.toml from {prev} to {version}")

    lock_path = Path("Cargo.lock")
    lock = lock_path.read_text(encoding="utf-8")
    lock, lock_count = re.subn(
        r'(name = "oxi"\nversion = )"%s"' % re.escape(prev),
        r'\g<1>"%s"' % version,
        lock,
        count=1,
    )
    if lock_count != 1:
        raise RuntimeError(f"could not bump oxi in Cargo.lock from {prev} to {version}")

    toml_path.write_text(toml, encoding="utf-8")
    lock_path.write_text(lock, encoding="utf-8")


def main() -> None:
    prev = current_version()
    tag = last_tag()
    commits, files = collect_commits(tag)

    if not commits or not files:
        # A release sync can add merge/history commits while leaving the tagged
        # tree unchanged. Do not manufacture another release for that metadata-only
        # reconciliation; a real release must change at least one tracked file.
        print("No file changes since last release; nothing to do.")
        set_output("released", "false")
        return

    try:
        result = call_llm(commits, files)
        if not result["sections"]:
            raise ValueError("LLM returned no user-facing sections")
    except (RuntimeError, ValueError, KeyError, json.JSONDecodeError) as exc:
        print(f"::warning::LLM changelog generation failed; using deterministic fallback: {exc}")
        result = fallback_notes(commits)

    version = requested_version(prev, commits) or bump_version(prev, result["bump"])
    section = render_section(version, result["sections"])
    update_changelog(version, tag.lstrip("v") if tag else None, section)
    update_cargo(prev, version)
    Path("release_notes.md").write_text(render_release_notes(result), encoding="utf-8")

    print(f"Released v{version} (bump={result['bump']}, from v{prev})")
    set_output("released", "true")
    set_output("version", version)


if __name__ == "__main__":
    main()
