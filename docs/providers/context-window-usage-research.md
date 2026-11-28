# Cross-vendor context-window usage (research)

Researched 2026-11-28. Display-only (same rule as ADR-0016): never use for authorization, delivery, or approval. Do not hand-edit generated `docs/providers/SURFACE-CAPABILITIES.md` — change the Rust source and regenerate if the capability matrix needs an update.

Per-vendor detail lives under `docs/research/vendor-integration/`. This note is the cross-cutting table for Phase F (Channel / Node status path).

## Normalization rule (Node)

| Input | Output |
| --- | --- |
| Both `used_tokens` and `context_window` present, window > 0 | `percent = floor(100 * min(used, window) / window)`, clamped 0–100 |
| Vendor supplies an explicit fill percentage and a positive window | Prefer vendor percent when documented as window fill (not account/billing) |
| Used or window missing, or window == 0 | **unknown** — do not guess a window or synthesize cost from tokens |

Report `{ usedTokens?, contextWindowTokens?, contextPercent? }` together with session status. Omit or null the triple when unknown. Coalesce/rate-limit like status.

## Vendor table

| Vendor | Source of used tokens | Source of window / limit | Units | Update cadence | Already mapped in adapters? | Gaps |
| --- | --- | --- | --- | --- | --- | --- |
| **Claude Code** | statusLine `context_window` formula (input + cache_write + cache_read); transcript `message.usage` fallback | statusLine `context_window_size`; do not invent 200k | tokens; `used_percentage` 0–100 | statusLine command on interval / prompt; hooks on events | `ContextUsageSection` ingest exists for some frames; Channel status path does **not** yet carry % | statusLine feed must be configured; transcript alone lacks window |
| **Codex** | Live `thread/tokenUsage/updated` **`last.totalTokens`** (not lifetime `total`); rollout `token_count` / `last_token_usage` | `modelContextWindow` / `model_context_window` | tokens | per-turn notifications; rollout on disk between reconnects | Adapter maps into `ContextUsageSection` but **bug**: `used_tokens` from lifetime `total.totalTokens` | Fix ingest to prefer `last`; Node must publish % with status |
| **Cursor ACP** | `preCompact` stdin `context_tokens` / `context_usage_percent` | `context_window_size` | tokens / percent | Only at compaction — goes stale between compacts | ACP mapper can store used/size when present | No live continuous meter; show unknown until first verified sample |
| **Antigravity (agy)** | statusline `context_window` / `current_usage`; future ACP `usage_update` `{used,size}` | `context_window_size` (0 ⇒ unknown) | tokens; vendor `used_percentage` | statusline when configured; ACP when #1508 lands | `AgySurfaceMapper` ingests statusline window + ACP used/size; does not keep vendor % | Prefer ACP once available; never read conversations DB |
| **DeepSeek Harness (dsh)** | `contextPressure.projectedTokens` (fallback `pressureTokens`) | `contextWindow` | tokens | session/list projections / journal | Mapper fills `used_tokens` + `context_window` (+ breakdown) | Do not use cumulative `tokenUsage` as occupancy; children have independent windows |
| **OpenCode** | Last assistant `TokenUsage.total` (not session cumulative `tokens`) | `model.limit.context` | tokens | `session.usage.updated` / after execution events | Surface capability marked supported; Channel % **not** wired | Prefer last-assistant / window; missing limit ⇒ unknown |
| **MCP** | n/a | n/a | — | — | Context marked **unsupported** in SURFACE-CAPABILITIES | Leave unknown |

## Pharos surfaces today

- `pharos_protocol::session_surface::ContextUsageSection`: `context_window`, `used_tokens`, input/output/cache/reasoning, `usageSource`.
- ADR-0016 status path: hooks → Node `POST /api/v1/sessions/status` → outbound drain → WSS `agentStatus` → Server → hosted `GET …/nodes/{n}/sessions/{s}/status`.
- Channel UI (Phases A–E): agent session details show a **placeholder** for context until this research is implemented on the wire.

## Out of scope for this note

- Regenerating SURFACE-CAPABILITIES (edit `session_surface_capabilities.rs` then regenerate).
- Inventing costs, dollar amounts, or default windows when vendors omit limits.
