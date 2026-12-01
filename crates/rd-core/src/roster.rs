//! The owner's signed list of devices. A host accepts a session only from a
//! controller in the current roster, and only an owner signature can change it.
//! No server can add or remove a line.

use crate::{Perms, PublicKey, SecretKey, Signature};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Roles {
    /// Can be controlled.
    pub host: bool,
    /// Can control hosts.
    pub controller: bool,
}

impl Roles {
    pub fn parse(s: &str) -> Result<Roles> {
        let mut r = Roles::default();
        for part in s.split(',').map(str::trim).filter(|x| !x.is_empty()) {
            match part {
                "host" => r.host = true,
                "controller" => r.controller = true,
                other => bail!("unknown role: {other}"),
            }
        }
        ensure!(r.host || r.controller, "a device needs at least one role");
        Ok(r)
    }

    pub fn describe(&self) -> &'static str {
        match (self.host, self.controller) {
            (true, true) => "host,controller",
            (true, false) => "host",
            (false, true) => "controller",
            (false, false) => "none",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RosterDevice {
    pub id: PublicKey,
    pub name: String,
    pub roles: Roles,
    /// The most this device may be granted when it controls a host.
    pub perms: Perms,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Roster {
    /// Goes up by one with every change. Devices accept only newer versions.
    pub version: u64,
    pub owner: PublicKey,
    pub devices: Vec<RosterDevice>,
    /// The owner's relay, if any (for example `http://10.0.0.5:3340`).
    pub relay: Option<String>,
    /// When it was signed (milliseconds since 1970), for display only.
    pub signed_at_ms: u64,
}

impl Roster {
    pub fn new(owner: PublicKey) -> Roster {
        Roster {
            version: 0,
            owner,
            devices: Vec::new(),
            relay: None,
            signed_at_ms: 0,
        }
    }

    pub fn device(&self, id: &PublicKey) -> Option<&RosterDevice> {
        self.devices.iter().find(|d| &d.id == id)
    }

    pub fn device_by_name(&self, name: &str) -> Option<&RosterDevice> {
        self.devices.iter().find(|d| d.name == name)
    }

    /// Find a device by name or by the start of its id.
    pub fn find(&self, needle: &str) -> Option<&RosterDevice> {
        if let Some(d) = self.device_by_name(needle) {
            return Some(d);
        }
        let matches: Vec<_> = self
            .devices
            .iter()
            .filter(|d| needle.len() >= 6 && d.id.to_string().starts_with(needle))
            .collect();
        if matches.len() == 1 { Some(matches[0]) } else { None }
    }

    /// Add or replace a device. Names must be unique.
    pub fn upsert(&mut self, dev: RosterDevice) -> Result<()> {
        ensure!(
            !dev.name.trim().is_empty() && dev.name.len() <= 64,
            "device name must be 1 to 64 characters"
        );
        if let Some(other) = self.device_by_name(&dev.name)
            && other.id != dev.id
        {
            bail!("another device is already called {:?}", dev.name);
        }
        self.devices.retain(|d| d.id != dev.id);
        self.devices.push(dev);
        Ok(())
    }

    pub fn remove(&mut self, id: &PublicKey) -> bool {
        let before = self.devices.len();
        self.devices.retain(|d| &d.id != id);
        before != self.devices.len()
    }

    /// Sign this roster as the next version.
    pub fn sign_next(mut self, owner_key: &SecretKey) -> Result<SignedRoster> {
        ensure!(
            owner_key.public() == self.owner,
            "this owner key does not match the roster's owner"
        );
        self.version += 1;
        self.signed_at_ms = crate::now_ms();
        let body = postcard::to_allocvec(&self)?;
        let sig = owner_key.sign(&signing_input(&body));
        Ok(SignedRoster {
            body,
            sig: sig.to_bytes().to_vec(),
        })
    }
}

fn signing_input(body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 32);
    v.extend_from_slice(concat!(crate::app_name!(), " roster v1\0").as_bytes());
    v.extend_from_slice(body);
    v
}

/// What a roster signed before the rename (when the program was called farhand) was signed over:
/// the same text with the old name in front. The owner key signs nothing else, so accepting this
/// beside the current form lets a network made by farhand carry on as it is, without its owner
/// having to sign the list again. New rosters are only ever signed in the current form.
fn legacy_signing_input(body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 32);
    v.extend_from_slice(concat!(crate::legacy_name!(), " roster v1\0").as_bytes());
    v.extend_from_slice(body);
    v
}

/// A roster as it travels and is stored: the exact signed bytes plus the signature.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SignedRoster {
    pub body: Vec<u8>,
    pub sig: Vec<u8>,
}

impl SignedRoster {
    /// Check the signature against the owner named inside, and return the roster.
    /// The caller must still check that owner against the pinned one.
    pub fn open(&self) -> Result<Roster> {
        ensure!(self.body.len() <= 256 * 1024, "roster too large");
        let roster: Roster = postcard::from_bytes(&self.body).context("roster does not parse")?;
        let sig_bytes: [u8; 64] = self
            .sig
            .as_slice()
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad signature length"))?;
        let sig = Signature::from_bytes(&sig_bytes);
        roster
            .owner
            .verify(&signing_input(&self.body), &sig)
            .or_else(|_| roster.owner.verify(&legacy_signing_input(&self.body), &sig))
            .map_err(|_| anyhow::anyhow!("roster signature does not verify"))?;
        Ok(roster)
    }

    /// Open and check it belongs to `owner`.
    pub fn open_for(&self, owner: &PublicKey) -> Result<Roster> {
        let r = self.open()?;
        ensure!(&r.owner == owner, "roster is signed by a different owner");
        Ok(r)
    }
}

/// What to do with a roster another device showed us.
#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    /// It is newer and valid; store it.
    Newer(Roster),
    /// Same or older than ours; keep ours.
    NotNewer,
}

/// Decide whether `offered` replaces `current`. Fails if it is not signed by the
/// same owner.
pub fn consider(current: &Roster, offered: &SignedRoster) -> Result<Update> {
    let r = offered.open_for(&current.owner)?;
    if r.version > current.version {
        Ok(Update::Newer(r))
    } else {
        Ok(Update::NotNewer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, host: bool, controller: bool) -> (SecretKey, RosterDevice) {
        let k = SecretKey::generate();
        let d = RosterDevice {
            id: k.public(),
            name: name.into(),
            roles: Roles { host, controller },
            perms: Perms::all(),
        };
        (k, d)
    }

    #[test]
    fn sign_open_and_versioning() {
        let owner = SecretKey::generate();
        let mut r = Roster::new(owner.public());
        let (_, laptop) = dev("laptop", false, true);
        r.upsert(laptop.clone()).unwrap();
        let s1 = r.sign_next(&owner).unwrap();
        let r1 = s1.open_for(&owner.public()).unwrap();
        assert_eq!(r1.version, 1);
        assert_eq!(r1.device(&laptop.id).unwrap().name, "laptop");

        let (_, desk) = dev("desk", true, false);
        let mut r2 = r1.clone();
        r2.upsert(desk).unwrap();
        let s2 = r2.sign_next(&owner).unwrap();
        assert!(matches!(consider(&r1, &s2).unwrap(), Update::Newer(_)));
        let r2o = s2.open().unwrap();
        assert_eq!(consider(&r2o, &s1).unwrap(), Update::NotNewer);
    }

    /// A roster as farhand signed it (before the rename): same body, the old name in the signed text.
    fn signed_the_farhand_way(r: Roster, owner: &SecretKey) -> SignedRoster {
        let mut r = r;
        r.version += 1;
        let body = postcard::to_allocvec(&r).unwrap();
        let sig = owner.sign(&legacy_signing_input(&body));
        SignedRoster { body, sig: sig.to_bytes().to_vec() }
    }

    #[test]
    fn a_roster_signed_before_the_rename_still_opens() {
        let owner = SecretKey::generate();
        let mut r = Roster::new(owner.public());
        let (_, desk) = dev("desk", true, true);
        r.upsert(desk.clone()).unwrap();
        let old = signed_the_farhand_way(r, &owner);
        // The two forms really differ, so this is not the current form passing.
        assert_ne!(legacy_signing_input(b"x"), signing_input(b"x"));
        let opened = old.open_for(&owner.public()).expect("a farhand-signed roster opens");
        assert_eq!(opened.device(&desk.id).unwrap().name, "desk");
        // Still bound to the owner and to the exact bytes.
        assert!(old.open_for(&SecretKey::generate().public()).is_err());
        let mut changed = old.clone();
        let last = changed.body.len() - 1;
        changed.body[last] ^= 1;
        assert!(changed.open().is_err());
        // A signature over some other text (neither form) is refused.
        let body = old.body.clone();
        let mut other = b"otherthing roster v1\0".to_vec();
        other.extend_from_slice(&body);
        let forged = SignedRoster { body, sig: owner.sign(&other).to_bytes().to_vec() };
        assert!(forged.open().is_err());
    }

    #[test]
    fn tampered_roster_is_rejected() {
        let owner = SecretKey::generate();
        let mut r = Roster::new(owner.public());
        r.upsert(dev("a", true, true).1).unwrap();
        let mut s = r.sign_next(&owner).unwrap();
        let last = s.body.len() - 1;
        s.body[last] ^= 1;
        assert!(s.open().is_err());
    }

    #[test]
    fn other_owner_cannot_update() {
        let owner = SecretKey::generate();
        let attacker = SecretKey::generate();
        let r = Roster::new(owner.public());
        let mine = r.clone().sign_next(&owner).unwrap().open().unwrap();
        // The attacker signs a roster with a higher version under their own key.
        let mut theirs = Roster::new(attacker.public());
        theirs.version = 100;
        theirs.upsert(dev("evil", false, true).1).unwrap();
        let s = theirs.sign_next(&attacker).unwrap();
        assert!(consider(&mine, &s).is_err());
        // And cannot sign one that claims our owner.
        let fake = Roster::new(owner.public());
        assert!(fake.sign_next(&attacker).is_err());
    }

    #[test]
    fn names_are_unique_and_find_works() {
        let owner = SecretKey::generate();
        let mut r = Roster::new(owner.public());
        let (_, a) = dev("desk", true, false);
        r.upsert(a.clone()).unwrap();
        assert!(r.upsert(dev("desk", true, false).1).is_err());
        assert_eq!(r.find("desk").unwrap().id, a.id);
        let prefix = &a.id.to_string()[..8];
        assert_eq!(r.find(prefix).unwrap().id, a.id);
        assert!(r.remove(&a.id));
        assert!(r.find("desk").is_none());
    }
}
