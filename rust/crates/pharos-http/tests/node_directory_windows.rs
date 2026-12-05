#![cfg(windows)]

// Exercise the exact production mapping implementation without requiring every
// unrelated pharos-http unit test to have a Windows fixture.
#[path = "../src/node_directory_files.rs"]
mod directory_files;
