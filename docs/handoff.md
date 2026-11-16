---
summary: Managed OpenCode 2.x and DSH servers support lazy tmux ownership and same-session reconnection; ownership crash reconciliation and several provider-specific cases remain open.
---

# Session handoff — 2026-11-16

## Current state

The previous mixed Sessions, Threads and Machines workspace was committed without pushing. Follow-on commits added the design, locking and PID/start-time ledger, private tmux worker, DSH integration and default OpenCode 2.x HTTP integration. `opencode-acp` retains the former ACP path. See `docs/2026-11-16_http-agent-server-design.md` and `docs/BACKEND-MATRIX.md` for protocol details and known limits.

Private real-provider probes used isolated temporary homes and random permitted ports, never the user's DSH Host or protected ports. DSH and OpenCode resumed the same native session after a Pharos restart and after the test-owned server was killed. Real OpenCode approval, queued follow-up, form answer and termination during approval were exercised: the interrupted turn remained unknown, the approval was withdrawn, and the previously unsent queue item completed after recovery. A health timeout was tested against a simulated endpoint only. Artifacts are under `internal/evidence/2026-11-16_managed_dsh_kill_live.json`, `2026-11-16_managed_opencode_live.json`, `2026-11-16_opencode_http_approval.json`, `2026-11-16_opencode_http_question_v2.json`, `2026-11-16_opencode_http_inflight_kill_v2.json`, and `2026-11-16_managed_health_timeout_probe_v2.json`.

## Remaining work

- Safe startup-crash reconciliation: `start.pending` with no healthy ledger currently fails closed; worker death with a surviving provider process also requires safe identity reconciliation. Do not delete the marker, signal a PID or adopt a process solely by port.
- OpenCode HTTP supports 2.x only; configurable named HTTP instances are not implemented (both integrations use their default instance). Custom/free-text options and complex fields need implementation and real verification; form cancellation passed a real 2.2.4 test; interaction metadata still reports ACP transport. Use `opencode-acp` when required.
- DSH workspace-write blocked a real write outside the workspace and system temporary directory and requested approval; the first approval attempt failed because its reply shape was wrong. The corrected mapping passed a real approval and queued-follow-up retest (`internal/evidence/2026-11-16_dsh_managed_approval_real_outside_fixed_v3.json`); a real server exit during DSH approval also withdrew the card, recorded the turn unknown and recovered the queued follow-up (`internal/evidence/2026-11-16_dsh_http_inflight_kill_v2.json`). Test a real provider health hang if safely reproducible; do not represent the simulator as a real test.
- Do not access or alter the user's DSH Host on 3080, its token, IPC socket, or login; never use 8787 or 18791. Never log credentials. Use the credential registry and isolated per-test homes.
- Final check logs from this session are in `internal/evidence/2026-11-16_http_final_*`, `2026-11-16_http_host_web_tests.log` and `2026-11-16_http_host_swift_*`. Verify their completion before claiming a pass. The ignored evidence files are local and are not carried by Git.
