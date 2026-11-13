# Codex app-server surface fixtures

Committed, harmless slices replayed by `rust/crates/adapter-codex/src/surface_ingest.rs`
unit tests. They come from the Phase 0/1 research captures under
`/workspace/tmp/pharos-dsh-right-panel-2026-11-13/` (box-local, not committed) and
from the generated schema bundle captured from Codex 0.167.0.

Safety/provenance rules applied when copying:

- every capture path is shortened to `/repo` (no machine/user paths are committed);
- thread/turn ids stay as captured (opaque uuids, not secrets);
- unrelated fields are removed; a fixture is never larger than a few KB;
- no credentials, tokens, auth headers or user message bodies are included (the one
  `preview` field is the harmless research prompt "Create hello.txt …");
- fixtures with a live capture source are exact value-subsets of that frame; the
  README row says which.

| fixture | source | provenance |
|---|---|---|
| `frame-command-execution-started.json` | `live/codex/app-server-events.jsonl:36` | live, subset (cwd → `/repo`) |
| `frame-command-execution-completed.json` | `live/codex/app-server-events.jsonl:37` | live, subset |
| `frame-command-execution-git-status.json` | `live/codex/app-server-events.jsonl:39` | live, subset (cwd → `/repo`) |
| `frame-command-output-delta.json` | `evidence/schemas/codex-app-server/v2/CommandExecutionOutputDeltaNotification.json` | schema-derived; method not exercised live |
| `frame-token-usage-updated.json` | `live/codex/app-server-events.jsonl:42` | live, subset |
| `frame-rate-limits-updated.json` | `live/codex/app-server-events.jsonl:43` | live, subset |
| `response-rate-limits-read.json` | `live/codex/app-server-events.jsonl:63` | live, subset (usedPercent 3.5 injected for the quota-window test) |
| `frame-thread-status-idle.json` | `live/codex/app-server-events.jsonl:49` | live, subset |
| `frame-thread-status-active-approval.json` | `evidence/schemas/codex-app-server/v2/ThreadStatusChangedNotification.json` | schema-derived (`activeFlags: ["waitingOnApproval"]`) |
| `frame-turn-started.json` | `live/codex/app-server-events.jsonl:12` | live, subset (items emptied) |
| `frame-turn-completed.json` | `live/codex/app-server-events.jsonl:50` | live, subset (items emptied) |
| `frame-file-change-completed.json` | `live/codex/app-server-events-2.jsonl:37` | live, subset (path → `/repo/notes.md`) |
| `frame-turn-diff-updated.json` | `live/codex/app-server-events-2.jsonl:38` | live, verbatim diff |
| `frame-turn-plan-updated.json` | `evidence/schemas/codex-app-server/v2/TurnPlanUpdatedNotification.json` | schema-derived; plan notification not exercised live |
| `frame-plan-item-completed.json` | `evidence/schemas/codex-app-server/v2/ItemCompletedNotification.json` (`ThreadItem.plan`) | schema-derived |
| `frame-mcp-server-starting.json` | `live/codex/app-server-events.jsonl:9` | live, subset |
| `frame-mcp-server-ready.json` | `live/codex/app-server-events.jsonl:14` | live, subset |
| `response-mcp-server-status-list.json` | `live/codex/app-server-events.jsonl:59` | live, trimmed to one server/2 tools/1 resource |
| `response-model-list.json` | `live/codex/app-server-read.jsonl:7` | live, trimmed to 2 models |
| `response-thread-goal-get-null.json` | `live/codex/app-server-events.jsonl:52` | live, verbatim |
| `frame-goal-updated.json` | `evidence/schemas/codex-app-server/v2/ThreadGoalUpdatedNotification.json` | schema-derived; no goal was set live |
| `frame-goal-cleared.json` | `live/codex/app-server-read.jsonl:15` | live notification, params reduced |
| `frame-image-view.json` | `evidence/schemas/codex-app-server/v2/ItemCompletedNotification.json` (`ThreadItem.imageView`) | schema-derived; images not exercised live |
| `frame-collab-agent-tool-call.json` | `evidence/schemas/codex-app-server/v2/ItemCompletedNotification.json` (`ThreadItem.collabAgentToolCall`) | schema-derived |
| `frame-subagent-activity.json` | `evidence/schemas/codex-app-server/v2/ItemCompletedNotification.json` (`ThreadItem.subAgentActivity`) | schema-derived |
| `thread-read.json` | `live/codex/app-server-events.jsonl:57` | live, subset (cwd → `/repo`, gitInfo/branch/model kept) |

The adapter tests replay these with `serde_json::Value` only: no live Codex binary, no
network, no host filesystem access is required.
