# PENDING — Cursor ACP golden fixtures

**Status: no real captured native frame exists in this workspace.**

The `cursor/ask_question` / `session/request_permission` shapes in the research
report are derived from Cursor's published ACP docs and are explicitly
**not captured wire frames** (REPORT §5.1: "Envelope details beyond the
documented payloads remain unverified"). The mapper tests in
`provider_questions.rs` are hand-written from that documentation. This
directory therefore has **no `.json` fixture**; the replay test skips it and
does not fake a capture.

Known CLI version for the upcoming live capture: **cursor-agent
`2026.11.10-731fb78`**. A live run with `--session-adapter cursor-acp` should
persist the real frames as
`<cli-version>/{question-single,question-multi,approval-request}.json` plus a
`manifest.json`, then bless `docs/providers/CAPABILITIES.md`.

Cursor ACP and Cursor argv stay separate directories: the argv transport has no
request/reply channel at all (see `../cursor/PENDING.md`).
