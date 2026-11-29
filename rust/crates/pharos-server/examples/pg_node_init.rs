//! Explicit operator-only fresh PG Node namespace initialization fixture.
//! Config file is private; no passwords, URLs or DB errors are printed.
use pharos_server::{identity::PgIdentityStore,nodes::PgNodeStore};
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
async fn main(){if run().await.is_err(){eprintln!("NODE_ERROR:unavailable");std::process::exit(1)}}
async fn run()->Result<(),()> {
 let args:Vec<_>=std::env::args_os().collect();if args.len()!=3{return Err(())}
 let operation=args[1].to_str().ok_or(())?;let config=read_config(Path::new(&args[2]))?;
 let identity=PgIdentityStore::open(&config.app_url).await.map_err(|_|())?;
 match operation {
  "init-control"=>{pharos_server::control::PgControlStore::initialize(&config.migration_url,&identity).await.map_err(|_|())?;},
  "init-node"=>{PgNodeStore::initialize(&config.migration_url,&identity).await.map_err(|_|())?;},
  "open-node"=>{PgNodeStore::open(&identity).await.map_err(|_|())?;},
  _=>return Err(()),
 }
 println!("NODE_OK");Ok(())
}
