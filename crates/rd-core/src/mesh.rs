//! What the members of a network tell each other about where they can be reached.
//!
//! The roster (who is a member) is signed by the network key. A member's
//! addresses change all the time, so they are not part of the roster: each device
//! signs its own small record with its own key, and passes on the records it has
//! seen. A record from a device that is not in the roster is ignored, and a
//! record cannot be forged by anyone but its device. Addresses are hints for
//! reaching a device, never proof of who it is: that is always the device key
//! checked by the encrypted connection itself.

use crate::{PublicKey, SecretKey, Signature};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

/// The most addresses one record may carry.
pub const MAX_ADDRS: usize = 16;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PeerRecord {
    pub id: PublicKey,
    /// Milliseconds since 1970 when the device made this record; the newest wins.
    pub seq: u64,
    /// `ip:port` addresses this device listens on (LAN, Tailscale, public).
    pub addrs: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SignedRecord {
    pub body: Vec<u8>,
    pub sig: Vec<u8>,
}

fn signing_input(body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 32);
    v.extend_from_slice(concat!(crate::app_name!(), " peer record v1\0").as_bytes());
    v.extend_from_slice(body);
    v
}

/// The signed text of a record made before the rename (see `roster::SignedRoster::open`).
fn legacy_signing_input(body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 32);
    v.extend_from_slice(concat!(crate::legacy_name!(), " peer record v1\0").as_bytes());
    v.extend_from_slice(body);
    v
}

impl PeerRecord {
    pub fn new(id: PublicKey, addrs: Vec<String>) -> PeerRecord {
        PeerRecord { id, seq: crate::now_ms(), addrs }
    }

    /// Sign with the device's own key; the key must match `id`.
    pub fn sign(self, key: &SecretKey) -> Result<SignedRecord> {
        ensure!(key.public() == self.id, "a record can only be signed by its own device");
        ensure!(self.addrs.len() <= MAX_ADDRS, "too many addresses in one record");
        let body = postcard::to_allocvec(&self)?;
        let sig = key.sign(&signing_input(&body));
        Ok(SignedRecord { body, sig: sig.to_bytes().to_vec() })
    }
}

impl SignedRecord {
    /// Check the signature against the device named inside and return the record.
    /// Addresses that are not a plain `ip:port` are dropped.
    pub fn open(&self) -> Result<PeerRecord> {
        ensure!(self.body.len() <= 2048, "record too large");
        let mut rec: PeerRecord = postcard::from_bytes(&self.body).context("record does not parse")?;
        let sig_bytes: [u8; 64] = self.sig.as_slice().try_into().map_err(|_| anyhow::anyhow!("bad signature length"))?;
        let sig = Signature::from_bytes(&sig_bytes);
        rec.id
            .verify(&signing_input(&self.body), &sig)
            .or_else(|_| rec.id.verify(&legacy_signing_input(&self.body), &sig))
            .map_err(|_| anyhow::anyhow!("record signature does not verify"))?;
        rec.addrs.retain(|a| a.parse::<SocketAddr>().is_ok());
        rec.addrs.truncate(MAX_ADDRS);
        Ok(rec)
    }
}

/// Where a path to a device goes, for showing to the person.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// Not known (not connected yet).
    Unknown,
    /// Straight over the local network or the internet.
    Direct,
    /// Straight, over the Tailscale network the device is also on.
    Tailscale,
    /// Through the network's own relay.
    Relay,
}

impl Via {
    pub fn label(&self) -> &'static str {
        match self {
            Via::Unknown => "",
            Via::Direct => "direct",
            Via::Tailscale => "over Tailscale",
            Via::Relay => "through the relay",
        }
    }
}

/// Is this address on the Tailscale network (100.64.0.0/10 or fd7a:115c:a1e0::/48)?
pub fn is_tailscale(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (64..=127).contains(&o[1])
        }
        std::net::IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// Words that name a network without revealing anything: the first bytes of a hash of the
/// network's public key. Every member shows the same words, so two people can see they are in
/// the same network. The hash keeps the name farhand gave it, so a network made before the rename
/// shows the same words it always did (a display name only, nothing is checked against it).
pub fn network_words(owner: &PublicKey) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(concat!(crate::legacy_name!(), " network name\0").as_bytes());
    h.update(owner.as_bytes());
    let d = h.finalize();
    crate::words::encode(&d[..3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_verifies_and_cannot_be_changed_or_forged() {
        let k = SecretKey::generate();
        let rec = PeerRecord::new(k.public(), vec!["10.0.0.5:47110".into(), "not an address".into()]);
        let s = rec.sign(&k).unwrap();
        let open = s.open().unwrap();
        assert_eq!(open.addrs, vec!["10.0.0.5:47110".to_string()], "junk is dropped");

        let mut tampered = s.clone();
        let last = tampered.body.len() - 1;
        tampered.body[last] ^= 1;
        assert!(tampered.open().is_err());

        let other = SecretKey::generate();
        assert!(PeerRecord::new(k.public(), vec![]).sign(&other).is_err(), "only the device itself signs");
    }

    #[test]
    fn a_record_signed_before_the_rename_still_opens() {
        let k = SecretKey::generate();
        let rec = PeerRecord::new(k.public(), vec!["10.0.0.5:47110".into()]);
        let body = postcard::to_allocvec(&rec).unwrap();
        let sig = k.sign(&legacy_signing_input(&body));
        let old = SignedRecord { body: body.clone(), sig: sig.to_bytes().to_vec() };
        assert_ne!(legacy_signing_input(b"x"), signing_input(b"x"));
        assert_eq!(old.open().unwrap().addrs, vec!["10.0.0.5:47110".to_string()]);
        // Someone else's signature over the old form is still refused.
        let other = SecretKey::generate();
        let forged = SignedRecord { body, sig: other.sign(&legacy_signing_input(&old.body)).to_bytes().to_vec() };
        assert!(forged.open().is_err());
    }

    #[test]
    fn tailscale_addresses_are_recognised() {
        assert!(is_tailscale(&"100.64.0.7".parse().unwrap()));
        assert!(is_tailscale(&"100.64.0.1".parse().unwrap()));
        assert!(!is_tailscale(&"100.128.0.1".parse().unwrap()));
        assert!(!is_tailscale(&"10.0.0.5".parse().unwrap()));
        assert!(is_tailscale(&"fd7a:115c:a1e0::1".parse().unwrap()));
    }

    #[test]
    fn network_words_are_stable_and_differ() {
        let a = SecretKey::generate().public();
        let b = SecretKey::generate().public();
        assert_eq!(network_words(&a), network_words(&a));
        assert_eq!(network_words(&a).split(' ').count(), 3);
        assert_ne!(network_words(&a), network_words(&b));
    }
}
