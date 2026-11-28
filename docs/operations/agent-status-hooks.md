---
summary: Zero-touch ADR-0016 status hook examples for Claude Code, Codex, and Cursor; how to install into global configs and verify without enabling project hooks.
---

# Agent status hooks (Claude Code / Codex / Cursor)

Display-only status via `pharos hook -- session status` (ADR-0016). stdin supplies `session_id` (or Cursor `conversation_id`) and `hook_event_name`; do **not** hardcode a Pharos or vendor session id in the hook command.

These examples are **not** installed into this repo's `.claude/settings.json`, `.codex/hooks.json`, or `.cursor/hooks.json`. Operators merge them into **global** vendor config when ready.

## Example files

| Vendor | Example | Typical global target |
| --- | --- | --- |
| Claude Code | [`examples/hooks/claude-code.status.settings.json`](../../examples/hooks/claude-code.status.settings.json) | `~/.claude/settings.json` (merge the `hooks` object) |
| Codex | [`examples/hooks/codex.status.hooks.json`](../../examples/hooks/codex.status.hooks.json) | `~/.codex/hooks.json` |
| Cursor | [`examples/hooks/cursor.status.hooks.json`](../../examples/hooks/cursor.status.hooks.json) | `~/.cursor/hooks.json` (version 1 + camelCase events) |

Replace `/private/path/owner-token` with a private owner-token file path (mode `0600`). Ensure `pharos` is on `PATH`.

## Install (manual)

1. Build or install the CLI so `pharos hook --` is available.
2. Copy or merge the example `hooks` into the global vendor file above.
3. Restart the vendor agent / IDE so it reloads hooks.
4. Do **not** commit project-local hook enablement unless intentionally dogfooding.

## Verify

```sh
# Schema + ADR constraints on the checked-in examples (no vendor write):
python3 Scripts/verify_agent_status_hooks.py

# Optional: dry-run stdin parse without a live daemon (CLI still needs a token file path arg):
printf '%s' '{"session_id":"thr_example","hook_event_name":"Stop"}' \
  | pharos session status --from-hook-stdin --owner-token-file /private/path/owner-token

# Optional live fixture (isolated Owner harness; does not touch production :18790):
Scripts/run_agent_status_e2e.sh
```

`Scripts/verify_agent_status_hooks.py` checks that each example:

- is valid JSON with a top-level `hooks` object;
- wires the expected Step-1 events for that vendor;
- uses only `pharos hook -- session status` commands;
- never embeds a session id flag or prompt/tool payload fields.

### Live-fixture gotchas (2026-11-28)

| Vendor | Gotcha |
| --- | --- |
| Claude Code | Global/enterprise `~/.claude` settings can suppress project hooks. The E2E script uses an isolated `HOME` that keeps auth material (including `~/.claude.json`) and installs the example hooks. |
| Codex | Project `.codex/hooks.json` needs hook trust; automation uses `codex exec --dangerously-bypass-hook-trust` for the scratch fixture only. |
| Cursor | Schema is version+camelCase (not Claude nested). Live CLI: `agent --print --trust --workspace …`. Dedicated `waiting_human` sensor is Unverified in ADR-0016. |
| agy | Named hook groups; Pharos status install still Unverified. |

## Mapping

Event → five-state map: [ADR-0016 vendor mapping](../adr/0016-vendor-hook-status-mapping.md).
