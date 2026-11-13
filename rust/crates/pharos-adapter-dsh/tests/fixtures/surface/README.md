# dsh surface-ingest fixtures — provenance

Every file here is a **harmless, obviously fake** slice of a real dsh capture:
the frame *shapes* are copied from the capture, all user text, paths, ids and
numbers are replaced with `fixture-*` / `/tmp/dsh-fixture-*` values. Nothing
here contains secrets, credentials or user data.

Crates reading them: `pharos-adapter-dsh` (`src/surface_ingest.rs` unit tests,
via `include_str!`). They are data files, not a test target.

| fixture file | real capture provenance (read-only evidence) | capture-derived? | redactions / fake values |
|---|---|---|---|
| `journal_terminal.json` | `/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/dsh-web/sessions/session-fd9a461c-ebf4-4e1b-83c4-421c320316cb.jsonl` lines 19–26, 52–55 (tool/call bash, tool/result, job/registered, job/settled; `data.message.content[].text` output, `meta.cwd`, `jobId`, `toolCall.callId`) | shapes + record envelope yes; values no | command/output text replaced (`hello\n`, `command failed\n`), jobId/callId/owner/timestamps fake, cwd `/tmp/dsh-fixture-ws` |
| `journal_todos_goal.json` | same capture line 20/47/74 (`todo/write` full-list replace) + `goal/change` shape from `rust/crates/pharos-adapter-dsh/src/history.rs` golden test (captured 2026-11-12) | shapes yes | todo/goal text and ids fake |
| `journal_model_context.json` | same capture lines 13–14 (`request/header` `header.config`, `request/context`) and line 18/72 (`assistant/message` `usage`) | shapes yes | provider/model/token numbers fake (1024/64/256) |
| `journal_status.json` | same capture lines 6, 8, 15/17, 81 (`turn/start`, `step/start`, `session/title`, `turn/end` reason) | shapes yes | title/turn/step fake |
| `journal_plan.json` | same capture lines 82–83 (`command/run` plan, `plan/mode {"active":true}`) | shape yes | sequence/time fake |
| `journal_artifacts_write.json` | same capture lines 44–45 (`write` tool/call arguments + tool/result `meta.operation/path/diffs`) | shapes yes | path/content/comments fake (`report.md`, `# Fixture report`) |
| `changes_summary.json` | `/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/dsh-web/api/s9-turn.json` HTTP `api/changes.summary` response (turn/files/total/added/deleted) | shape yes | file paths/counts fake |
| `changes_diff.json` | `/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/dsh-web/api/rp-final.json` HTTP `api/changes.diff` response (`kind/path/before/after/hunks/coarse`) | shape yes | hunk text fake |
| `session_list_item.json` | `/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/dsh-web/api/rp-final.json` HTTP `session/list` item `{sessionId,running,cwd,projections.values{title,modelSelection,tokenUsage,plan,subagentCatalog,subagentTiming,workingDirectory,...}}`; `contextPressure`/`contextBreakdown` projection shapes from the same capture's `session/control` WS frames | shapes yes; `contextPressure`/`contextBreakdown`/`todos` keys not in the `session/list` filter (added from the captured projection frames) | ids/title/paths/counts fake |
| `account_balance.json` | `/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/dsh-web/api/s9-turn.json` HTTP `api/account/getBalance` response (amounts already redacted in the capture) | shape yes | balances fake (`12.34`/`-0.01`/bonus `1.00`) |
| `header_mcp.json` | **synthetic from documentation, no MCP configured live**: `REPORT.md` §2.5 “MCP: server config entries `{serverName, transport, command,args}`” + `mcp__<serverName>__<rawName>` tool-name convention; `request/header` shape from the live capture line 13 | documented shape only | server names/transport/url fake |
| `documents_present.json` | **documented shape, not called live**: `present` tool schema captured in the live `request/header` (`files:[{path,description}]`, REPORT §2.5 `PresentedFile`); tool/call + tool/result envelope from the live capture | documented shape only | path/description fake |
| `images_attachment.json` | **documented shape, no live image turn**: `REPORT.md` §2.5 `ImageBlock{type:"image",attachment:ImageAttachmentRef{attachmentId,mediaType,bytes,width,height,name}}`; `user/message` envelope from the live capture | documented shape only | attachment id/mime/name/dimensions fake |
| `worktree_forge.json` | **documented optional-forge shape, not in the shipped web profile**: `REPORT.md` §11.2 / `drafts/dsh-new-session-source.md` (`worktrees.create → {path,branch,baseCommit,repositoryRoot}`, projection `forgeWorktree`) | documented shape only | path/branch/commit fake |

How these were produced: `json` slices were written by hand from the cited
capture lines; no capture file is copied verbatim because the raw slices embed
the capture workspace path and prompt text.
