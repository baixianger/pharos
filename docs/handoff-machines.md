---
summary: Machines core/API acceptance is complete at3645b6d: embedded Magpie native Sessions and quotas,935Rust passes and49real two-Mac checks; no Magpie installation required; UI and user-app deployment stay deferred.
---

# Machines core/API handoff — 2026-11-18

## 待你决定

后续是否补做 Claude 原生订阅登录、两台远端 AGY 账号/网络正常后的真实额度验收？当前接口如实返回不可用，没有改动账号或替用旧 Magpie 缓存。本轮核心实现和真实双机恢复验收已完成；这些账号环境限制不算已通过的真实额度读数。

## Coffee-sized result

- **Finished:** Pharos directly embeds Magpie's useful Session discovery/resume metadata and native quota implementations. No machine needs a separate Magpie installation or daemon. Real local Codex/Cursor/AGY quota, cache/restart and native inventory pass; actual mac-mini/mac-air owner reads, native quota, hardware, disconnect, restarts and reconnection pass49/49checks.
- **Fixed:** partial/unavailable source reasons being lost at the remote boundary; cancellation releasing ownership while a helper still ran; future quota timestamps being mislabeled as missing. Failed reproductions and passing regressions remain in the evidence.
- **Open:** native Claude sign-in is unavailable here; remote AGY returned unavailable (mini: sign-in unavailable; air: read failed). AGY quota reports no verified account name/plan, so those stay unknown. Web/Swift/Widget/product CLI UI and installed user-app/default-profile deployment remain deferred.
- **Start here:** review this handoff and the [API/build contract](2026-11-17_machines-core-api.md). Latest code commit is `3645b6df0ad30fd605dd5e0d0cc4803c3d6a5150`; all work is local on `work/channel-thread-core-2026-11-17`, with no push.

## Scope and written queue

The user authorized the remaining Machines **core/API** Goal: persistent identity/registration through existing mesh trust; authenticated selected-owner Sessions/usage/hardware; current discovery; supported authoritative quota sources with truthful unknowns; actual two-machine restart/disconnect/reconnect. The user clarified that suitable Magpie implementations are absorbed into Pharos, with upstream source/contracts/tests part of the evidence and separate Pharos/runtime verification. Missing external Magpie services are not a prerequisite.

1. [x] Persist identity and registration; preserve stable canonical owner IDs and HTTP `local` alias.
2. [x] Authenticate selected-owner reads; isolate peer failures; persist source-preserving cache under endpoint/group/epoch authority.
3. [x] Embed pinned current native Session discovery; preserve tombstones, read-only/resume capabilities and explicit unknown completeness.
4. [x] Embed native Claude/Codex/Cursor/AGY quota adapters, original times, private cache, refresh/failure/cancellation behavior and explicit unsupported/unknown states. Actual available sources are identified below; unsupported credentials are not a fabricated pass.
5. [x] Verify interval hardware and actual two-host source, refresh, disconnect/cache/restart/reconnect/trust behavior.
6. [x] Inspect exact-source test/runtime artifacts, preserve inherited work and commit verified owned implementation. Documentation closeout accompanies the code checkpoint.

No worker scheduler, model gateway/routing, account switch/import/migration, reset/spend/model probe, periodic collection, push, rsync, history rewrite or user-app cutover was added. UI remains outside this Goal. Session/Thread work has separate ownership and acceptance in [handoff-channels-threads.md](handoff-channels-threads.md); this result does not establish cross-host Thread delivery or UI completion.

## Current verified implementation

- **Identity / transport:** reuse existing mesh identity, pairing, trust group and epoch; require an actual allowed endpoint and selected canonical owner. Routing hints never substitute a different authority. Real startup owns only its own endpoint. Source time and last contact are separate; refusal/forgery invalidates authorized caches, while interrupted reads preserve known stale observations.
- **Native Sessions:** Go helper built against Magpie `88b65d7584a542222dd6314298a467375c6823af`, MIT. Private portable policy/cache, account discovery off, read-only SQLite snapshots, no normal Magpie CLI startup/migration or resume action. Seven upstream agent IDs map to the six Pharos providers. Response is capped at2000rows; upstream provider health/completeness remains explicitly unknown. Missing records do not imply authoritative deletion. Transactional schema migration persists authoritative resume/null capability and preserves tombstones across restart.
- **Native quota:** named Claude/Codex Go library sources plus current Cursor0.2.48 and AGY CLI0.1.96 JavaScript modules at community revision `62645eceb78daf84e95e41acb1ddaf02b403daae`, MIT. No broad account discovery followed by output filtering. Codex uses its token as kept; Claude uses native status/profile and noninteractive upstream `/usage`; Cursor uses native read-only token/identity plus quota hook; AGY uses forced direct quota mode, only CLI version inspection and temporary in-memory OAuth renewal, with no prompt/sign-in or native token write. Current plugin implementations are reused rather than retired built-ins.
- **Cache / failure:** ordinary reads use only projected Pharos quota cache. Explicit refresh enters supported native sources. Original times survive passive reads and restart. Transient vendor-read failures retain dated values; unavailable/changed/refused native sign-in clears that source. Invalid/future samples never become usable quota. Account tokens/Session counts remain unknown rather than being inferred from local Session totals. AGY account name/plan remain unknown.
- **Owned work:** source serialization belongs to the blocking work, so cancelling an async caller cannot start overlapping helper/cache writers. Busy reads retain dated snapshots or return explicit unavailable. Unix `waitid(WNOWAIT)` preserves the owned leader PID until process-group cleanup/reaping; timeout and leader-exits-first tests prove descendants cannot leave delayed writes. Existing managed-process guards are unchanged.
- **Hardware:**250ms requested interval over every logical processor's Mach CPU counters, with actual `cpuSampleWindowMs`; strict memory/page-size, GPU range and disk capacity/overflow validation. No persistent sampler or process enumeration.

Normal startup selects native quota readers unless an explicit optional `PHAROS_MAGPIE_URL` gateway is configured. `MAGPIE_NO_ACCOUNTS` is respected. Only a reachable owning host reads its native sources; remote requests do not borrow the caller's account, metrics or Sessions. Legacy platform presence is separate from dated authenticated quota observations.

## Inspected acceptance

Evidence root: `internal/evidence/2026-11-18_machines-core-api/`.

**Final source:** `3645b6d`. `native-agy-verification.json` binds source hashes, manifests, binaries and the following actual results. Formatting, strict workspace/all-target Clippy and the normal backend build pass. **935Rust tests pass,0failed/ignored,15known environment filters,90harnesses.** The15restricted local netmon/managed-PID cases remain explicit; they were not bypassed. Actual paired Iroh works on the two remote Macs.

**Normal native quota API:** `native-quota-api/owned-d9e95a9c5c66/result.json`,10/10checks. Fresh actual Codex1window, Cursor3windows and AGY5windows match their private source cache, preserve identity/plan where supplied, retain original times/values on passive reads and after process restart, keep account totals unknown, and use no configured Magpie gateway. Claude is explicitly unavailable. Both owned backends exit0.

**Normal native inventory API:** `discovery-api/owned-native-6c9c2107b7be/result.json`,12/12checks;417records,415stable native matches,7read-only histories. Independent OpenCode SQLite identity, canonical owner, duplicate prevention, tombstone and null-resume persistence pass. Both owned backends exit0.

**Final actual two-Mac replay:** `two-host-acceptance/owned-machines-20261118-223704-a193ff2d/result.json`, **49/49checks**. Native inventory matches557mini /439air records. Mini has actual Codex/Cursor quota; air has actual Cursor quota; both default Magpie gateways are absent. Source identity/plan/windows/time and exact owner quota transport match. CPU intervals and independently queried OS totals, refresh, disconnect, durable caller cache/restart, owner restart, reconnect, stable pairing/identity, actual unpaired endpoint refusal and original remote worktree preservation all pass. All four owned backend generations exit0; no cleanup error. This is process disconnect/reconnect of owned real backends, not a Wi-Fi/firewall change or user-app cutover.

Final normal backend SHA256: `e175ccc387eb02ea35ad20742f99da54ec9817dedf5e7eea88c57c320f2627f6`. Go reader SHA256: `f1289298538e21016cd93a943e1c43e186a5662798e1c8d8a9afb58d209d5053`. The JS manifest records every pinned library/adapter hash.77unrelated inherited WIP paths and1241frozen UI/client files match their baselines.

**Upstream and owned evidence are distinct:**24earlier native format/consent tests,8snapshot-enabled format groups,6selected Go quota/no-model/freshness tests,55Cursor quota/team tests through a documented Node assertion import adapter with original offline guard, and5unmodified AGY direct quota/auth tests were actually run. Current owned JS bundle has6passing source/cache/path tests; Go policy/provider/cache/snapshot tests pass before build. Source inspection alone is not a test pass. The original assertion-adapter, timestamp-parser and physical-reason failures are preserved.

## Commits and recovery

Key native checkpoints: `6c10e24` pinned metadata helper; `769d617` discovery/resume persistence; `fbee3bb` partial owner reasons; `6d85be1` native quota without service dependency; `7e742cd` cancellation ownership/unavailable reasons; `3645b6d` current AGY direct quota and generic JS bundle. Prior identity/owner/hardware commits and raw evidence remain intact. No history rewrite or push.

The earlier47/49physical quota result `owned-machines-20261118-220534-94f5b41a` is retained: two failures were undated source reasons overwritten by timestamp validation. Focused red/green tests and the subsequent49/49replays prove the fix. Native cancellation also has an actual failing test before its fix. Reproduction/root-cause/boundary notes: `internal/pitfalls/2026-11-18_native-quota-integration.md` and the earlier Machines/discovery pitfalls.

Do not overwrite inherited work. Preservation baselines: `baseline-wip.json` under this evidence root and `internal/evidence/2026-11-17_channel-thread-implementation/task8-ui-deferred-source-checkpoint.json`. Only this handoff and the linked Machines contract are owned documentation. Credentials for engineering operations go through the central registry; never read denied `~/.ssh/id_*` paths or print key bytes. Identifying runtime evidence stays0600inside0700directories.

## Rebuild / replay

```sh
python3 Scripts/build_magpie_reader.py --source-dir internal/research/magpie --go internal/tools/go1.26.8/bin/go
python3 Scripts/build_magpie_quota_js.py --source-dir internal/research/magpie-plugins
/Users/baixianger/.cargo/bin/cargo build --locked --manifest-path rust/Cargo.toml -p pharos-web
```

Both builders use immutable Git objects, retain licenses/notices/provenance and require no Magpie installation. The Go helper and JS bundle live beside the backend; Node.js is required for the JS sources. This replaces the earlier Cursor-only builder/output name. The private projected JS cache path is retained across that rename. `PHAROS_MAGPIE_READER` / `PHAROS_NODE` can select valid explicit local paths. A missing optional source is unavailable rather than another owner's data.

Replay scripts: `internal/tests/native-quota-api-acceptance.py`, `internal/tests/magpie-native-api-acceptance.py`, and `internal/tests/machines-two-host-probe/run_acceptance.py --native-quota`. Frozen full command/filter list: `native-agy-final-command.json`. Build the normal backend again after workspace/all-target tests before freezing its hash, because Cargo feature unification can replace the executable. Probes use new owned profiles and process handles, read real native sources, retain private evidence and stop only their own backends. No default app/profile deployment or UI acceptance is implied.
