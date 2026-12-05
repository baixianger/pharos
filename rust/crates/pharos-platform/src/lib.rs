//! Private Node state files. File opens reject final symlinks/reparse points,
//! inspect the opened handle, and reject broad access or hard links.
//! Callers keep state beneath a verified private root; this is not a general
//! sandbox for browsing user-authorized project directories.
use std::{fs::File, io, path::Path};
mod client_update;
pub use client_update::{ClientActivityLease, ClientUpdateLease};
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
use unix as imp;
#[cfg(windows)]
use windows as imp;

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    imp::create_private_dir(path)
}
/// Atomically create one private directory. The caller must ensure its parent is private.
/// Existing paths are never modified, including links and directories.
pub fn create_new_private_dir(path: &Path) -> io::Result<()> {
    imp::create_new_private_dir(path)
}
pub fn open_private_file(path: &Path) -> io::Result<File> {
    imp::open_private_file(path)
}
pub fn create_private_file(path: &Path) -> io::Result<File> {
    imp::create_private_file(path)
}
/// Open or atomically create a private regular file for append-only writes.
/// The caller must keep the file beneath a trusted private parent directory.
pub fn open_private_append(path: &Path) -> io::Result<File> {
    imp::open_private_append(path)
}
pub fn verify_private_file(file: &File) -> io::Result<()> {
    imp::verify(file, false)
}
pub fn verify_private_dir(path: &Path) -> io::Result<()> {
    imp::verify_private_dir(path)
}

#[cfg(windows)]
pub use windows::{PrivateDirectory, PrivateFile, same_file_identity};

#[cfg(windows)]
pub mod owned_process;

#[cfg(test)]
mod tests;
