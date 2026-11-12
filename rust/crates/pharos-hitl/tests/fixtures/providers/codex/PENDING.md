# PENDING — Codex golden fixtures

**Status: no real captured native frame exists in this workspace.**

No Codex `item/tool/requestUserInput` frame was captured to a file. The shapes in
the research report (`/workspace/tmp/pharos-hitl-research-2026-11-12/REPORT.md`
§3.1, JSON (c)) are explicitly **constructed from the 0.167.0 JSON schema**
("values fake"), and the existing mapper tests in
`rust/crates/pharos-hitl/src/provider_questions.rs` are hand-written from that
schema. Promoting either to a golden fixture would fake provenance, so this
directory intentionally has **no `.json` fixture**; the replay test treats this
as pending and never invents a frame.

Known CLI version for the upcoming live capture: **Codex CLI 0.167.0**
(`codex_hitl_live.rs` asserts `0.167.x`). The live Codex approval round-trip is
already gated on `PHAROS_RUST_SESSION_HITL_LIVE=1`; a future live run should
persist the real request/response frames here as
`<cli-version>/{question-single,question-free,question-secret,approval-request}.json`
with a `manifest.json` (capture origin, date, redactions) and
`SECRET_ANSWER_PLACEHOLDER` for any secret answer, then bless
`docs/providers/CAPABILITIES.md`.

Until then Codex cells stay `unit`, never `golden`/`live`.
