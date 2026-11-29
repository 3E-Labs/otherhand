//! File transfer rules. Files arrive only in the host's inbox folder and leave
//! only from its outbox folder. Names are plain names, never paths, and links
//! are never followed (compare RustDesk CVE-2026-2490 and CVE-2026-73102).

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Largest file accepted in one transfer.
pub const MAX_FILE: u64 = 4 * 1024 * 1024 * 1024;
/// Chunk size on the wire.
pub const CHUNK: usize = 256 * 1024;

/// Check that `name` is a plain file name that is safe on every OS.
pub fn safe_name(name: &str) -> Result<&str> {
    ensure!(!name.is_empty(), "empty file name");
    ensure!(name.len() <= 200, "file name too long");
    ensure!(name != "." && name != "..", "not a file name");
    for c in name.chars() {
        ensure!(
            !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control(),
            "file name contains {c:?}"
        );
    }
    ensure!(
        !name.ends_with(' ') && !name.ends_with('.') && !name.starts_with(' '),
        "file name starts or ends with a space or dot"
    );
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    ensure!(!RESERVED.contains(&stem.as_str()), "reserved file name on Windows");
    Ok(name)
}

#[cfg(unix)]
fn no_follow(o: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    o.custom_flags(libc::O_NOFOLLOW);
}
#[cfg(not(unix))]
fn no_follow(_o: &mut OpenOptions) {}

/// Refuse a folder that is itself a link, and return its real path.
fn real_dir(dir: &Path) -> Result<PathBuf> {
    let meta = std::fs::symlink_metadata(dir).with_context(|| format!("{}", dir.display()))?;
    ensure!(!meta.file_type().is_symlink(), "{} is a link", dir.display());
    ensure!(meta.is_dir(), "{} is not a folder", dir.display());
    Ok(dir.canonicalize()?)
}

/// A file being received into the inbox.
pub struct Incoming {
    final_dir: PathBuf,
    name: String,
    part_path: PathBuf,
    file: File,
    declared: u64,
    received: u64,
    hasher: Sha256,
}

impl Incoming {
    pub fn start(inbox: &Path, name: &str, size: u64) -> Result<Incoming> {
        let name = safe_name(name)?.to_string();
        ensure!(size <= MAX_FILE, "file is larger than {MAX_FILE} bytes");
        let dir = real_dir(inbox)?;
        let part_path = dir.join(format!(".{}.{}.part", name, hex::encode(crate::random_bytes::<6>())));
        let mut o = OpenOptions::new();
        o.write(true).create_new(true);
        no_follow(&mut o);
        let file = o.open(&part_path).context("create temporary file")?;
        Ok(Incoming {
            final_dir: dir,
            name,
            part_path,
            file,
            declared: size,
            received: 0,
            hasher: Sha256::new(),
        })
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.received += data.len() as u64;
        if self.received > self.declared {
            self.abort();
            bail!("peer sent more bytes than it announced");
        }
        self.hasher.update(data);
        self.file.write_all(data)?;
        Ok(())
    }

    /// Finish: check size and hash, then move into place without overwriting.
    pub fn finish(mut self, sha256: [u8; 32]) -> Result<(PathBuf, u64, [u8; 32])> {
        let got: [u8; 32] = self.hasher.clone().finalize().into();
        if self.received != self.declared || got != sha256 {
            self.abort();
            bail!("file did not arrive complete (size or checksum differs)");
        }
        self.file.sync_all()?;
        let mut target = self.final_dir.join(&self.name);
        let mut n = 1;
        while std::fs::symlink_metadata(&target).is_ok() {
            let (stem, ext) = match self.name.rsplit_once('.') {
                Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
                _ => (self.name.clone(), String::new()),
            };
            target = self.final_dir.join(format!("{stem} ({n}){ext}"));
            n += 1;
        }
        // hard_link fails if the target exists, so a race cannot overwrite a file.
        std::fs::hard_link(&self.part_path, &target)
            .or_else(|_| std::fs::rename(&self.part_path, &target))?;
        let _ = std::fs::remove_file(&self.part_path);
        Ok((target, self.received, got))
    }

    pub fn abort(&mut self) {
        let _ = std::fs::remove_file(&self.part_path);
    }
}

/// List regular files directly inside the outbox (no folders, no links).
pub fn list_outbox(outbox: &Path) -> Result<Vec<(String, u64)>> {
    let dir = real_dir(outbox)?;
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let meta = std::fs::symlink_metadata(e.path())?;
        if !meta.is_file() {
            continue;
        }
        if let Some(name) = e.file_name().to_str()
            && safe_name(name).is_ok()
            && !name.starts_with('.')
        {
            out.push((name.to_string(), meta.len()));
        }
    }
    out.sort();
    Ok(out)
}

/// Open a file from the outbox for sending.
pub fn open_outbox(outbox: &Path, name: &str) -> Result<(File, u64)> {
    let name = safe_name(name)?;
    let dir = real_dir(outbox)?;
    let path = dir.join(name);
    let meta = std::fs::symlink_metadata(&path).context("no such file in the outbox")?;
    ensure!(meta.is_file(), "not a regular file");
    let mut o = OpenOptions::new();
    o.read(true);
    no_follow(&mut o);
    let f = o.open(&path)?;
    ensure!(f.metadata()?.is_file(), "not a regular file");
    Ok((f, meta.len()))
}

/// sha256 of a whole file.
pub fn sha256_file(path: &Path) -> Result<[u8; 32]> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for ok in ["report.pdf", "a", "photo (1).jpg", "ñandú.txt"] {
            assert!(safe_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", ".", "..", "../x", "a/b", "a\\b", "/etc/passwd", "C:x", "con", "NUL.txt",
            "a\0b", "trailing.", " lead", "x\n",
        ] {
            assert!(safe_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn receive_checks_size_and_hash_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"old").unwrap();
        let data = b"hello world";
        let sha: [u8; 32] = Sha256::digest(data).into();
        let mut inc = Incoming::start(dir.path(), "a.txt", data.len() as u64).unwrap();
        inc.write(data).unwrap();
        let (path, size, _) = inc.finish(sha).unwrap();
        assert_eq!(size, 11);
        assert_eq!(path.file_name().unwrap(), "a (1).txt");
        assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"old");

        let mut bad = Incoming::start(dir.path(), "b.txt", 3).unwrap();
        bad.write(b"abc").unwrap();
        assert!(bad.finish([0; 32]).is_err());
        assert!(!dir.path().join("b.txt").exists());

        let mut over = Incoming::start(dir.path(), "c.txt", 2).unwrap();
        assert!(over.write(b"abc").is_err());
        // No temporary files left behind.
        let leftovers = std::fs::read_dir(dir.path())
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".part"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = dir.path().join("out");
        std::fs::create_dir(&outbox).unwrap();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, b"secret").unwrap();
        std::os::unix::fs::symlink(&secret, outbox.join("link.txt")).unwrap();
        std::fs::write(outbox.join("real.txt"), b"ok").unwrap();
        assert!(open_outbox(&outbox, "link.txt").is_err());
        assert!(open_outbox(&outbox, "real.txt").is_ok());
        assert!(open_outbox(&outbox, "../secret.txt").is_err());
        let names: Vec<_> = list_outbox(&outbox).unwrap().into_iter().map(|x| x.0).collect();
        assert_eq!(names, vec!["real.txt".to_string()]);

        // An outbox that is itself a link is refused.
        let linked = dir.path().join("linked-out");
        std::os::unix::fs::symlink(&outbox, &linked).unwrap();
        assert!(list_outbox(&linked).is_err());
    }
}
