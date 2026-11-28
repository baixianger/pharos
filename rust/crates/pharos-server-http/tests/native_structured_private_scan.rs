//! Test-only evidence utilities. The caller supplies a disposable private root;
//! this module never prints file contents or the marker. Not yet compiled.
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

pub fn private_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(path)?;
    if fs::symlink_metadata(path)?.permissions().mode() & 0o777 != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected directory mode",
        ));
    }
    Ok(())
}

pub fn private_new(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    if f.metadata()?.permissions().mode() & 0o777 != 0o600 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected file mode",
        ));
    }
    Ok(())
}

pub fn patterns(marker: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    if marker.len() < 16 || !marker.is_ascii() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "marker must be unique ASCII and at least 16 bytes",
        ));
    }
    let hex = marker
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let hex_upper = hex.to_ascii_uppercase();
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut base64 = Vec::new();
    for c in marker.chunks(3) {
        let n = ((c[0] as u32) << 16)
            | ((c.get(1).copied().unwrap_or(0) as u32) << 8)
            | c.get(2).copied().unwrap_or(0) as u32;
        base64.push(TABLE[((n >> 18) & 63) as usize]);
        base64.push(TABLE[((n >> 12) & 63) as usize]);
        base64.push(if c.len() > 1 {
            TABLE[((n >> 6) & 63) as usize]
        } else {
            b'='
        });
        base64.push(if c.len() > 2 {
            TABLE[(n & 63) as usize]
        } else {
            b'='
        });
    }
    let mut url = base64.clone();
    for c in &mut url {
        if *c == b'+' {
            *c = b'-';
        } else if *c == b'/' {
            *c = b'_';
        }
    }
    while url.last() == Some(&b'=') {
        url.pop();
    }
    Ok(vec![
        marker.to_vec(),
        hex.into_bytes(),
        hex_upper.into_bytes(),
        base64,
        url,
    ])
}
fn contains(data: &[u8], patterns: &[Vec<u8>]) -> bool {
    patterns
        .iter()
        .any(|p| data.windows(p.len()).any(|w| w == p))
}
/// Recursively inspect every regular file, including SQLite sidecars and logs.
/// Reject symlinks, special files and read errors rather than silently skipping.
/// Never emit a path or matching bytes in the result.
pub fn scan(root: &Path, marker: &[u8]) -> io::Result<(usize, usize)> {
    let needles = patterns(marker)?;
    // The same matcher must detect each encoding independently.
    if !needles.iter().all(|p| contains(p, &needles)) {
        return Err(io::Error::other("scanner positive control failed"));
    }
    fn visit(
        path: &Path,
        needles: &[Vec<u8>],
        files: &mut usize,
        matches: &mut usize,
    ) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_dir() {
            for item in fs::read_dir(path)? {
                visit(&item?.path(), needles, files, matches)?;
            }
        } else if metadata.file_type().is_file() {
            *files += 1;
            if contains(&fs::read(path)?, needles) {
                *matches += 1;
            }
        } else {
            return Err(io::Error::other("unsupported evidence entry"));
        }
        Ok(())
    }
    let (mut files, mut matches) = (0, 0);
    visit(root, &needles, &mut files, &mut matches)?;
    if files == 0 {
        return Err(io::Error::other("empty evidence tree"));
    }
    Ok((files, matches))
}
