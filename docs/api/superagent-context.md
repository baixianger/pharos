---
summary: Super Agent状态接口区分模型实际输入用量与请求成分估算；压缩元数据和授权摘要可读取，原始账本保留，未知数据不补猜值。
---

# Super Agent context and compaction

All paths below start with `/api/v1/tenants/{tenantId}/channels/{channelId}/superagent`.
The human cookie session and current tenant/Channel membership are required. Usage is persisted per run, so interleaved users do not overwrite each other. Status prefers the latest observation in the caller’s private direct conversation, otherwise a shared Channel observation. Automatic high-water checks only reuse observations from the same complete conversation/agent/model scope. Responses are `Cache-Control: no-store`. Private direct-run observations and summaries remain visible only to the exact owning principal and membership instance; shared Channel-run observations require Channel authorization.

## Context status

`GET /status` returns the last successful normal model request's observation, not a live tokenizer measurement. Before an observation, unknown fields are null. A failed model call does not refresh the previous successful observation; clients must show its timestamp.

- `lastUsage.usage.inputTokens`, `outputTokens`, `totalTokens`: counters reported by the provider for one completed request. They are not lifetime conversation totals. Cached input remains part of prompt occupancy; clients must not subtract cached billing tokens from input.
- `contextWindow`: the matching provider/model catalog's positive context limit, or null. OpenCode Go uses its public catalog with a bounded five-minute cache; missing models and failed lookups stay unknown. `modelId` and `contextWindowSource` in usage provide available provenance. A public catalog does not prove a specific account or routed endpoint has no additional restriction.
- `contextBasis = "lastRequestInputTokens"`: `contextPercent` uses `inputTokens / contextWindow`, rounded to the nearest integer and capped at100. Missing input/window stays null. Output and total counters never substitute for missing input. Automatic compaction's existing high-water check uses the unrounded input ratio.
- `contextBreakdown`: content-free accounting made from the actual Rig request before submission. Fixed parts are `systemInstructions`, `toolDefinitions`, `conversationSummary`, `chatHistory`, `toolCalls`, `toolResults`, `currentUserMessage`. System instructions include approved skills and trusted harness instructions. Each whole message belongs to exactly one category; an assistant message with both text and calls belongs wholly to `toolCalls`.
- Each part reports exact serialized Rig JSON `serializedBytes` and `itemCount`. `estimatedTokens` uses the explicitly named `serializedUtf8BytesDiv4V1` heuristic, rounding each category up; total estimated tokens is the sum of those estimates. These values exclude the outer request envelope and provider transformations. They are not model-specific token counts and are never scaled to make them match provider input usage. No message text, arguments, tool names or credentials occur in the breakdown.
- `conversationSummary` is assigned only from a Coordinator snapshot or its trusted projection marker. A user typing a summary-looking prefix cannot change classification. Old unmarked history remains ordinary history.
- `lastCompaction` describes the latest visible event. `compactionState` projects its state into the existing queued/complete/failed vocabulary; without a new event it falls back to the legacy manual state.

## Manual compaction and visibility

`POST /compact` retains the existing owner/admin permission and Origin check. It queues compaction for an eligible ready run (`202 {"status":"queued"}`); no ready run or an already queued request returns409. It is not a synchronous “compress now” endpoint.

`GET /compact` returns `{ "lastCompaction": object|null, "summary": string|null }` from one read transaction. A summary is returned only when the latest visible event completed and its snapshot ID and watermark match. A failed/interrupted newer attempt never returns an older successful summary as its result. Legacy snapshots without the explicit summary field return null.

The metadata includes trigger (`manual`/`automatic`), state (`queued`/`running`/`complete`/`failed`/`interrupted`), request/finish timestamps, run ID, the summarized `throughSequence`, summary ID/size and stable error code. It contains no original message or provider error body. `before` measures the summarized conversation prefix; `after` measures the replacement serialized summary message. Their message counts, bytes and byte-based token estimates are **not** whole-request totals or provider-measured before/after tokens. A failed attempt can have null measurements.

A running event whose channel/run/lease epoch no longer matches is reported as interrupted, never silently completed. A manually queued interrupted request is not silently reissued. If the automatic high-water condition still holds after recovery, a new fenced lease may make one fresh tool-free summary attempt; the old lease cannot commit its result. The same lease never repeats an in-flight summary. Events are bounded to the latest observation per run; this is not an immutable event stream of every repeated compaction attempt.

Compaction retains the current user message, refuses incomplete tools, rechecks the lease and unchanged journal after summarization, and replaces only the live history prefix. Original journal rows and tool ledgers remain intact. Summaries are generated text, not authorization or execution receipts. Clients must treat them as text and must not interpret them as commands.

## Configuration and scope

`GET /api/v1/tenants/{tenantId}/superagents/settings` returns the authenticated user's saved default as `{"contextCompressionPercent":85}`. `PATCH` to the same path accepts a required integer from 1 to 100 inclusive; `{"contextCompressionPercent":40}` triggers automatic compaction at 40% of each model's own context window. `null` resets to the server default of 85%. This is the trigger threshold, not a target summary size or compression ratio.

Settings persist per principal within the tenant, across channels, agents, restarts and membership renewal. Current tenant membership and a human cookie session or human Bearer session are required. Cookie PATCH requires an allowed Origin; Bearer-only clients may omit it, but any supplied Origin must be allowed. Mixed Cookie/Authorization and Node/Agent credentials are rejected. There is no caller-supplied user ID. Empty objects, unknown fields, fractional percentages and out-of-range values return400; responses are `Cache-Control: no-store`.

The worker reads the preference at each safe checkpoint. Private direct runs use the human caller's setting; shared/background runs use the configured binding owner's setting. The unrounded provider input/window ratio drives the check; missing input or capacity never triggers it. Automatic compaction requires a history prefix before the latest user request; a one-request shared run has no eligible prefix and is skipped without a failed compaction event. Existing history-scope, tool-completion and lease fences still apply, and a lease attempts automatic compaction at most once. A changed threshold does not queue an idle run or interrupt an in-flight model request. This additive settings table does not alter Coordinator v3 journal schema or require an offline migration.

Node-hosted Claude/Codex/etc. retain their native compaction mechanisms. There is no Web settings control or Node vendor-compact forwarding.

The Host currently supports OpenCode Go and OpenAI model references. Reading OpenRouter's catalog does not enable OpenRouter as an execution provider. Model catalogs advertise capacity; completion responses report consumption. Category-specific exact token counts require a matching tokenizer or provider counting interface and are not invented here.

Sources checked2026-12-02: [OpenCode model list API](https://opencode.ai/docs/console/api/models/), [OpenRouter model properties](https://openrouter.ai/docs/api/api-reference/models/list-all-models-and-their-properties), [Claude context explanation](https://code.claude.com/docs/en/context-window). Actual public and authenticated catalog probe artifacts are in `internal/evidence/superagent-context-1202/`.

## Failed submissions and usage

An explicit `notAccepted` SuperAgent response or `notDispatched` Session response proves that no new message was admitted or forwarded. Clients keep the draft and release that attempt's send fence. A timeout, malformed response, generic server error or missing receipt alone does not prove non-delivery; those attempts remain fenced for receipt lookup.

Monthly `/model-usage` exposes `runs`, `inputTokens` and `outputTokens` as `null` until complete consumption accounting is available. `turns` counts reserved quota turns for metered calls; unmetered operator-key calls are excluded. Per-request context usage remains provider-observed and independent of these monthly counters.

A private SuperAgent run can expose temporary public model text over the owner-scoped `GET /api/v1/tenants/{tenantId}/channels/{channelId}/superagent/runs/{runId}/stream` SSE endpoint. A `partial` event contains the current turn's cumulative text; `reset` discards it, and `terminal` tells the client to reload the authoritative run and messages. The server coalesces updates, limits a temporary snapshot to 65,536 UTF-8 bytes, and never emits typed reasoning or tool arguments. Disconnecting or reconnecting only reads state; it does not start another model call. The stream is process-local and best effort: after interruption, the saved messages and run status remain authoritative. The current route is attached to the active Host worker; the separate PostgreSQL SuperAgent worker seam does not yet expose this stream.
