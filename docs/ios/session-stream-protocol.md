# Session stream protocol — dsh-ios snapshot vs current

**Date:** 2026-11-29  
**Purpose:** Align Pharos iOS session transcript UI with the **current** DeepSeek Harness journal / Pharos Node turn parts — not the 2026-08-24 dsh-ios wire snapshot alone.

## Sources checked

| Source | What |
| --- | --- |
| `.tmp/reference/dsh-ios/` @ `60d2360` (2026-08) | UI reference: `MessageBubble`, `ActivityGroupCard`, `ReasoningDisclosure`, `SessionModel.foldHistory` |
| mac-air `~/personal/deepseek-harness/dsh-core` @ `99f6f02fec` (rc.7 merge) | `packages/core/session/src/known-event-types.ts` — current `KNOWN_SESSION_EVENT_TYPES` |
| `rust/crates/pharos-adapter-dsh/src/history.rs` | Live fold of journal → `TurnPart` |
| `contracts/openapi/node-protected.json` → `NodeReceiptTurnPart` | Mobile/API receipt shape |

**Constraints honored:** read-only git/log/grep on Air; did **not** launch DeepSeek Harness.app, `desktop-host`/`cli.js`, or touch Host `:3080` / token / `ipc.sock` / `workspace.json`.

## Current journal event vocabulary (dsh-core)

From `KNOWN_SESSION_EVENT_TYPES` (excerpt of chat/turn-relevant):

- `turn/start`, `turn/end`
- `user/message`
- `assistant/message`, `assistant/chunk`
- `tool/call`, `tool/result`, `tool/code-dispatch`, `tool/code-dispatch-start`
- `job/registered` / settled paths appear via adapter (`job/registered`, `job/settled` in Pharos history fold — confirm against Host journal; not all job_* names are in the known-set file above)
- `request/context`, `request/header`
- `step/start`, `step/end`
- Compaction / approval / plan / hook / subagent / workflow events (projection/side panels)

Pharos adapter-dsh **folds** the subset it needs for receipt turns:

| Journal `event.type` | Adapter / UI part |
| --- | --- |
| `user/message` (`source.kind == user`) | `userText` |
| `assistant/message` content `text` | `text` |
| `assistant/message` content `reasoning` | `reasoning` (+ optional `summary`) |
| `tool/call` (+ `job/*`, `tool/result`) | `toolCall` (`preparing`→`running`→`completed`/`failed`/`interrupted`) |
| `request/context` + message `usage` | `usage` |
| `turn/end` non-success | `error` |
| `assistant/chunk` | Streaming delta; **dropped from history fold** once final `assistant/message` lands (same as dsh-ios) |

## Diffs vs old dsh-ios (60d2360)

| Topic | dsh-ios snapshot | Current / Pharos |
| --- | --- | --- |
| Content blocks | `assistant/message` → text + reasoning strings on `ChatItem` | Same block types; Pharos normalizes to `NodeReceiptTurnPart` |
| Tools | `tool/call` / tool result → `ChatItem.role == .tool` | Explicit `toolCall` part with status enum matching Node OpenAPI |
| Streaming | `assistant/chunk` / `reasoning-delta` folded into live `ChatItem.isStreaming` | Live path: Node surface stream (P1 OpenAPI); demo uses `isStreaming` flag on transcript |
| New since snapshot | — | `tool/code-dispatch*`, `tool-workflow/*`, richer compaction/approval/goal events — **not yet** rendered on iOS session main (document-only until needed) |
| Transport | dsh Web Gateway `$events` + `session.history` RPC | Pharos Node session APIs + adapter-dsh; iOS must **not** speak dsh Host RPC directly |

## iOS renderer mapping (v1)

Demo + future live mapping use:

- `DemoTurnPartKind`: `userText` | `text` | `reasoning` | `toolCall` | `usage` | `error`
- **Layout:** Session shares the **Slack iOS** conversation chrome with Channel (`#title ▾`, Slack composer). Chat text (`userText` / `text`) uses `SlackMessageRow`. Stream metadata (`reasoning` / `toolCall` / `usage` / `error` / streaming) renders as Slack-like left-accent attachment cards (`SessionStreamCard` / `SessionToolStreamCard`), not ChatGPT bubbles.
- Super Agent remains ChatGPT-style (user grey bubble; agent full-width markdown).

See `apps/ios/App/Views/Session/SessionTranscriptViews.swift` (card chrome inspired by Slack ref + dsh-ios MIT activity patterns; see `docs/ios/ATTRIBUTION.md`).

## Gaps / requests

If Node OpenAPI is missing fields the UI needs for live stream, track in `docs/ios/api-requests.md` (session surface stream event schemas remain P1).
