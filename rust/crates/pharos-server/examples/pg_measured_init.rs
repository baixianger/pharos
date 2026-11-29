//! Explicit operator-only fresh PG namespace initialization fixture.
//! Config file is private; no passwords, URLs or DB errors are printed.
use pharos_server::{business::{initialize_measured_component,verify_measured_components,MeasuredComponent},identity::PgIdentityStore};
use serde::Deserialize;
use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt},path::Path};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config { app_url:String,migration_url:String }
fn read_config(path:&Path)->Result<Config,()> {
 if !path.is_absolute(){return Err(())}
 let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path).map_err(|_|())?;
 let fd=file.metadata().map_err(|_|())?;let entry=std::fs::symlink_metadata(path).map_err(|_|())?;
 if !fd.is_file()||!entry.is_file()||fd.uid()!=unsafe{libc::geteuid()}||fd.mode()&0o7777!=0o600||fd.nlink()!=1||(fd.dev(),fd.ino())!=(entry.dev(),entry.ino())||fd.len()>65536{return Err(())}
 let mut bytes=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut bytes).map_err(|_|())?;
 let post=file.metadata().map_err(|_|())?;let after=std::fs::symlink_metadata(path).map_err(|_|())?;
 if bytes.len()>65536||(fd.dev(),fd.ino(),fd.len(),fd.mtime(),fd.mtime_nsec())!=(post.dev(),post.ino(),post.len(),post.mtime(),post.mtime_nsec())||(fd.dev(),fd.ino())!=(after.dev(),after.ino())||post.uid()!=unsafe{libc::geteuid()}||after.uid()!=unsafe{libc::geteuid()}||post.nlink()!=1||after.nlink()!=1||post.mode()&0o7777!=0o600||after.mode()&0o7777!=0o600{return Err(())}
 serde_json::from_slice(&bytes).map_err(|_|())
}
#[tokio::main]
async fn main(){match run().await{Ok(())=>println!("MEASURED_OK"),Err(code)=>{eprintln!("MEASURED_ERROR:{code}");std::process::exit(1)}}}
async fn run()->Result<(),&'static str> {
 use pharos_server::business::MeasuredVerifyError;
 use pharos_server::control::ControlError;
 let args:Vec<_>=std::env::args_os().collect();if args.len()!=3{return Err("invalid")}
 let operation=args[1].to_str().ok_or("invalid")?;let config=read_config(Path::new(&args[2])).map_err(|_|"config")?;
 let identity=PgIdentityStore::open(&config.app_url).await.map_err(|_|"identity_unavailable")?;
 let control_error=|e|match e {ControlError::AlreadyInitialized=>"already_initialized",_=>"initializer_unavailable"};
 match operation {
  "init-control"=>{pharos_server::control::PgControlStore::initialize(&config.migration_url,&identity).await.map_err(control_error)?;},
  "init-business"=>initialize_measured_component(&identity,&config.migration_url,MeasuredComponent::Business).await.map_err(control_error)?,
  "init-agents"=>initialize_measured_component(&identity,&config.migration_url,MeasuredComponent::Agents).await.map_err(control_error)?,
  "init-superagent"=>initialize_measured_component(&identity,&config.migration_url,MeasuredComponent::SuperAgent).await.map_err(control_error)?,
  "verify"=>verify_measured_components(&identity).await.map_err(|e|match e {MeasuredVerifyError::BusinessCatalogRejected=>"business_catalog_rejected",MeasuredVerifyError::BusinessBindingRejected=>"business_binding_rejected",MeasuredVerifyError::Unavailable=>"verify_unavailable"})?,
  _=>return Err("invalid"),
 }
 Ok(())
}
