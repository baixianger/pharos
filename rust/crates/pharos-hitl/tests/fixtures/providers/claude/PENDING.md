# PENDING — Claude Code golden fixtures

**Status: no real captured native frame, and no `claude` CLI installed.**

The `control_request` / `AskUserQuestion` / `PermissionResult` shapes are the
real published CLI/SDK wire, but they are **constructed from the SDK types and
docs, not captured** (REPORT §3.2: fabricated IDs/values; "not a captured
frame"). The mapper test `claude_control_request_maps_to_permission_result`
exercises that documented shape; it is a unit test, not a capture. No `claude`
binary is installed in this workspace, so no live frame can be produced here.
This directory intentionally has **no `.json` fixture**; the replay test skips
it and does not fake a capture.

A future live run should set `PHAROS_CLAUDE_BIN`, capture
`<cli-version>/{question-single,question-multi,question-free,approval-request}.json`
plus `manifest.json`, then bless `docs/providers/CAPABILITIES.md`. Claude has no
secret question flag, so no secret fixture is expected.
