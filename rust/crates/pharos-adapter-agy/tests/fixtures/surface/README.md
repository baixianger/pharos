# agy (Antigravity CLI) surface-ingest fixtures

Provenance per file. No credentials, tokens or personal data are included; every
identity/path value is obviously fake.

| file | source | notes |
|---|---|---|
| `agy-acp-initialize-response.json` | **live capture**, verbatim: `/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/agy/acp-initialize-response.json` (also `evidence/docs/agy/acp-initialize-response.json`) | ACP `initialize` result of `agy acp` v1.5.7 (`protocolVersion:1`, `agentCapabilities`, `agentInfo`, auth methods). No prompt turn was run (quota safety); no secrets in the frame. |
| `agy-acp-session-updates.jsonl` | **synthetic**, ACP-standard `session/update` frames | agy itself was not authenticated (`session/new` → `-32000 Authentication required`), so no live agy prompt turn exists. The wire shape is the ACP protocol as evidenced by the live Cursor ACP capture (`live/cursor-acp/acp-events.jsonl`) and `evidence/schemas/cursor-acp-surfaces.md`; agy uses the same ACP transport (REPORT §8.5). Frames: `session_info_update`, `tool_call`/`tool_call_update` (execute + rawOutput, edit + diff content block), `plan`, `usage_update`. |
| `agy-headless-stream.jsonl` | **synthetic**, documented headless NDJSON | Shape from the official docs snapshot `evidence/docs/agy/cli-headless.md` (`init` / `step_update` with `tool_info`, `subagent_info`, `usage` / `result`); the `run_command` `tool_info` example mirrors the documented real step, with another obviously-fake command. Conversation ids/paths/log URIs are fake. |
| `agy-statusline.json` | **synthetic**, documented statusLine JSON | Shape from `evidence/docs/agy/cli-statusline.md` (sanitized docs example). Names/paths/ids are fake; the `email` field was dropped, `developer@example.com` never included. Keys exercised: `cwd`, `workspace`, `model`, `context_window`, `quota`, `agent_state`, `vcs`, `subagents`, `cost`, `conversation_title`. |

The statusLine feed is an interactive-CLI `settings.json` feature: Pharos would
have to read a user-configured statusLine stdin feed, so the mapper for it is
kept as a pure function that is not wired into the ACP transport yet (documented
in `work/phase-2/ingest-cursor-agy-STATUS.md`).

Sections exercised: chrome (initialize), terminal + plan + context/artifacts
(ACP; the edit diff block yields a diff-only `Artifact` blob with
`content: None` and the rendered `oldText`/`newText` unified diff),
project tree/model/status/subagents (headless), and
model/context/cost/git/subagents/status/project tree (statusLine).
`todos` is unverified for agy (REPORT §3.1) and is never mapped.
