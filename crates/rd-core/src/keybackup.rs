//! A backup of the network key that a passphrase protects.
//!
//! The network key lives on the first device. If that device is lost, a backup
//! lets another member take the key over. The file holds the key only after
//! AES-256-GCM, with a key made from the passphrase by PBKDF2-HMAC-SHA256 (600,000
//! rounds, a random salt). Whoever has the file still needs the passphrase, and a
//! wrong passphrase or a changed file fails to open.
//!
//! A memory-hard function such as Argon2 would resist guessing better; it is a later upgrade
//! (the file records which method made it).

use crate::{PublicKey, SecretKey};
use aes_gcm::aead::{Aead, Payload};
use aes_gcm::KeyInit;
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Context, Result, bail, ensure};
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub const PREFIX: &str = concat!(crate::app_name!(), "-key-backup-1:");
/// What a backup made before the rename starts with. Only the start of the text differs: the
/// sealed part does not depend on the name, so such a backup opens the same way.
pub const LEGACY_PREFIX: &str = concat!(crate::legacy_name!(), "-key-backup-1:");

fn strip_prefix(text: &str) -> Option<&str> {
    let t = text.trim();
    t.strip_prefix(PREFIX).or_else(|| t.strip_prefix(LEGACY_PREFIX))
}
pub const ROUNDS: u32 = 600_000;
pub const MIN_PASSPHRASE: usize = 12;
const MAX_ROUNDS: u32 = 20_000_000;

type HmacSha256 = Hmac<Sha256>;

/// PBKDF2-HMAC-SHA256, one 32-byte output block.
pub fn pbkdf2(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let base = <HmacSha256 as Mac>::new_from_slice(password).expect("hmac takes any key length");
    let mut first = base.clone();
    first.update(salt);
    first.update(&1u32.to_be_bytes());
    let mut u: [u8; 32] = first.finalize().into_bytes().into();
    let mut t = u;
    for _ in 1..rounds {
        let mut m = base.clone();
        m.update(&u);
        u = m.finalize().into_bytes().into();
        for (a, b) in t.iter_mut().zip(u.iter()) {
            *a ^= b;
        }
    }
    t
}

/// Seal the network key with a passphrase. Returns one line of text to save in a file.
pub fn seal(network_key: &SecretKey, passphrase: &str) -> Result<String> {
    seal_with(network_key, passphrase, ROUNDS)
}

pub fn seal_with(network_key: &SecretKey, passphrase: &str, rounds: u32) -> Result<String> {
    ensure!(
        passphrase.chars().count() >= MIN_PASSPHRASE,
        "the passphrase needs at least {MIN_PASSPHRASE} characters"
    );
    ensure!((1..=MAX_ROUNDS).contains(&rounds), "bad number of rounds");
    let salt = crate::random_bytes::<16>();
    let nonce = crate::random_bytes::<12>();
    let mut header = Vec::new();
    header.extend_from_slice(&rounds.to_le_bytes());
    header.extend_from_slice(&salt);
    header.extend_from_slice(&nonce);
    let key = pbkdf2(passphrase.as_bytes(), &salt, rounds);
    let cipher = Aes256Gcm::new_from_slice(&key).expect("32 byte key");
    let mut plain = Vec::with_capacity(64);
    plain.extend_from_slice(&network_key.to_bytes());
    plain.extend_from_slice(network_key.public().as_bytes());
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: &plain, aad: &header })
        .map_err(|_| anyhow::anyhow!("could not seal the key"))?;
    let mut out = header;
    out.extend_from_slice(&ct);
    Ok(format!("{PREFIX}{}", data_encoding::BASE32_NOPAD.encode(&out).to_lowercase()))
}

/// Open a backup. A wrong passphrase and a damaged file give the same answer.
pub fn open(text: &str, passphrase: &str) -> Result<SecretKey> {
    let body = strip_prefix(text).context("this is not an otherhand key backup")?;
    let raw = data_encoding::BASE32_NOPAD
        .decode(body.trim().to_uppercase().as_bytes())
        .context("the backup is damaged")?;
    ensure!(raw.len() > 4 + 16 + 12 + 16, "the backup is damaged");
    let rounds = u32::from_le_bytes(raw[..4].try_into().unwrap());
    ensure!((1..=MAX_ROUNDS).contains(&rounds), "the backup is damaged");
    let (header, ct) = raw.split_at(4 + 16 + 12);
    let salt = &header[4..20];
    let nonce = &header[20..32];
    let key = pbkdf2(passphrase.as_bytes(), salt, rounds);
    let cipher = Aes256Gcm::new_from_slice(&key).expect("32 byte key");
    let Ok(plain) = cipher.decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: header }) else {
        bail!("wrong passphrase, or the backup is damaged");
    };
    ensure!(plain.len() == 64, "the backup is damaged");
    let secret: [u8; 32] = plain[..32].try_into().unwrap();
    let key = SecretKey::from_bytes(&secret);
    let public = PublicKey::from_bytes(&plain[32..64].try_into().unwrap()).map_err(|_| anyhow::anyhow!("the backup is damaged"))?;
    ensure!(key.public() == public, "the backup is damaged");
    Ok(key)
}

/// The network a backup belongs to, without opening it (for "this backup is for network ...").
pub fn describe_rounds(text: &str) -> Option<u32> {
    let body = strip_prefix(text)?;
    let raw = data_encoding::BASE32_NOPAD.decode(body.trim().to_uppercase().as_bytes()).ok()?;
    raw.get(..4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_matches_the_published_vectors() {
        // RFC 7914 section 11.
        assert_eq!(
            hex::encode(pbkdf2(b"passwd", b"salt", 1)),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc"
        );
        assert_eq!(
            hex::encode(pbkdf2(b"Password", b"NaCl", 80000)),
            "4ddcd8f60b98be21830cee5ef22701f9641a4418d04c0414aeff08876b34ab56"
        );
    }

    #[test]
    fn a_backup_opens_only_with_the_right_passphrase_and_unchanged() {
        let k = SecretKey::generate();
        let text = seal_with(&k, "correct horse battery", 1000).unwrap();
        assert!(text.starts_with(PREFIX));
        assert!(!text.contains(&hex::encode(k.to_bytes())), "the key is not in the file as text");
        assert_eq!(open(&text, "correct horse battery").unwrap().public(), k.public());
        assert!(open(&text, "correct horse batterz").is_err());
        let mut damaged = text.clone();
        let n = damaged.len() - 3;
        damaged.replace_range(n..n + 1, if &damaged[n..n + 1] == "a" { "b" } else { "a" });
        assert!(open(&damaged, "correct horse battery").is_err());
        assert!(open("hello", "correct horse battery").is_err());
        assert!(seal_with(&k, "short", 1000).is_err(), "short passphrases are refused");
    }

    #[test]
    fn a_backup_made_before_the_rename_still_opens() {
        let k = SecretKey::generate();
        let text = seal_with(&k, "correct horse battery", 1000).unwrap();
        let old = text.replacen(PREFIX, LEGACY_PREFIX, 1);
        assert_ne!(old, text);
        assert_eq!(open(&old, "correct horse battery").unwrap().public(), k.public());
        assert!(open(&old, "correct horse batterz").is_err());
        assert_eq!(describe_rounds(&old), Some(1000));
        assert!(open(&format!("other-key-backup-1:{}", &old[LEGACY_PREFIX.len()..]), "correct horse battery").is_err());
    }

    #[test]
    fn two_backups_of_the_same_key_differ() {
        let k = SecretKey::generate();
        assert_ne!(seal_with(&k, "correct horse battery", 10).unwrap(), seal_with(&k, "correct horse battery", 10).unwrap());
    }
}
