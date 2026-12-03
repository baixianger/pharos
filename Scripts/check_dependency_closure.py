#!/usr/bin/env python3
"""Reject server/provider dependencies from explicitly constrained Cargo trees.

Client-local SQLite is allowed; its data-purpose boundary is defined in
docs/architecture/runtime-layout.md, not inferred from database crate names.
"""
import argparse
import re
import sys

FORBIDDEN = {
    "tenant": ("rig-", "pharos-session", "pharos-codex-adapter", "pharos-adapter-", "pharos-agent-", "async-openai", "anthropic", "openai"),
    "client": ("rig-", "pharos-chat", "pharos-server", "pharos-session", "pharos-http", "pharos-daemon", "pharos-mesh", "pharos-codex-adapter", "pharos-adapter-", "pharos-agent-", "async-openai", "anthropic", "openai"),
}


def violations(profile, tree):
    found = set()
    names = set()
    for line in tree.splitlines():
        match = re.match(r"^([A-Za-z0-9_-]+) v\S+", line)
        if not match:
            raise ValueError(f"unexpected cargo tree line: {line!r}")
        name = match.group(1)
        names.add(name)
        if any(name.startswith(prefix) for prefix in FORBIDDEN[profile]):
            found.add(name)
    if not tree.strip():
        raise ValueError("empty dependency tree")
    root = {"tenant": "pharos-server", "client": "pharos-cli"}[profile]
    if root not in names:
        raise ValueError(f"missing expected root {root}")
    return sorted(found)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("profile", choices=FORBIDDEN)
    parser.add_argument("tree")
    args = parser.parse_args()
    try:
        with open(args.tree, encoding="utf-8") as source:
            found = violations(args.profile, source.read())
    except (OSError, ValueError) as exc:
        print(exc, file=sys.stderr)
        return 2
    if found:
        print(f"{args.profile} forbidden dependencies: {', '.join(found)}", file=sys.stderr)
        return 1
    print(f"{args.profile} dependency closure passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
