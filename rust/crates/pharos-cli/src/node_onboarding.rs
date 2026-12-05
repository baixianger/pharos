//! First-time Node enrollment, composed from the existing device and Node commands.
use serde_json::Value;
use std::{fs, io::{self, IsTerminal, Write}, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt};

const DEFAULT_SERVER: &str = "https://pharos.constpi.com";

#[cfg(not(test))]
use std::process::{Command, Stdio};

#[cfg(not(test))]
pub(crate) fn open_browser(uri: &str) {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    #[cfg(windows)]
    let program = "rundll32.exe";
    let mut command = Command::new(program);
    #[cfg(windows)]
    command.arg("url.dll,FileProtocolHandler");
    let _ = command.arg(uri).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

#[cfg(test)]
pub(crate) fn open_browser(_uri: &str) {}

#[cfg(unix)]
fn home() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or("HOME is not set")?;
    if !home.is_absolute() { return Err("HOME must be absolute".into()); }
    Ok(home)
}
fn config_dir() -> Result<PathBuf, String> {
    #[cfg(windows)]
    { return windows_node_root(std::env::var_os("PHAROS_NODE_HOME"), std::env::var_os("LOCALAPPDATA")).map(|p| p.join("config/pharos/node")); }
    #[cfg(unix)]
    {
    if let Some(value) = std::env::var_os("XDG_CONFIG_HOME") {
        let base=PathBuf::from(value); if !base.is_absolute() {return Err("XDG_CONFIG_HOME must be absolute".into())}
        return Ok(base.join("pharos/node"));
    }
    #[cfg(target_os = "macos")]
    { Ok(home()?.join("Library/Application Support/Pharos/node")) }
    #[cfg(not(target_os = "macos"))]
    { Ok(home()?.join(".config/pharos/node")) }
    }
}
#[cfg(windows)]
fn windows_node_root(override_root: Option<std::ffi::OsString>, local: Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    if let Some(value) = override_root {
        let path = PathBuf::from(value);
        if !path.is_absolute() { return Err("PHAROS_NODE_HOME must be absolute".into()); }
        return Ok(path);
    }
    let path = local.map(PathBuf::from).ok_or("LOCALAPPDATA is not set")?;
    if !path.is_absolute() { return Err("LOCALAPPDATA must be absolute".into()); }
    Ok(path.join("PharosNode"))
}
fn mesh_dir() -> Result<PathBuf, String> {
    if let Some(value) = std::env::var_os("PHAROS_DATA_DIR") {
        let p=PathBuf::from(value); if !p.is_absolute() {return Err("PHAROS_DATA_DIR must be absolute".into())} return Ok(p.join("mesh"));
    }
    #[cfg(target_os = "macos")]
    { Ok(home()?.join("Library/Application Support/Pharos/mesh")) }
    #[cfg(windows)]
    { windows_node_root(std::env::var_os("PHAROS_NODE_HOME"), std::env::var_os("LOCALAPPDATA")).map(|p| p.join("runtime")) }
    #[cfg(all(unix, not(target_os = "macos")))]
    { let base=match std::env::var_os("XDG_DATA_HOME") {Some(v)=>{let p=PathBuf::from(v); if !p.is_absolute(){return Err("XDG_DATA_HOME must be absolute".into())} p},None=>home()?.join(".local/share")}; Ok(base.join("pharos/mesh")) }
}
#[cfg(unix)]
fn private_dir(path: &Path) -> Result<(), String> {
    let mut builder=fs::DirBuilder::new(); builder.recursive(true).mode(0o700);
    builder.create(path).map_err(|_| "cannot create private Node configuration directory")?;
    let parent=path.parent().ok_or("invalid Node configuration directory")?;
    let pm=fs::symlink_metadata(parent).map_err(|_| "cannot inspect Node configuration parent")?;
    if !pm.is_dir() || pm.file_type().is_symlink() || pm.uid()!=unsafe{libc::geteuid()} {return Err("insecure Node configuration parent".into());}
    let m=fs::symlink_metadata(path).map_err(|_| "cannot inspect Node configuration directory")?;
    if !m.is_dir() || m.file_type().is_symlink() || m.uid()!=unsafe{libc::geteuid()} || m.mode() & 0o077 != 0 {return Err("insecure Node configuration directory".into());}
    Ok(())
}
#[cfg(windows)]
fn private_dir(path: &Path) -> Result<(), String> {
    pharos_platform::create_private_dir(path)
        .map_err(|_| "cannot create secure Node configuration directory".into())
}
fn opt(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|v|v[0]==name).map(|v|v[1].clone())
}
fn has(args: &[String], name: &str) -> bool { args.iter().any(|a| a==name) }
fn select_tenant(status: &Value, requested: Option<&str>) -> Result<String, String> {
    let values=status["tenants"].as_array().ok_or("invalid tenant response")?;
    let ids=values.iter().map(|t|t["tenantId"].as_str().ok_or("invalid tenant response")).collect::<Result<Vec<_>,_>>()?;
    match requested {
        Some(id) if ids.contains(&id) => Ok(id.into()),
        Some(_) => Err("requested tenant is unavailable to this account".into()),
        None if ids.len()==1 => Ok(ids[0].into()),
        None if ids.is_empty() => Err("this account has no tenants".into()),
        None => Err("multiple tenants available; retry with --tenant ID".into()),
    }
}
fn report_owner_configuration(args: &[String]) {
    if !(has(args,"--owner-base") || has(args,"--node-base")) {
        eprintln!("sessionExecutionUnavailable: configure --owner-base and --owner-token-file to enable local Session execution");
    }
}
fn pair(args: &mut Vec<String>, name: &str, value: &str) { args.push(name.into()); args.push(value.into()); }
fn common(base: &str, origin: &str, session: &Path) -> Vec<String> {
    vec!["--base-url".into(),base.into(),"--origin".into(),origin.into(),"--cookie-file".into(),session.to_string_lossy().into_owned()]
}
pub(crate) fn connect(mut args: Vec<String>) -> Result<Value, String> {
    let enroll_only = args.iter().filter(|a| a.as_str() == "--enroll-only").count();
    if enroll_only > 1 { return Err("duplicate --enroll-only".into()); }
    args.retain(|a| a != "--enroll-only");
    if enroll_only == 1 && (has(&args, "--device-file") || has(&args, "--once")) {
        return Err("--enroll-only cannot be combined with --device-file or --once".into());
    }
    // Explicit device files retain the existing low-level contract.
    if has(&args,"--device-file") { return crate::node_connect::execute(args); }
    let allowed = ["--base-url", "--origin", "--tenant", "--node-dir", "--policy-file", "--audit-log", "--owner-base", "--owner-token-file", "--node-base", "--node-token-file", "--max-reconnects", "--grant-file", "--journal-dir", "--status-file"];
    let mut seen = std::collections::HashSet::new();
    let mut index = 0;
    while index < args.len() {
        let key = args[index].as_str();
        if key == "--once" { if !seen.insert(key.to_owned()) {return Err("duplicate --once".into());} index += 1; continue; }
        if !allowed.contains(&key) || !seen.insert(key.to_owned()) { return Err("unknown or duplicate option".into()); }
        if index+1 >= args.len() || args[index+1].starts_with("--") {return Err("missing option value".into());}
        index += 2;
    }
    let requested_node_dir=opt(&args,"--node-dir");
    if let Some(i)=args.iter().position(|a|a=="--node-dir") { args.drain(i..=i+1); }
    let dir=config_dir()?;
    let device=dir.join("device.json");
    let explicit_base=opt(&args,"--base-url");
    let explicit_origin=opt(&args,"--origin");
    let explicit_tenant=opt(&args,"--tenant");
    let device_exists=match fs::symlink_metadata(&device) { Ok(_) => true, Err(e) if e.kind()==io::ErrorKind::NotFound => false, Err(_) => return Err("cannot inspect saved Node credential".into()) };
    if device_exists {
        let saved: Value=serde_json::from_slice(&crate::tenant_commands::private_read(&device,true)?).map_err(|_| "invalid saved Node credential")?;
        let base=explicit_base.clone().unwrap_or(saved["base"].as_str().ok_or("invalid saved Node credential")?.into());
        let origin=explicit_origin.clone().unwrap_or(saved["origin"].as_str().ok_or("invalid saved Node credential")?.into());
        let tenant=explicit_tenant.clone().unwrap_or(saved["tenant"].as_str().ok_or("invalid saved Node credential")?.into());
        if enroll_only == 1 {
            // Reuse only after the Server verifies the saved credential and binding.
            crate::tenant_commands::execute_node(vec!["status".into(),"--base-url".into(),base,"--origin".into(),origin,"--tenant".into(),tenant.clone(),"--device-file".into(),device.to_string_lossy().into_owned()])?;
            return Ok(serde_json::json!({"enrolled":true,"tenant":tenant,"deviceFile":device}));
        }
        if !has(&args,"--base-url") {pair(&mut args,"--base-url",&base)}
        if !has(&args,"--origin") {pair(&mut args,"--origin",&origin)}
        if !has(&args,"--tenant") {pair(&mut args,"--tenant",&tenant)}
        pair(&mut args,"--device-file",device.to_str().ok_or("invalid device path")?);
        report_owner_configuration(&args);
        return crate::node_connect::execute(args);
    }
    let mut pending=device.as_os_str().to_os_string(); pending.push(".enrollment-pending");
    if fs::symlink_metadata(PathBuf::from(pending)).is_ok() { return Err("previous enrollment may have succeeded; inspect the enrollment-pending receipt and revoke the Node before retrying".into()); }
    let node_dir=if let Some(value)=requested_node_dir { PathBuf::from(value) } else { mesh_dir()? };
    if !node_dir.is_absolute() || !node_dir.join("node-identity.json").is_file() || !node_dir.join("signing.key").is_file() {return Err("existing Node identity not found; start the Node daemon or specify --node-dir".into());}
    let base=explicit_base.unwrap_or_else(||DEFAULT_SERVER.into());
    let origin=explicit_origin.unwrap_or_else(||base.clone());
    private_dir(&dir)?;
    let nonce=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|"invalid system clock")?.as_nanos();
    let session=dir.join(format!("user-session-{}-{nonce}.json",std::process::id()));
    let mut login=vec!["login".into()];login.extend(common(&base,&origin,&session));
    crate::tenant_commands::execute(true,login)?;
    let result=(|| {
        let mut status=vec!["status".into()];status.extend(common(&base,&origin,&session));
        let tenant=select_tenant(&crate::tenant_commands::execute(true,status)?,explicit_tenant.as_deref())?;
        if !io::stdin().is_terminal() { return Err("interactive confirmation required to enroll this machine".into()); }
        eprint!("Enroll this machine in tenant {tenant} on {base}? [y/N] "); io::stderr().flush().map_err(|_|"cannot display confirmation")?;
        let mut answer=String::new();io::stdin().read_line(&mut answer).map_err(|_|"cannot read confirmation")?;
        if !matches!(answer.trim(),"y"|"Y"|"yes"|"YES") {return Err("machine enrollment cancelled".into())}
        let mut enroll=vec!["enroll".into()];enroll.extend(common(&base,&origin,&session)); pair(&mut enroll,"--tenant",&tenant); pair(&mut enroll,"--node-dir",node_dir.to_str().ok_or("invalid Node directory")?); pair(&mut enroll,"--device-file",device.to_str().ok_or("invalid device path")?);
        crate::tenant_commands::execute_node(enroll)?;
        Ok::<String,String>(tenant)
    })();
    let mut logout=vec!["logout".into()];logout.extend(common(&base,&origin,&session));
    if crate::tenant_commands::execute(true,logout).is_err() { eprintln!("User session could not be revoked; private session retained at {}",session.display()); }
    let tenant=result?;
    if enroll_only == 1 {
        return Ok(serde_json::json!({"enrolled":true,"tenant":tenant,"deviceFile":device}));
    }
    if !has(&args,"--base-url") {pair(&mut args,"--base-url",&base)}
    if !has(&args,"--origin") {pair(&mut args,"--origin",&origin)}
    if !has(&args,"--tenant") {pair(&mut args,"--tenant",&tenant)}
    pair(&mut args,"--device-file",device.to_str().ok_or("invalid device path")?);
    report_owner_configuration(&args);
    crate::node_connect::execute(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[cfg(windows)]
    #[test] fn windows_node_root_requires_absolute_path() {
        assert!(windows_node_root(None, None).is_err());
        assert!(windows_node_root(None, Some("relative".into())).is_err());
        assert!(windows_node_root(Some("relative".into()), None).is_err());
        assert_eq!(windows_node_root(None, Some(r"C:\Users\Pai\AppData\Local".into())).unwrap(), PathBuf::from(r"C:\Users\Pai\AppData\Local\PharosNode"));
        assert_eq!(windows_node_root(Some(r"D:\Node".into()), None).unwrap(), PathBuf::from(r"D:\Node"));
    }
    #[cfg(windows)]
    #[test] fn windows_private_directory_rejects_reparse_point() {
        let root = std::env::temp_dir().join(format!("pharos-onboarding-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        pharos_platform::create_private_dir(&root).unwrap();
        let target = root.join("target");
        private_dir(&target).unwrap();
        let alias = root.join("alias");
        let status = std::process::Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"]).arg(&alias).arg(&target).status().unwrap();
        assert!(status.success(), "junction creation must succeed for this test");
        assert!(private_dir(&alias).is_err());
        fs::remove_dir(&alias).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test] fn enrollment_only_rejects_conflicting_modes_before_side_effects() {
        for args in [vec!["--enroll-only","--once"],vec!["--enroll-only","--device-file","/unused"],vec!["--enroll-only","--enroll-only"]] {
            assert!(connect(args.into_iter().map(str::to_string).collect()).is_err());
        }
    }
    #[test] fn tenant_selection_fails_closed() {
        assert_eq!(select_tenant(&json!({"tenants":[{"tenantId":"one"}]}),None).unwrap(),"one");
        assert!(select_tenant(&json!({"tenants":[{"tenantId":"one"},{"tenantId":"two"}]}),None).is_err());
        assert_eq!(select_tenant(&json!({"tenants":[{"tenantId":"one"},{"tenantId":"two"}]}),Some("two")).unwrap(),"two");
        assert!(select_tenant(&json!({"tenants":[{"tenantId":"one"}]}),Some("other")).is_err());
        assert!(select_tenant(&json!({"tenants":[]}),None).is_err());
    }
}
