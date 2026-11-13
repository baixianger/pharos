# Cursor ACP surface-ingest fixtures

`cursor-acp-events.jsonl` — one JSON-RPC message per line (the `frame` payload of
the capture rows, not the capture envelope). It is a **trimmed + sanitized slice**
of the live capture
`/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/cursor-acp/acp-events.jsonl`
(62 frames, captured 2026-11-12/13 by the providers-docs workstream; see
`REPORT.md` §4.3/§8.3 and `evidence/schemas/cursor-acp-surfaces.md`).

Sanitization applied when the slice was copied:

- the vendor session id `e16c0ec9-…` → `sess-cursor-acp-fake`;
- the capture scratch directory → `/home/user/project`;
- the newline-laden `toolCallId` values → `call-fake-edit` / `call-fake-exec`;
- the 48-model `session/new` inventory trimmed to its first 3 entries
  (including `currentModelId`);
- message/thought chunk frames, the permission request, and `session/load`
  replay frames dropped (they carry no right-panel section data).

Nothing else was changed: commands, exit codes, stdout bytes, model/mode ids and
the diff content block are the real captured values. There are no credentials,
tokens, user home paths or personal data in this fixture.

Frame order: `initialize` result → `session/new` result → `session_info_update` →
`tool_call` (edit) → `tool_call_update` (diff content block) → `tool_call`
(execute) → `tool_call_update` (rawOutput exitCode/stdout/stderr) →
`session/prompt` result (`stopReason: end_turn`).

Sections exercised: terminal (`execute` tool call + `rawOutput` bytes), artifacts
(`edit` tool call + diff content block metadata **and** a diff-only `Artifact`
blob: `content: None` because the file bytes were not captured, `diff` rendered
from the captured `oldText`/`newText` pair), model + project tree
(`session/new` + cwd), session status (`session_info_update` + `stopReason`).
`plan` and `usage_update` shapes are documented by Cursor's vendored ACP schema
(`evidence/schemas/cursor-acp-surfaces.md` §1) but were not emitted in this
capture, so their tests use obviously-fake inline frames, not this fixture.
