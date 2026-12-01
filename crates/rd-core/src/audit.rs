//! The host's session log. Append-only, each line chained to the one before by
//! hash and signed by the host key, so editing, deleting or reordering a line
//! breaks verification.
//!
//! Line format (one per entry):
//! `<seq> <ts_ms> <prev_hash_hex> <hash_hex> <sig_hex> <event_json>`

use crate::{Perms, PublicKey, SecretKey, Signature};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    LogStarted { note: String },
    HostStarted { name: String, listen: Vec<String> },
    PairingOpened { expires_ms: u64 },
    PairingFailed { peer: String, reason: String },
    Paired { owner: String, roster_version: u64 },
    /// On the network key's device: a device joined.
    MemberAdded { name: String, id: String, roster_version: u64 },
    /// On the network key's device: a device was removed.
    MemberRemoved { name: String, id: String, roster_version: u64 },
    RosterUpdated { version: u64, from: String },
    SessionRejected { peer: String, addr: String, reason: String },
    SessionStarted {
        session: u64,
        peer: String,
        name: String,
        addr: String,
        requested: String,
        granted: String,
    },
    PermissionDenied { session: u64, kind: String, reason: String },
    FileReceived { session: u64, name: String, size: u64, sha256: String },
    FileSent { session: u64, name: String, size: u64, sha256: String },
    ClipboardSet { session: u64, chars: usize },
    ClipboardRead { session: u64 },
    SessionEnded { session: u64, reason: String },
}

impl Event {
    pub fn session_started(
        session: u64,
        peer: &PublicKey,
        name: &str,
        addr: &str,
        requested: Perms,
        granted: Perms,
    ) -> Event {
        Event::SessionStarted {
            session,
            peer: peer.to_string(),
            name: name.into(),
            addr: addr.into(),
            requested: requested.describe(),
            granted: granted.describe(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub seq: u64,
    pub ts_ms: u64,
    pub event: Event,
}

const GENESIS: [u8; 32] = [0u8; 32];

fn entry_hash(prev: &[u8; 32], seq: u64, ts: u64, event_json: &str) -> [u8; 32] {
    hash_in(concat!(crate::app_name!(), " audit v1\0"), prev, seq, ts, event_json)
}

/// The same hash as a line written before the rename (the old name in front). A log started by
/// farhand is still checked, and carries on, instead of being set aside as damaged.
fn legacy_entry_hash(prev: &[u8; 32], seq: u64, ts: u64, event_json: &str) -> [u8; 32] {
    hash_in(concat!(crate::legacy_name!(), " audit v1\0"), prev, seq, ts, event_json)
}

fn hash_in(domain: &str, prev: &[u8; 32], seq: u64, ts: u64, event_json: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(domain.as_bytes());
    h.update(prev);
    h.update(seq.to_le_bytes());
    h.update(ts.to_le_bytes());
    h.update(event_json.as_bytes());
    h.finalize().into()
}

struct Parsed {
    seq: u64,
    ts: u64,
    prev: [u8; 32],
    hash: [u8; 32],
    sig: [u8; 64],
    event_json: String,
}

fn parse_line(line: &str) -> Result<Parsed> {
    let mut parts = line.splitn(6, ' ');
    let mut next = || parts.next().context("short line");
    let seq = next()?.parse()?;
    let ts = next()?.parse()?;
    let prev: [u8; 32] = hex::decode(next()?)?.try_into().map_err(|_| anyhow::anyhow!("prev"))?;
    let hash: [u8; 32] = hex::decode(next()?)?.try_into().map_err(|_| anyhow::anyhow!("hash"))?;
    let sig: [u8; 64] = hex::decode(next()?)?.try_into().map_err(|_| anyhow::anyhow!("sig"))?;
    let event_json = next()?.to_string();
    Ok(Parsed {
        seq,
        ts,
        prev,
        hash,
        sig,
        event_json,
    })
}

/// Check a whole log. Returns the entries, or the first line that fails.
pub fn verify(path: &Path, host: &PublicKey) -> Result<Vec<Entry>> {
    let f = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut prev = GENESIS;
    let mut out = Vec::new();
    for (i, line) in BufReader::new(f).lines().enumerate() {
        let line = line?;
        let n = i + 1;
        let p = parse_line(&line).with_context(|| format!("line {n} does not parse"))?;
        if p.seq != i as u64 {
            bail!("line {n}: sequence number {} where {} was expected", p.seq, i);
        }
        if p.prev != prev {
            bail!("line {n}: does not follow the line before (a line was removed or moved)");
        }
        // Each line is checked in the current form or in the form farhand wrote; its signature
        // and its place in the chain are checked the same either way.
        let h = entry_hash(&p.prev, p.seq, p.ts, &p.event_json);
        let h = if h == p.hash { h } else { legacy_entry_hash(&p.prev, p.seq, p.ts, &p.event_json) };
        if h != p.hash {
            bail!("line {n}: content was changed");
        }
        host.verify(&h, &Signature::from_bytes(&p.sig))
            .map_err(|_| anyhow::anyhow!("line {n}: signature is not from this host"))?;
        let event: Event =
            serde_json::from_str(&p.event_json).with_context(|| format!("line {n}: event"))?;
        out.push(Entry {
            seq: p.seq,
            ts_ms: p.ts,
            event,
        });
        prev = h;
    }
    Ok(out)
}

/// An open log for appending.
pub struct AuditLog {
    path: PathBuf,
    key: SecretKey,
    next_seq: u64,
    prev: [u8; 32],
}

impl AuditLog {
    /// Open (or create) the log. If the existing log fails verification it is
    /// kept under a new name, never deleted, and a fresh log notes that.
    pub fn open(path: &Path, key: SecretKey) -> Result<AuditLog> {
        let mut log = AuditLog {
            path: path.to_path_buf(),
            key,
            next_seq: 0,
            prev: GENESIS,
        };
        if path.exists() {
            match verify(path, &log.key.public()) {
                Ok(entries) => {
                    if let Some(last) = entries.last() {
                        log.next_seq = last.seq + 1;
                        // Recompute the last hash from the file.
                        let text = std::fs::read_to_string(path)?;
                        let last_line = text.lines().last().context("empty")?;
                        log.prev = parse_line(last_line)?.hash;
                    }
                }
                Err(e) => {
                    let kept = path.with_extension(format!("failed-check-{}", crate::now_ms()));
                    std::fs::rename(path, &kept)?;
                    log.append(Event::LogStarted {
                        note: format!(
                            "previous log failed verification ({e}); kept as {}",
                            kept.display()
                        ),
                    })?;
                }
            }
        }
        Ok(log)
    }

    pub fn append(&mut self, event: Event) -> Result<()> {
        let ts = crate::now_ms();
        let event_json = serde_json::to_string(&event)?;
        let h = entry_hash(&self.prev, self.next_seq, ts, &event_json);
        let sig = self.key.sign(&h);
        let line = format!(
            "{} {} {} {} {} {}\n",
            self.next_seq,
            ts,
            hex::encode(self.prev),
            hex::encode(h),
            hex::encode(sig.to_bytes()),
            event_json
        );
        let mut o = OpenOptions::new();
        o.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&self.path)?;
        f.write_all(line.as_bytes())?;
        f.sync_data()?;
        self.prev = h;
        self.next_seq += 1;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(dir: &Path) -> (SecretKey, PathBuf) {
        let key = SecretKey::generate();
        let path = dir.join("audit.log");
        let mut log = AuditLog::open(&path, key.clone()).unwrap();
        for i in 0..5 {
            log.append(Event::ClipboardSet { session: i, chars: 3 }).unwrap();
        }
        (key, path)
    }

    #[test]
    fn verifies_and_continues_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let (key, path) = sample(dir.path());
        assert_eq!(verify(&path, &key.public()).unwrap().len(), 5);
        let mut log = AuditLog::open(&path, key.clone()).unwrap();
        log.append(Event::SessionEnded { session: 1, reason: "bye".into() }).unwrap();
        let entries = verify(&path, &key.public()).unwrap();
        assert_eq!(entries.len(), 6);
        assert_eq!(entries[5].seq, 5);
    }

    /// A log as farhand wrote it: the same lines, hashed with the old name.
    fn write_farhand_log(path: &Path, key: &SecretKey, n: u64) {
        let mut prev = GENESIS;
        let mut text = String::new();
        for seq in 0..n {
            let ts = 1_700_000_000_000 + seq;
            let event_json = serde_json::to_string(&Event::ClipboardSet { session: seq, chars: 3 }).unwrap();
            let h = legacy_entry_hash(&prev, seq, ts, &event_json);
            let sig = key.sign(&h);
            text.push_str(&format!("{seq} {ts} {} {} {} {event_json}\n", hex::encode(prev), hex::encode(h), hex::encode(sig.to_bytes())));
            prev = h;
        }
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_log_written_before_the_rename_is_kept_and_carries_on() {
        let dir = tempfile::tempdir().unwrap();
        let key = SecretKey::generate();
        let path = dir.path().join("audit.log");
        write_farhand_log(&path, &key, 4);
        assert_ne!(entry_hash(&GENESIS, 0, 0, "x"), legacy_entry_hash(&GENESIS, 0, 0, "x"));
        assert_eq!(verify(&path, &key.public()).unwrap().len(), 4, "the old lines verify");
        // Opening it does not set it aside, and new lines (written the current way) follow on.
        let mut log = AuditLog::open(&path, key.clone()).unwrap();
        log.append(Event::SessionEnded { session: 1, reason: "bye".into() }).unwrap();
        let entries = verify(&path, &key.public()).unwrap();
        assert_eq!(entries.len(), 5);
        assert!(matches!(entries[0].event, Event::ClipboardSet { .. }), "nothing was restarted");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no copy was set aside");
        // An old line that was edited is still caught.
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("\"chars\":3", "\"chars\":4")).unwrap();
        assert!(verify(&path, &key.public()).unwrap_err().to_string().contains("changed"));
    }

    #[test]
    fn detects_edit_delete_reorder_and_wrong_key() {
        let dir = tempfile::tempdir().unwrap();
        let (key, path) = sample(dir.path());
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();

        let edited = text.replace("\"chars\":3", "\"chars\":4");
        std::fs::write(&path, &edited).unwrap();
        assert!(verify(&path, &key.public()).unwrap_err().to_string().contains("changed"));

        let mut deleted = lines.clone();
        deleted.remove(2);
        std::fs::write(&path, deleted.join("\n") + "\n").unwrap();
        assert!(verify(&path, &key.public()).is_err());

        let mut swapped = lines.clone();
        swapped.swap(1, 2);
        std::fs::write(&path, swapped.join("\n") + "\n").unwrap();
        assert!(verify(&path, &key.public()).is_err());

        std::fs::write(&path, &text).unwrap();
        assert!(verify(&path, &SecretKey::generate().public()).is_err());
        assert!(verify(&path, &key.public()).is_ok());
    }

    #[test]
    fn broken_log_is_kept_not_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let (key, path) = sample(dir.path());
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("\"chars\":3", "\"chars\":9")).unwrap();
        let _log = AuditLog::open(&path, key.clone()).unwrap();
        let entries = verify(&path, &key.public()).unwrap();
        assert!(matches!(entries[0].event, Event::LogStarted { .. }));
        let kept: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("failed-check"))
            .collect();
        assert_eq!(kept.len(), 1);
    }
}
