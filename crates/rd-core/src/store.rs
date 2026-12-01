//! What a device keeps on disk, in its config folder.
//!
//! - `device.key`   the device's private key (hex), readable only by its user
//! - `owner.key`    the owner key, only on the device that signs the roster
//! - `device.toml`  this device's name and roles
//! - `roster.bin`   the signed roster
//! - `peers.toml`   last seen addresses of other devices (hints, not trust)
//! - `records.bin`  signed address records of the members, passed between them
//! - `mesh.toml`    marks a folder made for a network (older folders lack it)
//! - `policy.toml`  this host's own limits and folders
//! - `audit.log`    the session log (hosts)

use crate::mesh::{PeerRecord, SignedRecord};
use crate::roster::{Roles, Roster, SignedRoster};
use crate::{Perms, PublicKey, SecretKey};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DeviceInfo {
    pub name: String,
    pub roles: Roles,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Policy {
    /// The most any session on this host can get, whatever the roster says.
    pub max_perms: Perms,
    /// Accept sessions from roster controllers without someone at the host.
    pub unattended: bool,
    /// Folder where received files land.
    pub inbox: PathBuf,
    /// Folder whose files controllers may fetch.
    pub outbox: PathBuf,
    /// UDP port to listen on.
    pub port: u16,
    /// Listen only on the Tailscale address.
    pub tailnet_only: bool,
    /// Frames per second cap for the screen.
    pub max_fps: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Peers {
    /// Device id (as text) to its last known addresses.
    pub addrs: BTreeMap<String, Vec<String>>,
}

pub struct Home {
    pub dir: PathBuf,
}

/// One writer at a time for the files that several tasks update (roster, records).
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// What happens to a folder a program of the same family made under its old name.
#[derive(Debug, PartialEq, Eq)]
pub enum Adopted {
    /// Copied: the new folder now holds everything the old one did. The old one is untouched.
    Copied,
    /// Nothing to do: there is no old folder with a device key, or the new folder already exists.
    NothingToDo,
}

/// This program was called `farhand` before it was `otherhand`. When the new config folder does not
/// exist yet and the old one holds a device, copy the old one over (nothing is moved or deleted:
/// the old folder stays as a way back), so the device keeps its key and its network and nobody
/// has to join again. The copy is made next to the new folder under a temporary name and renamed
/// into place, so a copy that stops half way is never mistaken for the real folder. The absolute
/// folders in `policy.toml` (inbox, outbox) that pointed into the old folder are pointed into the
/// new one.
pub fn adopt_legacy_dir(new_dir: &Path, legacy_dir: &Path) -> Result<Adopted> {
    if new_dir.exists() || !legacy_dir.join("device.key").is_file() {
        return Ok(Adopted::NothingToDo);
    }
    let name = new_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "home".into());
    let tmp = new_dir.with_file_name(format!("{name}.migrating"));
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp).with_context(|| format!("clearing an unfinished copy at {}", tmp.display()))?;
    }
    copy_dir(legacy_dir, &tmp).with_context(|| format!("copying {} to {}", legacy_dir.display(), tmp.display()))?;
    let home = Home { dir: tmp.clone() };
    if let Ok(mut policy) = home.policy() {
        let moved = |p: &Path| -> PathBuf {
            p.strip_prefix(legacy_dir).map(|rest| new_dir.join(rest)).unwrap_or_else(|_| p.to_path_buf())
        };
        policy.inbox = moved(&policy.inbox);
        policy.outbox = moved(&policy.outbox);
        home.save_policy(&policy)?;
    }
    std::fs::rename(&tmp, new_dir).with_context(|| format!("putting the copy in place at {}", new_dir.display()))?;
    Ok(Adopted::Copied)
}

/// Copy a folder, files and folders only, keeping the owner-only permissions on Unix. The lock
/// of a running copy (`app.lock`) is not copied.
fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(from)?.permissions().mode();
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(mode))?;
    }
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if kind.is_file() && entry.file_name() != "app.lock" {
            std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}

impl Home {
    /// The folder from `OTHERHAND_HOME`, or the OS config folder.
    pub fn locate(explicit: Option<PathBuf>) -> Result<Home> {
        let dir = match explicit.or_else(|| std::env::var_os(crate::names::HOME_ENV).map(PathBuf::from)) {
            Some(d) => d,
            None => {
                #[cfg(windows)]
                let base = std::env::var_os("APPDATA").map(PathBuf::from);
                #[cfg(target_os = "macos")]
                let base = std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join("Library/Application Support"));
                #[cfg(all(unix, not(target_os = "macos")))]
                let base = std::env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
                let base = base.context("cannot find a config folder; set OTHERHAND_HOME")?;
                let dir = base.join(crate::names::APP_NAME);
                // This program was called farhand before 0.2.0: carry its folder over once.
                let _ = adopt_legacy_dir(&dir, &base.join(crate::names::LEGACY_NAME));
                dir
            }
        };
        Ok(Home { dir })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn is_initialised(&self) -> bool {
        self.path("device.key").exists()
    }

    /// Create the folder and a device key. Fails if one exists.
    pub fn init(&self, info: &DeviceInfo) -> Result<SecretKey> {
        ensure!(!self.is_initialised(), "{} already has a device key", self.dir.display());
        std::fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let key = SecretKey::generate();
        write_private(&self.path("device.key"), hex::encode(key.to_bytes()).as_bytes())?;
        self.save_info(info)?;
        let policy = Policy {
            max_perms: Perms::all(),
            unattended: true,
            inbox: self.dir.join("inbox"),
            outbox: self.dir.join("outbox"),
            port: crate::names::DEFAULT_PORT,
            tailnet_only: false,
            max_fps: 30,
        };
        std::fs::create_dir_all(&policy.inbox)?;
        std::fs::create_dir_all(&policy.outbox)?;
        self.save_policy(&policy)?;
        self.mark_mesh()?;
        Ok(key)
    }

    /// Set up the owner's first device: a device key, the owner key, and a roster
    /// that lists this device. Returns the owner key so it can be written down.
    pub fn init_owner(&self, info: &DeviceInfo) -> Result<SecretKey> {
        self.init(info)?;
        self.become_owner()
    }

    /// Start a network on a device that was set up but is not in a network yet (it has a device
    /// key, and neither a roster nor an owner key): make the owner key and a roster that lists
    /// this device. Refuses on a device that already has a network, so it can never replace one.
    pub fn become_owner(&self) -> Result<SecretKey> {
        ensure!(self.is_initialised(), "{} has no device key yet", self.dir.display());
        ensure!(
            !self.path("roster.bin").exists() && !self.has_owner_key(),
            "{} already holds a network; refusing to start another over it",
            self.dir.display()
        );
        let info = self.info()?;
        let dev = self.device_key()?;
        let owner = SecretKey::generate();
        self.save_owner_key(&owner)?;
        let mut r = Roster::new(owner.public());
        r.upsert(crate::roster::RosterDevice {
            id: dev.public(),
            name: info.name.clone(),
            roles: info.roles,
            perms: Perms::all(),
        })?;
        self.save_roster(&r.sign_next(&owner)?)?;
        Ok(owner)
    }

    fn load_key(&self, file: &str) -> Result<SecretKey> {
        let path = self.path(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .with_context(|| format!("{} not found; run init first", path.display()))?
                .permissions()
                .mode();
            if mode & 0o077 != 0 {
                anyhow::bail!("{} can be read by other users; fix with chmod 600", path.display());
            }
        }
        let text = std::fs::read_to_string(&path)?;
        let bytes: [u8; 32] = hex::decode(text.trim())?
            .try_into()
            .map_err(|_| anyhow::anyhow!("{} is not a key", path.display()))?;
        Ok(SecretKey::from_bytes(&bytes))
    }

    pub fn device_key(&self) -> Result<SecretKey> {
        self.load_key("device.key")
    }

    pub fn has_owner_key(&self) -> bool {
        self.path("owner.key").exists()
    }

    pub fn owner_key(&self) -> Result<SecretKey> {
        self.load_key("owner.key")
    }

    pub fn save_owner_key(&self, key: &SecretKey) -> Result<()> {
        write_private(&self.path("owner.key"), hex::encode(key.to_bytes()).as_bytes())
    }

    pub fn info(&self) -> Result<DeviceInfo> {
        Ok(toml::from_str(&std::fs::read_to_string(self.path("device.toml"))?)?)
    }

    pub fn save_info(&self, info: &DeviceInfo) -> Result<()> {
        write_private(&self.path("device.toml"), toml::to_string(info)?.as_bytes())
    }

    pub fn policy(&self) -> Result<Policy> {
        Ok(toml::from_str(&std::fs::read_to_string(self.path("policy.toml"))?)?)
    }

    pub fn save_policy(&self, p: &Policy) -> Result<()> {
        write_private(&self.path("policy.toml"), toml::to_string(p)?.as_bytes())
    }

    pub fn signed_roster(&self) -> Result<Option<SignedRoster>> {
        let path = self.path("roster.bin");
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(postcard::from_bytes(&std::fs::read(path)?)?))
    }

    /// The roster, checked against the pinned owner.
    pub fn roster(&self) -> Result<Option<Roster>> {
        let Some(s) = self.signed_roster()? else {
            return Ok(None);
        };
        let owner = self.pinned_owner()?.context("roster without a pinned owner")?;
        Ok(Some(s.open_for(&owner)?))
    }

    /// Store a roster. The first one pins its owner; later ones must match.
    pub fn save_roster(&self, s: &SignedRoster) -> Result<Roster> {
        let _g = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let r = match self.pinned_owner()? {
            Some(owner) => s.open_for(&owner)?,
            None => {
                let r = s.open()?;
                write_private(&self.path("owner.pub"), r.owner.to_string().as_bytes())?;
                r
            }
        };
        if let Some(cur) = self.roster()? {
            ensure!(r.version >= cur.version, "refusing an older roster");
        }
        write_private(&self.path("roster.bin"), &postcard::to_allocvec(s)?)?;
        Ok(r)
    }

    pub fn pinned_owner(&self) -> Result<Option<PublicKey>> {
        let path = self.path("owner.pub");
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(std::fs::read_to_string(path)?.trim().parse()?))
    }

    pub fn peers(&self) -> Result<Peers> {
        let path = self.path("peers.toml");
        if !path.exists() {
            return Ok(Peers::default());
        }
        Ok(toml::from_str(&std::fs::read_to_string(path)?)?)
    }

    pub fn remember_addrs(&self, id: &PublicKey, addrs: &[String]) -> Result<()> {
        if addrs.is_empty() {
            return Ok(());
        }
        let mut p = self.peers()?;
        p.addrs.insert(id.to_string(), addrs.to_vec());
        write_private(&self.path("peers.toml"), toml::to_string(&p)?.as_bytes())
    }

    // ---- the network -----------------------------------------------------------------------

    /// Mark this folder as made for a network.
    pub fn mark_mesh(&self) -> Result<()> {
        write_private(&self.path("mesh.toml"), b"format = 1\n")
    }

    pub fn is_mesh(&self) -> bool {
        self.path("mesh.toml").exists()
    }

    /// Move this folder aside (not deleted) so a fresh one can take its place. Returns the new name.
    pub fn retire(&self) -> Result<PathBuf> {
        let stamp = crate::now_ms() / 1000;
        let name = self.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "otherhand".into());
        let to = self.dir.with_file_name(format!("{name}-before-{stamp}"));
        std::fs::rename(&self.dir, &to).with_context(|| format!("could not move {} aside", self.dir.display()))?;
        Ok(to)
    }

    /// All signed address records on this device.
    pub fn signed_records(&self) -> Vec<SignedRecord> {
        std::fs::read(self.path("records.bin")).ok().and_then(|b| postcard::from_bytes(&b).ok()).unwrap_or_default()
    }

    /// The address records that check out, newest per device.
    pub fn records(&self) -> Vec<PeerRecord> {
        self.signed_records().iter().filter_map(|s| s.open().ok()).collect()
    }

    /// Addresses for a device, from its newest record.
    pub fn record_addrs(&self, id: &PublicKey) -> Vec<String> {
        self.records().into_iter().find(|r| &r.id == id).map(|r| r.addrs).unwrap_or_default()
    }

    /// Keep the records that verify, belong to a member of the current roster, and are newer than
    /// what is stored. Returns how many changed anything.
    pub fn merge_records(&self, offered: &[SignedRecord]) -> Result<usize> {
        let _g = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let members: Option<Roster> = self.roster().ok().flatten();
        let mut have: BTreeMap<String, SignedRecord> = BTreeMap::new();
        let mut seqs: BTreeMap<String, u64> = BTreeMap::new();
        for s in self.signed_records() {
            if let Ok(r) = s.open() {
                seqs.insert(r.id.to_string(), r.seq);
                have.insert(r.id.to_string(), s);
            }
        }
        let mut changed = 0;
        for s in offered.iter().take(256) {
            let Ok(r) = s.open() else { continue };
            if let Some(m) = &members
                && m.device(&r.id).is_none()
            {
                continue;
            }
            let key = r.id.to_string();
            if seqs.get(&key).is_none_or(|old| r.seq > *old) {
                seqs.insert(key.clone(), r.seq);
                have.insert(key, s.clone());
                changed += 1;
            }
        }
        // A record of a device that has left the roster is of no use.
        if let Some(m) = &members {
            have.retain(|k, _| k.parse::<PublicKey>().ok().is_some_and(|id| m.device(&id).is_some()));
        }
        if changed > 0 || have.len() != self.signed_records().len() {
            let list: Vec<SignedRecord> = have.into_values().collect();
            write_private(&self.path("records.bin"), &postcard::to_allocvec(&list)?)?;
        }
        Ok(changed)
    }

    /// Make this device's own address record, sign it, and store it. Unchanged addresses keep the old
    /// record (so it does not look new to everyone every few seconds).
    pub fn save_own_record(&self, addrs: Vec<String>) -> Result<SignedRecord> {
        let key = self.device_key()?;
        let me = key.public();
        let mut sorted = addrs;
        sorted.sort();
        sorted.dedup();
        if let Some(old) = self.signed_records().into_iter().find(|s| s.open().map(|r| r.id == me && { let mut a = r.addrs.clone(); a.sort(); a == sorted }).unwrap_or(false)) {
            return Ok(old);
        }
        let signed = PeerRecord::new(me, sorted).sign(&key)?;
        // Stored by hand: merge_records only keeps members, and this device may be about to become one.
        let _g = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<SignedRecord> = self.signed_records().into_iter().filter(|s| s.open().map(|r| r.id != me).unwrap_or(false)).collect();
        list.push(signed.clone());
        write_private(&self.path("records.bin"), &postcard::to_allocvec(&list)?)?;
        Ok(signed)
    }

    /// Put the network key back on this device (from a backup). It must be the key of the network this
    /// device belongs to.
    pub fn restore_owner_key(&self, key: &SecretKey) -> Result<()> {
        let pinned = self.pinned_owner()?.context("this device is not in a network yet")?;
        ensure!(key.public() == pinned, "this backup is for a different network");
        ensure!(!self.has_owner_key(), "this device already holds the network key");
        self.save_owner_key(key)
    }

    pub fn audit_path(&self) -> PathBuf {
        self.path("audit.log")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_old(base: &Path) -> (PathBuf, PathBuf) {
        let old = base.join("farhand-app");
        let new = base.join("otherhand-app");
        let home = Home { dir: old.clone() };
        let info = DeviceInfo { name: "desk".into(), roles: Roles { host: true, controller: true } };
        home.init(&info).unwrap();
        std::fs::write(old.join("roster.bin"), b"a roster").unwrap();
        std::fs::create_dir_all(old.join("inbox/sub")).unwrap();
        std::fs::write(old.join("inbox/sub/file.txt"), b"kept").unwrap();
        std::fs::write(old.join("app.lock"), b"").unwrap();
        (old, new)
    }

    #[test]
    fn an_unfinished_device_can_start_a_network_but_never_over_one() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home { dir: tmp.path().join("app") };
        let info = DeviceInfo { name: "desk".into(), roles: Roles { host: true, controller: true } };
        assert!(home.become_owner().is_err(), "a computer with no device key is not set up yet");
        let key = home.init(&info).unwrap();
        assert!(home.roster().unwrap().is_none());
        let owner = home.become_owner().unwrap();
        assert_eq!(home.device_key().unwrap().public(), key.public(), "the device keeps its key");
        let r = home.roster().unwrap().unwrap();
        assert_eq!(r.owner, owner.public());
        assert_eq!(r.devices.len(), 1);
        assert!(home.has_owner_key());
        // Now it has a network: nothing may start another over it.
        let before = std::fs::read(home.path("owner.key")).unwrap();
        assert!(home.become_owner().is_err());
        assert_eq!(std::fs::read(home.path("owner.key")).unwrap(), before);
        // A device that joined (a roster, no owner key) is refused too.
        let joined = Home { dir: tmp.path().join("joined") };
        joined.init(&info).unwrap();
        std::fs::write(joined.path("roster.bin"), b"a roster").unwrap();
        assert!(joined.become_owner().is_err());
    }

    #[test]
    fn old_folder_is_carried_over_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = make_old(tmp.path());
        let old_key = std::fs::read(old.join("device.key")).unwrap();
        assert_eq!(adopt_legacy_dir(&new, &old).unwrap(), Adopted::Copied);
        // the same device: same key, roster and nested files
        assert_eq!(std::fs::read(new.join("device.key")).unwrap(), old_key);
        assert_eq!(std::fs::read(new.join("roster.bin")).unwrap(), b"a roster");
        assert_eq!(std::fs::read(new.join("inbox/sub/file.txt")).unwrap(), b"kept");
        assert!(Home { dir: new.clone() }.is_initialised());
        // the old folder is left exactly as it was, and no lock or temporary copy comes along
        assert_eq!(std::fs::read(old.join("device.key")).unwrap(), old_key);
        assert!(old.join("app.lock").exists() && !new.join("app.lock").exists());
        assert!(!tmp.path().join("otherhand-app.migrating").exists());
        // the folders in the policy point into the new folder
        let policy = Home { dir: new.clone() }.policy().unwrap();
        assert_eq!(policy.inbox, new.join("inbox"));
        assert_eq!(policy.outbox, new.join("outbox"));
        // a second start changes nothing, even if the old folder changes later
        std::fs::write(old.join("roster.bin"), b"a newer roster").unwrap();
        assert_eq!(adopt_legacy_dir(&new, &old).unwrap(), Adopted::NothingToDo);
        assert_eq!(std::fs::read(new.join("roster.bin")).unwrap(), b"a roster");
    }

    #[cfg(unix)]
    #[test]
    fn carried_over_files_stay_private() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = make_old(tmp.path());
        adopt_legacy_dir(&new, &old).unwrap();
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(new.clone()), 0o700);
        assert_eq!(mode(new.join("device.key")), 0o600);
    }

    #[test]
    fn an_existing_new_folder_is_never_touched() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = make_old(tmp.path());
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("mine.txt"), b"mine").unwrap();
        assert_eq!(adopt_legacy_dir(&new, &old).unwrap(), Adopted::NothingToDo);
        assert!(!new.join("device.key").exists());
        assert_eq!(std::fs::read(new.join("mine.txt")).unwrap(), b"mine");
    }

    #[test]
    fn no_old_device_means_nothing_to_carry() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("farhand-app");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("app.log"), b"only a log").unwrap();
        let new = tmp.path().join("otherhand-app");
        assert_eq!(adopt_legacy_dir(&new, &old).unwrap(), Adopted::NothingToDo);
        assert!(!new.exists());
        assert_eq!(adopt_legacy_dir(&new, &tmp.path().join("missing")).unwrap(), Adopted::NothingToDo);
    }

    #[test]
    fn an_unfinished_copy_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = make_old(tmp.path());
        let half = tmp.path().join("otherhand-app.migrating");
        std::fs::create_dir_all(&half).unwrap();
        std::fs::write(half.join("junk"), b"half").unwrap();
        assert_eq!(adopt_legacy_dir(&new, &old).unwrap(), Adopted::Copied);
        assert!(!new.join("junk").exists() && new.join("device.key").exists());
    }

    #[test]
    fn init_roster_pin() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home { dir: dir.path().join("h") };
        let info = DeviceInfo { name: "desk".into(), roles: Roles { host: true, controller: false } };
        let key = home.init(&info).unwrap();
        assert!(home.init(&info).is_err());
        assert_eq!(home.device_key().unwrap().public(), key.public());
        assert_eq!(home.info().unwrap().name, "desk");

        let owner = SecretKey::generate();
        let s = Roster::new(owner.public()).sign_next(&owner).unwrap();
        home.save_roster(&s).unwrap();
        assert_eq!(home.pinned_owner().unwrap().unwrap(), owner.public());

        // A roster from another owner is refused once one is pinned.
        let other = SecretKey::generate();
        let mut r = Roster::new(other.public());
        r.version = 5;
        assert!(home.save_roster(&r.sign_next(&other).unwrap()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn key_with_open_permissions_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = Home { dir: dir.path().join("h") };
        home.init(&DeviceInfo { name: "x".into(), roles: Roles { host: true, controller: true } })
            .unwrap();
        std::fs::set_permissions(home.path("device.key"), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        assert!(home.device_key().is_err());
    }
}
