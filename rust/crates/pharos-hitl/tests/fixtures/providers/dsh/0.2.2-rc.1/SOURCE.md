# Golden native frames — dsh 0.2.2-rc.1

Real DeepSeek Harness capture from a live `dsh --profile web --no-open --host
127.0.0.1 --port 3091` session on 2026-11-12 (Europe/Copenhagen). The capture is
described in `/workspace/pharos/2026-11-12_dsh-real/NOTES.md`; these fixtures
are the exact `frame` values from the redacted inventory at
`/workspace/pharos/2026-11-12_dsh-real/logs/native-frame-inventory/`.

- Source captures: `/workspace/pharos/2026-11-12_dsh-real/logs/dsh-web-ws.jsonl`,
  `/workspace/pharos/2026-11-12_dsh-real/logs/dsh-web-ws-round2.jsonl`.
- Model: `opencode-go/deepseek-v4.1-flash`; session
  `session-a00e0d8d-2153-47fb-9501-6874726ce02c`.
- CLI version: **dsh 0.2.2-rc.1**.
- Machine-readable per-file metadata (source line, native event, projected HITL
  kinds): `manifest.json`.

## Redaction

The upstream capture was already redacted before extraction: the `TEST_API_KEY`
question text ends in `<redacted>` and no answer value appears in any stored
frame. The `api_key` question is a **free-text** question, not a provider
secret — do not relabel it as `secret`. Any normalized *secret answer* is
replaced with `SECRET_ANSWER_PLACEHOLDER` (`•••• provided`); no fixture contains
a real token or password.

## Refresh procedure

When the supervisor's live E2E captures new frames, replace/add a
`<new-cli-version>/` directory (never mutate an old version in place), add a
`manifest.json` with the capture origin + date, then run:

```
PHAROS_BLESS_CAPABILITIES=1 cargo test -p pharos-hitl --test capabilities_doc
cargo test -p pharos-hitl --test provider_fixtures
```

The normal `cargo test --workspace` gate replays every fixture through the
provider mappers; the generated `docs/providers/CAPABILITIES.md` marks a dialog
kind `golden` only when a real captured frame exists.
