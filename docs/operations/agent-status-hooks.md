---
summary: Inspect Claude and Codex integration read-only, and manually install and verify ADR-0016 status hook examples.
---

# Agent status hooks (Claude Code / Codex / Cursor)

Display-only status via `pharos hook -- session status` (ADR-0016). stdin supplies `session_id` (or Cursor `conversation_id`) and `hook_event_name`; do **not** hardcode a Pharos or vendor session id in the hook command.

These examples are **not** installed into this repo's `.claude/settings.json`, `.codex/hooks.json`, or `.cursor/hooks.json`. Operators merge them into **global** vendor config when ready.

## Read-only integration check

```sh
pharos node agent check --json
pharos node agent preview --json
```

Both commands return JSON and make no configuration changes. `check` observes Claude and Codex executables, selected user-level hook files, and named Pharos skill paths. It reports file presence, not whether a hook or skill was loaded. Codex also accepts inline hooks and other sources; project, managed, and plugin sources are not covered. `hook_trust` and `other_sources` remain `unknown`, and Windows executable version is currently unobserved. Codex's current user skill location is `$HOME/.agents/skills`; the legacy `$CODEX_HOME/skills` observation does not establish current discoverability. See [Codex research](../research/vendor-integration/codex.md#skill-discovery-paths-checked-2026-12-04).

`preview` adds general suggestions; it is not an exact configuration diff or an installer. Neither command installs a skill, changes hooks, authorizes a Node, or trusts a hook. Non-managed Codex hooks require review and trust in `/hooks` before they run; file presence alone does not establish trust. The commands never print configuration contents.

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

# Optional live fixture (isolated Node harness; does not touch production :18790):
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
