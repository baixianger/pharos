# Phase-3c replay fixtures (provenance)

These fixtures extend the Phase-3b replay fixture shape (`sessions`, `history`, `progress`,
`config`, `interactions`, `home`, `name`, `events`) with the Phase-3c replay keys from
`work/phase-3c/DESIGN-3C.md` §3.2:

```
surface:        {[sessionId]: SessionSurface}            // Phase-2 contract JSON, verbatim
trees:          {[sessionId]: {[absoluteDir]: FileTreePage}}
contents:       {[sessionId]: {[artifactId]: {content?: {text|base64, contentType}, diff?}}}
images:         {[sessionId]: {[imageId]: {base64, contentType}}}
commandOutputs: {[sessionId]: {[commandId]: CommandOutputPage}}
terminalOutput: {[sessionId]: {[streamId]: string}}      // WS terminal attach bytes
surfaceEvents:  {[sessionId]: SurfaceStreamFrame[]}
```

They are consumed only through `globalThis.__PHAROS_REPLAY__` by
`webui-build/scripts/replay-server.mjs` (box evidence screenshots; no product code path).
Every fixture is validated by `Tests/WebCanvas/surface-fixtures.test.mjs`.

**No content is invented.** Every vendor-provided `surface` section/capability is
byte-identical to the real Phase-2 expected-contract snapshot it cites (the test enforces
this). The only additions are explicitly documented in `provenance.surfaceAdditions` /
`provenance.capabilityOverrides`: a real **host-derived `git` section** produced by the
Phase-2 adapter host probe (`pharos-surface-probe`, badged `derived`) — see "Host-derived
git probe" below. Tree listings are real `os.scandir()` listings of the capture workspaces
(`size` from `stat`). Artifact bytes are read from the captured workspace files. Diffs are
verbatim real captured diff frames. Command/terminal output text is the real captured full
output bytes; totals match the contract's `outputBytes`. Where a capture has no data, the
map is empty and the provenance says so (`images`, `surfaceEvents`) — nothing is synthesized.

Build script (box-only, not shipped):
`/workspace/tmp/pharos-dsh-right-panel-2026-11-13/work/phase-3c/fixtures/build-fixtures.py`.

## `dsh-surface.json`

| key | real source |
|---|---|
| `sessions`, `history`, `progress`, `config`, `interactions` | Phase-3b `fixtures/dsh-rich.json` (real dsh `session/follow` capture `live/phase-3b-wire/wire-rich.json`, session `session-fd9a461c-ebf4-4e1b-83c4-421c320316cb`) |
| `surface` | `rust/crates/pharos-session/tests/fixtures/surface/dsh-fd9a461c.expected.json` (verbatim; real dsh surface contract: terminal with 5 retained commands, artifacts `report.md`, todos, plan, model, contextUsage, sessionStatus, projectTree) + the documented host-derived `git` addition (below) |
| `git` (added) | host-derived real probe of `live/dsh-web/scratch/ws` (see "Host-derived git probe"); capability is `derived`, payload badged `derivedFrom` |
| `trees` | real listings of `live/dsh-web/scratch/ws` (root), `…/.git`, `…/src` |
| `contents` | `call_e7f896a32c314052aa10cf89` → real `live/dsh-web/scratch/ws/report.md` (815 bytes, written by that real dsh `write` call); `hasDiff:false`, so no diff |
| `commandOutputs` | full outputs of the 5 real `bash` calls in `live/dsh-web/sessions/session-fd9a461c-….jsonl` (`tool/result` texts; 460/213/107/96/75 bytes = the contract's `outputBytes`) |
| `terminalOutput` | those same real output bytes, keyed by the contract's retained stream ids |
| `images` | `{}` — no image bytes were captured for this session |
| `surfaceEvents` | `[]` — no live `pharos-web` surface stream was captured (the snapshot is the source) |

## `dsh-surface-second.json`

Same construction for the second real dsh session
`session-02949117-b7ce-4266-9c5e-f18e9295c4f6`: base Phase-3b `fixtures/dsh-second.json`;
surface verbatim from `dsh-02949117.expected.json` (terminal 1 command, artifact `hello.txt`,
no plan/todos); trees from the same capture workspace; `contents` = real
`live/dsh-web/scratch/ws/hello.txt`; command output = real 52-byte `git status --short`
result from its captured JSONL. Useful for session-switch / narrower-capability checks.

## Host-derived git probe (R2.5 priority 3)

The captured vendor snapshots carry no `git` payload (dsh/codex report a `git` capability
but no state for these sessions), so every dsh/codex fixture gets a **real host-derived**
section produced exactly like the Phase-2 adapter host probe
(`rust/crates/pharos-surface-probe/src/git.rs`): run the command below, parse the
porcelain-v2 output into `GitSection`, set `derivedFrom`, and change the capability to
`derived` with a reason. `provenance.git` records the exact command + verbatim stdout used
(the test re-parses that stdout and asserts `derivedFrom` is set, `branch`/`upstream`/
`ahead`/`behind` only when the probe reports them, and the changed/staged/untracked
counts); no ahead/behind is invented when there is no upstream.

`dsh-surface.json`, `dsh-surface-second.json` — same real workspace `live/dsh-web/scratch/ws`:

```
$ git -C /workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/dsh-web/scratch/ws status --porcelain=v2 --branch
# branch.oid 087044575058a158653d801147f71b8bba0f931f
# branch.head master
1 .M N... 100644 100644 100644 99150da674a01097ae4686b152cd35c99577c88d 99150da674a01097ae4686b152cd35c99577c88d notes.txt
1 .M N... 100644 100644 100644 4693ad3cf8b0903b98497fb89b8b524fbf1b93f4 4693ad3cf8b0903b98497fb89b8b524fbf1b93f4 src/app.py
? hello.txt
? report.md
? scratch-untracked.txt
[exit 0] -> branch=master, no upstream/ahead/behind, changed=2, staged=0, untracked=3
```

`codex-surface.json` — real workspace `live/codex/scratch`:

```
$ git -C /workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/codex/scratch status --porcelain=v2 --branch
# branch.oid 3370a6ed08504a07b14c99d92e4afd84176c135e
# branch.head master
? notes.md
[exit 0] -> branch=master, no upstream/ahead/behind, changed=0, staged=0, untracked=1
```

Stored payload shape (camelCase `GitSection`; absent fields are omitted, never faked):
`{revision, updatedAt, source, isRepo, worktree, branch, upstream?, ahead?, behind?,
statusPorcelain, changed, staged, untracked, derivedFrom}`.

`cursor-surface.json` intentionally has **no** git payload: its real contract capability is
`unsupported` ("no structured git state in ACP"), so it keeps the capability contrast.

## `codex-surface.json`

| key | real source |
|---|---|
| `sessions`, `history`, `progress`, `config`, `interactions` | Phase-3b `fixtures/codex-real.json` (real `live/codex/app-server-events.jsonl` capture). Its session id was retargeted to the contract snapshot's real thread id `01a1d212-3f12-7360-968a-244a72d293a1` (the Phase-2 expected snapshot was produced from the second real app-server capture `app-server-events-2.jsonl`) so surface/history/trees share one id. |
| `surface` | `rust/crates/pharos-session/tests/fixtures/surface/codex-app-server-2.expected.json` (verbatim: artifacts, contextUsage, cost, mcpServers, model, projectTree, sessionStatus, terminal — all real payloads preserved) + the documented host-derived `git` addition (below) |
| `git` (added) | host-derived real probe of `live/codex/scratch` (see "Host-derived git probe"); capability is `derived`, payload badged `derivedFrom` |
| `trees` | real listings of `live/codex/scratch` (root), `…/.git` |
| `contents` | `exec-ec758d4b-5c1f-4e2d-834a-43522d5e2809` → real `live/codex/scratch/notes.md`, plus **verbatim real captured diff** from `live/codex/app-server-events-2.jsonl` `method=turn/diff/updated` (the real add of `notes.md`); `hasDiff:true` |
| `commandOutputs` / `terminalOutput` | real `commandExecution` `aggregatedOutput` of `exec-bbe39845-…` from `app-server-events-2.jsonl` (187 bytes = contract `outputBytes`) |
| `images`, `surfaceEvents` | `{}` / `[]` (none captured) |

Capability contrast: `documents` + `preview` are `unsupported`, `todos` `unverified`,
`chrome` `unsupported`; the fixture carries no payloads for them.

## `cursor-surface.json`

| key | real source |
|---|---|
| `sessions`, `history`, `progress`, `config`, `interactions` | Phase-3b `fixtures/cursor-real.json` (real `live/cursor-acp/acp-events.jsonl`; session id `e16c0ec9-…` already matches the contract snapshot) |
| `surface` | `rust/crates/pharos-session/tests/fixtures/surface/cursor-acp.expected.json` (verbatim) |
| `trees` | real listings of `live/cursor-acp/scratch` (root), `…/.git` |
| `contents` | `call-5af45091-…_0` → real `live/cursor-acp/scratch/hello.txt`, plus the **verbatim real captured** `diffString` from `live/cursor-acp/print-stream.jsonl` (`editToolCall.result.success.diffString`, the real hello.txt edit); `hasDiff:true` |
| `commandOutputs` / `terminalOutput` | real `rawOutput.stdout` of the captured `git status && pwd` edit/exec call (261 bytes = contract `outputBytes`) |
| `images`, `surfaceEvents` | `{}` / `[]` (none captured) |

Capability contrast: `git`, `goal`, `documents`, `preview` are `unsupported`; `terminal`,
`projectTree`, `artifacts`, `model`, `sessionStatus` are the only payloads — the files/tree
tab is present but there is no git tab, unlike dsh/codex.

## Honest gaps

- `src/app.py` is listed in the real captured tree page and its bytes are known from the
  captured `read` tool result, but it is **not** an artifact in the real expected surface
  snapshot (`dsh-fd9a461c.expected.json` lists only `report.md`). It therefore has no
  `contents` entry: the replay contract serves content by `artifacts.items[].id`, and adding
  a fake artifact for it would violate capability/data honesty. The same applies to
  `README.md`, `notes.txt`, `scratch-untracked.txt` and the codex/cursor `seed.txt`.
- No image bytes and no live `pharos-web` surface-stream frames were captured for these
  sessions, so `images` is `{}` and `surfaceEvents` is `[]` (honest absence).

## Not included

- `claude-surface.json`: the Phase-2 `claude-init.expected.json` contract exists (init-only
  capture: `contextUsage`/`cost`/`model`/`mcpServers`/`projectTree`/`sessionStatus`, with
  `lastError: authentication_failed`), but there is no real Claude *session* capture to pair
  with it for `sessions`/`history`, and inventing one would violate the honesty rule. The
  capability contrast is already covered by codex (no documents/preview/todos) and cursor
  (no git/goal/documents/preview).
