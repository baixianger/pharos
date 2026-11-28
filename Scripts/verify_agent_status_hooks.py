#!/usr/bin/env python3
"""Verify ADR-0016 zero-touch Claude/Codex/Cursor status hook examples (no vendor install)."""
from __future__ import annotations

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EXAMPLES = {
    "claude": {
        "path": ROOT / "examples/hooks/claude-code.status.settings.json",
        "schema": "nested",
        "required_events": {
            "SessionStart",
            "UserPromptSubmit",
            "PermissionRequest",
            "Notification",
            "Stop",
            "StopFailure",
            "SessionEnd",
        },
        "async_required": False,
    },
    "codex": {
        "path": ROOT / "examples/hooks/codex.status.hooks.json",
        "schema": "nested",
        "required_events": {
            "SessionStart",
            "UserPromptSubmit",
            "PermissionRequest",
            "Stop",
            "Interrupt",
            "SessionEnd",
        },
        "async_required": True,
    },
    "cursor": {
        "path": ROOT / "examples/hooks/cursor.status.hooks.json",
        "schema": "cursor",
        "required_events": {
            "sessionStart",
            "beforeSubmitPrompt",
            "preToolUse",
            "postToolUse",
            "postToolUseFailure",
            "stop",
            "afterAgentResponse",
            "sessionEnd",
        },
        "async_required": False,
    },
    "agy": {
        "path": ROOT / "examples/hooks/agy.status.hooks.json",
        "schema": "agy",
        "required_events": {
            "SessionStart",
            "PreInvocation",
            "PostInvocation",
            "PreToolUse",
            "PostToolUse",
            "Stop",
        },
        "async_required": False,
        "required_group": "pharos-agent-status",
    },
}

FORBIDDEN_SUBSTRINGS = (
    "--session ",
    "--state ",
    "pharos_session",
    "\"prompt\"",
    "tool_input",
    "tool_response",
)
REQUIRED_CMD = "pharos hook -- session status"


def nested_commands(hooks_obj: dict) -> list[str]:
    out: list[str] = []
    for groups in hooks_obj.values():
        if not isinstance(groups, list):
            raise ValueError("hook event value must be a list")
        for group in groups:
            if not isinstance(group, dict):
                raise ValueError("hook group must be an object")
            for hook in group.get("hooks") or []:
                if not isinstance(hook, dict):
                    raise ValueError("hook entry must be an object")
                cmd = hook.get("command")
                if not isinstance(cmd, str) or not cmd.strip():
                    raise ValueError("hook command must be a non-empty string")
                if hook.get("type") != "command":
                    raise ValueError("hook type must be command")
                out.append(cmd)
    return out


def cursor_commands(hooks_obj: dict) -> list[str]:
    out: list[str] = []
    for entries in hooks_obj.values():
        if not isinstance(entries, list):
            raise ValueError("cursor hook event value must be a list")
        for hook in entries:
            if not isinstance(hook, dict):
                raise ValueError("cursor hook entry must be an object")
            cmd = hook.get("command")
            if not isinstance(cmd, str) or not cmd.strip():
                raise ValueError("hook command must be a non-empty string")
            out.append(cmd)
    return out


def agy_commands(group: dict) -> list[str]:
    """Named-group schema: top-level hook name → event → handlers (or matcher + hooks)."""
    out: list[str] = []
    for event, entries in group.items():
        if event == "enabled":
            continue
        if not isinstance(entries, list):
            raise ValueError(f"agy event {event} value must be a list")
        for entry in entries:
            if not isinstance(entry, dict):
                raise ValueError(f"agy event {event} entry must be an object")
            if "hooks" in entry:
                for hook in entry.get("hooks") or []:
                    if not isinstance(hook, dict):
                        raise ValueError("agy nested hook must be an object")
                    cmd = hook.get("command")
                    if not isinstance(cmd, str) or not cmd.strip():
                        raise ValueError("agy hook command must be a non-empty string")
                    out.append(cmd)
            else:
                cmd = entry.get("command")
                if not isinstance(cmd, str) or not cmd.strip():
                    raise ValueError(f"agy event {event} command must be a non-empty string")
                out.append(cmd)
    return out


def verify_one(name: str, spec: dict) -> None:
    path: Path = spec["path"]
    raw = path.read_text(encoding="utf-8")
    for bad in FORBIDDEN_SUBSTRINGS:
        if bad in raw:
            raise SystemExit(f"{name}: forbidden substring {bad!r} in {path}")
    data = json.loads(raw)
    schema = spec["schema"]
    if schema == "nested":
        if set(data.keys()) != {"hooks"}:
            raise SystemExit(f"{name}: top-level must be only 'hooks' ({path})")
        hooks = data["hooks"]
        cmds = nested_commands(hooks)
    elif schema == "cursor":
        if set(data.keys()) != {"version", "hooks"}:
            raise SystemExit(f"{name}: top-level must be version+hooks ({path})")
        if data.get("version") != 1:
            raise SystemExit(f"{name}: version must be 1")
        hooks = data["hooks"]
        cmds = cursor_commands(hooks)
    elif schema == "agy":
        group_name = spec["required_group"]
        if group_name not in data or not isinstance(data[group_name], dict):
            raise SystemExit(f"{name}: missing named group {group_name!r} ({path})")
        hooks = data[group_name]
        cmds = agy_commands(hooks)
    else:
        raise SystemExit(f"{name}: unknown schema {schema}")
    if not isinstance(hooks, dict):
        raise SystemExit(f"{name}: hooks must be an object")
    missing = spec["required_events"] - set(hooks)
    if missing:
        raise SystemExit(f"{name}: missing events {sorted(missing)}")
    if not cmds:
        raise SystemExit(f"{name}: no commands found")
    for cmd in cmds:
        if REQUIRED_CMD not in cmd:
            raise SystemExit(f"{name}: command must include {REQUIRED_CMD!r}: {cmd}")
        if "--owner-token-file" not in cmd:
            raise SystemExit(f"{name}: command must pass --owner-token-file")
    if spec["async_required"]:
        for event, groups in hooks.items():
            if event == "SessionEnd":
                continue
            for group in groups:
                for hook in group.get("hooks") or []:
                    if hook.get("async") is not True:
                        raise SystemExit(
                            f"{name}: Codex event {event} should set async=true (except SessionEnd)"
                        )
    print(f"ok {name}: {path.relative_to(ROOT)} ({len(cmds)} commands)")


def main() -> int:
    for name, spec in EXAMPLES.items():
        verify_one(name, spec)
    return 0


if __name__ == "__main__":
    sys.exit(main())
