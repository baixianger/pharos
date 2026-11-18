---
summary: Sessions API 收尾证据独立保留；当前协作迁移接续至 Channel 加 Thread 专项交接，不重开 Sessions 和 Machines 的其他工作。
---

# Session handoff — 2026-11-17

Current collaboration work: [Channel + Thread handoff](handoff-channels-threads.md). Its new scope includes affected CLI/Web/Swift consumers; this Sessions closeout and its acceptance limits remain unchanged.


Current Machines core/API pickup: [handoff-machines.md — next-agent work list](handoff-machines.md#next-agent-work-list). It records the uncommitted implementation, prioritized remaining tasks, acceptance evidence and scope boundaries. This file retains the separate Sessions closeout; Threads remains in [handoff-threads.md](handoff-threads.md).

## Scope and ownership

The goal remains connecting the major Agents through the agreed Sessions contract, using T3 Code as the baseline and making only necessary local improvements. The inspected T3 revision is `b0f0c44d228552eb1ce3d43f21b0272ce5fc985f`. Do not build another scheduler/runtime, extend complex forms speculatively, or exhaustively test extreme crash timings. The user explicitly authorized testing with the current Claude login. Preserve the broad inherited WIP and the other owner's Threads-plan changes. No commit or push has been made; complete regression gates have not passed.

DSH/OpenCode HTTP services are direct Pharos children, not tmux servers. The implementation includes guarded startup, instance locks, authenticated/version-specific health, private identity ledgers and recovery of the same native session. Only verified Pharos-owned processes may be stopped. Never touch the user's DSH host/home/token/IPC or ports 3080, 8787 and 18791. See `docs/2026-11-16_http-agent-server-design.md` for the contract and `docs/BACKEND-MATRIX.md` for per-provider evidence.

## Final user scope and API closeout

The final instructions narrowed this pass to iterating every Session endpoint consumed by web and Swift. UI is another task; do not resume native/browser testing or fix the shared DSH approval display as part of this closeout. The user asked to stop when the API pass was finished. [The API audit](2026-11-17_session-api-audit.md) and `internal/evidence/2026-11-17_session-api-coverage.json` enumerate all **56 method/path pairs**, each with a recorded response/WS frame. Route coverage is not a claim that all providers support all operations.

Fresh validation: HTTP **204 pass** (152 library + 52 integration); Swift ClientKit **64 executed, two existing skips, no failures**; WebCanvas **181 pass**. Logs: `internal/evidence/2026-11-17_session-api-{http,swift-client,web-contracts}.log`. Positive rich-surface and interaction contracts include explicit seeded/fake tests, distinguished from real providers in the report. The existing wider ownership/mesh/WebKit environment-denied gates remain open and were not rerun.

Real private-backend evidence: `internal/evidence/2026-11-17_session-api-41998113/result.json` and `2026-11-17_session-api-5a84c733/result.json`. Both handles exited and record `owned_pharos_exited=true`. Directory/mkdir/worktree discovery, session identity, attachment bytes, local Git commit, live event WS, queue CRUD and revive checks passed. The first real Claude question failed with **OAuth session expired and could not be refreshed**, so fresh provider completion is not accepted. The second probe mistakenly expected blank text to validate before dispatch; it instead reached Claude and also failed authentication. That event began draining a retained queued item; its cancellation returned 409 in_flight. Outcome remains unconfirmed after shutdown; never replay it automatically. The report preserves the first probe’s SHA/header measurement errors and corrects their interpretation.

Claude explicitly reports unsupported mid-session config changes, Steer, Stop and archive/restore/delete lifecycle. Attachment storage is separate from its unsupported delivery capability. Publishing/deletion endpoints were exercised only through guards; no external push/PR or successful deletion occurred. These are acceptance limits, not silently skipped passes. No product source was changed during this API audit and no repository commit/push was made.

UI finding retained separately: `internal/evidence/2026-11-17_native-approval-e4955ccc/result.json` shows a real pending Bash approval and absent markers. Native UI remained on Sending message without an approval card. No approval was answered. The app was normally quit (CUA confirmed exit); the private backend reached its bounded lifetime and exited. Source inspection found that the shared gateway handles only turnCompleted/sessionUpdated and does not call its HITL publisher on new interaction events; this is an unimplemented UI follow-up, not an API fix. Ego CLI failed before a TaskSpace existed; Safari returned WebKitErrorDomain:101. Neither tool failure establishes an API failure.

## Latest implementation

- Native creation now uses the existing WebCanvas dialog. `SessionCreationViewModel.swift` owns its state and calls the new narrow ClientKit discovery, directory, mkdir, worktree and session-creation methods. `PharosMainShellView` handles its existing commands and selects the returned session. Same-name ACP/OpenCode instances retain their provider and instance; local instances are not offered for a different host. Errors remain in the dialog. Directory query values preserve spaces and `&`.
- The native HTTP client now loads `workspace.html` from its configured backend. The DSH center uses its page origin for HTTP/WS; the previous `file://` page allowed native sidebar creation but left the center disconnected. Native navigation, messages and file-panel requests remain restricted to the configured workspace page. Bundled resources remain the fallback for mock/test clients.
- The stock DSH `session/prompt` envelope is `{request:{sessionId,requestId,mode,content}}`. The gateway previously read the outer object and sent `/sessions/undefined/messages`. It now reads the real envelope, preserves request identity and Queue/Steer mode, and explicitly rejects unsupported content. Locked frontend dependencies were synced and the existing client rebuilt; web and packaged app.js are equal. No vendored DSH source was edited.
- Real screen readback found that the transcript mapper discarded `assistantText` whenever `parts` contained only the known user prompt. The existing fallback now retains real assistant text when no text part is present, preserving the user prompt and avoiding duplicates for rich adapters. A red/green regression and a read-only native reopen prove the correction; no provider message was replayed.
- Previous corrections remain: per-session Claude processes and live question correlations; stderr backpressure avoidance; Finder CLI discovery; the existing `parking_lot::FairMutex` prevents waiting turns starving human-question polling. The server borrower-count fix gives each final release its full idle period. A short-timer regression proves that correction; a fresh real 30-second lifecycle remains unverified here.

## Real native probe and its limits

`internal/evidence/2026-11-17_native-ui-c7099add/` retains a test-only current-build app and private backend data. CUA opened the existing dialog, selected Claude and Safe permissions, navigated to this exact directory's `workspace`, and created `claude-1`. After the origin and prompt corrections, the native Send action produced exactly one completed real Claude turn with `PHAROS_NATIVE_CLAUDE_OK`. Inspect `after-ui-send.json`, not just the observation summary. The real native ID is `bea74095-704d-4050-adff-2e6da08e98eb`. The earlier 404 created no turn; do not resend the completed marker.

CUA initially returned `cgWindowNotFound` while inventory still reported the probe app running. Activity Monitor confirmed the exact probe executable path before normal Quit; the empty process filter confirmed its exit. Reopening by bundle ID then revealed a real display defect: only the user message and Completed status appeared. After the fallback correction, a further read-only reopen visibly showed the separate assistant reply `PHAROS_NATIVE_CLAUDE_OK` and `1 turns 1 steps`. Final normal Quit was confirmed by CUA inventory (`isRunning=false`). Inspect `observations-final.json`, the manually transcribed `screen-readback.ax.txt`, and the CUA screenshot in this conversation alongside the actual persisted `after-ui-send.json`. The earlier `observations.json` preserves the unverified intermediate state.

Both private backend handles are terminal; `runtime-result.json` and `readback-result.json` confirm exit and the unchanged single completed turn. The installed app was not replaced. A long first CUA launch outlived the original probe server's configured lifetime; its terminal handle/exit artifact were inspected before restarting the private endpoint. `build-hashes.json` describes the retained probe binaries; `Pharos-file-origin` preserves the earlier failing binary.

Earlier real Claude probes prove two-session context isolation, unchanged native IDs across Pharos restart, concurrent reversed answers and automatic Queue follow-ups. `2026-11-17_claude-approval-live.json` proves tool allow/reject decisions through HTTP with actual file effects and queued replies; decisions came from the bounded test driver. `2026-11-17_claude-exit-live-v2.json` proves idle and question-waiting CLI exits recover the original ID/context, withdraw stale questions, retain an unknown interrupted turn without replay and complete pending work after new input. Preserve the failed first exit/question probes. These are Sessions results, not Threads acceptance.

## Current verification

Logs are under `internal/evidence/` unless specified.

| Check | Result |
| --- | --- |
| Native creation/origin request tests | Five pass, covering provider/instance identity, host changes, specific errors, mkdir/query paths, worktree fields and backend page URL. `2026-11-17_native-creation-final.log`. Initial red: `2026-11-17_native-creation-red.log`; directory red: `2026-11-17_native-creation-directory-red.log`. |
| Stock DSH prompt regression | Red sends `/sessions/undefined/messages`; corrected route, request ID, mode and content checks pass. `2026-11-17_native-dsh-prompt-red.log`, `2026-11-17_native-final-webcanvas.log`. |
| Reply rendering regression | `2026-11-17_native-reply-render-red.log` drops the real reply; after correction the final native screen visibly shows it once. |
| WebCanvas | 181 pass after the last mapper correction: `2026-11-17_native-reply-render-webcanvas.log`. |
| Swift build | Pass for the final resources: `2026-11-17_native-render-final-swift-build.log`. Full Xcode is selected per command and nested SwiftPM sandbox disabled; no global toolchain settings changed. |
| Full Swift tests | `2026-11-17_native-final-swift-test.log`: app 58 pass; the same four `WorkspaceWebViewPortTests` fail with nine assertions after WebKit/GPU/LaunchServices sandbox-extension denials. Client 64 executed, two pre-existing skips, no failures. |
| Full Rust tests | `2026-11-17_native-final-rust.log`: 744 pass, the same 15 failures in six targets. Four ownership tests cannot run `ps`; eleven mesh/iroh tests cannot create the AF_ROUTE network monitor. These are failures, not skipped passes. |
| Rust format/strict Clippy | Latest Rust source is unchanged since the passing `2026-11-17_entrypaths-fmt.json` and `2026-11-17_entrypaths-clippy.json` checks. |

Handwritten-source diff checks pass. The rebuilt minified app.js contains whitespace inside generated dependency literals that `git diff --check` flags; those generated bytes were not manually stripped. All source/packaged assets remain paired.

## Remaining queue

1. This pass is stopped at the user-requested API boundary. UI approval/Queue display belongs to a separate task. The 56-route audit is complete, with the explicit unsupported/guard/provider-authentication limits above. Never replay completed or unconfirmed probe turns.
2. Broader major-agent acceptance remains incomplete: fresh Claude completion needs restored authentication, and remote/provider-specific gaps remain in the capability matrix. UI is explicitly outside this pass. Threads work remains separately owned; do not claim Sessions results close it.
3. Rerun the environment-denied ownership/mesh/WebKit checks in a suitable execution environment. Even escalation here denied `ps` and AF_ROUTE. Commit only after the required gates pass; never push.
4. Real direct-server idle/shutdown and identity-race acceptance remains open. Real DSH and OpenCode lifecycle/approval/queue evidence is indexed in the compatibility matrix; controlled hang/startup fixtures do not prove every live crash boundary.

Real conditional-form extensions, additional numeric/boolean schema cases and exhaustive extreme-failure probes are deferred by the user's scope. Existing OpenCode multi-instance/server-scoped form and external-link evidence remains in the compatibility matrix. Preserve unknown interrupted work and old failures rather than blindly replaying them.
