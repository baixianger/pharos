#![cfg(windows)]

use std::{io::Read, process::{Command, Stdio}, thread, time::{Duration, Instant}};
use pharos_platform::owned_process::spawn_owned;
use base64::Engine;

fn powershell() -> std::path::PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = vec![0u16; 32768];
    let n = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    assert!(n > 0 && n < buffer.len());
    buffer.truncate(n);
    std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer))
        .join("WindowsPowerShell/v1.0/powershell.exe")
}

#[test]
fn invalid_gate_never_starts_target() {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .args(["--internal-owned-child", "Local\\PharosMissingGate", powershell().to_str().unwrap(), "-NoProfile", "-NonInteractive", "-Command", "Set-Content -LiteralPath $env:PHAROS_MARKER -Value reached"])
        .env("PHAROS_MARKER", dir.path().join("marker"))
        .output().unwrap();
    assert!(!output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stderr).trim(), "owned-child stage=gate os_error=2");
    assert!(!dir.path().join("marker").exists());
}

#[test]
fn missing_target_reports_spawn_stage_without_disclosing_path() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing-program.exe");
    let mut proc = spawn_owned(|gate| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pharos"));
        cmd.arg("--internal-owned-child").arg(gate).arg(&missing)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        cmd
    }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = proc.child_mut().try_wait().unwrap() { break status; }
        assert!(Instant::now() < deadline, "wrapper did not exit");
        thread::sleep(Duration::from_millis(20));
    };
    proc.close(Instant::now() + Duration::from_secs(10)).unwrap();
    let mut stderr = String::new();
    proc.child_mut().stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    assert!(!status.success());
    assert_eq!(stderr.trim(), "owned-child stage=spawn os_error=2");
}

#[test]
fn owned_cli_wrapper_preserves_output_and_kills_descendant() {
    let dir = tempfile::tempdir().unwrap();
    let child_script = "Set-Content -LiteralPath $env:PHAROS_READY -Value ready; Start-Sleep -Seconds 4; Set-Content -LiteralPath $env:PHAROS_ESCAPED -Value bad";
    let utf16: Vec<u8> = child_script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let script = format!("Write-Output 'argument with spaces'; Write-Output $env:PHAROS_SENTINEL; [IO.File]::WriteAllText($env:PHAROS_CWD, (Get-Location).Path, [Text.UTF8Encoding]::new($false)); Start-Process -FilePath $env:PHAROS_PS -ArgumentList @('-NoProfile','-NonInteractive','-EncodedCommand','{encoded}'); Start-Sleep -Seconds 20");
    let exe = env!("CARGO_BIN_EXE_pharos");
    let ps = powershell();
    let mut proc = spawn_owned(|gate| {
        let mut cmd = Command::new(exe);
        cmd.arg("--internal-owned-child").arg(gate).arg(&ps)
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env("PHAROS_SENTINEL", "value with spaces")
            .env("PHAROS_PS", &ps)
            .env("PHAROS_READY", dir.path().join("ready"))
            .env("PHAROS_ESCAPED", dir.path().join("escaped"))
            .env("PHAROS_CWD", dir.path().join("cwd"))
            .current_dir(dir.path()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd
    }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut exited = None;
    while !dir.path().join("ready").exists() && Instant::now() < deadline {
        if let Some(status) = proc.child_mut().try_wait().unwrap() {
            exited = Some(status.code());
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let ready = dir.path().join("ready").exists();
    proc.close(Instant::now() + Duration::from_secs(10)).unwrap();
    let mut output = String::new();
    proc.child_mut().stdout.take().unwrap().read_to_string(&mut output).unwrap();
    let mut stderr = String::new();
    proc.child_mut().stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    thread::sleep(Duration::from_secs(5));
    assert!(!dir.path().join("escaped").exists(), "descendant escaped Job cleanup");
    assert!(ready, "child did not become ready; wrapper_exited={}; wrapper_exit_code={:?}; stdout={output:?}; stderr={stderr:?}", exited.is_some(), exited.flatten());
    assert!(output.contains("argument with spaces"));
    assert!(output.contains("value with spaces"));
    let observed = std::fs::read_to_string(dir.path().join("cwd"))
        .unwrap_or_else(|e| panic!("cwd missing: {e}; stdout={output:?}; stderr={stderr:?}"));
    let expected = std::fs::canonicalize(dir.path()).unwrap();
    let actual = std::fs::canonicalize(observed.trim())
        .unwrap_or_else(|e| panic!("invalid cwd {observed:?}: {e}; expected={expected:?}; stdout={output:?}; stderr={stderr:?}"));
    assert_eq!(actual, expected, "cwd differs; observed={observed:?}; stdout={output:?}; stderr={stderr:?}");
}
