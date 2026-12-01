#!/usr/bin/env python3
"""Pharos Provider Regression Framework.

Targeted offline & opt-in live regression runner driven by
`docs/providers/regression-matrix.json` and `docs/providers/live-evidence.json`.

Design rules:
- Default mode is strictly `offline` (no live model calls; owned test/build artifacts only).
- Live probes require explicit `--mode live --confirm-live` (or
  `PHAROS_LIVE_REGRESSION=1`), run against isolated owned temporary directories,
  inspect actual assistant text, terminal status, native session identity, and
  owned server exit, and never treat HTTP 200 alone as acceptance.
- Clearly separates: passed, failed, skipped, blocked, not_run, unknown.
- Supports machine-readable before/after upgrade comparison (`compare`) that
  maps regressions directly to impacted implementation files.
- Includes `verify-detection` to prove regression/mutation detection catches
  incompatible upgrades and dishonest matrix edits.
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import platform
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
MATRIX_PATH = REPO_ROOT / "docs" / "providers" / "regression-matrix.json"
LIVE_EVIDENCE_PATH = REPO_ROOT / "docs" / "providers" / "live-evidence.json"
RUST_MANIFEST = REPO_ROOT / "rust" / "Cargo.toml"
DEFAULT_OUTPUT_ROOT = REPO_ROOT / "internal" / "evidence" / "provider-regression"

STATUS_VALUES = ("passed", "failed", "skipped", "blocked", "not_run", "unknown")


def resolve_cargo() -> str:
    env_cargo = os.environ.get("CARGO")
    if env_cargo and Path(env_cargo).is_file():
        return env_cargo
    for cand in (
        shutil.which("cargo"),
        str(Path.home() / ".cargo" / "bin" / "cargo"),
    ):
        if cand and Path(cand).is_file():
            return cand
    return "cargo"


def git_head() -> str:
    try:
        return subprocess.check_output(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=REPO_ROOT,
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
    except Exception:
        return "unknown"


def source_identity() -> dict[str, Any]:
    """Keep dirty-tree runs distinguishable from the same committed baseline."""
    identity = {"runnerSha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
                "matrixSha256": hashlib.sha256(MATRIX_PATH.read_bytes()).hexdigest()}
    try:
        identity["commit"] = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=REPO_ROOT, stderr=subprocess.DEVNULL,
            text=True).strip()
        diff = subprocess.check_output(["git", "diff", "--binary", "HEAD"], cwd=REPO_ROOT)
        identity["trackedDiffSha256"] = hashlib.sha256(diff).hexdigest()
        untracked = subprocess.check_output(
            ["git", "ls-files", "--others", "--exclude-standard", "-z"], cwd=REPO_ROOT)
        identity["untrackedFiles"] = {
            name: hashlib.sha256((REPO_ROOT / name).read_bytes()).hexdigest()
            for name in untracked.decode().split("\0") if name
            and (REPO_ROOT / name).is_file() and not (REPO_ROOT / name).is_symlink()}
    except (OSError, subprocess.CalledProcessError) as exc:
        identity["error"] = type(exc).__name__
    return identity


def load_json(path: Path) -> dict[str, Any]:
    with path.open("r", encoding="utf-8") as fh:
        return json.load(fh)


def extract_version_token(raw: str) -> str:
    first_line = raw.strip().splitlines()[0] if raw.strip() else ""
    for token in first_line.split():
        cleaned = token.strip(",;()")
        if cleaned.startswith(("v", "V")):
            cleaned = cleaned[1:]
        if (
            cleaned
            and cleaned[0].isdigit()
            and "." in cleaned
            and re.fullmatch(r"[0-9A-Za-z.\-]+", cleaned)
        ):
            return cleaned
    return first_line


def resolve_binary(binary_spec: dict[str, Any] | None) -> str | None:
    if not binary_spec:
        return None
    env_var = binary_spec.get("envVar")
    if env_var and os.environ.get(env_var):
        explicit = os.path.expanduser(os.environ[env_var])
        if os.path.isfile(explicit) and os.access(explicit, os.X_OK):
            return explicit
        found = shutil.which(explicit)
        if found:
            return found
    for cand in binary_spec.get("candidates", []):
        expanded = os.path.expanduser(cand)
        if os.path.isabs(expanded):
            if os.path.isfile(expanded) and os.access(expanded, os.X_OK):
                return expanded
        else:
            found = shutil.which(expanded)
            if found:
                return found
    return None


def detect_versions(
    matrix: dict[str, Any], sidecar: dict[str, Any]
) -> dict[str, dict[str, Any]]:
    results: dict[str, dict[str, Any]] = {}
    sidecar_providers = sidecar.get("providers", {})
    for prov in matrix.get("providers", []):
        pid = prov["id"]
        binary_spec = prov.get("binary")
        baseline = prov.get("baselineVersion")
        le_key = prov.get("liveEvidenceKey")
        sidecar_ver = None
        if le_key and le_key in sidecar_providers:
            entry = sidecar_providers[le_key]
            sidecar_ver = entry.get("liveCliVersion") or entry.get("knownCliVersion")

        if not binary_spec:
            results[pid] = {
                "provider": pid,
                "transport": prov["transport"],
                "binaryPath": None,
                "installed": None,
                "detectedVersion": None,
                "rawVersion": None,
                "baselineVersion": baseline,
                "sidecarVersion": sidecar_ver,
                "driftStatus": "not_applicable",
            }
            continue

        resolved = resolve_binary(binary_spec)
        if not resolved:
            results[pid] = {
                "provider": pid,
                "transport": prov["transport"],
                "binaryPath": None,
                "installed": False,
                "detectedVersion": None,
                "rawVersion": None,
                "baselineVersion": baseline,
                "sidecarVersion": sidecar_ver,
                "driftStatus": "missing",
            }
            continue

        args = binary_spec.get("versionArgs", ["--version"])
        try:
            proc = subprocess.run(
                [resolved, *args],
                capture_output=True,
                text=True,
                timeout=8,
                check=False,
            )
            raw = (proc.stdout or proc.stderr or "").strip()
            detected = extract_version_token(raw) if raw else None
        except Exception as exc:
            raw = f"error: {exc}"
            detected = None

        if not detected:
            drift = "unknown"
        elif not baseline:
            drift = "untracked"
        elif detected == baseline:
            drift = "match"
        else:
            drift = "bumped"

        results[pid] = {
            "provider": pid,
            "transport": prov["transport"],
            "binaryPath": resolved,
            "installed": True,
            "detectedVersion": detected,
            "rawVersion": raw.splitlines()[0] if raw else None,
            "baselineVersion": baseline,
            "sidecarVersion": sidecar_ver,
            "driftStatus": drift,
        }
    return results


def split_csv(value: str | None) -> set[str]:
    if not value:
        return set()
    return {item.strip() for item in value.split(",") if item.strip()}


def filter_checks(
    matrix: dict[str, Any],
    detected: dict[str, dict[str, Any]],
    providers_filter: set[str],
    transports_filter: set[str],
    capabilities_filter: set[str],
    version_filter: str | None,
    mode: str,
) -> list[dict[str, Any]]:
    selected: list[dict[str, Any]] = []
    for check in matrix.get("checks", []):
        tier = check.get("tier", "")
        is_live = tier == "live_probe"
        if mode == "offline" and is_live:
            continue
        if mode == "live" and not is_live:
            continue

        pid = check["provider"]
        transport = check["transport"]
        cap = check["capability"]

        if providers_filter:
            if pid != "all" and pid not in providers_filter:
                continue
            if pid == "all" and mode == "live":
                continue
        if transports_filter:
            if transport != "all" and transport not in transports_filter:
                continue
        if capabilities_filter and cap not in capabilities_filter:
            continue

        if version_filter:
            if pid == "all":
                continue
            info = detected.get(pid, {})
            if version_filter == "bumped":
                if info.get("driftStatus") != "bumped":
                    continue
            elif version_filter == "installed":
                if info.get("installed") is not True:
                    continue
            elif version_filter == "missing":
                if info.get("installed") is not False:
                    continue
            else:
                if info.get("detectedVersion") != version_filter and info.get("baselineVersion") != version_filter:
                    continue

        selected.append(check)
    return selected


def build_cargo_command(check: dict[str, Any], cargo_bin: str) -> list[str]:
    cmd = [
        cargo_bin,
        "test",
        "--manifest-path",
        str(RUST_MANIFEST),
        "-p",
        check["cargoPackage"],
    ]
    target = check.get("cargoTarget", "lib")
    if target == "lib":
        cmd.append("--lib")
    elif target.startswith("test:"):
        cmd.extend(["--test", target.split(":", 1)[1]])
    elif target == "bins":
        cmd.append("--bins")
    test_filter = check.get("testFilter", "")
    if test_filter:
        cmd.append(test_filter)
    return cmd


def parse_cargo_test_counts(output: str) -> dict[str, int]:
    passed = failed = ignored = filtered = 0
    for m in re.finditer(
        r"test result: \w+\.\s+(\d+) passed;\s+(\d+) failed;\s+(\d+) ignored;\s+\d+ measured;\s+(\d+) filtered out",
        output,
    ):
        passed += int(m.group(1))
        failed += int(m.group(2))
        ignored += int(m.group(3))
        filtered += int(m.group(4))
    return {
        "passedTests": passed,
        "failedTests": failed,
        "ignoredTests": ignored,
        "filteredOutTests": filtered,
    }


def run_offline_check(
    check: dict[str, Any],
    cargo_bin: str,
    log_dir: Path,
    version_info: dict[str, Any] | None,
) -> dict[str, Any]:
    cmd = build_cargo_command(check, cargo_bin)
    started = time.monotonic()
    proc = subprocess.run(
        cmd,
        cwd=REPO_ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    duration_ms = int((time.monotonic() - started) * 1000)
    combined = (proc.stdout or "") + ("\n" + proc.stderr if proc.stderr else "")
    log_path = log_dir / f"{check['id']}.log"
    log_path.write_text(combined, encoding="utf-8")
    counts = parse_cargo_test_counts(combined)

    if proc.returncode == 0 and counts["passedTests"] == 0 and counts["failedTests"] == 0:
        # Guard against a filter typo silently matching zero tests.
        status = "failed"
        reason = "cargo test exited 0 but matched 0 tests (filter mismatch)"
    elif proc.returncode == 0:
        status = "passed"
        reason = None
    else:
        status = "failed"
        reason = f"cargo test exited {proc.returncode}"

    return {
        "id": check["id"],
        "provider": check["provider"],
        "transport": check["transport"],
        "capability": check["capability"],
        "tier": check["tier"],
        "status": status,
        "command": " ".join(cmd),
        "exitCode": proc.returncode,
        "durationMs": duration_ms,
        "recordedVersion": version_info.get("baselineVersion") if version_info else None,
        "detectedVersion": version_info.get("detectedVersion") if version_info else None,
        "evidencePath": str(log_path.relative_to(REPO_ROOT))
        if log_path.is_relative_to(REPO_ROOT)
        else str(log_path),
        "reason": reason,
        "details": counts,
    }


def pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        if port in (3080, 8787):
            return pick_free_port()
        return port


def http_json(
    method: str,
    url: str,
    body: dict[str, Any] | None = None,
    timeout: int = 90,
) -> tuple[int, Any]:
    data = json.dumps(body).encode("utf-8") if body is not None else None
    req = urllib.request.Request(
        url,
        data=data,
        method=method,
        headers={"content-type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            try:
                parsed = json.loads(raw) if raw.strip() else {}
            except json.JSONDecodeError:
                parsed = {"raw": raw[:500]}
            return resp.status, parsed
    except urllib.error.HTTPError as err:
        raw = err.read().decode("utf-8", errors="replace")
        try:
            parsed = json.loads(raw) if raw.strip() else {}
        except json.JSONDecodeError:
            parsed = {"raw": raw[:500]}
        return err.code, parsed


def run_live_session_probe(
    check: dict[str, Any],
    prov_entry: dict[str, Any],
    version_info: dict[str, Any],
    log_dir: Path,
    confirm_live: bool,
    allow_version_bump: bool,
    cli_bin: Path,
    live_timeout: int,
) -> dict[str, Any]:
    pid = check["provider"]
    base_result = {
        "id": check["id"],
        "provider": pid,
        "transport": check["transport"],
        "capability": check["capability"],
        "tier": check["tier"],
        "command": None,
        "exitCode": None,
        "durationMs": 0,
        "recordedVersion": version_info.get("baselineVersion"),
        "detectedVersion": version_info.get("detectedVersion"),
        "evidencePath": None,
        "details": {},
    }

    if not confirm_live:
        return {
            **base_result,
            "status": "not_run",
            "reason": "live probe requires explicit --confirm-live or PHAROS_LIVE_REGRESSION=1",
        }

    if not version_info.get("installed"):
        return {
            **base_result,
            "status": "blocked",
            "reason": f"provider binary not installed on this host (provider={pid})",
        }

    if version_info.get("driftStatus") == "bumped" and not allow_version_bump:
        return {
            **base_result,
            "status": "blocked",
            "reason": (
                f"CLI version bump detected ({version_info.get('baselineVersion')} -> "
                f"{version_info.get('detectedVersion')}); pass --allow-version-bump to probe new version"
            ),
        }

    if not cli_bin.is_file() or not os.access(cli_bin, os.X_OK):
        return {
            **base_result,
            "status": "blocked",
            "reason": f"pharos binary missing at {cli_bin}; build with cargo build -p pharos-cli",
        }

    adapter_choice = prov_entry.get("sessionAdapterChoice")
    if not adapter_choice:
        return {
            **base_result,
            "status": "skipped",
            "reason": "provider has no SessionAdapterChoice wired in pharos serve",
        }

    probe_dir = log_dir / f"live-{pid}"
    data_dir = probe_dir / "data"
    workspace = probe_dir / "workspace"
    data_dir.mkdir(parents=True, exist_ok=True)
    workspace.mkdir(parents=True, exist_ok=True)
    server_log_path = probe_dir / "server.log"
    probe_json_path = probe_dir / "probe.json"

    port = pick_free_port()
    env = os.environ.copy()
    if pid == "codex":
        codex_home = probe_dir / "codex-home"
        codex_home.mkdir(parents=True, exist_ok=True)
        env["PHAROS_CODEX_HOME"] = str(codex_home)
    elif pid == "dsh":
        dsh_home = probe_dir / "dsh-home"
        dsh_home.mkdir(parents=True, exist_ok=True)
        env["PHAROS_DSH_HOME"] = str(dsh_home)
        env["PHAROS_DSH_WORKSPACE"] = str(workspace)
    elif pid == "claude" and version_info.get("binaryPath"):
        env["PHAROS_CLAUDE_BIN"] = version_info["binaryPath"]
    elif pid in ("cursor-acp", "cursor") and version_info.get("binaryPath"):
        env["PHAROS_CURSOR_AGENT_EXECUTABLE"] = version_info["binaryPath"]

    cmd = [
        str(cli_bin),
        "serve",
        "--addr",
        f"127.0.0.1:{port}",
        "--data-dir",
        str(data_dir),
        "--session-adapter",
        adapter_choice,
    ]
    started = time.monotonic()
    probe_record: dict[str, Any] = {
        "provider": pid,
        "adapterChoice": adapter_choice,
        "detectedVersion": version_info.get("detectedVersion"),
        "baselineVersion": version_info.get("baselineVersion"),
        "binaryPath": version_info.get("binaryPath"),
        "port": port,
        "marker": None,
        "createHttp": None,
        "sessionId": None,
        "nativeId": None,
        "createNativeId": None,
        "sendHttp": None,
        "turnStatus": None,
        "assistantText": None,
        "markerMatched": False,
        "historyCount": None,
        "historyMatched": False,
        "sessionAfterGetNativeId": None,
        "nativeIdConsistent": False,
        "serverExitCode": None,
        "serverBinarySha256": hashlib.sha256(cli_bin.read_bytes()).hexdigest(),
        "error": None,
    }

    with server_log_path.open("w", encoding="utf-8") as server_log:
        proc = subprocess.Popen(
            cmd,
            cwd=REPO_ROOT,
            env=env,
            stdout=server_log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        base_url = f"http://127.0.0.1:{port}"
        try:
            ready = False
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    break
                try:
                    code, _ = http_json("GET", f"{base_url}/health", timeout=3)
                    if code == 200:
                        ready = True
                        break
                except Exception:
                    pass
                time.sleep(0.3)

            if not ready:
                probe_record["error"] = "pharos serve failed to become healthy"
            else:
                marker = f"PHAROS_REG_{pid.upper().replace('-', '_')}_{uuid.uuid4().hex[:8]}"
                probe_record["marker"] = marker
                create_body: dict[str, Any] = {
                    "workspacePath": str(workspace),
                    "mode": "safe",
                }
                if pid == "agy":
                    create_body["model"] = os.environ.get(
                        "PHAROS_AGY_TEST_MODEL", "gemini-3.8-flash-low"
                    )
                create_code, create_resp = http_json(
                    "POST", f"{base_url}/api/v1/sessions", create_body, timeout=45
                )
                probe_record["createHttp"] = create_code
                if create_code != 200 or not isinstance(create_resp, dict) or not create_resp.get("sessionId"):
                    probe_record["error"] = f"create session failed: HTTP {create_code}: {str(create_resp)[:480]}"
                else:
                    sid = create_resp["sessionId"]
                    probe_record["sessionId"] = sid
                    probe_record["nativeId"] = create_resp.get("nativeId")
                    probe_record["createNativeId"] = create_resp.get("nativeId")

                    prompt = (
                        f"Reply with the exact token {marker} and nothing else. "
                        "Do not run any tools, do not read or write any files."
                    )
                    send_code, send_resp = http_json(
                        "POST",
                        f"{base_url}/api/v1/sessions/{sid}/messages",
                        {"text": prompt, "requestId": str(uuid.uuid4())},
                        timeout=live_timeout,
                    )
                    probe_record["sendHttp"] = send_code
                    if isinstance(send_resp, dict):
                        probe_record["turnStatus"] = send_resp.get("status")
                        assistant = send_resp.get("assistantText")
                        probe_record["assistantText"] = assistant
                        joined = (
                            " ".join(str(x) for x in assistant)
                            if isinstance(assistant, list)
                            else str(assistant or "")
                        )
                        probe_record["markerMatched"] = marker in joined
                        if send_code != 200:
                            probe_record["error"] = f"send message failed: HTTP {send_code}: {str(send_resp)[:480]}"
                    else:
                        probe_record["error"] = f"unexpected send response: HTTP {send_code}"

                    # Verify persisted session metadata & history independently (never trust HTTP 200 alone).
                    get_code, get_resp = http_json(
                        "GET", f"{base_url}/api/v1/sessions/{sid}", timeout=15
                    )
                    if get_code == 200 and isinstance(get_resp, dict):
                        after_native = get_resp.get("nativeId")
                        probe_record["sessionAfterGetNativeId"] = after_native
                        initial_native = probe_record["nativeId"]
                        if not initial_native or initial_native == sid:
                            probe_record["nativeId"] = after_native
                        probe_record["nativeIdConsistent"] = bool(
                            after_native
                            and (
                                initial_native == after_native
                                or initial_native is None
                                or initial_native == sid
                            )
                        )
                    hist_code, hist_resp = http_json(
                        "GET", f"{base_url}/api/v1/sessions/{sid}/history", timeout=15
                    )
                    if hist_code == 200 and isinstance(hist_resp, list):
                        probe_record["historyCount"] = len(hist_resp)
                        probe_record["historyMatched"] = any(
                            isinstance(turn, dict)
                            and turn.get("sessionId") == sid
                            and turn.get("status") == "completed"
                            and isinstance(turn.get("assistantText"), list)
                            and marker in turn["assistantText"]
                            for turn in hist_resp
                        )
        except Exception as exc:
            probe_record["error"] = f"{type(exc).__name__}: {exc}"
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)
            probe_record["serverExitCode"] = proc.returncode

    duration_ms = int((time.monotonic() - started) * 1000)
    probe_json_path.write_text(json.dumps(probe_record, indent=2) + "\n", encoding="utf-8")

    # Classify honestly: never infer pass from HTTP 200 alone.
    err_text = (probe_record.get("error") or "").lower()
    assistant_text_lower = str(probe_record.get("assistantText") or "").lower()
    server_tail = server_log_path.read_text(encoding="utf-8", errors="replace")[-1200:].lower()
    combined_diag = err_text + "\n" + assistant_text_lower + "\n" + server_tail

    if (
        probe_record["createHttp"] == 200
        and probe_record["sendHttp"] == 200
        and probe_record["turnStatus"] == "completed"
        and probe_record["markerMatched"]
        and probe_record["nativeIdConsistent"]
        and probe_record["historyMatched"]
        and probe_record["serverExitCode"] == 0
    ):
        status = "passed"
        reason = None
    elif any(
        kw in combined_diag
        for kw in (
            "oauth",
            "not logged in",
            "authentication",
            "unauthorized",
            "quota",
            "402",
            "operation not permitted",
            "eperm",
            "sandbox_apply",
            "sandbox helper",
            "token expired",
            "sign in",
        )
    ):
        status = "blocked"
        reason = probe_record.get("error") or "blocked by provider auth/quota/OS permission"
    elif probe_record["sendHttp"] == 200 and not probe_record["markerMatched"]:
        status = "failed"
        reason = (
            f"HTTP 200 returned but verification failed: turnStatus={probe_record['turnStatus']}, "
            f"markerMatched={probe_record['markerMatched']}, nativeIdConsistent={probe_record['nativeIdConsistent']}"
        )
    else:
        status = "failed"
        reason = probe_record.get("error") or (
            f"live session verification failed: historyMatched={probe_record['historyMatched']}, "
            f"serverExitCode={probe_record['serverExitCode']}, "
            f"nativeIdConsistent={probe_record['nativeIdConsistent']}"
        )

    return {
        **base_result,
        "status": status,
        "command": " ".join(cmd),
        "exitCode": 0 if status == "passed" else 1,
        "durationMs": duration_ms,
        "evidencePath": str(probe_json_path.relative_to(REPO_ROOT))
        if probe_json_path.is_relative_to(REPO_ROOT)
        else str(probe_json_path),
        "reason": reason,
        "details": {
            "sessionId": probe_record["sessionId"],
            "nativeId": probe_record["nativeId"],
            "nativeIdConsistent": probe_record["nativeIdConsistent"],
            "turnStatus": probe_record["turnStatus"],
            "markerMatched": probe_record["markerMatched"],
            "historyCount": probe_record["historyCount"],
            "historyMatched": probe_record["historyMatched"],
            "serverExitCode": probe_record["serverExitCode"],
        },
    }


def summarize_results(checks: list[dict[str, Any]]) -> dict[str, int]:
    counts = {s: 0 for s in STATUS_VALUES}
    for item in checks:
        st = item.get("status", "unknown")
        counts[st if st in counts else "unknown"] += 1
    counts["total"] = len(checks)
    return counts


def cmd_list(args: argparse.Namespace) -> int:
    matrix = load_json(MATRIX_PATH)
    sidecar = load_json(LIVE_EVIDENCE_PATH)
    detected = detect_versions(matrix, sidecar)
    selected = filter_checks(
        matrix,
        detected,
        split_csv(args.provider),
        split_csv(args.transport),
        split_csv(args.capability),
        args.version,
        args.mode,
    )

    if args.json:
        print(json.dumps({"count": len(selected), "checks": selected}, indent=2))
        return 0
    print(f"Selected {len(selected)} check(s) [mode={args.mode}]:")
    for c in selected:
        print(
            f"  - {c['id']:45s} provider={c['provider']:12s} transport={c['transport']:16s} "
            f"capability={c['capability']:24s} tier={c['tier']}"
        )
    return 0


def cmd_versions(args: argparse.Namespace) -> int:
    matrix = load_json(MATRIX_PATH)
    sidecar = load_json(LIVE_EVIDENCE_PATH)
    detected = detect_versions(matrix, sidecar)
    providers_filter = split_csv(args.provider)
    if providers_filter:
        detected = {k: v for k, v in detected.items() if k in providers_filter}

    bumped = [v for v in detected.values() if v["driftStatus"] == "bumped"]
    payload = {
        "schemaVersion": 1,
        "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "gitCommit": git_head(),
        "host": platform.node(),
        "detectedVersions": detected,
        "bumpedProviders": [v["provider"] for v in bumped],
    }
    if args.json_out:
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")

    if args.json:
        print(json.dumps(payload, indent=2))
    else:
        print(f"Provider CLI Version Audit (HEAD {payload['gitCommit']} on {payload['host']}):")
        for pid, info in detected.items():
            print(
                f"  {pid:13s} transport={info['transport']:16s} "
                f"baseline={str(info['baselineVersion'] or '—'):20s} "
                f"detected={str(info['detectedVersion'] or '—'):20s} "
                f"drift={info['driftStatus']}"
            )
    if args.fail_on_bump and bumped:
        return 3
    return 0


def cmd_run(args: argparse.Namespace) -> int:
    matrix = load_json(MATRIX_PATH)
    identity = source_identity()
    sidecar = load_json(LIVE_EVIDENCE_PATH)
    detected = detect_versions(matrix, sidecar)
    prov_map = {p["id"]: p for p in matrix["providers"]}

    selected = filter_checks(
        matrix,
        detected,
        split_csv(args.provider),
        split_csv(args.transport),
        split_csv(args.capability),
        args.version,
        args.mode,
    )

    selection_error = None
    for option, known in (
        ("provider", set(prov_map) | {"all"}),
        ("transport", {p["transport"] for p in matrix["providers"]} | {"all"}),
        ("capability", {c["id"] for c in matrix["capabilities"]}),
    ):
        unknown = split_csv(getattr(args, option)) - known
        if unknown:
            selection_error = f"unknown {option}: {', '.join(sorted(unknown))}"
            selected = []
            break
    if not selected and not selection_error:
        selection_error = "no regression checks matched the requested filters"

    run_id = args.run_id or (
        datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        + f"-{args.mode}"
    )
    out_dir = Path(args.output_dir) if args.output_dir else (DEFAULT_OUTPUT_ROOT / run_id)
    if out_dir.exists() and any(out_dir.iterdir()):
        print(f"Refusing to overwrite prior evidence in {out_dir}; choose a new output directory", file=sys.stderr)
        return 2
    out_dir.mkdir(parents=True, exist_ok=True)

    cargo_bin = resolve_cargo()
    confirm_live = bool(
        args.confirm_live or os.environ.get("PHAROS_LIVE_REGRESSION") == "1"
    )
    allow_version_bump = bool(
        args.allow_version_bump or os.environ.get("PHAROS_LIVE_ALLOW_VERSION_BUMP") == "1"
    )
    cli_bin = Path(
        args.cli_bin
        or os.environ.get("PHAROS_LIVE_CLI_BIN")
        or (REPO_ROOT / "rust" / "target" / "debug" / "pharos")
    )

    results: list[dict[str, Any]] = []
    for check in selected:
        pid = check["provider"]
        vinfo = detected.get(pid)
        if check["tier"] == "live_probe":
            res = run_live_session_probe(
                check=check,
                prov_entry=prov_map[pid],
                version_info=vinfo or {},
                log_dir=out_dir,
                confirm_live=confirm_live,
                allow_version_bump=allow_version_bump,
                cli_bin=cli_bin,
                live_timeout=args.live_timeout,
            )
        else:
            res = run_offline_check(check, cargo_bin, out_dir, vinfo)
        results.append(res)
        print(
            f"[{res['status'].upper():7s}] {res['id']} ({res['durationMs']}ms)"
            + (f" — {res['reason']}" if res.get("reason") else "")
        )

    # Record checks intentionally excluded by filters as not_run if requested.
    selected_ids = {c["id"] for c in selected}
    not_run_checks = []
    if args.include_unselected:
        for check in matrix.get("checks", []):
            if check["id"] not in selected_ids:
                pid = check["provider"]
                vinfo = detected.get(pid)
                not_run_checks.append(
                    {
                        "id": check["id"],
                        "provider": pid,
                        "transport": check["transport"],
                        "capability": check["capability"],
                        "tier": check["tier"],
                        "status": "not_run",
                        "command": None,
                        "exitCode": None,
                        "durationMs": 0,
                        "recordedVersion": vinfo.get("baselineVersion") if vinfo else None,
                        "detectedVersion": vinfo.get("detectedVersion") if vinfo else None,
                        "evidencePath": None,
                        "reason": "excluded by run filter or mode",
                        "details": {},
                    }
                )

    all_checks = results + not_run_checks
    summary = summarize_results(all_checks)
    report = {
        "schemaVersion": 1,
        "runId": run_id,
        "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "gitCommit": git_head(),
        "sourceIdentity": identity,
        "host": platform.node(),
        "mode": args.mode,
        "filters": {
            "provider": sorted(split_csv(args.provider)),
            "transport": sorted(split_csv(args.transport)),
            "capability": sorted(split_csv(args.capability)),
            "version": args.version,
        },
        "detectedVersions": detected,
        "summary": summary,
        "checks": all_checks,
    }
    if selection_error:
        report["selectionError"] = selection_error

    report_path = out_dir / "report.json"
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(
        f"\nReport written to {report_path} | "
        f"passed={summary['passed']} failed={summary['failed']} blocked={summary['blocked']} "
        f"skipped={summary['skipped']} not_run={summary['not_run']} unknown={summary['unknown']}"
    )
    if selection_error:
        print(selection_error, file=sys.stderr)
        return 2
    if summary["failed"] > 0:
        return 1
    if args.strict_blocked and summary["blocked"] > 0:
        return 2
    return 0


def compare_reports(
    baseline: dict[str, Any],
    candidate: dict[str, Any],
    matrix: dict[str, Any],
) -> dict[str, Any]:
    prov_map = {p["id"]: p for p in matrix.get("providers", [])}

    # 1. Version changes
    base_vers = baseline.get("detectedVersions", {})
    cand_vers = candidate.get("detectedVersions", {})
    version_changes = []
    for pid in sorted(set(base_vers) | set(cand_vers)):
        b_ver = (base_vers.get(pid) or {}).get("detectedVersion")
        c_ver = (cand_vers.get(pid) or {}).get("detectedVersion")
        if b_ver != c_ver:
            version_changes.append(
                {
                    "provider": pid,
                    "beforeVersion": b_ver,
                    "afterVersion": c_ver,
                }
            )

    # 2. Check transitions
    base_checks = {c["id"]: c for c in baseline.get("checks", [])}
    cand_checks = {c["id"]: c for c in candidate.get("checks", [])}
    regressions = []
    improvements = []
    still_unverified = []
    impacted_paths: set[str] = set()

    for cid in sorted(set(base_checks) | set(cand_checks)):
        b = base_checks.get(cid)
        c = cand_checks.get(cid)
        b_status = b["status"] if b else "missing"
        c_status = c["status"] if c else "missing"
        ref = c or b or {}
        pid = ref.get("provider", "all")
        cap = ref.get("capability", "")

        def locate_paths() -> list[str]:
            if pid in prov_map:
                cell = prov_map[pid]["cells"].get(cap, {})
                paths = list(cell.get("implementationPaths", []))
                if not paths:
                    paths = list(prov_map[pid].get("implementationPaths", []))
                return paths
            return []

        if b_status == "passed" and c_status != "passed":
            paths = locate_paths()
            impacted_paths.update(paths)
            regressions.append(
                {
                    "id": cid,
                    "provider": pid,
                    "transport": ref.get("transport"),
                    "capability": cap,
                    "beforeStatus": b_status,
                    "afterStatus": c_status,
                    "reason": (c or {}).get("reason") or "check missing in candidate report",
                    "impactedImplementationPaths": paths,
                }
            )
        elif b_status != "passed" and c_status == "passed":
            improvements.append(
                {
                    "id": cid,
                    "provider": pid,
                    "capability": cap,
                    "beforeStatus": b_status,
                    "afterStatus": c_status,
                }
            )
        elif c_status in ("failed", "blocked", "not_run", "skipped", "unknown"):
            still_unverified.append(
                {
                    "id": cid,
                    "provider": pid,
                    "capability": cap,
                    "status": c_status,
                    "reason": (c or {}).get("reason"),
                }
            )

    return {
        "schemaVersion": 1,
        "baselineRunId": baseline.get("runId"),
        "candidateRunId": candidate.get("runId"),
        "baselineCommit": baseline.get("gitCommit"),
        "candidateCommit": candidate.get("gitCommit"),
        "versionChanges": version_changes,
        "regressionCount": len(regressions),
        "improvementCount": len(improvements),
        "unverifiedOrNonPassCount": len(still_unverified),
        "regressions": regressions,
        "improvements": improvements,
        "stillUnverified": still_unverified,
        "impactedImplementationPaths": sorted(impacted_paths),
    }


def cmd_compare(args: argparse.Namespace) -> int:
    matrix = load_json(MATRIX_PATH)
    baseline = load_json(Path(args.baseline))
    candidate = load_json(Path(args.candidate))
    for label, report in (("baseline", baseline), ("candidate", candidate)):
        checks = report.get("checks", [])
        ids = [c.get("id") for c in checks]
        if (report.get("schemaVersion") != 1 or not checks
            or report.get("selectionError") or len(ids) != len(set(ids))
            or any(not c.get("id") or c.get("status") not in STATUS_VALUES for c in checks)):
            print(f"Invalid {label} report: missing/duplicate checks, selection error or invalid schema/status", file=sys.stderr)
            return 2
    diff = compare_reports(baseline, candidate, matrix)

    if args.json_out:
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(diff, indent=2) + "\n", encoding="utf-8")

    if args.json:
        print(json.dumps(diff, indent=2))
    else:
        print(
            f"Comparison: {diff['baselineRunId']} ({diff['baselineCommit']}) -> "
            f"{diff['candidateRunId']} ({diff['candidateCommit']})"
        )
        if diff["versionChanges"]:
            print("Version changes:")
            for vc in diff["versionChanges"]:
                print(f"  - {vc['provider']}: {vc['beforeVersion']} -> {vc['afterVersion']}")
        print(
            f"Regressions: {diff['regressionCount']} | "
            f"Improvements: {diff['improvementCount']} | "
            f"Non-pass/Unverified: {diff['unverifiedOrNonPassCount']}"
        )
        for reg in diff["regressions"]:
            print(
                f"  [REGRESSION] {reg['id']} ({reg['provider']}/{reg['capability']}): "
                f"{reg['beforeStatus']} -> {reg['afterStatus']} ({reg['reason']})"
            )
            if reg["impactedImplementationPaths"]:
                print("    update scope:", ", ".join(reg["impactedImplementationPaths"]))

    return 1 if diff["regressionCount"] > 0 else 0


def validate_matrix_honesty(matrix: dict[str, Any], repo_root: Path) -> list[str]:
    """Python-side honesty check matching provider_matrix_doc.rs for mutation proofs."""
    errors: list[str] = []
    for prov in matrix.get("providers", []):
        pid = prov["id"]
        for rel in prov.get("implementationPaths", []):
            if not (repo_root / rel).is_file():
                errors.append(f"{pid}: missing implementationPath {rel}")
        for cap_id, cell in prov.get("cells", {}).items():
            live = cell.get("liveStatus")
            evidence = cell.get("evidence", [])
            has_real = any(e.get("kind") == "real_provider" for e in evidence)
            if live in ("live_verified", "live_verified_older_version"):
                if not cell.get("recordedVersion") or not cell.get("liveDate") or not has_real:
                    errors.append(
                        f"{pid}.{cap_id}: {live} requires recordedVersion, liveDate, and real_provider evidence"
                    )
            for ev in evidence:
                if ev.get("reachability") == "repo_file" and not (repo_root / ev["path"]).exists():
                    errors.append(f"{pid}.{cap_id}: missing repo_file evidence {ev['path']}")
    return errors


def audit_evidence(matrix: dict[str, Any], repo_root: Path) -> list[dict[str, Any]]:
    """Inspect recorded artifacts; metadata alone never proves local availability."""
    rows = []
    for provider in matrix["providers"]:
        for capability, cell in provider.get("cells", {}).items():
            for evidence in cell.get("evidence", []):
                row = {**evidence, "provider": provider["id"], "capability": capability}
                path = repo_root / evidence["path"]
                if evidence["reachability"] == "external_unreachable":
                    row["status"] = "external_unreachable"
                elif path.is_file():
                    row["status"] = "available"
                    digest = hashlib.sha256()
                    with path.open("rb") as stream:
                        for block in iter(lambda: stream.read(65536), b""):
                            digest.update(block)
                    row["sha256"] = digest.hexdigest()
                else:
                    row["status"] = "missing"
                rows.append(row)
    return rows


def cmd_evidence(args: argparse.Namespace) -> int:
    rows = audit_evidence(load_json(MATRIX_PATH), REPO_ROOT)
    summary = {status: sum(row["status"] == status for row in rows)
               for status in ("available", "missing", "external_unreachable")}
    report = {"schemaVersion": 1, "gitCommit": git_head(),
              "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(),
              "summary": summary, "evidence": rows}
    if args.json_out:
        path = Path(args.json_out)
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("x", encoding="utf-8") as stream:
            stream.write(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report if args.json else summary, indent=2))
    return 2 if args.strict and any(row["status"] != "available" for row in rows) else 0


def cmd_verify_detection(args: argparse.Namespace) -> int:
    """Prove regression detection catches protocol, matrix, and version-upgrade failures."""
    matrix = load_json(MATRIX_PATH)
    cargo_bin = resolve_cargo()
    out_dir = Path(args.output_dir) if args.output_dir else (DEFAULT_OUTPUT_ROOT / "detection-proof")
    out_dir.mkdir(parents=True, exist_ok=True)

    proofs: list[dict[str, Any]] = []

    # Proof 1: Rust protocol-upgrade mutation tests in pharos-hitl.
    cmd1 = [
        cargo_bin,
        "test",
        "--manifest-path",
        str(RUST_MANIFEST),
        "-p",
        "pharos-hitl",
        "--test",
        "provider_matrix_doc",
        "protocol_upgrade_mutations_are_detected_not_silently_accepted",
        "--",
        "--exact",
    ]
    p1 = subprocess.run(cmd1, cwd=REPO_ROOT, capture_output=True, text=True, check=False)
    (out_dir / "proof1-rust-mutations.log").write_text(
        (p1.stdout or "") + "\n" + (p1.stderr or ""), encoding="utf-8"
    )
    proofs.append(
        {
            "id": "proof1_rust_protocol_upgrade_mutations",
            "detected": p1.returncode == 0 and parse_cargo_test_counts(p1.stdout)["passedTests"] > 0,
            "command": " ".join(cmd1),
            "exitCode": p1.returncode,
            "description": "Mutated Codex/DSH/Claude/Cursor-ACP/AGY upgrade frames are deterministically rejected by Pharos mappers.",
        }
    )

    # Proof 2: Mutating a simulated cell to `live_verified` or pointing to a nonexistent file MUST be rejected.
    mutated_matrix = json.loads(json.dumps(matrix))
    for prov in mutated_matrix["providers"]:
        if prov["id"] == "acp":
            prov["cells"]["hitl"]["liveStatus"] = "live_verified"
            prov["cells"]["hitl"]["evidence"] = [
                {
                    "path": "internal/evidence/2026-11-16_acp_typed_http_probe_final.json",
                    "reachability": "repo_file",
                    "kind": "simulated",
                    "note": "mutated test: simulated probe falsely promoted to live_verified",
                }
            ]
        if prov["id"] == "codex":
            prov["implementationPaths"].append("rust/crates/adapter-codex/src/nonexistent_mutated.rs")
    mutated_errors = validate_matrix_honesty(mutated_matrix, REPO_ROOT)
    proof2_ok = (
        any("acp.hitl" in e for e in mutated_errors)
        and any("nonexistent_mutated.rs" in e for e in mutated_errors)
    )
    proofs.append(
        {
            "id": "proof2_matrix_honesty_gate_catches_fake_live_and_missing_source",
            "detected": proof2_ok,
            "errorsCaught": mutated_errors,
            "description": "Matrix honesty validator rejects promoting simulated evidence to live_verified and catches broken implementation paths.",
        }
    )

    # Proof 3: Upgrade comparison MUST fail (exit 1) and pinpoint impacted implementation files.
    base_report = {
        "schemaVersion": 1,
        "runId": "synthetic-before-upgrade",
        "gitCommit": "before",
        "detectedVersions": {
            "codex": {"detectedVersion": "0.167.0", "baselineVersion": "0.167.0"}
        },
        "checks": [
            {
                "id": "codex.session.recorded_dispatch",
                "provider": "codex",
                "transport": "json-rpc-stdio",
                "capability": "session",
                "status": "passed",
                "reason": None,
            }
        ],
    }
    cand_report = {
        "schemaVersion": 1,
        "runId": "synthetic-after-upgrade",
        "gitCommit": "after",
        "detectedVersions": {
            "codex": {"detectedVersion": "0.170.0", "baselineVersion": "0.167.0"}
        },
        "checks": [
            {
                "id": "codex.session.recorded_dispatch",
                "provider": "codex",
                "transport": "json-rpc-stdio",
                "capability": "session",
                "status": "failed",
                "reason": "simulated breaking turn/start response shape in codex 0.170.0",
            }
        ],
    }
    diff = compare_reports(base_report, cand_report, matrix)
    with tempfile.TemporaryDirectory() as tmp:
        b_file = Path(tmp) / "before.json"
        c_file = Path(tmp) / "after.json"
        b_file.write_text(json.dumps(base_report), encoding="utf-8")
        c_file.write_text(json.dumps(cand_report), encoding="utf-8")
        cmp_proc = subprocess.run(
            [sys.executable, str(Path(__file__).resolve()), "compare", str(b_file), str(c_file), "--json"],
            capture_output=True,
            text=True,
            check=False,
        )
    proof3_ok = (
        cmp_proc.returncode == 1
        and diff["regressionCount"] == 1
        and "rust/crates/adapter-codex/src/codex.rs" in diff["impactedImplementationPaths"]
        and len(diff["versionChanges"]) == 1
    )
    proofs.append(
        {
            "id": "proof3_compare_detects_upgrade_regression_and_locates_source",
            "detected": proof3_ok,
            "compareExitCode": cmp_proc.returncode,
            "diff": diff,
            "description": "Comparing pre/post-upgrade reports returns exit 1, flags codex.session.recorded_dispatch regression, and locates adapter-codex source files.",
        }
    )

    all_passed = all(p["detected"] for p in proofs)
    bundle = {
        "schemaVersion": 1,
        "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "gitCommit": git_head(),
        "allDetectionProofsPassed": all_passed,
        "proofs": proofs,
    }
    proof_path = out_dir / "detection-proof.json"
    proof_path.write_text(json.dumps(bundle, indent=2) + "\n", encoding="utf-8")
    for p in proofs:
        print(f"[{'PASS' if p['detected'] else 'FAIL'}] {p['id']}: {p['description']}")
    print(f"Detection proof written to {proof_path}")
    return 0 if all_passed else 1


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="provider-regression.py",
        description="Targeted Pharos Provider regression runner (offline by default; explicit opt-in live probes).",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    def add_filters(p: argparse.ArgumentParser) -> None:
        p.add_argument("--provider", help="Comma-separated provider IDs (e.g. codex,agy,cursor-acp)")
        p.add_argument("--transport", help="Comma-separated transports (e.g. acp-stdio,http-sse)")
        p.add_argument(
            "--capability",
            help="Comma-separated capabilities (session,hitl,queue_steer_recovery,channel_thread,context_summary,machines_inventory_quota)",
        )
        p.add_argument(
            "--version",
            help="Version filter: bumped | installed | missing | exact version string",
        )
        p.add_argument(
            "--mode",
            choices=("offline", "live", "all"),
            default="offline",
            help="Execution mode (default: offline)",
        )

    p_list = sub.add_parser("list", help="List checks matching filters")
    add_filters(p_list)
    p_list.add_argument("--json", action="store_true", help="Output JSON")
    p_list.set_defaults(func=cmd_list)

    p_ver = sub.add_parser("versions", help="Detect installed CLI versions and report drift vs baseline")
    p_ver.add_argument("--provider", help="Comma-separated provider IDs")
    p_ver.add_argument("--json", action="store_true", help="Output JSON to stdout")
    p_ver.add_argument("--json-out", help="Write JSON report to path")
    p_ver.add_argument("--fail-on-bump", action="store_true", help="Exit 3 if any CLI bumped")
    p_ver.set_defaults(func=cmd_versions)

    p_ev = sub.add_parser("evidence", help="Inspect local evidence availability and content hashes")
    p_ev.add_argument("--json-out", help="Write a new evidence report (refuses overwrite)")
    p_ev.add_argument("--strict", action="store_true", help="Fail if any recorded artifact is unavailable")
    p_ev.set_defaults(func=cmd_evidence)

    p_run = sub.add_parser("run", help="Run targeted regression checks and write machine-readable report")
    add_filters(p_run)
    p_run.add_argument("--run-id", help="Custom run identifier")
    p_run.add_argument("--output-dir", help="Directory for report.json and raw logs")
    p_run.add_argument(
        "--include-unselected",
        action="store_true",
        help="Include unselected checks as `not_run` in report.json",
    )
    p_run.add_argument(
        "--confirm-live",
        action="store_true",
        help="Explicit opt-in required to execute live_probe checks (or set PHAROS_LIVE_REGRESSION=1)",
    )
    p_run.add_argument(
        "--allow-version-bump",
        action="store_true",
        help="Allow live probes to run when installed CLI differs from baselineVersion",
    )
    p_run.add_argument("--cli-bin", help="Path to built pharos binary for live probes")
    p_run.add_argument("--live-timeout", type=int, default=90, help="Seconds per live turn (default: 90)")
    p_run.add_argument("--strict-blocked", action="store_true", help="Exit 2 if any check is blocked")
    p_run.set_defaults(func=cmd_run)

    p_evidence = sub.add_parser("evidence", help="Inspect local artifact availability and SHA-256")
    p_evidence.add_argument("--json", action="store_true")
    p_evidence.add_argument("--json-out", help="Write a new evidence audit file; never overwrite")
    p_evidence.add_argument("--strict", action="store_true", help="Exit 2 if any recorded artifact is unavailable")
    p_evidence.set_defaults(func=cmd_evidence)

    p_cmp = sub.add_parser("compare", help="Compare two machine-readable regression reports")
    p_cmp.add_argument("baseline", help="Path to baseline report.json")
    p_cmp.add_argument("candidate", help="Path to post-upgrade candidate report.json")
    p_cmp.add_argument("--json", action="store_true", help="Output JSON to stdout")
    p_cmp.add_argument("--json-out", help="Write comparison JSON to path")
    p_cmp.set_defaults(func=cmd_compare)

    p_det = sub.add_parser(
        "verify-detection",
        help="Run mutation & negative-case self-proofs demonstrating regression detection works",
    )
    p_det.add_argument("--output-dir", help="Directory for detection-proof.json and logs")
    p_det.set_defaults(func=cmd_verify_detection)

    return parser


def main() -> int:
    parser = build_parser()
    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
